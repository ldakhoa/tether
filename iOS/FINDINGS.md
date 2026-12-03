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

The default check is the app's own self-check (next section); it needs the phone unlocked and awake,
on the same Wi-Fi as the Mac, and, on the first launch of Tether, a person to tap Allow on the
local-network prompt. It needs neither the UI Automation switch nor a UI test runner.

    export TETHER_DEVELOPMENT_TEAM=<team ID>
    Scripts/live-check-ios.sh "<device name>"

It builds and installs the app, starts the host serving a `TetherTest-Live` simulator, puts that
simulator on its first Home Screen page, launches the app with `devicectl device process launch
--console` and prints the app's `TETHER-CHECK` lines as they arrive. It then checks from the Mac
that the tap opened Settings and that Home left no app in front, and runs the whole thing twice:
with the Mac's address given to the app, and with the Mac found over Bonjour only. The exit status
is non-zero when any step or check failed. The host's `--verbose` log, the foreground reports and a
picture of the simulator after the tap are kept in a folder under the system temporary directory.

The UI test path is still there behind `--ui-tests` (`Scripts/live-check-ios.sh --ui-tests "<device
name>"`): the three `LiveMirrorTests` with a fresh code each, the `TETHER-STATS` lines, and the
removal of the test runner at the end. It needs the phone set up as described at the top: Developer
Mode, Settings › Developer › Enable UI Automation, unlocked and awake. Settings › Display &
Brightness › Auto-Lock set to Never for the duration keeps the phone from locking itself (the
owner's choice; nothing here changes it; the self-check only keeps the screen on while it runs).
The Mac's firewall was off during the earlier work, so no incoming-connection prompt was seen; with
it on, macOS may ask about `tether-remote-host`.

## The self-check (no UI test runner)

`-TetherSelfCheck` makes the app run the live check itself and then end its own process; without
it nothing changes, and there is no UI for it. `iOS/Sources/SelfCheck.swift` holds the steps,
`SelfCheckRunner` in `TetherRemoteClient` the sequencing, timeouts and line format (unit tested).
Launch arguments, besides the existing ones (`-TetherPairCode`, `-TetherDevice`, `-TetherHost`,
`-TetherResetPairings`): `-TetherSelfCheckMac <name>` (with no `-TetherHost`, the Mac advertising
that name over Bonjour), `-TetherSelfCheckTap <x>,<y>` and `-TetherSelfCheckPause <seconds>`.

Each step prints one line, flushed at once, and every step has a timeout, so a dead link ends in
`failed` and not in a hang:

    TETHER-CHECK <step> ok <detail>
    TETHER-CHECK <step> failed <reason>
    TETHER-CHECK done passed        (or: done failed; the process then ends)

Steps: `foreground` (Tether is in front; see below), `discover` (the address as given, or the
named Mac over Bonjour, with how long it took),
`pair` (the code), `open` (the device is listed, booted, the stream starts), `first-frame` (time
from launch), `tap`, `scroll` (three slow swipes up and down, then `FrameStatsHistory`'s summary),
`home`, `stats`, `reconnect` (close, then connect again with only the stored pairing, no code),
`reconnect-frame`. Input goes through `MirrorModel.send` and `press`, as the UI's does. If the
network refuses the app, the reason says that local network access may not be allowed for Tether
(Settings › Privacy & Security › Local Network) and that a person has to tap Allow; that wording
is unit tested, but nothing here has seen the real refusal (the Simulator does not enforce it).

Compared with the UI tests it covers: pairing with a code, with and without an address; opening a
device; frames; a tap, swipes and Home sent as the mirror sends them; frame statistics; and
reconnecting from stored credentials. It does not cover: typing the code into the app, choosing a
Mac from the list, scanning a QR code, opening a pairing link, the mirror view itself (the
check streams into a layer that is not on screen, so what is drawn is not looked at), or
relaunching the process (it reconnects in the same process; the UI test quits
and starts the app). The check from the Mac side (Settings in front after the tap, no app after
Home) is made by the script.

The check only runs while Tether is in front. iOS suspends an app that is not, and a suspended
check prints nothing more, which from the Mac looks like a hang. So the first step waits one
second for the app to be active, and from then on being sent to the background ends the check at
once with `TETHER-CHECK foreground failed Tether left the front … s after launch`. The script
also gives up after 75 s without a line, and after either it does not start the second run.

What ran, simulator to simulator on this Mac (a client simulator running the app, a second one
served by `tether-remote-host`): both forms passed. The first frame came 2.2–2.9 s after launch
(0.9–1.3 s after the stream was opened), Bonjour found the Mac in 0.1 s, scrolling read 45–50 fps
mean (55–56 peak) at 8–9 ms median latency, and reconnecting took 0.1–0.2 s to the first frame. A
wrong code ended in `pair failed` and a non-zero exit, with no process left running; a served
simulator left on another page with Settings open still passed after the reset; and Home pressed
on the client simulator during the check ended it within a second with the `foreground failed`
line.

What ran on the iPhone, over Wi-Fi, with no UI test runner:

- `devicectl device process launch --console` shows the app's lines on the Mac as they are
  printed, and returns when the app ends. Stopping it from the Mac ends the app too ("App
  terminated due to signal 15"); nothing was left running.
- The app came to the front, paired in 0.1–0.2 s (address given, and found over Bonjour in 0.1 s),
  showed its first frame 1.0–1.5 s after launch, and its tap opened Settings on the simulator
  (`tether-sim foreground` reported `com.apple.Preferences`).
- **No run on the phone got further than the tap.** The first two went silent after the first
  frame and were stopped after four minutes; that was before the `foreground` step existed. With
  it, the third run reported `Tether left the front 3.4 s after launch`. Nobody had been asked to
  watch the phone, so the likely cause is a person using it and leaving the app, or the screen
  going off. A full pass needs the phone awake with Tether left in front for about a minute.

## Still open

- Why the link path takes 20 s longer to show the mirror. In the simulators the 20 s was the test's
  own wait: the system's "Open in Tether?" prompt covers the app, and the test waited the whole
  `waitForExistence(timeout: 20)` for the Pair button before answering it. The test now looks for
  both at once; simulator to simulator the link sheet shows 1.0 s after the link and the mirror
  1.1 s after Pair (testPairByLink 67.2 s → 41.0 s). On the phone (no prompt) the slow part was
  the wait for the mirror after Pair, which the simulators do not show. Still to time on the
  phone: the app logs each step (subsystem dev.tether.ios, category flow: link opened, pairing
  started, paired, devices received, mirror opened, first picture shown); read them with
  `log stream --predicate 'subsystem == "dev.tether.ios"'` during a run. The link's sheet now also
  closes itself once connected, in case it was what held the mirror back.
- ~~The check depends on where the simulator's Home Screen was left; it should reset that first.~~
  Done: the script presses Home twice and requires no app in front before each run, and checks the
  tap and Home from the Mac side.
- ~~A way to run the check on a phone without the UI Automation switch.~~ Done: the self-check
  (above). It passes simulator to simulator; on the phone it ran as far as the tap.
- A full pass of the self-check on the phone, with a person keeping Tether in front, and the
  local-network prompt on a first launch.
- The local-network prompt (as the UI test handles it), the QR scanner and the iPad layout on real
  hardware.
