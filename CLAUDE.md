# Tether

Tether is a macOS app that mirrors and controls iPhones, iPads, iOS simulators and Android emulators,
and exposes them to AI agents through an MCP server and a `tether` command-line tool.

If `.reference/progress.md` exists (local notes, never committed), read it before starting: it holds
the current state, open work and the rules for this machine.

## Layout

- `App/`: the macOS app (SwiftUI, Swift 6 with complete strict concurrency, macOS 26). `Sources/`,
  `Tests/` (the app's unit and snapshot tests), `Scripts/` (`snapshot.sh` renders one window of the
  demo app to a PNG), `Screenshots/` (demo-mode images only).
- `Packages/`: Swift packages the app links, one per concern: `TetherCore` (device model, sessions,
  identity), `TetherSimulator`, `TetherAndroid`, `TetherPhysical` (real devices and the input
  driver), `TetherAgent` (the bridge to the Rust core), `TetherInspector` (the inspector column),
  `TetherWebInspector`, `TetherTheme`, `TetherRecording`, `TetherRemote`, `TetherDiagnostics`,
  `TetherPrompts`, `TetherLookin`.
- `Core/`: the Rust workspace. `tether-core` (tools, approvals, MCP logic), `tether-mcp`,
  `tether-cli` (the `tether` command and its agent skill), `tether-ffi` (UniFFI bindings for
  `TetherAgent`), `tether-remote` and `tether-remote-ffi` (the protocol shared with the iOS app),
  `tether-net`.
- `iOS/`: the iOS companion app (`TetherMobile`), with its own Tuist project and UI tests.
- `Project.swift`, `Tuist.swift`: the Tuist project. Generated `.xcodeproj`/`.xcworkspace` files are
  not committed.
- `Scripts/`: build, release and resource-limiting helpers (see below).

## Building and checking

Several agents and a person often share this Mac and this checkout, so heavy work is serialized:

- Wrap every build and test run in `Scripts/heavy.sh` (one at a time, low priority). Cap jobs at
  8 (`-j 8`, `-jobs 8`) and never use `swift test --parallel`. Do not wrap anything long-running
  (the app, a server, a log stream).
- Boot simulators only through `Scripts/with-simulator.sh <udid>[,<udid>...] <command>`. It accepts
  only devices named `TetherTest-...`; create your own and delete only the UDIDs you created. Take
  the simulator slot first, then `heavy.sh`. `Scripts/with-emulator.sh` does the same for Android.

The full set of checks, from the repository root:

```sh
Scripts/heavy.sh Scripts/build-core.sh          # Rust core and its Swift bindings
Scripts/heavy.sh Scripts/build-remote-core.sh   # remote protocol and its Swift bindings
(cd Core && ../Scripts/heavy.sh cargo test -j 8 --workspace)
(cd Core && ../Scripts/heavy.sh cargo clippy -j 8 --workspace --all-targets -- -D warnings)
(cd Core && cargo fmt --all --check)
# each package in Packages/:
(cd Packages/TetherCore && ../../Scripts/heavy.sh swift test -j 8 -Xswiftc -warnings-as-errors)
Scripts/heavy.sh tuist generate --no-open
Scripts/heavy.sh xcodebuild -jobs 8 -workspace Tether.xcworkspace -scheme Tether \
  -destination platform=macOS -derivedDataPath Derived SWIFT_TREAT_WARNINGS_AS_ERRORS=YES test
```

Build the bindings (`build-core.sh`, `build-remote-core.sh`) before `tuist generate` in a clean
checkout. Check test counts against what you expect: a pass with fewer tests than before usually
means something was not rebuilt.

## Builds and identities

- Debug builds are `dev.tether.Tether.debug`, shown as "Tether Debug", with their own preferences,
  Application Support and Caches folders, socket and Keychain items. Release builds are
  `dev.tether.Tether`. All names come from `TetherIdentity` (Swift) and `AppIdentity` (Rust,
  `tether-core/src/identity.rs`); never hard-code them.
- The app's test host is the Debug app in demo mode. Snapshot tests write PNGs to the folder in
  `TEST_RUNNER_TETHER_SNAPSHOT_DIR` when it is set.
- Do not run a Release build live on a machine where someone uses Tether: it shares their real
  preferences and socket.

## Testing on a shared Mac

- Never post synthetic mouse or keyboard events, move the pointer, or bring windows to the front.
  Reach UI states through launch arguments, demo mode, debug hooks, snapshot tests or Accessibility
  actions.
- Never write the Mac clipboard or a simulator's pasteboard (the simulator syncs it to the Mac).
- Never touch simulators, emulators or devices you did not create.

## Writing code

- The Mac UI follows current Apple apps: Xcode's Device Hub for the sidebar and inspector, Xcode's
  Settings window (a sidebar of panes) for Settings. Use system controls, materials, text styles
  and SF Symbols; no custom chrome where the system has a component.
- The iOS app is native Apple UI throughout.
- No absolute paths, personal names, team IDs or device identifiers in tracked files. Code
  adapted from elsewhere gets a `NOTICE` entry (see `Packages/TetherSimulator/NOTICE`).
- Write comments, names and documents for an outside reader.

## Commits

- Small commits straight to `main`. The subject is a prose sentence about what the product now
  does ("Show the inspector's filters as a pop-up button when segments don't fit"), with a body in
  the same style wrapped at 100 columns.
- Each commit must build and pass its checks on its own.
- `.reference/` holds local research material and notes. It is ignored and must never be committed.
