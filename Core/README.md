# Tether core (Rust)

The part of Tether that does not need Apple frameworks: the device model, gestures, the MCP tools
(more than 150), approvals and handoff, the MCP server on a Unix socket, the crash summariser and
Build & Run. Platform code (simulator and device backends, screenshots, recording, UI) stays in
Swift and plugs in through UniFFI foreign traits.

```
Core/
  crates/tether-core            the library; no Apple or FFI code
  crates/tether-ffi             UniFFI bindings (staticlib) used by Packages/TetherAgent
  crates/tether-mcp             `tether-mcp`, the stdio helper agents launch
  crates/tether-cli             `tether`, the command-line tool (with `tether hub`, over tether-hub),
                                the agent skill it installs and, in `skill/`, the Claude
                                Code plugin around it
  crates/tether-android-host    Android emulators on a Linux or macOS machine without the app: one
                                private folder, adb server and emulator per worker
  crates/tether-components      installs and removes iOS runtimes and Android images on a Mac, with
                                Xcode's and Android's own tools
  crates/tether-device-agent    what a hub may do with a device it holds, through tether-core's
                                tools: one copy for the Mac (tether-ffi) and for tether-fleet
  crates/tether-fleet           `tether-fleet`, remote client and local host checks (docs/fleet-cli.md)
  crates/tether-fleet-client    HTTP transport, Fleet API, MCP, flow runner and reports shared by
                                both commands; only `tether` supplies a local device connector
  crates/tether-gateway         `tether-gateway`, which stands in front of a hub and answers a device
                                tool in the tool's own remote protocol (docs/fleet-gateway.md)
  crates/tether-remote          the protocol the iPhone and iPad app speaks to the Mac
  crates/tether-remote-ffi      UniFFI bindings for it, used by Packages/TetherRemote
  crates/tether-remote-wasm     the client side of it in WebAssembly, for the browser client
  crates/tether-h264-wasm       the browser's on-demand software H.264 decoder
  crates/tether-net             the HTTP and HTTPS capture proxy behind the Network tab and tools
  crates/tether-reach           touch inspection records shared by the tools and the portable hub
  crates/tether-hub             the self-hosted fleet hub: `tether-hub`, its server program, and
                                the commands `tether hub` shares (docs/fleet-hub.md), with each Mac's
                                load history in SQLite; builds for Linux
  crates/tether-hub-link        the link between a Mac and a fleet hub: protocol, connector,
                                the Mac's load sampler, and the limits of the session grace
                                period, the load limit and the agents' cap
  crates/tether-linux-host      `tether-linux-daemon`, what `tether serve` runs on Linux: tether-core's
                                tools over the same socket (docs/standalone.md#on-linux)
  crates/tether-web-host        serves the browser page there, and answers it: devices, live pictures,
                                input and the tools of its panels
  crates/tether-x86sim          iOS simulators on Linux through a separately installed x86sim: the
                                ones a person keeps, and the session tether-fleet's workers use
  crates/tether-scratch         temporary folders for the tests, removed when the test program ends
  crates/tether-service         `tether service`: launchd and systemd units for the hub, a Mac and its
                                workers, shared by the three commands
  crates/tether-update          `tether update`: installs a newer version with Homebrew or npm,
                                restarts the services and goes back when it does not answer
  crates/uniffi-bindgen-swift   build-time tool that writes the Swift bindings
```

## Tap routing

The MCP client plans multi-step work and handles exceptions. Use a known ref,
identifier or label directly. One request can check the expected state and publish
the same observation as a fresh snapshot or diff.

```json
{"ref":"@e2","wait_for":{"identifier":"save","value":"Saved"},"return_ui":true}
```

Use a single `intent` instead of a selector for a goal such as "Keep a copy for later".
Unique exact label and identifier matches stay local. For a semantic match the host
can ask Jev for one button. This feature is off by default.

Fleet agents can use exact labels and identifiers locally. For ambiguous taps,
inspect fresh refs and choose a target in the client. Fleet credentials do not
authorize an external choice service. Fleet-paired browsers cannot configure
Jev or its key. A daemon connected to a hub disables Jev for all clients.

On a standalone Mac or in a paired browser with debugging tools enabled, open
**Settings → Agents → Jev** and turn on **Use Jev for Ambiguous Taps**.
The switch applies to all apps on iOS Simulator, including system apps, across
the host’s open and future agent sessions. The browser’s **Agent** tab has the
same switch. Switching apps while Jev is deciding cancels the proposed tap.

