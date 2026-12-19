# Timing a confirmed tap

This fixture measures the time from a client sending a tap until it receives the new accessibility
label. The app also records the dispatched button and the resulting state. Both events must match
the expected step exactly once. The runner stops at the first mismatch. The black and white tiles
at the bottom encode the step number for independent checks against display frames.

## Run on an iPhone simulator

Use Apple silicon, Xcode with an iOS 26 or later runtime, and Python 3.9 or newer. Use a dedicated
iPhone simulator whose name starts with `TetherTest-`. With that simulator booted, set `UDID` to
its identifier. From the checkout root, build and launch the sample.

```sh
Scripts/heavy.sh python3 Tools/TapTiming/timing.py "$UDID" --install
```

Start a local Tether host with MCP enabled and access to the simulator. Pass the executable path
of its matching stdio helper. If the host uses a separate socket, set `TETHER_MCP_SOCKET` as well.

```sh
Scripts/heavy.sh python3 Tools/TapTiming/timing.py "$UDID" --mcp Core/build/tether-mcp
```

For a local WebDriver session attached to the same simulator and foreground app, set
`SESSION_URL` to the loopback session URL ending in `/session/<id>`. The runner uses the existing
session and leaves it open.

```sh
Scripts/heavy.sh python3 Tools/TapTiming/timing.py "$UDID" --driver "$SESSION_URL"
```

Run each client once with no extra flags to measure **ID + new label**, then again with
`--by-ref --full-ui` to measure **ref + updated screen**. Use `--coordinates --full-ui` to
measure **coordinate tap + updated screen**. The driver uses `/wda/tap` for coordinates.
Add `--mobile-tap` if the server provides the `mobile: tap` extension instead.

The runner prints individual timings, median and nearest-rank p95 in milliseconds.
Each run warms up once. For two blocks, use
`--count 10` for each client, then reverse client order with `--count 10 --second-block`.
Pool both sets of samples before computing the median and p95. Avoid other input during a run.

The chart in the repository's README is drawn from the medians listed at the top of `chart.py`.
Each test has its own group of bars, holding the clients measured in it, so a client that has no
such action leaves no gap. After changing the numbers, draw both appearances again and copy the
printed line into the image's `alt` text:

```sh
python3 Tools/TapTiming/chart.py
```

## Six actions with one final screen

Run the same fixture with six taps per sample. Each tap targets an identifier and
must produce its own new counter label. The sixth also returns the screen.
One untimed sequence warms each client. The runner checks all six tap and state
events in order in the fixture log.

```sh
Scripts/heavy.sh python3 Tools/TapTiming/timing.py "$UDID" --sequence --count 3 --mcp Core/build/tether-mcp
Scripts/heavy.sh python3 Tools/TapTiming/timing.py "$UDID" --sequence --count 3 --mcp Core/build/tether-mcp --stream-cli Core/build/tether
Scripts/heavy.sh python3 Tools/TapTiming/timing.py "$UDID" --sequence --count 3 --driver "$SESSION_URL"
```

The first command submits one batch with per-step conditions and final `return_ui`.
The second opens a CLI stream, sends one complete call at a time and reads each
answer before writing the next call. Both clients must use the same Tether host.
The third performs six WebDriver lookups and clicks, reading a status attribute
after each of the first five and the page source after the last. Include
`--second-block` on the reverse pass. The client timer excludes setup, model
inference and reading the fixture log.

## What the clock includes

- The buttons have identifiers `c0` to `c5`. The app sets `status` to `Step N cI` on touch-up.
  The default timed call resolves a button by identifier. Session creation, installation, a first
  screen read and checking the event log are outside the interval.
- Tether uses `tap` with a nested `wait_for` on the status identifier and new label. The driver
  finds the button by accessibility ID, clicks it, and reads the label of a previously located
  status element. Set both `waitForIdleTimeout` and `animationCoolOffTimeout` to zero in the driver
  session for the low-wait configuration.
- With `--by-ref` the timer starts with a known handle. Tether refreshes references before each
  tap and reports a second series including the read. The driver reuses the element IDs from
  preparation. Each tap changes the counter so previous UI data cannot confirm the next step.
- With `--full-ui`, Tether returns the matching accessibility snapshot in the same call and
  the driver reads page source. Neither path includes model inference. Pixel changes can occur
  before or after the accessibility update. A workflow that requires a finished animation needs
  a separate visual check.

To compare a different MCP client, use the same buttons and starting step. For block one,
cycle through button indices `2, 1, 0, 5, 4, 3`. For block two, use `5, 4, 3, 2, 1, 0`.
Warm up with one tap on `3` and `0` respectively. For an ID check, include the lookup in
the timed interval. For a known ref, acquire its handle outside that interval. Include any
follow-up requests needed to obtain the updated label or screen. For screen comparisons,
verify the new step and the presence of all six named controls. Record failures separately
and report how many actions succeeded. Compare medians only for the same task.

