# Tether for iPhone and iPad: findings from the real-device check

The goal was to run the app on an iPhone, over Wi-Fi, against `tether-remote-host` serving one
simulator on the Mac. The first attempt never got a test started on the phone. The second did:
**all three `LiveMirrorTests` passed on the iPhone over Wi-Fi.** This file says what ran where,
what the phone needs first, and what the run showed.

## What the phone needs before a UI test can run

- Developer Mode on, this Mac trusted, the phone unlocked and awake for the whole run.
- **Settings › Developer › Enable UI Automation** turned on. Without it iOS asks for the passcode
  on the phone as the test runner starts and gives up after a minute; `xcodebuild` then reports
  `Failed to initialize for UI testing … Timed out while enabling automation mode.` Nothing on the
  Mac can read or set that switch (`devicectl` has no command for it, and the device details
  report only the Developer Mode status), so a person has to be told. `Scripts/live-check-ios.sh`
  now recognises the failure, says what to do and stops.
- After that failure `xcodebuild` collects diagnostics, which asks for the Mac's password on the
  terminal and waits ten minutes. The script passes `-collect-test-diagnostics never`. That wait
  is probably also the "ten minutes without doing anything" of the first attempt.

Only the UI tests need the switch. The app itself needs none of this.

## What ran on the iPhone, over Wi-Fi

`Scripts/live-check-ios.sh` built and installed the app (automatic signing for the team named in
`TETHER_DEVELOPMENT_TEAM`, command-line overrides, nothing written to the project; the bundle
identifier `dev.tether.Tether.ios` was accepted, so `TETHER_IOS_BUNDLE_PREFIX` was not needed),
served the `TetherTest-Live` simulator with `tether-remote-host --only … --pair --verbose`, and
ran each test with a fresh pairing code:

| Test | How the Mac is reached | Result |
|---|---|---|
| `testPairByTypingTheCode` | no address: the Mac shows up in the list over Bonjour (1.1 s on this network), the test taps it and types the code | passed, 49 s |
| `testPairWithLaunchArguments` | code and the Mac's Wi-Fi address as launch arguments | passed, 40 s |
| `testPairByLink` | the Mac runs `devicectl device process openURL` with the `tether-remote://pair?…` link; the pairing sheet opens, the test taps Pair | passed, 73 s |

Each test paired, opened the simulator, saw frames, tapped, swiped three times up and down,
pressed Home, then quit the app and started it again without a code to reconnect with what the
first run stored. On the Mac, the host's log shows the pairing, the tap at `(340,434)`, the swipe
streams and `input: button home` for all three.

Numbers from the phone. Latency is from capture on the Mac to display on the phone, using the
protocol's clock offset. "Active" means the seconds in which at least one frame arrived.

| Moment | Frames a second | Median latency | Bitrate |
|---|---|---|---|
| First second after connecting | 1–2 | 17–137 ms (the opening keyframe is the slow one) | 0.1–0.7 Mb/s |
| While scrolling (4–9 active seconds) | 17–37 mean, 53–56 peak | 18–20 ms (worst 95th percentile 129–137 ms) | 3.2–8.5 Mb/s |
| Tap, scroll and Home together (7–10 active seconds) | 29–39 mean, 53–56 peak | 16–18 ms (worst 95th percentile 77–137 ms) | 5.5–9.1 Mb/s |
| Reconnect after a relaunch | | 1.1 s with an address, 4.3–4.4 s by choosing the Mac under "My Macs" | |

So Wi-Fi added about 5 ms to the steady-state latency of the same pipeline on one machine
(10–14 ms, below), and the peak frame rate is the same.

What else the run showed:

- **Bonjour works on the owner's Wi-Fi**: the Mac was listed 1.1 s after the list appeared.
- **A link opened from the Mac goes straight to the app's pairing sheet on a phone.** There was no
  "Open in Tether?" question (the simulator asks one).
- **No local-network prompt appeared**, so the permission had been given before this run. The
  test's handling of that prompt is still untried on a phone.
- **A person's finger works too.** During the second test someone touched the mirror on the
  phone. The host's log shows those touches arriving between the scripted ones: began, ended,
  cancelled, and two fingers down at once.
- **The scripted tap is only confirmed to have opened Settings in the first test**
  (`tether-sim foreground` reported `com.apple.Preferences`). Those finger swipes left the
  simulator's Home Screen on another page, so in the second and third tests the same tap landed
  on no icon and the swipe down that follows opened Search (`com.apple.Spotlight`). The check
  should put the simulator in a known state before each test.
- **On the link path the mirror appears about 20 s after Pair is tapped**, against 1 s on the
  typed-code path. The same 20 s is in the simulator-to-simulator times below (67 s against
  47 s). The cause is not known yet.

The app is installed on the phone (version 0.1.0). The UI test runner was removed after the run;
the older driver runner from `Packages/TetherPhysical` was there before and was left alone.

