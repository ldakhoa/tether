# Capacity and single-use workers

Limit how many disposable workers run on a Mac, and run a worker that is used once and then
removed. The workers are part of [device control for agents and CI](fleet-device-control.md).

## Choose a device host

Start with the [host requirements](fleet.md#requirements). Match the app to the offered
platform, target and CPU. A simulator build, an iPhone build and an Android APK serve
different devices. For Android, check `traits.abi` before relying on translated code.

| Host and runtime | Display and control | What the operator provides and keeps |
| --- | --- | --- |
| Apple silicon Mac, macOS 26 or later, iOS or iPadOS simulator | Mac browser sessions and agent control, subject to the host's permissions | Install Xcode and the selected runtime. For a single-use worker, keep the baseline and delete the job's simulator. |
| Apple silicon Mac, Android emulator | Mac browser sessions and agent control | Install the SDK, tools, JDK and an `arm64-v8a` image. Retire the job's virtual device. |
| [Intel Mac](standalone.md#intel-macs), experimental macOS 26 source build | Test the demo and each installed runtime before offering it | Build the standalone host and use `x86_64` simulator slices or Android images. Check disposal on the same machine. |
| [Linux with KVM](#workers-on-a-linux-machine), Intel or AMD x86-64 | Headless Android emulator with software graphics. The holder's live screen and adb each need a separate opt-in. | Give the service account access to KVM and a local SDK with a matching image. Retire each virtual device. |
| [Local Docker on Linux](#android-in-a-container-without-kvm), Android 11 or later | Software display, one-finger input, no leased adb or emulator console | Use a trusted dedicated host, a rootful Linux engine, binder and a local image for the CPU pinned by digest. Remove each container, data volume and network. The kernel is shared. |
| [Windows 11 x86-64](#a-windows-pc) through WSL 2 | The Linux emulator and its controls run inside the distribution | Enable virtualization, systemd and nested KVM. Keep worker data on the Linux file system. WSL 1 and Windows 10 cannot supply this worker. |
| [Experimental iPhone worker](#experimental-single-use-iphone-worker), x86-64 Linux | Portrait screenshots, elements and basic agent input. No paired browser or live screen. | Supply an authorized runtime and schema 1 launcher. Check the created device and its directory are gone before slot reuse. |
| [Dedicated USB lab](fleet-lab-phones.md), agents-only Mac | iOS and iPadOS 17 or later need separate control setup. Android 10 or later needs USB debugging. | Enroll each test phone and grant its pool. Cleanup keeps pre-existing apps, their data and device settings. |

Native Windows hosts and alternative container engines are unsupported. A new host
adapter would need to report installed images, CPU and acceleration, create one
private device per lease, route only the controls it offers and recover interrupted
cleanup. A Windows adapter would also need native service and process supervision.
A container adapter would need local engine, image, network and volume checks.
Before enabling either, test a compatible job and a refused build on a disposable
machine, interrupt one of two workers and prove that its replacement starts clean
while the other job continues. Keep the slot closed when deletion cannot be confirmed.

## One supervisor for a Mac's workers

`tether-fleet worker` keeps a Mac's disposable devices ready. You describe what to keep ready in
one private file; a supervisor starts one `tether serve` worker per device, reads the events each
writes and starts the next device when one is used or retired. Each worker is its own process with
its own private state folder, host token and log, so one stuck device never holds up another. The
single-daemon way in [Limit simultaneous disposable workers](#limit-simultaneous-disposable-workers)
still works and is what the supervisor runs underneath. The supervisor also runs on
[a Linux machine](#workers-on-a-linux-machine), for Android.

[`tether lend`](fleet-lend-and-borrow.md) writes the file below, makes the pool and the tokens and
starts the supervisor as a service, all with one command. Write the file yourself to keep devices
ready, to use baselines, or to choose the models.

### The workers file

Write the file, readable by you alone (`chmod 600`). Name each kind of device by its
[baseline](#save-a-versioned-baseline); you save the baselines right after `setup` has made the pool
they live in, and can then add each digest to the file:

```json
{
  "version": 1,
  "hub": "https://fleet.example.com",
  "pool": "/Users/someone/FleetWorkers/pool",
  "state": "/Users/someone/FleetWorkers/state",
  "tokens": "/Users/someone/FleetWorkers/tokens",
  "limits": { "total": 3, "ios": 3, "android": 2 },
  "targets": [
    { "baseline": "phone@1#<digest>", "ready": 2, "started": 1 },
    { "baseline": "pixel@1#<digest>", "ready": 1, "started": "learn", "most": 1 }
  ]
}
```

- `ready` is how many unused devices of a baseline to keep. A device a lease holds does not count:
  when one is taken, the supervisor makes another. It first gives every target `ready` devices,
  held or not, and only then, within the limits, refills targets until each has `ready` free ones,
  so one busy baseline cannot take every slot from the others.
- `started` is how many of the free devices to boot ahead (the rest are created but boot when a
  lease asks). `"learn"` with `most` lets the supervisor choose, as described in
  [Learned started counts](#learned-started-counts); a learned count includes held devices.
- Pin each baseline with its digest (`tether-fleet baseline show` prints it): a pinned recipe that
  changed refuses to start. `check` warns about an unpinned one.
- The tokens folder holds one host token per slot, in files named `1`, `2` and so on up to `total`,
  each `chmod 600`. Create each with `tether hub host add` on the hub. A worker gets its token in
  its environment, never in its arguments.
- A target can name a kind of device instead of a baseline:
  `{ "platform": "ios", "model": "iPhone 17", "os": "27.0", "ready": 1 }`, or for Android a device
  profile and an API level, such as `"model": "pixel-9", "os": "36"`. `setup` and `run` then make a
  recipe for it from the newest installed runtime or system image that fits, named like
  `auto-iphone-17-27-0@1`, and a new version of it once a newer one is installed. The supervisor
  looks when it starts and when the file changes. Nothing is downloaded: with nothing installed that
  fits, the file is refused.

- A target can keep slots open for devices that do not exist yet, with `create` in place of a
  baseline. See [Slots that make a device on demand](#slots-that-make-a-device-on-demand).
- A target of simulators can run them [in a sandbox](#simulators-in-a-sandbox) of macOS with
  `"sandbox": true`.
- One target can say `"learn_kinds"`: the supervisor then keeps a device of a kind that bookings asked
  for and nobody offered. See [Kinds learned from bookings](#kinds-learned-from-bookings).

Every field, with its default and range, is in the
[configuration reference](fleet-configuration.md#the-workers-file). The file is refused when it is
not private, larger than 64 KiB, or holds a field the supervisor does not know.

### Slots that make a device on demand

A baseline keeps one kind of device ready. To offer many kinds without keeping each of them, name
what may be made and how many at once:

```json
{
  "create": { "platform": "ios", "models": ["apple/iphone-17*"], "os": ["26.*"] },
  "slots": 1
}
```

- `platform` is `ios`, `android` or [`any`](#slots-for-either-platform). `models` are normalised
  model keys, as `tether-fleet devices catalog` prints them, and `os` are system versions (`16` for
  Android 16, not its API level). A `*` stands for any text. Each list has 1 to 32 patterns.
- The Mac offers only what these rules allow **and** what is installed: a model together with a
  runtime or system image it runs. The slot downloads nothing; a system can only be
  [installed for a booking](fleet-macs.md#for-a-booking) by the Tether on the same Mac. The hub is
  told the result, which is the [catalog](fleet-cli.md#see-what-could-be-made), and the Mac holds
  every request to its own rules again, so a hub cannot have anything else made.
- `slots` is how many such workers there are, waiting and in use together. Each starts without a
  device, joins the hub and is shown as `open`. It makes one device for one booking, deletes it
  afterwards and ends; the supervisor then opens the slot again.
- An open slot counts against `total`, `ios` or `android`, the memory estimate and the pool like a
  device, so a booking never finds the place gone. Before it makes the device, the worker checks
  the free disk space, the memory pressure and a drain of the pool again. If one of them stands in
  the way it makes nothing: the hub hears why, and the slot stays open for the next request. If one
  of them changes only after the worker began, the worker ends and the supervisor opens the slot
  again once the Mac has room. A request that came from
  [`borrow`](fleet-lend-and-borrow.md) goes back to its place in line then, and another Mac may take
  it.
- A device made this way has the hardware its profile names. To set the cores or the memory of an
  Android device, save a baseline.
- Without a target like this a Mac makes nothing on request. `ready`, `started` and `most` do not
  go with `create`, and the workers must run on a Mac with the `tether` command: a
  [Linux machine](#workers-on-a-linux-machine) keeps baselines only.

`check` warns when nothing installed fits the rules of an iOS target. When you change the rules,
the supervisor gives back the slots that wait with the old ones and opens new ones.

#### Slots for either platform

With `"platform": "any"` a slot serves both: it decides which device it makes when a booking asks.
A Mac with room for three devices then lends three iPhones, or an iPhone and two emulators, without
a setting for the mix. `tether lend` uses such slots.

```json
{
  "limits": { "total": 3, "ios": 3, "android": 2 },
  "targets": [
    { "create": { "platform": "any", "models": ["*"], "os": ["*"] }, "slots": 3 }
  ]
}
```

- `limits.ios` and `limits.android` are at least 1 and together no less than `total`. Neither
  platform ever has more devices than its limit: `setup` marks as many of the pool's slots for iOS
  alone as `total` is above `android`, and the reverse. Workers fill such places first, so the ones
  for either platform stay free as long as possible.
- The hub hears when the pool has no place left for one of the two platforms. A request for that one
  waits, and the requests behind it for the other platform are served meanwhile. When both have a
  place, the request that came first goes first.
- A slot that waits counts as the smaller of the two memory estimates, and as its device from the
  moment it takes a place in the pool.
- Every slot follows the rules for simulators, so the Mac needs Xcode, and Simulator must not share
  the Mac's clipboard.

### Defaults for a Mac with 16 GB

The defaults keep 6 GB (`reserve_gb`) for macOS, the supervisor and the hub link, and count 3 GB
for each iOS simulator (`ios_gb`) and 4 GB for each Android emulator (`android_gb`). On 16 GB that
leaves 10 GB: three simulators (9 GB) or two emulators (8 GB), hence `total` 3, `ios` 3 and
`android` 2. `boots` is 1, because booting is what loads the CPU, and filling stops below 30 GB of
free disk (`free_disk_gb`). Raise them on a larger Mac.

The memory figures are estimates you set, not measurements and not reservations: the supervisor
adds them up and never starts a device that would take the sum past this Mac's memory. What it
measures is macOS memory pressure and free disk space.

### Set up, check and run

```sh
tether-fleet worker setup ~/FleetWorkers/workers.json
tether-fleet baseline create ~/FleetWorkers/pool phone@1 \
  --ios com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-26-3
tether-fleet baseline create ~/FleetWorkers/pool pixel@1 \
  --android phone@system-images/android-35/google_apis/arm64-v8a/
tether-fleet worker check ~/FleetWorkers/workers.json
tether-fleet worker run ~/FleetWorkers/workers.json
```

`setup` creates the private pool with its numbered slots, the boot limit and the state folders.
It never removes anything or changes the restrictions of a slot that exists, so it is safe to
repeat; slots it creates last become on-demand slots when `on_demand`, `on_demand_ios` or
`on_demand_android` is set, the last two for that platform only. It does not need
the baselines yet, but they need it: a baseline is saved in a pool that has slots. `check` reads
the file, the pool, the tokens and the baselines, prints the worker command it would run and
starts nothing.

`run` stays in the foreground and logs to standard error (`--json` for one JSON event per line).
One supervisor runs per pool: a second refuses to start. The supervisor runs on the machine that
hosts the devices. `check` and `run` name slots above a
lowered `total` whose records say something is still there: nobody follows or counts them until
`total` is raised again or `worker recover` frees them.

### Run it at login

Run the supervisor from a LaunchAgent like the one in
[Start at login](fleet-operations.md#start-at-login), with `ProgramArguments` set to the `run`
command and these changes:

```xml
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>ExitTimeOut</key>
  <integer>960</integer>
```

launchd stops a job with SIGTERM and kills it once `ExitTimeOut` has passed, 20 seconds unless the
plist says otherwise. A drain takes up to `drain_grace` plus five minutes, so set `ExitTimeOut` a
minute above that, in seconds: 960 for the default `drain_grace` of 10 minutes. A killed supervisor
leaves its workers running and the next one follows them, but a drain cut short ends no lease.
`SuccessfulExit` false restarts the supervisor after a crash or an unfinished drain (status 13) and
not after a drain that ended cleanly.

To stop it for good, unload the agent; launchd sends SIGTERM, waits for the drain and does not
start it again until the next login. Remove the plist, or disable the label, to keep it from
starting at login:

```sh
launchctl bootout gui/$(id -u)/com.example.tether-workers
launchctl disable gui/$(id -u)/com.example.tether-workers
```

A disabled label refuses to load. Run `launchctl enable` with the same label before you
bootstrap the agent again.

### Simulators in a sandbox

An app in a simulator is a process of the Mac's user, and reaches [what that user
reaches](fleet-security.md#what-an-installed-build-can-reach). A target can keep its simulators in a
sandbox of macOS instead:

```json
{ "baseline": "phone@1#<digest>", "ready": 1, "sandbox": true }
{ "baseline": "tablet@1#<digest>", "ready": 1, "sandbox": { "ports": [8081, "3000-3010"] } }
```

Apps on such a device use the device's own files, the local network and the internet. The user's
files, the Mac's programs, other processes, other simulators' data and the ports of the Mac's
`localhost` are refused. What stays open is in the
[security guide](fleet-security.md#simulators-in-a-sandbox): read it before you rely on the sandbox.
It is a second layer and does not replace an account or a Mac of its own.

- It is off unless the target asks for it, and goes with a baseline, a kind and a `create` target
  for `ios` or `any`. With `any` it covers the simulators the slot makes, not the emulators. An
  Android target is refused, and so is the `learn_kinds` target: the devices of learned kinds are not
  in a sandbox.
- `ports` names the ports of the Mac's `localhost` that apps may open, at most 32 ports and ranges
  from 1024 on and 1024 ports together. They are fixed when the device boots. **Name `8081` for
  Metro**, and every port that a holder's [`reverse` rule](fleet-files-and-ports.md#allow-only-some-ports)
  is to use: another one is refused with `port_not_allowed`. A `forward` rule needs nothing here.
  Every app on the simulator can reach whatever listens on a named port. Check each range and
  leave out the hub, worker, adb server and emulator control ports. To let holders set port rules, include
  `"ports"` in `limits.offer` in the workers file or start the worker with `--fleet-agent-ports`.
  The Mac and the pool can restrict those ports further.
- `--fleet-simulator-sandbox` and `--fleet-simulator-sandbox-ports 8081,3000-3010` do the same for a
  worker you start by hand with `--fleet-simulator` or `--fleet-create`.
- Use `--capabilities sandboxed` to require a sandbox. For a simulator that is off, starting,
  stopping or still to be created, this means the worker requires the check before use.
  The worker reports `booting` until the check and any saved app registration finish.
  A simulator reported as `booted` has the capability only after passing the check for this boot.

For an approved install from the hub, the Mac unpacks the simulator build into a private
folder. The simulator can read the app there but cannot change it. The Mac removes the copy
after the install, including when installation fails. Use a simulator build with one app
and no links inside its bundle.

The worker turns on application accessibility in the disposable simulator before it boots.
This lets the home screen answer the first accessibility request. For a saved device the
worker changes only the copy it created for the booking.

**A simulator that is not in its sandbox is never offered.** macOS starts it without a sandbox, and
without a word, when Tether's library cannot be loaded. So after every boot the Mac asks the kernel
about each process of the device. A program on the device then tries to read a file, connect to
undeclared loopback ports (over IPv4, over IPv6 and with an IPv4 address written as IPv6) and start
a program on the Mac. If any of these actions succeeds or a process is outside the sandbox, the worker shuts the device down and exits.
Every ten seconds the worker checks the processes again. If any process is outside the sandbox,
the worker takes the device out of service and shuts it down.

`worker status` gives the reason for the target and the slot. The supervisor logs
`sandbox_failed`. The hub's [attention list](fleet-api.md#get-apioperationsattention) shows
`simulator.sandbox-failed` once a [connected worker](#what-the-hub-learns-from-the-supervisor)
delivers the report. If no worker can connect, check `worker status` on the Mac.
A pool warning clears when any slot for that target reports a pass.
The supervisor uses the order of reports. A worker can report a failed boot after shutting down
the simulator, so a pass reported during that shutdown does not clear the later warning.
A warning from a worker itself clears when that worker reports a pass. Both expire after a day.
Run `worker check` or [`doctor workers`](fleet-cli.md#compare-a-worker-pool-with-its-records)
to check for the library and the profile compiler before starting the pool. With `worker run`,
the supervisor starts the worker. If either requirement is missing, the worker stops before
making a device. The supervisor waits before trying again and stops the target after three
[failed starts](#what-the-supervisor-does). This also applies to a sandboxed `any` worker,
even when the request is for Android.

| `problem` | What it says | What to do |
| --- | --- | --- |
| `sandbox_library_missing` | `TetherSimSandbox.dylib` is not next to Tether's programs | Install Tether again |
| `sandbox_no_compiler` | This macOS does not take the profile | Update Tether, or leave the sandbox out |
| `sandbox_too_many_ports` | More than 1024 ports together | Name fewer |
| `sandbox_unusable_folder` | The simulator was still running, a folder is missing or unsafe, or the worker could not prepare or restore boot settings | Check the worker's state folder, the pool's `slots`, accessibility preferences and service settings for links, permissions or a damaged file |
| `sandbox_process_outside`, `sandbox_no_process` | A process of the device was outside, or none was found | Usually a new macOS or Xcode: update Tether |
| `sandbox_test_not_run`, `sandbox_test_reached`, `sandbox_test_failed` | The test on the device did not run, reached something of the Mac, or could not use the device's own files | As above |

The sandbox uses functions of macOS that Apple does not document. If a macOS or Xcode change
prevents the check from passing, the target stops offering simulators. A timeout after power on
also takes an unchecked simulator out of service.

Apps can still use the local network and the internet over IPv4; IPv6 is refused. They can read the
user's global preferences, the arguments and environment of processes of the same user and shared memory with a known name.
Use a separate macOS account for workloads you do not trust.

The [security guide](fleet-security.md) describes what remains accessible. The sandbox grants
no additional access to a holder. The Mac, the pool and the booking still have to allow each
operation. Check the capabilities of the running device before using a tool.

| Operation | On a simulator in a sandbox |
| --- | --- |
| Media import | Photos denies imports in the simulator sandbox. Tether refuses the request before copying a file. |
| App installation and app defaults | Tether stages a temporary copy that the simulator can read and removes it after use. |
| Launch | If the home screen does not recognize an installed app, Tether restarts the home screen on this simulator and tries once more. The simulator stays booted. |
| Screen, live view, recording, elements, touch and keyboard input | Use the held simulator's screen and input services. |
| [Direct typing](flows.md#field-actions) | The simulator sandbox does not support `--typing direct`, even for an app the Mac operator enabled. Use `--typing keys` for US keyboard input. With `clear: true`, `auto` or `fill` may already have cleared the field when typing fails. |
| App files, permissions, settings and language | Use the device's own data. Tether refuses paths through symbolic links. |
| Crash reports | macOS writes them to the crash reports folder of the worker's user. Tether shows those of this device. |
| Location, notifications and status bar | Use the simulator services available in the selected runtime and service tier. |
| Face ID and Touch ID | Each request, including enrollment, needs [approval at the Mac](fleet-device-control.md), even with `--allow`. Workers started by `worker run` have nobody to ask and refuse it. |
| View Inspector and Web Inspector | A hold offers the accessibility tree through `device elements`. It does not expose either inspector. |
| Camera and microphone feeds | [Held devices](fleet-device-control.md) refuse feeds from the Mac. |
| System logs | Unavailable. The runtime log reader refuses to run in a sandbox. The device omits `logs` and Tether refuses the request. |
| Network capture and rules | A hold refuses direct traffic capture and changes to network conditions. For request details, run a flow with network evidence. |
| Port forwarding | Declare each reverse port before boot. The booking's port restrictions still apply in both directions. |
| Flows | Each step has the same requirements as the corresponding individual operation. |

### What the supervisor does

It makes one decision at a time, about once a second:

- It starts the device most needed (the target furthest below `ready`, then the first in the
  file), never above `total`, `ios`, `android`, `boots` or the memory estimate, and never while
  it or the pool is draining.
- When a target that is still owed a device waits for memory (`limit_memory`), no other target gets
  a device beyond its `ready` until that one fits, so small devices cannot keep a larger one out.
- A slot that has held a simulator keeps its simulator set and can never hold an Android device, so
  iOS leaves as many untouched slots as Android targets want, up to `android` and all but one
  (`kept_for_android`). `check` warns when every slot has already held a simulator.
- `on_demand_ios` and `on_demand_android` keep places for unstarted devices of one platform: the
  other platform never takes them (`kept_on_demand`), and no device of that platform is booted
  ahead into them.
- Under macOS memory pressure (warning or critical) or below `free_disk_gb`, it starts nothing and
  gives back unused started devices, one at a time; one that has not gone after two minutes no
  longer holds up the next. It resumes after `resume_after` (60 seconds) of normal readings.
- `pressure` in `limits` changes at which level that is: `warn`, `critical` or `off`. The default of a
  pool, `warn`, is stricter than the one of a single Mac's
  [`warm-pressure`](fleet-configuration.md#a-macs-settings-file), `critical`: a pool fills several
  devices without anybody looking. `free_memory` is a percentage that must be free before anything
  starts (`low_memory`); it takes no device away, since those that are ready use some of it.
  A device that an open slot makes for a booking is not held up by either. `worker check` prints
  both rules.
- `fill_delay` spaces two starts apart. An unused started device retires after `idle`; the next
  one for that baseline then starts unbooted, until a lease uses one again.
- When a target has more unused devices than it wants, after an edit to the file lowered `ready`
  or replaced its baseline, the supervisor gives one back at a time (`surplus`).
- A worker retires a started device that stops on its own (`worker_crashed`). A confirmed
  emulator or container exit also ends an active hold. A missing inventory reading alone
  cannot confirm that exit. A replacement has a new identity and cannot renew the old hold.
  Check the outcome of the last action before starting a new booking.
  The supervisor starts a replacement after 10 seconds, doubling up to 10 minutes. After three
  failures in a row, it stops that target (`target_stopped`); `status` says so. Saving the file
  again resumes it. A device that was ready and then retired normally clears the count.
- It reads the file again when it changes. A file that is not valid or private, or that names a
  missing baseline, is refused (`file_invalid`): the devices that run stay, and no new ones start.
  The supervisor tries such a file again every few seconds, so creating the baseline is enough. A
  changed hub, folder, daemon or `total` needs a restart of the supervisor
  (`file_needs_restart`).
- Every worker gets a free browser port (`--port 0`), so workers run beside each other and beside
  a Tether of your own.
- A daemon started by hand with the same pool takes slots too. The supervisor then waits
  (`pool_full`) and does not count it as a failed start.
- A device that a lease holds is never restarted or replaced behind its holder's back: if it dies,
  the lease ends the way it would on any Mac, and the worker retires it when the lease is over.

A slot frees only when its worker confirms retirement. A worker that ends any other way parks its
slot: a parked slot is never reused, retried or cleaned up by the supervisor. See
[A parked worker slot](fleet-operations.md#a-parked-worker-slot).

### Status

```sh
tether-fleet worker status ~/FleetWorkers/workers.json
```

shows each slot as `free`, `provisioning`, `open`, `starting`, `ready`, `held`, `retiring`,
`parked` or `unknown`, with its baseline, how long it has been so and the last typed reason. For each target
it shows free and held devices separately (`phone@1: 1 free of 2 wanted, 1 held, …`). It shows
the limits, what is in use, the memory estimate against what macOS measures, and what the next
start waits for. Each slot also shows its worker's link to the hub (`connecting`, `connected`,
`reconnecting`, `refused` or `failed`). A started device counts as bookable only while the hub
accepts its worker: `status` marks a ready slot that the hub refused or that has not joined yet
as not bookable, the target line counts those devices, and the supervisor logs `hub_refused`
when a worker's token is refused. A phase that takes `stalled_factor` (3) times its usual length,
and at least `stalled_after` (2 minutes), is marked stalled; the supervisor only reports it and never cuts a retirement
short.

A slot of a [`create` target](#slots-that-make-a-device-on-demand) is `open` while it waits,
`provisioning` and `starting` while it makes a device for a booking, and `held` once that booking
uses it. The target line counts them (`create-ios-0a1b2c3d: 1 of 2 slot(s) open to make a device,
1 held`); the name stands for the rules, which `status --json` has in `create`.

When a target wants started devices but a lease got one that still had to boot, the target line
says how often that happened in the last 24 hours (`2 grant(s) in 24 hours found no started
device`). That is the sign to raise `started`, `most` or the limits. `status` and `check` also name
a [stale baseline](#check-and-remove-baselines) with its reason; the supervisor logs
`baseline_stale` and never replaces one itself.

`status` tells a running supervisor from a stopped one by its lock, not by the age of a file.
Without a running supervisor it reads the slot records, and busy slots show as `unknown`. A slot
whose record is damaged, too large or not private is `parked` (`record_damaged`) and the other
slots go on; the record is left as it is for `worker recover`, which inspects the slot's own
folders and takes the generation and device from the worker's log. Without that log it leaves
the slot's pool record for you to inspect. The supervisor rewrites `status.json` when something
other than the time changed, and at least every 10 seconds.

Before reusing a slot whose record is missing or says `free`, the supervisor checks
its private storage and pool reservation. An unexplained device or unfinished cleanup
parks the slot with `state_left`. An old free record cannot identify the device.
Inspect the slot with [worker recover](fleet-operations.md#a-parked-worker-slot).
Only apply the review when the worker's own evidence confirms what belongs to it.

`tether-fleet doctor workers` with the same file goes one step further: it compares the slots'
records with the devices that are really in their folders. See
[Compare a worker pool with its records](fleet-cli.md#compare-a-worker-pool-with-its-records).

### Learned started counts

With `"started": "learn"`, the supervisor records each lease (baseline and time, nothing about
who) in a private file in its state folder, kept for 30 days and at most 10,000 entries. Once a
baseline has `learn_after` (3) leases in that window, it keeps as many devices started as were held at once at
the busiest moment of the last 24 hours, never more than `most`. Until then it starts none ahead.
`status` says which count it uses and why. `tether-fleet worker forget <file> [<baseline>]`
clears what it learned, with the supervisor stopped.

### Kinds learned from bookings

The targets are what you expect to be asked for. To let the Mac also keep what people really ask for,
add a target that names the platforms to learn, beside at least one other target:

```json
{ "learn_kinds": ["ios", "android"] }
```

The hub counts the bookings by `match` that name a kind of device no Mac offers them, whether they
ended or waited. Once three within a day asked for the same kind, the supervisor keeps **one started
device** of it, made like a target that names a model and an OS version, with a recipe such as
`auto-iphone-17-pro-27-0@1`. Nothing is downloaded: a kind that no installed runtime or system image
makes is only named in `status`.

- **What teaches.** A booking that names a model, with or without the platform, an exact system
  version, a form or a pool. Without a version the newest installed one is meant, and the device
  follows it when a newer one is installed. A booking that asks for more (a tag, a capability, an
  oldest or newest version, a baseline, an image, a service tier) or for a real device teaches nothing,
  because a new device may not have it.
- **The file comes first.** Such a device starts only when nothing that the file's own targets ask for
  is missing, and within every limit. When one of them needs the place, an unused learned device is given
  back (`making_room`), and it is the first to go when memory or disk runs low. A held one stays until
  its hold ends. The file's targets and the learned kinds are at most 16 together.
- **How a kind goes.** After seven days in which nobody held a device of it, or with
  `tether-fleet worker forget <file> <name@version>`, while the supervisor is stopped; without a
  name, `forget` clears them all. Bookings from before do not bring it back. Taking the platform out of
  `learn_kinds` drops its kinds at once.
- **What `status` says.** Each kind with its recipe, how many bookings asked for it and when, and when
  a device of it was last used; and each that was asked for and is not kept, with the reason. In
  `--json` they are in `kinds`, with `state` `kept`, `not_installed`, `too_many_targets` or
  `recipe_failed`. The supervisor logs `kind_learned` and `kind_dropped`.

The hub keeps numbers only, never who asked: up to 64 kinds for each worker pool, for a day, in its
memory, so a hub that starts again counts anew. A booking counts for the pools on the Macs that its
token may use, and a supervisor hears only of its own, so two teams with separate
[device pools](fleet-device-control.md#restrict-device-control-by-pool) never see each other's kinds.
It counts while a worker of that pool is connected. The slots of one pool share what they learn, also
when their tokens are in different device pools of the hub.

Some kinds cannot be learned. Android devices are made from the profiles `phone`, `small-phone`,
`pixel-9`, `tablet` and, on a Mac, `foldable-pixel`, so only the models those stand for are.
[Workers on Linux](#workers-on-a-linux-machine) do not say which form a device has, so a booking that
names one teaches them nothing.

### Drain, stop and restart

SIGTERM (or Ctrl-C) drains: no new devices start, unused devices retire, and devices that a lease
holds get `drain_grace` (10 minutes by default) before their workers are asked to stop, which ends
the lease. The supervisor exits once every worker has confirmed retirement or parked its slot, with
status 0 when all retired and 13 otherwise. A second signal does not skip any of this.

A drain always ends. A worker that has not stopped five minutes after it was asked to stop, or that
ignores the request to give back an unused device, is left running. A retirement is never
interrupted: one still going `drain_grace` plus five minutes after the drain began is left to
finish. Each of these, and any process still holding a slot the supervisor could not identify,
counts as a worker still running in the exit message and makes the status 13.

A slot that is `unknown` when the drain begins is settled before the supervisor exits, once
nothing runs there: it is free when nothing at all was left, and otherwise parked, which makes the
status 13. When the start of a worker was never recorded, the drain waits until a minute after the
supervisor found that slot, because the worker may just be starting.

Workers run in their own process groups and outlive the supervisor. A supervisor that crashed or
was killed leaves them running; the next one finds each through its slot record and follows it.
macOS reuses process numbers, so a process counts as the worker only if it also began when the
record says; no other process is ever signalled or waited for. When a worker is gone but another
process still holds its state, the slot is `unknown` (`state_in_use`) until that ends, and is
then freed or parked. Each slot has its own lock, which the supervisor holds while it uses the
slot and gives up when the slot is parked. A slot counts as over only when its worker process is
gone and nothing holds the worker's lock. The supervisor writes a slot's record before it starts
the worker, so a crash in between leaves a record that names the slot.

### After the Mac restarts

Each slot record keeps the boot session (`kern.bootsessionuuid`) its worker started in. When the
supervisor starts and finds a record from an earlier boot, it never signals the process number the
record names, because after a restart it may belong to something else. It runs the same checked
steps as [`worker recover --apply`](fleet-operations.md#a-parked-worker-slot) once, only for the
device whose ID the old worker logged: the simulator's ID or the Android device's name. When the
checks pass, the slot is free again and the supervisor logs `recovered_after_restart`. When anything does not match, it parks
the slot (`restart_needs_inspection`), logs why (`restart_recovery_failed`) and fills the others.
Each `simctl` call may take a minute at most, so a CoreSimulator that stops answering parks its
slot and does not hold up the rest. The hub learns of both as `device.recovered` and
`device.recovery_failed`, [from any worker of the pool](#what-the-hub-learns-from-the-supervisor).
SIGTERM during this recovery already counts: the supervisor
drains as soon as it begins its loop. A slot parked before the restart stays
parked.

A worker that stopped between creating its device and logging it leaves a device without a logged
ID, which the supervisor does not remove. The slot is parked, and after a restart the log says
`restart_recovery_failed` with `Slot 2's simulator is not the one its worker created. Inspect it by
hand.` (or `Android device`). `tether-fleet worker recover <file> 2` shows the device. Even after
inspection, `--apply` refuses to remove a guest without a matching worker record or log. Keep the
slot parked until its owner can establish what happened. After the owner removes the guest
independently, [inspect the slot again](fleet-operations.md#a-parked-worker-slot) and use the
new preview to finish cleanup.

### What the hub learns from the supervisor

The supervisor, `worker recover` and `worker empty` have no link to the hub of their own. What they
find goes into a private file in the pool folder (`.tether-events`), and a worker of the pool that
is connected sends the reports, whichever slot it runs on. This lets a worker
report a failure on a parked slot. The file holds up to 256 events and 256 KiB.
Save results have reserved space once queued. The oldest ordinary events give
way first, and `worker.events-dropped` says how many. While no worker of the
pool is connected, such as after `worker empty`, the events wait there.

If the event file cannot take a save result, the supervisor and recovery commands
try a second private folder in the same pool, `.tether-save-ends`. Its retry file
holds up to 256 results and 256 KiB. If another process has the event or retry
directory locked, a command can leave its answers in a separate file in the retry
folder. There is room for 16 such files, each with up to 16 answers and 16 KiB.
The supervisor checks the retry file and then these batches on its next pass,
including after a restart. It sends the same result with the same event ID,
without saving the device again or delaying the release of its slot.

If a worker cannot read the private event file, it leaves that file in place.
Check the owner and permissions of both folders and their files. Restore private
access for the worker before retrying. The worker can then send the earlier
answers and drain the retry file.

Keep the folder with the pool. Full or damaged files can prevent a new result
from reaching disk. If no write succeeds, a running supervisor can retry from
memory. That queue holds 256 events and gives save results priority over ordinary
events. If all 256 entries are save results, it drops the new event and counts
the loss. Stopping the supervisor or ending a recovery command can lose any
result that never reached disk. When a worker frees space, the next retry
moves as many waiting results as fit.
After a disconnect, check the booking receipt and the version in the pool.
An empty queue alone does not confirm a save.

[The hub's list of events](fleet-hub.md#recent-hub-events) has them: `device.purged`, `device.purge_failed`,
`device.recovered`, `device.recovery_failed`, `worker.reconciled`, `cleanup.finished`,
`warm-pool.target_missed`, `warm-pool.target_met`, `device.foreign`, `device.foreign_state`,
`device.foreign_ended`, `host.refused` and `host.refusal_ended`. They name the pool by a random ID, the slot by its number, the device by the
ID the supervisor's records use and the baseline by its name and version, never a folder. Telling
does not hold up a start, a retirement or a cleanup.

A worker from before this version leaves the file as it is. A device that was slow to start in a
worker that ended before its link was up (`device.boot_stalled`) is still told by the next worker on
the same slot.

### Updates

`tether update` on a Mac or `tether-fleet update` on Linux updates the installation the supervisor
runs from and lets the workers drain first. With `"hub_updates": true` in the
[workers file](#the-workers-file), an administrator of the hub can start the same update from there. See
[Machines that only run workers](fleet-operations.md#machines-that-only-run-workers).

### Slots that stay empty

When the hub removes [Macs that stay away](fleet-operations.md#macs-that-stay-away), a slot that had no
worker for as long counts as one, and its token ends. Set `host-retention` to more days than a slot is
ever empty.

### When a pool stays below its target

A target that has fewer started devices than it wants for at least five minutes, or for three times
as long as its starts usually take when that is longer, sends `warm-pool.target_missed` once, with
how many are missing. The [attention list](fleet-api.md#get-apioperationsattention) and an
[alert](fleet-alerts.md#alerts) then name the baseline. `warm-pool.target_met` ends it when the
devices are there or no longer wanted. A drained pool wants none. A
[`create` target](#slots-that-make-a-device-on-demand) is told the same way, under the name of its
rules, when fewer slots are open or in use for a booking than `slots` says. The reason is the word
that `tether-fleet worker status` shows as well:

| Reason | What to do |
| --- | --- |
| `target_stopped` | Its workers failed three times in a row. Read the slot's `current.err`, solve the cause and save the workers file again |
| `backoff` | A worker failed and the next start waits. Read the slot's `current.err` |
| `starting`, `boots` | Starts are on their way and take longer than usual, or wait for each other. Look at the Mac's load |
| `limit_total`, `limit_ios`, `limit_android`, `limit_memory`, `kept_for_android`, `kept_on_demand` | A limit of the file leaves no room. Raise it, or lower `started` |
| `memory_pressure`, `low_memory`, `low_disk`, `readings_settling`, `readings_unavailable` | The Mac is short of memory or disk space, was until a moment ago, or could not be measured |
| `no_free_slot`, `pool_full` | Every slot is in use or parked. See [a parked worker slot](fleet-operations.md#a-parked-worker-slot) |
| `unstarted_ready` | A device is ready but not started, and gives way first |

### Devices the supervisor did not start

Every five seconds the supervisor compares the devices in its slots' folders, and which of them
run, with its records. What stays different for two looks in a row is told once:

- `device.foreign`: a device that no record names. A slot that is open for a booking holds none
  until its worker says that it makes one, and from then on that device is the slot's own.
- `device.foreign_state` with `running` or `stopped`: something other than Tether started or
  stopped a device that waits for its lease, or one on a parked slot.
- `device.foreign_state` with `missing`: a recorded device is gone.
- `device.foreign_ended`: the difference is over, or the slot is now above `limits.total` and
  nobody follows it.

A leased device may be stopped and started by whoever holds it, so only its loss counts. On a
parked slot a difference counts after a bit more than three minutes, because `worker recover` may
be at work there. The supervisor only tells: it never stops, deletes or takes over such a device. A
device in none of the pool's folders, such as one of your own simulators, is not looked at.

`tether-fleet doctor workers` makes the same comparison and names what to do. For a device on a
parked slot that is `tether-fleet worker recover`; anything else is yours to look at.

### Empty a pool

```sh
tether-fleet worker empty ~/FleetWorkers/workers.json
tether-fleet worker empty ~/FleetWorkers/workers.json --apply
```

Without `--apply`, `empty` reports what it would do and names each slot whose device a lease holds;
the report works whether or not the supervisor runs. With `--apply`, it drains the pool, ends every
lease of this file now instead of after `drain_grace`, waits up to 10 minutes for the workers to
retire and then recovers parked slots. Beside a running supervisor it hands the request to the
supervisor through a private file in the state folder and waits for it; with the supervisor stopped
it asks the workers itself. The supervisor carries out a request only while the pool drains and
within 30 seconds of when `empty` wrote it; when it does not take the request in that time,
`empty` removes it and says so, and a supervisor that starts removes any request left behind.
`--platform ios` or `android` limits which leases end and which workers retire, but the whole
pool still closes: no device of either kind starts until the pool is opened again. It touches
nothing outside this file's pool and state folders. It closes the pool even when no slot is in use.
Slots above a lowered `total` that still hold something are named and left alone,
even if the record is gone. A held state lock or a slot parked as `state_left` also
prevents `empty --apply` from reporting a clean pool. The exit status is then 1.
Stop any remaining worker and review the affected slot before trying again.

If another command holds the worker or simulator state lock during a reuse check,
the supervisor waits and checks again. A busy lock alone does not park an empty slot.
A remaining device or cleanup marker still prevents reuse.

The pool stays drained, and the supervisor fills nothing until it is opened again. To empty this
Mac and open it again:

```sh
tether-fleet worker empty ~/FleetWorkers/workers.json --apply
tether-fleet pool resume ~/FleetWorkers/pool
```

### Logs

Each slot keeps its worker's events in `current.log` and its standard error in `current.err`, in
its state folder and readable by you alone, and the previous worker's in `previous.log` and
`previous.err`. A file is emptied when it passes 10 MiB. Keeping them apart means a partial line
on standard error never runs into an event.

A worker gets a short, fixed environment: the token, a system `PATH`, and, when set, `HOME`,
`USER`, `LOGNAME`, `TMPDIR`, `LANG`, `DEVELOPER_DIR`, `ANDROID_HOME`, `ANDROID_SDK_ROOT`,
`ANDROID_SDK_HOME`, `ANDROID_ADB_SERVER_PORT`, `SSL_CERT_FILE`, `SSL_CERT_DIR`,
`TETHER_ANDROID_AGENT_DEX` and `TETHER_HUB_HEADERS_FILE` (see
[Fleet behind a proxy](fleet-proxy.md)).

### Older workers

The supervisor needs workers of this version to give back an unused device (`SIGUSR1`). It never
sends that signal to a worker that did not announce it accepts it; it treats an older worker's
unused device as held during a drain.

## Workers on a Linux machine

A Linux machine with KVM keeps disposable Android emulators ready in the same way, with
`tether-fleet` alone. The workers file, the pool, baselines, `status`, `recover`, drains and limits
work as above. The supervisor starts `tether-fleet worker serve` in place of `tether serve`;
[its options and what it does not offer](fleet-configuration.md#an-android-worker-without-a-mac)
are in the configuration guide. `"offer": ["adb"]` in `limits` lets agents use
[adb on the emulator they hold](fleet-files-and-ports.md#adb-on-a-held-emulator), on a Mac too. On
Linux those emulators then
[have no network](fleet-files-and-ports.md#why-only-a-disposable-emulator), and `worker check` warns of
it.

The machine needs an Android SDK with `platform-tools`, `emulator` and a system image for its
processor, `/dev/kvm` open to the account that runs the workers (usually the group `kvm`), and a
local file system for the pool that keeps extended attributes of users (ext4, XFS and Btrfs do;
`tmpfs` only on newer kernels). It needs no JDK, no command-line tools and no display. Nothing is
downloaded.

Give the account `/dev/kvm` through the group (`sudo usermod -aG kvm <account>`, then log in again) or
through a udev rule. An access list set with `setfacl` does not last: each time a virtual machine
starts, the kernel announces the device again and udev resets the list, so the first emulator starts
and the next ones are refused. A start that fails this way says that this user cannot open
`/dev/kvm`.

Add the machine on the hub once for each slot with `tether-hub host add`, and save each token as
for a Mac. Add `"offer": ["screen"]` to its `limits` to let the program that holds an emulator
[show its live screen](fleet-device-control.md#show-a-held-device-in-your-own-program). Name only
Android baselines, and keep approvals in the file, because nobody is there to
answer (`create` targets need a Mac):

```json
{
  "version": 1,
  "hub": "https://fleet.example.com",
  "pool": "/var/lib/tether-fleet/pool",
  "state": "/var/lib/tether-fleet/state",
  "tokens": "/var/lib/tether-fleet/tokens",
  "limits": { "total": 2, "ios": 0, "android": 2, "approve": ["install_app"] },
  "targets": [
    { "baseline": "pixel@1", "ready": 2, "started": 1 }
  ]
}
```

```sh
tether-fleet doctor android --serve
tether-fleet worker setup /var/lib/tether-fleet/workers.json
tether-fleet baseline create /var/lib/tether-fleet/pool pixel@1 \
  --android phone@system-images/android-35/google_apis/x86_64/
tether-fleet worker check /var/lib/tether-fleet/workers.json
tether-fleet worker run /var/lib/tether-fleet/workers.json
```

`check` adds the lines of `doctor android --serve` that a worker needs. An iOS target in the
workers file needs a Mac. The [experimental iPhone worker](#experimental-single-use-iphone-worker)
runs separately. To keep the supervisor running, see
[Workers of a Linux machine](fleet-operations.md#workers-of-a-linux-machine).

What differs from a Mac:

- Memory pressure comes from what is left and from how long programs waited for memory
  (`/proc/pressure/memory`): a warning below 10 percent free, critical below 5.
- An agent [works inside the device](fleet-device-control.md#on-a-linux-worker) with most of the
  steps a Mac takes, and gets no shell in it.
- `baseline prepare` and `save` need a Mac. A saved device's files are copied with a reflink on
  Btrfs and XFS, and in full on ext4.
- A worker keeps its emulator in `FleetWorld` in the slot's state folder. A killed worker leaves
  it, the slot is parked and `worker recover` removes it.
- An agent that asks to shut the device down while it is still starting is refused, and can release
  the lease instead.

### Faster scrolling on a Linux emulator

For a device you watch and control, you can give the worker a separate baseline
that costs less to draw. Use a new name and point the target's `baseline` at
`live@1` or its full pin. Keep `"screen"` in `limits.offer`.

```sh
tether-fleet baseline create /var/lib/tether-fleet/pool live@1 \
  --android phone-live@system-images/android-35/google_apis/x86_64/
```

`phone-live` draws 648 × 1404 at 264 dpi. The default `phone` still draws
1080 × 2340 at 440 dpi. Both give apps the same screen size in dp and use
the same live stream limits. Android can pick different image resources.
Keep the original baseline for screenshot comparisons, pixel coordinates or
density tests. The smaller display is a Linux emulator profile. Container
workers and the Mac's Android device templates have no such profile.

To compare the profiles, run **Fleet live screen** by hand and select
`paired`. One Linux KVM runner alternates `phone` and `phone-live` twice,
starting a fresh emulator each time. The check requires `-gpu lavapipe`.
Each run has its own folder in the artifact, including `steps.txt` and the
pictures used to check image quality and touch positions.

Read the `scroll` lines in `steps.txt`. Each sample covers six swipes in
Settings. Compare the **first** entry of `nextChangeMs` in the `cold` H.264
sample separately from the next five. After the control checks, the same
device runs three warm samples each of JPEG at up to 15 fps and H.264.
Keep codecs separate. Compare the range across runs as well as the median.

- From touch down, `beginAcceptedMs` and `firstMoveAcceptedMs` measure the
  replies. `firstMoveSentMs` records when the client sent the first move.
  `nextPictureMs` measures receipt of any picture.
  `nextChangeMs` measures receipt of the first one whose decoded pixels
  visibly differ from the preceding picture. A repeat key picture can
  arrive first. `null` means no change was seen in that swipe's window.
- `changeBeforeMove` is true if the first change arrived before the client
  sent the first move, false if it arrived at or after that send and `null`
  if nothing changed. The check compares times before rounding, so a change
  can arrive early even when both times read 20 ms.
- `moveToChangeMs` starts at that send and measures the wait for the first
  changed picture at or after it, even if an earlier picture also changed.
  It stays `null` if none arrived before the swipe's window closed. An animation
  can continue from the previous swipe, so timing alone cannot identify which
  gesture caused a change.
- `appFrames`, `appP50Ms` and `appP90Ms` come from Android's rendering
  statistics for Settings. `workerPictureToChangeMs` measures the gap between
  those first and changed pictures on the worker's clock. JPEG is stamped
  before the worker encodes it and H.264 after the worker receives it from
  Android. These times alone cannot isolate the cost of encoding.
- `changedFps` counts visible changes per second. `fps` includes repeats.
  `emulatorCpu` counts processors used. The check decodes the whole batch
  afterwards with ffmpeg (`offlineDecodeMs`). A delay in that step cannot
  affect the recorded arrival times. Browser decoding and painting need a
  separate measurement.

For a local pair, set `CHECK_HUB`, `CHECK_FLEET`, `CHECK_DEX` and
`ANDROID_HOME` as described in [the check](../Scripts/fixtures/fleet-live-screen/check.mjs).
Use the same machine, Android 35 image, build options and check script for
each revision. Set `CHECK_AOSP=1` for the stock `default` image or leave it
unset for `google_apis`. Choose a fresh output folder each time.

```sh
CHECK_OUT=build/scroll-before bash Scripts/fixtures/fleet-live-screen/paired.sh
# Point the three program paths at the new build, then repeat.
CHECK_OUT=build/scroll-after bash Scripts/fixtures/fleet-live-screen/paired.sh
```

To time just one profile, set `CHECK_SCROLL=1` and `CHECK_PROFILE=phone-live`
or `CHECK_PROFILE=phone` when running `check.mjs`.

### Join with one command

`tether-fleet join` does all of the above on a Linux machine, and in WSL 2 on a
[Windows PC](#a-windows-pc). In **Settings → Hub → Macs & links** an administrator adds the computer
and picks **Linux** or **Windows** above the command; `tether-hub host add "Build machine"` on the
hub's computer prints it too:

```sh
tether-fleet join 'https://fleet.example.com/join-mac#SECRET'
```

It checks the machine as `doctor android --serve` does, and says what is missing before it uses the
link. Then it asks two things:

```text
Which Android should the fleet get?
❯ [x] Android 16   API 36, Google APIs
  [ ] Android 15   API 35, Google Play

↑↓ move   Space choose   Return next   q cancel
```

```text
What else is allowed?
❯ [x] Install apps   (deleted with the device after each use)
  [ ] Agents' own programs can watch and touch them live
  [ ] Agents can use adb   (the devices then have no network)
  [ ] Let hub administrators update Tether   (restarts the workers service)
  [x] Keep running in the background

↑↓ move   Space switch   Return finish   b back   q cancel
```

- **One link is one device at a time.** Add the computer again under another name, such as "Build
  machine 2", and run `join` with that link to lend one more at the same time. Each device counts 4 GB of memory
  beside 2 GB for the machine, and the command refuses more than fit.
- **Run it again without a link to change the answers.** A device in use gets 10 minutes to finish.
- `tether-fleet join status` says what the machine lends and whether a device is ready.
  `tether-fleet join leave` stops the service and empties the pool it checked. It
  must have exclusive use of the pool and worker state before draining. If another
  supervisor is using either, stop it first. Once both are clear, it removes the
  joined files. The SDK stays.
  An administrator then removes the computer from the hub.
- A script names the answers: `--android 36,35`, `--allow installs,screen,adb` or `--allow none`, and
  `--yes`. Without `--allow` a new machine allows `installs`. With `--json`, `joined` says that the
  machine has its place in the fleet, and `ready` how many devices can be borrowed now.
- When you rerun `join --yes` without `--android`, every saved system image must still be installed.
  If one is missing, the service keeps its previous settings and permissions and no new link is used.
  Restore the missing image or select the replacement versions with `--android`. To stop lending
  instead, use `tether-fleet join leave`.
- To allow [updates from the hub](fleet-operations.md#linux-worker-updates), keep the service in
  the background and select **Let hub administrators update Tether** or include `updates` in
  `--allow`. This is off by default and requires the Linux program in `~/.local/bin`.
- `--foreground` runs it in the terminal until Control-C, for a machine without systemd.

It writes a [workers file](#the-workers-file), the tokens and the pool to
`~/.local/state/tether-joined`, and the next `join` replaces that file. For
[containers](#android-in-a-container-without-kvm), other limits or a system unit, write a file of your
own as above; a machine runs one or the other.

The first join locks the folder and reserves the next token before using a link.
If another join is running, wait for it to finish and check `tether-fleet join status`.
If `join.json` is damaged, keep the workers file and tokens and restore the original
record before trying again.

If leaving stops while draining, keep the join record and tokens. Restore the
original private workers file and folders if they changed, stop any other
supervisor and check `tether-fleet worker status` with that file. A reservation
made by another worker must be released by its owner. Then retry
`tether-fleet join leave`.

Leaving also stops for unknown files, renamed slots, active locks, unfinished
image or preparation work and pending save notifications. Resolve these with
the original worker before retrying. Leave unrelated folders intact.

Leave checks both `.tether-save-ends` and `.tether-events` before stopping
the service and again before draining the pool. Let a connected worker from
the same pool send pending results first. If a connection dropped, check the
booking receipt at the hub before leaving. Empty files alone cannot confirm
a save. Preserve damaged or interrupted files and reconcile the pool before
retrying leave.

Once the pool is empty, the command marks the joined directories with an
extended attribute and records the files it will remove in `.leave.json` in
the join folder. This lets a retry recognize a newly created folder even
when the filesystem reuses a directory number. If the filesystem cannot
save the marks, removal stops. Keep the record and attributes and retry
`tether-fleet join leave` even if the workers file is already gone. It checks
that the service is still stopped and that the remaining files match the
record. If a file changed, inspect the folder before making further changes.

To change an existing join or finish a service restart after an interruption,
run `tether-fleet join` without another link. The command checks the running
slot count and the saved permissions. An interrupted restart may run once
more. A failed service restart keeps a drained pool closed.

If a token has no matching host in `join.json`, leaving stops before removal.
Keep all tokens and reconcile them with the original join record and the
administrator before trying again.

### An Intel or AMD Linux machine

On an x86_64 processor the emulators run x86_64 images, so the baseline names
`system-images/android-35/google_apis/x86_64/`. Everything else is as above.

- **Your app needs native code the image runs, or none.** The device list names it in `traits.abi`.
  Google's images for API 35 run `x86_64` and also translate `arm64-v8a`; an image that translates
  nothing is marked `abi_x86_64`. A build that holds none of them is refused before it is sent:
  "This APK has native code for armeabi-v7a only, and this device needs x86_64 or arm64-v8a."
  Translated code runs slower, so build the libraries for both, or book such a build a device on a
  Mac or an ARM machine with `--capabilities single_use,abi_arm64`.
- **Virtualization has to be on.** `tether-fleet doctor android --serve` says whether `/dev/kvm` opens.
  On your own hardware switch on VT-x or AMD-V in the firmware. A rented virtual machine needs nested
  virtualization, which many plans leave out.
- **Emulators draw in software.** The list says so in `traits.gpu`, and a booking with
  `--require gpu=hardware` does not get one. That needs no graphics card and costs processor time
  instead: count two processor threads for each slot, and leave some for the rest.
- **Plan memory and disk by the slot.** An emulator is given 2 GB for Android and takes more for
  itself, about 3.4 GB in all once it runs, with 1 to 1.5 GB on disk before an app is installed.
  `android_gb`, 4 by default, is what the supervisor counts for it. Set `reserve_gb` to what the
  machine's other work needs, and `free_disk_gb`, 30 by default, to what has to stay free. The
  supervisor starts nothing that would cross them, and `worker status` says why.
- **Let one start at a time** (`"boots": 1`). A start uses every processor thread it gets, and two at
  once take longer than one after the other. With four threads each takes about 40 seconds.

In a checkout of Tether, `Scripts/fixtures/fleet-linux-worker/run.sh` tries all of it on a machine you
can spare: a hub, two slots, a CI job, a killed worker and, with `system`, the hardened units and the
firewall table. Its first lines say what it needs and what it changes.

### Android in a container, without KVM

Many rented Linux machines have no `/dev/kvm`, and Google has no emulator for an ARM Linux machine.
Such a machine can lend Android as a container on its own Docker engine instead. The workers file,
leases, `status`, `recover`, drains and limits stay as above; only the baseline names a container
image where the others name a system image.

> **Use a machine you can spare, and lend it to people you trust.** Android's own `init` starts only
> in a privileged container, and it shares the machine's kernel. A leased app is held in as on any
> phone, but an app that breaks out of that has the whole machine. An emulator has a kernel of its
> own in between: where KVM works, use one. See
> [What a leased app reaches from a container](fleet-configuration.md#from-android-in-a-container).

No worker does this by itself. It takes a baseline that names a container image, which only somebody
on this machine makes with `baseline create`: neither a hub, an agent nor a target without a baseline
can choose one.

The machine needs:

- **An image of Android 11 or later made for containers**, for its processor, that takes the settings
  `androidboot.redroid_width`, `_height`, `_dpi` and `_gpu_mode` as arguments and has `nc`. Tether
  has none of its own and downloads none: get the one you chose with `docker pull` and name it by its
  digest, so that it cannot change under the same name.
- **binder in its kernel.** `sudo modprobe binder_linux` loads it, and a file in
  `/etc/modules-load.d` with the line `binder_linux` does so at each start. On Ubuntu it may be in
  the package `linux-modules-extra-$(uname -r)`.
- **Docker, reached from the account of the workers** (`sudo usermod -aG docker <account>`, then log
  in again). Whoever may use the engine can become root on the machine, and so can this account. The
  engine has to run on this machine and not be a rootless one.
- **adb**, from the package `adb` or an Android SDK. Nothing else of the SDK, and no KVM.

```sh
sudo modprobe binder_linux
docker pull example.com/android@sha256:<digest>
tether-fleet worker setup ~/fleet/workers.json
tether-fleet baseline create ~/fleet/pool box@1 \
  --android phone@container/example.com/android@sha256:<digest>
tether-fleet worker check ~/fleet/workers.json
tether-fleet service install ~/fleet/workers.json
```

`worker check` says when the engine, binder, adb or the image is missing. Run the workers as a user
unit, as here: the hardened system unit of `service print --system` keeps its account away from the
engine.

Android takes the machine it finds itself on for its phone. The worker changes, in each container,
what Android's `init` does, and does not offer a device where that did not work:

- The kernel's settings and what it says of the machine in `/sys` are read-only for Android, which
  would change some of them for the whole machine until it restarts. It writes to its own loop
  devices alone. One still changes:
  `kernel.kptr_restrict` becomes 2, which hides more.
- Android's services cannot set the machine's clock or load modules into its kernel.
- Android sees no keyboard, sound card, graphics card or USB device of the machine, and none of the
  kernel's tracing.

Each lease gets a new container with a network and a data volume of its own, and all three are
deleted with it. If a worker is killed, `worker recover` checks the engine's ownership labels
before removal. New workers also keep the full container ID in the private device folder.
A changed or missing ID, a renamed container or an incomplete creation with a container still
present stops cleanup. Leave the slot parked and inspect the engine before attempting recovery.
An older worker that recorded only a name and marker has no original ID to compare. Recovery
checks the label and uses the ID it finds for the rest of that cleanup. An older worker cannot
recover the new two-file record.

A container differs from an emulator in several ways.

- A start takes 10 to 40 seconds with four processor threads. A container is given 3 GB of memory
  unless the baseline says `--memory-mb`, and Android uses 1 to 1.5 GB of it.
- An agent [never gets adb](fleet-files-and-ports.md#adb-on-a-held-emulator) on it. `worker check`
  refuses `"offer": ["adb"]` for such a baseline.
- Touches are made with one finger, through Android's `input`: a pinch is refused.
- There is no console, so an agent cannot set a location or send a text message or a call.
- The screen is drawn in software, and `traits.gpu` says so.
- Its name in the list ends in "container)". An image without Google's translation runs native code
  for the machine's own processor alone.

In a checkout of Tether, `Scripts/fixtures/fleet-android-containers/run.sh` tries all of it with the
image you name.

## Experimental single-use iPhone worker

An operator can run one iPhone simulator for one agent on an x86-64 Linux host with a
separately installed x86Sim launcher and iOS runtime. Check that your use of the runtime,
hardware and remote access is authorized under the applicable Apple agreements before
provisioning a host. Tether supplies neither the launcher nor the runtime.

Use a dedicated account and installation with a clean base device. The launcher can copy
the base when creating a device. Keep personal devices, accounts and data out of that
installation. Only run trusted builds. A disposable simulator does not isolate the host
or its network from an app. The launcher receives typed text as a command argument.
Keep secrets out of test input.

Give the worker its own host token. Before connecting it, configure a
[single_use pool grant](fleet-device-control.md#restrict-device-control-by-pool) for the
tokens that should use it. A visible simulator can match an ordinary iOS booking without
a tag. The `x86sim` tag lets a job request this provider specifically.

With `TETHER_HUB_TOKEN` set privately on the host, choose a model and runtime already
installed there. The pool needs local storage with extended attributes. Create the
private directories once.

```sh
pool="$HOME/SimPool"
mkdir -m 700 "$pool" "$pool/1"
tether-fleet worker serve --hub https://fleet.example.com \
  --state-dir "$HOME/SimWorker" --fleet-worker-pool "$pool" \
  --x86sim /opt/bin/x86sim --x86sim-model "iPhone 17 Pro" --x86sim-os 27.2 \
  --idle 10m --max-lease 30m --allow install_app,launch_app
```

The launcher must support schema 1 for device inventory, snapshots and app lists.
Omit `--x86sim-os` to use the launcher's choice of installed runtime. The worker always
boots before joining and requires an idle timeout. It checks the new device's identity,
home screen, accessibility snapshot and picture before offering it. It takes a general
or iOS slot that permits starting ahead. Only `worker serve` accepts this provider.
The workers file and Android baseline commands are unchanged.

On the client, with a device control token and hub URL configured, use the usual hold.

```sh
tether-fleet device connect phone --platform ios --tag x86sim --allow-screenshots
tether-fleet device elements --name phone
tether-fleet device screenshot phone.png --name phone
tether-fleet device disconnect phone
```

The worker supports screenshots, accessible elements, taps, swipes, text and basic app
operations. Use a simulator build and add `--allow-installs` to the hold to install it.
Keep the screen in portrait at its initial size. Text starting with a dash, custom launch
arguments, live screen control, adb, saved baselines and browser pairing are unavailable.

The worker exits after one lease or the idle timeout. Start the command again for a new
device. It never borrows from a launcher pool. If the launcher rejects the model or
runtime before creating a device, the worker checks the inventory again. When no matching
device appears, the slot is free for a retry with the corrected settings. Once a device
has been created, the worker releases the slot only after deletion succeeds and both
the inventory entry and the original directory are gone.

Leave the slot occupied whenever cleanup is uncertain. This includes a timeout during
creation or an unreadable inventory afterwards. Stop the worker and inspect the private
`X86SimDevice` file in its state directory and the matching pool generation in the
worker events. Check the launcher's inventory and device folders locally. Never delete a
device based on a reused name. The Android recovery command cannot establish ownership of
an external simulator. Resolve the device and any remaining processes manually before
retiring the affected state directory and slot. If ownership is uncertain, keep both
out of service.

## A Windows PC

A Windows 11 PC lends Android emulators from inside the Windows Subsystem for Linux: the workers of a
[Linux machine](#workers-on-a-linux-machine) run in a distribution of WSL 2, and nothing of Tether is
installed in Windows. Every step below starts from an empty PC. It needs an x86-64 processor with
VT-x or AMD-V turned on in the firmware, 16 GB of memory for one emulator, and about 30 GB free on
drive C:. The distribution shows the size its disk may grow to, not what is left on that drive, so
watch the space in Windows. Windows 10 does not give a distribution `/dev/kvm`.

**1. Install the distribution.** In PowerShell as an administrator:

```powershell
wsl --install --distribution Ubuntu-24.04
```

Restart when Windows asks, open Ubuntu and choose an account name and password. `wsl --list
--verbose` has to show version 2.

**2. Give it memory.** WSL gets half of the PC's memory. Write
`%UserProfile%\.wslconfig` when the devices need more:

```ini
[wsl2]
memory=12GB
```

Leave out `nestedVirtualization`, or set it to `true`, its default. Run `wsl --shutdown` in
PowerShell after each change of this file and open Ubuntu again.

**3. Prepare Ubuntu.** In its terminal, as your own account and in your home folder, never under
`/mnt/c`:

```sh
sudo apt update
sudo apt install build-essential curl git unzip openjdk-17-jre-headless \
  libxkbfile1 libdbus-1-3 libfontconfig1 libgl1 libnss3 libpulse0 libx11-6 libxcb1 \
  libxcomposite1 libxcursor1 libxdamage1 libxext6 libxfixes3 libxi6
sudo usermod -aG kvm "$USER"
sudo loginctl enable-linger "$USER"
```

Ubuntu 24.04 runs systemd already. In another distribution, `/etc/wsl.conf` may need the lines
`[boot]` and `systemd=true`. Then run `wsl --shutdown` in PowerShell once, so that the services get
the new group too.

**4. Install the Android SDK for Linux.** The SDK of Android Studio in Windows does not work here.
Download the Linux [command-line tools](https://developer.android.com/studio#command-line-tools-only)
to your home folder in Ubuntu, then:

```sh
export ANDROID_HOME=$HOME/android-sdk
mkdir -p "$ANDROID_HOME/cmdline-tools"
unzip commandlinetools-linux-*_latest.zip -d "$ANDROID_HOME/cmdline-tools"
mv "$ANDROID_HOME/cmdline-tools/cmdline-tools" "$ANDROID_HOME/cmdline-tools/latest"
"$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" \
  platform-tools emulator 'system-images;android-35;google_apis;x86_64'
echo 'export ANDROID_HOME=$HOME/android-sdk' >> ~/.profile
```

**5. Install `tether-fleet`** as on any Linux machine ([Install](fleet-cli.md#install)), with
`~/.local/bin` on your `PATH`, and let it look at the machine:

```sh
tether-fleet doctor android --serve
```

It knows WSL and says what to change when the distribution is WSL 1, has no systemd or no
`/dev/kvm`, has its SDK on a Windows drive, or lacks a library of the emulator.

**6. Join the fleet.** An administrator adds the PC in **Settings → Hub → Macs & links** and picks
**Windows** above the command. Run it in Ubuntu:

```sh
tether-fleet join 'https://fleet.example.com/join-mac#SECRET'
```

It asks which Android to lend and what else is allowed, and starts the service
([Join with one command](#join-with-one-command)). It also says when the distribution has less memory
than a device needs: 4 GB for each, beside 2 GB for the distribution. Windows keeps its own memory
outside of it.

**7. Keep the distribution running.** Windows ends a distribution about 15 seconds after the last
program that Windows started in it, with every service inside, and starts none when the PC starts.
A scheduled task does both. In PowerShell as an administrator, from the account that installed Ubuntu:

```powershell
$action = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\wsl.exe" `
  -Argument '--distribution Ubuntu-24.04 --exec sleep infinity'
$triggers = @(
  New-ScheduledTaskTrigger -AtStartup
  New-ScheduledTaskTrigger -Once -At (Get-Date) -RepetitionInterval (New-TimeSpan -Minutes 1)
)
$settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) `
  -MultipleInstances IgnoreNew -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
$principal = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType S4U
Register-ScheduledTask -TaskName 'Tether Fleet' -Action $action -Trigger $triggers `
  -Settings $settings -Principal $principal
Start-ScheduledTask -TaskName 'Tether Fleet'
```

The task needs nobody to be logged in and stores no password. It runs one program that does nothing,
and looks every minute whether it still runs, so the distribution also comes back after
`wsl --shutdown`. To stop lending, run `tether-fleet join leave` in Ubuntu, and then
`Unregister-ScheduledTask -TaskName 'Tether Fleet'` in PowerShell. Devices in use get 10
minutes, and then their leases end. A PC that sleeps lends nothing: turn
off sleep in Windows' power settings.

**8. Borrow the first device.** `tether-fleet join status` says when the emulator has started and is
ready. On any computer with a
[device control token](fleet-agents.md#2-create-a-token) that may use this PC:

```sh
tether-fleet login https://fleet.example.com
tether-fleet borrow --platform android
tether-fleet return
```

What a borrower can do is what a [Linux machine](#workers-on-a-linux-machine) offers. To see why
something does not work, start with
`tether-fleet doctor workers ~/.local/state/tether-joined/workers.json` in Ubuntu, and
see [A Windows PC lends nothing](fleet-troubleshooting.md#a-windows-pc-lends-nothing).

## Limit simultaneous disposable workers

On one Mac, run participating workers under the same dedicated account.
Use local storage with extended attribute support. Create a private
directory and one numbered subdirectory
per simultaneous worker. This example allows two workers.

```sh
pool="$HOME/FleetWorkerPool"
mkdir -m 700 "$pool"
mkdir -m 700 "$pool/1" "$pool/2"
```

Pass `--fleet-worker-pool "$pool"` to each `tether serve` or
`tether hub … --join` worker with `--fleet-emulator` or `--fleet-simulator`.
Give each concurrent daemon its own host token and private state directory.
Use numbers 1 through 16. Gaps are fine. Keep all directories owned by
the worker account, private and free of symlinks. Keep the pool and slot directories
in place while workers are running.

Each generation checks the catalog and private guest state before reserving
a slot. An invalid template, leftover Android home or stale simulator blocks
startup without consuming another slot. The reservation covers provisioning,
warmup and idle time. A full pool refuses startup. Unlike
`--fleet-worker-limit`, which counts successive devices in one process,
this bounds concurrent workers across participating processes. Each
replacement competes for a slot again. This local cap does not reserve
disk space, enforce hub access policy or cover daemons outside the pool.

### Save a versioned baseline

A baseline is what a worker's device is made from. It is a recipe, which names a device type and a
runtime and gives a fresh device, or a [saved device](#save-a-device-you-set-up), which gives a copy
of one you set up. For repeated jobs, save an exact device recipe in the private worker pool.
Choose a lowercase name and an explicit positive version. To change the
profile, image or runtime, create another version.

```sh
tether-fleet baseline create "$pool" phone@1 \
  --android phone@system-images/android-35/google_apis/arm64-v8a/
tether-fleet baseline create "$pool" phone@2 \
  --ios com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-26-3
tether-fleet baseline create "$pool" large@1 \
  --android phone@system-images/android-35/google_apis/arm64-v8a/ \
  --cores 4 --memory-mb 4096 --gpu host
tether-fleet baseline list "$pool"
tether-fleet baseline show "$pool" phone@1 --json
```

An Android recipe may set the emulator's cores (1 to 16), memory in MB (512 to 65536) and GPU mode
(`auto`, `host` or `swiftshader_indirect`); without them the emulator gets the defaults for its
profile. `create` refuses more cores than this Mac has, or more than half its memory, and the
worker checks again before it makes the emulator. The fields are part of the digest. A recipe
without them keeps the digest it had before they existed.

Use the printed `--fleet-baseline` value with `--fleet-worker-pool "$pool"`
in the dedicated worker commands below, in place of the inline device spec.
In CI, save the full `pin` from the JSON result alongside your job configuration.
It includes the version and a digest of the recipe. A changed recipe, unreadable
version or missing pool stops startup. A plain `phone@1` selects the current
local contents of that version without comparing the digest.

Creation and inspection work offline. They never start a provider or read a
device home. The private `.tether-baselines` directory contains only the
provider inputs. A worker resolves the selection once at startup, checks
the installed catalog and creates a fresh guest for each generation.
Bring your build separately. Apps, credentials and user data are never
included in a recipe. The digest only identifies provider inputs. It cannot
detect changes to the installed runtime or guarantee host isolation.

### Save a device you set up

When every job needs the same app, account or settings, set a device up once and save it. Each lease
then starts from its own copy.

```sh
tether-fleet baseline prepare "$pool" shop@1 --from phone@2
tether-fleet baseline save "$pool" shop@1
```

`prepare` makes one device from a recipe or from another saved device, starts it, waits until it is
quiet and prints its ID with the options that reach it. Set it up with the `tether` command and those
options. The device is in no hub and no lease can get it. It takes none of the pool's numbered slots,
but it uses this Mac's memory like any other device. A drained pool prepares nothing.

If you have no recipe yet, give the kind of device in place of `--from`. For example,
choose one of these preparations on the Mac that holds the pool.

```sh
tether-fleet baseline prepare "$pool" shop@1 --platform ios --model "iPhone 17" --os 27
tether-fleet baseline prepare "$pool" checkout@1 --platform android --model pixel-9 --os 36
```

For iOS the newest installed runtime that fits the version must offer one matching
simulator type. For Android, `--os` is the API level and `--model` is an emulator profile.
The Mac needs a native emulator image for that API. If several fit, choose one with
`--image-tag`, for example `--image-tag google_apis`. The other supported tags are
`google_apis_playstore`, `default`, `aosp_atd` and `google_atd`. Containers and
`phone-live` need a Linux worker. Nothing is downloaded.

The command records the choice as an `auto-` recipe and pins the preparation to that
version. An explicit tag has its own recipe so an automatic worker keeps its usual
image choice. Use `--from` for a specific recipe, hardware settings or saved device.
Preparation checks a saved device's files, build and service tier before copying.
It refuses a missing tier or changed build. For iOS it must also confirm and
record the installed simulator runtime build before starting from a recipe,
including one named with `--from`. Check the installed runtime in Xcode if
the build is unavailable. A kind selects the device hardware.
[Service tiers and the features they keep](fleet-sessions.md#service-tiers-of-a-mac)
are chosen at start.

Two options do the usual steps, in the order you give them, and may be repeated:

```sh
tether-fleet baseline prepare "$pool" shop@2 --from phone@2 \
  --install build/Shop.app --run-flow flows/sign-in.yaml
```

If a step fails, the device keeps running so that you can finish it by hand.

`save` waits again until the device is quiet, shuts it down, checks that it is the device this
preparation made and copies its files into the pool as a new version. It is complete or not there:
when anything goes wrong, no version exists, the command says what failed (with `--json`, as
`baseline_save_failed`) and the device stays, shut down, for another `save`. After a save the
prepared device is deleted. To give it up instead, run

```sh
tether-fleet baseline prepare "$pool" shop@1 --discard
```

It deletes only the device that preparation made. A name and version is saved once; prepare `shop@2`
from `shop@1` to change it.

If the runtime build or image revision changes during preparation, restore
the original build before retrying or discard the preparation and start again.
For iOS, `save` checks the runtime before copying and again after writing
the copy, before taking the lock to publish it. Keep the runtime installed
and unchanged until the command finishes. Older preparations without a
recorded build can still be saved. For those, the checks during a save
cannot confirm the build that originally started the device.

On Android, preparation and save both require a nonempty `system.img` and a
single explicit `Pkg.Revision` in the image's `source.properties`. Inventory
can still list a package from metadata alone. If the disk or revision goes
missing, restore the matching package before retrying a save. The emulator
also has to confirm the save after flushing its writes and shutting down.
If it stops without that confirmation, discard the preparation.

Before downgrading Tether, finish or discard each private preparation with the
version of `tether-fleet` that started it or a newer version. Older clients
reject preparation records that include the installed build.

Then use `shop@1` like any other baseline: `"baseline": "shop@1"` in the workers file, or
`--fleet-baseline`. The pin that `save` prints covers the recipe and the list of saved files.

**What the copies share.** Every copy starts with the same accounts, app data, keychain entries and
saved passwords, and with the same identifiers inside it: an app sees the same vendor ID, and Android
the same Android ID, in each. Use accounts made for testing, never your own, and expect a service to
see all copies as one device. The simulator or emulator itself gets a new ID each time.

Before the first boot of a simulator copy, the worker updates the system’s Managed Settings
records to point to the copy. This keeps the simulator from recreating folders on the Mac for a
device that has already been deleted. If the worker cannot read or relocate the index, it leaves
the copy closed for inspection.

The simulator can still list installed apps at their old locations. When the saved device
contains apps, the worker keeps the private, stopped copy in `FleetSeed` through the first
boot. After any sandbox checks it installs the same apps over the existing ones, checks
that iOS now locates the apps and their data on the new simulator, then removes the copy.
It refuses the device if a bundle link leaves the app, the list of apps differs or an
installation fails. Run `tether-fleet worker recover` if the worker was interrupted.

The saved files are in `.tether-images` in the pool, readable by the worker's account alone, and never
leave this Mac. A saved device is never started or changed: each worker compares the name, size, date and
permissions of every file with the record while it copies them, and starts only the copy. On an APFS volume the copy is a clone, which
takes a moment and no space until something changes; on Linux, Btrfs and XFS (made with `reflink=1`,
the default) do the same, and ext4 does not. A volume that cannot clone gets a full copy, if
the free disk space allows it, and the worker's `baseline_copied` event says so and how long it took.
A daemon from before saved devices refuses such a baseline instead of making an empty device.

**Settling.** A device that has just started for the first time goes on working for a while. `prepare`,
`save` and a warm worker wait until the device's processes use less than 0.3 of one processor core for
20 seconds, for at most five minutes. A warm worker is offered at once and waits in the background;
the wait ends when someone gets the device. A device that never becomes quiet can still be used and
is marked: `worker status` says so, and the hub's `seed.settle_ended` event gives `limit` as its
reason. A device started only for a lease does not wait.

### Save the device you hold

A job can set up a disposable device it booked. This example needs permission to
install build 42 as well as permission to save the device. Omit `--allow-installs`
if you skip the install.

```sh
tether-fleet device connect prep --baseline phone@2 --boot --allow-installs --allow-save-baseline
tether-fleet device install 42 --name prep
tether-fleet device flow sign-in.yaml --name prep
tether-fleet device save-baseline shop@1 --name prep
```

Three have to agree, and none does by default:

1. The Mac's owner names what may be saved in the [workers file](#the-workers-file), without a
   version: `"save": ["shop", "qa-*"]`. It holds for devices started after the file changed.
2. The hub's operator adds `"baselines"` to the pool's
   [`allow`](fleet-device-control.md#restrict-device-control-by-pool) list.
3. The caller connects with `--allow-save-baseline`; for an agent, that is an option of
   `tether mcp fleet` and the tool is `save_baseline`.

**Everything in the device is shared.** Every token whose pool has the saved device can book a
copy and read its accounts, messages and app data. Use accounts made for testing. The command
asks for confirmation. With `--json` or without a terminal, it requires `--yes`.

An accepted save ends the hold. The Mac waits for the device to settle and shuts it down.
The supervisor copies the files into the pool, then tries to delete the device. The command
waits for the result and prints the digest on success.

Losing the connection does not stop a save. Check [`baseline` in the booking receipt](fleet-api.md#shape-booking)
again while its state is `saving`. After a restart the supervisor can confirm an already saved
version by matching it to the original request and device. It never repeats a save that began.
If the receipt says `failed`, check the reason. Cleanup can fail even after a successful save.
If the slot shows `save_needs_inspection`, [inspect the parked slot](fleet-operations.md#a-parked-worker-slot)
before trying to free it.

When the hub and the worker both support save receipts, the worker keeps
a pending report until the hub confirms that it processed the batch. A busy
hub or a dropped connection can cause the same report to arrive again. The
hub commits each recognized outcome before replying and keeps the first
outcome for each save. Retrying a report never saves the device again.

Older links can remove the report as soon as the worker writes to the
connection. Check the booking's `baseline` field after a disconnect. Only
a `saved` result with a digest confirms the version. A transmission receipt
does not say whether the save succeeded. If the result is still `saving`,
check the pool and let a worker reconnect before acting on the version.

A save is refused, and the hold goes on, when

- the name is not allowed or the version exists already: a version never changes, so use the next number;
- the device is not disposable, is a lab phone, is shut down or is still starting;
- a command ran in it (`device shell`), or the hub gave an app its
  [launch defaults](fleet-configuration.md#launch-defaults), because the saved device could hold what
  they left;
- a flow took it offline and did not bring it back, or its
  [web traffic goes through your machine](fleet-files-and-ports.md#lead-an-emulators-web-traffic-through-your-machine) (`device egress`);
- the Simulator app shares the Mac's clipboard with it (**Edit > Automatically Sync Pasteboard**);
- the booking has retention `none`, was handed over, or there is no booking.

Devices that are [made on demand](#slots-that-make-a-device-on-demand), workers on Linux and workers
that run without the supervisor cannot be saved this way.

A new version is not offered by itself. Add it to the workers file as a target, such as
`{ "baseline": "shop@1", "ready": 1 }`. The supervisor reads the file again by itself, and from then
on `device connect --baseline shop@1` gets a copy.

### Check and remove baselines

```sh
tether-fleet baseline check "$pool" --max-age 30d
tether-fleet baseline remove "$pool" shop@1
tether-fleet baseline remove "$pool" shop@1 --apply
```

`check` compares each baseline with this Mac and exits with 1 when one cannot be used. It also looks at
every file of the saved devices, so it takes longer the more there are. A file whose size, date or
permissions changed is reported; the contents are not read. `tether-fleet worker check`,
`worker status` and `doctor worker` name the same reasons without looking at the files.

| Reason | Meaning |
| --- | --- |
| `runtime_missing` | Its iOS runtime or Android system image is not installed. No worker can start. |
| `runtime_changed` | It was saved with another build of that runtime or image. |
| `tier_missing` | The reduced set of services it was prepared with is no longer offered. |
| `too_old` | It is older than `--max-age`, or `limits.baseline_max_age` in the workers file. |

For existing worker targets, only `runtime_missing` blocks startup. The other reasons are
warnings. A new private `baseline prepare --from` also refuses a changed or unconfirmed
build and a missing service tier. Nothing is repaired, downloaded or saved again by itself.

`baseline check --json` gives the version's `pin` and `kind`. A saved device also
has `ageSeconds`, `serviceTier` and `quiet`, with a `note` if it did not settle.
The `stale` and `reason` fields explain when to replace it. After a restart a
warm worker needs the same platform and recipe to count toward its target.
If the target pins a digest or uses a sandbox, a worker without a record of
that choice is replaced once free.

`remove` says what it would delete, and deletes with `--apply`. It refuses a version that a running
worker or supervisor uses, that a workers file of this pool names or that a preparation is made from.
A preview reserves nothing. With `--apply`, the command checks again while the pool
holds off other removals and new preparation records. Paths to the same pool count as
one pool even when a parent directory has an alias.
Both preview and removal need a complete list of preparations, including stopped ones.
The preparations folder and each named preparation must be private directories owned by
this account. Inspect any unreadable or linked folder before trying again. If the folder
has more than 256 entries, save or discard individual preparations by name first.

If a recipe and a saved device have the same name and version, neither can start.
Add `--recipe` or `--image` to remove one of them even when a workers file names the
version. Every preparation made from that version must pin the one you keep.
If its pin is missing or no longer matches, inspect the preparation before giving
it up. You can still run `tether-fleet baseline prepare "$pool" shop@1 --discard`
with the name of the preparation, even while the collision prevents saving it.

### Remove a version from another computer

An administrator of the hub sees every version with the Macs that have it, and can have one removed
where the Mac's owner allows that in the [workers file](#the-workers-file):

```json
"remote_remove": true
```

It is off unless the file says so, and the supervisor follows a change of the file by itself. With an
[administrator token](fleet-hub.md#from-another-computer):

```sh
tether-fleet admin baselines
tether-fleet admin baselines remove shop@1 --host "Studio Mac 1"
tether-fleet admin baselines remove shop@1 --host "Studio Mac 1" --apply
```

`--host` is any connected worker of that pool. Without `--apply` nothing is asked of the Mac. The
supervisor makes the same checks as `baseline remove` and never stops anything for it. The command
prints its answer and exits with 0 only when the version is gone:

| Answer | Meaning |
| --- | --- |
| `removed` | The version is gone. |
| `in_use` | A device, a preparation or a workers file uses it. Change the target first. |
| `not_allowed` | The workers file does not say `remote_remove`. |
| `no_such_version` | The pool does not have it. |
| `pending` | The supervisor did not answer within 30 seconds, for example because it is stopped. It still removes the version if it reads the request within ten minutes. |
| `failed` | It could not be removed. Look at `tether-fleet doctor workers <workers-file>` on that machine. |

The hub's `baseline.removed` event then names the administrator or the token that asked. A removal at
the Mac has nobody there.

Anyone with a device token can list the baselines of the connected workers with
`tether-fleet baselines --hub https://fleet.example.com`. The list has names, versions and reasons,
and nothing about what a saved device holds.

### Keep slots for a platform or for on-demand starts

Stop all workers before changing slot restrictions. Create private
directories in a numbered slot to restrict its use. For example, to keep
slot 2 for Android workers whose guest only boots when requested, use

```sh
mkdir -m 700 "$pool/2/.tether-android-only" "$pool/2/.tether-on-demand"
tether-fleet pool status "$pool" --json
```

Use `.tether-ios-only` for iOS. Omit both platform directories to allow
either platform. Use `.tether-on-demand` to exclude workers started with
`--fleet-worker-warm`, including their replacements. Cold workers still
provision a disposable guest before joining. They prefer an on-demand
slot, then a platform-specific slot. Unrestricted slots remain available
to either platform and mode. A reserved slot still counts toward the
pool limit. It does not set a separate resource limit on the Mac.

Pool status lists restricted slots under `restrictions` when present.
Conflicting platform directories, links or nonprivate markers block
admission and appear as invalid. You can still drain the pool. Repair
the configuration before resuming. A policy change leaves existing
occupancy records in place. Verify every retirement as usual. Update
all workers first because older daemons do not check slot restrictions.

### Limit background boots

Before starting the workers, create a second set of private numbered
directories inside the pool to limit simultaneous warm boots. For example,
allow two workers to run while only one boots in the background.

```sh
mkdir -m 700 "$pool/.tether-warm-boots"
mkdir -m 700 "$pool/.tether-warm-boots/1"
```

Use one directory per concurrent warm boot, numbered 1 through 16.
Omit `.tether-warm-boots` to keep the default of no separate boot limit.
An empty limit directory or a symlink in place of a numbered directory
blocks startup. Stop all workers before changing this layout. Older
daemons do not observe this limit.

A worker holds its normal slot while it waits up to two minutes for boot
capacity. A drain, a shutdown request or a timeout during the wait stops
preparation and triggers guest retirement. The boot slot is released
after the provider finishes preparing the guest. The `warmed` event
reports `wait_ms` separately from `boot_ms`. The limit applies to initial
warm boots and replenishment across both platforms in the same pool.
It leaves on-demand boots and other pools independent.

### Drain a local worker pool

Before maintenance, [pause new agent work on the hub](fleet-operations.md#pause-agent-admission-for-maintenance)
and pause any external supervisor that restarts workers. On the worker Mac,
use the same account and pool directory as the daemons.

```sh
tether-fleet pool drain "$pool"
tether-fleet pool status "$pool" --json
```

The private `.tether-drain` directory persists across restarts. Workers check
it before provisioning, advertising and granting a new job. A generation
already starting may finish preparation and then retire. A running job
can continue and renew. Unclaimed devices check about every three seconds
and retire one at a time, including cold devices. Look for `worker_drained`
and confirm retirement. Older daemons that predate this check need to be
stopped separately.

`draining` means admission is paused. `slots` counts configured slots and
`occupied` lists the numbers with occupancy markers, including unconfirmed
cleanup. These counts can change during the check. Confirm process exit,
guest cleanup and the original slot before servicing the host. An unexpected
file or link at the drain marker also stops admission. Inspect it locally.

After maintenance, run `tether-fleet pool resume "$pool"`. This removes only
an empty private drain directory. Start the workers again, check readiness,
then resume hub admission. Neither command clears occupancy markers.

### Verify retirement

Keep private JSON logs. Match `pool_reserved`, `provisioned` and `retired`
by `worker_generation` and `pool_slot`. A crash or startup failure after
reservation can leave an empty `.tether-occupied` directory even before
`provisioned`. The marker carries a private extended attribute containing
the generation UUID, slot number and filesystem identities of the state,
slot and marker directories. The daemon verifies the record before warmup,
admission and release. It removes the marker only after confirmed retirement.
Changing or stripping the record prevents normal reuse.

The daemon writes the record in a temporary `.tether-preparing-<UUID>`
directory and publishes it by exclusive rename before creating a guest.
Use a local filesystem with extended attributes and exclusive rename support.
A stopped process may leave a preparation directory. It cannot authorize
a guest or consume a slot. The daemon leaves it untouched.

Startup checks all numbered slots before taking the first free one. If a
published record still identifies this state directory, startup fails even
if no guest files exist yet. Renaming the directory preserves its identity.
Moving the original occupancy marker between numbered slots, or renumbering
a slot within the pool, still blocks that state. Only the original slot
and unchanged record can pass the daemon's release checks.
Keep using the original pool and state directory during recovery. Moving
to another pool, recreating the directory or losing the record can break
that association. Existing occupancy markers still block their own slots.

Use [doctor worker](fleet-cli.md#check-a-host-locally) with
`--pool-slot "$pool/1"` for slot 1 to check both the marker and guest state.
If cleanup is uncertain, stop automatic restarts and keep the slot closed.
Before manual recovery, stop the pool, confirm all daemons have exited,
identify the exact generation and state directory from the logs, and
verify its guest has exited and private storage has been cleaned up.
Use `rmdir` only on the original empty marker for that slot. Never remove
a changed or nonempty marker or delete the pool recursively. If ownership
or cleanup cannot be established, leave it quarantined.

## What a fresh guest is, and is not

A disposable worker gives each lease a new simulator or emulator and deletes it afterwards. Fleet
reports that as the capability `single_use`, `isolation=single_use` and
[`retention=discarded`](fleet-device-control.md#what-the-mac-measures). It is not a fresh machine:

| | New for each lease | Shared with the Mac and later leases |
| --- | --- | --- |
| iOS simulator | Its apps, app data, settings and keychain | The macOS account its apps run as, with that account's files (unless it runs [in a sandbox](#simulators-in-a-sandbox)), the runtime, the network and the kernel |
| Android emulator | Its disk: apps, data and settings | The emulator program, the system image, the SDK, ADB, the network and the macOS account that runs them |

A worker that starts from a [saved device](#save-a-device-you-set-up) gives each lease a new copy of
it, with the accounts and data saved in it. An app in a simulator is a process of the Mac. An Android guest runs in a virtual machine for its
emulator, but the worker, its tools and its files are outside it, on the Mac. So
`--require isolation=vm` matches no device. For jobs that must not share a machine, give each group
its own Mac or macOS installation, with its own token. See
[what an installed build can reach](fleet-security.md#what-an-installed-build-can-reach).

## Book a device that leaves nothing behind

For an app or an account that nobody else may see, ask for retention `none`:

```sh
request=$(tether-fleet bookings new-id)
tether-fleet bookings create "$request" --platform ios --retention none --lease-seconds 600 --wait-seconds 120
tether-fleet bookings wait "$request"
tether-fleet device connect private --booking "$request"
tether-fleet device disconnect private
tether-fleet bookings status "$request"
```

`device connect`, `flow run --hub` and `tether-fleet run` take `--retention none` too, and an agent
passes `"retention": "none"` to `connect_device`. It does three things:

- **Only a device that is deleted afterwards fits**: a disposable worker whose Mac measured
  `retention=discarded`. An operator's label is not enough, and a worker from before this feature does
  not fit. When there is none, the booking is refused with `requirements` or `unreported`.
- **Nothing of the hold is stored or shared.** The hub refuses the live view, recordings, screenshots,
  the results and errors of flows, and everything else that would keep something of the device, each
  with the code `nothing_kept`. The Mac refuses live views and recordings as well. `flow run` and `run`
  do not record a run, and take no `--share-…` option. The hub's history counts the booking as it
  counts everyone's, without its label and its run.
- **The receipt says whether the device is gone.** `retention` is `none`, and `deviceDeleted` is `yes`
  once the Mac said that it deleted the device, or `unconfirmed` when it did not say so within two
  minutes. `release` is `done` only with that word. For `unconfirmed`, see
  [Verify retirement](#verify-retirement).

What you ask for yourself still reaches you: `device screenshot`, `device logs`, crash reports,
`device files` and what your tools read over `device adb` go to your computer, and the hub keeps no
copy. A secret from `bookings handover` opens
the same booking with the same retention.

Three things stay. A build you installed stays in the hub's library, for as long as the library keeps
it. The booking itself stays in the hub's memory for an hour and the count of it in the history. And
the hub knows a device by the id a report names: a program that reports a picture of this device under
another device's name is not found out. Because a report may name no device, the hub also refuses such
a report, and live views without a run, from an account that holds a device with retention `none`.
That rule goes by the account that booked: after a handover, reports the other side sends from an
account of its own without naming the device are kept.

## Disposable workers

**Single-use iOS simulator (experimental).** Use a dedicated macOS account and
an isolated test hub. Without [pool restrictions](fleet-device-control.md#restrict-device-control-by-pool),
any enabled device-control token on the hub can take the first lease.
In Simulator, turn off **Edit → Automatically Sync Pasteboard** before
launch. Keep this setting off for the worker's entire lifetime. The daemon
checks at startup, before boot, before advertising and when opening a session.
While serving a dedicated simulator it also polls about once per second.
A missing, unreadable or unrecognized preference is treated as sync enabled.
Use Simulator's menu or set the preference as a boolean on the dedicated account.
If it detects sync, the daemon disconnects, attempts retirement and exits
with an error without replenishing the worker. Check for confirmed retirement
before restarting. It leaves the Mac preference unchanged. Polling cannot
prevent clipboard exposure between checks or detect every brief change.
Use a dedicated Mac account with sync disabled and no sensitive clipboard
contents.
Unset `TETHER_SIM_DEVICE_SET` and
omit `--device-set`. Choose exact installed identifiers from
`xcrun simctl list devicetypes` and `xcrun simctl list runtimes`.

```sh
# Supply the host credential in TETHER_HUB_TOKEN.
tether serve --hub https://hub.example.com --fleet-agent-access --fleet-agents-only \
  --state-dir "$HOME/Library/Application Support/Tether/ci-worker-1" \
  --fleet-simulator com.apple.CoreSimulator.SimDeviceType.iPhone-17@com.apple.CoreSimulator.SimRuntime.iOS-26-3
```

Add `--port 0` when another worker or your own `tether serve` runs on the same Mac:
only one process can use the usual browser port.

Use a separate private state directory (mode `0700`, owned by the daemon
user) for each dedicated worker. The daemon locks this directory across
all generations and verifies its identity before provisioning each device.
Both dedicated providers use this lock. Existing `FleetAVDs` blocks iOS,
and an existing `FleetDevices` directory, even empty, blocks Android.
Use a fresh directory when changing platforms. Keep developer and
dedicated state separate. Updated developer daemons take a shared lock on their
state directory, so they cannot run there alongside a dedicated worker.
Older daemons do not participate. Stop them before assigning a worker
directory. A lock does not remove data left by previous processes.

The daemon locks the private `FleetDevices` directory under its state directory,
requires an empty simulator set and exposes only the newly created simulator.
Before advertising the worker, the daemon opens both the simulator UUID
directory and its `data` directory without following links. It checks both
identities before admission, boot, session open and deletion. Extra UUID entries, including links and devices hidden from
the runtime inventory, block new access. Fleet can still retire its original
device if its identity is intact. Unexpected entries prevent cleanup confirmation.
After CoreSimulator acknowledges deletion, Fleet waits up to 120 seconds for
macOS to report removal of both original directories, then checks the inventory
and storage again. Allow time for the provider call and final checks as well
when setting a supervisor shutdown deadline. The worker accepts no sessions
during this wait and never resends the delete request. Moving either directory or deleting a replacement cannot
satisfy this check. If confirmation fails, the worker keeps its cleanup
marker and any pool reservation for operator review.

After `simctl bootstatus`, a simulator has 150 seconds in total
to show its first framebuffer and pass the SpringBoard check. Each check
can use up to 120 seconds. For example, if the display takes 50 seconds,
the interface has 100 seconds left. Shared and dedicated simulators have
the same limits. The overall Fleet boot deadline still applies.
A blocked provider call can return late. Fleet rejects a late result.
The SpringBoard check passes once accessibility names the app in front. Some
simulator boots never name one although the home screen is up. Once
accessibility has answered that no app is in front, the check also passes when
something on the screen answers an accessibility hit test.

An Android emulator is offered once its real home screen is in front. Android
says it finished booting some seconds before that, on a busy machine more than
twenty, while it still unlocks its user and sets the device up. An app started
in that time does not come up or ends behind the home screen.

Existing tool approvals still apply. A single device lease covers one connected
agent or suite. Even a release before boot consumes the worker. A later command
needs a new worker, with a new device ID. Wait for the daemon's retirement message
and successful exit before considering cleanup complete. A runner's release
acknowledgement alone does not establish deletion.

For automated supervision, capture the daemon's `--json` output in a
private log. Each `provisioned` event identifies a fresh `worker_generation`
UUID. Match `warmed` (when present) and `retired` by that field. A
`cleanup_unconfirmed` event means the daemon could not confirm retirement.
Missing terminal events also require inspection, including after process
loss or truncated logs. A failure before provisioning may leave private
storage without a generation event. Check the process exit status and
[worker diagnostics](fleet-cli.md#check-a-host-locally) before restarting.
The UUID only correlates log events and grants no device access.

For either disposable worker, add `--fleet-worker-idle 15m` to retire an unused
device. The timer starts just before connecting to the hub, so offline time counts.
Choose 10 seconds to 24 hours using `s`, `m` or `h`. Without this option the
worker waits indefinitely. The first Mac grant cancels this timer. Refused claims
do not extend it. Active sessions keep their existing expiry and disconnect rules.
Shared hosts reject the option.

Add `--fleet-worker-warm` alongside `--fleet-worker-idle 15m` to boot one
fresh private device **before** advertising it to the hub. This consumes host
capacity even if no job arrives. The daemon verifies that the private inventory
contains only the expected booted device and reports `warmed` with `boot_ms`
before starting the idle timer. This measures boot and inventory checks,
excluding provisioning and hub connection. A failed warmup triggers retirement.
A boot that is not over after two minutes logs `boot_stalled` once, with its `stage`, and goes on.
So does making the device after a minute (`creation_stalled`) and deleting it after two
(`cleanup_stalled`).
A minute after the device is ready the daemon measures for five seconds how much processor time
its processes use, unless someone took it, and logs `idle_cpu` with percent of one core as `cpu`.
By default the daemon exits after one lease or idle expiry. Leave the flag
off to boot on demand.

If the warm-up boot finds that the simulator's data folder is gone, the worker
erases the simulator it created, once, and boots it again: nobody can hold it
yet. It never erases any other device. On a Mac that only runs workers, add
`--recover-simulators` so a worker may also end a broken simulator service while
no simulator, `xcodebuild`, Simulator or Xcode's Device Hub is in use. See
[Simulators on a Mac](fleet-troubleshooting.md#simulators-on-a-mac).

**Memory pressure.** A warm worker checks macOS memory pressure every
three seconds while awaiting its first lease. If pressure is critical, or at
the level `--warm-pressure` names (`off`, `warn` or `critical`), it can withdraw
the unused guest early. It makes no guest while the pressure is that high, or while less
memory is free than `--warm-free-memory` asks for (a percentage, off by default): it
prints `warm_waiting` once and starts as soon as there is room. `--pressure` sets the level
at which any worker's device is refused, also a cold one's. The worker rechecks its private
device and pressure before it seals admission. A claim that won first
keeps its lease. Shared devices and cold workers are ineligible.

`tether-fleet worker run` has its own rule for its slots: it starts nothing ahead of a booking from
the first warning on, unless its workers file [says otherwise](#what-the-supervisor-does). `pressure` and
`free_memory` in the file go to its workers as `--warm-pressure` and `--warm-free-memory`, also on Linux.

Workers sharing one pool directory retire at most one guest at a time
for pressure. Separate pools and standalone workers decide independently.
A persistent critical reading can retire more guests in sequence. Look
for `worker_pressure` followed by `retired`. Only confirmed retirement
releases the slot. A worker reclaimed before first use exits without
replenishing. Use `JOBS=4 bash Scripts/test-flow-live.sh android-pressure`
to exercise this on a disposable emulator with simulated pressure.

**Bounded replenishment (experimental).** To serve a short sequence of CI jobs,
append `--detached --fleet-worker-warm --fleet-worker-idle 15m --fleet-worker-limit 4`
to a disposable worker command. Choose a total count from 1 to 16 including
the first device. This operator limit bounds sequential provisioning in one
daemon. At most one of its devices is offered at a time. After a claimed
device retires successfully, the daemon disconnects between leases and
provisions a fresh device with a new ID. Expect a gap while it boots.
Wait for a new inventory entry and use its current revision. Never resubmit
an action whose dispatch result is unknown.

An idle expiry or pressure retirement ends the sequence. Errors during provisioning or
retirement also stop the sequence. Check for `retired` before each
`replenishing` event and for successful exit after the last retirement.
Never run a restart loop over unconfirmed cleanup. The host token and
daemon state directory are shared across this sequence. Use a single
trust domain and separate dedicated Mac accounts for unrelated teams.
Host files and services remain outside the disposable device boundary.

For `tether-fleet run` on the same Mac, set `TETHER_SIM_DEVICE_SET` **only in
the runner environment** to the absolute path of `FleetDevices` in the daemon
state directory. Native identity checks then query that set. The child driver
must support custom device sets too. For example, pass
`--set "$TETHER_SIM_DEVICE_SET"` before the `simctl` subcommand and use the
assigned `TETHER_DEVICE_ID`. Tools limited to the default device set may fail.

An updated Tether backend opening a custom set through `--device-set`
or `TETHER_SIM_DEVICE_SET` takes a shared directory lock. Other shared
backends can still open the same developer set. A dedicated worker needs
exclusive access. If a shared backend is still connected, close it before
starting the worker. A leftover cleanup marker also blocks shared access.
This coordination does not restrict Xcode, native drivers or older builds.

Fleet creates a private `.tether-pending` directory inside the set before it
asks CoreSimulator to create a device. Keep both the set and marker private
to the worker account. Replacing the marker with another directory or
granting group or other access blocks retirement. The worker checks the
original marker identity and removes the marker after a successful
delete and an empty inventory check. If the same simulator briefly remains
in the inventory after a successful delete, Fleet checks again after 100,
200 and 400 ms. A missing delete acknowledgement keeps the worker in
quarantine even when the inventory looks empty. Fleet never sends that
deletion a second time. Process exit alone leaves the marker in
place, even if CoreSimulator temporarily lists no devices.

If startup reports leftover devices or unconfirmed cleanup, stop other workers
using that state directory and inspect `xcrun simctl --set "$STATE/FleetDevices" list devices`, where `STATE`
is the configured state directory. Compare the identifier with the creation log.
If the daemon reported a replaced directory, keep the worker offline for
inspection. A matching UUID alone cannot establish ownership after replacement.
Otherwise, verify ownership against the log before shutting down and
deleting that specific disposable UUID in the private set. Check the inventory
again and inspect the directory for unlisted UUID entries. Only after
confirming the set is empty and no provisioning or cleanup
is still in progress, run `rmdir "$STATE/FleetDevices/.tether-pending"` if
present. Keep the worker offline if ownership is uncertain or the marker
is unexpected or nonempty. Fleet never adopts an orphan
from an earlier process. This preview has no automatic crash recovery
or guarantee of isolation from host services and other OS users.

**Single-use Android emulator (experimental).** On a dedicated Mac account
with a separate test hub, choose an installed native system image and a Tether
profile. The example uses the phone profile and API 35 on Apple silicon.
Set `TETHER_HUB_TOKEN` for this worker. Unset `TETHER_SIM_DEVICE_SET`.
Omit `--boot-avd` and `--fleet-simulator`.

```sh
tether serve --hub https://hub.example.com --fleet-agent-access --fleet-agents-only \
  --state-dir "$HOME/Library/Application Support/Tether/android-worker-1" \
  --fleet-emulator phone@system-images/android-35/google_apis/arm64-v8a/
```

The daemon creates a UUID-named AVD in a new `FleetAVDs` directory under
its state directory. Use a separate state directory per worker. A token
authorized for the worker can consume the lease even before boot.
[Restrict access by pool](fleet-device-control.md#restrict-device-control-by-pool). The worker
uses a headless child with snapshots disabled and requires authenticated gRPC.
It checks the child process and listening ports before opening a session.
Agent approvals still apply.

Until the first successful child launch the private AVD must contain only
the generated `config.ini`. The daemon checks both generated files, their
identities and the directory before a claim and immediately before launch.
Unexpected userdata, a changed configuration or a replacement file blocks
use and retirement. Never-launched workers remove only their own generated
files. A launched emulator can write additional files, so retirement clears
its verified private directory after confirming shutdown. If retirement
fails, keep the worker offline and inspect the entire home before recovery.
Never copy a developer AVD or restore a backup into a reserved worker slot.

Upgrade all Tether apps and daemons on the worker Mac. Older shared
backends can discover running guests across AVD homes. Updated shared
backends exclude `Fleet-CI-<UUID>` and `TetherTest-Fleet-CI-<UUID>` from
device lists, direct control and AVD management. A developer AVD with one
of these exact IDs will also be hidden. Use another ID for developer AVDs.
Only the dedicated backend checks ownership of the worker process.
These filters do not isolate the Android SDK, ADB or other software running
under the same account. Keep unrelated users and jobs on separate accounts.

The emulator runs in a sandbox (`sandbox-exec`) that allows everything but
connections to the Mac itself and IPv6, so an app in it reaches neither another
emulator's console, adb or gRPC port nor an adb server at `10.0.2.2`. Only
port 8081, for a Metro bundler on the Mac, port 53 and two ports of the
emulator's own (its console port + 4000 and + 4001) stay open. A rule in Android
closes its adb daemon to the apps on it. The worker sets the rule before it
offers the device and looks for it every 30 seconds; without it the device is
not offered, or is stopped, as is one that does not answer five looks in a row.
See
[What a leased app can reach](fleet-configuration.md#what-a-leased-app-can-reach).
What follows from this:

- The emulator has a temporary folder of its own.
- It has an adb key of its own as well, which is deleted with it. Whoever is root in the guest could
  answer in place of its adb daemon and choose what the other side signs; with the Mac's own key that
  would open every other device that trusts it. A Play Store image gives nobody root and does ask
  for a key, so its emulator keeps the Mac's (`~/.android/adbkey`), with which the adb server of
  `tether-fleet run` signs in.
- It has no Bluetooth. The emulated radio is a program the sandbox keeps it from,
  and Android's Bluetooth app crashes without one, with a dialog in front of the
  app under test. So the worker disables that app before it offers the device:
  Bluetooth stays off, whoever turns it on.
- Restarting Android ends the emulator, and with it the lease.
- The emulator does not announce itself to an adb server. `tether-fleet run`
  tells the one it uses. For adb commands of your own, start the adb server after
  the emulator, or run them through `tether-fleet run`.

Dedicated workers require an Android Emulator supporting
`-idle-grpc-timeout` (tested with 37.3.10). The daemon requests a 120-second
gRPC idle timeout and sends authenticated status requests every 30 seconds
while it can verify the child. This lets an idle emulator shut itself down
after daemon loss. The emulator always uses the home folder of the worker's
macOS account, also when `HOME` names another one. Its output goes to
`emulator-<console port>.log` in `~/Library/Caches/dev.tether.android`,
which "The Fleet emulator exited with status …" names. Other gRPC activity may delay shutdown. An unresponsive
worker can lose its guest even if a native job is still running.
Never use elapsed time as proof of shutdown. Existing developer AVDs
keep their original launch settings.

For a native suite on this Mac, set `ANDROID_AVD_HOME` **in the runner
environment** to the absolute path of `FleetAVDs` inside the daemon state
directory. Run `tether-fleet run` as the same macOS user with the same
Android SDK and platform-tools. Before boot the runner matches the private
AVD name. After boot it checks the local emulator and supplies the assigned
serial in `ANDROID_SERIAL`. Never hardcode a port.

If a lease ends during a cold boot, the Android worker cancels the pending
start and waits for the child to stop. A failed stop or changed AVD identity
blocks reuse. After release, wait for the retirement event and a successful
daemon exit.
To inspect cleanup markers locally, run
[`tether-fleet doctor worker --state-dir "$STATE" --json`](fleet-cli.md#check-a-host-locally)
with the absolute daemon state directory. An active worker can also
have a marker. If `FleetAVDs` already exists, the worker refuses to start. Keep that worker
offline until an operator has verified the creation log, stopped any remaining
owned emulator and inspected the directory. Never point this directory at a
developer AVD. Host clipboard behavior, shared host services and recovery after
a crash still need validation. Use synthetic data only.
