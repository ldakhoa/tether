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
devices](fleet-macs.md#real-devices)), `--demo` and `--detached`, and
`--socket` like every command. `--state-dir` is the hub's state folder, so
the Mac's is `--mac-state-dir`:

```sh
tether hub serve --join --name "Test Mac" --port 48650 --mac-state-dir ~/fleet-mac --demo
```

For anything else, such as a tunnel, run the hub with `tether hub serve` and join with
`tether serve --hub` in two terminals.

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

`tether-hub health` asks the hub on the address to listen on whether it is up (over loopback when
it listens on every address) and exits 0 when it answers, 1 when it does not. `tether-hub status`
says what it is doing (see [Status](fleet-macs.md#status)).

## Over HTTPS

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

## When the hub refuses a request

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
with the hub's public address in it. The Mac then joins as [Adding Macs](fleet-macs.md#adding-macs) says.
`docker compose exec hub tether-hub status` shows the Macs and their load: it runs as the hub's
user, the only one the hub answers.
