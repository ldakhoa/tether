# Tether without the Mac app

You can run the `tether` CLI, `tether-mcp`, `tether-daemon` and the paired browser UI completely
independently without installing or opening `Tether.app`. The host needs macOS 26 or later and
Xcode for iOS simulators. Homebrew and npm ship Apple silicon binaries. For an Intel host, see
[Intel Macs](#intel-macs). An early host with fewer features runs [on Linux](#on-linux).

What the browser page does is in [Remote control](remote.md), and the commands are in
[The `tether` command](cli.md).

## Install

Install them with Homebrew:

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

Or run [the same package from npm](https://www.npmjs.com/package/@tether-cli/tether) with Node.js,
without installing it: `npx @tether-cli/tether` starts the host, and
`npx @tether-cli/tether <command>` runs any other `tether` command.

`tether serve` prints a pairing link for the browser page; add `--network` to open it from another
computer or phone on the same network, or `--tailscale` from one on the Mac's Tailscale tailnet. Update
with `brew upgrade tether`, or, where Tether runs as a [service](fleet-operations.md#start-at-login),
with [`tether update`](fleet-operations.md#update-tether), which restarts it too. The
[standalone installation guide](../Tools/tether-distribution/README.md) has the details and how a
release is packaged. To build the same tools from source instead, follow the steps below; the
commands after step 1 then run from `build/standalone/bin`.

## On Linux

Build `tether serve` from source on x86-64 Linux to run private Android emulators with
the CLI, MCP or an optional paired browser. The CLI and MCP can also control iPhone
and iPad simulators that run through
[x86Sim](https://github.com/x86sim/x86sim), a separate project. Tether supplies neither x86Sim nor
Apple's simulator runtimes. Check that your use of them is authorized under the applicable Apple
agreements.

### Private Android emulators

Use a Linux account with read and write access to KVM, the Android SDK platform tools,
emulator and an installed x86-64 system image. No hub, account with a service, Mac, x86Sim
or desktop is required. The check installs nothing.

```sh
Scripts/build-standalone-linux.sh
export PATH="$PWD/build/standalone-linux/bin:$PATH"
tether-linux-daemon --check-android --boot-avd left=phone@android-35
tether serve --no-web --android-only --boot-avd left=phone@android-35 --boot-avd right=tablet@android-35
```

Choose one slot per private emulator. Use a short lowercase name, a profile (`phone`,
`small-phone`, `phone-live`, `pixel-9` or `tablet`) and optionally an installed image after
`@`. Omit `--android-only` to also list local x86Sim devices. These slots never open a
personal AVD or use the ordinary adb server. Guest networking is blocked.

The ready event means the socket accepts commands. Wait for each Android boot result
before using that device. If one fails, inspect the reason and use `tether boot "$ID"`
for just that prepared device. In another terminal, set `ID` to its exact ID and use
the same socket for the CLI and `tether-mcp`. Approve an install in the calling terminal.
With no one available to ask, the host refuses it. Only use `--allow install_app` when
every caller of that socket is trusted to install software.

```sh
tether devices
tether install "$APK" --device "$ID"
tether launch com.example.lakeside --device "$ID" --restart -- -LakesideSignedIn YES
tether wait-for --id com.example.lakeside:id/reserve --within 30 --device "$ID"
tether elements --device "$ID"
tether tap --id com.example.lakeside:id/reserve --device "$ID"
tether wait-for "View trip" --device "$ID"
tether shutdown "$ID"
```

On Linux the build identity determines where saved reviews, their screenshots and cached
files live. Debug and Release keep separate histories, even with the same home directory.
The slot state directory does not change the build identity.

Shutdown retains the slot’s data until the host exits. If just the emulator exits,
run `tether devices` and `tether boot "$ID"` to start the same slot with its apps.
A command queued before the exit expires. Stopping the host releases the private
emulators. After a host crash, restart with the same state folder and slot names to
recover owned processes. A fresh host issues new IDs. If the prepared AVD folder or
its pointer was replaced, cleanup leaves the files for inspection. Check the private
slot folder before trying that slot again.
Use `python3 Scripts/fixtures/standalone-linux/compare.py build/standalone-linux/bin` for
a synthetic launcher check without KVM.

### Pair a browser on Linux

To package the page, use Node.js 22.18 or later and pnpm with the versions declared in
the browser project. Add the WebAssembly target and the matching wasm-bindgen CLI.

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked -j 4
WITH_WEB=1 Scripts/build-standalone-linux.sh
build/standalone-linux/bin/tether serve --android-only --boot-avd left=phone@android-35 --port 48632
```

Open `http://localhost:48632/`. Read the code from the private file named in the terminal.
The code expires after five minutes or one successful pairing. Keep that file private.
The same browser can reconnect until the host exits. Restarting creates a fresh identity.
The page binds only to IPv4 loopback. The host accepts a single connected browser, which
takes control of the selected Android slots until disconnect. Close the tab to resume CLI or
agent work. Check the screen before retrying anything interrupted by a handoff.

Use Auto or MJPEG video. Open a running device for touch, buttons, text, inspection or
a [comparison](remote.md#the-canvas). For APK upload, the host checks the file type,
chunk order, recipient and package manifest. Resizing the same screen during upload
keeps the transfer on the original emulator session. Closing the screen, disconnecting
or replacing the session cancels a pending upload and releases active touches. Check
the device before repeating an interrupted install. Pairing grants no install approval.
Only on an isolated host where every caller and the paired browser is trusted, start with
`--allow install_app` to authorize uploads for that run. Otherwise use the CLI for a
prompted install before pairing. Keep browser assets beside `bin`. Omit `--port`
to leave the page off.

### Windows 11 x64 with WSL 2

Use the Linux package inside an x86-64 WSL 2 distribution. Keep its state, SDK, APK and
socket in the distribution’s Linux filesystem. Set `ANDROID_HOME` there. Check nested
virtualization with `test -c /dev/kvm`, `"$ANDROID_HOME/emulator/emulator" -accel-check`
and the diagnostic above. Windows must expose hardware virtualization to the guest.
Run the same commands inside WSL. When several slots are requested, Tether starts
one emulator at a time to reduce contention during cold boot. Once started, the
emulators can run a comparison together. With WSL 2 localhost forwarding enabled, open
`http://localhost:48632/` in the Windows browser and pair with the code from inside
WSL. Select the intended emulator and use Add Apps to send a trusted APK from Windows
when the host allows installation. After a restart, use the same Linux state folder,
repeat the KVM check and pair again. This path needs nested virtualization. There is
no native Windows binary.

### Optional iOS simulators

Install x86Sim and create a simulator with it first. Then build Tether with
[rustup](https://rustup.rs) from the repository root:

```sh
(cd Core && cargo build --locked -j 4 --release -p tether-cli -p tether-mcp -p tether-linux-host)
export PATH="$PWD/Core/target/release:$PATH"
tether serve
```

In another terminal:

```sh
tether devices
tether boot "Work iPhone"
tether elements --refs
tether tap @e1 --settle
```

`tether serve` looks for `x86sim` on your PATH. If it is elsewhere, such as an AppImage, set
`TETHER_X86SIM` to its full path. To connect an agent, register `Core/target/release/tether-mcp`
as in [Connect an MCP agent](#4-connect-an-mcp-agent-without-tetherapp). It starts the host when
needed.

| On Linux | |
| --- | --- |
| Works | Private Android slots with optional paired browser control. List, start and stop simulators, screenshots, accessible elements, taps, swipes, text, and installing, launching and removing simulator builds |
| Not yet | Browser control of x86Sim, native windows, real iPhones and iPads, connected Android phones, recording, logs, network capture, `--demo`, joining a fleet |
| Limits | Portrait only for x86Sim. Create and delete simulators in x86Sim |

An app in the simulator is not isolated from your machine or its network, and x86Sim receives typed
text as a command argument, which other programs on the machine can read. Only run builds you trust
and keep secrets out of test input. Simulators that a [Fleet worker](fleet-disposable-workers.md#experimental-single-use-iphone-worker)
made on the same machine are not listed.

To lend Android emulators from a Linux machine to a team, use
[`tether-fleet`](fleet-disposable-workers.md#workers-on-a-linux-machine) instead.

## 1. Build the standalone tools

```sh
make standalone          # binaries and browser assets
make standalone-cli      # binaries only
make standalone-web      # browser assets only
export PATH="$PWD/build/standalone/bin:$PATH"
```

Use `make install-cli` to install `tether` and `tether-mcp` in `~/.local/bin` and the daemon
and helpers under `~/.local/share/tether/bin`. For an existing build, run
`Scripts/install-standalone.sh --from /path/to/standalone`. Add `~/.local/bin` to your PATH.

`build/standalone/bin/` contains the daemon, CLI tools and device helpers, and
`build/standalone/driver/` the test runner's project for [real iPhones and
iPads](#real-iphones-and-ipads). The static browser assets are in `build/standalone/web/`. Keep
those directories next to each other for automatic discovery, or point `tether serve --web-root
<path>` at the assets after moving them.
[Daemon guide](../Packages/TetherDaemon/README.md)

### Intel Macs

The standalone host has an experimental `x86_64` source build for Intel Macs running macOS 26.
Use Xcode with the macOS and iOS SDKs, Rust via rustup, and the [browser build
prerequisites](../README.md#building-from-source). From the repository root on that Mac:

```sh
rustup target add x86_64-apple-darwin aarch64-apple-ios x86_64-apple-ios wasm32-unknown-unknown
make standalone
build/standalone/bin/tether serve --demo --no-real-devices
```

Check the demo in the browser before [joining the fleet](fleet-macs.md#adding-macs). Use simulator
apps with an `x86_64` simulator slice and Android system images for `x86_64`, not `arm64-v8a`.
Which runtimes can start depends on the host's Xcode and Android SDK. This build does not
change the architecture of the published Mac app or Homebrew and npm packages.

To cross-build on Apple silicon, install the same Rust targets and run
`make standalone TETHER_MAC_ARCH=x86_64` in a separate checkout. The command replaces that
checkout's standalone binaries and generated Swift frameworks. Copy the complete
`build/standalone` directory to the Intel Mac. For a native build again, omit the override.
Cross-compiling and checking binary architectures do not test device control on Intel hardware.

## 2. Run the browser UI and CLI together (one command)

`tether serve` starts `tether-daemon` on the MCP Unix socket. When `web/` is alongside the
daemon's `bin/` directory, it also starts the browser page on `http://localhost:48632/` and
prints a pairing link. For a user-local install, put the assets in `~/.local/share/tether/web/`.

```sh
tether serve                                          # browser page on :48632 + CLI/MCP socket
tether serve --demo                                   # try it with synthetic devices, no simulator needed
tether serve --port 48635                             # custom browser port (0 picks a free port)
tether serve --network                                # also serve over LAN HTTPS + print cert fingerprint
tether serve --tailscale                              # also serve over HTTPS on the Mac's tailnet (MagicDNS name first)
tether serve --browser-network-capture                # let paired browsers capture network traffic
tether serve --browser-saved-passcodes                # let all of them unlock with a passcode saved here
tether serve --no-real-devices                        # simulators and emulators only
tether serve --device-sessions --session-grace 2m     # keep each device for one person at a time
tether serve --device-sessions --load-limit 70        # ...and hand out no device past 70% processor or memory use
tether serve --run-goal                               # offer run_goal to Claude Code, Codex and Gemini (docs/cli.md)
tether serve --tunnel                                 # expose browser page via cloudflared quick tunnel
tether serve --public-origin https://sim.example.com  # use an existing HTTPS reverse proxy (e.g. Tailscale Serve)
tether serve --http-port 48630                        # browser page + remote HTTP MCP bridge together
```

Only one host can serve agents on a given MCP socket. Opening Tether.app leaves a running
daemon and its sessions in place. To switch to the app, use `tether remote clients` to check
for connected browsers and finish any work in those browsers and your agents. Press Control-C
in the terminal running `tether serve`, then choose **Try Again** in **Settings ▸ Agents** if
the app reported that the socket was in use. A separate `--socket` changes where agents
connect. Use `--state-dir` as well to keep a separate standalone profile. Saved visual reviews
live in that profile’s `Reviews` folder. Restart with the same state directory to reopen them.
The Mac app keeps its own history. A demo without a state directory removes its reviews on exit.

With `--tailscale`, the page is also served over HTTPS to machines on the Mac's Tailscale tailnet,
at `https://<name>.<tailnet>.ts.net:<port>/` (the Mac's MagicDNS name) and its `100.x.y.z` address,
with the same certificate and fingerprint as `--network`. `tether serve --tailscale` stops with an
error when Tailscale is not connected on the Mac, since the page would be reachable nowhere it was
asked for. For a certificate browsers trust, put Tailscale Serve in front of the page instead and
pass `--public-origin https://<name>.<tailnet>.ts.net`.

`--run-goal` offers `run_goal` (`tether goal`) to Claude Code, Codex and Gemini in Antigravity:
the agent names a goal, and Tether drives the device toward it with a small model of the same
agent, run through that agent's own command-line program and the subscription it is signed in
with, so the text of each screen goes to that agent's vendor, and the use counts against the
person's plan under that vendor's terms (read them first: the
[command-line guide](cli.md#handing-a-goal-to-a-model) says why). It is off by default. The paired
browser page turns it on and off while the server runs, in Settings ▸ Agents ▸ Goals, which also
shows whether each agent's program was found; agents cannot change it. `--run-goal` starts it on,
and otherwise the page's last choice is kept in the state folder for the next start. With `--demo`
it stays off and the switch is disabled. An agent sees a change the next time it connects. The
daemon reads model overrides from `run-goal.json` in its state folder; the
[command-line guide](cli.md#handing-a-goal-to-a-model) has the details.

Open the printed `http://localhost:48632/#pair=<code>` (or `Public: https://…/#pair=<code>` with
`--tunnel`) in your browser to mirror and control devices while running `tether` commands in another
terminal. Keep the link private. Anyone with it can pair while the server runs. You can use
the same link for multiple browsers, even hours later. Five failed attempts disable new pairings.
Stopping the server with Control-C invalidates the link and all browser pairings. Use the new
link after restarting.

Manage a running `tether serve` from another terminal. If you set `--socket`, use the same
socket for these commands. Each command supports `--json`.

```sh
tether remote clients             # connected browser IDs, names and fingerprints
tether remote rotate              # print a new private link, keeping existing pairings
tether remote disconnect <id>     # revoke one browser and close all of its tabs' connections
tether remote disconnect --all    # revoke every browser pairing, including offline browsers
```

To remove access for someone who knows the link, rotate first, then disconnect their browser.
Rotation also restores pairing after five failed attempts. For a tunnel or proxy, replace the
old URL's `#pair=…` fragment with the one from the new local link. Keep the new URL private.

Listing requires no prompt. To approve changes in advance, start the server with
`tether serve --allow manage_browser_clients`. This also allows agents with access to that MCP
server to disconnect browsers and request new links. `--allow all` excludes these changes.

When running `tether-daemon --pair` directly, each code pairs one browser. To request more codes
without restarting, allow `start_browser_pairing` and run `tether remote browser`.

```sh
tether-daemon --web --pair --allow start_browser_pairing
# In another terminal whenever you want a fresh pairing link:
tether remote browser
tether remote browser --tunnel
```

To put this Mac's simulators in a team's fleet, run [`tether join`](fleet-macs.md#join-with-one-command)
and pick them from a list. To put this whole host behind the hub instead, start it with `--hub` and the host token the hub's
owner gave you, kept in a file only you can read (or in `TETHER_HUB_TOKEN`):

```sh
tether serve --hub https://fleet.example.com --hub-token-file ~/.config/tether-hub-token
```

Every member of the hub can then pair a browser with this Mac without anyone at the Mac
approving; tool approvals still come to this terminal or from `--allow`. A pairing made that way
lasts only while this command runs. The hub serves the page,
so this needs no built page here. The Mac reports its processor and memory use to the hub, and
while it is joined it does not sleep when idle, nor does its display unless you add
`--allow-display-sleep`. A joined Mac leaves out the real iPhones, iPads and Android devices
connected to it unless you add `--real-devices`, so a phone plugged in to charge is not shown to
the team. [A fleet](fleet.md) says how the hub works.

To let [fleet agents](fleet-device-control.md#control-a-virtual-device-from-an-agent) read screens and control
virtual devices, explicitly add `--fleet-agent-access` to `tether serve --hub …` or
`tether hub serve --join`. This includes requests to install library builds, subject to
the Mac's install approval policy. Leave it off for browser-only access through the hub.

The hub itself can run on this Mac too, from the same command: `tether hub serve --join` starts a
hub and joins this Mac to it, makes the Mac's token the first time and keeps it in the hub's
state folder, and prints the hub's address and a first join link. `tether hub invite add` and
`tether hub host add` add people and other Macs, the same commands as the hub's server program,
`tether-hub`, and `tether hub status` shows the Macs, their load and their devices.
[One Mac, one command](fleet-hub.md#one-mac-one-command) has the details.

To serve the static files from a separate web server, run `tether serve --web-api-only` and proxy
`/config.json` and the `/ws` WebSocket upgrade from the web server to Tether. Pass
`--public-origin https://sim.example.com` to print a pairing link for that deployment.
[Separate web server setup](../Packages/TetherRemote/Web/README.md#serving-the-browser-assets-from-a-separate-web-server)

You can also mount the standalone browser UI inside an existing Vite, Express, Expo or Metro dev
server at `/.tether/` using [`Tools/tether-middleware`](../Tools/tether-middleware/README.md) while
`tether serve` is running.

## 3. Run the CLI and daemon only (without the browser page)

Pass `--no-web` when you only want the CLI and MCP server (approvals are answered in the terminal,
or pass `--detached --allow all` for CI; `--allow` covers only that daemon, and never actions that
erase data):

```sh
tether serve --no-web                          # foreground daemon on the default socket
tether serve --no-web --demo                   # synthetic devices, no simulator needed
tether serve --no-web --device-set /tmp/sims   # isolated CoreSimulator device set
```

Use `tether` from any other terminal:

```sh
tether devices
tether elements --refs
tether tap @e1 --settle
tether record start --index
tether buffer start --seconds 15
tether simulator run -- ./ui-tests.sh
```

When `tether` or `tether-mcp` runs outside `Tether.app`, it automatically finds and launches the
sibling `tether-daemon` (or `$TETHER_DAEMON`, or `tether-daemon` on `PATH`) whenever no daemon is
listening yet. To isolate a run on its own socket and disable auto-launch:

```sh
export TETHER_MCP_SOCKET=/tmp/tether-standalone/mcp.sock
export TETHER_MCP_NO_LAUNCH=1
tether-daemon --detached --allow all
```

## Capture network traffic without the app

The standalone host has the same capture proxy as the app. The `tether network` commands and the
`network_*` tools work against it, and `network_start` asks in the daemon's terminal first (or pass
`--allow network_start`):

```sh
tether network start
tether network requests
tether network request <id>
tether network har --path traffic.har
tether network stop
```

It signs HTTPS with a certificate of its own, kept in the daemon's state folder
(`~/Library/Application Support/Tether/standalone`, or `--state-dir`), which starting a capture
adds to a simulator's or a rooted emulator's trust store; the Mac's keychain is not touched.

On iOS simulators, Tether first sets the proxy inside that simulator only, leaving the Mac's
proxy unchanged. This captures new connections from apps that use the system proxy, including
Safari and `WKWebView`. If a runtime does not allow that setting, Tether falls back to routing
`URLSession` in apps launched after capture starts, without Safari or web views. Relaunch an app
if its requests are missing. Stop capture or quit the daemon to restore the simulator's proxy.

On an iPhone or iPad, a person sets the proxy under Settings › Wi-Fi and trusts the certificate.
`tether network status`, like the app's Network tab, lists the steps with the address to enter and,
for Authentication, the username `tether` and a password. The proxy of a real device listens on the
local network and refuses every client without that password, so nobody else there can send traffic
through this Mac. The password is new each time capture starts: enter it again after stopping and starting. The
page with the certificate opens without it. An app that does not answer a proxy's request for a
password cannot connect while the proxy is set.

Paired browsers are not given capture unless the host is started with
`--browser-network-capture`: what it records includes the passwords and tokens apps send.

## Settings without the app

The standalone host has the two of Tether's settings that change what it does itself, kept in
`Settings.json` in its state folder: Slim Simulators (on unless you turn it off: the simulators it
boots start without optional background services, on iOS and iPadOS 18.5 or later) and Recording Format (`mp4` or `mov`). The
settings that belong to the app's window are not there, and neither is diagnostics export.

```sh
tether settings
tether settings set recording_format mov
```

An agent's or a command's change asks in the daemon's terminal first, as in the app; a paired
browser reads and changes the same two settings without being asked, since pairing it was the
consent. The settings only the person changes in the app (Safety, Automation, remote access and
the like) cannot be changed from either.

Everything else about how the host serves this Mac is an option of `tether serve`, and most options can
be kept in a settings file, so a service or the next start uses them too:

```sh
tether serve config list                              # each setting, its value and where it comes from
tether serve config set offer 'Test iPhone,Test iPad' # only these devices exist for the page and agents
tether serve config set watching off                  # tools and screenshots, no live view
tether serve config unset offer
```

An option wins over its `TETHER_SERVE_…` variable, and the variable over the file. A change counts from
the next start. See [A Mac's settings file](fleet-configuration.md#a-macs-settings-file) for every key and
[Offering part of a Mac](fleet-macs.md#offering-part-of-a-mac) for what happens to the other devices.
`idle-shutdown` and `idle-delete` stop and delete the virtual devices Tether started or made here once
[nobody uses them](fleet-sessions.md#devices-nobody-uses); both are off until you set them. While the disk
has less than `free-disk` left, 4 GB unless you set another amount,
[nothing new fills it](fleet-sessions.md#when-the-disk-fills): installs, recordings and new devices are
refused with `insufficient_disk`, and `idle-delete` takes devices unused for an hour before their time.
On a Mac that keeps sessions, `pressure` says at which macOS memory pressure device starts
[wait](fleet-sessions.md#when-memory-is-short). `command-timeout` stops a command on a device that
[takes too long](fleet-sessions.md#a-command-that-takes-too-long). `adb`, `android-dns` and
`android-grpc-port` choose the [Android tools](fleet-configuration.md#android-tools).

## One person per device

By default every browser paired with `tether serve` and every agent can use every device at once,
which suits one person with several screens. `tether serve --device-sessions` keeps each device
for one holder at a time instead, as a Mac joined to a fleet hub always does: a person who opens a
device holds it, the others see who has it, and every agent together counts as one holder. When the
person leaves, the device waits for them for the grace period, five minutes unless
`--session-grace` says otherwise (`90s`, `10m`, from 10 seconds to 24 hours); someone else can
take it over meanwhile after confirming. A pairing made at this Mac is a person of its own.
[One person per device](fleet-sessions.md#one-person-per-device) says what each holder sees.

With sessions on, a browser start or restart of an Android emulator checks and turns off
airplane mode when the holder has permission to change it. Leaving the session doesn't change
airplane mode. Browser Match and Verify require confirmation that it is off before sending
steps. With **Launch first**, both passes reset the last keyboard selection on a managed
iPhone or iPad simulator before launch, even without a network filter. A separately signed daemon can offer the optional
[Tether Network filter](simulator-network.md) with `TETHER_SIMULATOR_NETWORK=1`. It is off by default.

A Mac that keeps sessions also says no when it is full: past its load limit (`--load-limit`, 80%
processor or memory use by default, or `off`) it hands out no free device, it starts one device at
a time, and agents may keep only so many devices started (`--agent-devices`, by default half the
Mac's memory in gigabytes, 1 to 8). You can also limit how many simulators and emulators run, whoever
started them, and how much memory they leave free ([Limits of a Mac](fleet-sessions.md#limits-of-a-mac)).
[When a Mac is full](fleet-sessions.md#when-a-mac-is-full) says how.

When the daemon stops, every session ends, and a simulator or emulator a session started is shut
down; one that was already running is left running. A daemon that is killed outright cannot do
that, so what its sessions started keeps running.

## The device's sound

`tether serve --device-sound` lets a paired browser hear the device it shows: a simulator recorded
with a Core Audio process tap and kept silent on the Mac meanwhile, an emulator over gRPC. It is
off unless asked for, and `tether serve` says at its start which it is. The first simulator
recorded makes macOS ask for System Audio Recording on behalf of the terminal app `tether serve`
was started from; allow that app in System Settings ▸ Privacy & Security ▸ Screen & System Audio
Recording, under System Audio Recording Only. With `--android-only` nothing asks. [Sound](remote.md#sound)
says what the page does and what stays silent.

`tether serve --browser-microphone` separately lets a paired browser send its microphone to a
supported Android emulator or a specially configured iOS or iPadOS simulator. The person using the
page starts it explicitly each time. See [Browser microphone](remote.md#browser-microphone).

## Real iPhones and iPads

`tether serve` lists the iPhones and iPads paired with the Mac beside the simulators and emulators,
for the browser page, the `tether` command and agents. A device must have Developer Mode on and be
unlocked.

`tether serve --no-real-devices` leaves them out, and real Android devices with them, so only
simulators and emulators are served. A Mac joined to a fleet hub leaves them out unless you add
`--real-devices`.

Mirroring needs nothing more where the device offers CoreDevice's display stream. The screen stream
macOS offers over USB, used for a device without it and when it fails, is behind camera access, and
macOS gives that to the app the host runs in (Terminal, for instance), not to `tether` itself. Run
`tether serve` in a terminal once and allow the prompt. A host started without a terminal, or one
whose app was refused, uses screenshots instead, which is much slower, and says so once when a
device is on USB; allow the app in System Settings ▸ Privacy & Security ▸ Camera and start the host
again. [Real iPhones and iPads](devices.md#real-iphones-and-ipads) says which source is used when.

A device starts in view-only mode. When someone can answer in the terminal running
`tether serve`, open **Info** or the device’s menu in the paired browser and choose
**Set Up Control…**. Check pairing, Developer Mode and the lock state, then choose **Set Up**
and approve that device in the terminal. On supported devices, leave **Team** at **None** to
use live input without installing anything. **Cancel** or Escape stops a pending setup.
If adding the optional test runner fails or you cancel it, existing control stays on.

Open **Control Settings…** to install the optional test runner or **Remove Control**. Each
change needs a new approval in the host terminal. The page can use a team already configured
on the host or you can enter a team ID and bundle ID prefix. The host remembers those choices.
A browser paired with Tether.app uses the Mac window for setup. Fleet pages do not offer setup.

You can also name the device on the command line.

```sh
tether control on "Test iPhone"                     # let Tether control this device
tether control on "Test iPhone" --team ABCDE12345   # and install the test runner, signed with your team
tether control off "Test iPhone"                    # stop controlling it, and remove the runner
```

- Touches, keys and buttons go to the device's own input service, live, as on the Mac app: nothing
  is installed and no team is needed. `tether control on` opens that service once to check it, and
  its answer says what works without a team.
- With live accessibility, `describe_ui` works without a signed runner after you grant control.
  Reading the UI on other devices, identifying the foreground app and typing arbitrary text
  need Tether's test runner on the device, built with Xcode and signed with your Apple
  developer team, as the Mac app's optional Test Runner step does. With a team, `tether control on`
  answers as soon as live input works and the host builds and installs the runner in the
  background; those requests wait for it, or say why it failed. Without a team nothing is
  installed and they fail at once, naming `tether control on <device> --team <team ID>`, which adds
  the runner later. On a device whose input service cannot be reached, `tether control on` needs a
  team, builds, installs and starts the runner before it answers, and the runner carries the input
  too.
- The team comes from `--team`, or from `TETHER_DEVELOPMENT_TEAM` where `tether serve` runs.
  `--bundle-prefix` changes the runner's bundle identifier prefix (`dev.tether.driver.<team>` by
  default). Both are remembered, with the devices that have control, in `DeviceControl.json` in the
  host's state folder.
- The host asks in its terminal every time, even when started with `--allow all`. The runner's
  first build takes a few minutes, so raise the command's `--timeout` if it gives up first.
- The runner's project comes with the tools, in `driver/` beside `bin/`; the host builds a copy of
  it in its state folder.
- A tap on a view-only screen offers setup when the host supports it. Agents have the matching tools,
  `set_up_device_control` and `remove_device_control`, which they use only when you ask.

### Remembering an unlock code

With control enabled, `tether serve` unlocks an iPhone or iPad the same way as the
[Mac app](devices.md#unlocking-an-iphone-or-ipad), also when it runs detached.

- `tether unlock --device "Test iPhone"` uses the saved passcode. With none saved it asks at the
  terminal running `tether serve`, or at a hidden prompt in your own. `--enter`, `--remember`,
  `--remember-without-touch-id`, `--status` and `--forget` are described in the
  [CLI guide](cli.md#request-an-unlock).
- **Unlock…** in a paired browser opens the keypad. A browser may use a passcode saved without Touch
  ID after you entered it there once with **Remember Passcode** on. Start the server with
  `--browser-saved-passcodes` to allow every paired browser.
- An agent calls `unlock_device`, which can use a saved passcode but never read or send one.

When an agent or a browser asks the person instead, respond at the terminal running
`tether serve`. You can always unlock the device yourself and press Return, or type `decline`.
A paired browser shows the same requests, so without a terminal an agent can still ask you while a
page is open. The server also watches the devices agents work on for prompts only you can answer,
such as a passcode or Face ID, and lists them until they go. So it does with the passcode iOS wants
before Tether's test runner may start. Return puts such a prompt aside.

During a request to unlock a device, or while its passcode prompt is listed, the terminal also takes
these commands.

- `enter` opens a hidden prompt for the code and does not save it.
- `remember` opens a hidden prompt. Enter the passcode once. The server first removes
  digits left in the device's passcode field, and saves the code only when the device reports an
  unlock or its prompt took the code.
  If it stays locked, check the device before typing `remember` again. Using the code then
  needs Touch ID, so this requires enrolled Touch ID and a Secure Enclave.
- `remember without touchid` does the same but keeps the code in the Keychain alone.
- `touchid` requests local biometric authentication to use this device’s saved code once.
- `unlock` uses a code saved without Touch ID.
- `forget` removes the saved copy and leaves the handoff open.

Only enter a code at a hidden prompt or in the browser's keypad. Never put it on a command line or
in a tool request. Saving needs a `tether` signed by a developer team, such as the released one;
other builds only type the code. The server uses a separate Keychain service for each standalone
state directory, and the Mac app has its own copy. Demo devices and fleet sessions have no unlock.

## Host Android emulators and connected devices

`tether serve` discovers both Apple and Android devices by default. Use `--android-only` for a
host that serves Android emulators and authorized USB or wireless debugging devices.

```sh
tether serve --android-only --boot-avd Pixel_9_Pro_Fold
tether serve --android-only --no-web
tether serve --android-only --web-api-only
```

Use an installed AVD's ID from `tether devices`. Repeat `--boot-avd` to queue several emulators
at startup, or boot them after startup from the browser's device list or with
`tether boot <avd-id>` in another terminal. For the separate web server, use the same
`/config.json` and `/ws` proxy setup as above.

Tether finds the Android SDK through `ANDROID_HOME`, `ANDROID_SDK_ROOT`, or
`~/Library/Android/sdk`. A variable that names a folder without an emulator is skipped. If that
leaves no SDK that can run emulators, or another SDK takes its place, `tether serve --android-only`
still starts and says so in one line: the first missing piece, or the SDK it uses instead.
`tether-fleet doctor android` lists everything Android needs. Use the emulator package and a system image for AVDs and platform-tools
for connected devices. The standalone binaries include the Android mirroring and input helper
when the Android SDK build tools and a JDK are available at build time.

Tether normally streams inline frames over gRPC. If the emulator exits when mirroring starts,
run `TETHER_ANDROID_EMULATOR_TRANSPORT=adb tether serve --android-only --no-web`. This omits
`-grpc` on launch and skips gRPC on attach, using the H.264 helper or `screencap` over ADB.
Features that require gRPC, such as snapshots, are unavailable in this mode. Set the variable
on the host, not the CLI client. The other values are `packet` (the default) and `mmap`
(opt in to shared memory only on emulator builds known to support it reliably).

## 4. Connect an MCP agent without `Tether.app`

Point your agent directly at the standalone `tether-mcp` binary. With Homebrew it is
`$(brew --prefix)/bin/tether-mcp`:

```sh
claude mcp add --scope user tether -- "$(brew --prefix)/bin/tether-mcp"
codex mcp add tether -- "$(brew --prefix)/bin/tether-mcp"
```

From a source build:

```sh
claude mcp add --scope user tether -- "$PWD/build/standalone/bin/tether-mcp"
codex mcp add tether -- "$PWD/build/standalone/bin/tether-mcp"
```

With only Node.js, the npm package (version 0.4.2 and later) runs the same helper:

```sh
claude mcp add --scope user tether -- npx -y @tether-cli/tether@latest tether-mcp
```

Or pass `TETHER_MCP_SOCKET` (and optionally `TETHER_DAEMON`) in the MCP client environment to talk
to a pre-started daemon.

When nothing listens on the socket, the helper starts `tether-daemon` in the background, with no
terminal to ask in, so it refuses the tools that ask first (installing an app, opening a URL and
the like). Start `tether serve` in a terminal before the agent to answer them there.

### From the plugin directories and the MCP Registry

From version 0.4.2, the npm package is listed as `io.github.ldakhoa/tether` in the
[MCP Registry](https://registry.modelcontextprotocol.io), from which MCP clients install it and
run `npx @tether-cli/tether tether-mcp`. The repository also holds a
[Claude Code plugin](../Core/crates/tether-cli/skill/README.md) with the MCP server, the agent skill
and a device-driving agent:

```sh
claude plugin install tether --marketplace ldakhoa/tether
```

The plugin's agent, `tether:device-driver`, drives one device toward a goal on Claude Code's small,
fast model, with only the tools that read and touch a screen. It runs on the Claude Code
subscription or key already in use; Tether asks for no model key. Use it in one of two ways:

- **As the whole session**, for device work that needs no other tool. It takes about as long as a
  larger model would and costs a small fraction of it:

  ```sh
  claude --agent tether:device-driver -p "On the booted iPhone simulator, turn on Reduce Motion in Settings."
  ```

- **From a session on a larger model**, which hands it the goal, the device and whatever it must
  type, and gets one line back. The larger model spends less, much less on long device work or in a
  long conversation, and its conversation stays free of screens. Starting the agent and reading its
  answer take several seconds, so when time matters more than cost the larger model is quicker
  calling the tools itself.

The agent is defined in
[`Core/crates/tether-cli/skill/agents/device-driver.md`](../Core/crates/tether-cli/skill/agents/device-driver.md).
Other clients have no such agent yet; their models call the same tools directly.

These entries run the npm package, so they need Node.js. With the Mac app installed they reach
`Tether.app` when it is running, since both use the same socket; to have the agent start the app
rather than the standalone host, point it at `/Applications/Tether.app/Contents/MacOS/tether-mcp`
instead (see [Connecting an agent](../README.md#connecting-an-agent)). With Homebrew,
`tether-mcp` is on your PATH and needs no Node.js.

## 5. Use the CLI from another machine

Run an authenticated HTTP MCP bridge beside the standalone daemon on the Mac (with or without the
browser UI):

```sh
tether serve --no-web --http-port 48630        # CLI/MCP bridge only; prints local URL and bearer token
tether serve --http-port 48630 --tunnel        # browser UI tunnel + loopback HTTP MCP bridge
# Or expose any running daemon over HTTPS with cloudflared:
tether tunnel
```

On the remote machine (macOS or Linux):

```sh
export TETHER_AUTH_TOKEN="<printed token>"
tether connect <url>
tether devices
```