Older single-app settings and the `TETHER_JEV_BUNDLE_ID` launch default stay
limited to that app until you choose **Use in All Apps** or turn Jev off and
back on. A saved switch setting takes precedence over the launch default.

The host sends the intent and up to 32 visible button labels to OpenCode's
`jev-1.13-free` endpoint. A button label can contain user data. Avoid sensitive
screens and consequential actions. Tether never switches to a paid model.

An OpenCode Console API key is optional. Use **Add Key** in the same settings
pane to save it in the Mac host’s Keychain. In a browser, enter the key over
HTTPS or on localhost. Standalone sessions that use Jev share the key. A directly paired browser
with debugging tools can replace or remove it and see whether a key is saved.
The host never sends a saved key back to a browser or MCP client. Turning off
Jev leaves the key in Keychain until you choose **Remove**.

The core verifies the chosen button and checks the live tree again before input.
A `handoff:ask`, `handoff:wait`, `handoff:refresh` or `handoff:plan` error means
no tap was sent. The client can clarify, wait for a known condition, refresh refs
or select a different plan. A timeout after a delivered tap requires checking the
screen before retrying.

## Building

Use Xcode and rustup in `~/.cargo/bin`. Run these commands from the repository root
so rustup uses [Rust 1.100.0](../rust-toolchain.toml) with the native Mac target,
`aarch64-apple-darwin` on Apple silicon or `x86_64-apple-darwin` on Intel.

```sh
rustup toolchain install --no-self-update
Scripts/build-core.sh          # release: what the app ships
Scripts/build-core.sh --debug  # faster to compile
TETHER_RUST_FAST=1 Scripts/build-core.sh  # optimized, but without the slow whole-program step
```

`make core` and Debug builds of the apps use `TETHER_RUST_FAST=1`. `Scripts/release-mac.sh` builds
the libraries again without it.

The script rewrites these files only when its inputs change.

| Output | What |
| --- | --- |
| `Packages/TetherAgent/Frameworks/TetherCoreRust.xcframework` | `libtether_ffi.a` and its C header |
| `Packages/TetherAgent/Sources/TetherCoreFFI/TetherCoreFFI.swift` | generated Swift bindings |
| `Core/build/tether-mcp` | the helper, to copy to `Tether.app/Contents/MacOS/tether-mcp` |

All three are gitignored. Run the script before `swift build` in `Packages/TetherAgent` and as an
Xcode pre-build step.

