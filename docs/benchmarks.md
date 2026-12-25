# Benchmarks

Three kinds of timing: [one confirmed tap](#one-confirmed-tap), with no model, against other ways
of driving an iPhone simulator and an Android emulator, [whole tasks done by an
agent](#agent-task-timings) on an iPhone simulator, with the model's thinking included, and [the
live mirror](#the-live-mirror): how evenly and how soon the app and the browser page show a
device's pictures. And one count: [how many simulators fit](#slim-simulators) on a Mac when they
start full and when they start slim.

## One confirmed tap

How long one tap takes, from the moment a client sends it until the client has the answer. A tap
counts only once the fixture app, RouteStudy, has recorded the tap and its new state in its own
event log, and the answer shows the new status label. In the screen tests the answer must also
show all six named controls. [`Tools/TapTiming`](../Tools/TapTiming/README.md) describes the
method and repeats the test, and the [README](../README.md#built-for-coding-agents)'s chart is
drawn from the medians below.

- Tether MCP at revision `3018d1d3`.
- WebDriverAgent 17.3.2, and Appium 4.1.0 with XCUITest driver 13.11.1 attached to the same
  WebDriverAgent. Each appears twice: with zero idle and animation waits (`waitForIdleTimeout` 0,
  `animationCoolOffTimeout` 0), as the README's chart shows them, and with the driver's defaults
  (10 s and 2 s). Each session reported its settings back.
- XcodeBuildMCP 2.7.0, through its `snapshot_ui`, `tap` and `touch` tools.
- An iPhone 17 Simulator with iOS 27.0, on an Apple M5 Pro with macOS 27.2.1 and Xcode 27.2, in
  December 2026.

Every client tapped 20 times in each test, in two blocks of ten, with the clients in the opposite
order and the other buttons in the second block. The tables give the median and the nearest-rank
p95 of those 20 in milliseconds, and how many taps were confirmed. A run stops at the first tap
that is not confirmed.

### ID + new label

Tap a button by its accessibility identifier, then confirm the new label.

| Client | Median | p95 | Confirmed |
| --- | ---: | ---: | ---: |
| Tether MCP | 162.5 | 172.1 | 20 of 20 |
| WebDriverAgent, zero waits | 366.4 | 375.2 | 20 of 20 |
| Appium, zero waits | 375.4 | 378.1 | 20 of 20 |
| WebDriverAgent, default waits | 648.6 | 651.3 | 20 of 20 |
| Appium, default waits | 648.8 | 655.1 | 20 of 20 |
| XcodeBuildMCP, `snapshot_ui` then `tap` | 1,758.3 | 1,819.1 | 20 of 20 |

XcodeBuildMCP cannot select an element by identifier, so each of its taps starts with a read of
the screen that finds the element's ref.

### Ref + updated screen

Tap an element through a handle taken before the tap, and get the whole updated screen. Tether
uses a ref from `describe_ui`, WebDriverAgent and Appium an element found before the first tap,
and XcodeBuildMCP a ref from `snapshot_ui`.

| Client | Median | p95 | Confirmed |
| --- | ---: | ---: | ---: |
| Tether MCP | 227.9 | 243.1 | 20 of 20 |
| Tether MCP, reading the screen for a fresh ref first | 305.8 | 336.4 | 20 of 20 |
| WebDriverAgent, zero waits | 417.8 | 434.1 | 20 of 20 |
| Appium, zero waits | 418.8 | 443.2 | 20 of 20 |
| WebDriverAgent, default waits | 685.8 | 698.2 | 20 of 20 |
| Appium, default waits | 696.0 | 723.4 | 20 of 20 |
| XcodeBuildMCP, `touch` with a 40 ms hold | 1,427.5 | 1,468.9 | 20 of 20 |
| XcodeBuildMCP, `tap` | 1,449.3 | 1,531.3 | 10 of 20 |

In the second block of XcodeBuildMCP's `tap`, the warm-up tap was acknowledged but never reached
the app, so that block stopped there and the figures are those of the first. The README's chart
shows `touch`.

### Coordinates + updated screen

Tap a point on the screen, and get the whole updated screen.

| Client | Median | p95 | Confirmed |
| --- | ---: | ---: | ---: |
| Tether MCP | 215.9 | 282.6 | 20 of 20 |
| WebDriverAgent, zero waits | 427.6 | 435.5 | 20 of 20 |
| Appium, zero waits | 439.3 | 455.3 | 20 of 20 |
| WebDriverAgent, default waits | 701.0 | 715.1 | 20 of 20 |
| Appium, default waits | 716.4 | 738.7 | 20 of 20 |

WebDriverAgent tapped with `/wda/tap` and Appium with `mobile: tap`. XcodeBuildMCP has no tap at a
point (`touch` also takes a ref), so it is not in this test.

### Six taps in a row

Six taps, each one confirmed in the app's log, and the whole screen read after the last. Six runs
per client, in two blocks of three; the figures are of whole runs, in milliseconds. XcodeBuildMCP
tapped refs from the screen its previous `tap` returned, the others tapped identifiers.

| Client | Median | p95 | Confirmed |
| --- | ---: | ---: | ---: |
| Tether CLI, streaming replay | 1,233.3 | 1,299.1 | 6 of 6 |
| Tether MCP, one `batch` call | 1,237.6 | 1,330.0 | 6 of 6 |
| WebDriverAgent, zero waits, six calls | 2,260.4 | 2,264.2 | 6 of 6 |
| Appium, zero waits, six calls | 2,303.2 | 2,318.0 | 6 of 6 |
| WebDriverAgent, default waits, six calls | 3,937.7 | 3,953.9 | 6 of 6 |
| Appium, default waits, six calls | 3,957.9 | 3,965.5 | 6 of 6 |
| XcodeBuildMCP, six `tap` calls | 8,537.4 | 8,545.0 | 6 of 6 |

### Android 15 emulator

Tether MCP at revision `d833feda` against Appium 4.1.0 with UiAutomator2 driver 10.8.8, on an
Android 15 (API 35) emulator with the Pixel 5 profile, timed with
[`Tools/AutomationBench`](../Tools/AutomationBench/README.md). Appium ran with zero waits
(`waitForIdleTimeout` 0, `actionAcknowledgmentTimeout` 0) and with its defaults (10 s and 3 s), and
each session reported its settings back. Tether and Appium cannot both hold Android's UiAutomation,
so each ran alone, in two blocks of ten with the clients in opposite orders. Every answer was
checked against the fixture's own event log or the controls the screen must show.

A ref tap with the updated screen, in the instrument's fixture app with classic views. Appium
clicked an element it had found before the timing started, waited until the status label showed
the new text, and read the page source. Tether made one `tap` call with `return_ui`, on a ref
from a `describe_ui` read before the timing started:

| Client | Median | p95 | Confirmed |
| --- | ---: | ---: | ---: |
| Appium, zero waits | 57.5 | 115.9 | 20 of 20 |
| Tether MCP | 402.4 | 414.3 | 20 of 20 |
| Appium, default waits | 546.8 | 629.6 | 20 of 20 |

In a separate run with Tether's trace turned on, about 150 ms of the median tap came before the
touch: Tether read the screen, looked up which element Android's accessibility service had under
the point, waited 80 ms, read the whole screen again and looked once more, to make sure the element
had not moved. About 250 ms came after the touch, reading the screen until it settled.

Reading the whole screen of the Settings app, 20 reads each:

| Client | Median | p95 |
| --- | ---: | ---: |
| Appium, zero waits | 19.5 | 176.5 |
| Appium, default waits | 19.8 | 65.7 |
| Tether MCP | 22.9 | 24.7 |

### Limits

- One iOS run and one Android run, on one Mac. Other work on the Mac kept running; the one-minute
  load before each client's run was at most 5.5 for iOS and 7.5 for Android.
- Medians changed little between runs, p95 more: in three earlier Android runs on the same
  emulator, every median was within 21 ms of the ones above, while a few slow samples moved some
  p95 values by up to 220 ms, for Tether and for Appium.
- XcodeBuildMCP's times changed a lot from one run to the next: in trial runs on the same
  simulator, one of its taps took between 1.5 and 3.9 s.
- Tether at `3018d1d3` keeps the simulator's input connection open from its first command until
  its host exits. While it did, XcodeBuildMCP's `tap` calls were acknowledged but did not
  reach the app, so each Tether run had a host of its own, stopped before another client ran.
- The clients describe the screen in different formats.

## Agent task timings

This part times whole tasks: from the moment an agent gets its prompt until it gives its final
answer, with the model's thinking included. It answers three questions:

1. [Does an agent finish sooner than before?](#before-and-after)
2. [Is `run_steps` faster than one tool call per action?](#one-tool-call-per-action-against-run_steps)
3. [How much faster is running saved steps again than asking a model?](#a-goal-handed-to-a-model-against-its-saved-steps)

The short answers: usually, but not for every agent and task; for one agent of the three; and
about twice as fast. Every bar below is the median of five runs, and the thin line over its end
runs from the fastest of the five to the slowest. Where two lines overlap, the difference
between the bars may be chance.

### What was timed

Three tasks on one iPhone simulator. The prompt is all the agent gets; it has Tether's MCP server
and no other tools.

- **Settings.** "Open the Settings app. Using its screens, turn on Reduce Motion and turn on Show
  Borders. Both are under Accessibility. Tell me when both are on."
- **Lakeside.** "Open the app Lakeside. Sign in with the test account sam@example.com, password
  lakeside42. Save the cabin to favorites, reserve it, and open the trip. Tell me the confirmation
  number and stay on the trip screen." Lakeside is the [sample app](../Tools/LakesideDemo) of this
  repository.
- **Long.** Both of the above in one prompt, with four Accessibility switches instead of two, and
  then: read the iOS version in General, About, and report it with the confirmation number.

A run passes only if the device ends in the state the prompt asks for (the switches as the
simulator reports them, and the sign-in, the save and the reservation in the sample app's own
log) and the answer holds the value asked for. A run that fails is kept and counted. In the
measurements on this page every run passed.

The agents, with the model each one ran:

- Claude Code 2.1.351 with Haiku 5.5, and with Fable 5.2, both at the effort Claude Code chooses.
- Gemini in Antigravity with Gemini 4 Hydrogen at low effort.

Everything ran on an Apple M5 Pro with macOS 27.2.1 and Xcode 27.2, on an iPhone 17
simulator with iOS 27.0, in December 2026. Each way of working got a newly started Tether, which
read the screen once before the first run. The ways, the tasks and the agents took turns in a
rotating order, so that none of them always ran first.

### Before and after

- **Before** is revision `cbb592e6`.
- **After** is revision `d57f8e89`. Actions that went wrong are done or refused before anything is
  sent, a call with a misspelled argument is refused with the right name, the instructions ask
  for fewer calls, and `run_steps` takes several actions on one screen.
- **After, with `run_goal`** is the same revision with
  [`run_goal`](cli.md#handing-a-goal-to-a-model) turned on, and a prompt that asks the agent to
  use it. The agent hands the goal to a small model of its own vendor, which Tether drives. It is
  off unless the person turns it on.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="benchmarks/ways-light.svg">
    <img src="benchmarks/ways-dark.svg" width="900" alt="Median time of each task for three agents, before, after, and after with run_goal. The table below has every number.">
  </picture>
</p>

Median seconds of five runs, with the fastest and the slowest run in brackets:

| Task | Agent | Before | After | After, with `run_goal` |
| --- | --- | ---: | ---: | ---: |
| Settings | Claude Code (Haiku 5.5) | 31.0 (26.0–37.9) | 22.3 (21.2–25.8) | 26.1 (24.4–46.6) |
| Settings | Claude Code (Fable 5.2) | 39.5 (36.8–43.6) | 31.0 (30.5–34.2) | 34.0 (31.5–40.0) |
| Settings | Gemini in Antigravity (Gemini 4 Hydrogen, low) | 40.0 (37.2–44.7) | 37.6 (32.3–48.2) | 35.5 (32.3–44.3) |
| Lakeside | Claude Code (Haiku 5.5) | 23.6 (22.2–27.6) | 25.5 (21.0–26.6) | 21.4 (20.4–26.1) |
| Lakeside | Claude Code (Fable 5.2) | 32.4 (31.4–33.3) | 27.1 (25.5–29.0) | 26.2 (25.6–34.8) |
| Lakeside | Gemini in Antigravity (Gemini 4 Hydrogen, low) | 45.7 (33.7–61.7) | 45.5 (32.6–52.2) | 27.5 (26.3–29.6) |
| Long | Claude Code (Haiku 5.5) | 59.7 (51.7–68.3) | 60.4 (53.1–65.1) | 71.5 (49.2–80.4) |
| Long | Claude Code (Fable 5.2) | 77.4 (73.4–84.5) | 65.6 (63.9–77.2) | 75.8 (72.8–91.0) |
| Long | Gemini in Antigravity (Gemini 4 Hydrogen, low) | 100.7 (84.5–121.2) | 84.6 (83.0–124.7) | 63.4 (58.3–90.6) |

All 135 runs passed. What the numbers show:

- Fable is faster after in all three tasks. Haiku is faster in Settings and no faster in Lakeside
  and Long. Gemini is a little faster in Settings and Long and the same in Lakeside.
- `run_goal` helps Gemini most: Lakeside takes 27.5 s instead of 45.5 s, and Long 63.4 s instead
  of 84.6 s. For the two Claude Code agents it is no faster than driving the tools themselves, and
  in Long it is slower.
- Fewer calls fail after. A failed call is one Tether refuses, for example for an argument it does
  not have; nothing is sent to the device.

| Agent | Way | Tool calls per run: Settings, Lakeside, Long | Refused calls in 15 runs |
| --- | --- | --- | ---: |
| Claude Code (Haiku 5.5) | Before | 10, 11, 24 | 14 |
| Claude Code (Haiku 5.5) | After | 7, 10, 18 | 3 |
| Claude Code (Haiku 5.5) | After, with `run_goal` | 1, 2, 3 | 1 |
| Claude Code (Fable 5.2) | Before | 7, 8, 13 | 15 |
| Claude Code (Fable 5.2) | After | 5, 6, 11 | 5 |
| Claude Code (Fable 5.2) | After, with `run_goal` | 2, 2, 5 | 2 |
| Gemini in Antigravity (Gemini 4 Hydrogen, low) | Before | 7, 10, 35 | 31 |
| Gemini in Antigravity (Gemini 4 Hydrogen, low) | After | 7, 14, 32 | 35 |
| Gemini in Antigravity (Gemini 4 Hydrogen, low) | After, with `run_goal` | 1, 1, 2 | 1 |

Codex with GPT 6.1 Terra at medium effort was timed between an earlier pair of revisions
(`7f19e425` and `c5ccbe50`, ten runs each). Settings went from 44.4 s to 37.3 s. In Lakeside it
passed none of ten runs before, because it asked a person to sign in and stopped, and all ten
after, in 37.1 s.

#### A recording

One run of each way, side by side at real speed: Claude Code (Haiku 5.5) on the Settings task.
The clip shows one run of each, where the charts show medians of five.

<p align="center">
  <a href="benchmarks/settings-haiku.mp4">
    <img src="benchmarks/settings-haiku.webp" width="900" alt="Three iPhone simulators side by side, labelled Before, After, and After, with run_goal, each showing the Display &amp; Text Size screen of Settings with Show Borders on. Under them the time each run took: 29.4 s, 23.8 s and 25.8 s. Opens the recording.">
  </a>
</p>

### One tool call per action against `run_steps`

[`run_steps`](cli.md#gestures-keyboard-layouts-and-replay) takes several actions on the screen the
agent has just read, as one command per line, and stops where the screen becomes another page. It
is always available and starts no model. Here the same three agents did the same three tasks at
revision `223590f0`, once with `run_steps` withheld, so that every action was a tool call of its
own, and once with it.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="benchmarks/steps-light.svg">
    <img src="benchmarks/steps-dark.svg" width="900" alt="Median time of each task for three agents, with one tool call per action and with run_steps. The table below has every number.">
  </picture>
</p>

| Agent | Way | Settings | Lakeside | Long |
| --- | --- | ---: | ---: | ---: |
| Claude Code (Haiku 5.5) | One tool call per action | 24.1 (21.5–29.1) | 24.8 (22.7–33.7) | 70.3 (58.2–73.8) |
| Claude Code (Haiku 5.5) | `run_steps` | 35.5 (23.3–45.2) | 24.1 (18.8–36.5) | 74.7 (67.8–88.4) |
| Claude Code (Fable 5.2) | One tool call per action | 26.2 (24.2–31.8) | 23.1 (21.8–30.4) | 62.8 (57.9–65.7) |
| Claude Code (Fable 5.2) | `run_steps` | 26.2 (23.6–34.2) | 21.0 (20.1–27.3) | 58.0 (57.4–82.3) |
| Gemini in Antigravity (Gemini 4 Hydrogen, low) | One tool call per action | 41.0 (37.7–48.2) | 41.9 (35.4–52.4) | 91.9 (83.7–121.0) |
| Gemini in Antigravity (Gemini 4 Hydrogen, low) | `run_steps` | 34.5 (32.5–35.6) | 29.1 (26.9–32.9) | 79.5 (70.2–96.7) |

All 90 runs passed. `run_steps` is not faster for every agent:

- Gemini is faster with it in all three tasks, and none of its calls was refused, against 27
  without it.
- Fable takes about as long either way.
- Haiku is slower with it in Settings. It wrote waits for pages it had not seen yet, each of which
  ran out after five seconds, and more of its commands were refused (23 against 5).

### A goal handed to a model against its saved steps

A goal that ends well also returns the commands that reached it, and `tether goal --save <file>`
writes them to a file. `tether steps <file>` runs them again without a model. At revision
`4cd62a4d` each task ran five times as a goal and five times from the file that the first goal
saved.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="benchmarks/replay-light.svg">
    <img src="benchmarks/replay-dark.svg" width="900" alt="Median time of each task as a goal handed to a model with tether goal and as its saved steps run again with tether steps. The table below has every number.">
  </picture>
</p>

| Task | Agent whose model took the goal | Saved commands | `tether goal` | `tether steps` | Times faster |
| --- | --- | ---: | ---: | ---: | ---: |
| Settings | Claude Code (Haiku 5.5) | 11 | 25.8 (18.2–29.6) | 12.2 (11.6–15.3) | 2.1 |
| Settings | Gemini in Antigravity (Gemini 4 Hydrogen, low) | 12 | 26.6 (24.6–28.7) | 12.3 (11.2–13.2) | 2.2 |
| Lakeside | Claude Code (Haiku 5.5) | 10 | 15.2 (14.5–19.3) | 9.4 (9.2–11.5) | 1.6 |
| Lakeside | Gemini in Antigravity (Gemini 4 Hydrogen, low) | 10 | 22.5 (21.0–23.1) | 9.6 (9.2–10.9) | 2.3 |
| Long | Claude Code (Haiku 5.5) | 31 | 48.4 (44.2–51.6) | 27.9 (27.5–29.2) | 1.7 |
| Long | Gemini in Antigravity (Gemini 4 Hydrogen, low) | 31 | 51.7 (49.2–60.9) | 26.7 (26.1–29.0) | 1.9 |

All 60 runs passed, and every saved file ran as written. The Claude Code rows were timed with two
simulators working side by side, the Gemini rows with one.

Saved steps only repeat what happened once. They stop, without an error, where a screen is not the
one the file expects, and from there the task goes back to a model.

### What these numbers do not say

- Five runs make a small sample, and most of a run is the model thinking, which changes with the
  vendor's load from one hour to the next. The three sections were measured at different
  revisions and on different days: compare bars within a chart, not across charts.
- One Mac, one simulator and three tasks. Another app, a real device or a longer conversation
  before the task can change the order.
- The time of one action without a model is [above](#one-confirmed-tap).

The charts are drawn by [`benchmarks/chart.py`](benchmarks/chart.py) from the numbers at its top.

## The live mirror

How evenly, how soon and at what cost the pictures of a mirrored device reach the display.

**No device took part**, except in [one section](#a-real-iphone-on-a-cable).
[`Tools/MirrorBench`](../Tools/MirrorBench/README.md) plays numbered pictures with made-up arrival
times, the same ones through every way of showing them. The numbers say what Tether does with the
frames it gets. How long a device takes to draw, encode and send a frame is not in them, and no
number outside that section is a measurement of a phone.

- *Before* is how Tether showed frames up to version 0.7.0: Core Animation gets each one from the
  main thread as soon as it arrives. *Now* is the app's present way: a thread of its own hands
  each frame over when it is due by the device's rhythm, clear of the window server's deadline
  ([how it works](architecture.md#4-local-mirroring-input-and-3d-rendering)).
- Sixty pictures a second, each arriving 10 ms after it was drawn, give or take 0.59 ms (one
  standard deviation). That spread was chosen, not measured: with it, about 24 of 1,200 frames
  shown on arrival share a refresh of a 60 Hz display with the next one.
- Ten runs of 20 seconds each way, after 4 seconds to settle, at ten places of the display's
  refresh. The ways took turns, each time in another order.
- An external 60 Hz display and the built-in 120 Hz display of a MacBook Pro with an Apple M5 Pro
  and macOS 27.2.1, in December 2026.
- A run during which other programs kept the Mac's GPU more than 30% busy was set aside and
  repeated. The tables say how many there were, and what the result is with them.

The tables give the median of the runs, with the lowest and the highest in brackets. For lost
frames they give the mean and the worst run, because a median hides the runs that went wrong.

To repeat the first table on the main display, from the repository's root:

```sh
cd Tools/MirrorBench
../../Scripts/heavy.sh swift build -c release -j 8
../../Scripts/heavy.sh .build/release/MirrorBench --paths main,feed --display \
    --rounds 10 --seconds 20 --warmup 4 --out steady.json
.build/release/MirrorBench summarize steady.json
```

`--built-in` takes the built-in display, `--profile`, `--unstamped`, `--touched`, `--mirrors 4` and
`--main-load` the cases further down. The file keeps every frame's times.

### Steady motion

|  | Before, 60 Hz | Now, 60 Hz | Before, 120 Hz | Now, 120 Hz |
| --- | ---: | ---: | ---: | ---: |
| Lost frames of 1,200, mean (worst run) | 20.9 (143) | 0.2 (1) | 0.2 (1) | 0.0 (0) |
| The same with the runs set aside | 31.7 (144) | 0.3 (1) | 0.2 (1) | 0.1 (2) |
| Runs counted + set aside | 10 + 8 | 10 + 8 | 10 + 9 | 10 + 9 |
| The same while the Mac builds software | 44.9 (174) | 4.8 (31) | 3.0 (9) | 1.7 (5) |
| Frames shown for a refresh too long, with the runs set aside | 31.6 (143) | 0.0 (0) | 60.2 (257) | 15.3 (86) |
| Step jitter, median (ms) | 0.55 (0.53–0.58) | 0.01 (0.01–0.01) | 0.55 (0.52–0.58) | 0.01 (0.00–0.01) |
| Step jitter, 95th percentile (ms) | 1.65 (1.55–1.75) | 0.04 (0.03–0.12) | 1.64 (1.54–1.73) | 0.03 (0.02–0.04) |
| Step jitter, 99th percentile (ms) | 2.18 (2.11–2.37) | 0.31 (0.19–0.78) | 2.17 (2.11–2.41) | 0.34 (0.03–0.44) |
| Arrival to the display, mean (ms) | 24.4 (18.0–30.7) | 26.8 (21.0–32.7) | 13.6 (9.9–15.4) | 15.0 (11.3–17.9) |

- A frame is lost when no refresh of the display showed it.
- Step jitter is how much the time between two hand-overs differs from the time between drawing the
  two frames.
- What frames shown on arrival lose depends on where in the refresh they come: nothing in most
  runs, more than a hundred in some. A device and a display drift past each other, so a mirror gets
  to every place in time. The schedule adds about 2 ms to a frame's way for that.

### Frames that arrive less evenly

On the 60 Hz display, ten runs for the first row and five for each of the others, none set aside.

|  | Lost of 1,200 before, mean (worst) | Now | Arrival to the display before (ms) | Now |
| --- | ---: | ---: | ---: | ---: |
| Frames that don't say when they were drawn | 30.9 (201) | 0.2 (1) | 24.5 | 26.5 |
| One in 25 up to 2.8 ms late | 29.3 (142) | 0.4 (2) | 24.5 | 27.0 |
| 1.6 ms late on average, some more than 5 | 57.2 (188) | 0.0 (0) | 24.4 | 28.6 |
| Late in bunches, 4 ms on average, and one in 100 up to 20 more | 53.2 (179) | 4.8 (14) | 24.5 | 29.5 |

The last row stands for a busy Wi-Fi network. A frame that comes a whole refresh late is lost
whatever is done with it. To wait for the ones just below that would hold back all the others.

### While a finger is down

Then the answer matters more than the rhythm, and a frame may wait 1.6 ms at most. Both ways hand
frames over from a thread of their own here; *at once* is without any wait.

|  | At once, 60 Hz | Now, 60 Hz | At once, 120 Hz | Now, 120 Hz |
| --- | ---: | ---: | ---: | ---: |
| Lost frames of 1,200 while dragging, mean (worst run) | 24.4 (29) | 0.0 (0) | 3.8 (5) | 0.0 (0) |
| Arrival to the display while dragging, mean (ms) | 24.4 | 25.9 | 12.8 | 13.4 |
| First answer to a tap on the display, mean (ms) | 24.4 | 24.7 | 13.6 | 13.5 |
| First answer to a tap, 95th percentile (ms) | 26.6 | 27.9 | 15.0 | 15.7 |
| First answer to a tap, worst (ms) | 27.0 | 28.4 | 16.3 | 15.9 |

The drags are four runs of 40 seconds each way that pass every place of the refresh, the taps ten
runs at ten fixed places. At ten fixed places a drag lost 21.2 (146) of 1,200 frames at once and
0.1 (1) now on the 60 Hz display, and its frames came 1.7 ms later.

### Several devices, and a busy app

Four mirrors in one window, a main thread that changes a list of 400 rows sixty times a second, and
one that is stuck for 30 ms five times a second. On the 60 Hz display, five runs each, none set
aside.

|  | Lost of 1,200 before, mean (worst) | Now | Arrival to the display before (ms) | Now |
| --- | ---: | ---: | ---: | ---: |
| Four mirrors | 29.7 (155) | 0.8 (4) | 24.3 | 26.8 |
| A list that changes all the time | 52.6 (256) | 1.2 (4) | 28.4 | 26.8 |
| A main thread that gets stuck | 178.8 (291) | 0.0 (0) | 23.5 | 26.8 |

### Other ways to show a frame

Metal here is a `CAMetalLayer` that draws each frame's surface as a texture, without a copy, as soon
as the frame arrives.

|  | Lost, 60 Hz | To the display, 60 Hz (ms) | Lost, 120 Hz | A refresh too long, 120 Hz | To the display, 120 Hz (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Core Animation, on arrival | 29.3 (184) | 24.7 | 0.6 (2) | 60 (258) | 12.6 |
| Core Animation, now | 1.5 (4) | 26.8 | 0.1 (1) | 9 (33) | 14.9 |
| Metal | 0.6 (2) | 47.5 | 0.0 (0) | 92 (253) | 23.4 |

- On the 120 Hz display the system names a time for Metal's frames that is one refresh after they
  can be seen. Without that refresh it is 15.1 ms.
- Without display sync, Metal lost 0.8 (6) at 43.4 ms on the 60 Hz display; driven by a
  `CAMetalDisplayLink`, 25.7 (140) at 60.9 ms. The system says nothing about when
  `AVSampleBufferDisplayLayer` shows a frame.
- While other programs kept the GPU busy, the window server left out refreshes of the 120 Hz
  display. Core Animation then lost frames both ways, 5.5 (31) on arrival and 6.5 (44) now, and
  Metal none.

Metal lost about as few frames, but showed none of them sooner, and on the 120 Hz display it kept
more of them for a refresh too long. So the app shows frames through Core Animation. What the same
schedule would do for Metal was not measured.

### The video stream of a device, sent by the Mac

A sender on the Mac encodes 1320 × 2868 pixels at 60 pictures a second in the two formats that
Tether asks a device for, and Tether receives and decodes them as it would a device's. Ten streams
of each were written down and played on the 60 Hz display, a run each way.

|  | 4:4:4 color, before | Now | 4:2:0 color, before | Now |
| --- | ---: | ---: | ---: | ---: |
| Lost frames of 1,200, mean (worst run) | 68.4 (238) | 5.6 (23) | 44.9 (160) | 7.8 (44) |
| The same with the runs set aside (none and 7) | 68.4 (238) | 5.6 (23) | 31.2 (160) | 8.7 (58) |
| The five streams whose sender kept up | 93.9 (238) | 0.5 (2) | 57.6 (160) | 1.4 (5) |
| Arrival to the display, mean (ms) | 23.9 | 28.6 | 23.9 | 27.3 |

This Mac's encoder is the sender's limit: in half of the streams it fell more than a refresh behind,
and a frame that comes that late has missed its place whatever is done with it. A device encodes for
itself. Decoding took 6.6 ms (4:4:4) and 3.1 ms (4:2:0) a picture, 9.7 and 4.9 ms at the 99th
percentile.

### In the app

The Debug app with its demo iPhone as the source, sixty pictures a second, ten runs of 20 seconds
each way; for the canvas four demo devices at once and five runs. The app's window was covered on
the 60 Hz display, so these are the times of its hand-overs and not what the display showed.

|  | One mirror, before | Now | Four on the canvas, before | Now |
| --- | ---: | ---: | ---: | ---: |
| Frames a second | 60.0 | 60.0 | 60.0 | 60.0 |
| Modelled misses of 1,200 | 27.4 (20.4–28.7) | 1.3 (0.6–2.6) | 28.1 (25.3–28.5) | 1.4 (1.0–2.1) |
| Step jitter, median (ms) | 0.62 (0.48–0.70) | 0.02 (0.02–0.03) | 0.68 (0.63–0.70) | 0.02 (0.02–0.03) |
| Step jitter, 99th percentile (ms) | 2.44 (1.99–2.91) | 0.25 (0.19–0.32) | 2.39 (2.25–2.46) | 0.29 (0.24–0.37) |
| Step jitter, worst (ms) | 6.7 (2.9–33.7) | 0.8 (0.3–2.8) | 7.1 (3.6–15.2) | 1.4 (0.5–3.4) |
| Arrival to hand-over, median (ms) | 0.16 (0.16–0.20) | 1.48 (1.33–1.66) | 0.15 (0.15–0.20) | 1.43 (1.37–1.68) |
| Processor, % of one core | 4.6 (4.3–5.8) | 5.3 (4.9–6.0) | 14.6 (13.7–24.4) | 15.7 (15.5–26.2) |
| Energy (mW) | 47 (24–75) | 36 (29–70) | 196 (77–200) | 216 (85–223) |
| Memory (MB) | 159 (159–160) | 160 (159–160) | 369 (369–369) | 368 (367–369) |

- A modelled miss is a hand-over that shares a refresh of an ideal 60 Hz display with the next one,
  as the mean over 64 places of the refresh.

On the built-in 120 Hz display the window was in view, so the system says what the display showed.
Ten runs each way on a quiet Mac, none set aside, and ten earlier ones while it built software:

|  | Before, quiet | Now, quiet | Before, building | Now, building |
| --- | ---: | ---: | ---: | ---: |
| Lost frames of 1,200, mean (worst run) | 1.3 (5) | 0.2 (1) | 3.4 (8) | 4.4 (18) |
| Frames shown for a refresh too long, mean (worst run) | 87 (231) | 39 (186) | 36 (73) | 60 (217) |
| Step jitter, 99th percentile (ms) | 2.6 (2.3–2.7) | 0.3 (0.1–0.5) | 2.6 (2.3–2.7) | 0.3 (0.1–2.6) |
| Processor, % of one core | 6.1 (5.5–6.8) | 6.3 (5.3–7.3) | 7.5 (6.2–10.3) | 8.9 (7.5–10.6) |

While software was being built the schedule did not help on this display. What is left on a quiet
Mac comes in stretches of seconds, before and now: the window server then shows each frame one
refresh later than it could, however early it gets it.

### The browser page

`make bench-web` ([method](../Packages/TetherRemote/Web/README.md#measuring-the-stream)) with the
demo iPhone at 60 pictures a second, in headless Chrome 159 on the same Mac. *Before* is the page
and host as they were a few days after version 0.7.0. Ten runs of 20 seconds each, by turns. For
repeated pictures the table gives the mean and the worst run, for the rest the median and the
highest run.

|  | Before | Now |
| --- | ---: | ---: |
| Repeated pictures of 1,200, nothing else happening | 0.0 (0) | 0.0 (0) |
| … while dragging | 0.1 (1) | 2.5 (24) |
| … while the page's own panels move | 5.2 (14) | 0.1 (1) |
| … device delivering up to 8 ms late | 0.5 (5) | 0.2 (1) |
| Capture to ready in the page, nothing else happening (ms) | 11.9 (12.3) | 9.5 (9.7) |
| … while dragging (ms) | 10.9 (12.2) | 8.3 (9.6) |
| … while the page's own panels move (ms) | 10.7 (12.0) | 8.2 (9.4) |
| … device delivering up to 8 ms late (ms) | 11.8 (12.0) | 9.5 (10.1) |
| Capture to the page's refresh, nothing else happening (ms) | 23.9 (27.0) | 17.6 (26.4) |
| … while dragging (ms) | 23.5 (26.6) | 16.9 (23.8) |
| … while the page's own panels move (ms) | 39.2 (41.3) | 33.1 (41.3) |
| … device delivering up to 8 ms late (ms) | 28.3 (31.5) | 25.8 (31.0) |
| Host, % of one core, nothing else happening | 22.2 (22.7) | 21.4 (21.7) |
| … while dragging | 20.9 (22.6) | 19.6 (22.3) |
| Chrome, % of one core, nothing else happening | 26.8 (29.3) | 27.0 (28.7) |
| … while dragging | 39.4 (41.6) | 38.3 (42.9) |
| Color chart in sRGB, worst patch (levels of 255) | 12 | 1 |
| Color chart in Display P3, worst patch (levels of 255) | 106 | 1 |

While someone drags, the page would rather repeat up to five pictures a second than show all of
them a refresh later. One of the ten runs fell where that happens, with 24 repeats. The others had
at most one.

A run falls at one place of the browser's refresh and stays there, so a picture that is ready sooner
may still wait longer for its refresh. The rows on *ready* leave that wait out; averaged over every
place it is half a refresh, 8.3 ms, before and now.

A headless browser's refreshes are not those of a display, and Safari and Firefox were not tried.

A simulator (iPhone 17 Pro, iOS 27.0) dragged and tapped from the page, eight runs each way, by
turns. Drags give the mean of the runs; taps, 30 in a run, and the long list give the median:

|  | Before | Now |
| --- | ---: | ---: |
| Drag on a screen that moves: a new position in the simulator to the page's refresh, mean (ms) | 28.4 | 20.1 |
| … 95th percentile (ms) | 36.5 | 22.7 |
| … positions that the page showed | 99.1% | 99.0% |
| Drag from a still screen: the same, mean (ms) | 18.8 | 17.4 |
| … 95th percentile (ms) | 28.8 | 27.8 |
| … positions that the page showed | 97.8% | 97.5% |
| Tap on a screen that moves to its answer on the page, median (ms) | 40.5 | 33.8 |
| … 95th percentile (ms) | 56.8 | 44.1 |
| … slowest of a run (ms) | 64.6 | 51.0 |
| Tap on a still screen to its answer on the page, median (ms) | 43.5 | 28.1 |
| … 95th percentile (ms) | 54.3 | 39.2 |
| … slowest of a run (ms) | 57.6 | 44.0 |
| A long list dragged without a pause: capture to the page's refresh, median (ms) | 27.3 | 17.6 |
| … 95th percentile (ms) | 30.5 | 22.0 |
| … repeated pictures of 1,200, mean (worst run) | 25 (31) | 27 (48) |
| An animation that nobody touches: capture to ready in the page, mean (ms) | 10.7 | 8.9 |
| … capture to the page's refresh, mean (ms) | 19.4 | 24.1 |

The rows on drags compare the page with a record of every picture the simulator published in the
meantime, which the benchmark script does not keep. While someone touches the device the page shows
a picture as soon as it can. In eight earlier runs a drag that started from a still screen passed
over two more positions in a hundred than before; in these there was no clear difference. The long
list leaves out some of its own refreshes; those count as repeated pictures too.

The pictures of an animation were ready sooner and still reached their refresh later. That depends
on the place in the refresh again, and on how long the page holds a picture for an even rhythm: in
the eight earlier runs the two means were 24.5 and 25.4 ms.

### A real iPhone on a cable

An iPhone 18 Pro Max and an iPhone Duo, both with iOS 27.2.1, showed a web page that moves without a
pause, at 60 pictures a second. `tether-physical mirror-stats`, and `tether-physical stream` for the
iPhone Duo, wrote down when each picture arrived, for 20 seconds a run, ten runs of each source by
turns. `MirrorBench --recording` then played those times back to the app's presenter on the same
Mac. The misses are modelled for a 60 Hz display, [as for the app](#in-the-app), and are not a film
of the two screens. The numbers are medians of the runs; a range is the lowest and the highest run.

The iPhone Duo, folded, so that its cover display is mirrored:

|  | Display stream, 4:4:4, ten runs | Display stream, 4:2:0, ten runs |
| --- | ---: | ---: |
| Pictures a second | 60.00 (59.77–60.00) | 60.00 (59.99–60.00) |
| Pictures that never came, all runs | 5 | 0 |
| Spread of the arrival, one standard deviation (ms) | 1.1 (0.9–2.0) | 0.7 (0.6–0.9) |
| Missed of 1,200, shown on arrival | 24.7 (23.1–34.0) | 19.9 (19.0–30.4) |
| Missed of 1,200, Tether's schedule | 1.4 (0.7–4.3) | 1.4 (1.2–2.4) |

The iPhone 18 Pro Max:

|  | Display stream, 4:2:0, six runs | Display stream, 4:2:0, four runs with stalls | macOS screen stream, ten runs |
| --- | ---: | ---: | ---: |
| Pictures a second | 60.00 | 55.7 | 59.99 |
| Pictures that never came, all runs | 3 | 467 | 3 |
| Spread of the arrival, one standard deviation (ms) | 1.6 (0.9–2.0) | 11.1 (11.0–15.9) | 1.3 (1.1–1.6) |
| Missed of 1,200, shown on arrival | 32.0 (24.5–33.7) | 135–192 | 30.8 (23.8–38.7) |
| Missed of 1,200, Tether's schedule | 2.0 (1.1–2.7) | 50.6 (43–88) | 4.2 (3.1–4.8) |

- All twenty runs of the iPhone Duo came over the cable, which the byte counts of the Mac's network
  interfaces confirm. The five pictures that never came belong to one run. The macOS screen stream
  gave no picture of the folded device.
- The inner screen of the iPhone Duo had one run of 14 seconds in 4:2:0, with the same page: 60
  pictures a second and no packet lost. In the Mac app, after four and a half minutes of the same
  page, the display still got 59.9 new pictures a second. Neither has a row in the table.
- The display stream of the iPhone 18 Pro Max was measured in its 4:2:0 profile only. The version
  measured did not show the 4:4:4 one.
- The runs with stalls came between runs of the macOS screen stream. Opening that stream takes the
  device off USB for a moment, and on the iPhone Duo the display stream then went on over Wi-Fi with
  the cable still plugged in, with the same stalls. That is the likely reason here too, but these
  runs did not record which way the pictures took.

### What these numbers do not say about a real device

- How far from its place a frame arrives. A real device's spread decides how much of this shows.
  `tether-physical mirror-stats <device> --timings run.csv` writes it down, and
  `MirrorBench --recording run.csv` plays it back.
- How long the device, the cable or Wi-Fi, and the decoder take.
- Whether a device sends more than 60 pictures a second. The schedule and the page can show 120 on
  a 120 Hz display, which only made-up frames have done so far.
- Other Macs. The window server's deadline was measured on one.

## Slim simulators

How many iPhone simulators a Mac runs before memory gets short, started full and started slim. A
[slim simulator](devices.md#managing-simulators-and-emulators) leaves off background services that testing rarely needs, such as
Siri, Spotlight indexing, iCloud and analytics.

- A MacBook Pro with an Apple M5 Pro and 24 GB of memory, macOS 27.2.1 and Xcode 27.2, on
  20 December 2026.
- iPhone 17 simulators, freshly made, with no app installed or open. iOS 26.3 and iOS 27.0, both
  with their shared cache built.
- [`Tools/SimulatorCapacity`](../Tools/SimulatorCapacity/README.md) started them one at a time, 60
  seconds apart, until macOS gave a memory pressure warning that lasted 10 seconds. The simulator
  that brought the warning does not count.
- **One run of each kind**, with the browsers closed and no build running. The memory that was free
  before each run is in the table, because it was not the same every time.

|  | iOS 26.3, full | iOS 26.3, slim | iOS 27.0, full | iOS 27.0, slim |
| --- | ---: | ---: | ---: | ---: |
| Simulators that fit | 2 | 4 | 1 | 2 |
| Footprint of one simulator, median (MB) | 5,115 | 3,202 | 13,213 | 8,050 |
| Growth of the Mac's Memory Used for one simulator, median (MB) | 2,689 | 1,653 | 8,075 | 4,210 |
| Memory Used before the first simulator (MB) | 12,791 | 11,473 | 10,914 | 8,783 |
| Free memory before the first simulator | 72% | 69% | 68% | 75% |

- The footprint is 37% smaller on iOS 26.3 and 39% smaller on iOS 27.0. It adds up every process of
  the simulator and counts memory that several processes share once for each of them, so it
  compares the two ways of starting and is more than a simulator really takes from the Mac.
- The growth of Memory Used is closer to that cost, and it moves with whatever else the Mac does in
  the same minute. The medians leave out the simulator that brought the warning.
- The slim run with iOS 27.0 began with more memory free than the full one, because the run before
  it had moved about 2 GB to swap. That favors slim a little in this pair.
- With Safari and Chrome open, the same Mac fit no full simulator with iOS 27.0 and one slim one.
- An app under test adds its own memory, and a Mac with more memory fits more of both kinds.
