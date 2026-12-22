# Timing of recipes and saved devices

`measure.py` compares how long a lease waits for a device that a
[disposable worker](../../docs/fleet-disposable-workers.md#disposable-workers) makes from a recipe with
one it copies from a [saved device](../../docs/fleet-disposable-workers.md#save-a-device-you-set-up). It
needs only the Python 3 that comes with Xcode.

It starts one worker at a time and books it, ten times for each of three ways: a recipe booted by the
lease, a copy booted by the lease, and a copy booted before it. The ways take turns. For each it
reports the median and 90th percentile of the time from the booking to the held device, the failures,
how long the worker took to offer the device, and the memory of the device's own processes. A way
that never succeeded leaves no table, only the rows in the output file.

## Prepare

Use a pool with one free slot and a hub on this Mac that no other device or person uses. Prepare the
saved device from the recipe you compare it with, and set up in it what your jobs would otherwise do
themselves.

```sh
make core
tether-fleet baseline create "$pool" phone@1 --ios "$type@$runtime"
tether-fleet baseline prepare "$pool" shop@1 --from phone@1 --install build/Shop.app
tether-fleet baseline save "$pool" shop@1
```

Give the script a host token and a device control token of that hub in its environment, which is
where other programs of your user can read them; make both for this run and revoke them after it.

## Run

```sh
export TIMING_HOST_TOKEN=... TIMING_DEVICE_TOKEN=...
Scripts/heavy.sh python3 -I Tools/BaselineTiming/measure.py --hub http://127.0.0.1:48641 \
    --pool "$pool" --platform ios --recipe phone@1 --saved shop@1 --output timing.json
```

Nothing else should use the Mac meanwhile; `heavy.sh` keeps builds away. In this repository also take
the simulator slot first, with a `TetherTest-` device of your own that stays shut down:
`Scripts/with-simulator.sh --no-boot <udid> Scripts/heavy.sh ...`.

The script never kills a worker, because a killed one could not delete its device. When a worker does
not confirm that it did, the run stops and names the folder to inspect.
