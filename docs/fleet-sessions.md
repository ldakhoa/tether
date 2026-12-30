# Using a device in the browser

How a person opens a device of a [fleet](fleet.md) in the browser, and how the Mac keeps each
device for one person at a time.

## Session history

**Sessions → History** lists past sessions, why each ended and the sessions under way.
Administrators see the whole workspace. Choose **Watch device** to wait for an agent to
share that device with the team. This follows a device across sessions, including when
a different agent shares it. It gives you no control. **Live Grid** shows the holder and
remaining time when the hub knows them.

## Bookings and the queue

On a hub with accounts, open **Sessions → My bookings** to see the requests your device
tokens made. A waiting booking shows its position when known. **Renew** sets the total
time from attachment, including time used. **Cancel** asks before it takes you out of
the queue or ends the hold. A direct connection has no booking to change.

Open **Find a device** to see which devices you can book and why a request
would wait. **Models** lists what workers can create using installed systems.
**Saved devices** shows recipes and images by version. Check the digest when
two workers have different copies under the same name. These checks reserve
nothing.

Open **Book a device** to reserve a simulator or emulator. Choose your device token, name
the device and set the hold and wait times in seconds. For renewals, enter a longer maximum
total. An optional system installation counts against the wait and may outlast the booking.

To use a saved version, choose **Start from a saved device** and enter a name such as
`store@3`. A name alone uses the newest matching version. You can leave the model blank.
The hub waits for a matching copy and never starts an empty device in its place.

Open **Device requirements** to ask for tags, traits, capabilities, an Android image tag
or a service tier. For example, `tag=nightly,form=phone` asks for a phone with the nightly
tag. Every condition must hold. When you specify a tier for a saved device, the device must
already be running in that tier. On other devices you can adjust Lean and Slim. Choose
features to keep enabled on Android or iOS, or features to turn off on iOS.

