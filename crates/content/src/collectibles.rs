// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Supported spot identities and donor rewards from the installed menu roster.
use crate::{Error, assets::AssetIndex};
use nfs_frostbite::ebx::{Pointer, Value};
use nfs_services::collectibles::Spot;
use std::collections::BTreeMap;

mod hud;
pub use hud::Hud;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Donut,
    Vista,
    Donor,
    Urbex,
}

impl Kind {
    pub(crate) fn from_prefab(name: &str) -> Option<Self> {
        match name {
            "gameplay/collectibles/vistaprefab" => Some(Self::Vista),
            "gameplay/collectibles/urbexprefab" => Some(Self::Urbex),
            "gameplay/collectibles/donutprefab" => Some(Self::Donut),
            "gameplay/collectibles/donorcarprefab" => Some(Self::Donor),
            _ => None,
        }
    }

    pub fn is_view(self) -> bool {
        matches!(self, Self::Vista | Self::Urbex)
    }
}

impl AssetIndex {
    pub fn collectible_spots(&mut self) -> Result<BTreeMap<String, Spot>, Error> {
        Ok(self
            .collectible_roster()?
            .into_iter()
            .map(|(id, (_, spot))| (id, spot))
            .collect())
    }

    pub fn collectible_roster(&mut self) -> Result<BTreeMap<String, (Kind, Spot)>, Error> {
        let asset = "gameplay/gamemetadata/collectibles";
        let invalid = || Error::Content("invalid collectible metadata".into());
        let objects = self.assets.objects(asset)?;
        let rows = objects
            .first()
            .filter(|o| o.class == "CollectibleMetaDataCollection")
            .and_then(|o| o.fields.get("Collectibles"))
            .and_then(Value::as_array)
            .filter(|rows| !rows.is_empty() && rows.len() <= 1024)
            .ok_or_else(invalid)?;
        let mut roster = BTreeMap::new();
        let mut keys = std::collections::BTreeSet::new();
        for row in rows {
            let Some(Pointer::Internal(index)) = row.as_pointer() else {
                return Err(invalid());
            };
            let entry = objects
                .get(index)
                .filter(|o| o.class == "CollectibleMetaData")
                .ok_or_else(invalid)?;
            let text = |key| {
                entry
                    .fields
                    .get(key)
                    .and_then(Value::as_str)
                    .ok_or_else(invalid)
            };
            let id = text("Id")?;
            if id.is_empty() || !id.is_ascii() || id.len() > 128 {
                return Err(invalid());
            }
            let key = nfs_frostbite::name_hash(id.to_ascii_lowercase().as_bytes());
            if !keys.insert(key) {
                return Err(invalid());
            }
            let award = entry.fields.get("AwardedItem").and_then(Value::as_pointer);
            let (kind, part) = match (text("CollectibleType")?, award) {
                ("ID_COLLECTIBLE_DRIFTSPOT", Some(Pointer::Null)) => (Kind::Donut, None),
                ("ID_COLLECTIBLES_VISTA", Some(Pointer::Null)) => (Kind::Vista, None),
                ("ID_COLLECTIBLES_URBEX", Some(Pointer::Null)) => (Kind::Urbex, None),
                ("ID_COLLECTIBLES_DONORCAR", Some(Pointer::Import { instance, .. })) => {
                    (Kind::Donor, Some(instance))
                }
                (
                    "ID_COLLECTIBLE_DRIFTSPOT"
                    | "ID_COLLECTIBLES_VISTA"
                    | "ID_COLLECTIBLES_URBEX"
                    | "ID_COLLECTIBLES_DONORCAR",
                    _,
                ) => return Err(invalid()),
                _ => continue,
            };
            roster.insert(id.to_owned(), (kind, Spot { key, part }));
        }
        Ok(roster)
    }
}

