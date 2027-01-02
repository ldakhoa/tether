# Flow runs

Where the hub of a [fleet](fleet.md) keeps flow runs and their reports, and how an agent or the
`tether` command reads and starts them.

**Runs** lists reports from [automated flows](flows.md). Filter by source, status, failure cause
or flow name. Choose **Environment problems** with **All statuses** to include runs that stopped
before a check could finish. The failure cause is for the whole run; individual flows may differ.
Open a result to see the failure category, device, timings, checks and any suggested selector
changes. A product failure means a check failed; an environment problem means the runner couldn't
perform the test.

**Run Details** opens running and failed flows so you can see the current step or the failure.
Choose a flow heading to show or hide its steps. **Failures only** hides other flows. Use
**Next failure** and **Previous failure** to move between them. When the runner opts in with
`--share-selectors`, **Copy Selector** copies a proposed change. The page never applies it or
runs it for you. The [report](fleet-api.md#shape-run) then also names the element of each proposal
(`suggestions[].element`) and what each failed check asks for (`expectations[].expected`).

For a failed expected change, the recorded step also keeps each unmet check's line in the flow file
(`expectations[].line`) and, when whole lines can be deleted, the ranges to remove to accept what the
app does now (`removeLines`). The CLI prints them; this page does not show them. A hub that predates
this drops them and keeps the rest of the report.

**Run information** shows the source and links to the build and CI job when available.
On narrow screens, scroll past the flows to find it and the device setup.

When both ends support heartbeats, the CLI requests `"heartbeat": true`
on `POST /api/v1/runs`. After the hub echoes the flag, the CLI sends
`{}` to `POST /api/v1/runs/<id>/heartbeat` using its reporting credential
every 30 seconds, plus request time. The hub gives the runner 180 seconds
from creation or the last successful heartbeat. Late results and heartbeats
receive HTTP 409. The hub checks deadlines at startup and every ten
maintenance ticks (normally about ten seconds). It ends expired runs with an
environment failure, shows them as **Cancelled** (status `aborted` in the
API) and retires their Watch feeds.
Runs created without negotiation retain the older 24-hour inactivity
threshold checked during pruning.

A reporting outage can leave local tests running after the report expires.
Check the runner, Mac ownership and cleanup logs before retrying. A
heartbeat does not extend a command timeout or grant control of a device.
A live but stalled reporter can continue sending heartbeats.

For a running report with [live sharing](flows.md#sharing-a-live-run), choose **Watch** beside
the device. Each device accepts up to four signed-in browser tabs, at most two of one person,
including Viewers. A watch link alone is not a sign-in. The view is silent and cannot send input,
claim a device or take over a session. Blue marks show delivered touches and swipes, not proof
of their effect.
Expand a flow under **Agent Activity** to see its steps. Each tab keeps the latest 100 steps
received since opening. Once the tab sees step 1 finish or receives an update for a later
step, a new start at step 1 appears as a separate attempt. This keeps failures you saw after
joining midway through a flow. Use **Jump to last failure** and the arrow keys to revisit earlier failures,
even after a successful retry. Attempt numbers count retries seen in this tab while the flow
remains in the last 100 steps. See the run report for the full result.

The tab keeps the last screen during a browser reconnect and after sharing ends. Close it to
clear the screen. The hub does not save this live feed. The usual run report and any separately
shared screenshots remain.

Reverse proxies must allow WebSocket upgrades at `/api/v1/runs/<id>/watch/<slot>` for the
publishing CLI, `/api/v1/watch` for [one-use replay links](flows.md#watching-one-agent-replay),
and `/api/watch/<id>` for the viewer. Watch links use the configured HTTPS
public origin, falling back to the CLI's hub address. The publishing routes require a write
token, which must also be authorized for the running report if one exists. Ending the run,
revoking the token or closing the publisher ends the feed. Starting another creates a new link.
The hub carries up to 32 live feeds at once, at most 12 from one person's tokens together, so one
CI job cannot take them all.

With `--share-screenshots`, a passed flow can show its final screen and a failed flow can show
the screen at failure. Select the image to open it at full size. All signed-in teammates,
including Viewers, and tokens with view access can see these images. They expire with the run.

The runner posts its result first, then the raw PNG or JPEG (up to 5 MiB) to
`/api/v1/runs/<run-id>/flows/<index>/screenshot`. GET on the same path returns the image.
Only the original write token can update a token-created run. A browser-created run accepts
updates from its creator or that person's write tokens. Finishing a run closes the report to
updates, with a two-minute grace period for [video uploads](run-videos.md).
Replacing a result clears its old image. A failed image replacement leaves a good image intact.

When a Fleet flow or an external command handles an interrupt or termination signal,
the CLI stops sending new screenshots, video chunks and JUnit cases, including retries.
A flow also stops sharing if the hub adds private launch variables. A request already
sent can still finish. The CLI can still report the interruption and close an open clip.

If the hub does not acknowledge a flow result, the CLI withholds its recording.
If it does not acknowledge the command’s JUnit case list or a result, the CLI tries to
mark the run **Aborted** with an incomplete report. It keeps a nonzero command
exit code. A reporting error after a successful command returns 2.

If a signal arrives while the CLI waits for the final report acknowledgement or
remaining uploads, the hub keeps any result it already accepted. The CLI exits
with 130 for `SIGINT` or 143 for `SIGTERM` and skips saving a verified import.

When the CLI learns that a device stopped or an administrator ended its hold,
it stops work on that device and withholds unsent screenshots and video chunks.
Other devices can continue. After the hub acknowledges a result, the CLI checks
the device connection again before each screenshot upload, including retries
after a busy response or a token change. An upload already sent can still finish.
A later disconnect can go unnoticed until the next connection check.

A normal release lets queued video uploads finish. An external command shares
its staged video only after confirmed release.

Open the CI job or related build from the report when available. Running reports update every
five seconds. An unfinished report with no update for a day is shown as **Cancelled** after cleanup.
Reports without a build are kept for seven days after finishing. Others last until build deletion.

## Play a flow video

Use `--share-video` on a [fleet flow run](run-videos.md#record-a-fleet-flow) to attach silent
recordings. Anyone with report access can see the entire screen. Recording is off by default.

Choose **Play Video** on a recorded flow in **Runs**. The browser
downloads that clip only when you open it. Select a step to jump to it, or drag the slider
near a marker to snap to that step. Red marks indicate failed steps. Gray bars estimate missing
footage. Adjust playback from 0.5× to 4×. If the recording includes touch coordinates, blue
marks replay the gestures even after seeking back.

Admins can check usage and change retention in **Settings → Defaults → Flow run videos**.
The [video API and storage guide](run-videos.md) explains who can upload or view clips,
what the hub removes first and why a recording might end early.

## Switch outcomes

For `turn_on` and `turn_off`, expand the steps to see what the runner observed. The Runs API
calls this field `stateChange`. In the runner’s JSON it is `state_change`.

- `already_satisfied` means the switch was already in the requested state. No press was needed.
- `changed` means the runner verified the target and confirmed the new state after one press.
- `refused` means the runner sent no press.
- `failed` means the runner verified the press but observed the wrong final state.
- `uncertain` means the press may have reached the device. Check the switch before continuing.

When reporting a step, send `passed` for `already_satisfied` or `changed` and `failed` for the
other outcomes. A `changed` or `failed` result requires `reach` of `verified` and an `effect` of
`confirmed` or `failed`, respectively. An `uncertain` result may have `verified` reach. Otherwise
omit reach and effect.

Private runs omit switch outcomes, touch receipts and effect details for these steps.
Older runners do not send `stateChange`, and older hubs discard it.
When it is absent, a passing step alone cannot tell you whether the runner pressed the switch.

## Read reports from an agent

For the steps and a client configuration to copy, see
[Connect agents and CI to a fleet](fleet-agents.md).

Configure a separate stdio MCP server with command `tether` and arguments
`["mcp", "fleet", "https://hub.example.com"]`, substituting your hub's origin. Give this process
a **view-only** `TETHER_HUB_API_TOKEN` through the client's secret environment, not a device
token or a token in the command. HTTPS is required except on loopback. In this mode the server cannot
control a device, install builds, write records or change the Mac's MCP settings.

- `get_testing_guide` gives a short checklist for testing and reporting. Its `migration` topic walks
  through converting a suite, and its `flows` topic covers writing a flow that someone else can
  replay.
- `list_builds` accepts `platform`, `appId`, `limit` and a zero-based `page`.
- `list_runs` returns ten reports by default. Filter by `status`, `failureKind` (`product` or
  `environment`), `buildId`, `flow` (part of a
  name) or `ci` (true or false). Use `nextCursor` as `before`, or `prevCursor` as `after`.
- `get_run` takes `id`, the run UUID. It returns the dashboard URL, failure details, reported
  filenames, failed steps and counts for the other flows. It never includes video.

An agent can send report contents to its model provider. Keep screenshots disabled unless the
team accepts this for failure images too. Adding `--allow-screenshots` to the server arguments
lets `get_run` return up to four failed-flow images, at most 4 MiB combined. `imageIndex` is
zero-based among the attached images. Passed screens are never returned to the agent.

## Run a suite from the CLI

Use `tether flow run flows/*.yaml --hub https://hub.example.com --build 42 --parallel 4` to
install one library build and distribute files across up to four compatible virtual devices.
Enable device control on the Mac and create a device control token as
[Control a virtual device from an agent](fleet-device-control.md#control-a-virtual-device-from-an-agent)
describes. Set it
in `TETHER_HUB_API_TOKEN`. To record results in **Runs**, supply a separate build-write token in
`TETHER_HUB_RUN_TOKEN`. Use tokens belonging to the same member to link an explicitly shared
live view. See [Run on a fleet](flows.md#run-on-a-fleet) for selection, permissions and privacy.

On iOS and iPadOS 18.5 or later, `--service-tier lean` or `--service-tier slim` reduces the
simulator's background work. Use `--keep push,photos` for features a suite needs or choose
`--service-tier stock` for a normal boot. Changing the selection restarts a running simulator.
An Android emulator takes them where its Mac [offers
them](fleet-sessions.md#service-tiers-of-android-emulators).
The device list marks reduced services until the next restart; **Runs** shows what was requested.
