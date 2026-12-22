<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="128" height="128" alt="Tether's app icon: a white goat peeking over the edge of a blue drawing sheet">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  The all-in-one device app for mobile developers and their coding agents.<br>
  Mirror and control iOS and Android devices, simulators and emulators from your Mac<br>
  or a browser, and hand the same devices to your coding agent while you watch.
</p>

<p align="center">
  <a href="https://github.com/ldakhoa/tether/actions/workflows/core.yml"><img src="https://github.com/ldakhoa/tether/actions/workflows/core.yml/badge.svg" alt="Checks of the Rust core"></a>
  <a href="https://github.com/ldakhoa/tether/releases/latest"><img src="https://img.shields.io/github/v/release/ldakhoa/tether" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/ldakhoa/tether" alt="License: GPL-3.0"></a>
</p>

<p align="center">
  English · <a href="README.zh-CN.md">简体中文</a> · <a href="README.ja.md">日本語</a>
</p>

<p align="center">
  <a href="https://github.com/ldakhoa/tether/releases/latest"><b>Download</b></a> ·
  <a href="https://tethercli.space/">Website</a> ·
  <a href="#install">Install</a> ·
  <a href="#features">Features</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#what-works-where">What works where</a> ·
  <a href="#connecting-an-agent">Connect an agent</a> ·
  <a href="#standalone-cli-and-browser-ui-without-the-mac-app">Standalone CLI &amp; browser</a> ·
  <a href="#guides">Guides</a> ·
  <a href="#building-from-source">Build from source</a>
</p>

<p align="center">
  <a href="https://tethercli.space/media/tether-one-take-1080p.mp4">
    <img src="https://tethercli.space/assets/tether-one-take-finale.webp" width="100%" alt="Watch the Tether demo (1:20)"><br>
    <b>▶ Watch the Tether demo (1:20)</b>
  </a>
</p>

<p align="center">
  <a href="https://tethercli.space/#film">Watch with captions</a> ·
  <a href="https://tethercli.space/live/?tour=1&amp;theme=dark&amp;appearance=light"><b>Try the interactive tour</b></a><br>
  The tour uses simulated devices. The latest controls are on <a href="https://github.com/ldakhoa/tether/tree/main">main</a>.
</p>

<p align="center">
  <b>Ten-second clips</b> ·
  <a href="https://tethercli.space/media/checkout.mp4">Debug checkout</a> ·
  <a href="https://tethercli.space/media/fold-gesture.mp4">Folds and gestures</a> ·
  <a href="https://tethercli.space/media/simulator-inputs.mp4">Simulator inputs</a> ·
  <a href="https://tethercli.space/media/record-replay.mp4">Record and replay</a>
</p>

Tether is a free, open-source, all-in-one device app for the Mac. It shows a device's screen in a
Mac window, lets you touch and type on it, and puts the tools you reach for while building an app
(logs, crashes, network traffic, Build & Run, accessibility checks, the view hierarchy) in an
inspector beside it. The same devices are available to AI coding agents such as Claude Code, Codex
and Cursor through a Model Context Protocol (MCP) server, and to scripts and CI through the `tether`
command, with you approving anything risky.