/// Resolve the key input of each *placed* spot prefab across its world-part and
/// subworld interfaces. Asset file numbering does not identify a placed donor.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Placement {
    pub id: String,
    pub volume: crate::events::discovery::Endpoint,
    pub donor: Option<Donor>,
    /// Query installed on the participant logic spawned by this spot's game mode.
    pub donut: Option<nfs_world::scoring::donut::Configuration>,
    pub bounds: Bounds,
    pub hud: Hud,
    /// Set membership controlling the local interaction prompt.
    pub prompt: Option<crate::events::discovery::Endpoint>,
    /// Local participant event belonging to this placed interactive spot.
    pub accept: Option<crate::events::discovery::Endpoint>,
    pub collected: crate::events::discovery::Endpoint,
    pub launcher: crate::events::discovery::Endpoint,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Donor {
    pub part: [u8; 16],
    pub message_hash: u32,
}

/// The authored oriented box of a participant filter, in world space.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Bounds {
    pub center: [f32; 3],
    pub axes: [[f32; 3]; 3],
    pub half_extents: [f32; 3],
}

impl Bounds {
    fn read<S: crate::graph::Source>(
        graph: &mut crate::graph::Graph<S>,
        filter: &crate::graph::Site,
    ) -> Result<Self, Error> {
        use crate::graph::bad;
        // Follow the filter's volume link through the placed prefab interface.
        let shapes = graph.links(filter, 231_753_450)?;
        let [shape] = shapes.as_slice() else {
            return Err(bad("collectible volume link"));
        };
        let object = graph.object(&shape.site)?;
        let half = object
            .fields
            .get("HalfExtents")
            .filter(|_| object.class == "OBBData")
            .ok_or_else(|| bad("collectible volume shape"))?;
        let transform = crate::events::spatial::location(graph, &shape.site)?;
        let bounds = Bounds {
            center: transform.position,
            axes: transform.basis,
            half_extents: crate::events::spatial::vector(half)?,
        };
        if !bounds.valid() {
            return Err(bad("collectible volume bounds"));
        }
        Ok(bounds)
    }

    fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    pub fn valid(&self) -> bool {
        self.center
            .iter()
            .all(|v| v.is_finite() && v.abs() <= 1_000_000.)
            && self
                .half_extents
                .iter()
                .all(|v| *v > 0. && *v <= 1_000_000.)
            && self.axes.iter().enumerate().all(|(i, &axis)| {
                (Self::dot(axis, axis) - 1.).abs() <= 0.001
                    && self.axes[..i]
                        .iter()
                        .all(|&other| Self::dot(axis, other).abs() <= 0.001)
            })
    }

    pub fn contains(&self, position: [f32; 3]) -> bool {
        let delta = std::array::from_fn(|i| position[i] - self.center[i]);
        self.axes
            .iter()
            .zip(self.half_extents)
            .all(|(&axis, extent)| Self::dot(axis, delta).abs() <= extent)
    }
}

