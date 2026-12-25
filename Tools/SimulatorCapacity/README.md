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

## Run several unattended

`run-all.py` runs a list of measurements one after another, each when the Mac is quiet, so they
can run while nobody uses it:

```sh
python3 -I Tools/SimulatorCapacity/run-all.py --detach --results capacity-results \
    --boot-command Packages/TetherSimulator/.build/debug/tether-sim \
    --run "com.apple.CoreSimulator.SimRuntime.iOS-27-0,iPhone 17,full,24" \
    --run "com.apple.CoreSimulator.SimRuntime.iOS-27-0,iPhone 17,slim,24"
```

Start it outside any simulator session or `heavy.sh`. For each run, in order, it:

1. waits, holding no lock, until the Mac has been quiet for 10 minutes without a break: memory
   pressure normal, swap not growing (`--swap-tolerance-mb`, 64), Memory Used at most
   `--max-used-gb` (12), no build holding the `heavy.sh` lock and at least `--min-disk-gb` (20)
   free;
2. makes the run's devices with `devices.py` (cap plus one), measures with `capacity.py` in its own
   `with-simulator.sh --no-boot` session wrapped in `heavy.sh`, and deletes the devices, so the
   locks are held only for the run itself;
3. waits for memory pressure to return to normal.

It writes as it goes into the `--results` folder: `progress.log`, a JSON file and a log for each
run, and `runs.csv` with one line per finished run, so whatever was measured survives a crash.
After `--max-wait-hours` (12) of waiting for quiet it gives up and writes the quietest moment it
saw to `best-baseline.json`.

`--detach` starts it in the background under `caffeinate -i`, which keeps the Mac from idle
sleep (the display may still sleep), and returns. To stop it, send SIGTERM to the process in
`runner-python.pid`. On a signal or an error it stops the measurement under way, which shuts its
devices down, then deletes every device it created, and only those. If the Mac sleeps during a
run anyway (the wall clock moves on while the monotonic one stands still; `pmset -g log` is quoted
as evidence), the run is set aside as `.discarded-sleep.json` and repeated, up to
`--sleep-retries` (2) times. A run whose measurement finds the Mac busy again before its baseline
is repeated the same way.

To try it without booting anything, pass `--dry-run` (devices without their first boot) and a boot
command that only prints a line such as `booted test full in 2 seconds`, with short waits
(`--quiet-minutes 0.2 --poll 3 --settle 5`) and `--allow-builds`.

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

- "used +MB" is how much Memory Used grew since the previous row: the simulator's cost as the Mac
  sees it, plus or minus whatever else changed during that minute. Measured on a quiet Mac it is
  the main per-simulator cost, and it says how many will fit.
- "sim MB" is phys_footprint summed over the simulator's processes. Memory that several processes
  share is counted once for each of them, so the sum is larger than what the simulator takes from
  the Mac, often several times larger. It is an upper bound, and it compares simulators and boot
  modes with each other.

`--output` writes everything as JSON, or only the rows as CSV when the name ends in `.csv`. The
JSON also holds the baseline and the median footprint per simulator.

The number depends on what else the Mac is running. Apps, builds and other simulators use the same
memory, and macOS compresses and swaps before it reports pressure, so a run on a busy Mac fits
fewer. Note what was running (the baseline's process list helps) next to the number, and compare
runs made under similar conditions. For a rough estimate on another Mac, divide the memory it can
spare by the median "used +MB".

## Delete the devices

```sh
python3 -I Tools/SimulatorCapacity/devices.py delete capacity-27.txt
```

It deletes exactly the devices in the list, refuses any whose name does not start with
`TetherTest-`, and removes the list.

## Draw the README's chart

`chart.py` draws the chart in the repository's READMEs from the figures in
[docs/benchmarks.md](../../docs/benchmarks.md#slim-simulators). Change its numbers with that table and run
`python3 Tools/SimulatorCapacity/chart.py`.
