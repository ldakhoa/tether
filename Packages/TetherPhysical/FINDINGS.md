# TetherPhysical: findings

Real iPhones and iPads in Tether, built only on interfaces Apple ships and documents:
`xcrun devicectl` (JSON output), `xcodebuild` with XCTest / XCUITest, AVFoundation / CoreMediaIO
screen capture, Network.framework to a runner Tether builds and signs itself, IOKit USB
notifications, and the `log` tool. No private frameworks, no device wire protocols, no
third-party device libraries. Where these cannot do something, it is listed as a gap below.

Tested with Xcode 27.2 (devicectl 651.32, JSON version 5) on macOS 27.2, against one iPhone on
iOS 27.2.1 reachable over Wi-Fi only (no cable during testing) and the iPhone 17 simulator
(iOS 26.3.1). devicectl also lists simulators, so every devicectl path was exercised there too.

## What is in the package

| Piece | File | What it does |
|---|---|---|
| `PhysicalDeviceBackend` (id `physical`) | `Sources/TetherPhysical/PhysicalDeviceBackend.swift` | Lists devices (`devicectl list devices`), watches USB arrivals through IOKit and polls every 30 s for Wi-Fi devices, opens sessions. |
| `PhysicalDeviceSession` | `Sources/TetherPhysical/PhysicalDeviceSession.swift` | Every `DeviceSession` call, through devicectl or the driver. |
| devicectl runner and JSON models | `Sources/TetherPhysical/DeviceCtl/` | Runs devicectl with `--json-output` and decodes only that file; maps CoreDevice errors to `DeviceError` with a fix in the message. |
| Mapping | `Sources/TetherPhysical/PhysicalMapping.swift` | Pure functions from devicectl JSON to TetherCore types. |
| Mirror | `Sources/TetherPhysical/Display/` | `ScreenCaptureDisplay` (AVFoundation USB screen capture, zero-copy IOSurface frames) and `PollingDisplay` (screenshots in a loop, only while someone watches). |
| Input driver | `Driver/` and `Sources/TetherPhysical/Driver/` | An XCUITest runner serving a small authenticated HTTP API; `DriverManager` builds it (`build-for-testing`), starts it (`test-without-building`), restarts it when it dies, and stops it. |
| CLI | `Sources/tether-physical/main.swift` | `tether-physical list/info/screenshot/mirror-stats/apps/crashes/settings/orientation` and `driver build/start/stop/info/foreground/tree/tap/press/swipe/pinch/type/key/button/screenshot`. |
| Tests | `Tests/TetherPhysicalTests/` | 75 unit tests over sanitized devicectl fixtures and the driver protocol; live tests behind `TETHER_PHYSICAL_LIVE=1`. |

## Features

"Verified" means run end to end on this Mac during this work. "Read about" means built from
documentation, `--help` output or JSON shapes, but not run against a device.

