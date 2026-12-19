# A fleet: one address for a team, many Macs behind it

For your first fleet or an invitation to an existing one, start with
[Share simulators with your team](team-simulators.md).

A fleet hub is a small server a team runs for itself. Each Mac running Tether connects out to it,
and the people on the team open one address to see every Mac and its devices, then open a device
in Tether's browser page, which the hub serves. Nobody needs to reach a Mac directly: the Macs
dial the hub, so they can sit behind a home router or an office firewall.

The hub is `tether-hub`, built from `Core/crates/tether-hub`. It runs on macOS or Linux and has no
dependencies besides itself. The `tether` command runs the same hub as `tether hub`, with the same
commands, options and environment variables, so wherever this guide says `tether-hub`, `tether
hub` works too. The Mac's side is `Core/crates/tether-hub-link`.

A Mac joins from **Settings ▸ Remote** or with `tether serve --hub` (see
[Adding Macs](fleet-macs.md#adding-macs)). `tether hub serve --join` runs a hub with the Mac it runs on
already joined (see [One Mac, one command](fleet-hub.md#one-mac-one-command)).

To **use** a fleet from Linux or macOS without installing the host, see the
[`tether-fleet` client](fleet-cli.md). It connects to an existing hub, not directly to a Mac.

## Guides

- [Share simulators with your team](team-simulators.md): set up a first fleet or join one, and
  test a build.
- [Running the hub](fleet-hub.md): start the hub, its settings, HTTPS and the container image.
- [Adding and watching Macs](fleet-macs.md): connect Macs, share real devices and read each Mac's
  load.
- [Adding people](fleet-people.md): invite members with accounts or shared invitations.
- [Builds and reviews](fleet-builds.md): upload builds from CI, test them and review the results.
- [Flow runs](fleet-runs.md): read run reports and start suites from an agent or the command line.
- [Device control for agents and CI](fleet-device-control.md): let agents control virtual devices,
  limit them by pool and watch them.
- [Capacity and single-use workers](fleet-disposable-workers.md): limit simultaneous workers and
  run clean, disposable ones.
- [Using a device in the browser](fleet-sessions.md): open a device, one person per device, and
  what happens when a Mac is full.
- [Offline tests on iPhone and iPad simulators](simulator-network.md): block new external
  connections in a fleet browser session with the optional Mac filter.
- [Connect agents and CI to a fleet](fleet-agents.md): the short path from a working fleet to an
  agent or a CI job.
- [Operating a fleet](fleet-operations.md): services, backups, upgrades and removal.
- [Fleet configuration reference](fleet-configuration.md): every option, variable, state file and
  fixed limit of the hub, a Mac and the `tether-fleet` client.
- [Troubleshoot a fleet](fleet-troubleshooting.md): what each message means and what to do, from
  the hub to a flow run.
- [Fleet security](fleet-security.md): who is trusted with what, credentials, what the hub can see,
  and limits.
- [Trusted reverse proxies](fleet-proxy.md): what the hub trusts when it runs behind a proxy.
- [The `tether-fleet` client](fleet-cli.md): use a fleet from Linux or macOS without the host.
- [Running a flow](flows.md): write and run automated flows, on one device or across a fleet.
- [Videos on flow reports](run-videos.md): attach a silent video to each flow in a report.
- [Review webhooks](review-hooks.md): notify a service when a build's review changes.
- [Remote control](remote.md): the browser page of a single Mac, without a hub.

## How it works

- Each Mac keeps serving its own browser page on its own loopback port, as it does without a hub.
- The Mac opens a control channel to the hub, a WebSocket authenticated with the Mac's host token.
  Over it the Mac reports its devices and its [load](fleet-macs.md#watching-the-macs-load), and answers
  requests for pairing codes.
- The hub serves its own copy of Tether's browser page under `/h/<id>/` for Mac `<id>`: the built
  page it was given when it started (see [Running the hub](fleet-hub.md#running-the-hub)), never the Mac's.
- The browser page needs three things from the Mac. For each, the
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
- A Mac that permits [fleet agents](fleet-device-control.md#control-a-virtual-device-from-an-agent) can also accept a
  separate circuit for one held virtual device. It does not connect to the browser page.

## What the hub can and cannot see

The hub decides who gets in and serves the page members run, so whoever runs it is trusted; a Mac
is trusted with less, and nothing it sends can run on the hub's origin. A paired remote-control
session is encrypted end to end and the hub carries only ciphertext, but builds, recordings, run
reports, live flow sharing and agent control are visible to the hub and stored for the team.
[Security](fleet-security.md#what-the-hub-can-and-cannot-see) has the full list, and who is
trusted with what.
