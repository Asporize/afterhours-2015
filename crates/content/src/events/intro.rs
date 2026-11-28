// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Modes launched by the intro participant. Reuse event topology and serializer
//! rules without inventing a free-roam start area, rewards or DNF controller.
use super::*;
pub mod results;
pub mod shutdown;
mod spawned;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Mode {
    pub game_mode: GameMode,
    pub sequences: Vec<Sequence>,
    pub logics: Vec<Layout>,
    /// Serializer of the launcher in the owning intro participant logic.
    pub launcher: usize,
    /// The launcher's prefab (the mission chapter's reference to this mode,
    /// e.g. `gameplay/progression/intro/introreturntogarage`).
    pub prefab: String,
    /// The client-enabled launcher's networked LaunchGameMode event. The
    /// host fires it on that logic when the mode starts in place, and the
    /// client answers on the launcher before the host launches (career start
    /// 891523–891923 ms). Server-started launchers have none.
    pub launch_event: Option<LaunchEvent>,
    /// Networked context triggers of the launcher's own prefab that follow
    /// the mode start through server Delays (introdrivetoclub: 15 s, and
    /// 15 + 120 s behind the objective gate; official E1026 137.226 and
    /// 257.219 s after the 122.317 s start).
    pub timed_events: Vec<TimedEvent>,
    /// Unique message senders of the launcher's prefab that the mode start
    /// arms through server Delays (introreturntogarage #40: the phone
    /// reminder 15 s after the launch; official E1026 906.624 s). Senders
    /// behind a property gate are not scheduled.
    pub timed_messages: Vec<TimedMessage>,
    /// Game-mode category hashes of the launcher prefab's EventDetails (what
    /// participant-in-game-mode properties test while the mode holds the
    /// participant; e.g. the event canceller is `isinintro`).
    pub categories: BTreeSet<u32>,
    pub completion: Option<results::Completion>,
    /// Filters whose exact channel links resolve to this intro's participant provider.
    pub owned_filters: Vec<crate::scoring::events::Identity>,
    pub shutdown: Option<shutdown::Binding>,
    /// The shutdown comparison's networked row on the intro logic: the host
    /// fires it after the mode's shutdown calls (official E1026 1247.925 s,
    /// event canceller), so the client's channel sees the same trigger.
    pub shutdown_row: Option<LaunchEvent>,
}

/// A networked event on the intro participant logic, by registered bus and
/// event-table ordinal (the wire identities a logic fire carries).
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LaunchEvent {
    pub bus: u32,
    pub ordinal: u32,
}

/// `LaunchGameMode` on `SimpleGameModeLauncherEntityData` (installed event id).
const LAUNCH_GAME_MODE: u32 = 2_141_204_117;
/// The launcher's mode-started output (installed event id).
const LAUNCHER_STARTED: u32 = 3_655_010_165;
/// `ContextInterfaceEntityData` Trigger input (installed event id).
const CONTEXT_TRIGGER: u32 = 2_606_354_109;
/// The `gameplay/gatebyproperty` prefab: an event gate held open while its
/// Bool is true (server CompareBool on change opens and closes it).
const GATE_PREFAB: &str = "gameplay/gatebyproperty";
/// `RaceObjectiveEntityData` Active output (installed property id).
const OBJECTIVE_ACTIVE: u32 = 1_010_522_579;
const MAX_TIMED_HOPS: usize = 8;

/// A networked event the host fires on the intro participant logic a fixed
/// time after the mode starts; `objective_gated` events only while the
/// mode's objective is still active.
/// A message the host sends `seconds` after the mode's launcher started:
/// the MessageAsset partition and object.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TimedMessage {
    pub message: (String, usize),
    pub seconds: f32,
}

const MESSAGE_SENDER: &str = "UniqueMessageSenderEntityData";
/// UniqueMessageSender input property that sends on true.
const SENDER_ENABLE: u32 = 1_037_321_618;
/// BoolEntityData SetTrue event input.
const BOOL_SET_TRUE: u32 = 2_753_900_881;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TimedEvent {
    pub event: LaunchEvent,
    pub seconds: f32,
    pub objective_gated: bool,
}

