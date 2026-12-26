# Automation benchmark

This suite measures how fast, and how correctly, an MCP server drives mobile apps. It uses many
kinds of apps on purpose, so that an optimisation tuned to one of them shows up as a regression
on the others. Every sample is checked against an event log the app writes itself, so a fast
answer that is wrong counts as a failure and is never dropped.

It needs Python 3.9 or newer and nothing from PyPI. `Tools/TapTiming` is the older single-fixture
timer and still works.

## What it runs

- **Fixture apps**, small and original, with the same screens in each: a button that changes a
  status label at once, one that changes it after 450 ms, navigation push and back, a sheet with a
  text field, a switch, a 200-row list with a far target, duplicate labels, a control that moves
  after a tap, and a list that reorders. The iOS fixtures are SwiftUI, UIKit (a table view, stack
  views and a child view controller), UIKit with a web view beside native controls and a web page
  that covers them, React Native and Flutter. The Android fixtures are classic views, views with a
  web view, and Jetpack Compose.
  The SwiftUI fixture also has two screens outside the timed set, a list under a tab bar and one
  under a bottom toolbar, for checking what a read finds in a bar drawn over scrolled content.
- **System apps**, read-mostly: iOS Settings, Safari on a page the runner serves, Android
  Settings, and the Lakeside sample (`Tools/LakesideDemo`), native and web.
- **Workloads**, listed in `workloads.json`: a tool call or a few, the target (by ref, identifier
  or label), the postcondition, and how to check it in the event log or in the response. Run
  `bench.py list` for the whole set.

Apps marked `held_out` in `apps.json` are skipped unless you pass `--held-out`. Tune against the
others, and run the held-out ones once to validate.

## The event log

Each fixture appends JSON lines to `Documents/bench.events` (iOS) or `files/bench.events` (Android)
in its container: `launch`, `tap` (control, running count), `state` (control and the new status,
text, value or order), and `screen`. The runner reads it through `simctl` or `adb run-as`. React
Native has no file writer, so it posts each event to a log server the runner starts on
`127.0.0.1:47615` (`--log-port` changes it); its app entry says `"log": "http"`. Flutter writes
the file like the native apps and logs `launch` after its first frame. Android view fixtures
report resource ids as `package:id/name`, so their app entries carry `identifier_prefix`. Only
events after the newest `launch` count, and the runner waits for a new `launch` after every
relaunch. A sample passes only if:

- every expected control was hit exactly once, in order, and no other control was hit;
- the expected state was reached (a state that appears late is waited for, briefly);
- the response holds no stale value where a postcondition was requested, no missing and no
  duplicate element, no ref that is absent or shared, and no native control behind a web overlay.

The failure kinds are `error`, `wrong_hit`, `state`, `stale`, `missing`, `duplicate`, `exposed`,
`order` and `refs`. They are counted per workload in the table and the JSON, with the raw response
of the first failures as evidence.

## Build the fixtures

From the checkout root, with Xcode and an iOS simulator runtime installed:

```sh
Scripts/heavy.sh python3 Tools/AutomationBench/build_fixtures.py ios
```

This compiles the sources under `fixtures/ios` into bare `.app` bundles in
`Tools/AutomationBench/build/ios` (ignored by git) and signs them ad hoc. Use `--only
swiftui,uikit,web` for a subset. To install into a booted simulator, add `--install UDID`.
`ios --only rn` and `ios --only flutter` generate a React Native or Flutter project in the build
folder with the official tool (React Native by Swift Package Manager, so CocoaPods is not needed;
it wants Node 22.11 or newer, found on the PATH or in Homebrew; Flutter is a shallow clone of the
stable SDK in `build/flutter-sdk`) and build it from our `App.tsx` or `main.dart`. Nothing is
installed system-wide. Flutter has no release mode for simulators, so that fixture is a debug
(JIT) build and its timings say so.

Android:

```sh
Scripts/heavy.sh python3 Tools/AutomationBench/build_fixtures.py android   # views, webview, compose
```

The Views fixtures use the SDK's own tools (aapt2, javac, d8); `compose` runs Gradle (a Gradle 9
launcher from `$GRADLE`, the PATH or `~/.gradle/wrapper/dists`) with its caches in `build/gradle-home`.
`--install SERIAL` installs with `adb`.

Lakeside has its own script: `Tools/LakesideDemo/build-ios.sh`.

## Build a server

```sh
Scripts/heavy.sh python3 Tools/AutomationBench/build_fixtures.py server after
```

This builds the checkout's standalone server and copies its whole `bin` folder to
`Tools/AutomationBench/build/servers/after`, then prints the `--mcp` and `--daemon` arguments for
it. Keep the folder whole: the host finds its helpers beside its executable, and without
`TetherAndroidAgent.dex` it reads Android screens with `uiautomator dump`, about two seconds a read
against tens of milliseconds. For Android, `bench.py run` names the reader each server will use and
refuses a host that lacks the file, unless `--allow-slow-android-reader` is given; then the rows
of that server are marked `!` in the table and carry `android_reader` in the JSON.

