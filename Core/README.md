# Tether core (Rust)

The part of Tether that does not need Apple frameworks: the device model, gestures, the MCP tools
(more than 90), approvals and handoff, the MCP server on a Unix socket, the crash summariser and
Build & Run. Platform code (simulator and device backends, screenshots, recording, UI) stays in
Swift and plugs in through UniFFI foreign traits.

```
Core/
  crates/tether-core            the library; no Apple or FFI code
  crates/tether-ffi             UniFFI bindings (staticlib) used by Packages/TetherAgent
  crates/tether-mcp             `tether-mcp`, the stdio helper agents launch
  crates/tether-cli             `tether`, the command-line tool (with `tether hub`, over tether-hub),
                                and the agent skill it installs
  crates/tether-remote          the protocol the iPhone and iPad app speaks to the Mac
  crates/tether-remote-ffi      UniFFI bindings for it, used by Packages/TetherRemote
  crates/tether-remote-wasm     the client side of it in WebAssembly, for the browser client
  crates/tether-net             the HTTP and HTTPS capture proxy behind the Network tab and tools
  crates/tether-hub             the self-hosted fleet hub: `tether-hub`, its server program, and
                                the commands `tether hub` shares (docs/fleet.md), with each Mac's
                                load history in SQLite; builds for Linux
  crates/tether-hub-link        the link between a Mac and a fleet hub: protocol, connector,
                                the Mac's load sampler, and the limits of the session grace
                                period, the load limit and the agents' cap
  crates/uniffi-bindgen-swift   build-time tool that writes the Swift bindings
```

## Building

```sh
Scripts/build-core.sh          # release: what the app ships
Scripts/build-core.sh --debug  # faster to compile
```

It needs rustup's toolchain in `~/.cargo/bin` with the `aarch64-apple-darwin` target, and Xcode.
It writes, and only rewrites when inputs changed:

| Output | What |
| --- | --- |
| `Packages/TetherAgent/Frameworks/TetherCoreRust.xcframework` | `libtether_ffi.a` and its C header |
| `Packages/TetherAgent/Sources/TetherCoreFFI/TetherCoreFFI.swift` | generated Swift bindings |
| `Core/build/tether-mcp` | the helper, to copy to `Tether.app/Contents/MacOS/tether-mcp` |

All three are gitignored. Run the script before `swift build` in `Packages/TetherAgent` and as an
Xcode pre-build step.

`Scripts/build-remote-core.sh` does the same for the remote protocol: `TetherRemoteRust.xcframework`
and `TetherRemoteFFI.swift` for `Packages/TetherRemote`, and the browser client. For the client it
builds `tether-remote-wasm` with the size-oriented `wasm-release` profile, runs `wasm-bindgen
--target web` on it into `Packages/TetherRemote/Web/src/pkg/`, and builds the page in
`Packages/TetherRemote/Web` with Vite into `Packages/TetherRemote/Sources/TetherRemoteHost/Web/`,
which the package bundles (all gitignored; see `Packages/TetherRemote/Web/README.md`). So it also
needs Node.js `^20.19.0 || >=22.12.0` (Vite's requirement; the script uses the first suitable one
on `PATH`, then Homebrew's, runs `npm ci` the first time and after the lockfile changes, and skips
Vite when no file of the page changed), and:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version <the crate's wasm-bindgen version> --locked
```

The CLI's version must equal the `wasm-bindgen` version pinned in
`crates/tether-remote-wasm/Cargo.toml`; the script stops with the exact command when it does not.
After a build, `node --test Packages/TetherRemote/Tests/Web/` checks the generated module and the
page's source modules under Node 18 or later (each file also runs alone, `node <file>`, from
Node 16).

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
that device (`SoundPacket`); a host sends neither to a client that did not ask. Each version's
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

## How the pieces fit

- **Server.** `tether_core::server::AgentServer` listens on a Unix socket (`rmcp` 3.12.1, one
  task per connection). Each `tools/call` runs inside a cancellation scope: a
  `notifications/cancelled` or a hang-up stops the gesture in flight and withdraws any question
  to the user.
- **State file.** Next to the socket, `<socket>.state` (mode 0600) records the app's pid, its start
  time and whether the server is on. The helper reads it to tell "app not running" from "server
  switched off".
- **Helper.** `tether-mcp` relays stdio to the socket. `TETHER_MCP_SOCKET` overrides the socket
  path; `TETHER_MCP_NO_LAUNCH=1` stops it launching the app (`open -g -j -b dev.tether.Tether
  --args --launched-by-agent`). Without a connection every request gets a -32000 error. A helper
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
