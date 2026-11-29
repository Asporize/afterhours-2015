// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
mod photo;
use nfs_content::events::{Binding, discovery::Endpoint, vista::View};
use nfs_world::{
    game_mode::Arguments,
    participants::HostRpc,
    replication::{Error, Record},
    sequences,
};
pub(super) use photo::Photos;

#[derive(Clone, Debug)]
pub(super) struct Playing {
    pub view: usize,
    pub prompt: Endpoint,
    pub participant: u16,
    pub mode: u16,
    pub camera: u16,
    phase: Phase,
}

#[derive(Clone, Debug)]
enum Phase {
    Viewing { stop_at: u64 },
    StopQueued,
    AwaitingAck { deadline: u64 },
}

pub(super) fn start(
    players: &mut Players,
    view: &View,
    index: usize,
    prompt: Endpoint,
    participant: u16,
    now: u64,
) -> Result<(Playing, Vec<Record>), Error> {
    let mode = &view.mode;
    let camera = &view.camera;
    let (mode_bp, camera_bp, content) = view.blueprints()?;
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
            prompt,
            participant,
            mode,
            camera,
            phase: Phase::Viewing {
                stop_at: now.saturating_add(view.duration_ms),
            },
        },
        records,
    ))
}

// The transport already retries reliable calls. Expiry releases the view without awarding it.
pub(super) const ACK_TIMEOUT_MS: u64 = 15_000;

impl Playing {
    pub fn ack_deadline(&self) -> Option<u64> {
        match self.phase {
            Phase::AwaitingAck { deadline } => Some(deadline),
            _ => None,
        }
    }

    pub fn sent(&mut self, rpc: HostRpc, now: u64) {
        if matches!(self.phase, Phase::StopQueued)
            && matches!(rpc, HostRpc::SequenceStop(stop) if stop.sequence == self.camera)
        {
            self.phase = Phase::AwaitingAck {
                deadline: now.saturating_add(ACK_TIMEOUT_MS),
            };
        }
    }

    /// Pressing consumes the client's prompt. Re-arm it when the camera leaves
    /// if this participant still belongs to the spot and has not driven out.
    pub fn resume_prompt(
        &self,
        players: &Players,
        view: &View,
        memberships: &prologue::volumes::State,
        inside: &activities::Inside,
    ) -> Result<Option<HostRpc>, Error> {
        if memberships.member(self.participant, view.volume)
            && inside
                .get(&(self.participant, view.volume))
                .is_some_and(|presence| presence.inside)
        {
            Ok(Some(activities::prompt_call(players, self.prompt, true)?))
        } else {
            Ok(None)
        }
    }

    pub fn retire(&self, players: &mut Players) -> Result<Section, Error> {
        let mut section = returning::empty_section();
        section.deleted = vec![self.camera, self.mode];
        players.remove_entities(&section.deleted)?;
        Ok(section)
    }

    pub fn stop_due(
        &mut self,
        view: &View,
        players: &Players,
        now: u64,
        responses: &mut Vec<HostRpc>,
    ) -> Result<(), Error> {
        if !matches!(self.phase, Phase::Viewing { stop_at } if now >= stop_at) {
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
        self.phase = Phase::StopQueued;
        tracing::info!(
            participant = self.participant,
            camera = self.camera,
            "vista playback stop staged"
        );
        Ok(())
    }
}

impl PlayerListener {
    /// Restore scene markers from the current committed profile, including on reconnect.
    pub(super) fn advance_vistas(&mut self, now_ms: u64) -> Result<(), Error> {
        if !self.pending_entries.is_empty() {
            return Ok(());
        }
        if self.pending.len() < MAX_PENDING
            && let Some(section) = self.vista_photos.retire_due(&mut self.players, now_ms)?
        {
            self.pending.push_back(section);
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
            if active
                .ack_deadline()
                .is_some_and(|deadline| now_ms >= deadline)
            {
                let prompt = active.resume_prompt(
                    &self.players,
                    view,
                    &self.world_volumes,
                    &self.activity_inside,
                )?;
                if self.pending.len() < MAX_PENDING
                    && (prompt.is_none()
                        || self.pending_rpcs.len() < nfs_world::session::MAX_RPC_QUEUE)
                {
                    let section = active.retire(&mut self.players)?;
                    self.pending_rpcs.extend(prompt);
                    self.pending.push_back(section);
                    tracing::info!(spot=%view.id, "vista acknowledgement timed out");
                    self.vista = None;
                }
            } else if view.finish_events.len()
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
        for spot in &content.volumes.collectibles {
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