impl AssetIndex {
    pub fn collectible_placements(
        &mut self,
        scenes: &std::collections::BTreeSet<String>,
    ) -> Result<Vec<Placement>, Error> {
        use crate::events::discovery::Endpoint;
        use crate::graph::{
            Graph, bad,
            scenes::{SceneLookup, scene_roots},
        };
        let roster = self.collectible_roster()?;
        let messages = self.message_catalog()?;
        let rules = self.identity.scenes.clone();
        let startup = self.startup_entries(&rules.level)?;
        let mut lookup = SceneLookup {
            roots: scene_roots(&mut Graph::new(&mut self.assets), &rules.level, &startup)?,
            rules: &rules,
            endpoints: Default::default(),
            loaded: Default::default(),
        };
        let mut placements = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for scene in scenes {
            let root = lookup
                .roots
                .get(&scene.to_lowercase())
                .ok_or_else(|| bad("collectible scene missing"))?
                .clone();
            let nodes = Graph::new(&mut self.assets).read(root)?;
            let hud_assets = hud::registrations(self, scene, &startup, &nodes)?;
            let mut graph = Graph::new(&mut self.assets);
            for node in nodes
                .iter()
                .filter(|n| n.object.class == "VolumeParticipantSetFilterEntityData")
            {
                let Some(kind) = Kind::from_prefab(&node.site.key.0) else {
                    continue;
                };
                let mut instance = node.site.clone();
                let frame = instance
                    .parents
                    .pop()
                    .ok_or_else(|| bad("collectible prefab outside an instance"))?;
                instance.key = frame.reference;
                instance.bus = frame.bus;
                let input = graph.input(&instance, 525_378_295)?;
                let source = graph.object(&input.site)?;
                let id = source
                    .fields
                    .get("DefaultString")
                    .and_then(Value::as_str)
                    .filter(|_| source.class == "StringEntityData")
                    .ok_or_else(|| bad("unresolved collectible key"))?;
                let (_, spot) = roster
                    .get(id)
                    .filter(|(entry_kind, _)| *entry_kind == kind)
                    .ok_or_else(|| bad("placed collectible disagrees with roster"))?;
                let id = id.to_owned();
                if !seen.insert(id.clone()) {
                    return Err(bad("duplicate placed collectible"));
                }
                // The placed key and its sender live in the same world part.
                // Donor and message asset ordinals do not have the same ordering.
                let message_hash = if kind == Kind::Donor {
                    let objects = graph.source.objects(&input.site.key.0)?;
                    let mut senders = objects
                        .iter()
                        .enumerate()
                        .filter(|(_, o)| o.class == "DynamicMessageSenderEntityData");
                    let (object, sender) = senders
                        .next()
                        .ok_or_else(|| bad("missing donor message sender"))?;
                    if senders.next().is_some()
                        || !sender
                            .fields
                            .get("AttachmentInputParameters")
                            .and_then(Value::as_array)
                            .is_some_and(|a| a.is_empty())
                    {
                        return Err(bad("unsupported donor message sender"));
                    }
                    let mut site = input.site.clone();
                    site.key.1 = object;
                    let (partition, index) = graph.target_field(&site, "MessageAsset")?;
                    Some(
                        messages
                            .get(&partition, index)
                            .filter(|m| m.persisted)
                            .ok_or_else(|| bad("unregistered donor message"))?
                            .hash,
                    )
                } else {
                    None
                };
                let interactive = kind.is_view() || kind == Kind::Donor;
                let bounds = Bounds::read(&mut graph, &node.site)?;
                let sibling = |class: &str| {
                    let mut matches = nodes.iter().filter(|n| {
                        n.object.class == class
                            && n.site.parents == node.site.parents
                            && n.site.bus == node.site.bus
                    });
                    let site = &matches
                        .next()
                        .ok_or_else(|| bad("missing placed collectible entity"))?
                        .site;
                    if matches.next().is_some() {
                        return Err(bad("ambiguous placed collectible entity"));
                    }
                    Ok(site)
                };
                let donut = if kind == Kind::Donut {
                    let launcher = sibling("SimpleGameModeLauncherEntityData")?;
                    Some(donut_configuration(&mut graph, launcher)?)
                } else {
                    None
                };
                let hud = hud::placed(
                    &mut graph,
                    &mut lookup,
                    &nodes,
                    &node.site,
                    &instance,
                    &self.identity.participant_logic,
                    &hud_assets,
                )?;
                let mut endpoint = |class: &str| -> Result<Endpoint, Error> {
                    let site = sibling(class)?;
                    let (scene_key, serializer) = lookup.endpoint(&mut graph, site)?;
                    Ok(Endpoint {
                        scene_key,
                        serializer,
                    })
                };
                let donor = if let Some(message_hash) = message_hash {
                    Some(Donor {
                        message_hash,
                        part: spot.part.ok_or_else(|| bad("missing donor reward"))?,
                    })
                } else {
                    None
                };
                let (prompt, accept) = if interactive {
                    (
                        Some(endpoint("SetClientNotificationEntityData")?),
                        Some(endpoint("LocalParticipantEventEntityData")?),
                    )
                } else {
                    (None, None)
                };
                placements.push(Placement {
                    id,
                    hud,
                    prompt,
                    accept,
                    donor,
                    donut,
                    bounds,
                    volume: endpoint("VolumeParticipantSetFilterEntityData")?,
                    collected: endpoint("BoolPropertyClientNotificationEntityData")?,
                    launcher: endpoint("SimpleGameModeLauncherEntityData")?,
                });
            }
        }
        if seen.len() != roster.len() {
            return Err(bad("incomplete collectible placements"));
        }
        placements.sort_by_key(|p| p.volume);
        Ok(placements)
    }
}

