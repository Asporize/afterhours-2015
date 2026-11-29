// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The photograph is a participant logic activated by the placed Vista or Urbex
//! collectible. Its client-local selector takes the screenshot on initialization.
use super::*;

const UNSIGNED_CAST_OUTPUT: u32 = 0xe2a0_d3fd;
const STRING_HASH_OUTPUT: u32 = 0xd906_bc61;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Photo {
    pub layout: Layout,
    pub event_id: SceneEndpoint,
    pub hold_ms: u64,
}

impl Photo {
    pub(super) fn valid(&self, view: &View) -> bool {
        let fields = &self.layout.fields;
        let scene_field = |index| index < replication::sublevel::MAX_SERIALIZERS;
        (1..=20_000).contains(&self.hold_ms)
            && self.event_id.scene_key == view.volume.scene_key
            && scene_field(self.event_id.serializer)
            && self.layout.asset.bundle == view.mode.asset.bundle
            && self.layout.catalog == view.mode.catalog
            && self.layout.bus_count > 0 && self.layout.sub_id > 0
            && fields.len() == 3
            && fields[0].kind == Kind::Root && fields[0].binding.is_none()
            && fields[1..].iter().all(|f| matches!(
                (f.kind, f.binding),
                (Kind::RpcReference, Some(Binding::Scene { serializer, .. })) if scene_field(serializer)
            ))
    }
}

pub(super) struct Placed {
    pub blueprint: String,
    pub sub_id: u32,
    pub bus_count: u16,
    pub fields: Vec<FieldSite>,
    pub bindings: BTreeMap<Site, Binding>,
    pub event_id: SceneEndpoint,
    pub hold_ms: u64,
}

impl Placed {
    pub(super) fn finish(self, registry: Registry<'_>) -> Result<Photo, Error> {
        Ok(Photo {
            layout: build_layout(
                registry,
                self.blueprint,
                self.bus_count,
                self.sub_id,
                self.fields,
                self.bindings,
            )?,
            event_id: self.event_id,
            hold_ms: self.hold_ms,
        })
    }
}

impl AssetIndex {
    /// Verify the views' shared managers and each photograph's placed spawner.
    /// The caller has already matched each launcher to the installed spot roster.
    /// Neither validation needs to rebuild the individual cameras.
    pub fn validate_vista_photos(&mut self, views: &[View]) -> Result<(), Error> {
        if views.is_empty() {
            return Ok(());
        }
        let bad_cache = || Error::Cache("prepared view photo binding");
        let mut wanted = BTreeMap::<u32, BTreeMap<usize, &View>>::new();
        for v in views {
            if wanted
                .entry(v.launcher.scene_key)
                .or_default()
                .insert(v.launcher.serializer, v)
                .is_some()
            {
                return Err(bad_cache());
            }
        }
        let rules = self.identity.participant_logic.clone();
        let scenes = self.identity.scenes.clone();
        let startup = self.startup_entries(&scenes.level)?;
        let mut lookup = SceneLookup {
            roots: scene_roots(&mut Graph::new(&mut self.assets), &scenes.level, &startup)?,
            rules: &scenes,
            endpoints: Default::default(),
            loaded: Default::default(),
        };
        let managers = Managers::installed(
            &mut Graph::new(&mut self.assets),
            &mut lookup,
            &self.identity.sequences.manager_scene,
        )?;
        managers.validate(views)?;
        for (ordinal, scene) in startup
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == StartupKind::SubLevel)
        {
            let key = crate::assets::scene_key(&scene.name);
            let Some(mut expected) = wanted.remove(&key) else {
                continue;
            };
            let bundle = u16::try_from(ordinal + 1).map_err(|_| bad("Vista photo bundle"))?;
            let catalog = self.catalog(&scene.name)?;
            let mut graph = Graph::new(&mut self.assets);
            let root = lookup
                .roots
                .get(&scene.name.to_lowercase())
                .ok_or_else(bad_cache)?;
            let nodes = graph.read(root.clone())?;
            let mut photos = Vec::new();
            for node in nodes.iter().filter(|n| n.object.class == LAUNCHER) {
                let Some(kind) = SpotKind::from_prefab(&node.site.key.0).filter(|k| k.is_view())
                else {
                    continue;
                };
                let (_, serializer) = lookup.endpoint(&mut graph, &node.site)?;
                let cached = expected
                    .remove(&serializer)
                    .filter(|v| v.kind == kind)
                    .ok_or_else(bad_cache)?;
                photos.push((
                    cached,
                    placed(
                        &mut graph,
                        &mut lookup,
                        &nodes,
                        &node.site,
                        &rules,
                        &cached.id,
                        kind,
                    )?,
                ));
            }
            if !expected.is_empty() {
                return Err(bad_cache());
            }
            for (cached, photo) in photos {
                let reference = self.reference(&scene.name, &photo.blueprint)?;
                if photo.finish((bundle, &catalog, reference))? != cached.photo {
                    return Err(bad_cache());
                }
            }
        }
        if wanted.is_empty() {
            Ok(())
        } else {
            Err(bad_cache())
        }
    }
}