/// The launcher prefab's networked context triggers fed from the launcher's
/// start through server-realm Delays and objective gates. A context trigger
/// of that prefab reached any other way is unsupported content.
fn timed_events<S: Source>(
    graph: &mut Graph<S>,
    launcher: &Site,
    branch: &[Node],
    events: &[crate::logic_events::Event],
    gate_prefab: &str,
) -> Result<Vec<TimedEvent>, Error> {
    let mut out = vec![];
    for e in events.iter().filter(|e| {
        e.delivery == crate::logic_events::Delivery::Client
            && e.target.class == "ContextInterfaceEntityData"
            && e.target.port == CONTEXT_TRIGGER
            && e.target.asset.eq_ignore_ascii_case(&launcher.key.0)
    }) {
        let mut found = branch.iter().filter(|n| {
            n.site.key.1 == e.source.index && n.site.key.0.eq_ignore_ascii_case(&e.source.asset)
        });
        let (Some(start), None) = (found.next(), found.next()) else {
            return Err(bad("timed context source occurrence"));
        };
        let (mut site, mut port) = (start.site.clone(), e.source.port);
        let (mut seconds, mut gated) = (0f32, false);
        for hop in 0.. {
            if hop >= MAX_TIMED_HOPS {
                return Err(bad("timed context chain bound"));
            }
            let object = graph.object(&site)?;
            let input = match object.class.as_str() {
                "SimpleGameModeLauncherEntityData"
                    if site == *launcher && port == LAUNCHER_STARTED =>
                {
                    break;
                }
                "DelayEntityData" if port == nfs_world::scoring::nodes::OUT => {
                    let server = matches!(object.fields.get("Realm"),
                        Some(Value::Enum { name: Some(n), .. }) if n == "Realm_Server");
                    let world = matches!(object.fields.get("TimeDeltaType"),
                        Some(Value::Enum { name: Some(n), .. }) if n == "TimeDeltaType_World");
                    let Some(Value::Float32(delay)) = object.fields.get("Delay") else {
                        return Err(bad("timed context delay"));
                    };
                    if !server || !world || !delay.is_finite() || !(0. ..=600.).contains(delay) {
                        return Err(bad("unsupported timed context delay"));
                    }
                    seconds += delay;
                    nfs_world::scoring::nodes::IN
                }
                "LogicPrefabReferenceObjectData"
                    if port == nfs_world::scoring::nodes::OUT
                        && graph.target_field(&site, "Blueprint")?.0 == gate_prefab =>
                {
                    let sources: Vec<_> = graph
                        .input_ports(&site)?
                        .into_iter()
                        .map(|p| graph.property_sources(&site, p))
                        .collect::<Result<Vec<_>, _>>()?
                        .into_iter()
                        .flatten()
                        .collect();
                    let [source] = sources.as_slice() else {
                        return Err(bad("timed context gate input"));
                    };
                    if source.port != OBJECTIVE_ACTIVE
                        || graph.object(&source.site)?.class != "RaceObjectiveEntityData"
                    {
                        return Err(bad("timed context gate is not the objective"));
                    }
                    gated = true;
                    nfs_world::scoring::nodes::IN
                }
                _ => return Err(bad("unsupported timed context source")),
            };
            let sources = graph.event_sources(&site, input)?;
            let [(next, next_port)] = sources.as_slice() else {
                return Err(bad("timed context input count"));
            };
            (site, port) = (next.clone(), *next_port);
        }
        out.push(TimedEvent {
            event: LaunchEvent {
                bus: e.bus,
                ordinal: e.ordinal,
            },
            seconds,
            objective_gated: gated,
        });
    }
    Ok(out)
}

fn timed_messages<S: Source>(
    graph: &mut Graph<S>,
    launcher: &Site,
    branch: &[Node],
) -> Result<Vec<TimedMessage>, Error> {
    let mut out = vec![];
    for sender in branch.iter().filter(|n| {
        n.object.class == MESSAGE_SENDER && n.site.key.0.eq_ignore_ascii_case(&launcher.key.0)
    }) {
        let sources = graph.property_sources(&sender.site, SENDER_ENABLE)?;
        let [source] = sources.as_slice() else {
            return Err(bad("message sender enable input"));
        };
        let enable = graph.object(&source.site)?;
        if enable.class != "BoolEntityData" {
            return Err(bad("message sender enable source"));
        }
        let mut armed = None;
        for (start, start_port) in graph.event_sources(&source.site, BOOL_SET_TRUE)? {
            let (mut site, mut port) = (start, start_port);
            let mut seconds = 0f32;
            for hop in 0.. {
                if hop >= MAX_TIMED_HOPS {
                    return Err(bad("message sender chain bound"));
                }
                let object = graph.object(&site)?;
                let input = match object.class.as_str() {
                    "SimpleGameModeLauncherEntityData"
                        if site == *launcher && port == LAUNCHER_STARTED =>
                    {
                        if armed.replace(seconds).is_some() {
                            return Err(bad("message sender armed twice"));
                        }
                        break;
                    }
                    "DelayEntityData" if port == nfs_world::scoring::nodes::OUT => {
                        let server = matches!(object.fields.get("Realm"),
                            Some(Value::Enum { name: Some(n), .. }) if n == "Realm_Server");
                        let world = matches!(object.fields.get("TimeDeltaType"),
                            Some(Value::Enum { name: Some(n), .. }) if n == "TimeDeltaType_World");
                        let Some(Value::Float32(delay)) = object.fields.get("Delay") else {
                            return Err(bad("message sender delay"));
                        };
                        if !server || !world || !delay.is_finite() || !(0. ..=600.).contains(delay)
                        {
                            return Err(bad("unsupported message sender delay"));
                        }
                        seconds += delay;
                        nfs_world::scoring::nodes::IN
                    }
                    // A property gate's own condition decides; the installed
                    // gates in front of #38/#39 never open (E1026).
                    "LogicPrefabReferenceObjectData" => break,
                    _ => return Err(bad("unsupported message sender source")),
                };
                let sources = graph.event_sources(&site, input)?;
                let [(next, next_port)] = sources.as_slice() else {
                    return Err(bad("message sender chain input count"));
                };
                (site, port) = (next.clone(), *next_port);
            }
        }
        if let Some(seconds) = armed {
            out.push(TimedMessage {
                message: graph.target_field(&sender.site, "MessageAsset")?,
                seconds,
            });
        }
    }
    Ok(out)
}

/// The launcher's client-side launch event: the networked-client row of the
/// intro logic's event table that targets this launcher's LaunchGameMode
/// input. Launchers the server starts itself have no such row (other intro
/// launchers are client-enabled too, E1247), so absence is `None`; a row for
/// a launcher the client cannot run, or a repeated row, is malformed content.
fn launch_event(
    launcher: &Site,
    branch: &[Node],
    events: &[crate::logic_events::Event],
) -> Result<Option<LaunchEvent>, Error> {
    let node = branch
        .iter()
        .find(|n| n.site == *launcher)
        .ok_or_else(|| bad("intro launcher node"))?;
    let client_enabled = match node.object.fields.get("ClientEnabled") {
        Some(Value::Bool(v)) => *v,
        None => false,
        Some(_) => return Err(bad("intro launcher ClientEnabled")),
    };
    let mut found = events.iter().filter(|e| {
        e.delivery == crate::logic_events::Delivery::Client
            && e.target.port == LAUNCH_GAME_MODE
            && e.target.index == launcher.key.1
            && e.target.asset.eq_ignore_ascii_case(&launcher.key.0)
    });
    let Some(event) = found.next() else {
        return Ok(None);
    };
    if found.next().is_some() {
        return Err(bad("intro launcher launch event occurrence"));
    }
    if !client_enabled {
        return Err(bad("intro launcher launch event without ClientEnabled"));
    }
    Ok(Some(LaunchEvent {
        bus: event.bus,
        ordinal: event.ordinal,
    }))
}

