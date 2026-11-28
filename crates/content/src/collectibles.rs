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
    pub message_hash: u32,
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
        let messages = self.message_catalog()?;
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
                // The placed key and its sender live in the same world part.
                // Donor and message asset ordinals do not have the same ordering.
                let donor_message = if node.site.key.0 == "gameplay/collectibles/donorcarprefab" {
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
                let donor = if let Some(message_hash) = donor_message {
                    Some(Donor {
                        message_hash,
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
