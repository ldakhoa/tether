# MirrorBench

Measures how evenly, how soon and at what cost the frames of a live mirror reach a Mac's display. It
plays the same frame times through several ways of showing them, so that a change to the mirror can be
judged by its numbers and not by an impression.

The frames are made up. Their times come from a profile with a fixed seed, or from a recording of a
real device's frame times. What it says about a mirror's pacing holds for a device whose frames arrive
like that; it says nothing about how long a device takes to capture, encode or send them.

```sh
cd Tools/MirrorBench
../../Scripts/heavy.sh swift build -c release -j 8
../../Scripts/heavy.sh .build/release/MirrorBench --paths main,arrival,paced --out uneven.json
.build/release/MirrorBench summarize uneven.json
.build/release/MirrorBench --help    # every option, path and profile
```

A run opens a window behind all others that ignores the mouse, and never comes to the front. Hold the
build lock (`Scripts/heavy.sh`) while it measures: a build running at the same time shows up as
unevenness. Each line of the output ends with the load average, for spotting that.

Compare paths within one call, over several rounds (`--rounds 10`). Every round plays one seed through
each path in turn, so whatever else the Mac is doing falls on all of them alike.

`--mirrors 4` shows four devices next to each other. Each has frames of its own that arrive at another
part of the display's refresh, and is measured by itself; the resources are those of all together.

## What is measured

Times are on one clock. The *source time* of a frame is when the device drew it, its *arrival* when it
was ready on the Mac, and the *hand-over* when the system had been given it to show. The warm-up
(`--warmup`, 3 seconds) is played and not counted.

| Number | Meaning |
|---|---|
| missed | Hand-overs put on the refreshes of an ideal 60 Hz display: of those that fall on the same refresh, only the last is seen. Per 1,200 frames, as the mean over 64 places of the refreshes, and at the worst place. This is a model of a display, not a count of what one did. |
| skipped | Frames never handed over, because a newer one came due with them. Per 1,200. |
| jitter | How far a hand-over is from the device's own rhythm: from the straight line through all of them against the source times, which takes out the steady delay and the difference between two clocks. |
| step jitter | How much the time from one shown frame to the next differs from the time between drawing them. |
| latency | From arrival to the end of the hand-over. |
| first after a pause | The same for the frames that came after the picture had stood still, as the answer to a tap does. `--paths arrival,feed --profile taps` says what the schedule adds to a tap. |
| cost, late | How long the hand-over call took, and how long after its planned time it began. |
| CPU, energy, footprint | Of this process, which includes drawing the number into each picture. The window server's CPU time is next to it, from `ps`, and how busy the GPU was with everything that runs on the Mac. |

Medians, 95th and 99th percentiles and the worst case are over the frames of a run. `summarize` shows the
median run of each path, and the lowest and highest in brackets. `--out` also writes a CSV with every
frame's times.

## On the glass

`--glass` captures the tool's own window, and nothing else, to read from the number in each picture
which refresh showed it (Screen Recording permission is needed). It counts pictures that no refresh
showed (*dropped*) and refreshes that showed one again (*repeated*), and times each picture from its
arrival to the refresh.

The capture is work for the window server and moves the moment at which it collects the next refresh.
So compare paths by these numbers, and do not read them as what someone sees without a capture. On a
display with a variable refresh rate the capture itself misses frames; use a display with a fixed one.

## Long runs

A run of two minutes or more (`--seconds 1800`) is also measured minute by minute, to see whether
anything grows: the footprint, the wait before frames are shown, the frames lost. The tool takes the
memory for its own records before the run starts. Do not hold the build lock for that long. Builds
that run meanwhile then show in the times, but memory and waiting frames have to stay where they are.

## The paths

`main` is how the app showed frames before it had `FramePresenter`: on arrival, from the main thread.
`arrival`, `paced` and `steady` are the presenter (`Packages/TetherCore/Sources/TetherPresentation`)
without a schedule, with one, and with one that also knows the display. `feed` is `steady` with the
frames coming from a display's stream, which is what the app does. The Metal and AVFoundation paths
are there to compare with.

`--main-load` keeps the main thread as busy as an app's. `--touched` tells the presenter that someone
is touching the device, for the shorter wait that frames then get.
