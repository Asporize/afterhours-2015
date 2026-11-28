// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Supported spot identities and donor rewards from the installed menu roster.
use crate::{Error, assets::AssetIndex};
use nfs_frostbite::ebx::{Pointer, Value};
use nfs_services::collectibles::Spot;
use std::collections::BTreeMap;

impl AssetIndex {
    pub fn collectible_spots(&mut self) -> Result<BTreeMap<String, Spot>, Error> {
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
            let part = match (text("CollectibleType")?, award) {
                ("ID_COLLECTIBLE_DRIFTSPOT" | "ID_COLLECTIBLES_VISTA", Some(Pointer::Null)) => None,
                ("ID_COLLECTIBLES_DONORCAR", Some(Pointer::Import { instance, .. })) => {
                    Some(instance)
                }
                (
                    "ID_COLLECTIBLE_DRIFTSPOT"
                    | "ID_COLLECTIBLES_VISTA"
                    | "ID_COLLECTIBLES_DONORCAR",
                    _,
                ) => return Err(invalid()),
                _ => continue,
            };
            roster.insert(id.to_owned(), Spot { key, part });
        }
        Ok(roster)
    }
}

/// Resolve the key input of each *placed* spot prefab across its world-part and
/// subworld interfaces. Asset file numbering does not identify a placed donor.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Placement {
    pub id: String,
    pub volume: crate::events::discovery::Endpoint,
    pub donor: Option<Donor>,
    /// Set membership controlling the local interaction prompt.
    pub prompt: Option<crate::events::discovery::Endpoint>,
    pub collected: crate::events::discovery::Endpoint,
    pub launcher: crate::events::discovery::Endpoint,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Donor {
    pub accept: crate::events::discovery::Endpoint,
    pub part: [u8; 16],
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
        let roster = self.collectible_spots()?;
        let rules = self.identity.scenes.clone();
        let startup = self.startup_entries(&rules.level)?;
        let mut graph = Graph::new(&mut self.assets);
        let mut lookup = SceneLookup {
            roots: scene_roots(&mut graph, &rules.level, &startup)?,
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
            let nodes = graph.read(root)?;
            for node in nodes.iter().filter(|n| {
                n.object.class == "VolumeParticipantSetFilterEntityData"
                    && matches!(
                        n.site.key.0.as_str(),
                        "gameplay/collectibles/vistaprefab"
                            | "gameplay/collectibles/donutprefab"
                            | "gameplay/collectibles/donorcarprefab"
                    )
            }) {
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
                    .filter(|id| source.class == "StringEntityData" && roster.contains_key(*id))
                    .ok_or_else(|| bad("unresolved collectible key"))?
                    .to_owned();
                if !seen.insert(id.clone()) {
                    return Err(bad("duplicate placed collectible"));
                }
                let mut endpoint = |class: &str| {
                    let mut matches = nodes.iter().filter(|n| {
                        n.object.class == class
                            && n.site.parents == node.site.parents
                            && n.site.bus == node.site.bus
                    });
                    let site = &matches
                        .next()
                        .ok_or_else(|| bad("missing collectible serializer"))?
                        .site;
                    if matches.next().is_some() {
                        return Err(bad("ambiguous collectible serializer"));
                    }
                    let (scene_key, serializer) = lookup.endpoint(&mut graph, site)?;
                    Ok(Endpoint {
                        scene_key,
                        serializer,
                    })
                };
                let donor = if node.site.key.0 == "gameplay/collectibles/donorcarprefab" {
                    Some(Donor {
                        accept: endpoint("LocalParticipantEventEntityData")?,
                        part: roster[&id]
                            .part
                            .ok_or_else(|| bad("missing donor reward"))?,
                    })
                } else {
                    None
                };
                let prompt =
                    if donor.is_some() || node.site.key.0 == "gameplay/collectibles/vistaprefab" {
                        Some(endpoint("SetClientNotificationEntityData")?)
                    } else {
                        None
                    };
                placements.push(Placement {
                    id,
                    prompt,
                    donor,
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

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DonorMessage {
    pub event_id: crate::events::discovery::Endpoint,
    pub layout: crate::participant_logic::Layout,
}

impl AssetIndex {
    /// Resolve the message spawner inside each placed donor and the synced
    /// event ID feeding its client-side screenshot trigger.
    pub fn donor_messages(
        &mut self,
        spots: &[Placement],
    ) -> Result<BTreeMap<u32, DonorMessage>, Error> {
        use crate::graph::{
            Graph, Site, bad,
            scenes::{SceneLookup, scene_roots},
        };
        use crate::participant_logic::{self, Channel, Field, Layout, Owner};
        use nfs_world::replication::entity::creation::Asset;

        const MESSAGE: &str = "gameplay/collectibles/collectiblesmessagelogic";
        let rules = self.identity.participant_logic.clone();
        let scenes = self.identity.scenes.clone();
        let startup = self.startup_entries(&scenes.level)?;
        let donors: BTreeMap<_, _> = spots
            .iter()
            .filter(|s| s.donor.is_some())
            .map(|s| (s.volume, &s.id))
            .collect();
        let mut out = BTreeMap::new();
        for (ordinal, scene) in startup.iter().enumerate() {
            let scene_key = crate::assets::scene_key(&scene.name);
            if !donors.keys().any(|s| s.scene_key == scene_key) {
                continue;
            }
            let reference = self.reference(&scene.name, MESSAGE)?;
            let asset = Asset {
                bundle: u16::try_from(ordinal + 1).map_err(|_| bad("donor bundle"))?,
                type_id: u16::try_from(reference.class_id)
                    .map_err(|_| bad("donor message type"))?,
                local_index: u16::try_from(reference.local_index)
                    .map_err(|_| bad("donor message ordinal"))?,
            };
            let catalog = self.catalog(&scene.name)?;
            let mut graph = Graph::new(&mut self.assets);
            let mut lookup = SceneLookup {
                roots: scene_roots(&mut graph, &scenes.level, &startup)?,
                rules: &scenes,
                endpoints: Default::default(),
                loaded: Default::default(),
            };
            let nodes = graph.read(lookup.roots[&scene.name.to_lowercase()].clone())?;
            let message = graph.read(Site::root(MESSAGE))?;
            let (bus_count, shape) = participant_logic::shape(&message, &rules)?;
            let refs = graph.links(&shape[0].0, rules.root_channels)?;
            for volume in nodes.iter().filter(|n| {
                n.site.key.0 == "gameplay/collectibles/donorcarprefab"
                    && n.object.class == "VolumeParticipantSetFilterEntityData"
            }) {
                let (scene_key, serializer) = lookup.endpoint(&mut graph, &volume.site)?;
                let id = donors
                    .get(&crate::events::discovery::Endpoint {
                        scene_key,
                        serializer,
                    })
                    .ok_or_else(|| bad("donor volume"))?;
                let nested = |asset: &str, class: &str| {
                    let mut found = nodes.iter().filter(|n| {
                        n.site.key.0 == asset
                            && n.object.class == class
                            && n.site.parents.len() == volume.site.parents.len() + 1
                            && n.site.parents.starts_with(&volume.site.parents)
                            && n.site
                                .parents
                                .last()
                                .is_some_and(|p| p.bus == volume.site.bus)
                    });
                    let site = &found
                        .next()
                        .ok_or_else(|| bad("missing placed donor component"))?
                        .site;
                    if found.next().is_some() {
                        return Err(bad("ambiguous placed donor component"));
                    }
                    Ok(site)
                };
                let spawner = nested(
                    "gameplay/collectibles/collectiblesmessage",
                    "ParticipantLogicSpawnerEntityData",
                )?;
                if graph.target_field(spawner, "ParticipantLogicBlueprint")?.0 != MESSAGE {
                    return Err(bad("donor message blueprint"));
                }
                let targets = graph.links(spawner, rules.spawner_channels)?;
                let bindings =
                    participant_logic::bind(&mut graph, &message, refs.clone(), targets)?;
                let mut fields = Vec::new();
                for (site, kind) in &shape {
                    let channel = if let Some(target) = bindings.get(site) {
                        let (content_key, serializer) = lookup.endpoint(&mut graph, target)?;
                        Some(Channel::Scene {
                            content_key,
                            serializer,
                        })
                    } else {
                        None
                    };
                    fields.push(Field {
                        kind: *kind,
                        channel,
                    });
                }
                let hash = nested(
                    "gameplay/collectibles/collectiblespersistence",
                    "SyncedIntEntityData",
                )?;
                let (scene_key, serializer) = lookup.endpoint(&mut graph, hash)?;
                let layout = Layout {
                    asset,
                    catalog: catalog.clone(),
                    scene_content_key: scene_key,
                    owner: Owner::Scene,
                    bus_count,
                    fields,
                };
                let key = nfs_services::persistent::key(&id.to_ascii_lowercase());
                out.insert(
                    key,
                    DonorMessage {
                        event_id: crate::events::discovery::Endpoint {
                            scene_key,
                            serializer,
                        },
                        layout,
                    },
                );
            }
        }
        if donors.len() != out.len() {
            return Err(bad("incomplete donor message bindings"));
        }
        Ok(out)
    }
}
