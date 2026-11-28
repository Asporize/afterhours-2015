// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Client crossing reports on the world volumes the host put the participant
//! into (`prologue::volumes`): event start areas, activities and spots. The
//! client reports a car it holds in the volume's set, m2 on entry and m3 on
//! exit, `[scene, participant]` with its clock and the assigned token (0 for
//! every activity family; official E1026, E912). Most families get no host
//! answer (official: missions, drift corners, speed runs, the other
//! narrative locations). The Club location gates the enter-location tutorial
//! (E1026 1117.801 s report, 1117.925 s creation, 1118.426 s deletion).
//! Reports after the membership left are late and dropped (E1026 a report
//! 6 ms after the 1119.228 s revoke).
use super::*;
use nfs_content::events::discovery::Endpoint as Site;
use nfs_protocol::world::{
    BitSpan,
    rpc::{Envelope, Limits, Route, RouteProfile},
};

/// Bound on tracked (participant, volume) crossings.
const MAX_INSIDE: usize = 4096;

pub(super) type Inside = BTreeMap<(u16, Site), bool>;

impl PlayerListener {
    /// Use the staged world so an accepted movement update in the same frame counts.
    pub(super) fn at_collectible(
        players: &Players,
        cars: &BTreeMap<u16, (u16, bool)>,
        persona: u64,
        participant: u16,
        bounds: &nfs_content::collectibles::Bounds,
    ) -> bool {
        let mut ready = cars
            .iter()
            .filter(|(_, state)| **state == (participant, true));
        let (Some((&car, _)), None) = (ready.next(), ready.next()) else {
            return false;
        };
        let connection = HOST_SELECTOR as u8;
        players.owns_participant_vehicle(connection, persona, participant, car)
            && players
                .vehicle_physics(connection, persona, car)
                .and_then(|physics| physics.decode([0.; 3]))
                .is_ok_and(|motion| bounds.contains(motion.position))
    }

    pub(super) fn spot_collected(&self, id: &str) -> bool {
        let key = nfs_services::persistent::key;
        self.persistent
            .as_ref()
            .and_then(|state| state.tables().get(&key("CollectiblesTable")))
            .and_then(|table| table.rows.get(&u64::from(key(&id.to_ascii_lowercase()))))
            .and_then(|row| row.get(&key("Collected")))
            == Some(&nfs_storage::tables::Value::Int(1))
    }
    /// A client patrol request on an installed `CopSpawnPatrolEntityData`:
    /// consumed with no answer.
    pub(super) fn cop_patrol_request(
        &self,
        players: &Players,
        body: BitSpan<'_>,
    ) -> Result<bool, replication::Error> {
        let Some(content) = self.prologue.as_deref() else {
            return Ok(false);
        };
        let Some((site, envelope, route)) = Self::client_site(players, body) else {
            return Ok(false);
        };
        if !content.volumes.cop_patrols.contains(&site) {
            return Ok(false);
        }
        // Nothing answers a patrol request, so an unexpected one is only
        // logged: refusing the frame would drop the client's other input.
        let method = route.method_index();
        let expected = method == 0
            && matches!(envelope.references(), &[_, player]
                if players.owns(HOST_SELECTOR as u8, self.persona, player));
        if expected {
            tracing::debug!(
                scene_key = site.scene_key,
                serializer = site.serializer,
                "cop patrol request; no answer"
            );
        } else {
            tracing::warn!(
                scene_key = site.scene_key,
                serializer = site.serializer,
                method,
                references = ?envelope.references(),
                "unexpected cop patrol call; dropped"
            );
        }
        Ok(true)
    }

