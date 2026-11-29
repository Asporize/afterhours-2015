// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Per-participant presentation for a placed collectible. Only committed profile
//! rows feed the two synchronized HUD values. The client owns text and rendering.
use super::*;
use crate::event_logic::{Value, logic_creation_fields};
use nfs_content::{
    collectibles::Hud,
    events::{Binding, discovery::Endpoint},
};
use nfs_world::replication::{
    Error, Update,
    entity::{
        self, Kind,
        creation::{Catalog, Content},
    },
    sublevel,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Progress {
    collected: bool,
    count: i32,
}

#[derive(Clone, Debug)]
pub(super) struct Active {
    volume: Endpoint,
    ghost: u16,
    progress: Progress,
    profile: std::sync::Weak<crate::persistent::Loaded>,
}

fn spawn(
    players: &mut Players,
    hud: &Hud,
    participant: u16,
    progress: Progress,
    total: i32,
) -> Result<(u16, Section), Error> {
    let scene = players
        .objects()
        .scene(hud.channel.scene_key)
        .ok_or(Error::UnknownObject)?;
    let group = players
        .objects()
        .scene(hud.total.scene_key)
        .ok_or(Error::UnknownObject)?;
    let Update::SubLevel { profile, .. } = &players
        .objects()
        .get(group)
        .ok_or(Error::UnknownObject)?
        .current
    else {
        return Err(Error::TypeMismatch);
    };
    let profile = profile.clone();
    let mut fields = vec![None; profile.kinds().len()];
    *fields.get_mut(hud.total.serializer).ok_or(Error::Bound)? =
        Some(sublevel::Update::I32Property(Some(total)));
    let mut section = returning::empty_section();
    section
        .records
        .extend(players.change(group, Update::SubLevel { profile, fields })?);
    let codec = Content::new(
        vec![Catalog::new(hud.asset.bundle, &hud.catalog)?],
        vec![(hud.asset, entity::Profile::new(&hud.fields)?)],
    )?;
    let fields = hud.fields.iter().map(|&kind| {
        let value = match kind {
            Kind::BoolProperty => Some(Value::Bool(progress.collected)),
            Kind::I32Property => Some(Value::Int(progress.count)),
            _ => None,
        };
        let binding = (kind == Kind::RpcReference).then_some(Binding::Scene {
            content_key: hud.channel.scene_key,
            serializer: hud.channel.serializer,
        });
        (kind, binding, value)
    });
    let creation = logic_creation_fields(
        hud.asset,
        (hud.sub_id, hud.bus_count),
        scene,
        participant,
        fields,
        |_| {
            players
                .objects()
                .scene_endpoint(hud.channel.scene_key, hud.channel.serializer)
                .ok_or(Error::UnknownObject)
        },
    )?;
    let record = players
        .spawn_entities(vec![creation], &codec)?
        .pop()
        .ok_or(Error::Shape)?;
    let ghost = record.id;
    section.records.push(record);
    Ok((ghost, section))
}

impl PlayerListener {
    pub(super) fn advance_collectible_huds(&mut self) -> Result<(), Error> {
        if !self.pending_entries.is_empty()
            || self.pending.len() >= MAX_PENDING
            || self.session_backlog >= MAX_PENDING
        {
            return Ok(());
        }
        let Some(content) = self.prologue.clone() else {
            return Ok(());
        };
        let spots = &content.volumes.collectibles;
        let mut wanted = BTreeMap::new();
        for (&(participant, volume), presence) in &self.activity_inside {
            if !presence.inside || !self.world_volumes.member(participant, volume) {
                continue;
            }
            if let Ok(i) = spots.binary_search_by_key(&volume, |s| s.volume)
                && Self::at_collectible(
                    &self.players,
                    &self.world_cars,
                    self.persona,
                    participant,
                    &spots[i].bounds,
                )
            {
                // One presentation context per local participant; an ambiguous overlap has no single title.
                wanted
                    .entry(participant)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(i));
            }
        }
        for (&participant, live) in &self.collectible_huds {
            if wanted
                .get(&participant)
                .copied()
                .flatten()
                .is_none_or(|i| spots[i].volume != live.volume)
            {
                let mut section = returning::empty_section();
                if self.players.objects().get(live.ghost).is_some() {
                    self.players.remove_entities(&[live.ghost])?;
                    section.deleted.push(live.ghost);
                    self.pending.push_back(section);
                }
                self.collectible_huds.remove(&participant);
                return Ok(());
            }
        }
        for (participant, index) in wanted {
            let Some(index) = index else {
                continue;
            };
            let spot = &spots[index];
            let Some(loaded) = &self.persistent else {
                continue;
            };
            let profile = std::sync::Arc::downgrade(loaded);
            if self
                .collectible_huds
                .get(&participant)
                .is_some_and(|hud| hud.profile.ptr_eq(&profile))
            {
                continue;
            }
            let mut total = 0;
            let mut count = 0;
            for member in spots.iter().filter(|s| s.hud.total == spot.hud.total) {
                total += 1;
                count += i32::from(self.spot_collected(&member.id));
            }
            let progress = Progress {
                collected: self.spot_collected(&spot.id),
                count,
            };
            if let Some(live) = self.collectible_huds.get_mut(&participant) {
                if progress == live.progress {
                    live.profile = profile;
                    continue;
                }
                let object = self
                    .players
                    .objects()
                    .get(live.ghost)
                    .ok_or(Error::UnknownObject)?;
                let Update::Entity { binding, .. } = &object.current else {
                    return Err(Error::TypeMismatch);
                };
                let fields = spot
                    .hud
                    .fields
                    .iter()
                    .map(|kind| match kind {
                        Kind::BoolProperty => {
                            Some(entity::Update::BoolProperty(Some(progress.collected)))
                        }
                        Kind::I32Property => Some(entity::Update::I32Property(Some(count))),
                        _ => None,
                    })
                    .collect();
                let update = Update::Entity {
                    binding: binding.clone(),
                    fields,
                };
                if let Some(record) = self.players.change(live.ghost, update)? {
                    let mut section = returning::empty_section();
                    section.records.push(record);
                    self.pending.push_back(section);
                }
                live.progress = progress;
                live.profile = profile;
            } else {
                let mut players = self.players.clone();
                let (ghost, section) =
                    spawn(&mut players, &spot.hud, participant, progress, total)?;
                self.players = players;
                self.pending.push_back(section);
                self.collectible_huds.insert(
                    participant,
                    Active {
                        volume: spot.volume,
                        ghost,
                        progress,
                        profile,
                    },
                );
            }
            tracing::info!(participant, spot=%spot.id, collected=progress.collected, count, total, "collectible HUD staged");
            break;
        }
        Ok(())
    }
}
