# Use a fleet from a tool with its own remote protocol

`tether-gateway` lets a device automation tool use the simulators and emulators of a
[fleet](fleet.md) without a Tether command or skill on the tool's side. It is for a tool that can
send its commands to a remote server in the protocol below. Agents that can use MCP directly should
use [Fleet MCP](fleet-agents.md#3-connect-an-agent), which does much more.

The gateway is a program of its own that stands in front of the hub. The hub needs no change and
no setting for it. It is built from source and is not part of a release yet:

```sh
cargo build --manifest-path Core/Cargo.toml --release -p tether-gateway
Core/target/release/tether-gateway --hub https://fleet.example.com
```

| Option | Meaning |
| --- | --- |
| `--hub` | The hub's address: HTTPS, or HTTP on this computer |
| `--listen` | Where the gateway answers. `127.0.0.1:4310` unless you say otherwise, and only an address of this computer |
| `--idle` | After how many seconds without a command a device goes back to the fleet, 10 to 3600. 240 unless you say otherwise |

Then give the tool two things: the gateway's address (`http://127.0.0.1:4310`) as its remote
server, and a [device control token](fleet-agents.md#2-create-a-token) of the hub as its token.

## What it can do

| Command | What happens |
| --- | --- |
| `devices` | Lists the simulators and emulators this token may use |
| `open` | Takes a free device, starts it if it is off, and opens an app by its bundle or package ID, or an address |
| `snapshot` | Reads the elements on the screen, with refs such as `@e3` |
| `screenshot` | Takes a picture of the screen |
| `press`, `click` | Taps an element by ref, `label="…"` or `id="…"`, or a point |
| `fill` | Taps a text field and replaces its text. An element that takes no text is refused |
| `close` | Gives the device back |

Everything else is refused before anything is sent to the device, and so is an option the gateway
does not know. It has no scrolling, no other typing and no app installation yet, and `open` does
not take an app's name.

## How a device is held

- `open` holds one device until `close`. Nobody else can use it meanwhile, and a second person
  gets another device or hears that all are in use.
- The tool keeps no connection open, so the gateway gives a device back after `--idle` seconds
  without a command. The next command then says so instead of going on with another device.
- A Mac shuts down a device it started for the hold. An `open` in the same session right after
  `close` waits up to 25 seconds for it.
- `snapshot` and `screenshot` also work without `open`, on a device that is started and free.
- Sessions belong to a token, also when two people's tools use the same session name. Two agents
  that share a token need different session names.

## Tokens and security

- The gateway has no token of its own. It passes the caller's token to the hub, which decides what
  the caller may see and hold. A token without device control is refused.
- It writes neither tokens nor what a screen shows to a log or a file. A screenshot waits in memory
  for up to two minutes, and only the token that took it can fetch it, once.
- The text of a password field is left out of what `snapshot` returns.
- It has no HTTPS of its own, so it listens only on its own computer. To share one, put a proxy
  with HTTPS on that computer in front of it.

## The protocol

- `GET /health` answers with `service`, `version` and `rpcProtocolVersion`, which is 3.
- `POST /rpc` takes JSON-RPC 2.0 with the token as `Authorization: Bearer`. The method is the
  tool's name followed by `.command`, and `params` has `session`, `command`, `positionals` and
  `flags`.
- `GET /artifacts/<id>` returns a screenshot that a command named in `artifacts`.

A failed command has a `code` and a sentence in `error.data`, and `details.dispatched`: `no` when
nothing reached the device, or `unknown` when it may have. Only repeat a command after a `no`.
