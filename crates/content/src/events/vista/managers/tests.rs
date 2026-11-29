// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use crate::graph::tests::{Memory, local, ptr};

fn scene() -> Vec<Node> {
    let mut source = Memory::default();
    source.put(
        "s",
        0,
        "SubWorldData",
        &[
            ("Flags", Value::UInt16(1)),
            ("Objects", Value::Array((1..=4).map(local).collect())),
        ],
    );
    source.put("s", 1, "ParticipantManagerEntityData", &[]);
    source.put("s", 2, "GameTimeEntityData", &[]);
    source.put("s", 3, "GameModeManagerEntityData", &[]);
    source.put(
        "s",
        4,
        "LogicPrefabReferenceObjectData",
        &[("Blueprint", ptr("p", 0))],
    );
    source.put(
        "p",
        0,
        "LogicPrefabBlueprint",
        &[
            ("Flags", Value::UInt16(1)),
            ("Objects", Value::Array(vec![local(1)])),
        ],
    );
    source.put("p", 1, "StateSequenceManagerEntityData", &[]);
    Graph::new(&mut source).read(Site::root("s")).unwrap()
}

fn endpoint(site: &Site) -> Result<(u32, usize), Error> {
    let index = match (site.key.0.as_str(), site.key.1) {
        ("s", 1..=3) => 2 * site.key.1,
        ("p", 1) => 11,
        _ => return Err(bad("unregistered test site")),
    };
    Ok((40, index))
}

fn view(kind: SpotKind) -> View {
    let spot = SceneEndpoint {
        scene_key: 50,
        serializer: 8,
    };
    let layout = |local_index, sub_id, kinds: &[Kind]| Layout {
        blueprint: format!("example/{local_index}"),
        asset: Asset {
            bundle: 1,
            type_id: 1,
            local_index,
        },
        catalog: vec![(1, 3)],
        bus_count: 1,
        sub_id,
        occurrence: 0,
        fields: kinds
            .iter()
            .enumerate()
            .map(|(object, &kind)| Field {
                kind,
                class: format!("{kind:?}"),
                asset: "example".into(),
                object,
                binding: (kind == Kind::RpcReference).then_some(Binding::Scene {
                    content_key: 50,
                    serializer: object,
                }),
                mirrors: None,
            })
            .collect(),
    };
    View {
        id: format!("{kind:?}_001"),
        kind,
        volume: spot,
        launcher: SceneEndpoint {
            serializer: 9,
            ..spot
        },
        accept: SceneEndpoint {
            serializer: 10,
            ..spot
        },
        mode: layout(0, 1, &[Kind::GameModeRoot, Kind::RpcReferences]),
        camera: layout(1, 2, &[Kind::SequenceRoot]),
        photo: Photo {
            layout: layout(2, 1, &[Kind::Root, Kind::RpcReference, Kind::RpcReference]),
            event_id: SceneEndpoint {
                serializer: 11,
                ..spot
            },
            hold_ms: 800,
        },
        managers: [(40, 4), (40, 6), (40, 2)],
        sequence_manager: (40, 11),
        state: 1,
        duration_ms: 1000,
        finish_events: vec![],
    }
}

#[test]
fn both_view_types_must_match_the_installed_typed_managers_and_their_buses() {
    let installed = Managers::from_nodes(&scene(), endpoint).unwrap();
    let views = [view(SpotKind::Vista), view(SpotKind::Urbex)];
    assert!(views.iter().all(View::valid));
    assert!(installed.validate(&views).is_ok());
    for index in 0..views.len() {
        let check = |change: fn(&mut View)| {
            let mut changed = views.clone();
            change(&mut changed[index]);
            assert!(changed[index].valid(), "the cached indices are in range");
            assert!(installed.validate(&changed).is_err());
        };
        check(|v| v.managers.swap(0, 2));
        check(|v| v.sequence_manager.0 = 50);
        check(|v| v.sequence_manager = v.managers[1]);
        check(|v| v.managers[1].1 = 5);
        check(|v| v.mode.sub_id = v.camera.sub_id);
        check(|v| v.camera.sub_id = v.mode.sub_id);
    }
}

#[test]
fn a_typed_manager_must_exist_as_a_serializer_of_the_installed_scene() {
    let mut nodes = scene();
    assert!(
        Managers::from_nodes(&nodes, |site| {
            if site.key.0 == "p" {
                return Err(bad("sequence manager has no serializer"));
            }
            endpoint(site)
        })
        .is_err()
    );
    nodes.retain(|n| n.object.class != "GameModeManagerEntityData");
    assert!(Managers::from_nodes(&nodes, endpoint).is_err());
}
