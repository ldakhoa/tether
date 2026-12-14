# A fleet: one address for a team, many Macs behind it

A fleet hub is a small server a team runs for itself. Each Mac running Tether connects out to it,
and the people on the team open one address to see every Mac and its devices, then open a device
in Tether's browser page, which the hub serves. Nobody needs to reach a Mac directly: the Macs
dial the hub, so they can sit behind a home router or an office firewall.

The hub is `tether-hub`, built from `Core/crates/tether-hub`. It runs on macOS or Linux and has no
dependencies besides itself. The `tether` command runs the same hub as `tether hub`, with the same
commands, options and environment variables, so wherever this guide says `tether-hub`, `tether
hub` works too. The Mac's side is `Core/crates/tether-hub-link`.

A Mac joins with `tether serve --hub` (see [Adding Macs](#adding-macs)), and `tether hub serve
--join` runs a hub with the Mac it runs on already joined (see [One Mac, one
command](#one-mac-one-command)). The Mac app cannot join a fleet yet.

## How it works

- Each Mac keeps serving its own browser page on its own loopback port, as it does without a hub.
- The Mac opens a control channel to the hub, a WebSocket authenticated with the Mac's host token.
  Over it the Mac reports its devices and its [load](#watching-the-macs-load), and answers
  requests for pairing codes.
- The hub serves its own copy of Tether's browser page under `/h/<id>/` for Mac `<id>`: the built
  page it was given when it started (see [Running the hub](#running-the-hub)), never the Mac's.
- Of the Mac, the page needs three things, and they are all the hub ever asks it for. For each, the
  hub asks the Mac to open a circuit: a second WebSocket, which the Mac joins to its loopback page
  port.
  - `config.json`, the Mac's settings for the page (its id, name and protocol versions). The hub
    reads it as a JSON object of at most 64 KiB and sends the member its own copy.
  - `ws`, the page's WebSocket. The remote-control session inside it is encrypted end to end
    between the browser and the Mac (the same Noise session as without a hub), so the hub carries
    only ciphertext.
  - `downloads/<reference>`, a file the Mac offered the page over that session, such as a
    recording, which the hub passes on as a download.

  Any other address under `/h/<id>/` is answered by the hub and never reaches the Mac.

## What the hub can and cannot see

The hub is trusted with who gets in, and with the page:

- It decides who is a member (invites and their session cookies) and which Macs may connect (host
  tokens).
- It serves the page members run, so whoever runs the hub decides what a browser runs.
- It passes on the pairing codes members ask Macs for, so whoever runs the hub could pair a
  browser of their own with any Mac in the fleet.

A Mac is trusted with less. Every Mac's address is under the hub's one origin, so nothing a Mac
sends may run there, and nothing does:

- The page, its script and its styles are the hub's. A Mac cannot replace them, add files beside
  them, redirect the member or set cookies: the hub never passes a Mac's response headers on,
  except a download's length, ranges and validators.
- `config.json` reaches the browser only as the hub's own JSON, under the hub's headers. Anything
  else a Mac answers there is an error.
- A download is always saved, never shown: it is sent as an attachment, under a policy that
  sandboxes it, with `nosniff`, and as one of a few file types Tether makes or as plain bytes.
  The file name is cut to its last part and stripped of characters that could disguise it.
- Over the encrypted session a Mac sends the page data (device lists, pictures, replies), which
  the page shows as data, as it does without a hub.
- What the browser keeps for each Mac (its pairing, the canvas, the agent calls cleared) is filed
  under the Mac's address on the hub as well as the host id the Mac states, so a Mac that gives
  another Mac's host id reaches only what is kept for its own address.

So a Mac in the fleet, or whoever holds its host token, can show a member wrong devices and
pictures on its own address, but cannot run script on the hub's origin, read, replace or remove
the pairings the browser keeps with other Macs, or act as the member on the hub.

The hub never needs a device's picture, input, files or debugging data in the clear, and it keeps
none of it: it stores the fleet (Macs and invites, with their secrets hashed), members' sessions
(hashed) and each Mac's [load history](#history), and nothing else. Downloads pass through
without being stored. Its log names Macs and invites, never secrets.

## Running the hub

The hub serves Tether's browser page, so it needs the built page as well as itself. From a
checkout of Tether:

```sh
make standalone-web
cd Core && cargo build --release -p tether-hub && cd ..
Core/target/release/tether-hub serve --web-root build/standalone/web
```

`make standalone-web` writes the page to `build/standalone/web/`, the folder `tether serve
--web-root` takes too. A folder given without a built `index.html` stops the hub from starting.
With no page at all it still runs and lists the Macs, but says, in its log and on the fleet page,
that it cannot open them; it never falls back to a Mac's own page. The hub reads the page once
when it starts: restart it after building a new one.

It listens on `127.0.0.1:48640` and keeps its state in a folder only its user can read. Open
`http://localhost:48640/` on the same machine. To run it on Linux, build it there the same way,
or run the [container image](#in-a-container).

### One Mac, one command

On a Mac with Tether's standalone `tether` command, one command runs a hub and joins that Mac to
it:

```sh
tether hub serve --join
```

- It starts the hub on `127.0.0.1:48640`, with the [settings](#settings) `tether-hub serve`
  takes and the same rules: to listen anywhere but loopback, give the `https://` address people
  open with `--public-origin`.
- The first time, it adds this Mac to the hub under its computer name (`--name` gives another),
  and keeps its token in `this-mac.token` in the hub's state folder, a file only you can read.
  The token is never printed or passed on the command line or in the environment: the Mac's
  side reads that file. Later runs find the same Mac and token there.
- It joins this Mac as `tether serve --hub` does, and says so in one sentence: **every member of
  the fleet can then pair a browser with this Mac without anyone at the Mac approving.**
- It prints the hub's address and, while the hub has no invite, makes one and prints its join
  link once. `tether hub invite add <name>` makes more.
- Other Macs join it with `tether serve --hub`, once the hub is reachable from them (behind an
  HTTPS proxy, with `--listen` and `--public-origin`): the output says how.
- Control-C stops this Mac's link first and the hub last, so members see the Mac leave before the
  hub goes away.
- `--json` prints the same as JSON lines: `hub_serving` (the address), `hub_this_mac` (its name,
  whether it was added now, the token file and what joining grants), `hub_invite` (the first
  invite's link), then the events of `tether serve --hub`, and `hub_closed` at the end.

The Mac's side takes the options of `tether serve` that make sense with a hub: `--port`,
`--allow`, `--device-set`, `--android-only`, `--boot-avd`, `--browser-network-capture`,
`--allow-display-sleep` (see [Staying awake](#staying-awake)), `--real-devices` (see [Real
devices](#real-devices)), `--demo` and `--detached`, and
`--socket` like every command. `--state-dir` is the hub's state folder, so
the Mac's is `--mac-state-dir`:

```sh
tether hub serve --join --name "Test Mac" --port 48650 --mac-state-dir ~/fleet-mac --demo
```

For anything else, such as a tunnel, run the hub with `tether hub serve` and join with
`tether serve --hub` in two terminals.

### Settings

Every setting has one option and one environment variable; an option wins over its variable.
`serve` reads all of them, the other commands the state folder (and `health` the address).

| Setting | Option | Variable | Default |
| --- | --- | --- | --- |
| State folder | `--state-dir` | `TETHER_HUB_STATE_DIR` | `$XDG_STATE_HOME/tether-hub`, else `~/.local/state/tether-hub` |
| Address to listen on | `--listen` | `TETHER_HUB_LISTEN` | `127.0.0.1:48640`; a port alone means that port on `127.0.0.1` |
| Address people open | `--public-origin` | `TETHER_HUB_PUBLIC_ORIGIN` | none: the hub answers only to loopback names |
| Browser page | `--web-root` | `TETHER_HUB_WEB_ROOT` | `web/` beside the `bin/` folder the program is in, when it holds the page |
| Grace period of a session | `--session-grace` | `TETHER_HUB_SESSION_GRACE` | `5m`; seconds, or a number with `s`, `m` or `h`, from 10 seconds to 24 hours (see [One person per device](#one-person-per-device)) |
| Load limit of every Mac | `--load-limit` | `TETHER_HUB_LOAD_LIMIT` | `80`; a percentage from 1 to 99, or `off` (see [When a Mac is full](#when-a-mac-is-full)) |
| Devices agents may keep started on each Mac | `--agent-devices` | `TETHER_HUB_AGENT_DEVICES` | `auto`: each Mac works it out from its memory; or a number from 1 to 64 |

`tether-hub health` asks the hub on the address to listen on whether it is up (over loopback when
it listens on every address) and exits 0 when it answers, 1 when it does not. `tether-hub status`
says what it is doing (see [Status](#status)).

### Over HTTPS

The hub does not serve HTTPS itself. To let other computers reach it, put a reverse proxy that
serves HTTPS in front of it (one that passes WebSocket upgrades and the `Host` header on), and
tell the hub the address people open:

```sh
tether-hub serve --listen 127.0.0.1:48640 --public-origin https://fleet.example.com
```

The hub then answers only to that name and to loopback names, takes WebSockets and changes only
from pages of that origin, and marks its cookie `Secure`. It refuses to listen on an address other
computers can reach without an `https://` public origin.

### In a container

`Tools/tether-distribution/hub/Dockerfile` builds an image with the hub and the browser page it
serves, from the root of a checkout:

```sh
docker build -f Tools/tether-distribution/hub/Dockerfile -t tether-hub .
```

The image has the hub, the page, their licenses and the C runtime, and no shell or package
manager. It runs as an unprivileged user (65532), keeps its state in the volume
`/var/lib/tether-hub`, listens on port 48640 on every address of the container, and checks its
own health with `tether-hub health`. Give it the address people open in
`TETHER_HUB_PUBLIC_ORIGIN`; without one it refuses to start. A folder mounted at
`/var/lib/tether-hub` instead of a volume must belong to user 65532.

With Docker Compose, and Caddy in front of it for HTTPS (it gets a certificate for the name and
passes WebSockets and the `Host` header on):

```yaml
services:
  hub:
    image: tether-hub
    restart: unless-stopped
    environment:
      TETHER_HUB_PUBLIC_ORIGIN: https://fleet.example.com
    volumes:
      - hub-state:/var/lib/tether-hub
  proxy:
    image: caddy:2
    restart: unless-stopped
    command: caddy reverse-proxy --from fleet.example.com --to hub:48640
    ports:
      - "80:80"
      - "443:443"
    volumes:
      - proxy-data:/data
volumes:
  hub-state:
  proxy-data:
```

Only the proxy is reachable from outside; the hub's port stays inside the Compose network. Manage
the fleet from outside the container with the same commands, run inside it:

```sh
docker compose exec hub tether-hub invite add "Design team"
docker compose exec hub tether-hub host add "Studio Mac"
```

(`docker exec <container> tether-hub …` without Compose.) Each prints its link or token once,
with the hub's public address in it. The Mac then joins as [Adding Macs](#adding-macs) says.
`docker compose exec hub tether-hub status` shows the Macs and their load: it runs as the hub's
user, the only one the hub answers.

## Adding Macs

```sh
tether-hub host add "Studio Mac"
```

prints the Mac's token once. On that Mac, keep it in a file only you can read, then start Tether's
standalone host joined to the hub:

```sh
chmod 600 ~/.config/tether-hub-token
tether serve --hub https://fleet.example.com --hub-token-file ~/.config/tether-hub-token
```

The token can come from the `TETHER_HUB_TOKEN` environment variable instead, never from the
command line, where other users of the Mac would see it. `tether serve` refuses a token file that
other users can read, and says how to fix it.

The Mac stays joined until `tether serve` stops; the hub then shows it as not connected at once.
The terminal (and `--json`) says when the Mac joins, under the name the hub knows it by, when the
link drops and comes back, and when the hub refuses the Mac. A token the hub does not know, for
example after `host remove`, is reported once with what to do, and the Mac asks the hub again
only every few minutes.

While it is joined the Mac stays awake (see [Staying awake](#staying-awake)).

The hub serves the page, so the Mac serves only the three addresses the hub asks it for, on its
loopback port. It needs no built browser page for that, and opens no pairing code of its own at
startup.

What joining grants:

- **Every member of the hub can pair a browser with this Mac without anyone at the Mac
  approving.** Starting with `--hub` is that consent. The terminal names who paired ("Design team
  (Chrome on Mac)"), never the code.
- What a paired browser may then do is unchanged: tools that ask still ask in the terminal, unless
  `--allow` approves them for the run.
- The Mac holds one pairing code at a time. A member who asks while another member's code is
  still fresh waits a few seconds for it to be used, then is told to try again, so nobody is
  given a code that another member's request has already replaced.

The Mac's devices reach the fleet page as they change: a device that boots, shuts down, appears or
goes away shows there without a reload.

`tether-hub host list` lists the Macs; `tether-hub host remove "Studio Mac"` removes one,
disconnects it at once and stops its token from working.

### Real devices

A Mac that joins a hub leaves out the real iPhones, iPads and Android devices connected to it:
the hub's members, and agents on that Mac, get its simulators and emulators only. Every member
can pair with a joined Mac without anyone there approving, so a phone someone plugs into their
own Mac to charge would otherwise be on the whole team's fleet page, to watch and to control.

A Mac set up to share its real devices, such as one in a device lab, offers them with
`--real-devices` (on `tether serve --hub` or `tether hub serve --join`). The line that says the
Mac is joining also says whether its real devices are offered. `--no-real-devices` leaves them
out of any `tether serve`, joined or not.

### Staying awake

A Mac that goes to sleep leaves the fleet until someone wakes it. So while it is joined, the Mac
does not go to sleep when it is idle, and by default neither does its display, so a screen that
someone is watching through the hub stays on. With `--allow-display-sleep` (on `tether serve
--hub` or `tether hub serve --join`) only the Mac stays awake and its display sleeps as usual. The
line that says the Mac is joining says which.

`tether serve` does this with a power assertion that its daemon holds, as a video player does;
`pmset -g assertions` lists it under `tether-daemon`, named after the hub. It holds it while the
link is connecting, joined, or lost and being tried again, so the Mac is there when the hub comes
back. It lets go when the hub refuses the Mac (for example after `host remove`), when the link
fails for good, when `tether serve` stops, and with the process whatever way it ends. The
assertion stops idle sleep only: closing a laptop's lid, or choosing Sleep, still puts the Mac to
sleep.

For working on the hub without a Mac set up, `cargo run -p tether-hub-link --example connect`
(in `Core/`) joins with fixed devices and a given pairing code; its source says how.

## Adding people

```sh
tether-hub invite add "Design team"
```

prints a join link once, `https://fleet.example.com/join#<secret>`. Whoever opens it joins the
fleet in that browser for 30 days. The secret stays in the part of the address after `#`, which
browsers do not send; the page posts it to the hub and removes it from the address bar.
`tether-hub invite remove "Design team"` signs out everyone who joined with that link.

Changes made with `host` and `invite` apply to a running hub without a restart.

## Opening a device

The fleet page lists the devices of every connected Mac above the Macs themselves, grouped by
system version (the newest version of each system first, devices whose Mac reports no version
last). To find one:

- **Find** keeps the devices whose name, model, system, version or Mac's name holds every word
  typed, in any case: `lab ipad`, `iphone 17`, `android 16`.
- **System** keeps one version, "Any version" by default.
- Both are kept in the page's address (`?find=lab&version=iOS+26.0`), so a reload or a link shows
  the same list. The line under them says how many devices are shown, and is read out when it
  changes; the list follows the Macs every five seconds without a reload.

On a Mac that keeps one person per device, each device says one of: on and free; off and free
(open it to start it); in use by a named member, by someone at that Mac (never named) or by an
agent, and for how long; waiting for a named member, with the time left; your session waiting for
you; cannot be started now (the Mac is over its load limit on memory), or cannot be taken now (it
is over the limit on its processor); or unavailable, with the Mac's reason. A device waiting for its
turn to start also says why. Elsewhere a device says only its state.

Open goes to the page at `/h/<id>/?device=<id>`. When the browser has not paired with that Mac yet, the fleet page
first asks the Mac for a pairing code through the hub and adds it to the address
(`#pair=<code>`), and the page pairs as it does when Tether opens it. A browser keeps a separate
pairing for each Mac.

## One person per device

A Mac joined to a hub keeps each of its devices for one holder at a time, so two people never
drive one phone by accident. A Mac that is not joined does the same with `tether serve
--device-sessions`.

- **Holders.** A person is one holder however many browsers or tabs they use: a member of the hub
  is known by their membership, and a pairing made at the Mac itself is a person of its own. Every
  agent on the Mac, through its MCP server or the `tether` command, counts as one more holder, "an
  agent"; nobody is told an agent's name.
- **A session starts** when a holder opens a free device: a person by showing it (its picture, or
  one of the devices on the canvas) or by sending it anything, an agent with any tool call on it.
- **It ends** at once when the person chooses End Session, or when the agents call
  `release_device` (`tether release <device>`). When the person's last browser showing the device
  closes, the session waits for them for the grace period, five minutes by default. Coming back
  within it, from any of their browsers, resumes it; when it runs out, the session ends. A session
  of the agents ends after the grace period without a tool call.
- **Someone else's device** is not shown: no picture, no screenshots and no tool calls; the page
  says who has it and since when. A device that waits for its person can be taken over after
  confirming, and the person who lost it is told who took it and when as soon as they come back.
  A person who is still connected cannot lose their device. A device an agent drives can be
  watched by anyone paired, without sending input, and taken over with Take Control; the agents'
  calls on it are then refused until that person's session ends.
- **At the end of a session**, a simulator or emulator the session started is shut down; one that
  was already running is left running, and a real device is never turned off. Removing a pairing,
  or the invite a member joined with, ends that person's sessions at once. When the Mac's daemon
  stops, every session ends and what the sessions started is shut down; a daemon killed outright
  cannot, so what its sessions started keeps running.

Simulator.app and the person sitting at the Mac can still use any device; sessions keep the
fleet's holders apart, not the Mac's own user.

### Simulators and the Mac's clipboard

Simulator's **Edit ▸ Automatically Sync Pasteboard** gives every simulator the Mac's clipboard.
With it on, whoever holds a simulator on a shared Mac can paste in it what was last copied on that
Mac, by anyone, and what they copy there reaches the Mac and the other simulators. `tether serve`
says so once as it starts, in its output and in the daemon's log, when it keeps sessions and the
setting is on. Turn it off in Simulator, or with
`defaults write com.apple.iphonesimulator PasteboardAutomaticSync -bool false`; Tether reads the
setting and never changes it.

### Device sound

A Mac started with `tether serve --hub … --device-sound` lets the person holding a device hear it
in the page; someone watching another person's device gets the picture and no sound, and the page
says why. While someone holds a simulator on such a Mac, Tether records it and so keeps it silent
on the Mac, whether or not they listen, so an office Mac does not play the devices people use from
afar. The sound travels inside the same end-to-end encrypted connection as the picture, at most
about 100 kbit/s per listener, and the hub forwards it as it forwards everything else, without
reading it. The first simulator recorded makes macOS ask the Mac's user for System Audio Recording
([Sound](remote.md#sound)); answer it once at the Mac before leaving it to the fleet. `tether hub
serve --join` starts its own Mac without sound.

### Members and the hub

- **Who a member is.** When a member opens a device on a Mac they have not paired with, the hub
  asks the Mac for the pairing on their behalf and names them: an id the hub derives from the
  invite they joined with, and the invite's name. The Mac keeps both with the pairing, so every
  browser that joined with one invite is one person on that Mac, and the page shows other people
  the invite's name. People who share an invite are one person to the Mac; give each person an
  invite of their own when they should not share devices.
- **The Mac trusts the hub** about who its members are: it cannot check that the browser behind
  a pairing is the member the hub names. That is the same trust a Mac gives a hub when it joins
  it, since the hub already decides who may reach the Mac at all.
- **Removing an invite** ends the sessions of everyone who joined with it at once: the hub tells
  each Mac which members it still has whenever the fleet changes, and a Mac ends the sessions of
  members no longer listed.
- **One grace period per fleet.** The hub sends its grace period (`--session-grace`) to each Mac
  when the Mac connects, and the Mac uses it instead of its own option. A Mac that is not joined
  uses `tether serve --session-grace`.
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
- **One device starts at a time.** A second start waits for the first to finish, at most a
  minute, then goes ahead anyway; the person sees "Another device is starting on this Mac; yours is
  next." in the device's place and on the fleet page. A person's start goes ahead of an agent's.
  An agent's boot, restart or erase waits the same way, at most 30 seconds: its answer then says
  how long it waited, or, if the Mac is still busy, that nothing was started and to try again in
  about 30 seconds. A start also waits, with a sentence of its own, while the Mac's memory is at
  least 95% in use, for at most the same time.
- **The agents' cap.** Devices the agents started and still hold count against a cap: half the
  Mac's memory in gigabytes, at least 1 and at most 8, an Android emulator counting as two (the
  hub's `--agent-devices`, or the Mac's own `tether serve --agent-devices`, sets another). Devices a
  person started, and devices that were already running when the agents took them, never count.
  Past the cap, the agents' device that has gone longest without a tool call is freed and shut
  down, when that was more than a minute ago and freeing it makes room; otherwise the start is
  refused with the count, and `release_device` frees one. A device the agents took while it was
  off and could not start (by the cap, or by a wait that ran out) is free again at once, rather
  than after their grace period; one they held while it ran stays theirs.
- **One limit per fleet.** The hub sends its load limit and cap to each Mac when the Mac connects,
  and the Mac uses them instead of its own options; a Mac's own `--agent-devices` still wins over
  the hub's cap. A Mac that is not joined uses `tether serve --load-limit` and `--agent-devices`.

The fleet page shows a Mac over the limit with the reason, in words as well as colour, and a
shut-down device on a Mac over the limit on memory as one that cannot be started now.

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

**Resources**, at the top of the page (or `#resources` at the end of its address), charts the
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
a hub stopped without warning loses at most that minute. Removing the file clears the history and
nothing else.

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
the Macs, when each was last seen and its last sample.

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
| With sessions | From before sessions | The Mac keeps sessions for the people at its page, with its own grace period, and tells the hub nothing about them; each pairing the hub asks for is a person of its own. |
| With sessions | With sessions | As described in [One person per device](#one-person-per-device). |

So do the load limit, the agents' cap and ending a session from the hub:

| Mac | Hub | What happens |
| --- | --- | --- |
| From before the load limit | With it | The Mac ignores the hub's limit and cap and hands out devices as before; the fleet page shows it with no limit, offers no End for its sessions, and never calls it too busy. |
| With the load limit | From before it | The Mac uses its own `--load-limit` and `--agent-devices`, still refuses devices when it is full and starts one device at a time, and tells the hub nothing new. |
| With the load limit | With it | As described in [When a Mac is full](#when-a-mac-is-full). |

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
