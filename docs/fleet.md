# A fleet: one address for a team, many Macs behind it

For your first fleet or an invitation to an existing one, start with
[Share simulators with your team](team-simulators.md).

A fleet hub is a small server a team runs for itself. Each Mac running Tether connects out to it,
and the people on the team open one address to see every Mac and its devices, then open a device
in Tether's browser page, which the hub serves. Nobody needs to reach a Mac directly: the Macs
dial the hub, so they can sit behind a home router or an office firewall.

The hub is `tether-hub`, built from `Core/crates/tether-hub`. It runs on macOS or Linux and has no
dependencies besides itself. The `tether` command runs the same hub as `tether hub`, with the same
commands, options and environment variables, so wherever this guide says `tether-hub`, `tether
hub` works too. The Mac's side is `Core/crates/tether-hub-link`.

A Mac joins from **Settings ▸ Remote** or with `tether serve --hub` (see
[Adding Macs](#adding-macs)). `tether hub serve --join` runs a hub with the Mac it runs on
already joined (see [One Mac, one command](#one-mac-one-command)).

To **use** a fleet from Linux or macOS without installing the host, see the
[`tether-fleet` client](fleet-cli.md). It connects to an existing hub, not directly to a Mac.

## How it works

- Each Mac keeps serving its own browser page on its own loopback port, as it does without a hub.
- The Mac opens a control channel to the hub, a WebSocket authenticated with the Mac's host token.
  Over it the Mac reports its devices and its [load](#watching-the-macs-load), and answers
  requests for pairing codes.
- The hub serves its own copy of Tether's browser page under `/h/<id>/` for Mac `<id>`: the built
  page it was given when it started (see [Running the hub](#running-the-hub)), never the Mac's.
- The browser page needs three things from the Mac. For each, the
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
- A Mac that permits [fleet agents](#control-a-virtual-device-from-an-agent) can also accept a
  separate circuit for one held virtual device. It does not connect to the browser page.

## What the hub can and cannot see

The hub is trusted with who gets in, and with the page:

- It decides who is a member (individual accounts or shared invitations) and which Macs may
  connect (host tokens).
- It serves the page members run, so whoever runs the hub decides what a browser runs.
- It passes on the pairing codes members ask Macs for, so whoever runs the hub could pair a
  browser of their own with any Mac in the fleet.
- Build uploads, reviews, recordings and [run reports](#flow-runs) go to the hub itself. Unlike
  a paired remote-control session, live flow sharing and fleet agent control let the hub see the
  screen. The hub also sees agent requests and replies. Only share test data that is safe for
  the entire team and the operator.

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

The hub forwards the paired browser connection without reading its picture or input. A download
from a Mac passes through without being stored. **Shared material is different:** when you upload
a build, attach a picture, share a recording or report a flow run, the hub stores it for the team.
Keep private data off the screen before recording. Protect the state folder and its backups: they
also contain account details, password hashes, hashed access credentials and [load history](#history).

## Running the hub

[Operating a fleet](fleet-operations.md) has the LaunchAgent that keeps a hub running, proxy
configurations, backups, upgrades and removal.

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
- It prints the hub's address. If there are no accounts or shared invitations yet, it also makes
  one shared invitation and prints the join link once. Like every
  [shared invitation](#shared-invitations-without-accounts), it can be open in up to 100
  browsers at once.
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
| [Trusted proxy addresses](fleet-proxy.md) | `--trusted-proxies <ips>` | `TETHER_HUB_TRUSTED_PROXIES` | none; use a comma-separated list of exact IP addresses |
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

If the proxy rewrites `Host` or you want the hub to count failed sign-ins by client IP, follow
[Trusted reverse proxies](fleet-proxy.md). Do not trust client-supplied forwarding headers.

When it starts, the hub logs the names it answers to, so a mistyped origin shows at once:

```text
the hub answers to fleet.example.com and to localhost, 127.0.0.1 and [::1]; people open it at https://fleet.example.com (--public-origin)
```

### When the hub refuses a request

A request the hub refuses for its host, its origin or a missing WebSocket upgrade gets an answer
that says what the hub received and what it expected, and the hub logs one line about it, with
the address it came from. Of each kind it logs at most one such line a minute, then says how many
it left out. An answer of HTTP 500 or 507 is logged the same way, with the address and the cause.
What a request carried (its path, its `Host`, its `Origin`) appears in a line and in an answer
with `%XX` for every byte that is not a visible ASCII character, a space included, and cut after
100 characters: a request cannot make a line read as something else.

| What you see | What to check |
| --- | --- |
| "This hub answers to …, not to “…”" (HTTP 421) | The address people open is not the public origin (a wrong port, say): correct `--public-origin`. Or the proxy changes `Host`: make it pass the public host name on, or [send `X-Forwarded-Host`](fleet-proxy.md#what-to-send). |
| "This hub answers requests that come through its proxy only to …, not to “…”" (HTTP 421) | A [trusted proxy](fleet-proxy.md) sent the hub's own address, or another name, as the host. Make it pass the public host name on in `Host`, or send it in `X-Forwarded-Host`. |
| "… must come from the hub's own page, …" (HTTP 403) | The proxy drops or rewrites the browser's `Origin` header. Pass it on unchanged. |
| "… was not a WebSocket upgrade" (HTTP 426) | The proxy does not pass WebSocket upgrades on. Pass the `Upgrade` and `Connection` headers. |

### When the hub cannot write its state folder

The hub and its `host` and `invite` commands write to the state folder; when they cannot, they
name the file and the folder and say why. A person whose change to an account could not be saved
is told only that, or that the hub's disk is full; the file and the cause go to the hub's log. A
sign-in that works but cannot be saved is logged too: the hub tries again every few seconds, and
until it can save, people who sign in must sign in again after a restart. `status` reads the
folder without changing the hub's records, so it works on a read-only folder or on a copy of one.

| What you see | What to check |
| --- | --- |
| "Cannot use the state folder …" or "Could not write … in the state folder …: Permission denied" | Run the hub as the user that owns the folder, or choose another with `--state-dir`. |
| "… Read-only file system" | The folder is on a read-only disk. Choose a folder on another disk. |
| "… No space left on device", "The hub's disk is full; free some space on it and try again." | Free space on the disk that holds the state folder. |
| "could not save the members' sessions: …" in the log | The same. The hub tries again by itself and logs "saved the members' sessions again" once it can; wait for that line before you restart the hub. |
| "Its latest changes are not shown: …" from `status` | The folder cannot be written to and holds a `hub.sqlite3-wal` file with changes not yet in the database, as a copy taken while the hub ran does. Run `status` on a copy it may write to. |
| "Could not open the hub's database, …: the database is from a newer version of the hub" | A newer hub has used this folder. Run that version or a later one, or give this one another folder. |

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

## Adding people

For a team, set up individual accounts before sharing the address. Run `tether-hub admin init`
in a terminal on the hub machine, using the same state folder as `serve`. It asks for an email
and password without echoing the password. When running locally without a public origin or a
proxy, you can instead open `/setup` directly on the hub machine. For a new container, supply
`TETHER_HUB_ADMIN_EMAIL` and `TETHER_HUB_ADMIN_PASSWORD` from a secret store for the first start,
then remove them. They don't change an existing administrator's password.

**Creating the first administrator disables shared join links and signs out their members.**
Open `/account` to sign in. The browser opens **Builds** after sign-in; choose **Devices** to go
straight to a device. A page of the hub that sent you to sign in, such as a device's page, opens
again instead. An account session lasts seven days, and an account keeps its 20 newest
sessions: signing in on one more browser signs out the oldest. After five failed sign-ins for an
account from the same network peer, each further try waits progressively longer, up to 15
minutes. An IPv6 peer counts by its /64 network, and by its /48 as well, which allows 20 failed
sign-ins for an account before the waits start. The hub answers with HTTP 429 and a
`Retry-After` value in seconds. Trying other accounts never shortens a wait: the hub keeps the
full record of up to 64 accounts for a peer and the failures and waits of the rest, up to
200,000 records for all peers together, and it never drops a record that still waits. Should all
of those wait at once, which would take some 800 password checks a second kept up for half an
hour, anyone who tries an account the hub has no record for is refused until the first wait
ends. Short of that, a new account is never refused because others wait. When many sign-ins
arrive at once, each waits up to five seconds for its turn, and one peer, or one IPv6 /48, gets
at most two of the four turns that check passwords. One of the four is kept for peers with no
failed sign-in in the last 15 minutes, so peers that keep failing cannot keep out someone whose
peer has not, however many addresses they use. Signing in takes a peer off that record only when
all its failures were at the account signed in to, so an account of one's own does not buy the
kept turn back between guesses at someone else's. Someone who brings a new IPv4 address or IPv6 /48 for about
every two wrong passwords can still make everyone's sign-in wait, or be refused, for as long as
they keep that up. Changes by signed-in members have turns of their own. A wrong sign-in takes
as long whether or not the account exists. Behind a proxy, the peer is the proxy unless you
[configure trusted proxies](fleet-proxy.md) and the proxy sends `X-Forwarded-For`; until then,
everyone behind it counts as one peer, and five wrong passwords from any of them make an account
wait for all of them.

- **Administrators** manage the workspace and members under **Settings → Team**. Invite a person
  with their email and role, then send them the one-time link privately. It expires in seven days.
  A password reset link lasts two hours. Using it ends the person's sessions and revokes their tokens.
  Removing a member also revokes their tokens. Role changes close existing connections.
  Downloads of builds, recordings and videos end when their member is removed or signs out, and
  within a second when the token they use is revoked or expires.
  Removing or demoting an administrator invalidates links attributed to them.
  Older installations did not record who issued a link. Review pending invitations
  and resets after an upgrade. Revoke any unverified links and issue new ones as needed.
- **Developers and QA**, like administrators, can manage apps, builds and reviews. **Viewers**
  can open devices, test builds, leave comments, share recordings and read run results. These
  roles do not override device holds or the Mac's approvals.
- **Settings → Profile** changes your name and password. **Settings → Tokens** creates an API
  token with view, build write or virtual device control access. Viewers can create only view
  tokens; developers and QA also build write and device control tokens; only administrators can
  issue a token for a Mac. A device control token has no other access. A refused token says
  which kinds your role may create. Save a token when it appears; it won't be shown a second
  time. Revoking a Mac's token disconnects that Mac.
- In **Devices**, use the star to add a personal favorite. Choose **Select** to update
  multiple devices across Macs. Shift-click a second checkbox to select a range of visible
  rows. The checkbox in the action bar selects all matching devices, including collapsed groups.
- Administrators can choose **Hide…** or **Show…** for a selection. Review the affected
  devices and Macs before confirming. Hiding changes the team's default list and leaves
  access and active sessions unchanged. Turn on **Show hidden** to find hidden devices.
  Use the device menu to change a display name without affecting automation.

### Shared invitations without accounts

For a temporary fleet without accounts, the following command still works. People using the
same link share an identity and device sessions. They don't have a build library or run history.

```sh
tether-hub invite add "Design team"
```

It prints a join link once, `https://fleet.example.com/join#<secret>`. Whoever opens it joins the
fleet in that browser for 30 days. One link can be open in up to 100 browsers at once; opening it
again in a browser that has joined replaces that browser's session. With all 100 places taken,
the hub refuses another browser (HTTP 409) rather than sign anyone out, until someone signs out
or a session ends. Anyone who has the link can take its free places, so share it as you would a
password. The secret stays in the part of the address after `#`, which browsers do not send;
the page posts it to the hub and removes it from the address bar.
`tether-hub invite remove "Design team"` signs out everyone who joined with that link; add a new
invitation to start again with a new link.

Changes made with `host` and `invite` apply to a running hub without a restart.

## Builds and reviews

In **Builds**, choose **Upload Build**. For iOS, put one simulator `.app` at the root of a
`.app.zip`, `.tar.gz` or `.tgz` archive. A device `.ipa` won't work. For Android choose an `.apk`,
not an app bundle. The hub checks paths, links, archive sizes and metadata. It packages the
simulator app for transfer to the Mac and preserves the original APK. These checks do not verify
a publisher's signature or make an untrusted app safe to run.

The hub finds an app by its identifier for that platform, or adds it. An app can have different
identifiers for iOS and Android. Choose **Manage App** to move a platform to another app, separate
it into its own app, rename an app or delete it. Comments, recordings and run results stay with
the build. **Deleting an app immediately deletes its builds and their associated material.**

### Who appears on a review

When an administrator removes someone, their builds, image comments and recordings
stay available under the usual access and retention rules. On the next load, the
build and recording omit the person's name and the comments say **Removed member**.
Renaming an active account updates its bylines. Rejoining with the same email or
name does not restore the old account's comment permissions. Removing an account
leaves the content intact, including any names in the files or comment text.

The hub uses account IDs for these bylines. After the schema 11 upgrade, earlier
builds and recordings have no displayed uploader because the old rows stored only
a name. Comments already have IDs. The migration preserves the older strings in
private storage. Protect backups and restore the database and roster together.
A snapshot taken before removal can restore the former member and their access.
Review the [restore checklist](#running-the-hub) before reconnecting.

### Finding and testing builds

Builds are grouped by version. On a wider screen, **Find an app** appears for more than six apps;
on a narrow screen, open the app menu. Search by label or version and filter by review status. Editing
the version or build number only changes how the build is displayed. Clear it to restore the
file's value. A review marked **Done** must be reopened before another install. For notifications,
see [Review webhooks](review-hooks.md).

Choose **Test** to try a build:

1. Choose a connected Mac with a compatible device. Each card shows processor and memory use,
   free devices and whether the Mac can accept a session. A Mac short on memory may still have
   a running device you can use. See [When a Mac is full](#when-a-mac-is-full).
2. Choose a device. Search by the fleet name, original name or model, or filter by system
   version. The list follows changes to device availability while you choose. On the hub's
   built-in fallback page, **Test** goes straight to the list of compatible devices.
3. On the device page, choose **Install Build**. The Mac must allow browser installs and still
   asks for approval. Opening or reloading the link does not install anything. Once the build
   and device match, reloading returns to the same review. Switching devices removes the build
   from the address.

Open the build in **Builds** or choose **Build Review** beside the device to see the same
discussion. **Comments** shows the oldest first. Anyone on the team, including a Viewer, can
post text, one PNG, JPEG or WebP image, or both. Copy a comment's link to bring a teammate to
that comment on the build, not into your device session. Drafts stay in the page while switching
tabs in the inspector. Leaving the review or ending the session discards the draft.

**Recordings** lists the team's downloads and time left. Each is available for 72 hours. The
device page records only the mirror, not the discussion or audio. Open **Flow Runs** on the
build for automation results. **Schedule Deletion** keeps a build until its deadline (seven days
by default). Choose **Keep Build** before cleanup to cancel it. Cleanup runs on startup and hourly.

The hub reads `TETHER_MAX_BUILD_BYTES` (default 500 MiB), `TETHER_MAX_COMMENT_BYTES` (5 MiB per
image), `TETHER_MAX_RECORDING_BYTES` (2 GiB) and `TETHER_BUILD_TTL_DAYS` (7). The page limits
comment images to 5 MiB and the browser install protocol limits an app to 512 MiB. Set the
reverse proxy's upload size and timeout accordingly. Leave room for the temporary upload and
the processed build. The hub receives up to eight uploads at once, at most four from one person,
across their browser tabs and all of their tokens, so one CI token can run four jobs at once; run
screenshots and video chunks count too. Another upload waits up to five seconds for a turn, then
gets `503` with `Retry-After` and `X-Tether-Hub: busy`. The hub has stored nothing of it, so it can
be sent again as it is, and the `tether` command sends screenshots and video chunks again by
itself. A `503` without that header comes from the reverse proxy, which may have passed the
request on: check what the hub has before sending it again. A build, image or
recording upload may take up to 20 minutes. It ends with `408` if, over a minute, it sends less
than 32 KiB a second, or for a file under 37.5 MiB, less than a twentieth of the file, the pace
that finishes it within 20 minutes. Whatever the file's size, it must also send at least 4 KiB a
second, 240 KiB a minute, or the rest of the file if that is less, so a file under 240 KiB
arrives within a minute. An upload on a slow connection finishes as long as it keeps up that
pace. Sending a library build to a device with `install_app` does not use an upload turn:
the hub sends up to eight stored builds at once, at most four for one person, and one waits up
to five seconds for its turn. The first download of a build takes one of those turns while the
hub works out the build's checksum. If none comes within five seconds, the download gets the
same `503` with `Retry-After` and `X-Tether-Hub: busy`, and can be asked for again.

### Uploading from CI

With a build-write API token in the job's secret environment, use
[`tether-fleet builds upload`](fleet-cli.md#upload-a-build) or the HTTP request below.

Create a write token under **Settings → Tokens**. Protect it as a masked CI secret. The example
passes the authorization header through standard input rather than a command-line argument.
Keep shell tracing off. Use the HTTPS address of your own fleet, not a Mac's token or address.

```sh
printf 'Authorization: Bearer %s\n' "$TETHER_HUB_API_TOKEN" | \
  curl --fail-with-body --silent --show-error --header @- \
    --form 'file=@Notes.app.zip' --form-string 'label=staging' \
    --form-string "comment=Built from $CI_COMMIT_SHA" \
    https://fleet.example.com/api/v1/builds
```

The JSON result includes `id` and `app_id`. Optional form fields are `app_id`, `status`,
`version_name`, `build_number`, `label` and `comment`. API tokens can read `/api/v1/fleet`,
`/api/v1/apps`, `/api/v1/builds` and `/api/v1/runs`. A write token can also post to `/api/v1/comments`
with `build_id`, `body` and optionally one `attachment`. Don't mix tokens and browser cookies.

## Flow runs

**Runs** lists reports from [automated flows](flows.md). Filter by source, status, failure cause
or flow name. Choose **Environment problems** with **All statuses** to include runs that stopped
before a check could finish. The failure cause is for the whole run; individual flows may differ.
Open a result to see the failure category, device, timings, checks and any suggested selector
changes. A product failure means a check failed; an environment problem means the runner couldn't
perform the test. **Failures only** hides other flows. Expand a flow to see each step. When the
runner opts in with `--share-selectors`, **Copy Selector** copies a proposed change; the page
never applies it or runs it for you.

When both ends support heartbeats, the CLI requests `"heartbeat": true`
on `POST /api/v1/runs`. After the hub echoes the flag, the CLI sends
`{}` to `POST /api/v1/runs/<id>/heartbeat` using its reporting credential
every 30 seconds, plus request time. The hub gives the runner 180 seconds
from creation or the last successful heartbeat. Late results and heartbeats
receive HTTP 409. The hub checks deadlines at startup and every ten
maintenance ticks (normally about ten seconds). It marks expired runs
**Aborted** with an environment failure and retires their Watch feeds.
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
received since opening. It keeps the last screen during a browser reconnect and after sharing
ends. Close the tab to clear it. The hub does not save this live feed; the usual run report
and any separately shared screenshots remain.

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

Open the CI job or related build from the report when available. Running reports update every
five seconds. An unfinished report with no update for a day is marked cancelled at cleanup.
Reports without a build are kept for seven days after finishing. Others last until build deletion.

### Play a flow video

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

### Read reports from an agent

For the steps and a client configuration to copy, see
[Connect agents and CI to a fleet](fleet-agents.md).

Configure a separate stdio MCP server with command `tether` and arguments
`["mcp", "fleet", "https://hub.example.com"]`, substituting your hub's origin. Give this process
a **view-only** `TETHER_HUB_API_TOKEN` through the client's secret environment, not a device
token or a token in the command. HTTPS is required except on loopback. In this mode the server cannot
control a device, install builds, write records or change the Mac's MCP settings.

- `get_testing_guide` gives a short checklist for testing and reporting.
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

### Run a suite from the CLI

Use `tether flow run flows/*.yaml --hub https://hub.example.com --build 42 --parallel 4` to
install one library build and distribute files across up to four compatible virtual devices.
Enable device control on the Mac and create a device control token as described below. Set it
in `TETHER_HUB_API_TOKEN`. To record results in **Runs**, supply a separate build-write token in
`TETHER_HUB_RUN_TOKEN`. Use tokens belonging to the same member to link an explicitly shared
live view. See [Run on a fleet](flows.md#run-on-a-fleet) for selection, permissions and privacy.

On iOS and iPadOS 18.5 or later, `--service-tier lean` or `--service-tier slim` reduces the
simulator's background work. Use `--keep push,photos` for features a suite needs or choose
`--service-tier stock` for a normal boot. Changing the selection restarts a running simulator.
The device list marks reduced services until the next restart; **Runs** shows what was requested.

### Restrict device control by pool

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

### Control a virtual device from an agent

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

#### Limit simultaneous disposable workers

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

#### Disposable workers

**Single-use iOS simulator (experimental).** Use a dedicated macOS account and
an isolated test hub. Without [pool restrictions](#restrict-device-control-by-pool),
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
[Restrict access by pool](#restrict-device-control-by-pool). The worker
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
requires `--allow-flow-files`. The CLI offers [build installation](#installing-from-an-agent)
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

#### Read a virtual device over HTTP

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
on that connection instead. A `409` means the device is unavailable; refresh the list. The hub
allows four simultaneous inspection requests (`503` if full), sends `Cache-Control: no-store`
and does not save the results. The response can still reveal anything on the screen.

#### Watch a fleet agent

Only on a device safe to show to the entire team, start the MCP server with:

```sh
tether mcp fleet https://hub.example.com --allow-devices --share-live
```

`connect_device` now returns a `watchUrl`. Ask the agent for it before testing. The link
uses the hub's public HTTPS address if configured, otherwise the address given to the CLI.
A loopback address only works on the computer running the CLI. The dashboard doesn't list
these links. Any signed-in teammate with the link, including a Viewer, can watch. Up to four
tabs can watch at once. The page has no sound or controls.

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

#### Installing from an agent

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
for an agent that should only see reports. Review unattended Mac approval settings before
enabling fleet agents. If a connection drops, check whether the install already took effect.

## Opening a device

On desktop, **Settings** sits above your account at the bottom of the sidebar. On mobile,
open the account menu. Under **Settings → Profile → Theme**, choose **System** (the default),
**Light** or **Dark**. System follows your operating system. The choice applies to Fleet
and Watch in this browser, including other tabs on the same origin. The device browser
page keeps its own appearance. If storage is blocked, the change lasts for this page only.

Choose **Devices** in
the sidebar, or in the navigation bar on a narrow screen. Use the sidebar button or ⌘B (Ctrl+B)
to switch between icons and full labels. The browser remembers your choice. On an older web root
without `dashboard/ui.js` and `dashboard/ui.css`, the hub uses its built-in page with tabs instead.

The fleet page lists the devices of every connected Mac above the Macs themselves, grouped by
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
  local agent on the Mac, through its MCP server or the `tether` command, shares one holder, "an
  agent". Each remote fleet agent has its own hold. Nobody is told an agent's name.
- **A session starts** when a holder opens a free device: a person by showing it (its picture, or
  one of the devices on the canvas) or by sending it anything, an agent with any tool call on it.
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
- **Someone else's device** is not shown: no picture, no screenshots and no tool calls; the page
  says who has it and since when. A device that waits for its person can be taken over after
  confirming, and the person who lost it is told who took it and when as soon as they come back.
  A person who is still connected cannot lose their device. A device an agent drives can be
  watched by anyone paired, without sending input, and taken over with Take Control; the agents'
  calls on it are then refused until that person's session ends.
  Taking control through Web Remote needs protocol 14 on both ends. Each
  confirmation applies to one agent session or one period of absence. It
  cannot claim a free device or displace a replacement. Older Macs and pages
  that both predate this check can still accept device-only confirmations.
  Upgrade the Mac and reload the page.
- **At the end of a session**, a simulator or emulator the session started is shut down; one that
  was already running is left running, and a real device is never turned off. Removing a pairing,
  or the invite a member joined with, ends that person's sessions at once. When the Mac's daemon
  stops, every session ends and what the sessions started is shut down; a daemon killed outright
  cannot, so what its sessions started keeps running.
- **Before the next person gets a device**, what the last session started on it ends: its live
  pictures stop, its tool calls, flow steps, app installs and media imports still waiting never
  run, a recording it started on the Mac stops if it still runs (the movie stays on the Mac,
  offered to no one), and a network capture it started stops if it still runs, with the device's
  network settings put back. A recording or capture that already stopped another way needs
  nothing, and one someone else started since goes on. A call that already reached the device is
  waited for, up to its own time limit and ten seconds more. Until then the device is refused as
  being cleaned up. A call that outlives that wait keeps the device refused until it returns. If
  stopping a recording or capture fails, the Mac keeps refusing the device for the lifetime of its
  session manager, as after a failed shutdown. When the daemon stops, calls still under way are
  waited for at most ten seconds.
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

### Simulators and the Mac's clipboard

Simulator's **Edit ▸ Automatically Sync Pasteboard** gives every simulator the Mac's clipboard.
With it on, whoever holds a simulator on a shared Mac can paste in it what was last copied on that
Mac, by anyone, and what they copy there reaches the Mac and the other simulators. `tether serve`
says so once as it starts, in its output and in the daemon's log, when it keeps sessions and the
setting is on. Turn it off in Simulator, or with
`defaults write com.apple.iphonesimulator PasteboardAutomaticSync -bool false`; Tether reads the
setting and never changes it.

### Live picture quality

Beside the frame rate, **Smooth** means the browser decodes H.264 through WebCodecs. **Standard**
uses Tether's software H.264 decoder on the viewing computer. Click **Standard** or **JPEG** to
see why the browser switched and how to [change the codec](remote.md#browsers-and-the-stream).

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
to adjust these values or set a resolution limit for every browser.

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

### Members and the hub

- **Who a member is.** When the browser needs a pairing, the hub asks the Mac for one on the
  member's behalf. The Mac keeps an opaque member identifier and display name with the pairing.
  An individual account has its own browser keys, separate from other accounts on the same
  browser. Without accounts, everyone using one shared invitation is the same person to the Mac.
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
| With sessions | From before sessions | The Mac keeps sessions for the people at its page, with its own grace period, and tells the hub nothing about them; each pairing the hub asks for is a person of its own. |
| With sessions | With sessions | As described in [One person per device](#one-person-per-device). |

Current Macs require an exact session ID for **End** from the hub. If an older hub
knows only the device, use **End Session** on the device page. A current hub
accepts a device-only request from the holder of a reported legacy session
only when the Mac lacks support for exact IDs.

The load limit and the agents' cap also depend on both versions.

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
