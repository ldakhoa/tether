# Lend and borrow devices

One command lends a Mac's simulators and emulators, one borrows a device by its name, and one gives
it back:

```sh
tether lend
tether borrow "iPhone 17 Pro"
tether return
```

A device is made when somebody asks for it and deleted when it comes back. Your agents, your
scripts and your team each get one of their own, and none of them touches yours. This works on a
single Mac, and the same three commands work for a [fleet](fleet.md) of many.

To share simulators you already have instead, [`tether join`](fleet-macs.md#join-with-one-command)
puts the ones you choose in a fleet.

## Lend a Mac's devices

You need a Mac with `tether` and something to make devices from: an iOS runtime of Xcode, a system
image of Android Studio, or both. Then run this once:

```sh
tether lend
```

It looks at the Mac, shows what it would lend and asks. Nothing is written before you say yes:

```text
This Mac can lend devices to you, your agents and your team:

  iOS 26.3: iPhone 16, iPhone 17 Pro, iPhone Air and 9 more
  iOS 27.1: iPhone 17, iPhone 17 Pro, iPhone Air and 11 more
  Android API 36: Pixel phones, foldables and tablets

Up to 3 devices at once, at most 2 of them Android. This Mac has 16 GB of memory and 10 processor
cores; 6 GB stay for you.
```

After your yes it sets up two services that start when you log in: a [hub](fleet-hub.md) that only
programs on this Mac reach, and [workers](fleet-disposable-workers.md) that make the devices. It
waits until the hub lists them and prints the command that borrows one. From then on
`tether borrow` works on this Mac without a login or a variable.

Good to know:

- **Your own devices stay yours.** Simulators, emulators and phones that you have are never listed,
  lent, changed or deleted.
- **Nothing is downloaded.** [`tether-fleet component install`](fleet-macs.md#on-the-mac) installs
  a system, and so do Xcode and Android Studio. Another version of a platform you lend is offered
  within about a minute. When you add the first Android image or the first iOS runtime, run
  `tether lend` again.
- **The number follows memory and processor.** `--devices 2` sets another. Whatever the number, no
  device is made while the Mac is short of memory or has less than 30 GB of free disk.
- **iPhones need one setting.** While Simulator's **Edit ▸ Automatically Sync Pasteboard** is on, a
  borrower would read what you copy, so iPhones and iPads are left out. Turn it off yourself and run
  `tether lend` again.
- **Borrowers cannot install apps** unless you add `--allow-installs`. An app in an iOS simulator
  runs as you and can read your files, so add it only when you trust everyone who borrows. To test
  your own app with your own agents you need it.
- **An iPhone opens this Mac's local pages.** Safari on a lent iPhone or iPad shows what the Mac
  serves on `localhost`, such as a development server or a tool without a sign-in, and the borrower
  can use it. Lend them only to people who may see that. A lent Android emulator cannot reach it.

Without a terminal, add `--yes`. `--json` prints the result for a program.

### Change it, stop it, remove it

```sh
tether lend --devices 2
tether lend status
tether lend stop
tether lend remove
```

- Running `tether lend` again shows what it would lend now and changes only that. An option you
  leave out goes back to its default. Devices that are held get up to ten minutes to come back
  first.
- `status` says what is held and open, how many requests wait, and why no device can be made now.
- `stop` lets held devices finish and lends nothing until you run `tether lend` again, also after
  the next login.
- `remove` does the same, then deletes the devices, workers and tokens that it made. It deletes the
  hub too if `tether lend` made it and nobody else uses it by then, and says so when it stays.

`tether lend --foreground` runs everything in the terminal until Control-C, without a service.

### Let other people and computers borrow

The hub starts closed: nobody can open it from another computer, and it has no password. To share
it, give it both with [`tether hub init`](fleet-operations.md#set-up-a-hub). Then make a device control
token for each person or CI job, either in the hub's **Settings ▸ Tokens** or here:

```sh
tether hub token create --kind device --name "CI runner" --for dev@example.com --days 90
```

On the other computer, put that token in `TETHER_HUB_API_TOKEN` and save the address once:

```sh
tether-fleet login https://fleet.example.com
tether-fleet borrow "iPhone 17 Pro"
```

### Lend to a hub that runs elsewhere

Each lent device joins the hub as a Mac of its own, so make a Mac's token for each on the hub with
`tether hub host add`. Put them in a private file (`chmod 600`), one on each line:

```sh
tether lend --hub https://fleet.example.com --hub-token-file ~/lend-tokens
```

Everyone whose token may use these Macs on that hub can borrow the devices. To narrow that down, name
the Macs in the hub's [pools](fleet-device-control.md#restrict-device-control-by-pool).

A Linux machine lends Android emulators from
[baselines](fleet-disposable-workers.md#workers-on-a-linux-machine) that you save first, and [a Windows PC](fleet-disposable-workers.md#a-windows-pc) does so inside WSL 2.

## Borrow a device

Ask for "an iPhone 17 Pro on iOS 27.1" and get one that is started, checked and yours alone. Work on
it, then give it back.

```sh
tether borrow "iPhone 17 Pro" --os 27.1
tether-fleet device launch com.example.lakeside
tether return
```

`tether-fleet borrow` and `tether-fleet return` are the same commands. `tether-fleet` comes with
`tether` and also runs on Linux and in CI ([Install](fleet-cli.md#install)).

On a Mac that lends its devices you need nothing else. On another computer you need:

- A hub with a Mac that lends its devices, or one that
  [lets agents use them](fleet-agents.md#1-let-agents-use-a-mac).
- The hub's address, saved once with `tether-fleet login https://fleet.example.com`.
- A [device control token](fleet-agents.md#2-create-a-token) in `TETHER_HUB_API_TOKEN`, or in a
  private file that `TETHER_HUB_API_TOKEN_FILE` names.

## What happens

1. **A free device comes at once.** One that runs is taken before one that has to start.
2. **None is free: a Mac makes one.** That takes from half a minute to several minutes.
3. **Every Mac is full: you wait in line.** The line is first come, first served. When a device
   comes back or a Mac has room, the next request gets it.
4. **You give it back.** A device that was made for you is deleted with everything on it.

While you wait, each change is one line on standard error:

```text
In line, place 2. The Mac runs as many simulators and emulators as it allows.
In line, place 1. The Mac runs as many simulators and emulators as it allows.
Making iPhone 17 Pro, iOS 27.1.
Starting iPhone 17 Pro, iOS 27.1.
```

Control-C leaves the line. So does a client that is gone: a request nobody asks about for a minute
ends, and no device is made for it.

## Say which device

| You write | You get |
| --- | --- |
| `"iPhone 17 Pro"` | That model, not the iPhone 17 Pro Max |
| `iPad` | The only iPad model there is. With several, the answer lists them |
| `"Pixel 9"` | An Android emulator with that profile |
| `--platform ios` or `--platform android` | Any phone of that platform |

| `--os` | Means |
| --- | --- |
| left out | The newest system installed for that device |
| `27.1` | Exactly that version |
| `27` | Any 27 |
| `26.2+` | 26.2 or newer |
| `26-27` | From 26 up to any 27 |
| `16` | Android 16, for an Android device |
| `api35` | The Android system with that API level |

What nobody here can give is refused at once, with what there is instead: the three nearest names
for a model no Mac knows, and the installed systems for a version no Mac has.
`tether-fleet devices list` and `tether-fleet devices catalog` show everything.

Nothing is downloaded for a request unless you say so. With `--allow-download` and one exact version, a
Mac may install a system that no Mac has, if the hub and the Mac's owner
[allow it](fleet-macs.md#for-a-booking):

```sh
tether borrow "iPhone 17 Pro" --os 26.0 --allow-download
```

```text
A Mac installs iOS 26.0, which no Mac here has yet. That can take many minutes, and goes on if you stop waiting.
Making iPhone 17 Pro, iOS 26.0.
```

## How long you have it

The device goes back by itself **15 minutes after your last command**, or sooner where its Mac
allows less. The answer of `borrow` says how long. Each `tether-fleet device` command starts that
time again; asking for the status does not. A script or an agent that crashed therefore keeps
nothing for long.

At the latest it goes back after `--keep-for`, which is the hub's longest hold unless you say less:

```sh
tether borrow "iPhone 17 Pro" --keep-for 30m
```

For a program of your own, let `borrow` run it. The device is yours for as long as the command
runs, and the exit status is the command's own:

```sh
tether borrow "Pixel 9" -- npm run e2e
```

The command finds the hold's name in `TETHER_FLEET_DEVICE`, so `tether-fleet device …` in it acts on
the right device. It does not get your token.

## Several devices

Each hold has a name, made from the device's: `iphone-17-pro`, then `iphone-17-pro-2`. Choose your
own with `--name`:

```sh
tether borrow "iPhone 17 Pro" --name buyer
tether borrow "Pixel 9" --name seller
tether-fleet device tap "Book a cabin" --name buyer
tether return buyer
tether return --all
```

With one device you never need the name.

## In a script

- `--json` prints one object, with `name`, `sessionId`, `endsAtLatest` and `returnCommand`.
- `--shell sh` (or `fish`, `powershell`) prints only variables, for `eval`.
- `--wait 10m` gives up after ten minutes in line, and `--no-wait` takes only what is there or can
  be made now. Both end with exit status 11. Without them the wait has no end.
- `--allow-screenshots`, `--allow-installs` and the other permissions of
  [`device connect`](fleet-cli.md#hold-a-device-from-the-shell) are given here, and cannot be added
  later.

All options are in the [client's guide](fleet-cli.md#borrow-and-return), and its
[exit statuses](fleet-cli.md#exit-statuses) say how each command ends.

## From an agent

Connect the agent once. `tether lend` prints this command and never runs it itself:

```sh
tether-fleet setup agent claude-code --allow-devices --write
```

Other agents are in [Connect an agent](fleet-agents.md#3-connect-an-agent). The agent then borrows
with `connect_device`:

```json
{ "device": "iPhone 17 Pro", "os": "27.1" }
```

When the device takes longer than one call may last, the answer has `held: false`, the place in line
and a `bookingId`. The agent calls again with that `bookingId` and goes on where it was.

## What you never see

- Another person's hold. You see and control only the device you hold.
- The Mac's own devices. `tether lend` lends only what it makes, and a Mac that joined a hub in
  another way lends what its owner offers.
- `adb` and `simctl` of the lending Mac. The commands of `tether-fleet device` do their work on the
  device you hold.
