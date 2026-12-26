# Simulator sandbox

An app in an iOS simulator is an ordinary process of the macOS user who runs the simulator. It can
read that user's files, start their programs and connect to their `localhost` ports. A
[Fleet worker](../../../docs/fleet-disposable-workers.md#simulators-in-a-sandbox) can keep the
simulators it lends in a sandbox of macOS, which refuses all of that.

- [`TetherSimSandbox.c`](TetherSimSandbox.c) is the library that puts a simulator in its sandbox. Tether
  boots the device with `DYLD_INSERT_LIBRARIES` naming it, so macOS loads it into the device's
  `launchd_sim` before anything else of the device runs. There it applies the profile. `launchd_sim`
  starts every other program of the device, and a sandbox is inherited.
- [`SimulatorSandboxProfile`](../Sources/TetherSimulator/Sandbox/SimulatorSandboxProfile.swift) writes
  the profile: what the device may do, with this device's own folders. Everything it does not name is
  refused.
- [`SimulatorSandbox`](../Sources/TetherSimulator/Sandbox/SimulatorSandbox.swift) compiles the
  profile and keeps it in a folder of Tether that no device may write to. The library uses it only
  when it belongs to the user and nobody else can open it.
- [`SimulatorSandboxCheck`](../Sources/TetherSimulator/Sandbox/SimulatorSandboxCheck.swift) looks at
  the device after every boot, before anyone can use it.

## It has to be checked from outside

macOS says nothing when it cannot load an inserted library: the device boots without a sandbox. So
Tether asks the kernel about every process of the device, found below its `launchd_sim` and by the
device's folder. One process outside, or none at all, ends the boot. A program on the device must
then be refused access to a file on the Mac, undeclared loopback ports over IPv4, IPv6 and an IPv4 address written as IPv6 and a Mac
program. It must also be able to write and read a file of its own. A Fleet worker repeats the list
of processes while the device is on.

## What it rests on

Tether passes the environment to CoreSimulator through a private boot API. The way it passes
`DYLD_INSERT_LIBRARIES`, the function that applies the compiled profile, the compiler and the
profile language can change with macOS or Xcode. A device must pass the check on every boot.

A sandbox is fixed when the device boots, so the `localhost` ports an app may open have to be named
before.

## What Tether does differently for such a device

- Tether copies an app to install or a file of launch settings into a folder the device can
  read and cannot change. The sandboxed simulator does not support importing photos.
- Tether itself is not in the sandbox. Before it reads or writes a file in the device's folder it
  refuses a path with a symbolic link in it, because an app could have put one there.

Which tools work is in the [guide for workers](../../../docs/fleet-disposable-workers.md#simulators-in-a-sandbox),
and what the sandbox does not cover in the [security guide](../../../docs/fleet-security.md).
[`Tools/SimulatorSandbox`](../../../Tools/SimulatorSandbox) tries it with an app that reaches for the
Mac.

## Building

`Scripts/build-sim-sandbox.sh` builds the library for arm64 and x86_64. Tether.app has it in its
Resources, and the standalone packages next to `tether-daemon`. `TETHER_SIM_SANDBOX_LIBRARY` names
another path.