fn owned_filters<S: Source>(
    graph: &mut Graph<S>,
    nodes: &[Node],
    branch: &[Node],
    aliases: &BTreeMap<Site, Site>,
) -> Result<Vec<crate::scoring::events::Identity>, Error> {
    let mut result = vec![];
    for node in nodes
        .iter()
        .filter(|n| n.object.class == "ParticipantProviderEventFilterEntityData")
    {
        let ends = links(
            graph,
            &node.site,
            3_062_566_331,
            aliases,
            &mut BTreeSet::new(),
        )?;
        let owner = unique(branch, "ParticipantLogicParticipantProviderEntityData")?;
        if !matches!(ends.as_slice(), [end] if end.port == 0 && end.site == *owner) {
            return Err(bad("intro filter participant owner"));
        }
        result.push(crate::scoring::events::Identity::from(&node.site));
    }
    Ok(result)
}

pub(super) fn unique<'a>(nodes: &'a [Node], class: &str) -> Result<&'a Site, Error> {
    let mut found = nodes.iter().filter(|n| n.object.class == class);
    let site = &found
        .next()
        .ok_or_else(|| bad(&format!("intro mode missing {class}")))?
        .site;
    if found.next().is_some() {
        return Err(bad("intro mode ambiguous class"));
    }
    Ok(site)
}

fn launcher<S: Source>(
    graph: &mut Graph<S>,
    branch: &[Node],
    name: &str,
    asset: Option<&str>,
) -> Result<Site, Error> {
    let mut found = vec![];
    for n in branch.iter().filter(|n| {
        n.object.class == LAUNCHER && asset.is_none_or(|a| n.site.key.0.eq_ignore_ascii_case(a))
    }) {
        if graph.target_field(&n.site, "GameMode")? == (name.into(), 0) {
            found.push(n.site.clone());
        }
    }
    match found.as_slice() {
        [site] => Ok(site.clone()),
        _ => Err(bad("intro mode launcher occurrence")),
    }
}

pub(crate) fn participant_context<S: Source>(
    graph: &mut Graph<S>,
    scene: Site,
    progression: &crate::progression::Rules,
) -> Result<(Vec<Node>, BTreeMap<Site, Site>), Error> {
    let branch = graph.read(Site::root(&progression.intro))?;
    let scene_nodes = graph.read(scene)?;
    let mut spawners = vec![];
    for n in scene_nodes
        .iter()
        .filter(|n| n.object.class == "ParticipantLogicSpawnerEntityData")
    {
        if graph.target_field(&n.site, "ParticipantLogicBlueprint")?
            == (progression.intro.clone(), 0)
        {
            spawners.push(n.site.clone());
        }
    }
    let [spawner] = spawners.as_slice() else {
        return Err(bad("intro participant spawner occurrence"));
    };
    let refs = graph.links(
        unique(&branch, "ParticipantLogicEntityData")?,
        progression.ports["root_channels"],
    )?;
    let targets = graph.links(spawner, progression.ports["spawner_channels"])?;
    let aliases = crate::participant_logic::bind(graph, &branch, refs, targets)?;
    Ok((branch, aliases))
}

/// Resolve the opponent spawner through the selected mode's authored spawn
/// state and its launcher-specific channel bindings.
pub fn roster(
    index: &mut AssetIndex,
    name: &str,
    launcher_asset: &str,
) -> Result<ai::Roster, Error> {
    extract_inner(index, name, Some(launcher_asset), true)?
        .1
        .ok_or_else(|| bad("intro opponent roster missing"))
}

fn opponent_spawner<S: Source>(
    graph: &mut Graph<S>,
    nodes: &[Node],
    aliases: &BTreeMap<Site, Site>,
) -> Result<Site, Error> {
    let state = unique(nodes, "SpawnAiForGameModeStateEntityData")?;
    let ends = links(graph, state, 356_246_362, aliases, &mut BTreeSet::new())?;
    let [end] = ends.as_slice() else {
        return Err(bad("intro opponent spawner occurrence"));
    };
    if graph.object(&end.site)?.class != "SpawnAiForEventEntityData" {
        return Err(bad("intro opponent spawner class"));
    }
    Ok(end.site.clone())
}

/// Follow declared channel ports across the intro's own scene bindings. Direct
/// channel references remain aliases for replication; only link lookup follows
/// their definitions. Repeated occurrences and source order are retained.
pub(super) fn links<S: Source>(
    graph: &mut Graph<S>,
    site: &Site,
    port: u32,
    aliases: &BTreeMap<Site, Site>,
    active: &mut BTreeSet<(Site, u32)>,
) -> Result<Vec<crate::graph::Endpoint>, Error> {
    if active.len() >= 64 || !active.insert((site.clone(), port)) {
        return Err(bad("intro channel link cycle"));
    }
    let actual = aliases.get(site).unwrap_or(site);
    let mut out = vec![];
    for end in graph.links(actual, port)? {
        if end.port == 0 {
            out.push(end);
        } else {
            out.extend(links(graph, &end.site, end.port, aliases, active)?);
        }
        if out.len() > 512 {
            return Err(bad("intro channel link bound"));
        }
    }
    active.remove(&(site.clone(), port));
    Ok(out)
}

