// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The placed Vista or Urbex photograph fires on the client when its creation arrives.
use super::*;
use nfs_world::replication::{Update, sublevel};

pub(super) fn capture(
    players: &mut Players,
    view: &View,
    participant: u16,
) -> Result<(u16, Vec<Section>), Error> {
    let key = nfs_services::persistent::key(&view.id.to_ascii_lowercase());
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
    Ok((ghost, sections))
}
