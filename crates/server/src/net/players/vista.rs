// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use nfs_content::events::{Binding, Layout, vista::View};
use nfs_world::{
    game_mode::Arguments,
    participants::HostRpc,
    replication::{
        Error, Record,
        entity::creation::{Catalog, Content},
    },
    sequences,
};

#[derive(Clone, Debug)]
pub(super) struct Playing {
    pub view: usize,
    pub participant: u16,
    pub mode: u16,
    pub camera: u16,
    due: u64,
    pub stopping: bool,
}

fn kinds(layout: &Layout) -> Vec<replication::entity::Kind> {
    layout.fields.iter().map(|f| f.kind).collect()
}

pub(super) fn start(
    players: &mut Players,
    view: &View,
    index: usize,
    participant: u16,
    now: u64,
) -> Result<(Playing, Vec<Record>), Error> {
    let mode = &view.mode;
    let camera = &view.camera;
    let mode_bp = nfs_world::game_mode::authored::Blueprint::new(
        mode.asset,
        mode.sub_id,
        mode.bus_count,
        &kinds(mode),
    )?;
    let camera_bp = sequences::authored::Blueprint::new(
        camera.asset,
        camera.sub_id,
        camera.bus_count,
        &kinds(camera),
    )?;
    let entries = mode
        .catalog
        .iter()
        .map(|&(id, n)| {
            Ok((
                u16::try_from(id).map_err(|_| Error::Bound)?,
                u16::try_from(n).map_err(|_| Error::Bound)?,
            ))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let content = Content::new(
        vec![Catalog::new(mode.asset.bundle, &entries)?],
        vec![
            (mode.asset, mode_bp.profile().clone()),
            (camera.asset, camera_bp.profile().clone()),
        ],
    )?;
    let scene = |(key, i)| {
        players
            .objects()
            .scene_endpoint(key, i)
            .ok_or(Error::UnknownObject)
    };
    let mut bindings = [(0, 0); 3];
    for (slot, target) in bindings.iter_mut().zip(view.managers) {
        *slot = scene(target)?;
    }
    let manager = scene(view.sequence_manager)?;
    let creation = mode_bp.creation(
        nfs_world::game_mode::authored::Instance {
            bindings,
            participant,
            start_seconds: now as f64 / 1000.,
            age_seconds: 0.,
            laps: 1,
            waypoints: vec![],
            members: BTreeSet::from([view.state]),
        },
        |i| match mode.fields[i].binding {
            Some(Binding::Scene {
                content_key,
                serializer,
            }) => scene((content_key, serializer)),
            _ => Err(Error::Shape),
        },
    )?;
    let mut records = players.spawn_entities(vec![creation], &content)?;
    let mode = records[0].id;
    let creation = camera_bp.creation(
        sequences::authored::Instance {
            manager,
            participant,
            number: crate::event_logic::live_sequences(players.objects(), manager),
        },
        |i| match camera.fields[i].binding {
            Some(Binding::GameMode { serializer }) => {
                Ok((mode, u16::try_from(serializer).map_err(|_| Error::Bound)?))
            }
            _ => Err(Error::Shape),
        },
    )?;
    let record = players.spawn_entities(vec![creation], &content)?.remove(0);
    let camera = record.id;
    records.push(record);
    Ok((
        Playing {
            view: index,
            participant,
            mode,
            camera,
            due: now.saturating_add(view.duration_ms),
            stopping: false,
        },
        records,
    ))
}

impl Playing {
    pub fn stop_due(
        &mut self,
        view: &View,
        players: &Players,
        now: u64,
        responses: &mut Vec<HostRpc>,
    ) -> Result<(), Error> {
        if self.stopping || now < self.due {
            return Ok(());
        }
        for &(entity, event) in &view.finish_events {
            responses.push(HostRpc::Event(nfs_world::logic::Fire {
                target: nfs_world::logic::EntityRef {
                    ghost: self.camera,
                    entity,
                },
                event,
                player: None,
            }));
        }
        let serial =
            crate::event_logic::call(players.objects(), self.camera, 0, 0, None, Arguments::None)?
                .serial;
        responses.push(HostRpc::SequenceStop(sequences::Stop {
            sequence: self.camera,
            serial,
        }));
        self.stopping = true;
        tracing::info!(
            participant = self.participant,
            camera = self.camera,
            "vista playback stop staged"
        );
        Ok(())
    }
}

/// Publish the placed collectible key before the new participant logic reads
/// it through its scene channels on initialization.
pub(in crate::net::players) fn donor_message(
    players: &mut Players,
    participant: u16,
    key: u32,
    message: &nfs_content::collectibles::DonorMessage,
) -> Result<(Vec<Record>, u16), Error> {
    use replication::{Update, sublevel};
    let scene = players
        .objects()
        .scene(message.event_id.scene_key)
        .ok_or(Error::UnknownObject)?;
    let Some(Update::SubLevel { profile, .. }) = players.objects().get(scene).map(|o| &o.current)
    else {
        return Err(Error::TypeMismatch);
    };
    let profile = profile.clone();
    let mut fields = vec![None; profile.kinds().len()];
    *fields
        .get_mut(message.event_id.serializer)
        .ok_or(Error::Bound)? = Some(sublevel::Update::I32Property(Some(key as i32)));
    let mut records: Vec<_> = players
        .change(scene, Update::SubLevel { profile, fields })?
        .into_iter()
        .collect();
    let logic = crate::prologue::membership::presentation::Definition::new(message.layout.clone())?
        .spawn(players, participant)?;
    let id = logic.id;
    records.push(logic);
    Ok((records, id))
}

impl PlayerListener {
    /// Restore scene markers from the current committed profile, including on reconnect.
    pub(super) fn advance_vistas(&mut self, now_ms: u64) -> Result<(), Error> {
        if !self.pending_entries.is_empty() {
            return Ok(());
        }
        if self.pending.is_empty() {
            let deleted: Vec<_> = self
                .donor_message_expiry
                .iter()
                .filter_map(|(&id, &due)| (now_ms >= due).then_some(id))
                .collect();
            if !deleted.is_empty() {
                self.players.remove_entities(&deleted)?;
                for id in &deleted {
                    self.donor_message_expiry.remove(id);
                }
                let mut section = returning::empty_section();
                section.deleted = deleted;
                self.pending.push_back(section);
            }
        }
        let Some(content) = self.prologue.as_ref() else {
            return Ok(());
        };
        if let Some(active) = self.vista.as_mut() {
            let view = content
                .volumes
                .vista_views
                .get(active.view)
                .ok_or(Error::Shape)?;
            if view.finish_events.len()
                < nfs_world::session::MAX_RPC_QUEUE.saturating_sub(self.pending_rpcs.len())
            {
                let mut calls = Vec::new();
                active.stop_due(view, &self.players, now_ms, &mut calls)?;
                self.pending_rpcs.extend(calls);
            }
        }
        let world = self.players.objects();
        self.collected_markers
            .retain(|(scene, _)| world.get(*scene).is_some());
        for spot in content
            .volumes
            .collectibles
            .iter()
            .filter(|s| s.prompt.is_some())
        {
            let Some((scene, selector)) =
                world.scene_endpoint(spot.collected.scene_key, spot.collected.serializer)
            else {
                continue;
            };
            if self.collected_markers.contains(&(scene, selector)) || !self.spot_collected(&spot.id)
            {
                continue;
            }
            let serial =
                crate::event_logic::call(world, scene, selector, 0, None, Arguments::None)?.serial;
            let notification =
                HostRpc::ModeNotification(nfs_world::garage::presence::Notification {
                    endpoint: nfs_world::participants::Endpoint {
                        scene,
                        selector,
                        serial,
                    },
                    enabled: true,
                });
            if self.pending_rpcs.len() >= nfs_world::session::MAX_RPC_QUEUE {
                break;
            }
            self.pending_rpcs.push_back(notification);
            self.collected_markers.insert((scene, selector));
            tracing::info!(spot=%spot.id,"committed collectible marker published");
        }
        Ok(())
    }
}
