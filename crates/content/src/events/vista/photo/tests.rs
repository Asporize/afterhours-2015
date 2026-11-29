// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::*;
use crate::graph::tests::{Memory, edge, local};
use nfs_frostbite::ebx::Fields;

fn port(s: &str) -> u32 {
    nfs_frostbite::name_hash(s.as_bytes())
}
fn event(source: usize, output: &str, target: usize, input: &str) -> Value {
    let id = |s: &str| Value::Struct(Fields(vec![("Id".into(), Value::UInt32(port(s)))]));
    Value::Struct(Fields(vec![
        ("Source".into(), local(source)),
        ("SourceEvent".into(), id(output)),
        ("Target".into(), local(target)),
        ("TargetEvent".into(), id(input)),
    ]))
}
fn site(asset: &str, object: usize) -> Site {
    let mut site = Site::root(asset);
    site.key.1 = object;
    site
}
fn fixture(
    selection: i32,
    clock: &str,
    expected_id: &str,
    kind: SpotKind,
) -> Result<(Site, u64), Error> {
    let mut memory = Memory::default();
    memory.put(
        "a",
        0,
        "ParticipantLogicBlueprint",
        &[
            ("Objects", Value::Array((1..=8).map(local).collect())),
            (
                "PropertyConnections",
                Value::Array(vec![
                    edge(local(7), 11, local(3), port("Selected")),
                    edge(local(7), 12, local(4), port("EventId")),
                    edge(local(7), 12, local(8), port("EventId")),
                ]),
            ),
            (
                "EventConnections",
                Value::Array(vec![
                    event(1, "Init", 3, "In"),
                    event(1, "Init", 5, "In"),
                    event(3, "VistaScreenshot", 4, "TakeScreenshot"),
                    event(3, "UrbexScreenshot", 8, "TakeScreenshot"),
                    event(5, "Out", 2, "SetFalse"),
                    event(6, "Out", 2, "SetFalse"),
                ]),
            ),
        ],
    );
    memory.put("a", 1, "ParticipantLogicEntityData", &[]);
    memory.put("a", 2, "BoolEntityData", &[]);
    memory.put(
        "a",
        3,
        "SelectEventEntityData",
        &[(
            "Events",
            Value::Array(
                ["DonorCarScreenshot", "VistaScreenshot", "UrbexScreenshot"]
                    .into_iter()
                    .map(|s| Value::String(s.into()))
                    .collect(),
            ),
        )],
    );
    let subtype = |s: &str| Value::Enum {
        value: 0,
        name: Some(s.into()),
    };
    memory.put(
        "a",
        4,
        "ScreenshotTriggerEntityData",
        &[("ScreenshotType", subtype("ScreenshotType_CollectibleVista"))],
    );
    memory.put(
        "a",
        8,
        "ScreenshotTriggerEntityData",
        &[("ScreenshotType", subtype("ScreenshotType_CollectibleUrbex"))],
    );
    for (index, seconds, autostart) in [(5, 0.75, false), (6, 14., true)] {
        memory.put(
            "a",
            index,
            "DelayEntityData",
            &[
                ("Delay", Value::Float32(seconds)),
                ("AutoStart", Value::Bool(autostart)),
                ("TimeDeltaType", subtype(clock)),
            ],
        );
    }
    memory.put("a", 7, "LinkedSchematicChannelReferenceEntityData", &[]);
    memory.put(
        "b",
        0,
        "SubWorldData",
        &[(
            "PropertyConnections",
            Value::Array(vec![
                edge(local(2), port("Value"), local(1), 11),
                edge(local(4), UNSIGNED_CAST_OUTPUT, local(1), 12),
                edge(local(3), port("Out"), local(4), port("IntValue")),
                edge(local(5), STRING_HASH_OUTPUT, local(3), port("In")),
                edge(local(6), port("String"), local(5), port("String")),
            ]),
        )],
    );
    memory.put("b", 1, "LinkedSchematicChannelEntityData", &[]);
    memory.put(
        "b",
        2,
        "IntEntityData",
        &[("DefaultValue", Value::Int32(selection))],
    );
    memory.put("b", 3, "SyncedIntEntityData", &[]);
    memory.put("b", 4, "UnsignedPropertyCastEntityData", &[]);
    memory.put(
        "b",
        5,
        "StringHashEntityData",
        &[
            ("CalculateHashOnInit", Value::Bool(true)),
            ("CalculateHashOnChange", Value::Bool(false)),
        ],
    );
    memory.put(
        "b",
        6,
        "StringEntityData",
        &[("DefaultString", Value::String("View_A".into()))],
    );
    let mut graph = Graph::new(&mut memory);
    let nodes = graph.read(Site::root("a"))?;
    configuration(
        &mut graph,
        &nodes,
        &site("a", 1),
        &BTreeMap::from([(site("a", 7), site("b", 1))]),
        expected_id,
        kind,
    )
}
#[test]
fn placed_photo_checks_the_selected_event_and_uses_the_initialization_timer() {
    assert_eq!(
        fixture(1, "TimeDeltaType_World", "View_A", SpotKind::Vista).unwrap(),
        (site("b", 3), 750)
    );
    assert!(fixture(0, "TimeDeltaType_World", "View_A", SpotKind::Vista).is_err());
    assert!(fixture(1, "TimeDeltaType_None", "View_A", SpotKind::Vista).is_err());
    assert!(fixture(1, "TimeDeltaType_World", "View_B", SpotKind::Vista).is_err());
}

#[test]
fn placed_urbex_photo_requires_its_own_selector_and_trigger() {
    assert_eq!(
        fixture(2, "TimeDeltaType_World", "View_A", SpotKind::Urbex).unwrap(),
        (site("b", 3), 750)
    );
    assert!(fixture(1, "TimeDeltaType_World", "View_A", SpotKind::Urbex).is_err());
    assert!(fixture(2, "TimeDeltaType_World", "View_A", SpotKind::Vista).is_err());
    assert!(fixture(2, "TimeDeltaType_World", "View_A", SpotKind::Donor).is_err());
}
