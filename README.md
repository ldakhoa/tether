<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="128" height="128" alt="Tether's app icon: a mint phone on a coral cable">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  Mirror and control iPhones, iPads, simulators, Android emulators and real Android devices from your Mac,<br>
  and hand the same devices to your coding agent while you watch.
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
  <a href="https://khoale.space/apps/tether/">Website</a> ·
  <a href="#install">Install</a> ·
  <a href="#features">Features</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#what-works-where">What works where</a> ·
  <a href="#connecting-an-agent">Connect an agent</a> ·
  <a href="#standalone-cli-and-browser-ui-without-the-mac-app">Standalone CLI &amp; browser</a> ·
  <a href="#building-from-source">Build from source</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/main-light.png">
    <img src="App/Screenshots/main-dark.png" width="900" alt="Tether's main window: a sidebar of devices, a mirrored iPhone in the middle and the inspector on the right">
  </picture>
</p>

Tether is a macOS app. It shows a device's screen in a Mac window, lets you touch and type on it,
and puts the tools you reach for while building an app (logs, crashes, network traffic, Build & Run,
accessibility checks) in an inspector beside it. The same devices are available to AI coding agents
such as Claude Code, Codex and Cursor through a Model Context Protocol (MCP) server, and to scripts
and CI through the `tether` command, with you approving anything risky.

