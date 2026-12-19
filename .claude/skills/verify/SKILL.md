---
name: verify
description: Check a change to Tether by running the part that changed the way someone would use it (the `tether` command against demo devices, the Mac app in demo mode, or a test simulator) and show the output. Use after changing code, before saying the work is done.
---

# Verify a change by running Tether

Passing tests show the code does what its author expected. This shows that the product does what
its user expects. Run the part you changed, try one thing that should fail, and put the output or
the picture in your report. Say plainly what you could not run and why.

Pick the section for what changed. A change that crosses several needs each of them.

## Tools, the `tether` command, the MCP server

The standalone host serves made-up devices, so this needs no simulator. Use a socket of your own:
the default one belongs to the Tether or the `tether serve` someone may be running on this Mac.

```sh
make standalone-cli DEBUG=1        # build/standalone/bin; leave out DEBUG=1 for a release build
dir="$(mktemp -d /tmp/tether-verify.XXXXXX)"  # short, as a socket path has a length limit
export TETHER_MCP_SOCKET="$dir/mcp.sock" TETHER_MCP_NO_LAUNCH=1
build/standalone/bin/tether serve --no-web --demo --allow all --socket "$TETHER_MCP_SOCKET" &

build/standalone/bin/tether devices            # Fake iPhone, Fake iPad, Fake Phone
build/standalone/bin/tether elements --refs    # the screen as text, with @eN refs
build/standalone/bin/tether tap @e3 --settle
build/standalone/bin/tether tap @e9999         # has to fail: unknown_ref

pkill -f "tether-daemon --socket $TETHER_MCP_SOCKET"    # stop only the host you started
```

`tether serve` keeps running, so start it in the background and never inside `Scripts/heavy.sh`.
`--allow all` answers the approvals a person would otherwise be asked; leave it out to check an
approval itself, and answer in the host's terminal.

The made-up devices answer from fixed data. What a real device does differently (timing, real
accessibility trees, the simulator's own behaviour) needs the last section.

## The browser page

`build/standalone/bin/tether serve --demo` (after `make standalone`) serves the page on
`http://localhost:48632/` with the same made-up devices and prints a pairing link. `make web-demo`
builds the page's own demo, which needs no host, into `build/web-demo`. Look at either in a
headless browser and attach the screenshot. `Scripts/bench-web.sh --help` lists what the headless
video benchmark measures, for a change to how frames are shown.

## The Mac app's windows

The Debug app in demo mode draws one window to a PNG without coming to the front or touching the
pointer, so it is safe while someone uses the Mac:

```sh
make build
App/Scripts/snapshot.sh Derived/Build/Products/Debug/Tether.app "$dir/main.png" \
    -DemoWindowSize 900x700 -DemoAppearance dark
```

Then read the PNG. The launch arguments that put the demo in a given state all start with `-Demo`
(`-DemoInspectorTab`, `-DemoOpenSettings`, `-DemoSettingsTab`, `-DemoSidebar`, and so on); search
`App/Sources` for the one you need, and add one when the state you changed cannot be reached.
`App/Scripts/screenshots.sh` shows how the published screenshots combine them.

`make test-app` runs the unit and snapshot tests. It ends a running Tether Debug, so a mirror
that "disconnected" during a test run did not crash.

## The fleet hub

`make test-flow-fleet DEBUG=1` builds the standalone CLI and daemon, starts a temporary loopback
hub with demo devices and runs the fleet flow checks against it, without a real device. The live
checks through the hub, on a disposable simulator or emulator, are listed in CONTRIBUTING.md.

## Simulators, emulators and real devices

Create a simulator whose name starts with `TetherTest-`, run one short session against it through
`Scripts/with-simulator.sh <udid> <command>` (it boots the device, holds the machine's simulator
slot, and shuts the device down), and delete that simulator afterwards. Put a longer session in a
script and pass the script. `Scripts/with-emulator.sh` does the same for Android. Never use a
simulator, emulator or device you did not create, and never the simulator's pasteboard: it syncs
to the Mac's clipboard.

A real iPhone or iPad cannot be checked unattended. Say so in the report instead of guessing.

## In a cloud session

A cloud machine runs Linux, and the host, the app and the simulators need a Mac. There, run
`Scripts/check.sh` and the Rust tests for what you changed
(`cd Core && cargo test -p tether-core <name>`), add a test that shows the new behaviour through
the tool's public interface, and say in the pull request that the change was not run on a Mac.
The fleet hub and its protocol (`tether-hub`, `tether-hub-link`) and the fleet client
(`tether-fleet`, `tether-fleet-client`) also run on Linux, and CI tests them there, so for a change
to them a run in the cloud session is a real check.

## What to report

- The commands you ran and their output, or the picture, for the part that changed.
- The thing you tried that should fail, and that it failed the right way.
- Anything slow or flaky you met on the way, even when it is unrelated to your change.
