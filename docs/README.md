# Tether documentation

All user, operator and architecture guides in `docs/`, grouped by task. Start with the
[README](../README.md) for an overview and installation.

## Core guides

- [Devices: what works where](devices.md): full feature matrix for iOS simulators, real iPhones
  and iPads, Android emulators and real Android devices, plus device management, the canvas and
  iPhone Duo.
- [The `tether` command](cli.md): CLI commands, element targeting, `tether watch` in a terminal,
  exit statuses, approvals and `tether tunnel`.
- [Benchmarks](benchmarks.md): one confirmed tap against WebDriverAgent, Appium and XcodeBuildMCP,
  how long whole tasks take three agents, before and after, with `run_steps` and with `run_goal`,
  how evenly and how soon the live mirror shows a device's pictures, and how many full and slim
  simulators fit on a Mac.
- [Inspecting views and web pages](inspecting.md): the View Inspector, the Web Inspector and
  visual reviews.
- [Remote control: the companion app and the browser page](remote.md): the paired browser page,
  copy/paste, device sound, browser microphone, recording and the iOS companion app.
- [Tether without the Mac app](standalone.md): running `tether serve`, `tether-daemon` and
  `tether-mcp` standalone, including Intel Mac source builds and real devices.

## YAML flows and automation

- [Running a flow](flows.md): write, validate, import, capture and run declarative YAML flows on
  one device or across a fleet.
- [Videos on flow reports](run-videos.md): record silent MP4 videos for each flow in a fleet run
  and replay failures step by step.
- [Review webhooks](review-hooks.md): notify an external service when a build review becomes Done
  or Rejected.

## Tether Fleet: getting started and setup

- [Evaluate Fleet with one Mac](fleet-pilot.md) with a browser reviewer and a trusted simulator build.
- [Review benchmarks](fleet-benchmarks.md) for a build upload and links to a request and a comment.
- [Share simulators with your team](team-simulators.md): quick start for creating a first fleet,
  inviting teammates and testing a build in a browser.
- [A fleet: one address for a team, many Macs behind it](fleet.md): how a fleet works and the full
  map of Fleet guides.
- [Running the hub](fleet-hub.md): start `tether-hub` or `tether hub`, configure HTTPS and run the
  container image.
- [Adding and watching Macs](fleet-macs.md): join Macs to a hub, opt in USB real devices and read
  each Mac's load.
- [Adding people](fleet-people.md): invite teammates with individual accounts or shared
  invitations.
- [Trusted reverse proxies for a fleet hub](fleet-proxy.md): configure proxy headers and rate
  limits behind a reverse proxy.

## Tether Fleet: using and automating

- [Builds and reviews](fleet-builds.md): upload iOS simulator archives and Android APKs, test them
  and review results.
- [Using a device in the browser](fleet-sessions.md): open a device, one person per device, grace
  periods and admission limits when a Mac is full.
- [Offline tests on iPhone and iPad simulators](simulator-network.md): set up the optional signed
  macOS Network Extension (`Tether Network.app`) to block new external connections in a fleet
  browser session.
- [Flow runs](fleet-runs.md): browse flow reports, filter results and start suites from the CLI or
  an agent.
- [Connect agents and CI to a fleet](fleet-agents.md): scoped tokens, Fleet MCP configuration and
  a CI recipe.
- [A tool with its own remote protocol](fleet-gateway.md): let another device automation tool use
  the fleet's devices through `tether-gateway`.
- [Device control for agents and CI](fleet-device-control.md): let agents and CI control virtual
  devices, limit them by pool and watch them live.
- [Your own rule for who gets a device](fleet-admission.md): refuse or reorder claims with a small
  program, and limit how many devices a token holds.
- [Lab phones for agents and CI](fleet-lab-phones.md): enroll real iPhones, iPads and Android
  phones on a Mac, lend them to agents by pool and clean them after each hold.
- [A Windows PC](fleet-disposable-workers.md#a-windows-pc): lend single-use Android emulators to
  agents and CI from inside WSL 2.
- [Capacity and single-use workers](fleet-disposable-workers.md): cap concurrent workers and run
  clean disposable simulators or emulators.
- [The `tether-fleet` command](fleet-cli.md): upload builds, run flows, serve Fleet MCP and check
  hosts from Linux or macOS without installing the Mac host.

## Tether Fleet: operating and reference

- [Operating a fleet](fleet-operations.md): run the hub as a service, backups, upgrades and
  removal.
- [Fleet configuration reference](fleet-configuration.md): every flag, environment variable, state
  file and fixed limit of the hub, a Mac and `tether-fleet`.
- [Fleet security](fleet-security.md): trust boundaries, credentials, what the hub can and cannot
  see, and session isolation.
- [Troubleshoot a fleet](fleet-troubleshooting.md): hub messages, Macs that do not connect,
  sign-in, devices and CI.

## Architecture and package references

- [How Tether works](architecture.md): host processes, device backends, local and remote
  video/audio pipelines, Rust core, Tether Fleet and the build pipeline.
- [Rust core (`Core/README.md`)](../Core/README.md): crates, tap routing with Jev, protocol
  versions and Rust checks.
- [Agent tool reference (`reference.md`)](../Core/crates/tether-cli/skill/tether/reference.md):
  every MCP tool and its arguments.
- [Fleet dashboard (`Fleet/README.md`)](../Fleet/README.md): developing and testing the hub's
  React dashboard.
- [Standalone daemon (`Packages/TetherDaemon/README.md`)](../Packages/TetherDaemon/README.md):
  `tether-daemon` binaries, options and hosting modes.
- [URLSession metrics (`Packages/TetherNetworkMetrics/README.md`)](../Packages/TetherNetworkMetrics/README.md):
  opt-in Debug network summaries on iOS simulators without a proxy.
- [Product (`PRODUCT.md`)](PRODUCT.md): who Tether is for and the rules that decide what a feature
  does, for whoever changes it.
- [Design (`DESIGN.md`)](DESIGN.md): Tether's design philosophy and visual language, for the Mac app,
  the iPhone and iPad app, the browser page and the Fleet dashboard.
- [Contributing (`CONTRIBUTING.md`)](../CONTRIBUTING.md): building, live checks, repository layout
  and sending a change.
