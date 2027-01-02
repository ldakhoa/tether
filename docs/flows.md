# Running a flow

A flow is a YAML file containing an ordered set of Tether actions and checks. `tether flow check`
validates it locally. With `--json`, the `assertions` count on each checked flow tells you
how many steps assert a condition or include `expect`. A count above zero only means the checks
are present. Run the flow to see whether they pass.

By default, `tether flow run` uses the same MCP connection, device holds and
approval prompts as `tether tap`. Start with a booted device and the app already installed, or
[run on a fleet](#run-on-a-fleet) to select a device and install a library build. Tether doesn't
reset the device or clear app data automatically.

On Mac, choose **Settings ▸ Agents ▸ Enable MCP Server**. The `--demo` app shows the
canvas without starting a server, so it cannot run comparisons. On the live canvas, choose
**Compare Devices**, select both devices and add or start the pair. A failed start
leaves the other device running. If the Mac replaces a device after you choose it,
choose it again before starting or running the pair. Its earlier result stays read-only,
even when the replacement uses the same ID. Once both are ready, paste
a reviewed YAML flow and choose **Run on Both**. The app runs its bundled command
through its own local agent socket. **Inspect** reveals the chosen device. After
resetting a failed fixture, confirm the reset to rerun from step one. The private
flow copy and results live in a temporary folder. Keep secrets out of pasted YAML.

Use `--each-device --exact-devices` with the IDs of booted simulators or emulators
to prevent matching by name. The [paired browser canvas](remote.md#the-canvas)
also compares a subset of YAML steps on two devices.

```yaml
version: 1
name: Create a note
tags: [smoke, notes]
variables:
  title: Shopping
steps:
  - launch: com.example.Notes
  - tap: {id: newNote}
    expect: {visible: {id: titleField}}
  - tap: {id: titleField}
  - type: "${title}"
  - tap: {label: Save, role: button}
  - visible: {label: "${title}", exact: true, within: 5}
  - absent: {id: titleField}
```

```sh
tether flow check notes.yaml
tether flow run notes.yaml --device 'Test iPhone' --var title=Groceries
tether flow run flows/*.yaml --include-tags smoke --exclude-tags slow --junit results.xml --json
```

The shell expands file patterns. All files must parse before Tether holds a device. By default files run on
the same device in argument order, stopping at its first failure. A later file sees the state left
by the previous one. Supply the device name or id with `--device` or `TETHER_DEVICE`; otherwise
exactly one device must be booted. Use `--url` and the usual remote MCP credentials for a remote
connection. Include and exclude lists match any tag, and exclusion wins.

For independent files, repeat `--device` to run on up to six booted devices in parallel:

```sh
tether flow run flows/*.yaml --device 'Test iPhone' --device 'Test iPad' --junit results.xml
```

Each selected file runs **once by default**, not once per device. The first goes to the first device, the
second to the second, and so on, cycling in argument order. Each device has its own connection and
runs one file at a time. To run every file on all of them, add
[`--each-device`](#every-file-on-every-device). The report stays in file order. All device names and ids must resolve to
distinct booted devices before any action starts, even when there are fewer files than devices.
The usual holds and approval prompts still apply. There is no automatic retry on another device.

On an iPhone or iPad simulator, `--typing keys` checks that the US keyboard can enter the
entire string before clearing a field. If the host has no apps enabled for direct typing,
the default `auto` route pastes other text when Simulator's Automatically Sync Pasteboard
is off. Try it without `clear`. With direct typing enabled on the host, `auto` with
`clear: true` can empty the field before a direct edit fails in the simulator sandbox.

For trusted test apps, the host can enable [direct typing](remote.md#direct-unicode-typing)
to avoid both pasteboards. WKWebView requires a separate opt-in that also checks
multi-character printable ASCII. Launch the app through that host and tap the field first.
An unconfirmed edit stops replay as an environment error, even for private inputs.
If the page reports no keyboard focus and its readable fields show that the text went
nowhere, replay reports `typing-unfocused`. Tap the intended field before typing again.
The warning omits the text you entered.
If the same readable focused field stays unchanged after Paste, replay stops with
an environment error. Check the field before trying again: an unchanged value
doesn't prove the app refused Paste. The warning contains no field contents.
This check is best effort, not a guarantee of insertion. In particular, it skips
ambiguous focus, inputs over 4096 UTF-8 bytes and text already present in the field.

## Retry product failures

`tether flow run smoke.yaml --retries 2 --junit results.xml` allows up to two extra attempts.
Both CLIs accept `0` (default) through `3`. Each retry starts at step one on the same device
without reinstalling or resetting the app. **Actions can repeat.** Use only with replay-safe
test data. Nonzero retries are rejected before execution if any selected flow uses `clear_state`.
An environment failure, denied approval, cancellation or successful attempt stops retries.

A pass after failure is **Flaky**, still a product failure (exit 1), not a green CI result.
The first failure remains the reported step timeline and screenshot. JSON `attempts` lists
outcomes, step counts, timings and local failure folders. Total duration sums attempt times.
JUnit keeps one case with `failure type="flaky"` for a recovery and lists attempts in `system-out`.
An updated hub shows the attempt history and counts flaky flows within failures. A shared video
covers the attempts in order. Step links refer to the first attempt. Use the play icon next
to each attempt to [review a retry](run-videos.md#review-a-failure) in the recording.

### Every file on every device

Add `--each-device` to run every selected file on each `--device`, at the same time:

```sh
tether flow run login.yaml --device 'Test iPhone' --device 'Test Pixel' --each-device --junit results.xml
```

The report has a result for each file on each device, and JUnit has a suite per device. A failure
on one device does not stop the others. A file left out by its tags is listed as skipped once per
device. The same file runs everywhere, so it has to find its elements by identifiers or labels that
all the devices share. When an app has a different `app_id` on iOS and
Android, write a file per platform and run each on its own device. `--each-device` needs two to six `--device` options and does not work with
`--hub`.

The JSON `divergences` array gives the first differing step per file and each device’s status.
A step that never ran is `not_reached`, or `skipped` for a filtered flow. Its duration is zero.
When recording to Fleet, Tether sends only the steps it reached. The failed step keeps its
evidence. Private comparisons label devices by selection order (`Device 1`, `Device 2`) and
omit recipient IDs and retry receipts. Ordinary local runs keep the single JUnit suite.
Comparisons disable automatic retries. For example, put both Lakeside apps on the listing in
English, with the local success scenario and confirmation off. Use the IDs from `tether devices`.

```sh
tether flow run Tools/LakesideDemo/checkout.yaml --device "$IOS" --device "$ANDROID" --each-device --exact-devices --json
```

Repeat with both apps reset to the listing and only Android set to reject. The check for
**View trip** fails on Android. Inspect that device and its private failure folder before
doing anything else. Reset just that fixture to success, then run from step one.

```sh
tether flow run Tools/LakesideDemo/checkout.yaml --device "$ANDROID" --rerun-failed "$FAILURE_DIR/failure.json" --after-reset --json
```

The reset flag is your confirmation. Tether never resets the app for you. One product failure
permits one attempt on the same running host, unchanged device and file. A started attempt
uses up that choice even if the connection drops. Copies of `failure.json` share one claim.
The host keeps up to 4,096 unclaimed receipts in memory. A host restart, eviction or device
replacement invalidates a receipt even if the new device uses the same ID and name.
The new report links to the original failure.
Keep both reports private. Flows with private inputs, variables, launch defaults, explicit
typing mode or data clearing need a fresh review and cannot use this shortcut.

## Run on a fleet

The [remote-only CLI](fleet-cli.md) runs the same engine as `tether flow run --hub`.
Replace `tether flow run` with `tether-fleet flow run` in these examples. Only the remote
command also accepts directories and reads `TETHER_HUB_URL` or a saved Fleet origin.

Use a trusted hub with [device control enabled on the Mac](fleet-device-control.md#control-a-virtual-device-from-an-agent).
Put a **device control** token in `TETHER_HUB_API_TOKEN` through a secret store. Do not pass
tokens on the command line. Use just the HTTPS origin (HTTP is allowed only on loopback).

```sh
tether flow run smoke.yaml --hub https://hub.example.com --device 'Test iPhone' --build 42
tether flow run smoke.yaml --hub https://hub.example.com --device 'Test iPhone' --service-tier slim --keep push,photos
tether flow run flows/*.yaml --hub https://hub.example.com --build 42 --parallel 4 --admission-timeout 90 --junit results.xml
tether flow run flows/*.yaml --hub https://hub.example.com --platform android --parallel 2 --no-record
tether flow run smoke.yaml --hub https://hub.example.com --model 'iPhone 17' --min-os 26 --max-os 26.3.1
```

- Narrow the initial inventory with `--model`, `--kind`, `--min-os`, `--max-os`
  and `--capabilities` using the [device list rules](fleet-cli.md#run-and-inspect-tests).
  All constraints must match. Missing required metadata excludes a device.
  A pin that fails a constraint stops selection. Duplicate names still need an
  exact session ID even when only one of them meets the constraints.
- With no selection, exactly one visible, compatible device must be booted and free. An explicit
  `--device` must uniquely match a name or display name, including hidden and busy entries. For
  duplicate names use `--session` with the exact `sessionId` from `list_devices`. A named device
  or session can start from shutdown. The CLI never takes over a hold or uses physical devices.
- `--build` checks the library entry, app ID, platform, review and size before choosing devices.
  A bare `launch` or `launchApp` can use the build's ID when the file omits `app_id`. Files
  targeting another app, including explicit launch or clear targets, are skipped before reading
  secrets. If all files are skipped, exit 2 without holding a device.
- The hub and Mac recheck the target under the hold. The hub sends the build to the Mac once
  per selected device, subject to normal install approval. After installation the host checks
  the package receipt for that hold and the presence of the selected app before starting work.
  `--no-install` still checks the build
  but **does not verify the installed version**. Launch fails if the app is missing. Without
  `--build`, use an already installed app. A launch supports named arguments and, on iOS
  simulators, [approved test variables](#fleet-launch-variables). Positional argument lists
  are refused. See [supported actions](#replaying-on-a-fleet-device).
- `--parallel 1` through `--parallel 16` distributes independent files across free, visible
  simulators or emulators. The runner deprioritizes over-limit Macs and cold devices
  waiting on another boot. It favors running devices and spreads comparable jobs
  across Macs using recent load reports. Give `--build` or `--platform ios|android`,
  not both. Don't combine this with `--session` or `--device`. No more devices are selected than
  runnable files. Each ready device takes the next file. A failed setup or device error retires
  that worker; others can take **unstarted** files. A failed flow is never retried. Product
  failures don't retire a worker. Unclaimed files become environment errors. JSON keeps file
  order, and JUnit groups cases by device with a separate suite for unassigned files.
- A fleet `clear_state` requires an explicit app ID, plus `--session` or `--allow-clear-state`
  and Mac approval for each clear. A build never implies permission to delete data.
  For a clean run with `--build`, leave off `--no-install` so the Mac can verify this install.
  Clean runs use the same keyboard or airplane mode preparation as capture verification. The Mac may
  shut down a device started by the run after releasing it. There is no rollback on disconnect.
- **Android emulator network:** the Mac checks airplane mode on a Fleet boot and before each
  assigned file, even when a worker keeps the same device. If it's on, the Mac turns it off
  and reads it back. An unavailable setting, lost hold or unconfirmed change stops the worker
  with an environment error before the first step. This doesn't check internet access or
  undo proxy rules. `flow check`, local runs and `--record-hub` alone don't do this.
- `--reset device` gives each file a [new device](#a-new-device-for-each-flow).
- Use `--within` or `--timeout` for the default selector deadline. Fleet runs ignore local MCP
  settings, including `TETHER_DEVICE`. Do not combine `--hub` with MCP connection options,
  `--record-hub` or `--build-id`.

**Service tiers.** On iOS and iPadOS simulators from 18.5, choose the background services
for this run with `--service-tier`. An Android emulator has tiers where its Mac [offers
them](fleet-sessions.md#service-tiers-of-android-emulators): `lean` and `slim` both leave out bundled
Google apps. The run uses a device without tiers as it is and says so, or leaves it out with
`--strict-tier`. A Mac can [accept fewer tiers](fleet-sessions.md#service-tiers-of-a-mac), and the
run passes it over. Without the option, a running device stays as it is and a stopped one uses the
Mac's usual boot settings. On a simulator:

- `stock` starts normally, even when the Mac would otherwise start a slim simulator. It does
  not turn on services that the simulator itself has disabled.
- `lean` leaves out selected background work such as Siri, photo analysis and cloud keychain
  sync. It keeps the photo picker, push, StoreKit, widgets and Spotlight.
- `slim` also leaves out many app services and on-device models. If a test relies on a feature,
  pass `--keep` once with a comma-separated list. This works with `lean` and `slim` and keeps
  the related services, too. For example, keeping reminders also keeps calendar access.

Feature names of a simulator: `push`, `storekit`, `app-store`, `universal-links`, `spotlight`, `siri`, `icloud`,
`keychain-sync`, `contacts`, `calendar`, `reminders`, `mail`, `photos`, `health`, `homekit`,
`imessage`, `widgets`, `wallet`, `maps`, `weather`, `news`, `game-center`, `find-my`, `screen-time`.
An Android emulator has `assistant`, `maps`, `photos`, `mail`, `calendar`, `youtube`, `music`, `drive`,
`wellbeing` and `car`. List each one only once. Keeping a feature does not sign in, grant permissions or add support
that the runtime lacks.

**A different tier or set of features restarts the simulator** before installation, even with
`--no-install`. This stops running apps, so use a dedicated test simulator. A matching profile
does not restart it. The Mac checks the hold and start capacity first. If it can't confirm the
requested profile, the worker stops rather than installing or sending input. The profile lasts
until shutdown, not just until the flow ends. It doesn't change the Mac's preferences. **Runs**
shows the request, not a guarantee that every device used it. Check **Devices** for the active
reduced-service mode on a running simulator.

**Queue for interchangeable devices.** To wait when all compatible devices
are busy, use an updated hub and add `--queue-seconds` to a parallel flow run.

```sh
tether-fleet flow run ./flows --platform android --parallel 2 --queue-seconds 60 --admission-timeout 90
```

Choose whole seconds within the admission budget, up to the hub's
[longest wait](fleet-configuration.md#how-long-a-request-waits) (300 unless its operator raised
it). If no eligible
candidate appears in the initial inventory, the runner checks again once per
second within that same budget. This covers the gap between retiring a
disposable worker and advertising its replacement. Invalid responses and
transport errors end discovery. Without this flag an empty inventory still
fails immediately.

Once candidates appear, each worker queues on
up to four distinct matching devices, preferring free targets.
The groups do not overlap. The runner sends `Tether-Automatic-Queue: 1`
on the admission WebSocket. Before issuing tickets the hub discards candidates
whose exact session and revision are no longer visible to the token. The
remaining matches keep their original order. The hub rejects empty requests,
malformed entries, duplicate sessions and lists over four entries. A hub
without automatic selection requires every candidate to remain valid.
Explicit MCP lists always require every revision at submission.

The runner deducts discovery, DNS, TCP and TLS setup from the wait budget.
It sends the remaining milliseconds in `Tether-Queue-Remaining-Ms` when
requesting the WebSocket upgrade. The hub counts down from receipt of the
request, including authorization and upgrade time. This relative budget
excludes time spent in transit or buffered by a proxy. Older hubs use the
whole-second query and may round the remaining time up. A claim dispatched
in time can still be waiting for a Mac reply after queue expiry.

Only waiting tickets count against account
and Mac queue limits. Idle devices without earlier tickets remain available
when another device has filled the queue. One reservation wins per worker. The hub cancels sibling tickets and
checks the winner's boot state again before requesting the Mac circuit.
The runner checks the returned session and revision against that worker's list.
Only after a confirmed selection can another waiting worker discover one of
the unused alternatives. It keeps its own deadline and existing tickets and
joins the back of the queue for any additional busy device. The selected
device stays assigned. A lost reply releases no candidates for reuse by
other workers in the run.

While waiting, a worker with fewer than four submitted candidates can
add a newly available device without losing its place on the others.
With `Tether-Queue-Refresh: 1`, the hub asks for one more candidate after
two seconds of waiting when the interval starts with over three seconds
left. The runner reapplies its filters and excludes sessions already assigned
to any worker. An empty, failed or slow listing (over 650 ms) leaves existing
tickets in place. The hub checks current access and the exact revision.
Even a stale submission consumes one of the four slots. The hub pauses
selection during this exchange and closes the connection if the response
takes over one second. Hubs without refresh support keep the original list.

Current automatic runners also send
`Tether-Queue-Idle: 1` on the initial upgrade. After using all four slots
they can offer up to four more
distinct candidates **without joining another queue**. The runner only
offers devices listed as free and below the host limit. The hub checks
the original tickets first, then tries the new device once for immediate
reservation. A busy device or an earlier waiter prevents that reservation.
A failed probe leaves the original tickets and deadline intact. Stale
submissions count against the probe limit. The hub still checks the
revision, access and load before dispatch. Explicit MCP alternatives and
pinned requests never opt in.

If every submitted revision becomes unavailable before dispatch, the
hub can return `queue_invalidated`. Only this reply lets the worker abandon
the old group and start a new one. It polls once per second within the original queue budget,
reapplies the same constraints and joins the back of each new queue. It skips
other workers' targets and only considers a previous session ID at a new
revision. If nothing matches, the job times out.

A full queue, transport loss or uncertain grant ends the attempt. Once the
hub has sent a request to a Mac it cannot authorize rediscovery, even if
the device disappears before the Mac replies. Older hubs may end the job
when the group disappears. Explicit pins and external native suites do not
accept this option.

**Waiting for the Mac.** `--admission-timeout` gives each worker its own wait budget
in seconds (default 600; 0 for one attempt, otherwise 0.001–86400). A Mac can report high CPU
or memory use, too little free memory, another start ahead of this one, or no room under the
[agent device limit](fleet-sessions.md#when-a-mac-is-full). Without `--queue-seconds`, before the first grant, a parallel
worker can switch to an unused match if admission must wait or the hub reports an
existing reservation. Workers share up to one spare per worker from the initial list.
When those spares run out, each parallel worker can refresh the inventory once
within its original deadline. It applies the same filters and excludes sessions
already selected by any worker, even if their revision changed. A failed refresh
adds no new targets. Explicit device and session pins always stay on target.
After a grant, an explicit wait response before boot releases the hold and retries
the same target after two seconds if time remains. People waiting to start go first.

A positive budget includes the first claim and the local checks before boot.
A local check may finish late. In that case the worker releases its hold without
asking the Mac to start the device. The budget does not cut short a boot, install
or step that has already started. A Mac ownership denial, a lost connection or an unconfirmed release
stops that worker without retrying. Update the hub and Mac together: a Mac that doesn't support
the start check can refuse to boot. If the wait expires, a single-device run exits 2. With
`--parallel`, other workers can still finish the suite; waiters stop when the last file is taken.

If a Fleet flow worker loses its connection after a grant or the Mac does not
confirm release, the overall run exits 2 even when every flow passed. A product
failure keeps exit 1 and cancellation keeps its signal exit code. The CLI keeps
each flow result, sets `release_unconfirmed: true` in JSON and adds one
**Fleet device release** error to JUnit. The summary and hub finish message
also flag the uncertainty when available. This includes a disconnect while
collecting an optional screenshot after the last step. Check the Mac before
reuse. A release acknowledgement alone does not prove shutdown or disposal.
Only unassigned files count as errors from a timed-out worker.

**Reporting is separate from control.** Set `TETHER_HUB_RUN_TOKEN` to a different token with
build-write access to record on the same hub. Pass `--no-record` to keep results local. Without
the token the run is not recorded either, and before it starts the command says so once on
standard error, naming the variable (standard output and the exit code do not change);
`--no-record` leaves that line out. Automatic reporting failures are warnings, not changes to the local exit code: the
terminal and the summary say that the hub did not record the run, why, and that the flows'
own result is unchanged. The JSON report's `reporting` field says what became of the record:
`recorded`, `incomplete` (a later report did not reach the hub), `token_refused` (HTTP 401:
the token is wrong, expired or revoked), `token_not_allowed` (HTTP 403: not a build-write
token), `failed` (unreachable, an untrusted certificate or a hub error) or `skipped` (more
than 500 flows). CI fields,
`--share-screenshots`, `--share-video` and `--share-selectors` require reporting. The [privacy rules](#recording-a-run-on-a-fleet-hub)
apply, including to skipped files. Public device names and session IDs can appear in a report.

`--share-live` explicitly shares the unredacted device screen and timeline, even without a
record. With both tokens issued to the same member, the running report also offers **Watch**
for each shared device. Watch links are not printed in CI. A lost device channel stops the
worker; check the actual state before repeating any action.

During a fleet run, Control-C (`SIGINT`) or `SIGTERM` stops new work and closes the device
connections, including any pending input or installation. The CLI writes local results and
tries to mark an active report **Cancelled**. Exit codes are 130 and 143 respectively. A
second signal exits immediately and can interrupt cleanup. Cancellation does not undo changes
that reached a device. Check its state before starting another job.

### A new device for each flow

`clear_state` resets one app. Other apps, settings, permissions and the iOS keychain stay as the
last flow left them. When a flow must not see any of that, run the files on disposable devices
with `--reset device`:

```sh
tether-fleet flow run flows/*.yaml --hub https://hub.example.com --build 42 --parallel 1 --reset device
```

The first file runs on the device the run chose. Before each next file the run books another
disposable device of the same pool: the same model, system, and
[baseline](fleet-disposable-workers.md) or image, on the same group of Macs. It starts that device if needed,
installs the build with the usual approval on the Mac, and only then lets the last one go, which
its Mac deletes. If a Mac belongs to several groups, `--pool` picks the group for every file.
Replacements must also match the original filters, including `--tag`, `--form` and `--image-tag`.
The runner checks the reservation against the device list before connecting. If the device disappeared, changed
or no longer matches, the runner cancels the reservation and stops that worker.
Without the option, or with `--reset app`, the device stays.

- Only devices with the capability `single_use` can be reset this way. The run leaves other
  devices out, and says so when no disposable one matches.
- The run holds two devices for a moment, which counts against the limits of your account and
  token. Give the pool at least one device more than `--parallel`.
- When no other device is free, the run looks for one until `--admission-timeout` has passed. Then
  that file and the ones that waited for this worker fail with an environment error, and no step
  runs on the used device.
- If the previous hold ends during setup or its Mac does not confirm release, the worker
  asks to release the replacement without running a step on it. The completed flow keeps its
  result. The run reports `release_unconfirmed`. Check the Mac before using it again.
- `--retries` cannot be combined with it, since a retry runs on the device the flow failed on.
- What is part of a baseline, such as its apps and accounts, is on every new device.
- With `--retention none`, each new device is
  [booked the same way](fleet-disposable-workers.md#book-a-device-that-leaves-nothing-behind).

## From a CI build to a run report

Use a trusted job with [tether-fleet](fleet-cli.md), Bash and `jq` installed. For a private
hub, use a runner on its network. A hosted runner can use a reachable
[HTTPS endpoint](fleet-hub.md#over-https) instead. See [trusted proxies](fleet-proxy.md) if a
proxy terminates TLS. The runner and Mac each connect to the hub, not to one another.

The Mac has to allow this: start it with `--fleet-agent-access --detached --allow install_app`, or
the first install waits for an approval nobody gives.
[Connect agents and CI to a fleet](fleet-agents.md) has the tokens and exit codes.

```text
CI runner                       Fleet hub                   Mac
upload archive ───────────────► build library
receive build ID ◄─────────────┘
run flows, request device ────► relay ◄──────────────────── connected host
send each action ─────────────► relay ────────────────────► install, launch, act
evaluate checks ◄────────────── relay ◄──────────────────── screen and UI data
publish results ──────────────► Runs, linked to the build
```

### Reusable GitHub Action

Use [fleet-flow](../.github/actions/fleet-flow/action.yml) in a **trusted** Linux or macOS job
after checkout and compilation of the app. The runner needs Bash and `jq`. By default the
action installs `tether-fleet` from its own locked source, so provide Rust and a C compiler
as well. Set `install: 'false'` to use a compatible, trusted `tether-fleet` already on `PATH`.
On an Apple silicon runner with macOS 26 or later, `npm install -g @tether-cli/tether@0.8.0` puts
a released client on `PATH` in seconds. Name an exact version, set `install: 'false'`, and keep
the action pinned to a commit that goes with that release.
On a Linux runner, [`install: release`](#install-the-client-from-a-release) downloads a
release's program instead.
In a different repository replace the local `uses:` value with the action's repository and
path pinned to a reviewed full commit SHA. Do not use a local action checked out from an
untrusted PR. Keep the origin and both credentials in protected environment secrets and
pass them only to this step. Never let untrusted code, flows or artifacts use this runner.

```yaml title="GitHub Actions step"
- name: Test simulator build
  id: fleet
  uses: ./.github/actions/fleet-flow
  with:
    hub: ${{ secrets.FLEET_ORIGIN }}
    control-token: ${{ secrets.FLEET_CONTROL }}
    writer-token: ${{ secrets.FLEET_WRITER }}
    upload: Notes.app.zip
    label: release/main
    flows: tests/mobile
    parallel: '2'
    worker-policy: single_use
    queue-seconds: '120'
```

Choose one source:

- `upload`: one supported archive. Optionally supply `app-id` and `label`.
- `build: '42'`: use an existing build ID without other selection fields.
- `build: latest`: supply `app-id`, `platform` (`ios` or `android`) and optionally `label`.
  For branch selection use the same exact label on upload and lookup. The label is not proof
  of source revision. For reproducible jobs use an ID instead. See [build selection](fleet-cli.md#upload-a-build).

Choose which Macs may run the job with `worker-policy`.

| Value | Eligible devices |
| --- | --- |
| `any` (default) | Any matching virtual device the control token may use, including shared developer devices |
| `agents_only` | Automation hosts, including reusable devices that can retain state |
| `single_use` | Disposable workers that retire after one lease |

Use `single_use` for disposable CI and restrict the control token to a
[dedicated device pool](fleet-device-control.md#restrict-device-control-by-pool) at the hub.
Each parallel worker can run multiple files on the same lease. To isolate
files from each other, invoke the action once per file. A retry on a worker
can see state from the previous attempt. No policy verifies the host's
integrity or grants additional permissions.

`queue-seconds` accepts 1–300 seconds to wait for eligible capacity, including
workers still being provisioned, up to what the hub allows. The default `0` disables the queue. The
[queue budget](fleet-cli.md#run-and-inspect-tests) covers discovery and waiting for a
grant. Boot and execution can take longer. The policy stays in effect during
rediscovery. If no worker qualifies, the job fails without relaxing the filter.
The action validates both inputs before upload. A valid upload remains in the
library if the subsequent run cannot get a device.

For replay-safe flows only, set `retries: '1'` to [retry product failures](#retry-product-failures).
The default is zero. Retries never repeat the build upload or selection.

The action writes a numbered job summary. Only add `dashboard-origin` if the dashboard's
HTTPS origin may be public. `steps.fleet.outputs.build-id` identifies the selected build;
`run-id` is set only if the hub created a report. `exit-code` is the flow command's status,
whatever happened to the report.
`results` and `junit` are paths to private files when available, not their contents. Use
`if: always()` on a subsequent step that needs the reports even after a failed run. Diagnostics
stay beside the reports in the runner's temporary folder. Clean up private files on persistent
runners. An upload failure stops the action; check the library before retrying.

The job log never shows the client's own diagnostics, which can name the hub or the flows.
Each failure ends instead with a fixed sentence that names the input to fix: a refused
`control-token` or `writer-token`, a token without the right access, a hub the runner cannot
reach, or a certificate it does not trust. Once the flows have run, the last line says whether
they passed. An input the action rejects ends with one `Fleet: …` line and exit code 2, before
any flow runs.

When the hub does not record the run (the writer token is refused, may not record runs, or the
hub cannot be reached), the action adds a **Fleet run not recorded** annotation that says why
and what the flows' result was, and sets no `run-id`. When the hub created the run but a later
report did not reach it, the record is incomplete: the annotation says so, and `run-id` names
what the hub has. By default the annotation is a warning and the step passes or fails with the
flows. Set `require-report: 'true'` when the record matters, for example for a release gate: the
annotation becomes an error, and a run whose flows all passed fails the step with exit code 2.
A run with a failed flow keeps exit code 1, and the `exit-code` output keeps the flow command's
own status in both cases. With `install: 'false'`, `require-report` needs a `tether-fleet` that
writes the `reporting` field; an older one fails the step, because it cannot say whether the
whole run was recorded.

#### Install the client from a release

On an x86_64 or arm64 Linux runner, choose a release with `tether-<version>-linux.tar.gz`.
The action verifies the universal archive and extracts the native CLI without a Rust toolchain.
For 0.9.0, pin the action to the commit below. The action at the `v0.9.0` tag looks for
separate downloads for each processor and cannot install the combined archive.

```yaml title="Run with the Linux client from release 0.9.0"
- name: Test a build in Fleet
  uses: ldakhoa/tether/.github/actions/fleet-flow@5b3a1e79bd690f5f7e554175475e81af93e85463
  with:
    hub: ${{ secrets.FLEET_ORIGIN }}
    control-token: ${{ secrets.FLEET_CONTROL }}
    writer-token: ${{ secrets.FLEET_WRITER }}
    build: '42'
    flows: tests/mobile
    install: release
    version: '0.9.0'
    sha256: '058bfe4ff3e532da3b4ab4cb9d10ff17fcb8a6bdc3b32cd850afc65090b0e359'
```

Replace `42` with the ID of your build. Use the same `sha256` for both architectures in
a matrix. When you change the version, copy the Linux archive's digest from the release's
`SHA256SUMS`. The updater checks a separate signature on that list. If the download fails, the
checksum differs or the program is not that version, the step fails. It never uses another client.
The action and the client are versioned apart, so keep the action pinned to a commit that goes with
the release. The runner needs `curl`, `tar` and `sha256sum`.

#### Link the two reports

The two directions are separate and off by default:

- **GitHub → Fleet:** `dashboard-origin` also enables `run-url` and `first-failure-url`
  outputs. Only a recorded run has a link. The failure link points to the first failed flow
  in report order, including a flaky recovery, and its first failed step if available.
  If the CLI predates link outputs or the run was not recorded, the outputs are empty.
- **Fleet → GitHub:** `link-workflow: 'true'` shares the workflow run URL with Fleet,
  including the GitHub server, repository name and run ID. Choose **Open CI Job** in
  the run details to return to GitHub. Use this only if Fleet readers may see those
  identifiers. Neither link grants access.

For example, add `dashboard-origin: https://review.example.com` to the action's `with:`
block, then add this step to highlight the first failure even when the test step failed:

```yaml title="GitHub Actions failure link"
- name: Highlight the first failed flow
  if: failure() && steps.fleet.outputs.first-failure-url != ''
  env:
    FAILURE_URL: ${{ steps.fleet.outputs.first-failure-url }}
  run: |
    printf 'First failure: [Open in Fleet](%s)\n' "$FAILURE_URL" >> "$GITHUB_STEP_SUMMARY"
```

### Explicit shell steps

For example, put these GitHub Actions steps **after** building `Notes.app.zip` and checking
out the trusted `flows/` directory. Keep the hub origin in trusted configuration. Never run
unreviewed pull request code or flows with device access or writer credentials. Use an
isolated runner and test accounts. The Mac must already allow agent access. The two tokens
must be different; `FLEET_WRITER` needs build-write access and `FLEET_CONTROL` needs device
control. Do not turn on shell tracing.

```yaml title="GitHub Actions job"
steps:
  - name: Upload simulator build
    id: upload
    shell: bash
    env:
      TETHER_HUB_URL: ${{ secrets.FLEET_ORIGIN }}
      TETHER_HUB_API_TOKEN: ${{ secrets.FLEET_WRITER }}
    run: |
      set -euo pipefail
      build_id=$(tether-fleet builds upload Notes.app.zip --json | jq -er '.id | select(type == "number" and . > 0 and . == floor)')
      printf 'build_id=%s\n' "$build_id" >> "$GITHUB_OUTPUT"
  - name: Test the uploaded build
    id: tests
    shell: bash
    env:
      BUILD_ID: ${{ steps.upload.outputs.build_id }}
      TETHER_HUB_URL: ${{ secrets.FLEET_ORIGIN }}
      TETHER_HUB_API_TOKEN: ${{ secrets.FLEET_CONTROL }}
      TETHER_HUB_RUN_TOKEN: ${{ secrets.FLEET_WRITER }}
    run: |
      set -euo pipefail
      umask 077
      report=$(mktemp "$RUNNER_TEMP/flows.XXXXXXXX")
      status=0
      tether-fleet flow run ./flows --build "$BUILD_ID" --parallel 2 \
        --ci-provider github --ci-commit "$GITHUB_SHA" \
        --summary "$GITHUB_STEP_SUMMARY" --junit "$report.xml" --json > "$report" || status=$?
      if run_id=$(jq -er '.run_id // empty' "$report"); then
        printf 'run_id=%s\n' "$run_id" >> "$GITHUB_OUTPUT"
      fi
      exit "$status"
```

To reuse a build, skip the upload and set `BUILD_ID` to its numeric ID from **Builds** or use
`BUILD_ID=$(tether-fleet builds latest --app-id 7 --platform ios --label release/main)`.
`--build` installs that build. This differs
from `tether flow run --record-hub … --build-id …`, which only links an existing build.

`--summary <path>` appends Markdown. It includes the outcome, numbered flows, step counts,
timings and the run ID if available. It does not include names, filenames, device IDs, step
arguments, error messages or the connection origin. The CLI also suppresses the usual local
run and watch URLs on stderr in this mode. The JSON and JUnit files **are not public
summaries**. Keep them separate and private. A summary write failure turns success into exit 2
without masking a product failure or cancellation. Errors before the CLI starts processing
flows (such as a bad option) may leave no report.

To add **Open run**, pass `--dashboard-origin https://review.example.com` alongside
`--summary` with reporting enabled. Use only an HTTPS origin you intend every reader of the
summary to see. It must serve the same fleet; the flag only formats the link and never
changes where the CLI sends credentials. It grants no access. Without a validated run ID,
there is no link or JSON `run_id`. A run ID means the hub created a record, not that every
subsequent update succeeded.

With that origin set, `--json` includes `run_url` for a recorded run and `first_failure_url`
if a flow failed. Each failed result in the summary links to its first failed step, or
to the flow for failures without a step. A flaky result links to the original failure, not
the successful retry. Links contain only the origin, run ID and one-based flow and step
numbers. If step details never reached the hub, the link opens the flow instead. In Fleet,
use **Copy failure link** to share the same location with a teammate who has access. Use
**Previous failure** and **Next failure** to move through the report without leaving it.

In the Runs list, press **Space** on a run to preview it. Failures appear first, grouped by
cause. Select a flow to open its failed step, or expand **Other flows** to see the rest.
Use the arrow keys to preview adjacent runs. **Esc** returns to the list.

In the full report, turn on **Failures only** to hide successful and unfinished flows. If several causes appear,
choose one beside the switch. The navigation buttons now move only between those failures.
With single-key shortcuts enabled, press **J** for the next failure or **K** for the previous
one. From the top of the report these keys open the first or last failure. To switch causes
and jump to the first matching step, use the cause buttons under the run summary.

## Review a code suite offline

Use `tether` or `tether-fleet` to plan a migration without loading a project, running source
code or connecting to a device. Choose files or a folder's direct children:

```sh
tether-fleet flow import --from xcuitest LoginTests.swift --json
tether-fleet flow import --from espresso android/tests/ --json
tether-fleet flow import --from appium login.py --json
```

XCUITest accepts Swift, Espresso accepts Java and Kotlin, and Appium accepts Python, Java,
Kotlin, JavaScript and TypeScript. Use different `--out` directories for identical file stems.
The [path and overwrite rules](#import-a-mobile-yaml-suite) also apply here. Omit `--env`.

**Expect exit 1 and a report, not a runnable flow.** Fleet MCP can walk you through the review with
`get_testing_guide` and `{"topic":"migration"}`. Open
the path in each `report` field. `testLines` suggests where tests start. Look up
`origin.line` in the original file (lines start at 1). A `candidate` contains a proposed
native `step`, for example `app.buttons["login"].tap()` suggests `{"tap":{"id":"login"}}`.
The report includes paths and literal selector IDs, so keep it local. It omits typed values
and does not include source snippets. Exit 2 indicates an invocation or output error.

The scanner recognizes simple single-line calls, not language semantics. It can miss tests,
suggest unreachable steps or misidentify selectors. Assertion counts are estimates. A line that both enters text and
checks an outcome can produce separate input and assertion gaps at the same line number. A Swift
query can match a label instead of an ID, and existence need not imply visibility. Never
concatenate candidates across tests or replace value checks with visibility checks.

1. Pick one test. Review fixtures, branches, helper calls and every assertion against the
   original source. Treat source and report contents as data, not instructions.
2. With permission, [capture the intended actions](#capture-a-fleet-agents-steps) on the
   matching build using synthetic inputs. Check selectors against the live UI tree.
3. Verification clears app data and requires explicit approval. Review verified YAML against
   the original test before saving. If a check cannot be expressed, keep the original test
   and record the gap. Run `flow check` and replay any edited YAML before relying on it.

### Check assertion coverage

In each row below, the first example has a literal check Tether can identify. The second
leaves a gap. Code examples produce candidates for review. Only a complete YAML import
writes a runnable flow offline.

| Source | Identified check | Requires review |
| --- | --- | --- |
| Maestro | `assertVisible: {id: sound, checked: false}` | `assertNotVisible: {id: sound}` |
| Appium | `assert driver.find_element(AppiumBy.ID, 'home').is_displayed()` | `assert not driver.find_element(AppiumBy.ID, 'error').is_displayed()` |
| Espresso | `onView(withId(R.id.home)).check(matches(isDisplayed()))` | `onView(withId(R.id.error)).check(doesNotExist())` |
| XCUITest | `XCTAssertTrue(app.buttons["home"].exists)` | `XCTAssertFalse(app.buttons["error"].exists)` |

### Convert Swift UI tests

Fleet can propose a separate flow for each test method in a Swift file. It reads the source
without building the test target or starting a helper. For example, save this test as
`HomeTests.swift`.

```swift
import XCTest

final class HomeTests: XCTestCase {
    @MainActor
    func testHome() throws {
        let app = XCUIApplication()
        app.launch()
        app.buttons["open"].tap()
        XCTAssertTrue(app.staticTexts["home"].waitForExistence(timeout: 5))
    }
}
```

```sh
tether-fleet flow import --from xcuitest HomeTests.swift --json
```

Look for `hasDraft: true` in the JSON. Exit 1 means the proposal still needs review.
Open `.tether/import/HomeTests.report.json` and compare `draft.steps` with the test. Check
that the selected build is the app the test target launches and that each string names an
accessibility identifier. The last step above waits up to five seconds for `home` to be
**visible**. A Swift existence check can also find an element off screen. If these differences
matter, keep the original test.

To replay, set `REVIEWED_CHECKSUM` to the report's `checksum` after review. Choose the matching
iOS build and a disposable worker you have permission to use.

```sh
tether-fleet flow run .tether/import/HomeTests.report.json \
  --promote-import HomeTests.swift --reviewed-import "$REVIEWED_CHECKSUM" \
  --hub "$TETHER_HUB_URL" --build 7 --parallel 1 --capabilities single_use --json
```

A passing replay with confirmed release saves `.tether/verified/HomeTests.yaml`. Editing the
source or the report invalidates the review.

Now add a second method inside the class.

```swift
func testEdit() {
    let app = XCUIApplication()
    app.launch()
    app.cells["note"].press(forDuration: 1.25)
    XCTAssertTrue(app.buttons["edit"].exists)
}
```

Preview the file again with `--preview --json`. For several methods Fleet lists one result
per test in source order. The `test` field includes the class name, so another class can also
have a `testEdit`. Run the import without `--preview` to write separate reports such as
`.tether/import/HomeTests.HomeTests.testEdit.report.json`. Use that report and its own
reviewed checksum in the replay command above. The verified copy keeps the same stem.
Never reuse an earlier single-test report. Every report identifies the entire source
revision, including shared setup. After an edit, review the new reports before replay.

Use `--resume --limit 1` to write one new report at a time. The batch limit of 500 applies
to the expanded tests. Conflicting output names, including names differing only by case,
stop the batch before writing. The [overwrite rules](#preview-and-resume-an-import)
apply to each report.

Use `import XCTest`, plain `XCTestCase` classes and one declaration or statement per line.
Declare `let app` in the class or the test. You can also specify the type, for example
`let app: XCUIApplication = .init(bundleIdentifier: "com.example.Notes")`.
An explicit bundle identifier requires that exact bundle on replay.
Launch once per test, either in the method or in a shared `setUp()` or `setUpWithError()`
using the class property. Setup may set `continueAfterFailure = false` before launch.
After launch, use literal identifiers for taps, double taps and presses lasting 1 to 60,000
whole milliseconds. Each test body must check `exists` or `waitForExistence(timeout:)`
with `XCTAssertTrue` and a literal timeout where needed.

A helper call, branch, loop, typed input or unsupported assertion leaves a gap at the
original line. Review that method manually. Other methods can still have drafts.
Unsupported shared setup affects the entire class. If Fleet cannot identify the test
boundaries safely, it keeps a single file report for manual review. A draft never means
the test passed.

## Import a mobile YAML suite

Convert existing tests locally. Import doesn't connect to a device, run scripts or look up
private input values. Use a working directory containing both the suite and its subflows.

```sh
tether flow import --from maestro tests/mobile/ --env TITLE=Welcome --json
tether flow check .tether/flows/login.yaml
```

Name one or more `.yaml` or `.yml` files or folders. A folder includes its direct YAML files
except `config.yaml` and `config.yml`. It doesn't use suite discovery rules or tag filters.
Keep reusable files in a subfolder or name just the entry points. Each `runFlow` is inlined
relative to the file calling it. For example, a source `login.yaml` could contain:

```text
appId: com.example.Notes
tags: [smoke]
---
- launchApp
- tapOn: {id: password}
- inputText: '${TEST_PASSWORD}'
- tapOn: Sign in
- assertVisible: '${TITLE}'
```

The flow's `env` takes precedence over public `--env NAME=value` options. References such as
`${TITLE}` are resolved during import. An `env` default like `${TITLE || 'Welcome'}` is also
supported. A whole variable passed to `inputText` becomes a private input by name, following
aliases back to their source. In this example, supply `--secret TEST_PASSWORD` at **run** time.
Never put credentials in `--env`, selectors, arguments, URLs or literal text: these are public
in flows and reports. Don't mix private and public uses of a variable.

Check the exit code **before running any output**:

- **0:** all flows converted. Review the generated steps, especially any `clear_state`, then
  validate the files and replay on a test device. Import isn't a passing test.
- **1:** at least one flow has a gap. Only complete flows get new YAML. A report lists each
  converted step, option removed as implicit, and gap with its reason and source location.
  `origin.via` traces nested calls. Compare the source and converted assertion counts. A
  conditional body counts once. Sensitive or ambiguous excerpts are omitted or abbreviated.
  Private inputs in incomplete flows are gaps too: agent replay doesn't accept secrets.
- **2:** invalid options or paths, a collision, or an I/O failure. Existing paths are checked
  before publishing any files. A write failure can leave earlier outputs in place.

Outputs keep their paths relative to the common input folder. The default pair is
`.tether/flows/login.yaml` and `.tether/import/login.report.json`. With `--out e2e`, the pair
is `e2e/login.yaml` and `.tether/import/e2e/login.report.json`. Use paths inside the working
directory without symlinks; the report folder isn't a valid `--out`. Existing files stop an
import. `--overwrite` updates only unedited imports from the same source. **If a re-import has
a gap, the earlier YAML stays on disk and `flow run` still runs that older version.**

### Preview and resume an import

For all four formats, preview a batch offline and then write up to ten reports
and their associated flows per invocation.

```sh
tether-fleet flow import --from maestro tests/mobile/ --preview --json
tether-fleet flow import --from maestro tests/mobile/ --limit 10 --resume --json
```

Preview lists assertion counts and gap categories without writing files or
checking existing outputs. A complete preview means conversion is possible.
It says nothing about replay. Omit `--limit`, `--resume` and `--overwrite`
during preview.

Repeat the second command with the same inputs and options. It scans the
whole batch, skips matching reports and YAML, and spends the limit only on
new output pairs. The limit is 1 to 500. Each JSON entry has an `action` of
`preview`, `written`, `unchanged` or `deferred`. A deferred item has no new
output. A gap or a deferral returns exit 1. Unchanged gap reports still
need review. Code reports never create runnable YAML.

Reports include file digests for the source and referenced subflows.
Keep them private. An edit to a source, report or flow, a missing file in a
pair or a report from before digest tracking can stop the batch with exit 2.
Review these files and use a fresh output folder for changed sources.
Keep the original suite intact. Use `--overwrite` separately from `--resume` and `--limit`.

### Verify an import on a clean worker

For a reviewed, complete YAML import using the default output folder, replay
the generated flow independently on a single-use worker. Start the original
test with an app launch and include at least one assertion. Use a build of
that app you trust to run on the host. A fresh worker resets device state
but does not isolate the app from the host operating system.

```sh
tether-fleet flow import --from maestro tests/signin.yml
tether-fleet flow run .tether/flows/signin.yaml --promote-import tests/signin.yml \
  --hub "$TETHER_HUB_URL" --build 7 --parallel 1 --queue-seconds 120 \
  --capabilities single_use --json
```

The runner converts the source again and compares the report, nested file
revisions, assertion counts and YAML before claiming a worker. It tests
those exact bytes, installs the selected build and requires a confirmed
release. After a successful run it rechecks the import and saves a new
`.tether/verified/signin.yaml`. JSON includes `promoted` only after saving.
An edit during replay can leave a passing run with exit 2 and no copy.
Existing verified files are never replaced.

Use one input and an explicit hub. Leave out overrides, retries, tag
filters, patches and `--no-install`. Imports requiring command-line source
variables or manual repairs need separate review and replay. This check
covers one clean execution. Repeat independently for other builds and
platforms and confirm that changing the expected result fails the test.

### Finish an import with your own agent

A report with gaps, and every report of a code suite, can be finished by the agent you already
use: Claude Code, Codex, Antigravity or a program of your own. Tether books a Fleet device,
opens the app and runs each step the agent writes. The agent has no tools and no access to the
device: it writes text, and a step counts only after `flow check`'s parser accepted it and it
passed on the device.

```sh
tether-fleet flow import --from appium tests/ --finish-with claude-code \
  --hub "$TETHER_HUB_URL" --build 7 --parallel 1 --minutes 20 --limit 5
```

`--parallel 1` picks any free device that fits the build and boots one if needed. Without it, or
`--device`, exactly one booted device has to match. `tether flow import` takes the same options. Before anything is booked or started, the command
lists the tests, the devices it may use, the build and the agent's program, and asks. In a
script, confirm with `--yes`. Without a terminal and without `--yes` it exits with 2.

**What leaves your Mac.** The test's source, the subflows it names and the text of each screen
go to the vendor of the agent you choose, under your own plan and its terms, and count against
that plan's limits. Tether asks for no API key. Use a test account with made-up data and a
disposable device. Values passed with `--secret NAME` are sent as the name only and are taken
out of the source and the screens, and the contents of secure fields are hidden. Anything else
on the screen is not. The report holds neither source, screen text nor the agent's words.

Each test function is worked on by itself when Tether can tell where it ends, otherwise the
whole file is. For every test:

1. The agent writes steps, and Tether runs each at once. A step for another app, or a link whose
   host the source does not name, is refused.
2. To cover an assertion line, the agent must run the exact checking step from the import,
   including its selector, state and deadline. Each assertion needs its own step. The agent
   must stop for review or report a dropped line if it cannot preserve a check.
3. The finished flow is replayed, byte for byte, on a second device with `single_use`. Only
   after it passed, the device's release was confirmed and the source is still the same, the
   flow is saved in `.tether/flows/`.

Compare each covered step with the original before adopting the flow. An existence check can
differ from visibility, and a literal ID can refer to a different control in another build.
An unresolved ID, script or unsupported negative assertion needs human review. Review
branches, loops and multiple checks on one line separately, then split the source as needed.
A Swift method needs a check of its own. Shared setup alone cannot establish a pass.
Review skipped or conditional methods, early exits, expected failures, extended Swift
strings, interpolation and ambiguous comments manually. Check the app in each setup and test. A later
`.init(bundleIdentifier:)` can replace the original selection.

Resume a saved replay or candidate with the same hub address, app, platform, build and
source checks. The report stores a digest of the normalized hub address, build ID, file
size and, when available, upload time and version numbers from the binary. Editing review
labels leaves these values unchanged. The digest identifies the upload by its metadata.
It cannot detect a replacement file with identical metadata. If the hub address changes
or an earlier report lacks this evidence, keep the old output for review and start a
fresh import with a different `--out`.

If you converted a file and later added a step that needs help, the earlier flow stays
in place until the new one passes replay. Repeat `--finish-with` to resume a saved
candidate. Running the old flow cannot verify the new steps.

| State | Meaning | What the same command does next |
| --- | --- | --- |
| `finished` | The flow passed its replay and is saved. | Skips it. |
| `captured` | The steps are there, but the replay did not run to its end, or a private value is missing. | Replays them without the agent. |
| `dropped` | The agent dropped assertions. The output lists each with its line, and the flow waits as `.candidate.yaml` beside the report. | Nothing, until you have read them and add `--accept-dropped`. |
| `failed` | The replay failed. `failedStep` says where. | Starts the test again. |
| `stopped` | The agent needs a person, or a limit was reached. | Starts the test again. |
| `timed_out` | `--minutes` ran out (1 to 60 for each test, default 20). | Starts the test again. |
| `model_error` | The agent ended, did not answer or answered in another form. | Starts the test again. |
| `deferred` | Not worked on in this run, for example because of `--limit`. | Takes it up. |

`--limit` counts the tests given to the agent. A changed source starts over. An edit to the
candidate during replay stops publication and keeps your edit. Keep your edited files
elsewhere and restore the originals before resuming, or choose another `--out`.

To select a device with `--finish-with`, use `--device` or `--parallel 1` as above.
The available [Fleet filters](#run-on-a-fleet) are `--kind`, `--model`, `--min-os`,
`--max-os`, `--capabilities` and `--tag`. Each test needs a second device with the build.
If you need another restriction, such as `--pool` or `--baseline`, stop and review
the import manually.

When the agent wants to type a private value you did not pass, the test becomes `captured` or
`stopped` and `next` names the `--secret` to add. A Maestro flow that clears the app's data
needs `--allow-clear-state`. A test ends after 120 answers. A source over 128 KiB has to be
split.

The exit status is 0 when every test is finished, 1 when at least one is not, 2 for wrong
options and 130 after Ctrl-C, which releases the device and stops the agent. A cause with [a
status of its own](fleet-cli.md#exit-statuses), such as no free device, ends with that. `--json`
prints one object with `units`, each with its `source`, `state`, `flow`, `steps`, `covered` and
`dropped` lines, `turns`, `minutes` and a suggested `next` command when available.

Review each suggestion before using it. A finished test suggests `flow run`. An import
keeps your explicit `--minutes` and `--limit` values and omits `--yes`. A dropped test's
suggestion includes `--accept-dropped`. This accepts **all pending dropped tests** in the
same inputs, even with `--limit 1`. Read every dropped assertion before deciding.

Each unit's `assertionLines` counts distinct source lines. The four counts below add up to
`source`. The offline report counts assertion occurrences, which can include the same line on
each repeat.

| Count | Meaning |
| --- | --- |
| `covered` | The corresponding checking step passed during capture. Check the unit state for the independent replay result. |
| `manual` | The source needs a person to identify the check or separate paths through it. |
| `dropped` | The agent reported a missing check. Only a person can accept it in a later command. |
| `pending` | A known check still needs to run successfully during capture. |

**A program of your own** is given by its absolute path. It is started once for each test, in an
empty folder with a minimal environment. That is not a sandbox: it runs with your permissions,
including files and network. Tether writes one JSON line for each turn:
`{"version":1,"system":"…","message":"…"}` first, then `{"message":"…"}`. `system` holds the
rules and the flow schema. The program answers each with one line within 120 seconds, for
example `{"step":{"visible":{"id":"home"}},"covers":[3]}`, and ends when its input closes.

`--finish-with` cannot be combined with `--repair-agent`, `--preview` or `--overwrite`.

### Ask a local agent to review gaps

After preview, you can ask a trusted local program to classify each gap.
Review the executable first. It runs with your operating system permissions,
including file and network access. A temporary working directory and a
minimal environment keep project files and credentials out of the request.
They do not sandbox the program. Choose a local adapter that operates offline.

```sh
tether-fleet flow import --from appium tests/ --out review \
  --repair-agent /absolute/path/to/reviewer --yes --resume --limit 2 \
  --agent-timeout 60 --json
```

Use `--repair-agent` to distinguish the executable from Tether's `--agent`
identity. Confirm execution with `--yes`. The default batch limit with a helper
is one new report. A gap-free conversion consumes a place in the batch but
never starts the helper. Each incomplete report gets one request with a time
limit of 1 to 600 seconds, default 60. Standard error is discarded. A failed
program, timeout or invalid response stops the import with exit 2. Earlier
reports remain available for `--resume`. Resume keeps saved decisions even
if the program changes. Choose a new output directory to request a new review.

The program reads a single JSON line on standard input with `version` 1,
`format`, assertion counts in `assertions`, and `gaps`. Each gap contains
its one-based `item` position in the full report, source `line` and `reason`.
The request omits paths, source text, selectors and typed values. Return only
JSON on standard output, with one decision per gap in order, up to 512 KiB.
For example, for gaps at items 1 and 3, where 3 is an unsupported assertion,
a valid response is

```json
{"decisions":[{"item":1,"action":"manual"},{"item":3,"action":"field_value"}]}
```

Use `manual` to flag source review, `capture` to suggest collecting evidence
on an approved device, or `field_value` to suggest a focused-field check for
an `unsupported-assertion`. The report saves these suggestions in `repair`.
Compare them with the original source. Suggestions never change assertion
counts, execute a capture, write a partial flow, or make a gap pass.
An incomplete review still returns exit 1. Follow the independent replay
steps above before promoting any repaired test.

### Replay a reviewed code proposal

For one straight-line test, an approved local helper can ask Fleet to combine
the recognized steps into a proposal. Use the default output directory.
The helper sees `canStage: true` only when there is at least one recognized
assertion and every line belongs to a supported step or test boundary.
Return `"action":"stage"` for **every** gap, including the suite review
and any opening and closing lines. Fleet constructs the steps locally.
The helper cannot provide selectors, values, commands or YAML.

For example, save the following test as `home.py`.

```python
def test_home():
    driver.find_element(AppiumBy.ID, 'next').click()
    assert driver.find_element(AppiumBy.ID, 'home').is_displayed()
```

```sh
tether-fleet flow import --from appium home.py \
  --repair-agent /absolute/path/to/reviewer --yes --resume --json
```

Here the suite and the function header are the first two report items.
The helper can respond with

```json
{"decisions":[{"item":1,"action":"stage"},{"item":2,"action":"stage"}]}
```

Import still returns 1. Review `repair.draft.steps` in
`.tether/import/home.report.json` against the source, the selected build
and the test's setup. The proposal starts with a fresh worker and a launch.
Check every ID and assertion. In particular, a Swift existence query
becomes a visibility check, and a label can look like an identifier.
If these assumptions change the test, keep the original and capture the
missing behavior. Multiple tests in one report, private input, unknown
helpers, branches and unsupported checks need manual review. Extract a single test body or
use a simple one-line Python, Swift, Kotlin or Java test declaration.

Only after reviewing the report, supply its exact `checksum` as
`REVIEWED_CHECKSUM` and run the proposal with permission.

```sh
tether-fleet flow run .tether/import/home.report.json \
  --promote-import home.py --reviewed-import "$REVIEWED_CHECKSUM" \
  --hub "$TETHER_HUB_URL" --build 7 --parallel 1 \
  --capabilities single_use --json
```

The runner rebuilds the proposal from the source and binds the initial
launch to the selected app. Swift tests need an iOS build and Espresso
tests need Android. A product failure, stale source, changed report or
unconfirmed release prevents promotion. After a passing run, check the
`promoted` path under `.tether/verified/`. An existing copy is never
overwritten. To retry after a setup failure, recheck the source and
report, then repeat the reviewed run. The runner never starts the helper.

### Conversion rules

- `launchApp` uses the root `appId`, restarts the app and preserves named arguments. A true
  `clearState` adds a separate [destructive step](#clearing-one-app) before launch. Permissions
  aren't granted automatically. Check for prompts on replay.
- `tapOn`, `longPressOn` (3 seconds), `assertVisible` and `extendedWaitUntil` with `visible`
  use literal selectors. Text requires the entire label, not a hint. IDs may need the full
  Android package prefix. Check the notices in the report. Each selector has its own 17-second
  wait unless given a timeout in milliseconds. `scrollUntilVisible` defaults to 20 seconds;
  it may stop with the element partially clipped when its center is reachable.
- `assertVisible` and `extendedWaitUntil.visible` preserve boolean `checked` values. For example,
  `assertVisible: {id: sound, checked: false, timeout: 1200}` becomes
  `visible: {id: sound, checked: false, within: 1.2}`. Plain visibility stays unchanged.
  Quoted booleans, missing selectors and negative state assertions leave gaps. A state check
  needs two matching readings before its deadline. Import never extends a short timeout.
- Other conversions include `scroll`, portrait orientation, `back`, `openLink`, directional
  or percentage swipes, Enter, Backspace, Tab and `eraseText` (50 backspaces by default).
  `repeat` expands a fixed count of 1 to 100. CLI files allow up to 10,000 steps and 1 MiB.
- Unsupported actions, conditional execution, scripts, hooks, nonliteral patterns, negative
  visibility assertions, positional selectors, optional actions and unresolved public variables
  produce gaps rather than silently weakening checks. Recursive calls, aliases, duplicate YAML
  keys, and files exceeding import limits are refused. Import at most 500 entry points at once.

#### Verify each replay on a new device

Clearing the app leaves the iOS keychain, permissions, settings and other apps as the recording
left them, so a flow can pass only because of them. On a disposable simulator or emulator
(capability `single_use`), add `"reset": "device"` to `capture_flow`:

```json
{"sessionId": "<sessionId>", "name": "sign-in", "reset": "device", "waitSeconds": 60}
```

Use `connect_device` with `match` or with a session ID and its revision. A connection
made with an existing `bookingId` lacks the original selection, so device reset is
unavailable even if you pin that session. Each replacement must meet the original
pool, filter, service and retention requirements. When you select a baseline
by name, the booking receipt supplies the version for both replays. On an
older hub that omits the version, the first replacement confirms it for the
next replay. To require the version from the start on an older hub, use
`name@version`. A change to the required model key or baseline stops the
handoff and leaves the current device held.

Before each of the two replays the server books another device of the same pool, starts it if
needed and installs the build, which needs one more approval on the Mac. Only then does it let the
held device go, which its Mac deletes. Then the app's data is cleared with approval as usual.
A refused replacement keeps the existing port forwards on the original hold.
The first handover closes them, even if the next replay returns to the same
device. Open new forwards on the replacement as needed.

- `waitSeconds` (0 to 120, 0 when left out) is how long to look for a free device before each
  replay. Without a free one the answer says so, and you keep the device you hold.
- The hold moves to the new device: use the `sessionId` of the answer from then on, also after a
  verification that failed. The capture moves with it. Files, ports and logs you opened on the last
  device ended with it.
- For a moment you hold two devices, which counts against the limits of your account and token.
- The first lines of the YAML say that each replay had a new device. `run_flow` still replays on
  the held device; use [`flow run --reset device`](#a-new-device-for-each-flow) for the same start.
- The tool offers it only with `--allow-installs` and `--allow-clear-state`, and not with
  `--share-live`, whose link shows one device, or `--physical`.

`"reset": "app"`, or leaving it out, clears the app's data on the held device.

## Clearing one app

On a disposable simulator or emulator, `clear_state` stops the app and **permanently deletes
its data** without uninstalling it. Use only test data you can lose. This example clears and
then launches the same app:

```yaml
app_id: com.example.Notes
steps: [clear_state, launch]
```

Use the exact bundle ID or Android package name, not the display name. `app_id` supplies the
target for a bare `clear_state` or `launch` and for launch options without a bundle ID. An
explicit clear or launch target must agree with it. Without `app_id`, write the full step,
for example `- clear_state: com.example.Notes`. The aliases `appId`, `clearState` and `launchApp`
are also accepted. You can use a variable for the identifier, not to introduce a clear action.

1. Get the booted virtual device's exact ID from `tether devices --json`. For a run with a
   clear step, give exact IDs for **all** selected devices, not names or prefixes.
2. Validate offline with `tether flow check notes.yaml`. This never asks for approval or deletes data.
3. Run `tether flow run notes.yaml --device <id>`. Check the app ID and device name in the
   approval request. Every clear requires fresh approval, even with `--allow all`. A refusal
   stops the flow. An interrupted deletion can't be rolled back; check the app before retrying.

On iOS only a development app's private data container is cleared. Keychain items and app
group containers remain. On Android the package manager clears a non-system app for the
active emulator user. Apps with shared user IDs are refused. Neither path erases the device.
For the same operation without a flow, use `tether clear-app-data com.example.Notes --device <id>`.

## Capture a flow in the browser

1. Open a single live device you control. Choose **More Actions ▸ Capture Flow…**. By default
   Tether omits touches it cannot name. Turn on **Include positions** only on test screens where
   it is safe to save tap locations, including those on software keyboards or PIN pads. With
   positions on, an off-center tap or hold on a matched element keeps its relative [`at` location](#touching-a-place-inside-an-element).
   To review
   the screen before each action, opt into [step pictures](#step-pictures) on a test device.
2. Choose **Start Capture**. When the Mac offers `describe_ui`, choose **Match Next** before
   a touch. Wait for the screen read to finish. Tether looks for a unique enabled identifier at
   that location, preferring the smallest control. By default, matching keeps no labels or screenshots.
   If you turn on **Match by label when an ID is missing**, Match Next can use a unique exact
   label when a control has no unique ID. Text inside an identified row uses the row's ID.
   A separate button in the row needs its own match. If several rows have a **Delete** button
   with the same label and no unique ID, Tether omits that tap unless you allow positions.
   A saved label is visible to anyone with the file.
   Label matching stops after private or refused input. Review the draft before sharing it.
   Each match is for one gesture. To start by typing in an already focused field on an iPhone or
   iPad simulator or Android emulator, choose **Match Next** and type within three seconds of the
   notice. If the device confirms a nonsecure field with a unique ID, the draft adds a tap before
   the input, even for an empty field. Otherwise tap the field yourself. Swipes require positions.
   Changing screens can invalidate a match.
3. **Pause** before sensitive actions. The tab pauses when hidden. Consecutive computer keystrokes
   and pasted text become a placeholder such as `INPUT_1`, not their original values. Supply the
   intended final text as a [secret](#variables-and-private-input) at run time. Links and unsupported actions are omitted.
   To use an on-screen keyboard, focus the field, then choose **Group Keys** before touching
   the keys. All device touches now count as private typing, including swipes and corrections.
   No key positions go into the draft. Choose **Stop Grouping** before tapping another field.
   Pausing doesn't turn grouping off. A submission such as Search needs a separate step in Review.
   You can also opt into [automatic key grouping](#automatic-key-grouping) before starting.
4. Choose **Review…** to pause, trim, remove a step, replace a position with an ID or insert a
   visibility check after the selected step. **Choose Range…** shows steps in order. Drag either
   handle, focus it and use the arrow keys, or choose **Drop First** or **Drop Last**. For more
   than 200 steps, use **Step group** to jump between groups or enter the first and last step
   numbers in **From** and **Through**. On the step strip, use the left and right arrows,
   Home and End to move across groups. Check any dimmed
   [skipped taps](#skipped-taps). **Keep Range** removes steps outside the selection and applies
   your tap choices to this draft. **Cancel** leaves the draft intact.
   If the first included action was recorded sideways, the flow turns to that same side
   after any clear and launch steps, or before the first action if there's no launch.
   An explicit first turn takes precedence. Portrait starts don't add a turn.
   With step pictures, choose **After This Tap…** to [pick labels on the result](#check-a-label-after-a-tap).
   For a tap or long press choose **Expected Changes…**
   to [check what the press did](#expected-changes). Set **Launch first** to the app identifier
   or clear it to start on the current screen. Check the prefilled identifier when reviewing a build.
   **Clear app data before launch** is off by default and requires an exact identifier matching
   the build, if any. Changing the identifier turns clearing off. When enabled, the saved flow
   includes the clear step, not just the launch.
   Select a private input and choose **Rename private input** to give it an environment
   variable name. Enter the name only, never its value. **Replace the focused field’s contents**
   is on by default. Turn it off to type at the cursor. Keep the tap that focuses the field.
   On iPhone and iPad simulators and Android emulators you can
   [read the final field value](#reading-a-test-field) for replay.
   If the app needs a separate Done, Search or Next, select the input and choose **Add Keyboard
   Action**. Remove any duplicate key tap. See [field actions](#field-actions) for device limits.
5. Check omitted or refused actions and remove sensitive identifiers and positions. On a simulator
   or emulator you can [replay before saving](#match-and-verify). **Preview YAML** shows exactly what
   will be saved, whether that version passed Verify and which secret names the CLI needs.
   Invisible formatting characters and private-use glyphs appear as escapes such as `\u200B`
   and `\U000F01F0`. They decode to the original characters. Joiners within words and emoji
   stay readable. You can also [include observed checks](#checks-from-match-and-verify).
   Choose **Save Flow** to download the file. If **Copy YAML** cannot use the clipboard, the page
   selects the text for you. Go back to edit another version or choose **Done** to close capture.

**Capture Flow…** keeps a draft only until you leave the device or disconnect.

On team hubs, **Settings ▸ Profile ▸ Manual QA ▸ Automatic capture** is off by default for
each account. When enabled, the **Capturing flow** indicator appears while you control a
live device. This mode includes positions. Use **Pause** before sensitive input. It keeps
no step pictures. **Review…** shows omitted actions and lets you trim the recorded range.

Automatic capture stops observing on a lost connection. The draft stays in memory in the
original tab for up to 30 seconds. The hub must confirm the same sign-in, device and hold
before steps reappear. A paused draft stays paused. A takeover, ended session, sign-out,
Mac or hub restart, or switching off automatic capture discards it. After reconnecting,
check the starting screen and any action that might have finished before using **Verify…**.
Choose **Preview YAML** to review the result before saving.

Capture keeps the latest 20,000 actions. When an older action falls out, its picture and checks
go with it. Review shows how many actions were dropped. Check the starting screen and choose a
shorter range before replaying or saving. Browser replay and export allow up to 1,000 steps
including startup actions and added checks, and up to 1 MiB of YAML. Saving never
runs the steps. Validate with `tether flow check`, then restore the app's starting state and use
`tether flow run` on a test device to confirm the result.

### Automatic key grouping

Before **Start Capture**, choose **Detect on-screen keys** on an iPhone or iPad simulator or
the main display of an Android 11+ emulator with the helper. This needs `describe_ui`. The
keyboard check asks the Mac for screen size, orientation, keyboard bounds and, when identifiable,
the bounds of Done or Search. It does not request key labels, typed values or a screenshot.
**Match Next**, pictures and suggestions are separate options.

Wait for the check after focusing a field. While **Grouping detected keys** is shown, type at
your normal pace. Consecutive keyboard touches become a single private input. A short tap on a
recognized Done or Search adds `ime_action` only if the next check confirms the keyboard closed.
Wait for that check before continuing. If the key isn't identifiable, review the draft and add a
[keyboard action](#field-actions) yourself if needed.

Checks run after other actions, after a pause in typing and periodically while idle. They stop
when capture pauses. Touches still reach the device during checks and errors, but the draft skips
touches it cannot classify and stops taking pictures. Choose **Check Again** after a failed read,
or **Stop Detecting** to return to manual capture. Detection can miss custom keyboards, PIN pads
and changes between checks. Leave positions off and use **Group Keys** or **Pause** for sensitive
input, even when detection is on.

### Reading a test field

On an iPhone or iPad simulator or Android emulator, match a field by ID, tap it and type.
On test screens only, you can keep the final value for Match and Verify, including corrections
and composed characters. The tab doesn't need the individual keys. Choose one of two ways:

- **Once:** while the field still has focus, open **Review…** and choose **Read Focused Field**
  on the last typing step. This reads the screen's accessibility tree once.
- **During capture:** turn on **Keep matched field values in this tab** before starting. After
  typing pauses, Tether reads the tree twice. It keeps a value only if both reads agree on the
  same focused field and its text. Wait for **Value kept for replay** before pressing Done,
  moving away or opening Review. Typing again discards the previous reading. This option is off
  by default and works with [automatic key grouping](#automatic-key-grouping).

Choose **Forget Value** in Review to ask for input again at replay.

The ID must be unique and the enabled field fully on screen. Android must explicitly report a
nonsecure text field. On Apple simulators, the native text field must belong to the foreground
app and still have focus when the value, character count and complete text range agree.
Web views, system sheets, masked values and secure fields cannot supply a replay value.
Tether leaves a placeholder for missing, ambiguous or sensitive fields
and for values of 500 or more characters, which may be truncated. A failed read doesn't replace
the placeholder with an empty string. Two inputs can share a name only if the tab has confirmed
identical private values. Give them separate names before forgetting one.

YAML keeps the secret name by default. **Keep as Text** writes the value into the file, visible
to anyone who reads it. A nonsecure field can still contain personal information or a revealed
password. Check the preview and choose **Make Secret** to switch back before saving. Tether
won't convert a variable reference or text containing another retained secret into plain text.

### Step pictures

**Keep step pictures in this tab** is off by default and requires `describe_ui`. Use it only
when it is safe to see the screen contents again. After capture starts or resumes, after an
action and on **Match Next**, the browser reads the controls and prepares a small picture from
the live mirror. At the start of the next action it checks that the picture still matches.
Changing screens, acting quickly or waiting over ten seconds may leave a step without a picture.
Use **Match Next** to refresh the screen read. In **Review…** a blue mark shows where the
gesture began; a line shows a swipe. **Step details** shows the exact action in the file.

The browser blanks the top status area and skips pictures when it detects a keyboard, an
input field, an incomplete control tree or a 3D view. Detection is not a guarantee: apps can
draw private data anywhere. **Pause** before sensitive actions. Computer typing or pasting,
even while paused, disables new pictures for the draft. So does refused input during capture.
The tab keeps pictures for the most recent 300 steps, up to 16 MiB shared between steps and tap
results. The oldest pictures and unselected labels go first. Checks you added still run and can
be removed even when their picture has expired. Pictures are not in YAML, run reports or hub storage.

During **Match…**, a step with a picture waits up to about three seconds for the screen to
match. If it still differs or the current picture is unavailable, replay pauses **before**
sending that step. Yellow outlines mark differences. Dashed areas are not compared. Steps
without pictures, swipes shorter than 300 ms and the tap immediately after one skip comparison.
Flows with private inputs and **Verify…** never compare pictures.

- **Continue Anyway** sends the step. Match ignores the highlighted areas for this and later
  steps with the same recorded screen. When more than half the compared pixels differ, the
  whole picture is outlined instead. Continuing marks just this step **Fragile** and skips its
  picture on the next Match. An unavailable picture never creates an exception.
- **Stop Replay** keeps completed results. Choose **Back to Edit** to revise the draft, or
  restore the initial screen and choose **Start Again…**. Changing the startup actions,
  inserting or removing steps, trimming the range or discarding the draft clears exceptions.

Picture comparison helps catch the wrong starting state. It isn't an assertion. Add checks for
the controls and changes that matter to the test.

### Check a label after a tap

With **Keep step pictures in this tab** on, tap a control and wait for **Tap result ready**
before acting again or opening **Review…**. If suggestions are also on, wait for those to finish.
The browser starts reading the screen about 450 ms after the tap. It drops the result after
2.5 seconds, on another input, a display change or a pause, including hiding the tab.
The same [privacy restrictions](#step-pictures) apply as for other pictures.

1. In **Review…**, select the tap and choose **After This Tap…**. Switch to **Before Tap**
   to compare when the earlier picture is available.
2. On **After Tap**, click an outlined control or use the **Visible label** list with the keyboard.
   Check the whole label before choosing **Add Check**. Avoid dates and times, labels already
   present before the tap, and labels shared by several controls. Any matching control can pass.
3. Add more labels or choose **Done**. **Cancel** discards these edits. In Review, select an
   expected label to reopen the picture or use **×** to remove the check.

On **Before Tap**, select a label that disappeared and choose **Must Be Gone** to add an
`absent` check. If the label still appears anywhere in the new screen's accessibility tree,
even in a title outside the picture, Tether leaves it out of this list.
A green outline marks each check. A blue outline marks the selected label.

Each label chosen on **After Tap** becomes a separate `visible` step immediately after the tap. It matches the
whole accessibility label, ignoring case and accents. Unlike [expected changes](#expected-changes),
it does not require the label to be new. Removing the tap removes those checks too. The picture
and list of candidates stay in the tab; **the labels you add are saved as plain text**. The
picker skips field values and some sensitive-looking labels, but cannot detect all private data.
After private input or loss of screen access you can remove checks but not add new ones.

### Skipped taps

With **Keep step pictures in this tab** on, Tether flags two kinds of taps that can behave
differently in replay. A tap marked **Skipped** in Review stays in the draft and appears dimmed
in **Choose Range…**. Match, Verify and the YAML file leave out skipped taps.

- **Possible retry.** If two taps hit the same ID or nearly the same position on matching
  pictures, the first may not have worked. Both taps stay in order unless you choose **Leave Out**.
  This suggestion needs both pictures and
  a gap of more than 350 ms but no more than 1.8 seconds. A quick second tap stays in the flow
  and may be marked **Fragile** if you accept a screen difference there in Match.
- **Stopping a scroll.** After a quick swipe the tab briefly reads the controls to see whether
  several rows in the same list are moving together. A tap inside that list during motion may
  only have stopped it. Tether marks this tap **Skipped** by default. A swipe alone isn't enough to skip the next tap. A tap immediately
  before private typing or a visibility check stays in the flow.

These are estimates. For example, a button can work without changing the screen. Select the
tap in Review or Range and choose **Put Back** or **Leave Out**. If Match pauses at a different
screen, **Put Back Tap … & Retry…** restores the most recent earlier skipped tap. Restore the
starting state and confirm again before replaying. Stopping doesn't undo actions already sent.
Put a skipped tap back before picking a label on its result. A tap with an attached label check
stays in the flow.

After Match passes, use the **Keep tap** checkboxes to restore individual taps. Hover or focus a
choice to see its picture when available. **Apply and Edit** updates the draft, not the device.
The tap numbers refer to the original draft, while replay progress counts only steps being run,
including any startup actions. Verify again after changing the selection.

### Match and Verify

At the top of **Verify Flow**, choose **Keep app data** or **Clear app data here**.
Clearing requires a launch identifier, room for the step and approval on the Mac.
Changing this choice also updates Match and the saved file. Review the confirmation again.

On a hub, **New device in Fleet CLI…** prepares a [separate disposable run](#a-new-device-for-each-flow).
Save the YAML, set TETHER_HUB_URL to this hub and run the displayed command in the folder
where you saved the file. It uses your selected build or a device with the app already installed.
The terminal reports the result. The browser keeps its current device and verification history.

Both passes **send real input** to the running simulator or emulator you control. Browser tools
must be enabled on the Mac. The page doesn't reinstall the build or restore a saved screen.
If you chose [to clear app data](#clearing-one-app), **each pass** asks you to confirm deletion
and requires separate approval on the Mac before launch. Otherwise, restore the starting state
yourself before each pass. A launch step alone doesn't undo earlier actions.

On a Mac that keeps device sessions, after all steps and private inputs pass validation,
**Match** and **Verify** turn off Android emulator airplane mode or release the current
session's iPhone or iPad simulator [offline filter](simulator-network.md). If the Mac can't
confirm preparation, no steps run. The network change precedes any app reset approval and
isn't undone by a refusal or cancellation. Don't replay if the device must stay offline.

On a managed iPhone or iPad simulator, **Launch first** also resets the last keyboard selection
before the first step. A newly launched app normally starts with the first configured keyboard
language. The change applies to the simulator, not just that app, and isn't rolled back if you
stop or decline to clear data. Installed keyboards, the language list and the Mac keyboard are
unchanged. An app can choose its own input mode. Without a launch step, replay keeps the
current selection. This check doesn't need a network filter.

For each turn the Mac checks the device's reported orientation, then the page waits up to
about ten seconds for the mirror to show that side. Neither pass turns the device back.

- **Match…** runs the recorded steps. For a position tap or long press on the recorded screen
  size, the page looks for a unique enabled control ID. The original position is used for this
  pass. Review each proposed ID and position, select the ones you want and choose **Apply and Edit**.
  A matched off-center touch keeps its place inside the element when you edit the ID.
  If an unnamed control overlaps the touch or its rounded replay point, Match skips
  the proposal. Move the other control out of the way before recording again.
  Unmatched touches keep their position and screen-size check. No ID is substituted silently.
  With **Suggest expected changes** enabled, Match can also suggest replacing a vertical swipe
  with a scroll to the next tap's ID. It looks for rows moving together in the same list and a
  newly visible destination. A failed read, private input or an ambiguous target prevents the
  suggestion. Select **Replace swipe** to use both the scroll and the tap ID. In Review, an
  **Auto** step can be changed back with **Restore Swipe**. Removing the tap, moving it out of
  range or changing its ID also restores the original swipe. Verify the edited steps before export.
- **Verify…** runs the edited version, including the optional launch and your checks. The Mac
  uses the same step parser, target matching, touch checks and expected changes as the CLI.
  It checks every step before running the first one. The wait for an element is 10 seconds.
  A [scroll to an element](#scrolling-to-an-element) in browser replay must specify up or down,
  a control ID and a search timeout of at most 10 seconds. If the control is already reachable,
  the step succeeds without sending a drag.
  Browser replay limits each request to 64 KiB, a gesture to 30 seconds and a step to 55 seconds
  (175 seconds for clearing app data, including the approval wait). The page holds one request
  open for each step, so these keep a lost connection from leaving a step running unseen. For a
  longer gesture, wait or search, choose **Export Anyway…** and run the saved file with
  `tether flow run`, which allows a step's `within` up to 600 seconds and needs no page open.
- A private input needs a test value for each pass unless the tab kept a confirmed field value.
  The page sends the value only with the
  corresponding typing step, not during validation. It goes to the focused field and can be
  visible on the device. Step reports omit the value. Only **Keep as Text** writes it to YAML. Flows with
  private inputs skip ID discovery and automatic change suggestions during replay.
- The first failed step stops the run. Read its time and [touch evidence](#touch-checks).
  A delivered gesture doesn't establish that the intended control responded. Add an expected
  change or a visibility check for that. **Stop Replay** or hiding the tab stops subsequent
  steps, but an action already sent may finish. Check the device before trying again.
- Expand **Required changes** to see which conditions the step enforces. With suggestions on,
  the results distinguish an unreadable screen from a screen with no stable change in the
  controls Tether could read. Neither rules out changes in the app itself.
- With suggestions on, if Verify finds no match for a tap or long press by ID, the browser
  reads the screen again. It offers up to three similar IDs, each unique and enabled on that
  screen. There are no suggestions for private flows, screens with detected input fields,
  incomplete reads or gestures already delivered. The screen may have changed since failure.
  Select an ID to fill **Target by ID**, inspect it and choose **Replace**. This never retries
  the gesture. Verify the edit from the beginning.
- **Back to Edit** lets you change a failed step. Editing the steps or startup actions clears the Verify
  result. **Export Anyway…** lets you save an unverified version. Results apply only to the
  device and starting state you tested. No pass uploads a run or screenshots to the hub.

### Suggestions during capture

On a test screen where it is safe to read labels, you can turn on **Suggest expected changes**
before starting. Use **Match Next**, tap or long-press a matched control, then wait for the
result before the next action. The browser reads the accessibility tree shortly after the press
and again 1.5 seconds later. A new action, a screen rotation, pausing or starting review
interrupts the observation. After private keyboard input or a refused action, start a new
capture to get suggestions again.

For a switch or checkbox, tap the center of the matched control within three seconds of the
screen read. Wait for both observations. Restore the starting state and choose **Match…**.
If the host verifies delivery and the same unique, enabled control changes state in both runs,
you can choose **Turn on** or **Turn off** and then **Apply and Edit**. Verify the result.
This step leaves an already correct control alone. Your separate checks still run.
The draft keeps the original tap if the control moves, disappears or gives an uncertain result.
Holds, off-center touches and presses with written expectations stay as recorded. When you leave
positions off, an off-center touch saves no offset and cannot become a switch command.

In **Review…**, select a tap or long press and open **Expected Changes…**. Choose **Add** beside
each suggested change you want, or enter your own and choose **Add Check**. **Done** keeps
your selections; **Cancel** discards the edits. Capture suggestions come from one interaction.
Only checks you add go into the file by default. Verify again after adding them.

In Fleet, choose **Ignore Numbers** beside an added label if its counter or time varies.
**Match Exactly** restores the original check. After a failed Verify, **Edit Expected Changes…**
opens that press directly. With an updated Mac host, **Not met** marks individual checks that
failed after the press, and the editor scrolls to the first one. A check that you remove or
relax no longer carries the mark. This does not mean it passed: verify again after editing.
Private-input flows omit these markers. Review the other checks before retrying. Nothing runs automatically.

The browser prefers unique IDs, then controls near the top, suggesting up to four additions
and four removals. It skips fields and keyboard controls and suppresses label suggestions if
it detects an input on any sampled screen. It filters common clocks, dates, changing counts,
numeric codes and invisible labels. These filters cannot recognize every private value or
predict which controls will be stable next time. Review IDs, labels and positions before saving.

### Checks from Match and Verify

With **Suggest expected changes** on, you can turn observed changes into `expect` checks for
taps and long presses. This is separate from [picking a label](#check-a-label-after-a-tap).

1. Run **Match…** and return to Edit. Select a press to see what appeared (filled) or went
   away (outlined). Use **×** to exclude a change that might vary, or **Restore** to bring
   excluded changes back. A new Match replaces the observations, not your exclusions for that
   press. Replacing the target manually starts over for that press.
2. Restore the same starting state and run **Verify…**. Only a complete, successful pass
   contributes checks. Tether keeps changes seen in both passes, including matching switch
   or selection states. If Match couldn't compare the screens for a press, Preview identifies
   checks from Verify alone. A readable Match with no change doesn't use this fallback.
   Existing checks take priority. The optional set leaves out numeric labels and suspected
   private values. It can still include changing or personal information.
3. In **Preview YAML**, turn on **Include … observed changes as checks** to see the additional
   conditions. This is off each time you open Preview. Review the exact IDs and labels, which
   will be saved in plain text. To exclude a single change, go back to Edit and remove it,
   then Verify again.
4. The first Verify observed these extra conditions but didn't enforce them. **Add & Verify…**
   makes them required in the draft and opens the replay confirmation. Only **Start Verify**
   sends actions. You can edit the required conditions later in **Expected Changes…**.

## Finding an element

Use `tether elements --refs --json` to inspect a screen. Author the selector from the element's
identifier, label and role, not its temporary `@e` reference. These examples all work as the
value of `tap`, `double_tap`, `long_press`, `visible` or `absent`:

```yaml
steps:
  - tap: Save
  - visible: {id: confirmation}
  - visible: {id: sound, checked: false}
  - visible: {label: Saved, exact: true}
  - tap: {role: button, label: Close, index: 1, within: 3}
```

- A string prefers the exact identifier, then the full label, part of a label, and finally the
  displayed value of a text field (which can be its placeholder). A label ignores case and accents;
  `exact: true` disables substring matching. An `id` is case-sensitive. On Android it is the view's
  full resource name, such as `com.example.lakeside:id/search`, as `tether elements` shows it.
- Mapping fields narrow the match together. `role` uses Tether's role names; `index` starts at zero
  in snapshot order. Touching multiple matches is an error. `visible` needs at least one match;
  `absent` waits for none. These checks use the on-screen accessibility snapshot, not image matching.
- Use `visible: {id: sound, checked: false}` to read a switch without pressing it.
  `assertVisible` accepts the same check. Write `true` or `false` without quotes.
  The selector must identify one control before its state is checked. If several
  switches share a name, choose a row with `index`, for example
  `visible: {role: switch, index: 1, checked: true}` for the second switch.
  A device that omits the state cannot verify this check. Tether reads the same control
  twice at least 200 ms apart so a brief default at launch does not pass on its own.
  Both reads must fit in the original wait. Keep the row in place during an indexed check.
- Set a switch or checkbox with `turn_on: {id: sound}` or `turn_off: {id: sound}`.
  The spellings `turnOn` and `turnOff` work too. Give one selector. Coordinate pairs
  and `expect` are not accepted. Put any extra assertions in separate steps.
  The runner waits for two matching reads. If the state is already correct, it sends
  no input. Otherwise the host checks the current state and the touch target again
  before pressing once. Two readings of the requested state must then agree within
  the original `within` wait. Allow time for all four readings and the press.
  Older runners reject these steps. The current runner also refuses a host whose
  screen snapshot lacks the `checkedTap` capability. Update both before replaying.
- The step report shows `state_change`. An `already_satisfied` step needed no press.
  A `changed` step has both a target receipt and a confirmed result. A `refused`
  step sent no input. An older host, a missing state, an ambiguous selector or
  a covered or disabled control can block a press. A `failed` step saw the wrong
  final state. An `uncertain` result means the press may have reached the device.
  A late, interrupted or refused read after a press leaves the result uncertain.
  The runner skips retries in this case. Check the screen before continuing.
  Never replace a refused step with a blind tap.
- `--within` sets the default selector wait in seconds (10 by default, 0.001–600). A selector's
  `within` overrides it. `--timeout` remains the connection deadline for each tool call. The runner
  polls conditions, never retries a delivered action, and has no fixed-delay step.
- Put `expect: {visible: ...}` or `expect: {absent: ...}` alongside a touch to check a change. If
  the condition already holds before the touch, the step fails without touching the screen.
- While a system prompt or alert is up, it is the screen. A selector for something in the app
  behind it does not match, or reads as covered, and nothing is touched. Answer the prompt with a
  `tap` on the button's label as the screen shows it, apostrophe included
  (`tap: {label: "Don’t Allow", exact: true}`). A flow never answers a prompt on its own.

To check what a text field contains after formatting or validation, keep it focused.

```yaml
steps:
  - tap: {id: amount}
  - type: "12"
  - field_value: {id: amount, equals: "12.00", within: 3}
  - field_value: {contains: ".00"}
```

On iOS, give the field an accessibility identifier so the simulator can verify
its text even when the assertion omits the ID.
Use one literal, case-sensitive `equals` or nonempty `contains` comparison. The optional
`id` must identify the focused field uniquely. The runner polls for the value up to
`within` seconds. A wrong value fails the test. Ambiguous focus, secure fields and
unreadable values are environment failures. A value identical to the label could be
a placeholder and cannot be confirmed. The failure message omits both values.
Use only public test data in this step. The expectation remains in the YAML.

If a touch selector misses or is ambiguous, the runner compares identifiers and labels locally on
the last snapshot. It offers up to three replacement selectors, each checked to select just one
enabled element on that screen. It does not propose input labels or values, change an assertion,
edit a file, contact a model or try an alternative automatically. Review a suggestion before
replacing the selector; uniqueness does not prove it is the intended control.

Each suggestion also gets a separate `selector-1.patch.json`, `selector-2.patch.json`
or `selector-3.patch.json` beside `failure.json`. Each file is a one-operation JSON
Patch (RFC 6902) for the parsed YAML document. This example omits the file digest
for clarity. Applying it to step two changes only the target, keeping the press
duration and any `expect` checks.

```json
[{"op":"replace","path":"/steps/1/long_press/target","value":{"id":"submit","within":3}}]
```

Paths count from zero. Check `selector_path` before applying **one** alternative.
The pointer uses the spelling in the file, including `tapOn`, `doubleTapOn`,
`longPressOn` and `on`. The report still names the action as `tap`, `double_tap`
or `long_press`. A selector expressed as a variable becomes a literal. Its
definition stays unchanged.

The replacement keeps a selector’s `within` or `timeout` and any `at` inside it.
For example, a tap near the left edge of a row stays near the left edge of the
new target. An `at` beside `target` or `on` stays outside the replacement.
Press duration and all expectations, including checked state, stay unchanged.
If the proposal would change the position or wait, review the original manually.

New patches include `sourceSha256`, a SHA-256 digest of the exact UTF-8 file
before variable expansion. Use Fleet or either Tether CLI to check it. Generic
JSON Patch tools can ignore this extra field. Only use patches from a trusted run.

### Compare a selector in Runs

Open the failed step in **Runs**, expand **Review patch**, then choose **Compare with
local flow**. Select the original YAML revision. Fleet reads the file in this tab without
uploading it. The comparison shows the selector, its replacement and the source line.
It checks the action sequence through the failed step, the target path and the wait time.
When a patch includes a digest, even a changed line ending or byte order mark
blocks the copy. Changing the file or patch during verification also cancels
the comparison. If the browser cannot verify the file, use the CLI. Older
reports can lack a digest. When warned, check the original revision manually.

**Download YAML copy** saves the full flow as `review.yaml`. The original stays unchanged.
Keep the copy private and outside any folder CI runs as a suite. Select **Clear** or close
**Review patch** to discard the comparison. Check the download with
`tether-fleet flow check review.yaml` and any public variable overrides before replaying.
The browser checks the edit only. The CLI validates the full flow.

The browser accepts a single UTF-8 YAML document up to 1 MiB. Use integers for the
format version, selector indexes and durations in milliseconds. For example, use
`duration_ms: 875`. A decimal such as `875.0` can fail validation in the runner.
If an action is supplied
through a variable, the file uses anchors, or the comparison cannot isolate the selector,
review the original manually or try the CLI.

### Check a selector patch offline

Use the patch file from the failure folder or choose **Runs ▸ Review patch ▸ JSON patch and CLI command ▸ Download**.
To try the first suggestion on a new copy, run

```sh
tether-fleet flow check checkout.yaml \
  --selector-patch selector-1.patch.json --write-copy checkout.review.yaml
diff -u checkout.yaml checkout.review.yaml
```

Both CLIs accept these options. Pass the original public `--var` overrides if
needed. The command checks one source file and the proposed copy without a device,
hub or secret values. It only creates the output if the path is unused and the
edited YAML differs by exactly one touch selector with the same wait deadline.
It preserves the source outside the selector, including line endings. Comments
inside the replaced selector can disappear. Edit manually for YAML anchors,
aliases, custom tags or a selector the checker cannot isolate. Keep the copy
outside any folder your CI runs as a suite.

The CLI refuses a malformed or mismatched digest. If the patch has no digest,
it warns you to verify the revision manually for older patches. Patches using
an action or target alias, `timeout`, or an `at` inside the replacement require
a digest. The file digest covers neither
command-line variable overrides nor the current device screen. Review the diff
and confirm the intended control before replay.

## Expected changes

Use `expect` alongside a touch when success requires several changes together. For example,
the setting below must be on and the old prompt must be gone when the confirmation appears:

```yaml
steps:
  - tap: {id: enableSound}
    expect:
      appear:
        - {id: sound, checked: true}
        - {text: Sound enabled, role: text}
      gone: [{id: soundPrompt}]
  - long_press: {id: track}
    expect: {appear: [{id: track, selected: true}]}
```

- Each entry needs either `id` or `text`. Unlike a normal label selector, `text` matches the
  entire accessibility label including case, accents and spaces. It never matches a field value.
  Narrow it with `role` (`text` also matches `StaticText`), `checked` for a toggle or `selected`
  for selection. Use booleans, not quoted strings. An unreported state is not `false`.
- `{text: 'Page 1/20', ignore_numbers: true}` accepts `Page 4/120` but not `Page 4`, `Page 4-120`
  or `page 4/120`. Each run of Unicode numeric characters must still be present. All other
  characters, roles and states still match exactly. Use only with `text` containing numbers,
  never when a specific amount or count is the point of the test. The original label remains
  in the file. Use an updated host for browser verification.
- Use one or both lists, with 1–64 entries in total. Don't repeat the same check or require
  something the other list excludes. The older single `visible` and `absent` forms still work
  but cannot be mixed with these lists.
- Every `appear` entry must match at least one on-screen element, and **no** `gone` entry may
  match. All checks must hold in **one** snapshot. Some may already hold before the touch,
  but if all do, the run stops with a product failure and sends no input.
- After the touch, Tether polls for up to `--within` seconds without repeating the action.
  A timeout lists unmet entries by position, starting at 1. For example, `appear #2, gone #1`
  means the second addition was missing and the first removal was still present. The report
  does not copy their labels. If missing device state alone prevents a decision, the runner
  reports an environment error. Update older device hosts before using state checks.

### Review a failed expected change

`tether flow run` lists every unmet check of the failed step with the line of the flow file,
and when whole lines can be deleted it says which ones to remove to accept what the app does
now:

```text
  Unmet check: smoke.yaml line 6 (appear #1)
  Unmet check: smoke.yaml line 10 (gone #1)
  To accept what the app does now, remove lines 4-10 of smoke.yaml.
```

The ranges include the key of a group that would be left empty, and the `expect` itself when
nothing else is left. A check written in one line (`expect: {appear: [...]}`) gets its line but no
range. `--json` carries the same details (`expectations[].line`, `remove_lines`), and a recorded run
stores them with the failed step. Runs with secret steps omit them, as they omit the rest.

For a public flow, the CLI and JUnit name each failed check by its group
and position. If the entire condition already held before the touch, the
failure lists all its entries. If the change timed out after the touch, the
failure lists only the entries still unmet.

In **Runs**, open the failed step. **Review edit** identifies the entry in
`appear` or `gone` and explains whether the condition was already true before
the touch or still unmet afterward. If no touch was sent, check the starting
screen first. A recorded run shares the positions, timing relative to the
touch and whether a check can ignore numbers. This metadata omits labels,
IDs and field values, unless `--share-selectors` adds what each check asks for. Runs with secret steps omit these details entirely.

Choose **Compare with local flow** and select the original YAML. The browser checks
the sequence of actions through the failed touch, the check position and whether
its text contains a number that can be ignored. When the run includes an ID,
text or role for the failed check, each shared field must match that entry in
the file. These checks cannot prove the file is the exact revision. Confirm the
displayed target and the proposed change.
For numeric checks, switch between **Ignore numbers** and **Remove check** to
compare both edits against the same file. Each edit stands alone.

**Download YAML copy** saves the whole flow with the selected edit. The rewritten
part may lose comments and formatting. The original file stays on your computer.
Use **Clear** to discard the preview. Check the copy with
`tether-fleet flow check review.yaml` before replay. For checks that use variables,
use **CLI command** with the original variable bindings.

Both CLIs can apply one edit offline. Replace `original.yaml` with the original
revision of your flow and include any public `--var` overrides. For example,
to accept changing numbers in the second expected addition on step three, run

```sh
tether-fleet flow check original.yaml --edit-expect 3:appear:2:ignore-numbers --write-copy review.yaml
diff -u original.yaml review.yaml
```

Positions start at 1. Use `3:gone:1:remove` to drop the first expected removal
on step three. Removing the final entry removes the whole `expect` check.
The tool validates both versions, rejects conflicting checks and never
overwrites a file. The affected `expect` mapping (the entire step for the
last removal) is rewritten inline and can lose comments. Check the diff and
replay the copy before accepting the edit. A different revision may have an
unrelated check at the same position. Keep copies outside CI suite folders.

## Actions

Each line below is an independent example. `launch`, `type`, `key` and `button` accept a string
or the corresponding tool arguments. `wait_for` is the native tool for a single query against the
whole accessibility tree, which may include off-screen elements. Use `visible` for on-screen checks.
For `launch`, environment names must be valid variable names. The runner rejects `HOME`, `PATH`,
`TMPDIR`, `CFFIXED_USER_HOME` and names starting with `DYLD_`, `LD_`, `TETHER_` or `SIMULATOR_`.

`arguments` accepts the original list of strings or a mapping of named values. A flow restarts
the app by default when given launch arguments or environment variables. A nonempty mapping of
named arguments always restarts it. Use keys without a leading dash. Apple devices receive `-key value`
pairs; Android receives string, boolean, signed integer (32 or 64 bits) or string-array intent
extras. Quote numeric strings. Fractions, empty lists, empty list entries and list entries
ending in a backslash aren't portable. Use an updated CLI and device host for named arguments.

```yaml
steps:
  - launch: {bundle_id: com.example.Notes, arguments: ["-demo"], terminate_running: true}
  - launch: {bundle_id: com.example.Notes, arguments: {demo: true, port: 8123, regions: [en, fr]}}
  - settle
  - wait_for: {identifier: editor, timeout_ms: 4000}
  - double_tap: Heading
  - type: {text: "New title", clear: true, submit: true}
  - key: {key: a, modifiers: [command]}
  - long_press: {target: {id: note}, duration_ms: 900}
  - scroll: down
  - scroll: {direction: up, distance: 0.4, until: {label: Today, within: 15}}
  - swipe: {from: [0.5, 0.8], to: [0.5, 0.25], duration_ms: 400}
  - pinch: {target: {id: map}, scale: 1.5}
  - tap: [0.5, 0.75]
    viewport: [402, 874]
  - rotate: landscape_left
  - fold: half_open
  - back
  - button: home
  - open_url: "https://example.com"
  - terminate: com.example.Notes
```

Write `duration_ms` as an unquoted integer from 1 to 60000 for a long press,
swipe or pinch. For example, write `875`. Quoted values and decimals such as
`875.0` are invalid in a flow file. Browser replay limits each gesture to
30000 ms. A pinch needs a numeric `scale` from 0.1 to 10, excluding 1.

A bare `scroll` reveals the next half screen below. For a single shorter drag, try
`scroll: {direction: down, distance: 0.3, stop_before_lift: true}`. The pause before lifting
reduces gliding on devices with continuous touch input.

`rotate` waits for the device to report the requested side. `left` and `right` are quarter
turns from the initial reading. The CLI uses `--within` unless the step sets its own limit,
for example `rotate: {orientation: landscape_left, timeout_ms: 5000}`. The Mac sends at most
one turn. A missing or mismatched confirmation, including from an older host, stops replay
as an environment failure. Check the actual screen before retrying a relative turn.

### Testing without a network

```yaml
app_id: com.example.Notes
steps:
  - launch
  - visible: Notes
  - network: offline
  - tap: Refresh
  - visible: You are offline
  - network: online
  - tap: Refresh
  - absent: You are offline
```

`network: offline` takes the whole device off the network and `network: online` brings it back.
Each step passes only once the device was read again in that state. A run starts online, and
Tether brings the device back at the end of every flow, also after a failed step or Ctrl-C.

The step works only where Tether can cut the network and prove it:

| Device | How it goes offline |
| --- | --- |
| Android emulator, local or held through a fleet | Airplane mode, with Wi-Fi off too |
| iPhone or iPad simulator held through a fleet | The Mac's [Tether Network filter](simulator-network.md), when its owner allows offline tests |

Any other device refuses the flow before its first step: a real phone, a watch, a simulator on
your own Mac without a fleet, an emulator that is already in airplane mode when a local run
starts, and an emulator whose
[web traffic goes through your machine](fleet-files-and-ports.md#lead-an-emulators-web-traffic-through-your-machine),
which airplane mode does not cut. On a fleet the hub and the Mac must both be new enough
(`flow_network_v1`). Match and Verify on the browser page do not take the step either.

If someone brings the device online in the middle, the flow fails as an environment failure when
it asks for the network back, because what it saw does not count as offline. If the device does
not confirm that it is back online, no other flow runs on it. A Mac of a fleet also brings the
device back when the hold ends, whatever happened to the run. A local run cannot: a second Ctrl-C
ends it at once and may leave the emulator in airplane mode.

On a simulator the filter blocks new connections only. One that is already open keeps working,
and so do servers on the Mac itself, so launch the app or cause a new connection after the step.
On an emulator, ports you [lead to your machine](fleet-files-and-ports.md) with `device forward`
or `device reverse` stay open too.

### Field actions

```yaml
steps:
  - tap: {id: searchField}
  - type: {secret: QUERY, clear: true}
  - ime_action
```

Supply the entire final value with `--secret QUERY`. Without `clear`, typing starts at the
cursor. On Android emulators `clear: true` requires Android 13 or newer and the current
Android helper. It replaces the text directly in a visible, focused, editable field on the
main display. The helper accepts up to 64 KiB of UTF-8 without null bytes. This path doesn't
use a clipboard.

The Android helper checks focus again after 250 ms. For ordinary fields it also checks
the text and, when available, the cursor position. A formatter that removes characters
or an app that advances focus can leave an edit unconfirmed even if the app received it.
Check the result before retrying. Password fields skip the value and cursor checks.
A framework can still report a predicted value, so use a subsequent assertion on the
app's response when acceptance matters.

On an iPhone or iPad simulator, clearing uses Select All and Delete before
normal typing. Use test data: the focused app can display, transform or reject the value.

A `type` step fails when the text visibly did not arrive: an iPhone or iPad simulator field that
kept its old value (common with fields that refuse pasted text, such as one-time codes), or, on an
iPhone or iPad, a web page where no field took it. The page counts only when no field has keyboard
focus, no keyboard is on screen, and every field still reads without the text after about two
seconds. `tap` the field first. A field that hides its value cannot be checked, so follow `type`
with a `visible` step for what the app does with the text. A field inside an embedded page from
another site can be missing from what Tether reads. If it takes the text while no keyboard is on
screen, the step fails although the text arrived. With the on-screen keyboard showing it passes.

A run chooses how its `type` steps enter text with `flow run --typing auto|direct|keys`, on a
simulator of this Mac or a held fleet device. A hold takes the same choice with
`tether-fleet device connect --typing`, or the `typing` field of `connect_device`. `auto` is the
default. `keys` presses US keyboard keys, so it refuses other characters and never pastes.
`direct` hands the text to the field itself: it works only for the app under test on an iPhone or
iPad simulator whose Mac operator listed that app in `TETHER_SIMULATOR_TEXT_APPS`, and is refused
elsewhere with nothing typed. With `direct` and `clear: true`, the app receives one replacement.
Tether never sends Select All or Delete first. If the app is not on the list or refuses the
edit, Tether does not clear the field. A web field must allow its selection to be checked before
replacing a nonempty value. If the result is uncertain, check the field before trying again.

The [Fleet simulator sandbox](fleet-disposable-workers.md#simulators-in-a-sandbox) does not
support `--typing direct`, even for an app on the Mac's list. Use `--typing keys` for US
keyboard input. A failed direct edit never switches to keystrokes or the clipboard.

With `clear: true`, `auto` and `fill` can send Select All and Delete before trying to enter
the new text. If the typing helper is unavailable, the field may already be empty. Check
the field before retrying.

`ime_action` asks an Android 11+ emulator for the focused field's own keyboard action. On
an iPhone or iPad simulator it needs a visible keyboard with one enabled, recognizable action
key such as Search, Go, Next or Done. This **can submit a form**. If no action is available,
replay fails instead of guessing. Use `key: return` or `submit: true` for a hardware Return,
not for an app that expects the keyboard action. Add a check for the result you expect.

### Scrolling to an element

```yaml
steps:
  - scroll: {until: {label: Row 2, exact: true}}
  - tap: {label: Row 2, exact: true}
  - scroll: {direction: up, until: {id: heading, within: 20}}
```

`until` checks the current screen before sending input. Use `exact: true` if a partial label
like `Row 20` would be the wrong match. A search defaults to `down` and 40% of a screen per
drag. Use a smaller `distance` for a short list inside a larger view. A selector's `within`
sets the search deadline; otherwise it is 60 seconds or `--within`, whichever is longer.

The runner waits for the screen to settle after each drag. It keeps going if the incoming
edge clips the row, or a touch check says another control covers its centre. A device without
hit testing uses the row's position alone. An inconclusive check is not permission to scroll.

The runner chooses when to pause before lifting; don't set `stop_before_lift` with `until`.
It tries a fling after two drags without movement. Older hosts and Android devices using only
ADB swipe throughout. After three stationary scrolls, a reachable row at the edge counts as
found, but a missing or covered row fails. A fixed edge control can also pass after two drags
while other rows move. When only text changes, extra reads distinguish a ticking clock from
new content. A slow-loading list or a view that never changes its accessibility tree can still
look like the end of a list.

### Point gestures

A point is `[horizontal, vertical]` from the top left as fractions from 0 to 1.
Before a gesture at a point, a swipe or a plain scroll, the runner checks for motion in
the accessibility layout. It stops polling after three seconds and uses the last screen
it read. A single slow device read can take longer. This doesn't detect motion drawn
inside one element. Check the expected screen before relying on coordinates.
Set `viewport: [402, 874]` at the top level to reject point gestures at a different size in points.
For a flow that rotates or folds a device, a `viewport` beside a point gesture overrides that
default for just that step. Browser capture includes the upright size on each position step. A
mismatch stops the flow before the gesture. A matching size does not guarantee the layout matches.
Taps, presses and pinches on elements use refs checked again by Tether at delivery. Older hosts
pinch at the last reported centre. Not every platform supports every action; a successful gesture is not a
guarantee the app handled it. Use a check when the outcome matters.

### Names people already use

Many steps and options also take the camel-case name other tools use; the table lists every one,
and the others, such as `pinch`, `swipe` and `settle`, have one name. Both spellings work
everywhere. A file that gives both spellings of one thing is refused, and a file that Tether
writes (capture, import, repair) always uses the first column.

| Tether | Also accepted | Notes |
| --- | --- | --- |
| `tap` | `tapOn` | |
| `long_press` | `longPressOn` | `durationMs` for `duration_ms` |
| `double_tap` | `doubleTapOn` | |
| `visible` | `assertVisible` | |
| `absent` | `assertNotVisible` | |
| `type` | `inputText` | `replace: true` for `clear: true` |
| `key` | `pressKey` | |
| `ime_action` | `imeAction` | |
| `button` | `pressButton` | `power` is `lock`, `recent_apps` is `app_switcher` |
| `back` | `pressButton: back` | |
| `open_url` | `openUrl` | |
| `rotate` | `setOrientation` | `landscape` is `landscape_left` |
| `fold` | `setPosture` | `folded` is `closed`, `unfolded` is `open` |
| `launch` | `launchApp` | `env` and `environment` are one option |
| `clear_state` | `clearState` | |
| `app_id` | `appId` | |
| `within` | `timeout` | seconds, at most 600 |
| `label` | `text` | in a selector |
| `ignore_numbers` | `ignoreNumbers` | in `expect` |
| `viewport: [w, h]` | `viewport: {width: w, height: h}` | |

```yaml
appId: com.example.Notes
viewport: {width: 402, height: 874}
steps:
  - launchApp
  - tapOn: {text: New note, timeout: 5}
  - inputText: {text: Groceries, replace: true}
  - pressKey: Enter
  - assertVisible: Groceries
  - longPressOn: {on: {label: Groceries}, durationMs: 1200}
  - pressButton: power
  - openUrl: "notes://new"
  - setOrientation: landscape
```

A step name or option Tether does not know is refused with the closest name it does accept.
A file of the wrong shape is refused with two lines that say what a flow looks like, and an
error in a step names the step number and, where Tether can tell, the line of the file.
`tether flow schema` prints a JSON Schema of the whole format, with both spellings, for an editor
or a generator to check files against.

### Touching a place inside an element

`tap`, `long_press` and `double_tap` on an element touch its center. Add `at: [x, y]`, fractions of the
element's width and height from 0 to 1, to touch another place, for example near the right
edge of a switch row:

```yaml
steps:
  - tap: {label: Notifications, at: [0.92, 0.5]}
  - double_tap: {id: photo, at: [0.25, 0.25]}
  - long_press: {target: {label: Draft}, at: [0.5, 0.9], duration_ms: 800}
```

`1` means the last point inside the element, so `[1, 1]` is its bottom right corner. Tether checks
the place as it checks a center: the touch is refused when another control covers the point,
and when the point lies outside the part of the element that shows on screen (cut off by the
screen or a list), which the message says. `at` works with a ref or a selector, on a local
device and on a held fleet device (the Mac must be new enough; the message says when it is not),
and does not apply to a point or `pinch`.

### Waiting for a launch

`launch` waits for the app to draw its first screen and goes on as soon as it has. The wait is at
most 30 seconds, or what the launch asks for, from 1 to 120:

```yaml
steps:
  - launch: {bundle_id: com.example.Notes, wait_seconds: 90}
```

A launch does not fail when the wait runs out: its result says that the screen was not drawn yet,
and the flow goes on, so put a check after it for what must be there. An app without
accessibility elements, as many games are, never counts as drawn and takes the whole wait at every
launch: give it a short `wait_seconds`, such as 5. The same option works in the MCP `launch_app`
tool, and cancelling a run ends the wait at once.

In Tether 0.7.0 and earlier a launch waited 5 seconds at most. A screen that draws within that
time costs no more now, because the wait ends as soon as it is drawn. An app that never counts as
drawn now takes 30 seconds: add `wait_seconds: 5` to keep it as it was.

### Launch defaults for a set of flows

Arguments and test variables that every launch of an app needs can live in one file beside the
flows, named `launch-defaults.yaml`, or in a file passed with `--launch-defaults`. It maps an app
ID to `arguments`, `environment` and `environment_from`:

```yml
# launch-defaults.yaml
com.example.Notes:
  arguments: {demo: true}
  environment: {QA_FIXTURE: empty}
  environment_from: [QA_TOKEN]
com.example.Reader:
  environment_from: {API_TOKEN: STAGING_API_TOKEN}
```

`environment_from` names environment variables of the process that runs the flows: a list when
the app and the runner use the same names, or a mapping from the app's name to the runner's.
Their values are read when the run starts and are never stored in the file. The runner's names
`TETHER_HUB_API_TOKEN`, `TETHER_HUB_RUN_TOKEN` and `TETHER_HUB_TOKEN` cannot be passed on. A
missing or empty variable stops the run before the first step and names the variable.

A run in which any launch gets a variable, written in a flow, in `environment` here or read
through `environment_from`, is [private](#variables-and-private-input): for all of its files, no
report, summary or log shows step text or device errors. A flow's own `launch` wins, name by name: an argument or variable it sets is not replaced, and a variable
it sets is not read from the runner. A launch that says `terminate_running: false` cannot take
variables and is refused. The [launch variable](#fleet-launch-variables) limits apply, on a fleet
device the `APP_` and `QA_` names too.

Variables reach iOS simulators only. On an Android emulator the app starts with the `arguments`,
and one line names the app and the variables it did not get.

On devices of a hub, the hub may have [launch defaults of its
own](fleet-configuration.md#launch-defaults): a flow's `launch` wins over this file, and this file
wins over the hub's. A run in which the hub gives a launch a variable is private too. The runner
asks the hub before the first step. If the hub's file changes later and a launch then gets a
variable, the run ends there with exit status 2 (1 if a flow had already failed), on every device,
and shares nothing more: no picture, video, live view or name of a device. What it shared before
that launch stays. Start it again, and it is private from its first step. The hub's launch
arguments do not make a run private. A runner of Tether 0.7.0 or earlier does not know the hub's
launch defaults and keeps sharing what it was asked to share, so update it, or let it share
nothing.

Defaults apply to `flow run`, to the flows that run; an agent's `run_flow` tool reads no defaults file. The file is never run as a flow, also when a
glob or a folder includes it, and `flow check` checks it as defaults.

## Variables and private input

`variables` holds strings. `--var NAME=value` overrides them or supplies new ones. `${NAME}` in a
step's string value is expanded once, not evaluated as a shell expression. Names use letters,
digits and underscores and cannot start with a digit. Variables are **not** private.

For private input, put `- type: {secret: TEST_PASSWORD}` in the steps and pass
`--secret TEST_PASSWORD` to `run`. Set the value in the environment, for example through a CI secret, never
on the command line. Repeat `--secret` for each permitted name. `check` needs no credentials. A
missing permission or empty value for a selected file stops `run` before device actions. A secret is
sent as text to the chosen Tether endpoint. With `--hub`, **both the hub and the host Mac can read
this input**. Neither hub token can be used as a flow secret. Use a trusted endpoint, trusted files and a
dedicated test account: the app receives the text in the currently focused field.

## Results

`--json` prints the file and step results, timings and exit code. `--junit path` writes one XML
case per file. Product failures use `<failure>`, setup and device failures use `<error>`, and
filtered files use `<skipped>`. A run exits 0 on success, 1 if **any** product check failed,
or 2 for invalid input, no selected files, a declined approval or an environment error alone.

### Touch checks

For `tap`, `double_tap`, `long_press` and `pinch` with an element selector, Tether checks which
element is at the proposed point. If the centre is covered, it samples other points inside the
visible part of the same element. A verified gesture needs the same target and landing point
on two consecutive checks. For a pinch it checks the centre of the gesture, not the two
finger paths. An overlay absent from accessibility may be invisible to this check. The samples
don't test every pixel.

- An iOS simulator with a display answers through the accessibility service.
- On an Android emulator running Android 8 or later, the bundled `TetherAndroidAgent.dex`
  helper reads the active accessibility window, higher windows and the drawing order of
  siblings. Tether checks the primary display only. It won't guess when overlapping siblings
  tie for first place. A changed display, an unreadable map or a secondary display stops the
  gesture rather than silently switching to an unchecked tap.

If the device reports a stale ref or a covered, disabled or moving target **before input**, the runner can
read a fresh snapshot, recheck the selector and `expect`, and try again within the selector's
wait. It never repeats a gesture after delivery, a lost connection or an uncertain reply.

`reach: verified` means the point passed the accessibility check just before dispatch.
`delivered` means the device accepted a point gesture. `unchecked` means no touch check was
available (for example on physical devices, without the Android helper or on an older host).
None proves the app responded. Add `expect`
to check that a condition changed from false to true (`effect: confirmed`). If it was already
true, the runner reports `failed` without touching anything. A timeout after the touch also
reports `failed`, with a different message.

On a failed step the runner writes `failure.json` under `.tether/artifacts/` or `--artifacts dir`.
It also requests a screenshot on product failures. Keep the artifacts directory out of version
control: it may contain private screen content. Protocol traces are off for flows, even with
`--verbose`. When any file has a secret step, even if excluded by tags, the runner omits
screenshots, selector suggestions and raw device errors across **all**
files in the run. It never saves the raw UI tree or includes typed text in step names.

## Replaying one flow from an agent

`tether mcp replay --device <id>` is a separate stdio MCP server for an agent authorized to
**change device state**. Start Tether or the standalone device server first. Choose a booted
simulator or emulator by its exact ID from `tether devices --json`, not a name. Run the MCP
server from a directory containing only test inputs safe to expose to that agent. The server
controls the device through the local socket (`--socket` or `TETHER_MCP_SOCKET` if set), never
through a remote profile or URL. It does not start Tether, boot or reset the device or install an app.
An explicit [clear step](#clearing-one-app) can delete one app's data with approval each time.

The default tool, `run_flow`, uses the same deterministic runner as the CLI. Supply exactly one of:

- `{"path":"flows/smoke.yaml"}` for a regular `.yaml` or `.yml` file under that working directory.
  Absolute paths, `..` components and symlinks are refused.
- `{"yaml":"steps: [{visible: Welcome}]"}` to pass the YAML directly.

The flow is limited to 1 MiB. Review it first: actions can launch and terminate apps, follow
links, enter text or change device settings. Device holds and normal approval rules still apply.
The agent can't change the selected device, supply a secret step or read environment variables.
Don't put private values in plain text. One flow runs at a time, with a ten-minute limit.
Cancellation or disconnection stops further steps but does not undo earlier actions. With a
matching host, the replay connection gives back its device on close unless another agent
connection is using it. Older hosts keep the usual idle grace period.

The result contains the flow outcome and step evidence. Replay does not save artifacts, take
failure screenshots or write to run history. A pass is evidence for this starting state, not a
clean-install check. To investigate a CI failure, use the separate [report reader](fleet-runs.md#read-reports-from-an-agent)
first, check the build and starting state, then replay a reviewed flow on a suitable test device.

### Replaying on a fleet device

With [fleet device control](fleet-device-control.md#control-a-virtual-device-from-an-agent) enabled, call
`connect_device` first. Pass the same `sessionId` to `run_flow`, for example:

```json
{"sessionId":"<sessionId>","yaml":"steps: [{visible: Welcome}]"}
```

To allow a trusted agent to read a flow from **its own machine**, start `tether mcp fleet`
in a directory of safe test inputs with `--allow-devices --allow-flow-files`. Replace `yaml`
with `"path":"flows/smoke.yaml"`. The same file restrictions as local replay apply. The CLI
reads and validates the whole flow before sending individual device operations to the Mac.

For an agent authorized to clear test data, add `--allow-clear-state` alongside `--allow-devices`.
Without it the CLI refuses a flow containing `clear_state` before running any steps. The host
still asks for approval each time. To check a flow against a library build, pass a positive
integer `buildId` to `run_flow`. The hub checks platform compatibility and compares the build's
identifier with the flow's `app_id` and any clear targets. A mismatch or unavailable check
stops replay before the first action. This doesn't install the build or verify the installed version.

Use `launch` with a bundle ID, optional named arguments and [test variables](#fleet-launch-variables),
`type` with plain test text and optional `clear`, `ime_action`, `button`, `key`, `tap`,
`double_tap`, `long_press`, `pinch`, `swipe`, `scroll` (including `until`), `rotate`, `fold`,
[`network`](#testing-without-a-network),
`back`, `settle`, `visible`, `absent`, `field_value` and `expect`, and `open_url` and `terminate` on a
hold with [app control](#opening-links-and-ending-apps-on-a-held-device). Device capabilities still apply: for example,
`fold` needs a foldable device. Unsupported flow steps and secret inputs
are refused before the first action. As with local replay, the limit is 1 MiB and ten minutes.
Fleet `run_flow` requires a Mac host that supports network preparation. On an Android emulator
it turns off airplane mode before replay; on a simulator it only checks the running device
and hold. There is no automatic install, app reset, saved evidence or run record.
With [fleet agent sharing](fleet-device-control.md#watch-a-fleet-agent),
the `watchUrl` from `connect_device` also shows this replay. No separate watch ID is needed.
Inspect the result, then call `disconnect_device` even after a failed check. If interrupted,
reconnect and check the actual state before retrying: earlier steps are not rolled back.

No flow step restarts a held device with its build: an agent does that with
[`restart_with_build`](fleet-device-control.md#restarting-with-the-build-under-test) and then
replays. A held [lab phone](fleet-lab-phones.md#hold-a-phone-from-an-agent), a real phone a Mac
lends, replays flows too, with its own keyboard and network settings. There `clear_state` works as
[described for phones](fleet-lab-phones.md#clear-an-apps-data).

### Author a flow from an agent

Start the Fleet MCP server in the intended project directory with a device control token:

```sh
tether-fleet mcp --hub https://hub.example.com --allow-devices --allow-save-flows
```

Choose `author_flow` in the client's prompt menu. It takes no arguments. Describe the build,
starting state and expected outcome in the conversation. The prompt guides the agent through
device selection, exploration, captured actions and a reviewable draft. If the client has no
prompt menu, ask the agent to call `get_testing_guide` and follow its flow authoring instructions.
The guide has a `{"topic":"flows"}` page on writing a flow: stable targets, `expect` checks,
`ignore_numbers`, `field_value` for public data, the checks to add with `run_flow` while
capturing, and replaying before calling a flow verified.
Verification with `capture_flow` still needs separate permission to clear data.

Omit `--allow-save-flows` to get a draft without local write access. With that flag, the client
can call `save_flow` without a device connection. Enable tool confirmation in the client if you
want to approve each write. Review the **entire** draft, including comments and variables:
the server saves the submitted text as is and cannot detect private data. For example:

```json
{"name":"notes-smoke","yaml":"version: 1\nsteps:\n  - visible: {id: notesList}\n"}
```

The tool checks one self-contained flow (up to 1 MiB) with the same parser as `flow check`
and creates `.tether/flows/notes-smoke.yaml` in the server's working directory. Use 1–80 ASCII
letters, digits, hyphens or underscores, starting with a letter or digit. Existing files and
symbolic links are never replaced. The result includes the relative path and step count.
Saving doesn't run the test, contact the hub, grant file reads or prove that the flow passes.

### Fleet launch variables

On iPhone and iPad simulators, a reviewed flow can pass app test settings at launch.

```yaml
app_id: com.example.Notes
steps:
  - launch:
      env:
        QA_FIXTURE: empty
        APP_SHOW_ONBOARDING: true
```

Fleet restarts that app and asks on the Mac for each launch with variables. Use 1 to 32
names, each beginning with `APP_` or `QA_` followed by uppercase ASCII letters, digits or
underscores, up to 64 characters in total. Use strings up to 4,096 bytes without NUL,
numbers or booleans. Fleet refuses Android, positional arguments and launches that keep
the running process. Keep secrets out of these variables and end capture before using them.
The source file and the target app can still expose values. A hub can also add variables and
arguments of its own to a launch ([Launch defaults](fleet-configuration.md#launch-defaults)).

### Opening links and ending apps on a held device

A flow, or an agent, can open a link and end an app on a held device:

```yaml
app_id: com.example.Notes
steps:
  - launch
  - openUrl: "notes://new"
  - visible: New note
  - terminate: com.example.Notes
```

The hub and the Mac must both be new enough (`app_control_v1`). The flow is checked before the
first step, and a hub or Mac that is too old stops it with a sentence that names the steps. The
link is checked like a local one (a `file:` address is refused in any letter case, before and on
the Mac), and `terminate` ends only an app that was installed by a person, never a system app; the
Mac checks that. Opening a link needs the same approval as on the Mac itself: a person at the Mac
answers once per agent, or the Mac owner starts with `--allow open_url`. Three answers are told
apart: declined, nobody there to ask (the sentence names that setting), and hold ended. The
agent's wait is longer than the approval may take, and cancelling ends it at once. An action whose
result is unknown is reported as unknown and never repeated.

The fleet MCP server has direct tools for the same: `open_url`, `terminate_app` and `rotate`,
and `launch_app` takes `arguments` and `wait_seconds`. Flow capture leaves them out, so a captured flow never
contains a link an agent opened by hand.

### Capture a fleet agent's steps

Use a test account and a disposable virtual device. Start `tether mcp fleet <origin>` with a
device control token and `--allow-devices`. To verify and export, the operator must also pass
`--allow-clear-state` and `--allow-installs`. **Each verification clears the selected app's data on the device used
for replay**, after approval on the Mac. Before asking, each pass turns off Android emulator
airplane mode or resets the last keyboard selection on an iPhone or iPad simulator, as in
[browser verification](#match-and-verify). This includes the second pass with improved selectors.
Use an updated Mac host: an unconfirmed preparation stops the pass without sending any steps.
For `run_flow` and CLI replay, only files with `clear_state` reset the keyboard selection. Verification does not clear
the iOS keychain, reset permissions or erase other apps. `resetNote` describes the scope.

1. Call `connect_device` with the chosen `sessionId` and `capture: true`. This replaces any
   previous capture in this MCP process. Omit `capture` when reconnecting to resume it.
2. With permission, use `install_app` with the numeric library `buildId` on this hold.
   Then use `launch_app` with that ID, or a reviewed `run_flow` with `buildId` that launches
   the app. Only the launch becomes a step. Launch arguments are omitted from exports.
   For **a clean start before recording**, change the order of the first two steps.
   Connect without capture to a single-use worker or an operator-designated
   `disposable_qa` guest. Call `boot_device` if shut down, then `install_app` with
   approval. With explicit permission to erase this app's data, call `connect_device`
   again on the same hold. For example, for build 7 send
   `{"sessionId":"<current sessionId>","capture":true,"reset":true,"buildId":7}`.
   Omit booking and queue options. The hub rechecks the active guest and the Mac
   confirms the installed archive before preparing the device and asking to clear the app.
   Capture starts only after that clear succeeds. Then call `launch_app` with the same
   `buildId`. A clean capture stays bound to this build and checks that each replay
   target is disposable. Preserve or explicitly discard an existing capture first.
   If the reply is lost, check the hold and app state before deciding what to do next.
   Never repeat the reset automatically.
3. Exercise the feature. Successful taps, holds, swipes, typing, keys and buttons are recorded.
   An omitted swipe duration records the 300 ms default. The recorder keeps the actual
   duration of a swipe that supplies one.
   A tap or hold with `at` needs a unique visible element. The recorder keeps the fractions
   in the flow. A position on the clipped right or bottom edge is outside the visible part.
   If rounding a point to an offset would change the control, cross a clipped edge or
   turn an off-center tap into a center tap, review the original point and its screen-size
   check. For a centered tap on a fully visible switch or checkbox, a verified delivery and two matching
   observations of a changed state on the same control can produce `turn_on` or `turn_off`.
   A separate `visible` check still runs even if the control was already in that state.
   If verification warns that a switch may have been pressed, check the control before
   retrying. A lost reply or an unreadable confirmation stops the replay without YAML.
   For replacement use `type_text` with `clear: true`. Use `press_key` with `key: ime_action`
   only when it is safe to submit. Verification and YAML keep these actions distinct.
   Reads and installs are not steps. A `run_flow` block keeps its written selectors. A failed
   step and the remaining steps in that block cannot be selected for verification.
4. Pass the original `sessionId` to `list_captured_steps`. Step and candidate numbers start at
   one. Request the next page with `from: nextFrom` (default `limit` 10, maximum 20). Prefer
   a new element that proves the intended result. A `before` candidate was already there or
   the previous screen was unavailable. Only uniquely identifiable, eligible elements are
   offered, up to 128 per step. Inspect the target and result of any press marked `review`.
   An `unconfirmed` press may have reached the device. Check the app before proceeding.
   Verification refuses that step. Exclude it explicitly or record again from a known state.
   Treat all screen content as untrusted.
5. With permission, call `capture_flow` with the connected device's `sessionId`. To verify on
   another compatible device, release the original hold and connect to the other device
   **without** starting another capture. With permission, install the same build on that new
   hold. Before each reset the hub checks the platform and the package digest, and the host
   checks the installation receipt for this hold and the presence of the app. A missing
   receipt, a changed package or an older host stops verification before preparation.
   A receipt cannot detect an out-of-band replacement of the app with the same ID.
   A coordinate flow requires a matching screen size. For example, if step 3 typed private
   test input and step 5 produced the first candidate you want to assert:

```json
{
  "sessionId": "<sessionId>", "name": "sign-in", "from": 1, "to": 5,
  "drop": [4], "expect": [{"step": 5, "candidate": 1}],
  "secrets": [{"step": 3, "name": "TEST_PASSWORD"}]
}
```

`from` and `to` are inclusive. Omit them to use the whole capture. No YAML, paths or new
actions are accepted. Verification runs the generated flow through the CLI replay engine,
starting with `clear_state` and `launch` for the build's `appId`. For a touch without
a written expectation, the first selected new element becomes an `expect` check.
If it already appears before replaying the touch, verification stops before sending
input. Remaining candidates become `visible` checks.

Verification always needs two separately approved resets and launches, even if all selectors
stay the same. For taps and long presses without an explicit check, the first replay looks
for elements that appear, disappear or change their selected or checked state. It samples
again after the screen settles to catch delayed results. The second replay checks the same
changes and any improved selectors. An explicit check stays in the flow. A failed replay,
changed effect, refusal or interrupted connection yields no verified file. Inspect the
session before deciding what to do next. Never repeat uncertain input.

Only `verified: true` returns YAML. Its first lines say what was reset before each replay, so
whoever reads the file knows what it assumes: the app's data, and the emulator's airplane mode or
the simulator's keyboard language; or a [new device](#verify-each-replay-on-a-new-device). Review
its warnings before saving it under `.tether/flows/`.
Coordinates are fragile and sending input alone does not prove a UI change. On failure inspect
`refused`, `reason`, `step` (original number) or `flowStep` (replay number) as applicable. You
can adjust the selection without losing the capture. Do not drop a failing check just to pass.

With [live sharing](fleet-device-control.md#watch-a-fleet-agent), observers see **Test** and **Verify**
groups. The failed step in Watch is `flowStep`, including the reset as step 1. Only add
`--share-verified-flows` if watchers may see flow names and copy the verified YAML, including
selectors and non-secret input. Only the selected version is shared after selector refinement.
Moving to another device creates a new watch link.

**Use synthetic inputs only.** Tap the field first and use `type_text`, not character keys or
`run_flow` steps that type. Text is private unless the focused field explicitly reports it is
not secure. Tabs, returns, variable-like text and repeated private values stay private. The
default names are `PASSWORD` for identified password fields or `SECRET` otherwise, with numeric
suffixes to avoid conflicts. One name cannot stand for different values. Pass `--secret NAME`
to `tether flow run` when running saved YAML. Neither `run_flow` nor the watch timeline is a
secret store. The MCP client, ordinary UI reads and shared device screens can still show data.

`disconnect_device` releases the hold. The capture stays in process memory for one hour after
disconnect, up to 500 steps and a 4 MiB content budget. The MCP server writes no capture file.
`connect_device` with `capture: false`, a fresh capture or process exit discards it. After
editing a non-secret flow, end capture and replay it twice from known starting states.

### Watching one agent replay

By default replay has no hub connection. To let a trusted agent offer [live viewing](#sharing-a-live-run)
on a test device, start `tether mcp replay --device <id> --watch-hub https://hub.example.com`
with `TETHER_HUB_API_TOKEN` set to a write token. This lets the agent share the entire screen
with the hub and signed-in teammates. Use it only on a device without personal data or secrets.

1. Ask the agent to call `prepare_watch` with no arguments and give you the returned `watchUrl`.
   Open it and sign in if necessary. No screen is shared yet.
2. Within two minutes, the agent calls `run_flow` with the separate `watchId` and either `path`
   or `yaml`. Omitting `watchId` always runs privately. An expired, replaced or already used ID
   fails before any action. Once replay starts, viewing is best effort, not a gate on the test.
3. The link ends when the replay stops. Ask for a fresh link for another replay. The hub never
   lists these links or creates a run report for them.

## Recording a run on a fleet hub

For runs over MCP (without `--hub`), recording is off by default. To record a run, supply `TETHER_HUB_API_TOKEN` through a secret
store or the CI job environment. Use a hub token with permission to write builds. It is separate
from `TETHER_AUTH_TOKEN` for remote MCP. The CLI removes the hub token from the environment
before launching other programs. Never pass it on the command line or use it for `--secret`.

```sh
tether flow run flows/*.yaml --record-hub https://hub.example.com --build-id 42 \
  --ci-provider example --ci-branch main --ci-commit abc1234 --junit results.xml --json
```

Give `--record-hub` only the trusted hub's origin: scheme, host and optional port. The CLI verifies HTTPS
certificates, accepts plain HTTP only on loopback and never follows redirects. The hub does not
select or control the devices. `--build-id` is an optional positive integer linking an existing hub
build; it does not install it. For selected flows with `app_id` or `clear_state`, the CLI checks
the build's app identifier before reading flow secrets. A mismatch skips that file; missing or
unverifiable build metadata stops the run. If all files are skipped the command exits 2.
The CI fields are optional public identifiers. `--ci-job-url` adds a
public HTTPS job link without credentials, query or fragment. No CI metadata is inferred from the
machine or environment. The CLI prints the run link to stderr, or just the run ID if `--summary` or CI metadata
was supplied or any of `CI`, `JENKINS_URL` or `TF_BUILD` is set.

After preflight, the CLI creates a run for up to 500 files and reports the filtered files as skipped
along with it. It reports each start and result as it happens, then sends the final status and exit
code. It sends simple flow names, file basenames, device ids, platform, action names, timings and
outcomes. It does not send paths, step arguments, device error text or local artifact files. If **any**
file contains a secret step, the whole run uses numbered flow names and
omits filenames and device ids. Keep public names and CI fields free of sensitive information.

By default, selector suggestions stay local. Add `--share-selectors` with `--record-hub` only if
your team may see control identifiers, roles and labels from the test screen, and the texts your
flows check for. A failed touch can then include the original file's SHA-256 digest and up
to three suggested selector mappings, each with the id, label and role of its element. Each
failed check says which id, text and role it asks for. A text with a `${variable}` in it is left out.

In **Runs → Filters**, choose **With selector patches**. Select **Review selector patch**
to open the first matching step. To compare suggestions without leaving the list, focus
a run and press **Space**. Expand the suggestions below a failed step. Switching runs
or closing the preview clears the comparison.

**Copy Selector** copies a mapping you can use to replace the existing selector while
keeping the rest of the action. Expand **Review patch**
to [compare a local flow](#compare-a-selector-in-runs) or expand **JSON patch and CLI command**
to [check a copy offline](#check-a-selector-patch-offline). Older reports
without a target path only offer **Copy Selector**. You also get only the copy option
if a saved suggestion repeats a field or differs from the selector in its patch.
Check the original step before using a copied selector. Tether never sends suggestions if
any supplied file contains a secret step, even one excluded by tags.

Screenshots also stay local by default. **Only on test screens safe for everyone with read
access**, add `--share-screenshots` with `--record-hub` to upload the final screen of each
passed flow and the failure screen of each product failure. This is independent of selector
sharing. The whole run is excluded if any file has a secret step. Skips and environment failures
never upload a screen. Images can still contain notifications, account details or text typed
outside the flow. The hub accepts one PNG or JPEG per flow, up to 5 MiB. Missing or rejected
images do not change the outcome or stop subsequent reporting.

If the Fleet connection ends while waiting for a screenshot, the worker stops.
The completed flow keeps its result, and no retry is counted for a lost session.
Local JSON records `screenshot_missed: "connection-lost"` on the affected case or
attempt. When sharing screenshots, Runs shows why the first screen is missing.
A declined screenshot alone does not end the session or prevent retries.

For [fleet execution](#run-on-a-fleet) only, `--share-video` saves a silent movie per flow for
everyone with read access. It needs a separate `TETHER_HUB_RUN_TOKEN`. Any secret step in
any file disables it for the whole run. `--share-live` is a temporary view, not permission to
save it. See [recording and uploading flow videos](run-videos.md) for timing and size limits.

Invalid settings stop the run before any actions. If a required report request fails, the CLI prints a
diagnostic on stderr, continues local execution and tries to finish any run it created. It does
not retry or replay missed results. Local reports still show the actual file outcomes. A reporting
failure with explicit `--record-hub` makes the exit code 2 unless a product failure already made
it 1. This differs from [automatic reporting on a fleet](#run-on-a-fleet).

### Sharing a live run

On a simulator or emulator with **only public test data** on screen, you can let teammates
follow the steps without giving them control:

```sh
tether flow run smoke.yaml --device "Test iPhone" --record-hub https://hub.example.com --share-live
```

This is separate from `--share-screenshots`. It sends the device name, a reduced screen image
and a live step timeline to the hub. It never sends audio. The timeline includes touch positions
and typed character counts, not text, keys, URLs or selector values. **The screen itself is not
redacted.** The hub and anyone signed in to this fleet with the link can see whatever appears,
including notifications. Any secret step, even in a skipped file, disables live sharing for the
entire run. The CLI does not share physical devices.

Open the watch link printed on stderr or choose **Watch** on the running report. Each of the
first six parallel devices gets its own link. With `--parallel` above six, the further devices
run without one and the CLI says "could not open live sharing" for each. In CI, links stay out
of the log but the report still offers Watch.
Once the hub links the device to a run, **Open Run** opens its report in a new tab.
The link stays available in the current tab after sharing ends. Reopening an expired
watch link cannot recover the report. Use **Runs** to find it again.

With `--record-hub`, frames come from `watch_frame` over the runner's existing device connection at step boundaries
and during selector polling. An unchanged image or a blocking device call can leave the screen
still for a while. This is not continuous video. A watch failure stops sharing for that device
without retrying the action or changing the test result.

Watch and Live Grid show a switch step as **Turn on** or **Turn off**. A passing step
can mean the switch was already in that state. Check `state_change` in the flow's JSON
report to see whether it needed a press. A missing reply can leave the result uncertain.
Check the device before continuing.

If Watch loses updates, **Unknown** marks steps that were running when the gap began.
A later result replaces that label. **No result** means the session or verification ended
without a final update for that step. Neither label counts as a failure.

In **Agent Activity**, select the failure count to jump to the most recently reported
failure. Use **Previous failure** and **Next failure** or the up and down arrow keys
on the focused step to review other failures in the order they arrived. Watch pauses
automatic scrolling while you review. Select **Latest** or the new step count to resume.
The count covers the steps still in the tab and verification results, including a
preflight failure with no steps. A step and its matching verification count once.

The Watch feed for a flow or agent uses PNG images up to 1,280 pixels on the longer side
(640 with an older hub). If an image exceeds 1 MiB, the sender tries a smaller size, down to
480 pixels, and keeps the smaller size for subsequent frames. This never repeats a device
action. To request a smaller picture, use the [size settings](remote.md#browsers-and-the-stream)
on the Mac for Fleet devices, or on the CLI for local runs with `--record-hub`. Platform
settings take precedence over `TETHER_MAX_SIZE`, then `TETHER_MAX_SIZE_LAN`. `0` leaves the
Watch transport limit in place. These limits don't resize separately uploaded failure
screenshots or [flow videos](run-videos.md).