pub(super) fn placed(
    graph: &mut Graph<Assets>,
    scenes: &mut SceneLookup<'_>,
    nodes: &[Node],
    launcher: &Site,
    rules: &Rules,
    expected_id: &str,
    kind: SpotKind,
) -> Result<Placed, Error> {
    let mut spawners = nodes.iter().filter(|n| {
        n.object.class == "ParticipantLogicSpawnerEntityData"
            && n.site.key.0 == "gameplay/collectibles/collectiblesmessage"
            && n.site.parents.split_last().is_some_and(|(frame, parents)| {
                frame.bus == launcher.bus && parents == launcher.parents
            })
    });
    let spawner = &spawners
        .next()
        .ok_or_else(|| bad("missing Vista photo spawner"))?
        .site;
    if spawners.next().is_some() {
        return Err(bad("ambiguous Vista photo spawner"));
    }
    let (blueprint, root) = graph.target_field(spawner, "ParticipantLogicBlueprint")?;
    let photo = graph.read(Site::root(&blueprint))?;
    if root != 0
        || photo
            .first()
            .is_none_or(|n| n.object.class != "ParticipantLogicBlueprint")
    {
        return Err(bad("Vista photo blueprint"));
    }
    let (bus_count, fields) = fields(&photo, rules, "ParticipantLogicEntityData")?;
    let root = &fields[0].0;
    let references = graph.links(root, rules.root_channels)?;
    let targets = graph.links(spawner, rules.spawner_channels)?;
    let channels = crate::participant_logic::bind(graph, &photo, references, targets)?;
    let mut bindings = BTreeMap::new();
    for (reference, target) in &channels {
        let (content_key, serializer) = scenes.endpoint(graph, target)?;
        bindings.insert(
            reference.clone(),
            Binding::Scene {
                content_key,
                serializer,
            },
        );
    }
    let (event_id, hold_ms) = configuration(graph, &photo, root, &channels, expected_id, kind)?;
    let (scene_key, serializer) = scenes.endpoint(graph, &event_id)?;
    Ok(Placed {
        blueprint,
        sub_id: scenes.embedded_bus(graph, spawner)?,
        bus_count,
        fields,
        bindings,
        event_id: SceneEndpoint {
            scene_key,
            serializer,
        },
        hold_ms,
    })
}

