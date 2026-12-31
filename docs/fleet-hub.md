# Running the hub

Start, configure and secure the hub of a [fleet](fleet.md), and run it in a container. To keep a
hub running as a service, see [Operating a fleet](fleet-operations.md).

To lend one Mac's devices to yourself and your agents, you need nothing on this page:
[`tether lend`](fleet-lend-and-borrow.md) sets up a hub by itself.

[Operating a fleet](fleet-operations.md) has the LaunchAgent that keeps a hub running, proxy
configurations, backups, upgrades and removal.

## Install on Linux

One Linux archive serves both x64 and ARM64. It includes `tether-hub`, the dashboard,
Web Remote and `tether-fleet`. Use a glibc system such as Debian 13. Keep the extracted
directories together. The launchers in `bin/` select the native programs automatically.
CI runners can [extract just the native CLI](fleet-cli.md#install) from the same archive.

Choose a [release](https://github.com/ldakhoa/tether/releases) with the complete Linux package.
Enter its version without the leading `v` when prompted. The example starts a local hub.

```sh
(
  set -eu
  printf 'Release version: '
  read -r version
  archive=tether-$version-linux.tar.gz
  base=https://github.com/ldakhoa/tether/releases/download/v$version
  dest="$HOME/.local/opt/tether-$version"
  mkdir -p "$dest"
  cd "$dest"
  curl -fsSLO "$base/$archive"
  curl -fsSLO "$base/SHA256SUMS"
  awk -v file="$archive" '$2 == file' SHA256SUMS | sha256sum -c -
  tar -xzf "$archive"
  ./bin/tether-fleet --version
  ./bin/tether-hub init
  ./bin/tether-hub serve
)
```

Open `http://localhost:48640/`. For remote access, follow [Operating a fleet](fleet-operations.md).

Add the extracted `bin/` directory to your `PATH` to use both commands from another terminal.
The [Fleet CLI](fleet-cli.md) provides MCP, Android setup and diagnostics, worker commands and
systemd service management. Android SDKs and device images are separate. See
[Linux worker requirements](fleet-disposable-workers.md#workers-on-a-linux-machine) for KVM
and [container options](fleet-disposable-workers.md#android-in-a-container-without-kvm) on ARM64.

## Build from source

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
tether hub init --join --service
tether hub health
```

[`init`](fleet-operations.md#set-up-a-hub) asks where people will open the hub (press Return for
this computer only) and for the first administrator, then installs the service. Open `http://localhost:48640/`, sign in as that administrator, open **Devices** and choose
**Open**. Members who are elsewhere need the hub on an `https://` address
([Over HTTPS](#over-https)) and an invitation ([Adding people](fleet-people.md)).
[Share simulators with your team](team-simulators.md#set-up-a-fleet) walks through each step, and
[Start at login](fleet-operations.md#start-at-login) covers the service. To keep the hub's
settings in one file, see [The settings file](fleet-configuration.md#the-settings-file).

From a terminal or a script, [`tether borrow`](fleet-lend-and-borrow.md) gets a device by its name.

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
| Grace period of a session | `--session-grace` | `TETHER_HUB_SESSION_GRACE` | `5m`; seconds, or a number with `s`, `m` or `h`, from 10 seconds to 24 hours (see [One person per device](fleet-sessions.md#one-person-per-device)). It is not how long a silent Mac counts as connected, which is always [45 seconds](fleet-configuration.md#a-lost-connection-and-the-two-graces) |
| Load limit of every Mac | `--load-limit` | `TETHER_HUB_LOAD_LIMIT` | `80`; a percentage from 1 to 99, or `off` (see [When a Mac is full](fleet-sessions.md#when-a-mac-is-full)) |
| Devices agents may keep started on each Mac | `--agent-devices` | `TETHER_HUB_AGENT_DEVICES` | `auto`: each Mac works it out from its memory; or a number from 1 to 64 |
| Days of hub events to keep | `--event-days` | `TETHER_HUB_EVENT_DAYS` | `30`; from 1 to 365 (see [Recent hub events](#recent-hub-events)) |
| Days of usage figures to keep | `--usage-days` | `TETHER_HUB_USAGE_DAYS` | `90`; from 1 to 400 (see [Usage](fleet-operations.md#usage)) |
| What the hub logs | `--log-level` | `TETHER_HUB_LOG_LEVEL` | `info`; or `error`, `warn` or `debug` (see [How much the hub logs](#how-much-the-hub-logs)) |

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
`--lines` from 1 to 512, `--since` for an inclusive lower bound, either how long ago (`10m`,
`2h`, `3d`, up to `400d`) or a time in whole Unix seconds,
`--event` for one kind of event and `--host` for one Mac, by name or ID. `--csv` prints the
same rows as comma-separated values, with a cell that starts like a spreadsheet formula
prefixed with `'`.

An event holds its time, its typed name, and only what exists to identify things: the Mac's ID
and name, a booking ID, a device ID, a token ID, a reason code and one number. It never holds
request text, addresses, paths, member names, email addresses or credentials. One text is written
as it was typed: the `--reason` an administrator gives for ending a hold. The same event
about the same thing within a minute is written once, followed by a row that says how many more
times it happened (`repeated`). What an administrator token only reads is joined for an hour in the
same way, so that a script that asks every few seconds does not push out the rest. Recording an event never waits for the database and never fails
a request: events wait in a queue of 4,096 and are written once a second. When the queue is
full, `events.dropped` says how many were lost; when the database cannot be written, the events
stay in memory, the hub's log says so once, `status` says so, and `logs` warns on standard
error that it shows only what was saved.

| Events | What happened |
| --- | --- |
| `hub.started`, `hub.stopping`, `hub.web-unavailable` | The hub started, began to stop, or has no browser page |
| `worker.connected`, `worker.disconnected` | A Mac connected or went away; `reason` says why (`closed`, `went-away`, `replaced`, `removed`, `token-expired`, `unresponsive`, ...) |
| `worker.refused`, `worker.removed` | A Mac's link was refused (`unknown-token`, `no-token`, `removed`), or a removed Mac was disconnected |
| `host.retired` | A Mac nobody saw for as long as [`host-retention`](fleet-operations.md#macs-that-stay-away) allows left the list, and its token ended. `number` is for how many days it was away; `reason` is `pool-row` when `device-pools.json` has a row for it |
| `worker.tags-changed` | A Mac gives its devices other [tags](fleet-macs.md#tags) than before (`number` is how many devices). `added` and `removed` name the tags that are new on a device and gone from one, at most 16 each |
| `platform.available`, `platform.unavailable` | A Mac can run a platform again, or no longer; `reason` is `ios` or `android`. What a Mac first says of a platform is not one of these, and only Macs that offer device control to agents are followed |
| `queue.changed` | How many requests wait for a Mac is not what it was. `counts` has `waiting` and, while something waits, `oldest_seconds`. At most one for a Mac in ten seconds, with what is so then |
| `worker.drain-started`, `worker.drain-ended` | Agent admission on a Mac was paused or resumed |
| `request.dispatched`, `worker.slot-returned` | An agent's connection went to a device on a Mac, or the device came back |
| `booking.requested`, `booking.queued`, `booking.granted`, `booking.renewed` | A booking was made, waited (`number` is its place, and `reason` is `priority=<n>` when an [admission program](fleet-admission.md) gave it one, or `component_installing` when it waits until [a Mac installed the system](fleet-macs.md#for-a-booking) it asks for), got its device (`number` is the wait in milliseconds), or was extended |
| `booking.handed-over` | A [booking's secret](fleet-api.md#post-apiv1bookingsidhandover) was made or taken back; `reason` is `by-owner`, `by-administrator` or `revoked` |
| `booking.released`, `booking.expired`, `booking.declined`, `booking.rejected` | A booking ended (`ended` or `cancelled` by its own client, `ended-by-administrator` when it was [taken back](#end-a-hold)), ran out (`queue-expired`, `lease-expired`), found no device (`busy`, `unavailable`), or was refused before it queued (`not-allowed`, `limit-reached`, `stale-id`, `host-offline`, `platform-unavailable`, `admission-denied`, `holder-limit`, `mac-not-for-agents`, `requirements`, `unreported`, ...) |
| `admission.failed` | The [admission program](fleet-admission.md#when-the-program-fails) gave no decision; `reason` says why (`timed-out`, `exit-status`, `not-trusted`, ...) |
| `config.reloaded`, `config.failed` | A settings file was applied or refused; `reason` names it: `hub-json`, `alerts-json`, [`settings-json`](fleet-configuration.md#the-settings-file), [`launch-defaults-json`](fleet-configuration.md#launch-defaults) or [`device-pools-json`](fleet-device-control.md#restrict-device-control-by-pool). For `settings-json`, `keys` names the settings that now apply and those that wait for a restart; for `hub-json`, the parts of the file that changed, such as `hosts` or `team.people`. It never says what is in them, and a file that was only put right has none |
| `tunnel.connected`, `tunnel.lost` | The [SSH tunnel](fleet-access.md#reach-the-hub-through-an-ssh-tunnel) connected, or no longer reaches the hub |
| `events.dropped`, `events.failed`, `events.recovered` | Events were lost to a full queue, or the history could not be written, or can again |
| `history.failed`, `history.recovered` | Samples for the charts could not be written, or can again |
| `sessions.unsaved`, `sessions.saved` | Members' sign-ins could not be saved, or can again |
| `request.invalid-host`, `request.invalid-origin`, `request.missing-upgrade`, `request.failed` | Requests the hub turned away, counted rather than described |
| `alert.failed` | The hub gave up on an [alert](fleet-alerts.md); `label` is the destination's name |
| `device.provisioned`, `device.ready`, `warm-pool.replenishing`, `device.deleted` | A Mac created a disposable device, booted it (`number` is the boot in milliseconds), began making a fresh one, or deleted one. `reason` is why it deleted one that nobody had used: `memory_pressure`, `drained`, `released` (the supervisor asked for it) or `crashed`; a device that was held goes after its hold and has none |
| `device.quarantined`, `device.crash-detected`, `memory.pressure-changed`, `disk.pressure-detected` | A Mac could not confirm a device's cleanup, saw a started device nobody held stop by itself, changed its memory pressure (`reason` is `normal`, `warning` or `critical`), or is low on disk (`number` is the GiB left) |
| `simulator.problem-detected`, `simulator.service-restarted`, `simulator.recovered` | A Mac reported a [simulator service problem](fleet-troubleshooting.md#simulators-on-a-mac), restarted the service or saw it work again. A `sandbox_` prefix gives the reason a simulator failed its [sandbox check](fleet-disposable-workers.md#simulators-in-a-sandbox). A recovery with reason `sandbox` records a passed check even if the hub has no previous failure on file. |
| `device.boot_stalled` | A device was still starting after two minutes; `reason` is the stage it was in: `starting`, `state`, `bootstatus`, `display` or `interface` for a simulator, `booting` for an emulator. Once for each start, which goes on |
| `device.creation_stalled` | A simulator or emulator was still being made after a minute; `reason` is `create` or `clone`. Once for each, and the work goes on. It has no ID yet, so no `device` is named |
| `device.recovered`, `device.recovery_failed` | After the Mac restarted, a [worker slot](fleet-disposable-workers.md#after-the-mac-restarts) was cleared of what the last worker left there, or waits for a person |
| `device.purged`, `device.purge_failed` | `worker recover` or `worker empty` removed the device a parked slot still held, or could not |
| `worker.reconciled` | The supervisor of a [worker pool](fleet-disposable-workers.md#what-the-hub-learns-from-the-supervisor) brought its slots' records and what runs together: at its start (`reason` is `start`) or after it settled a slot whose worker it could not follow (`repair`). `counts` has the slots whose worker it follows (`kept`), those it freed because their worker had ended (`retired`), those it cleared itself (`repaired`) and those left for a person (`left`) |
| `cleanup.finished` | A clean-up over the slots of a worker pool ended; `reason` is `recover`, `empty` or `start` (the supervisor's own after a restart of the Mac). `counts` has how many slots came free (`removed`), how many did not (`failed`) and how many were left alone because something still runs there (`kept`) |
| `warm-pool.target_missed`, `warm-pool.target_met` | A worker pool had too few started devices of `baseline`, or too few open slots of the `create` target with that name, [for too long](fleet-disposable-workers.md#when-a-pool-stays-below-its-target) (`number` is how many are missing, `reason` the supervisor's word for why), and that is over (`met`, or `not_wanted` when none are wanted any more) |
| `device.foreign`, `device.foreign_state`, `device.foreign_ended` | In a worker pool, a device that [no record names](fleet-disposable-workers.md#devices-the-supervisor-did-not-start), or one that something other than Tether started, stopped or deleted (`reason` is `running`, `stopped` or `missing`), and the end of either |
| `driver.started` | Control of a real device started; `reason` is `hid` for the device's own input service or `xctest` for Tether's test runner |
| `device.idle_cpu` | What a prepared device of a disposable worker uses while nobody holds it, measured once for five seconds a minute after it is ready: `number` is percent of one core, so 200 is two busy cores, and `reason` the simulator's service tier. Nothing is measured once someone took the device |
| `capacity.empty`, `capacity.back` | A Mac's last free device was taken or became unavailable (`number` is how many devices it has), and one is free again (`number` is how many are). The hub sees this in the Mac's list, so it works with every Mac that says who holds its devices. Disposable workers are left out: their one device is taken as a rule |
| `capacity.changed` | The limits of a Mac, or how many of its devices are reserved or warm, are not what they were. `counts` has `reserved`, `warm` (started and free) and the limits the Mac reports: `limit`, `ios_limit`, `android_limit` and `agent_limit`, the last rounded to a whole number. At most one for a Mac in ten seconds, with the figures of that moment. Not for disposable workers |
| `baseline.saved`, `baseline.removed`, `baseline.stale` | In a pool of [disposable workers](fleet-disposable-workers.md), a baseline was added or removed, or no longer fits its Mac. `reason` is its name and version. `actor` is who had it removed [from another computer](fleet-disposable-workers.md#remove-a-version-from-another-computer) |
| `baseline.save_ended` | A worker reports the outcome of [saving a held device](fleet-disposable-workers.md#save-the-device-you-hold). `baseline` names the version and `reason` is `saved` or a reason from [the booking receipt](fleet-api.md#shape-booking). The hub records `saved` only when the report includes a valid save ID, version and digest |
| `seed.settle_started`, `seed.settle_ended` | A warm device waits until its own processes are quiet, and stopped waiting (`number` is the seconds). The end's `reason` is `quiet`, `limit` when the device was still busy after the longest wait, or `interrupted` when someone took it or the worker ended. `trigger` is `warm` for a device started ahead, which is offered meanwhile, or `saved` for one whose files are kept. `baseline` is what the device was made from, and is left out for a device made without one; a Mac from before this says that in `reason` instead, and names no `trigger`. Workers on Linux do not wait and send neither |
| `device.absence-detected` | A device someone held was lost. The Mac says so with a `reason`: `process_ended` (it stopped by itself), `outside` (something other than Tether shut it down) or `disconnected` (a real device went away). The hub also notices a held device that leaves the Mac's list, without a reason, so this works with older Macs; a disposable worker's list empties after its one hold as a rule and does not count. One loss is one event. `number` is how many times it happened when the same device keeps stopping |
| `device.stopped` | A device a Mac offers stopped. `reason` is `person` (in the Tether app or the browser page, or because the app quit), `tool` (an agent's call), `hold` (Tether turned it off after the hold in `booking`), `restart` (it ran again at once), `start_failed`, `simulator_service` (the simulator service ended, which has events of its own) or `outside` (something other than Tether, or by itself while nobody held it). A rule of the Mac has a word of its own: `idle_shutdown` and `idle_delete` ([nobody used it](fleet-sessions.md#devices-nobody-uses) for as long as its owner set), `free_disk` (deleted to make room) and `shutdown_all` (`tether shutdown --all`). `other` stands for a word from a newer Mac |
| `device.added`, `device.removed` | A Mac offers a device it did not offer before, or no longer offers one; `reason` is its kind. `trigger` says why Tether deleted it: `person`, `tool`, `idle_delete`, `free_disk`, or `other` for a word from a newer Mac; it is left out when something other than Tether took it away, and by Macs from before this. Not for the devices a Mac offers as it connects, nor for a disposable worker's one device |
| `device.tier` | A simulator started with another [service tier](fleet-sessions.md#service-tiers-of-a-mac) than the last time; `reason` is the tier, such as `slim`, or `slim-refused` when the simulator did not take it. `counts` has `off`, how many groups of services are switched off (0 for `stock`), and `seconds`, how long the start took; a Mac from before this, or one that cannot tell, leaves them out |
| `cleanup.stalled` | A device was still being cleaned after two minutes; `reason` is what that waits for: `calls` (the last calls of the session), `cleanup` (what the session left running), `shutdown`, or `delete` for a disposable worker's device. Once for each clean-up, which goes on |
| `lab-phone.cleaned` | A [lab phone](fleet-lab-phones.md) was cleaned after a hold, each time. `counts` has how many apps were removed (`removed`) and how many of those it was enrolled with are gone (`missing`); `reason` is `complete`, or `apps_missing` when some are. Never the name of an app |
| `cleanup.retried`, `cleanup.recovered`, `cleanup.abandoned` | A device could not be cleaned after its hold: another attempt failed (`number` is how many so far; at most one event an hour for each device), it worked after all, or no more attempts are made and a person has to look. `reason` says how long the device has waited, such as `waiting-90m` or `waiting-5h`. A device that was given up on is told as recovered also when that happened before Tether was started again: once it is offered to people again |
| `host.refused`, `host.refusal_ended` | A Mac does not trust something of its own and uses it no more, and the same is in order again. `reason` is `adb-server` (another program answers on adb's port), `folder-open` (a worker's folder belongs to someone else or is open to others) or `device-set` (the storage that keeps a worker's device apart is open to others or was replaced). Told once until it is over, never with a path or the program's name. [What to do](fleet-troubleshooting.md#what-a-host-refuses-to-trust) |
| `settings.changed` | A Mac connected with other settings of its owner than at its last connection. `keys` names the options, such as `ios-devices`, never their values, and `number` is how many there are. For `tether serve` these are the options it was started with, so a default that is written out counts as set; the Tether app tells what agents may use |
| `component.requested`, `component.install-started`, `component.installed`, `component.install-failed`, `component.removed` | An administrator asked for an [iOS runtime or Android image](fleet-macs.md#from-the-hub) (`number` is how many Macs), and what became of it on each Mac. `device` names it, such as `ios-26.0`; `reason` says why it failed. A request with the reason `booking` came from [a booking that allows it](fleet-macs.md#for-a-booking); it names neither the booking nor a person |
| `update.requested`, `update.started`, `update.finished`, `update.failed` | An administrator asked Macs to [update Tether](fleet-operations.md#update-tether) (`number` is how many), and what became of it on each Mac. `device` is the version, such as `tether-0.8.0`. For a start, `reason` is `hub` or `mac`, where it was asked for; for an end it is `current` when the Mac ran the version already, or why it [failed](fleet-troubleshooting.md#an-update-does-not-go-through) |
| `admin.token-used` | An [administrator token](#from-another-computer) was used: `actor` is its ID and `reason` what it asked for (`status`, `holds`, `release`, `tokens-revoke`, ...). The same read by the same token is joined for an hour |
| `admin.hold-released` | An administrator [ended a hold](#end-a-hold). `actor` is the person's or the administrator token's ID, and is left out for the hub's own user; `reason` is the text they gave |
| `admin.token-created`, `admin.token-revoked` | A token was made or revoked outside Settings: an administrator token, a token the hub's own user made with `token create --kind`, a revocation of anyone's token, or a new password that ended its owner's administrator tokens. `label` is that token's ID, `actor` who did it, as above |
| `admin.device-tagged` | An administrator gave a device [tags from the hub](fleet-macs.md#tags-from-the-hub) or cleared them; `number` is how many it has from there now, `added` and `removed` name the ones that are new and gone, and `actor` is who did it, as above |
| `admin.changed` | An administrator [changed the hub on the fleet page](#from-the-fleet-page). `actor` is the person's ID and `reason` what it was: `settings`, `host-add`, `host-join`, `invite-add`, `invite-remove`, `alert-set`, `alert-remove`, `alert-test`, `launch-defaults-set`, `launch-defaults-remove`, `device-pools-set`, `sign-in-link` or `sign-in-unlink`. `keys` names what was changed: the settings, the destination, the arguments and variables of the app in `label`, the Macs whose rules are others, or the ID of the invitation or the person. For `host-add`, `mac` and `label` are the new Mac, and for `host-join` the Mac that used its link, which has no `actor`. Never a value, an address or a secret |
| `account.cli-login` | Somebody agreed on the page to [sign in a command line](fleet-people.md#sign-in-a-command-line), and it fetched its token. `label` is the token's ID and `actor` the person's |
| `account.email-changed` | A person's account got [another address](fleet-people.md#change-an-email-address). `label` is the person's ID and `actor` who confirmed it: the person, an administrator, or nobody when it was the hub's own user. Never an address |
| `worker.events-dropped`, `worker.events-limited` | A Mac's own queue of 256 unsent events overflowed, or the hub took no more than 120 events a minute from it; `number` says how many. An update's events count too, but the first start and the first end in a minute, and those of an update an administrator asked for, are recorded however many came before |

`--json` gives a `cursor` and the `entries`, each with these fields. A field that does not apply is
left out. `--csv` has the same as columns, all of them every time, and calls `at` `time`, written as
a date in UTC.

| Field | Meaning |
| --- | --- |
| `sequence` | The entry's place in this hub's history |
| `at` | When it happened, in seconds since 1970 |
| `event` | One of the names above |
| `mac` | The Mac's ID |
| `label` | The Mac's name then; for `alert.failed`, the destination's name; for `admin.changed` about launch defaults, the app's ID |
| `device` | The device's ID |
| `booking` | The booking's ID |
| `actor` | The ID of the token or member the event concerns |
| `reason` | A short code |
| `number` | A count or duration, as the event's row says |
| `repeated` | How many more times the same event happened within a minute, or within an hour for what an administrator token reads |
| `connection` | A number that tells one connection of a Mac from the next |
| `pool`, `slot` | The random ID of the worker pool the event is about, and the slot in it. `mac` is then the worker that brought the event, which may be any of the pool's |
| `baseline` | The name and version of the baseline a device was made from |
| `counts` | Several numbers by name, such as `{"removed": 2, "failed": 0, "kept": 1}`; `removed:2;failed:0;kept:1` in a table |
| `keys` | Names of settings, or of what else an administrator changed, never their values; separated by `;` in a table |
| `added`, `removed` | [Tags](fleet-macs.md#tags) that are new and gone; separated by `;` in a table |
| `trigger` | What set the event off, as a short code, where `reason` says something else |

With `--json`, save the returned `cursor` after processing `entries`. Use it with
`--after` in place of `--since` to read forward in order, across restarts. Repeat while `more`
is true. `truncated` warns that earlier entries were omitted or have expired. With `--follow`
the command prints the initial page and one JSON object per new page on separate lines. A
cursor from another hub, or from a hub from before the event history, is refused with a
message; so is one whose events have expired. Start again without a cursor.

A Mac running this version reports its own events (the rows from `device.provisioned` to
`cleanup.abandoned` except those that begin with `capacity.`, and what became of a component) when the hub takes them; the hub stamps each
with the Mac of the connection it came over, keeps only a device ID, a short code or a baseline's
name and version, and a number from it, and ignores kinds it does not know. A report keeps the
Mac's own time, but never earlier than the end of its
last connection (at most a day back) and never later than now. A disposable worker's first
events wait on the Mac until its link is up, and as it retires it gives its last ones up to three
seconds to arrive before it closes the link. Any other Mac that quits writes what the hub has not
got yet, and the stops of its last devices, to a private file of its own, and the hub hears of them
with their own time when the Mac connects again. That takes at most a quarter of a second, and
nothing is kept when the disk does not answer in that time. What only says how the Mac was, such as
its memory pressure, is not kept. If the queue of 256 is full, the oldest event gives
way. Older Macs and older hubs neither send nor expect them.

An event with a `pool` waited in a file until a worker of that pool was connected, and one from
before a Mac quit until the Mac was back. It keeps the time
it happened, up to 30 days back, and an ID that the hub remembers, so that one sent twice is
recorded once. It therefore may appear after events that happened later.

Administrators read the same events over HTTPS (see
[Operational history over HTTPS](fleet-operations.md#operational-history-over-https)).

A program follows them as they happen with
[`GET /api/operations/events/stream`](fleet-api.md#get-apioperationseventsstream), and a terminal on
another computer with [`tether-fleet admin events --follow`](#from-another-computer).

### How much the hub logs

`--log-level` (`TETHER_HUB_LOG_LEVEL`) sets what the hub writes to standard error: `error`
for failures only, `warn` also for what it could not do or refused to use, `info` (the default) for
what it does, and `debug` for every event as well, by name and IDs. No level adds screens, typed
text, tokens or the content of requests. The hub writes no log files of its own; let the service
manager keep and rotate standard error. journald does that by itself (see `journalctl -u tether-hub`
and `SystemMaxUse=` in `journald.conf`).

Where the service manager writes to a file, the hub keeps that file open, so a tool that only
renames it (`newsyslog` on a Mac does) leaves the hub writing to the renamed file. Copy the file
and empty it instead. On Linux, that is `logrotate` with `copytruncate`. For a hub started by
launchd with `StandardErrorPath`, run this from a job of its own, once a day for example:

```sh
cd ~/Library/Logs && cp tether-hub.log tether-hub.log.1 && : > tether-hub.log
```

## End a hold

A job that hangs, or a person who left a device open, keeps it from everyone else. On the hub's
computer, as the account that runs the hub:

```sh
tether hub holds
tether hub release h1f3a5c7e9b2d4f6 --reason "Needed for the release"
tether hub release --run nightly-481 --yes
tether hub release --host "Studio Mac" --yes
```

`holds` lists who holds a device and who waits for one: the hold's ID, the device and its Mac, the
name of the person or the token, since when, until when, the run, what the booking is for (its
`--label`) and the name its agent gave itself. The kind is `booking`,
`token` for a direct connection, `flow` for one that a run opened, or `person` for someone in the
browser. It shows nothing of the screen. Someone who paired with a Mac without the hub is known to
that Mac only and is not listed.

`release` takes hold IDs, or one of `--token <id>`, `--run <run>`, `--host <mac>` and `--all`. When
more than one hold matches, it ends nothing, says how many and which, and exits with status 2;
`--yes` ends them. `--all` means everything `holds` lists: someone who paired at the Mac itself is not
listed and not ended. `--host` leaves out a request that waits for a device on any of several Macs,
because it has no Mac yet. `--reason` is up to 200 characters. The holder of a booking or a direct
connection reads it, and the hub keeps it in its [events](#recent-hub-events), so write nothing
private there. A person in the browser is told that an administrator ended the session, without the
reason.

The device takes the usual way back: the Mac stops what runs and cleans up before anyone else gets
the device. A waiting request ends with a definite answer too. The command waits up to a minute and
says for each device:

| Result | Meaning |
| --- | --- |
| `released` | The Mac confirmed that the device is clean, or no Mac had been asked for a device yet. |
| `cleaning` | The hold is over. The Mac has not confirmed the cleanup yet; the device stays closed until it does. |
| `unreachable` | The Mac is away. It keeps the device closed by its own rules, and the hub cannot say when it is free. |
| `refused` | The Mac did not end a person's session. The line says why. |

The exit status is 0 only when every device is `released`, and otherwise 1.

## Tokens nobody uses

```sh
tether hub token list
tether hub token revoke tok-1
tether hub token revoke --unused-for 90d --yes
```

`token list` shows every token of the workspace: its ID, name, kind, owner, when it was made, when
it was last used and when it ends. Never the token itself. The hub notes uses since the update that
added this list, so a token is unused for 90 days at the earliest 90 days after that. The hub
writes uses down about once a minute.

`token revoke` takes IDs, `--unused-for <time>` or `--person <id>`, and more than one needs `--yes`.
It ends what the tokens hold and their connections. The token of a Mac is revoked by its ID only,
and the Mac leaves the fleet with it. The token of a Mac that was added with `host add` belongs to
nobody and is not in this list; [`host remove`](fleet-macs.md#adding-macs) ends it.

## Tokens without the fleet page

On the hub's own computer you can also make the tokens that Settings on the fleet page makes, for
anyone in the workspace:

```sh
tether hub token create --kind device --name "CI runner" --for dev@example.com --days 90
tether hub token create --kind build --name "Uploads" --for dev@example.com
tether hub token create --kind view --name "Dashboard" --for dev@example.com --days 30
```

`view` reads the fleet and the build library, `build` also writes builds, and `device` controls
virtual devices and does nothing else. The token belongs to the person named by `--for`, with an ID
or an address, and their role limits it exactly as on the page: a viewer gets only `view`. Without
`--days` it works until it is revoked. The secret is printed once. A Mac's token comes from
[`host add`](fleet-macs.md#adding-macs). Nothing of this goes over the network: the command asks the
running hub through its local socket, and the event history records it without an `actor`.

On a hub with a [`device-pools.json`](fleet-device-control.md#restrict-device-control-by-pool) a new
device token holds nothing until its ID is in a row of that file, which also
[the fleet page](#from-the-fleet-page) writes. The hub follows a changed file at once. With
`--pool <name>` the command names the Macs of that [name group](fleet-device-control.md#name-groups-of-macs)
whose rows need the ID; it does not change the file.

## From another computer

An administrator token runs the hub from a laptop or a script without signing in on the hub's
computer. The hub takes none until its operator says so:

```sh
tether hub config set admin-tokens on
tether hub token create --admin --name "Night shift" --days 30
```

With this setting on, administrators can also use **Settings → Tokens → New token**
and choose **Administrator**. For read access to events, bookings and usage alone,
choose **Operations**. To limit a device token, review its ID under **Hub → Pools**
before giving the token to a client.

The administrator token is shown once and works for at most 90 days. With several administrators, add `--person`
with an ID or an address. Put the token in a file that only you can read (`chmod 600`), then on the
other computer:

```sh
export TETHER_HUB_URL=https://fleet.example.com
export TETHER_HUB_ADMIN_TOKEN_FILE=~/.config/tether/admin-token
tether-fleet admin status
tether-fleet admin holds
tether-fleet admin release h1f3a5c7e9b2d4f6
tether-fleet admin drain studio-mac
tether-fleet admin device tag "studio-mac/Pixel 9" --set nightly
tether-fleet admin tokens revoke --unused-for 90d --yes
```

`tether-fleet admin` has `status`, `settings`, `holds`, `release`, `hosts`, `drain`, `resume`,
`pools`, `device list`, `device tag`, `tokens`, `tokens revoke`, `events`, `usage` and `logs`, and
prints what `tether hub` prints on the hub's computer. Only here are `baselines` and `baselines
remove`, which [remove a version from a Mac's
pool](fleet-disposable-workers.md#remove-a-version-from-another-computer). The hub's address is the one every
`tether-fleet` command uses, or `--hub`. It has to be HTTPS, except on loopback, and a proxy in
front of the hub has to [say so](fleet-proxy.md#what-to-send) with `X-Forwarded-Proto: https`.
`TETHER_HUB_ADMIN_TOKEN` can hold the token itself; it is never accepted as an argument. `events`
and `usage` have no `--csv` here.

A Node program can use the [typed client](../Fleet/Client/README.md#administer-a-hub) instead.

`events --follow` prints the events as they happen until you interrupt it. When the connection breaks
or the hub restarts, it connects again by itself and goes on after the last event it printed, so none
is missing or printed twice. It gives up with a message when the token no longer works.

`logs` is not `tether hub logs`, which prints events: it shows the newest lines of the hub's [own
log](#how-much-the-hub-logs), with `--since`, `--level` and `--lines`. The hub keeps the last 1,000
since it started. Only lines with nothing in them but IDs, codes and names of settings leave its
computer. One that may name an address, a file or a person stays there, and the command says how
many did. No browser session can read the log, only an administrator token.

In **Settings → Hub → Status**, open **Hub logs and local checks**. Choose a level, time range
and line count, then copy the command to a terminal configured for this hub. Keep the token in
the terminal. This panel also shows how to check a sample admission request on the hub computer
and inspect a worker pool on its host.

An administrator token reaches nothing else: no people, invitations or passwords, no new tokens, no
Mac to add or remove and no Mac's token, no version of a pool whose owner did not allow it, no webhooks or their secrets, no builds or recordings, and
no screen or device. It stops working at once when it is revoked, when its owner is no longer an
administrator, and while `admin-tokens` is off. A password reset of its owner revokes it like their
other tokens. A password change ends it too, although the owner's other tokens go on. The
[events](#recent-hub-events) have every use with the token's ID; the same read is joined for an hour,
with the count, and every change has its own row.

With `device tag` it can change which devices a pool with `tags` in `device-pools.json` covers. It cannot
change the pools themselves, or open a real device to a token.

When the owner loses the role while a release runs, the holds that were already told to end go on to
their end, since the devices have to be cleaned. Nothing further is ended or changed.

The routes are in [the HTTP reference](fleet-api.md#hub-administration).

## From the fleet page

An administrator who is signed in on the fleet page can change what otherwise takes a command on the
hub's computer. The hub does the same for both: the same checks, the same file, and the change is in
force at once.

| On the page | On the hub's computer |
| --- | --- |
| Change a setting that needs no restart | `tether hub config set` |
| Add a Mac, and get its token once | `tether hub host add` |
| Update Tether on Macs whose owner allows it | `tether hub host update` |
| Remove an invitation from before the hub had accounts | `tether hub invite remove` |
| Add, change, test and remove [alert destinations](fleet-alerts.md) on public addresses | `alerts.json` and `tether hub alerts test` |
| Set and remove [launch defaults](fleet-configuration.md#launch-defaults) | `launch-defaults.json` |
| Try and save [device pools](fleet-device-control.md#restrict-device-control-by-pool) | `device-pools.json` |
| Link and unlink other people's [sign-ins through a proxy](fleet-people.md#people-who-sign-in-through-a-company-sign-in-proxy) | `tether hub sign-in-proxy link` and `unlink` |
| Read the hub's address and until when its certificate is good | `tether hub access status` |

The page never shows a secret again: not the address of an alert destination, not the value of a
launch default. When somebody else changed the same thing since the page was loaded, on another page
or in the file, nothing is saved and the page shows what is there now. The
[events](#recent-hub-events) say who changed what, as `admin.changed`.

**To turn it off**, run `tether hub config set web-administration off`, or change that setting on the
page. The page then shows these things and changes none of them. It goes on again only on the hub's
computer. Ending holds, pausing Macs, inviting people and what else the page could always do is not
part of it. An [administrator token](#from-another-computer) can do none of this in any case.

Some things stay on the hub's computer, because they need its files and secrets, or because whoever
stole an administrator's session could otherwise make it permanent:

| What | Command or variable | Why not on the page |
| --- | --- | --- |
| Set up the hub and its first administrator | `tether hub init` | Nobody can sign in before. |
| Change addresses, proxies and folders | `tether hub config set public-origin <address>` | A mistake would lock everyone out, and it takes a restart. |
| Get, renew or replace the certificate | `tether hub access renew` | It uses private keys and the DNS provider's credentials. |
| Choose the program that decides on new claims | `tether hub config set admission-command <path>` | It runs on the hub's computer as the hub's user. |
| Trust a sign-in proxy | `tether hub sign-in-proxy check` | Whoever changes its rules decides who anyone is. |
| Send mail | `TETHER_HUB_SMTP_CONFIG` | It needs the mail server's password. |
| Send alerts to a private address | `tether hub alerts check` | It would let the page reach the network behind the hub. |
| Give a person another email address | `tether hub account email <old> <new>` | Whoever has the address can set a new password. |
| Turn on administrator tokens, command line sign-in or changes on this page | `tether hub config set web-administration on` | Whoever stole a session could undo what protects against it. |

A file that the hub refuses as it is now, such as a `device-pools.json` with a mistake in it, is also
repaired there: the page says what is wrong and does not write over it.

The routes are in [the HTTP reference](fleet-api.md#hub-administration-on-the-fleet-page).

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

For releases after 0.8.0, check whether the maintainer has published the image for x86_64 and
arm64 at `ghcr.io/ldakhoa/tether-hub`. If available, pull your version and give it the short
name the commands below use.

```sh
docker pull ghcr.io/ldakhoa/tether-hub:0.9.0   # the release
docker tag ghcr.io/ldakhoa/tether-hub:0.9.0 tether-hub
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

The file gives the proxy a fixed address on the Compose network, `172.28.48.2`, and names it in
`TETHER_HUB_TRUSTED_PROXIES`. The hub then counts each visitor by their own address. Without that
it would take the proxy for its only visitor, and five wrong passwords for an account would keep
its owner waiting too: see [Trusted reverse proxies](fleet-proxy.md). If your network already uses
`172.28.48.0/24`, change it in the four places where the file has it.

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
