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

People and Macs reach the hub over HTTPS through a proxy. A Mac opens the connection to the hub,
so it needs no open port of its own.

## Start at login

Simulators need a logged-in macOS account, so run both the hub's Mac and the device Macs from a
LaunchAgent of a dedicated account, not as a system daemon. After a reboot nothing starts until
that account logs in. FileVault turns automatic login off: with FileVault on, someone has to
unlock the Mac after a reboot.

Quit the Tether app on that account first. The app and the standalone host use the same socket,
and the second one to start stops with a message that says so.

Save this as `~/Library/LaunchAgents/com.example.tether-hub.plist`. Use the path that
`which tether` prints, and replace `/Users/someone` and the address. `ANDROID_HOME` is for a Mac
with Android emulators.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.example.tether-hub</string>
  <key>ProgramArguments</key>
  <array>
    <string>/opt/homebrew/bin/tether</string>
    <string>hub</string>
    <string>serve</string>
    <string>--join</string>
    <string>--detached</string>
    <string>--public-origin</string>
    <string>https://fleet.example.com</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
    <key>ANDROID_HOME</key>
    <string>/Users/someone/Library/Android/sdk</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>StandardOutPath</key>
  <string>/Users/someone/Library/Logs/tether-hub.log</string>
  <key>StandardErrorPath</key>
  <string>/Users/someone/Library/Logs/tether-hub.log</string>
</dict>
</plist>
```

Create the first administrator with `tether hub admin init` before the first start. Then:

```sh
chmod 600 ~/Library/LaunchAgents/com.example.tether-hub.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.example.tether-hub.plist
tether hub health
tether hub status
```

`--detached` means nobody is at a terminal to answer, so a tool that asks first is refused unless
`--allow` names it. For members and CI to install builds, add `--allow` and `install_app` as two
more arguments. `tether serve --help` lists what else can ask.

For a Mac that only serves devices, use another label and log, and these arguments after the path:

```xml
    <string>serve</string>
    <string>--hub</string>
    <string>https://fleet.example.com</string>
    <string>--hub-token-file</string>
    <string>/Users/someone/.config/tether-hub-token</string>
    <string>--detached</string>
```

Keep tokens in that file, with mode `0600`, not in the plist.

| To | Run |
| --- | --- |
| Stop | `launchctl bootout gui/$(id -u)/com.example.tether-hub` |
| Start | `launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.example.tether-hub.plist` |
| Restart | `launchctl kickstart -k gui/$(id -u)/com.example.tether-hub` |

The log holds everything the hub and the Mac print. macOS does not rotate it. The hub never
writes tokens, passwords or links to its log, but on the very first start without an
administrator `hub serve --join` prints one shared join link, which is why the administrator
comes first.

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
launchctl bootout gui/$(id -u)/com.example.tether-hub
ditto ~/.local/state/tether-hub /Volumes/Backup/tether-hub-2026-01-31
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.example.tether-hub.plist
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

## Upgrade

1. Let running jobs end, then stop the hub and back it up.
2. Keep the previous version's package until the new one has proved itself. When the new version
   changed how the hub's database is laid out, an older hub refuses the state folder ("the
   database is from a newer version of the hub"), so going back means the old version **and** the
   backup. When it did not, the old version starts on the same folder.
3. Upgrade the hub (`brew upgrade tether`, or the way you installed it) and start it.
   `tether hub status` shows each Mac as it reconnects.
4. Upgrade the other Macs one at a time. [Different versions](fleet-macs.md#macs-and-hubs-of-different-versions)
   work together in the meantime.

## Remove a Mac or the hub

To retire a Mac, run `tether hub host remove "Studio Mac"` on the hub. Its token stops working at
once. Then stop the service on that Mac, and delete its LaunchAgent, its token file and its state
folder.

To remove the hub, stop the service and delete its LaunchAgent, the log and
`~/.local/state/tether-hub`. That deletes every account, build, comment and recording.

`brew uninstall tether` removes the commands only. Simulators and emulators you created stay;
delete them in Xcode and Android Studio. `tether-fleet flow run` leaves its results in
`.tether/artifacts` in the folder it ran in.