Not tried on the phone: scanning the QR code with the camera (needs a person), the iPad layout,
a hardware keyboard, and saving a screenshot to Photos (it would add to the phone's library).

### The first attempt

Installing worked while the phone was unlocked; the launch after it was refused because the phone
had locked itself in between. Later tries checked the lock state first and gave up after two
minutes locked: by the time the queued simulator session got its turn (the simulator slot is
shared, and waiting for it took about fifteen minutes) the phone was locked again. The next try,
with the phone unlocked, stopped at "Timed out while enabling automation mode" (above).

## What ran simulator to simulator (same Mac, so not Wi-Fi)

`tether-remote-host --only <simulator> --pair --verbose` served an iPhone 17 simulator; the app
ran on a second simulator. `LiveMirrorTests` passed in all three forms:

| Test | How the Mac is reached | Result |
|---|---|---|
| `testPairByTypingTheCode` | no address: the Mac shows up in the list over Bonjour (1.1 s), the test taps it and types the code | passed, 47 s |
| `testPairWithLaunchArguments` | code and `127.0.0.1:<port>` as launch arguments | passed, 38 s |
| `testPairByLink` | the Mac runs `simctl openurl` with the `tether-remote://pair?…` link; the simulator asks "Open in Tether?", the test taps Open, then Pair | passed, 67 s |

Each test, after pairing: the mirror appears, a tap on the Settings icon (the host's `--verbose`
log shows `touches began/ended (340,434)`, and `tether-sim foreground` then reports
`com.apple.Preferences`; a picture taken with `tether-sim screenshot` shows Settings open), three
slow swipes up and down (the log shows the touch streams), Home (`input: button home`), then the
app is quit and started again without a code. That reconnects with only what the first run
stored: at once when an address is given, otherwise by choosing the Mac under "My Macs" (4–5 s
including Bonjour). The app does not connect to a known Mac by itself on launch.

Numbers from those runs. They show what the pipeline does on one machine; the Wi-Fi figures are
above. "Active" means the seconds in which at least one frame arrived: the host sends a frame only
when the screen changes, so a still screen reads 0 fps and 0 Mb/s.

| Moment | Frames a second | Median latency | Bitrate |
|---|---|---|---|
| Still Home Screen | 0 | none | 0 |
| First second after connecting (the opening keyframe) | 2–3 | 135–150 ms | 0.7 Mb/s |
| While scrolling Settings (4–7 active seconds) | 6–25 mean, 21–56 peak | 10–14 ms (worst 95th percentile 150–170 ms, from the keyframe) | 0.6–4.4 Mb/s |
| Tap, scroll and Home together (7–10 active seconds) | 19–33 mean, 51–56 peak | 11–12 ms | 4.5–6.0 Mb/s |

The earlier live check's 55 fps is the peak here too. The mean is lower because slow swipes do not
change every frame.

## Bugs found and what was done

- **The frame statistics could not be read from a test.** The badge shows the last second only, so
  once a gesture ended it read "0 fps" and the numbers looked broken. Nothing was wrong with the
  counting. The app now keeps the last ten active seconds (`FrameStatsHistory` in
  `TetherRemoteClient`, with unit tests) and puts their summary in the badge's accessibility
  value; the visible badge is unchanged.
- **The test's frame figures were taken at the wrong time** (after the gesture); it now reads that
  summary, and `LiveMirrorTests` has the three paths above instead of one, with a relaunch step
  that did not exist before.
- **The simulator asks "Open in Tether?"** for a link opened from the Mac. The test answers that
  one prompt, and only when it names Tether. A phone does not ask for
  `devicectl device process openURL`.
- No protocol bug showed up. Nothing was changed in the Rust crates or the host.

## Running it on the phone

With the phone set up as described at the top, unlocked, on the same Wi-Fi as the Mac, and kept
awake for about five minutes once the build is done:

    export TETHER_DEVELOPMENT_TEAM=<team ID>
    Scripts/live-check-ios.sh "<device name>"

It builds, starts the host serving a `TetherTest-Live` simulator, runs the three tests with a
fresh code each, prints the `TETHER-STATS` lines, takes a picture of the simulator with
`tether-sim` when Settings opens, and removes the UI test runner at the end. If Tether has never
been opened on the device, the first run triggers the local-network prompt; the test taps Allow
on it. Settings › Display & Brightness › Auto-Lock set to Never for the duration keeps the phone
from locking itself (the owner's choice; nothing here changes it). The Mac's firewall was off
during this work, so no incoming-connection prompt was seen; with it on, macOS may ask about
`tether-remote-host`.

## Still open

- Why the link path takes 20 s longer to show the mirror.
- The check depends on where the simulator's Home Screen was left; it should reset that first.
- A way to run the check on a phone without the UI Automation switch.
- The local-network prompt, the QR scanner and the iPad layout on real hardware.