/// Select a unique launcher by its authored mode reference. An optional declaring
/// prefab distinguishes the two intro races that intentionally reuse one mode.
/// A scene Boolean notification fed by a participant-in-game-mode property:
/// true while the participant is in a game mode that has any (or, with
/// `all`, every) one of `categories` (category hashes).
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ModeNotification {
    pub serializer: usize,
    pub categories: BTreeSet<u32>,
    pub all: bool,
}
impl ModeNotification {
    /// Whether a mode with `mode` categories satisfies the property.
    pub fn matches(&self, mode: &BTreeSet<u32>) -> bool {
        if self.all {
            self.categories.is_subset(mode)
        } else {
            !self.categories.is_disjoint(mode)
        }
    }
}
/// `BoolPropertyClientNotificationEntityData` link to its participant property.
const NOTIFICATION_PROPERTY: u32 = 2_526_680_631;

impl AssetIndex {
    /// The scene's Boolean notifications that report a participant-in-game-
    /// mode property, by scene serializer. Other notifications are not listed.
    pub fn scene_mode_notifications(
        &mut self,
        scene: &str,
    ) -> Result<Vec<ModeNotification>, Error> {
        let bindings = self.scene_bindings(scene)?;
        let root = Site::root(scene);
        let mut graph = Graph::new(&mut self.assets);
        let mut out = Vec::new();
        for b in bindings
            .iter()
            .filter(|b| b.class == "BoolPropertyClientNotificationEntityData")
        {
            let site = Site {
                key: (b.asset.clone(), b.object),
                ..root.clone()
            };
            let targets = graph.links(&site, NOTIFICATION_PROPERTY)?;
            let [target] = targets.as_slice() else {
                continue;
            };
            let object = graph.object(&target.site)?;
            if object.class != "ParticipantInGameModeBoolPropertyEntityData" {
                continue;
            }
            let all = match object.fields.get("Operation") {
                Some(Value::Enum { name: Some(n), .. }) if n == "GameModeCategoryOperation_Any" => {
                    false
                }
                Some(Value::Enum { name: Some(n), .. }) if n == "GameModeCategoryOperation_All" => {
                    true
                }
                _ => return Err(bad("unsupported participant-in-game-mode operation")),
            };
            let categories = results::categories(&mut graph, &target.site)?;
            if categories.is_empty() {
                return Err(bad("participant-in-game-mode without categories"));
            }
            out.push(ModeNotification {
                serializer: b.serializer,
                categories,
                all,
            });
        }
        Ok(out)
    }
}

pub fn extract(
    index: &mut AssetIndex,
    name: &str,
    launcher_asset: Option<&str>,
) -> Result<Mode, Error> {
    Ok(extract_inner(index, name, launcher_asset, false)?.0)
}

