// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Vista completion starts a client-owned screenshot trigger. Its authored
//! hold begins when the creation leaves the host's replication queue.
use super::*;
use nfs_world::replication::{Update, sublevel};

#[derive(Clone, Debug)]
enum Lifetime {
    WaitingForCreation { hold_ms: u64 },
    VisibleUntil(u64),
}

#[derive(Clone, Debug, Default)]
pub(in crate::net::players) struct Photos(BTreeMap<u16, Lifetime>);

impl Photos {
    pub(in crate::net::players) fn has_capacity(&self) -> bool {
        self.0.len() < MAX_PENDING
    }

    /// The caller stages the photo, its identity property and any collection
    /// credit in the same frame transaction. A replay only needs the photo.
    pub(in crate::net::players) fn capture(
        &mut self,
        players: &mut Players,
        view: &View,
        participant: u16,
        key: u32,
    ) -> Result<Vec<Section>, Error> {
        if !self.has_capacity() {
            return Err(Error::Bound);
        }
        let photo = &view.photo;
        let scene = players
            .objects()
            .scene(photo.event_id.scene_key)
            .ok_or(Error::UnknownObject)?;
        let object = players.objects().get(scene).ok_or(Error::UnknownObject)?;
        let Update::SubLevel { profile, .. } = &object.current else {
            return Err(Error::TypeMismatch);
        };
        let mut fields = vec![None; profile.kinds().len()];
        *fields
            .get_mut(photo.event_id.serializer)
            .ok_or(Error::Bound)? = Some(sublevel::Update::I32Property(Some(key as i32)));
        let update = Update::SubLevel {
            profile: profile.clone(),
            fields,
        };
        let mut records: Vec<_> = players.change(scene, update)?.into_iter().collect();
        let codec = view.blueprints()?.2;
        let creation = crate::event_logic::logic_creation(
            &photo.layout,
            scene,
            participant,
            |binding| match binding {
                Binding::Scene {
                    content_key,
                    serializer,
                } => players
                    .objects()
                    .scene_endpoint(content_key, serializer)
                    .ok_or(Error::UnknownObject),
                _ => Err(Error::TypeMismatch),
            },
            &|_, _| None,
        )?;
        let record = players
            .spawn_entities(vec![creation], &codec)?
            .pop()
            .ok_or(Error::Shape)?;
        let ghost = record.id;
        records.push(record);
        let sections = split_scenes(records, nfs_world::session::MAX_REPLICATION_FRAME_BITS)?;
        self.0.insert(
            ghost,
            Lifetime::WaitingForCreation {
                hold_ms: photo.hold_ms,
            },
        );
        Ok(sections)
    }

    pub(in crate::net::players) fn observe(&mut self, now_ms: u64, sent: impl Fn(u16) -> bool) {
        for (&ghost, life) in &mut self.0 {
            if let Lifetime::WaitingForCreation { hold_ms } = *life
                && sent(ghost)
            {
                *life = Lifetime::VisibleUntil(now_ms.saturating_add(hold_ms));
            }
        }
    }

    pub(super) fn retire_due(
        &mut self,
        players: &mut Players,
        now_ms: u64,
    ) -> Result<Option<Section>, Error> {
        let deleted: Vec<_> = self
            .0
            .iter()
            .filter_map(|(&ghost, life)| {
                matches!(life, Lifetime::VisibleUntil(deadline) if *deadline <= now_ms)
                    .then_some(ghost)
            })
            .collect();
        if deleted.is_empty() {
            return Ok(None);
        }
        players.remove_entities(&deleted)?;
        for ghost in &deleted {
            self.0.remove(ghost);
        }
        let mut section = returning::empty_section();
        section.deleted = deleted;
        Ok(Some(section))
    }
}

impl PlayerListener {
    pub(in crate::net) fn observe_vista_photos(
        &mut self,
        host: &nfs_world::session::Host,
        now_ms: u64,
    ) {
        self.vista_photos
            .observe(now_ms, |ghost| host.object_sent(ghost));
    }
}
