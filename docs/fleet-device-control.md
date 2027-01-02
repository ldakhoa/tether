# Device control for agents and CI

Let agents and CI jobs control virtual devices on the Macs of a [fleet](fleet.md), and limit which
tokens may. For single-use workers and capacity limits, see [Capacity and single-use
workers](fleet-disposable-workers.md).

## Restrict device control by pool

Real phones are lent separately, only from a Mac that enrolled them, with builds, flows and
recordings of their own: see [Lab phones for agents and CI](fleet-lab-phones.md).

By default a device-control token can request any eligible virtual device.
To separate CI and developer credentials, create a regular file named
`device-pools.json` in the hub state directory. Begin with `[]` to deny all
agent access. Set `TETHER_HUB_REQUIRE_DEVICE_POOLS=1` in the hub service
environment so a missing file after a restore prevents startup. Any value,
including an empty string, requires the file.

In **Settings → Tokens**, expand **Token ID for device pools** on each Mac
and device-control token. Each issuer can share their IDs with the operator.
Keep the actual bearer tokens private. Replace the example IDs below.

```json
[
  {"mac":"AAAAAAAAAAAAAAAAAAAAAA","mode":"single_use","tokens":["BBBBBBBBBBBBBBBBBBBBBB"],"max_lease_seconds":3600},
  {"mac":"CCCCCCCCCCCCCCCCCCCCCC","mode":"shared","tokens":["DDDDDDDDDDDDDDDDDDDDDD"]}
]
```

