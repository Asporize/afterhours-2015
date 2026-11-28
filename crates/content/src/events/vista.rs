// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::{intro::unique, *};
use crate::events::discovery::Endpoint as SceneEndpoint;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct View {
    pub id: String,
    pub volume: SceneEndpoint,
    pub launcher: SceneEndpoint,
    pub accept: SceneEndpoint,
    pub mode: Layout,
    pub camera: Layout,
    pub managers: [(u32, usize); 3],
    pub sequence_manager: (u32, usize),
    pub state: usize,
    pub duration_ms: u64,
    pub finish_events: Vec<(u32, u32)>,
}

impl AssetIndex {
    /// Bind the camera through the sequence table of this placed launcher.
    pub fn vista_view(&mut self, spot: &crate::collectibles::Placement) -> Result<View, Error> {
        let rules = self.identity.participant_logic.clone();
        let sequences = self.identity.sequences.clone();
        let scene_rules = self.identity.scenes.clone();
        let startup = self.startup_entries(&scene_rules.level)?;
        let (ordinal, scene) = startup
            .iter()
            .enumerate()
            .find(|(_, e)| {
                e.kind == StartupKind::SubLevel
                    && crate::assets::scene_key(&e.name) == spot.launcher.scene_key
            })
            .ok_or_else(|| bad("vista registry"))?;
        let bundle = u16::try_from(ordinal + 1).map_err(|_| bad("vista bundle"))?;
        let mut graph = Graph::new(&mut self.assets);
        let mut scenes = SceneLookup {
            roots: scene_roots(&mut graph, &scene_rules.level, &startup)?,
            rules: &scene_rules,
            endpoints: Default::default(),
            loaded: Default::default(),
        };
        let nodes = graph.read(scenes.roots[&scene.name.to_lowercase()].clone())?;
        let launcher = nodes
            .iter()
            .filter(|n| n.object.class == LAUNCHER)
            .find(|n| {
                scenes.endpoint(&mut graph, &n.site).ok()
                    == Some((spot.launcher.scene_key, spot.launcher.serializer))
            })
            .ok_or_else(|| bad("vista launcher"))?;
        let accept = sibling(&nodes, "LocalParticipantEventEntityData", &launcher.site)?;
        let (scene_key, serializer) = scenes.endpoint(&mut graph, &accept.site)?;
        let accept = SceneEndpoint {
            scene_key,
            serializer,
        };
        let managers = graph.read(scenes.roots[&sequences.manager_scene].clone())?;
        let mut roots = [(0, 0); 3];
        for (slot, class) in MANAGER_CLASSES.iter().enumerate() {
            roots[slot] = scenes.endpoint(&mut graph, unique(&managers, class)?)?;
        }
        let sequence_manager = unique(&managers, "StateSequenceManagerEntityData")?;
        let camera_bus = embedded_bus(&managers, sequence_manager)?;
        let sequence_manager = scenes.endpoint(&mut graph, sequence_manager)?;
        let mode_bus = embedded_bus(&managers, unique(&managers, MANAGER_CLASSES[1])?)?;
        let mode_name = graph.target_field(&launcher.site, "GameMode")?.0;
        let mode_nodes = graph.read(Site::root(&mode_name))?;
        let (mode_buses, mode_fields) = fields(&mode_nodes, &rules, "GameModeEntityData")?;
        let refs = |fields: &[FieldSite]| {
            fields
                .iter()
                .filter(|(_, _, k)| *k == Kind::RpcReference)
                .map(|(s, c, _)| (s.clone(), c.clone()))
                .collect::<Vec<_>>()
        };
        let mode_refs = refs(&mode_fields);
        let targets = intro::links(
            &mut graph,
            &launcher.site,
            rules.spawner_channels,
            &Default::default(),
            &mut Default::default(),
        )?;
        let bound = bind_targets(&mut graph, &mode_refs, &mode_fields[0].0, &rules, &targets)?;
        let mut bindings = BTreeMap::new();
        let mut camera_name = None;
        for ((site, class), target) in mode_refs.iter().zip(bound) {
            let (content_key, serializer) = scenes.endpoint(&mut graph, &target)?;
            bindings.insert(
                site.clone(),
                Binding::Scene {
                    content_key,
                    serializer,
                },
            );
            if class == "StateSequenceChannelReferenceEntityData" {
                let table = graph.object(&target)?;
                let [row] = table
                    .fields
                    .get("Sequences")
                    .and_then(Value::as_array)
                    .ok_or_else(|| bad("vista sequence table"))?
                else {
                    return Err(bad("vista sequence count"));
                };
                let pointer = row
                    .as_fields()
                    .and_then(|f| f.get("Sequence"))
                    .and_then(Value::as_pointer)
                    .ok_or_else(|| bad("vista sequence reference"))?;
                camera_name = graph.source.target(&target.key.0, pointer)?.map(|p| p.0);
            }
        }
        let camera_name = camera_name.ok_or_else(|| bad("vista camera missing"))?;
        let camera_nodes = graph.read(Site::root(&camera_name))?;
        let (camera_buses, camera_fields) =
            crate::sequences::authored::shape(&camera_nodes, &sequences)?;
        let spawner = unique(
            &mode_nodes,
            "ParticipantSequenceSpawnerGameModeStateEntityData",
        )?;
        let state = mode_fields
            .iter()
            .position(|(s, _, _)| s == spawner)
            .ok_or_else(|| bad("vista state serializer"))?;
        let camera_refs = refs(&camera_fields);
        let targets = bind(
            &mut graph,
            &camera_refs,
            &camera_fields[0].0,
            spawner,
            &rules,
        )?;
        let mut camera_bindings = BTreeMap::new();
        for ((site, _), target) in camera_refs.iter().zip(targets) {
            let serializer = mode_fields
                .iter()
                .position(|(s, _, _)| *s == target)
                .ok_or_else(|| bad("vista camera mode binding"))?;
            camera_bindings.insert(site.clone(), Binding::GameMode { serializer });
        }
        let delay = graph.object(unique(&camera_nodes, "DelayEntityData")?)?;
        let Some(Value::Float32(seconds)) = delay.fields.get("Delay") else {
            return Err(bad("vista duration"));
        };
        if !(0.1..=120.).contains(seconds) {
            return Err(bad("vista duration range"));
        }
        let duration_ms = (seconds * 1000.).round() as u64;
        let catalog = self.catalog(&scene.name)?;
        let mut layout = |name: String,
                          bus_count,
                          sub_id,
                          fields: Vec<FieldSite>,
                          bindings: BTreeMap<Site, Binding>|
         -> Result<Layout, Error> {
            let r = self.reference(&scene.name, &name)?;
            Ok(Layout {
                asset: Asset {
                    bundle,
                    type_id: u16::try_from(r.class_id).map_err(|_| bad("vista class"))?,
                    local_index: u16::try_from(r.local_index).map_err(|_| bad("vista ordinal"))?,
                },
                blueprint: name,
                catalog: catalog.clone(),
                bus_count,
                sub_id,
                occurrence: 0,
                fields: fields
                    .into_iter()
                    .map(|(s, class, kind)| Field {
                        binding: bindings.get(&s).copied(),
                        kind,
                        class,
                        object: s.key.1,
                        asset: s.key.0,
                        mirrors: None,
                    })
                    .collect(),
            })
        };
        let mode = layout(mode_name, mode_buses, mode_bus, mode_fields, bindings)?;
        let camera = layout(
            camera_name,
            camera_buses,
            camera_bus,
            camera_fields,
            camera_bindings,
        )?;
        let finish_events = self
            .network_events(&camera.blueprint)?
            .into_iter()
            .filter(|e| {
                e.source.class == "DelayEntityData"
                    && e.delivery == crate::logic_events::Delivery::Client
            })
            .map(|e| (e.bus, e.ordinal))
            .collect();
        Ok(View {
            id: spot.id.clone(),
            volume: spot.volume,
            launcher: spot.launcher,
            accept,
            mode,
            camera,
            managers: roots,
            sequence_manager,
            state,
            duration_ms,
            finish_events,
        })
    }
}
