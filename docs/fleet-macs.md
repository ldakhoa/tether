# Adding and watching Macs

Connect Macs to the hub of a [fleet](fleet.md), share their real devices, and see how loaded each
one is.

## Adding Macs

### Check the machine before joining

Choose the checks for the work the machine will do. Each accepts `--json` and leaves devices stopped
if they were stopped before the check.

| Role | Check | What it establishes |
| --- | --- | --- |
| Hub only | `tether-fleet doctor hub` | The local port is available or a healthy hub already answers. A hub needs no Android SDK. |
| Worker | `tether-fleet doctor hub --hub https://fleet.example.com` | The hub answers from this machine. Authentication and device access still need a separate check. |
| Android worker | `tether-fleet doctor android --serve` | The worker has the tools, compatible image, acceleration and space needed to serve an emulator. |
| Hub and device tools | `tether-fleet doctor` | The local hub port and the device tools for this operating system are checked together. Review each failed check separately. |

At a local terminal use `tether-fleet setup ios` on a Mac or `tether-fleet setup android` to review
each proposed change. With redirected input, redirected output or CI, setup only reports the steps.
An unselected target on Linux leaves setup incomplete. Choose Android explicitly if needed.
For unattended lending, first prepare the tools, then choose the devices and permissions at
[join](#join-with-one-command). A link is for one enrollment. Check status before repeating it.
For Linux and WSL, an unattended rerun keeps the saved Android images. If one is missing, the
previous configuration stays in place. Restore the image or explicitly select installed versions
with `--android`. Use `tether-fleet join leave` to stop lending from that machine.

Android setup shows the compatible package or the required processor architecture. If you approve
appending SDK exports to an existing nonempty `.zshrc` or `.bashrc`, setup first saves a private
copy beside it with the suffix `.tether-backup`. An existing backup is preserved. Open a new shell
to use the settings. Repeating setup skips exports already present. To undo the edit, compare the
files and restore the earlier settings while keeping any later changes.

### Join with one command

In **Settings → Hub → Macs & links**, an administrator types a name for the Mac twice and gets a
command to run on it. `tether hub host add "Studio Mac"` on the hub's computer prints the same one:

```sh
tether join 'https://fleet.example.com/join-mac#SECRET'
```

The page keeps the secret part covered. **Copy** copies the whole command, and the eye button shows it.
A new Mac needs the command-line tools first: `brew install --formula ldakhoa/tether/tether`.

On a Linux machine or a Windows PC the same link goes with `tether-fleet join`: see
[Join with one command](fleet-disposable-workers.md#join-with-one-command) for those.

It lists the Mac's simulators and emulators. Tick the ones the fleet gets, press Return, and turn on
what else you allow:

```text
Which devices should the fleet get?
❯ [x] iPhone 17 Pro   iOS 27.1
  [ ] iPad Air        iOS 27.1
  [ ] Pixel 9         Android

↑↓ move   Space choose   a all   Return next   q cancel
```

```text
What else is allowed?
❯ [ ] Agents can control them
    [ ] Agents can keep files for them on this Mac   (deleted when they are done)
    [ ] Agents can connect localhost ports
    [ ] Agents' own programs can watch and touch them live
  [ ] Install apps   (an app in a simulator can read your files)
  [ ] Show screenshots on the fleet page   (of devices nobody has taken)
  [ ] Hear their sound   (for simulators, macOS has to allow recording it)
  [ ] Fleet administrators can update Tether on this Mac
  [x] Start by itself when I log in

↑↓ move   Space switch   Return finish   b back   q cancel
```

Everything you can allow is off until you turn it on. A script names it with `--allow`:

| Switch | `--allow` | Same as `tether serve` with |
| --- | --- | --- |
| Agents can control them | `agents` | `--fleet-agent-access` |
| Keep files, connect ports | `files`, `ports` | [`--fleet-agent-files`, `--fleet-agent-ports`](fleet-files-and-ports.md) |
| Agents' own programs | `screen` | [`--fleet-agent-screen`](fleet-device-control.md#show-a-held-device-in-your-own-program) |
| Install apps | `installs` | `--allow install_app`; see [what an installed app can reach](fleet-security.md#what-an-installed-build-can-reach) |
| Show screenshots | `screenshots` | [`--screen-previews`](fleet-sessions.md#previews) |
| Hear their sound | `sound` | [`--device-sound`](fleet-sessions.md#device-sound) |
| Update Tether | `updates` | [`--hub-updates`](fleet-operations.md#update-tether) |

- **A simulator's sound needs a permission.** macOS asks for it on behalf of the terminal, so turn on
  `sound` with `--foreground` and allow it there. Emulators need none.
- **The link works once, within an hour.** `tether join` uses it only after you have chosen, and
  exchanges it for a token of the Mac's own, which it keeps in a file only you can read. If the link
  ran out, remove the Mac and add it again.
- **Everyone in the fleet can use what you tick, without asking you.** Everything else on the Mac
  stays out of sight ([Offering part of a Mac](#offering-part-of-a-mac)). Real devices are never
  offered this way.
- **Run `tether join` again to change the list.** Without a link it changes this Mac and adds no
  second one. Your answers from last time are ticked. `--allow` replaces what was allowed before.
- **It runs beside the Tether app** and beside a `tether serve` of your own, with a folder, a port
  and a socket of its own. Do not offer a simulator here that another of them offers to the same
  hub.
- `tether join status` says what the Mac offers and whether it is joined now. `tether join leave`
  stops it and deletes the token; an administrator then removes the Mac from the hub.
- With "Start by itself" off, or `--foreground`, it runs in the terminal until Control-C.

A script names everything in options:

```sh
tether join 'https://fleet.example.com/join-mac#SECRET' --devices 'Test iPhone,Test Pixel' --allow agents,screenshots --yes
```

`--devices all` offers every simulator and emulator, later ones included. Behind an [access
proxy](fleet-proxy.md), set the headers file in both `TETHER_FLEET_HEADERS_FILE`, for the link, and
`TETHER_HUB_HEADERS_FILE`, for the Mac.

To lend devices that are made for each borrower instead of your own, use
[`tether lend`](fleet-lend-and-borrow.md). For any other option of `tether serve`, join [with a
token](#join-with-a-token).

### After joining

Removing a Mac ends its sessions and revokes its token.

The same page previews updates for selected Macs. Check which workers update together
before starting. By default each Mac waits until its agents finish. Use **Latest update**
to check progress after reopening the page.

### Join from the Mac app

In **Settings ▸ Remote**, turn on **Allow Remote Control**, choose **Join Fleet…** and paste the command
or its link. The same sheet lets you choose which simulators and emulators the fleet gets. See
[Joining a fleet](remote.md#joining-a-fleet).

### Join with a token

The dialog that shows the command, and `tether hub host add`, also show a token, once. It stops
working once the command is run, so use one or the other. Give the token privately to the person
operating that Mac. In Tether's
**Settings ▸ Remote**, enable **Allow Remote Control**, choose **Join Fleet…**, turn on **Use a host
token instead**, and enter the hub address and that host token. Neither LAN nor Tailscale access is
required. Use **Allow Fleet Access** to pause or resume. See
[Joining a fleet](remote.md#joining-a-fleet) for pairing changes, token storage and which devices are
shared.

Alternatively, to run a standalone host (including the [experimental Intel source
build](standalone.md#intel-macs)), keep the token in a file only you can read and start:

```sh
chmod 600 ~/.config/tether-hub-token
tether serve --hub https://fleet.example.com --hub-token-file ~/.config/tether-hub-token
```

The token can come from the `TETHER_HUB_TOKEN` environment variable instead, never from the
command line, where other users of the Mac would see it. `tether serve` refuses a token file that
other users can read, and says how to fix it.

Keep client credentials out of the host's environment. After reading
its host token, the joining daemon removes `TETHER_HUB_TOKEN`,
`TETHER_HUB_API_TOKEN`, `TETHER_HUB_RUN_TOKEN` and `TETHER_AUTH_TOKEN`
before launching children such as emulators. This does not scrub
other secrets or change the environment of already running processes.

The Mac stays joined until `tether serve` stops; the hub then shows it as not connected at once.
The terminal (and `--json`) says when the Mac joins, under the name the hub knows it by, when the
link drops and comes back, and when the hub refuses the Mac. A token the hub does not know, for
example after `host remove`, is reported once with what to do, and the Mac asks the hub again
only every few minutes. A hub that cannot be reached, because it is stopped or its name does not
resolve, is reported once with the cause, the address and that the Mac keeps trying; a name that has
not resolved after 10 seconds counts as a failure.

While it is joined the Mac stays awake (see [Staying awake](#staying-awake)).

Two things are the choice of the person at the Mac: [which of its devices the fleet
gets](#offering-part-of-a-mac), and whether the person who holds one [hears
it](fleet-sessions.md#device-sound). A simulator's sound needs a permission from macOS, which
someone at the Mac gives once.

The hub serves the page, so the Mac serves only the three addresses the hub asks it for, on its
loopback port. It needs no built browser page for that, and opens no pairing code of its own at
startup.

`--network` and `--tailscale` (in the app, **Allow on This Network** and **Allow over Tailscale**)
still work on a Mac that is joined: the Mac then also accepts connections on the local network or
its tailnet, as a Mac of its own does, and those connections do not pass through the hub. Pairing
there still takes a code from the Mac or the hub, and a pairing made through the hub still ends
when the hub no longer lists its member. On a Mac that serves a fleet, leave both off unless
people need to reach it on that network.

What joining grants:

- **Every member of the hub can pair a browser with this Mac without anyone at the Mac
  approving.** Starting with `--hub` is that consent. The terminal names who paired ("Design team
  (Chrome on Mac)"), never the code.
- **A pairing made through the hub belongs to the member it was made for, and lasts only while
  the Mac is joined.** The Mac opens a code only for a member the hub names and lists among its
  current members, and refuses a request that names nobody. It keeps such a pairing in memory
  only: when the Mac leaves the hub or `tether serve` stops, the pairing ends, the browser says
  the link is no longer available, and choosing the device again in Devices pairs it anew. When
  the hub's list of members no longer names the member, the Mac also forgets their pairings and
  disconnects their browsers; a connection to the hub that drops and comes back forgets nobody.
  Pairings made at the Mac itself are kept as before.
- What a paired browser may then do is unchanged: tools that ask still ask in the terminal, unless
  `--allow` approves them for the run.
- The Mac holds one pairing code at a time. A member who asks while a code opened in the last 20
  seconds, for another member or by someone at the Mac, is still unused waits up to 10 seconds
  for it to be used, then is told to try again, so nobody is given a code that another request
  has already replaced. A code older than that was given up on, and the request replaces it.
- The Mac never shows or hands out a code the hub opened for a member, so nobody at the Mac pairs
  as that member. While such a code opened in the last 20 seconds is unused, the member's browser
  is probably about to use it, and the Mac leaves it: `tether remote browser` and an agent's
  `start_browser_pairing` are refused with a sentence saying so, on `tether serve` and in the Mac
  app alike, and so is **Open in Browser** in the Mac app. A member's code older than that is
  replaced. Such a refusal holds the next code for the Mac: for 20 seconds after it, or until
  someone at the Mac has a code, a member who asks is told that someone at this Mac asked first
  and to try again in a few seconds, so members who keep asking cannot keep the Mac's own
  requests out. The Mac app's pairing sheet says that a hub member is pairing a browser with this
  Mac instead of showing a code, and shows a code of its own once the member's is used, ends or
  has gone unused for 20 seconds. Meanwhile it asks again every second, so the next code stays
  held for it. **Show a New Code** replaces the member's code at once, which stops it from
  working.

The Mac's devices reach the fleet page as they change: a device that boots, shuts down, appears or
goes away shows there without a reload.

`tether-hub host list` lists the Macs; `tether-hub host remove "Studio Mac"` removes one,
disconnects it at once and stops its token from working. The Mac is told it was removed, that
its link to the hub can be stopped, and that it needs a new token to join again. A connection
opened with the old token
before the removal is refused when it says hello, so it can neither join nor push out the Mac
added again under the same name with a new token. The hub can also remove Macs that
[stay away](fleet-operations.md#macs-that-stay-away) for a number of days you set.

### Real devices

Joining a hub shares simulators and emulators by default, **not** a phone someone plugs in
to charge. Every member can pair without asking the person at the Mac. Use a dedicated test
device: anyone with access to its screen can see and capture notifications and other private data.

To share **one device** from the Mac app:

1. Join the fleet in **Settings ▸ Remote** and wait for **Connected**. Leave **Allow Fleet
   Agents** off. Connect an iPhone, iPad or Android device by USB and unlock it. Trust the Mac
   or authorize USB debugging when asked. Confirm that the mirror works in Tether first. For
   iPhone or iPad input, [set up control](devices.md) before sharing.
2. In **Settings ▸ Remote ▸ Fleet**, check the device name and the last four characters of its
   ID, choose **Share…**, check the hub address and confirm **Share Device**. The fleet sees
   the model and a temporary ID, not the device's personal name or serial number. Paired clients
   on this Mac's fleet connection can mirror, take screenshots and send supported input. They
   cannot use this permission for debugging tools, app installs, sound or fleet automation.
3. Choose **Stop Sharing** next to that device to withdraw it without disconnecting other
   devices. Access also ends when Tether detects a lost USB connection, a switch to Wi-Fi, a
   device session closing or a hub disconnect, and when you pause, leave or quit. Reconnecting
   does not restore access. Share again to issue a new temporary ID.

This setting only limits the fleet connection. It does not change local access or the usual
direct pairings that return when you turn fleet access off.

A standalone Mac set up to share **all** its real devices, such as one in a device lab, offers them with
`--real-devices` (on `tether serve --hub` or `tether hub serve --join`). The line that says the
Mac is joining also says whether its real devices are offered. `--no-real-devices` leaves them
out of any `tether serve`, joined or not.

### Offering part of a Mac

A Mac offers every simulator and emulator it has. To offer only some of them, name them:

```sh
tether serve config set offer 'Test iPhone,00000000-0000-0000-0000-00000000A001'
tether serve config set virtual-devices ios
tether serve config set platforms ios
```

- `offer` takes names or IDs, compared without case. A name several devices share offers all of them.
- `virtual-devices` offers simulators (`ios`), emulators (`android`) or neither (`none`).
- `platforms` goes further: the other platform's tools are not started at all.

**What is not offered does not exist for anyone who asks.** It is in no list, and a request for it by
name or ID gets the answer an unknown device gets: from the page, the hub, an agent, a flow, and the
`tether` command and MCP tools on this Mac. It cannot be watched, started, erased or deleted through
Tether. A device can be created, copied or renamed only under a name that is offered, so with a list
of IDs alone nothing can be created. This decides what Tether hands out; it does not hide a device
from Xcode or from someone who uses the Mac itself.

`offer` never adds a real device: those also need [`--real-devices`](#real-devices), or [a lab
phone's enrolment](fleet-lab-phones.md).

A device that is named and not there now is said at the start, on the Mac only, and is offered as soon
as it appears. When the settings leave nothing to offer, the Mac starts all the same and says so. A
device a session left running when it was taken out of `offer` stays as it is until it is offered again.

### Tags

Tags say what a Mac's devices are for, in words of your choice:

```sh
tether serve config set tags ci,office
tether serve config set ios-tags xcode-27
```

`tags` are on every device of the Mac, `ios-tags` also on its simulators and `android-tags` also on its
emulators. Each holds at most 16 tags of a lowercase letter or digit followed by letters, digits, dots,
underscores or hyphens, 32 characters at most. The hub checks and bounds them again.

Ask for them wherever a device is chosen. A device must carry **every** tag named:

```sh
tether-fleet devices list --tag ci,office
tether-fleet devices explain --require tag=ci,tag=xcode-27
tether-fleet flow run flows/*.yaml --platform ios --tag ci
```

A booking takes the same text in `--require`, and HTTP and MCP take it in `require`.

**Whose word a tag is.** A tag of a Mac is that Mac's own statement, and the hub does not check that it
is true. A tag from the hub is an administrator's. Neither counts as a [device
profile](fleet-device-control.md#device-profiles), and no profile trait can be met by a tag. The tags of
a [lab phone](fleet-lab-phones.md) come from its enrolment on the Mac.

| Where | Tags of a Mac | Tags from the hub | Tags of a lab phone |
| --- | --- | --- | --- |
| `--tag`, `--require tag=…`, a booking's `require` | match | match | match |
| `lab_phones: ["tag:…"]` in `device-pools.json` | do not count | do not count | give access |
| `tags: […]` in `device-pools.json` | must all be there | count like the Mac's | do not count |

The first row only chooses among devices the token may already use. In the pool file, `tags` can only
narrow a grant, so neither a Mac nor an administrator token can open a Mac to a token by adding a tag.
Either can take devices out of such a grant, or put them in, so use it to sort work and not to separate
teams that do not trust the Mac's owner.

When a Mac connects again with other tags, the hub records one `worker.tags-changed` event with the
number of devices and the tags that are new and gone. Every member of the hub sees tags already, in
the device list. After a restart of the hub the first connection records none.

### Tags from the hub

In **Devices → Device tags**, administrators can search by device, Mac or tag. **Edit tags**
replaces the tags from the hub. Clear the field to remove them. Check the device and Mac
before saving. Waiting requests may no longer qualify.

On **Resources**, administrators can see which problems need attention and how many
agent slots each Mac is using. **Pause agents** lets existing work finish. People can still
open devices. Choose **Resume agents** when the Mac is ready to accept new jobs.

An administrator can give one device tags without touching its Mac:

```sh
tether hub device list
tether hub device tag "Studio Mac/Pixel 9" --set nightly,gpu
tether hub device tag "Studio Mac/Pixel 9"
tether hub device tag "Studio Mac/Pixel 9" --clear
```

`tether-fleet admin` takes the same words [from another computer](fleet-hub.md#from-another-computer).
`--set` replaces the device's tags from the hub, at most 16, and leaves those of its Mac; `device list`
shows both. A tag both give counts once and stays while either gives it.

A device is named by its ID or name, with its Mac's in front when several share it, or by its session
ID. It can be off or away. One the hub has never seen is named `<mac>/<device id>`, and the answer says
that the tags wait for it, so a slip shows.

The hub keeps the tags for that ID on that Mac, over restarts and absences, until they are cleared or the
Mac is removed. When a device is deleted and one of another kind, model or system takes its ID, the tags
do not count for it: `device list` says `for another device`, and you set them again or clear them. The
same goes for a simulator or emulator whose system changes. A device made anew just like the last one
cannot be told from it and keeps the tags. Up to 256 devices of a Mac can have tags from the hub.
[Single-use devices](fleet-disposable-workers.md) take none; give them tags in their Mac's settings.

A change ends no hold. What waits is decided by the new tags at once. A booking ends with `requirements`
when its device no longer has a tag it asked for in `--require`, and with `pool_refused` when the token's
pool no longer covers the device. A direct connection that waits gives up the devices its pool lost.

### Staying awake

A Mac that goes to sleep leaves the fleet until someone wakes it. So while it is joined, the Mac
does not go to sleep when it is idle, and by default neither does its display, so a screen that
someone is watching through the hub stays on. With `--allow-display-sleep` (on `tether serve
--hub` or `tether hub serve --join`) only the Mac stays awake and its display sleeps as usual.
Setting `TETHER_ALLOW_DISPLAY_SLEEP=1` before starting either command has the same effect.
It does not change a standalone host that isn't joining a hub. The line that says the Mac is
joining says which.

`tether serve` does this with a power assertion that its daemon holds, as a video player does;
`pmset -g assertions` lists it under `tether-daemon`, named after the hub. It holds it while the
link is connecting, joined, or lost and being tried again, so the Mac is there when the hub comes
back. It lets go when the hub refuses the Mac (for example after `host remove`), when the link
fails for good, when `tether serve` stops, and with the process whatever way it ends. The
assertion stops idle sleep only: closing a laptop's lid, or choosing Sleep, still puts the Mac to
sleep.

For working on the hub without a Mac set up, `cargo run -p tether-hub-link --example connect`
(in `Core/`) joins with fixed devices and a given pairing code; its source says how.

## iOS runtimes and Android images

A Mac needs the iOS runtime or the Android system image of every device it creates. Prepare a Mac
at its own keyboard, or let the hub's administrators do it for many Macs at once.

### On the Mac

```sh
tether-fleet component list
tether-fleet component install ios 26.0
tether-fleet component install android 35 --tag google_apis
tether-fleet component remove ios 26.0 --dry-run
```

`list` shows the version, build, size, how many devices use each one, and which ones Tether
installed. If one platform's tools are missing, check the other independently with
`tether-fleet component list --platform android` or `tether-fleet component list --platform ios`.
A partial JSON inventory names the missing tools in `unavailable`. An empty Android inventory
can still accept a compatible image with the required permission.

`install` downloads through Xcode or the Android SDK Manager. It checks for 8 GB of free space
for iOS or 2 GB for Android, on top of what the Mac keeps free (4 GB, or more where
[the workers file](fleet-configuration.md#the-workers-file) or, on a Mac that lets a hub install
components, [`free-disk`](fleet-sessions.md#when-the-disk-fills) says so). It waits up to 20 minutes,
or as long as `--timeout` says, and exits 0 when the component is there, also when it already was.

An Android image can ask for a license. `install` then names it and stops. Read it with
`sdkmanager --licenses`, then accept it there, or repeat the command with
`--accept-android-licenses` to let Tether accept what this image asks for.

`remove` takes away only what Tether installed, only if nothing changed it since, and only while no
simulator or emulator uses it, Tether's or anyone's. It needs `--yes`. After a removal, macOS can
keep some of the download for a while, so the free space may grow later.

One installation or removal per platform runs at a time on a Mac. A second request for the same
component waits for the first and shares its result.

### From the hub

In **Settings → Hub → Systems**, select the Macs and platform, then **List installed**.
Choose a version to install it or preview a removal. The hub reports progress for each Mac.
Review the preview before removing a runtime or image. Under **Saved devices**, review
the version, digest and Mac before removing a saved version from its pool.

Both sides have to allow it, and both start with it off. The person at the Mac decides with an
option, or once for every start with `tether serve config set component-installs administrators`:

```sh
tether serve --hub https://fleet.example.com --hub-token-file ~/.config/tether/hub-token \
  --component-installs administrators
```

Add `--accept-android-licenses` if Tether may accept Android licenses in your name on this Mac.
The hub cannot accept one. With `tether hub serve --join`, the Mac's option is
`--mac-component-installs`.

The hub's operator turns on the other side, and can limit it to some versions:

```sh
tether-hub config set component-installs administrators
tether-hub config set component-ios 18,26.0
tether-hub config set component-android 34,35:google_apis
```

Then an administrator can ask, on the hub's computer or through [the API](fleet-api.md#components):

```sh
tether-hub component list
tether-hub component install ios 26.0 --all-hosts
tether-hub component install android 35 --host "Studio Mac" --host "Desk Mac" --timeout 1h
tether-hub component remove ios 26.0 --all-hosts --dry-run
```

The Macs work at the same time, each under its own option, disk check and lock. The command waits
and says for each Mac how it ended:

| Answer | Meaning |
| --- | --- |
| `installed`, `already_installed` | The Mac has it. |
| `removed`, `not_installed`, `would_remove` | After `remove`: gone, was not there, or what `--dry-run` found. |
| `refused` | Nothing was started; the reason follows. |
| `failed` | It started and did not finish; the reason follows. |
| `skipped` | Nothing was sent: the Mac is not connected, or its Tether is too old. |
| `unknown` | The connection was lost, or the Mac gave no answer in time. It may still finish. |

It exits 0 only when every chosen Mac ended as asked. The work belongs to the Mac: stopping the
command, losing the connection or restarting the hub does not stop it, and nothing is started a
second time. A Mac that comes back reports what runs and how it ended. Stopping `tether serve`
stops the installation. A removal that has not begun is dropped; one that has begun gets a few
seconds, and then finishes without Tether, so look with `component list` afterwards. A change of the
Mac's page port does the same, because it makes a new link.

Pausing agents with `host drain-agents` does not stop this maintenance. What an administrator can
do to a Mac this way, and what not, is in
[Fleet security](fleet-security.md#installing-runtimes-and-images). The reasons for a refusal are
in [Troubleshoot a fleet](fleet-troubleshooting.md#ios-runtimes-and-android-images).

### For a booking

A booking that [has a device made](fleet-cli.md#have-a-device-made) can ask for a system that no Mac
has yet. A Mac then installs it first, if three sides agree:

| Who | How |
| --- | --- |
| The hub's operator | `tether-hub config set component-installs bookings`, with `component-ios` and `component-android` for the versions |
| The Mac's owner | `tether serve config set component-installs bookings`, for the `tether serve` that joins the hub on that computer, beside its [workers](fleet-disposable-workers.md#slots-that-make-a-device-on-demand) |
| Whoever books | `--allow-download`, or `allowDownload` for an agent |

All three are off until someone says otherwise, and `bookings` includes what `administrators` allows.
A row of the [device pools](fleet-device-control.md#restrict-device-control-by-pool) can still forbid
it for its Mac with `"downloads": false`. Name one exact version, such as `27.1` or `api35`: nothing is
installed for a range, for the newest or for a booking that names no version.

- **Only when nothing else will do.** An existing device that fits comes first, also a busy one, and
  then a system some Mac has. A Mac is asked only if it could make the device: with an open slot, a
  model that runs that system and its operator's leave, and room for one more device.
- **One Mac, once.** Bookings for the same system share one installation, whoever made them, and one
  that an administrator started serves them too. If it fails, another Mac that could do it is asked.
  A Mac where it failed is not asked for the same system again for ten minutes.
- **The booking waits**, with the reason `component_installing`, for as long as its own wait allows. An
  iOS runtime has several gigabytes, so give it time: `--wait-seconds`, or `--wait` for `borrow`.
- **The installation belongs to the Mac.** It goes on when the booking ends, is cancelled or its client
  is gone, and stops after 20 minutes. If the Mac goes away meanwhile, the booking waits for its word
  and asks no other.
- **Nothing is deleted by itself.** The system stays until somebody removes it. `component list` on the
  Mac says that a booking needed it.

At most eight installations for bookings run at once, two of them for one account. Other bookings wait
for their turn. The mark by which the hub knows that a worker and the Tether that installs are on one
computer changes when the Mac starts again and says nothing about it. A Linux host makes no devices on
demand, so nothing is installed there.

`tether-fleet devices explain` says beforehand whether an installation would help, and who does not
allow it. What a member can do to a Mac this way is in
[Fleet security](fleet-security.md#installing-runtimes-and-images).

### Which versions can be booked

A booking takes a device that exists and never changes its system version. The versions you can book are
therefore those of the devices your token's pools reach. With `--create` they are also what is
installed on a Mac with [slots that make a device on
demand](fleet-disposable-workers.md#slots-that-make-a-device-on-demand), which `tether-fleet devices
catalog` lists. For the devices that exist, with a device control token:

```sh
tether-fleet devices list --platform ios
tether-fleet devices list --platform android
```

The `osVersion` column has them. A busy device counts, because a booking can wait for it. To ask
about one version:

```sh
tether-fleet devices explain --platform ios --min-os 26.0 --max-os 26.0
```

It says whether a device is ready. When none matches, it lists the devices your pools do have, each
with its version, and says when no Mac has the version at all. A version whose runtime or image is
installed with no device of it cannot be booked: make a simulator or an emulator of it on the Mac
first.

## Devices started or quit outside Tether

A simulator or emulator that someone starts or quits with other tools shows in the hub's list
without anyone telling Tether. The Mac app is told of a simulator by the system as it happens,
and looks for Android emulators every 2 seconds, then reports the change to the hub at once. A
program that is told of no change looks every 5 seconds. Add the time of one message to the hub.

The hub and automation know that a person is using a device only while it is held in Tether: by a
member or someone who paired at the Mac, using it in the browser, or by an agent. Such a device reads as
busy and automation does not take it. A device that someone only uses in another program has no
holder and is free to take.

## When `tether serve --hub` ends

| Exit status | Meaning |
| --- | --- |
| 0 | It was stopped with Control-C or `SIGTERM` |
| 1 | The host failed while running; the message says why |
| 2 | The command line is wrong, or a setting of this Mac, in its settings file or a variable, is not valid |
| 6 | Tether is already running on the same socket, such as the app or another `tether serve` |
| 64 | The host refuses an option, such as a token file that other users can read |

A hub that refuses a Mac (a removed Mac, a wrong token) does not end the process: it says so and
asks again every few minutes, so the service manager does not restart it in a loop.

Two processes must not use one Mac's token. The hub keeps the newer connection and closes the
older one, which says "Another connection with this Mac's token took its place." and asks again
after a few minutes, taking the place back. Stop one of them, or add a second Mac with its own
token. Two processes on one Mac also need their own `--socket`, `--state-dir` and `--port`.

## Watching the Macs' load

Each joined Mac reports its load to the hub every five seconds:

- **Processor**: how busy the whole Mac's processor was over those five seconds, with all its
  cores together as 100%.
- **Memory**: how much of the Mac's memory is in use, out of its total, counted as Activity
  Monitor's Memory Used counts it: memory apps hold (less what the system may purge), memory the
  system has wired down, and compressed memory. Files the system keeps cached and can drop at
  once do not count. So a high number means the Mac is short of memory, not only that it has
  been busy reading files.
- Whether it is **starting a device**: a simulator or emulator is booting.

The hub counts a Mac's **free devices** from the devices the Mac already lists: simulators and
emulators that are shut down, and real devices that are connected and ready. A device that is
running, starting or unavailable is not free. A Mac that keeps sessions counts instead the
devices nobody holds that are not unavailable, running or not, since a running device nobody
holds is one a member can open.

### The fleet page

Open **Resources** in the sidebar to see all Macs, including disconnected ones.
Use **Open Mac** on an available Mac or **Rescan** to refresh its inventory when permitted.
The charts below the cards show changes over time.

Each Mac's card shows whether it is connected, its processor and memory use, its free devices
out of all of them, and one mark for its load, from the higher of processor and memory use:

| Mark | Means |
| --- | --- |
| Calm | below 70% |
| Busy | 70% to 90% |
| Overloaded | above 90% |
| No recent report | not connected, no report for 20 seconds, or a Mac from before load reports |

A Mac whose reports stopped shows no numbers rather than its last ones, with how long ago it last
reported; a Mac that is not connected says when it was last seen. The page refreshes every five
seconds without moving: every card keeps its shape whatever it shows.

One Mac can be connected several times, each time under a name and token of its own: a
`tether serve` for people beside one for automation, or several disposable workers.
Administrators see it as one card and one chart: the load of the computer once, then each connection
with its free devices and its own controls. A connection that ends keeps its place in the card until
it is back, is removed or the hub restarts. Connections of a Tether from before this may still show
as separate Macs until it is updated.

**Resources** in the navigation (or `#resources` at the end of the address) charts the
processor and memory use of every Mac that is connected or was seen within the history the hub
keeps (30 days by default), over the
last hour, 6 hours, 24 hours (the default) or 7 days, so a slow afternoon can be looked at the next
day. The dashed lines mark 70% and 90%, and a gap means the Mac sent nothing then. Each point is
the average of one minute (1 hour), 5 minutes (6 hours), 10 minutes (24 hours) or an hour (7
days); its reading also gives the highest processor use within it. A chart takes keyboard focus:
Left or Down moves to the previous reading. Right or Up moves to the next. Home and End move to the oldest and latest, and
Escape hides the reading. The page draws the charts itself and loads nothing from elsewhere.

A script or a page of your own gets the same from
[`GET /api/fleet`](fleet-api.md#get-apifleet), and the fleet in numbers from
[`GET /api/account/overview`](fleet-api.md#get-apiaccountoverview): devices free, held, starting and
out of use, Macs connected, bookings waiting. When a device leaves the list of a connected Mac,
`GET /api/fleet` names it for another hour to administrators and to the member who held it last.

### History

The hub keeps one sample per Mac per minute (the average and highest processor and memory use,
the total memory, free and all devices, and whether one was starting) in `hub.sqlite3` in its
state folder, an SQLite database only its user can read, beside `hub.json`. It removes samples
older than [`load-history`](fleet-configuration.md#the-hub) (30 days unless set, 1 to 365) every
hour. A month of one Mac takes about 4.4 MB, so a fleet of 20 Macs keeps under 100 MB for 30 days
and about 1.1 GB for a year. A shorter history does not shrink the file: SQLite uses the freed
pages again. The hub writes each minute once it is over, and the minute it is in when it stops;
a hub stopped without warning loses at most that minute. This database also indexes builds,
comments, recordings and runs. **Do not delete it to clear load history.** Back up the whole
state folder, including `library/`, with the hub stopped for a consistent snapshot.

`GET /api/resources?range=1h|6h|24h|7d` gives members the same samples as JSON, and
`GET /api/fleet` each Mac's latest report.

### Status

```sh
tether-hub status
tether hub status --json
```

prints the Macs, whether each is connected, its load mark, processor and memory use, free devices
and when it was last seen, then the devices of each connected Mac with their state. For a Mac
that keeps sessions, each device also says who holds it and for how long ("Design team, for 12
min", "an agent, for 3 min", "someone at that Mac, for 1 h 5 min"), or how long it still waits for
its person ("waiting for Design team, 4 min left"), or that it is free. The fleet page says the
same under each device, in words rather than colour, and calls a member's own devices theirs.
`--json` prints the same as one JSON object, with each device's `session` (`state`, `holder`,
`member`, `since` and `until`, in seconds since 1970) and the hub's `session_grace_seconds`.

It asks the hub running with the same state folder (`--state-dir`, or `TETHER_HUB_STATE_DIR`),
over `hub.sock` in that folder: a Unix socket only the hub's user can open, which the hub answers
only for that user. A web page in a browser on the same machine cannot reach it, and the hub's own
address has no status. With no hub running, it says so and prints what the state folder knows:
the Macs, when each was last seen and its last sample. It changes none of the hub's records, so it
can read a read-only folder or a copy of one, such as a backup. In a folder it may write to,
SQLite may leave its two working files beside the database (`hub.sqlite3-shm` and
`hub.sqlite3-wal`); in one it may not, `status` reads the database without them and says so when
`hub.sqlite3-wal` holds changes it therefore does not show.

The same socket also stops a second hub from starting with a folder that a running hub uses.

### Macs and hubs of different versions

A hub tells each Mac it takes load reports when the Mac joins, and a Mac sends them only to a
hub that does. So a Mac from before load reports joins a newer hub as before and shows no load
(its mark says it does not report one), and a newer Mac joins a hub from before load reports and
sends it nothing it would not know. A hub ignores message kinds it does not know rather than
closing the link, so later Macs can add more.

Sessions follow the same rule, both ways:

| Mac | Hub | What happens |
| --- | --- | --- |
| From before sessions | With sessions | The Mac ignores the member the hub names with a pairing and the grace period; it keeps no sessions, and the fleet page and `status` show its devices without one. |
| With sessions | From before sessions | The Mac refuses the pairings such a hub asks for, since it names no member with them. Browsers paired at the Mac keep sessions, with the Mac's own grace period, and the hub is told nothing about them. |
| With sessions | With sessions | As described in [One person per device](fleet-sessions.md#one-person-per-device). |

Current Macs require an exact session ID for **End** from the hub. If an older hub
knows only the device, use **End Session** on the device page. A current hub
accepts a device-only request from the holder of a reported legacy session
only when the Mac lacks support for exact IDs.

The load limit and the agents' cap also depend on both versions.

| Mac | Hub | What happens |
| --- | --- | --- |
| From before the load limit | With it | The Mac ignores the hub's limit and cap and hands out devices as before; the fleet page shows it with no limit, offers no End for its sessions, and never calls it too busy. |
| With the load limit | From before it | The Mac uses its own `--load-limit` and `--agent-devices`, still refuses devices when it is full and starts one device at a time, and tells the hub nothing new. |
| With the load limit | With it | As described in [When a Mac is full](fleet-sessions.md#when-a-mac-is-full). |

Tags, service tiers and `watching` work the same way:

| Mac | Hub | What happens |
| --- | --- | --- |
| From before them | With them | The Mac's devices have no tags, so a request for a tag passes them over. The hub takes the Mac to accept every tier and live views, as it does. |
| With them | From before them | The hub shows no tags and refuses `tag` and `require=tag=…` as unknown. The Mac still offers only what it is set to, and itself refuses a tier it does not accept and a live view. |

An emulator's [service tiers](fleet-sessions.md#service-tiers-of-android-emulators) need both sides: with
an older Mac, hub or client, emulators start with the tier their Mac chose, and none is offered.

[Tags from the hub](#tags-from-the-hub) need nothing of the Mac. A hub from before them does not know
them and drops them the next time it writes its records.

A Mac also sends each device's model, and why an unavailable device is unavailable; a hub from
before ignores both, and a Mac from before sends neither, so the fleet page finds its devices by
name and system alone and calls an unavailable one just that.

[Updating a Mac from the hub](fleet-operations.md#the-macs) needs a Mac and a hub that both know it.
A Mac from before is `skipped` as too old. With an older hub, `tether update` at the Mac needs
`--now`, because that hub cannot keep the Mac's devices back meanwhile.

[Previews](fleet-sessions.md#previews) need a Mac and a hub that both know them. An older hub never
asks for one, and the fleet page offers none for an older Mac.

[`idle-delete`](fleet-sessions.md#devices-nobody-uses) on a Mac in a fleet needs a hub that knows it:
with an older hub the Mac deletes nothing.

## Keeping the page and the Macs in step

The page members run is the hub's copy, built from one version of Tether, while each Mac runs its
own. The two meet over the remote protocol, whose versions are negotiated: each side says the
range it speaks, and the session uses the newest version both know.

- A page newer than a Mac's Tether works with that Mac, without what the Mac's version does not
  have yet: the page offers a feature only on a session whose version has it. A tool the page
  asks for that the Mac's Tether does not know answers with an error.
- A page older than a Mac's Tether works too, without the Mac's newer features.
- Only when one side no longer speaks any version the other does do they fail to connect. The
  page then says which side is behind: that whoever runs the hub should update the page it
  serves, or that Tether on that Mac needs updating.

So build the hub's page from the newest Tether the team runs, and rebuild it, then restart the
hub, when the Macs move to a newer Tether. A Mac that falls behind keeps working for as long as
it and the page still share a protocol version.

Real phones can be lent to agents too, from a Mac dedicated to them, which then installs and removes
the agents' builds: see [Lab phones for agents and CI](fleet-lab-phones.md).