## Run A/B

Use a dedicated simulator named `TetherTest-...` (the runner refuses any other), booted through
the repository's slot script so that nobody else uses the Mac's simulators at the same time:

```sh
Scripts/with-simulator.sh "$UDID" sh -c '
  python3 Tools/AutomationBench/build_fixtures.py ios --install "$TETHER_SIM_UDIDS" &&
  python3 Tools/AutomationBench/bench.py run --platform ios --device "$TETHER_SIM_UDIDS" \
    --mcp before=/path/a/tether-mcp --daemon before=/path/a/tether-daemon \
    --mcp after=/path/b/tether-mcp  --daemon after=/path/b/tether-daemon \
    --samples 20 --blocks 2 --out Tools/AutomationBench/results/ab.json'
```

- `--mcp NAME=PATH` is the stdio helper of one server. Give it as many times as you have servers.
  `--env NAME:KEY=VALUE` sets a variable for one of them.
- `--daemon NAME=PATH` makes the runner start that server's standalone host (`tether-daemon`) on a
  private socket for the run and stop it after. Without it the helper connects to whichever host
  is already running, or to the socket in `--env NAME:TETHER_MCP_SOCKET=...`.
- Each workload runs in `--blocks` blocks (default 2). Servers alternate A then B, then B then A,
  on the same booted device, and the samples of all blocks are pooled. One warm-up call per turn is
  excluded. `--samples` (default 20) is per server and workload.
- `--apps swiftui,uikit`, `--workloads tap_ref_fullui,describe_ui_only`, `--group micro` and
  `--held-out` choose what runs. Keep one slot to about ten minutes: split by app or group.

For Android, boot the emulator through `Scripts/with-emulator.sh AVD_NAME ...` instead; it gives
the serial in `$TETHER_EMULATOR_SERIAL`, and `--platform android --device "$TETHER_EMULATOR_SERIAL"`
runs the same workloads. `bench.py report results/*.json` merges result files from several short
slots into one table.

The table has, per app, workload and server: samples, p50, p95 (nearest rank) and mean in
milliseconds, calls per sample, the share of passing samples, how many samples were stale,
missing an element, duplicated an element, hit the wrong control or errored, and the CPU seconds
and peak memory of the host (helper and daemon) and of the app under test.

## Stage profiling

If a host writes a JSON-lines trace to the file named by `TETHER_TRACE_FILE`, give the runner
`--trace-dir DIR`: it sets the variable for each server (`DIR/NAME.trace`) and adds a stage table.
A line is:

```json
{"stage": "accessibility_traversal", "start_ns": 123, "end_ns": 456, "detail": {"tool": "tap"}}
```

on a monotonic clock. The known stages are `mcp_transport`, `target_resolution`,
`accessibility_traversal`, `hit_testing`, `input_dispatch`, `waiting`, `ui_discovery` and
`serialization`; others are listed after them. `bench.py trace-summary FILE` summarises a file
without running anything. A half-written last line is left for the next read, and lines that do not
parse are counted and reported.

## A WebDriver session as the other side

`--driver SESSION_URL` adds a WebDriver server (WebDriverAgent, or Appium with its XCUITest or
UiAutomator2 driver) beside the MCP servers. The URL is a loopback session URL ending in
`/session/<id>`; the runner uses the session and leaves it open. Each workload has a `driver`
entry. Where it is marked equivalent, the same operations run and the same checks apply, except
the check for refs: a WebDriver server holds element handles instead. Where it is not (a web view
reachable only through a context switch, say), the table marks the row `*` and `driver.note` says
why. The workloads name an element's text `label`, as Tether does; on Android the runner asks
UiAutomator2 for `text`.

## Tests

```sh
cd Tools/AutomationBench && python3 -m unittest discover -s tests -t .
```

The tests cover the statistics, the trace reader and the log and response checks, which must report
duplicate elements, shared refs, taps on the wrong control and native controls that show through an
overlay. They also run the whole runner against a fake MCP server that returns stale, missing or
unreferenced elements, taps twice, or claims a tap that never arrived. Each of those faults must be
reported.

## What it does not cover

- The Flutter fixture and the Android sheet workload (`sheet_type_text`) are experimental: the
  runner cannot rely on them yet. Read their failures as questions about the fixture first.
- On Android, UiAutomator2 gives a switch's state as `checked` (`true` or `false`) and has no
  `value`, so the WebDriver side of the switch workloads fails there.
- Real devices, other iOS versions and screen sizes, and landscape.
- Gestures other than tap, long press, scroll and typing: pinch, rotate, drag and drop.
- Anything that needs a network, an account or a system permission dialog.
- Memory of the host is the resident size of its processes, and the app's CPU time is read from
  the simulator or emulator; neither is a profile.
- CPU time of the WebDriver server itself.
