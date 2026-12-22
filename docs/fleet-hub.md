# Running the hub

Start, configure and secure the hub of a [fleet](fleet.md), and run it in a container. To keep a
hub running as a service, see [Operating a fleet](fleet-operations.md).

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

## One Mac, one command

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
  [shared invitation](fleet-people.md#shared-invitations-without-accounts), it can be open in up to 100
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
`--allow-display-sleep` (see [Staying awake](fleet-macs.md#staying-awake)), `--real-devices` (see [Real
devices](fleet-macs.md#real-devices)), what the Mac [offers](fleet-macs.md#offering-part-of-a-mac)
(`--offer`, `--tags` and the like), `--demo` and `--detached`, and `--socket` like every command. It
reads [the Mac's settings file](fleet-configuration.md#a-macs-settings-file) too. `--state-dir` is the hub's state folder, so
the Mac's is `--mac-state-dir`:

```sh
tether hub serve --join --name "Test Mac" --port 48650 --mac-state-dir ~/fleet-mac --demo
```

For anything else, such as a tunnel, run the hub with `tether hub serve` and join with
`tether serve --hub` in two terminals.

## From nothing to a device in the browser

On one Mac with Xcode and an iOS simulator, with the `tether` command installed:

```sh
tether hub admin init
tether service install hub --join --detached
tether hub health
```

Open `http://localhost:48640/`, sign in as that administrator, open **Devices** and choose
**Open**. Members who are elsewhere need the hub on an `https://` address
([Over HTTPS](#over-https)) and an invitation ([Adding people](fleet-people.md)).
[Share simulators with your team](team-simulators.md#set-up-a-fleet) walks through each step, and
[Start at login](fleet-operations.md#start-at-login) covers the service. To keep the hub's
settings in one file, see [The settings file](fleet-configuration.md#the-settings-file).

## Settings

Every setting has one option and one environment variable; an option wins over its variable.
This table is the short form: [Fleet configuration](fleet-configuration.md) lists every setting,
the files in the state folder and the fixed limits.
`serve` reads all of them, the other commands the state folder (and `health` the address).

| Setting | Option | Variable | Default |
| --- | --- | --- | --- |
| State folder | `--state-dir` | `TETHER_HUB_STATE_DIR` | `$XDG_STATE_HOME/tether-hub`, else `~/.local/state/tether-hub` |
| Address to listen on | `--listen` | `TETHER_HUB_LISTEN` | `127.0.0.1:48640`; a port alone means that port on `127.0.0.1` |
| Address people open | `--public-origin` | `TETHER_HUB_PUBLIC_ORIGIN` | none: the hub answers only to loopback names |
| [Trusted proxy addresses](fleet-proxy.md) | `--trusted-proxies <ips>` | `TETHER_HUB_TRUSTED_PROXIES` | none; use a comma-separated list of exact IP addresses |
| Browser page | `--web-root` | `TETHER_HUB_WEB_ROOT` | `web/` beside the `bin/` folder the program is in, when it holds the page |
| Grace period of a session | `--session-grace` | `TETHER_HUB_SESSION_GRACE` | `5m`; seconds, or a number with `s`, `m` or `h`, from 10 seconds to 24 hours (see [One person per device](fleet-sessions.md#one-person-per-device)) |
| Load limit of every Mac | `--load-limit` | `TETHER_HUB_LOAD_LIMIT` | `80`; a percentage from 1 to 99, or `off` (see [When a Mac is full](fleet-sessions.md#when-a-mac-is-full)) |
| Devices agents may keep started on each Mac | `--agent-devices` | `TETHER_HUB_AGENT_DEVICES` | `auto`: each Mac works it out from its memory; or a number from 1 to 64 |
| Days of hub events to keep | `--event-days` | `TETHER_HUB_EVENT_DAYS` | `30`; from 1 to 365 (see [Recent hub events](#recent-hub-events)) |
| Days of usage figures to keep | `--usage-days` | `TETHER_HUB_USAGE_DAYS` | `90`; from 1 to 400 (see [Usage](fleet-operations.md#usage)) |
| What the hub logs | `--log-level` | `TETHER_HUB_LOG_LEVEL` | `info`; or `error`, or `debug` (see [How much the hub logs](#how-much-the-hub-logs)) |

`tether-hub health` asks the hub on the address to listen on whether it is up (over loopback when
it listens on every address) and exits 0 when it answers, 1 when it does not. `tether-hub status`
says what it is doing (see [Status](fleet-macs.md#status)).

## Recent hub events

Run these commands on the hub computer as the account running the service. Give them
the same `--state-dir` as the server. You can also use `tether hub logs` or the
`events` alias.

```sh
tether-hub logs --lines 20
tether-hub logs --follow
tether-hub logs --event worker.disconnected --host "Studio Mac"
tether-hub logs --since 1767225600 --json
tether-hub logs --after "$cursor" --lines 50 --json
tether-hub logs --lines 512 --csv > events.csv
```

The hub keeps its operational events in `hub.sqlite3`, so they outlive a restart and `logs`
works whether or not the hub runs. It keeps 30 days (`--event-days`, 1 to 365) and never more
than 100,000 events, dropping the oldest first. The default view shows the last 100; set
`--lines` from 1 to 512, `--since` for an inclusive lower bound in whole Unix seconds,
`--event` for one kind of event and `--host` for one Mac, by name or ID. `--csv` prints the
same rows as comma-separated values, with a cell that starts like a spreadsheet formula
prefixed with `'`.

An event holds its time, its typed name, and only what exists to identify things: the Mac's ID
and name, a booking ID, a device ID, a token ID, a reason code and one number. It never holds
request text, addresses, paths, member names, email addresses or credentials. The same event
about the same thing within a minute is written once, followed by a row that says how many more
times it happened (`repeated`). Recording an event never waits for the database and never fails
a request: events wait in a queue of 4,096 and are written once a second. When the queue is
full, `events.dropped` says how many were lost; when the database cannot be written, the events
stay in memory, the hub's log says so once, `status` says so, and `logs` warns on standard
error that it shows only what was saved.

| Events | What happened |
| --- | --- |
| `hub.started`, `hub.stopping`, `hub.web-unavailable` | The hub started, began to stop, or has no browser page |
| `worker.connected`, `worker.disconnected` | A Mac connected or went away; `reason` says why (`closed`, `went-away`, `replaced`, `removed`, `token-expired`, `unresponsive`, ...) |
| `worker.refused`, `worker.removed` | A Mac's link was refused (`unknown-token`, `no-token`, `removed`), or a removed Mac was disconnected |
| `worker.tags-changed` | A Mac gives its devices other [tags](fleet-macs.md#tags) than before (`number` is how many devices) |
| `worker.drain-started`, `worker.drain-ended` | Agent admission on a Mac was paused or resumed |
| `request.dispatched`, `worker.slot-returned` | An agent's connection went to a device on a Mac, or the device came back |
| `booking.requested`, `booking.queued`, `booking.granted`, `booking.renewed` | A booking was made, waited (`number` is its place, and `reason` is `priority=<n>` when an [admission program](fleet-admission.md) gave it one), got its device (`number` is the wait in milliseconds), or was extended |
| `booking.released`, `booking.expired`, `booking.declined`, `booking.rejected` | A booking ended, ran out (`queue-expired`, `lease-expired`), found no device (`busy`, `unavailable`), or was refused before it queued (`not-allowed`, `limit-reached`, `stale-id`, `host-offline`, `platform-unavailable`, `admission-denied`, `holder-limit`, `mac-not-for-agents`, `requirements`, `unreported`, ...) |
| `admission.failed` | The [admission program](fleet-admission.md#when-the-program-fails) gave no decision; `reason` says why (`timed-out`, `exit-status`, `not-trusted`, ...) |
| `config.reloaded`, `config.failed` | A settings file was applied or refused; `reason` names it: `hub-json`, `alerts-json` or [`settings-json`](fleet-configuration.md#the-settings-file) |
| `tunnel.connected`, `tunnel.lost` | The [SSH tunnel](fleet-access.md#reach-the-hub-through-an-ssh-tunnel) connected, or no longer reaches the hub |
| `events.dropped`, `events.failed`, `events.recovered` | Events were lost to a full queue, or the history could not be written, or can again |
| `history.failed`, `history.recovered` | Samples for the charts could not be written, or can again |
| `sessions.unsaved`, `sessions.saved` | Members' sign-ins could not be saved, or can again |
| `request.invalid-host`, `request.invalid-origin`, `request.missing-upgrade`, `request.failed` | Requests the hub turned away, counted rather than described |
| `alert.failed` | The hub gave up on an [alert](fleet-alerts.md); `label` is the destination's name |
| `device.provisioned`, `device.ready`, `warm-pool.replenishing`, `device.deleted` | A Mac created a disposable device, booted it (`number` is the boot in milliseconds), began making a fresh one, or deleted one |
| `device.quarantined`, `device.crash-detected`, `memory.pressure-changed`, `disk.pressure-detected` | A Mac could not confirm a device's cleanup, saw a started device nobody held stop by itself, changed its memory pressure (`reason` is `normal`, `warning` or `critical`), or is low on disk (`number` is the GiB left) |
| `simulator.problem-detected`, `simulator.service-restarted`, `simulator.recovered` | A Mac named a [problem with Xcode's simulator service](fleet-troubleshooting.md#simulators-on-a-mac) or one simulator (`reason`, such as `service_not_answering`), ended the service with `--recover-simulators`, or saw it work again |
| `device.boot_stalled` | A device was still starting after two minutes; `reason` is the stage it was in: `starting`, `state`, `bootstatus`, `display` or `interface` for a simulator, `booting` for an emulator. Once for each start, which goes on |
| `device.recovered`, `device.recovery_failed` | After the Mac restarted, a [worker slot](fleet-disposable-workers.md#after-the-mac-restarts) was cleared of what the last worker left there, or waits for a person |
| `device.purged`, `device.purge_failed` | `worker recover` or `worker empty` removed the device a parked slot still held, or could not |
| `driver.started` | Control of a real device started; `reason` is `hid` for the device's own input service or `xctest` for Tether's test runner |
| `device.idle_cpu` | What a prepared device of a disposable worker uses while nobody holds it, measured once for five seconds a minute after it is ready: `number` is percent of one core, so 200 is two busy cores, and `reason` the simulator's service tier. Nothing is measured once someone took the device |
| `capacity.empty`, `capacity.back` | A Mac's last free device was taken or became unavailable (`number` is how many devices it has), and one is free again (`number` is how many are). The hub sees this in the Mac's list, so it works with every Mac that says who holds its devices. Disposable workers are left out: their one device is taken as a rule |
| `baseline.saved`, `baseline.removed`, `baseline.stale` | In a pool of [disposable workers](fleet-disposable-workers.md), a baseline was added or removed, or no longer fits its Mac. `reason` is its name and version |
| `seed.settle_started`, `seed.settle_ended` | A warm device waits until its own processes are quiet, and stopped waiting (`number` is the seconds). `reason` is the baseline it was made from |
| `device.absence-detected` | A device someone held left its Mac's list while it was held. The hub notices this itself, so it works with every Mac except a disposable worker, whose list empties after its one hold as a rule |
| `component.requested`, `component.install-started`, `component.installed`, `component.install-failed`, `component.removed` | An administrator asked for an [iOS runtime or Android image](fleet-macs.md#from-the-hub) (`number` is how many Macs), and what became of it on each Mac. `device` names it, such as `ios-26.0`; `reason` says why it failed |
| `worker.events-dropped`, `worker.events-limited` | A Mac's own queue of 256 unsent events overflowed, or the hub took no more than 120 events a minute from it; `number` says how many |

`--json` gives a `cursor` and the `entries`, each with these fields. A field that does not apply is
left out. `--csv` has the same as columns, all of them every time, and calls `at` `time`, written as
a date in UTC.

| Field | Meaning |
| --- | --- |
| `sequence` | The entry's place in this hub's history |
| `at` | When it happened, in seconds since 1970 |
| `event` | One of the names above |
| `mac` | The Mac's ID |
| `label` | The Mac's name then; for `alert.failed`, the destination's name |
| `device` | The device's ID |
| `booking` | The booking's ID |
| `actor` | The ID of the token or member the event concerns |
| `reason` | A short code |
| `number` | A count or duration, as the event's row says |
| `repeated` | How many more times the same event happened within a minute |
| `connection` | A number that tells one connection of a Mac from the next |

With `--json`, save the returned `cursor` after processing `entries`. Use it with
`--after` in place of `--since` to read forward in order, across restarts. Repeat while `more`
is true. `truncated` warns that earlier entries were omitted or have expired. With `--follow`
the command prints the initial page and one JSON object per new page on separate lines. A
cursor from another hub, or from a hub from before the event history, is refused with a
message; so is one whose events have expired. Start again without a cursor.

A Mac running this version reports its own events (the rows from `device.provisioned` to
`seed.settle_ended`, and what became of a component) when the hub takes them; the hub stamps each
with the Mac of the connection it came over, keeps only a device ID, a short code or a baseline's
name and version, and a number from it, and ignores kinds it does not know. A report keeps the
Mac's own time, but never earlier than the end of its
last connection (at most a day back) and never later than now. A disposable worker's first
events wait on the Mac until its link is up, and as it retires it gives its last ones up to three
seconds to arrive before it closes the link. If the queue of 256 is full, the oldest event gives
way. Older Macs and older hubs neither send nor expect them.

Administrators read the same events over HTTPS (see
[Operational history over HTTPS](fleet-operations.md#operational-history-over-https)).

### How much the hub logs

`--log-level` (`TETHER_HUB_LOG_LEVEL`) sets what the hub writes to standard error: `error`
for failures only, `info` (the default) for what it does, and `debug` for every event as well,
by name and IDs. The hub writes no log files of its own; let the service manager keep and rotate
standard error. journald does that by itself (see `journalctl -u tether-hub` and
`SystemMaxUse=` in `journald.conf`).

Where the service manager writes to a file, the hub keeps that file open, so a tool that only
renames it (`newsyslog` on a Mac does) leaves the hub writing to the renamed file. Copy the file
and empty it instead. On Linux, that is `logrotate` with `copytruncate`. For a hub started by
launchd with `StandardErrorPath`, run this from a job of its own, once a day for example:

```sh
cd ~/Library/Logs && cp tether-hub.log tether-hub.log.1 && : > tether-hub.log
```

## Over HTTPS

On a private network you can [import a certificate and serve HTTPS and WSS directly](fleet-access.md)
with `--https <ip>`. Keep `--listen` on loopback in that mode.

If a reverse proxy serves HTTPS, have it pass WebSocket upgrades and the `Host` header
through. Tell the hub the address people open.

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

## When the hub refuses a request

A request the hub refuses for its host, its origin or a missing WebSocket upgrade gets an answer
that says what the hub received and what it expected, and the hub logs one line about it, with
the client's address. Behind a trusted proxy or the hub's tunnel that is the address in
`X-Forwarded-For`; when the proxy sent none, the line says that the client is unknown. Of each
kind it logs at most one such line a minute, then says how many
it left out. An answer of HTTP 500 or 507 is logged the same way, with the address and the cause.
What a request carried (its path, its `Host`, its `Origin`) appears in a line and in an answer
with `%XX` for every byte that is not a visible ASCII character, a space included, and cut after
100 characters: a request cannot make a line read as something else.

| What you see | What to check |
| --- | --- |
| "This hub answers to …, not to “…”" (HTTP 421) | The address people open is not the public origin (a wrong port, say): correct `--public-origin`. Or the proxy changes `Host`: make it pass the public host name on, or [send `X-Forwarded-Host`](fleet-proxy.md#what-to-send). |
| "This hub answers requests that come through its proxy only to …, not to “…”" (HTTP 421) | A [trusted proxy](fleet-proxy.md) sent the hub's own address, or another name, as the host. Make it pass the public host name on in `Host`, or send it in `X-Forwarded-Host`. |
| "… must come from the hub's own page, …" (HTTP 403) | The proxy drops or rewrites the browser's `Origin` header. Pass it on unchanged. |
| "This address takes a WebSocket, and this request was not a WebSocket upgrade. …" (HTTP 426; HTTP 400 on a Mac's address) | The proxy does not pass WebSocket upgrades on. Pass the `Upgrade` and `Connection` headers. |

## When the hub cannot write its state folder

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

## In a container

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

The image has no `ssh` and no shell, so the hub's
[SSH tunnel](fleet-access.md#reach-the-hub-through-an-ssh-tunnel) (`--tunnel`) does not work in
it. Run that hub outside a container, on a machine with OpenSSH.

With Docker Compose, and Caddy in front of it for HTTPS (it gets a certificate for the name and
passes WebSockets and the `Host` header on), use
[`Tools/tether-distribution/hub/compose.yaml`](../Tools/tether-distribution/hub/compose.yaml):
replace `fleet.example.com` with the hub's name and run `docker compose up -d` beside it. It checks
the hub's health with `tether-hub health`, starts the proxy once the hub answers, and gives the hub
60 seconds to stop cleanly before Docker kills it.

Only the proxy is reachable from outside; the hub's port stays inside the Compose network. Manage
the fleet from outside the container with the same commands, run inside it:

```sh
docker compose exec hub tether-hub invite add "Design team"
docker compose exec hub tether-hub host add "Studio Mac"
```

(`docker exec <container> tether-hub …` without Compose.) Each prints its link or token once,
with the hub's public address in it. The Mac then joins as [Adding Macs](fleet-macs.md#adding-macs) says.
`docker compose exec hub tether-hub status` shows the Macs and their load: it runs as the hub's
user, the only one the hub answers.

## On a Linux server

`tether-hub service install hub` runs the hub as a systemd user unit of the account you are logged
in as ([Start at login](fleet-operations.md#start-at-login)). A user unit stops when you log out
unless an administrator runs `loginctl enable-linger <user>`; `install` says so.

For a server where the hub runs as a system service under its own account,
`tether-hub service print hub --system` shows a hardened system unit with the options you give it:
a private filesystem view with only the state folder writable, no new privileges, a filter on
system calls, and the capability to bind a port below 1024 only when `--listen` or `--https` asks
for one. Install it yourself with `systemctl`. It is a starting point, not a tested configuration:
check it on your distribution before you rely on it.
