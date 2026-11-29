// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use crate::graph::tests::{Memory, edge, local};
use nfs_frostbite::ebx::Value;

#[test]
fn phone_map_notification_belongs_to_the_selected_group_count() {
    let link = nfs_frostbite::name_hash(b"IntParticipantProperty");
    let mut memory = Memory::default();
    memory.put(
        "group",
        0,
        "SubWorldData",
        &[(
            "LinkConnections",
            Value::Array(vec![
                edge(local(4), link, local(1), 0),
                edge(local(5), link, local(2), 0),
                edge(local(6), link, local(2), 0),
                edge(local(7), link, local(3), 0),
                edge(local(4), 7, local(3), 0),
            ]),
        )],
    );
    for i in 1..=3 {
        memory.put("group", i, "IntParticipantPropertyEntityData", &[]);
    }
    for i in 4..=6 {
        memory.put(
            "group",
            i,
            "IntParticipantPropertyClientNotificationEntityData",
            &[],
        );
    }
    memory.put("group", 7, "IntParticipantPropertyAccessorEntityData", &[]);
    let mut graph = Graph::new(&mut memory);
    let count = |index| {
        let mut site = Site::root("group");
        site.key.1 = index;
        crate::graph::Endpoint { site, port: 0 }
    };
    assert_eq!(
        map_count_notification(&mut graph, &count(1)).unwrap(),
        count(4).site
    );
    assert!(map_count_notification(&mut graph, &count(2)).is_err());
    assert!(map_count_notification(&mut graph, &count(3)).is_err());
}
