# Tether for Claude Code

Tether lets Claude see and drive iOS simulators, Android emulators and real iPhones, iPads and
Android devices: read the screen, tap, swipe and type, install and launch apps, build a project, and
read logs, crash reports and network traffic. You watch the same screen and can take over at any
time.

## Install

You need an Apple silicon Mac with macOS 26 or later, and Node.js. iOS simulators need Xcode, and
Android emulators need the Android SDK.

```sh
claude plugin install tether --marketplace ldakhoa/tether
```

Then ask for something on a device, such as "Open Settings on the booted iPhone simulator and turn
on Reduce Motion."

## What it contains

- **The `tether` skill** (`tether/`) teaches Claude the tools and how to work with a device.
- **The `device-driver` agent** (`agents/device-driver.md`) drives one device toward a goal on a
  small, fast model and answers in one line.
- **The `tether` MCP server** offers the tools.

## What it runs and sends

- The MCP server is the [`@tether-cli/tether`](https://www.npmjs.com/package/@tether-cli/tether)
  package. `npx` downloads the version named in the plugin's manifest from the npm registry and runs
  its `tether-mcp` command on your Mac.
- `tether-mcp` connects to Tether on the same Mac over a local socket. When Tether is not running, it
  starts `tether-daemon` from the same package in the background.
- What a tool reads from a device, such as its screen, its logs or captured traffic, goes to Claude
  as the tool's answer. Tether sends no usage data to its developers.
- Actions such as installing an app or opening a URL ask you first in the Tether app or in the
  terminal where `tether serve` runs. A host that the plugin started in the background has nowhere to
  ask, so it refuses them.

The source is at [github.com/ldakhoa/tether](https://github.com/ldakhoa/tether), under GPL-3.0.
[Tether without the Mac app](https://github.com/ldakhoa/tether/blob/main/docs/standalone.md) explains
the background host and its options.