    /// The installed scene serializer of a client call on `[scene, ...]`,
    /// with its references and method.
    pub(super) fn client_site<'a>(
        players: &Players,
        body: BitSpan<'a>,
    ) -> Option<(Site, Envelope<'a>, Route<'a>)> {
        let envelope = Envelope::decode(
            body,
            Limits {
                max_input_bits: 8192,
                max_references: 255,
                max_payload_bytes: 256,
            },
        )
        .ok()?;
        let route = envelope.route(RouteProfile::ClientSend).ok()?;
        let scene = *envelope.references().first()?;
        let Some(replication::Initial::SubLevel { prefix, fields }) =
            players.objects().get(scene).map(|o| &o.initial)
        else {
            return None;
        };
        let serializer = fields.iter().position(|f| {
            replication::sublevel::Initial::rpc(f).is_some_and(|r| r.selector == route.selector())
        })?;
        Some((
            Site {
                scene_key: prefix.content_key,
                serializer,
            },
            envelope,
            route,
        ))
    }

    /// The installed volume a client call targets, when it is one the host
    /// assigns.
    fn activity_site(&self, players: &Players, body: BitSpan<'_>) -> Option<Site> {
        let content = self.prologue.as_deref()?;
        let (site, envelope, _) = Self::client_site(players, body)?;
        if envelope.references().len() != 2 {
            return None;
        }
        let volumes = &content.volumes;
        (volumes.events.contains(&site)
            || volumes.activities.contains(&site)
            || volumes.spots.contains(&site))
        .then_some(site)
    }

    /// Consume a crossing report on an assigned volume. `Ok(false)` when the
    /// call is not one.
    pub(super) fn activity_crossing(
        &self,
        players: &Players,
        tutorials: &mut BTreeMap<u16, crate::tutorials::Session>,
        inside: &mut Inside,
        responses: &mut Vec<nfs_world::participants::HostRpc>,
        body: BitSpan<'_>,
    ) -> Result<bool, replication::Error> {
        let Some(site) = self.activity_site(players, body) else {
            return Ok(false);
        };
        let Some(crossing) = nfs_world::world_activation::Crossing::decode(body)? else {
            return Ok(false);
        };
        if !players.owns_participant(HOST_SELECTOR as u8, self.persona, crossing.participant) {
            return Err(replication::Error::UnknownObject);
        }
        if crossing.token != 0 || !crossing.seconds.is_finite() || crossing.seconds < 0.0 {
            return Err(replication::Error::Shape);
        }
        let participant = crossing.participant;
        if !self.world_volumes.member(participant, site) {
            tracing::info!(
                participant,
                scene_key = site.scene_key,
                serializer = site.serializer,
                inside = crossing.inside,
                "late volume report after the membership left"
            );
            return Ok(true);
        }
        let previous = inside.insert((participant, site), crossing.inside);
        if inside.len() > MAX_INSIDE {
            return Err(replication::Error::Bound);
        }
        if previous == Some(crossing.inside) {
            return Ok(true);
        }
        if let Some(spots) = self
            .prologue
            .as_ref()
            .map(|content| &content.volumes.collectibles)
            && let Ok(i) = spots.binary_search_by_key(&site, |spot| spot.volume)
        {
            let spot = &spots[i];
            tracing::info!(participant, spot=%spot.id, inside=crossing.inside, "collectible volume crossing");
            if let Some(prompt) = spot.prompt {
                let collected = self.spot_collected(&spot.id);
                if !collected && (crossing.inside || previous == Some(true)) {
                    let world = players.objects();
                    let (scene, selector) = world
                        .scene_endpoint(prompt.scene_key, prompt.serializer)
                        .ok_or(replication::Error::UnknownObject)?;
                    responses.push(nfs_world::participants::HostRpc::GameMode(
                        crate::event_logic::call(
                            world,
                            scene,
                            selector,
                            u32::from(!crossing.inside),
                            None,
                            nfs_world::game_mode::Arguments::None,
                        )?,
                    ));
                    tracing::info!(participant, spot=%spot.id, enabled=crossing.inside, "collectible prompt notification staged");
                }
            }
        }
        tracing::debug!(
            participant,
            scene_key = site.scene_key,
            serializer = site.serializer,
            inside = crossing.inside,
            "volume crossing"
        );
        let volume = nfs_content::tutorials::Volume {
            scene_key: site.scene_key,
            serializer: site.serializer,
        };
        if let Some(content) = self.progression.as_ref().and_then(|p| p.tutorials.as_ref())
            && crate::tutorials::Session::watches(&content.0, volume)
            && let Some(session) = tutorials.get_mut(&participant)
        {
            session.location(volume, crossing.inside);
        }
        Ok(true)
    }
}
