# A fleet: one address for a team, many Macs behind it

For your first fleet or an invitation to an existing one, start with
[Share simulators with your team](team-simulators.md).

A fleet hub is a small server a team runs for itself. Each Mac running Tether connects out to it,
and the people on the team open one address to see every Mac and its devices, then open a device
in Tether's browser page, which the hub serves. Nobody needs to reach a Mac directly: the Macs
dial the hub, so they can sit behind a home router or an office firewall.

A Mac offers devices in two ways. It shares the ones it has: its simulators, its emulators and, if its
owner allows it, its real devices. Or it runs [disposable workers](fleet-disposable-workers.md), which
give each booking a new simulator or emulator and delete it afterwards. Those devices wait ready, made
from a baseline, or are [made for the booking](fleet-cli.md#have-a-device-made) that asks for them.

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

- [Lend and borrow devices](fleet-lend-and-borrow.md): start here. One command lends a Mac's
  simulators and emulators, one gets a device of your own by its name, and one gives it back.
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
- [Files and ports of a held device](fleet-files-and-ports.md): keep files on the Mac for one hold,
  copy them into apps, photos and installs, and reach a development server from the device.
- [The lease channel](fleet-lease-channel.md): the format of the second connection of a hold, for a
  program that opens it itself, with a Node.js example.
- [Capacity and single-use workers](fleet-disposable-workers.md): limit simultaneous workers and
  run clean, disposable ones.
- [Using a device in the browser](fleet-sessions.md): open a device, one person per device, and
  what happens when a Mac is full.
- [Offline tests on iPhone and iPad simulators](simulator-network.md): block new external
  connections in a fleet browser session with the optional Mac filter.
- [Connect agents and CI to a fleet](fleet-agents.md): the short path from a working fleet to an
  agent or a CI job.
- [A tool with its own remote protocol](fleet-gateway.md): let another device automation tool use
  the fleet through `tether-gateway`.
- [Your own rule for who gets a device](fleet-admission.md): a small program that refuses or
  reorders claims, and two limits that need none.
- [Operating a fleet](fleet-operations.md): services, backups, upgrades and removal.
- [Fleet alerts](fleet-alerts.md): tell Slack or a webhook when a Mac or a booking needs a person.
- [Fleet configuration reference](fleet-configuration.md): every option, variable, state file and
  fixed limit of the hub, a Mac and the `tether-fleet` client.
- [The hub's HTTP API](fleet-api.md): every route a script can call, with its callers, fields and
  replies.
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

## What each system can do

| In a fleet | macOS | Linux | Windows |
| --- | --- | --- | --- |
| Run the hub | Yes | Yes | No |
| Lend iOS, iPadOS and other Apple simulators | Yes | [Experimental iPhone worker for agents](fleet-disposable-workers.md#experimental-single-use-iphone-worker) | No |
| Lend Android emulators to people in a browser | Yes | Yes, with [`screen` enabled](fleet-device-control.md#open-an-android-emulator-in-the-dashboard) | In [WSL 2](fleet-disposable-workers.md#a-windows-pc) with `screen` enabled |
| Lend Android emulators to agents and CI | Yes | Yes, a new one for each lease | In [WSL 2](fleet-disposable-workers.md#a-windows-pc), as on Linux |
| Lend real iPhones, iPads and Android phones | Yes | No | No |
| Run `tether-fleet`, for scripts, CI and agents | Yes | Yes | No |
| Open the fleet page and use a device in a browser | Yes | Yes | Yes |

For an independent [standalone host](standalone.md#windows-11-x64-with-wsl-2),
a Windows 11 x64 PC can also run the Linux package inside WSL 2 and open the paired
page in its Windows browser. Both Windows checks run Linux programs in WSL 2.

On Linux, the hub and `tether-fleet` are built from source, and the hub also runs from its
[container image](fleet-hub.md#in-a-container). From Windows, a script can still call [the hub's
HTTP API](fleet-api.md).

## Requirements

| Part | What it needs |
| --- | --- |
| A Mac that hosts devices | macOS 26 or later on Apple silicon. An [Intel source build](standalone.md#intel-macs) is experimental |
| Its iOS simulators | Xcode, with the iOS runtimes you want to offer |
| Its Android emulators | An Android SDK with `platform-tools`, `emulator` and a system image, a JDK and the command-line tools |
| Its memory | Enough for the devices kept running at once. For agents, `--agent-devices auto` allows half the Mac's memory in GB, from 1 to 8 devices |
| Its disk | Room for Xcode, runtimes, system images and the devices' data. There is no fixed minimum |
| A Linux machine that serves Android to agents | KVM and an Android SDK with `platform-tools`, `emulator` and a system image for its processor |
| An [experimental iPhone worker](fleet-disposable-workers.md#experimental-single-use-iphone-worker) for agents | x86-64 Linux, a separate launcher installation and an authorized iOS runtime |
| A Windows PC that serves Android to agents | Windows 11 on an x86-64 processor with virtualization turned on, 16 GB of memory, and a WSL 2 distribution with what a Linux machine needs |
| The hub | macOS or Linux. A Mac is not needed |
| The hub's memory | There is no fixed minimum: watch the process on your own load |
| The hub's disk | Room for the builds (up to 500 MiB each unless changed), recordings and run videos kept in its state folder |
| People | A current browser. H.264 with WebCodecs gives the smoothest picture, and software decoding is the fallback |
| Node.js | 22.18 or later, only to build the browser page from source |

`tether-fleet doctor ios` and `tether-fleet doctor android` check a Mac against the second and
third rows. Automated checks run on GitHub's Macs for the Swift packages, the app and the Rust
core's Mac code, and on Linux for the Rust core. See
[New system and Xcode releases](devices.md#new-system-and-xcode-releases) for what is tested.

## Growing a fleet

Add a Mac with `tether hub host add <name>` on the hub and `tether serve --hub` on the Mac (see
[Adding Macs](fleet-macs.md#adding-macs)). Macs connect out, so no port is opened on them. Each
Mac has its own [load limit](fleet-sessions.md#when-a-mac-is-full), starts one device at a time
and shows its history on the fleet page. To take a Mac out of agent work for maintenance, run
`tether hub host drain-agents <name>`, and `resume-agents` afterwards. `host remove` disconnects
it for good.

Macs serve the full device page. A Linux machine with KVM can
[serve Android emulators to agents](fleet-disposable-workers.md#workers-on-a-linux-machine), each
for one lease, and a Windows PC does the same [inside WSL 2](fleet-disposable-workers.md#a-windows-pc).
Both [join with one command](fleet-disposable-workers.md#join-with-one-command). When the worker and its pool allow live screens, a member can also [open a reserved emulator in the dashboard](fleet-device-control.md#open-an-android-emulator-in-the-dashboard).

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
