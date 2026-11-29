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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Presence {
    pub inside: bool,
    // Identifies a continuous visit, even if exit and re-entry share a frame.
    visit: u64,
}
pub(super) type Inside = BTreeMap<(u16, Site), Presence>;

#[derive(Clone, Debug)]
pub(super) struct DonutRun {
    site: Site,
    visit: u64,
    detector: nfs_world::scoring::donut::PlacedTurn,
}

pub(super) fn prompt_call(
    players: &Players,
    prompt: Site,
    visible: bool,
) -> Result<nfs_world::participants::HostRpc, replication::Error> {
    let world = players.objects();
    let (scene, selector) = world
        .scene_endpoint(prompt.scene_key, prompt.serializer)
        .ok_or(replication::Error::UnknownObject)?;
    Ok(nfs_world::participants::HostRpc::GameMode(
        crate::event_logic::call(
            world,
            scene,
            selector,
            u32::from(!visible),
            None,
            nfs_world::game_mode::Arguments::None,
        )?,
    ))
}

pub(super) fn collected(loaded: &crate::persistent::Loaded, spot: u32) -> bool {
    let key = nfs_services::persistent::key;
    loaded
        .tables()
        .get(&key("CollectiblesTable"))
        .and_then(|table| table.rows.get(&u64::from(spot)))
        .and_then(|row| row.get(&key("Collected")))
        == Some(&nfs_storage::tables::Value::Int(1))
}

impl PlayerListener {
    /// Advance the placed query only for accepted motion of its participant's car.
    pub(super) fn advance_donut(
        &self,
        participant: u16,
        car: u16,
        vehicle: &nfs_world::scoring::interpreter::Vehicle,
        elapsed: f32,
        run: &mut Option<DonutRun>,
    ) -> Result<Option<super::super::items::story::Request>, replication::Error> {
        let connection = HOST_SELECTOR as u8;
        if self.world_cars.get(&car) != Some(&(participant, true))
            || !self
                .players
                .owns_participant_vehicle(connection, self.persona, participant, car)
        {
            *run = None;
            return Ok(None);
        }
        let [right, up, forward, position] = vehicle.transform;
        let mut matches = self
            .prologue
            .iter()
            .flat_map(|p| &p.volumes.collectibles)
            .filter_map(|spot| {
                let query = spot.donut?;
                let presence = self.activity_inside.get(&(participant, spot.volume))?;
                (presence.inside
                    && self.world_volumes.member(participant, spot.volume)
                    && spot.bounds.contains(position))
                .then_some((spot, query, presence.visit))
            });
        let (Some((spot, query, visit)), None) = (matches.next(), matches.next()) else {
            *run = None;
            return Ok(None);
        };
        let Some(current) = run
            .as_mut()
            .filter(|r| r.site == spot.volume && r.visit == visit)
        else {
            // The preceding sample may have been outside this visit.
            *run = Some(DonutRun {
                site: spot.volume,
                visit,
                detector: Default::default(),
            });
            return Ok(None);
        };
        let sample = nfs_world::scoring::donut::Sample {
            basis: [right, up, forward],
            velocity: vehicle.velocity,
            angular_velocity: vehicle.angular_velocity,
        };
        if !current
            .detector
            .step(query, sample, elapsed)
            .map_err(|_| replication::Error::Shape)?
        {
            return Ok(None);
        }
        let key = nfs_services::persistent::key(&spot.id.to_ascii_lowercase());
        if self.spot_collected(&spot.id)
            || self.collectible_in_flight == Some(key)
            || self
                .story_pending
                .iter()
                .any(|r| r.collectible_key() == Some(key))
        {
            return Ok(None);
        }
        let player_index = self
            .players
            .runtime_index(connection, self.persona, participant)
            .ok_or(replication::Error::UnknownObject)?;
        let progression = self
            .progression
            .clone()
            .ok_or(replication::Error::Unsupported)?;
        tracing::info!(participant, spot=%spot.id, "completed donut in collectible volume");
        Ok(Some(super::super::items::story::Request {
            participant,
            player_index: player_index.into(),
            progression,
            action: super::super::items::story::Action::Collectible {
                spot: nfs_services::collectibles::Spot { key, part: None },
                message: None,
            },
        }))
    }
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
        self.persistent.as_deref().is_some_and(|loaded| {
            collected(
                loaded,
                nfs_services::persistent::key(&id.to_ascii_lowercase()),
            )
        })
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
        vista: Option<&super::vista::Playing>,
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
        let previous = inside.get(&(participant, site)).copied();
        if previous.is_some_and(|p| p.inside == crossing.inside) {
            return Ok(true);
        }
        let visit = previous
            .map_or(0, |p| p.visit)
            .checked_add(1)
            .ok_or(replication::Error::Bound)?;
        inside.insert(
            (participant, site),
            Presence {
                inside: crossing.inside,
                visit,
            },
        );
        if inside.len() > MAX_INSIDE {
            return Err(replication::Error::Bound);
        }
        if let Some(spots) = self
            .prologue
            .as_ref()
            .map(|content| &content.volumes.collectibles)
            && let Ok(i) = spots.binary_search_by_key(&site, |spot| spot.volume)
        {
            let spot = &spots[i];
            tracing::info!(participant, spot=%spot.id, inside=crossing.inside, "collectible volume crossing");
            if let Some(prompt) = spot.prompt
                && (spot.donor.is_none() || !self.spot_collected(&spot.id))
                && !vista.is_some_and(|v| v.participant == participant && v.prompt == prompt)
                && (crossing.inside || previous.is_some_and(|p| p.inside))
            {
                responses.push(prompt_call(players, prompt, crossing.inside)?);
                tracing::info!(participant, spot=%spot.id, enabled=crossing.inside, "collectible prompt notification staged");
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
