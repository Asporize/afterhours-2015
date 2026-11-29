// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use crate::net::players::prologue::tests::send_all;
use crate::persistent::key;
use nfs_world::game_mode::Arguments;
use std::collections::BTreeMap;

fn published_counts(listener: &mut PlayerListener) -> BTreeMap<(u16, u16), u32> {
    listener.advance_collectible_map_counts().unwrap();
    let mut counts = BTreeMap::new();
    for call in send_all(listener) {
        let HostRpc::GameMode(call) = call else {
            panic!("expected a map count notification");
        };
        let Arguments::Word(count) = call.arguments else {
            panic!("expected an integer count");
        };
        assert_eq!((call.method, call.reference), (0, None));
        assert!(counts.insert((call.target, call.selector), count).is_none());
    }
    counts
}

#[test]
fn map_restores_each_group_away_from_spots_and_publishes_only_changed_counts() {
    let (mut listener, _, queue_filler) = at_drive_boundary();
    send_all(&mut listener);
    let groups = [
        (910, "Vista_A"),
        (911, "DonorCar_A"),
        (912, "Donut_A"),
        (913, "Urbex_A"),
        (913, "Urbex_B"),
    ];
    let placements = &mut Arc::make_mut(listener.prologue.as_mut().unwrap())
        .volumes
        .collectibles;
    let base = vista_placement(&fixture_view(), test_bounds([10., 20., 30.]));
    for (index, (scene_key, id)) in groups.into_iter().enumerate() {
        let mut spot = base.clone();
        spot.id = id.into();
        spot.volume = site(70 + index);
        spot.hud = fixture_hud_group(scene_key);
        placements.push(spot);
    }
    let (_, _, mut snapshot) = crate::progression::tests::local();
    let tables = crate::progression::tests::tables();
    let mut save = |listener: &mut PlayerListener, id: &str| {
        snapshot
            .tables
            .get_mut(&key("CollectiblesTable"))
            .unwrap()
            .rows
            .entry(key(id).into())
            .or_default()
            .insert(key("Collected"), nfs_storage::tables::Value::Int(1));
        listener.persistent = Some(Arc::new(tables.view(&snapshot).unwrap()));
    };
    save(&mut listener, "vista_a");
    save(&mut listener, "urbex_a");
    for (scene_key, ghost) in [(910, 300), (911, 301), (913, 303)] {
        install_collectible_group_scene(&mut listener, scene_key, ghost);
    }
    let endpoint = |listener: &PlayerListener, scene_key| {
        listener
            .players
            .objects()
            .scene_endpoint(scene_key, 2)
            .unwrap()
    };
    let vista = endpoint(&listener, 910);
    let donor = endpoint(&listener, 911);
    let urbex = endpoint(&listener, 913);
    assert!(listener.activity_inside.is_empty());

    listener
        .pending_rpcs
        .resize(nfs_world::session::MAX_RPC_QUEUE, queue_filler);
    listener.advance_collectible_map_counts().unwrap();
    assert_eq!(
        listener.pending_rpcs.len(),
        nfs_world::session::MAX_RPC_QUEUE
    );
    assert!(
        listener
            .pending_rpcs
            .iter()
            .all(|&call| call == queue_filler)
    );
    listener.pending_rpcs.clear();
    assert_eq!(
        published_counts(&mut listener),
        BTreeMap::from([(vista, 1), (donor, 0), (urbex, 1)])
    );
    assert!(published_counts(&mut listener).is_empty());

    install_collectible_group_scene(&mut listener, 912, 302);
    let donut = endpoint(&listener, 912);
    assert_eq!(
        published_counts(&mut listener),
        BTreeMap::from([(donut, 0)])
    );
    save(&mut listener, "urbex_b");
    assert_eq!(
        published_counts(&mut listener),
        BTreeMap::from([(urbex, 2)])
    );
    save(&mut listener, "urbex_b");
    assert!(published_counts(&mut listener).is_empty());
}
