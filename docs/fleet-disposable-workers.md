# Capacity and single-use workers

Limit how many disposable workers run on a Mac, and run a worker that is used once and then
removed. The workers are part of [device control for agents and CI](fleet-device-control.md).

## Limit simultaneous disposable workers

On one Mac, run participating workers under the same dedicated account.
Use local storage with extended attribute support. Create a private
directory and one numbered subdirectory
per simultaneous worker. This example allows two workers.

```sh
pool="$HOME/FleetWorkerPool"
mkdir -m 700 "$pool"
mkdir -m 700 "$pool/1" "$pool/2"
```

Pass `--fleet-worker-pool "$pool"` to each `tether serve` or
`tether hub … --join` worker with `--fleet-emulator` or `--fleet-simulator`.
Give each concurrent daemon its own host token and private state directory.
Use numbers 1 through 16. Gaps are fine. Keep all directories owned by
the worker account, private and free of symlinks. Do not change the pool
while workers are running.

Each generation checks the catalog and private guest state before reserving
a slot. An invalid template, leftover Android home or stale simulator blocks
startup without consuming another slot. The reservation covers provisioning,
warmup and idle time. A full pool refuses startup. Unlike
`--fleet-worker-limit`, which counts successive devices in one process,
this bounds concurrent workers across participating processes. Each
replacement competes for a slot again. This local cap does not reserve
disk space, enforce hub access policy or cover daemons outside the pool.

Keep private JSON logs. Match `pool_reserved`, `provisioned` and `retired`
by `worker_generation` and `pool_slot`. A crash or startup failure after
reservation can leave an empty `.tether-occupied` directory even before
`provisioned`. The marker carries a private extended attribute containing
the generation UUID, slot number and filesystem identities of the state,
slot and marker directories. The daemon verifies the record before warmup,
admission and release. It removes the marker only after confirmed retirement.
Changing or stripping the record prevents normal reuse.

The daemon writes the record in a temporary `.tether-preparing-<UUID>`
directory and publishes it by exclusive rename before creating a guest.
Use a local filesystem with extended attributes and exclusive rename support.
A stopped process may leave a preparation directory. It cannot authorize
a guest or consume a slot. The daemon leaves it untouched.

Startup checks all numbered slots before taking the first free one. If a
published record still identifies this state directory, startup fails even
if no guest files exist yet. Renaming the directory preserves its identity.
Moving the original occupancy marker between numbered slots, or renumbering
a slot within the pool, still blocks that state. Only the original slot
and unchanged record can pass the daemon's release checks.
Keep using the original pool and state directory during recovery. Moving
to another pool, recreating the directory or losing the record can break
that association. Existing occupancy markers still block their own slots.