On your own Mac, Tether is an alternative to Xcode's Device Hub that your agent can use too. On a
cloud Mac where agents build and test your app, `tether serve` runs without the Mac app: open its
devices in a browser on your laptop over Tailscale or an SSH tunnel, with no need to pull the
branch and build it again (see
[Standalone CLI and browser UI](#standalone-cli-and-browser-ui-without-the-mac-app)). For a team,
a self-hosted [Tether Fleet](#tether-fleet) puts one or more Macs behind one browser address with
build uploads, reviews, live device sessions and [YAML test flows](#yaml-test-flows).

> Tether is young. Simulators are the most complete; real devices and Android emulators cover less
> (see [What works where](#what-works-where)).

## Install

1. Download the disk image from the
   [latest release](https://github.com/ldakhoa/tether/releases/latest) and drag Tether to
   Applications, or run `brew install --cask ldakhoa/tether/tether`. It needs macOS 26 on Apple
   silicon and updates itself from then on. Or [build it from source](#building-from-source).
2. Open Tether and pick a simulator, an emulator or a connected device in the sidebar. Simulators
   need Xcode; see [Requirements](#requirements).
3. To hand devices to a coding agent, turn the MCP server on and press Connect next to your agent
   in Settings ▸ Agents, or add it by hand:

   ```sh
   claude mcp add --scope user tether -- /Applications/Tether.app/Contents/MacOS/tether-mcp
   ```

   [Connecting an agent](#connecting-an-agent) has the other agents.

To look before installing anything: on an Apple silicon Mac with macOS 26 and Node.js, one command
from [Tether's npm package](https://www.npmjs.com/package/@tether-cli/tether) starts Tether's host
with made-up devices, no Xcode or simulator needed, and prints a link to its browser page:

```sh
npx @tether-cli/tether serve --demo
```

Only need the `tether` command, the MCP server and the browser page, without the Mac app? Install
them with Homebrew and start the host:

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

See [Standalone CLI and browser UI without the Mac app](#standalone-cli-and-browser-ui-without-the-mac-app).

## Features

### Built for coding agents

- **An MCP server for iOS simulators, Android emulators and real devices, with more than 150
  tools.** An agent reads the screen as an accessibility tree in text (`describe_ui`),
  taps by label or identifier instead of guessing pixels, and waits for elements instead of sleeping
  (`wait_for`). Exact labels and identifiers resolve locally; on standalone Macs, an optional
  [Jev tap router](Core/README.md#tap-routing) (off by default) can match a single intent to a
  visible button on iOS simulators. An agent fills forms, runs a batch of steps, hands a goal in
  words to a small model of its own once you allow it in Settings or on the browser page, builds
  and runs a project, reads logs and crash reports, captures network traffic, inspects web views
  and live UIKit views, feeds an image, a video or a Mac camera to a simulator's camera, folds an
  iPhone Duo, and sets location, language and device settings. The
  [tool reference](Core/crates/tether-cli/skill/tether/reference.md) lists every tool.
- **You stay in charge.** The server is off until you turn it on, and it listens on a Unix socket
  on your Mac, not on the network. Installing or removing an app, deleting a simulator, opening a
  URL, running a script in a web page, writing an app's files and similar actions ask you first.
  When something needs a person (Face ID, a passcode, a sign-in, a purchase), the agent hands the
  device to you and waits. Two agents on one device take turns.
- **Set up in one click** for Claude Code, Codex, Cursor, VS Code and Antigravity, with a snippet
  to paste for any other MCP client. An agent skill teaches Claude Code and Codex how to use the
  tools well.
- **Review what the agent built.** Freeze the screen, draw numbered notes on it (each one snapped
  to the element under it), and send them to the agent as text with marked screenshots and crops.
  An agent can ask for a review and wait for your answer, then close each note as it fixes it.

<p align="center">
  <img src="App/Screenshots/agent-sign-in.webp" width="900" alt="A recording of Tether's main window mirroring an iPhone simulator that runs a sample cabin-booking app. An agent working through the tether command reads the sign-in screen as text, fills in the email and password, taps Sign in and waits for the cabin's listing. Each call appears in the Agent tab beside the mirror, and a banner over the mirror names the agent.">
</p>

#### How long does a confirmed tap take?

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="Tools/TapTiming/tap-times-light.svg">
    <img src="Tools/TapTiming/tap-times-dark.svg" width="900" alt="Median time of a confirmed tap, by test. ID + new label: Tether MCP (3018d1d3) 162.5 ms, WebDriverAgent 17.3.2 366.4 ms (2.3× slower), Appium 4.1.0 375.4 ms (2.3× slower), XcodeBuildMCP 2.7.0 1,758.3 ms (10.8× slower). Ref + updated screen: Tether MCP (3018d1d3) 227.9 ms, WebDriverAgent 17.3.2 417.8 ms (1.8× slower), Appium 4.1.0 418.8 ms (1.8× slower), XcodeBuildMCP 2.7.0 1,427.5 ms (6.3× slower). Coordinates + updated screen: Tether MCP (3018d1d3) 215.9 ms, WebDriverAgent 17.3.2 427.6 ms (2.0× slower), Appium 4.1.0 439.3 ms (2.0× slower).">
  </picture>
</p>

Each bar shows the **median in ms** of 20 warm taps on a flat UIKit screen, on an iPhone 17
Simulator, iOS 27.0, M5 Pro, and the note after it compares the client with Tether in the same test.
A tap counts once the app has recorded it and the answer shows the new label. The ID test checks
just the label; the other tests request the whole screen. WebDriverAgent and Appium used zero idle
and animation waits; with their default waits, each tap took 268 to 282 ms longer. XcodeBuildMCP has
no lookup by identifier, so its ID time includes a read of the screen. On a ref it used `touch` with
a 40 ms hold, and it has no tap at a point. Timings exclude session setup and model inference.

A tap in Tether holds the finger for 60 ms, which a switch needs, and asks the device what lies
under the point before it touches an element. Reading the screen first for a fresh ref adds about
80 ms to a tap. On an Android 15 emulator Tether is slower than Appium with zero waits: a ref tap
with the updated screen took 402.4 ms against 57.5 ms (546.8 ms with Appium's default waits), and
reading the Settings app took 22.9 ms against 19.5 ms.

Six taps in a row, each one confirmed and the whole screen read after the last, took **1.24 s** in
one Tether batch, **1.23 s** with streaming CLI replay, **2.26 s** in WebDriverAgent, **2.30 s** in
Appium and **8.54 s** in XcodeBuildMCP (six runs each). Nested views and WebKit can require more
work. [Reproduce the test](Tools/TapTiming/README.md), or see every number with its p95 in
[Benchmarks](docs/benchmarks.md#one-confirmed-tap).

How long a whole task takes an agent, with the model's thinking, is in
[Agent task timings](docs/benchmarks.md#agent-task-timings): three agents before and after, with
`run_steps` and with `run_goal`, and a recording of the runs side by side.

### The `tether` command

The same tools from a shell, a script or CI:

```sh
tether devices
tether elements --refs                        # the screen as text with @eN element refs
tether tap @e2 --settle                       # tap and wait for the UI to settle with a diff
tether wait-for "Welcome" --within 20
tether screenshot -o shot.png
tether record start --index                   # record with a frame/input timeline sidecar
tether logs --level error --last 60
tether network requests --status error        # recorded HTTP and HTTPS traffic
tether audit --largest-text                   # accessibility problems on this screen
tether build-run MyApp.xcodeproj --scheme MyApp
tether simulator run -- ./ui-tests.sh         # a temporary simulator for one job
tether headless --device-set /tmp/sims        # no window; approvals in the terminal
```

Every tool has a command of its own, and `tether tools` lists them. Exit statuses tell a failed
tool from Tether not running, from a person declining an approval and from nobody being there to
approve, so a script can stop instead of retrying. `tether tunnel` reaches the same tools from
another machine. [The `tether` command](docs/cli.md) has more commands, the exit statuses and how
approvals are asked in a terminal.

### YAML test flows

- **Declarative mobile flows**: write [YAML flows](docs/flows.md) (`tether flow check`,
  `tether flow run`) with named actions, element checks and app-data clearing
  ([with approval](docs/flows.md#clearing-one-app)), or
  [import an existing mobile YAML suite offline](docs/flows.md#import-a-mobile-yaml-suite).
- **Capture and verify**: [capture a flow in the browser](docs/flows.md#capture-a-flow-in-the-browser)
  or [capture a fleet agent's steps](docs/flows.md#capture-a-fleet-agents-steps), watch
  verification live and optionally share the verified YAML with watchers.
- **Scale across a fleet**: [run a suite on a fleet](docs/flows.md#run-on-a-fleet) to split flows
  across simulators or emulators, wait for capacity on busy Macs, and choose simulator background
  service tiers on iOS and iPadOS 18.5 or later (changing the choice restarts the simulator).
- **Flow reports and videos**: share reports and a read-only live view through a fleet, or
  [record silent flow videos](docs/run-videos.md) and
  [replay them by step](docs/fleet-runs.md#play-a-flow-video).

### Tether Fleet

- **One self-hosted hub for a team**: run `tether-hub` (or `tether hub`, macOS and Linux) so
  teammates open one address to upload builds, review results and open simulators or emulators in
  the browser — one person per device, with end-to-end encrypted remote sessions. Start with
  [Share simulators with your team](docs/team-simulators.md) or [How a fleet works](docs/fleet.md).
- **Connect Macs behind firewalls**: Macs dial out to the hub from **Settings ▸ Remote** or
  `tether serve --hub`, report their load and enforce admission limits. For manual testing,
  [share individual USB devices](docs/fleet-macs.md#real-devices) from the Mac app.
- **Agents, CI and disposable workers**: issue scoped tokens so
  [fleet agents](docs/fleet-device-control.md#control-a-virtual-device-from-an-agent) can control
  virtual devices, run [single-use disposable workers](docs/fleet-disposable-workers.md), and send
  [review webhooks](docs/review-hooks.md).
- **Lightweight client for Linux and macOS CI**: [install `tether-fleet`](docs/fleet-cli.md) to
  upload builds, run flows and serve Fleet MCP without installing the Mac host.

### Mirror and control

- The device's screen in a Mac window, drawn inside its frame, live, or in a terminal with Kitty
  graphics (`tether watch`), framed too, with a toolbar, a device list, an inspector, clicks,
  scrolling, typing, zoom and recording.
- Click to tap, drag to swipe, pinch with two fingers, type with the Mac's keyboard (Capture
  Keyboard sends every key, shortcuts included, to the device). Command-C, X and V copy and paste
  on the device; Send Clipboard and Get Clipboard move text between it and the Mac.
- Drag up from the bottom edge of an iPhone or iPad simulator's mirror to go Home, including
  from the bottom of the iPhone Duo's inner display.
- Home, lock, volume, Siri and the app switcher; the Digital Crown and side button on Apple Watch
  simulators; rotation; folding and unfolding iPhone Duo simulators and foldable Android devices;
  touching an Android emulator's fingerprint sensor (once it has a screen lock and an enrolled
  fingerprint); a compact window with only the screen.
- Zoom the mirror in place, fit it to the window, or show the device at physical size. Hold
  Option–Command and drag to pan when the mirror extends beyond the canvas.
- A device canvas, in the Mac app and the browser page: several devices side by side on one
  surface, each live and controllable where it stands, arranged in a row at their relative sizes,
  moved, resized and zoomed together.
- Screenshots and screen recordings (MPEG-4 or QuickTime), with or without the device drawn
  around them.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/canvas-light.png">
    <img src="App/Screenshots/canvas-dark.png" width="900" alt="Tether's device canvas: an Apple Watch, an iPad, an iPhone and an Android phone side by side at their relative sizes, each showing a sample cabin-booking app. The watch is selected, and the inspector shows its details.">
  </picture>
</p>

### iPhone Duo

- An iPhone Duo simulator folds and unfolds from the bar under the mirror: Closed, Partially Open
  or Open, or any hinge angle with a slider.
- It is drawn with Xcode's own model of the device, and folds, unfolds and turns between its
  screens as in Device Hub. The mirror shows whichever screen is lit, and clicks, touches and the
  screen as text follow it.
- Agents and scripts fold it too (`tether fold half-open`, or a hinge angle in degrees). Folding
  needs Xcode 27 or later.

<p align="center">
  <img src="App/Screenshots/duo-fold.webp" width="900" alt="Tether's main window with an iPhone Duo selected, showing a sample cabin-booking app: the Duo unfolds from its cover screen to its inner screen, turning sideways, and folds closed again">
</p>

### One list for every device

- Real iPhones, iPads and Android devices (USB and Wireless Debugging), iOS, iPadOS and watchOS
  simulators, and Android emulators (phones, tablets, book foldables and flip foldables) in one
  sidebar, with sorting, a filter and sections you can collapse.
- Create, rename, boot, shut down and delete simulators and Android emulators without opening
  Xcode or Android Studio. An emulator can also be edited, duplicated, wiped and cold booted, and a
  running one saves and loads snapshots. A simulator runtime without its shared cache is flagged,
  and Tether can build it. Agents must ask you before deleting, wiping or building a cache.
- A device that cannot be used says why and how to fix it (not paired, Developer Mode off, USB
  debugging unauthorized, locked since it restarted, out of reach).

### An inspector beside the mirror

| Tab | What it does |
| --- | --- |
| Info | Model, OS, connection, identifier, and how the mirror is running (engine, resolution, frame rate). |
| Device Settings | Appearance, Liquid Glass, text size, accessibility options (reduce motion, slow animations, high contrast, colour filters), volume, simulated location and route playback, language and region. An Android emulator adds its battery, network speed, cellular radio, incoming calls and texts, and snapshots. |
| Apps | Choose **Add Apps…** or drop builds onto the device mirror or Apps tab to install. Use an `.app` or `.ipa` built for the selected Apple device, or an `.apk` for Android. Launch, terminate, uninstall, or download an app's data. |
| Reports | The system log with process and level filters, pause and follow; crash reports summarised to the exception and the crashed thread. |
| Network | A network inspector with two sources. Proxy captures HTTP and HTTPS headers and bodies, exports HAR and cURL, and can slow or fail traffic. App Metrics shows live URLSession summaries from Debug apps on iOS simulators that [opt in](Packages/TetherNetworkMetrics/README.md). |
| Build & Run | Builds an Xcode or Android Gradle project onto the device and runs it, with a history of builds: count, median time, clean against incremental, failures. |
| App Actions | Send a push notification (iOS simulators), grant or revoke runtime permissions, override the status bar, reset the keychain (iOS simulators). |
| Accessibility | Audits the screen for missing labels, small touch targets, low text contrast, unlabelled images and repeated labels, at the largest text size too; steps through the screen in the order VoiceOver reads it, outlining each element, tapping it and reading it aloud. |
| Agent | The MCP server's switch, connected agents and what they did on this device. |
| Review | Notes drawn on a frozen screen for an agent (Device ▸ Review Screen, ⇧⌘A), and the saved reviews with what is still open. |

### Inspect views and web pages

- **View Inspector** (Device ▸ Inspect Views…): the view hierarchy of the app in front taken
  apart layer by layer, in perspective 3D or flat 2D, with an outline, a searchable property
  inspector and distances measured between views. On iPhone and iPad simulators it shows the real
  views of any app Tether relaunches for inspection, with no SDK in the app: UIKit views with
  their Auto Layout constraints, and the hosting views and drawing layers of SwiftUI screens.
  Other apps and devices show their accessibility elements.
- **Web Inspector** (Device ▸ Inspect Web Views…): lists the Safari pages and inspectable web
  views of an iPhone or iPad simulator, and opens Safari's own Web Inspector on any of them in a
  Tether window, with an element picker that works on the mirror.

[Inspecting views and web pages](docs/inspecting.md) says what each kind of app and device shows.

### From a browser, or from your iPhone

- **A browser page, with nothing to install**: Settings ▸ Remote ▸ Open in Browser opens a page
  that mirrors and controls the Mac's devices, one at a time or in a live grid. It creates and
  manages simulators and emulators, and has the debugging tools beside the mirror: apps, reports,
  network capture, device settings, the accessibility audit, web views, the View Inspector and
  what agents are doing. It plays a simulator's or emulator's sound once the Mac turns that on. It
  pairs with a code, and opens from another machine over the local network, an SSH forward or a
  tunnel.
- **A companion iPhone and iPad app** (in [`iOS/`](iOS)) mirrors and controls the Mac's devices
  over the network. Pair with a code, a QR code or a link, or try its demo without a Mac.

[Remote control](docs/remote.md) has everything the page does and the ways to reach it.

### And more

- **Themes**: 29 built-in colour themes and your own, imported and exported as JSON files. The
  browser page offers the same built-in themes.
- **Diagnostics export** for bug reports, with names, paths and device identifiers scrubbed.
- No analytics and no account. The only server Tether calls on its own is GitHub, to check for
  updates.

## Screenshots

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/main-light.png">
    <img src="App/Screenshots/main-dark.png" width="900" alt="Tether's main window: a sidebar of devices, a mirrored iPhone showing a sample cabin-booking app in the middle and the inspector on the right">
  </picture>
</p>

| | |
| --- | --- |
| Network capture, with traffic slowed to 3G | Build & Run and build history |
| <img src="App/Screenshots/inspector-network-dark.png" alt="The Network tab: the app's booking requests with status, timing and size, and a 3G condition switched on"> | <img src="App/Screenshots/inspector-build-dark.png" alt="The Build tab: Build & Run and a history of builds with median times"> |
| Accessibility audit | The MCP server and agent activity |
| <img src="App/Screenshots/inspector-accessibility-dark.png" alt="The Accessibility tab: the audit and VoiceOver order"> | <img src="App/Screenshots/inspector-agent-dark.png" alt="The Agent tab: the MCP server's switch and agent activity"> |
| Apps | Logs and crash reports |
| <img src="App/Screenshots/inspector-apps-dark.png" alt="The Apps tab: installed apps"> | <img src="App/Screenshots/inspector-reports-dark.png" alt="The Reports tab: logs and crash reports"> |
| App Actions: push notifications, deep links and permissions | Device Settings |
| <img src="App/Screenshots/inspector-actions-dark.png" alt="The App Actions tab: a target app, a push notification ready to send, saved deep links and permissions"> | <img src="App/Screenshots/inspector-settings-dark.png" alt="The Device Settings tab: appearance, text size, accessibility options, location and sound"> |
| Settings ▸ Agents | Settings ▸ Remote |
| <img src="App/Screenshots/settings-agents.png" alt="Settings, Agents: the MCP server and one-click setup for agents"> | <img src="App/Screenshots/settings-remote.png" alt="Settings, Remote: remote control switched on, with a paired iPad and iPhone"> |
| Dracula theme | Nord theme |
| <img src="App/Screenshots/theme-dracula.png" alt="The main window in the Dracula theme"> | <img src="App/Screenshots/theme-nord.png" alt="The main window in the Nord theme"> |
| View Inspector | View Inspector, light |
| <img src="App/Screenshots/view-inspector-dark.png" alt="The View Inspector: a cabin-booking app's views spread apart in 3D, the outline of views on the left and the selected button's properties on the right"> | <img src="App/Screenshots/view-inspector-light.png" alt="The View Inspector in the light appearance"> |

The screenshots use demo devices and traffic. The film illustrates a simulated checkout in
Lakeside, the same sample app you can explore in the interactive tour.

## What works where

| | iOS simulator | Real iPhone or iPad | Android emulator | Real Android device |
| --- | --- | --- | --- | --- |
| Mirror, screenshots | Yes | Yes (USB audio in the Mac app) | Yes | Yes |
| Touch, keys, buttons, the screen as text | Yes | After Set Up Control… (below) | Yes | Yes |
| Fleet sharing & YAML flows | Browser, agents, suites and videos | Opt-in USB share; flow capture | Browser, agents, suites and videos | Opt-in USB share; flow capture |
| Apps and crash reports | Yes | Yes | Yes | Yes |
| Logs | Yes | Not yet | Yes | Yes |
| Device settings | Yes | Yes | Yes | Yes |
| Simulated location | Yes | Yes | Yes | No |
| Sound & microphone in browser | Sound (System Audio); experimental mic | No | Yes (over gRPC) | No |
| Network capture | Yes | After you set the proxy on the device | Yes | Yes |
| Offline testing | Optional [Mac filter](docs/simulator-network.md) (fleet) | No | Airplane mode | Airplane mode (USB) |
| Rotate | Yes | With CoreDevice orientation or a signed runner | Yes | Yes |
| Rename, delete | Yes | No | Yes | No |
| Restart, erase, clone | Yes | No | Yes (cold restart, wipe, duplicate) | No |
| Edit hardware, snapshots | No | No | Yes | No |
| Biometrics | Face ID or Touch ID | No | Fingerprint touch | No |
| Foldables | iPhone Duo, with Xcode 27 or later | iPhone Duo: follows the active screen | Book and flip foldables | Book and flip foldables |
| Build & Run | Xcode projects | Xcode projects | Gradle projects | Gradle projects |
| App actions | Push, permissions, status bar, keychain and more | No | Permissions, status bar and more | Permissions, status bar and more |
| Camera feed | Yes | No | No | No |
| Web view tools and Web Inspector | Yes | No | No | No |
| View Inspector | Views and constraints, or accessibility elements | Accessibility elements, after Set Up Control… | Accessibility elements | Accessibility elements |
| An app's files | Yes | No | Debuggable apps | Debuggable apps |
| Send and Get Clipboard | Yes | Yes | Yes | Yes |

[Devices: what works where](docs/devices.md) has the particulars of every cell. Each kind of device
can also be used from another machine, through `tether tunnel`.

A real iPhone or iPad must be paired with the Mac, have Developer Mode on and be unlocked.
Controlling one (touch, typing, reading its screen as text) starts when you choose Set Up Control…
(or run `tether control on <device>` without the Mac app): touches and buttons then reach the device
live, through its own input service, with no developer team needed. On devices that offer live accessibility, Tether
also reads the screen as text without installing anything. For other devices, Tether can build
and install a UI-test runner signed with your own developer team. Its mirror runs at
about 60 frames a second over USB and is much slower over Wi-Fi.

A real Android device works over USB or Wireless Debugging once USB debugging is enabled and
authorized.

## Requirements

- macOS 26 or later, on Apple silicon. The standalone host also has an
  [experimental Intel source build](docs/standalone.md#intel-macs).
- Xcode, for simulators, Apple Build & Run and real iPhone/iPad control.
- Android SDK (`platform-tools` for real Android devices; `emulator` and a system image for Android
  emulators), only if you want Android.
- The companion app needs iOS or iPadOS 26.
- The browser page prefers H.264 with WebCodecs, then software H.264, then MJPEG.

## Connecting an agent

1. Turn the MCP server on: the Agent tab's switch, or Settings ▸ Agents ▸ Enable MCP Server.
2. In Settings ▸ Agents ▸ Connect an Agent, press Connect next to your agent. Or do it by hand:

   ```sh
   claude mcp add --scope user tether -- /Applications/Tether.app/Contents/MacOS/tether-mcp
   codex mcp add tether -- /Applications/Tether.app/Contents/MacOS/tether-mcp
   ```

   For any other MCP client, add this to its configuration:

   ```json
   {
     "mcpServers": {
       "tether": { "command": "/Applications/Tether.app/Contents/MacOS/tether-mcp", "args": [] }
     }
   }
   ```

3. Optional, in the same pane: install the `tether` command in `~/.local/bin`, and the agent skill
   for Claude Code and Codex.

`tether-mcp` is a small helper inside the app that relays the agent's stdio to Tether's socket and
starts Tether when it is not running. The skill and a reference of every tool's arguments are in
[`Core/crates/tether-cli/skill/tether`](Core/crates/tether-cli/skill/tether).

The first time an agent types on a simulator, Tether turns off AutoFill Passwords and Passkeys
there (Settings ▸ General ▸ AutoFill & Passwords turns it back on), because its strong-password
sheet swallows typed passwords.

Without the Mac app, point the agent at the standalone `tether-mcp` instead; see
[Tether without the Mac app](docs/standalone.md#4-connect-an-mcp-agent-without-tetherapp). Tether
is also in the MCP Registry and installs as a Claude Code plugin
(`claude plugin install tether --marketplace ldakhoa/tether`), which adds an agent that drives a
device on a small, fast model; both run the npm package, see
[the plugin directories and the MCP Registry](docs/standalone.md#from-the-plugin-directories-and-the-mcp-registry).

## Standalone CLI and browser UI without the Mac app

The `tether` command, `tether-mcp`, the daemon and the browser page run without installing or
opening `Tether.app`. The host needs an Apple silicon Mac with macOS 26 or later, and Xcode for iOS
simulators. Install them with Homebrew (`brew tap ldakhoa/tether`, then `brew install tether`), or
run [the same package from npm](https://www.npmjs.com/package/@tether-cli/tether) with Node.js
without installing it: `npx @tether-cli/tether` starts the host, and
`npx @tether-cli/tether <command>` runs any other `tether` command.

```sh
tether serve                 # the browser page on http://localhost:48632/, and the CLI and MCP socket
tether serve --demo          # made-up devices, no simulator needed
tether serve --network       # also over HTTPS on the local network
tether serve --tunnel        # the browser page through a cloudflared quick tunnel
tether serve --no-web        # the CLI and MCP server only
tether serve --android-only  # Android emulators and connected Android devices only
```

`tether serve` prints a pairing link for the browser page.
[Tether without the Mac app](docs/standalone.md) covers the rest: building the tools from source,
network capture, settings, Android hosts, connecting an agent and using the CLI from another
machine.

## Guides

**Core**

- [How Tether works](docs/architecture.md): architecture overview, device backends, streaming
  pipelines, MCP server, Tether Fleet and build flow.
- [The `tether` command](docs/cli.md): more commands, exit statuses, approvals in a terminal and
  use from another machine.
- [Benchmarks](docs/benchmarks.md): one confirmed tap against WebDriverAgent, Appium and
  XcodeBuildMCP, and how long whole tasks take three agents, before and after, with `run_steps`
  and with `run_goal`.
- [Devices: what works where](docs/devices.md): the full table, real devices, managing simulators
  and emulators, and iPhone Duo.
- [Inspecting views and web pages](docs/inspecting.md): the View Inspector, the Web Inspector and
  visual reviews.
- [Remote control](docs/remote.md): the browser page, audio/microphone and the companion app.
- [Tether without the Mac app](docs/standalone.md): the standalone host, CLI, Intel Macs and MCP
  server.

**Flows and agent tools**

- [Running a flow](docs/flows.md): write, capture, import and run YAML flows on one device or
  across a fleet.
- [Videos on flow reports](docs/run-videos.md): attach silent step-by-step videos to fleet runs.
- [The agent skill and tool reference](Core/crates/tether-cli/skill/tether): what agents read.
- [URLSession metrics](Packages/TetherNetworkMetrics/README.md): an app's requests in the Network
  tab without a proxy.

**Tether Fleet**

- [Share simulators with your team](docs/team-simulators.md): set up a first fleet, invite
  teammates and test a build in a browser.
- [How a fleet works](docs/fleet.md): fleet architecture and the complete list of Fleet guides.
- [The `tether-fleet` command](docs/fleet-cli.md): upload builds, run flows and serve Fleet MCP
  from Linux or macOS CI.
- [Connect agents and CI to a fleet](docs/fleet-agents.md): tokens, MCP configuration and a CI
  recipe.
- [Operating a fleet](docs/fleet-operations.md): run the hub as a service, HTTPS, backups,
  upgrades and removal.
- [Fleet security](docs/fleet-security.md): trust boundaries, credentials and what the hub can see.
- [Offline tests on iPhone and iPad simulators](docs/simulator-network.md): block new external
  connections in a fleet browser session with the optional Mac filter.
- [Troubleshoot a fleet](docs/fleet-troubleshooting.md): hub messages, Macs, sign-in, devices and
  CI.

See [docs/README.md](docs/README.md) for the full index of all guides.

## Building from source

For the Mac app on Apple silicon, you need Xcode, [Tuist](https://tuist.dev), and [rustup](https://rustup.rs).
The browser build also needs Node.js 22.18 or later, npm, and the matching `wasm-bindgen-cli`.
The build script prints the exact `wasm-bindgen-cli` install command if you need it.

Run these commands from the repository root so rustup uses [Rust 1.100.0](rust-toolchain.toml).

```sh
rustup toolchain install --no-self-update
rustup target add aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim wasm32-unknown-unknown
make setup    # builds the Rust libraries, Swift bindings and browser client, then writes the workspace
make run      # builds the app and opens it
make standalone  # builds tether, tether-mcp, tether-daemon and helpers without Tether.app
```

`make` on its own lists every command: building, the tests and lints (`make check` runs them
all), the iOS app, a release.

Or open `Tether.xcworkspace` after `make setup` and run the Tether scheme. The build is signed
ad hoc, so it needs no developer team. A Debug build is named "Tether Debug" and keeps its own
preferences, folders and socket, so it can run beside a release build. Because an ad hoc signature
changes with every build, a build from source keeps remote control's keys in a file only you can
read, and device passcodes only until it quits, instead of in the Keychain.

The tests and lints, and the rules for running them on a Mac that several people or agents share,
are in [CLAUDE.md](CLAUDE.md#building-and-checking). `Scripts/release-mac.sh` makes a signed,
notarized disk image; it takes the signing identity, the notary profile and the update key from
your Keychain and environment, never from the repository.

The companion app has its own Tuist project in `iOS/`. `make install-ios DEVICE="<device name>"`
(`Scripts/install-ios-app.sh`) builds it for your team (`TETHER_DEVELOPMENT_TEAM`) and installs it
on a device. Its App Store build is made by Xcode Cloud, which `iOS/ci_scripts/ci_post_clone.sh`
prepares.

## How it is put together

| Folder | What is in it |
| --- | --- |
| [`App/`](App) | The Mac app: SwiftUI, Swift 6 with complete strict concurrency. |
| [`Packages/`](Packages) | Swift packages, one per concern: simulators, real devices, Android, the daemon, the inspector, recording, themes, the Web Inspector, the View Inspector, remote control, shared web UI (`TetherWebShared`), the optional offline simulator network filter (`TetherNetworkFilter`), diagnostics. |
| [`Core/`](Core) | The Rust workspace (15 crates): the tools, approvals, flows and MCP server (`tether-core`), `tether`, `tether-mcp`, the self-hosted fleet hub (`tether-hub`) and host link (`tether-hub-link`), the remote Fleet CLI (`tether-fleet`), the capture proxy (`tether-net`), the remote protocol and WebAssembly clients (`tether-remote`, `tether-h264-wasm`), and UniFFI bindings. See [Core/README.md](Core/README.md). |
| [`Fleet/`](Fleet) | The Fleet hub's React dashboard and its tests. See [Fleet/README.md](Fleet/README.md). |
| [`iOS/`](iOS) | The iPhone and iPad companion app. |
| [`Tools/`](Tools) | Standalone distribution (`tether-distribution`), the Fleet documentation site (`fleet-docs`), tap timing and automation benchmarks (`TapTiming`, `AutomationBench`), the Lakeside demo app and dev-server middleware (`tether-middleware`). |
| [`docs/`](docs) | All guides, indexed in [docs/README.md](docs/README.md). |
| [`Scripts/`](Scripts) | Building the Rust core, helpers and standalone packages, CI and doc checks, releasing, and taking turns at builds and simulators on a shared Mac. |

Simulators are driven through the frameworks Xcode installs (CoreSimulator and SimulatorKit); real
devices through `devicectl`, screen capture and XCUITest; Android emulators over adb's protocol,
the emulator console and gRPC, with no adb or Java install needed. See
[How Tether works](docs/architecture.md) for the full architecture, streaming pipelines and MCP
internals.

## Acknowledgements

- Simulator input adapts the HID message layout and touch technique from
  [idb](https://github.com/facebook/idb) (MIT); see
  [Packages/TetherSimulator/NOTICE](Packages/TetherSimulator/NOTICE).
- [Sparkle](https://sparkle-project.org) for updates, [UniFFI](https://github.com/mozilla/uniffi-rs)
  for the Swift bindings, [rmcp](https://github.com/modelcontextprotocol/rust-sdk) for the MCP
  server, and [LookinServer](https://github.com/QMUI/LookinServer) for view inspection in apps
  that include it.

## License

Tether is free software under the [GNU General Public License, version 3](LICENSE). You may use
it, study it, change it and share it; if you distribute a changed version, its source must be
available under the same license. The projects it builds on keep their own licenses (see
[Acknowledgements](#acknowledgements)).

If Tether is useful to you, a [star on GitHub](https://github.com/ldakhoa/tether) helps other
people find it.
