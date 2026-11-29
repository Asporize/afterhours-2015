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

#[derive(Clone, Debug)]
pub(super) struct Playing {
    pub view: usize,
    pub prompt: Endpoint,
    pub participant: u16,
    pub mode: u16,
    pub camera: u16,
    phase: Phase,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Publication {
    Rpc(usize),
    Entry(usize),
}

impl Publication {
    fn sent(self, rpcs: usize, entries: usize) -> bool {
        match self {
            Self::Rpc(position) => rpcs >= position,
            Self::Entry(position) => entries >= position,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Starting {
        launch: Option<Publication>,
    },
    Viewing {
        started_at: u64,
    },
    PhotoQueued {
        ghost: u16,
        hold_ms: u64,
        camera_end: u64,
    },
    ShowingPhoto {
        ghost: u16,
        stop_at: u64,
    },
    Stopping {
        stop: Option<Publication>,
    },
    AwaitingAck {
        deadline: u64,
    },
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
            phase: Phase::Starting { launch: None },
        },
        records,
    ))
}

// The transport already retries reliable calls. Expiry releases the view without awarding it.
pub(super) const ACK_TIMEOUT_MS: u64 = 15_000;
const PHOTO_DELAY_MS: u64 = 3_500;

impl Playing {
    pub fn ack_deadline(&self) -> Option<u64> {
        match self.phase {
            Phase::AwaitingAck { deadline } => Some(deadline),
            _ => None,
        }
    }

    pub fn admitted(&mut self, rpc: HostRpc, publication: Publication) {
        match (&mut self.phase, rpc) {
            (Phase::Starting { launch }, HostRpc::GameMode(call))
                if call.method == 4 && call.reference == Some(self.mode) =>
            {
                *launch = Some(publication)
            }
            (Phase::Stopping { stop }, HostRpc::SequenceStop(call))
                if call.sequence == self.camera =>
            {
                *stop = Some(publication)
            }
            _ => {}
        }
    }

    /// Observe published FIFO positions after the world socket send. A queued
    /// creation or notification cannot advance the camera or acknowledgement clocks.
    pub fn observe_sent(
        &mut self,
        now: u64,
        object_sent: impl Fn(u16) -> bool,
        rpcs: usize,
        entries: usize,
    ) {
        self.phase = match self.phase {
            Phase::Starting {
                launch: Some(launch),
            } if launch.sent(rpcs, entries) && object_sent(self.camera) => {
                Phase::Viewing { started_at: now }
            }
            Phase::PhotoQueued {
                ghost,
                hold_ms,
                camera_end,
            } if object_sent(ghost) => {
                tracing::info!(
                    participant = self.participant,
                    camera = self.camera,
                    photo = ghost,
                    "collectible photo trigger sent"
                );
                Phase::ShowingPhoto {
                    ghost,
                    stop_at: camera_end.max(now.saturating_add(hold_ms)),
                }
            }
            Phase::Stopping { stop: Some(stop) } if stop.sent(rpcs, entries) => {
                Phase::AwaitingAck {
                    deadline: now.saturating_add(ACK_TIMEOUT_MS),
                }
            }
            phase => phase,
        };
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

    fn advance(
        &mut self,
        view: &View,
        players: &mut Players,
        now: u64,
        pending: &mut VecDeque<Section>,
        responses: &mut VecDeque<HostRpc>,
    ) -> Result<(), Error> {
        if pending.len() >= MAX_PENDING {
            return Ok(());
        }
        if let Phase::Viewing { started_at } = self.phase {
            // Short views still leave time for their authored photo effect.
            let latest = view.duration_ms.saturating_sub(view.photo.hold_ms);
            let delay = PHOTO_DELAY_MS.min(latest);
            if now < started_at.saturating_add(delay) {
                return Ok(());
            }
            let mut staged = players.clone();
            let (ghost, sections) = photo::capture(&mut staged, view, self.participant)?;
            if sections.len() <= MAX_PENDING - pending.len() {
                *players = staged;
                pending.extend(sections);
                self.phase = Phase::PhotoQueued {
                    ghost,
                    hold_ms: view.photo.hold_ms,
                    camera_end: started_at.saturating_add(view.duration_ms),
                };
            }
            return Ok(());
        }
        let Phase::ShowingPhoto { ghost, stop_at } = self.phase else {
            return Ok(());
        };
        if now < stop_at
            || view.finish_events.len()
                >= nfs_world::session::MAX_RPC_QUEUE.saturating_sub(responses.len())
        {
            return Ok(());
        }
        let serial =
            crate::event_logic::call(players.objects(), self.camera, 0, 0, None, Arguments::None)?
                .serial;
        let mut section = returning::empty_section();
        section.deleted.push(ghost);
        players.remove_entities(&section.deleted)?;
        pending.push_back(section);
        for &(entity, event) in &view.finish_events {
            responses.push_back(HostRpc::Event(nfs_world::logic::Fire {
                target: nfs_world::logic::EntityRef {
                    ghost: self.camera,
                    entity,
                },
                event,
                player: None,
            }));
        }
        responses.push_back(HostRpc::SequenceStop(sequences::Stop {
            sequence: self.camera,
            serial,
        }));
        self.phase = Phase::Stopping { stop: None };
        tracing::info!(
            spot = %view.id,
            participant = self.participant,
            camera = self.camera,
            "collectible playback stop staged"
        );
        Ok(())
    }
}

impl PlayerListener {
    pub(in crate::net) fn observe_vista_publication(
        &mut self,
        host: &nfs_world::session::Host,
        now_ms: u64,
    ) {
        if let Some(playing) = &mut self.vista {
            playing.observe_sent(
                now_ms,
                |id| host.object_sent(id),
                host.rpc_progress().0,
                host.replication_progress().0,
            );
        }
    }

    /// Restore scene markers from the current committed profile, including on reconnect.
    pub(super) fn advance_vistas(&mut self, now_ms: u64) -> Result<(), Error> {
        if !self.pending_entries.is_empty() {
            return Ok(());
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
                    tracing::info!(spot=%view.id, "collectible playback acknowledgement timed out");
                    self.vista = None;
                }
            } else {
                active.advance(
                    view,
                    &mut self.players,
                    now_ms,
                    &mut self.pending,
                    &mut self.pending_rpcs,
                )?;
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