Each row binds one Mac token ID to an exact mode and a list of device-control
token IDs. Repeat a control ID across Macs to form a pool. Use `shared` for
developer hosts, `agents_only` for reusable automation hosts and `single_use`
for disposable workers. The hub trusts the host's reported mode. Use updated
connectors on dedicated hosts. Older hosts without mode reporting count as shared.
A Mac that was added with [`tether hub host add`](fleet-macs.md#adding-macs) or lent with
[`tether lend`](fleet-lend-and-borrow.md) belongs to no account: its row names it by its ID in the
fleet, such as `"studio-mac"`, which `tether hub host list` shows. Remove its row together with
the Mac, because a Mac added later under the same name has that ID again.

A token can also be written as `{"id":"BBBBBBBBBBBBBBBBBBBBBB","max_held":2}` to limit how many
devices it may hold and wait for at once. See
[Two limits without a program](fleet-admission.md#two-limits-without-a-program). To decide on each
claim with a rule of your own, see [Your own rule for who gets a device](fleet-admission.md).

Optionally set `"allow"` on a Mac entry to the lease features its devices may offer:
`"files"`, `"ports"`, `"adb"`, `"commands"`, `"screen"` and `"egress"`. Without it a device offers
what its Mac offers; `[]` offers none. A pool with a list must name `"ports"` to offer ports,
`"commands"` to let jobs [run commands in a disposable emulator](#run-a-command-in-an-emulator),
`"adb"` to let them [use adb on one](fleet-files-and-ports.md#adb-on-a-held-emulator),
`"screen"` to let them [show the live screen](#show-a-held-device-in-your-own-program) and `"egress"`
to let them
[lead its web traffic through their machine](fleet-files-and-ports.md#lead-an-emulators-web-traffic-through-your-machine).
adb and commands can show and record the screen, also where `"screen"` is not allowed.
See
[Files and ports of a held device](fleet-files-and-ports.md).

Optionally set `"limits": {"ports": [8081, "3000-3999"]}` on a Mac entry to name the only ports of a
held device that port rules may use there ([Allow only some
ports](fleet-files-and-ports.md#allow-only-some-ports)).

Optionally set `"downloads": false` on a Mac entry to keep bookings from having that Mac
[install a system it lacks](fleet-macs.md#for-a-booking), also when the hub and the Mac allow it. The
tokens of the entry then get what is installed and nothing else.

One more name is never offered without being in a list: `"baselines"` lets the tokens of the pool
[save the disposable device they hold](fleet-disposable-workers.md#save-the-device-you-hold) for
everyone in the pool. A list with it has to name the others too, such as
`"allow": ["files", "ports", "baselines"]`.

Optionally set `max_lease_seconds` to a positive integer (1–4294967295)
on a Mac entry. Omit it to keep the usual idle and operation timeouts
without an additional lifetime cap. The device API advertises configured
limits as `maxLeaseSeconds`. Choose enough time for boot, setup, the full
suite and release. The selected Mac's budget starts when the hub dispatches
the request to open its circuit. It includes the handshake. Queue time
does not count. Heartbeats, commands and Watch activity cannot extend
the limit. One-shot inspections use the shorter of this cap and their own
timeout. Browser control is separate.

At expiry the hub closes both sides of the agent connection and ends
live Watch. Treat a missing reply as an unknown outcome. Never replay
a dispatched action automatically. Check Mac ownership and cleanup
before trying again. The cap cannot certify guest shutdown or stop an
unrelated command running outside Fleet.

### Name groups of Macs

To let agents ask for "a device of the mobile Macs" instead of one Mac, give groups of Macs a name.
The file is then an object: the rows from above as `pools`, and `names` with the Mac IDs of each
group. A Mac can be in several.

```json
{
  "pools": [
    {"mac":"AAAAAAAAAAAAAAAAAAAAAA","mode":"shared","tokens":["DDDDDDDDDDDDDDDDDDDDDD"]},
    {"mac":"CCCCCCCCCCCCCCCCCCCCCC","mode":"shared","tokens":["DDDDDDDDDDDDDDDDDDDDDD"]}
  ],
  "names": {"mobile": ["AAAAAAAAAAAAAAAAAAAAAA","CCCCCCCCCCCCCCCCCCCCCC"]}
}
```

A name has 1 to 32 letters, digits, dots, hyphens or underscores and lists only Macs that have a
row. It chooses among the Macs a token may use and never lets a token use another one. The tokens of
those Macs see the names as `pools` of a device, and `--pool mobile` keeps the devices of that group.
Bookings take it too. When you name a simulator or emulator with `device connect`, the hub
rechecks the requested pool and channel capabilities before granting the booking. If the Mac
reconnects while the booking waits, it must still offer every requested host capability, such
as `agents_only`. A direct `--physical` claim cannot recheck a pool, a measured model key
or channel capabilities. Keep the named phone if the job requires it. Only when the job
accepts any matching phone can you let a hub that books lab phones choose one by leaving
out `--session` and `--device`.

### Apply a change

An administrator can also change the pools [on the fleet
page](fleet-hub.md#from-the-fleet-page), which says before it saves who gains
and who loses a Mac.

A running hub follows the file within a second or two and replaces all rules at
once. New claims and waiting bookings go by the new rules. Whoever holds a
device keeps it for the time it was granted; a renewal beyond a new, shorter
`max_lease_seconds` is refused. It also keeps what the rules allowed at that time:
taking `ports`, `screen` or anything else out of `allow` closes nothing that is
open, and counts from the next hold on. To end it at once, [end the hold](fleet-hub.md#end-a-hold).
Invalid JSON, duplicate Macs, unknown fields,
symbolic links or files over 64 KiB are refused: the last good rules stay in
force, the hub records `config.failed` with the reason `device-pools-json` and
raises the [alert](fleet-alerts.md) `settings.refused`. Such a file prevents
startup. Omitted credentials, rotated IDs and mode mismatches grant no agent
targets. Check discovery with
each token and confirm that a known out-of-pool session returns HTTP 404.
The same check covers queued requests and screenshot and UI tree inspection.
Existing role, expiry, Mac approval and ownership checks still apply.

This policy governs agent device access. Browser access, team Watch links,
library reads and local processes keep their existing permissions. Use
automation-only hosts to disable browser pairing and local MCP. Back up the
policy with the state directory. Removing the file and unsetting the environment
variable restores unrestricted pool selection after a restart, and not before:
a file that disappears while the hub runs leaves its rules in force.

## Open an Android emulator in the dashboard

On a [Linux or WSL 2 worker](fleet-disposable-workers.md#workers-on-a-linux-machine), offer
`screen` in the workers file and allow it in the device pool. Sign in with an account that
has a device control token for that pool.

1. In **Sessions → My bookings**, choose **Book a device**, the token, Android and the device
   model or saved device. Choose the worker pool and enter `screen` under **Device requirements**
   in **Required capabilities**. A booking with retention `none` cannot share a screen.
2. Review the reservation. When it is ready, choose **Open emulator** within 15 seconds.
   This takes the booking's one connection. Leave the terminal command unused.
3. The device page opens in this tab. Tap, drag, scroll or type on the live screen. Use the
   toolbar for **Back**, **Home**, **Recents** and rotation. To finish, choose **End booking**.
   Leaving the page, signing out or losing access also ends the connection.

Only the signed-in owner can open a dashboard reservation this way. It cannot take over an
agent's connection or a booking handed to someone else. The worker starts the selected emulator
if needed. The hub relays the screen and input without giving the browser a device token.

## Control a virtual device from an agent

Use a trusted hub and a test account. The hub relays unredacted screen contents and input. Your
agent may send them to its model provider. Never type secrets. Turn off **Edit → Automatically
Sync Pasteboard** in Simulator before sharing it. The Mac, the token owner and the operator of
the MCP client each opt in separately:

1. On the Mac, join the fleet and enable **Settings → Remote → Allow Fleet Agents**. This
   requires browser debugging tools and resets when you pause fleet access or quit. For a
   standalone host, add `--fleet-agent-access` to `tether serve --hub <origin>` or
   `tether hub serve --join`. The flag cannot be combined with `--real-devices`.
2. In the hub's **Settings → Tokens**, choose **Device control**.
   This token can read reports, but cannot write builds or run records. Neither view nor
   build-write tokens can control devices. Viewers cannot issue device control tokens.
3. Set `TETHER_HUB_API_TOKEN` in the MCP client's private environment, or
   `TETHER_HUB_API_TOKEN_FILE` to a private file that holds the token, and run
   `tether mcp fleet https://hub.example.com --allow-devices`. Add `--allow-screenshots` only
   if the model may see both live screens and failure images. This flag controls the tools
   offered by the CLI, not what the token itself permits. Add `--allow-files <folder>` to keep
   [files on the held device's Mac](fleet-files-and-ports.md), and `--allow-ports` to connect its
   [`localhost` ports](fleet-files-and-ports.md#the-device_ports-tool) with this machine. For a
   single-use Android emulator, `--allow-adb` offers
   [adb](fleet-files-and-ports.md#adb-on-a-held-emulator) to the tools of this machine.
   `--allow-save-baseline` lets it [keep a disposable device](fleet-disposable-workers.md#save-the-device-you-hold),
   and `--allow-device-changes`, `--allow-logs` and `--allow-guest-commands` let it
   [work inside the device](#work-inside-the-held-device).

**Automation-only Mac.** On a dedicated Mac account, add `--fleet-agents-only`
alongside `--fleet-agent-access` to either standalone command above. Use a separate
state directory and restrict device tokens to trusted automation. The daemon uses
an empty in-memory pairing store, refuses browser pairing and takeover, and leaves
its local MCP socket closed. A person or an agent who runs `tether` or starts the
MCP helper on that Mac is told "This Mac lends its devices to a fleet and takes no
local commands. Ask for a device through `<hub>`.": the command exits 10, an MCP
request is answered with that sentence and `local_use_off` in the error's `data`,
`tether status` reports the state `local_use_off`, and `tether-fleet doctor` says the
same (the check `local_use` in `--json`). Nothing is started beside the host. A Tether that does run on
the Mac, such as the app, answers for itself as before. The note behind this is a
private file beside the socket that holds the hub's origin and nothing else; it
goes with the host, and counts for nothing once its process has ended.
When the Mac advertises automation-only mode,
the hub also denies Web Remote and pairing requests, including administrator
requests. The dashboard shows capacity for automation and excludes this Mac
from manual build testing. A token can still request live watch and approved
tools. A Fleet MCP client holding a cold device can request a boot. The Mac
checks the same lease, load and capacity limits as for a flow and refuses
a busy start immediately. The client must release the hold when done.
The flag does not limit which Fleet device tokens have access, prevent local
OS users or other daemons from operating devices, or reset device data between jobs.
Keep it off when developers need to use Web Remote on this host.

**Disposable worker capacity.** Before creating or booting an iOS or
Android worker, the daemon checks for at least 4 GiB free on its state
volume (`--free-disk` sets another amount) and refuses critical macOS memory pressure
(`--pressure` sets another level). Missing readings also
stop the operation. The Mac repeats this check at the first grant,
including on prebooted workers and with load limits off. At grant the
Mac also rechecks the private storage identity, simulator pasteboard
policy and, for warm Android devices, the emulator process and ports.
Refusal leaves the original idle deadline in effect. A later capacity drop alone does
not revoke an active lease. Cleanup remains available. This is a local safety
floor. Size storage for the actual image, installed apps and concurrent
jobs. The check reserves no space and does not coordinate multiple daemons.

### Hold a device from an agent: discovery, queueing and release

Start with `get_testing_guide`, then ask for a device by its name:
`connect_device` with `{"device": "iPhone 17 Pro", "os": "27.1"}`. It does what
[`tether borrow`](fleet-lend-and-borrow.md) does: a free device at once, else one that a Mac makes,
else a place in line. The device is started when you get it. One call waits `waitSeconds`, up to 45
seconds, which is the default; 0 takes only what is there or can be made now. An answer with
`"held": false` has the `stage`, the `place` in line and a `bookingId`. The same call, or one with only
the `bookingId`, goes on waiting, and the device is held for you if it comes between two calls. The
request leaves the line five minutes after the last call, or when you ask for another device. `match`
beside `device` narrows the choice, and `"create": false` in it keeps Macs from making one. With
`"allowDownload": true` in it and one exact `os`, a Mac may first
[install a system](fleet-macs.md#for-a-booking) that no Mac has: the `stage` is then `installing`, and
`system` names it. It needs a hub with the feature `booking-borrow`, and the download one with
`booking-download`.

Use `{"device":"apple/iphone-17"}` to require that exact model key in the Mac's report or
catalog. A display label alone cannot satisfy a key. A name such as `iPad` matches a family.

For one certain device, call `list_devices`. Choose a free simulator or emulator and
pass its `sessionId` to `connect_device` and all subsequent device calls. When the list
includes a `revision`, also pass it to `connect_device`. If the hub has seen the device
disappear, its reported identity change or the Mac reconnect, a stale revision prevents
a new claim. List devices again and review the new choice.

To let the hub choose, leave `sessionId` out and pass `match` with what the device must be, such as
`{"platform":"ios","osVersion":"26.0","require":"tag=ci","pool":"mobile"}`, and `waitSeconds` to
wait for one. A model that nobody offers may be there later: a Mac can
[learn it from such bookings](fleet-disposable-workers.md#kinds-learned-from-bookings).
The answer names the device it got; use its `sessionId` from then on. `serviceTier`
with `keep` or `except` takes only a device that can run so; call `boot_device` next, which starts it
in that tier and restarts one that runs in another. `label` says what the hold is for in the lists of
bookings. A booking made elsewhere, or [handed over](fleet-cli.md#hand-a-booking-over) with its secret
as the server's token, is attached with `bookingId` alone. `match`, `serviceTier` and `label` need a
hub with the feature `booking-match`.

To wait for a pinned device, pass its revision and `waitSeconds` to MCP
`connect_device`, up to the hub's [longest wait](fleet-configuration.md#how-long-a-request-waits).
Omit it for immediate admission, or for the wait in the device's `queueWaitSeconds` when the hub's
operator set one; 0 never waits. The hub starts with the oldest request
for that device on the current Mac connection. After a queued grant, the
same account's remaining requests move behind other accounts already waiting
for that device. Each account keeps its own request order across tokens.
When the first request expires while a device is free, the next eligible
request can take its turn even if the expired caller has yet to resume.
The hub checks the queue deadline again before sending the request to the
Mac. The budget covers queueing through dispatch. A dispatched request may
still be waiting for the Mac to answer when that budget ends. A different device can proceed.
Each Mac accepts up to 32 queued requests, including up to four per account across all its tokens,
unless the operator changed [the limits the hub sets](#limits-the-hub-sets).
A disconnect cancels the wait. A replacement Mac or changed device requires
new discovery. The Mac still decides ownership and may refuse a grant.
If you revoke the device token while the Mac is preparing the session,
the hub rechecks access when the Mac answers and closes the connection
without forwarding the grant. The Mac may already have taken a hold.
Check its release before requesting another session.

When the caller explicitly accepts interchangeable devices, pass up to 15
`alternatives` to MCP `connect_device` alongside the primary `sessionId`,
`revision` and `waitSeconds`. Each entry contains a distinct `sessionId` and
its `revision` from the same discovery. Choose devices that meet the same
platform, build, model, OS, capability and isolation requirements. Omit
alternatives for a pinned request. More than three alternatives require the
`/api/v1/devices/pool` route. An older hub refuses this request. The runner
never silently drops choices. Each Mac still enforces its per-account limit.

The hub validates the entire list against the token's current pool grants
before queueing. By default it tries the primary first, then candidates in list order, unless the
operator set [`routing`](fleet-configuration.md#how-long-a-request-waits) to `warm`. `routing:
"list"` keeps the order either way, and the answer of `connect_device` says which rule was used.

To let the hub choose a warm worker, add `routing: "warm"` to `connect_device`
with at least one alternative. On the WebSocket pool route put `&routing=warm`
immediately after `wait` and before the first candidate. The hub ranks the whole
list once. It prefers devices without a reservation or pressure block, then
booted devices, lower reported load and Macs without an ongoing boot.
For ties it compares median queue times only if every candidate has five or
more reservations on this token and revision in the last hour. A failed wait
without a reservation contributes no time. Remaining ties keep list order.
A booted device may still contain developer data. Require the appropriate
isolation separately. Older hubs reject this option.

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
Android). `query_ui_tree` returns accessibility elements and references.
Give `tap` one target, either `text`, `label`, `identifier`, `ref`, or `x` and `y` in points.
Add `holdMs` for a long press. For example, pass `"text": "Save"` with the held
`sessionId`. Like a flow, this tries an exact identifier, then a whole label, a label
substring and finally a whole input value. Label and input comparisons ignore case
and accents. An ambiguous or disabled match sends no tap. Inspect the current tree
and choose a unique reference. Never use secrets as selectors.

For a test launch on an iPhone or iPad simulator, pass `environment` with the app ID or
build. For example, use `"environment": {"QA_FIXTURE":"empty"}`. This restarts the app
with fresh Mac approval. [Fleet launch variables](flows.md#fleet-launch-variables)
describe allowed names and values. End capture first. Keep secrets out of the request.

The hub's operator can give an app [launch defaults](fleet-configuration.md#launch-defaults),
such as the address of a staging server. A `launch_app` of that app gets them without naming them,
what you pass wins, and the answer ends with a line that names what the hub added. An app that
gets any is restarted if it runs, so `terminate_running: false` is refused. If such a launch fails,
the answer is a sentence of the hub for that kind of failure, not the Mac's own text.

`launch_app` also takes `arguments` (named strings, numbers or booleans, restarting the app, with the same rules as
a flow's launch) and `wait_seconds` (1 to 120, default 30), how long to wait for the app to draw. It returns as soon
as the app has drawn. `tap` takes `at: [x, y]` beside a selector or `ref` to touch another place than the center
of the element, as fractions of its size from 0 to 1. Capture keeps this location for both taps
and holds. If the recorder cannot identify a unique element and confirm that the location is in
its visible frame, it refuses the offset before sending input.

`open_url` opens a link on the held device, `terminate_app` ends an app a person installed (never a system app)
and `rotate` turns the device to an `orientation`. The Mac must support app control; an older Mac or hub is
refused with a sentence that says so, before anything reaches the device. `open_url` needs the same approval
as on the Mac itself, and a `file:` address is refused. Three answers are told apart: declined, nobody there
(start the Mac with `--allow open_url`, or have a person at it), and hold ended. These actions are omitted from
flow capture. An action whose result is unknown is reported as unknown, never retried.

Other actions are `swipe`, `type_text`, `press_key`, `press_button` and `shutdown_device`.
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
with `connect_device` and `capture: true`. Get permission to install the library build on
this hold, then launch it by `buildId`. A new hold needs its own installation. `capture_flow` needs
`--allow-clear-state` and returns YAML only after two independently reset replays agree. On a
disposable device it can replay [each time on a new one](flows.md#verify-each-replay-on-a-new-device).
To record from the same clean state, connect without capture first. On a booted
single-use worker or an operator-designated `disposable_qa` guest, install the selected
build on this hold. With both `--allow-installs` and `--allow-clear-state` and permission
to erase the app's data, call `connect_device` again with the same `sessionId`,
`capture: true`, `reset: true` and the installed `buildId`. This requires separate Mac
approval for the clear. Launch the same build after the reset succeeds. A lost reply
does not authorize another reset.

Always call `disconnect_device` when done. The Mac also releases the hold on connection loss,
token revocation or five minutes without a request (`--lease-idle` changes the five minutes). While it holds the device, the Mac checks
every three seconds that the hold is still the agent's. A busy Mac, compiling while it serves
devices, keeps the hold while those checks are slow: it ends the hold when a check refuses it,
or when one goes unanswered for up to 20 seconds. A read waits for its check before the screen's
contents leave the Mac. A browser user can take control from an
agent, but agents cannot take over a person's or another agent's device. Normal load, start
and cleanup rules apply: a device started during the session may shut down on release. After
a dropped connection, confirm release and the original device's identity before reconnecting.
Inspect the screen and stop if you cannot tell whether the last input took effect.

The hub reserves a virtual device while an agent connects and throughout its
connection. One-off HTTP inspections use the same reservation. A second agent,
even with the same token, must wait for release and try again. The device list
reports `busy: true` during this interval, including while the Mac is deciding
whether to grant control. The Mac still checks ownership, permissions and load.
If the device stops by itself during the hold, the next call says so: the reply has the code
[`device_stopped`](fleet-api.md#codes), the step did not run or did not finish, and the hold has
ended. Nothing is tried again. Verify the same device before checking what the last step left behind.
Without another call the hold ends five minutes after the device stopped. A Mac from before this
answers with the step's own error instead.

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

### Work inside the held device

A job often needs more than taps: to grant a permission, send a notification, read the log or look
at a crash. It can do that inside the device it holds, on a simulator or an emulator, without a
shell on the Mac. Each of the three kinds is off until you turn it on when you connect:

| Switch | From the shell | The MCP tool |
| --- | --- | --- |
| `--allow-device-changes` | `device apps`, `foreground`, `uninstall`, `permissions`, `defaults`, `settings`, `language`, `timezone`, `location`, `status-bar`, `push`, `sms`, `incoming-call`, `keychain`, `biometric`, `memory-warning` | `device_app` and `device_state` |
| `--allow-logs` | `device logs`, `crashes`, `crash` | `device_logs` |
| `--allow-guest-commands` | `device shell`, for an Android emulator that is deleted with the hold | `run_in_guest` |

```sh
tether-fleet device connect ci --platform ios --allow-device-changes --allow-logs
tether-fleet device permissions grant photos com.example.lakeside
tether-fleet device location set 59.3293,18.0686
tether-fleet device push com.example.lakeside --title "Cabin ready" --body "Check in from 3 pm."
tether-fleet device logs --process Lakeside --last 60
tether-fleet device crashes --app Lakeside --wait 30
tether-fleet device crash --latest --app Lakeside
```

The commands take the same words as the `tether` commands for a device of your own Mac, and
`tether-fleet device logs --help` shows the options of one of them. `defaults` and `permissions`
always name one app. On an Android emulator, `device settings` reports the language and region.
Changing them requires root access, so `device language` is available only on a simulator.

With MCP the same switches go next to `--allow-devices`, and each tool takes an `action`:

| Tool | Actions |
| --- | --- |
| `device_app` | `list`, `foreground`, `uninstall`, `permissions`, `grant_permission`, `revoke_permission`, `reset_permission`, `get_defaults`, `set_default`, `delete_default` |
| `device_state` | `settings`, `set`, `language`, `time_zone`, `location`, `clear_location`, `route`, `status_bar`, `clear_status_bar`, `push`, `biometric`, `memory_warning`, `reset_keychain`, `ring_call`, `end_call`, `sms` |
| `device_logs` | `read`, `crashes`, `crash` |

**What the person at the Mac is asked.** Uninstalling an app, emptying the keychain and answering
Face ID or Touch ID need a yes every time, as they do on the Mac itself, and `--allow` cannot answer
for them. On a Mac with nobody at it they are refused and nothing is changed. The other steps ask
nothing. A system app cannot be uninstalled.

**What goes back.** Before a step changes the device, the Mac writes down the present value. When the
hold ends, by release, at its time limit, by a takeover or because the connection was lost, the Mac
puts back what the hold changed, and nobody gets the device before that is done:

| Goes back | Stays |
| --- | --- |
| Settings, language and region, time zone, location, the status bar, app permissions, whether a face or finger is enrolled, a call that still rings | What belongs to an app: its preferences, its data, the keychain items it lost, notifications and messages that arrived, and an app you uninstalled |

If the present value cannot be read, the step is refused, because it could not be undone. Putting
back can take as long as a start of the device. Two things cannot go back exactly: a status
bar override that was there before the hold is cleared, and a location someone set in the emulator's
own window cannot be read, so the emulator returns to its usual place. On a reusable Android
emulator the Mac checks for a fresh fix from GPS and the fused provider, where present,
before the first change. It refuses the change if Location is off or the check fails.
On this emulator the Mac briefly restarts Location to refresh the caches, even when no
app is listening. It records the switch first and checks each requested fixed position
before reporting success. If someone turns Location off in Android Settings without
using a Fleet location step, it stays off. Turn it on in Settings before using these steps.
After the hold, the Mac turns Location back on if needed and waits for fresh fixes at
the restored position. If this fails, the Mac keeps the emulator unavailable and retries
cleanup. This has been tested on Android 15 (API 35). If the simulator had no
simulated location, the Mac sets a fixed point in Cupertino before clearing simulation. This
replaces the last position that apps can read after the hold. A device of a
[single-use worker](fleet-disposable-workers.md#disposable-workers) is deleted instead.

**What you can read.** Logs and crash reports go back to the start of your hold, never before it.
One answer holds at most 1000 log lines, 500 apps and one crash report, and says so when it was cut.
Paths on the Mac and the name of its user are replaced by `~`, `<device>` or `<tmp>`. When a step
fails you get a fixed sentence, never the text of the tool that failed. A crash report has an ID made
for the hold.

A step is refused while a flow capture is open, since the flow would not contain it. Reading is not.

#### On a Linux worker

An emulator of a [Linux machine](fleet-disposable-workers.md#workers-on-a-linux-machine) takes these
steps too. It is deleted after the hold, so nothing has to go back.

| Command | On a Linux worker |
| --- | --- |
| `device apps`, `foreground`, `settings`, `location`, `sms`, `incoming-call`, `logs` | Work |
| `device permissions list`, `grant`, `revoke`, `reset` | Work |
| `device language`, `timezone`, `status-bar`, `memory-warning`, `crashes`, `crash` | Work, with the same words and limits as an emulator on a Mac |
| `device defaults`, `push`, `biometric`, `keychain` | Refused, as for an emulator on a Mac: Android has no such step. To touch the fingerprint reader, use the tool `system_action` with `touch_fingerprint`. |
| `device uninstall` | Refused: it needs a person's yes each time and nobody is there. The next lease begins with a clean device. |
| `device shell` | Refused: the worker keeps its adb key to itself. Use an emulator on a Mac. |

#### Run a command in an emulator

An Android emulator is a virtual machine, so its shell may take any command. It acts in the guest and
sees none of the Mac's files. Nothing can list what a command changes, so nothing could put it back.
Only an emulator that is deleted when the hold ends takes commands: that of a
[single-use worker](fleet-disposable-workers.md#disposable-workers) on a Mac, which
`--capabilities single_use` asks for. Such an emulator is often still off, and `--boot` starts it.

```sh
tether-fleet device connect droid --platform android --capabilities single_use --boot --allow-guest-commands
tether-fleet device shell -- getprop ro.build.version.sdk
tether-fleet device shell -- sh -c 'ps -A | grep lakeside'
tether-fleet device shell -- screencap -p > screen.png
tether-fleet device shell --stdin --timeout 120 -- sh -c 'cat > /data/local/tmp/seed.sql' < seed.sql
```

- Everything after `--` is the command and its arguments, passed on as they are. For a pipe or a
  variable, run `sh -c` with one text.
- Both outputs arrive byte for byte and `device shell` ends with the command's own exit status.
  Its own failures use [the statuses of `tether-fleet`](fleet-cli.md#exit-statuses), with a sentence
  on standard error.
- `--stdin` gives the command up to 8 MiB. `--timeout` is 1 to 600 seconds, 60 without it.
- One command runs at a time in a hold. Control-C, a closed terminal, the time limit and the end of
  the hold end it in the emulator too. When the connection is lost the outcome is unknown, and
  nothing runs a command twice.
- Interactive terminals are not offered. Name one command, and give it its input.
- `run_in_guest` over MCP takes `command` (a list), `stdin` and `seconds`, and returns `exitStatus`,
  `stdout` and `stderr`, at most 64 KiB of each with the middle left out. Output that is not text
  arrives in base64. Use `device shell` for a whole file.

The person at the Mac is asked at the first command of each hold, and a yes covers that hold only. A
worker without a person allows commands in advance, by this name and never with `--allow all`:

```sh
tether serve --hub https://hub.example.com --fleet-agent-access --fleet-agents-only \
  --state-dir "$HOME/Library/Application Support/Tether/android-worker-1" \
  --fleet-emulator phone@system-images/android-35/google_apis/arm64-v8a/ --allow run_in_guest
```

A pool with an `"allow"` list has to name `"commands"`. Simulators, phones, emulators of a Linux
machine and emulators that stay on their Mac refuse commands. On those that stay, use the typed steps
above, which go back after the hold.

A command is refused before it starts while the Mac has less free space than its
[`free-disk`](fleet-configuration.md#time-disk-and-pressure). One that already runs can still fill the
emulator's own disk.

When the hold ends the emulator is stopped and its folder deleted, with every process, file and
account the commands left in it. [Fleet security](fleet-security.md#commands-inside-a-held-device)
says what a command can reach.

#### What you know from simctl and adb, and what to use here

Commands are after `tether-fleet`.

| You know | Here | Note |
| --- | --- | --- |
| `simctl list`, `adb devices` | `devices list` | Every device your token may hold. |
| `simctl boot`, `shutdown` | `device boot`, `device shutdown` | |
| `simctl install`, `adb install`, `pm install` | `device install BUILD_ID`, or `device files put` and `device files install` | Someone at the Mac approves it, unless its owner allowed it. |
| `simctl uninstall`, `adb uninstall`, `pm uninstall` | `device uninstall BUNDLE_ID` | Approved at the Mac every time. |
| `simctl listapps`, `pm list packages` | `device apps` | |
| `simctl launch`, `am start` | `device launch BUNDLE_ID` | `--arg` and `--env` for arguments and variables. |
| `simctl terminate`, `am force-stop` | `device terminate BUNDLE_ID` | |
| `simctl openurl`, `am start -d` | `device open URL` | |
| `simctl push` | `device push BUNDLE_ID PAYLOAD` | The app must be allowed to show notifications: `device permissions grant notifications BUNDLE_ID`. |
| `simctl privacy`, `pm grant`, `pm revoke` | `device permissions` | Goes back after the hold. |
| `simctl location`, `adb emu geo fix` | `device location` | Goes back after the hold. |
| `simctl status_bar` | `device status-bar` | Goes back after the hold. |
| `simctl ui`, `cmd uimode` | `device settings set appearance dark` | `device settings` lists the rest. |
| `simctl spawn … defaults` | `device defaults BUNDLE_ID` | |
| `simctl spawn … log`, `adb logcat` | `device logs` | The newest lines, not a stream. |
| `simctl spawn` with another program | refused | The program would run on the Mac. See [why](fleet-security.md#commands-inside-a-held-device). |
| `simctl io screenshot`, `screencap` | `device screenshot FILE` | |
| `simctl io recordVideo`, `screenrecord` | `device record start`, `device record stop FILE` | |
| `simctl addmedia` | `device files put FILE NAME`, then `device files add-media NAME` | |
| `simctl keychain reset` | `device keychain reset` | Approved at the Mac every time. A root certificate cannot be added. |
| `simctl get_app_container` | `device files pull-app` and `push-app` | You name a file in the app's folder. The folder's path on the Mac is not shown. |
| `adb shell`, `am`, `pm` with anything else | `device shell -- COMMAND` | Only in an emulator that is [deleted with the hold](#run-a-command-in-an-emulator). Where its machine offers it, [your own `adb`](fleet-files-and-ports.md#adb-on-a-held-emulator) works too. |
| `adb push`, `adb pull` | `device files put` and `get`, with `push-app` and `pull-app` | For other places in a disposable emulator, `device shell --stdin -- sh -c 'cat > PATH'` and `device shell -- cat PATH > FILE`. |
| `adb forward`, `adb reverse` | `device forward`, `device reverse` | |
| `adb emu sms send`, `adb emu gsm call` | `device sms`, `device incoming-call` | |
| `adb reboot`, `simctl erase` | `device restart BUILD_ID` | Restarts with your build and an empty app. |
| `simctl create`, `clone`, `delete`, `rename`, `runtime` | refused | A hold covers one device. Book another one, or use [device profiles](#device-profiles). |
| `simctl pbcopy`, `pbpaste`, `pbsync` | refused | A simulator can share its clipboard with the Mac. Use `device type`. |

A held device also refuses camera feeds and network capture, which use files, cameras or the traffic
of the Mac, and emulator snapshots.

### Limits the hub sets

The operator sets these in the hub's [settings file, option or variable](fleet-configuration.md#the-settings-file).
Each can change while the hub runs, and lowering one never ends a hold or a booking that is already
running: it applies to the next request.

| Setting | Range | Default | Effect |
| --- | --- | --- | --- |
| `lease-default` | 30 seconds up to `lease-max` | none | The length of a booking whose request names none. With no default, a request without a length is refused, and `tether-fleet device connect` then asks for 10 minutes. |
| `lease-max` | 1 minute to 12 hours | 1 hour | The longest a booking may last, renewals included. A request for more is refused with the ceiling in the sentence ("This hub books a device for 1h at most. Ask for a shorter lease."). A Mac's `max_lease_seconds` still lowers it, and discovery's `maxLeaseSeconds` shows the lower of the two. |
| `lease-idle` | 30 seconds to 1 hour | 5 minutes | How long an agent's hold lasts without a request. |
| `queue-per-mac` | 1 to 256 | 32 | Requests waiting for one Mac. |
| `queue-per-account` | 1 to 64 | 4 | Requests one account has waiting for one Mac. |
| `devices-per-account` | 1 to 256, or `off` | `off` | Devices one account holds at once over all Macs and tokens. Held and attaching bookings count; attended sessions and one-shot inspections do not. A request over the limit stays queued until the account has room, blocks no other account, and ends with the usual queue timeout. Direct refusals say "Your account already holds as many devices as this hub allows at once. Let one go, or wait." |
| `ios-devices-per-account` | 1 to 256, or `off` | `off` | iOS and iPadOS devices together. The account also needs room under any overall limit. |
| `android-devices-per-account` | 1 to 256, or `off` | `off` | Android devices. The same account can still hold an iPhone if both the iOS limit and the overall limit allow it. |
| `booking-records` | 1 hour to 24 hours | 1 hour | How long an ended booking and its ID are remembered, so that a repeated request gets the same answer. The hub's quotas on bookings and closed runs count the last hour whatever this says. |
| `booking-records-max` | 1000 to 100000 | 16384 | The ended bookings the hub remembers at once; the oldest ones older than an hour go first. It also bounds the booking records of one hour beside which a run can still be closed. |
| `inspection-release-wait` | 1 second to 1 minute | 10 seconds | How long the hub waits for a Mac to say it has let an inspected device go, [after an inspection](#read-a-virtual-device-over-http). |
| `removed-devices` | 1 minute to 24 hours, or `off` | 1 hour | How long a device that left a Mac's list stays listed as recently removed. |

The hub tells a Mac the idle time only when the Mac says it understands it (feature
`lease_idle_v1`). A Mac without that feature keeps releasing an idle agent after five minutes: a
`lease-idle` above five minutes has no effect on it, and a lower one still works because the hub
ends the hold first. Update the Mac to make the hub's value apply there too.
When a device's idle time is not five minutes, `GET /api/v1/devices` gives it as
`idleTimeoutSeconds`.

### Show a held device in your own program

A program that holds a booked simulator or emulator can show its screen live and touch it while it
does: a remote control of your own, a recorder, a test that drags. It opens a WebSocket beside the
connection it holds the device with, gets the pictures as H.264 or JPEG, and sends touches, keys,
text, buttons, scrolls and turns.

1. **The Mac's owner** starts the Mac with `--fleet-agent-screen` next to `--fleet-agent-access`, or
   turns on **Allow Live Screens of Held Devices** below the Fleet agent switch in the Mac app's
   remote settings. It is off unless they do, and not remembered. A Mac that lets nobody watch its
   devices (`--watching off`) does not offer it. For [workers](fleet-disposable-workers.md), on a
   Mac or on a Linux machine, the switch is `"screen"` in `limits.offer` of the workers file.
2. **The hub's operator** adds `"screen"` to the pool's `"allow"` list, if the pool has one.
3. **Your program** books a device whose `capabilities` list `screen` (and `screen_h264`, if it
   shows H.264 only), attaches it and opens
   `GET /api/v1/bookings/<id>/screen` with the same token. To let another program do it,
   [hand the booking over](fleet-cli.md#hand-a-booking-over) with `screen` allowed.

[The messages of a screen socket](fleet-api.md#the-messages-of-a-screen-socket) has every message
with an example, and [screen.mjs](../Fleet/Client/examples/screen.mjs) counts pictures and taps once.

- **One order of actions.** While a tool runs, input is refused, and while a finger is down, tools
  are. Send the refused one again.
- **It ends with the hold.** Release, expiry, a takeover and a revoked token close it, and every
  finger is lifted before anyone else gets the device. If only the socket is lost, the fingers are
  lifted and you can open it again.
- **Looking is not using.** Input keeps the hold from its idle limit; pictures do not.
- **Not every device encodes H.264.** Where `screen_h264` is missing, or the socket is refused
  with `h264_not_offered`, ask for `codec=jpeg`. An emulator of a Linux machine encodes with its
  system image's own encoder. A window that an app protects from screenshots is black in H.264 there.
- **One socket for each booking.** A device taken without a booking, and a lab phone, have none.

### Read a virtual device over HTTP

For a one-off check without an MCP client, use a **device control token** and a Mac that
allows fleet agents. Report tokens, sign-in cookies and browser requests with an `Origin`
header are not accepted. Use the token only with your own trusted hub, keep shell tracing off
and treat both images and accessibility data as private.

1. `GET /api/v1/devices` lists eligible virtual devices. Select a `sessionId` from `items`
   with `state: "booted"` and `busy: false`. A session ID identifies a target, not a credential.
2. `GET /api/v1/sessions/<sessionId>/screenshot` returns raw PNG bytes. Use `?format=jpeg`
   for JPEG. The limit is 8 MiB and the deadline is ten seconds.
3. `GET /api/v1/sessions/<sessionId>/ui-tree` returns JSON with `screen` dimensions in points
   and a list of `elements`. A clipped row can include `visibleFrame` as well as its full
   `frame`. References belong to that snapshot; refresh the tree on your own
   connection before acting. The limit is 2 MiB and the deadline is fifteen seconds.
4. `POST /api/v1/sessions/<sessionId>/reach` checks 1–64 targets without sending input.
   Send a JSON body of at most 64 KiB. Copy each target's `role`, `frame` and `identifier`
   or `label` from the tree. Add `centreOnly: true` to a target to skip alternate points. A
   centre outside the visible area then returns `offscreen` even if a corner is visible.
   The deadline is fifteen seconds plus 300 ms per target.

```json
{"targets":[{"role":"Button","identifier":"open","frame":{"x":10,"y":100,"width":100,"height":50}}]}
```

The response has one entry in `results` per target, in request order. `reachable` includes a
`point` pair, `atCentre` and a `frame` clipped to the display and enclosing scroll areas. All
coordinates are upright **display points**, like the tree and MCP input, not image pixels or
fractions. `occluded` means other elements answered the sampled points; `by` can name a role.
`offscreen` has no visible area. `missing` includes the number of name or identifier matches
(`candidates`); refresh the tree if the frame changed or the target is ambiguous. `unknown`
includes a reason, for example a disabled control, missing hit-test support or an older Mac.
Treat only `reachable` as a positive result. A later action still needs a fresh check.

On a held fleet MCP connection use `query_ui_tree` with the same array as `reach`, not
`targets`. Without `reach`, `query_ui_tree` still returns the snapshot and refs.

For example, set `SESSION_ID` to the chosen ID and use the same private environment as above:

```sh
printf 'Authorization: Bearer %s\n' "$TETHER_HUB_API_TOKEN" | \
  curl --fail --silent --show-error --header @- \
    "https://hub.example.com/api/v1/sessions/$SESSION_ID/ui-tree" | jq '.elements | length'
```

Each read briefly claims the device, then releases it. It cannot boot a device, take it from
another holder or attach to your existing MCP connection. Use `query_ui_tree` or `screenshot`
on that connection instead. A `409` means the device is unavailable; refresh the list. A `503`
means no inspection turn is free, or the device is still being let go after an earlier
inspection or an agent's connection; ask again after the seconds in its `Retry-After` header.

The hub inspects up to four devices of one Mac at once, and up to eight devices in all once
their Macs have said the device is ready. An inspection whose Mac is ready waits for one of the
eight within its own time limit, and gets the `503` only if none comes free by then. A Mac stalls
when an inspection runs out of time, or its client gives up after the hub has let the inspection
in, while the Mac still owes an answer and at least 3 seconds after the hub first asked it for
something. The 3 seconds count from the hub's request for the device and again, once the Mac
says the device is ready, from the hub's first request; answers do not restart them. Before the
hub lets an inspection in, a client giving up is never a stall. A Mac also stalls when the
connection to it fails after the hub has let the inspection in. A reply the hub cannot read at
all counts as a failed connection; a readable reply with the wrong content counts as an answer.
Time an inspection spent waiting for the hub does not count against the Mac, nor, as a rule, does
a device that changes on the Mac; if the Mac closes the connection before the hub hears of the
change, that counts as a failed connection. For a minute after a stall the Mac gets one turn, and
one more for each inspection let in after the stall that succeeds, up to four; another stall
takes it back to one.

This keeps a few Macs that stop answering from holding the hub's turns, with some limits. A Mac
that answers some inspections quickly and stalls others wins its turns back between stalls.
Eight or more Macs that each say their device is ready and then go quiet can still hold all eight
turns, one each. A Mac that says its device is ready less than 3 seconds before the inspection's
limit and then never answers is never marked stalled, though it holds the hub's turn for less
than those 3 seconds. And on a device pool whose lease limit is under 3 seconds, the Mac never
stalls at all. Until its Mac answers, an inspection costs the hub only a connection and keeps
its device from others; nothing but the four turns of each Mac limits how many there are across
the hub.

However an inspection ends after the Mac has connected the device, the hub normally keeps the
device from others until the Mac says it has let it go, for up to 10 seconds
(`inspection-release-wait`), or for 5 seconds if the Mac was still working on the request (the hub
then closes the connection, which ends the request on the Mac). The hub lets the device go at once if the connection to the Mac failed, the
Mac's reply could not be read, the Mac answered the request to let the device go with anything
else, or the device changed on the Mac. The Mac itself refuses anyone else until it has let the
device go. While the hub keeps the device, it also
keeps the turn of the Mac that the inspection had, so a client that hangs up keeps one of the
Mac's four turns for those few seconds. The hub sends `Cache-Control: no-store` and does
not save the results. The response can still reveal anything on the screen.

### Watch a fleet agent

For a private, view-only link to **your own account**, use `--watch-private`. The agent
must use a device token issued to the account you sign in with. For example,

```sh
tether-fleet mcp --hub https://hub.example.com --allow-devices --watch-private
```

This also works with `tether-fleet device connect` and `tether-fleet borrow`. A successful
connection returns `watchUrl` with `watchAudience` set to `owner`. Sign in to the hub
before opening it. The screen is unredacted. Another account, including an administrator,
cannot use the link. It cannot appear in Live Grid or be attached to a shared report.
The link ends with the hold. This limits the audience for this live feed only. The
build library and normal booking records have their own access rules.

Connect before installing, check the audience and send the link privately to the viewer.
Do not use this with physical devices, no-retention sessions, preloading, `--share-live`,
`--live-grid` or shared verified flows. An older hub must be upgraded to support private
viewing. The client will not fall back to team viewing.

#### Share with teammates who have the link

Only on a device safe to show to the entire team, start the MCP server with:

```sh
tether mcp fleet https://hub.example.com --allow-devices --share-live
```

`connect_device` now returns a `watchUrl`. Ask the agent for it before testing. The link
uses the hub's public HTTPS address if configured, otherwise the address given to the CLI.
A loopback address only works on the computer running the CLI. The dashboard doesn't list
these links. Any signed-in teammate with the link, including a Viewer, can watch. Up to four
people can watch at once, each in at most two tabs. The page has no sound or controls.

#### Share with everyone on the team

For work safe to show to **every signed-in teammate**, including Viewers,
add `--live-grid` to the Fleet MCP command.

```sh
tether-fleet mcp --hub https://hub.example.com --allow-devices --share-live --live-grid
```

In **Sessions**, choose **Live Grid**. Filter by device, Mac, platform or the
latest step's result. **Watch** opens Agent Activity. Press Escape to go back.
The step age measures time since an update. A quiet device might be waiting
for approval or running a long command. The grid cannot tell which.

Grid previews and link viewers share the same four places per feed and two
per teammate. The grid opens up to four visible previews per tab and pauses
on a hidden page. When a feed is full, close another view and choose **Retry**.
Switch to **List** to close all previews. Watching does not claim a device.
Use the existing, separately authorized controls to request control.

The grid shows the Mac and device names, elapsed sharing time, unredacted
screen and redacted steps. It never lists Watch links, flow names, app logs
or exported YAML. Even with `--share-verified-flows`, exports stay on the
original Watch link. Ending the connection removes the preview. Starting
another connection creates a new share. Without `--live-grid`, link sharing
keeps its original audience.

#### When Watch ends

The hub checks Watch credentials every second, even while a publisher is idle.
Revoking a device token or the linked run's writer token ends its Watch for all
viewers. Signing out closes only that browser session's view. Watch checks the
account before connecting, when the session ends and when you return to the tab.
An open Watch link can keep receiving steps in the background. Watch hides the
picture, activity and exports until it confirms the same member and retries if
the hub is temporarily unavailable. A sign-out or account change clears them.
The same member can still see the last picture after a normal end. Returning
to an ended tab never restarts the stream.

After 30 seconds of silence from the source, Watch and Live Grid show **Waiting
for updates**. They can resume on the same connection. A stalled connection
may close before the page receives the end notice. Ending a feed cannot recall
data already delivered to a viewer.

The **screen is not redacted**, including notifications and typed text. Unlike
`--allow-screenshots`, `--share-live` does not give the model an image tool. The hub requests
reduced [Watch frames](flows.md#sharing-a-live-run) from the Mac only while someone is watching, up to five times per second
between device operations. The picture can pause during a long operation or approval, and
while a busy Mac is slow to confirm that it still holds the device.
The **Agent Activity** pane shows direct actions and expandable `run_flow` steps. It shows
character counts, not typed text, key values, selectors or app IDs. Blue marks indicate touches
and swipes. The hub saves no video or run report.

During [flow capture](flows.md#capture-a-fleet-agents-steps), **Test** groups the agent's
actions, including `run_flow` steps. The group collapses when verification starts. Expand
**Verify · try N** to follow the reset and replay. A failed attempt identifies the preflight
check, reset or replay step that stopped it. A second replay checking improved selectors is
marked **refined**. A tab receives no earlier history. It keeps the most recent 100 steps,
plus verification results and any shared YAML until you close or reload it.

Flow names and YAML are **not shared by default**. Only for test data safe to share with all
watchers, start either Fleet MCP command with these options:

```sh
tether-fleet mcp --hub https://hub.example.com --allow-devices --allow-clear-state \
  --share-live --share-verified-flows
```

This exposes the name even for failed attempts. On success, **Copy YAML** and **Download**
offer the verified version. It can include app IDs, selectors, URLs and non-secret typed
text. Private input stays a secret reference. Review the file before running it. If the YAML
exceeds 32 KiB as a JSON string, only the agent receives the file. Older hubs fall back to the
plain timeline; check `sharingVerifiedFlows` in the initial `connect_device` response.

Sharing ends with the hold, including on takeover, disconnect, idle timeout or token revocation.
The tab retains its last picture and activity until closed. Connecting again creates a new link.
If a watch cannot be opened, the CLI disconnects rather than proceeding without the requested
link. Update the hub and Mac together. Reverse proxies must support WebSocket upgrades for
`/api/v1/devices/<sessionId>` and `/api/watch/<id>`. This uses a device control token, not a
write token, and grants no access to publish a separate flow or replay.

### Installing from an agent

Device control tokens can request installation of a library build, subject to the Mac's usual
`install_app` approval policy. The CLI hides this tool unless the operator opts in:

```sh
tether mcp fleet https://hub.example.com --allow-devices --allow-installs
```

1. Use `list_builds` to identify a trusted build for the selected virtual device. Check the
   uploader and version with the person requesting the test. Use the numeric `id`, not the
   app ID, version or build number. A review marked Done must be reopened first. A build whose
   `target` is `device` runs on [lab phones](fleet-lab-phones.md#install-a-build-on-a-phone) only.
2. After connecting and booting, call `install_app` with `{"sessionId":"<sessionId>","buildId":42}`.
   `install_app` takes no local file, URL or upload (an `.apk` at a web address is installed
   when the device is connected, with
   [`installUrl`](fleet-files-and-ports.md#a-file-or-a-build-from-a-web-address)). The hub sends
   the library copy directly to the
   Mac (up to 500 MiB, two minutes for transfer). The Mac checks its SHA-256 transfer digest
   and the device hold, then asks for approval unless already allowed. The person has up to 110
   seconds to answer, and the install then up to two minutes, or what is left of 170 seconds for
   both, which is at least one minute. An install that takes longer is stopped and may still
   finish on the device. A Mac keeps the copies of at most eight builds at a time. The next one
   waits up to 20 seconds, then the call is refused, nothing was sent to the device, and the
   session goes on. A digest check does not authenticate the publisher.
3. Call `launch_app` with the same arguments to look up the app's identifier, or provide its
   `bundle_id` instead of `buildId`. Launching alone never installs or checks the version. Use
   `query_ui_tree` to check the first screen. Release the device when finished.

Disabling `--allow-installs` restricts this CLI, not the token itself. Use a view-only token
for an agent that should only see reports. A build installed in an iOS simulator runs as the
Mac's user: before a Mac installs without asking, read
[What an installed build can reach](fleet-security.md#what-an-installed-build-can-reach). If a
connection drops, check whether the install already took effect.


### Restarting with the build under test

With both `--allow-installs` and `--allow-clear-state`, the CLI also lists `restart_with_build`.
It takes `{"sessionId":"<sessionId>","buildId":42}` on a held device whose hold already
installed that build with `install_app`. The Mac restarts the device, installs the same build
again, permanently clears that app's data and launches it. The hub sends the library copy
again; the Mac compares its SHA-256 digest with the one it installed on this hold and refuses
other bytes. One approval at the Mac covers the whole action. Clearing app data is asked every
time, so `--allow` on the host cannot answer it: someone at the Mac, or at the terminal that
runs `tether serve`, approves it.

The launch of a restart gets the hub's [launch defaults](fleet-configuration.md#launch-defaults)
for the app, and the answer names them. Variables are asked about on the Mac as for any launch
with variables, or allowed with `--allow launch_app`: that second question also comes before the
restart, so declining it changes nothing. A Mac too old to take the defaults with a restart
restarts without them, and the answer says so.

It is refused before anything restarts when the hold installed no build or another one, the
build is gone from the library, the Mac's Tether is too old (it says so), capture is on, or the
Mac would not start the device now (it is cleaning up, or a Mac reserved for agents is at its
limit or starting another device). A Mac reserved for agents restarts simulators only; for an
Android emulator it says to shut the emulator down and start it again. Each of these answers,
and a decline or a request nobody at the Mac answered, ends with "Nothing was restarted.", and
the hold keeps its installed build, so the restart can be asked for again.

The steps run in order: restart, install, clear, launch. A failed step stops the rest and the
answer names it, for example "The install step failed after the restart. The device is running;
the app's data was not cleared." Nothing is repeated. After a failed step, install the build
again before the next restart. The install step is stopped after two minutes, and the whole
action after 630 seconds on the Mac (750 when variables come with it, for their question). The hold
stays with the client through the restart; if it
ends midway, the answer says which steps did not run.

An app installed through the hold's [files](fleet-files-and-ports.md) may have replaced the build,
so after one the build has to be installed again before `restart_with_build`. On a Mac that offers
files, an install or a restart is refused while such a file operation still runs on the device. What
happens to the device when the hold ends during one is in
[How it works](fleet-files-and-ports.md#how-it-works).

### Choosing by tag

A Mac's owner can give its devices [tags](fleet-macs.md#tags), and an administrator can add some
[from the hub](fleet-macs.md#tags-from-the-hub). `--tag ci,office` on `devices list`,
`devices explain`, `device connect` and `flow run` filters the list to devices that carry both
tags. A booking's `require` takes `tag=ci,tag=office` alongside the traits below. A tag never
stands in for a profile. To limit a token to tagged devices of a Mac, add `"tags": ["ci"]` to
that Mac's entry in `device-pools.json`. This narrows the grant and never widens it.

### What the Mac measures

An updated Mac reports what it read of each simulator and emulator, from the device, its image or
its own hardware. `devices list --json`, `devices explain` and the MCP tools show it as `traits`:

| Trait | Values | Where it comes from |
| --- | --- | --- |
| `abi` | `arm64-v8a`, `x86_64`, `arm64`, … | Android: what the running guest says, or its image while it is off. Simulators: the runtime. A device that runs several lists its own first and meets each. |
| `gpu` | `hardware`, `software` | Android: the renderer the running guest names. Simulators: `hardware` on a Mac with a Metal device. |
| `form` | `phone`, `tablet`, `foldable`, `watch`, `tv`, `headset` | The device type, or the guest and its configured screen and hinge. |
| `modelKey` | `apple/iphone-17-pro`, `google/pixel-9`, `generic/android-phone` | The model under one name on every Mac. |
| `retention` | `discarded`, `kept` | `discarded` for a guest that is deleted after one lease. It says nothing else about the guest. To also have nothing of the lease stored, [book it with `--retention none`](fleet-disposable-workers.md#book-a-device-that-leaves-nothing-behind). |

```sh
tether-fleet devices explain --require 'form=foldable,gpu=hardware,retention=discarded' --json
tether-fleet devices list --model apple/iphone-17-pro --json
```

A trait the Mac could not measure is left out, never guessed. An emulator that is off has no `gpu`,
and one that has just booted gets it a moment after its first listing. A Mac from before these
traits reports none. `require` then answers `unreported` and a booking is refused, unless the operator
declared the trait in a profile.

### Device location

The hub operator can add `"device_location": "eu"` or `"device_location": "us"` to a Mac's
entry in `device-pools.json`. Use the physical location of the worker. This declaration applies
to its devices and to devices it could make. Omit the field when the location is unknown.
Repeated fields, other values and attempts to set it in a device profile are invalid.

```sh
tether-fleet devices explain --platform android --require 'device_location=eu,tag=ci' --json
tether-fleet devices catalog --require 'device_location=us,abi=arm64-v8a' --json
```

Keep the same `require` when booking a particular device or use `match.require` when the hub
chooses one. The hub checks the declaration again before granting the booking. A missing value
is unknown and a different value is incompatible. Neither satisfies a location requirement.
Tags, pool names, GPS settings and network labels never establish the location.

`tether-fleet device connect` combines `--tag ci,office` and `--require device_location=eu`
into one booking requirement. Give each tag once. The hub checks all three conditions when
it chooses a device and when you name a simulator or emulator with `--session` or `--device`.
If a required tag or location no longer matches while you wait, the pinned booking fails
even when the device revision stays the same. You cannot add filters later with `--booking`.

A direct claim of a lab phone cannot recheck `--tag` or `--require`, so the command refuses
either option. If any matching lab phone is acceptable, use the filters with `--physical`
without `--session` or `--device` on a hub that supports lab phone bookings.
To check available lab phones, run `tether-fleet devices list --physical`. If an older hub
returns virtual devices instead, update the hub and retry with `--physical`. Keep your
session or device ID if you need a particular phone.

Device location says nothing about where data is kept or where traffic leaves the network.
Use `egress=system_proxy` to require that a disposable Android emulator offers
[a system proxy](fleet-files-and-ports.md#lead-an-emulators-web-traffic-through-your-machine).
This checks availability only. Allow ports and egress when connecting, then run
`tether-fleet device egress on` before starting the app. Apps can ignore the proxy, and it
cannot carry UDP or QUIC. The stronger requirement `egress=all_traffic` is unsupported.

### Device profiles

An updated single-use worker reports its public catalog ID in `workerImage`
when it recognizes the installed image. For Android the ID includes the
API level, system image tag and ABI, for example
`android-35.google_apis.arm64-v8a`. For iOS it is a CoreSimulator runtime ID
such as `com.apple.CoreSimulator.SimRuntime.iOS-26-0`. The hub prefers these
values over an operator's `image` and, on Android, `abi`. Changing or
withdrawing the reported ID invalidates the previous device revision.

The ID describes a catalog entry. Two installations of the same entry can
have different patches or data. Check the source of each trait and the
revision before claiming. Shared devices, older connectors and custom
Android tags can omit the field.

To declare public inventory traits, add a `profiles` array to the matching Mac
entry in `device-pools.json`. Copy the session ID, exact model and OS version
from that pool's `tether-fleet devices list --json`. For example, one array
element could be

```json
{
  "session_id": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
  "model": "Example Phone",
  "os_version": "16.0",
  "traits": "form=phone,abi=x86_64,image=api-36,gpu=software,adb=yes,play_services=no"
}
```

Use one entry per session ID. The hub rejects malformed traits and any
attempt to declare isolation. The hub follows a changed policy by itself.
Matching requires the same pool grant, session ID, model and OS version.
A declaration never replaces what the [Mac measured](#what-the-mac-measures). When the two differ,
the device's `conflicts` names the trait, and the device meets neither value until you correct the
profile. A profile written for an older Mac may use other words: `gpu=metal` and `abi=arm64` on an
emulator conflict with the measured `hardware` and `arm64-v8a`. Remove what the Mac now measures.
`modelKey` can be declared; `retention` cannot.
Refresh declarations whenever the image or host changes. They are visible
to authorized device clients. Never include private names or credentials.
[Check readiness](fleet-cli.md#check-a-request-before-claiming) before booking.

### Start QA from a build

In the browser, review the build, Mac and virtual device together. Opening a
build link or refreshing the page does not start a device or install anything.
Confirm the selected target before starting. The host must support exact
session IDs. Use an iOS or iPadOS simulator for a simulator build and an
Android emulator for an APK. A closed review must be reopened first.

The hub binds confirmation to this sign-in, host connection, device, build
and hold for up to five minutes. A cold start can acquire its first hold.
Changing the holder cancels the confirmation, even if the same member later
gets the device back. Approve the installation on the Mac. Use **Launch**
after the installation succeeds. If a reply goes missing, check the device
before making another explicit request. Reconnecting never repeats a step.

The optional clean start permanently clears only the chosen app's data with
another approval on the Mac. Enable this only for a disposable test guest.
The hub operator adds `"disposable_qa": true` alongside `traits` in that
guest's [device profile](#device-profiles) on a `shared` Mac, preserves
the existing token grants and restarts the hub. A missing flag, a different
model or OS, or a physical device cannot qualify. Creating a pool file also
restricts agent access, so include all intended Mac and token grants.

The tester chooses clean start separately each time. The Mac must report a
successful installation of the selected package on this hold before the
browser can request a clear. Reinstalling the same file requires an updated
host that distinguishes successive installations. Other apps, permissions
and the iOS keychain can retain state. See [what each platform clears](flows.md#clearing-one-app).