> Tether is young. Simulators are the most complete; real devices and Android emulators cover less
> (see [What works where](#what-works-where)).

## Install

1. Download the disk image from the
   [latest release](https://github.com/ldakhoa/tether/releases/latest) and drag Tether to
   Applications. It needs macOS 26 on Apple silicon and updates itself from then on. Or
   [build it from source](#building-from-source).
2. Open Tether and pick a simulator, an emulator or a connected device in the sidebar. Simulators
   need Xcode; see [Requirements](#requirements).
3. To hand devices to a coding agent, turn the MCP server on and press Connect next to your agent
   in Settings ▸ Agents; see [Connecting an agent](#connecting-an-agent).

Only need the `tether` command, the MCP server and the browser page, without the Mac app? Install
them with Homebrew and start the host:

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

With Node.js, `npx @ldakhoa1/tether` starts the same host without installing anything. See
[Standalone CLI and browser UI without the Mac app](#standalone-cli-and-browser-ui-without-the-mac-app).

## Features

### Built for coding agents

- **An MCP server with more than 90 tools.** An agent reads the screen as an accessibility tree in
  text (`describe_ui`), taps by label or identifier instead of guessing pixels, waits for elements
  instead of sleeping (`wait_for`), fills forms, runs a batch of steps, builds and runs a project,
  reads logs and crash reports, captures network traffic, finds an element in a web view by CSS
  selector or screen point and reads the page's HTML and console, reads and changes live UIKit
  views (through [LookinServer](https://github.com/QMUI/LookinServer)), feeds an image, a video or
  a Mac camera to a simulator's camera, folds an iPhone Duo, and sets location, language and device
  settings.
- **You stay in charge.** The server is off until you turn it on, and it listens on a Unix socket
  on your Mac, not on the network. Installing or removing an app, deleting a simulator, opening a
  URL, running a script in a web page, writing an app's files and similar actions ask you first.
  When something needs a person (Face ID, a passcode, a sign-in, a purchase), the agent hands the
  device to you and waits. Two agents on one device take turns. The first time an agent types on a
  simulator, Tether turns off AutoFill Passwords and Passkeys there (Settings ▸ General ▸ AutoFill &
  Passwords turns it back on), because its strong-password sheet swallows typed passwords.
- **Set up in one click** for Claude Code, Codex, Cursor, VS Code and Antigravity, with a snippet
  to paste for any other MCP client. An agent skill teaches Claude Code and Codex how to use the
  tools well.

### The `tether` command

The same tools from a shell, a script or CI:

```sh
tether devices
tether elements --refs                        # the screen as text with @eN element refs
tether tap @e2 --settle                       # tap and wait for the UI to settle with a diff
tether wait-for "Welcome" --within 20
tether screenshot -o shot.png
tether record start --index                   # record with a frame/input timeline sidecar
tether record changes movie.mp4               # inspect recordings offline (frame, diff, changes)
tether buffer start --seconds 15              # opt-in rolling frame history
tether permissions grant notifications com.example.app
tether camera placeholder                     # animated test pattern, mirror mode, or movie capture
tether ca-debug color-blended on              # Core Animation debug overlays & memory warnings
tether add-media photo.png                    # import photos/videos into Photos or Android's gallery
tether fold half-open                         # an iPhone Duo simulator
tether device-settings set appearance dark    # appearance, text size, accessibility options
tether location set 51.5007 -0.1246           # or play a route, then clear
tether status-bar clean                       # 9:41 and full bars, for screenshots
tether push com.example.app --title Hello     # a push notification on a simulator
tether defaults com.example.app               # what the app saved in UserDefaults
tether emulator duplicate "Pixel 9" "Clean"   # copy, edit or wipe a stopped emulator
tether snapshots save "Signed in"             # a running emulator's state, to load back later
tether audit --largest-text                   # accessibility problems on this screen
tether views tree --depth 4                   # live UIKit views of apps with LookinServer
tether logs --level error --last 60
tether network requests --status error        # recorded HTTP and HTTPS traffic
tether build-run MyApp.xcodeproj --scheme MyApp
tether simulator run -- ./ui-tests.sh         # a temporary simulator for one job
tether headless --device-set /tmp/sims        # no window; approvals in the terminal
tether serve --demo                           # standalone daemon without Tether.app
tether remote browser                         # a link and a code for remote control in a browser
```

Every tool has a command of its own, and `tether <command> --help` shows an example. `tether tools`
lists the tools, `tether tools <tool>` shows one with its arguments and `tether call <tool>
key=value …` runs any of them by name. Exit statuses tell a failed tool (1) from Tether not running
(3), from a person declining an approval (4) and from nobody being there to approve (7), so a
script can stop instead of retrying.

Without the app, a `tether` command typed in a terminal asks its approvals there when nobody
watches the daemon (a detached or auto-started one): the same question as the app's sheet,
answered on the keyboard, never by piped input or by the tool's arguments. Run with no terminal,
as an agent's subprocess or a script, it is refused with exit status 7, and so is an agent
connected to the daemon over MCP; `request_user` works the same way. Actions that erase data are
asked every time and never pre-approved.

Run `tether tunnel` on the Mac to use those tools from another machine. The tunnel prints an HTTPS
URL and a bearer token. On the client, set `TETHER_AUTH_TOKEN` and run `tether connect <url>` to save
the address. `tether disconnect` clears it. The tunnel runs in the foreground and requires Tether's
MCP server to be on. It uses `cloudflared` by default, or accepts `--public-origin` for an existing
reverse proxy.

### Mirror and control

- The device's screen in a Mac window, drawn inside its frame, live.
- Click to tap, drag to swipe, pinch with two fingers, type with the Mac's keyboard (Capture
  Keyboard sends every key, shortcuts included, to the device).
- Drag up from the bottom edge of an iPhone or iPad simulator's mirror to go Home, including
  from the bottom of the iPhone Duo's inner display.
- Home, lock, volume, Siri and the app switcher; the Digital Crown and side button on Apple Watch
  simulators; rotation; folding and unfolding iPhone Duo simulators and foldable Android devices;
  touching an Android emulator's fingerprint sensor (once it has a screen lock and an enrolled
  fingerprint); a compact window with only the screen.
- Zoom the mirror in place, fit it to the window, or show the device at physical size. Hold
  Option–Command and drag to pan when the mirror extends beyond the canvas.
- Screenshots and screen recordings (MPEG-4 or QuickTime), with or without the device drawn
  around them.

### iPhone Duo

- An iPhone Duo simulator folds and unfolds from the bar under the mirror: Closed, Partially Open
  or Open, or any hinge angle with the slider that takes the buttons' place while Option is held.
- With its frame shown, a Duo is drawn with Xcode's own model of the device, read from the Xcode
  the simulators run from, and folds, unfolds and turns between its screens as in Device Hub, at
  one scale open or closed. Without that model, an open Duo is drawn bent at its hinge. The
  mirror shows whichever screen is lit, the cover or the inner one, the right way up.
- Clicks, touches and the screen as text follow the screen that is lit, so a tap lands on the
  point drawn under the pointer on either half.
- Agents and scripts fold it too (`tether fold half-open`, or a hinge angle in degrees) and are
  told which screen is in use. Folding needs Xcode 27 or later.

<p align="center">
  <img src="App/Screenshots/duo-fold.webp" width="900" alt="Tether's main window with an iPhone Duo selected: the Duo unfolds from its cover screen to its inner screen, turning sideways, and folds closed again">
</p>

### One list for every device

- Real iPhones, iPads and Android devices (USB and Wireless Debugging), iOS, iPadOS and watchOS
  simulators, and Android emulators (phones, tablets, book foldables and flip foldables) in one
  sidebar, with sorting, a filter and sections you can collapse.
- Create, rename, boot, shut down and delete simulators and Android emulators without opening
  Xcode or Android Studio, in the Mac app, from a row's context menu in the browser page, and for
  agents (who must ask you before deleting). An emulator can also start with a cold boot, without
  the state it saved when it last stopped, have its apps and data wiped once it is shut down
  (agents must ask you first; the browser page asks in its own dialog), and show its AVD folder in
  Finder. While it is shut down,
  Edit… changes its name, memory, processor cores and boot option (quick or cold) for its next
  start, and Duplicate… copies it with its apps and data under a new name and AVD ID, in the Mac
  app, from the row's context menu in the browser page, and for agents without asking.
- A device that cannot be used says why and how to fix it (not paired, Developer Mode off, USB
  debugging unauthorized, locked since it restarted, out of reach).

### An inspector beside the mirror

| Tab | What it does |
| --- | --- |
| Info | Model, OS, connection, identifier, and how the mirror is running (engine, resolution, frame rate). |
| Device Settings | Appearance, Liquid Glass, text size, accessibility options (reduce motion, slow animations, high contrast, colour filters), volume, simulated location and route playback, language and region; an Android emulator's battery (level, charger, status, health), the speed and latency of its whole network link, and its cellular radio (data and voice state, signal strength), plus calls and text messages that arrive on it, and the snapshots of a running one: save its state under a name, load a snapshot back or delete one, each after you confirm it. |
| Apps | Choose **Add Apps…** or drop builds onto the device mirror or Apps tab to install. Use an `.app` or `.ipa` built for the selected Apple device, or an `.apk` for Android. Launch, terminate, uninstall, or download an app's data. |
| Reports | The system log with process and level filters, pause and follow; crash reports summarised to the exception and the crashed thread. |
| Network | App Metrics shows live URLSession summaries from opted-in Debug apps on iOS simulators. Proxy captures HTTP and HTTPS headers and bodies, exports HAR and cURL, and can slow or fail traffic. |
| Build & Run | Builds an Xcode or Android Gradle project onto the device and runs it, with a history of builds: count, median time, clean against incremental, failures. |
| App Actions | Send a push notification (iOS simulators), grant or revoke runtime permissions, override the status bar, reset the keychain (iOS simulators). |
| Accessibility | Audits the screen for missing labels, small touch targets, low text contrast, unlabelled images and repeated labels, at the largest text size too; steps through the screen in the order VoiceOver reads it, outlining each element, tapping it and reading it aloud. The browser page does both. |
| Agent | The MCP server's switch, connected agents and what they did on this device. |

### Inspect views and web pages

- **View Inspector** (Device ▸ Inspect Views…): the app in front taken apart layer by layer, in
  perspective 3D or flat 2D, with an outline and a searchable property inspector. Close a branch
  to combine its contents on one canvas plane, drawn by the app as one picture when it can, or
  double-click it there to open it. Hold Option over another view to measure its distances from
  the selected one, and right-click a view to focus on it, hide it from the canvas or copy its
  class name or text.
  - On iPhone and iPad simulators it shows the real views of any app Tether relaunches for
    inspection (Relaunch to Inspect), with no SDK in the app: UIKit views with their Auto Layout
    constraints, and the hosting views and drawing layers of SwiftUI screens.
  - An app that includes [LookinServer](https://github.com/QMUI/LookinServer) is read through it.
  - For an app it hasn't relaunched, the window asks first and can show the app's accessibility
    elements instead. System apps, other simulators, Android emulators and real devices Tether
    can control show accessibility elements too, each drawn with its part of the screen.
  - The browser page has it too (More Actions ▸ Inspect Views…), read-only: apps that include
    LookinServer in 3D or 2D with their outline and properties, and accessibility elements cut from
    a screenshot for any other app or device, with the same choice of levels, hidden views and
    clipped content. Its canvas follows the outline as the Mac's does (a closed branch is one
    picture, a double-click opens it or focuses on it), holding Option measures from the selected
    view to the one under the pointer, and a secondary click focuses on a view, hides it from the
    canvas or copies its class name or text.
- **Web Inspector** (Device ▸ Inspect Web Views…): the Web Views window lists the Safari pages and
  inspectable web views of an iPhone or iPad simulator by app, and opens Safari's own Web
  Inspector on any of them in a Tether window. The inspector's element picker works on the mirror:
  move over the device's screen to highlight the element under the pointer, and click to select
  it. A web view inside an app is listed when the app sets `isInspectable`.

### And more

- **Remote**: a companion iPhone and iPad app (in [`iOS/`](iOS)) mirrors and controls the Mac's
  devices over the network. Pair with a code, a QR code or a link. A browser can do it too:
  Settings ▸ Remote ▸ Open in Browser opens a page that mirrors and controls the devices (single
  device or a live multi-device grid, with trackpad/mouse scroll forwarding, trackpad
  pinch-to-zoom, bottom-edge scroll-up to Home, Shake, Mute, Control Center, Notification Center
  and Spotlight for iPhone and iPad simulators, Quick Settings and the notification shade for
  Android emulators, Siri or Assistant, the Digital Crown of a watchOS simulator (scroll over
  its screen, or ⌘↑ and ⌘↓), the Design Tools' Magnifier, an orientation picker and media import into simulator
  Photos or an Android emulator's gallery, by drag and drop or More Actions ▸ Import Media…), with
  nothing to install. Its + menu makes a
  new iOS, iPadOS, watchOS, tvOS or visionOS simulator, or an Android emulator when the Mac has an
  Android SDK with a system image, as the Mac's New Simulator sheet does, or starts a simulator or
  emulator that is shut down. A device's context menu follows the Mac's: Open in New Window (a
  second window of the page showing that device), Reconnect, Stop Mirroring, Copy Identifier,
  Rename…, Edit…, Duplicate…, Wipe Data…, Delete…, Shut Down…, Start and Cold Boot, plus Restart,
  with what does not apply to the device right now greyed out. Delete… and Wipe Data… ask in the
  page, in the Mac's words, and not again on the Mac: a paired browser can erase any simulator or
  Android emulator on the Mac, never a real device. Allow on
  This Network lets other machines on the same network open the page over HTTPS too, and an SSH
  forward, `tether remote browser --tunnel`, `tether serve --tunnel` (standalone without
  Tether.app), an HTTPS reverse proxy or development-server middleware (`Tools/tether-middleware`)
  reaches it from further away (see Requirements). On a Mac nobody sits at, `tether headless
  --remote-browser` or `tether serve` turns the page on for that run, and
  `tether remote browser` (or an agent's `start_browser_pairing`) prints the link, an SSH forward
  and a pairing code to hand to someone elsewhere. The person at the Mac approves each pairing
  unless the run was started with `--allow start_browser_pairing`, and nothing of it is saved in
  Settings. Beside the mirror, the page has a panel of debugging tools: read-only WebKit
  inspection (page list, console, DOM HTML, CSS selector highlighting and picking an element by
  pointing at the mirror), installed apps with
  the Mac's scopes, launch and quit controls, Copy Bundle Identifier, read-only views of an app's
  User Defaults (on a simulator) and data container (on a simulator or emulator, with downloads),
  simulator permissions for the app in front, camera placeholder/mirroring and Core Animation debug
  overlays, and Reports. Reports shows recent logs and lets you filter crash, hang and
  diagnostic reports, read their summaries or originals and save them. Settings shows the device's appearance,
  accessibility options, sound and simulated location (preset places, coordinates or a GPX route
  played at the route editor's walking, cycling, driving or typed speed),
  with controls for the options that device supports. The panel uses the browser's paired access, and each call shows in
  the activity list under the browser's name. Settings ▸ Remote ▸ Allow Debugging Tools in the
  Browser controls access to the panel. Its Agent tab, there on the Mac app's page and
  `tether serve`'s alike, shows whether the MCP server is on, how many agents are connected, how
  to connect one to that host, and the last 100 calls agents made, as they happen (the tool, a
  summary, the device, times and outcome, never the arguments); an MCP pill in the bottom bar
  pulses while an agent drives the device on screen. Only the person at the Mac turns the server
  on or off, and Clear empties the list in that browser only. Its Network tab starts and stops capture on a simulator or
  emulator and follows the requests live, with headers, bodies, timing, network conditions, Copy
  URL, Copy as cURL, header copies, Save Body… and Export HAR…, which the page builds and the
  browser saves; Settings ▸ Remote ▸ Allow Network Capture in the Browser turns it off,
  and a capture the browser started stops a minute after the last browser leaves. `tether serve`
  captures too, for the CLI and agents; because captured traffic shows credentials, its page offers
  capture only when it is started with `--browser-network-capture`, and otherwise says so. The
  page's screenshots can include the device frame, and a recording made from the browser is saved
  on the Mac and downloaded by the browser that made it, with nothing else on the Mac reachable
  that way. The page has a Settings window of its own (More Actions ▸ Settings…, or ⌘,) with
  panes like the Mac app's: the device frame, touches and stream codec, its appearance and colour
  theme (the Mac app's built-in themes), and the frame around screenshots. They are kept in the
  browser.
- **Themes**: 27 built-in colour themes and your own, imported and exported as JSON files. The
  browser page offers the same built-in themes.
- **Diagnostics export** for bug reports, with names, paths and device identifiers scrubbed.
- No analytics and no account. The only server Tether calls on its own is GitHub, to check for
  updates.

## Screenshots

| | |
| --- | --- |
| Network capture, with traffic slowed to 3G | Build & Run and build history |
| <img src="App/Screenshots/inspector-network-dark.png" alt="The Network tab: recorded requests with status, timing and size, and a 3G condition switched on"> | <img src="App/Screenshots/inspector-build-dark.png" alt="The Build tab: Build & Run and a history of builds with median times"> |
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
| <img src="App/Screenshots/view-inspector-dark.png" alt="The View Inspector: an app's views spread apart in 3D, the outline of views on the left and the selected button's properties on the right"> | <img src="App/Screenshots/view-inspector-light.png" alt="The View Inspector in the light appearance"> |

Every image is taken in the app's demo mode, with made-up devices and traffic.

## What works where

| | iOS simulator | Real iPhone or iPad | Android emulator | Real Android device |
| --- | --- | --- | --- | --- |
| Mirror, screenshots | Yes | Yes | Yes (gRPC or 60 fps H.264) | Yes (60 fps H.264 agent over ADB) |
| Touch, keys, buttons, the screen as text | Yes | After Set Up Control… (below) | Yes (multi-touch, fingerprint sensor) | Yes (multi-touch) |
| CLI from another machine | Via `tether tunnel` | Via `tether tunnel` | Via `tether tunnel` | Via `tether tunnel` |
| Apps and crash reports | Yes | Yes | Yes | Yes |
| Logs | Yes | Not yet | Yes | Yes |
| Device settings, simulated location | Yes (volume is the simulator's own, on top of the Mac's; 0 mutes it) | Yes | Yes (appearance, text size, reduce motion, slow animations, contrast, colour filters, volume, location & routes, battery, network speed & latency, cellular state, incoming calls & SMS) | Yes (appearance, text size, reduce motion, slow animations, contrast, colour filters, volume) |
| Liquid Glass | Clear/Tinted or opacity, as reported by Xcode | Opacity, on supported versions of iOS and iPadOS | No | No |
| Network capture | [App Metrics](#urlsession-metrics-on-ios-simulators) or automatically routed Proxy | You set the proxy and trust the certificate on the device; Tether lists the steps (a browser cannot start it) | Routed automatically | Routed automatically via `adb reverse` (a browser cannot start it) |
| Rotate | Yes | No | Yes | Yes (via `user_rotation`) |
| Rename, delete | Yes (Mac app, browser page and agents) | No | Yes, and wipe its data while shut down (Mac app, browser page and agents; agents must ask you before deleting or wiping) | No |
| Edit hardware settings, duplicate | No | No | While shut down (Mac app, browser page and agents) | No |
| Snapshots | No | No | While running: list, save, load and delete (the browser page lists and saves only; agents must ask you before loading or deleting) | No |
| Foldables | iPhone Duo, with Xcode 27 or later | No | Book & flip foldables (dual-display & sub-region), hinge angles & 3D bend | Live posture & Cover/Inner display tracking + 3D bend |
| Build & Run | Xcode projects | Xcode projects | Android Gradle projects | Android Gradle projects |
| App actions | Push, rich permissions (TCC, notifications, location) & listing, status bar, keychain, CA debug overlays, memory warning, media import, Unicode paste | No | Permissions, status bar (Demo Mode), memory warning, media import, Unicode paste | Permissions, status bar (Demo Mode), memory warning, media import, Unicode paste |
| Camera feed | Yes (image, video, Mac camera, animated placeholder, preview mirroring, movie recording) | No | No | No |
| Web view tools and Web Inspector | Yes | No | No | No |
| View Inspector | Views and constraints of apps Tether relaunches for inspection, or that include LookinServer; accessibility elements of others; in the browser page, apps that include LookinServer and accessibility elements | Accessibility elements, after Set Up Control… | Accessibility elements | Accessibility elements |
| An app's files | Yes | No | Debuggable apps | Debuggable apps |

A real iPhone or iPad must be paired with the Mac, have Developer Mode on and be unlocked.
Controlling one (touch, typing, reading its screen as text) uses a small UI-test runner that Tether
builds with Xcode, signs with your own developer team and installs when you choose Set Up Control….
Over USB its mirror is the live screen stream macOS offers for connected iPhones and iPads, about
60 frames a second, which macOS puts behind camera access and asks about once. Over Wi-Fi, or
without that access, the mirror is a series of screenshots and much slower.

A real Android device (phone, tablet, book foldable or flip foldable) works over USB or Wireless
Debugging once USB debugging is enabled and authorized. Tether connects to the local ADB server and
streams H.264 video decoded with VideoToolbox alongside binary multi-touch and keyboard injection.

## URLSession metrics on iOS simulators

In your app's Xcode project, choose **File → Add Package Dependencies → Add Local** and select
[`Packages/TetherNetworkMetrics`](Packages/TetherNetworkMetrics) from a Tether checkout. Add the
`TetherNetworkMetrics` product to your app target. Forward the metrics callback from your
`URLSessionTaskDelegate` and use that delegate when creating the session.

```swift
import Foundation
import TetherNetworkMetrics

final class CatalogDelegate: NSObject, URLSessionTaskDelegate {
    func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        didFinishCollecting metrics: URLSessionTaskMetrics
    ) {
        TetherNetworkMetrics.record(task: task, metrics: metrics, endpoint: "catalog.list")
    }
}

let session = URLSession(configuration: .default, delegate: CatalogDelegate(), delegateQueue: nil)
```

Omit `endpoint` for an unlabeled request. Use a fixed source-code label of up to 64 ASCII
letters, digits, dots, hyphens or underscores. A delegate that handles multiple endpoints can
choose among fixed labels for each task.

Run a Debug build of your app on an iOS simulator. In Tether, select that simulator and open
**Network → App Metrics → Start Capture**. Give the simulator log stream a moment to connect
before sending a request. Each completed HTTP or HTTPS task logs its method, HTTP status if
available, duration in milliseconds, and request and response byte totals (headers and bodies
across its transactions), plus the optional label. The unified log message contains only those
fields. The package emits them only in Debug builds for the iOS simulator.

Keep the Network tab open while capturing. **Stop Capture** stops adding rows in Tether,
and **Clear** removes the displayed rows. Use **Proxy** in the same tab when you need traffic
inspection, exports, or network conditions.

## Requirements

- macOS 26 or later, on Apple silicon.
- Xcode, for simulators, Apple Build & Run and real iPhone/iPad control.
- Android SDK (`platform-tools` for real Android devices; `emulator` and a system image for Android
  emulators), only if you want Android.
- The companion app needs iOS or iPadOS 26.
- Open in Browser prefers H.264 with WebCodecs and falls back automatically to encrypted MJPEG on
  browsers or VMs without WebCodecs (More Actions ▸ Stream Codec switches between Auto, H.264 and
  MJPEG). Tether serves the page on this Mac's `localhost`. With Settings ▸ Remote ▸ Allow on This
  Network on, it also serves it over HTTPS at `https://<name>.local:<port>/` to machines on the
  same local network, with a certificate Tether makes for itself and keeps. The browser warns
  about that certificate the first time: compare the SHA-256 fingerprint it shows with the one in
  Settings ▸ Remote before going on. Another machine can also open the page through a tunnel you
  run: an SSH forward (`ssh -L 9000:localhost:<port> your-mac`, then `http://localhost:9000/`
  there), or a proxy on the Mac that serves HTTPS and forwards to `localhost:<port>`, such as
  Tailscale Serve, with its name added under Settings ▸ Remote ▸ Also Allow These Addresses. Every
  way, the browser still pairs with a code.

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

## Standalone CLI and browser UI without the Mac app

You can run the `tether` CLI, `tether-mcp`, `tether-daemon` and the paired browser UI completely
independently without installing or opening `Tether.app`. The host needs an Apple silicon Mac with
macOS 26 or later, and Xcode for iOS simulators.

Install them with Homebrew:

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

Or run the same package with Node.js, without installing it: `npx @ldakhoa1/tether` starts the
host, and `npx @ldakhoa1/tether <command>` runs any other `tether` command.

`tether serve` prints a pairing link for the browser page; add `--network` to open it from another
computer or phone on the same network. The
[standalone installation guide](Tools/tether-distribution/README.md) has the details and how a
release is packaged. To build the same tools from source instead, follow the steps below; the
commands after step 1 then run from `build/standalone/bin`.

### 1. Build the standalone tools

```sh
make standalone          # binaries and browser assets
make standalone-cli      # binaries only
make standalone-web      # browser assets only
export PATH="$PWD/build/standalone/bin:$PATH"
```

Use `make install-cli` to install `tether` and `tether-mcp` in `~/.local/bin` and the daemon
and helpers under `~/.local/share/tether/bin`. For an existing build, run
`Scripts/install-standalone.sh --from /path/to/standalone`. Add `~/.local/bin` to your PATH.

`build/standalone/bin/` contains the daemon, CLI tools and device helpers. The static browser
assets are in `build/standalone/web/`. Keep those directories next to each other for automatic
discovery, or point `tether serve --web-root <path>` at the assets after moving them.
[Daemon guide](Packages/TetherDaemon/README.md)

### 2. Run the browser UI and CLI together (one command)

`tether serve` starts `tether-daemon` on the MCP Unix socket. When `web/` is alongside the
daemon's `bin/` directory, it also starts the browser page on `http://localhost:48632/` and
prints a pairing link. For a user-local install, put the assets in `~/.local/share/tether/web/`.

```sh
tether serve                                          # browser page on :48632 + CLI/MCP socket
tether serve --demo                                   # try it with synthetic devices, no simulator needed
tether serve --port 48635                             # custom browser port (0 picks a free port)
tether serve --network                                # also serve over LAN HTTPS + print cert fingerprint
tether serve --browser-network-capture                # let paired browsers capture network traffic
tether serve --tunnel                                 # expose browser page via cloudflared quick tunnel
tether serve --public-origin https://sim.example.com  # use an existing HTTPS reverse proxy (e.g. Tailscale Serve)
tether serve --http-port 48630                        # browser page + remote HTTP MCP bridge together
```

Open the printed `http://localhost:48632/#pair=<code>` (or `Public: https://…/#pair=<code>` with
`--tunnel`) in your browser to mirror and control devices while running `tether` commands in another
terminal. To pair additional browsers later without restarting, start with
`--allow start_browser_pairing` and run `tether remote browser` (or `tether remote browser --tunnel`):

```sh
tether-daemon --web --pair --allow start_browser_pairing
# In another terminal whenever you want a fresh pairing link:
tether remote browser
tether remote browser --tunnel
```

To serve the static files from a separate web server, run `tether serve --web-api-only` and proxy
`/config.json` and the `/ws` WebSocket upgrade from the web server to Tether. Pass
`--public-origin https://sim.example.com` to print a pairing link for that deployment.
[Separate web server setup](Packages/TetherRemote/Web/README.md#serving-the-browser-assets-from-a-separate-web-server)

You can also mount the standalone browser UI inside an existing Vite, Express, Expo or Metro dev
server at `/.tether/` using [`Tools/tether-middleware`](Tools/tether-middleware/README.md) while
`tether serve` is running.

### 3. Run the CLI and daemon only (without the browser page)

Pass `--no-web` when you only want the CLI and MCP server (approvals are answered in the terminal,
or pass `--detached --allow all` for CI; `--allow` covers only that daemon, and never actions that
erase data):

```sh
tether serve --no-web                          # foreground daemon on the default socket
tether serve --no-web --demo                   # synthetic devices, no simulator needed
tether serve --no-web --device-set /tmp/sims   # isolated CoreSimulator device set
```

Use `tether` from any other terminal:

```sh
tether devices
tether elements --refs
tether tap @e1 --settle
tether record start --index
tether buffer start --seconds 15
tether simulator run -- ./ui-tests.sh
```

When `tether` or `tether-mcp` runs outside `Tether.app`, it automatically finds and launches the
sibling `tether-daemon` (or `$TETHER_DAEMON`, or `tether-daemon` on `PATH`) whenever no daemon is
listening yet. To isolate a run on its own socket and disable auto-launch:

```sh
export TETHER_MCP_SOCKET=/tmp/tether-standalone/mcp.sock
export TETHER_MCP_NO_LAUNCH=1
tether-daemon --detached --allow all
```

### Capture network traffic without the app

The standalone host has the same capture proxy as the app. The `tether network` commands and the
`network_*` tools work against it, and `network_start` asks in the daemon's terminal first (or pass
`--allow network_start`):

```sh
tether network start
tether network requests
tether network request <id>
tether network har --path traffic.har
tether network stop
```

It signs HTTPS with a certificate of its own, kept in the daemon's state folder
(`~/Library/Application Support/Tether/standalone`, or `--state-dir`), which starting a capture
adds to a simulator's or a rooted emulator's trust store; the Mac's keychain is not touched. On a
simulator, only apps launched after the capture started are routed, and Safari and web views never
are. Stop the capture, or the daemon, before using the device without it.

Paired browsers are not given capture unless the host is started with
`--browser-network-capture`: what it records includes the passwords and tokens apps send.

### Settings without the app

The standalone host has the two of Tether's settings that change what it does itself, kept in
`Settings.json` in its state folder: Slim Simulators (on unless you turn it off: the simulators it
boots start without optional background services) and Recording Format (`mp4` or `mov`). The
settings that belong to the app's window are not there, and neither is diagnostics export.

```sh
tether settings
tether settings set recording_format mov
```

An agent's or a command's change asks in the daemon's terminal first, as in the app; a paired
browser reads and changes the same two settings without being asked, since pairing it was the
consent. The settings only the person changes in the app (Safety, Automation, remote access and
the like) cannot be changed from either.

### Host Android emulators and connected devices

`tether serve` discovers both Apple and Android devices by default. Use `--android-only` for a
host that serves Android emulators and authorized USB or wireless debugging devices.

```sh
tether serve --android-only --boot-avd Pixel_9_Pro_Fold
tether serve --android-only --no-web
tether serve --android-only --web-api-only
```

Use an installed AVD's ID from `tether devices`. Repeat `--boot-avd` to queue several emulators
at startup, or boot them after startup from the browser's device list or with
`tether boot <avd-id>` in another terminal. For the separate web server, use the same
`/config.json` and `/ws` proxy setup as above.

Tether finds the Android SDK through `ANDROID_HOME`, `ANDROID_SDK_ROOT`, or
`~/Library/Android/sdk`. Use the emulator package and a system image for AVDs and platform-tools
for connected devices. The standalone binaries include the Android mirroring and input helper
when the Android SDK build tools and a JDK are available at build time.

### 4. Connect an MCP agent without `Tether.app`

Point your agent directly at the standalone `tether-mcp` binary. With Homebrew it is
`$(brew --prefix)/bin/tether-mcp`:

```sh
claude mcp add --scope user tether -- "$(brew --prefix)/bin/tether-mcp"
codex mcp add tether -- "$(brew --prefix)/bin/tether-mcp"
```

From a source build:

```sh
claude mcp add --scope user tether -- "$PWD/build/standalone/bin/tether-mcp"
codex mcp add tether -- "$PWD/build/standalone/bin/tether-mcp"
```

Or pass `TETHER_MCP_SOCKET` (and optionally `TETHER_DAEMON`) in the MCP client environment to talk
to a pre-started daemon.

### 5. Use the CLI from another machine

Run an authenticated HTTP MCP bridge beside the standalone daemon on the Mac (with or without the
browser UI):

```sh
tether serve --no-web --http-port 48630        # CLI/MCP bridge only; prints local URL and bearer token
tether serve --http-port 48630 --tunnel        # browser UI tunnel + loopback HTTP MCP bridge
# Or expose any running daemon over HTTPS with cloudflared:
tether tunnel
```

On the remote machine (macOS or Linux):

```sh
export TETHER_AUTH_TOKEN="<printed token>"
tether connect <url>
tether devices
```

## Building from source

You need Xcode, [Tuist](https://tuist.dev), and Rust from [rustup](https://rustup.rs) with
the `aarch64-apple-darwin`, `aarch64-apple-ios`, `aarch64-apple-ios-sim`, and
`wasm32-unknown-unknown` targets. The browser build also needs Node.js 22.18 or later, npm,
and the matching `wasm-bindgen-cli`. The build script prints the exact
`wasm-bindgen-cli` install command if you need it.

```sh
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
on a device.

## How it is put together

| Folder | What is in it |
| --- | --- |
| [`App/`](App) | The Mac app: SwiftUI, Swift 6 with complete strict concurrency. |
| [`Packages/`](Packages) | Swift packages, one per concern: simulators, real devices, Android, the inspector, recording, themes, the Web Inspector, the View Inspector, remote control, diagnostics. |
| [`Core/`](Core) | The Rust workspace: the tools, approvals and MCP server (`tether-core`), the `tether` command, the capture proxy, the remote protocol, and the UniFFI bindings Swift links. See [Core/README.md](Core/README.md). |
| [`iOS/`](iOS) | The iPhone and iPad companion app. |
| [`Scripts/`](Scripts) | Building the Rust core, releasing, and taking turns at builds and simulators on a shared Mac. |

Simulators are driven through the frameworks Xcode installs (CoreSimulator and SimulatorKit); real
devices through `devicectl`, screen capture and XCUITest; Android emulators over adb's protocol,
the emulator console and gRPC, with no adb or Java install needed.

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
