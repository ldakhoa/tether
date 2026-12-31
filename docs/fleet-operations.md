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
| What [`tether lend`](fleet-lend-and-borrow.md) made for its devices | `~/.local/state/tether-lend` | `XDG_STATE_HOME` |

The hub's other settings (limits for bookings, queues and idle time among them) can be kept in
`settings.json` in the state folder and changed with `tether hub config`; see
[The settings file](fleet-configuration.md#the-settings-file). The file is part of the state
folder, so a [backup](#back-up-and-restore) holds it.

People and Macs reach the hub over HTTPS through a proxy. A Mac opens the connection to the hub,
so it needs no open port of its own.

## Set up a hub

`tether hub init` takes a new hub from nothing to ready. Run it in a terminal as the user the hub
will run as:

```sh
tether hub init
```

It asks one question at a time, and Return takes what stands in brackets:

1. Where people will open the hub: only this computer (the default), this network, or a public
   address. For this network the hub serves HTTPS itself, on a private address it offers. For a
   public address it asks the `https://` address.
2. For an address other computers use, how the hub is reached there:

   | Choice | What it asks | What the next steps name |
   | --- | --- | --- |
   | A [reverse proxy](fleet-proxy.md) you run (the default) | Where the proxy reaches the hub | Starting the hub |
   | A certificate of your own | This computer's private address | [`access import`](fleet-access.md#import-a-certificate) |
   | A certificate that is renewed by itself, for a name | This computer's private address | [`access dns-check`, `access issue`](fleet-access.md#issue-and-renew-with-dns-01) and the daily `access renew` |
   | An [SSH tunnel](fleet-access.md#reach-the-hub-through-an-ssh-tunnel) to a server of yours | The tunnel's settings file, if there is one | `access tunnel-check` and `config set tunnel` |

   For this network it asks only which of the two certificates, and only when the address is a
   name. `init` contacts nobody for any of them: you run the commands it prints.
3. On a Mac, whether this Mac should lend its devices to the hub.
4. Whether to run the hub, and this Mac if it joins, as a [service](#start-at-login).
5. The first administrator's email and password.

Then it shows the plan and the same setup as one command, and writes nothing before you agree. The
end of input or Control-C at any question leaves nothing behind. Once you agree it creates the
administrator, writes the [settings file](fleet-configuration.md#the-settings-file), installs the
service if you asked for it, and prints how to add a Mac, invite someone and check the hub with
`tether-fleet doctor hub`.

An option answers its question in advance, and every other
[setting of the hub](fleet-configuration.md#the-hub) is an option here too; what you give is kept
in the settings file. `--yes` asks nothing that has a default and goes ahead. Without a terminal,
as in a script, `init` needs `--admin-email`, `--admin-password-file` and `--yes`, and says which
one is missing:

```sh
tether hub init --yes --join --service \
  --public-origin https://fleet.example.com \
  --admin-email ana@example.com --admin-password-file ~/.config/tether-admin-password
```

The password file holds the password alone, on one line, and only you may be able to read it
(`chmod 600`). Delete it afterwards. There is no option or variable that takes the password itself.

With `--https`, the hub cannot start before it has a certificate. `init` then offers no service, and
refuses `--service`; its next steps are the [certificate](fleet-access.md) and the command that
installs the service.

**When it stops halfway.** Until you agree to the plan, stopping leaves nothing behind.
After that, run `init` again to continue the unfinished setup. The administrator is created
first, so no state in between lets somebody else claim the hub.

When completing a hub made by `tether lend`, leave off `--force` on both the first attempt
and any retry. Once the administrator is assigned, `--force` can replace the existing
settings. Without it, a retry keeps those settings. Give the same options again for any
changes you intended.

If `settings.json` is a symbolic link or belongs to someone else, even `--force` stops
before creating the administrator. Check the folder and its owner before retrying.
The hub checks the restored roster, sessions, sign-in proxy and launch defaults
before it opens or upgrades the database. If a file is invalid, check that the
backup is complete and belongs to this hub before trying setup again.
Setup checks the limits it will save independently of the current shell. For example,
if the default booking is two hours, give `--lease-default 2h --lease-max 3h` together.
An environment variable that raises the maximum for one shell leaves the saved
default too long for other starts. If you give `--web-root`, build the page first.

**A hub that is set up already** is refused and left as it is. `--force` replaces its settings file
alone, with the settings you give now and no others. The old file stays beside the new one as
`settings.json.<time>`; accounts, Macs and data are not touched. Restart the hub afterwards. To
change one setting, use `tether hub config set` instead.

`init` sets up `tether-hub` on Linux in the same way, without `--join`. For the
[container](fleet-hub.md#in-a-container), use its variables.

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

Set up the hub and install its service, joined by this Mac, with one command:

```sh
tether hub init --join --service
tether service status
tether hub health
```

[`init`](#set-up-a-hub) asks where people will open the hub and for the first administrator. For a hub
that is set up already, or to give the service options of its own, install it separately:

```sh
tether service install hub --join --detached --public-origin https://fleet.example.com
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

A hub service needs a fixed HTTP port for its health check, including when it also serves
HTTPS. Leave `--listen` at its default or choose a port from 1 to 65535. For a temporary
port, run `tether hub serve --listen 127.0.0.1:0` in a terminal and use the address it prints.

For a Mac that only serves devices, [`tether join`](fleet-macs.md#join-with-one-command) asks what to
offer and installs the service itself. With options of your own:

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

The hub holds a lock on its state folder until shutdown. A second `serve` on that folder
stops even if it uses a different port or the path is too long for the local status socket.
First setup with `init --service` checks the same lock before creating the administrator.
Stop an older hub before upgrading. Earlier versions may hold only a status socket.
If `hub.sock` exists and its path is too long to check, startup stops. Use a shorter
path to the same folder. Without that socket, a long path still works but local
`status` cannot reach the running hub. Roster commands use their own short lock.
At shutdown the hub leaves a replacement status or tunnel socket in place.
Check which process owns an unexpected listener before removing anything.

On macOS the program writes its own log, `~/Library/Logs/Tether/hub.log` (and `mac.log`,
`workers.log`), keeping 10 MiB and one older file. On Linux the journal keeps it
(`journalctl --user -u tether-hub`). The hub never writes tokens, passwords or links to its log,
but on the very first start without an administrator `hub serve --join` prints one shared join
link, which is why the administrator comes first.

`tether-fleet doctor service` checks the services and the files around them: permissions of the
unit, the state folder, the token file and the log, a program path that changes with the next
upgrade, and a stale socket. `tether-fleet doctor --fix` offers each repair it can make, one
question at a time; see [Troubleshooting](fleet-troubleshooting.md#a-service-does-not-run).

### Workers of a Linux machine

A Linux machine that serves Android has `tether-fleet` alone, whose `service` takes the same verbs
for its workers:

```sh
tether-fleet service install ~/fleet/workers.json
tether-fleet service status
tether-fleet service logs --lines 200
```

[`tether-fleet join`](fleet-disposable-workers.md#join-with-one-command) installs it for you. That is a
systemd user unit. `stop` and `restart` signal the supervisor alone, which drains: a
device that a lease holds gets `drain_grace` before its lease ends. When the supervisor crashes,
its workers and their leases go on, and the next one follows them. One emulator stopped for lack of
memory does not stop the service.

On [a Windows PC](fleet-disposable-workers.md#a-windows-pc) the same service runs inside WSL 2, and a
scheduled task keeps Windows from ending the distribution.

A user unit cannot limit which devices its programs open. For a machine that only serves the fleet,
`print --system` shows a system unit for an account of its own, `tether-fleet`, that may open
`/dev/kvm` and no other device, sees no home folders and writes only to `/var/lib/tether-fleet`. It is
for emulators: [containers](fleet-disposable-workers.md#android-in-a-container-without-kvm) need the
user unit.

```sh
tether-fleet service print --system /var/lib/tether-fleet/workers.json
```

Its first lines say how to create the account and install the unit. The Android SDK has to be
outside the home folders; the unit names `ANDROID_HOME` from your environment, or
`/opt/android-sdk`. It is a starting point: check it on your distribution before you rely on it, and
read [what a leased app can reach](fleet-configuration.md#what-a-leased-app-can-reach).

### What can run before login on a Mac?

The supported Mac services start in the service account's desktop session. Unlocking the disk
and connecting over SSH do not create that session. A hub running elsewhere can stay online
while this Mac has no workers.

```sh
tether-fleet service availability --example
tether-fleet service availability --example --json
```

These commands print **offline examples** on any platform. They check no machine, take no
workers file and change no services. Exit 0 means the examples printed successfully. The JSON
includes `example: true` and `preLoginSupported: false`. Use `tether-fleet doctor service` and
`tether service status` to check the actual login services.

Each example gives a next check and a rollback step. The hub column assumes a separate
LaunchAgent in the same account. The worker column means that the pool can serve a verified
Simulator session. A process ID alone proves neither.

| Example state | Hub | Worker and Simulator | Stream | Approvals |
| --- | --- | --- | --- | --- |
| Boot, locked disk or restart | Unavailable | Unavailable | Unavailable | Unavailable |
| Unlocked without a desktop session, including after logout | Login required | Login required | Login required | Login required |
| Login, all checks passed | Healthy | Exclusive grant, readable UI, permitted action and clean release verified | Live frame verified | Owner approved the action |
| Login, runtime missing | Can be healthy | Unavailable | Unavailable | Checked separately |
| Login, permission missing | Can be healthy | Unavailable | Unavailable | Wait for the owner |
| Login, no verified frame | Can be healthy | Can pass their checks | Unavailable | Checked separately |

**Disposable Mac experiment for the operator.** Use a dedicated test Mac, a recovery operator
at the console, a separate test pool and an explicitly approved reboot window. Keep FileVault
and login policy unchanged. Never register a LaunchDaemon on a shared Mac. The example command
cannot create a pre-login service.

1. On the working login service, record the owner, settings and whether it was running. Save the
   known-good login registration. Verify hub health, the worker, one grant, UI read, approved
   action, stream and clean release. Drain the pool and confirm all guests were returned.
2. Only with a separately reviewed experimental service, isolate the original login registration
   so it cannot start a second owner. Reboot and record where disk unlock is required. If
   unlocking also logs the user in, record pre-login as unverified.
3. With the disk unlocked and before desktop login, check the hub and worker separately.
   From an independent client request one private grant on the designated simulator, read its
   UI, perform one permitted action, check a live frame and release it. Verify cleanup. Stop on
   missing runtime, permission, ownership evidence or cleanup. Keep pre-login unavailable.
4. Repeat at login, logout and restart, draining before each transition. Require fresh evidence
   each time and verify only one owner of the pool. Record which checks required desktop login.

**Rollback.** Keep new work blocked. Drain the trial, confirm cleanup, stop it and wait for
its job and process to disappear. Remove only its unchanged registration. If a registration
is unknown or edited, have the operator identify it before touching either job. Restore the
saved login settings and previous running or stopped state. Confirm one owner, then repeat
the checks on the login service before reopening the pool.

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
        proxy_set_header X-Forwarded-Proto $scheme;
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
| `403` "does not say how it was reached" | An [administrator token](fleet-hub.md#from-another-computer) came through a proxy that sends no `X-Forwarded-Proto`. | Have the proxy [send it](fleet-proxy.md#what-to-send). |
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
  that command rather than add to it. A small container image such as `debian:12-slim` has no list at
  all: install its `ca-certificates` package, for a hub with a public certificate too.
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

The state folder holds the hub's database, accounts, password and token hashes, builds and
recordings. Protect a copy as you protect the hub. Keep the matching hub version, settings files
and [certificate files](fleet-access.md#import-a-certificate) with their permissions separately.
Stop the hub and copy the folder to a new destination for each backup.

```sh
tether service stop hub
ditto ~/.local/state/tether-hub /Volumes/Backup/tether-hub-2026-01-31
tether service start hub
```

A scheduled copy captures one point in time. Fleet has no continuous replication to another
machine. Choose the interval from the amount of work you can lose. A successful nightly copy
can still lose nearly 24 hours of changes. Missing a night can double that. Monitor the age of
the last **verified** copy and alert before it passes your limit. Keep the previous copy until the
next one passes a restore rehearsal. A backup taken during an upgrade alone gives no fixed interval.

Before starting a restored hub, compare file counts, sizes and checksums with the stopped source.
A readable database alone can still be missing builds. If the copy is incomplete, keep it aside
and use the previous verified snapshot. A newer or unrecognized database schema stops setup
and startup. Check the state folder, use a compatible hub version or restore a complete snapshot
from before the upgrade.

Restore `hub.sqlite3` and any accompanying `-wal`, `-shm` and `-journal` files together as
independent copies. The hub refuses symbolic links and hard links to these files. A hard
link would let a database upgrade change the backup even in a separate folder. If any of these
side files exist without `hub.sqlite3`, setup and startup stop before creating a database.
For the recorded schema version, the hub checks required columns, types, defaults,
whether values may be null, primary and unique keys, and the names and tables of
required triggers. It checks column order where a write supplies values by position.
An extra column that needs a value the hub cannot supply can prevent a restore.
The checks do not verify trigger bodies or detect missing individual records and files.
A folder with no database or side files still works for a new hub.

The hub checks `sessions.json`, `launch-defaults.json` and the required launch variables
before upgrading the database. A refusal during these checks leaves `hub.json` and
`hub.sqlite3` unchanged. Correct the problem in the restored copy or its environment and retry.

After these checks, the hub can upgrade the database, remove expired builds and recordings,
and disable unapproved review hooks before saving the public origin and any first administrator
supplied through the environment. If the disk fills or startup stops during that save, the
database upgrade can remain in place. The roster in `hub.json` may be the old or the new one.

Keep the hub isolated. Check the roster, resolve the disk problem and retry with the same hub
version. Verify the administrator and public origin before reconnecting. To roll back or if
the copy is in doubt, set it aside and restore the entire verified pre-upgrade snapshot into
an empty folder with its matching hub version. Keep the original snapshot untouched.

For a rehearsal use a disposable account on an isolated machine with only loopback networking.
Block inbound and outbound traffic before making the copy. Never point two hubs at the same
folder. On macOS, start with a fresh private folder and the verified binary for this snapshot.

```sh
umask 077
drill=$(mktemp -d "$HOME/restore-test.XXXXXXXX") &&
state="$drill/hub" &&
ditto /Volumes/Backup/tether-hub-2026-01-31 "$state"
```

Stop on any error. Verify the copy against the snapshot before changing it. Check ownership and
reject unexpected links or special files. A loopback HTTP listener alone still allows a separate
HTTPS listener or SSH tunnel. In the same shell, remove those settings from the **copy** and set
aside integrations. The rehearsal uses a clean environment without the original mail,
proxy or administrator variables. Set aside launch defaults too, since they can depend on
variables supplied by the original service. Removing an optional setting that was never set is safe.

```sh
(
  set -eu
  program=$(command -v tether)
  case "$program" in /*) ;; *) exit 1 ;; esac
  rehearsal_hub() {
    env -i HOME="$drill" PATH=/usr/bin:/bin "$program" hub "$@" --state-dir "$state"
  }
  for file in alerts.json review-hooks.json sign-in-proxy.json launch-defaults.json; do
    if [ -f "$state/$file" ]; then mv "$state/$file" "$drill/"; fi
  done
  rehearsal_hub config set listen 127.0.0.1:48641
  for key in admission-command web-root https tunnel trusted-proxies public-origin; do
    rehearsal_hub config unset "$key"
  done
  rehearsal_hub config check
  rehearsal_hub serve --listen 127.0.0.1:48641
)
```

Keep the rehearsal offline throughout. Stop it with Control-C and discard the private copy and
its set-aside files when done. Use the original verified snapshot for an actual restore.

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
`make standalone`. The test starts only the hub in the local build. Use Node 24
or newer with its built-in SQLite support and `zip` installed.

```sh
Scripts/heavy.sh node --test --test-name-pattern='offline snapshot' Scripts/test-flow-fleet.mjs
```

The rehearsal compares the files of a stopped hub with the snapshot and rejects an incomplete
copy. A newer synthetic schema must stop startup and leave the roster unchanged. After restoring
to an empty folder, it checks SQLite integrity, app and build counts, downloaded build bytes and two members'
access. The earlier role, token, invitation and password reset return with the snapshot. The
test reconciles them and checks them again after a restart. It scans the small fixture for literal
test credentials.

The output gives copy and recovery times for this fixture. Recovery includes rechecking access
after the restart. Measure with your own data volume, storage and version pair before setting a
recovery target. For a rollback after migration, restore the earlier binary and its matching
pre-upgrade snapshot together. Keep the later state aside for reconciliation.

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

[`tether-fleet doctor workers`](fleet-cli.md#compare-a-worker-pool-with-its-records) looks at all
slots at once, also for devices that no record knows and records without a device, and prints the
`recover` command of each parked slot:

```sh
tether-fleet doctor workers ~/FleetWorkers/workers.json
```

The supervisor can keep running: it gives up a parked slot's lock, and the other slots and their
leases go on. Inspect the slot:

```sh
tether-fleet worker recover ~/FleetWorkers/workers.json 2
```

`recover` locks the slot, its worker state and any pool slot it occupies. It checks the worker's
generation and the identity of the device in its private simulator set or Android home. A running
worker, a second guest, a conflicting pool record or an unexpected file stops recovery. Resolve
the reported problem on that host before retrying.

When the preview identifies what can be removed, it prints `--apply --expect` and 16 hexadecimal
digits. Check the device and slot, then repeat the command with those options. For example, if
the preview gave `8f43a6b0917de52c`, run

```sh
tether-fleet worker recover ~/FleetWorkers/workers.json 2 --apply --expect 8f43a6b0917de52c
```

A changed generation, guest or recovery plan invalidates that preview. For an Android container,
this includes a change to the recorded container ID even when the device name stays the same.
The worker checks the plan again after locking the folder. It also checks the recorded
container ID before each removal and before deleting the device files. If the record changes
during cleanup, the worker stops. Earlier removals may have succeeded. An incomplete or
conflicting record keeps the slot parked. Inspect it before trying again.
An existing script that passes `--apply` alone still checks ownership
of the current guest, but cannot detect a change since an earlier inspection.

With `--json`, `expect` is present only when the preview offers an action. `clean` says whether
the slot has any worker files or device left to remove. A preview of an empty parked slot can
therefore say `clean: true` and `applied: false`. Only a successful apply frees it. Recovery
removes the one identified device, its cleanup markers and the preparation folders left by
finished generations of this slot. A running supervisor can then refill it.

A damaged occupancy record in the pool slot named by the worker also blocks
cleanup. Check the pool on the host before trying to free the slot.

If `recover` says `No device ID was logged`, it leaves the device and slot alone. The same
rule applies to `worker empty --apply` and recovery after a restart. On the worker host, check
the private `slots/2/current.log`. Recovery can use a complete matching worker event from that
file. It cannot use a link, an unreadable file or a partial event. If ownership remains unclear,
keep the slot parked. Once the owner has independently identified and removed the guest,
inspect the slot again to finish the cleanup.

The worker's logs, including `current.err` and the preceding worker's `previous.log` and
`previous.err`, stay on the host. The hub receives
[cleanup events](fleet-disposable-workers.md#what-the-hub-learns-from-the-supervisor) from a
connected worker. A full or unavailable queue for those events does not keep the slot occupied.

The local `current.log` serves a different purpose. If the supervisor cannot read the
final log, it cannot assume the worker stopped before reserving a device. A confirmed
retirement still counts, subject to the usual checks for other users of the slot.
Keep the log folder private to the worker account. A linked, shared or changing log cannot
supply missing ownership evidence for recovery. Inspection leaves oversized logs alone.
The running supervisor limits each poll and trims only the same private file it opened.
If the saved log position falls inside a line after a restart, the supervisor and recovery
skip through the next newline. Only a complete event can confirm retirement.

If an Android worker fails before it creates a device, it can return the unused
place only after cleanup succeeds and the pool releases that reservation. The
supervisor checks the slot and generation, and the failure counts toward retry
backoff even after a supervisor restart. An unused-place notice cannot retire a
device the worker already created or claimed.

A save that has already begun is never started a second time. To report a saved version
after a restart the supervisor checks the claimed request against the recorded worker
generation and device, then checks the platform and source of the saved version. If a
known reservation lacks a device, matching reservation and provisioning events in a
stable log can supply it. A repeated provisioning event for the same device
does not restart its timer. A conflicting device or a new reservation after
provisioning makes the record ambiguous. The worker leaves the slot parked.
Inspect the record, current log and pool before attempting recovery.

Before copying, the supervisor also writes a private `save-claim.json` in its slot.
This records the original request and pool reservation independently of the worker.
Keep both files private. A changed request or a missing record, including a claim
from an older supervisor, cannot confirm a saved version after restart. If a slot
already has an unrecognized record the supervisor leaves it in place and refuses
another save. Check the slot, the saved version and the booking before retrying.

`worker recover` and an unsupervised `worker empty --apply` try to queue the
save result before they mark the slot free. If either stops while writing the
slot record, inspect the slot and retry cleanup. Check an unconfirmed version
in the pool before attempting a new save.

A worker making a [saved simulator](fleet-disposable-workers.md#save-a-device-you-set-up)
keeps an offline copy in `FleetSeed` while cloning and, if it contains apps, until the first
boot registers them. If the worker stops early or cannot confirm removal, the slot stays
parked. Run `recover` to inspect the slot and remove the copy. The saved device stays intact.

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

## What the hub is doing

**Settings → Hub → Status** shows how long the hub has been running, its connected
Macs, bookings, disk use and any certificate problems. Compare the expiry of the
active certificate with the configured one and check how it is renewed.
If the alert summary is missing, open **Alerts** to check the configuration.

Open **Resources → Booking usage** to compare completed bookings, device time and
[timings](#usage) by Mac, member, token, model, requested pool, platform or outcome.
Select **Requests** and group by **Outcome** to include refusals and cancellations before a device was reserved.
Each bar includes its value. A blank timing estimate means there are too few samples.
The CSV uses the same grouping and period.

Administrators can open **Settings → Hub → Alerts** to see deliveries and failures.
When editing a destination, leave the hidden address and signing secret blank to keep them.
**Test** sends a real message after confirmation. Private addresses and file-based secrets
stay under the control of the hub computer.

Under **App launches**, select a bundle or package ID to change the arguments and variables
that everyone gets at the next launch. Only names are visible. Review the changes before
saving. Select **Remove** on a field to clear its value.

Administrators can open **Resources → Event history** to filter by Mac, event name and
time. **Follow live** shows recent events as they arrive. Download the selected page as
CSV or continue from its cursor. If the hub no longer has the cursor, start over.

**Settings → Tokens → Workspace tokens** lists tokens by owner, kind, last recorded use
and expiration. A missing use date means the hub has no record. Review the names before
revoking tokens. Their holds and connections end. Revoke a Mac token individually because
its Mac leaves the fleet.

`tether hub status` prints the hub's version, its Macs, the storage and the work. An administrator
on another computer gets the same with
[`tether-fleet admin status`](fleet-hub.md#from-another-computer). With `--json` it also has these
fields. They hold counts and times only, and a part that is off has no field:

| Field | Meaning |
| --- | --- |
| `hub.version`, `hub.started_at` | The version, and when this hub started. |
| `hub.settings_reload` | When the hub last read the [settings file](fleet-configuration.md#the-settings-file) again while running (`at`), and whether it was `applied` or `refused` (`result`). |
| `hub.https`, `hub.tunnel` | The [HTTPS certificate](fleet-access.md) with its end, and the [tunnel](fleet-access.md#reach-the-hub-through-an-ssh-tunnel). |
| `pools` | One entry for each Mac: `queue.waiting` and `queue.oldest_seconds`, whether it is paused (`draining`), the devices that are `free` of the `total`, and `warm` with the devices that are `ready` against the `target` of a Mac that keeps devices ready. |
| `booking_states` | How many bookings are `held`, `waiting` and `ending`. |
| `storage` | The bytes of builds, recordings, run videos and the database, their sum (`used_bytes`), and what is free on the disk (`free_bytes`). A number that cannot be read now is `null`. |
| `alerts` | With [alert destinations](fleet-alerts.md): how many there are, and how many alerts are not delivered yet (`undelivered`). |

`tether hub settings` lists every setting of the running hub: the value in force, where it came
from, and whether a change in the file waits for a restart. Secrets, paths and programs appear only
as `set` or `not set`.

## Who holds devices and who waits

`tether hub status` ends with the bookings that hold a device and those that wait for one: the
Mac, the device, the token and its owner, for how long, and the booking's label and its agent's name
when they were given. `--json` has them under `bookings`,
each list with its `total` and at most 200 `items`. An administrator reads the same over HTTPS
from `GET /api/operations/bookings`. `tether hub holds` lists people in the browser and direct
connections too, and [`tether hub release`](fleet-hub.md#end-a-hold) ends any of them.

## Usage

```sh
tether hub usage
tether hub usage --since 30d --by member
tether hub usage --since 24h --by token --csv > usage.csv
```

A request counts once when it ends. **Bookings** counts only those that reserved a device.
A retry using the same booking ID on the same token replaces a previous refusal if it later
finishes in the queue or gets a reservation. `usage` includes requests that ended
in the last 7 days by default. Set `--since` to a duration such as `90m` or `24h`, up to `400d`.
Group by `--by mac` (the default), `member`, `token`, `model`, `pool`, `platform` or `outcome`.
Platform groups follow the booking filter. Both iOS and iPadOS count as `ios`.
The pool is the one the request named. Earlier bookings, bookings without a named pool and
bookings with `retention: none` have no pool recorded. A Mac can belong to several pools.

**Booking usage** on the dashboard, `tether hub usage` and its CSV export give each stage its
own sample count, median (p50) and 90th percentile (p90). A percentile needs five observations.
With fewer, the command shows a dash, CSV leaves the cell empty and JSON gives `null`.
An observed zero counts. A missing time contributes no sample.

| Timing | What the hub measures |
| --- | --- |
| Queue | Time waiting for a reservation, excluding device creation. |
| Attach | From the client's socket upgrade to opening the connection to the Mac. |
| Ready | From the same upgrade to the Mac's ready response. |
| Connect | Ready time when known, otherwise attach time. |
| Boot reply | From sending the boot command to its reply. This alone cannot distinguish a cold start from a warm one. |
| First reply | From the socket upgrade to forwarding the first command reply from the Mac, including an error reply. |
| Request to first reply | From joining the queue to that reply, including preparation and the wait for the client. Earlier rows leave it unknown. |
| Request to first successful reply | From joining the queue to the first forwarded command reply that reported success. Earlier failures count towards the wait. |
| First frame | From the socket upgrade to the first frame the hub published. Some bookings never ask for a frame. |
| Time to confirm cleanup | From the release request to the host's acknowledgement. With `retention: none`, from release or hold end to verified deletion on the same connection. |

The stages can overlap. The first command reply must reach the client connection. The hub
excludes the initial handshake, its own preparation commands and the disconnect reply. It
counts a failure separately from a reply whose status is unknown. The hub checks the complete
reply when it fits the existing 64 KiB relay buffer or the hub already decoded it for launch
settings. A larger streamed reply, an unrecognised reply or an older record leaves the status
unknown. An unknown reply before the first known success leaves that timing unknown too.
A successful command reply alone cannot show whether the caller's work succeeded.

The hub counts confirmed cleanups separately from observed releases. When a booking
requires deletion, the worker confirms it after release for the device it claimed, on the
original connection and with the same worker generation. A change to the device list, a
notice from a different connection or a notice without this evidence adds no timing sample.
A pending count means the hub was still waiting at its last update, which can survive a restart. If the
wait ends without confirmation, the hub counts an unconfirmed release. Older rows can have no
cleanup information. Each update applies only to the original booking.

**Worker starts** count bookings that received a ready reply from a disposable worker.
The hub checks the preparation reported by that worker against the state of the device
when the hub sent the request. A warm Android virtual device, Android container or iOS
x86sim worker had already started the device. A cold grant took a device that was shut
down. Confirmed cold starts count only the cold grants with a successful boot reply,
once per booking. A missing or failed boot reply leaves the grant in the cold count.
Older workers, other hosts, incomplete grants and conflicting preparation reports count
under **Unknown worker starts**. The hub never infers preparation from tags or speed.

**Unused warm workers** have no booking. The totals show the time from the worker
finishing startup until it stopped accepting claims, for workers retired without ever
accepting one. The hub counts one verified retirement per generation. A crash or a
missing interval supplies no time. Unclassified notices stay visible and an absent
total is unknown. These figures cover only retained retirement events in the period
(30 days by default with `--event-days`). They can cover less time than booking usage.
CSV shows these figures on the total row only.

Device time counts how long the lease was held, with an estimate from elapsed time
less queue time when the exact duration is missing. It ends before any later cleanup.
**Expired** counts queue waits, reservations and leases that timed out. Group requests by outcome
to separate `queue-expired`, `declined`, `cancelled-before-grant` and `interrupted-before-grant`
from the outcomes of reservations. Of these four, only the first two count as refusals.
Requests without a reservation use the requested pool and platform when known. They contribute
no lease time, missing frames or timing samples. Earlier and direct refusals without booking IDs
are counted by hour, token and reason. They appear in total and token refusal counts and are
excluded from the request count.

The command also works while the hub is stopped. The hub keeps 90 days of usage
(`--usage-days`, from 1 to 400) and at most 200,000 finished bookings and other device sessions.
A separate limit of 200,000 requests without grants keeps refusals from evicting those sessions.
It uses a hash of the token-scoped booking ID to recognise repeated endings. Removing a token
or a member keeps the figures under the ID instead of the name.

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

### How long history is kept

| What | Kept for | Changed with |
| --- | --- | --- |
| Each Mac's [load samples](fleet-macs.md#history) | 30 days | `--load-history`, 1 to 365 |
| A Mac that [stays away](#macs-that-stay-away) | Until somebody removes it | `--host-retention`, 1 to 400 days |
| [Hub events](fleet-hub.md#recent-hub-events) | 30 days, at most 100,000 | `--event-days`, 1 to 365 |
| Usage figures and past device sessions | 90 days, at most 200,000 finished ones | `--usage-days`, 1 to 400 |
| The answer to an ended booking | 1 hour, and at most 16384 ended bookings | `--booking-records`, 1 to 24 hours, and `--booking-records-max` |
| A device that left a Mac's list | 1 hour, until the hub restarts | `--removed-devices`, 1 minute to 24 hours, or `off` |
| Run reports that name no build | 7 days | Nothing: it is fixed |
| Videos of flows that passed | 3 days | **Settings → Defaults** on the fleet page, 0 to 365 |
| Videos of flows that failed | As long as their report, unless the disk needs room | The shared limit on the same page |
| Builds | Until deleted, or 7 days after **Schedule Deletion** | `TETHER_BUILD_TTL_DAYS`, for the 7 days |
| Recordings made to download | 72 hours | Nothing: it is fixed |

The options are in the [configuration reference](fleet-configuration.md), and
[run videos](run-videos.md#manage-storage) says what goes first when the disk fills.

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

Without a shell there, an administrator reads and follows the events over HTTPS, below. With an
administrator token, `tether-fleet admin logs` also shows
[the newest lines of the hub's own log](fleet-hub.md#from-another-computer), except those that may
name an address, a file or a person.

To search an export, open **Settings → Hub → Status → Hub logs and local checks**.
Choose the period, severity and line limit, then run the displayed command in your
configured terminal. Save its JSON output to a file and choose **Open log file**.
The browser reads the file locally. It never needs your administrator token.
**Clear log** or closing the section removes the lines from the page.

## Operational history over HTTPS

An administrator signed in to the hub, or an API token made for it, reads the events, the
bookings, the usage and what needs attention:

| Route | Answers |
| --- | --- |
| `GET /api/operations/events` | `lines`, `since`, `after`, `event`, `host` and `format=json\|csv`, as `tether-hub logs`. A cursor that is foreign or expired answers 410. |
| [`GET /api/operations/events/stream`](fleet-api.md#get-apioperationseventsstream) | The same events as they happen, as server-sent events. A listener goes on after the last one it saw, also after a restart of the hub. |
| `GET /api/operations/bookings` | Who holds devices and who waits, as `status --json` has them under `bookings`; `format=json\|csv`. |
| `GET /api/operations/usage` | `since`, `by` and `format=json\|csv`, as `tether hub usage`. |
| [`GET /api/operations/attention`](fleet-api.md#get-apioperationsattention) | What needs someone now, worst first: the conditions behind the [alerts](fleet-alerts.md#alerts), paused Macs, devices out of use and alerts that were given up, each with the guide that helps. It needs no `alerts.json`. |

Make the token as a signed-in administrator by sending
`{"action":"token","name":"Monitoring","operations":true}` to `POST /api/account`. Such a token
reads the operational history and nothing else: it cannot be combined with build, device or Mac
access. Only an administrator can make one, and it works only while its owner is one; revoking it,
or the owner losing the role, refuses it at the next request and closes its streams. Members who are
not administrators, build tokens and device tokens are refused. A hub from before this version does
not recognise the token at all, so going back to it never widens what the token can do.

In the tables that `format=csv` gives, a cell that begins with `=`, `+`, `-` or `@` has a `'`
in front, so that a spreadsheet never takes it for a formula, and a control character, such as a tab,
is a `?`.

## Update Tether

`tether update` updates a Tether that Homebrew or npm installed and that runs as a
[service](#start-at-login), and restarts its services with the new version. Update the hub first,
then the Macs: a hub works with older Macs, and
[different versions](fleet-macs.md#macs-and-hubs-of-different-versions) work together in the
meantime.

### Rehearse an update offline

The `rollout` example in a source checkout runs the scheduler with a simulated
clock, a fixed release catalog and fake services. It has no live service adapter.
It cannot update a machine or sign a package. Unattended updates stay off.

From the repository root, run these commands to rehearse a pilot, pause just
after a switch and inspect the saved decision. Use a fresh temporary directory.

```sh
cargo build --locked --manifest-path Core/Cargo.toml -p tether-update --example rollout
rehearse() {
  cargo run --quiet --locked --manifest-path Core/Cargo.toml -p tether-update --example rollout -- --simulate "$@"
}
work=$(mktemp -d)
rehearse pilot --steps 12
rehearse success --steps 5 --pause --checkpoint > "$work/paused.json"
rehearse status < "$work/paused.json"
rehearse resume --json < "$work/paused.json" > "$work/result.json"
```

A pilot needs ten minutes of fresh health observations and a successful
operation on a newly held target. Pausing resets the observation time.
Resuming keeps the original deadline. A sample from the pause cannot count
toward the new observation period. The pilot must still have a matching
updater receipt from before its first health sample and a usable backup.
An independent drain or a lost rollback approval stops expansion.
The `success` scenario then updates two workers together, followed by a
machine that runs both the hub and workers. The latter drains its workers
before the hub and brings the hub back first. A return to service requires
the selected build, a fresh connection, a successful operation and release.

Use `--steps` with an integer from 0 through 500 to stop at an intermediate
decision. A checkpoint records outstanding operations, prior versions,
approval and rollback state. `status` reads it without continuing the run.
`resume` resolves an outstanding receipt before doing more work. If the
report says recovery is pending, resuming can only finish recovery checks.
Use only an unchanged checkpoint made by this example. Its checksum detects
accidental damage. It provides no authorization.

For the read-only dashboard, install the pinned web dependencies with
`pnpm --dir Fleet/Web install --frozen-lockfile` and run
`pnpm --dir Fleet/Web exec vite --host 127.0.0.1`. Open `/rollout.html` on
the printed loopback address. Load `result.json` or paste the output of
`rehearse rollback --json`. The viewer reads a report of up to 64 KiB,
rejects checkpoints and makes no service requests. Reload the page to pick
up source changes. This page is available only in the development server.

| Try with `rehearse` | What to check |
| --- | --- |
| `disabled`, `no_service`, `checksum`, `unsigned` | No installation starts. A checksum alone never supplies approval. |
| `artifact`, `incompatible`, `no_backup`, `busy` | Refuse an unverified package, incompatible state, missing backup or active work. |
| `operator_stop`, `changed`, `disconnected`, `uncertain` | Respect an operator stop. Reconcile identity or a lost reply before considering another action. |
| `migration`, `health`, `timeout`, `batch_failure` | Stop expansion. Check the original cause and which machines returned to their prior version. |
| `rollback` | Keep the machine isolated after a failed return. Recover from a verified backup. |
| `downgrade`, `approved_downgrade` | Compare a refusal with simulated operator approval for the exact target. |

The updater integration tests also run the real worker update code with
a temporary package manager, service manager and synthetic devices. Real
installation, release verification, schema migration and recovery on a
combined hub and worker still require a separate operator rehearsal.

### The hub

On the hub's computer:

```sh
tether update --check
tether update --backup /Volumes/Backup
```

A hub is updated only with `--backup`, a folder that exists already. Between the old hub's last
moment and the new one's first, Tether copies the state folder there as
`tether-hub-<version>-<time>`. An older hub cannot open the database of a newer one, so the way back
after the new hub has run is the old version **and** that copy. The copy holds everything the hub
holds: protect it the same way.

When a Mac runs from the same installation (`hub serve --join`, or a second service), both are
updated together, the Mac first and the hub after it. Restarting the hub ends the holds of all its
Macs, so the update waits for every one of them.

### The Macs

At a Mac, run `tether update`. To do it from the hub, the person at the Mac allows it first; it is
off otherwise:

```sh
tether service install mac --hub https://fleet.example.com \
  --hub-token-file ~/.config/tether-hub-token --detached --hub-updates
```

Then, on the hub's computer:

```sh
tether hub host update "Studio Mac" "Desk Mac"
tether hub host update --all
```

The Macs get the hub's own version, or an older one named with `--version`. The hub takes one Mac
after the other and stops at the first that refuses, fails or stops answering; the ones after it
are `not_started`. A Mac that still reports its update after two hours is `unknown`, and the next
one gets its turn. A Mac nothing could be sent to is `skipped` and does not stop the others: it is
not connected, does not allow updates, or is too old. Update a Mac that is too old there once. The
Mac app updates itself and counts as too old here.

The command waits and exits 0 only when every chosen Mac runs the version, or a newer one.
`--detach` returns at once. The hub goes on when the command is stopped, but a hub that restarts
asks nobody again. A Mac that was asked goes on in either case, and reports how it ended when it
is connected again.

### Machines that only run workers

A machine that runs [single-use workers](fleet-disposable-workers.md) and nothing else takes updates from
the hub once its owner says so in the [workers file](fleet-configuration.md#the-workers-file):

```json
"hub_updates": true
```

It is off otherwise, the supervisor follows a change of the file by itself, and
`tether-fleet worker check` prints which it is. On a Mac the workers have to run as
[`tether service install workers`](#start-at-login), from Homebrew or npm. For Linux and Windows
through WSL 2, see [Linux worker updates](#linux-worker-updates).

Each worker has its own name in the hub’s list, but the machine has one installation. So name any
of them, and the machine is updated once, with one line that lists them all:

```text
$ tether hub host update "Studio Mac 2"
Studio Mac 1, Studio Mac 2, Studio Mac 3: updated from 0.7.0 to 0.8.0.
```

`--all` takes these machines after the Macs that serve their own devices. As on any Mac, the hub gives
out none of the machine's devices meanwhile, and the update waits up to an hour for agents to finish.
Then the supervisor stops, Tether installs the new version and the supervisor starts with that
version. The update has succeeded only when a worker of every target that had one connected is
connected to the hub again within 20 minutes. Otherwise the machine goes back to the version from
before.

- The update covers the installation, with every service that runs from it. Two supervisors that run
  from the same one are updated together, and the line says so. Either file allows it.
- A machine whose file does not allow it is skipped with
  [`updated_by_its_machine`](fleet-troubleshooting.md). Run `tether update` there on a Mac
  or `tether-fleet update` on Linux.
- A supervisor that runs in a terminal is not updated (`no_service`), and one that is stopped does not
  answer (`no_supervisor`).

A Mac that also serves its own devices as a service with `--hub-updates` needs no `hub_updates`: when
the hub updates it, its workers are updated with it.

#### Linux worker updates

On Linux or in WSL 2, [install the native Fleet CLI](fleet-cli.md#install) as
`~/.local/bin/tether-fleet` for the account running the [systemd user service](#workers-of-a-linux-machine).
Use an x86_64 or arm64 machine with `/usr/bin/curl`, system CA certificates and HTTPS access to GitHub.

Workers that expect separate `tether-fleet` downloads need a one-time manual upgrade.
Let jobs finish, run `tether-fleet service stop`, follow the native CLI install steps above
and run `~/.local/bin/tether-fleet service start`. Later updates use the universal archive.

In [`tether-fleet join`](fleet-disposable-workers.md#join-with-one-command), turn on **Let hub
administrators update Tether**. In a script, include `updates` in the complete list passed to
`--allow`. Repeating the command without a link changes the permissions. If you maintain the
workers file yourself, set `"hub_updates": true` and leave out `daemon` so that the supervisor and
workers always use the same program.

```sh
# On a machine already joined, allow installs and updates.
tether-fleet join --yes --allow installs,updates
tether-fleet update --check
# On the hub's computer, use the name of any worker of that machine.
tether-hub host update "Build machine"
```

Update the hub first. It requests its own version unless you name an older one with
`--version`. A worker at or above that version stays as it is.
The machine checks that release’s `SHA256SUMS` against its signature, `SHA256SUMS.sig`, with the
release key it was built with, and `tether-<version>-linux.tar.gz` against `SHA256SUMS`. A release
without the signature is not installed.
It selects `x64/bin/tether-fleet` or `arm64/bin/tether-fleet` locally and checks its
`--version` before stopping any service. Only `~/.local/bin/tether-fleet` is replaced.
If the new service fails to come back, the unit runs the copy in `$XDG_STATE_HOME/tether-update/Previous`
(`~/.local/state/tether-update/Previous` by default). A later successful update returns it to
`~/.local/bin/tether-fleet`.

Run `tether-fleet update --version <x.y.z>` on the worker machine to start the same process
locally. Without a version it uses the latest release, which must include the universal Linux archive.
A terminal supervisor, a system unit, a container or an installation elsewhere needs a manual
upgrade. Stop the workers first, install the new program as before and restart the workers.

### What an update does

1. **checking** verifies the archive on Linux. On a Mac it checks whether the package manager
   offers the version and, for a hub, whether the backup folder can take its state.
2. **copying**: keeps a private copy of the present version, one at most.
3. **waiting** keeps this machine’s devices from new agents (`updating`). The update waits up to
   an hour for agents to finish with their devices. The machine’s
   [workers](fleet-disposable-workers.md) are stopped; they return their guests first. People's
   browser sessions go on. A [pause](#pause-agent-admission-for-maintenance) that an administrator
   set is separate: neither ends the other.
4. **installing** replaces the verified program on Linux. On a Mac it runs `brew upgrade` or
   `npm install --global` for this one package as you, without `sudo`.
5. **restarting**: starts each service with the new version and waits up to two minutes for it to
   answer, and again as long for a Mac that was connected to its hub to be connected again.
6. **returning**, only when that fails: starts the services with the version from before.

`--now` does not wait for agents. The restart then ends their holds, and what they were doing with
the device fails. Browsers lose the connection for the length of the restart either way.

The work goes on when the terminal closes. When something ends the updater, another process of it
takes over. A Mac that restarts in the middle starts its services with whichever version they name
at that moment; run `tether update` again, which first ends the interrupted update.

`tether update --check` on the Mac, and `tether hub status` on the hub, say what runs. In
`tether hub status --json` a Mac has `takes_updates`, `newest_version` when it has looked,
`updating` (`version` and `stage`) and `update_failed` (`version`, `stage`, `reason`, `message`,
`at`, and `down` when nothing could be started). Workers of one machine also have the same
`update_machine`, a random ID. An administrator reads the same fields at
[`GET /api/v1/admin/hosts`](fleet-api.md#get-apiv1adminhosts).
[The hub's events](fleet-hub.md#recent-hub-events) have each start and end, once for a machine.

### Going back by hand

After a failed update the services run the version from before, from the installation or, when that
was replaced, from Tether's copy in `~/Library/Application Support/Tether/Update/Previous`. The next
`tether update` takes them back to the installed program. What the package manager printed is in
`output.log` beside it.

To leave a new version that started but does not suit you, install the previous one with npm
(`npm install --global @tether-cli/tether@<version>`; Homebrew keeps only the newest) and run
`tether service restart` for each service. For a hub, stop it first, move its state folder aside and
copy the backup to its place, as in [Back up and restore](#back-up-and-restore). With
[sign-in through a proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy) that matters
even when the old hub would open the newer database: it drops the proxy links and the list of
removed people the next time it changes `hub.json`, so a removed person could join again.

### Installed another way

Tether does not update a checkout, a container, the command inside the Mac app, `npx`'s cache, a
project's dependency or a package of another user; `tether update` says which it is. There, in this
order:

1. Let running jobs end, stop the hub (`tether service stop hub`) and back it up.
2. Keep the previous version until the new one has proved itself.
3. Install the new version the way you installed this one, and run `tether service restart hub`.
   `tether service status` says `restart due` while a service still runs the older program.
4. Update the other Macs one at a time, each with `tether service restart mac` (stop `workers`
   first and restart them last).

If the program moved (a package manager that installs each version in its own folder),
`tether service status` says `broken`: run `tether service install` again from the program's path,
or `tether-fleet doctor --fix program`.

## Remove a Mac or the hub

To retire a Mac, run `tether hub host remove "Studio Mac"` on the hub. Its token stops working at
once. An administrator can do the same over HTTPS with
[`POST /api/hosts/:host/remove`](fleet-api.md#post-apihostshostremove), which asks for the Mac's
name. Then, on that Mac, remove its services and delete its token file and its state folder, here at
their usual places:

```sh
tether service remove workers --log
tether service remove mac --log
rm ~/.config/tether-hub-token
rm -r ~/Library/Application\ Support/Tether/standalone
```

`remove` stops the service, deletes the unit and lists what it left: it never deletes state, and the
log only with `--log`. Leave out `workers` where there are none. Skip the last line when the Mac
goes on running `tether serve` on its own: the folder also holds its pairings and settings.

Where [`tether lend`](fleet-lend-and-borrow.md) set the workers up, run `tether lend remove` instead:
it also deletes their devices, tokens and pool, and the hub if nobody else uses it.

### Macs that stay away

A Mac that is switched off for good stays on the list until somebody removes it. The hub can do
that itself:

```sh
tether hub config set host-retention 30d
```

It is off unless you turn it on, and takes 1 to 400 days. Once a minute the hub removes each Mac that
was last connected that long ago, or that joined that long ago and never connected. The removal is
the one of `host remove`: the Mac's token ends, and a machine that comes back is told that it needs
a new one. The hub records `host.retired` in [its events](fleet-hub.md#recent-hub-events). Turned on,
the setting applies at once, so Macs that are over the limit already leave within a minute:
`tether hub status` shows beforehand when each was last seen.

On the fleet page, open **Hub → Settings**, edit `host-retention` and review the change.
The preview lists offline Macs and estimates when each could leave based on its last connection.
If a Mac never connected, check its join date before you save.

A Mac stays on the list, however long it was away, while

- it is paused for agents (`tether hub host drain-agents`), which is also how to keep a Mac you put
  aside;
- it went away while somebody held one of its devices, and it never came back to say how that ended;
- a booking names it.

`tether hub status` says so for each of them while the hub runs, and
[the API](fleet-api.md#get-apiv1adminhosts) has it as `kept_because`. Remove such a Mac yourself when
it is gone.

Each slot of a [supervisor](fleet-disposable-workers.md) is a Mac of its own here, and a slot that has
no worker for that long counts as away, also when the supervisor runs. A pool that keeps few devices
ready, or none, may leave slots empty for weeks; once such a slot left the list, its next worker is
refused until the slot has a new token. Where that can happen, choose more days than the pool is ever
idle, or leave the setting off.

A hub that was off for more than ten minutes could not see its Macs. It first gives them as long as it
was off to come back, at most a day, and removes nobody until then.

[`device-pools.json`](fleet-configuration.md#device-pools) names the Mac of an account by an ID that
ends with the token. When a Mac with a row there leaves, its event has the reason `pool-row`, and
`tether hub config check` names every row and every pool name that has no Mac any more. The hub
never changes that file.

### Remove the hub

To remove the hub, stop its service and delete its state folder. That deletes every account, build,
comment and recording, so [back up](#back-up-and-restore) first what you may want again:

```sh
tether service remove hub --log
rm -r ~/.local/state/tether-hub
```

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
