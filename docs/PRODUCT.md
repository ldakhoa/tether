# What Tether is, and how to decide what it does

This page is for whoever changes Tether, a person or a coding agent. It says who Tether is for and
which rules settle a question when the code allows several answers. What each feature does is in the
[guides](README.md); how the product should look is in [Design](DESIGN.md).

## What it is

Tether is one app for all the devices you develop for: iPhone, iPad and Apple Watch simulators,
Android emulators, and real iPhones, iPads and Android devices. A person sees and controls them in a
Mac app or a browser page. A coding agent uses the same devices through an MCP server and the
`tether` command. [Devices](devices.md) lists what works on which kind of device.

It serves two situations:

- **One developer at a Mac**, who watches an agent work on a device and takes over when needed.
- **A team or its agents on other machines**, who reach devices on Macs elsewhere, through
  [`tether serve`](standalone.md) for one Mac or [Tether Fleet](fleet.md) for many.

## The person stays in charge

An agent works on somebody's device, so these rules come before convenience.

- **Access is off until someone turns it on.** The MCP server, Fleet agents and handing goals to a
  model each start off.
- **Risky actions ask first.** `needs_approval()` in
  [`catalog.rs`](../Core/crates/tether-core/src/tools/catalog.rs) lists them.
- **An action that cannot be undone asks every time.** For a new tool that needs approval, ask: can
  its effect be undone without the person's own backup, or from this Mac? If not, it belongs in
  `erases_data()`: there is no "always" for it, and `--allow all` leaves it out.
- **Letting someone in is its own decision.** Pairing a browser from an agent's call is allowed
  ahead of time only by naming it in `--allow`.
- **No means stop.** After a refusal, an agent does not try another tool or path to the same end.
- **Personal steps go to the person.** Purchases, captchas, biometrics, passcodes and sign-ins
  without a provided account are handed over with `request_user`.

A tool that skips a question it should have asked is a [security problem](../SECURITY.md), not a
rough edge.

## A feature is finished everywhere

- **Mac app and browser page together.** A feature ships in both in the same piece of work.
- **Without the Mac app too.** It works with `tether serve`, on a Mac where the app is not
  installed.
- **As a real command.** It gets a `tether` command with readable options and output. Reaching it
  only through `tether call` is not enough.
- **With what agents read.** The [skill and tool reference](../Core/crates/tether-cli/skill/tether/)
  change with the tools.

Sometimes one of these is impossible, or unsafe. Then the guide says plainly what is missing and
why. Anything else that is missing is a gap to close, not a difference to explain away.

## Correct before fast

An agent acts on what Tether tells it. A missing button or a stale screen sends it the wrong way,
and that costs more than any delay.

- Fix a wrong result before making a right one faster.
- Report what happened, not what was sent: a tap is confirmed by the app's response.
- When something cannot be done, say so and name the next step.
- Publish speed figures with the device, setup and method, as [Benchmarks](benchmarks.md) does.
  Compare only what was measured for every entry, so a table has no empty cells.

## Models come with the person's own agent

Tether never asks for a model vendor's API key. A feature that needs a model runs through the agent
the person already uses and the account it is signed in with, as
[`run_goal`](cli.md#handing-a-goal-to-a-model) does. If screen content leaves
the Mac, the feature is off by default and its guide says what is sent and to whom.

## Tether Fleet

Fleet lets a team share devices on its own Macs, through a hub it runs itself. Macs connect out to
the hub, so nobody has to open a Mac to the network.

- **Simple to start.** One command lends a Mac's devices and one borrows a device by its plain name.
  See [Lend and borrow devices](fleet-lend-and-borrow.md).
- **A request ends in a device or a clear wait.** A free device is given at once. Otherwise one is
  made if the Mac has room, and if it has none, the request waits its turn.
- **Nothing is left behind.** A device made for a booking is deleted when it comes back. A booking
  whose agent has crashed ends by itself.
- **The owner's devices are not part of it.** Lending never lists, changes or deletes the simulators
  and emulators somebody already has. Sharing those is a separate choice.
- **The Mac stays usable.** Memory and disk that are really free decide whether another device
  starts, not only a fixed count.
- **What the hub can do, the dashboard can do.** A new route, setting or command gets a page or a
  control. The exceptions are actions kept on the hub's own computer for safety, and
  [Fleet security](fleet-security.md) names them.
- **One device page.** Opening a Fleet device shows the same browser page as everywhere else. Do not
  build a second one.

The hub also runs on Linux, so `tether-hub` must not depend on `tether-core` or on Apple's
frameworks.

## Settling a question

When two answers both seem right, prefer them in this order:

1. The one that keeps the person's data and control safe.
2. The one that gives a correct result, or an honest failure.
3. The one that works the same in the Mac app, the browser page and the command line.
4. The one with fewer steps for a first-time user.
5. The faster one.

The app and the `tether` command share one version number and one release. Keep public claims no
wider than what [Devices](devices.md) shows today.
