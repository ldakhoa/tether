# MirrorBench

Measures how evenly, how soon and at what cost the frames of a live mirror reach a Mac's display. It
plays the same frame times through several ways of showing them, so that a change to the mirror can be
judged by its numbers and not by an impression.

The frames are made up. Their times come from a profile with a fixed seed, or from a recording of a
real device's frame times (`--recording`), which `tether-physical mirror-stats <device> --timings
run.csv` in [`Packages/TetherPhysical`](../../Packages/TetherPhysical) writes while something moves on
the device. What the tool says about a mirror's pacing holds for a device whose frames arrive like
that; it says nothing about how long a device takes to capture, encode or send them.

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
| cost, late | How long the hand-over call took, and how long after its planned time it began. A frame also begins late while it waits for the window server to take the one before it. |
| CPU, energy, footprint | Of this process, which includes drawing the number into each picture. The window server's CPU time is next to it, from `ps`, and how busy the GPU was with everything that runs on the Mac. |

Medians, 95th and 99th percentiles and the worst case are over the frames of a run. `summarize` shows the
median run of each path, and the lowest and highest in brackets. `--out` also writes a CSV with every
frame's times.

## On the display

`--display` finds out which refresh first showed each frame, without a capture. When another picture
takes the place of one, the window server lets go of the old one's surface as soon as it has made a
picture of the display without it, or at once if it never drew it. The tool looks ten times in a
millisecond which surfaces are still in use. Of a frame drawn with Metal the system says when it was
shown; the AVFoundation path has no such numbers.

It counts frames that no refresh showed (*dropped*), and refreshes for which a frame stayed although the
device had drawn the next one long enough before them (*repeated*; a picture that stands still does not
count). Every frame that arrived after the warm-up is looked for, but for the last five, which may still
have been on their way when the run ended: a mirror that stops at any time loses the rest. It times each frame from its arrival to the first refresh that showed it. Read that latency
together with the losses: a frame that is lost had come early in its refresh and would have waited
longest, so a path that loses many looks quicker.

- The window server draws only what can be seen, so no other window may cover this one. Find it a free
  place with `--at`. A single point of its top edge is enough, for example under a transparent menu bar.
  The window server then has almost nothing to draw, so it does less work, and is done sooner, than
  for a mirror in full view.
- The looking takes processor time. Measure CPU and energy in runs without `--display`.
- On a display with a variable refresh rate the refreshes are taken to follow each other as fast as they
  can. While it runs slower, a frame can seem to be shown sooner than it was.

`--glass` checks these numbers with a capture of the part of the display where the window is, by the
number in each picture (Screen Recording permission is needed). It refuses to while a window of another
app lies over this one, and ends the run when one gets there. The display is captured and not the window: for a capture of one window the
window server makes a picture of its own, later in the refresh, with newer frames in it than anyone
sees. A display with a variable refresh rate runs at its highest for as long as it is captured.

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
is touching the device: frames are then shown as they come, and not held for an even rhythm.
`--unstamped` keeps from it when the frames were drawn, which a simulator does not say.

## Checking the counting

`swift test` in this folder checks the counting itself, on made-up runs that lose frames in known places.
