// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The local HUD is spawned for a participant and bound to the placed spot's
//! scene channel. The shared total has its own synchronized scene property.
use crate::{
    Error,
    assets::AssetIndex,
    events::discovery::Endpoint,
    graph::{Graph, Node, Site, bad, scenes::SceneLookup},
    participant_logic::{Rules, bind, shape},
    scan::Assets,
    world::{StartupEntry, StartupKind},
};
use nfs_world::replication::entity::{Kind, creation::Asset};
use std::collections::BTreeMap;

const HUD_PREFABS: [&str; 2] = ["ui/hud/collectibleshud", "ui/hud/donutcollectibleshud"];
const SPAWNER: &str = "ParticipantLogicSpawnerSetControlledEntityData";
const TOTAL: u32 = 2_069_644_904;
const IN: u32 = 5_862_146;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Hud {
    pub asset: Asset,
    pub catalog: Vec<(u16, u16)>,
    pub sub_id: u32,
    pub bus_count: u16,
    pub fields: Vec<Kind>,
    pub channel: Endpoint,
    pub total: Endpoint,
}

pub(super) struct Registration {
    asset: Asset,
    catalog: Vec<(u16, u16)>,
}

pub(super) fn registrations(
    index: &mut AssetIndex,
    scene: &str,
    startup: &[StartupEntry],
    nodes: &[Node],
) -> Result<BTreeMap<String, Registration>, Error> {
    let mut registered = BTreeMap::new();
    for node in nodes
        .iter()
        .filter(|n| n.object.class == SPAWNER && HUD_PREFABS.contains(&n.site.key.0.as_str()))
    {
        let (name, root) =
            Graph::new(&mut index.assets).target_field(&node.site, "ParticipantLogicBlueprint")?;
        if root != 0 {
            return Err(bad("collectible HUD blueprint root"));
        }
        if registered.contains_key(&name) {
            continue;
        }
        let bundle = startup
            .iter()
            .position(|e| e.kind == StartupKind::SubLevel && e.name.eq_ignore_ascii_case(scene))
            .and_then(|i| u16::try_from(i + 1).ok())
            .ok_or_else(|| bad("collectible HUD bundle"))?;
        let asset = index.reference(scene, &name)?;
        let narrow = |n| u16::try_from(n).map_err(|_| bad("collectible HUD registry bound"));
        let catalog = index
            .catalog(scene)?
            .into_iter()
            .map(|(t, n)| Ok((narrow(t)?, narrow(n)?)))
            .collect::<Result<_, Error>>()?;
        registered.insert(
            name,
            Registration {
                asset: Asset {
                    bundle,
                    type_id: narrow(asset.class_id)?,
                    local_index: narrow(asset.local_index)?,
                },
                catalog,
            },
        );
    }
    Ok(registered)
}

pub(super) fn placed(
    graph: &mut Graph<Assets>,
    lookup: &mut SceneLookup<'_>,
    nodes: &[Node],
    volume: &Site,
    instance: &Site,
    rules: &Rules,
    registered: &BTreeMap<String, Registration>,
) -> Result<Hud, Error> {
    let mut matches = nodes.iter().filter(|n| {
        n.object.class == SPAWNER
            && HUD_PREFABS.contains(&n.site.key.0.as_str())
            && n.site.parents.split_last().is_some_and(|(frame, parents)| {
                frame.bus == volume.bus && parents == volume.parents
            })
    });
    let spawner = &matches
        .next()
        .ok_or_else(|| bad("missing placed collectible HUD"))?
        .site;
    if matches.next().is_some() {
        return Err(bad("ambiguous placed collectible HUD"));
    }
    let (name, _) = graph.target_field(spawner, "ParticipantLogicBlueprint")?;
    let reg = registered
        .get(&name)
        .ok_or_else(|| bad("unregistered collectible HUD"))?;
    let hud_nodes = graph.read(Site::root(&name))?;
    let (bus_count, shape) = shape(&hud_nodes, rules)?;
    let refs = graph.links(&shape[0].0, rules.root_channels)?;
    let targets = graph.links(spawner, rules.spawner_channels)?;
    let bound = bind(graph, &hud_nodes, refs, targets)?;
    if bound.len() != 1 {
        return Err(bad("collectible HUD channel count"));
    }
    let channel = bound
        .values()
        .next()
        .ok_or_else(|| bad("missing HUD channel"))?;
    let fields: Vec<_> = shape.into_iter().map(|(_, k)| k).collect();
    if fields.len() != 4
        || [
            Kind::Root,
            Kind::RpcReference,
            Kind::BoolProperty,
            Kind::I32Property,
        ]
        .iter()
        .any(|k| !fields.contains(k))
    {
        return Err(bad("collectible HUD fields"));
    }
    let total = graph.input(channel, TOTAL)?.site;
    let group = graph.input(&total, IN)?;
    if graph.object(&total)?.class != "SyncedIntEntityData"
        || graph.object(&group.site)?.class != "PersistentParticipantBoolGroupEntityData"
        || group.port != 144_257_352
    {
        return Err(bad("collectible HUD group total"));
    }
    // The spot registers in the same persistent group that drives the denominator.
    // The HUD numerator is the per-participant integer written by that group.
    let membership = graph.links(instance, (-1_133_766_799i32) as u32)?;
    let counted = graph.links(&group.site, (-1_320_848_144i32) as u32)?;
    if !matches!(membership.as_slice(), [member] if member.site == group.site && member.port == 0)
        || counted.len() != 1
        || counted != graph.links(channel, 1_605_129_694)?
    {
        return Err(bad("collectible HUD progress group"));
    }
    let endpoint = |(scene_key, serializer)| Endpoint {
        scene_key,
        serializer,
    };
    Ok(Hud {
        asset: reg.asset,
        catalog: reg.catalog.clone(),
        fields,
        bus_count,
        sub_id: lookup.embedded_bus(graph, spawner)?,
        channel: endpoint(lookup.endpoint(graph, channel)?),
        total: endpoint(lookup.endpoint(graph, &total)?),
    })
}
