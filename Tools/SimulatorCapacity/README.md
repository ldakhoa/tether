# How many simulators fit

`capacity.py` counts how many iOS simulators this Mac can run at once before memory runs short.
It boots the devices one at a time through Tether's `tether-sim`, full or slim (Tether turns off
optional background services before a slim boot), waits after each boot, records memory, and
stops at the first sign of trouble. `devices.py` makes the devices and deletes them afterwards.

Both need only the Python 3 that comes with Xcode. Run them from the checkout root.

## Build the boot command

```sh
(cd Packages/TetherSimulator && ../../Scripts/heavy.sh swift build -j 8 --product tether-sim)
```

The measurement runs `Packages/TetherSimulator/.build/debug/tether-sim boot <udid> [--slim]`.
Build before the run: nothing is built while it holds the locks.

## Make the devices

Pick one iPhone model and one runtime (`xcrun simctl list runtimes` and `xcrun simctl list
devicetypes` list them). Make as many devices as the most you expect to fit, plus one:

```sh
python3 -I Tools/SimulatorCapacity/devices.py create Capacity-27 "iPhone 17" \
    com.apple.CoreSimulator.SimRuntime.iOS-27-0 25 capacity-27.txt
```

This creates `TetherTest-Capacity-27-1`, boots it once (inside `Scripts/with-simulator.sh`) so its
first-boot setup is done, shuts it down, and clones it into `TetherTest-Capacity-27-2` and onwards.
Clones share the unchanged data on APFS, so 25 of them take little disk, and none of them repeats
the first-boot work during the measurement. The identifiers go into `capacity-27.txt`.

## Run it

```sh
Scripts/with-simulator.sh --no-boot "$(paste -sd, capacity-27.txt)" \
    Scripts/heavy.sh python3 -I Tools/SimulatorCapacity/capacity.py --mode full \
    --output capacity-27-full.json Packages/TetherSimulator/.build/debug/tether-sim
```

`with-simulator.sh --no-boot` takes the simulator slot and the device locks and leaves the devices
shut down; `heavy.sh` keeps builds from starting during the measurement. The order matters:
simulator slot first, then heavy. The tool refuses to run outside both.

What it does:

1. Waits until macOS reports normal memory pressure (up to `--baseline-wait`, 600 s), then records
   a baseline: pressure level, free memory percentage (`memory_pressure`), Memory Used as Activity
   Monitor counts it (app memory, wired and compressed, from `vm_stat`), swap used, compressor
   size, free disk, the load average, other simulators already booted, and the ten processes using
   the most memory.
2. Boots one device with `tether-sim boot`, and checks that it came up in the mode asked for. A
   device that boots full in a slim run (or slim in a full run) ends the run with an error, so a
   result is never mislabelled.
3. Waits `--settle` seconds (60), checking every 5 s (longer while a warning is still open), then
   records the same values plus the phys_footprint (the MEM column of `top`) summed over each
   booted simulator's `launchd_sim` and everything it started, for the new device and for all of
   them together.
4. Repeats with the next device until the first of:
   - a memory pressure warning that lasts `--warning-hold` seconds (10); at critical every device
     is shut down at once. A warning that passes sooner is logged and counted in the results, and
     no boot starts until it has passed;
   - swap grown by more than `--swap-growth-mb` (1024) since the baseline;
   - free disk below `--min-disk-gb` (10);
   - a boot that fails or takes longer than `--boot-timeout` (300 s);
   - `--cap` simulators (24), or no more devices.

It checks the same limits while a device boots, and shuts down every device it started a boot on
before it exits, also after an error, Ctrl-C or `kill`. `with-simulator.sh` shuts them down again
when the session ends.

Do the full and slim runs in separate sessions, so other people can take the slot in between, and
let memory pressure return to normal before the next run.

## Read the result

One row per simulator booted, then a summary:

```text
  #   boot s   pressure   free %   used MB   used +MB   swap +MB   compr MB   disk GB   sim MB   all sims MB
  1        …     normal        …         …          …          …          …         …        …             …
  2        …     normal        …         …          …          …          …         …        …             …
...
per simulator (median): footprint … MB, Memory Used +… MB; footprint of all at the stop … MB; free at the baseline …%
N simulators fit (stopped by: memory pressure warning after the N+1th)
```

The last device booted is the one that tipped the Mac over, so it does not count: when the
(N+1)th brings the warning, N fit. "the cap of 24" means nothing went wrong before the cap.

Two columns give a simulator's memory, and they answer different questions:

- "sim MB" is phys_footprint summed over the simulator's processes. Memory that several processes
  share is counted once for each of them, so the sum is larger than what the simulator takes from
  the Mac, often several times larger. It compares simulators and boot modes with each other.
- "used +MB" is how much Memory Used grew since the previous row: the simulator's cost as the Mac
  sees it, plus or minus whatever else changed during that minute. It says how many will fit.

`--output` writes everything as JSON, or only the rows as CSV when the name ends in `.csv`. The
JSON also holds the baseline and the median footprint per simulator.

The number depends on what else the Mac is running. Apps, builds and other simulators use the same
memory, and macOS compresses and swaps before it reports pressure, so a run on a busy Mac fits
fewer. Note what was running (the baseline's process list helps) next to the number, and compare
runs made under similar conditions. The per-simulator footprint is the steadier figure: divide the
memory you can spare by it for a rough estimate on another Mac.

## Delete the devices

```sh
python3 -I Tools/SimulatorCapacity/devices.py delete capacity-27.txt
```

It deletes exactly the devices in the list, refuses any whose name does not start with
`TetherTest-`, and removes the list.
