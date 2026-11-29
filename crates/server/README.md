# nfs-server

Owned local control services and world networking for NFS 2015. This crate
contains the runnable server, a sans-IO control session and the Tokio socket
edge. All first-party dependencies are in this workspace. It has no dependency
on a recorder, private repository, capture manifest or captured reply store.

The server generates replies from deployment policy, local identity, account
state and static content. This is an incremental implementation: unsupported
routes are reported rather than answered with invented success. A successful
start or automated test does not establish complete gameplay or launcher
independence. The repository does not distribute game content or an account
profile. The [`nfs-afterhours` launcher](../../docs/LOCAL-LAUNCHER.md) derives content from
the owner's supported installation and creates a separate local account;
the complete prologue and several garage mutations are still incomplete.

Temporary opening cars use the shared world-car constructor with an empty
nitrous meter and their native initial audio flags. These initial states remain
separate from owned cars and roaming rivals. Their construction does not grant
inventory or activate a prologue session.

## Build and start

`story --root <data-directory> --local-account <id> --progression-content <file>
--preview <checkpoint>` inspects an existing account and returns a JSON preview.
Checkpoint names are native objective IDs written as exact decimal strings, or
`after-intro`. The preview binds the exact save file, account, generation, target and prepared
rules to a plan hash. Restart points remain disabled until their gameplay path
is implemented and validated; this development build refuses every apply.

The edit transaction is implemented and tested with constructed supported points.
`--apply <checkpoint> --expected-generation <generation> --plan-id <hash>` takes
the launcher's data lock and an exclusive per-account process lease. Running
servers and offline bank/REP writers share that lease; read-only views remain
available. An active owner, stale preview or changed rules refuse the edit.
Before one atomic objective/provenance/receipt commit, the server copies the full
SQLite account, including committed WAL pages, into a standalone database under
`artifacts/story-backups/<backup-id>/`. The synced manifest records its account,
generation, plan and SHA-256. Existing backups are never replaced. Failed commits
leave the original save and completed backup intact; retries create a fresh backup.
An exact retry after success verifies the durable receipt and backup without
applying effects again. Story skips award no cash, REP or items.

The launcher exposes this interface through `story --preview` and `story --apply`;
the graphical launcher never writes the account database itself. Backup retention
and restoration are operator-managed while the game/server are stopped. Backup
and failure tests establish transaction behavior, not playable prologue support.

For ordinary startup, follow the [launcher instructions](../../docs/LOCAL-LAUNCHER.md).
The options below document the server interface for developers and custom hosts.
`prepare-local --game-dir <installation> --root <data-directory>` generates the
launcher's policies and installed garage lifecycle without starting services or
modifying an account. Account creation remains a separate transaction.