`Scripts/build-remote-core.sh` also builds for `aarch64-apple-ios` and for the simulator
(`aarch64-apple-ios-sim` on Apple silicon, `x86_64-apple-ios` on Intel). It produces `TetherRemoteRust.xcframework`
and `TetherRemoteFFI.swift` for `Packages/TetherRemote`, and the browser client. For the client it
builds `tether-remote-wasm` and `tether-h264-wasm` with the `wasm-release` profile (optimized for
size for the protocol and speed for video), runs `wasm-bindgen --target web`
on each into `Packages/TetherRemote/Web/src/pkg/`, and builds the page in
`Packages/TetherRemote/Web` with Vite into `Packages/TetherRemote/Sources/TetherRemoteHost/Web/`,
which the package bundles. The [browser build](../Packages/TetherRemote/Web/README.md#building)
needs Node.js 22.18 or later and pnpm. The script looks for Node on `PATH` and in Homebrew's
folders. It runs `pnpm install --frozen-lockfile` on the first build and when a project's
`package.json` or `pnpm-lock.yaml` changes. It also checks pnpm's installed lockfile in each
project so that switching branches after a separate install rebuilds the pages with the
right dependencies. It skips Vite when both pages are up to date.

Install the WebAssembly target and command-line tool from the repository root.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version <the crate's wasm-bindgen version> --locked
```

The CLI's version must equal the `wasm-bindgen` version pinned in
`crates/tether-remote-wasm/Cargo.toml`; the script stops with the exact command when it does not.
Run `make test-web` to build and test both browser clients and check the middleware.
Run `make test-fleet-web` to build and test the
[Fleet dashboard](../Fleet/README.md) independently.

Protocol version 3 adds the foldable state advertised by `PostureChanged`, the `SetPosture`
request and display-scoped touches. Versions 1 and 2 keep their existing message shapes. See
the [browser page documentation](../Packages/TetherRemote/Web/README.md) for the controls.

Protocol version 9 adds `AppUploadChunk` and `CancelAppUpload`, with which a paired browser sends
an app file for the host to install once the person at the Mac allows it. Version 10 adds device
sessions for a host that keeps one person per device: the client says which devices it shows
(`ShowDevices`), ends or takes over a session (`EndSession`, `TakeOver`), and the host says who
holds each device (`DeviceSessions`) and why a session ended without its person (`SessionEnded`).
A client older than 10 is refused someone else's device through the stream and tool replies and
`InputRefused`. Version 11 adds a device's sound: a client names the one device it wants to hear
(`Listen`), the host says what each device can give it (`DeviceSound`) and sends Opus packets of
that device (`SoundPacket`); a host sends neither to a client that did not ask. Version 12 adds
optional browser microphone input, version 13 adds session links for the holder and exact resume
requests, and version 14 binds takeover confirmation to one specific hold. Each version's
additions are listed in
[`version.rs`](crates/tether-remote/src/version.rs).

The link between a Mac and a fleet hub (`tether-hub-link`) has no version number: the hub's
`Welcome` lists the features it takes and the Mac's `Hello` the ones it keeps, each side sends
optional messages and fields only when the other listed the feature, and both ignore what they do
not know. `load` covers load reports, listed by the hub; `sessions`, listed by both, covers device
sessions: the members a hub names with a pairing
request (`StartPairing.member`) and lists after any change (`Members`), the fleet's grace period
(`Welcome.session_grace_seconds`) and who holds each device (`DeviceSummary.session`).
`admission`, listed by both, covers a Mac that says no when it is full: the fleet's load limit and
agents' cap (`Welcome.load_limit_percent`, `Welcome.agent_devices`) and a device waiting for its
turn to start (`DeviceSummary.start`). `end_session`, listed by the Mac, lets the hub end a
member's session (`EndSession`, answered by `SessionEndAnswer`).

## Checks

```sh
cd Core
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo clippy -p tether-remote-wasm --target wasm32-unknown-unknown -- -D warnings
TETHER_BUILD_TESTS=1 cargo test -p tether-core --test build   # also builds a real fixture app
```

The opt-in build test generates a tiny iOS app with `/usr/local/bin/tuist` (override with
`TUIST`) and builds it for a simulator destination. It never boots, installs or launches.

The optional flow checks create, boot and remove a disposable device. From the repository
root on an Apple silicon Mac, choose an installed iOS 26 runtime with the iPhone 17 device
type or an English Google APIs ARM64 Android phone image with the SDK build tools and a JDK:

```sh
make test-flow-ios DEBUG=1 JOBS=6 FLOW_IOS=26-3
make test-flow-android DEBUG=1 JOBS=6 FLOW_ANDROID_API=35
```

These commands exercise the built CLI through a private MCP socket. They fail if the live
test is skipped. They are separate from `make check` so a normal build never boots a device.
The iPhone probe checks overlapping controls, rotation, drag distance and a two-way search.
Android searches Settings in both directions and verifies that tapping the result opens the
expected page. Both checks also record the device during the flow, read the silent MP4 in
chunks and decode frames from two points in the movie. Neither test requires a device account.

For individual checks, use only disposable `TetherTest-` devices you created. From the
repository root, after building the bindings, set `UDID` to an iOS 26+
iPhone simulator and `AVD` to a fresh English Android phone emulator. Run each test separately:

```sh
Scripts/heavy.sh swift build --build-tests --package-path Packages/TetherAgent -j 6
TETHER_REACH_LIVE_UDID="$UDID" Scripts/with-simulator.sh "$UDID" Scripts/heavy.sh \
  swift test --skip-build --package-path Packages/TetherAgent --filter TouchReachLiveTests

Scripts/heavy.sh Scripts/build-android-agent.sh
Scripts/heavy.sh swift build --build-tests --package-path Packages/TetherAndroid -j 6
TETHER_ANDROID_TOUCH_LIVE_TESTS=1 Scripts/with-emulator.sh "$AVD" Scripts/heavy.sh \
  swift test --skip-build --package-path Packages/TetherAndroid --filter AndroidTouchLiveTests
```

The simulator test installs a small app with overlapping buttons, checks which button responds
through MCP and measures a controlled scroll. The emulator test opens Settings and verifies
navigation in portrait and landscape. To exercise `flow run` with the same test server, build
the standalone CLI and set `TETHER_REACH_LIVE_CLI` to the absolute path of its `tether` binary
when running `TouchReachLiveTests`. For an English Android phone emulator, use:

```sh
TETHER_REACH_LIVE_CLI="$PWD/build/standalone/bin/tether" TETHER_SCROLL_LIVE_ANDROID=1 \
  Scripts/with-emulator.sh "$AVD" Scripts/heavy.sh swift test --skip-build \
  --package-path Packages/TetherAgent --filter AndroidScrollLiveTests
```

Both wrappers stop the test devices; remove your disposable devices afterwards.

## How the pieces fit

- **Server.** `tether_core::server::AgentServer` listens on a Unix socket (`rmcp` 3.12.1, one
  task per connection). Each `tools/call` runs inside a cancellation scope: a
  `notifications/cancelled` or a hang-up stops the gesture in flight and withdraws any question
  to the user.
- **State file.** Next to the socket, `<socket>.state` (mode 0600) records the app's pid, its start
  time and whether the server is on. The helper reads it to tell "app not running" from "server
  switched off". A host that opens its socket only after listing the devices says `"starting":true`
  until then, and the helper waits up to 25 seconds for it.
- **Helper.** `tether-mcp` relays stdio to the socket. `TETHER_MCP_SOCKET` overrides the socket
  path; `TETHER_MCP_NO_LAUNCH=1` stops it launching the app (`open -g -j -b dev.tether.Tether
  --args --launched-by-agent`). Without a connection every request gets a -32000 error, and
  the first one that finds the server up is relayed, as are all after it. A helper
  inside a Debug build (`dev.tether.Tether.debug`) reaches that build's own socket and app;
  `TETHER_BUNDLE_ID` points one outside any bundle at it (`tether_core::identity`).
- **Orientation.** `DeviceOrientation` maps between native and upright points. Screenshots and
  `describe_ui` frames are upright; points from agents are mapped back to native before input.
- **FFI.** Swift implements `FfiDeviceHost`, `FfiSessionHost`, `FfiApprovalHost`,
  `FfiHandoffHost`, `FfiRecordingHost` and `FfiServerObserver`. Rust futures run on one
  multi-thread Tokio runtime. Dropping a Rust future that awaits Swift cancels the Swift task;
  Swift cancellation reaches Rust through explicit `cancel()` calls.
- **Optional tool groups.** Some tools exist only when the host supplies what they need, and
  `tools/list` leaves them out otherwise. `ToolHost.network` (`NetworkHost`) enables the eight
  `network_*` tools: `network_start` and `network_stop` turn a device's traffic capture on and off
  (starting asks the user first), `network_status` says what is still needed (on a phone, the
  steps a person must do), `network_requests` and `network_request` read what was recorded,
  `network_clear` forgets it and `network_export_har` writes a HAR file. `network_set_conditions`
  slows or fails the device's traffic through the proxy (a preset such as 3G or Offline, or
  latency, bandwidth and failure rate, optionally for some hosts only) until capture stops; the
  requests it affects are marked. Captured traffic is shown as recorded, credentials included. `ToolHost.lookin` does the same for the `lookin_*` tools.
- **App actions.** `send_push_notification`, `set_app_permission`, `set_status_bar`,
  `clear_status_bar` and `reset_keychain` put the app under test into a state, as the window's App
  Actions tab does; `launch_app` also takes `language`, `locale` and `time_zone` for that launch
  only. Only `reset_keychain` asks the user first. They reach Swift's `AppActionsSession` through
  four `FfiSessionHost` methods (enum-like values cross as the raw values both sides share). A
  device that cannot do an action (everything but a simulator) fails with one sentence naming it.
  The model, `tether_core::app_actions`, mirrors Swift's `AppActions.swift`; keep them in step.
- **Small tools.** `rotate`, `go_back`, `hide_keyboard`, `create_simulator` and `delete_simulator`
  (`tools/navigation.rs`, `tools/simulators.rs`), plus `launch_app`'s `name` and `environment` and
  `list_apps`' `running_only`. Backends opt in through `DeviceSession` methods that default to
  `Unsupported` (`rotate_to`, `current_orientation`, `system_back`, `hide_keyboard`,
  `running_apps`) and `DeviceBackend`'s `create_simulator` and `delete_device` (the app's
  `create_simulator` and `simulator_catalog` also cover Android profiles and system images when the
  Mac has an Android SDK); the tools fall back
  on the UI tree where a device has no such method (iOS back button and keyboard keys). `rotate`
  runs on the device's own session, not the upright wrapper. Only `delete_simulator` asks the user
  first, never remembers the answer for the session, and refuses anything that is not a simulator
  before asking.
- **Step commands.** `run_steps` takes short text commands, one per line. `tools/step_text.rs`
  parses them into a closed `Command` enum (it also has `done` and `handoff`, which `run_steps`
  refuses) and refuses the whole text over one bad line. `tools/session/step_runner.rs` runs
  them under one device lock, each as the tool call it stands for, so feed entries, approvals
  and errors are that tool's own; consecutive fills become one call. After each command it
  compares the screen the action returned with the one before (`ax_refs/page.rs`) and stops,
  without an error, when it has become another page, unless the command was a `launch` or a
  `back`, or the next one is a `wait` for an element, which names the page the commands after
  it are for. A page the run came to and left is one its caller never saw, so the result tells
  what it showed (`ax_refs::page_text`, no refs or frames) before the screen the run ends on.
  The parser and the runner are kept apart from the tool so that other callers can drive the
  same commands. `run_on_devices` (`tools/session/device_runs.rs`) reads the commands for every
  device first and then makes one `run_steps` call per device at the same time, so holds, approvals
  and feed entries are those of each device, and gathers the results in one answer.
- **Goals.** `run_goal` drives the same commands from a model. `tether_core::goal` holds the
  setting (`Goals`, off by default, shared by the server's connections), the table of the three
  agents it runs for (`SOURCES`: the client name each sends, its program, model
  and effort; `ModelSource::for_client`), the overrides file (`run-goal.json`, or
  `TETHER_RUN_GOAL_CONFIG`), finding the programs (`locate.rs`), the model process (`process.rs`:
  an empty folder, a bare environment, its own process group, killed with the goal) and one small
  driver per program's protocol (`claude.rs`, `codex.rs`, `antigravity.rs`), each tested against
  recorded lines. `tools/session/goal_runner.rs` keeps one conversation per goal: it sends the goal
  and the screen, runs each reply line by line through `StepRun` (so the page guard, approvals and
  the never-twice rule are `run_steps`' own), sends back what ran and the screen, and ends on
  `done`, `handoff`, the step limit, a failure, the person declining, or cancellation. A `wait`
  for an element to appear runs only when the goal or a screen the model was given has what it
  names: a small model tends to wait for what it guesses the next page holds, which would spend
  the whole timeout, so the reply stops there and the model gets the screen instead. A goal that
  ends `done` returns the commands that ran as one text for `run_steps`, and writes it to the
  file `save` names: `StepRun` hands back each run's commands with refs written as the
  identifier or label that names the same element alone, and whether its last command left the
  page; the goal runner joins the replies and, where one began on a page the reply before had
  just opened, writes a `wait` for that page's new title (`new_titles`), or failing that for
  another element only it has, so that the page guard lets a single run carry on. The session
  remembers the client's name from `initialize`, or from the `_meta` of the first request of a
  client that opens with `server/discover` instead (or the agent the `tether` command names in the
  `dev.tether/agent` capability), lists the tool only when the setting is on and that agent's
  program is found, and for Codex and Antigravity adds a line to the instructions and opens the
  tool's description with the same advice, because not every agent shows its model the
  instructions. `tether-ffi`
  turns it on and off (`FfiServerConfig.run_goal`, `set_run_goal_enabled`) and reports each
  agent's program and model (`run_goal_sources`).
- **Simulator camera.** `set_camera_feed` makes the camera of an iPhone or iPad simulator show an
  image, a video played in a loop, or one of this Mac's cameras, and with `bundle_id` launches the
  app with the camera; only apps launched that way see it. Only a Mac camera asks the user first.
  It reaches Swift's `CameraFeedSession` through two `FfiSessionHost` methods; the Swift side
  matches a Mac camera's name. The model is `tether_core::camera`; how the camera works is in
  `Packages/TetherSimulator/SimCamera/README.md`.
- **Accessibility.** `tether_core::accessibility` audits a screen from its accessibility tree and a
  screenshot (labels, touch targets, estimated text contrast, images, repeated labels, and with
  `largest_text` the layout at the largest text size, which it always switches back) and works out
  the order VoiceOver would read it in. The read-only `accessibility_audit` tool and the window's
  Accessibility tab both run it, the tab through three `tether-ffi` functions that take the Swift
  session, so an agent and a person see the same findings for the same screen.
