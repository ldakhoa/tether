# Tether Fleet architecture handbook

Fleet lets a team use devices on several Macs through one web address. The hub decides
who can reach a Mac. The Mac decides who can use a device, whether it can start, and
when it is safe to give it to somebody else. A runner decides which test step to execute
next. Keeping those three decisions separate explains most of the code.

This handbook follows the [Fleet source at 3aede414](https://github.com/ldakhoa/tether/tree/3aede414).
Paths start at the repository root. Use a checkout containing `Fleet/` and
`Core/crates/tether-hub/` for the examples. The [product guide][guides] covers setup and
daily use. [How Tether works][architecture] covers the underlying device and media stacks.

## Handbook map

Start with the local demo below, then trace one operation through the diagrams.
Follow a team member opening a device, an automation job competing for it,
and a runner publishing results.

| Chapter | Question it answers |
| --- | --- |
| 1. [C4 architecture views](fleet-architecture-c4.md) | Which process owns this behavior, and which code implements it? |
| 2. [Runtime sequences and state machines](fleet-architecture-runtime.md) | What happens in order, and what if ownership changes mid-request? |
| 3. [Data model and persistence](fleet-architecture-data.md) | Where does each record live, and what survives deletion or restart? |
| 4. [Deployment and capacity](fleet-architecture-operations.md) | How do I deploy, size, measure, recover and upgrade the system? |
| 5. [Architecture decision records](fleet-architecture-decisions.md) | Which design choices constrain a change, and when should we revisit them? |

The rest of this page is the engineering guide. Each diagram has an accompanying
explanation for readers using a plain Markdown viewer.

## Engineering guide

| If you want to… | Start here |
| --- | --- |
| Run a first experiment or find a package | [Local development](#local-development) · [Process map](#process-map) |
| Diagnose a missing or stale device | [Host connection and discovery](#host-connection-and-discovery) |
| Change permissions or storage | [Identity and trust](#identity-and-trust) · [Durable state](#durable-state) |
| Work on the dashboard, pairing or takeover | [Browser path](#browser-path) · [Ownership on the Mac](#ownership-on-the-mac) |
| Trace device selection across Macs | [Device Router](fleet-architecture-runtime.md#device-router) · [Safe fallback](fleet-architecture-runtime.md#the-last-safe-point-to-switch) |
| Add automation or scheduling behavior | [Agent path](#agent-path) · [Capacity and disposable workers](#capacity-and-disposable-workers) |
| Work on builds, tests or live results | [Builds and reviews](#builds-and-reviews) · [Flows, reports and Watch](#flows-reports-and-watch) |
| Ship a change or investigate a failure | [Change recipes](#change-recipes) · [Verification](#verification) · [Failure diagnosis](#failure-diagnosis) |

## Local development

For a first pass on any machine with Node.js 22.18 or newer and Make, run
`make test-fleet-web`. It installs locked dependencies, type-checks, builds and tests the
dashboard without a running hub. There is no standalone dashboard index page. The hub
provides the HTML and JavaScript controllers.

For the whole path, use a Mac set up per `CONTRIBUTING.md`. From the repository root,
build the Debug distribution. Use fresh private state and a short socket path. Choose
unused loopback ports and a clean shell without Fleet credentials or service overrides.

```sh
make standalone DEBUG=1 JOBS=4
lab=$(mktemp -d /tmp/tether-fleet.XXXXXXXX)
printf 'Private demo state: %s\n' "$lab"
build/standalone/bin/tether hub serve --join --socket "$lab/demo.sock" \
  --demo --name "Test Mac" --listen 127.0.0.1:48640 --port 48650 \
  --state-dir "$lab/hub" --mac-state-dir "$lab/mac" \
  --web-root build/standalone/web
```

Keep the server outside the build lock. `--listen` selects the hub listener and `--port`
selects the Mac page server. `--join` runs the hub in the CLI and launches the daemon.
It creates a local host credential in the hub folder. The daemon reads that file.
Keep the invitation printed on first start private.

1. Follow the invitation and open **Devices**. Look for Test Mac and a demo device.
   In the browser network panel, identify the periodic `GET /api/fleet`.
2. Open the device. Find the host page under `/h/`, the configuration request and the
   WebSocket upgrade. Close the device tab and resume from the dashboard during grace.
3. End the session. Reopen the old **session-specific** link. It must not claim a new
   session. A generic device link can start another one. For two distinct users use
   the ownership fixture in [Verification](#verification). Two tabs can be one holder.
4. Stop the foreground command with Control-C. The daemon leaves before the hub stops.
   Remove only this demo's private directory after both have exited.

After a UI change, `make standalone-web` refreshes the combined web root. Restart the
demo hub to load it. `Fleet/Web/dist/` alone lacks Web Remote. For a separate Linux
hub or deployment behind HTTPS, follow [Running the hub][hub] and [Operations][ops].

## Process map

Arrows show who opens a connection. Once connected, data can travel both ways.

```text
Browser ── HTTPS / WSS ──────────┐
Agent ── stdio ── Fleet MCP ─────┼──► hub ──► roster, sessions, SQLite, library files
Flow runner ── HTTPS / WSS ──────┘     ▲
                                       │ outbound control socket and circuits
                                Mac connector
                                  ├── page server ────┐
                                  └── device agent ───┤
                                                      ▼
                                    DeviceSessions and DeviceRegistry
                                                      │
                                             platform backends
```

Both Mac paths use the same ownership manager. A local Mac tool can compete for the
same device. The hub runs on Linux or macOS without Xcode or a connection into the
Mac's network. It must stay independent of `tether-core`.

| Component | Entry points and responsibilities |
| --- | --- |
| [Hub][hubsrc] | `command.rs` and `lib.rs` start the service. `http.rs` routes requests. `control.rs` handles Mac connections. `fleet.rs` owns live hosts, pending circuits, reservations and member sessions. |
| [Host link][linksrc] | `protocol.rs` defines control messages. `connector.rs` runs the outbound connection. `byte_stream.rs` adapts a circuit. `agent.rs` defines the device service. |
| Mac app and daemon | `App/Sources/Composition/FleetHost.swift` and `App/Sources/Models/FleetModel.swift` handle enrollment and UI. `Packages/TetherDaemon/Sources/TetherDaemonCore/` owns daemon startup, `DaemonHub.swift` reporting and worker provisioning. |
| Swift and Rust bridge | `Packages/TetherHost/Sources/TetherHost/HostSessions.swift` supplies shared sessions and load. `Packages/TetherAgent/Sources/TetherHubLink/HubLink.swift` adapts the remote server to Rust through `tether-ffi/src/hub_link.rs`. |
| [Dashboard][dashboard] and device page | `Fleet/Web/src/` renders the team view. `Core/crates/tether-hub/web/` drives it. `Packages/TetherRemote/Web/src/` handles a paired device. `Packages/TetherWebShared/` shares review, request and store code. |
| [Shared client][client] | `tether-fleet-client` implements HTTP, device selection, Fleet MCP, flows and reports. `tether-fleet/src/main.rs` exposes the portable CLI, including local setup and diagnostics. `tether-cli/src/hub.rs` adds one-Mac startup to the full CLI. |

Crate paths below omit `Core/crates/`. Within a section, unqualified Rust filenames
refer to the named crate's `src/` directory.

## Host connection and discovery

1. The operator registers a Mac. Its host token identifies that registration. The Mac
   app or daemon starts the connector with the hub origin, credential and local server.
2. The Mac opens `/hub/v1/control` with bearer authentication. It sends `Hello` and
   receives `Welcome`. Protocol version 1 checks basic compatibility. Named features
   negotiate optional behavior independently. Read both feature lists before adding
   a message. An older peer may close the connection on an unexpected message.
3. The host reports snapshots of devices, sessions and load. Follow
   `HubSessionReport.swift` → `tether-hub/src/control.rs` → `Shared::set_devices`
   → `device_listing` or `agent_listing`. The browser and automation see different
   projections. A host can be online with zero eligible automation devices.
4. For a data connection, the hub registers a pending circuit and requests it over
   control. The Mac dials `/hub/v1/circuits/<id>` using its host credential within
   ten seconds. `claim_circuit` pairs it with the waiting request. Binary messages
   carry ordered bytes. Empty binary ends one direction. Close ends both.
5. Each side pings every 15 seconds and treats 45 seconds of silence as loss.
   Disconnect removes live availability. A reconnect creates a new connection even
   when the Mac uses the same token. A delayed disconnect from the old connection
   must leave the replacement intact.

Use `HostActions::link_status_changed` for transitions that invalidate authority.
`Connector::subscribe` exposes the latest status and slow readers may miss a disconnect.
Keep the transition callback short. In `fleet.rs`, take a snapshot under the mutex,
drop the guard before awaiting I/O, then check connection identity again before applying
a delayed result.

### Which ID goes where

| Value | Meaning and lifetime |
| --- | --- |
| Host ID | Registered Mac. Its display name can change or match another Mac. |
| Connection identity | One successful attachment of that host. Bounds delayed replies and confirmations. |
| Local device ID | Exact provider identifier on one Mac. Two Macs can report the same one. |
| Device API `sessionId` | Opaque discovery key derived from host ID and local device ID in `http/devices.rs::targets`. Can survive reconnect. Possession grants no access. |
| Discovery `revision` | The offer seen by a caller. Reconnect, withdrawal and replacement or a changed feature set can invalidate it. Power changes alone preserve it. |
| Mac session ID | One actual hold. Binds work, resume, cleanup and takeover to that session. |
| Run ID and slot | A report and a position in that run. Neither proves the device is still held. |

For example, a runner lists target S at revision R1. The Mac disconnects and comes back
with S at R2. A queued claim for S/R1 must fail. Rediscover before making a fresh choice.
Even if the device name matches, moving a pinned job to another Mac changes its target.

See the [provider contract][providers] for identity validation. In particular, scan the
complete snapshot for case-insensitive collisions before truncation. Suppress both
ambiguous entries. Display labels may be shortened, identifiers must remain exact.

## Identity and trust

| Caller | What the receiving side must establish |
| --- | --- |
| Browser | The hub checks the member session, role and applicable origin policy. The Mac checks pairing, current membership, session and local policy. |
| Mac | A host credential authorizes its own control channel and circuits. It cannot act as a member. |
| Automation | The hub checks the API token, current account permissions and requested scope. Device control also checks pool policy. The Mac independently checks ownership, tool access and approvals. |
| Local operator | Administrative commands use the private state directory. `status` can query the running hub through `hub.sock`. Protect local filesystem access. |

Shared invitations serve a simple demo. Creating the first administrator disables
shared joins and signs those members out. Individual accounts support roles, review
history and scoped tokens. Build write and Device control are separate grants.
A job that controls devices and publishes results can need both. Fleet MCP starts
read-only. Its opt-in switches further restrict what the model can ask the client to do.

At the network edge, read `origin.rs`, `http/proxy.rs` and `http.rs` together. Keep
the public HTTPS origin, trusted proxy addresses and forwarded headers consistent.
The device API rejects browser cookies and Origin headers on its bearer path.
Never put a host token, cookie, invitation, pairing code, raw screen or tool payload
in a diagnostic fixture or log. Use synthetic data. See [Security][security] and
[People][people] for exposure, credential lifetimes and roles.

## Browser path

### From a host report to a row

`web/fleet.js` polls `/api/fleet` about every five seconds while its tab is visible
and once more when a hidden tab is shown again, builds the view model and publishes
it through `connectFleetDashboard`. `Fleet/Web/src/main.tsx` connects
a `LiveStore` to React. `dashboard.ts` types rows, actions and session links.
`DeviceViews.tsx`, `Sessions.tsx` and `TestBuild.tsx` present related views of the
same inventory. `account.js`, `library.js` and `runs.js` handle their own data.

A disabled button explains a decision. The server must still enforce it when a
request arrives after a poll, through a saved link or from a different client.
Older web roots can use the built-in fallback UI. Check both render paths when
changing controller data. Keep shared browser modules independent of WebAssembly.

### From Open to the first frame

1. The dashboard requests pairing through `POST /api/hosts/<host>/pairing` when
   needed. The Mac's `PairingDesk.swift` handles the request. The device page opens
   at `/h/<host>/?device=<device>` with a one-time pairing code in the fragment
   when required. Browser storage is scoped to the Mac's hub address and identity.
2. The hub serves its own Web Remote assets. Only configuration, the WebSocket and
   referenced downloads go through to the Mac page server. The hub parses and emits
   configuration as JSON and forces downloads to be attachments. A joined Mac must
   never supply executable content on the team's origin.
3. Web Remote pairs with the Mac over the relayed socket. The paired Noise transport
   carries the picture and input end to end. The operator still controls the page
   and pairing exchange. Agent traffic, Watch and uploaded material are visible to
   the hub. Treat each as a separate data path.
4. The Mac reserves the device. Where both peers support `confirm_sessions_v1`,
   the hub confirms the member, device and session on the live control connection
   before the Mac sends a picture or accepts input. An unconfirmed reservation
   expires after ten seconds, even across a browser reconnect. Older peers use
   Mac-only admission. Direct pairings and passive agent viewing have different rules.

For a blank device page, trace `Packages/TetherRemote/Web/src/lib/fleetPage.ts`,
the Web Remote connection, `HostClientSession.swift` and the session confirmation
before debugging the video encoder. The dashboard itself never decodes this stream.

## Ownership on the Mac

Start in [DeviceSessions][sessionssrc] under `Packages/TetherRemote/Sources/TetherRemoteHost/`.
`HostSessions.link` checks that its server uses the very same session manager. Creating
a second manager for a new transport would allow both to promise the same device.

The diagram summarizes a member hold with confirmation enabled. A reservation, an active holder and
pending cleanup all make a device unavailable to an unrelated caller.

```text
free ── reserve ──► awaiting confirmation ── confirmed ──► active
  ▲                         │                               │ ▲
  │                     timeout                    last tab │ │ resume
  │                         │                        closes ▼ │
  │                         │                            grace
  │                         ▼                               │
  └── cleanup succeeds ── ending ◄── end, expiry or revocation
                            │
                            └── unresolved work or failed shutdown ──► unavailable
```

* **Identity.** All tabs for the same member share a holder. A direct pairing has
  its own identity. Local CLI and MCP agents share one local agent holder. Each
  remote agent circuit has a distinct owner. An active member cannot be displaced
  by another member opening the device.
* **Grace.** Closing the last view starts a wait, five minutes by default. Explicit
  End Session skips it. An agent must keep its hold current. Check the deadline at
  use time even if a timer callback has yet to run. See `SessionClock.swift`,
  `DeviceSessions+Agents.swift` and `DeviceSessions+Confirmation.swift`.
* **Takeover.** A member can confirm takeover of a disconnected member or an agent.
  Passive viewing grants no input. Bind the confirmation to the observed absence
  or agent session. If the member returned or a new session started, reject the old
  confirmation. Web Remote's version 14 check is separate from hub link version 1.
* **Work in flight.** `DeviceSessions+Work.swift` associates work tickets with a
  device, session and start boundary. Withdraw pending work and drain dispatched
  calls. Stop session-owned recordings and network captures before admitting new
  work. An old release must never stop a replacement's work. A call that exceeds
  the drain window keeps the device blocked until it returns.
* **Power.** `DeviceSessions+Starts.swift` and `SessionShutdownStore.swift` track
  responsibility for virtual devices. A cold start makes the session responsible
  for shutdown, including across handoff. Leave an already running guest on.
  Never power off physical hardware. The `FleetShutdown` marker survives a crash.
  Failed cleanup can leave a device unavailable. Follow [session recovery][sessions]
  before trying to reuse it.

A useful race test holds an agent operation just before dispatch, transfers control,
then lets the old operation continue. Expect no new input from the old owner. Repeat
with a call already dispatched. Its effect may be visible, but the new holder must
wait for cleanup and remain the owner after the old circuit exits.

## Agent path

The [Device Router](fleet-architecture-runtime.md#device-router) coordinates
client ranking, hub reservations and Mac admission. Follow the two-Mac example
to see why a worker can switch before dispatch and why a lost grant ends the attempt.

`tether-fleet mcp` and `tether mcp fleet` expose Fleet tools over stdio. The
client then talks to the hub. Neither requires a local device socket on the runner.
A normal local `tether` tool call goes through the Mac's own agent server instead.

The local demo above enables browser access. For automation, enable **Allow Fleet
Agents** in the app or pass `--fleet-agent-access` when launching the standalone
host. That flag excludes `--real-devices`. The client also needs a Device control
token and, for MCP, `--allow-devices`. A screenshot tool requires the additional
`--allow-screenshots` switch. For a shared demo, use the two-account fixture below.

A dedicated daemon can add `--fleet-agents-only`. It disallows browser pairing and
takeover and leaves the local MCP socket closed. It still needs pool policy to
restrict tokens. Reusable guests can retain state across jobs.

### From discovery to a tool reply

1. **List.** `GET /api/v1/devices` in `tether-hub/src/http/devices.rs` validates
   the Device control credential and filters the authorized inventory.
   `tether-hub-link/src/device_filter.rs` separates host flags from device
   capabilities. Physical devices can be explicitly offered to browsers. Fleet
   automation targets virtual devices, and the
   [lab phones](fleet-lab-phones.md) a Mac's operator enrolled when the request asks for them.
2. **Select.** Keep the opaque key and revision together. A pinned request addresses
   `/api/v1/devices/<sessionId>`. Automatic selection can submit a bounded set
   of candidates to `/api/v1/devices/any`. The hub validates each offer. See
   `choices`, `wait_budget` and `fleet/queue.rs`. A refreshed candidate set
   cannot restart the original time budget.
3. **Reserve.** The client upgrades to a WebSocket. The hub reserves an eligible
   device and dispatches a circuit. The Mac must still claim it. An upgrade alone
   proves neither admission nor device readiness. Trace `reserve_agent`,
   `dispatch_circuit`, `relay` and `DeviceAgent::claim`.
4. **Execute.** `tether-hub-link/src/agent.rs` frames JSON requests and replies with
   a bounded four-byte big-endian length prefix. `Request::operation` maps permitted
   operations. The hub's `ask_device` and the Mac adapter in
   `tether-device-agent/src/agent.rs` mediate calls. Follow `RemoteTools` in
   `tether-core/src/tools/remote.rs` into the host and platform backend. Preserve
   the selected target, current owner, cancellation and local approval checks.
5. **Renew and release.** The connector waits three seconds between ownership
   checks. A denial ends the hold immediately. A silent provider gets up to 20 seconds
   to answer. Failed renewal takes precedence over buffered work. Release
   the same owner on exit, cancellation or disconnect. If the reply disappears
   after dispatch, the action may have happened. Inspect the current state before
   deciding how to proceed. Never automatically repeat a tap or install on that basis.

### One-shot inspection

A screenshot through `/api/v1/sessions/<sessionId>/screenshot` also needs a hold.
It cannot read another person's screen. `http/devices/inspect.rs` handles screenshots,
UI trees and reach checks. `inspections.rs` takes a Mac-specific permit before asking
for the circuit and a global permit once the Mac reports ready. This leaves room for
healthy Macs when one stalls. A Mac permit can remain occupied during release.

To trace one refusal, use a demo device held by a member. A valid authorized device
token should receive HTTP 409 on screenshot. End that session and repeat on the same
current target. Expect an image and release. A target outside the token's configured
pool should instead give 404. These outcomes distinguish ownership from visibility.

## Capacity and disposable workers

Several limits can independently delay the same run. Identify the one that refused it
before changing a threshold.

| Decision | Owner and behavior |
| --- | --- |
| Which Macs are eligible? | Hub `fleet/pools.rs` binds Mac token IDs, exact host modes and Device control token IDs. An absent optional policy allows eligible hosts. An empty policy allows none. A running hub follows the file: a changed one that is valid replaces all rules at once, a refused or removed one leaves them in force (`fleet/pools/live.rs`), and a hold keeps the rules it was granted under. |
| Who waits next? | Hub `fleet/queue.rs` bounds waiting by Mac and account. Unrelated devices can progress independently. The runner's admission budget also includes work outside an individual queue wait. |
| Can the Mac take more work? | `HostSessions` shares one load monitor with the hub link. `DeviceSessions+Admission.swift` applies load and agent limits locally. Existing holders keep their devices. Dashboard readings can outlive scheduling freshness. |
| Can a stopped guest boot now? | `DeviceSessions+Starts.swift` coordinates starts and memory pressure. People have priority. A flow can release a stopped target and retry admission instead of holding it while waiting. |
| How long can control last? | A pool's optional `max_lease_seconds` starts at circuit dispatch, includes the handshake and excludes prior queue time. Renewal, Watch and reporting cannot extend it. |
| Can another disposable guest exist? | The daemon reserves a local filesystem slot across provisioning, warmup, use and retirement. This cap only covers participating processes. |

At the default 80% limit, CPU pressure can stop new grants. A person may still use an
already running guest under memory pressure alone. Agents do not get this exception.
The live admission checks and the dashboard's load colors serve different purposes.
See [sessions][sessions] and [pool configuration][control] for the precise rules.

### A single-use generation

In `Packages/TetherDaemon/Sources/TetherDaemonCore/`, start with `FleetWorkerRoot.swift`
and `FleetWorkerPool.swift`. A daemon validates private state, reserves a numbered
slot, then provisions through `FleetSimulatorSlot.swift` or `FleetEmulatorSlot.swift`.
A single-use worker offers one guest. Retirement withdraws it. A replacement competes
for capacity again and needs a fresh device ID.

`--fleet-worker-limit` bounds successive generations within one process.
`--fleet-worker-pool` bounds concurrent workers across participating processes.
Neither substitutes for the hub's access policy. Match `pool_reserved`, `provisioned`
and `retired` using `worker_generation` and `pool_slot`. A crash can leave a
`.tether-occupied` marker before provisioning finishes. Its extended attribute ties
the generation to directory identities. An empty directory alone says nothing about
guest liveness. Use `tether-fleet doctor worker` and the [recovery procedure][workers]
before reclaiming capacity.

## Builds and reviews

A build crosses three distinct boundaries.

1. **Upload.** `tether-hub/src/http/library.rs` authenticates the actor and handles
   multipart input, temporary files and space checks. `shares.rs` apportions access
   across people, including their tokens. `archive.rs` and its platform modules
   check structure, limits and metadata. The hub repackages a simulator app and
   preserves an APK. Passing these checks establishes no publisher trust.
2. **Catalog and review.** `library.rs` and `library.sql` relate apps, platform IDs,
   builds, comments and assets. Byline lookup uses account identity. Removing a member
   leaves shared content behind. Deleting an app removes its builds and related
   material. The shared UI lives in `Packages/TetherWebShared/`.
3. **Install.** Selecting a compatible build and device opens a review. Installation
   needs an explicit request. For the browser follow `fleetBuild.ts` and
   `FleetBuild.tsx` in Web Remote. For automation follow `transfer_build` in
   `http/devices.rs`, `agent/build.rs` in the link and `DeviceAgent::install`.
   Recheck platform, availability, hold and approval at execution. A simulator app
   runs with the Mac user's privileges. Use a dedicated test account for untrusted work.

Changing a review to Done or Rejected can enqueue a delivery. The operator approves
destinations in `review-hooks.json`. A team member with write access registers a
subscription. `webhooks.rs` and `webhooks/delivery.rs` handle persisted delivery,
timeouts and retries. Saving the same status again produces no new transition.
Receivers should tolerate duplicate delivery. See [Builds][builds] and [Review hooks][hooks].

## Flows, reports and Watch

The runner lives in `tether-fleet-client`. Start with `flow.rs` and
`flow/runner/fleet.rs::run_fleet`. Read `flow/record.rs` for recording results,
`flow/report.rs` for reporting, `flow/live.rs` for sharing and `flow/video.rs` for
video. The hub accepts reports and relays device requests. Killing a reporter or
losing a report does not prove a guest stopped.

* **Execution.** Validate the suite, choose compatible targets, acquire holds,
  prepare each guest, execute steps and record outcomes. Separate an assertion
  failure from an environment failure such as denied admission. Keep retries of
  a flow distinct from retrying an individual command with an unknown outcome.
* **Reporting.** A device job uses `TETHER_HUB_API_TOKEN` for control and a separate
  Build write credential in `TETHER_HUB_RUN_TOKEN` for reporting. When both ends
  negotiate heartbeats on `POST /api/v1/runs`, the runner posts about every
  30 seconds. The hub aborts the report and retires its feeds if
  180 seconds pass after creation or the last successful heartbeat. Late updates receive
  409. Legacy reports use a 24-hour inactivity rule. See `tether-hub/src/runs.rs`.
* **Watch.** The publisher upgrades `/api/v1/runs/<id>/watch/<slot>` or, for
  replay, `/api/v1/watch`. Signed-in viewers use `/api/watch/<id>`. Follow
  `http/watch.rs` and `web/watch.js`. A Watch tab receives a silent live feed.
  It cannot issue input or take over. Watching an agent through a paired device
  page is a separate feature with its own explicit takeover path.
* **Artifacts.** Watch frames are transient. Shared screenshots, selectors, recordings
  and run videos have separate opt-ins and retention. A flow result precedes its
  screenshot upload. A client-finished report allows 120 seconds to finish video uploads.
  Hub expiry immediately closes unfinished clips as `runner-lost`. See
  `http/library/video.rs`, `runs/video/policy.rs` and [Run videos][videos].

### External test drivers

`tether-fleet run` runs a command on the joined Mac under the host user. Follow
`tether-fleet/src/external.rs`, `flow/runner/fleet/external.rs` in the client and
`agent/local.rs` in the link. The CLI verifies the local guest against the held target
before boot and resolves its running identity again after boot. The driver receives
`TETHER_DEVICE_ID` and, on Android, `ANDROID_SERIAL`. Fleet credentials are removed
from the child environment. The driver must stay in the foreground and finish writing
JUnit before exit. On lost ownership the CLI stops the process group. This locality
check cannot authorize arbitrary remote command execution. See the [CLI guide][cli].

### Interpreting interrupted runs

When a job says Cancelled while a device remains busy, investigate runner progress,
reporting credentials and Mac ownership independently. The control heartbeat, agent
renewal, pool lease and run heartbeat each answer a different question.

## Durable state

Only one running hub can lock a state directory. A backup needs the files together.
Restoring only SQLite can pair the wrong membership data with private artifacts.

| Location | Owner and recovery implications |
| --- | --- |
| `hub.json` | `store.rs`, `accounts.rs`, `admin.rs`. Registered hosts, account and credential data, invites and origin. Administrative commands can change it while the hub runs. |
| `sessions.json` | Member browser sign-ins. Restoring these does not restore a live Mac connection or a device hold. |
| `hub.sqlite3` | `history.rs` maintains schema migrations, minute load aggregates and last-seen data. Library, runs, attachments and webhook tables store metadata and delivery state. |
| `library/` | Actual builds, recordings, comment images and run media. Coordinate file lifetime with database references. |
| `device-pools.json`, `review-hooks.json` | Optional operator policy. The hub follows the first while it runs and reads the second at startup. Preserve both during restores and validate before admitting traffic. |
| `hub.lock`, `hub.sock`, `this-mac.token` | Exclusive service lock, local status endpoint and the one-Mac join credential. The credential is sensitive. |
| Process memory | Live connections, circuit waiters, current offers, queue positions, Watch feeds and permits. Reconstruct these from new connections after restart. |
| Mac state | Separate from the hub. Includes local settings, outstanding shutdowns and, where configured, private worker state. The app and daemon have different enrollment and storage paths. |

Append a migration to `history.rs::MIGRATIONS` for a schema change. SQLite
`user_version` advances in order, one transaction per step. Exercise both a clean
database and an upgrade with existing records. Consider interruption between a
filesystem write and a database commit. Verify that failed uploads leave no visible
partial object and deletion makes old download references unusable.

Load reports accumulate into minute averages and peaks. History lasts 30 days unless `load-history` says otherwise.
Recordings last 72 hours. Build deletion can be scheduled. Run artifacts follow
their own rules. Consult [configuration][config] before changing retention.
Use the [backup and restore guide][ops] to rehearse an upgrade in isolated state.
A restored roster can restore old access. Keep Debug and Release identities separate
through `TetherIdentity` and `AppIdentity`.

## Change recipes

### Show a new device property

Suppose a provider can report a display characteristic without opening a session.
First decide whether the value is descriptive, required for matching, or known only
while a session is live. That decision determines whether changing it should invalidate
a queued claim.

1. Trace `DeviceDescriptor.inventoryCapabilities` and `DeviceRegistry.swift` in
   `Packages/TetherCore/`. Keep discovery free of boots, pairing and permission prompts.
   If a backend cannot establish the value, preserve unknown.
2. For a selectable capability, update `DeviceSummary` mapping, the allowed vocabulary
   in `device_filter.rs` and provider documentation. Keep host modes out of the
   device capability set. For a display-only field, leave matching unchanged.
3. Check both hub projections and `refresh_agent_revisions` in `fleet.rs`. Test
   missing data from an older host, reordered capabilities and a real capability
   change. Only the last should invalidate a revision for a set change.
4. Follow the controller through `dashboard.ts` to the device row and build picker.
   Check the portable client and MCP filter schema if users can select on the field.
   Verify the fallback page and a Mac reconnect with the same device name.

### Add a device operation

Use an existing operation with the same side effects as the model. A one-shot
read, a gesture and a recording require different cleanup.

1. Define the target, supported providers, required permission, cancellation point
   and success evidence. For a gesture, delivery and a verified screen change are
   distinct outcomes. For a recording, retain the exact recording identity to stop.
2. Implement and test the backend and local tool contract. Follow
   `tether-core/src/tools/{catalog,call,exec,remote}.rs`. Extend the UniFFI adapter
   if the Swift boundary changes. Regenerate bindings through `make bindings`.
3. Expose only intended Fleet operations in `tether-hub-link/src/agent.rs`, the hub
   relay and `tether-device-agent/src/agent.rs`. Bound arguments, result size and
   time. Verify the hold on the selected device at dispatch, including after waits.
4. Add the client schema and opt-in in `tether-fleet-client/src/fleet_mcp/devices.rs`
   where applicable. Check both CLI parsers. A new MCP tool does not automatically
   appear in Web Remote. Review the app, browser, daemon and CLI entry points separately.
5. Test success, unsupported provider, refused approval, unselected target, revoked
   access during a wait and release after takeover. Update `docs/devices.md`,
   affected Fleet guides and `Core/crates/tether-cli/skill/tether/` when applicable.

### Add a hub endpoint or report field

Start with the caller and the resource owner. Specify who can read, mutate and
delete it. Reuse the relevant browser or bearer authorization path. A public URL
must not turn possession of a report ID into access.

Follow `http.rs` into the route module, then the state owner. Bound request bytes
and concurrency before allocating expensive resources. Use the existing actor and
revocation checks for a long stream. Add a migration only for durable data. Return
a backward-compatible default to readers and test omitted fields with older clients.
For a new link message, negotiate a feature before sending it. If safe execution
requires peer support, decline the action on older peers.

Update the controller, React model, API client, CLI rendering and documentation that
consume the field. Check access after member removal, an expired report, a restarted
hub and a partially failed upload. Redact sensitive data at the producer.

## Verification

Run commands from the repository root in a Fleet checkout. Start with the smallest
affected layer. On a shared Mac use the Makefile wrappers, at most eight jobs and
disposable demo devices. Keep long-running services outside the build lock.

| Change | Focused check | Include a refusal or race |
| --- | --- | --- |
| Hub or host link | `Scripts/heavy.sh cargo test --manifest-path Core/Cargo.toml --locked -j 4 -p tether-hub -p tether-hub-link` | A stale claim after reconnect, a revoked token or an abandoned circuit |
| Portable CLI and runner | `Scripts/heavy.sh cargo test --manifest-path Core/Cargo.toml --locked -j 4 -p tether-fleet-client -p tether-fleet` | A pinned target vanishes while another remains eligible |
| Session manager | `make test-packages PACKAGE=TetherRemote FILTER=DeviceSessions` | A stale confirmation arrives after takeover |
| Connector and workers | `make test-packages PACKAGE=TetherAgent FILTER=HubLink` and `make test-packages PACKAGE=TetherDaemon FILTER=FleetWorker` | A disconnected link or mismatched worker generation |
| Dashboard | `make test-fleet-web`, then `make test-web` for both clients | Missing optional fields, disconnected hub, focus after row removal |
| End to end | `make test-flow-fleet` | Isolated demo hosts, both CLIs, ownership and report behavior |
| Documentation | `node Scripts/check-doc-links.mjs` | The checker reads tracked files. Check new files explicitly before staging. |

Find integration examples in `tether-hub/tests/authority.rs`, `sessions.rs`,
`proxy.rs` and `library/devices/replacement.rs`. For cross-process cases start in
`Scripts/test-flow-fleet.mjs` and `Scripts/fixtures/`. The [dashboard README][dashboard]
documents opt-in two-account browser and HTTPS checks. The default demo run cannot
establish native input, network extension behavior or production TLS. Use the
appropriate isolated platform fixtures for those. Follow the repository's shared
Mac rules and `make check` for the full suite.

### Two-host simulation

Use the repository's Node version and the following test to run a hub, two
synthetic hosts, a team member, an MCP client and a CI client on loopback.
Setting `TETHER_TEST_NODE` makes a missing or unsupported runtime a test failure.

```sh
TETHER_TEST_NODE="$(command -v node)" Scripts/heavy.sh cargo test --manifest-path Core/Cargo.toml \
  --locked -j 4 -p tether-fleet --test real_hub two_hosts_contend_and_recover -- --nocapture
```

The driver confirms the winner of each booking, the independent job on the
second host, and a live Watch frame. It loses a booking response, interrupts
a tap and waits for cleanup and recovery. It checks that the original Watch
booking ended by cancellation and reports queue, attach, readiness, first
reply, first frame and granted time in milliseconds. A zero is a valid
measurement. A missing value fails this scenario. The Core workflow requires
the Node driver. The test uses its own directory and endpoints. It
cannot verify a physical host's cleanup or the latency of a real network.

## Failure diagnosis

Capture the operation, approximate time, client type and last successful boundary.
Use synthetic identifiers in a published reproduction. Never attach an unfiltered
network trace or a real device screenshot.

| Symptom | First distinction | Next place to look |
| --- | --- | --- |
| Hub responds but Mac is absent | `/healthz` proves service reachability only. Is the host registered or actually connected? | `tether hub status` against the same state folder, daemon link events, proxy upgrade for `/hub/v1/control` |
| Mac is online but a device is missing | Compare the browser inventory with authorized virtual targets. | Registry collisions, physical-device policy, pool token IDs, host mode, capabilities and the latest report |
| List works but Open fails | Static page, configuration, circuit, pairing and confirmation are separate stages. | Web root at startup, `/h/` routing, circuit upgrade, current membership, session confirmation |
| Device looks free but a job waits | The browser may show an older snapshot. A reservation, start or cleanup can already exist. | Refresh revision, then inspect queue, Mac load, agent cap and outstanding work |
| An inspection fails intermittently | Distinguish a held device from an exhausted inspection permit or delayed release. | `http/devices/inspect.rs`, `inspections.rs` and the Mac release callback |
| A job ends but a guest remains | Determine who started the guest and whether the reporter or actual runner exited. | Session owner, boot callback, `FleetShutdown` or worker generation and retirement events |
| Run exists but Watch is blank | Was sharing enabled, is the publisher live and can this viewer join? | Report status, viewer limits and both publishing and viewing WebSocket routes |
| Review saved but no hook arrived | Was there a qualifying status transition and an enabled registration at that time? | Approved destination, registration state, delivery attempts and retry deadline |

For an incident, use [Troubleshooting][trouble] and [Operations][ops]. For protocol
changes, keep [provider behavior][providers], [agent access][control], [flow runs][runs]
and the [configuration reference][config] aligned with the implementation.

[guides]: https://github.com/ldakhoa/tether/blob/main/docs/fleet.md
[architecture]: https://github.com/ldakhoa/tether/blob/main/docs/architecture.md
[hub]: https://github.com/ldakhoa/tether/blob/main/docs/fleet-hub.md
[ops]: https://github.com/ldakhoa/tether/blob/main/docs/fleet-operations.md
[hubsrc]: https://github.com/ldakhoa/tether/tree/main/Core/crates/tether-hub/src
[linksrc]: https://github.com/ldakhoa/tether/tree/main/Core/crates/tether-hub-link/src
[dashboard]: https://github.com/ldakhoa/tether/blob/main/Fleet/README.md
[client]: https://github.com/ldakhoa/tether/tree/main/Core/crates/tether-fleet-client/src
[providers]: https://github.com/ldakhoa/tether/blob/main/Fleet/PROVIDERS.md
[security]: https://github.com/ldakhoa/tether/blob/main/docs/fleet-security.md
[people]: https://github.com/ldakhoa/tether/blob/main/docs/fleet-people.md
[sessionssrc]: https://github.com/ldakhoa/tether/tree/main/Packages/TetherRemote/Sources/TetherRemoteHost/DeviceSessions
[sessions]: https://github.com/ldakhoa/tether/blob/main/docs/fleet-sessions.md
[control]: https://github.com/ldakhoa/tether/blob/main/docs/fleet-device-control.md
[workers]: https://github.com/ldakhoa/tether/blob/main/docs/fleet-disposable-workers.md
[builds]: https://github.com/ldakhoa/tether/blob/main/docs/fleet-builds.md
[hooks]: https://github.com/ldakhoa/tether/blob/main/docs/review-hooks.md
[videos]: https://github.com/ldakhoa/tether/blob/main/docs/run-videos.md
[config]: https://github.com/ldakhoa/tether/blob/main/docs/fleet-configuration.md
[trouble]: https://github.com/ldakhoa/tether/blob/main/docs/fleet-troubleshooting.md
[runs]: https://github.com/ldakhoa/tether/blob/main/docs/fleet-runs.md
[cli]: https://github.com/ldakhoa/tether/blob/main/docs/fleet-cli.md
