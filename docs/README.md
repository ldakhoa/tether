# Tether documentation

Every guide, grouped by what you want to do. For an overview and installation, start with the
[README](../README.md).

- [Use Tether on a Mac](#use-tether-on-a-mac)
- [Preview a SwiftUI app without a Mac](#preview-a-swiftui-app-without-a-mac)
- [Write and run flows](#write-and-run-flows)
- [Tether Fleet](#tether-fleet): [start](#start), [use devices](#use-devices-and-builds),
  [connect agents and CI](#connect-agents-and-ci), [host devices](#host-devices),
  [run the hub](#run-the-hub), [look something up](#look-something-up)
- [Change Tether](#change-tether)

## Use Tether on a Mac

- [Devices: what works where](devices.md): the full feature table for simulators, emulators and
  real devices, device management, the canvas and iPhone Duo.
- [The `tether` command](cli.md): commands, element targeting, the live screen in a terminal,
  exit statuses and approvals.
- [Agent tool reference](../Core/crates/tether-cli/skill/tether/reference.md): every MCP tool and
  its arguments.
- [Inspecting views and web pages](inspecting.md): the View Inspector, the Web Inspector and
  visual reviews.
- [Remote control](remote.md): the browser page and the iPhone and iPad companion app.
- [Tether without the Mac app](standalone.md): install and run the command-line tools and the
  browser page on their own, on a remote Mac or in CI.
- [URLSession metrics](../Packages/TetherNetworkMetrics/README.md): network summaries from a Debug
  app on an iOS simulator, without a proxy.
- [Benchmarks](benchmarks.md): tap and agent task timings, the live mirror, and how many simulators
  fit on a Mac.

## Preview a SwiftUI app without a Mac

- [Tether Preview](../Tools/tether-preview/README.md): open a SwiftUI app in Tether from a cloud
  session or a Linux computer.
- [The SwiftUI compiler](../Tools/tether-preview/swiftui/README.md): set it up, load each edit into
  the running app, and what it does not support.
- [Claude Code plugin](../Tools/tether-preview/claude-plugin/README.md) and
  [Codex plugin](../Tools/tether-preview/codex-plugin/README.md): add Tether Preview to your agent.

## Write and run flows

- [Running a flow](flows.md): write, check, import, capture and run YAML flows on one device or
  across a fleet.
- [Flow runs](fleet-runs.md): read reports on a fleet and start suites from the command line or an
  agent.
- [Videos on flow reports](run-videos.md): attach a silent video to each flow in a fleet run.

## Tether Fleet

### Start

- [How a fleet works](fleet.md): the parts of a fleet, what each system can do and the requirements.
- [Lend and borrow devices](fleet-lend-and-borrow.md): one command lends a Mac's simulators and
  emulators, one borrows a device by its name.
- [Share simulators with your team](team-simulators.md): join a fleet, or set up the first one and
  test a build.
- [Review an iOS build with one Mac](fleet-pilot.md): try a review with one teammate.

### Use devices and builds

- [Using a device in the browser](fleet-sessions.md): open or book a device, and what happens when
  it is taken or a Mac is full.
- [Builds and reviews](fleet-builds.md): upload builds, test them and review the results.
- [Offline tests on iPhone and iPad simulators](simulator-network.md): block new external
  connections on the simulator you hold.
- [Review webhooks](review-hooks.md): notify a service when a build's review changes.

### Connect agents and CI

- [Use your Mac from a cloud agent](fleet-cloud-ios.md) to build a specific change, check it on a
  disposable iPhone and watch privately.
- [Connect agents and CI to a fleet](fleet-agents.md): the short path from a working fleet to an
  agent or a CI job.
- [The `tether-fleet` command](fleet-cli.md): use a fleet from Linux or macOS without installing
  the host.
- [Device control for agents and CI](fleet-device-control.md): allow it, limit it by pool and watch
  the devices live.
- [Files, ports and adb of a held device](fleet-files-and-ports.md): copy files to a device and
  reach a development server from it.
- [A tool with its own remote protocol](fleet-gateway.md): let another device automation tool use
  the fleet through `tether-gateway`.

### Host devices

- [Adding and watching Macs](fleet-macs.md): join Macs, share real devices, install runtimes and
  images, and read each Mac's load.
- [Capacity and single-use workers](fleet-disposable-workers.md): give each booking a new simulator
  or emulator on a Mac, a Linux machine or [a Windows PC](fleet-disposable-workers.md#a-windows-pc).
- [Lab phones for agents and CI](fleet-lab-phones.md): enroll real phones, lend them by pool and
  clean them after each hold.

### Run the hub

- [Running the hub](fleet-hub.md): install and start the hub, its settings and the container image.
- [Adding people](fleet-people.md): accounts, shared invitations and company sign-in.
- [HTTPS for Fleet](fleet-access.md): certificates, private networks and SSH tunnels.
- [Trusted reverse proxies](fleet-proxy.md): proxy headers, sign-in through a company proxy and
  forward proxies.
- [Your own rule for who gets a device](fleet-admission.md): refuse or reorder claims with a small
  program, and limit how many devices a token holds.
- [Operating a fleet](fleet-operations.md): services, backups, usage, upgrades and removal.
- [Fleet alerts](fleet-alerts.md): tell Slack or a webhook when something needs a person.
- [Troubleshoot a fleet](fleet-troubleshooting.md): what each message means and what to do.

### Look something up

- [Fleet security](fleet-security.md): who is trusted with what, credentials and what the hub sees.
- [Fleet configuration](fleet-configuration.md): every option, variable, state file and fixed limit.
- [Fleet HTTP API](fleet-api.md): every route a script can call.
- [Fleet device protocol](fleet-device-protocol.md) and [the lease channel](fleet-lease-channel.md):
  the two connections of a held device, for writing a client of your own.
- [Node client](../Fleet/Client/README.md): use a fleet from JavaScript or TypeScript.
- [Review benchmarks](fleet-benchmarks.md): how long it takes to open a review.

## Change Tether

- [Contributing](../CONTRIBUTING.md): building, checks, the repository's layout and sending a change.
- [Product](PRODUCT.md): who Tether is for and the rules that decide what a feature does.
- [Design](DESIGN.md): how Tether looks and behaves on each surface.
- [How Tether works](architecture.md): host processes, device backends, mirroring, the Rust core and
  the build pipeline.
- [Rust core](../Core/README.md): crates, tap routing, protocol versions and checks.
- [Fleet architecture handbook](fleet-architecture.md): how the hub, the Macs and the runners work
  together. Its chapters are the [C4 views](fleet-architecture-c4.md),
  [runtime sequences](fleet-architecture-runtime.md), [data model](fleet-architecture-data.md),
  [deployment and capacity](fleet-architecture-operations.md) and
  [decision records](fleet-architecture-decisions.md).
- [Fleet dashboard](../Fleet/README.md): develop and test the hub's web page.
- [Standalone daemon](../Packages/TetherDaemon/README.md): `tether-daemon` binaries and hosting modes.
- [How Tether Preview works](../Tools/tether-preview/ARCHITECTURE.md): from Swift source to the app
  in the browser.
