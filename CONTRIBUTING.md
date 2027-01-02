# Contributing to Tether

Tether is young and changes quickly. The most useful contributions right now are problems
reported with enough detail to reproduce, and small changes that do one thing.

## Reporting a problem

- Search the [issues](https://github.com/ldakhoa/tether/issues) first, and add to an existing one when it is the same problem.
- Say what kind of device it was (an iOS simulator, a real iPhone or iPad, an Android emulator),
  its OS version, your macOS and Xcode versions, and the steps that led to the problem.
- Attach a diagnostics export when you can: Help ▸ Export Diagnostics… in the app. It scrubs
  names, paths and device identifiers.
- Do not post screenshots, logs or network captures of a real device that show personal data.

Check [What works where](README.md#what-works-where) before reporting something missing: real
devices and Android emulators cover less than simulators, on purpose for now.

## Building

[Building from source](README.md#building-from-source) in the README has the commands. A Debug
build is named "Tether Debug" and keeps its own preferences, folders and socket, so it runs beside
a release build without touching it.

`make nightly` builds `Derived/Build/Products/Nightly/Tether Nightly.app`. It can run beside
Tether and Tether Debug. It has its own preferences, Keychain items, socket, caches and pairings.
The violet Dock icon, sidebar label and crescent in the menu bar identify Nightly.
Regenerate its macOS icon with `make icon ARGS=--nightly`. About shows the same build
number as `tether-nightly --version`. Settings → General → Updates identifies the channel.

The browser uses ports 48651 (local) and 48652 (HTTPS). Use port 48653 when entering the Mac's
address in the companion app. Settings → Agents installs `tether-nightly` and uses that name
for the MCP server and agent skill. The bundled command stores its remote connection under
`~/.config/tether-nightly`. Explicit socket, bundle, and remote URL overrides still apply.

For a signed image, run `make bindings generate RUST_FAST=` and `make release ARGS=--nightly`.
The packaging script writes to `build/nightly` and never publishes. The
[Nightly workflow](.github/workflows/nightly.yml) assigns the build number and publishes
the image. See [Nightly publishing](#nightly-publishing) for setup and retries.

`make check` and `make test` include the fleet flow suite. To run it separately on macOS,
use `make test-flow-fleet DEBUG=1`. It builds the
standalone CLI and daemon and starts a temporary loopback hub with demo devices. This checks
cold starts, service tier changes, worker timeouts, cancellation and competing jobs across the Rust and Swift boundary
without a real device or an existing fleet account.

For a live check, `make test-flow-services FLOW_IOS=26-3` creates a disposable iPhone simulator
on the named installed runtime (iOS 18.5 or later). It checks the active services across slim,
lean and stock boots, verifies that the previous settings are restored and deletes the simulator.

`make test-android-display FLOW_ANDROID_API=35` creates a disposable Android emulator. It checks
that frames resume after two gRPC stream resets, tests both gRPC and the H.264 agent, then removes
the emulator. It needs the Google APIs ARM64 image, Android SDK build tools and a JDK. The live
checks fail if the selected tests don't run. See [CLI flow checks](Core/README.md#checks) for
the corresponding iPhone and Android tests through MCP.

`make test-flow-keyboard FLOW_IOS=26-3` checks a UIKit field that refuses one code and accepts
another. It also checks direct Unicode input in a native field, secure field, text view and
SwiftUI binding, including controls that override Paste and a delegate that edits the field
itself. A local WKWebView fixture checks focus changes, cancellation, length limits, page
resets, multiline text and password entry. Both apps exercise direct replacement, including
edits the app refuses. A canceled web edit must preserve the selection as well as the text.
Another test verifies that resetting the last keyboard on the disposable iPhone simulator
leaves its language list intact. These tests use no pasteboard.

With Flutter on `PATH`, run `make test-flow-flutter FLOW_IOS=26-3`. The test
generates an unsigned app in a temporary folder, builds it with the Flutter
SDK and launches it on a disposable iPhone. It checks Unicode text, password
masking, rejected and filtered edits, and focus changes. The first run can
download Flutter artifacts and Dart packages. The fixture enables semantics
so the test can locate fields by identifier.

`make test-android-network DEBUG=1 FLOW_ANDROID_API=35` uses the same Android prerequisites
and requires that no other emulator is running. A paired WebSocket client takes the disposable
emulator offline through the daemon, ends the session, checks that validation leaves airplane
mode on, then confirms that replay restores it. It checks the emulator setting, not external
connectivity. No physical device, network filter or device account is needed.

To check live viewing through the hub, build with `make standalone-cli fleet-cli DEBUG=1`.
With Node 24 or later, run `bash Scripts/test-flow-live.sh ios-frame` or
`bash Scripts/test-flow-live.sh android-frame`. Each check creates a temporary virtual device,
starts a loopback hub, connects through Fleet MCP and waits up to 12 seconds for the first
PNG on an authenticated watch WebSocket. It then disconnects and checks that the hold clears.
This exercises the read-only watch feed. It doesn't measure interactive video latency.

Both Fleet workflows set `TETHER_TEST_FLEET_RACE=1` on frame checks. This
first races two device tokens for the same revision. The losing client must
time out while the winner holds the device, then acquire it after the test
kills the winning MCP process. A new viewer must see the old Watch link as
ended and receive a PNG from the new one. The subsequent timed claim uses
an already viewed device. Omit this flag for baseline performance runs.
For distinct Admin and QA accounts, combine it with the
[local Caddy check](Fleet/README.md#check-https-and-watch-with-two-accounts).

To exercise hub process loss instead, run the frame check with
`TETHER_TEST_HUB_RESTART=1` alone or with `TETHER_TEST_FLEET_HTTPS=1`.
This kills only the harness-owned hub after receiving a frame and starts
it again on the same port with its original state. The same device must
return with a new revision. A stale claim and the previous agent's read
must fail. The previous Watch URL must report ended while another client
holds the device. This case replaces the timed claims.

The **Fleet simulator frame** workflow runs on a GitHub-hosted Mac. To run the frame
checks on a pull request into `main`, add the `ios-simulator` label. Further pushes
run them again while the label is present. When starting the workflow manually, choose
`frame` for the same checks or `keyboard` to run `make test-flow-keyboard` on its own.
The workflow selects the newest installed iOS runtime (26 or later) that supports
iPhone 17 and fails if none match.

The frame suite imports three Swift methods from one file. It checks each proposed
flow against the test, runs the two supported methods on separate single-use
simulators and checks their verified copies. The third method has a negative
existence assertion that requires manual review. It must stay unverified.

On a hosted runner, the keyboard suite builds the accessibility reader before boot
and waits for the guest to answer preference queries. A new simulator can already
answer while first-boot tasks still occupy the Mac. Before starting the live tests,
the workflow waits up to 20 more minutes for one core's worth of idle time in each
of five consecutive five-second samples. It checks the device and its directory again.

The suite checks keyboard reset before opening either app. On a hosted Mac, one
extra test opens the first keyboard, checks focus and waits for the first WebKit
page without typing. It removes both apps. The editing tests use fresh installations
and keep their original time limits.

The **Fleet virtual devices** workflow runs the live checks on manual dispatch from the
default branch only. It is off unless the repository variable `TETHER_DEVICE_CI` is `1`. Use
only a dedicated, disposable Apple silicon Mac runner in the `tether-virtual-devices` group, with
the build prerequisites, a working virtualization environment and no personal devices, accounts
or signing keys. Restrict the runner group to this trusted workflow; don't expose it to pull
requests. Set `TETHER_TEST_IOS` and `TETHER_TEST_ANDROID_API` to select installed runtimes
(defaults `26-3` and `35`). Install Android Emulator with `-idle-grpc-timeout` support
(tested on 37.3.10). Run `bash Scripts/test-flow-live.sh android-idle` locally to verify
that a dedicated guest stays alive with worker heartbeats and exits when they stop.
Each check cleans up only the simulator or emulator it creates.

## Nightly publishing

At 18:47 UTC each day, Tether Nightly compares the head of `main` with the `nightly` tag.
The first run publishes the current head. Later runs start a Mac only when `main` is ahead.
Actions → Tether Nightly → Run workflow on `main` runs the same check. A stale run skips
publication if another commit landed during the build.

1. Use a dedicated Apple silicon runner with the `tether-nightly` label. Restrict its runner
   group to `ldakhoa/tether/.github/workflows/nightly.yml@refs/heads/main` and the
   `nightly` GitHub environment to `main`. Never expose the signing Mac to pull request
   jobs. A runner label alone does not restrict access.
2. Install the source build prerequisites, including the Android SDK and JDK. Follow the
   [release script](Scripts/release-mac.sh) to configure the runner account's Keychain with
   Developer ID Application, the notarization profile and the Sparkle key matching the app.
   Verify that a signed build can finish without prompts. Keep the keys on that Mac.
3. Allow the publish job to write release assets and advance the `nightly` tag. Keep this
   prerelease mutable. The Linux job uploads the image before switching `appcast.xml`,
   advances the tag last and keeps the preceding image for in-flight updates. Stable
   stays latest.

After a failed upload, start a fresh run on `main`. The workflow chooses a build number
above existing images, including partial publications. If history diverges or a tag exists
without a published prerelease, inspect the release and tag before retrying.

## Promoting Nightly to Stable

After testing the published Nightly, choose **Actions → Promote Nightly to Stable →
Run workflow** on `main`. Check the image name in the signing job. The run stops if the
`nightly` tag and `main` do not both point to the dispatch commit, the feed names a
different version, or the release tag already exists. If new code landed, wait for the
next Nightly and test it first.

[Versions.json](Versions.json) sets the Stable version and Sparkle build number and the
next Nightly version. Promotion takes the Nightly version as-is, increments the Stable
build and starts the next minor series. For example, 0.9.0 (19) becomes 0.10.0 (20)
and the next scheduled Nightly builds 0.11.0. Nightly has its own increasing build
counter. Installed apps stay on their respective channels.

To plan a different target such as 1.0.0, change `nightly` in that file **before**
building the candidate. Run `python3 Scripts/ci/versions.py sync` and commit the changed
files together. CI runs `python3 Scripts/ci/versions.py check` against the Mac and iOS
projects, Cargo workspace and lockfile, Fleet client and MCP manifest. Use
`python3 Scripts/ci/versions.py promote` in a disposable checkout to preview the
release diff locally. This only writes files.

### One-time setup

- Allow the Nightly signing runner group to also run
  `ldakhoa/tether/.github/workflows/promote.yml@refs/heads/main`. Install Node and npm
  for the standalone package. Restrict the `stable` signing environment and the separate
  `stable-publish` environment to `main`. Use a required reviewer on `stable` if desired.
- Give only `stable-publish` a `STABLE_RELEASE_TOKEN` for a release account scoped to this
  repository with Contents read/write. It must be allowed to push the version commit to
  `main`, create version tags and publish releases. The release event from this account
  triggers Linux packaging and npm staging. The signing Mac never receives this token.
- For automatic Homebrew updates, restrict the `homebrew` environment to `main`, set its
  `HOMEBREW_TAP_TOKEN` with Contents read/write on `ldakhoa/homebrew-tether` only, and set
  the repository variable `PUBLISH_HOMEBREW=true`. Otherwise follow the
  [manual tap instructions](Tools/tether-distribution/README.md).

The Mac rebuilds, signs and notarizes Stable and packages the standalone CLI. The
publisher checks the planned Git tree and signed feed metadata, pushes the version
commit and tag atomically, then publishes the disk image, appcast and npm archive as
the latest release. If the push succeeded but publication failed, keep the tag.
Check for a draft and finish that release with the same run's artifact (retained for
14 days). Verify all three assets and mark it latest. Never reuse a version for new code.

Approve the staged package on npm, then follow the [registry and plugin
steps](Tools/tether-distribution/README.md). The plugin stays pinned to an available
package until approval.

## Layout

- `App/`: the macOS app (SwiftUI, Swift 6 with complete strict concurrency, macOS 26). `Sources/`,
  `Tests/` (the app's unit and snapshot tests), `Scripts/` (`snapshot.sh` renders one window of the
  demo app to a PNG, `screenshots.sh` retakes the whole set), `DemoScreens/` (pictures of the
  Lakeside sample app, `Tools/LakesideDemo`, that the demo's devices show, and the accessibility
  elements on them), `Screenshots/` (demo-mode images, whose devices all show Lakeside,
  `browser-dark.webp`, which shows the browser page's own demo,
  `agent-sign-in.webp`, the recording `Tools/LakesideDemo/record.sh` makes of a simulator
  created for it, and `preview-hot-reload.webp`, a recording of Tether Preview's page while
  edits of Lakeside are saved; `README.md` shows them and the landing page shows crops of them).
- `Packages/`: Swift packages the app and standalone daemon link, one per concern: `TetherCore`
  (device model, sessions, identity, and how a live mirror's frames are shown), `TetherSimulator`,
  `TetherAndroid`, `TetherPhysical` (real devices and the input driver), `TetherAgent` (the bridge
  to the Rust core), `TetherHost` (services shared by the app and daemon, browser tools and Fleet
  sessions), `TetherDaemon` (the standalone `tether-daemon` host), `TetherInspector` (the inspector
  column), `TetherWebInspector`, `TetherTheme`, `TetherRecording`, `TetherRemote` (remote host,
  client and browser SPA), `TetherWebShared` (build review controls, flow checks and live store
  shared by Web Remote and the Fleet dashboard), `TetherNetworkFilter` (optional signed macOS
  Network Extension for offline simulator tests, and the `SimulatorOwner` library that finds a
  connection's simulator), `TetherNetworkMetrics` (opt-in URLSession summaries),
  `TetherDiagnostics`, `TetherPrompts`, `TetherLookin`, `TetherViewInspector` (the View Inspector
  window, over `TetherLookin`, `TetherViewProbe` or a device's accessibility elements),
  `TetherViewProbe` (the library inserted into a simulator app relaunched for inspection, built by
  `Scripts/build-view-probe.sh`, and its client).
- `Core/`: the Rust workspace (24 crates). `tether-core` (tools, approvals, flows, MCP logic),
  `tether-mcp`, `tether-cli` (the `tether` command, `tether hub`, and its agent skill),
  `tether-ffi` (UniFFI bindings for `TetherAgent`), `tether-android-host` (Android emulators on a
  Linux or macOS machine without the app), `tether-device-agent` (what a hub may do with a device
  it holds, shared by the Mac and a Linux machine), `tether-fleet` (standalone remote Fleet CLI),
  `tether-fleet-client` (HTTP client, Fleet API, Fleet MCP and flow runner shared by `tether` and
  `tether-fleet`), `tether-gateway` (lets a device tool with its own remote protocol use a fleet),
  `tether-service` (runs the hub, a Mac and its workers as services of the logged-in user),
  `tether-update` (updates Tether and restarts those services),
  `tether-linux-host` (what `tether serve` runs on Linux), `tether-x86sim` (iOS simulators on Linux
  through a separately installed launcher),
  `tether-components` (installs iOS runtimes and Android images), `tether-remote`,
  `tether-remote-ffi` (for the iOS app), `tether-remote-wasm` (for the browser client),
  `tether-h264-wasm` (on-demand software H.264 decoder for the browser),
  `tether-net` (the HTTP and HTTPS capture proxy), `tether-reach` (shared touch-inspection records),
  `tether-hub` (the self-hosted fleet hub, which builds for Linux too and must not depend on
  `tether-core`), `tether-hub-link` (its protocol and the Mac's connector), `tether-scratch`
  (temporary folders for tests), and `uniffi-bindgen-swift` (writes the bindings at build time).
  `Core/README.md` says how the pieces fit.
- `Fleet/`: the Fleet hub's React dashboard (`Fleet/Web`) and browser ownership tests. See
  [Fleet/README.md](Fleet/README.md).
- `iOS/`: the iOS companion app (`TetherMobile`), with its own Tuist project and UI tests.
- `docs/`: the guides, one file each, indexed in [docs/README.md](docs/README.md). Guides for Tether
  Fleet are `team-simulators.md`, `fleet.md` and `fleet-*.md`. A new guide needs a line in the
  index, which `Scripts/check-doc-links.mjs` checks. To show it on the Fleet website too, add it to
  [Tools/fleet-docs](Tools/fleet-docs/README.md). Keep a guide's file name and headings when you
  can: the apps, the command-line tools and the website link to them.
- `Tools/`: `make-icon.swift` draws the app icon (the iOS variant goes to `Design/AppIcon/`);
  `LakesideDemo` is the sample app used in screenshots and the tour;
  `AgentEval` replays mistakes that coding agents make in this repository and scores a change to
  `CLAUDE.md`, a skill or a setting by how many still happen;
  `AutomationBench` checks and times the MCP server on many kinds of apps, against each app's own
  event log, and `TapTiming` does one confirmed tap;
  `MirrorBench` measures how evenly and how soon a mirror's frames reach the display;
  `SimulatorCapacity` counts how many simulators fit in this Mac's memory, full or slim;
  `SimulatorSandbox` shows what an app in a simulator reaches on the Mac, with and without a sandbox;
  `BaselineTiming` compares how fast a lease gets a device from a recipe and from a saved device;
  `fleet-docs` builds the VitePress documentation site for Tether Fleet;
  `tether-preview` opens a SwiftUI app in Tether without a Mac, and holds its compiler and the
  Claude Code and Codex plugins;
  `panel-preview` builds the optional helper that starts and stops CoreDevice display streams
  (whole screens and Duo panels);
  `objc-probe` dumps the private framework classes Tether drives, to check after an Xcode update;
  `tether-distribution` packages the standalone CLI and browser page for Homebrew and npm;
  `tether-middleware` mounts the browser page on a development server;
  `tether-preview` runs a SwiftUI app built for the web inside Tether's device frame, with no Mac;
  `OfflineProbe` is a small app that logs what it can reach, for the offline simulator tests.
- `Project.swift`, `Tuist.swift`: the Tuist project. Generated `.xcodeproj`/`.xcworkspace` files are
  not committed.
- `Makefile`: the commands for building, running and checking (`make` lists them), over the
  scripts below.
- `Scripts/`: build, release and resource-limiting helpers (how they are used is in
  [CLAUDE.md](CLAUDE.md#building-and-checking)), and `check.sh`, the checks that run without Xcode.
  `Scripts/lib/` holds what the build scripts share.
- `.claude/`: Claude Code's settings for this repository (what it refuses, and its hooks) and the
  `verify` skill, which runs a change the way someone would use it. `REVIEW.md` tells a reviewer,
  human or Claude, what matters most here.

The landing page is not here: it has its own repository, `tether-site` (static HTML, CSS and
JavaScript with no build step and no third-party requests).

## Sending a change

On a pull request the Core workflow runs `Scripts/check.sh` on Linux. It compiles every Rust test and
runs the ones the change can reach (`Scripts/ci/affected_tests.py`). The Swift
workflow runs the portable Fleet fixtures there too and requests at most two Macs, so that the
result is there within half an hour of getting them:

- `macOS app` tests the app and the packages in `BESIDE_APP` (`Scripts/ci/swift_checks.py`).
- `Swift packages` tests every other package.

An app-only change needs just the first, and a change to package tests runs those packages on one
Mac. A change to Swift sources also tests dependent packages and the app. A change to a Rust crate
tests the Swift packages that link it, and the app when it bundles the crate's command. A change
that no Swift test reaches needs only Linux: the hub, the fleet client, the Fleet tests, the
fixtures and most workflows. Such a change to Rust code is first built on a Mac after the merge.
Shared build inputs and unknown files select the full Swift suite. When only package tests need the Mac, SwiftPM checks their manifests and
dependencies, and the job skips the Rust bindings if no package links them.

The Rules workflow runs [`Scripts/check-rules.mjs`](Scripts/check-rules.mjs), which you can run
yourself with `node Scripts/check-rules.mjs --base origin/main`:

- Home folders, email addresses, hardware identifiers of devices, team IDs and tailnet names in
  tracked files have to be made-up ones. Names of people and identifiers written as UUIDs are not
  checked: look for those yourself.
- Commit messages do not credit AI tools (no `Co-Authored-By` line for one, no "Generated with").
- A new line of a test that waits for real time gets a warning, which does not fail the check. Wait
  for the event or use a test clock. When the wait is meant, say why in a comment on that line or
  the one above: `real-time: <reason>`.

Three checks run after the merge, on `main`, and not on the pull request: the standalone Release
build with its first start, the Fleet host's demo integration tests, and the Rust workspace on a
Mac. When a change touches those parts, run the Swift workflow by hand on its branch
(**Actions ▸ Swift ▸ Run workflow**), which checks everything.

The Swift jobs build the Rust libraries optimized but without link-time optimization, and save
them before the tests start, so that a retry or a push that leaves the Rust code alone does not
build them again. Only the standalone check uses the profile people install.

If GitHub assigned a job no Mac and nothing else failed, a workflow on the default branch runs
the missing jobs again, up to four times. It skips closed or superseded pull requests, commits
that are no longer the head of `main`, manual cancellations and build or test failures.

When a workflow fails on `main`, **Alert about main** sends the commit, its pull request and the
failed jobs to the Claude threads listed in the repository secret `MAIN_CI_ALERT_HOOKS`. Each line
holds the address of a scheduled task's API trigger, a space and its token. Jobs that a newer merge
replaced or that got no Mac are not reported. Without the secret nobody is told.

Fleet builds its Debug host in a separate checkout. It checks locks, process reports and XML
reports, and runs the demo integration tests. Fleet host and standalone also support manual runs
of their own. The optional `ios-simulator` label requests a separate Mac for simulator tests.

The iOS Simulator workflow runs live backend and session tests nightly and on manual dispatch
using a disposable iPhone simulator.

The Dependencies workflow looks for known flaws in what Tether is built from, when a lockfile
changes and every Monday: the crates in `Core/Cargo.lock` with `cargo audit`, and the packages the
two browser pages ship with `pnpm audit --prod`. [`Core/.cargo/audit.toml`](Core/.cargo/audit.toml)
lists the advisories it leaves out, each with the reason. Run `cargo audit` in `Core/` yourself
after `cargo install cargo-audit --locked`. The same workflow fails when a workflow names an
action by a tag: write the full commit and put the version in a comment
(`uses: actions/checkout@<commit> # v7`), because a tag can be moved to other code and a commit
cannot.

Open a pull request against `main`. Before you do:

- Run the checks in [CLAUDE.md](CLAUDE.md#building-and-checking) for the parts you touched: the
  Rust workspace's tests, clippy and formatting, the Swift packages' tests, and the app's tests.
  Warnings are errors.
- Follow [Writing code](CLAUDE.md#writing-code): the Mac and iOS apps use system controls,
  materials, text styles and SF Symbols, and comments and names are written for a reader from
  outside the project.
- When a change adds a feature, give it a line in the README's feature list and describe how it
  works in the guide for its area under [`docs/`](docs). When it changes what a kind of device can
  do, update the table in [docs/devices.md](docs/devices.md), and the README's shorter "What works
  where" table if the short answer changes. Update
  [the agent skill](Core/crates/tether-cli/skill/tether) when a tool changes.
- Write the commit subject as a sentence about what the product now does, such as "Show the
  inspector's filters as a pop-up button when segments don't fit", with a body in the same style.
- Keep personal data out: no real names, email addresses, team identifiers, host names, device
  identifiers or absolute paths. Tests and fixtures use made-up ones (`Test iPhone`,
  `/Users/someone`, `example.com`, `192.0.2.4`), and published pictures come from the app's demo
  mode.
- Code adapted from another project needs a license that allows its use under the GNU General
  Public License, version 3, and an entry in a `NOTICE` file beside it (see
  [Packages/TetherSimulator/NOTICE](Packages/TetherSimulator/NOTICE)).

## License

Tether is licensed under the [GNU General Public License, version 3](LICENSE). By sending a change
you agree that it is released under that license. You also agree that the maintainer may
distribute builds containing it through Apple's App Store and TestFlight, whose terms add
conditions the license does not have; the companion app in `iOS/` is distributed that way.