| Feature (TetherCore) | Interface | Quality | Phone | Simulator | Missing / notes |
|---|---|---|---|---|---|
| Device list, hot plug | `devicectl list devices`; IOKit notifications for Apple USB devices; 30 s poll for Wi-Fi | Names the cause of every unavailable device and the fix (not paired, Developer Mode off, locked since restart, out of reach) | Verified (phone usable over Wi-Fi; a paired watch and iPad listed as unavailable with reasons) | Verified | devicectl has no change notification for Wi-Fi devices, hence the poll. USB hot plug: read about (no cable). |
| Lock state | `devicectl device info lockState` | `passcodeRequired` turned out to mean *locked right now* (false on the unlocked phone); `unlockedSinceBoot` false makes the device unusable | Verified | Not supported (CoreDevice error 1001) | |
| Display info | `device info displays` | Native pixels, point scale | Verified: 1320×2868 @3x | Verified | `colorSpaceName` is Display P3 for screenshots (that is what devicectl PNGs carry); the capture stream sets it from each frame's primaries attachment. |
| Screenshot | `device capture screenshot`; the driver's `XCUIScreen` screenshot when it runs | Lossless PNG, native resolution, Display P3 | Verified: 1320×2868, 2.2–2.7 s each over Wi-Fi | Verified: devicectl about 1 s, driver 0.2 s | |
| Live mirror, USB | AVFoundation external muxed source after enabling `kCMIOHardwarePropertyAllowScreenCaptureDevices` (the QuickTime route) | Expected 30–60 fps, BGRA IOSurface frames, latency measured from presentation time | Not verified: no cable, and camera permission is "not determined" (needs the user's approval) | n/a | Only over USB. The Continuity Camera of the same phone is skipped on purpose. |
| Live mirror, Wi-Fi | Screenshots in a loop (`PollingDisplay`) | About 0.45 fps over Wi-Fi with devicectl; much faster with the driver running | Verified: 3 frames, 2.19 s average | Verified | No supported Wi-Fi video stream exists. |
| Orientation read | `device orientation get` (and `displays`), polled every 2 s while watched | Face up/down keep the last upright orientation | Verified: portrait | Verified | No orientation notification; polling. |
| Orientation set | `device orientation set <name>` where the device has the feature; else the driver's `XCUIDevice.orientation` | | Not run (changes the device) | Read about | The phone does not list the orientation feature. |
| Installed apps | `device info apps [--include-all-apps]` + `device info processes` | Name, version, system or not, `isDeveloperApp` (`builtByDeveloper`), `isRemovable`, running pid by matching executables to bundles | Verified: 220 apps, 14 with a pid | Verified, but simulator processes have no executable paths, so no pids | |
| App icon | `device info appIcon --app-bundle-id --width 60 --height 60 --scale 3 --destination` | 180 px PNG, about 50 KB. Width and height are points: given 180 px without `--scale`, devicectl returns the 1024 px icon (about 0.9 MB) | Verified (Settings' icon, live test) | Verified | |
| Launch / terminate / open URL | `device process launch [--terminate-existing]`, `device process terminate --pid`, `device process openURL` | | Not run (forbidden), except launching Calculator for the driver test (below) | See "Still to verify" | |
| Install / uninstall | `device install app`, `device uninstall app` | | Only the driver runner, by xcodebuild (below) | Driver runner installed by xcodebuild | |
| App data download / replace | `device copy from/to --domain-type appDataContainer` (`.xcappdata` with `AppData/` and `AppDataInfo.plist`) | Only developer-installed apps expose their container | Not run (forbidden) | Not supported: the simulator lists no file-transfer feature | **Unverified.** `replaceAppData` terminates the app, copies each item with `--remove-existing-content true`. |
| Crash reports | `device info files --domain-type systemCrashLogs`, `device copy from` to read one | Kind from the `bug_type` attribute devicectl returns (309/109 crash; 288/409 and names with "hang" hang; the rest diagnostic) | Verified listing: 224 reports. Seen `bug_type`s: 145, 202, 206, 298 (JetsamEvent), 305, 308, 309, 313, 509 | Not supported | Delete is not offered by devicectl for this domain: `deleteDiagnosticReport` throws unsupported. |
| Logs | `log collect --device-udid … --last Ns` then `log show --style ndjson` | Structured entries | Read about | n/a | `log collect` from a device may need admin rights on some setups; not run, so `.logs` is left out of the capabilities. No live stream (`logStream` unsupported). |
| Settings read | `device info appearance` | Appearance, text size, increase contrast, reduce motion, reduce transparency, show borders, colour filter on/off, Liquid Glass opacity | Verified | Verified | VoiceOver, volume, audio routes: no devicectl reading, stay nil. Colour filter *type* when on: not seen yet (all devices had it off). |
| Settings write | `device settings appearance --mode/--text-size/--increase-contrast/--reduce-motion/--reduce-transparency/--show-borders/--liquid-glass-opacity/--color-filter[-type]` | | Not run (forbidden) | Read about (arguments unit-tested) | VoiceOver, volume, audio: gaps. |
| Simulated location | `device simulate location coordinate/route/clear` (route file: `{mode, interval, speed, waypoints}`) | | Not run (forbidden) | Read about | devicectl cannot read the simulated location back; the session remembers what it set. |
| Input: tap, long press, swipe/drag, pinch, type, keys | XCUITest runner: `XCUICoordinate.tap/press(forDuration:thenDragTo:withVelocity:thenHoldForDuration:)`, `XCUIElement.pinch`, `typeText`, `typeKey` | Streamed touches are buffered and replayed as one XCUITest gesture when the last finger lifts (no raw touch-down/up in XCUITest). Round trip about 1–2 s per action on the simulator | See "On the real phone" | Verified: tap, swipe, tree, home button, screenshot, foreground; long press, pinch and keys not run; typing see below | Typing needs a focused field: the driver checks first, because a failed `typeText` ends the XCUITest run. |
| Hardware buttons | `XCUIDevice.press(.home/.volumeUp/.volumeDown/.action/.camera)`; Siri via `XCUIDevice.siriService` | | See "On the real phone" | Verified: home | **Lock / side button: no supported API** (gap). App switcher: slow swipe up with a hold, approximate. |
| UI tree | `XCUIApplication.snapshot()` of the foreground app | Roles, labels, values, frames, enabled/selected/focus | | Verified (290-line tree of the Home Screen) | XCUITest cannot list running apps: the Mac passes candidates (running apps from devicectl; every installed app on simulators). Spotlight is its own process (`com.apple.Spotlight`). |
| Foreground app | Driver checks `XCUIApplication(bundleIdentifier:).state` for each candidate | | | Verified | |
| Pasteboard | — | | | | Not in the TetherCore contract; XCUITest has no supported pasteboard API on the device side either. |
| Screen recording | — | | | | The phone does not list the screen-recording feature; the simulator does. Not implemented. |
| Diagnostics | `diagnostics()` | engine "devicectl · Wi-Fi/USB", mirror "Live · USB capture" or "Screenshots", quality, input state | Verified (`info`) | Verified | |

## Requirements, and every place the user must act

| Requirement | Why | What the user does |
|---|---|---|
| Xcode installed and selected | devicectl, xcodebuild and `log` come with it | Install Xcode, open it once, `sudo xcode-select -s /Applications/Xcode.app` (the message says so). Xcode does not need to be running. |
| Device paired and trusted | CoreDevice refuses otherwise | Connect by cable once, unlock, tap **Trust** on the device. |
| Developer Mode on | Needed for screenshots, app control and the driver | Settings › Privacy & Security › Developer Mode, restart, confirm. |
| Unlocked once since restart | CoreDevice services are unavailable before the first unlock | Unlock with the passcode. Tether never types a passcode. |
| Unlocked while using the driver or capture | XCUITest and screen capture stop while locked | Keep it unlocked (or set Auto-Lock to Never yourself). |
| Camera permission for Tether (Mac) | macOS treats device screen capture as camera access | Answer the macOS prompt, or System Settings › Privacy & Security › Camera. Only asked when the user starts a live mirror (`mirror-stats --request-access` in the CLI). **Needs the user's approval; not granted during this work.** |
| Signed driver on a device | XCUITest runners must be signed for the device | `TETHER_DEVELOPMENT_TEAM=<team ID>` and `TETHER_BUNDLE_PREFIX=<prefix you own>` at build time; `xcodebuild -allowProvisioningUpdates` creates the App ID and development profile. A free Personal Team works but its profiles expire after 7 days. |
| Trust the developer on the device | First run of a runner signed by a new team | Settings › General › VPN & Device Management › the developer › Trust (iOS asks). |
| Local Network (Mac) | Reaching the runner on a phone over Wi-Fi | macOS may ask to allow Tether to find devices on the local network. |
| Keychain (Mac) | `codesign` uses the signing key | macOS may ask to allow codesign to use the key ("Always Allow"). |
| Admin rights | `log collect` from a device on some setups | Not exercised; the logs capability is off. |

Nothing in this package uses `sudo`, changes TCC or system files, or works around a prompt.

## The driver

`Driver/TetherDriver.xcodeproj` holds one UI-test target, `TetherDriverUITests`, whose single
test (`testServe`) starts an `NWListener` HTTP server and serves until told to stop. The
protocol (`Driver/DriverWire.swift`, compiled into both sides) is HTTP/1.1, one request per
connection, JSON bodies, every request carrying a bearer token the Mac generates for each run
and passes as `TEST_RUNNER_TETHER_DRIVER_TOKEN`. The runner prints one
`TETHER-DRIVER-READY {port, addresses}` line, which xcodebuild passes through; the Mac connects
to 127.0.0.1 on a simulator and to the device's addresses (link-local IPv6 scoped per Mac
interface, then others) on a phone.

Lifecycle: `DriverManager` builds with `build-for-testing` into
`~/Library/Caches/dev.tether.physical/DriverDerivedData`, starts with `test-without-building
-xctestrun … -only-testing:TetherDriverUITests/DriverTests/testServe`, keeps the result bundle in
a temporary folder and deletes it on stop, restarts at most 3 times a minute when the runner
stops answering, and on stop sends `/v1/shutdown` then terminates xcodebuild. Every child
process is tracked and killed when its owner goes away or the CLI exits.

Startup: about 8–10 s on the simulator (about 50 s the very first time).

Knobs (never stored in the repo): `TETHER_DEVELOPMENT_TEAM`, `TETHER_BUNDLE_PREFIX` (the runner
becomes `<prefix>.TetherDriverUITests.xctrunner`), `TETHER_DRIVER_PROJECT`. The backend only
starts a driver on a phone with `driverPolicy: .onDemand` and a team; the CLI needs
`--allow-install-on-device`.

### Trying the driver on a phone

1. Unlock the phone, keep it unlocked; Developer Mode on.
2. `export TETHER_DEVELOPMENT_TEAM=<your team ID>` and `export TETHER_BUNDLE_PREFIX=<a prefix you own>`.
3. `swift run tether-physical driver build "<device name>"` (signs with automatic signing and
   `-allowProvisioningUpdates`).
4. `swift run tether-physical driver start "<device name>" --allow-install-on-device` and leave it
   running. The first time, trust the developer on the phone if iOS asks, then start again.
5. In another terminal: `tether-physical driver button "<device name>" home`,
   `driver tap "<device name>" X Y`, `driver tree "<device name>"`.
6. ^C stops it. `xcrun devicectl device uninstall app --device <id> <prefix>.TetherDriverUITests.xctrunner`
   removes the runner.

## On the real phone

Permission was given to install the driver and test only the Home button and a few taps in
Calculator. State at handover:

- **Built and signed** the runner for iOS with automatic signing and `-allowProvisioningUpdates`
  (31 s). Runner bundle ID `dev.tether.driver.TetherDriverUITests.xctrunner`. Signing reused the
  team's existing wildcard profile "iOS Team Provisioning Profile: *" (App ID "XC Wildcard",
  created before this work, already listing the phone). No new certificate, App ID, profile or
  device registration was found afterwards.
