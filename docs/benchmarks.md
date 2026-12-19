# Agent task timings

The chart in the [README](../README.md#built-for-coding-agents) times one tap, without a
model. This page times whole tasks: from the moment an agent gets its prompt until it gives its
final answer, with the model's thinking included. It answers three questions:

1. [Does an agent finish sooner than before?](#before-and-after)
2. [Is `run_steps` faster than one tool call per action?](#one-tool-call-per-action-against-run_steps)
3. [How much faster is running saved steps again than asking a model?](#a-goal-handed-to-a-model-against-its-saved-steps)

The short answers: usually, but not for every agent and task; for one agent of the three; and
about twice as fast. Every bar below is the median of five runs, and the thin line over its end
runs from the fastest of the five to the slowest. Where two lines overlap, the difference
between the bars may be chance.

## What was timed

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

## Before and after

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

### A recording

One run of each way, side by side at real speed: Claude Code (Haiku 5.5) on the Settings task.
The clip shows one run of each, where the charts show medians of five.

<p align="center">
  <a href="benchmarks/settings-haiku.mp4">
    <img src="benchmarks/settings-haiku.webp" width="900" alt="Three iPhone simulators side by side, labelled Before, After, and After, with run_goal, each showing the Display &amp; Text Size screen of Settings with Show Borders on. Under them the time each run took: 29.4 s, 23.8 s and 25.8 s. Opens the recording.">
  </a>
</p>

## One tool call per action against `run_steps`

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

## A goal handed to a model against its saved steps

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

## What these numbers do not say

- Five runs make a small sample, and most of a run is the model thinking, which changes with the
  vendor's load from one hour to the next. The three sections were measured at different
  revisions and on different days: compare bars within a chart, not across charts.
- One Mac, one simulator and three tasks. Another app, a real device or a longer conversation
  before the task can change the order.
- The time of one action without a model is in the [README](../README.md#built-for-coding-agents),
  and [`Tools/TapTiming`](../Tools/TapTiming/README.md) repeats that test.

The charts are drawn by [`benchmarks/chart.py`](benchmarks/chart.py) from the numbers at its top.