fn configuration<S: Source>(
    graph: &mut Graph<S>,
    nodes: &[Node],
    root: &Site,
    channels: &BTreeMap<Site, Site>,
    expected_id: &str,
    kind: SpotKind,
) -> Result<(Site, u64), Error> {
    let (event, screenshot_type) = match kind {
        SpotKind::Vista => ("VistaScreenshot", "ScreenshotType_CollectibleVista"),
        SpotKind::Urbex => ("UrbexScreenshot", "ScreenshotType_CollectibleUrbex"),
        _ => return Err(bad("unexpected collectible photo kind")),
    };
    let port = |s: &str| nfs_frostbite::name_hash(s.as_bytes());
    let mut triggers = nodes.iter().filter(|n| {
        n.object.class == "ScreenshotTriggerEntityData"
            && matches!(n.object.fields.get("ScreenshotType"), Some(Value::Enum {name: Some(name),..})
                if name == screenshot_type)
    });
    let trigger = &triggers
        .next()
        .ok_or_else(|| bad("missing Vista screenshot trigger"))?
        .site;
    if triggers.next().is_some() {
        return Err(bad("ambiguous Vista screenshot trigger"));
    }
    let select = unique(nodes, "SelectEventEntityData")?;
    let mut scene_input = |site: &Site, input: u32| -> Result<Endpoint, Error> {
        let field = graph.input(site, input)?;
        let channel = channels
            .get(&field.site)
            .ok_or_else(|| bad("unbound Vista photo input"))?;
        graph.input(channel, field.port)
    };
    let cast = scene_input(trigger, port("EventId"))?;
    let selected = scene_input(select, port("Selected"))?;
    let choice = graph.object(&selected.site)?;
    let selection = match choice.fields.get("DefaultValue") {
        Some(Value::Int32(v)) if choice.class == "IntEntityData" => usize::try_from(*v).ok(),
        _ => None,
    }
    .ok_or_else(|| bad("Vista photo selection"))?;
    let selector = graph.object(select)?;
    let name = selector
        .fields
        .get("Events")
        .and_then(Value::as_array)
        .and_then(|a| a.get(selection))
        .and_then(Value::as_str);
    let shot = graph.event_sources(trigger, port("TakeScreenshot"))?;
    if name != Some(event)
        || !matches!(shot.as_slice(), [(source, id)] if source == select && *id == port(event))
    {
        return Err(bad("Vista screenshot selection"));
    }
    // The client consumes an unsigned cast of the scene's replicated signed hash.
    // Trace through the same string key used by the placed persistence interface.
    if graph.object(&cast.site)?.class != "UnsignedPropertyCastEntityData"
        || cast.port != UNSIGNED_CAST_OUTPUT
    {
        return Err(bad("Vista screenshot event ID cast"));
    }
    let event_id = graph.input(&cast.site, port("IntValue"))?;
    if graph.object(&event_id.site)?.class != "SyncedIntEntityData" || event_id.port != port("Out")
    {
        return Err(bad("Vista screenshot event ID serializer"));
    }
    let hash = graph.input(&event_id.site, port("In"))?;
    let hasher = graph.object(&hash.site)?;
    if hasher.class != "StringHashEntityData"
        || hash.port != STRING_HASH_OUTPUT
        || hasher
            .fields
            .get("CalculateHashOnInit")
            .and_then(Value::as_bool)
            != Some(true)
        || hasher
            .fields
            .get("CalculateHashOnChange")
            .and_then(Value::as_bool)
            != Some(false)
    {
        return Err(bad("Vista screenshot key hash"));
    }
    let source = graph.input(&hash.site, port("String"))?;
    let text = graph.object(&source.site)?;
    if text.class != "StringEntityData"
        || source.port != port("String")
        || text.fields.get("DefaultString").and_then(Value::as_str) != Some(expected_id)
    {
        return Err(bad("Vista screenshot collectible key"));
    }
    // The same initialization event starts the release delay. The auto-start
    // delay is a separate fallback; the first reset releases the logic.
    let initialized = graph.event_sources(select, port("In"))?;
    if !matches!(initialized.as_slice(), [(site,_)] if site == root) {
        return Err(bad("Vista photo initialization"));
    }
    let resets = graph.event_sources(unique(nodes, "BoolEntityData")?, port("SetFalse"))?;
    let mut hold = None;
    for (delay, output) in resets {
        let timer = graph.object(&delay)?;
        if timer.class == "DelayEntityData"
            && output == port("Out")
            && graph.event_sources(&delay, port("In"))? == initialized
        {
            let Some(Value::Float32(seconds)) = timer.fields.get("Delay") else {
                return Err(bad("Vista photo release delay"));
            };
            if !matches!(timer.fields.get("TimeDeltaType"), Some(Value::Enum {name:Some(clock),..}) if clock == "TimeDeltaType_World")
                || timer.fields.get("AutoStart").and_then(Value::as_bool) != Some(false)
                || !(0.001..=20.).contains(seconds)
                || hold.replace((seconds * 1000.).round() as u64).is_some()
            {
                return Err(bad("invalid Vista photo release delay"));
            }
        }
    }
    Ok((
        event_id.site,
        hold.ok_or_else(|| bad("missing Vista photo release"))?,
    ))
}

#[cfg(test)]
mod tests;