- **First attempt: not installed, nothing pressed.** The phone reported *locked*
  (`passcodeRequired: true`) from 21:34 to 21:38 and the test stops on a locked phone.
- **Second attempt (22:39, phone unlocked, on Wi-Fi): installed, not yet running.**
  `driver build` took 4 s and `driver start --allow-install-on-device` installed the runner
  (`devicectl device info apps` lists it, version 1.0) and launched it. After 10 s xcodebuild
  reported `The test runner failed to initialize for UI testing. (Underlying Error:
  Authentication cancelled.)`: the first UI test on a device makes iOS ask for the passcode to
  enable UI automation, and nobody answered on the phone. Nothing was pressed or tapped.
  `DriverManager` now turns this output into advice (enter the passcode when asked; the switch
  is usually in Settings › Developer › Enable UI Automation, which was not checked on this
  phone). The start was not repeated, because each attempt shows the prompt again.
- **Third attempt (23:07, phone unlocked, on Wi-Fi): the driver works.** `driver start
  --allow-install-on-device` was ready after 21 s and reported `440×956 pt @3.0x, faceUp,
  iOS 27.2.1`. Whether iOS asked for the passcode this time could not be seen from the Mac.
  What was done, each as one CLI call:

  | Step | Result | Time for the call |
  | --- | --- | --- |
  | `driver button … home` | went to the Home Screen | 2.9 s, later 1.8 s |
  | `devicectl device process launch … com.apple.calculator` | Calculator opened | 0.5 s |
  | `driver foreground` | `com.apple.calculator` | 3.1 s |
  | `driver tree --app com.apple.calculator` | 56 elements' lines: the 20 keys with labels, identifiers and frames, the navigation bar's two buttons, the two display fields | 3.1 s |
  | `driver tap … 42 84` (the History button's centre) | the history sheet opened; the tree grew to 107 lines with a Close button | 4.2 s, later 2.0 s |
  | `driver tap … 391 491` (Close) | the sheet closed; the tree was identical to the one before the taps | 3.0 s, later 2.8 s |
  | `driver screenshot` | 1320×2868 PNG, 252 KB | 0.22 s in the driver, 1.9 s for the call |
  | `driver stop` | xcodebuild's test session ended and the CLI printed "Stopped." | 1.5 s |

  Taps landed where the tree said the buttons were, so tree frames and tap coordinates share one
  space in portrait. The screenshot shows what a call costs on its own: 0.22 s of work took 1.9 s,
  because the CLI finds the device through devicectl every time. About 1.7 s of every figure
  above is that, not the driver; an app that keeps one `DriverClient` does not pay it. Only keys
  that change nothing were tapped, so Calculator's numbers were left as they were.
- Not tried on the phone: typing, swipes, long press, pinch, landscape, a locked phone while the
  driver runs, and anything over USB.

## Still to verify

- Typing end to end on the simulator: the focus check works (unfocused typing is refused and the
  runner survives), but the other agent kept its app in front, so a focused field was never
  typed into. Spotlight's field is in `com.apple.Spotlight`, which the driver now also searches.
- devicectl launch / terminate / openURL / install / uninstall result shapes (`LaunchResult`,
  `InstallResult` are modelled from documentation) and simulated location, on the simulator.
- USB: screen capture, its frame rate and latency, hot plug; needs a cable and camera permission.

## Gaps (supported interfaces cannot do these)

- **Lock / side button**: no XCUITest or devicectl API presses it.
- **Raw touches**: XCUITest has no touch-down / move / up; streamed touches are replayed as one
  gesture after the fingers lift, so drag feedback is not live, and paths are straightened
  (first to last point).
- **Pinch** is centred on the element under the point, at a scale and velocity; no free
  two-finger paths, no rotation.
- **Control Center / Notification Center** only by swiping from the screen edges.
- **Landscape**: TetherCore coordinates are native-portrait points. The driver passes them to
  XCUITest unchanged as offsets from SpringBoard's origin; whether that space rotates with the
  interface was not tested (portrait only), so landscape input may need a rotation step.
- **Wi-Fi mirror** is screenshots only (≈0.45 fps with devicectl).
- **VoiceOver, volume, audio input/output**: no devicectl setting or reading.
- **Logs stream**: no supported live device log stream; `log collect` gives windows of the past.
- **Pasteboard**: not in the contract, and no supported device-side read/write without an app
  of ours in the foreground.
- **Screen recording**: not offered by devicectl for the phone.
- **Deleting crash reports**: devicectl offers no delete for `systemCrashLogs`.
- **Running apps on simulators**: devicectl's process list has no executable paths there.
- **Typing** needs a focused text field; the driver refuses rather than let XCUITest end the run.

## `xcrun mcpbridge`, from `--help` and the documented tool schemas only

`mcpbridge` is a stdio bridge from an MCP client to the tool service of a running Xcode
(`MCP_XCODE_PID` picks one; `MCP_XCODE_SESSION_ID` a session), plus `run-agent` to launch a
coding agent with Xcode's configuration. Its device tools are `DeviceInteractionStartSession`
(find and boot a device by UUID/name), `DeviceInteractionSynthesize` (an interaction command such
as `t 100 200`, then a screenshot and UI hierarchy written to files), `DeviceInteractionInstallAndRun`
(build, install and run the open workspace's scheme) and `DeviceInteractionEndSession`; the
schemas say they work on "a physical device or simulator".

Assessment, without calling it: it covers much of what the driver does (tap, swipe, type,
buttons, orientation, hierarchy) through a supported Apple interface, and needs no signing
setup of ours. But it needs Xcode running with a session, each action returns files rather
than a stream, it is driven by a text command language not documented beyond examples, and it
cannot be embedded in a Mac app without going through the MCP bridge process. It is a good
option to offer agents directly (Tether could forward to it), and a fallback for input when the
user does not want a signed runner on the phone; it does not replace the capture stream or
devicectl. Not verified.

## Verified vs. read about

Verified on this Mac: listing, lock state, display info, devicectl screenshots, the
screenshot-based mirror and its rate, apps and running pids, crash-report listing, settings
read, orientation read (phone, read-only; and simulator); driver build, start, info, tap, swipe,
tree, foreground, home button, driver screenshot, clean refusal of unfocused typing, and stop
(simulator); signed device build (no install); the parsers and mappings (unit tests); live read-only
tests on both.

Read about only: USB screen capture and its latency, USB hot plug, settings writes, simulated
location, app data download/replace, crash report download, logs, orientation set, launch,
terminate, install, uninstall and open URL through devicectl; driver long press, pinch, keys,
successful typing, Siri, orientation set, and automatic restart after the runner dies.
