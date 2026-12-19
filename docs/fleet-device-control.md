# Device control for agents and CI

Let agents and CI jobs control virtual devices on the Macs of a [fleet](fleet.md), and limit which
tokens may. For single-use workers and capacity limits, see [Capacity and single-use
workers](fleet-disposable-workers.md).

## Restrict device control by pool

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
Only Mac tokens issued through an account have IDs for this policy.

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

Restart the hub after changing the file. Invalid JSON, duplicate Macs, unknown
fields, symbolic links or files over 64 KiB prevent startup. Omitted credentials,
rotated IDs and mode mismatches grant no agent targets. Check discovery with
each token and confirm that a known out-of-pool session returns HTTP 404.
The same check covers queued requests and screenshot and UI tree inspection.
Existing role, expiry, Mac approval and ownership checks still apply.

This policy governs agent device access. Browser access, team Watch links,
library reads and local processes keep their existing permissions. Use
automation-only hosts to disable browser pairing and local MCP. Back up the
policy with the state directory. Removing the file and unsetting the environment
variable restores unrestricted pool selection after restart.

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
3. Set `TETHER_HUB_API_TOKEN` in the MCP client's private environment and run
   `tether mcp fleet https://hub.example.com --allow-devices`. Add `--allow-screenshots` only
   if the model may see both live screens and failure images. This flag controls the tools
   offered by the CLI, not what the token itself permits.

**Automation-only Mac.** On a dedicated Mac account, add `--fleet-agents-only`
alongside `--fleet-agent-access` to either standalone command above. Use a separate
state directory and restrict device tokens to trusted automation. The daemon uses
an empty in-memory pairing store, refuses browser pairing and takeover, and leaves
its local MCP socket closed. When the Mac advertises automation-only mode,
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
volume and refuses critical macOS memory pressure. Missing readings also
stop the operation. The Mac repeats this check at the first grant,
including on prebooted workers and with load limits off. At grant the
Mac also rechecks the private storage identity, simulator pasteboard
policy and, for warm Android devices, the emulator process and ports.
Refusal leaves the original idle deadline in effect. A later capacity drop alone does
not revoke an active lease. Cleanup remains available. This is a local safety
floor. Size storage for the actual image, installed apps and concurrent
jobs. The check reserves no space and does not coordinate multiple daemons.

### Hold a device from an agent: discovery, queueing and release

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
device from others until the Mac says it has let it go, for up to 10 seconds, or for 5 seconds if
the Mac was still working on the request (the hub then closes the connection, which ends the
request on the Mac). The hub lets the device go at once if the connection to the Mac failed, the
Mac's reply could not be read, the Mac answered the request to let the device go with anything
else, or the device changed on the Mac. The Mac itself refuses anyone else until it has let the
device go. While the hub keeps the device, it also
keeps the turn of the Mac that the inspection had, so a client that hangs up keeps one of the
Mac's four turns for up to 5 to 10 seconds. The hub sends `Cache-Control: no-store` and does
not save the results. The response can still reveal anything on the screen.

### Watch a fleet agent

Only on a device safe to show to the entire team, start the MCP server with:

```sh
tether mcp fleet https://hub.example.com --allow-devices --share-live
```

`connect_device` now returns a `watchUrl`. Ask the agent for it before testing. The link
uses the hub's public HTTPS address if configured, otherwise the address given to the CLI.
A loopback address only works on the computer running the CLI. The dashboard doesn't list
these links. Any signed-in teammate with the link, including a Viewer, can watch. Up to four
people can watch at once, each in at most two tabs. The page has no sound or controls.

The hub checks Watch credentials every second, even while a publisher is idle.
Revoking a device token or the linked run's writer token ends its Watch for all
viewers. Signing out closes only that browser session's view. A stalled connection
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
   app ID, version or build number. A review marked Done must be reopened first.
2. After connecting and booting, call `install_app` with `{"sessionId":"<sessionId>","buildId":42}`.
   No local file, URL or upload is accepted. The hub sends the library copy directly to the
   Mac (up to 500 MiB, two minutes for transfer). The Mac checks its SHA-256 transfer digest
   and the device hold, then asks for approval unless already allowed. The install including
   approval can take up to two more minutes. A digest check does not authenticate the publisher.
3. Call `launch_app` with the same arguments to look up the app's identifier, or provide its
   `bundle_id` instead of `buildId`. Launching alone never installs or checks the version. Use
   `query_ui_tree` to check the first screen. Release the device when finished.

Disabling `--allow-installs` restricts this CLI, not the token itself. Use a view-only token
for an agent that should only see reports. A build installed in an iOS simulator runs as the
Mac's user: before a Mac installs without asking, read
[What an installed build can reach](fleet-security.md#what-an-installed-build-can-reach). If a
connection drops, check whether the install already took effect.