Install the [build prerequisites](../../docs/LOCAL-LAUNCHER.md#install-the-build-tools)
and use the toolchain selected by the workspace. The vendored OpenSSL build needs
a C compiler and Perl; Windows also needs MSVC Build Tools and NASM. No executable
is shipped. For a development build, run from this checkout:

```sh
cargo build -p nfs-server --locked
cargo run -p nfs-server --locked -- --help
```

The executable is `target/debug/nfs-server` (`.exe` on Windows). It can be copied
to a deployment directory. Its working directory need not contain this source
tree. It listens on IPv4 loopback unless `--listen <address>` names one IPv4
address of this computer, which every listener then binds and the server
advertises to the game (redirector reply and its QoS certificate,
pre-authentication URLs and latency site, post-auth telemetry and ticker,
world host address); a loopback listener serves
only this computer, one on a network address serves that network. No EA
authentication, telemetry, DNS lookup or hosted database is used by the
server. Client activation and launching
remain separate concerns.

Create a deployment directory with `artifacts/`, `artifacts/runs/` and a private
configuration directory. Pass `--root <deployment-directory>` and
`--output <absolute-path-to-artifacts/runs/new-run>`. The output parent must
already exist; the final run directory must not. Configuration paths are
relative to `--root`, or may be absolute. `--state-directory` must be a relative
path under `artifacts/`, for example `artifacts/state`.

`--local-account` selects a nonzero 32-digit hexadecimal storage identifier.
The account database holds identity, entitlement grants, kickback, speedwall,
settings, inventory, garage slots and progression tables. Existing state is durable and
must be preserved across restarts. Initial inventory content is applied only
through the account initialization rules; changing content does not reset an
existing account.

Stop older servers and back up the state directory before upgrading. Schema v4
adds the service-state tables without replacing inventory, garage or progression.
For the first upgrade, the existing `--local-identity`, `--entitlement-state`,
`--kickback-state`, `--speedwall-state` and `--user-settings` options supply
validated imports for absent domains. The identity and grants must match the
selected storage account. All candidate domains validate before any are imported.
Legacy settings SQLite takes precedence over legacy settings JSON and the seed;
its revision survives migration and the old file is left intact.

On subsequent starts these five import options may be omitted. Database values
take precedence even when an import path is provided, changed or no longer exists.
Missing or malformed database state fails startup rather than creating guessed
defaults.

## Run only the server

```sh
nfs-afterhours serve --game-dir <installation> --data-dir <dedicated directory>
```

`serve` runs `prepare-local`, creates the account on first use, starts this
server on loopback with the generated policy and supervises it until it exits,
a stop is requested (`nfs-afterhours stop`) or Ctrl+C. It works on Windows,
Linux and macOS and never launches or routes the game. Use a dedicated
developer data directory; do not open an account already in use by another
server or launcher session. The LSX port is left disabled in this mode.

To assemble the server command line yourself, read the generated policy paths
from `prepare-local` and pass each file as `--<name>`, skipping
`account-policy`, together with `--root`, `--output`, `--game-dir`,
`--state-directory artifacts/account`, `--local-account <id from account.json>`
and the `--owned-*` flags. The launcher's `server_arguments` in
`crates/launcher/src/supervisor/live.rs` is the reference for the exact set.

The first JSON output line has `ready: true` and the actual listener addresses;
diagnostics remain in the terminal. Ports are allocated on loopback. Press
**Ctrl+C** to stop a standalone server. Launcher `status`/`stop` manage
launcher-owned sessions, not a server you started by hand. Metadata recordings
are under the new `artifacts/runs/<id>/` directory; request payload recording
stays off. Keep the data directory to preserve the account. Server readiness
alone does not establish that a game can connect or play.

## Create a local account

The one-shot command uses OS randomness for a new storage key and distinct local
persona/account IDs. It opens no listeners and contacts no external services:

```sh
nfs-server create-account --name "New Driver" --state-directory artifacts/new-account --account-policy config/account-policy.json --item-content config/items.json --persistent-content config/tables.json
```

Instead of `--item-content` and `--persistent-content`, pass `--game-dir
<installation>` (optionally `--content-cache <directory>`, default
`artifacts/content`) to build both from the player's game files; see
[Game content](#game-content).

`--progression post-intro` saves the account past the official prologue: every
intro objective is stored completed and the main objectives it activates are
stored active, so the client plays the open world normally and enters the
garage on its prompt instead of automatically, as the prologue's "drive to the
garage" step does. With explicit content files it needs `--progression-content
<file>`; with `--game-dir` the generated content is used. The default,
`--progression fresh`, keeps the asset-default tables, i.e. the start of the
prologue, whose scripted events this server does not run.

With `--game-dir`, `--starting-resources tester` initializes REP at one level
below the installed cap and cash at $10,000,000. The launcher selects this for
new tester accounts. The standalone command defaults to `--starting-resources
standard`, retaining the ordinary initial state. The tester preset requires
installed REP thresholds, uses the canonical bank/REP operations in memory,
and publishes resources in the same transaction as the new account. It does
not replay earned rewards or complete more objectives. The JSON creation result
includes `starting_level` and `starting_cash` (null for the standard preset).
Existing directories are still refused; no saved account is modified.

All paths follow the current directory. The parent of `--state-directory` must
exist and the final directory must be new. Names are nonempty UTF-8, at most 32
bytes, with no control characters. The JSON result contains `created: true` and
the `local_account` key to use with the ordinary server command. Preserve this
directory; a repeated creation command refuses to replace it.

The account policy has exactly `format: "nfs-fresh-account-policy"`, `version: 1`,
`build_sha256`, `screenshot_count_max`, and `entitlements`. The latter contains
`scopes` and `grants`, using the [entitlement state schema](../services/src/entitlements.rs)
with `id` and `persona_id` omitted from each grant. Grant IDs are newly allocated;
these supported grants are account-wide, with persona zero. Dates, status and
counts are explicit local license policy. No base-game or DLC entitlement list
is bundled or inferred from an existing profile.

Creation validates all content in memory, initializes inventory through the Items
recipe and progression through typed asset defaults, then commits them together
with identity, grants, empty settings, zero screenshot counters, no winner and
empty speedwall rows in one SQLite transaction. Existing stores are ineligible.
An allocated directory can remain after an I/O failure for diagnosis. Initial
vehicle choice follows the configured recipe and existing local garage policy.

This provides independent local state, not the official prologue award flow.
Empty menu state and first-login behavior still require client validation. A new
account's empty state is answered without invented values: a license declaration
naming no license receives the observed empty acknowledgement, a settings read of
an absent key answers `UTIL_USS_RECORD_NOT_FOUND`, and a missing kickback winner
answers `KICKBACK_ERR_NOT_FOUND` (codes from the client's error-name tables).
A missing speedwall row remains unsupported.

Leaving the current world (`4/22 leaveGameByGroup`) answers an empty
acknowledgement and a player-removed notification (`PLAYER_LEFT`) for the current
G2 and persona; disconnected reports for the current G1 self mesh and G2 host mesh
receive empty acknowledgements. Departure state commits after the write. It does
not re-enter, create or destroy a group.

## Configuration contract

The CLI requires all control families below. Missing or invalid policy fails
before the readiness announcement. JSON loaders reject unsupported versions,
unknown fields and out-of-bounds collections. Build-specific content checks
the supported image hash exposed by `nfs_services::SUPPORTED_BUILD_SHA256`.
The linked loaders define the exact versioned field schemas.

| Options | Input and schema |
| --- | --- |
| `--bootstrap-config` | Local bootstrap values; endpoints are bound from listeners ([loader](../services/src/bootstrap/content.rs)) |
| `--auth-config` | Authentication policy; identity comes from SQLite ([authentication](../services/src/authentication.rs)) |
| `--local-identity` | Optional one-time account/persona/name import ([account state](../services/src/account_state.rs)) |
| `--group-policy` | Group configuration ([group](../services/src/group.rs)) |
| `--matchmaking-admission`, `--matchmaking-policy` | Admission and status policies ([admission](../services/src/matchmaking.rs), [status](../services/src/matchmaking_status.rs)) |
| `--world-policy` | Allocation/setup policy ([world setup](../services/src/world_setup.rs)) |
| `--control-catalogs` | Typed static menu/catalog content ([catalogs](../services/src/control_catalogs.rs)) |
| `--entitlement-state`, `--kickback-state`, `--speedwall-state` | Optional one-time imports ([entitlements](../services/src/entitlements.rs), [kickback](../services/src/kickback.rs), [speedwall](../services/src/speedwall.rs)) |
| `--item-licenses` | Static item license definitions ([licenses](../services/src/item_licenses.rs)) |
| `--user-settings` | Optional initial settings import; durable SQLite values take precedence ([settings](../services/src/user_settings.rs)) |
| `--stat-definitions`, `--challenge-content` | Definitions used with current account views ([stats](../services/src/stats.rs), [challenges](../services/src/challenges.rs)) |
| `--owned-menu-awards`, `--owned-local-social` | Enable current award reads and the bounded single-account social model |

## Game content

Prepare the supported files independently, before configuring a server or account:

```sh
nfs-server prepare-content --game-dir "F:/EA Games/Need for Speed" --root data
```

This opens no listeners and prints JSON with `prepared`, the `install_content`
cache identity and a `files` map of absolute paths. `--content-cache` selects a
different cache; both it and a relative game path follow `--root` (default `.`).
Only the installation-derived files listed in [nfs-content](../content/README.md)
and waiting/exit sequence definitions are prepared. Garage logic, challenges and
service policy are still supplied separately. Account state is created separately.

`--game-dir <installation>` replaces `--item-content`, `--persistent-content` and
`--world-mac-template` (passing both forms is an error). On the first start the
server reads the installation with [nfs-content](../content/README.md) before it
binds any listener: it checks the supported executable, builds the item
definitions, persistent-table schemas and world MAC template, validates them
through their loaders and caches them under `--content-cache` (default
`artifacts/content`, relative to `--root`). Later starts verify and reuse that
entry; a patched or repaired installation produces a new one. The readiness
line reports the entry as `install_content` (`fingerprint`, `built`,
`directory`). It also supplies `--stat-definitions` when that option is absent:
progression and reputation Stats groups use the installed column names and
defaults. An explicit Stats catalog overrides the generated display policy.
It also supplies `--item-licenses` and `--control-catalogs` when omitted.
Generated licenses recognize duplicate-free subsets of installed license names
without awarding items; they contain no account grants. Generated menu catalogs
derive Stats scopes from the installed game modes and use local AllDrive policy:
time-limited features and recent-player listing are disabled, and no SpeedList
types are offered. Explicit catalogs retain their configured policies.

Compiled free-roam scoring, road-routing, road-scoring, normal-sprint and
complete-prologue inputs are also reused across processes in
`artifacts/prepared-runtime` under the selected data root. This separate cache
contains installed static definitions, never player inventory, progression or
live session state. It belongs on the local machine and is not a distributable
asset. Keys bind the installation fingerprint, running executable digest and
scoring categories (sprints), the gameplay scene (free-roam scoring), or the
parent blueprint (prologue). An installation or executable change causes a new build;
truncated, corrupt or invalid models are rebuilt. Publication is bounded and
atomic, with one builder per key. Runtime constructors still validate cached
inputs against the current vehicle/item definitions.

Free-roam scoring caches both compiled programs and their static scene layouts.
Loading validates interpreter graphs, serializer ordering, catalog bindings and
the six score categories. Session state, awards, inputs and player identities
are not serialized. Scene keeper lookup remains separate, preserving its
existing failure handling. `profile_scoring_cache` compares whole installed
programs and keeper bindings across uncached, cold and warm preparation.

The road products retain authored node/lane/segment order, lane direction,
widths, points and speed limits. Reads rebuild spatial indexes through the
ordinary graph/network constructors; player positions and current AI routes
are excluded. The two components are independent, so an unavailable routing
graph does not suppress an otherwise valid scoring network. Topology, geometry
and spatial-grid bounds are checked before publication and on every load.
The local cache encoding preserves float bits and rejects unknown versions,
oversized counts, truncated fields and trailing data; it is not a game protocol.
`profile_roads_cache` compares complete installed uncached/cold/warm models
without opening a save or listener.

The prologue snapshot includes both races, movies, garage selection and return,
sequences, membership and world-volume definitions. A missing required phase or
empty-volume fallback cannot be published as a complete cache. Reads reconstruct
codec profiles, lifecycle plans, reporter clocks and queues, opponents and the
three ephemeral starter previews; no player's car, selection or progress is
restored from these files. Invalid layouts, clocks or graph references trigger
rebuilding. `profile_prologue_cache` provides an offline comparison of uncached,
cold and warm models against an installation, without opening a save or game.

Cold sprint preparation initializes shared tables once, then uses at most two
workers by default (one on a single-CPU host). Workers share immutable content
and use separate archive handles. Results retain roster order, all workers join
on failure, and a failed batch publishes no cache entry. For measured diagnostics,
`AFTERHOURS_PREPARATION_WORKERS=1`, `2`, `3` or `4` selects a bounded worker count.
Logs report completed/total cold work and whether a static cache was loaded,
missing or invalid. A warm hit skips the corresponding compilation. Other runtime preparation
still runs; this cache alone does not establish a whole-startup latency guarantee.

It also supplies `--reputation-thresholds`, a versioned threshold document built
from the installed reputation calculator. The garage-logic document can omit its
`reputation_thresholds` array; this file then supplies the same thresholds to the
garage, Stats and awards models. An embedded array remains explicit operator
policy and takes precedence (an invalid embedded array still fails startup).
Without `--game-dir`, pass `--reputation-thresholds` explicitly to use the prepared
file. Its schema is `format: "nfs-reputation-thresholds"`, `version: 1`,
`build_sha256`, and `thresholds` (strictly increasing signed integers starting at
zero, at most 256). No account scores are included.
An unsupported executable or unreadable installation stops startup.
No game data is distributed with the server, and other content is still
supplied through the options below.

For world/garage operation also supply:

| Options | Input and schema |
| --- | --- |
| `--world-content` | Version 4 or 5 registrations, scene profiles, launcher definitions and explicit scene roles ([loader](src/content.rs), [roles](src/scene_roles.rs)) |
| `--world-mac-template` | Separate 64-byte MAC parameter input, checked by hash; no bytes are bundled ([validator](src/world_handshake.rs)); generated by `--game-dir` |
| `--item-content`, `--state-directory`, `--local-account` | Item catalog plus durable account state; required together ([item content](../services/src/item_content.rs)) |
| `--persistent-content` | Persistent-table definitions ([persistent](../services/src/persistent.rs)); generated by `--game-dir` |
| `--game-dir`, `--content-cache` | Installation to build item, table and template content from, and its cache ([install content](src/install_content.rs)) |
| `--progression-content` | Progression restoration and entity construction; defaults to installed content with `--game-dir`, including channel bindings and generated bundle IDs ([progression](src/progression.rs)) |
| `--vehicle-content`, `--garage-layout` | Vehicle assets and parking layout; both default to installed content with `--game-dir` ([vehicles](src/vehicle_content.rs), [layout](src/vehicle_content/layout.rs)) |
| `--vehicle-parts` | Part definitions for version-2 vehicle content; defaults to installed content with `--game-dir`. Explicit profiles, parts and layouts retain precedence |
| `--sequence-content`, `--garage-logic` | Sequence definitions default to installed content with `--game-dir`; explicit definitions override them. Garage logic remains separately supplied ([sequences](src/sequence_content.rs), [garage](src/garage_logic.rs)) |
| `--traffic-content` | Installed traffic vehicles, AI managers and road splines; generated with `--game-dir`. Bounded session population and lifecycle are implemented; gameplay acceptance remains tracked in [#54](https://github.com/afterhours-crew/afterhours-2015/issues/54) |
| `--rival-content` | Installed roaming racer regions, spawn transforms, vehicle presets and driving personalities; generated with `--game-dir` and requires the owned vehicle configuration |
| `--traffic-percent`, `--rival-limit` | Player-chosen amounts ([settings](src/ai_settings.rs)): traffic as 0–300 % of the original (default 100; more crashes the client, see `MAX_TRAFFIC_PERCENT`; traffic leaves 15 of the 128 AI cars for rivals), and the number of roaming rivals kept active, 0–15 (default: the original, region-driven number). A number caps the game's own rivals and adds other installed racers near the player up to it ([population](src/rival_content/population.rs)). The launcher passes them from `settings.json` |
| `--settings-file` | The launcher's `settings.json`, checked once a second by modified time and size and read only when they change ([watcher](src/settings_file.rs)); valid new amounts apply to running sessions on their next tick, an invalid or missing file keeps the current ones. The launcher passes `<data>/settings.json` |
| `--map-feed` | After the readiness line, print live positions for the launcher's map on standard output: at most every 250 ms, one JSON line `{"map_feed":1,"frame":N,"worlds":[...]}` with every world session's players' cars, traffic and roaming rivals (world metres, map heading) and the traffic policy's radii ([map feed](src/map_feed.rs)). Read-only; sessions publish to a latest-value slot and a separate thread writes, so a slow reader drops frames and never delays a session. The launcher passes it with `--events` and relays the frames as `map-feed` events ([launcher README](../launcher/README.md#map-feed)) |

Sequence content version 2 omits `arrive.spline.base_value`: the six-bit goal
allocation counter belongs to the current world and wraps after 63. It advances
only when a goal and its Actor assignment commit together. Version 1 remains
readable; its legacy `base_value` is range-checked and ignored. The current shape
of `arrive.spline` is exactly `asset`, `catalog` and `flag`; runtime counters and
RPC serials are never content fields.

World content versions 1–3 remain readable by offline inspection APIs, but the
runtime requires version 4 or 5 with `roles`. This object names `level`, `gameplay`,
`startup`, `garage`, `progression`, ten ordered `traffic` scene keys, and
`customization_timer`/`streaming_gate` assets (each has `bundle`, `type_id`,
`local_index`). Scene keys must be distinct, greater than one and present in the
scene profiles; root key one is reserved. The level must match the level
registration. These inputs are static roles, never previously allocated ghost
IDs. No default game asset table is embedded in the server. An optional
`spawn_points` key names the level's SpawnPoints scene.

The optional `roles.free_roam` catalog supplies `volumes`, `presence`, `streamed`
and `location` bindings. Each binding contains a static `scene_key` and one-based
`serializer` index. Only unconditional world-volume subscriptions belong in this
catalog; race/event filters require progression eligibility. The loader validates
all sites against registered scene profiles before startup. Activation follows
the owned FreeRoam lifecycle after completion creations and binding refreshes;
without this catalog the additional subscriptions remain unsupported. Installed
preparation derives the presence, streaming and location services for the public
launcher. It leaves additional world-volume subscriptions empty until their
eligibility is modeled. Owned participants
already in FreeRoam may report their location before the activation queue drains;
this records readiness without bypassing subscription ordering.

Garage logic may supply event-only `world_ready`, `world_spawn` and `free_roam`
batches. They run once at the first new-car readiness report, release of its spawn
assignment, and completion of the queued world handoff, respectively. These
batches use the existing `events` format and may not create/delete objects or
change properties. They complement `exit`, `arrive` and `arrived` presentation
batches. Event targets resolve to current per-participant objects; queue pressure
retains the entire phase for retry. Public `prepare-local` derives these event
phases from installed bindings. See the launcher guide for live validation scope.

Crash recovery uses the owned car's client-reported crash flag. A brief pulse
is retained independently of movement echo throttling. Once replication capacity
is available, the server replaces driving presentation with the installed input
lock and crash sequence. The client's sequence-completion message restores the
driving objects and re-arms world activation. The installed server timer supplies
a fallback Stop; completion can arrive before that timer. Duplicate completion,
stale movement and a held crash flag cannot start another recovery.
The owned car remains a focus for nearby traffic and roaming rivals while crash
presentation hides the driving context, so a crash does not retire the AI population.
The optional `crash` sequence definition has two serializers and no linked
cinematic channel. Garage logic supplies paired `crashed`/`recovered` batches,
which must restore the same live roles. If the car remains crashed at completion,
the server relocates it to a recent upright, grounded driving sample, with the
installed road spawn as a fallback. History is bounded and scoped to the owned
vehicle. Paired `resetting`/`reset_arrived` batches keep the installed reset
loading screen active from before relocation until the client acknowledges
arrival; only then are input and driving presentation restored. `prepare-local`
builds these batches from the installation. Live acceptance is tracked in issue
#156.

Garage return requires the installed entry sequence and all three garage logic
phases: `return_requested`, `returning`, and `returned`. The entry definition
includes both cinematic channels, its spline and a validated server timer.
The server prepares a replacement garage car, completes the cinematic, detaches
the driven car, and re-arms garage loading for subsequent trips. The
return is staged as the official host stages it (both official returns of
E847): the confirming request is answered with the return-requested
presentation event alone; one host frame later the free-roam presentation is
deleted and the entry sequence starts with its path; about 1.35 s after the
request the replacement car is staged (its content ahead), the returning
presentation created and the arriving actor announced. Sending all of it in
the request's reply stalled the client's presentation for about 2.5 s. While
a return runs, the client's calls are logged for twelve seconds. Missing return
presentation keeps the request unsupported. Portable repeated-cycle tests cover
this path; game acceptance is recorded separately.

At garage exit the server answers the leave request with the participant state
chain and, when the garage layout has a `world_spawn` pose, replaces the garage
car with a driveable world car in the same frame. When the client reports the
new car, the server assigns a spawn point (a per-session id). It answers spawn
requests and releases with the scene's occupied flag. Once a participant has
joined, the server polls the level root about every 1.1 s, and the client's
answers are recorded. Configured arrival sequences, vehicle bindings and world
membership then complete the handoff. The garage/free-roam/return loop has
passed live checks; the [gameplay roadmap](https://github.com/afterhours-crew/afterhours-2015/issues/62)
records the separately accepted gameplay systems and remaining work.

`--redirector-port 0` chooses an ephemeral port (the default).
`--idle-seconds` accepts 1–3600. `--qos-seconds` bounds each QoS TLS request
(default 10 seconds, accepts 1–86400); it no longer expires the listeners after
time spent at activation or the splash. QoS remains available until server
shutdown, with at most four concurrent TLS workers, bounded request buffers and
no accumulated request history. UDP probes have a fixed buffer and no lifetime
request quota. Shutdown cancels incomplete TLS reads and releases both listeners.
`--stop-file <path>` requests graceful shutdown when that path appears; Ctrl+C
also stops the server. Relative stop paths follow the process working directory.
Legacy `--owned-only`, `--owned-world-connection`, `--owned-world-readiness` and
`--owned-world-attributes` switches remain accepted; the public runtime always
uses owned control models. `--manifest`, `--control-content` and runtime replay
are unsupported.

The first stdout JSON line with `ready: true` includes the actual listener
addresses and configured capabilities. Logs go to stderr. Each run writes
bounded-queue metadata below its output directory: service, direction, length,
route and status, without request bodies. Pass `--record-protocol` explicitly
to also record raw payloads for local diagnostics. These can contain account
data and authentication inputs; do not share them without content review.
Recording stops at 64 MiB, 100,000 events, or 256 raw streams per run, while the
server continues serving. A raw chunk over 1 MiB also stops recording without
writing a partial chunk. The final metadata marker identifies exhaustion.
Structured status logs contain route/error summaries, not request bodies.

The recorder separately syncs `world-<connection>-clock.json` before world
traffic. It records the recording ID, PID, connection, Unix world-clock origin
and nanosecond offset from the recorder's monotonic origin. World timestamps
advance from that origin with monotonic elapsed time. Ordinary log rotation
cannot remove this receipt. Metadata shares the recorder's bounded byte budget.
After a normal recorder shutdown, `recording-complete.json` identifies the
recorded world connections, raw mode and whether a recording limit was reached.
A crash or failed recorder can leave it absent. Missing clock provenance is
warned about without stopping gameplay; such a recording cannot certify a
replay. Preserve these receipts with the exact serving-process receipt and
pre-launch save when collecting local replay evidence.

## Unsupported-operation diagnostics

At the default log level, `WARN unsupported operation received` identifies an
unhandled operation. These warnings are visible in the Rust launcher's terminal
and its `server.stderr.log`; `--record-protocol` is not required.

| Service | Identifiers |
| --- | --- |
| `blaze` | Connection, phase, component/command/category/correlation route; the connection closes. |
| `world` | Connection and RPC references, scene content key when known, selector and method; or logic ghost/entity/event, message index, control subtype, or unconsumed client ghost records. |
| `world-file` | Connection, File handler and name length, or Items operation number. |
| `lsx` | Service-local connection number, bounded method name and request correlation. |
| `auxiliary` | Connection and closing disposition; URLs and authentication inputs are omitted. |

Repeated world, File/Items and LSX diagnostics retain at most 64 routes per
connection/service. The first occurrence is eligible for a warning, subsequent
warnings for the same route are at least 30 seconds apart, and each tracker
allows at most 16 warnings per ten-second window. Warnings include `seen` and
`suppressed` counts. Excess distinct routes share a bounded overflow counter;
`route_overflow=true` means the route was not retained. A burst can suppress a
route's first warning until another occurrence arrives with budget available.

`INFO unsupported operation summary` reports total observations, warnings,
suppressed observations, retained/unreported routes and overflow on disconnect,
early return or task cancellation. A process crash or forced termination can
prevent that final line. The launcher's per-file log limit still applies.

These are semantic-dispatch diagnostics, not one line for every network packet.
Timing, scene readiness/registration, acknowledged reliable duplicates and stale
transport packets are separate from unsupported gameplay. Malformed frames and
modeled requests that fail validation are reported as rejected/refused, with
connection IDs. Protocol acceptance, replies and state transitions are unchanged.
Raw bodies, player names, arbitrary File names and RPC serials are not included.
A warning identifies remaining work; its absence does not prove a whole game
feature is implemented or that every malformed input has a decoded route.

## Integration and tests

`Deployment` validates local policies and builds fresh `SessionProfiles` using
injected time and a `SeedSource`. `ControlSession` returns reply batches and
advances publication only on `committed()`; callers invoke `write_failed()` if
delivery fails. The socket edge enforces this ordering, stages settings
transactions before acknowledgements, and gates world readiness on the current
transport. The runtime uses OS randomness; deterministic seeds are for tests.

World listeners allocate per-session participants and ghosts, use typed
replication, and obtain inventory/table snapshots from account storage. Scene
roles are validated before allocation. Queues, frames, concurrent connections,
deadlines and blocking workers are bounded. First-party Rust forbids unsafe code.

Run the workspace fmt, Clippy and test gates from the repository README.
Portable tests construct their own data and include authentication ordering,
different identities, failed writes, persistence, partial/combined frames,
timeouts, UDP transport and graceful shutdown. The bootstrap fixture under
`tests/support` contains constructed placeholders; it is not a deployable game
configuration. Private capture comparisons remain outside this repository.

## Installed scene profiles

--game-dir prepares scene-catalog.json and supplies --scene-catalog unless that
option is explicitly set. World content version 5 has the same fields as version
4, but scene_profiles and launchers may be omitted. Missing fields come from the
installed catalog, whose level must match the world configuration. Explicit
fields remain authoritative and are validated; malformed fields never fall back.
Version 4 and inspection formats 1–3 retain their existing behavior.

The catalog schema is format: nfs-scene-catalog, version: 1, build_sha256, level,
and scenes. Each scene has content_key, root, serializers (stable kind names)
and launchers (serializer indexes). Root key 1 is reserved. It contains static
wire shapes, not instance state.

`--game-dir` also supplies generated `--world-content` unless explicitly set.
Its startup registration order comes from the installed level and its role asset
indexes from the installed registries. Existing vehicle, garage, sequence and
progression configuration must use the same generated level IDs. To retain an
older deployment's order, pass its `--world-content` explicitly. Those other
inputs and service policy are still required for a complete deployment.

`--game-dir` supplies a generated `--garage-layout` for the five main parking
slots, their inventory bindings and the installed exit_teleport destination. The
initial world_spawn pose remains separate. Deployments using that pose should keep
their explicit layout. `prepare-local` generates the garage lifecycle, including
its separate world-spawn stage, for the public start script. Explicit layout
files take precedence; no existing file is rewritten.

`--game-dir` also supplies `vehicle-parts.json` unless `--vehicle-parts` is
explicitly set. To use it, vehicle content version 2 has exactly `format`,
`version`, `build_sha256` and `vehicles`; its vehicle rows keep the version-1
schema, and the embedded `parts` section is removed. Version 2 requires a parts
file and validates both inputs against the same item catalog. Vehicle content
version 1 continues to use its embedded parts, including when `--game-dir` is
present. The generated `--vehicle-content` includes the installed vehicle entity
profiles; explicit vehicle content still takes precedence.

## Local launcher IPC

The [local launcher integration guide](../../docs/LOCAL-LAUNCHER.md) describes
the component boundaries, implemented requests and remaining launcher work.

The optional `--lsx-port 3216` listener runs in the same server process and uses
the same SQLite-backed account identity as backend authentication. Omit the flag
to leave the port available to an installed launcher. Port 0 selects an ephemeral
port for tests. LSX startup, settings and local authorization-code requests are
modeled; unknown requests are logged without payloads and remain unsupported.
The listener uses fresh OS entropy, loopback binding, four concurrent connection
slots, the configured idle timeout, a five-second write deadline and shared
shutdown. It does not launch the game, change client registration or remove
installation/activation dependencies. Cold disconnected acceptance is separate.

Local validation on the supported installed client reached menus, garage and free
roam after a Windows restart, with EA Desktop absent and its background service
stopped. Non-loopback traffic was blocked for the game, its installed activation
helper and this server. The game returned to the garage and quit normally; a
restart of both game and server recovered the same account and car in the garage.
The second process finished closing just after the temporary block expired, so
that final shutdown is not claimed to be fully network-isolated.

Those earlier runs used a guarded research launch procedure and an existing local
account. Other applications and system DNS stayed online. IPv6 loopback and active
block rules were checked, but no external IPv6 route was available for a drop test.
The previous PowerShell launcher passed gameplay, normal quit/restart and an
owner-run cold disconnected test with existing and fresh local accounts; see the
[current validation scope](../../docs/LOCAL-LAUNCHER.md#developer-validation-and-current-limits).
Installed activation state was retained. Fresh game installation, cache lifetime
and activation independence remain unverified.

Startup QoS may first report an unresolved external endpoint and then resolve it.
The user-session model accepts that first resolution while preserving the
connection machine and internal endpoint; it still rejects replacement of an
already established external endpoint.

The traffic construction API builds unowned vehicles from installed traffic
profiles and explicit pose/speed inputs, without player inventory. Manager
binding and constructor tests cover rollback and isolation. Prepared population
supplies bounded creation, client simulation grants, validated physics reports
and retirement. The host owns placement, AI goals and lifetime; the client
simulates delegated cars. AI remains separate from player inventory and scoring.
Only session-authorized spawn keys accept reports; stale reports cannot rewind
state, and retirement removes their grants. Independent chassis updates can
share bounded publications without crossing lifecycle barriers. Installed cubic
control points supply distance-spaced spawn candidates with level headings.
Population follows linked road order, provider persona order, road quotas,
motion-predicted focus regions, heading/spacing checks and traffic-jam suppression.
Each focus has adaptive spawn timing; at most one vehicle is added per advance.
Retirement requires total age over two seconds outside every retained region;
there is no fixed maximum lifetime. Scene-local road identities are preserved
across nested catalogs, and prepared traffic version 3 rebuilds older caches.
Time and selection entropy are injected into the population model. A session is
bounded by the shared AI object limit. Library tests cover the policy and atomic
rollback; complete gameplay acceptance remains tracked in #54.

Roaming rivals have a separate population model using authored activation volumes,
spawn poses, ordered personas and personality-library references. Their temporary
vehicle presets use the normal installed stock, styling and additional-part
construction path without granting account items. Rival spawn placement adds the
native mean suspension height and clearance along the authored up axis, and starts
from the installed chassis reset mode. Rival and player cars share
dynamic model/mesh registrations. Primary volumes are checked in ten cohorts;
nearby rivals are retained by their reported horizontal position. The client
runs the native wandering goal and driving personality. Shared AI limits,
transactional publication and session cleanup cover both populations. The
`rival_population` example preflights every installed lifetime with synthetic
focus points; it does not establish live driving acceptance.

### Collectible spot and parts inbox checks

The server resolves donut spots, vistas, Urbex spots and donor cars from the installation.
Each Vista and Urbex spot uses its placed interaction, launcher and camera
bindings. When loading a prepared view, the server checks its manager endpoints
and the buses that create the game mode and camera against the installed scene.
After the client reports entry, the server enables the location
panel and interaction button when the centre of the participant's ready car
enters the installed volume. The driver can move farther into the same zone
to reach that point. Once the server sends the camera and its launch command,
it schedules the photo 2 seconds into
the view, or earlier if a shorter camera sequence needs the time for its
photo effect. The camera runs for its installed duration and allows the
effect to finish even if its delivery was delayed. The first acknowledged
completion queues the account transaction.
After each acknowledgement a driver still at the spot can start the view
again. The acknowledgement timeout starts when the server sends the stop.
After 15 seconds the server releases an unacknowledged
view and the driver can retry. The upper-right panel reads its
collected count from the saved profile.

To check in game, stop at Ventura Downtown and accept the prompt. Watch for
the photo flash while the camera is still showing the vista, then check that
the new trophy label changes to the collected count. While still parked,
accept the prompt again. Both views should show
the flash, and the count should increase once. Check My NFS > Collectibles
before and after restarting with the same profile. Repeat at another
uncollected vista. In the Windows game check, Ventura Bay Downtown
(`Vista_006`) appeared with a check mark in the Vista Spots collection. The
client acknowledged two views and a separate read of the profile database
found one collected row. The menu after a full restart
still needs live confirmation. Earlier Windows sessions also completed
`Vista_007` and `Vista_008`.

At an Urbex spot, check the location name and interaction prompt. Activate
the spot and check for the flash while its camera is still playing. The panel
should show one more spot collected out of ten. Activate it again while
parked, then visit a second spot. Only the new spot should advance the Urbex
count. Restart the game and server with the same profile and verify both spots
in My NFS.

On the phone map, select Collectibles and highlight a collected location.
The number beside its name should match the saved count for its category.
The totals are 30 vistas, 10 Urbex spots, 24 donor cars and 30 donut spots.
Check from outside the spot. Collect another spot of the same type and
select the original marker again. Its count should increase by one and
remain at that value after restarting the game and server with the same profile.

In a Windows game check, restarting the client and server restored nine spots.
The phone map showed 2/30 vistas, 1/10 Urbex, 3/24 donor cars and 3/30 donuts.
The driver then collected another donut and saw the map update to 4/30.
The saved profile and the server's group notification matched that count.

Donor cars use the same entry and position checks for the location panel
and the pickup button. An uncollected donor offers its part. An accepted
pickup queues the installed reward and the collection mark in one account
transaction. If the reward would put the full inventory reply over its 1 MiB
limit, the driver stays connected and can retry the pickup after freeing space.
Repeat presses share the pending pickup until the server finishes
saving it. To check this in game, collect a donor part, inspect the parts
inbox in the garage, then revisit the donor after restarting the same profile.
The collected donor should show its name and the donor count out of 24. The
pickup button should disappear and the revisit should award no additional part.

Each placed donor names its own phone message. The server stores it with the
reward and announces it once on the Underground message manager after the
client acknowledges the inventory update. The server repeats the start of the
transfer only when the client reports that its packet was missed. A delayed
acknowledgement for any copy of the current file record advances the transfer
once. Check the orange New Part Collected! notification and the part description
on first pickup.

At a donut spot the server follows the participant's car through one turn in
the same direction. It estimates average sideways slip by weighting each
sample by the angle swept. Speed and forward or reverse motion must meet the
placed query's limits. Leaving the volume starts a new attempt. The separate
15-second delay between donut REP awards does not delay collection.

Return to a collected donut spot. Its panel should show the spot name, donut
icon and donut count out of 30. Perform the maneuver again, then leave and
re-enter the zone. The collected count should stay the same.

For a separate menu or inbox check on a stopped test profile, run
`nfs-server collectibles <game-dir> <data-dir> <local-account-hex> <installed-spot-id>`.
This operator action persists the completion and the installed donor reward
in a single account transaction. The result reports whether this invocation
newly collected the spot. Claim transfers the reward to a vehicle in one of
the current garage slots. If that vehicle moved to the warehouse before the
claim, the part stays in the inbox. Repeating a completed claim returns the
original receipt. Sell uses the unclaimed item's stored sale price.
The command requires an existing account directory and checks the account and
content-cache paths before writing. Keep both outside the game installation.

In separate Windows checks, selling an unclaimed donor part credited 228
and removed that part from the inbox. A second donor reward was claimed and
equipped on a Subaru BRZ. After restarting, the saved vehicle still listed
the supercharger among its installed parts. SQLite regression tests also
cover replaying the same sale after reopening the store and checking that a
second account retains its inventory and balance.
