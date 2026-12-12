# A fleet: one address for a team, many Macs behind it

A fleet hub is a small server a team runs for itself. Each Mac running Tether connects out to it,
and the people on the team open one address to see every Mac and its devices, then open a device
in the same browser page Tether serves on each Mac. Nobody needs to reach a Mac directly: the Macs
dial the hub, so they can sit behind a home router or an office firewall.

The hub is `tether-hub`, built from `Core/crates/tether-hub`. It runs on macOS or Linux and has no
dependencies besides itself. The Mac's side is `Core/crates/tether-hub-link`.

> The Mac app and `tether serve` cannot join a fleet yet. Until they can, a Mac connects with the
> development connector described below, which stands in for them.

## How it works

- Each Mac keeps serving its own browser page on its own loopback port, as it does without a hub.
- The Mac opens a control channel to the hub, a WebSocket authenticated with the Mac's host token.
  Over it the Mac reports its devices and answers requests for pairing codes.
- The hub serves Mac `<id>`'s page under `/h/<id>/`. For each HTTP connection a browser makes to
  that address, the hub asks the Mac to open a circuit: a second WebSocket, which the Mac joins to
  its loopback page port. The hub passes the request on, without the `/h/<id>` prefix, and passes
  the bytes back.
- The page's own WebSocket goes the same way. The remote-control session inside it is encrypted
  end to end between the browser and the Mac (the same Noise session as without a hub), so the hub
  carries only ciphertext.

## What the hub can and cannot see

The hub is trusted with who gets in, and with the page:

- It decides who is a member (invites and their session cookies) and which Macs may connect (host
  tokens).
- It delivers the page each Mac serves, so whoever runs the hub could change what a browser runs.
- It passes on the pairing codes members ask Macs for, so whoever runs the hub could pair a
  browser of their own with any Mac in the fleet.
- Every Mac's page is served from the hub's one origin, so a Mac in the fleet could run script
  that reads the browser storage of the other Macs' pages under that origin, and act as the
  member on the hub. Add only Macs you trust as much as the hub.

The hub never needs a device's picture, input, files or debugging data in the clear, and it keeps
none of it: it stores the fleet (Macs and invites, with their secrets hashed) and members'
sessions (hashed), and nothing else. Its log names Macs and invites, never secrets.

## Running the hub

```sh
cd Core && cargo build --release -p tether-hub
Core/target/release/tether-hub serve
```

It listens on `127.0.0.1:48640` and keeps its state in `$TETHER_HUB_STATE_DIR`, else
`$XDG_STATE_HOME/tether-hub`, else `~/.local/state/tether-hub`, in a folder only its user can read
(`--state-dir` chooses another). Open `http://localhost:48640/` on the same machine.

### Over HTTPS

The hub does not serve HTTPS itself. To let other computers reach it, put a reverse proxy that
serves HTTPS in front of it (one that passes WebSocket upgrades on), and tell the hub the address
people open:

```sh
tether-hub serve --listen 127.0.0.1:48640 --public-origin https://fleet.example.com
```

The hub then answers only to that name and to loopback names, takes WebSockets and changes only
from pages of that origin, and marks its cookie `Secure`. It refuses to listen on an address other
computers can reach without an `https://` public origin.

## Adding Macs

```sh
tether-hub host add "Studio Mac"
```

prints the Mac's token once. Keep it in a file only you can read on that Mac, then connect the
Mac:

```sh
cd Core && cargo run -p tether-hub-link --example connect -- \
  --hub https://fleet.example.com --token-file ~/.config/tether-hub-token \
  --page 127.0.0.1:48632
```

`--page` is the port of the Mac's browser page (`tether serve` prints it). The development
connector lists fixed devices (`--device "id|name|platform"`, repeatable) and gives the pairing
code in `--code-file` (where `tether-remote-host --code-file` writes it) or `--code`, in place of
asking Tether.

`tether-hub host list` lists the Macs; `tether-hub host remove "Studio Mac"` removes one,
disconnects it at once and stops its token from working.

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

The fleet page lists each Mac, whether it is connected, and its devices. Open goes to the Mac's
page at `/h/<id>/?device=<id>`. When the browser has not paired with that Mac yet, the fleet page
first asks the Mac for a pairing code through the hub and adds it to the address
(`#pair=<code>`), and the page pairs as it does when Tether opens it. A browser keeps a separate
pairing for each Mac.
