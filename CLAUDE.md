# Tether

Tether is a macOS app that mirrors and controls iPhones, iPads, iOS and watchOS simulators and
Android emulators, and exposes them to AI agents through an MCP server and a `tether` command-line
tool. The repository is public: `README.md` describes the product for people who use it, and this
file is for whoever changes it.

If `.reference/progress.md` exists (local notes, never committed), read it before starting: it holds
the current state, open work and the rules for this machine.

## Layout

- `App/`: the macOS app (SwiftUI, Swift 6 with complete strict concurrency, macOS 26). `Sources/`,
  `Tests/` (the app's unit and snapshot tests), `Scripts/` (`snapshot.sh` renders one window of the
  demo app to a PNG, `screenshots.sh` retakes the whole set), `DemoScreens/` (pictures of the
  Lakeside sample app, `Tools/LakesideDemo`, that the demo's devices show, and the accessibility
  elements on them), `Screenshots/` (demo-mode images, whose devices all show Lakeside, and
  `agent-sign-in.webp`, the recording `Tools/LakesideDemo/record.sh` makes of a simulator
  created for it; `README.md` shows them and the landing page shows crops of them).
- `Packages/`: Swift packages the app links, one per concern: `TetherCore` (device model, sessions,
  identity), `TetherSimulator`, `TetherAndroid`, `TetherPhysical` (real devices and the input
  driver), `TetherAgent` (the bridge to the Rust core), `TetherInspector` (the inspector column),
  `TetherWebInspector`, `TetherTheme`, `TetherRecording`, `TetherRemote`, `TetherDiagnostics`,
  `TetherPrompts`, `TetherLookin`, `TetherViewInspector` (the View Inspector window, over
  `TetherLookin`, `TetherViewProbe` or a device's accessibility elements), `TetherViewProbe` (the
  library inserted into a simulator app relaunched for inspection, built by
  `Scripts/build-view-probe.sh`, and its client).
