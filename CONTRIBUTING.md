# Contributing to Tether

Tether is young and changes quickly. The most useful contributions right now are problems
reported with enough detail to reproduce, and small changes that do one thing.

## Reporting a problem

- Search the [issues](../../issues) first, and add to an existing one when it is the same problem.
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
SwiftUI binding, including controls that override Paste and a delegate that edits the field itself. A local WKWebView
fixture checks focus changes, cancellation, length limits, page resets, multiline
text and password entry. The test
then verifies that resetting the last keyboard on the disposable iPhone simulator leaves its
language list intact. These tests use no pasteboard.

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
[local Caddy check](Fleet/WATCH-MEASUREMENTS.md#optional-local-reverse-proxy-check).

To exercise hub process loss instead, run the frame check with
`TETHER_TEST_HUB_RESTART=1` alone or with `TETHER_TEST_FLEET_HTTPS=1`.
This kills only the harness-owned hub after receiving a frame and starts
it again on the same port with its original state. The same device must
return with a new revision. A stale claim and the previous agent's read
must fail. The previous Watch URL must report ended while another client
holds the device. This case replaces the timed claims.

The **Fleet simulator frame** workflow runs the iPhone frame check on GitHub-hosted
macOS runners for pull requests into `main` that change Core, Packages, Scripts,
the Makefile or the workflow. It selects the newest installed iOS runtime (26 or
later) that supports iPhone 17 and fails if none match. You can also run it manually.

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

## Sending a change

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