## Check the first UIKit response

On the installed RouteStudy fixture, check six taps without an explicit wait and one tap
on Cancel with a postcondition. Cancel defers the update by 450 ms. Each response must
contain all ten buttons, distinct refs and the exact next counter value. A final tap
with an obsolete ref must fail without sending another input.

```sh
Scripts/heavy.sh python3 Tools/TapTiming/timing.py "$UDID" --mcp Core/build/tether-mcp --check-freshness
```

## Check a WebView over native buttons

Install RouteStudy from this checkout. This check relaunches it with a local export page.
After a native tap it covers all ten UIKit buttons with a new WKWebView. The check rejects
missing or duplicate lines, stale button states and native buttons exposed through the page.
It checks the first inline response and an immediate separate read without a page retry.

```sh
Scripts/heavy.sh python3 Tools/TapTiming/timing.py "$UDID" --mcp Core/build/tether-mcp --check-web-overlay
```

## Check the first WebView response

With the same host and dedicated simulator, install the [Lakeside sample](../LakesideDemo).
This check launches the sample in English and opens the bundled house rules. It checks the
eight lines of rules, the status message and the button state on the first response, then
presses the button and checks that both old labels disappear. It runs once with an inline
snapshot and once with an immediate separate read. The web actions use no wait condition.

```sh
Scripts/heavy.sh Tools/LakesideDemo/build-ios.sh
xcrun simctl install "$UDID" Tools/LakesideDemo/build/ios/LakesideDemo.app
Scripts/heavy.sh python3 Tools/TapTiming/timing.py "$UDID" --mcp Core/build/tether-mcp --check-webview
```

This tests one local page. For network responses or later updates, use a postcondition
on the new value or element before continuing.

## Recorded baseline (revision 49ed3e1a)

On a flat UIKit screen, a tap with a known ref and the updated accessibility tree took
**264.2 ms** in Tether MCP at revision `49ed3e1a`. Fetching a fresh ref first brought the median
to **402.5 ms**. The ID test checks just the new label. The other tests request the whole screen.

That revision lifted the finger at once, which a button notices but a switch does not. A tap now
holds it for 60 ms. It also asks the device what lies under the point before it touches an
element, so expect a tap to take longer than in the table. The current version has not been timed
against the other clients.

| Client | ID + new label | Ref + updated screen | Coordinates + updated screen |
| --- | ---: | ---: | ---: |
| Tether MCP (49ed3e1a) | **109.1** | **264.2** | **174.3** |
| Tether MCP (dfe8d93d) | — | 533.3 (2.02×) | — |
| WebDriverAgent 17.3.2 | 359.9 (3.30×) | 402.2 (1.52×) | 417.8 (2.40×) |
| Appium 4.1.0 | 366.5 (3.36×) | 405.8 (1.54×) | 425.3 (2.44×) |
| Tether MCP 0.6.1 † | 1,151.6 (10.55×) | 876.0 (3.32×) | 827.3 (4.75×) |
| Appium MCP 1.99.5 † | 372.4 (3.41×) | — | — |
| Mobile MCP 1.0.22 † | — | 777.9 (2.94×) | 782.1 (4.49×) |
| XcodeBuildMCP 2.7.0 † | — | 2,418.1 (9.15×) | — |
| iOS Simulator MCP 2.2.1 † | — | — | 342.4 (1.96×) |

Each cell shows the **median in ms** of 20 warm actions on an iPhone 17 Simulator,
iOS 27.0, M5 Pro. Ratios divide each median by that of `49ed3e1a` in the same column.
A dash means untested. † marks earlier runs on the same fixture. Both drivers used zero
idle and animation waits. Screen formats vary. XcodeBuildMCP used `touch` with a 40 ms
hold. iOS Simulator MCP used idb 1.8.0. Timings exclude session setup and model inference.

A six-tap sequence checking each new label and reading the whole screen at the end took
**1.11 s** in a batch of the same Tether revision, **1.27 s** with streaming CLI replay, **2.20 s** in
WebDriverAgent and **2.24 s** in Appium (six runs each). Nested views and WebKit can
require more work. See [p95 and Android results](https://github.com/ldakhoa/tether/pull/5).

On an Android 15 emulator, a ref tap with the updated UI took **63.8 ms** in Tether MCP,
down from 3,918.8 ms in 0.6.1. Appium with default waits took 47.9 ms. These are medians of
20 warm actions with a check for the new label and all ten controls, taken before taps on Android
asked what lies under the point.