- `Core/`: the Rust workspace. `tether-core` (tools, approvals, MCP logic), `tether-mcp`,
  `tether-cli` (the `tether` command and its agent skill), `tether-ffi` (UniFFI bindings for
  `TetherAgent`), `tether-remote` and `tether-remote-ffi` (the protocol shared with the iOS app),
  `tether-net` (the HTTP and HTTPS capture proxy), `tether-hub` (the self-hosted fleet hub, which
  builds for Linux too and must not depend on `tether-core`) and `tether-hub-link` (its protocol
  and the Mac's connector), `uniffi-bindgen-swift` (writes the bindings at build time).
  `Core/README.md` says how the pieces fit.
- `iOS/`: the iOS companion app (`TetherMobile`), with its own Tuist project and UI tests.
- `docs/`: the guides `README.md` links to, one per area (`cli.md`, `devices.md`,
  `inspecting.md`, `remote.md`, `standalone.md`), and `fleet.md` with its `fleet-*.md` pages for
  the fleet hub.
- `Tools/`: `make-icon.swift` draws the app icon (the iOS variant goes to `Design/AppIcon/`);
  `AutomationBench` checks and times the MCP server on many kinds of apps, against each app's own
  event log, and `TapTiming` does one confirmed tap;
  `objc-probe` dumps the private framework classes Tether drives, to check after an Xcode update;
  `tether-distribution` packages the standalone CLI and browser page for Homebrew and npm;
  `tether-middleware` mounts the browser page on a development server.
- `Project.swift`, `Tuist.swift`: the Tuist project. Generated `.xcodeproj`/`.xcworkspace` files are
  not committed.
- `Makefile`: the commands for building, running and checking (`make` lists them), over the
  scripts below.
- `Scripts/`: build, release and resource-limiting helpers (see below). `Scripts/lib/` holds what
  the build scripts share.

The landing page is not here: it has its own repository, `tether-site` (static HTML, CSS and
JavaScript with no build step and no third-party requests).

## Building and checking

Several agents and a person often share one Mac and one checkout, so heavy work is serialized. On
a Mac of your own the wrappers cost nothing.

- Wrap every build and test run in `Scripts/heavy.sh` (one at a time, low priority). Cap jobs at
  8 (`-j 8`, `-jobs 8`) and never use `swift test --parallel`. Do not wrap anything long-running
  (the app, a server, a log stream).
- Boot simulators only through `Scripts/with-simulator.sh <udid>[,<udid>...] <command>`. It accepts
  only devices named `TetherTest-...`; create your own and delete only the UDIDs you created. Take
  the simulator slot first, then `heavy.sh`. A session runs alone; with `--shared` first, two run
  side by side, each on its own device, which is right for checks and wrong for measuring time.
  `Scripts/with-emulator.sh` does the same for Android, always alone.

`make` lists the commands that string the scripts together, each already wrapped in `heavy.sh`
with 8 jobs: `make setup` for a clean checkout, `make build`, `make run`, `make check` for the full
set of checks, and `make test-packages PACKAGE=TetherCore` (with `FILTER=<test>`) for one package.

What `make check` runs, from the repository root:

```sh
Scripts/heavy.sh Scripts/build-core.sh          # make core: Rust core and its Swift bindings
Scripts/heavy.sh Scripts/build-remote-core.sh   # make remote-core: remote protocol and bindings
# make test-core, then make lint (Clippy and the formatting check):
(cd Core && ../Scripts/heavy.sh cargo test -j 8 --workspace)
(cd Core && ../Scripts/heavy.sh cargo clippy -j 8 --workspace --all-targets -- -D warnings)
(cd Core && cargo fmt --all --check)
# make test-packages, each package in Packages/:
(cd Packages/TetherCore && ../../Scripts/heavy.sh swift test -j 8 -Xswiftc -warnings-as-errors)
Scripts/heavy.sh tuist generate --no-open       # make generate
# make test-app:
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
- The project signs ad hoc, so macOS takes each rebuilt app for a new one and asks again for
  camera access (the live mirror of a device on USB). With `TETHER_DEVELOPMENT_TEAM` set, `make`
  signs the app with that team's Apple Development certificate and the permissions stay.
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
- Write comments, names and documents for an outside reader.
- Tether is licensed under GPL-3.0 (`LICENSE`). Code adapted from elsewhere, and every new
  dependency, must have a license that allows that (MIT, BSD, Apache-2.0 and MPL-2.0 do), and
  adapted code gets a `NOTICE` entry (see `Packages/TetherSimulator/NOTICE`).

## What must never be committed

Everything tracked is published, and so is its history.

- No secrets. The signing identity, the notary profile and the private half of the update key
  stay in the Keychain; teams and bundle prefixes come from the environment
  (`TETHER_SIGN_IDENTITY`, `TETHER_NOTARY_PROFILE`, `TETHER_DEVELOPMENT_TEAM`,
  `TETHER_IOS_BUNDLE_PREFIX`). The only key in the repository is the public half of the update
  key, `TETHER_UPDATE_PUBLIC_KEY` in `Project.swift`.
- No absolute paths, personal names, email addresses, team IDs, host names or device identifiers.
  Tests and fixtures use made-up ones: `00000000-0000-0000-0000-00000000A001`, "Test iPhone",
  `/Users/someone`, `example.com`, `192.0.2.4`. Sanitize `devicectl` output before it becomes a
  fixture.
- No screenshots of real devices or real traffic: published images come from demo mode, or from
  a simulator and a sample app made for the recording.
- No progress notes, checklists, handover notes, results of one machine's test runs or research
  on other products. They go in `.reference/`, which is ignored. A document in the repository
  says how the product works, for a reader who was not there.
- Do not name competing products in tracked files or commit messages, and do not copy their
  names, artwork or wording. Apple's tools (Xcode, Device Hub, `devicectl`) may be named.

## Documentation

- `README.md` is the public description, and it is kept short: a visitor should see what Tether
  is on the first screen and be able to try it within minutes. A feature gets a line in its
  feature list, or a few words in a line that is already there. How the feature works goes in the
  guide for its area under `docs/`, or in the README of the package or tool it belongs to, in the
  same commit.
- When a feature changes what a kind of device can do, update the full table in
  `docs/devices.md`, and the short "What works where" table in `README.md` when the short answer
  changes. Retake the screenshots the README shows when the window changes
  (`App/Scripts/screenshots.sh`).
- `README.zh-CN.md` and `README.ja.md` translate the README's introduction, Install and feature
  list. Change them with the English text.
- The landing page, in the `tether-site` repository, repeats the headline features. Keep its
  claims no wider than the README's, and update it when the README's feature list changes.
- `Core/crates/tether-cli/skill/tether/` is what agents read: `SKILL.md` and `reference.md` change
  with the tools.

## Commits

- Small commits straight to `main`. The subject is a prose sentence about what the product now
  does ("Show the inspector's filters as a pop-up button when segments don't fit"), with a body in
  the same style wrapped at 100 columns.
- Each commit must build and pass its checks on its own.
- Stage only the paths you changed: another session may have uncommitted work in the same checkout.
- `.reference/` holds local research material and notes. It is ignored and must never be committed.