To disable live sharing and saved session content, choose
**Require deletion after use**. The [receipt](fleet-disposable-workers.md#book-a-device-that-leaves-nothing-behind)
shows whether the Mac confirmed deletion. The hub still counts the booking.

Copy the connection command at review time. As soon as the hub accepts the request, run it in
a terminal signed in with the same token. The command waits in line for you. After the device
is reserved, you have 15 seconds to attach. The page shows the last result, including a missed
deadline. If the reply was lost, use **Review same request** to keep the same booking id.
**Booking outcomes and waits** shows recent results for the selected token.

**My bookings** shows the system installation and device startup as they progress. For a
[terminal request](fleet-lend-and-borrow.md) that waits until its turn, keep the requesting
terminal open. Reading the receipt here cannot keep that request in the queue.

Administrators can see the whole queue under **Sessions → Bookings**, download a CSV,
and open **Holds** for people, agents and flows. Choose **Release** to review a hold or
a group and optionally give the booking holders a reason. Only the listed holds are
released. If one ended in the meantime, refresh the list and review it again.
A Mac that could not be reached has not confirmed cleanup.

Before anyone connects, choose **Hand over** beside your request in **My bookings**.
An administrator can also do this from **Bookings** for another member.
Check the owner, booking and device. Pass the one-time secret privately to the intended
recipient. Creating a new secret invalidates the earlier one. **Revoke handover**
stops the recipient and ends the booking if they already connected. The dashboard
grants no extra permissions for files, ports or screen streaming.

For a CI run, **Close run** shows the bookings with the same run ID and token.
Confirming stops all of them and prevents new bookings for that pair. Another
token using the same run ID keeps its bookings.

## Manual QA capture

Automatic capture is off by default. Each account can enable it independently.
The hub stores that choice and confirms whether the browser still holds the
selected device. The check takes only a member, device and session ID. It
never accepts a recording, typed text or a screenshot.

A browser can keep a draft in memory for a brief reconnect to that same
hold. Observation stops while offline. A different sign-in, another device,
a new hold, a Mac or hub restart, or turning capture off invalidates the
draft. Enabling capture again starts a new draft. Save verified flows before
leaving the page or ending a session.

## Opening a device

Select your name at the top left, or the logo when the sidebar is collapsed.
The menu shows your workspace and role and lets you open **Settings** or
**Keyboard shortcuts**. Press **?** to see shortcuts when single-key
shortcuts are enabled. Under **Settings → Profile → Theme**, choose **System** (the default),
**Light** or **Dark**. System follows your operating system. The choice applies to Fleet
and Watch in this browser, including other tabs on the same origin. The device browser
page keeps its own appearance. If storage is blocked, the change lasts for this page only.

Choose **Devices** in the sidebar. On narrow screens, tap the monitor and phone
icon at the left of the bottom tab bar. Screen readers announce it as **Devices**.
Select a group heading to collapse or expand its device list. Use the button at the top or ⌘B
(Ctrl+B) to switch between icons and full labels. Drag the sidebar’s right edge to resize
it. Drag farther left to show only icons, then pull the edge right to restore the saved
width. You can also focus the edge and press ← or →. Double-click the expanded edge
or press Enter to reset the width.
The browser remembers your choices. On an older web root
without `dashboard/ui.js` and `dashboard/ui.css`, the hub uses its built-in page with tabs instead.

**Devices** lists the devices of every connected Mac, grouped by
system version (the newest version of each system first, devices whose Mac reports no version
last). To find one:

- **Find** keeps the devices whose name, model, system, version or Mac's name holds every word
  typed, in any case: `lab ipad`, `iphone 17`, `android 16`.
- **System** keeps one version, "Any version" by default.
- Both are kept in the page's address (`?find=lab&version=iOS+26.0`), so a reload or a link shows
  the same list. The device count says how many devices are shown, and is read out when it
  changes; the list follows the Macs every five seconds without a reload.

On a Mac that keeps one person per device, each device says one of: on and free; off and free
(open it to start it); in use by a named member, by someone at that Mac (never named) or by an
agent, and for how long; waiting for a named member, with the time left; your session waiting for
you; cannot be started now (the Mac is over its load limit on memory), or cannot be taken now (it
is over the limit on its processor); or unavailable, with the Mac's reason. A device waiting for its
turn to start also says why. Elsewhere a device says only its state.

Choose **Open** or tap the device row with the right chevron on a phone. The star and
actions menu work separately. The device opens at `/h/<id>/?device=<id>`.
When the browser has not paired with that Mac yet, the fleet page
first asks the Mac for a pairing code through the hub and adds it to the address
(`#pair=<code>`), and the page pairs as it does when Tether opens it. A browser keeps a separate
pairing for each Mac.

## One person per device

A Mac joined to a hub keeps each of its devices for one holder at a time, so two people never
drive one phone by accident. A Mac that is not joined does the same with `tether serve
--device-sessions`.

- **Holders.** A person is one holder however many browsers or tabs they use: a member of the hub
  is known by their membership, and a pairing made at the Mac itself is a person of its own. Every
  local agent on the Mac, through its MCP server or the `tether` command, shares one holder, "an
  agent". Each remote fleet agent has its own hold. Nobody is told an agent's name.
- **A session starts** when a person opens a free device or sends it a command, or when an agent
  calls a tool on it. The browser canvas and Grid preview only devices you hold or can watch.
  A saved layout cannot take a free device on reconnect. Choose **Open** on a canvas tile,
  **Add to Canvas** or **Focus** in the Grid to open one. Automatic previews need protocol 15
  on both ends. With an older Mac, choose devices individually.
- **Hub confirmation.** On a shared Mac with a current hub, opening a device reserves it locally
  while the hub confirms the member, device and session on the Mac's control connection. The
  Mac waits for that confirmation before sending the holder a picture or accepting input.
  An unconfirmed hold expires after ten seconds, even across a browser reconnect. Check the
  Mac's connection and reopen the device from Fleet. A link to an ended session cannot claim
  its replacement. Older peers without `confirm_sessions_v1` use Mac-only admission.
  Direct Mac pairings and watching an agent without taking control do not need this exchange.
- **It ends** at once when the person chooses End Session, or when the agents call
  `release_device` (`tether release <device>`). When the person's last browser showing the device
  closes, the session waits for them for the grace period, five minutes by default. Coming back
  within it, from any of their browsers, resumes it; when it runs out, the session ends. Look
  under **Waiting for you** in **Devices** or **Builds** to resume a device or end its session.
  To return to the build too, use the original review link. An agent session expires after the grace
  period without a call or renewal. Even if the expiry timer is delayed, the Mac refuses
  late renewals, starts and attempts to reopen or take over the expired session.
  If a boot is in progress, cleanup must finish before another lease can start.
- **Copy and paste.** You can copy between two devices you hold. If either session
  changes while a paste waits for text, Web Remote cancels the paste. It also drops
  late copy replies from an ended session. Text already sent to a device or the
  browser’s clipboard cannot be recalled. Check the clipboard before pasting again.
- **Text, links and media.** Switching devices, losing control or getting a new guest
  in the same slot clears **Type Text**, **Open URL** and the clipboard sheets. It
  also cancels a pending **Import Media** selection and stops sending files. Check
  which files arrived on the original device before trying again.
- **Screenshots.** You can take a screenshot or use **Copy Screen** while watching
  an agent. Switching devices or losing that view discards a pending picture and
  closes its preview. Images already copied stay on your clipboard. Sharing your
  microphone and capturing a flow require control again in each new session.
- **Live Grid** shows [agent sessions explicitly shared with the team](fleet-device-control.md#share-with-everyone-on-the-team).
  Previews use the device name, platform and screen proportions to draw a frame like the one in Web Remote.
  Choose **Watch** to inspect the activity without taking control. Return to **List** for
  normal session actions. Only the publisher can opt in, with `--share-live --live-grid`.
  A page can also stay with one device: a
  [standing link](fleet-api.md#get-apiwatchdevicehostdevice) says when that device is shared with
  the team and when that ends. It never mentions a private watch link or a person's session.
- **Someone else's device** is not shown: no picture, no screenshots and no tool calls; the page
  says who has it and since when. A device that waits for its person can be taken over after
  confirming, and the person who lost it is told who took it and when as soon as they come back.
  A person who is still connected cannot lose their device. A device an agent drives can be
  watched by anyone paired, without sending input. When you confirm Take Control, the browser
  opens a fresh stream for your session. The Settings tab waits for control before reading the
  device. The Mac refuses agent calls until your session ends. Nothing read from the device
  after the take goes back to the agents:
  - A run of the agents' still going on it (`run_steps`, `batch` or `run_goal`) stops before its
    next command or step, or as a step that read the device ends. It says what that step did, but
    not how its wait ended, and returns no screen and no reason about the screen. This includes
    the final read of a goal, even when the model gave no command. If the person takes control
    while the model starts, the goal reports `taken` without sending the opening screen. A model
    error after takeover also leaves the screen out.
  - A call that was waiting for the device's turn or for a person's approval is refused, and
    `build_and_run` skips installation if control changes during the build. Compiler errors
    before installation still reach the caller. A launch that already happened stays in
    the result, including in a batch. The same applies to a keyboard
    action or app installation. If control changes while a repeated step waits, the result
    can show the last input sent. It leaves out the condition, count and final screen.
    A tap, double tap or long press with `settle` and no `return_ui` still defaults to JSON
    with `screen_withheld`. A call that reads the screen to decide
    what to touch (its target, the back button, the keyboard's keys, an alert's buttons) asks
    again between that read and its first input. The same check follows measuring the display,
    reading the orientation or hinge position, and waiting for the last touch before closing
    an app. It also precedes a second slider drag, each picker tap and each later angle in
    `fold_timeline`. Tether checks again after reading a setting, language or preference
    it is about to change, and after preparing a file replacement or a device deletion.
    Tether rechecks the original hold after opening an emulator for a snapshot,
    before setting up device control or running a web inspector request, and
    between view inspection requests, including before changing a view.
    A batch checks again after the initial read for `repeat_until`. A declined approval
    still reports the refusal.
  - Any single call that ran for a second or more since the holder last let it through is asked
    about again when it ends, whether it succeeded or failed. If the device was taken, it fails
    with what it sent and that the device is no longer the agents' (in JSON, under
    `screen_withheld` or `outcome_withheld`): no screen, no diff, nothing else it read and not
    how its wait ended (whether an element appeared, whether the screen settled, how long it
    waited, whether a launched app drew or a scroll found its target). That covers failures that
    describe the screen (the elements a target matched, a target that never appeared, what a
    field holds after typing) as well as audits, alerts, web pages, logs and network traffic. A
    withheld screenshot or new agent review is never saved. A `settle` did nothing but wait, so
    it returns only that sentence. An edit cut short says how far it got (`Sent input to field 1
    of 2.`), never what the screen showed. A receipt for a picker tap, alert answer, slider
    drag, container scroll or rotation confirms only that the request reached the device.
    A scroll search confirms the first drag without revealing how many it needed or what
    it found. A hinge sequence reports how many angles it sent. A setting, boot, shutdown, restart
    or erase request keeps its receipt without reporting the resulting device state.
    A file write or snapshot request can report the name of the tool without exposing a
    path or contents. An interrupted key sequence reports how many keys it sent. An alert
    tap counts even if the alert stayed open. A refusal before input has no receipt.
  - With `largest_text`, an `accessibility_audit` checks control after reading the screen and
    before changing the text size. If refused there, it leaves the size alone and returns no
    audit. If control changes during the check at the largest size, it restores the size and
    returns only the audit from before the switch. When the size was already at its largest
    or cannot change, a withheld result contains no audit.
  - When the holder refuses a call or withholds its result, the caller loses its refs and
    diff baseline for that device. A call already in progress cannot put them back. Old refs
    fail with `stale_ref`. Until a fresh snapshot, the next diff lists the whole screen as
    added. If no call is refused or withheld, refs from before the takeover can still work.
  - Local agents share one set of refs. Each fleet agent keeps its own. A refusal affects only
    the caller's set. A person's browser reads, flow replays and review drafts stay separate.
    When the person submits a review with elements from the Mac or a browser, the local agents
    get refs for its latest screen, which becomes their next diff baseline. Discarding a draft
    or saving without elements leaves their baseline alone.

  - For gestures lasting a second or more, Tether checks control every quarter second.
    If control changes, Tether lifts any fingers it moves touch by touch and reports that
    the gesture stopped partway. This covers a swipe along a path, a drag (including the
    hold), a pinch and the scripted touches in `gesture`. A straight swipe or long press
    sent to the Mac as one request can finish, up to 60 seconds. Once the holder refuses
    the gesture, Tether skips any requested screen or wait.
    If the device fails to confirm delivery, part or all of the gesture may have
    reached it. Check the device before continuing. Never repeat input already sent.

  A call that ends within about a second of the take can still return a screen
  read in that second. A button hold or a string sent in one request can finish too.
  Tether rechecks the original session before each search drag, form tap, clear,
  text entry, hardware keystroke and separate Return. Giving back the device or
  reclaiming it under the same name cannot resume the interrupted call.

  Taking control through Web Remote needs protocol 14 on both ends. Each
  confirmation applies to one agent session or one period of absence. It
  cannot claim a free device or displace a replacement. While the Mac changes holders,
  the page disables the confirmation and keeps Settings closed. Canceling the prompt sends
  nothing. A late confirmation cannot reopen a picture from a different session.
  Older Macs and pages
  that both predate this check can still accept device-only confirmations.
  Upgrade the Mac and reload the page.
- **In the browser**, network requests, log lines and crash reports start with your
  device session. Asking for a longer history or opening an older report by ID
  cannot reach the previous session. Tether leaves out events without a reliable
  timestamp. For example, a physical iPhone lists only when a report file
  changed, so read those reports locally on the Mac. Local agents keep access
  to device history.
- **At the end of a session**, a simulator or emulator the session started is shut down; one that
  was already running is left running, and a real device is never turned off. Removing a pairing,
  or the invite a member joined with, ends that person's sessions at once. When the Mac's daemon
  stops, every session ends and what the sessions started is shut down; a daemon killed outright
  cannot, so what its sessions started keeps running.
- **Before the next person gets a device**, what the last session started on it ends, whether it was
  a person's session or the local agents'. A person's live pictures stop, and their tool calls, flow
  steps, app installs and media imports still waiting never run. A recording the session started on
  the Mac stops if it still runs (the movie stays on the Mac, offered to no one), a network capture
  it started stops if it still runs, with the device's network settings put back and its network
  conditions lifted, and a rolling frame buffer the agents started stops and its frames are dropped.
  Fleet flow video belongs to the specific session that started it. Ending the hold
  discards any unfinished transfer before handover. Reconnecting with the same agent
  name cannot resume it. A completed upload already in Runs follows run retention.
  A new recording or capture someone started on the Mac after the old one stopped keeps
  running, even if cleanup has to retry. The next session waits for any stop still in progress.
  A browser leaves an existing capture alone at the end of its session. An agent that calls
  `network_start` takes responsibility for that capture even if it was already running. The
  Mac stops that same capture when the agents' session ends. If setup fails,
  a later status check cannot transfer a new Mac capture to the agent. The Mac
  can still retry a pending route reset while the proxy is idle.
  Agents may set network conditions only on a capture an agent's `network_start` started
  or found running. The Mac app also applies this rule on devices outside Fleet.
  If the proxy setting could not be restored, `network_status` says to retry `network_stop`. The
  Mac retries the reset during cleanup even if capture is already off. A simulator that is shut
  down needs no reset: its proxy setting does not survive the shutdown.

  After approval, agents start or stop one recording, capture or buffer of each kind at a time
  on a device. The Mac checks the original session again before the operation begins. In a
  batch that includes one of these operations or sets network conditions, the check applies
  to every step. A pending approval
  cannot reclaim a released device, even if the same agent has started a new session.
  If the agent cancels or disconnects after dispatch, the Mac still waits for the result. Work that
  starts after the session ends is scheduled to stop before handover. A reply from a late start
  confirms only that cleanup is scheduled. A simulated location the session set stays as it was.
  The Mac waits for a call already sent to a device until its time limit plus ten seconds.
  After that, it starts cleaning up a browser session. For an agent session, it gives the
  outstanding calls up to one more minute to finish before stopping what the agents left
  running. Either way, the device stays unavailable until every call returns and cleanup
  succeeds. Other devices remain available.

  If a stop takes more than 30 seconds, the Mac keeps waiting for it. It never runs a second
  copy of the same cleanup alongside it. A late success counts as soon as it arrives. A stop
  that never returns keeps that device unavailable.

  Each failed stop has its own retry schedule. The first retry is due after 30 seconds.
  The delay doubles with successive failures up to ten minutes. A device change, such as an
  emulator booting, or the owner turning Fleet access off and on requests an immediate retry.
  If a retry comes due while the stop is running, the Mac retries when the stop reports failure.
  A new capture gets its own first stop, even if an earlier reset is waiting for a retry.
  An Android emulator must be running to reset its proxy.

  The Mac keeps retrying while Tether runs, even with Fleet access off. While access is off
  only the timer triggers retries. A device that boots meanwhile can stay unavailable for up
  to ten minutes or until the owner turns access back on. When the daemon stops, it waits up
  to ten seconds for calls still in progress.
- **Captured requests** are read per session: a member's Network tab shows only the requests
  that started after their session began and the cleanup after the last one was done, also from
  a capture started at the Mac. The person at the Mac and agents see every request.
- **During shutdown** the Mac refuses new holds, takeover, starts and removal for that
  device. Fleet reports it as unavailable. Other devices continue working. If shutdown
  fails, the Mac keeps refusing requests for that device for the lifetime of its session
  manager. Fleet also records outstanding shutdowns on disk for shared virtual devices.

#### Recover a shared device after interrupted shutdown

Before a browser, Fleet agent or local MCP or CLI agent can boot or restart
a shared virtual device through Fleet session admission, the joined Mac
creates an empty directory in
`FleetShutdown` under its state folder. A failed write prevents the
start. For a device taken cold, this marker stays in place through the
session and any handoff until shutdown completes. For a device already
running when taken, the matching restart callback clears it without
powering off the device. A named Fleet agent's boot callback has a
360-second window from admission. Other starts keep their 180-second
window. These limits do not extend the lease. Releasing during boot leaves
only the remaining time for the matching callback. An expired start remains
quarantined.

Local agents still share one holder on a Mac. A local callback cannot
complete a browser start, which requires the original connection. Named
agents must match their owner. A local tool that starts a guest outside
Tether bypasses these checks. This mechanism never shuts down physical
hardware.

A new session manager using the same state refuses a marked device even
if inventory lists it as stopped. The daemon uses its Mac state folder
(default `~/Library/Application Support/Tether/standalone`). The release Mac
app uses `~/Library/Application Support/dev.tether.Tether`. Different state
folders do not share these markers. Disposable workers have separate
provider and pool checks.

On a dedicated Android automation host that reuses existing AVDs, you
can limit how long a guest runs after daemon loss. Use an SDK supporting
`-idle-grpc-timeout` and start the daemon with authenticated gRPC enabled.

```sh
tether serve --hub https://hub.example.com --fleet-agent-access --fleet-agents-only \
  --android-only --fleet-avd-idle-exit
```

Only newly launched headless emulators get the SDK's 120-second gRPC
idle timeout. The daemon checks the child process, announcement and
listeners before refreshing it every 30 seconds. A failed start stops
refreshes. An extended daemon stall or repeated verification failure
can end a running session. Other gRPC clients can delay exit, and SDK
timers are approximate. In one local Android 15 test the process exited
about 230 seconds after daemon loss with the 120-second setting.
Already running guests keep their own settings.
Omit `--boot-avd`, private worker flags and forced ADB transport.

Exit preserves AVD data and the recovery marker. Check quarantine even
after the emulator exits. For clean sessions use disposable workers.

Run [`tether-fleet doctor worker --state-dir "$STATE" --json`](fleet-cli.md#check-a-host-locally)
as the host account against its original private state folder. A failing
`shared_cleanup` check can mean an active session, an interrupted shutdown
or an unsafe directory. It leaves every marker in place. A clear check
alone does not establish ownership or confirm shutdown.

For manual recovery, stop Fleet access and any daemons using that state.
Confirm the exact simulator or emulator and that its start and shutdown
operations have finished. Resolve the failure and confirm the guest is
stopped. The marker name is the lowercase SHA-256 digest of the native
device ID in NFC-normalized UTF-8 without a trailing newline. Use the
simulator UDID or emulator AVD name, never a hub session ID. Only after
confirming ownership and cleanup, use `rmdir` on that exact empty marker
and restart Fleet. Leave unknown, linked or nonempty entries untouched.
Never remove the parent folder to reset all devices.

Keep `FleetShutdown` and each marker owned by the account running the
Mac host with permissions `0700`. A running host checks the directory
against its open handle. If the directory moves, becomes a link or loses
its private permissions, new shared virtual device claims are blocked.
Restarts under an existing hold also require the original marker. A
replacement process cannot discover markers moved out of its state
folder. Preserve the original state and investigate before restarting.

A crash before the marker is written, unavailable storage, a changed
state folder or a device rename can leave cleanup untracked. Check the
native inventory after an unexpected exit. Fleet does not automatically
stop a previously running device on restart.

**Shared devices retain state.** Resuming a session continues the same hold. A new
hold changes who can control the device. Neither ending a session nor reinstalling
a build guarantees a signed-out app. A shutdown can preserve files, permissions and
credentials. An approved app reset only targets app data.
For tests requiring a clean environment, provision a fresh disposable virtual device
per job on an isolated Mac account, disable clipboard sync and retire it afterwards.
Fleet does not currently guarantee this isolation on a shared Mac. Never erase a
developer device as part of automatic cleanup.

Simulator.app and the person sitting at the Mac can still use any device; sessions keep the
fleet's holders apart, not the Mac's own user.

#### Simulator's window

Tether starts simulators without a window. With `tether serve --simulator-window`, or the setting
`simulator-window`, it also asks macOS to open Simulator.app, behind other windows, for each
simulator it starts. This is for someone at the Mac who wants to see the device while working on a
tool or a flow. It is off unless asked for, and `tether hub serve --join` takes it too.

- Tether does not bring the window to the front, and does not wait for it or fail a start over it.
- A Simulator.app that already runs shows the device as its own settings say.
- Closing the device's window, or quitting Simulator, can shut the simulator down under whoever
  holds it.
- Simulator.app shares the Mac's clipboard with its simulators unless you turn that off (Edit ▸
  Automatically Sync Pasteboard). On a Mac whose devices others hold, such as one joined to a hub,
  Tether opens no window while it is on, and says so.
- It shows the default device set only, so it is refused with `--device-set` or
  `TETHER_SIM_DEVICE_SET`, and with a single-use worker, whose simulator has a set of its own.

### Previews

A Mac can let the fleet page show a small still of each device nobody has taken. It is off by
default. Whoever runs the Mac turns it on:

```sh
tether serve --hub https://fleet.example.com --hub-token-file ~/hub-token --screen-previews
```

In **Devices**, choose the eye button beside a device to see its preview without
opening a session. Close the preview or switch tabs to clear the picture. The still can
be up to a minute old. The hub asks the Mac at most once in ten seconds.
There is no still of a device that is off, starting, held by a person, being cleaned up or
connected by USB, and the page is not told which it is. A device an agent drives can be pictured,
as anyone can already watch it by opening it. The Mac app does not offer previews, and neither does
a Mac started with `--fleet-agents-only`. A Mac whose live views are off (`--watching off`) refuses
the option. [Security](fleet-security.md#what-the-hub-can-and-cannot-see)
says who sees a still and how long the hub keeps it.

### Simulators and the Mac's clipboard

Simulator's **Edit ▸ Automatically Sync Pasteboard** gives every simulator the Mac's clipboard.
With it on, whoever holds a simulator on a shared Mac can paste in it what was last copied on that
Mac, by anyone, and what they copy there reaches the Mac and the other simulators. `tether serve`
says so once as it starts, in its output and in the daemon's log, when it keeps sessions and the
setting is on. Turn it off in Simulator, or with
`defaults write com.apple.iphonesimulator PasteboardAutomaticSync -bool false`; Tether reads the
setting and never changes it.

### Live picture quality

In the inspector, open **Info ▸ Session** to check the frame rate, latency and decoder.
**Smooth** means the browser decodes H.264 through WebCodecs. **Standard** uses Tether's
software H.264 decoder on the viewing computer. Click the info button beside **Standard** or
**JPEG** to see why the browser switched and how to [change the codec](remote.md#browsers-and-the-stream).

The browser requests a picture sized to its window, zoom and display density. The hub also
suggests a limit on the longer side of the picture, based on the browser's connection:

| Connection to the hub | Additional limit |
| --- | --- |
| Loopback, or a private or link-local address over HTTPS | None |
| Private or link-local address over HTTP | 1,280 pixels |
| Other addresses, including `100.64.0.0/10` | 1,000 pixels |

Use HTTPS or localhost for the browser. The HTTP classification does not enable remote access
over plain HTTP. Behind a proxy, [configure trusted proxies](fleet-proxy.md) for the hub to
see the original address. Each browser gets its own stream, so watching from another network
doesn't change the holder's picture. These suggestions are not access controls.

Fleet browser streams default to at most 30 fps on Android and an adaptive H.264 target up to
8 Mbit/s on Android, iOS and iPadOS. See [stream settings on the Mac](remote.md#browsers-and-the-stream)
to adjust these values or set a resolution limit for every browser. A Mac keeps its limits of frame rate and
size in [its settings file](fleet-configuration.md#the-picture-a-browser-gets).

When **Capture Keyboard** is on, Tab still moves between focused toolbar buttons.
Use Space or Return on **Release Keyboard** to stop sending keys. A button over
the picture, such as **Unlock**, takes the click itself. Start a swipe or pinch
on the picture clear of those controls.

If a booked emulator turns or changes size during startup, the page waits for a
picture of the new screen. If the connection falls behind and input stops, check
the device and booking before issuing another action. The page never resends
buffered input on a new connection.

### Device sound

A Mac started with `tether serve --hub … --device-sound` lets the person holding a device hear it
in the page; someone watching another person's device gets the picture and no sound, and the page
says why. While someone holds a simulator on such a Mac, Tether records it and so keeps it silent
on the Mac, whether or not they listen, so an office Mac does not play the devices people use from
afar. The sound travels inside the same end-to-end encrypted connection as the picture, at most
about 100 kbit/s per listener, and the hub forwards it as it forwards everything else, without
reading it. The first simulator recorded makes macOS ask the Mac's user for System Audio Recording
([Sound](remote.md#sound)); answer it once at the Mac before leaving it to the fleet. `tether hub
serve --join` starts its own Mac without sound unless given `--device-sound`.

For voice tests, separately enable `--browser-microphone` on `tether serve --hub …` or
`tether hub serve --join`. Only the holder of a supported device can send audio from a browser.
Each session starts with the microphone off. See [Browser microphone](remote.md#browser-microphone)
for browser permissions and the additional simulator setup.

### What works during an offline test

On an iPhone or iPad simulator, **Take Offline** can block new external connections.
Open a **new socket** to test it. A new request can reuse a connection that is still open.
Read the scope before interpreting a result.

| Active restriction | What to expect |
| --- | --- |
| Simulator filter | New external sockets attributed to that simulator are blocked, including those from its extensions. Existing sockets, loopback, UDP port 53 and traffic the Mac cannot attribute still pass. TCP port 53 has no exemption. |
| Selected app only | The restarted app can close existing external connections and report loss of connectivity. Its loopback connections remain available. Widgets, extensions, separate web view processes and other apps keep their own network access. |
| Both | The simulator filter applies even if the app cannot confirm its own changes. Check `appTold` and the reported `appParts` before relying on reachability or Swift path callbacks. |
| Android airplane mode | Wi-Fi can stay on. Check the device report and restore the setting before handing the device back. |

**Bring Online** releases the simulator restriction. Check connectivity separately.
If the scope changes or the Mac loses confirmation, repeat affected tests.
[Offline tests](simulator-network.md) covers supported hosts, app notices and recovery.

#### Checking the optional Mac package without installing it

1. On a build Mac, use [the staging procedure](simulator-network.md#building-the-optional-app)
   with `--stage-only`. Check that **Tether Network.app** contains `TetherNetwork`
   and its system extension contains `TetherFilterService`. Both bundles require
   macOS 26 or later and the same positive `TETHER_FILTER_BUILD` (up to nine digits).
   The current control protocol is version 1. Staging produces no installable release.
2. For an existing signed candidate, check both signatures separately with
   `codesign --verify --strict`. Confirm Developer ID Application signatures from
   the host's team and the identifiers `dev.tether.Tether.Network` and
   `dev.tether.Tether.Network.Filter`. Check both content filter entitlements,
   the shared app group, the manager's installation entitlement and the stapled
   ticket. Reject mismatched builds, missing signatures or unsupported versions.
3. Verify the [installation guide](simulator-network.md#set-up-the-host) and
   [removal steps](simulator-network.md#update-recover-or-remove) match the candidate.
   Stop before installation. A package check proves neither approval on the target Mac
   nor traffic blocking.

### Members and the hub

- **Who a member is.** When the browser needs a pairing, the hub asks the Mac for one on the
  member's behalf. The Mac opens a code only for a member the hub names and lists in the members
  it sent last, refuses a request that names nobody, and keeps an opaque member identifier and
  display name with the pairing. It keeps such a pairing in memory only: it ends when the Mac
  leaves the hub or `tether serve` stops, and the fleet page pairs the browser again the next
  time the member opens a device on that Mac.
  An individual account has its own browser keys, separate from other accounts on the same
  browser. Without accounts, everyone using one shared invitation is the same person to the Mac.
- **The Mac trusts the hub** about who its members are: it cannot check that the browser behind
  a pairing is the member the hub names. That is the same trust a Mac gives a hub when it joins
  it, since the hub already decides who may reach the Mac at all.
- **Removing an invite** ends the sessions of everyone who joined with it at once: the hub tells
  each Mac which members it still has whenever the fleet changes, and a Mac ends the sessions of
  members no longer listed, forgets their pairings and disconnects their browsers. A member who
  is let in again pairs anew the next time they open a device on that Mac.
- **One grace period per fleet.** The hub sends its grace period (`--session-grace`) to each Mac
  when the Mac connects, and the Mac uses it instead of its own option. A Mac that is not joined
  uses `tether serve --session-grace`. A Mac that the hub counts as gone, after 45 seconds of
  silence, keeps its sessions for this long all the same: see
  [the two graces](fleet-configuration.md#a-lost-connection-and-the-two-graces).
- **What the hub is told.** Each Mac reports, with each device, whether it is free, held or
  waiting for its person, who holds it (a member by the hub's id, someone at that Mac, or an
  agent), since when and, for a waiting session, until when. A person who paired at the Mac
  itself is never named to the hub, only "someone at that Mac", and agents are never named.
  With sessions, the hub counts a device as free when nobody holds it and it is not unavailable,
  whether it is running or not.

## When a Mac is full

A Mac that keeps one person per device also says no when it is full, so a busy Mac stays usable
for the people already on it. Nothing here applies to a Mac that keeps no sessions.

- **The load limit.** While the Mac's processor or memory use is over the limit, 80% unless the
  hub says otherwise (`--load-limit`, or `off` for none), nobody gets a free device on it: the
  page and the agent are told "This Mac is too busy to take another device now: its processor is
  over 80% in use. Try again later, or pick another Mac." Whoever holds a device keeps it.
  Processor use does not count while a device on the Mac is starting, since a boot fills the
  processor for a minute. Over the limit on memory alone, a person may still take a device that is
  already running, which needs no more memory; an agent may not. The Mac decides by the same
  readings it reports to the hub; with no reading in the last 15 seconds, it refuses nothing.
- **One device starts at a time**, or as many as the Mac's `starts-at-once` says. A second start
  waits for the first to finish, at most a minute, then goes ahead anyway; the person sees "Another device is starting on this Mac; yours is
  next." in the device's place and on the fleet page. A person's start goes ahead of an agent's.
  An agent's boot, restart or erase waits the same way, at most 30 seconds: its answer then says
  how long it waited, or, if the Mac is still busy, that nothing was started and to try again in
  about 30 seconds. A start also waits, with a sentence of its own, while the Mac is
  [short of memory](#when-memory-is-short), for at most the same time.
- **Fleet flow runs.** Instead of keeping a stopped device in the Mac's queue, the CLI releases
  it and waits between attempts. `--admission-timeout` sets the budget per
  worker (600 seconds by default). See [Run on a fleet](flows.md#run-on-a-fleet) for the limits
  and how parallel runs handle timeouts.
- **The agents' cap.** Devices the agents started and still hold count against a cap: half the
  Mac's memory in gigabytes, at least 1 and at most 8, an Android emulator counting as two (the
  hub's `--agent-devices`, or the Mac's own `tether serve --agent-devices`, sets another). Devices a
  person started, and devices that were already running when the agents took them, never count.
  A cold start still counts while the Mac waits for running inventory. A failed
  start can look the same during this interval. Release the device to return
  capacity, or wait for expiry or eligible idle cleanup.
  A named Fleet lease keeps its place until release or expiry, even when
  the most recent renewal was more than a minute ago. To make room, the Mac
  can free devices held by its local agent for more than a minute without a
  tool call, longest idle first. A device still shown in any connected
  browser is ineligible for this eviction. If that cannot free enough capacity, the Mac
  refuses the start. A refused queued start returns a still-stopped device
  to the pool when no boot is pending. An already-running device remains held.
  Release devices you have finished using.
- **One limit per fleet.** The hub sends its load limit and cap to each Mac when the Mac connects,
  and the Mac uses them instead of its own options; a Mac's own `--agent-devices` still wins over
  the hub's cap. A Mac that is not joined uses `tether serve --load-limit` and `--agent-devices`.

The fleet page shows a Mac over the limit with the reason, in words as well as colour, and a
shut-down device on a Mac over the limit on memory as one that cannot be started now.

### Limits of a Mac

The Mac's owner can say how many devices run there and how much memory they leave free. Nothing is
limited until a setting says so ([all of them](fleet-configuration.md#limits-on-what-runs)):

```sh
tether serve config set ios-devices 4
tether serve config set android-devices 2
tether serve config set reserve-memory 8G
tether status
```

- **Everything counts.** Every simulator and emulator that runs takes a place, also one started in
  Xcode or a terminal and one this Mac does not offer. So does a start in progress, and two starts
  never both get the last place.
- **Nothing is ever stopped for a limit.** The limits decide about new starts only. After a limit is
  lowered, or when someone starts a device outside Tether, `tether status` and the fleet show the Mac
  as over the limit until devices end.
- **A start with no room waits, then is refused.** It waits as any start does, people first: a person
  a minute, an agent 30 seconds. The refusal begins with the reason, which programs can match, and
  nothing was started:

| Reason | The limit |
| --- | --- |
| `ios_limit` | `ios-devices` |
| `android_limit` | `android-devices` |
| `running_limit` | `running-devices` |
| `memory_budget` | `reserve-memory`, by the estimates in `device-memory` |
| `agent_limit` | `agent-devices`, by the weights in `device-weight`; an agent is refused at once |

- **A booking waits in the hub's queue** for as long as it asked to, and says why in `code`. A
  device that already runs can be taken at any time: it needs no new place.
- **A longer start.** With `ios-start-timeout`, `slim-start-timeout` or `android-start-timeout` a start
  has that long in all, and a hub and `tether-fleet` wait for it. An older hub waits 6 minutes, and
  then the shorter time counts. A start that runs out of time is shut down when it began the boot.
- **Creating devices.** At `existing-simulators` or `existing-emulators` Tether creates no more of that
  kind, and says so. It deletes none.

`tether status` on the Mac shows how much runs, each limit, what agents keep and what stops the next
start; `tether status --json` has the same under `capacity`, and so does the Mac's entry in
[`GET /api/fleet`](fleet-api.md#shape-host).

### Devices nobody uses

A Mac can tidy up after itself. Both settings are off until its owner sets them
([values](fleet-configuration.md#time-disk-and-pressure)):

```sh
tether serve config set idle-shutdown 30m
tether serve config set idle-delete 7d
```

- **`idle-shutdown`** shuts down a simulator or emulator that this `tether serve` started. One that
  already ran, or that Xcode, Android Studio or a terminal started, keeps running. After a restart of
  `tether serve` the devices that still run are left alone.
- **`idle-delete`** deletes a simulator or emulator that Tether made on this Mac: created, copied or
  duplicated through the page, the `tether` command or an agent. Tether writes down each one as it is
  made, with its ID, name, folder and creation time. A device that is not in that record, or no longer
  matches it, is never deleted. Rename a device to keep it.
- **Unused** means that nobody holds, shows, records, starts, copies or waits for it, in the browser,
  through an agent or at the hub, and that no agent called a tool on it. Any use starts the time again.
  Before a deletion the Mac closes the device to everybody and checks all of it again. In a fleet it
  also asks the hub whether somebody waits for the device. Without an answer, from a hub of an older
  version for example, the device stays, and the Mac tries again ten minutes later.
- **A device you use outside Tether** counts as used when that changed its files, as a start in Xcode
  does. A window of the Tether app or Simulator that only shows a device Tether started here is not
  seen, so choose `idle-shutdown` with that in mind.
- The Mac watches a device for at least ten minutes before it deletes it, whatever its record says, so
  neither a restart nor a clock that jumps costs a device.

The Mac's output names each device it shut down or deleted (`idle_shutdown`, `idle_deleted`), and once,
with the reason, one it left alone (`idle_kept`). Saved devices and single-use workers have
[their own rules](fleet-disposable-workers.md); these settings never touch them.

### Shutting everything down

`tether shutdown --all` on the Mac shuts down the simulators and emulators that the running Tether
started there. It lists them and asks first:

```sh
tether shutdown --all                  # list, ask, shut down
tether shutdown --all --yes            # do not ask
tether shutdown --all --include-held   # also what somebody uses: ends their sessions
```

- **What somebody uses** is named with who uses it (a person, an agent, a recording or a browser that
  shows it) and keeps running. `--include-held` ends those sessions first, tells the people on the
  page and stops what their sessions left running. It always asks, so it needs a terminal and refuses
  `--yes`. It ends only the uses it listed: a device that somebody else took since keeps running and is
  named as "in use by someone else now", and the others still shut down. A device you used through an
  agent or the `tether` command counts as held by an agent until that session ends;
  `tether release <device>` ends it at once.
- **What something else started**, such as Xcode, Android Studio or a terminal, is listed separately
  and never shut down. So is a device from before the last start of `tether serve` or the app.
- Each device is checked again right before it is shut down. One that was taken, or started again,
  since the list keeps running and is named with the reason.

`--json` prints what was shut down, skipped, not started here and still running. The exit status is 0
when every chosen device is off, 1 when one is still running, 4 when you answered no and 7 when nobody
was at a terminal to ask. The command works on the Mac itself, never over `--url` or through the hub.

### When the disk fills

A Mac keeps 4 GB of its disk free, or as much as its owner says:

```sh
tether serve config set free-disk 20G
```

- **Below it, nothing begins that fills the disk**: creating, copying or duplicating a device, building
  a shared cache, installing an app, a recording or a flow's video, adding media, saving an emulator
  snapshot, copying files to a device or an app, a file kept for a hold,
  [a command in an emulator](fleet-device-control.md#run-a-command-in-an-emulator), and a single-use
  worker. The answer starts with `insufficient_disk`. On this Mac it also says how much is free and
  how much stays free; through a hub it does not. An install is refused before anyone is asked to
  approve it.
- **Nothing that runs is stopped.** A recording goes on, an upload that began finishes, a held device
  stays held, and a device that is there can still start.
- **With `idle-delete` on**, the devices it may delete go before their time while the Mac is short of
  space: the one unused for longest first, one at a time, until there is room. Every other rule above
  still holds, and a device stays for an hour after its last use, or for `idle-delete` when that is
  shorter. Anyone who holds a device can fill the disk, so with `idle-delete` on, a device may go an
  hour after its last use. Rename one that has to stay.
- The home folder's volume counts, and those of the state folder and the device set where they are on
  another one; the fullest decides. When the Mac cannot read how much is free, nothing new begins, and
  nothing is deleted either.

### When memory is short

macOS says how short of memory it is: normal, warning or critical. A Mac that keeps sessions, as every
Mac of a fleet does, lets device starts wait while the pressure is critical. Its owner can choose:

```sh
tether serve config set pressure warn
tether serve config set pressure off
```

- **A start waits as any other does.** The device's place says "This Mac is short of memory; your device
  starts as soon as some is free, within a minute." A person's start goes ahead after that minute. An
  agent's is refused after 30 seconds with an answer that starts with `low_memory`, and nothing was
  started. A booking waits in the hub's queue and names `low_memory` in `code`.
- **Nothing that runs is stopped**, and a device that already runs can be taken and used.
- Where macOS does not say how short memory is, starts wait at 95% of memory in use.
- `warn` is early: macOS reports a warning on many busy Macs that still have room. For an amount of
  memory to keep free, use [`reserve-memory`](#limits-of-a-mac).

Devices that a [warm worker](fleet-disposable-workers.md) starts ahead of a booking have limits of their
own, `warm-pressure` and `warm-free-memory`, so that a booking somebody waits for goes first:

```sh
tether serve config set warm-pressure warn
tether serve config set warm-free-memory 20
```

### A command that takes too long

Every tool has a limit of its own, which fits what it does: a launch waits 30 seconds for the app to
draw, a wait as long as it was asked to. The owner of a Mac can set one more above them all:

```sh
tether serve config set command-timeout 2m
```

- **It counts one command on one device**, and the time it waits for its turn there. In a batch or a
  flow, every step counts by itself. The time a person takes to approve a command does not count.
- **At the limit the command is stopped.** A gesture lifts its fingers. The answer says that the command
  may have taken effect, so look at the device before you repeat it; through a hub the code is
  `outcome_unknown`. An install may still finish on the device.
- **Not counted**: starting, restarting, erasing and shutting down a device, giving it back, ending a
  recording, and an Xcode build. Starts have
  [limits of their own](fleet-configuration.md#limits-on-what-runs).

### Service tiers of a Mac

A simulator can start with fewer background services: `stock`, `lean` or `slim`
([what each leaves out](flows.md#run-on-a-fleet)). The Mac's owner says which of them a start may ask
for, and which one it gets when it does not say:

```sh
tether serve config set service-tiers stock,lean
tether serve config set service-tier lean
tether serve config set slim-keep push,photos
```

- A run that asks for a tier passes over a Mac that does not accept it. `tether-fleet devices explain
  --service-tier slim` marks such a device `incompatible` and names what is missing.
- A Mac that gets such a request anyway, from an older client for example, refuses before it starts,
  restarts or shuts down anything, with the reason `service_tier_unavailable`.
- iOS and iPadOS before 18.5 have `stock` only, and so do Android emulators until the Mac's owner
  [lets a start choose for them](#service-tiers-of-android-emulators). A run that asks for `lean` or
  `slim` uses such a device as it is and says so. Add `--strict-tier` to leave those devices out.
- What a start gets, first match: the tier it asks for, Restart as Slim or Full, the way chosen for this
  simulator before (if the Mac still accepts it), `service-tier`, and last the Slim Simulators setting.
- `service-tiers` without `stock` needs a `service-tier`, since a plain start would otherwise be refused.

#### Service tiers of Android emulators

An Android emulator can start without the Google apps that came with its system image and that an app
under test rarely needs. That changes what is on the emulator, so it is off until the Mac's owner
chooses it, apart from the choice for simulators:

```sh
tether serve config set android-service-tier lean
```

- **The value** is the tier of a start that names none, and lets a request name another one of
  `service-tiers`. `stock` starts emulators with all their apps and only lets a request choose. `off`,
  the default, refuses a request for a tier.
- **`lean` and `slim` are the same** on Android. Both turn off, where the image has them, the Google
  app with the assistant, Maps, Photos, Gmail, Calendar, YouTube, YouTube Music, Drive, Digital
  Wellbeing and Android Auto. Play services, Play Store, WebView, Chrome, the launcher, the keyboards
  and the contacts, phone and messages apps stay on, and so does any app that is the emulator's
  launcher, keyboard, WebView or package installer.
- **`--keep`** leaves some of them on: `assistant`, `maps`, `photos`, `mail`, `calendar`, `youtube`,
  `music`, `drive`, `wellbeing`, `car`. A device without a feature you name, such as an emulator asked
  to keep `push`, does not fit. `--except` is for simulators only.
- **It is done before the device is offered**, after Android has started, and checked. A start that
  asked for a tier the emulator did not take fails, with the apps back on. The Mac's own choice does
  not stop a start; the device's row says how it runs.
- **The apps stay off over a restart of Android**, and in the state the emulator saves. The next start
  by Tether that does not ask for the tier turns them on again, also after you set the option to `off`.
  An app that somebody else turned off is left alone. An emulator that already runs is not changed.
- **A disposable worker's emulator** is nobody's own, so a request may always choose its tier. It takes
  `--android-service-tier` too, as an option, a variable or from the file in its state folder: `lean`
  starts each new device so, and `off` refuses requests.
  [A worker on a Linux machine](fleet-configuration.md#an-android-worker-without-a-mac) offers no tiers.

### Ending a session from the hub

Above the list of devices, the fleet page shows a member the sessions that wait for them on every
Mac: the device, its Mac and the time left, the one that ends soonest first. **Resume** opens the
device on its Mac's page, from any browser the member joined with, and **End** ends the session
without opening the device:
`POST /api/hosts/<id>/end-session` with `{"device": "<device id>"}`, from the hub's page (a
member's cookie, same origin). The hub asks the Mac, which ends the session only if the member the
hub names holds it, frees the device and shuts it down if the session started it; any browser of
that member still showing it is told so. The hub answers 200 with `{"ended": true}` when it is done, and 409 with the
Mac's sentence when it is not (no such session, or someone else's), or when the Mac cannot be
asked (not connected, or a Tether from before this, which cannot end a session from the hub).
