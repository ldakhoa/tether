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
  Over it the Mac reports its devices and answers requests for pairing codes.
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
none of it: it stores the fleet (Macs and invites, with their secrets hashed) and members'
sessions (hashed), and nothing else. Downloads pass through without being stored. Its log names
Macs and invites, never secrets.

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
`--allow`, `--device-set`, `--android-only`, `--boot-avd`, `--browser-network-capture`, `--demo`
and `--detached`, and `--socket` like every command. `--state-dir` is the hub's state folder, so
the Mac's is `--mac-state-dir`:

```sh
tether hub serve --join --name "Test Mac" --port 48650 --mac-state-dir ~/fleet-mac --demo
```

For anything else, such as a tunnel, run the hub with `tether hub serve` and join with
`tether serve --hub` in two terminals.

### Settings

Every setting has one option and one environment variable; an option wins over its variable.
`serve` reads all four, the other commands the state folder (and `health` the address).

| Setting | Option | Variable | Default |
| --- | --- | --- | --- |
| State folder | `--state-dir` | `TETHER_HUB_STATE_DIR` | `$XDG_STATE_HOME/tether-hub`, else `~/.local/state/tether-hub` |
| Address to listen on | `--listen` | `TETHER_HUB_LISTEN` | `127.0.0.1:48640`; a port alone means that port on `127.0.0.1` |
| Address people open | `--public-origin` | `TETHER_HUB_PUBLIC_ORIGIN` | none: the hub answers only to loopback names |
| Browser page | `--web-root` | `TETHER_HUB_WEB_ROOT` | `web/` beside the `bin/` folder the program is in, when it holds the page |

`tether-hub health` asks the hub on the address to listen on whether it is up (over loopback when
it listens on every address) and exits 0 when it answers, 1 when it does not.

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

The fleet page lists each Mac, whether it is connected, and its devices. Open goes to the page at
`/h/<id>/?device=<id>`. When the browser has not paired with that Mac yet, the fleet page
first asks the Mac for a pairing code through the hub and adds it to the address
(`#pair=<code>`), and the page pairs as it does when Tether opens it. A browser keeps a separate
pairing for each Mac.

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
