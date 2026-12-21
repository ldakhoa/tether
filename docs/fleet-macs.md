# Adding and watching Macs

Connect Macs to the hub of a [fleet](fleet.md), share their real devices, and see how loaded each
one is.

## Adding Macs

```sh
tether-hub host add "Studio Mac"
```

prints the Mac's token once. Give it privately to the person operating that Mac. In Tether's
**Settings ▸ Remote**, enable **Allow Remote Control**, choose **Join Fleet…**, and enter the
hub address and that host token. Neither LAN nor Tailscale access is required. Use **Allow Fleet
Access** to pause or resume. See [Joining a fleet](remote.md#joining-a-fleet) for pairing changes,
token storage and which devices are shared.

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
added again under the same name with a new token.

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
| Busy | 70% to 80% |
| Overloaded | above 80% |
| No recent report | not connected, no report for 20 seconds, or a Mac from before load reports |

A Mac whose reports stopped shows no numbers rather than its last ones, with how long ago it last
reported; a Mac that is not connected says when it was last seen. The page refreshes every five
seconds without moving: every card keeps its shape whatever it shows.

**Resources** in the navigation (or `#resources` at the end of the address) charts the
processor and memory use of every Mac that is connected or was seen in the last 30 days, over the
last hour, 6 hours, 24 hours (the default) or 7 days, so a slow afternoon can be looked at the next
day. The dashed lines mark 70% and 80%, and a gap means the Mac sent nothing then. Each point is
the average of one minute (1 hour), 5 minutes (6 hours), 10 minutes (24 hours) or an hour (7
days); its reading also gives the highest processor use within it. A chart takes keyboard focus:
Left and Right move to the previous and next reading, Home and End to the oldest and latest, and
Escape hides the reading. The page draws the charts itself and loads nothing from elsewhere.

### History

The hub keeps one sample per Mac per minute (the average and highest processor and memory use,
the total memory, free and all devices, and whether one was starting) in `hub.sqlite3` in its
state folder, an SQLite database only its user can read, beside `hub.json`. It removes samples
older than 30 days every hour. A month of one Mac takes about 4.4 MB, so a fleet of 20 Macs keeps
under 100 MB. The hub writes each minute once it is over, and the minute it is in when it stops;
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

A Mac also sends each device's model, and why an unavailable device is unavailable; a hub from
before ignores both, and a Mac from before sends neither, so the fleet page finds its devices by
name and system alone and calls an unavailable one just that.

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