Use [doctor worker](fleet-cli.md#check-a-host-locally) with
`--pool-slot "$pool/1"` for slot 1 to check both the marker and guest state.
If cleanup is uncertain, stop automatic restarts and keep the slot closed.
Before manual recovery, stop the pool, confirm all daemons have exited,
identify the exact generation and state directory from the logs, and
verify its guest has exited and private storage has been cleaned up.
Use `rmdir` only on the original empty marker for that slot. Never remove
a changed or nonempty marker or delete the pool recursively. If ownership
or cleanup cannot be established, leave it quarantined.

## Disposable workers

**Single-use iOS simulator (experimental).** Use a dedicated macOS account and
an isolated test hub. Without [pool restrictions](fleet-device-control.md#restrict-device-control-by-pool),
any enabled device-control token on the hub can take the first lease.
In Simulator, turn off **Edit → Automatically Sync Pasteboard** before
launch. Keep this setting off for the worker's entire lifetime. The daemon
checks at startup, before boot, before advertising and when opening a session.
While serving a dedicated simulator it also polls about once per second.
A missing, unreadable or unrecognized preference is treated as sync enabled.
Use Simulator's menu or set the preference as a boolean on the dedicated account.
If it detects sync, the daemon disconnects, attempts retirement and exits
with an error without replenishing the worker. Check for confirmed retirement
before restarting. It leaves the Mac preference unchanged. Polling cannot
prevent clipboard exposure between checks or detect every brief change.
Use a dedicated Mac account with sync disabled and no sensitive clipboard
contents.
Unset `TETHER_SIM_DEVICE_SET` and
omit `--device-set`. Choose exact installed identifiers from
`xcrun simctl list devicetypes` and `xcrun simctl list runtimes`.

```sh
# Supply the host credential in TETHER_HUB_TOKEN.
tether serve --hub https://hub.example.com --fleet-agent-access --fleet-agents-only \
  --state-dir "$HOME/Library/Application Support/Tether/ci-worker-1" \
  --fleet-simulator com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-26-3
```

Use a separate private state directory (mode `0700`, owned by the daemon
user) for each dedicated worker. The daemon locks this directory across
all generations and verifies its identity before provisioning each device.
Both dedicated providers use this lock. Existing `FleetAVDs` blocks iOS,
and an existing `FleetDevices` directory, even empty, blocks Android.
Use a fresh directory when changing platforms. Keep developer and
dedicated state separate. Updated developer daemons take a shared lock on their
state directory, so they cannot run there alongside a dedicated worker.
Older daemons do not participate. Stop them before assigning a worker
directory. A lock does not remove data left by previous processes.

The daemon locks the private `FleetDevices` directory under its state directory,
requires an empty simulator set and exposes only the newly created simulator.
Before advertising the worker, the daemon opens both the simulator UUID
directory and its `data` directory without following links. It checks both
identities before admission, boot, session open and deletion. Extra UUID entries, including links and devices hidden from
the runtime inventory, block new access. Fleet can still retire its original
device if its identity is intact. Unexpected entries prevent cleanup confirmation.
After CoreSimulator acknowledges deletion, Fleet waits up to 120 seconds for
macOS to report removal of both original directories, then checks the inventory
and storage again. Allow time for the provider call and final checks as well
when setting a supervisor shutdown deadline. The worker accepts no sessions
during this wait and never resends the delete request. Moving either directory or deleting a replacement cannot
satisfy this check. If confirmation fails, the worker keeps its cleanup
marker and any pool reservation for operator review.

After `simctl bootstatus`, a simulator has 150 seconds in total
to show its first framebuffer and pass the SpringBoard check. Each check
can use up to 120 seconds. For example, if the display takes 50 seconds,
the interface has 100 seconds left. Shared and dedicated simulators have
the same limits. The overall Fleet boot deadline still applies.
A blocked provider call can return late. Fleet rejects a late result.
The SpringBoard check passes once accessibility names the app in front. Some
simulator boots never name one although the home screen is up. Once
accessibility has answered that no app is in front, the check also passes when
something on the screen answers an accessibility hit test.

Existing tool approvals still apply. A single device lease covers one connected
agent or suite. Even a release before boot consumes the worker. A later command
needs a new worker, with a new device ID. Wait for the daemon's retirement message
and successful exit before considering cleanup complete. A runner's release
acknowledgement alone does not establish deletion.

For automated supervision, capture the daemon's `--json` output in a
private log. Each `provisioned` event identifies a fresh `worker_generation`
UUID. Match `warmed` (when present) and `retired` by that field. A
`cleanup_unconfirmed` event means the daemon could not confirm retirement.
Missing terminal events also require inspection, including after process
loss or truncated logs. A failure before provisioning may leave private
storage without a generation event. Check the process exit status and
[worker diagnostics](fleet-cli.md#check-a-host-locally) before restarting.
The UUID only correlates log events and grants no device access.

For either disposable worker, add `--fleet-worker-idle 15m` to retire an unused
device. The timer starts just before connecting to the hub, so offline time counts.
Choose 10 seconds to 24 hours using `s`, `m` or `h`. Without this option the
worker waits indefinitely. The first Mac grant cancels this timer. Refused claims
do not extend it. Active sessions keep their existing expiry and disconnect rules.
Shared hosts reject the option.

Add `--fleet-worker-warm` alongside `--fleet-worker-idle 15m` to boot one
fresh private device **before** advertising it to the hub. This consumes host
capacity even if no job arrives. The daemon verifies that the private inventory
contains only the expected booted device and reports `warmed` with `boot_ms`
before starting the idle timer. This measures boot and inventory checks,
excluding provisioning and hub connection. A failed warmup triggers retirement.
By default the daemon exits after one lease or idle expiry. Leave the flag
off to boot on demand.

**Memory pressure.** A warm worker checks macOS memory pressure every
three seconds while awaiting its first lease. If pressure is critical, it
can withdraw the unused guest early. The worker rechecks its private
device and pressure before it seals admission. A claim that won first
keeps its lease. Shared devices and cold workers are ineligible.

Workers sharing one pool directory retire at most one guest at a time
for pressure. Separate pools and standalone workers decide independently.
A persistent critical reading can retire more guests in sequence. Look
for `worker_pressure` followed by `retired`. Only confirmed retirement
releases the slot. A worker reclaimed before first use exits without
replenishing. Use `JOBS=4 bash Scripts/test-flow-live.sh android-pressure`
to exercise this on a disposable emulator with simulated pressure.

**Bounded replenishment (experimental).** To serve a short sequence of CI jobs,
append `--detached --fleet-worker-warm --fleet-worker-idle 15m --fleet-worker-limit 4`
to a disposable worker command. Choose a total count from 1 to 16 including
the first device. This operator limit bounds sequential provisioning in one
daemon. At most one of its devices is offered at a time. After a claimed
device retires successfully, the daemon disconnects between leases and
provisions a fresh device with a new ID. Expect a gap while it boots.
Wait for a new inventory entry and use its current revision. Never resubmit
an action whose dispatch result is unknown.

An idle expiry or pressure retirement ends the sequence. Errors during provisioning or
retirement also stop the sequence. Check for `retired` before each
`replenishing` event and for successful exit after the last retirement.
Never run a restart loop over unconfirmed cleanup. The host token and
daemon state directory are shared across this sequence. Use a single
trust domain and separate dedicated Mac accounts for unrelated teams.
Host files and services remain outside the disposable device boundary.

For `tether-fleet run` on the same Mac, set `TETHER_SIM_DEVICE_SET` **only in
the runner environment** to the absolute path of `FleetDevices` in the daemon
state directory. Native identity checks then query that set. The child driver
must support custom device sets too. For example, pass
`--set "$TETHER_SIM_DEVICE_SET"` before the `simctl` subcommand and use the
assigned `TETHER_DEVICE_ID`. Tools limited to the default device set may fail.

An updated Tether backend opening a custom set through `--device-set`
or `TETHER_SIM_DEVICE_SET` takes a shared directory lock. Other shared
backends can still open the same developer set. A dedicated worker needs
exclusive access. If a shared backend is still connected, close it before
starting the worker. A leftover cleanup marker also blocks shared access.
This coordination does not restrict Xcode, native drivers or older builds.

Fleet creates a private `.tether-pending` directory inside the set before it
asks CoreSimulator to create a device. Keep both the set and marker private
to the worker account. Replacing the marker with another directory or
granting group or other access blocks retirement. The worker checks the
original marker identity and removes the marker after a successful
delete and an empty inventory check. If the same simulator briefly remains
in the inventory after a successful delete, Fleet checks again after 100,
200 and 400 ms. A missing delete acknowledgement keeps the worker in
quarantine even when the inventory looks empty. Fleet never sends that
deletion a second time. Process exit alone leaves the marker in
place, even if CoreSimulator temporarily lists no devices.

If startup reports leftover devices or unconfirmed cleanup, stop other workers
using that state directory and inspect `xcrun simctl --set "$STATE/FleetDevices" list devices`, where `STATE`
is the configured state directory. Compare the identifier with the creation log.
If the daemon reported a replaced directory, keep the worker offline for
inspection. A matching UUID alone cannot establish ownership after replacement.
Otherwise, verify ownership against the log before shutting down and
deleting that specific disposable UUID in the private set. Check the inventory
again and inspect the directory for unlisted UUID entries. Only after
confirming the set is empty and no provisioning or cleanup
is still in progress, run `rmdir "$STATE/FleetDevices/.tether-pending"` if
present. Keep the worker offline if ownership is uncertain or the marker
is unexpected or nonempty. Fleet never adopts an orphan
from an earlier process. This preview has no automatic crash recovery
or guarantee of isolation from host services and other OS users.

**Single-use Android emulator (experimental).** On a dedicated Mac account
with a separate test hub, choose an installed native system image and a Tether
profile. The example uses the phone profile and API 35 on Apple silicon.
Set `TETHER_HUB_TOKEN` for this worker. Unset `TETHER_SIM_DEVICE_SET`.
Omit `--boot-avd` and `--fleet-simulator`.

```sh
tether serve --hub https://hub.example.com --fleet-agent-access --fleet-agents-only \
  --state-dir "$HOME/Library/Application Support/Tether/android-worker-1" \
  --fleet-emulator phone@system-images/android-35/google_apis/arm64-v8a/
```

The daemon creates a UUID-named AVD in a new `FleetAVDs` directory under
its state directory. Use a separate state directory per worker. A token
authorized for the worker can consume the lease even before boot.
[Restrict access by pool](fleet-device-control.md#restrict-device-control-by-pool). The worker
uses a headless child with snapshots disabled and requires authenticated gRPC.
It checks the child process and listening ports before opening a session.
Agent approvals still apply.

Until the first successful child launch the private AVD must contain only
the generated `config.ini`. The daemon checks both generated files, their
identities and the directory before a claim and immediately before launch.
Unexpected userdata, a changed configuration or a replacement file blocks
use and retirement. Never-launched workers remove only their own generated
files. A launched emulator can write additional files, so retirement clears
its verified private directory after confirming shutdown. If retirement
fails, keep the worker offline and inspect the entire home before recovery.
Never copy a developer AVD or restore a backup into a reserved worker slot.

Upgrade all Tether apps and daemons on the worker Mac. Older shared
backends can discover running guests across AVD homes. Updated shared
backends exclude `Fleet-CI-<UUID>` and `TetherTest-Fleet-CI-<UUID>` from
device lists, direct control and AVD management. A developer AVD with one
of these exact IDs will also be hidden. Use another ID for developer AVDs.
Only the dedicated backend checks ownership of the worker process.
These filters do not isolate the Android SDK, ADB or other software running
under the same account. Keep unrelated users and jobs on separate accounts.

Dedicated workers require an Android Emulator supporting
`-idle-grpc-timeout` (tested with 37.3.10). The daemon requests a 120-second
gRPC idle timeout and sends authenticated status requests every 30 seconds
while it can verify the child. This lets an idle emulator shut itself down
after daemon loss. Other gRPC activity may delay shutdown. An unresponsive
worker can lose its guest even if a native job is still running.
Never use elapsed time as proof of shutdown. Existing developer AVDs
keep their original launch settings.

For a native suite on this Mac, set `ANDROID_AVD_HOME` **in the runner
environment** to the absolute path of `FleetAVDs` inside the daemon state
directory. Run `tether-fleet run` as the same macOS user with the same
Android SDK and platform-tools. Before boot the runner matches the private
AVD name. After boot it checks the local emulator and supplies the assigned
serial in `ANDROID_SERIAL`. Never hardcode a port.

If a lease ends during a cold boot, the Android worker cancels the pending
start and waits for the child to stop. A failed stop or changed AVD identity
blocks reuse. After release, wait for the retirement event and a successful
daemon exit.
To inspect cleanup markers locally, run
[`tether-fleet doctor worker --state-dir "$STATE" --json`](fleet-cli.md#check-a-host-locally)
with the absolute daemon state directory. An active worker can also
have a marker. If `FleetAVDs` already exists, the worker refuses to start. Keep that worker
offline until an operator has verified the creation log, stopped any remaining
owned emulator and inspected the directory. Never point this directory at a
developer AVD. Host clipboard behavior, shared host services and recovery after
a crash still need validation. Use synthetic data only.

Start with `get_testing_guide`, then `list_devices`. Choose a free simulator or emulator and
pass its `sessionId` to `connect_device` and all subsequent device calls. When the list
includes a `revision`, also pass it to `connect_device`. If the hub has seen the device
disappear, its reported identity change or the Mac reconnect, a stale revision prevents
a new claim. List devices again and review the new choice.

To wait for a pinned device, pass its revision and `waitSeconds` (1–300) to MCP
`connect_device`. Omit it for immediate admission. The hub starts with the oldest request
for that device on the current Mac connection. After a queued grant, the
same account's remaining requests move behind other accounts already waiting
for that device. Each account keeps its own request order across tokens.
When the first request expires while a device is free, the next eligible
request can take its turn even if the expired caller has yet to resume.
The hub checks the queue deadline again before sending the request to the
Mac. The budget covers queueing through dispatch. A dispatched request may
still be waiting for the Mac to answer when that budget ends. A different device can proceed.
Each Mac accepts up to 32 queued requests, including up to four per account across all its tokens.
A disconnect cancels the wait. A replacement Mac or changed device requires
new discovery. The Mac still decides ownership and may refuse a grant.
If you revoke the device token while the Mac is preparing the session,
the hub rechecks access when the Mac answers and closes the connection
without forwarding the grant. The Mac may already have taken a hold.
Check its release before requesting another session.

When the caller explicitly accepts interchangeable devices, pass up to three
`alternatives` to MCP `connect_device` alongside the primary `sessionId`,
`revision` and `waitSeconds`. Each entry contains a distinct `sessionId` and
its `revision` from the same discovery. Choose devices that meet the same
platform, build, model, OS, capability and isolation requirements. Omit
alternatives for a pinned request.

The hub validates the entire list against the token's current pool grants
before queueing. It tries the primary first, then candidates in list order.
Only waiting tickets count toward the Mac's queue limits. Unrelated idle
devices remain available. If one Mac's queue or account limit is full,
the hub rechecks that candidate once a second while another candidate
has a waiting ticket. It joins at the back when space opens, using the
original revision and deadline. If every queue is full, the hub refuses
the request immediately. Extra idle probes never join the queue.
The first reservation removes all sibling tickets.
If the chosen device disappears before the hub opens a connection, or a
new load report or full connection queue blocks dispatch, the hub can
still choose an immediately available alternative
from the original list within the remaining wait. It checks the revision again
and respects earlier tickets. This never moves a pinned request.
If the Mac refuses, the connection drops or the outcome is uncertain, the
hub never repeats the claim on a different Mac after dispatch. Use the
**returned** `sessionId` for actions, capture and disconnection. An older
hub cannot serve this request. List devices again after a revision conflict.

One stdio connection holds one device at a time. Hidden devices are still
eligible. A queued boot belongs to the agent that requested it. If the lease
changes while waiting, the Mac refuses the old request. A local command
cannot use another agent's Fleet lease.

Boot a stopped device with
`boot_device`, then use `launch_app` with an installed `bundle_id` (Android package name on
Android). `query_ui_tree` returns accessibility elements and references. Use `tap` with a
`label`, `identifier`, `ref` or `x` and `y` in points; add `holdMs` for a long press. Other
actions are `swipe`, `type_text`, `press_key`, `press_button` and `shutdown_device`.
Use `hide_keyboard` to request dismissal. On an iPhone or iPad simulator you can also focus
a text field and use `toggle_keyboard` to switch the software keyboard on or off. Both tools
take only the held `sessionId` and are omitted from flow capture. Check the keyboard state
after delivery. Repeating a toggle can undo the first action.
When enabled, `screenshot` returns a PNG or, with `format: "jpeg"`, a JPEG (up to 8 MiB).
Check each result on the device. A failed action says why when Tether knows the reason: no element
matches, the element is off screen or under the keyboard, the ref is from an earlier hold, or the
device is off or did not answer in time. It never quotes other text from the screen or the Mac.
Use `run_flow` to [replay a reviewed flow](flows.md#replaying-on-a-fleet-device)
on the held device. Inline YAML is supported by default; reading files on the agent's machine
requires `--allow-flow-files`. The CLI offers [build installation](fleet-device-control.md#installing-from-an-agent)
only when explicitly enabled. To allow reviewed flows to [clear one app's data](flows.md#clearing-one-app),
add `--allow-clear-state` alongside `--allow-devices`. This restricts the CLI, not the token.
The Mac asks for approval on every clear. There is no device-wide reset or general Mac tool access.
For a reusable regression test, [capture an agent's actions](flows.md#capture-a-fleet-agents-steps)
with `connect_device` and `capture: true` before launching a library build. `capture_flow` needs
`--allow-clear-state` and returns YAML only after an approved replay succeeds.

Always call `disconnect_device` when done. The Mac also releases the hold on connection loss,
token revocation or five minutes without a request. While it holds the device, the Mac checks
every three seconds that the hold is still the agent's. A busy Mac, compiling while it serves
devices, keeps the hold while those checks are slow: it ends the hold when a check refuses it,
or when one goes unanswered for up to 20 seconds. A read waits for its check before the screen's
contents leave the Mac. A browser user can take control from an
agent, but agents cannot take over a person's or another agent's device. Normal load, start
and cleanup rules apply: a device started during the session may shut down on release. After
a dropped connection, reconnect explicitly and inspect the screen before retrying any input.

The hub reserves a virtual device while an agent connects and throughout its
connection. One-off HTTP inspections use the same reservation. A second agent,
even with the same token, must wait for release and try again. The device list
reports `busy: true` during this interval, including while the Mac is deciding
whether to grant control. The Mac still checks ownership, permissions and load.
If the Mac reports that the device disappeared or its identity changed, the
hub cancels that device’s agent connection or inspection. A change in boot
state alone keeps the reservation. During explicit release, a retiring
worker may disappear before its acknowledgement arrives. The hub keeps
the slot reserved for that final exchange and accepts no further tools.
Rediscover the device and check the
result of any pending action before proceeding. A replacement with identical
metadata and no reported gap is indistinguishable from the original.
If the Mac reconnects, start a fresh request. Reservations belong to a single
connection and do not survive a hub restart.
