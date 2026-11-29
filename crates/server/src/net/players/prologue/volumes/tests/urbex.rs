// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use crate::net::players::prologue::tests::{
    fixture_scene_roles, native_completion, send, send_all,
};
use crate::persistent::key;
use nfs_content::{
    collectibles::{Bounds, Kind, Placement},
    events::vista::View,
};
use nfs_services::collectibles::{Spot, complete};
use nfs_storage::{InventoryRepository, Timestamp};

fn urbex_spot(
    id: &str,
    volume: usize,
    accept: usize,
    photo_type: u16,
    bounds: Bounds,
) -> (View, Placement) {
    let mut view = fixture_view();
    view.kind = Kind::Urbex;
    view.id = id.into();
    view.volume = site(volume);
    view.accept = site(accept);
    view.launcher = site(accept + 1);
    view.photo.layout.asset.type_id = photo_type;
    for layout in [&mut view.mode, &mut view.camera, &mut view.photo.layout] {
        layout.catalog.push((photo_type.into(), 1));
    }
    view.duration_ms = 6_000;
    let mut spot = vista_placement(&view, bounds);
    spot.collected = site(accept + 2);
    spot.prompt = Some(site(accept + 3));
    spot.hud.channel = site(accept + 4);
    (view, spot)
}

#[test]
fn urbex_presents_both_panels_replays_each_placed_camera_and_restores_its_own_group() {
    let (repository, account, _) = crate::progression::tests::local();
    let tables = crate::progression::tests::tables();
    let inventory = nfs_world::items::InventoryCatalog::new([], vec![]).unwrap();
    // A previously collected Vista belongs to a separate HUD group.
    let vista = Spot {
        key: key("other_vista"),
        part: None,
    };
    assert!(complete(&repository, account, &inventory, vista, Timestamp(3)).unwrap());
    for (index, count, owned) in [(0, 0, false), (0, 1, true), (1, 1, false), (1, 2, true)] {
        let saved = repository.snapshot(account).unwrap();
        let (mut listener, participant, _) = at_drive_boundary();
        listener.advance_prologue().unwrap();
        send_all(&mut listener);
        listener.roles = Some(fixture_scene_roles(&listener));
        listener.progression = Some(Arc::new(
            crate::progression::Content::from_json(&crate::progression::tests::combined()).unwrap(),
        ));
        listener.persistent = Some(Arc::new(tables.view(&saved).unwrap()));
        install_collectible_total_scene(&mut listener);
        let (car, bounds) = car_outside_spot(&mut listener, participant);
        listener.world_cars.insert(car, (participant, true));
        let mut second = bounds;
        second.center[0] += 40.;
        let views = [
            urbex_spot("Urbex_A", 70, 80, 5, bounds),
            urbex_spot("Urbex_B", 71, 90, 6, second),
        ];
        let mut other = vista_placement(&fixture_view(), bounds);
        other.id = "other_vista".into();
        other.volume = site(72);
        other.hud.total.scene_key = 911;
        let volumes = &mut Arc::make_mut(listener.prologue.as_mut().unwrap()).volumes;
        for (view, spot) in &views {
            volumes.vista_views.push(view.clone());
            volumes.collectibles.push(spot.clone());
        }
        volumes.collectibles.push(other);
        // A post-intro driver keeps both spot subscriptions after entering free roam.
        // Let the normal world publisher reconcile this state before reporting a crossing.
        listener.world_volumes.wanted.insert(
            participant,
            Wanted {
                normal: true,
                activities: true,
                ..Wanted::default()
            },
        );
        drain(&mut listener);
        for (view, _) in &views {
            assert!(listener.world_volumes.member(participant, view.volume));
        }

        let (view, spot) = &views[index];
        let endpoint = |site: Site| {
            listener
                .players
                .objects()
                .scene_endpoint(site.scene_key, site.serializer)
                .unwrap()
        };
        let (scene, volume) = endpoint(spot.volume);
        let (target, accept) = endpoint(view.accept);
        let (other_target, other_accept) = endpoint(views[1 - index].0.accept);
        let prompt = endpoint(spot.prompt.unwrap());
        let channel = endpoint(spot.hud.channel);
        let marker = endpoint(spot.collected);
        listener.advance_vistas(listener.world_ms).unwrap();
        assert_eq!(listener.collected_markers.contains(&marker), owned);
        send_all(&mut listener);

        park_car(&mut listener, car, spot.bounds.center);
        assert!(send(
            &mut listener,
            1,
            47,
            crossing(scene, volume, participant, 2, 0).span()
        ));
        listener.advance_collectible_huds().unwrap();
        let records: Vec<_> = listener.pending.iter().flat_map(|s| &s.records).collect();
        let [total, hud] = records.as_slice() else {
            panic!("expected the Urbex total and the placed information panel");
        };
        assert!(
            matches!(&total.update, replication::Update::SubLevel { fields, .. }
            if fields[1] == Some(replication::sublevel::Update::I32Property(Some(2))))
        );
        assert_fixture_hud(hud, participant, channel, owned, count);
        let prompt_calls = |calls: Vec<HostRpc>| {
            calls
                .into_iter()
                .filter_map(|rpc| match rpc {
                    HostRpc::GameMode(c) if (c.target, c.selector) == prompt => Some(c.method),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(prompt_calls(send_all(&mut listener)), [0]);
        assert!(send(
            &mut listener,
            2,
            47,
            participant_event(other_target, other_accept, participant, 0).span()
        ));
        assert!(!send(
            &mut listener,
            3,
            47,
            participant_event(target, accept, car, 0).span()
        ));
        assert!(listener.vista.is_none());
        assert!(send(
            &mut listener,
            3,
            47,
            participant_event(target, accept, participant, 0).span()
        ));
        let active = listener.vista.as_ref().unwrap();
        assert_eq!(active.view, index);
        let camera = active.camera;
        assert_eq!(prompt_calls(send_all(&mut listener)), [1]);
        publish_vista(&mut listener);
        listener.advance_vistas(listener.world_ms + 3_500).unwrap();
        assert!(
            listener.pending.is_empty(),
            "the Vista photo timing leaked into Urbex"
        );
        play_to_stop(&mut listener, view);
        publish_vista_stop(&mut listener);
        assert!(listener.story_pending.is_empty());
        let done = |participant| {
            native_completion(nfs_world::sequences::Completed {
                sequence: camera,
                participant,
            })
        };
        assert!(!send(&mut listener, 4, 47, done(car).span()));
        assert!(send(&mut listener, 4, 47, done(participant).span()));
        assert_eq!(prompt_calls(send_all(&mut listener)), [0]);
        if owned {
            assert!(listener.take_story().is_none());
        } else {
            let job = listener.take_story().unwrap();
            let reward = Spot {
                key: key(&view.id.to_ascii_lowercase()),
                part: None,
            };
            assert_eq!(
                job.action,
                crate::net::items::story::Action::Collectible {
                    spot: reward,
                    message: None
                }
            );
            assert!(complete(&repository, account, &inventory, reward, Timestamp(4)).unwrap());
        }
        let after = repository.snapshot(account).unwrap();
        assert_eq!(after.generation, saved.generation + u64::from(!owned));
        assert_eq!(after.items, saved.items);
    }
}
