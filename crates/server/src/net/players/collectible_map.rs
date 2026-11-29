// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The phone map reads one integer notification per collectible group, even
//! when the local participant is far from every spot.
use super::*;
use crate::persistent::Loaded;
use nfs_content::{collectibles::Placement, events::discovery::Endpoint};
use nfs_world::{game_mode::Arguments, participants::HostRpc};
use std::sync::{Arc, Weak};

#[derive(Clone, Copy, Default)]
pub(super) struct Group {
    pub(super) collected: u32,
    pub(super) total: u32,
}

#[derive(Default)]
pub(super) struct Counts {
    profile: Weak<Loaded>,
    groups: BTreeMap<Endpoint, Group>,
    /// Scene ghosts are allocated once in a world. A replacement scene or
    /// participant needs the current value even if the profile stayed the same.
    sent: BTreeMap<Endpoint, (u16, u16, u32)>,
}

impl Counts {
    pub(super) fn refresh(
        &mut self,
        loaded: &Arc<Loaded>,
        spots: &[Placement],
    ) -> &BTreeMap<Endpoint, Group> {
        let profile = Arc::downgrade(loaded);
        if !self.profile.ptr_eq(&profile) {
            self.groups.clear();
            for spot in spots {
                let group = self.groups.entry(spot.hud.map_count).or_default();
                let key = nfs_services::persistent::key(&spot.id.to_ascii_lowercase());
                group.collected += u32::from(activities::collected(loaded, key));
                group.total += 1;
            }
            self.profile = profile;
        }
        &self.groups
    }
}

impl PlayerListener {
    pub(super) fn advance_collectible_map_counts(&mut self) -> Result<(), replication::Error> {
        if !self.pending_entries.is_empty()
            || self.pending_rpcs.len() >= nfs_world::session::MAX_RPC_QUEUE
        {
            return Ok(());
        }
        let (Some(loaded), Some(content)) = (&self.persistent, &self.prologue) else {
            return Ok(());
        };
        let Some(participant) = self.players.player_participants().find(|&p| {
            self.players
                .owns_participant(HOST_SELECTOR as u8, self.persona, p)
                && self.entered(p)
        }) else {
            return Ok(());
        };
        let world = self.players.objects();
        let counts = &mut self.collectible_map;
        counts.refresh(loaded, &content.volumes.collectibles);
        for (&endpoint, group) in &counts.groups {
            if counts
                .sent
                .get(&endpoint)
                .is_some_and(|&(owner, scene, count)| {
                    owner == participant && count == group.collected && world.get(scene).is_some()
                })
            {
                continue;
            }
            let Some((scene, selector)) =
                world.scene_endpoint(endpoint.scene_key, endpoint.serializer)
            else {
                continue;
            };
            let call = crate::event_logic::call(
                world,
                scene,
                selector,
                0,
                None,
                Arguments::Word(group.collected),
            )?;
            self.pending_rpcs.push_back(HostRpc::GameMode(call));
            counts
                .sent
                .insert(endpoint, (participant, scene, group.collected));
            tracing::info!(
                participant,
                scene,
                selector,
                count = group.collected,
                total = group.total,
                "collectible map count staged"
            );
            if self.pending_rpcs.len() >= nfs_world::session::MAX_RPC_QUEUE {
                break;
            }
        }
        Ok(())
    }
}
