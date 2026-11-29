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
    Error, Record, Update,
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
    prompt: Option<Endpoint>,
    rearm_prompt: bool,
    progress: Progress,
    profile: std::sync::Weak<crate::persistent::Loaded>,
}

impl Active {
    pub(super) fn offers(&self, spot: &nfs_content::collectibles::Placement) -> bool {
        self.volume == spot.volume && self.prompt.is_some() && self.prompt == spot.prompt
    }
}

fn spawn(
    players: &mut Players,
    hud: &Hud,
    participant: u16,
    progress: Progress,
    total: i32,
) -> Result<(u16, Vec<Record>), Error> {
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
    let mut records = Vec::with_capacity(2);
    records.extend(players.change(group, Update::SubLevel { profile, fields })?);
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
    records.push(record);
    Ok((ghost, records))
}

fn update_progress(
    players: &mut Players,
    hud: &Hud,
    ghost: u16,
    progress: Progress,
) -> Result<Option<Record>, Error> {
    let object = players.objects().get(ghost).ok_or(Error::UnknownObject)?;
    let Update::Entity { binding, .. } = &object.current else {
        return Err(Error::TypeMismatch);
    };
    let fields = hud
        .fields
        .iter()
        .map(|kind| match kind {
            Kind::BoolProperty => Some(entity::Update::BoolProperty(Some(progress.collected))),
            Kind::I32Property => Some(entity::Update::I32Property(Some(progress.count))),
            _ => None,
        })
        .collect();
    let update = Update::Entity {
        binding: binding.clone(),
        fields,
    };
    players.change(ghost, update)
}

impl PlayerListener {
    /// The client can consume the pickup prompt even when the inbox has no room.
    pub(in crate::net) fn retry_donor_prompt(&mut self, participant: u16, key: u32) {
        let Some(hud) = self.collectible_huds.get_mut(&participant) else {
            return;
        };
        let Some(content) = &self.prologue else {
            return;
        };
        let spots = &content.volumes.collectibles;
        let Ok(index) = spots.binary_search_by_key(&hud.volume, |s| s.volume) else {
            return;
        };
        let spot = &spots[index];
        if spot.donor.is_some()
            && crate::persistent::key(&spot.id.to_ascii_lowercase()) == key
            && hud.offers(spot)
        {
            hud.rearm_prompt = true;
        }
    }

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
                let hide = live
                    .prompt
                    .filter(|p| {
                        self.players
                            .objects()
                            .scene_endpoint(p.scene_key, p.serializer)
                            .is_some()
                    })
                    .map(|p| activities::prompt_call(&self.players, p, false))
                    .transpose()?;
                let mut section = returning::empty_section();
                if self.players.objects().get(live.ghost).is_some() {
                    self.players.remove_entities(&[live.ghost])?;
                    section.deleted.push(live.ghost);
                    self.pending.push_back(section);
                }
                self.collectible_huds.remove(&participant);
                if let Some(call) = hide {
                    self.queue_entries([(returning::empty_section(), vec![call])]);
                }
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
            let collected = self.spot_collected(&spot.id);
            let prompt = spot.prompt.filter(|_| {
                (spot.donor.is_none() || !collected)
                    && !self
                        .vista
                        .as_ref()
                        .is_some_and(|v| v.participant == participant)
            });
            let live = self.collectible_huds.get(&participant);
            let previous = live.and_then(|hud| hud.prompt);
            let rearm = live.is_some_and(|hud| hud.rearm_prompt) && prompt.is_some();
            if !rearm
                && live.is_some_and(|hud| hud.profile.ptr_eq(&profile) && hud.prompt == prompt)
            {
                continue;
            }
            let group = self
                .collectible_map
                .refresh(loaded, spots)
                .get(&spot.hud.map_count)
                .ok_or(Error::Shape)?;
            let count = group.collected as i32;
            let total = group.total as i32;
            let progress = Progress { collected, count };
            if let Some(live) = self.collectible_huds.get_mut(&participant)
                && progress == live.progress
                && previous == prompt
                && !rearm
            {
                live.profile = profile;
                continue;
            }
            let mut players = self.players.clone();
            let (ghost, records) = match self.collectible_huds.get(&participant) {
                Some(live) => {
                    let record = update_progress(&mut players, &spot.hud, live.ghost, progress)?;
                    (live.ghost, record.into_iter().collect())
                }
                None => spawn(&mut players, &spot.hud, participant, progress, total)?,
            };
            let sections = split_scenes(records, nfs_world::session::MAX_REPLICATION_FRAME_BITS)?;
            if sections.len() > MAX_PENDING - self.pending.len() {
                return Ok(());
            }
            // The entry follows the panel through the same replication FIFO, even
            // when creation and prompt cannot fit together in one packet.
            if (prompt != previous || rearm)
                && let Some(endpoint) = prompt.or(previous)
            {
                let call = activities::prompt_call(&players, endpoint, prompt.is_some())?;
                self.queue_entries([(returning::empty_section(), vec![call])]);
            }
            self.players = players;
            self.pending.extend(sections);
            self.collectible_huds.insert(
                participant,
                Active {
                    volume: spot.volume,
                    ghost,
                    prompt,
                    rearm_prompt: false,
                    progress,
                    profile,
                },
            );
            tracing::info!(participant, spot=%spot.id, collected=progress.collected, count, total, button=prompt.is_some(), "collectible HUD staged");
            break;
        }
        Ok(())
    }
}