/// Follow the placed launcher and spawner references. The prefab also has a
/// set-controlled spawner responsible for membership, with a different logic.
fn donut_configuration<S: crate::graph::Source>(
    graph: &mut crate::graph::Graph<S>,
    launcher: &crate::graph::Site,
) -> Result<nfs_world::scoring::donut::Configuration, Error> {
    let mut blueprint_node =
        |source: &crate::graph::Site, field: &str, blueprint_class: &str, class: &str| {
            let (blueprint, index) = graph.target_field(source, field)?;
            let root = crate::graph::Site::root(&blueprint);
            if index != root.key.1 || graph.object(&root)?.class != blueprint_class {
                return Err(crate::graph::bad("unexpected donut blueprint"));
            }
            let mut nodes = graph
                .read(root)?
                .into_iter()
                .filter(|n| n.object.class == class);
            let node = nodes
                .next()
                .ok_or_else(|| crate::graph::bad(&format!("missing donut {class}")))?;
            if nodes.next().is_some() {
                return Err(crate::graph::bad(&format!("ambiguous donut {class}")));
            }
            Ok(node)
        };
    let spawner = blueprint_node(
        launcher,
        "GameMode",
        "GameModeBlueprint",
        "ParticipantLogicSpawnerEntityData",
    )?;
    let query = blueprint_node(
        &spawner.site,
        "ParticipantLogicBlueprint",
        "ParticipantLogicBlueprint",
        crate::scoring::donut::CLASS,
    )?;
    crate::scoring::donut::compile(&query.object)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placed_donut_uses_the_query_spawned_by_its_game_mode() {
        use crate::graph::{
            Graph, Site,
            tests::{Memory, local, ptr},
        };
        let mut data = Memory::default();
        data.put(
            "a",
            0,
            "SimpleGameModeLauncherEntityData",
            &[("GameMode", ptr("b", 0))],
        );
        data.put(
            "b",
            0,
            "GameModeBlueprint",
            &[("Objects", Value::Array(vec![local(1), local(2)]))],
        );
        data.put(
            "b",
            1,
            "ParticipantLogicSpawnerSetControlledEntityData",
            &[("ParticipantLogicBlueprint", Value::Pointer(Pointer::Null))],
        );
        data.put(
            "b",
            2,
            "ParticipantLogicSpawnerEntityData",
            &[("ParticipantLogicBlueprint", ptr("c", 0))],
        );
        data.put(
            "c",
            0,
            "ParticipantLogicBlueprint",
            &[("Objects", Value::Array(vec![local(1)]))],
        );
        data.put(
            "c",
            1,
            crate::scoring::donut::CLASS,
            &[
                ("MinLinearVelocity", Value::Float32(4.)),
                ("MaxLinearVelocity", Value::Float32(33.)),
                ("DonutScaleThreshold", Value::Float32(0.65)),
                ("TimeInDonutThreshold", Value::Float32(0.25)),
                ("AllowDonutsInReverse", Value::Bool(true)),
            ],
        );
        let launcher = Site::root("a");
        let config = donut_configuration(&mut Graph::new(&mut data), &launcher).unwrap();
        assert_eq!(config.donut_scale_threshold, 0.65);
        assert!(config.allow_donuts_in_reverse);
        data.put(
            "b",
            0,
            "GameModeBlueprint",
            &[("Objects", Value::Array(vec![local(1)]))],
        );
        assert!(donut_configuration(&mut Graph::new(&mut data), &launcher).is_err());
    }

    #[test]
    fn donor_bounds_follow_the_local_axes_at_the_world_position() {
        let bounds = Bounds {
            center: [30., 10., -20.],
            axes: [[0., 0., 1.], [0., 1., 0.], [-1., 0., 0.]],
            half_extents: [2., 1., 5.],
        };
        assert!(bounds.valid());
        assert!(bounds.contains([35., 11., -22.]));
        for outside in [
            [30., 10., -17.99],
            [30., 11.01, -20.],
            [35.01, 10., -20.],
            [f32::NAN; 3],
        ] {
            assert!(!bounds.contains(outside));
        }
        let mut invalid = bounds;
        invalid.axes[1] = bounds.axes[2];
        assert!(!invalid.valid());
        assert!(
            !Bounds {
                half_extents: [1., -1., 2.],
                ..bounds
            }
            .valid()
        );
    }
}
