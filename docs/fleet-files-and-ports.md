# Files and ports of a held device

An agent that holds a virtual device through a Fleet hub can use files and ports for the length of
that hold. What it can do inside the device, such as reading logs or running a command in an emulator,
is in [Work inside the held device](fleet-device-control.md#work-inside-the-held-device).

- **Files.** Keep files on the Mac that runs the device: put a file or a folder there, copy it into
  an app's data folder, pull an app file back, add a photo or video to the device, or install an app
  from it.
- **Ports.** Connect `localhost` ports of the device with the agent's own machine: apps on the
  device reach a development server there, and programs there reach a server on the device.

Both belong to the hold. When it ends for any reason, the Mac stops every transfer and connection,
closes the ports, deletes the files and only then lets the next person or agent who comes through
the hub have the device. Both are for simulators and Android emulators; a physical device is
refused.

When someone at the Mac takes the device over, its ports stay open until that cleanup is done:
normally less than 3 seconds, and up to about 23 when an emulator does not answer.

Files and ports are off until three people turn them on, each on its own:

1. **The Mac's owner** starts the Mac with `--fleet-agent-files`, `--fleet-agent-ports` or both next
   to `--fleet-agent-access`: `tether serve --hub <origin> --fleet-agent-access --fleet-agent-files
   --fleet-agent-ports`, or the same flags on `tether hub serve --join`. In the Mac app, **Allow
   Files for Held Devices** and **Allow Ports of Held Devices** are below the Fleet agent switch in
   the remote settings while agents are allowed. Like that switch they are not remembered, and
   changing one joins the hub again, which ends the holds of that Mac.
2. **The hub's operator** decides per pool. Without `device-pools.json`, or for a pool row without
   `allow`, a device offers what its Mac offers. A row with `"allow": []` offers nothing, and
   `"allow": ["files"]` offers files only, so a pool with a list has to name `"ports"` as well, and
   `"commands"` for [commands in an emulator](fleet-device-control.md#run-a-command-in-an-emulator). See
   [Restrict device control by pool](fleet-device-control.md#restrict-device-control-by-pool).
3. **The agent's operator** runs Fleet MCP with `--allow-files <folder>`, `--allow-ports` or both
   next to `--allow-devices`: `tether mcp fleet https://hub.example.com --allow-devices
   --allow-files ./device-files --allow-ports`. The folder must exist, and every local path the
   agent names stays inside it. `tether-fleet device connect` takes the same two options for a hold
   from the [shell](fleet-cli.md#files-and-ports-from-the-shell).

The device list shows what each device offers in `capabilities` (`files`, `ports`). The hub computes
it from the Mac's offer and the pool, never from what the Mac's device row claims.

## The `device_files` tool

With `--allow-files`, Fleet MCP offers `device_files` for the device the agent holds. Each call
takes an `action`:

| Action | What it does |
| --- | --- |
| `list` | The entries of this hold, with their kind and size, and the bytes they use. |
| `put` | Copies `path` (a file or a folder in the `--allow-files` folder) to the entry `name`. `replace` overwrites an entry. |
| `get` | Copies the entry `name` to `path` in the `--allow-files` folder. `offset` and `length` read part of a file. |
| `delete` | Deletes the entry `name`. |
| `push_app` | Copies the file entry `name` into the data folder of the app `app`, at `path`. A file it replaces in the app is not kept anywhere. |
| `pull_app` | Copies the file at `path` in the data folder of the app `app` to the entry `name`. |
| `add_media` | Adds the file entry `name` to the device's photos. |
| `install` | Installs the entry `name` (an `.app` folder for a simulator, an `.apk` for an emulator). Like every install it needs approval at the Mac or the Mac's `--allow`. |

Entry names are 1 to 128 letters, digits, spaces and `. _ + @ -`, without folders, and do not start
with `.` or `-`. `app` is a plain bundle identifier or package name, such as
`com.example.lakeside`, and `path` holds no control characters and none that change the direction of
text, so that the question at the Mac reads as it was asked.

`push_app` asks the person at the Mac, as `write_app_file` does for any agent, and the question
names the entry, never its folder on the Mac. A Mac that runs with `--allow write_app_file` lets
it through without asking. `pull_app` and `add_media` ask nothing. Each of them
runs one call on the held device and nothing else: the agent cannot reach any other tool, device or
file of the Mac through them. On an Android emulator, `push_app`, `pull_app` and `add_media` copy at
most 64 MiB.

While the device works on `push_app`, `pull_app`, `add_media` or `install`, the Mac says so every
10 seconds, and Fleet MCP waits up to 30 minutes for the outcome. `push_app`, `add_media` and
`install` are refused while a flow capture is open, before anything is sent, since they change the
device under the capture; an install through files also ends the connection's record of the
installed build, so a flow checks it again.

The tool never repeats a call. When a call ends without an answer, for example because the hold
ended, the connection was lost or the agent cancelled the call, the outcome is unknown: call `list`
and check the device before trying again. A `list` or `get` changes nothing, says so, and can be
asked again. A cancelled call keeps the hold, except while Fleet MCP was still asking the hub for a
channel, which ends it.

## The `device_ports` tool

With `--allow-ports`, Fleet MCP offers `device_ports` for the device the agent holds. Each call
takes an `action`:

| Action | What it does |
| --- | --- |
| `reverse` | Leads the device's `localhost:devicePort` to `localhost:localPort` on the agent's machine, for the apps of the device. Without `localPort` it is the same number. |
| `forward` | Leads `localhost:localPort` on the agent's machine to `localhost:devicePort` on the device. Without `localPort` a free port is chosen; the answer says which. |
| `list` | The rules of this hold, whether each is open, and why one ended or why its last connection went nowhere. |
| `close` | Ends the rule of `devicePort` in the `direction` given (`reverse` or `forward`), with its connections. |

A device port is 1024 to 65535. On the agent's machine Tether only listens on and connects to
`127.0.0.1` and `::1`, never another address. On a Mac, a simulator's port is reached the same way.
Nothing is published on a network.

Rules end with `close`, with the hold, when the connection to the hub is lost, and when the device
ends one, as when it restarts. A rule that ended stays in the list with the reason. None is opened
again by itself: the agent asks again.

What goes through a port does not keep the hold from going idle: a page that reloads by itself would
otherwise hold a device for good. Opening and closing a rule counts, as every other call does.

### Reach a development server from the app

A React Native app asks `localhost:8081` for its code. With Metro running on the agent's machine:

```sh
tether-fleet device connect phone --platform ios --allow-ports --allow-installs
tether-fleet device reverse 8081
tether-fleet device install 42
tether-fleet device launch com.example.lakeside
```

An API the app expects at `localhost:3000` and that runs on port 4000 is
`tether-fleet device reverse 3000:4000`. The app must use `localhost` or `127.0.0.1`: a rule changes
nothing for any other address. Open the rule before the app starts, and note that an iOS app needs
App Transport Security to allow plain HTTP to `localhost`, as with a server on the Mac itself.

### Reach a server on the device

An app that serves its own debugging page on port 9000:

```sh
tether-fleet device forward 9000:9000
curl http://localhost:9000/
```

The connection is refused by the device while nothing there listens on the port. On the agent's side
that looks like a server that closes at once, and `tether-fleet device ports` says why.

### Two devices with the same port

Each emulator has its own `localhost`, so many holds can reverse port 8081 at once. The simulators
of one Mac share the Mac's. Two holds on one Mac can still reverse the same port, and each app
reaches its own agent, because Tether asks for every connection which simulator it came from. Only
one program can have a port there, though: when something else on the Mac listens on it, another
Tether process included, `reverse` answers `port_in_use`, and says nothing about what it is. On a
simulator it answers the same for the ports that adb, the Android emulators and Tether itself use on
a Mac, also while they are free, so that a rule never keeps one of them from starting.

## Limits

| Limit | Value |
| --- | --- |
| Port rules per hold, both directions together | 8 |
| Connections all rules of a hold carry at once | 64, apart from the transfers of files. One more is closed at once |
| A connection without traffic | has no time limit |
| One entry (a file, or a folder with everything in it) | 2 GiB |
| All entries of one hold | 4 GiB |
| Entries per hold | 200 |
| Files, folders and links in one folder entry | 20,000 |
| Free space the Mac keeps | 4 GiB, or the Mac's [`free-disk`](fleet-sessions.md#when-the-disk-fills); a write, a `push_app` or an `add_media` that would leave less is refused. For a folder the Mac counts a full disk block per file it may hold |
| Bytes one hold copies to its device with `push_app` and `add_media` | 8 GiB; a copy that was declined or never started does not count |
| A transfer that receives nothing | ends after 30 seconds |
| One operation on the device (`push_app`, `pull_app`, `add_media`, `install`) | Fleet MCP waits 30 minutes |
| The install itself, once approved | 5 minutes on a simulator, 3 minutes on an emulator |
| A copy into or out of an Android app, or into an emulator's photos | 64 MiB |
| An `.apk` to install | 512 MiB |
| Transfers at once | 128 |
| Channels per hold | one at a time; a new one once the last one ended |

All holds of one Tether share one count of the free space they were promised. Two Tether processes
on one Mac, such as the app and `tether serve`, do not know of each other's transfers, so together
they can leave less than that.

A folder may hold links only when they point inside the folder. Anything else, a device file or a
link that climbs out, refuses the whole folder.

The bytes of a file transfer count as activity for the hold's idle limit, 300 seconds unless the
hub's `lease-idle` changes it, on the Mac, which tells the hub so. The bytes of a port rule do not,
and neither does an open channel with nothing moving. The pool's
`max_lease_seconds`, the token's expiry, revocation and the hub's shutdown end the hold as before,
and the files with it.

## How it works

The agent asks the hub for a channel on the connection that holds the device. The hub answers with
a key that only this token can use, once, and keeps only its hash. The agent then opens a WebSocket
at `/api/v1/lease/channel` with its token and the key in the `tether-lease-key` header. The hub asks
the Mac to open a circuit for it and joins the two. TLS ends at the hub, which forwards the bytes
without reading or keeping them; they are not encrypted from end to end. Inside, each transfer is
a separate stream, and every file ends with a SHA-256 checksum the receiver compares before it
keeps the file.

For a port, the Mac opens a stream to the agent for each connection an app makes to a reversed one,
and the agent opens one to the Mac for each connection to a forwarded one.

- **On a simulator,** apps share the Mac's loopback interface with every other program there. For a
  reversed port Tether listens on `127.0.0.1` and `::1` of the Mac and asks macOS which process has
  the other end of each connection. One that does not belong to a simulator with a rule for that
  port is closed before a byte of it is read. For a forwarded port it connects only when a process
  of the held simulator listens, and asks again once connected, before a byte goes through: a port
  that changed hands in between is closed. A process counts as the simulator's when macOS lists it
  below that simulator's own `launchd_sim`, run by the same user.
- **On an Android emulator,** Tether opens a connection of its own to the emulator's adb daemon for
  each hold and keeps its rules there. The daemon drops them when that connection closes, also when
  Tether ends without cleaning up. The Mac's adb server, and the rules other tools have there, are
  not involved. A `forward` rule never leads to the adb daemon itself, which would give a shell:
  Tether refuses port 5555 and every port the daemon's own settings name, when the rule is opened
  and again for each connection, and refuses any port while the emulator does not tell them.

On the Mac the files of each hold live in a folder of their own, readable only by the macOS user
that runs Tether, under `Fleet/Lease Files` in that user's Tether folder. The Mac runs one operation
on the device at a time for each hold. A build that the hub sends, with `install_app` or
`restart_with_build`, is such an operation too, though it does not come through the channel. An
operation still running on the device when the hold ends is cancelled, and Tether waits up to 3
seconds for it to stop.

A device is kept from the next person or agent who comes through the hub, and reported as
unavailable, in these cases:

- **The operation did not stop in time.** The device comes back by itself once the operation has
  ended and the hold's files are deleted.
- **The files cannot be deleted.** Tether tries five more times over about 80 seconds, and again
  each time it starts. The device comes back once they are deleted.
- **The device does not confirm that the ports of the hold are closed.** Tether tries again for
  about 80 seconds, and the device comes back once it works. After that it comes back once it was
  shut down.
- **Nothing says that an install or an import into the photos is over.** The Mac's tools hand both
  to a service of the system, which may go on after the tool stopped. After a cancelled one the
  device comes back after as long as the operation may take, 5 minutes at most, or once the device
  was shut down. After one that met its own time limit it comes back once it was shut down.
- **Nothing says that a `restart_with_build` is over.** The restart shuts the device down itself and
  then starts it, so a device that is off may be about to start. After a cancelled one the device
  comes back after 5 minutes at most, and shutting it down does not help. After one that met its
  time limit it comes back once it ran again and was then shut down.

This also holds when Tether ends without cleaning up, for example in a crash. Beside each hold's
folder Tether keeps small marker files, named after a digest of the device's identifier, for the
hold and for an operation under way. A Tether that starts again deletes what ended runs left and
reads the markers of what it could not delete, or of an operation whose time has not passed. A Tether
that is stopped normally first waits up to 6 seconds for its holds to be cleaned up.

Every Mac that lets agents hold devices does this, with `tether serve` or in the Mac app, also
without `--fleet-agent-files`: the builds the hub sends are the same there. A Mac that cannot write
in its Tether folder refuses new holds.

Only the hub's side of the Mac knows about this. Someone paired directly with the Mac, or an agent
on the Mac itself, can use such a device meanwhile.

A channel asked for right after the last one closed waits up to 8 seconds for an operation the
last one started to end.

Older hubs and Macs keep working without either: an older hub forwards the request to the
Mac, which answers that the hub needs an update, and a Mac without `--fleet-agent-files` or
`--fleet-agent-ports` is reported as not offering files or ports.

## When something is refused

| What the agent sees | Why | What to do |
| --- | --- | --- |
| "The Mac holding this device offers neither files nor ports. …" | The Mac runs without `--fleet-agent-files` and `--fleet-agent-ports`, or an older version. For a command: the device is a simulator or stays on its Mac, or the Mac has an older version. | Ask its owner to add the flag. Run commands on [an emulator that is deleted with its hold](fleet-device-control.md#run-a-command-in-an-emulator). |
| "The Linux machine holding this device offers no files, ports or commands. …" | A [Linux worker](fleet-configuration.md#an-android-worker-without-a-mac) has the device. | Use an emulator on a Mac. |
| "The hub's operator does not allow files, ports or commands on these devices. …" | The pool's `allow` list names none of them. | Ask the operator to add `"files"`, `"ports"` or `"commands"`. |
| "This hold does not allow files. …", "This hold does not allow ports. …" (`not_allowed`) | The Mac or the pool allows only the other one. | Ask the Mac's owner or the hub's operator. |
| "This hold does not allow commands. …" (`not_allowed`) | The device is a simulator or stays on its Mac, the pool's list leaves `"commands"` out, or the Mac has an older version. | Connect with `--platform android --capabilities single_use`, or ask the hub's operator. |
| "Interactive terminals are not offered. …" (`no_terminal`) | `device shell` or `run_in_guest` without a command. | Name one command with its arguments. |
| `command_timed_out` | The command ran longer than its limit and was ended. | Give it more time, up to 600 seconds. |
| `command_lost` | The emulator ended the connection first, as when a command restarts it. | Check the device before you run the command again. |
| `command_unsure` | The command was cut off and the emulator did not confirm that it ended. | It may run until the hold ends. Release the device if that matters. |
| `input_too_large` | A command reads at most 8 MiB. | Send a file through an app, or in parts. |
| `only_disposable` | The emulator stays on its Mac after the hold, and nothing could undo what a command changes. Nothing was run. | Connect with `--platform android --capabilities single_use`, or use the typed steps. |
| `insufficient_disk` | The Mac has less free space than its `free-disk`. The command was not run. | Ask the Mac's owner to free space. |
| "Files and ports are not available on a lab phone.", or `unsupported` | The device is a physical one. | Use a simulator or an emulator. |
| "This hub cannot open files or ports of a held device. …" | The hub is older than the Mac. | Update the hub. |
| "This channel key is not valid for this token, or its hold ended. …" | The key was used, belongs to another token, or the hold ended. | Ask for a channel again while holding the device. |
| "This hold has a channel open. …" | A channel is still open for this hold. | Use it, or close it first. |
| `lease_full`, `too_large`, `too_many_entries` | A limit above. | Delete entries, or send less. |
| `volume_full` | The Mac is short of space. | Ask the Mac's owner to free space. |
| "One hold copies at most 8 GiB to its device. …" (`copy_limit`) | `push_app` and `add_media` of this hold copied that much. | Release the device and take it again. |
| `port_in_use` | `reverse`: another program on the Mac, or on the emulator, listens on that port, or it is one that adb, the Android emulators or Tether use on a Mac. | Choose another device port. |
| "This port belongs to the emulator's adb, …" (`adb_port`) | `forward`: the emulator's adb daemon has this port, 5555 unless it was changed. | Choose the port of an app or service. |
| "Port … is in use on this computer. …" (`local_port_in_use`) | `forward`: a program on the agent's machine listens on `localPort`. | Choose another, or `0` for a free one. |
| "The hold on this device ended, and every port rule with it. …" (`hold_ended`) | A port command or `device_ports` came after the hold ended. The answer says why, as far as the hub does; `tether-fleet` exits with status 8. | Hold a device again, then ask for the rules again. |
| `rule_exists`, `too_many_rules` | The hold has a rule for this port in this direction, or eight rules. | Close one first. |
| `no_rule` | `close` named a port without a rule. | Look at `list`. |
| `nothing_listening` (in the rule's note) | `forward`: no process of the device listens on the port. | Start the app or service that does. |
| "Nothing on this computer listens on localhost:…." (in the rule's note) | `reverse`: the agent's machine has no server on `localPort`. | Start it; the rule stays open. |
| `rule_ended` (in the rule's note) | The device ended the rule, as when it restarts. | Ask for the rule again. |
| "The channel to the Mac ended, …" | The connection to the hub or the Mac was lost, and the rules with it. | Ask for each rule again; a held device is still held. |
| `stalled`, `checksum_mismatch` | The transfer stopped or arrived damaged. | Send it again. |
| `bad_archive` | The folder holds a link that climbs out, or a device file. | Send only files, folders and links inside. |
| `needs_approval`, `declined` | Nobody was there to approve the install, `push_app` or first command at the Mac, nobody answered in time, or it was declined. | Ask the Mac's owner. |
| `no_app_file` | `pull_app` found no file at that path in the app. | Check the path with the app's files. |
| `not_a_file` | A file is needed and you named a folder: `push_app` or `add_media` of a folder entry, `get` of a part of a folder, or a `push_app` or `pull_app` path where the app has a folder. | Name the file inside it. |
| `not_a_folder` | A folder is needed and you named a file: an `.app` entry for `install` on a simulator that is a file, or a `push_app` or `pull_app` path that goes through a file of the app. | Name the folder, or correct the path. |
| `unknown_app` | `push_app` or `pull_app` named an app that the Mac's list of installed apps does not have. When the Mac cannot read that list, the answer is `device_failed`. | Install the app, or check its identifier in the app list (`device_app`, action `list`). |
| `device_limit` | On an Android emulator, the file is larger than 64 MiB, or the `.apk` larger than 512 MiB. | Send a smaller file. |
| "The channel ended before the Mac answered. Nothing was changed; ask again." | A `list` or `get` lost its channel. | Call it again. |
| "End capture before changing the device through its files. …" | A flow capture is open. | End the capture first. |
| "Another operation runs on the device. Try again when it ends." (`busy`) | An install, `restart_with_build`, `push_app`, `pull_app` or `add_media` of this hold is still running. | Wait for its answer, then call again. |
| "The Mac did not open the channel. An operation of this hold may still be running on the device; …" | The last channel's operation did not end within 8 seconds, or the Mac did not answer. | Try again once that operation ended. |
| "The hub did not open the channel in time. Try again." | The hub took the connection and did not answer within 20 seconds. | Try again; check the hub if it stays. |
| "The folder could not be put in place …, and the folder it was to replace could not be put back …" | A `get` with `replace` failed at the last step and could not restore the old folder. | The old folder is in the place the message names, on your machine. Move it back. |
| "An operation of the last hold is still running on this device. It comes back when the operation ends." | The last holder's operation did not stop when the hold ended. | Wait; the device comes back by itself. |
| "An operation of the last hold may still be running on this device. …" | An install or an import into the photos was cancelled, or Tether ended while an operation ran. | Wait a few minutes, or have the device shut down. |
| "An operation of the last hold did not end in time and may still be running on this device. …" | An install or an import into the photos met its time limit. | Have the device shut down. |
| "Tether could not make sure that the ports of the last hold on this device are closed. …" | The device did not confirm it. | Wait a minute, then have the device shut down. |
| "Tether could not delete the files of the last hold on this device. …" | The Mac could not clean up, after several tries. | Restart Tether on that Mac to try again. If it stays, its owner deletes `Fleet/Lease Files` while Tether is not running. |

## What this does not isolate

Apps in every simulator on a Mac run as the same macOS user as Tether. An app that an earlier or
an adjacent job installed could read files of that user, these included, while they exist. Other
clients cannot reach them through the hub or Tether. For a clean Mac account per job, use
[single-use workers](fleet-disposable-workers.md#disposable-workers).

A port rule is a private way to one device. It is not a public address, and a hub has none for it.
What it does not protect:

- **The agent's machine.** While a `forward` rule is open, its port on `localhost` is open to every
  program and every user of that machine, as with any server on `localhost`. Tether cannot tell them
  apart. A web page open in a browser there can also send requests to it. Do not open one on a
  machine you share with people who may not use the device.
- **The server behind a `reverse` rule.** Every app on the held device can reach it, not only the
  one under test. Reverse a port only to a server meant for that.
- **What an app can reach anyway.** An app in a simulator can connect to anything that listens on
  the Mac's own `localhost`, and an app in an emulator that a person started reaches the same at
  `10.0.2.2`, the adb ports of the Mac's other emulators included. Rules neither open nor close
  this, and the [offline filter](simulator-network.md) lets loopback traffic through. Keep nothing
  on that Mac's `localhost` that a leased app must not reach. From a disposable emulator only ports
  53 and 8081 can be reached there; see
  [What a leased app can reach](fleet-configuration.md#what-a-leased-app-can-reach).
- **adb on an emulator that asks for no key.** An emulator image can let in anyone who reaches its
  adb daemon. A rule does not lead there, but an app the agent installed can listen on a port of its
  own and pass the connection on to the daemon. On such an emulator, allowing `ports` is no boundary
  against adb and the shell it gives on that device. A disposable emulator's daemon is closed to the
  apps on it.
