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
| `install` | Installs a build from the hub’s library on the iPhone or iPad simulator held by this session |
| `snapshot` | Reads the elements on the screen, with refs such as `@e3` |
| `screenshot` | Takes a picture of the screen |
| `press`, `click` | Taps an element by ref, `label="…"` or `id="…"`, or a point |
| `fill` | Taps a text field and replaces its text. An element that takes no text is refused |
| `close` | Gives the device back |

Everything else is refused before anything is sent to the device, and so is an option the gateway
does not know. Scrolling and other forms of typing are unavailable. Use an app’s bundle or
package ID with `open`.

## Install an app

[Upload a simulator build](fleet-cli.md#upload-a-build) to the hub first. Find its build ID in
the library, for example with `tether-fleet builds list --platform ios --target simulator`.

1. Use `open` with the simulator’s name in `flags.device` and no positionals to hold it.
2. Send `install` in the same session with the same device token. Give it one positive build ID,
   as a decimal string or an integer. For build 42, the command’s `params` are

   ```json
   {"session":"default","command":"install","positionals":["42"],"flags":{}}
   ```

3. On success, check `result.data.buildId` and `result.data.device`. To start the app, send
   `open` with its bundle ID in that session. Use `close` when you finish.

The gateway sends `install_app` over the existing hold. The hub checks the build and transfers it
to the Mac, where the usual [install approval](fleet-device-control.md#installing-from-an-agent)
applies. A refusal leaves the hold in place. A lost connection ends it and the install may have
taken effect. Check the device before trying again.

A path, URL or extra argument is refused. A `snapshot` alone gives no hold. The gateway never
takes another device for `install`. If you pass a session or device in `flags`, it must match
the current session and its simulator.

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
- It keeps tokens, request bodies and screen contents out of logs and files. A screenshot waits in memory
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
