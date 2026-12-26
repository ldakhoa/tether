# TetherDaemon (`tether-daemon`)

`tether-daemon` runs Tether's MCP server, device controllers (iOS simulators, real iPhones and iPads, Android emulators and connected devices), browser audio/microphone streaming, rolling frame buffer, indexed screen recording and optional [Fleet hub](../../docs/fleet.md) link directly from the terminal without `Tether.app`.

See [standalone distribution](../../Tools/tether-distribution/README.md) for the Homebrew and npm
packages with the browser assets included, and [Intel Macs](../../docs/standalone.md#intel-macs)
for the experimental `x86_64` source build.

## Building

From the repository root:

```sh
make standalone           # binaries in build/standalone/bin/, the test runner's project in
                          # build/standalone/driver/ and assets in build/standalone/web/
make standalone-cli       # binaries only
make standalone-web       # browser assets only
make standalone DEBUG=1   # faster debug build
```

`build/standalone/bin/` contains everything needed to run Tether without the Mac app:

| Binary / Helper | Role |
| --- | --- |
| `tether` | CLI client (`tether devices`, `tether elements --refs`, `tether tap`, `tether serve`, `tether hub`, …) |
| `tether-mcp` | Stdio MCP relay for Claude Code, Codex, Cursor and other agents |
| `tether-fleet` | Remote client for a [Tether fleet hub](../../docs/fleet-cli.md) |
| `tether-daemon` | Standalone host daemon (Unix MCP socket + device controllers) |
| `tether-recording-inspect` | Offline recording frame/diff/change analyzer (`tether record frame\|diff\|changes`) |
| `tether-panel-preview` | Optional helper that starts CoreDevice display streams for real iPhones and iPads (live video over USB or Wi-Fi) and Duo panels |
| `TetherSimCamera.dylib` | Simulator camera injection helper |
| `TetherSimSandbox.dylib` | Puts the simulators of a Fleet worker [in a sandbox](../TetherSimulator/SimSandbox/README.md) |
| `TetherViewProbe.dylib` | [Direct Unicode typing](../../docs/remote.md#direct-unicode-typing) for explicitly enabled simulator apps |
| `TetherDuoAngleWatcher` | iPhone Duo hinge-angle watcher helper |
| `TetherAndroidAgent.dex` | Android H.264 mirroring, multi-touch, keyboard input and emulator [touch checks](../../docs/flows.md#touch-checks) when built with the Android SDK and a JDK |

## Quick start

```sh
export PATH="$PWD/build/standalone/bin:$PATH"

# Foreground daemon with interactive terminal approvals:
tether serve --no-web

# Or run tether-daemon directly with an isolated socket / device set:
tether-daemon --socket /tmp/tether/mcp.sock --device-set /tmp/tether-sims
```

In another terminal:

```sh
tether devices
tether elements --refs
tether tap @e1 --settle
```

For unattended runs or CI:

```sh
tether serve --no-web --detached --allow all --socket /tmp/tether/mcp.sock
export TETHER_MCP_SOCKET=/tmp/tether/mcp.sock
export TETHER_MCP_NO_LAUNCH=1
tether devices
```

## Android hosting

```sh
tether serve --android-only --boot-avd Pixel_9_Pro_Fold
tether serve --android-only --no-web
tether serve --android-only --demo --boot-avd FAKE-PIXEL-TABLET
```

Use `tether devices` to find the installed AVD IDs. Repeat `--boot-avd` to start several AVDs.
They boot in the background while the CLI and browser connect. Authorized Android devices
connected through ADB appear automatically. The daemon finds `TetherAndroidAgent.dex` beside the
binaries, or at the path specified by `TETHER_ANDROID_AGENT_DEX`.

## Real iPhones and iPads

Paired iPhones and iPads are listed and mirrored: live where the device offers CoreDevice's display
stream, or over USB when the app the daemon runs in has camera access, and with screenshots
otherwise. They are controlled only after `tether control on <device>
--team <team ID>` installs Tether's test runner on that device, built from the project in
`driver/` beside `bin/` (a copy in the state folder is what builds). The devices, team and bundle
prefix are kept in `DeviceControl.json` in the state folder; `tether control off <device>` takes
the runner away again. [Tether without the Mac app](../../docs/standalone.md#real-iphones-and-ipads)
has the details.

`--physical-simulator <udid>` (repeatable) serves only that simulator, through the real-device
backend, for testing that path without a phone: it is mirrored with screenshots and controlled
through the same runner, without consent. It cannot be combined with `--demo` or `--android-only`.

## Auto-launch with `tether` and `tether-mcp`

When `tether` or `tether-mcp` is run outside a `.app` bundle (for example from `build/standalone/bin`), it looks for `tether-daemon` in this order if the socket is not yet listening:

1. `$TETHER_DAEMON`
2. A sibling `tether-daemon` next to the `tether` / `tether-mcp` binary
3. `tether-daemon` on `PATH`

Set `TETHER_MCP_NO_LAUNCH=1` to disable auto-launch and require a daemon you started yourself.

## Options

| Option | Description |
| --- | --- |
| `--socket <path>` | MCP Unix socket path (default: `$TETHER_MCP_SOCKET` or Tether's default socket; max 103 UTF-8 bytes) |
| `--device-set <path>` | CoreSimulator device set path (default: `$TETHER_SIM_DEVICE_SET` or the system set) |
| `--state-dir <path>` | Directory for daemon state and outputs |
| `--allow <list>` | Pre-approve comma-separated tools/actions for this run, or `all` for ordinary prompts; never actions that erase data |
| `--demo` | Serve synthetic demo devices without simulators |
| `--detached` | Read nothing from stdin: what `--allow` does not cover is asked in the terminal of the `tether` command that made the call, or refused (exit status 7) |
| `--json` | Emit newline-delimited JSON events on stdout |
| `--web`, `--remote-browser` | Serve the paired browser UI on loopback |
| `--web-port <port>` | Browser UI port (default `48632`, `0` picks a free port; implies `--web`) |
| `--network` | Also serve the browser page over HTTPS on the local network (implies `--web`) |
| `--tailscale` | Also serve the browser page over HTTPS to machines on this Mac's Tailscale tailnet, under its MagicDNS name and tailnet address; exits with an error when the Mac is on no tailnet (implies `--web`) |
| `--browser-network-capture` | Let paired browsers use the Network tab, which shows the credentials apps send (off by default) |
| `--browser-saved-passcodes` | Let paired browsers unlock an iPhone or iPad with a passcode saved here without Touch ID (off by default; one saved with Touch ID always asks for a fingerprint at this Mac) |
| `--allow-host <list>` | Accept additional reverse-proxy hostnames, comma-separated or repeated (implies `--web`) |
| `--pair` | Open a browser pairing code at startup and print its link (implies `--web`) |
| `--keychain` | Store remote keys and pairings in Keychain instead of the daemon state directory |
| `--device-sound`, `--no-device-sound` | Let a paired browser hear the device it shows (off by default; simulators require macOS System Audio Recording) |
| `--browser-microphone` | Let a paired browser send its microphone to a supported virtual device |
| `--no-real-devices`, `--real-devices` | Exclude connected physical devices, or opt them in when joined to a fleet hub |
| `--device-sessions`, `--session-grace <duration>` | Keep each device for one person at a time and set how long it waits after they leave (always on with `--hub`) |
| `--load-limit <percent\|off>`, `--agent-devices <count\|auto>` | Cap admission when processor or memory load exceeds a threshold and limit agent-started devices |
| `--hub <address>`, `--hub-token-file <path>` | Join a [fleet hub](../../docs/fleet-macs.md#adding-macs) using a token file or `TETHER_HUB_TOKEN` |
| `--fleet-agent-access`, `--fleet-agents-only` | Let fleet device tokens control virtual devices (or disable browser pairing and the local socket for agent-only hosts) |
| `--fleet-agent-files`, `--fleet-agent-ports` | With `--fleet-agent-access`, offer [files and ports of a held device](../../docs/fleet-files-and-ports.md) |
| `--fleet-agent-adb` | With `--fleet-agent-access` and `--fleet-emulator`, let the agent that holds the emulator [use adb on it](../../docs/fleet-files-and-ports.md#adb-on-a-held-emulator) |
| `--allow-display-sleep` | While joined to a hub, keep the Mac awake but allow its display to sleep |

See the [Fleet configuration reference](../../docs/fleet-configuration.md) for disposable worker
options (`--fleet-simulator`, `--fleet-emulator`, `--fleet-worker-*`) and environment variables.

Interactive terminal commands while attached: `y` (allow once), `a` (allow for this run), `n` (deny), `quit`.

## Browser UI

When the browser assets are installed, `tether serve` starts automatic pairing and prints a
private browser pairing URL. Reuse it until the server stops or five attempts fail.
Browser pairings from this run are discarded on shutdown. From a second terminal, run
`tether remote clients` to see connected browsers and `tether remote disconnect <id>` to revoke
one pairing or `tether remote disconnect --all` to revoke them all. Use `tether remote rotate`
to replace the shared link without disconnecting anyone. Rotate before disconnecting someone
who still has the link.

```sh
tether serve                                          # http://localhost:48632/#pair=<code>
tether serve --port 48635                             # custom port
tether serve --web-root /path/to/tether/web            # static assets installed elsewhere
tether serve --network                                # LAN HTTPS + self-signed cert fingerprint
tether serve --tailscale                              # HTTPS on the Mac's tailnet, same certificate
tether serve --browser-network-capture                # network capture in the page
tether serve --tunnel                                 # cloudflared quick tunnel
tether serve --public-origin https://sim.example.com  # existing HTTPS reverse proxy
tether serve --http-port 48630                        # browser UI + loopback HTTP MCP bridge
```

The daemon automatically finds `web/` next to its `bin/` directory. With a separate web server,
run `tether serve --web-api-only` and proxy `/config.json` and `/ws` from the static page's origin.
[Separate web server setup](../TetherRemote/Web/README.md#serving-the-browser-assets-from-a-separate-web-server)

When launching `tether-daemon` directly, pass `--web --pair` (and `--allow start_browser_pairing` to issue additional pairing links later via `tether remote browser` without terminal confirmation):

```sh
tether-daemon --web --pair --allow start_browser_pairing
# In another terminal:
tether remote browser
tether remote browser --tunnel
```

The page lists devices in Recent order, as the app's sidebar does: the daemon keeps when each
device was last used in `RecentDevices.json` in its state folder.

## Network capture

The daemon runs the same capture proxy as the app, so the `network_*` tools and `tether network`
work without it. Its root certificate and each device's last port are in `Network/`, and the
simulator proxy helper and fallback library in `NetworkRouting/`, both in the state folder
(`~/Library/Application Support/Tether/standalone` unless `--state-dir` says otherwise), apart from
the app's. Stopping the daemon takes routed devices off the proxy.

A paired browser is offered capture only with `--browser-network-capture`; without it the page's
Network tab says how to turn it on. Captured traffic includes passwords and tokens.

## Simulator camera

`set_camera_feed` and the page's camera card need `TetherSimCamera.dylib` beside `tether-daemon`,
where `make standalone` and the Homebrew and npm packages put it. For a daemon built another way,
build it with `Scripts/build-sim-camera.sh` and set `TETHER_SIM_CAMERA_LIBRARY` to its path.

## Device sound and microphone

Pass `--device-sound` to stream simulator or emulator audio (Opus) to paired browsers, and
`--browser-microphone` to allow opt-in microphone input from the browser. See
[The device's sound](../../docs/standalone.md#the-devices-sound) and
[Sound](../../docs/remote.md#sound).

## Joining a fleet hub

Pass `--hub <origin>` with `TETHER_HUB_TOKEN` (or `--hub-token-file`) to register this Mac with a
self-hosted fleet hub. Real devices are excluded unless `--real-devices` is passed. See
[Adding and watching Macs](../../docs/fleet-macs.md#adding-macs) and
[Capacity and single-use workers](../../docs/fleet-disposable-workers.md).

## Remote CLI over HTTP

Pass `--http-port <port>` to `tether serve` (or run `tether tunnel` against a running daemon) to expose an authenticated loopback HTTP MCP bridge:

```sh
tether serve --no-web --http-port 48630
```

On another machine (macOS or Linux), set `TETHER_AUTH_TOKEN` to the printed token and connect:

```sh
export TETHER_AUTH_TOKEN="<token>"
tether connect <url>
tether devices
```