fn extract_inner(
    index: &mut AssetIndex,
    name: &str,
    launcher_asset: Option<&str>,
    include_roster: bool,
) -> Result<(Mode, Option<ai::Roster>), Error> {
    let name = name.to_lowercase();
    if name.is_empty() || name.len() > 512 || name.contains("..") {
        return Err(bad("intro mode name"));
    }
    let progression = index.identity.progression.clone();
    let scene_rules = index.identity.scenes.clone();
    let rules = index.identity.participant_logic.clone();
    let sequence_rules = index.identity.sequences.clone();
    let manager_scene = sequence_rules.manager_scene.clone();
    let rival_links = index.identity.rival_links;
    let ai_links = index.identity.ai_links;
    let startup = index.startup_entries(&scene_rules.level)?;
    let bundle = startup
        .iter()
        .position(|e| {
            e.kind == StartupKind::SubLevel && e.name.eq_ignore_ascii_case(&progression.scene)
        })
        .and_then(|i| u16::try_from(i + 1).ok())
        .ok_or_else(|| bad("intro mode bundle"))?;
    let reference = index.reference(&progression.scene, &name)?;
    let catalog = index.catalog(&progression.scene)?;
    let network = index.network_events(&progression.intro)?;
    let mut graph = Graph::new(&mut index.assets);
    let mut scenes = SceneLookup {
        roots: scene_roots(&mut graph, &scene_rules.level, &startup)?,
        rules: &scene_rules,
        endpoints: BTreeMap::new(),
        loaded: BTreeSet::new(),
    };
    let (branch, aliases) = participant_context(
        &mut graph,
        scenes
            .roots
            .get(&progression.scene)
            .ok_or_else(|| bad("intro mode scene"))?
            .clone(),
        &progression,
    )?;
    let mut parent_fields = BTreeMap::new();
    for n in &branch {
        if progression
            .classes
            .get(&n.object.class)
            .ok_or_else(|| bad("intro mode parent class"))?
            .is_some()
        {
            parent_fields.insert(n.site.clone(), parent_fields.len());
        }
    }
    let launcher = launcher(&mut graph, &branch, &name, launcher_asset)?;
    let launch_event = launch_event(&launcher, &branch, &network)?;
    let timed_events = timed_events(&mut graph, &launcher, &branch, &network, GATE_PREFAB)?;
    let timed_messages = timed_messages(&mut graph, &launcher, &branch)?;
    let categories = {
        let mut details = branch.iter().filter(|n| {
            n.object.class == "EventDetailsEntityData"
                && n.site.key.0.eq_ignore_ascii_case(&launcher.key.0)
        });
        match (details.next(), details.next()) {
            (Some(node), None) => results::categories(&mut graph, &node.site.clone())?,
            (None, _) => BTreeSet::new(),
            _ => return Err(bad("intro launcher event details occurrence")),
        }
    };
    let nodes = graph.read(Site::root(&name))?;
    let (bus_count, field_sites) = fields(&nodes, &rules, "GameModeEntityData")?;
    let channels: Vec<_> = field_sites
        .iter()
        .filter(|(_, _, k)| *k == Kind::RpcReference)
        .map(|(s, c, _)| (s.clone(), c.clone()))
        .collect();
    let targets = links(
        &mut graph,
        &launcher,
        rules.spawner_channels,
        &aliases,
        &mut BTreeSet::new(),
    )?;
    let bound = bind_targets(&mut graph, &channels, &field_sites[0].0, &rules, &targets)?;
    let mut wire = BTreeMap::new();
    let mut logical = BTreeMap::new();
    for ((source, _), target) in channels.iter().zip(bound) {
        let binding = if let Some(&serializer) = parent_fields.get(&target) {
            Binding::Participant { serializer }
        } else {
            let (content_key, serializer) = scenes.endpoint(&mut graph, &target)?;
            Binding::Scene {
                content_key,
                serializer,
            }
        };
        wire.insert(source.clone(), binding);
        let definition = aliases.get(&target).unwrap_or(&target).clone();
        let owner = if definition == target {
            binding
        } else {
            let (content_key, serializer) = scenes.endpoint(&mut graph, &definition)?;
            Binding::Scene {
                content_key,
                serializer,
            }
        };
        logical.insert(source.clone(), (definition, owner));
    }
    // Keep parent aliases available when nested links traverse a second channel.
    for (source, target) in &aliases {
        let (content_key, serializer) = scenes.endpoint(&mut graph, target)?;
        logical.insert(
            source.clone(),
            (
                target.clone(),
                Binding::Scene {
                    content_key,
                    serializer,
                },
            ),
        );
    }
    let mut lifecycle = lifecycle::extract(&mut graph, &field_sites)?;
    let shutdown = shutdown::read(
        &mut graph,
        &nodes,
        &logical,
        &lifecycle,
        &field_sites,
        progression.ports["stable_id"],
    )?;
    let shutdown_row = match &shutdown {
        None => None,
        Some(binding) => {
            let mut rows = network.iter().filter(|e| {
                e.delivery == crate::logic_events::Delivery::ClientAndServer
                    && e.source.index == binding.compare.index
                    && e.source.asset.eq_ignore_ascii_case(&binding.compare.asset)
                    && e.source.port == 2_861_454_674
            });
            match (rows.next(), rows.next()) {
                (Some(e), None) => Some(LaunchEvent {
                    bus: e.bus,
                    ordinal: e.ordinal,
                }),
                (None, _) => None,
                _ => return Err(bad("intro shutdown row occurrence")),
            }
        }
    };
    let owned_filters = owned_filters(
        &mut graph,
        &nodes,
        &branch,
        &logical
            .iter()
            .map(|(s, (t, _))| (s.clone(), t.clone()))
            .collect(),
    )?;
    lifecycle.bindings.channels = lifecycle::channels::read(
        &mut graph,
        &logical
            .iter()
            .filter(|(s, _)| wire.contains_key(*s))
            .map(|(s, t)| (s.clone(), t.clone()))
            .collect(),
    )?;
    lifecycle::resolve_configurations(&mut lifecycle, &mut graph, &field_sites, &logical)?;
    lifecycle::resolve_imports(
        &mut lifecycle,
        &mut graph,
        &field_sites,
        &logical,
        |g, s| scenes.endpoint(g, s),
    )?;
    let mut checkpoints = vec![];
    let mut points = vec![];
    let mut checkpoint_points = vec![];
    let waypoint_channels: Vec<_> = channels
        .iter()
        .filter(|(_, c)| c == "WaypointListChannelReferenceEntityData")
        .collect();
    let laps = match waypoint_channels.as_slice() {
        [] => 1,
        [(site, _)] => {
            let channel = &logical
                .get(site)
                .ok_or_else(|| bad("intro waypoint binding"))?
                .0;
            let laps = route::laps(&mut graph, channel)?;
            let port = one_port(&mut graph, channel)?;
            for end in links(&mut graph, channel, port, &aliases, &mut BTreeSet::new())? {
                if graph.object(&end.site)?.class != CHECKPOINT {
                    return Err(bad("intro waypoint class"));
                }
                checkpoints.push(scenes.endpoint(&mut graph, &end.site)?);
                points.push(route::point(&mut graph, &end.site)?);
                checkpoint_points.push(route::checkpoint(&mut graph, &end.site)?);
            }
            if checkpoints.is_empty()
                || checkpoints.len() > MAX_CHECKPOINTS
                || checkpoints.iter().collect::<BTreeSet<_>>().len() != checkpoints.len()
            {
                return Err(bad("intro waypoint route bound"));
            }
            laps
        }
        _ => return Err(bad("intro waypoint channels")),
    };
    let managers = graph.read(
        scenes
            .roots
            .get(&manager_scene)
            .ok_or_else(|| bad("intro manager scene"))?
            .clone(),
    )?;
    let roster = if include_roster {
        let aliases = logical
            .iter()
            .map(|(s, (t, _))| (s.clone(), t.clone()))
            .collect();
        let spawner = opponent_spawner(&mut graph, &nodes, &aliases)?;
        let mut roster = ai::extract_spawner(&mut graph, &spawner, &managers, rival_links)?;
        roster.managers = Some(crate::ai::managers(
            &mut graph,
            &mut scenes,
            unique(&managers, "AiParticipantManagerEntityData")?,
            unique(&managers, "AiActorManagerEntityData")?,
            ai_links,
        )?);
        Some(roster)
    } else {
        None
    };
    let mut root_bindings = [(0, 0); 3];
    for (slot, class) in MANAGER_CLASSES.iter().enumerate() {
        root_bindings[slot] = scenes.endpoint(&mut graph, unique(&managers, class)?)?;
    }
    let sub_id = embedded_bus(&managers, unique(&managers, MANAGER_CLASSES[1])?)?;
    let (mut sequences, mut logics) = spawned::extract(
        &mut graph,
        &mut scenes,
        spawned::Context {
            mode_nodes: &nodes,
            mode_fields: &field_sites,
            parent_fields: &parent_fields,
            aliases: &aliases,
            bound: &logical,
            rules: &rules,
            sequences: &sequence_rules,
            lifecycle: &lifecycle,
        },
    )?;
    let recovery = recovery::extract(&nodes)?;
    let drift = route::drift(&nodes)?;
    let pacing = pacing::extract(&mut graph, &nodes, &logical)?;
    let standings_interval = standings::interval(&mut graph, &nodes)?;
    let completion = results::read(
        &mut graph,
        &branch,
        &aliases,
        &lifecycle,
        progression.ports["stable_id"],
    )?;
    let fields = field_sites
        .iter()
        .map(|(s, c, k)| {
            Ok(Field {
                kind: *k,
                class: c.clone(),
                asset: s.key.0.clone(),
                object: s.key.1,
                binding: wire.get(s).copied(),
                mirrors: mirrored(&mut graph, s)?,
            })
        })
        .collect::<Result<_, Error>>()?;
    drop(graph);
    for child in logics
        .iter_mut()
        .chain(sequences.iter_mut().map(|s| &mut s.layout))
    {
        let r = index.reference(&progression.scene, &child.blueprint)?;
        child.asset = Asset {
            bundle,
            type_id: u16::try_from(r.class_id).map_err(|_| bad("intro child class"))?,
            local_index: u16::try_from(r.local_index).map_err(|_| bad("intro child ordinal"))?,
        };
        child.catalog = catalog.clone();
        child.profile()?;
    }
    let layout = Layout {
        blueprint: name,
        asset: Asset {
            bundle,
            type_id: u16::try_from(reference.class_id).map_err(|_| bad("intro mode class"))?,
            local_index: u16::try_from(reference.local_index)
                .map_err(|_| bad("intro mode ordinal"))?,
        },
        catalog,
        bus_count,
        sub_id,
        occurrence: 0,
        fields,
    };
    layout.profile()?;
    Ok((
        Mode {
            shutdown,
            shutdown_row,
            owned_filters,
            completion,
            sequences,
            logics,
            launcher: *parent_fields
                .get(&launcher)
                .ok_or_else(|| bad("intro launcher serializer"))?,
            launch_event,
            timed_events,
            timed_messages,
            prefab: launcher.key.0.to_lowercase(),
            categories,
            game_mode: GameMode {
                lifecycle,
                recovery,
                layout,
                root_bindings,
                checkpoints,
                points,
                checkpoint_points,
                drift,
                pacing,
                standings_interval,
                laps,
            },
        },
        roster,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::tests::{Memory, edge, local, ptr};
    fn site(asset: &str, i: usize) -> Site {
        Site {
            key: (asset.into(), i),
            ..Site::root(asset)
        }
    }

    #[test]
    fn mode_notifications_match_any_or_all_of_their_categories() {
        let any = ModeNotification {
            serializer: 2,
            categories: BTreeSet::from([1, 2]),
            all: false,
        };
        let all = ModeNotification {
            all: true,
            ..any.clone()
        };
        assert!(any.matches(&BTreeSet::from([2, 9])));
        assert!(!any.matches(&BTreeSet::from([9])));
        assert!(!all.matches(&BTreeSet::from([2, 9])));
        assert!(all.matches(&BTreeSet::from([1, 2, 9])));
        assert!(!any.matches(&BTreeSet::new()));
    }

    #[test]
    fn timed_context_triggers_follow_the_launcher_start_through_delays_and_the_objective_gate() {
        let id = |v: u32| {
            Value::Struct(nfs_frostbite::ebx::Fields(vec![(
                "Id".into(),
                Value::UInt32(v),
            )]))
        };
        let row = |s: usize, se: u32, t: usize, te: u32| {
            Value::Struct(nfs_frostbite::ebx::Fields(vec![
                ("Source".into(), local(s)),
                ("Target".into(), local(t)),
                ("SourceEvent".into(), id(se)),
                ("TargetEvent".into(), id(te)),
            ]))
        };
        let (inp, out) = (
            nfs_world::scoring::nodes::IN,
            nfs_world::scoring::nodes::OUT,
        );
        let realm = |r: &str| Value::Enum {
            value: 0,
            name: Some(r.into()),
        };
        let delay = |seconds: f32| {
            vec![
                ("Delay", Value::Float32(seconds)),
                ("Realm", realm("Realm_Server")),
                ("TimeDeltaType", realm("TimeDeltaType_World")),
            ]
        };
        let build = |rows: Vec<Value>| {
            let mut m = Memory::default();
            m.put(
                "p",
                0,
                "LogicPrefabBlueprint",
                &[
                    ("EventConnections", Value::Array(rows)),
                    (
                        "PropertyConnections",
                        Value::Array(vec![edge(local(5), OBJECTIVE_ACTIVE, local(4), 77)]),
                    ),
                ],
            );
            m.put("p", 1, "SimpleGameModeLauncherEntityData", &[]);
            m.put("p", 2, "DelayEntityData", &delay(15.));
            m.put("p", 3, "DelayEntityData", &delay(120.));
            m.put(
                "p",
                4,
                "LogicPrefabReferenceObjectData",
                &[("Blueprint", ptr("g", 0))],
            );
            m.put("p", 5, "RaceObjectiveEntityData", &[]);
            m.put("p", 6, "ContextInterfaceEntityData", &[]);
            m.put("p", 7, "ContextInterfaceEntityData", &[]);
            m.put("g", 0, "LogicPrefabBlueprint", &[]);
            m
        };
        let rows = vec![
            row(1, LAUNCHER_STARTED, 2, inp),
            row(2, out, 3, inp),
            row(3, out, 4, inp),
            row(2, out, 6, CONTEXT_TRIGGER),
            row(4, out, 7, CONTEXT_TRIGGER),
        ];
        let endpoint = |index: usize, class: &str, port: u32| crate::logic_events::Endpoint {
            asset: "p".into(),
            index,
            class: class.into(),
            port,
            blueprint: None,
            presentation_key: None,
        };
        let network = |source: usize, target: usize, ordinal: u32| crate::logic_events::Event {
            bus: 3,
            ordinal,
            delivery: crate::logic_events::Delivery::Client,
            source: endpoint(source, "x", out),
            target: endpoint(target, "ContextInterfaceEntityData", CONTEXT_TRIGGER),
        };
        let mut m = build(rows.clone());
        let mut graph = Graph::new(&mut m);
        let branch: Vec<Node> = (1..=7)
            .map(|i| Node {
                site: site("p", i),
                object: graph.object(&site("p", i)).unwrap(),
            })
            .collect();
        let events = vec![network(2, 6, 7), network(4, 7, 11)];
        let timed = timed_events(&mut graph, &site("p", 1), &branch, &events, "g").unwrap();
        assert_eq!(
            timed,
            vec![
                TimedEvent {
                    event: LaunchEvent { bus: 3, ordinal: 7 },
                    seconds: 15.,
                    objective_gated: false
                },
                TimedEvent {
                    event: LaunchEvent {
                        bus: 3,
                        ordinal: 11
                    },
                    seconds: 135.,
                    objective_gated: true
                },
            ]
        );
        // A context trigger the launcher does not start is not silently timed.
        let mut m = build(rows[1..].to_vec());
        let mut graph = Graph::new(&mut m);
        assert!(timed_events(&mut graph, &site("p", 1), &branch, &events, "g").is_err());
        // Neither is a gate on something other than the objective.
        let mut m = build(rows.clone());
        m.put("p", 5, "BoolEntityData", &[]);
        let mut graph = Graph::new(&mut m);
        assert!(timed_events(&mut graph, &site("p", 1), &branch, &events, "g").is_err());
        // Another prefab's triggers are not this launcher's.
        let other = vec![crate::logic_events::Event {
            target: crate::logic_events::Endpoint {
                asset: "q".into(),
                ..endpoint(6, "ContextInterfaceEntityData", CONTEXT_TRIGGER)
            },
            ..network(2, 6, 7)
        }];
        let mut m = build(rows);
        let mut graph = Graph::new(&mut m);
        assert!(
            timed_events(&mut graph, &site("p", 1), &branch, &other, "g")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn filter_resolves_exact_parent_provider_through_its_bound_channel() {
        let mut m = Memory::default();
        m.put(
            "a",
            0,
            "Blueprint",
            &[(
                "LinkConnections",
                Value::Array(vec![edge(local(1), 3_062_566_331, local(2), 17)]),
            )],
        );
        m.put("a", 1, "ParticipantProviderEventFilterEntityData", &[]);
        m.put("a", 2, "LinkedSchematicChannelReferenceEntityData", &[]);
        m.put(
            "b",
            0,
            "Blueprint",
            &[(
                "LinkConnections",
                Value::Array(vec![edge(local(1), 17, local(2), 0)]),
            )],
        );
        m.put("b", 1, "LinkedSchematicChannelEntityData", &[]);
        m.put("b", 2, "ParticipantLogicParticipantProviderEntityData", &[]);
        m.put("b", 3, "ParticipantLogicParticipantProviderEntityData", &[]);
        let nodes = vec![Node {
            site: site("a", 1),
            object: m.object(&("a".into(), 1)).unwrap(),
        }];
        let owner = Node {
            site: site("b", 2),
            object: m.object(&("b".into(), 2)).unwrap(),
        };
        let aliases = BTreeMap::from([(site("a", 2), site("b", 1))]);
        let mut g = Graph::new(&mut m);
        assert_eq!(
            owned_filters(&mut g, &nodes, std::slice::from_ref(&owner), &aliases).unwrap(),
            vec![crate::scoring::events::Identity::from(&site("a", 1))]
        );
        assert!(
            owned_filters(
                &mut g,
                &nodes,
                std::slice::from_ref(&owner),
                &BTreeMap::new()
            )
            .is_err()
        );
        let foreign = Node {
            site: site("b", 3),
            object: owner.object.clone(),
        };
        assert!(owned_filters(&mut g, &nodes, &[foreign], &aliases).is_err());
        assert!(owned_filters(&mut g, &nodes, &[owner.clone(), owner], &aliases).is_err());
    }

    #[test]
    fn launch_event_follows_a_client_enabled_launchers_networked_row() {
        use crate::logic_events::{Delivery, Endpoint, Event};
        let mut m = Memory::default();
        m.put("p", 0, "ParticipantLogicBlueprint", &[]);
        m.put("p", 1, LAUNCHER, &[("ClientEnabled", Value::Bool(true))]);
        m.put("p", 2, LAUNCHER, &[]);
        m.put("p", 3, LAUNCHER, &[("ClientEnabled", Value::Int32(1))]);
        m.put("p", 4, LAUNCHER, &[("ClientEnabled", Value::Bool(true))]);
        let mut node = |i: usize| Node {
            site: site("p", i),
            object: m.object(&("p".into(), i)).unwrap(),
        };
        let branch = vec![node(1), node(2), node(3), node(4)];
        let endpoint = |index: usize, port: u32| Endpoint {
            asset: "P".into(),
            index,
            class: LAUNCHER.into(),
            port,
            blueprint: None,
            presentation_key: None,
        };
        let event = |delivery, index, port, bus, ordinal| Event {
            bus,
            ordinal,
            delivery,
            source: endpoint(0, 0),
            target: endpoint(index, port),
        };
        let events = vec![
            event(Delivery::ClientAndServer, 1, LAUNCH_GAME_MODE, 8, 3),
            event(Delivery::Client, 1, 5, 8, 4),
            event(Delivery::Client, 1, LAUNCH_GAME_MODE, 8, 7),
            event(Delivery::Client, 2, LAUNCH_GAME_MODE, 3, 2),
            event(Delivery::Client, 3, LAUNCH_GAME_MODE, 3, 5),
        ];
        assert_eq!(
            launch_event(&site("p", 1), &branch, &events).unwrap(),
            Some(LaunchEvent { bus: 8, ordinal: 7 })
        );
        // A client-enabled launcher the server starts has no networked row
        // (installed first-drive and race launchers): no launch event.
        assert_eq!(launch_event(&site("p", 4), &branch, &events).unwrap(), None);
        assert_eq!(
            launch_event(&site("p", 1), &branch, &events[..2]).unwrap(),
            None
        );
        // A row for a launcher the client cannot run, a malformed flag, an
        // unknown launcher and a repeated row are errors.
        assert!(launch_event(&site("p", 2), &branch, &events).is_err());
        assert!(launch_event(&site("p", 3), &branch, &events).is_err());
        assert!(launch_event(&site("p", 9), &branch, &events).is_err());
        let mut twice = events.clone();
        twice.push(events[2].clone());
        assert!(launch_event(&site("p", 1), &branch, &twice).is_err());
    }

    #[test]
    fn launcher_occurrence_is_scoped_and_ambiguous_modes_are_rejected() {
        let mut m = Memory::default();
        m.put("m", 0, "GameModeBlueprint", &[]);
        let mut nodes = vec![];
        for asset in ["a", "b"] {
            m.put(asset, 1, LAUNCHER, &[("GameMode", ptr("m", 0))]);
            nodes.push(Node {
                site: site(asset, 1),
                object: m.object(&(asset.into(), 1)).unwrap(),
            });
        }
        let mut g = Graph::new(&mut m);
        assert!(launcher(&mut g, &nodes, "m", None).is_err());
        assert!(launcher(&mut g, &nodes, "missing", Some("a")).is_err());
        assert_eq!(
            launcher(&mut g, &nodes, "m", Some("a")).unwrap(),
            site("a", 1)
        );
    }

    #[test]
    fn opponents_follow_the_selected_spawn_state_binding_and_reject_duplicates() {
        let mut m = Memory::default();
        m.put(
            "a",
            0,
            "Blueprint",
            &[(
                "LinkConnections",
                Value::Array(vec![
                    edge(local(1), 356_246_362, local(2), 70),
                    edge(local(3), 70, local(5), 0),
                    edge(local(4), 70, local(6), 0),
                ]),
            )],
        );
        m.put("a", 1, "SpawnAiForGameModeStateEntityData", &[]);
        m.put("a", 2, "LinkedSchematicChannelReferenceEntityData", &[]);
        for i in [3, 4] {
            m.put("a", i, "LinkedSchematicChannelEntityData", &[]);
        }
        for i in [5, 6] {
            m.put("a", i, "SpawnAiForEventEntityData", &[]);
        }
        let nodes = vec![Node {
            site: site("a", 1),
            object: m.object(&("a".into(), 1)).unwrap(),
        }];
        let mut g = Graph::new(&mut m);
        for (binding, expected) in [(3, 5), (4, 6)] {
            assert_eq!(
                opponent_spawner(
                    &mut g,
                    &nodes,
                    &BTreeMap::from([(site("a", 2), site("a", binding))])
                )
                .unwrap(),
                site("a", expected)
            );
        }
        assert!(opponent_spawner(&mut g, &nodes, &BTreeMap::new()).is_err());
        assert!(
            opponent_spawner(
                &mut g,
                &[nodes[0].clone(), nodes[0].clone()],
                &BTreeMap::new()
            )
            .is_err()
        );
    }

    #[test]
    fn channel_alias_links_preserve_order_and_reject_cycles() {
        let mut m = Memory::default();
        m.put(
            "a",
            0,
            "Blueprint",
            &[(
                "LinkConnections",
                Value::Array(vec![
                    edge(local(1), 10, local(2), 20),
                    edge(local(1), 10, local(5), 0),
                    edge(local(3), 20, local(4), 0),
                    edge(local(6), 30, local(2), 30),
                ]),
            )],
        );
        for i in 1..=6 {
            m.put("a", i, "LinkedSchematicChannelEntityData", &[]);
        }
        m.put("a", 2, "LinkedSchematicChannelReferenceEntityData", &[]);
        let aliases = BTreeMap::from([(site("a", 2), site("a", 3))]);
        let mut g = Graph::new(&mut m);
        assert_eq!(
            links(&mut g, &site("a", 1), 10, &aliases, &mut BTreeSet::new())
                .unwrap()
                .iter()
                .map(|e| e.site.key.1)
                .collect::<Vec<_>>(),
            [4, 5]
        );
        let cycle = BTreeMap::from([(site("a", 2), site("a", 6))]);
        assert!(links(&mut g, &site("a", 6), 30, &cycle, &mut BTreeSet::new()).is_err());
    }

    #[test]
    fn wire_binding_keeps_parent_reference_and_uses_each_occurrence_once() {
        let mut m = Memory::default();
        m.put("s", 0, "SchematicChannelAsset", &[]);
        let rules = crate::BuildIdentity::supported().participant_logic;
        m.put(
            "a",
            0,
            "Blueprint",
            &[(
                "LinkConnections",
                Value::Array(vec![
                    edge(local(1), rules.root_channels, local(2), 0),
                    edge(local(1), rules.root_channels, local(3), 0),
                ]),
            )],
        );
        m.put("a", 1, "GameModeEntityData", &[]);
        for i in [2, 3, 4, 5] {
            m.put(
                "a",
                i,
                "LinkedSchematicChannelReferenceEntityData",
                &[("ChannelAsset", ptr("s", 0))],
            );
        }
        let refs = vec![
            (
                site("a", 2),
                "LinkedSchematicChannelReferenceEntityData".into(),
            ),
            (
                site("a", 3),
                "LinkedSchematicChannelReferenceEntityData".into(),
            ),
        ];
        let targets = vec![
            crate::graph::Endpoint {
                site: site("a", 5),
                port: 0,
            },
            crate::graph::Endpoint {
                site: site("a", 4),
                port: 0,
            },
        ];
        let mut g = Graph::new(&mut m);
        assert_eq!(
            bind_targets(&mut g, &refs, &site("a", 1), &rules, &targets).unwrap(),
            [site("a", 5), site("a", 4)]
        );
        assert!(bind_targets(&mut g, &refs, &site("a", 1), &rules, &targets[..1]).is_err());
    }
}
