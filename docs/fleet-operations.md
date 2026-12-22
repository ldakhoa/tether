# Operating a fleet

This guide is for the person who keeps a [fleet](fleet.md) running: the hub and its Macs as
services, HTTPS, backups, upgrades and removal. To set up a first hub and invite people, start
with [Share simulators with your team](team-simulators.md).

The examples use `tether hub`, from the standalone package. `tether-hub` takes the same commands
and options where you built the hub alone or run the [container](fleet-hub.md#in-a-container).

## Addresses and folders

| What | Default | Change it with |
| --- | --- | --- |
| Hub address, loopback only | `127.0.0.1:48640` | `--listen` |
| A Mac's own browser port, loopback only | `48632` | `--port` |
| Hub state: accounts, builds, run history | `~/.local/state/tether-hub` | `--state-dir` |
| State of a standalone Mac | `~/Library/Application Support/Tether/standalone` | `--state-dir`, or `--mac-state-dir` with `hub serve --join` |

The hub's other settings (limits for bookings, queues and idle time among them) can be kept in
`settings.json` in the state folder and changed with `tether hub config`; see
[The settings file](fleet-configuration.md#the-settings-file). The file is part of the state
folder, so a [backup](#back-up-and-restore) holds it.

People and Macs reach the hub over HTTPS through a proxy. A Mac opens the connection to the hub,
so it needs no open port of its own.

## Start at login

`tether service` runs the hub, a Mac or its workers as a service of the logged-in user: a
LaunchAgent on macOS, a systemd user unit on Linux. It starts at login, and again 10 seconds after
a crash; after a clean stop it waits for `tether service start` or the next login. It never runs
as root and refuses under `sudo`.

Simulators need a logged-in macOS account, so use a dedicated account on each Mac. After a reboot
nothing starts until that account logs in: turn on automatic login in System Settings ▸ Users &
Groups. FileVault turns automatic login off, so with FileVault on someone has to unlock the Mac
after a reboot. On Linux, a user unit stops when you log out unless an administrator runs
`loginctl enable-linger <user>`. `install` says which of these is still to do.

macOS shows a notice for the new login item the first time. Leave it allowed in System Settings ▸
General ▸ Login Items & Extensions, or the service does not start at the next login.

Quit the Tether app on that account first. The app and the standalone host use the same socket,
and the second one to start stops with a message that says so. `tether-fleet doctor service` finds
a Mac service and the app on the same socket.

Create the first administrator with `tether hub admin init` before the first start. Then install
the hub, joined by this Mac:

```sh
tether service install hub --join --detached --public-origin https://fleet.example.com
tether service status
tether hub health
```

`install` takes the options of the command the service runs (`tether hub serve`, `tether serve` or
`tether-fleet worker run`) and checks them as that command would, before it writes anything. It
writes the unit, starts it and waits up to 20 seconds for a real answer: the hub's health check, the
Mac's socket (for a Mac that runs agents only, the line it prints when it has started), or workers
that stay up. A Mac then waits for the hub to take it. When the service does not come up, or ends
right after it answered, `install` shows the log lines of this attempt and removes the unit again,
so nothing is half installed. Before it starts the service, `install` asks the same question once:
when something already answers (a hub or `tether serve` started in a terminal, or the Tether app on
the Mac's socket), it stops and says what to quit, because that answer would not be the service's.
Run `install` again with other options to update the unit; it waits for the running service to
finish its cleanup, then starts the new one. When the update does not come up, the old unit is put
back and started again, or left stopped if you had stopped it. `start` and `restart` wait for the
same answer, and a `restart` that finds the options no longer work leaves the service running.

For a Mac that only serves devices:

```sh
tether service install mac --hub https://fleet.example.com --hub-token-file ~/.config/tether-hub-token --detached
```

For a Mac kept for agents only, which serves no pairing and no local MCP, so it opens no socket
and runs beside the Tether app:

```sh
tether service install mac --hub https://fleet.example.com --hub-token-file ~/.config/tether-hub-token --fleet-agent-access --fleet-agents-only
```

A Mac service and a hub installed with `--join` both run this Mac's devices, so `install` refuses
the second of them. The options for disposable workers (`--fleet-simulator`, `--fleet-worker-pool`
and the others) are refused for a Mac or a hub service: a disposable worker ends after its leases,
and a service is not started again after a clean end. Install them with `workers`.

For a worker supervisor (see [Disposable workers](fleet-disposable-workers.md)):

```sh
tether service install workers ~/fleet/workers.json
```

`--detached` means nobody is at a terminal to answer, so a tool that asks first is refused unless
`--allow` names it. For members and CI to install builds, add `--allow install_app`.
`tether serve --help` lists what else can ask.

Tokens never go in the unit. Keep them in the file `--hub-token-file` names, with mode `0600`;
`install` refuses a token file others can read. The unit gets only the environment Tether needs
(`PATH` with its absolute folders, `ANDROID_HOME` and the other variables in
[Configuration](fleet-configuration.md#variables-a-service-keeps)); `install` names each variable
it leaves out. The unit runs the program from the path you run it from, so install from a path that
stays the same across upgrades (`/opt/homebrew/bin/tether`, not a `Cellar` folder).

To see the unit before anything changes, use `print`; it takes the same options and writes nothing.
The unit goes to standard output, and the path `install` would use to standard error:

```sh
tether service print hub --join --detached --public-origin https://fleet.example.com
```

| To | Run |
| --- | --- |
| See every service | `tether service status` (`--json` for scripts; exits 0 only when every installed service runs) |
| Stop | `tether service stop hub` |
| Start | `tether service start hub` |
| Restart, for example after an upgrade | `tether service restart hub` |
| Read the log | `tether service logs hub --lines 200`, or `--follow` |
| Remove | `tether service remove hub` |

`tether hub service …` does the same for the hub alone, and so does `tether-hub service …` where
the hub was built alone. Stopping waits for the service's cleanup: up to a minute for the hub
alone, two minutes for a Mac, three for a hub installed with `--join`, 30 minutes for workers,
whose guests have to be returned. Stop `workers` before you restart the Mac or log out, so their cleanup
is not cut short.

A second hub or Mac on the same account needs its own state folder; `--state-dir` tells the
services apart, and the commands that act on one take the same `--state-dir`. For a hub installed
with `--join`, only the hub's `--state-dir` counts: `--mac-state-dir` moves the Mac's own state but
does not make it another service.

On macOS the program writes its own log, `~/Library/Logs/Tether/hub.log` (and `mac.log`,
`workers.log`), keeping 10 MiB and one older file. On Linux the journal keeps it
(`journalctl --user -u tether-hub`). The hub never writes tokens, passwords or links to its log,
but on the very first start without an administrator `hub serve --join` prints one shared join
link, which is why the administrator comes first.

`tether-fleet doctor service` checks the services and the files around them: permissions of the
unit, the state folder, the token file and the log, a program path that changes with the next
upgrade, and a stale socket. `tether-fleet doctor --fix` offers each repair it can make, one
question at a time; see [Troubleshooting](fleet-troubleshooting.md#a-service-does-not-run).

### Your own LaunchAgent or unit

`tether service print` writes the unit Tether would install. To manage it yourself, save that text
under another name and load it with `launchctl bootstrap gui/$(id -u) <file>`, or as a systemd unit.
Tether never replaces or removes a unit it did not write. A unit it wrote and you edited is refused
too; `--force` replaces it and keeps your edited file beside it as `<unit>.edited`.

On a Linux server where the hub runs as a system service under its own account,
`tether-hub service print hub --system` shows a hardened system unit. It is a starting point: check
it on your distribution before you rely on it.

## HTTPS

Caddy gets a certificate by itself and keeps `Host`, `Origin` and WebSocket upgrades:

```caddyfile
fleet.example.com {
	reverse_proxy 127.0.0.1:48640
}
```

With nginx, pass them on yourself. `client_max_body_size` has to allow your largest build (the hub
takes up to 500 MiB unless `TETHER_MAX_BUILD_BYTES` says otherwise), and the timeout has to outlast
a quiet session. The first server sends anyone who types the name without `https://` to the hub's
address, which Caddy does by itself. `limit_conn` keeps one address from taking all of the hub's
[4,096 connections](fleet-security.md#limits-against-abuse); 512 leaves room for an office that
reaches the hub from one address, where every open page, Mac and CI job holds a few:

```nginx
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      close;
}

limit_conn_zone $binary_remote_addr zone=fleet_clients:10m;

server {
    listen 80;
    server_name fleet.example.com;
    return 301 https://$host$request_uri;
}

server {
    listen 443 ssl;
    server_name fleet.example.com;
    ssl_certificate     /etc/nginx/tls/fleet.example.com.pem;
    ssl_certificate_key /etc/nginx/tls/fleet.example.com.key;
    client_max_body_size 512m;
    limit_conn fleet_clients 512;

    location / {
        proxy_pass http://127.0.0.1:48640;
        proxy_http_version 1.1;
        proxy_set_header Host $http_host;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_request_buffering off;
        proxy_buffering off;
        proxy_read_timeout 1h;
        proxy_send_timeout 1h;
    }
}
```

Caddy has no such limit of its own; with Caddy, set it in the firewall in front.

`--public-origin` has to be exactly what people type: the same scheme and name, and the port when
it is not 443. [Trusted reverse proxies](fleet-proxy.md) covers client addresses, several proxies
and certificate replacement.

| The hub answers | Why | Fix |
| --- | --- | --- |
| `421` | The request's host is not the public origin's. | Correct `--public-origin`, or have the proxy keep `Host`. |
| `403` "must come from the hub's own page" | The `Origin` header is missing or is another site's. | Have the proxy pass `Origin` on unchanged. |
| `426` | A WebSocket arrived without its upgrade. | Pass `Upgrade` and `Connection` on, over HTTP/1.1. |

### A private certificate authority

Tether's commands, the Mac app and `tether-fleet` trust the certificates the system trusts. If
your proxy's certificate comes from your own authority, install the authority's root certificate on
every Mac and CI runner that connects. Teammates' browsers need it too.

- **macOS** ignores `SSL_CERT_FILE`. Add the root to the System keychain as trusted, with your
  device management or with
  `sudo security add-trusted-cert -d -r trustRoot -k /Library/Keychains/System.keychain root.crt`.
- **Linux** uses the system's trusted certificates. On Debian and Ubuntu, copy the root to
  `/usr/local/share/ca-certificates/` with a `.crt` name and run `sudo update-ca-certificates`.
  `SSL_CERT_FILE` (a PEM file) or `SSL_CERT_DIR` also work, but they replace the system list for
  that command rather than add to it.
- **Windows** uses the Trusted Root Certification Authorities store.

When a connection fails on the certificate, the message says which problem it is: an authority
this machine does not trust (with the command above for its system), a certificate that has
expired or is not valid yet, or one that is not issued for the host name in the address. A
certificate from a public authority that is served without its intermediate certificates reads
as an untrusted authority too: serve the full chain. No option turns verification off. Check from each machine with the [Fleet command](fleet-cli.md):

```sh
tether-fleet doctor hub --hub https://fleet.example.com
```

## Back up and restore

The state folder is the whole hub. It holds password and token hashes, builds and recordings, so
protect a copy as you protect the hub. Stop the hub and copy the folder:

```sh
tether service stop hub
ditto ~/.local/state/tether-hub /Volumes/Backup/tether-hub-2026-01-31
tether service start hub
```

To look at a backup without touching the running hub, start a second one on a copy of it. Never
point two hubs at the same folder.

```sh
ditto /Volumes/Backup/tether-hub-2026-01-31 ~/restore-test
tether hub serve --listen 48641 --state-dir ~/restore-test
```

To restore, stop the hub, move its state folder aside, copy the backup to the same place and start
it. Changes made since the backup are gone, and whatever was revoked since then works again.

Before reconnecting a restored hub, keep inbound and outbound access
isolated and complete these checks.

1. Compare the restored members, roles, signed-in browsers, Mac registrations
   and pool grants with the saved post-backup records. Resolve changes made
   since the snapshot, including account removals and password resets.
2. As an administrator, review pending links. Revoke old invitations and
   password reset links. Issue fresh links only after confirming recipients.
   Revoke affected tokens and end stale sessions. If the later records are
   missing, treat all credentials from the snapshot as potentially stale.
3. Check pending webhook deliveries before re-enabling outbound traffic.
   Restart the isolated hub. Verify the old links and revoked test token
   are refused, current accounts still work and build downloads match.

### Rehearse a restore

Rehearse a restore on a disposable loopback hub from a macOS checkout after
`make standalone` (the test starts only the hub it builds). Use Node 24 or
newer with `sqlite3` and `zip` installed.

```sh
Scripts/heavy.sh node --test --test-name-pattern='offline snapshot' Scripts/test-flow-fleet.mjs
```

The test copies stopped hub state, revokes a synthetic token, checks
refusal of an incompatible SQLite schema on a separate copy and restores
the original snapshot. It compares downloaded build bytes and scans this
small test backup for literal test credentials. The restored token works
again until revoked. Outstanding invitations and password resets can also
reappear, even after someone used or revoked them on the original hub.

The rehearsal checks link and token revocation before and after a restart.
It uses one binary and a synthetic schema version. Rehearse your actual
version pair and backup medium separately.

## Pause agent admission for maintenance

Run these commands on the hub with the state folder used by the running
service. Use the host ID from the first command.

```sh
tether hub host list
tether hub host drain-agents studio-mac
tether hub status --json
```

Check that the host is connected, `agent_draining` is true and
`agent_slots` has fallen to zero. Slots include reservations and releases
awaiting confirmation. A disconnected host reports an unknown count.
On a dedicated worker, [drain the local pool](fleet-disposable-workers.md#drain-a-local-worker-pool)
to stop replenishment and retire unused guests. Confirm guest retirement
and any cleanup markers on the worker separately.
On a shared Mac, coordinate with browser and local users too.

The hub refuses new agent dispatch and inspection while draining. Existing
connections can finish. Requests with a wait budget can still time out
or select an explicitly permitted alternative. A pinned request cannot
switch devices. The setting persists across hub restarts and host reconnects
with the same registration. A new registration starts with admission enabled.

After maintenance, check the version, inventory and load. Run
`tether hub host resume-agents studio-mac` and confirm readiness.
Both commands also work with `tether-hub`, and an administrator can do the same over HTTPS with
[`POST /api/hosts/:host/drain`](fleet-api.md#post-apihostshostdrain) and `/resume`. A paused device reports
`busy`, `agentDraining` and whether the hub still holds a slot in
`agentHeld`. Use `devices explain` for the `agent_drain` reason.

This controls admission at the hub only. Browser sessions, provider
provisioning, warm replenishment and local control continue independently.
Stop the worker supervisor separately when retiring or upgrading a worker.

## A parked worker slot

A [worker supervisor](fleet-disposable-workers.md#one-supervisor-for-a-macs-workers) parks a slot
when its worker ended without confirming that its device was deleted: it crashed, was killed, or
reported `cleanup_unconfirmed`. The supervisor never reuses, retries or cleans a parked slot, so
the Mac keeps working with one slot fewer. `tether-fleet worker status` shows the reason.

The supervisor can keep running: it gives up a parked slot's lock, and the other slots and their
leases go on. Inspect the slot:

```sh
tether-fleet worker recover ~/FleetWorkers/workers.json 2
```

`recover` takes that slot's lock and the locks a worker takes, so nothing can start on the slot
meanwhile; the slot of a running worker is refused (`Slot 2 is in use`). It
checks that no process holds the slot, that the pool's occupancy record names this slot's state
folder and the generation its worker logged, and looks for the one simulator in the slot's
private device set, or the one Android device in its private Android home. It prints what it
found and changes nothing. Then:

```sh
tether-fleet worker recover ~/FleetWorkers/workers.json 2 --apply
```

deletes exactly that device once (an emulator is stopped first), waits until macOS confirms the
deletion, removes the occupancy record and frees the slot. It also removes preparation folders
that finished generations of this slot left in the pool. Anything it does not expect, such as a
second simulator, a device other than the one the worker logged, a record from another generation
or a process that still holds the slot, stops it before it changes anything, with a sentence that
says what to inspect. A running supervisor takes the slot back on its next pass and fills it again.

A worker that stopped after it created its device and before it logged the ID leaves a device that
nothing names. `recover` shows it and adds `No device ID was logged, so nothing shows that this
slot's worker created it.` Look at the device, then add `--apply` to remove it. `worker empty
--apply` and the recovery after a restart leave such a slot parked.

A worker killed while it copied a [saved device](fleet-disposable-workers.md#save-a-device-you-set-up)
leaves an unfinished copy in `FleetSeed` in the slot's state folder. `recover` removes it with the
rest of the slot; the saved device is not touched.

An emulator is stopped only when it is a process of your own account whose program is `emulator`
or `qemu-system-…` and runs that device.

The supervisor runs the same checks by itself once after the Mac restarts, for each slot whose
worker started in the earlier boot session, and parks the slot when they do not pass. See
[After the Mac restarts](fleet-disposable-workers.md#after-the-mac-restarts).
## Saved devices and disk space

A [saved device](fleet-disposable-workers.md#save-a-device-you-set-up) takes some gigabytes in the
worker pool; `tether-fleet baseline list` shows how much. Copies share those blocks until they change
them. macOS counts the shared blocks once in the volume's free space and in full for each folder, so
trust `df` and not the sizes of folders. Removing a version frees its blocks once the last copy made
from it is gone.

After an Xcode or Android SDK update, run

```sh
tether-fleet baseline check "$pool"
```

A device saved with another build of its runtime is `runtime_changed`: it still starts, and the first
start of each copy may repeat work that the update caused. Prepare a new version with
`--from` the old one, change the workers file, and remove the old version. If the update removed the
runtime, the baseline is `runtime_missing` and its workers do not start until the runtime is
installed again.

## Who holds devices and who waits

`tether hub status` ends with the bookings that hold a device and those that wait for one: the
Mac, the device, the token and its owner, and for how long. `--json` has them under `bookings`,
each list with its `total` and at most 200 `items`. An administrator reads the same over HTTPS
from `GET /api/operations/bookings`.

## Usage

```sh
tether hub usage
tether hub usage --since 30d --by member
tether hub usage --since 24h --by token --csv > usage.csv
```

Each booking that got its device leaves a row when it ends: the Mac, the device model, the
token, its owner, how long it waited and connected, and how long it held the device. Each refused
booking is counted per hour, token and reason. `usage` adds them up since `--since` (`90m`,
`24h`, `7d`; the default is 7 days, at most 400 days) and groups them `--by mac` (the default),
`member`, `token` or `model`: bookings, device time, refusals, and the median (p50) and 90th
percentile (p90) of the wait and of the time to connect. A percentile needs at least 5 samples;
below that it is empty (`null` in JSON). It works whether or not the hub runs.

The hub keeps 90 days of usage (`--usage-days`, from 1 to 400) and at most 200,000 finished
bookings and other device sessions. Removing a token or a member keeps the figures, under the ID instead of the name. The
figures hold IDs, model names and numbers only.

The same table keeps the device sessions that were no booking: an agent's hold taken without one,
and a member's session in the browser, with the Mac, the device, the member, when it ran and why it
ended. `usage` does not count them. A member reads their own past and present sessions, and an
administrator everyone's, from [`GET /api/account/sessions`](fleet-api.md#get-apiaccountsessions).
A session in the browser that ends while the hub is stopped is not recorded, and one on a Mac that
stays away for 15 minutes counts as ended when the Mac went.

Two more places use the same rows. `tether-fleet bookings stats --since 7d` shows one token's own
outcomes and timings from the history, across restarts. `tether-fleet devices list --json` and
`devices explain` give each device a `connectMs` object: over the last 15 minutes the median and
the last connect time on that Mac for that model, and over 7 days the p50 and p90, each shown
only from 5 samples on.

### Copying the database while the hub runs

`hub.sqlite3` is a SQLite database in write-ahead mode, next to the files it refers to (builds,
recordings, videos). A tool that replicates SQLite continuously can copy the database, but the copy
does not contain the files, `hub.json` or the other settings files, so it is not a backup of the
hub. Copy those too, and stop the hub first when you need a set that is certain to fit together.
Never write to the live database from another program.

### Reading the logs from another machine

Over SSH, run the same commands on the hub's computer:

```sh
ssh hub.example.com tether-hub logs --lines 50
ssh hub.example.com tether service logs hub --lines 200
```

Without a shell there, an administrator reads the events over HTTPS, below. The hub's own log
text is not served over HTTP.

## Operational history over HTTPS

An administrator signed in to the hub, or an API token made for it, reads the events, the
bookings, the usage and what needs attention:

| Route | Answers |
| --- | --- |
| `GET /api/operations/events` | `lines`, `since`, `after`, `event`, `host` and `format=json\|csv`, as `tether-hub logs`. A cursor that is foreign or expired answers 410. |
| `GET /api/operations/bookings` | Who holds devices and who waits, as `status --json` has them under `bookings`. |
| `GET /api/operations/usage` | `since`, `by` and `format=json\|csv`, as `tether hub usage`. |
| [`GET /api/operations/attention`](fleet-api.md#get-apioperationsattention) | What needs someone now, worst first: the conditions behind the [alerts](fleet-alerts.md#alerts), paused Macs, devices out of use and alerts that were given up, each with the guide that helps. It needs no `alerts.json`. |

Make the token as a signed-in administrator by sending
`{"action":"token","name":"Monitoring","operations":true}` to `POST /api/account`. Such a
token reads the operational history and nothing else: it cannot be combined with build, device
or Mac access. Only an administrator can make one, and it works only while its owner is one;
revoking it, or the owner losing the role, refuses it at the next request. Members who are not
administrators, build tokens and device tokens are refused. A hub from before this version does
not recognise the token at all, so going back to it never widens what the token can do.

## Upgrade

1. Let running jobs end, then stop the hub (`tether service stop hub`) and back it up.
2. Keep the previous version's package until the new one has proved itself. When the new version
   changed how the hub's database is laid out, an older hub refuses the state folder ("the
   database is from a newer version of the hub"), so going back means the old version **and** the
   backup. When it did not, the old version starts on the same folder. With
   [sign-in through a proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy), an
   older hub drops the proxy links and the list of removed people the next time it changes
   `hub.json`, so a removed person could join again through a rule after the next upgrade: go
   back with the backup.
3. Upgrade the hub (`brew upgrade tether`, or the way you installed it) and run
   `tether service restart hub`. `tether service status` says `restart due` while a service still
   runs the older program. `tether hub status` shows each Mac as it reconnects.
4. Upgrade the other Macs one at a time, each with `tether service restart mac` (stop `workers`
   first and restart them last). [Different versions](fleet-macs.md#macs-and-hubs-of-different-versions)
   work together in the meantime.

To roll back, stop the service, install the previous package, and start it again; when the new
version changed the database, restore the backup first. If the program moved (a package manager
that installs each version in its own folder), `tether service status` says `broken`: run
`tether service install` again from the program's path, or `tether-fleet doctor --fix program`.

## Remove a Mac or the hub

To retire a Mac, run `tether hub host remove "Studio Mac"` on the hub. Its token stops working at
once. An administrator can do the same over HTTPS with
[`POST /api/hosts/:host/remove`](fleet-api.md#post-apihostshostremove), which asks for the Mac's
name. Then, on that Mac, run `tether service remove workers` (when it has them) and
`tether service remove mac --log`, and delete its token file and its state folder. `remove` stops
the service, deletes the unit and lists what it left: it never deletes state, and the log only with
`--log`.

To remove the hub, run `tether service remove hub --log` and delete `~/.local/state/tether-hub`.
That deletes every account, build, comment and recording.

To remove everything from one account, in this order:

```sh
tether service remove workers --log
tether service remove mac --log
tether service remove hub --log
tether service status
```

Then delete the state folders and token files `remove` listed.

`brew uninstall tether` removes the commands only. Simulators and emulators you created stay;
delete them in Xcode and Android Studio. `tether-fleet flow run` leaves its results in
`.tether/artifacts` in the folder it ran in.
