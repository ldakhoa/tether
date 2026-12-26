# Simulator sandbox check

An app in an iOS simulator is a process of the macOS user who runs the simulator, so it can reach
that user's files, programs and `localhost` ports. This tool shows what exactly, for an ordinary
simulator and for one in Tether's sandbox
([SimSandbox](../../Packages/TetherSimulator/SimSandbox/README.md)).

- `Probe.m` is an app that tries to reach things outside its simulator and writes down what
  happened. It touches only what `measure.py` made for it, and counts folder entries without
  noting a name.
- `measure.py` boots a simulator with or without the sandbox, runs the app and reports. It asks the
  kernel about every process of the device itself, apart from the check Tether makes.
- `tether-check.sh` uses the booted simulator through Tether: a screenshot, the elements, a tap and
  a recording.

It needs two simulators named `TetherTest-...` that you created. The second is never booted: the app
tries to read a file in its data folder.

```sh
(cd Packages/TetherSimulator && ../../Scripts/heavy.sh swift build -j 8 --product tether-sim)
Scripts/heavy.sh Scripts/build-sim-sandbox.sh
work=$(mktemp -d /tmp/simulator-sandbox.XXXXXX) && mkdir "$work/build" "$work/results"
Scripts/heavy.sh Tools/SimulatorSandbox/build.sh "$work/build"
Scripts/with-simulator.sh --shared --no-boot <udid>,<other udid> \
    Tools/SimulatorSandbox/measure.py probe "$work/build" "$work/results" --sandbox \
    --then Tools/SimulatorSandbox/tether-check.sh Core/build
```

Leave out `--sandbox` to see an ordinary simulator. `measure.py time` compares how long a boot takes
and how much memory the device uses; run it without `--shared`.

What the sandbox refuses and what it does not is in the
[security guide](../../docs/fleet-security.md).
