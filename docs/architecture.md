# How Tether works

This document describes Tether's architecture. It covers the host processes, the device backends, the local and remote video and audio pipelines, the MCP server and YAML flows, Tether Fleet, and the build flow.

For the self-hosted hub, Mac hosts and automation clients, see the [Fleet architecture handbook](fleet-architecture.md).
The [Device Router](fleet-architecture-runtime.md#device-router) walkthrough traces one job across two Macs from discovery to release.

## Contents

- [1. Overview and process topology](#1-overview-and-process-topology)
- [2. Core device layer (`TetherCore`)](#2-core-device-layer-tethercore)
- [3. Device backends](#3-device-backends)
  - [iOS and watchOS simulators](#ios-and-watchos-simulators)
  - [Real iPhones and iPads](#real-iphones-and-ipads)
  - [Android emulators and real Android devices](#android-emulators-and-real-android-devices)
- [4. Local mirroring, input and 3D rendering](#4-local-mirroring-input-and-3d-rendering)
- [5. Remote streaming and control](#5-remote-streaming-and-control)
  - [Protocol and security](#protocol-and-security)
  - [Host transports, sessions, video and audio pipeline](#host-transports-sessions-video-and-audio-pipeline)
  - [iOS companion and browser clients](#ios-companion-and-browser-clients)
- [6. Rust core, UniFFI bridge, MCP server, flows and CLI](#6-rust-core-uniffi-bridge-mcp-server-flows-and-cli)
- [7. Tether Fleet (self-hosted hub, host link and client)](#7-tether-fleet-self-hosted-hub-host-link-and-client)
- [8. Supporting subsystems](#8-supporting-subsystems)
- [9. Build and bundling pipeline](#9-build-and-bundling-pipeline)

---

## 1. Overview and process topology

Tether runs as one of two macOS host processes. Both hosts use the same Swift packages and Rust core.

- **[`Tether.app`](../App/Sources/Composition/LiveEnvironment.swift)** is a macOS 26 desktop app (SwiftUI, AppKit, Swift 6). It runs without a sandbox so it can load Xcode simulator frameworks, run `xcrun` and `xcodebuild`, and open local sockets.
- **[`tether-daemon`](../Packages/TetherDaemon/Sources/TetherDaemonCore/Daemon.swift)** is a headless host. `tether serve` or the standalone `tether-mcp` starts it. It runs the same device backends, MCP server, proxy, recorder, and browser server without `Tether.app`.

Both processes build a [`TetherHost`](../Packages/TetherHost/Sources/TetherHost/TetherHost.swift) in memory. The window, agent server and browser tools use the same [`DeviceRegistry`](../Packages/TetherCore/Sources/TetherCore/DeviceRegistry.swift), device sessions, recorder, capture proxy and inspector clients within that process. The Mac window still draws the session’s `IOSurface` directly. `tether headless` starts the app with its window tools disabled.

The app supplies its preferences, automation and window controls. The daemon supplies terminal approvals and its own state directory, and provisions disposable Fleet workers. [`HostSettings`](../Packages/TetherHost/Sources/TetherHost/HostSettings.swift) defines the settings that agents can change on both hosts. Each host persists them in its own store. [`HostSessions`](../Packages/TetherHost/Sources/TetherHost/HostSessions.swift) connects the remote server and hub to the same device holds and Mac load readings.

```text
     AI Agents (Claude Code, Codex, …)            Shell / CI / tether watch
                  │  MCP over stdio                            │  MCP tool calls
                  ▼                                            ▼
     ┌─────────────────────────┐                 ┌───────────────────────────┐
     │ tether-mcp (Rust)       │                 │ tether CLI (Rust)         │
     │ stdio ↔ socket relay    │                 │ 1 conn/cmd; `watch` uses  │
     │ auto-starts host        │                 │ parallel client conns     │
     └────────────┬────────────┘                 └─────────────┬─────────────┘
                  └─────────────────────┬──────────────────────┘
                                        │  Unix socket (<state>/mcp.sock)
                                        │  or HTTP tunnel
                                        ▼
  ┌────────────────────────────────────────────────────────────────────────────┐
  │         Host Process: Tether.app  OR  tether-daemon (`tether serve`)       │
  │                                                                            │
  │  ┌──────────────────────┐   UniFFI traits   ┌───────────────────────────┐  │
  │  │ Rust Core (Core/)    │◄─────────────────►│ Swift Host Services       │  │
  │  │ • tether-core (rmcp, │   (TetherAgent)   │ • DeviceRegistry (actor)  │  │
  │  │   tools, locks,      │                   │ • MirrorNSView / Canvas   │  │
  │  │   approvals, flows)  │                   │ • SurfaceRecorder / Buffer│  │
  │  │ • tether-net (proxy) │                   │ • ViewProbe / WebInspector│  │
  │  │ • tether-remote      │◄─────────────────►│ • RemoteControlServer     │  │
  │  │   (Noise/SPAKE2/ABR) │  (TetherRemote)   │ • WebClientServer / Sound │  │
  │  │ • tether-hub-link    │◄─────────────────►│ • DeviceSessions / Link   │  │
  │  └──────────────────────┘                   └─────────────┬─────────────┘  │
  │                                                           │                │
  │                     DeviceBackends (IOSurface + HID)      │                │
  │           ┌───────────────────────┬───────────────────────┴─┐              │
  │           ▼                       ▼                         ▼              │
  │  ┌───────────────────┐  ┌─────────────────────┐  ┌──────────────────────┐  │
  │  │ TetherSimulator   │  │ TetherPhysical      │  │ TetherAndroid        │  │
  │  │ CoreSimulator /   │  │ devicectl, USB      │  │ Pure-Swift ADB, gRPC │  │
  │  │ SimulatorKit /    │  │ AVFoundation,       │  │ (inline), Console,   │  │
  │  │ dtuhidd XPC       │  │ RemoteXPC, XCUITest │  │ TetherAndroidAgent   │  │
  │  └───────────────────┘  └─────────────────────┘  └──────────────────────┘  │
  └──────────┬─────────────────────────────┬────────────────────────┬──────────┘
             │ TCP + Bonjour               │ HTTP / HTTPS + /ws     │ Outbound WSS
             │ (Noise KK / XXpsk3)         │ (Noise KK / XXpsk3)    │ (tether-hub-link)
             ▼                             ▼                        ▼
┌─────────────────────────┐  ┌──────────────────────────┐  ┌─────────────────────────┐
│ iOS Companion (iOS/)    │  │ Browser SPA (React)      │  │ tether-hub (macOS/Linux)│
│ SwiftUI + Rust FFI +    │  │ tether-remote-wasm +     │  │ Fleet/Web dashboard +   │
│ AVSampleBufferDisplay   │  │ WebCodecs/tether-h264-   │  │ proxied /h/<id>/ SPA +  │
│ Layer                   │  │ wasm/MJPEG + Opus audio  │  │ tether-fleet CLI / MCP  │
└─────────────────────────┘  └──────────────────────────┘  └─────────────────────────┘
```

On Linux, `tether serve` runs a third, smaller host: [`tether-linux-daemon`](../Core/crates/tether-linux-host/src/main.rs), written in Rust. It serves `tether-core`'s tools over the same socket for the iOS simulators of a separately installed x86sim launcher ([`tether-x86sim`](../Core/crates/tether-x86sim/src/lib.rs)), which also records them. Its browser page is the same build as the Mac's, served by [`tether-web-host`](../Core/crates/tether-web-host/src/lib.rs) over the same `tether-remote` protocol, with MJPEG video read from the simulator's shared frame buffer. The page leaves out the panels of tools that this host does not list, such as network capture. The window, [`tether-window`](../Linux/README.md), is a client of that socket like any agent, and starts the host when none runs. [What it can do](standalone.md#on-linux)

The diagram shows `Tether.app`. `tether-daemon` (`tether serve`) runs the same core, backends, recorder, proxy, browser page, and optional Fleet hub link, with three differences:

- It has no window, so it has no `MirrorNSView` or canvas. Approvals appear in the terminal.
- It does not announce itself over Bonjour, so the iOS companion app does not find it. Remote clients use the browser page (or a Fleet hub).
- It does not run the `TetherViewProbe` client. Only the app's View Inspector window uses that client.

### Repository layout

| Folder | Contents |
| --- | --- |
| [`App/`](../App) | Mac app UI, [`LiveEnvironment.swift`](../App/Sources/Composition/LiveEnvironment.swift), `MirrorNSView`, `DeviceCanvasNSView`, 3D foldable renderer, input pipeline. |
| [`Packages/`](../Packages) | Swift packages for the shared host (`TetherHost`), core types (`TetherCore`), device backends (`TetherSimulator`, `TetherPhysical`, `TetherAndroid`), agent bridge (`TetherAgent`), daemon (`TetherDaemon`), remote host/client and web SPA (`TetherRemote`), shared browser review/flow UI (`TetherWebShared`), optional offline simulator filter and the lookup of which simulator owns a connection (`TetherNetworkFilter`), app metrics (`TetherNetworkMetrics`), recording (`TetherRecording`), inspectors (`TetherInspector`, `TetherViewInspector`, `TetherViewProbe`, `TetherLookin`, `TetherWebInspector`), prompts (`TetherPrompts`), diagnostics (`TetherDiagnostics`), and themes (`TetherTheme`). |
| [`Core/`](../Core) | Rust workspace (25 crates): `tether-core`, `tether-android-host`, `tether-ffi`, `tether-mcp`, `tether-cli`, `tether-components`, `tether-device-agent`, `tether-fleet`, `tether-fleet-client`, `tether-gateway`, `tether-hub`, `tether-hub-link`, `tether-linux-host`, `tether-net`, `tether-reach`, `tether-remote`, `tether-remote-ffi`, `tether-remote-wasm`, `tether-h264-wasm`, `tether-scratch`, `tether-service`, `tether-update`, `tether-web-host`, `tether-x86sim`, `uniffi-bindgen-swift`. See [`Core/README.md`](../Core/README.md). |
| [`Linux/`](../Linux) | The Linux window (`tether-window`), a Rust workspace of its own. See [`Linux/README.md`](../Linux/README.md). |
| [`Fleet/`](../Fleet) | Fleet hub React dashboard (`Fleet/Web`) and browser ownership tests. See [`Fleet/README.md`](../Fleet/README.md). |
| [`iOS/`](../iOS) | Native iOS/iPadOS 26 companion app (`TetherMobile`). |
| [`Tools/`](../Tools) | Standalone distribution packaging (`tether-distribution`), Fleet docs VitePress site (`fleet-docs`), tap timing and automation benchmarks (`TapTiming`, `AutomationBench`), frame pacing of the mirror (`MirrorBench`), simulator capacity (`SimulatorCapacity`), disposable worker start times (`BaselineTiming`), sample app (`LakesideDemo`), dev-server middleware (`tether-middleware`), CoreDevice display stream helper (`panel-preview`), and private framework dumper (`objc-probe`). |
| [`docs/`](./README.md) | User, operator, Fleet, flow and architecture guides, indexed in [`docs/README.md`](./README.md). |
| [`Scripts/`](../Scripts) | Build scripts for Rust libraries, WASM, browser assets, injected helpers, the network filter app, standalone bundles, CI checks and releases. |

### Release and Debug isolation

Swift ([`TetherIdentity`](../Packages/TetherCore/Sources/TetherCore/Tether.swift)) and Rust (`AppIdentity`) compute paths, sockets, Keychain services, and default ports from the bundle identifier.

- **Release (`dev.tether.Tether`)** uses `~/Library/Application Support/Tether`, its own MCP socket, and port `48632` for the local browser page.
- **Debug (`dev.tether.Tether.debug`)** runs as **Tether Debug** with separate folders, sockets, keys, and ports. A Debug build can run beside a Release build.

---

## 2. Core device layer (`TetherCore`)

[`Packages/TetherCore`](../Packages/TetherCore/Sources/TetherCore) defines the shared abstractions for all backends, views, recorders, streams, and MCP tools.

- **[`DeviceBackend`](../Packages/TetherCore/Sources/TetherCore/DeviceBackend.swift)** manages one device family (`SimulatorBackend`, `PhysicalDeviceBackend`, `AndroidBackend`, `AndroidPhysicalBackend`, or `FakeBackend` for `--demo`). It reports `availability()`, streams `deviceChanges()`, boots or shuts down devices, manages lifecycle actions, and opens a `DeviceSession`.
- **[`DeviceRegistry`](../Packages/TetherCore/Sources/TetherCore/DeviceRegistry.swift)** (Swift `actor`) merges all backends into one `deviceUpdates()` stream. It keeps **one shared `DeviceSession` per booted device**. The Mac window, browser stream, recorder, and MCP tools all use that session. When a device stops or changes control mode, the registry closes the session and sends `sessionClosings()` so active streams open a new one.
  Inventory queries run across backends concurrently, in the background during daemon setup.
  Overlapping callers share the current scan. Each backend retains its last good list on error.
  A listing shows the last known lock state of a real iPhone or iPad and asks again behind it when
  the answer is over thirty seconds old (five after a failed check); a changed answer lists again.
  It waits only for devices it knows nothing about, one second in all. A transport change or
  disconnect clears the state. Opening a device always has a recent answer.
- **[`DeviceSession`](../Packages/TetherCore/Sources/TetherCore/DeviceSession.swift)** connects to one booted device. `DeviceCapabilities` lists what the device supports (mirror, touch, keys, buttons, Digital Crown, UI tree, fold, snapshots, camera, proxy route). The session gives access to `display`, `activeDisplayUpdates()`, orientation and posture updates, input calls, `uiTree()`, apps, logs, settings, and location.
- **[`DeviceDisplay` and `DisplayFrame`](../Packages/TetherCore/Sources/TetherCore/Display.swift)** move video without pixel copies. Each `DisplayFrame` holds a GPU-backed `IOSurface`, a monotonic `sequence: UInt64`, when the device drew it (`sourceTime`, on the source's own clock, where a source says) and when it arrived. A frame keeps its surface in use for as long as anyone has the frame, so a source with a pool never draws over one that is on its way or on screen. `frames()` uses a [`Broadcaster`](../Packages/TetherCore/Sources/TetherCore/Broadcaster.swift) with `delivery: .latestOnly` and `replaysLatest: true`. Slow consumers skip old frames and never block capture; one that gives each frame its own time asks for a few of the newest (`frames(keeping:)`). Backends that draw into surfaces of their own take them from a [`SurfaceRing`](../Packages/TetherCore/Sources/TetherCore/Surfaces.swift), which tags them with their colours and passes over the ones still on screen. Foldables also keep a `standInFrame` to show while a newly opened display is still dark.

### Coordinates and orientation

Every backend sends frames and takes coordinates in **display points, top-left origin, native portrait orientation**. Rotation happens only at the edges:

- `MirrorNSView`, `iOS/Sources/MirrorSurface.swift`, and the browser UI rotate the view and map pointer events back to portrait.
- Rust's [`UprightSession`](../Core/crates/tether-core/src/upright.rs) rotates screenshots and UI trees upright for agents and CLI callers, then maps incoming taps back to portrait.

---

## 3. Device backends

### iOS and watchOS simulators

[`Packages/TetherSimulator`](../Packages/TetherSimulator/Sources/TetherSimulator) and the Objective-C bridge `TetherSimulatorBridge` implement simulator support.

- **Private frameworks ([`TSBPrivate.h`](../Packages/TetherSimulator/Sources/TetherSimulatorBridge/TSBPrivate.h))**: Tether loads `CoreSimulator`, `SimulatorKit`, and `AccessibilityPlatformTranslation` at runtime with `dlopen` from the active Xcode path. It does not link private frameworks.
- **Display capture ([`TSBDisplay.m`](../Packages/TetherSimulator/Sources/TetherSimulatorBridge/TSBDisplay.m), [`SimulatorDisplay.swift`](../Packages/TetherSimulator/Sources/TetherSimulator/SimulatorDisplay.swift))**: Tether finds class-0 display ports on `SimDevice.io.ioPorts` and registers `SimScreen` callbacks (or legacy damage and surface callbacks on older runtimes). CoreSimulator writes into the same `IOSurface` in place. Tether checks `IOSurfaceGetSeed(surface)` so an idle screen emits zero frames.
- **iPhone Duo foldables**: CoreSimulator exposes two screens: `"primary"` (screenID 1, cover) and `"primary-1"` (screenID 3, inner). Because backlight flags do not always update on fold, `TSBSurfaceShowsContent` samples a 48×48 pixel grid to find the lit screen.
- **Input ([`TSBHID.m`](../Packages/TetherSimulator/Sources/TetherSimulatorBridge/TSBHID.m))**: On CoreSimulator ≥ 1155.4 (Xcode 27+), Tether talks over XPC directly to guest `dtuhidd` services (`digitizer`, `scroll`, `vendordefined`). It sends Indigo keys and buttons, Digital Crown scroll, per-screenID touches, and vendor-defined hinge reports (`usagePage 0xFF61`, `usage 0x5B`). On older runtimes, it uses `SimDeviceLegacyHIDClient` (adapted from `idb`). The `dtuhidd` connection is closed after 1 s without input, unless a finger or key is still down or a foldable's hinge or orientation sensor has been set, and is opened again by the next input: while Tether held a session, `dtuhidd` took about 200 ms to start another client's, and a quick tap from another tool that sends touches to the same simulator was dropped in that time. From iOS 27 on, every connection also brings the guest a virtual trackpad, 30 to 95 ms after it is opened, and an app may rebuild the screen it shows when one comes or goes, which cancels a touch that is already down (the Accessibility page of Settings does). So the first touch on a new connection lands 100 ms after opening it (`TSBInputPacer`); keys and buttons do not wait. A tool that is going to touch opens the connection before it looks for its target (`prepareForInput`), so most of that wait passes unnoticed, and the frames of a live gesture that had to wait are sent as far apart as they were drawn.
- A Simulator tap can use a known button location to guide a new native lookup. The current
  layout and the recipient under the finger have to agree. A label still needs a full read
  to rule out duplicates. For a known identifier with an expected new value or label, Tether
  can confirm a change with two matching live hit tests. It reads the full tree for a snapshot
  or diff, missing or ambiguous targets, and web content. After a
  touch, `TouchFollower` compares the picture with the touched control left out, since a
  highlight can fade there long after the rest is final. A read starts once the picture has
  rested briefly and is repeated if the picture changed under it. It counts when something
  around the control has changed, or when nothing has for 300 ms (500 ms if the control did not
  draw either), because a switch or a new page can take that long to appear. A screen that never
  rests is read after 800 ms.
  The trailing edge does not count either: a scroll indicator fades there over a page at rest.
  A web page can draw a change before its elements say so. When a read after a touch finds the
  same elements as before although the picture around the control changed, it is repeated once
  the page has had time to catch up.
- **Returning the screen after an action**: A condition in `wait_for` can hold while its page is
  still sliding in. `return_ui` and `return_diff` then read again until the display has been still
  since before the read, or two reads agree, for at most a second. If the condition no longer
  holds by then, the result says so.
- **Finding a reference again**: A reference names an element of an earlier read and is never
  tapped where that read had it. When the display has rested, Tether lists the app's own elements,
  finds the one the reference belongs to and hit-tests its center. If that does not prove where
  the element is, for example on a web page or under a keyboard, it reads the whole screen.
- **Navigation and pages that are starting**:
  Overlapping pages or a leaf sampled at two nearby positions during
  navigation also trigger a bounded retry. The tree keeps genuinely repeated controls.
  When grid points are silent while WebContent starts in that simulator, the host retries
  for up to two seconds and scans again after the first remote response. Use a condition
  for content loaded asynchronously, including later changes to an existing page.
  When the system clock changes, its own reference expires. Other controls keep their references only if the usual identity
  checks pass. This exception requires a clock supplied by SpringBoard in the status bar.
  Set `TETHER_SIM_FAST_TAPS=0` in the host process to disable the targeted checks.
- **Reading the screen ([`TSBAccessibility.m`](../Packages/TetherSimulator/Sources/TetherSimulatorBridge/TSBAccessibility.m))**:
  One read walks the frontmost app's elements and then hit-tests a grid of points for what that
  walk does not list: the status bar, web pages and whatever another process draws. That is
  several hundred questions, each a round trip through CoreSimulator. So a small program,
  [`TetherAccessibilityReader`](../Packages/TetherSimulator/Sources/TetherSimulator/SimulatorAccessibilityHelper.swift),
  runs inside the simulator through `simctl spawn`, asks the same questions there and returns the
  answers together ([`TSBAXReader.m`](../Packages/TetherSimulator/Sources/TetherSimulatorBridge/TSBAXReader.m)).
  It also says where the elements of the status bar and of a web page are, so a few hit tests find
  them instead of a fine grid. What is on screen is still what a hit test answers: an element that
  does not answer is not listed, and where a page answers with something its own elements do not
  include, the grid is searched as before. The program keeps nothing between reads, is built on
  first use and ends after five minutes without a question. While it starts, and whenever it fails,
  reads go through CoreSimulator. `TETHER_SIM_AX_READER=0` in the host process turns it off.
- **Simulator helpers**:
  - **[`TetherSimCamera.dylib`](../Packages/TetherSimulator/SimCamera/README.md)**: `simctl launch` injects this library into target apps. `SimulatorCameraFeed` writes portrait BGRA frames (image, video, test pattern, or Mac camera) into `<device data>/tmp/dev.tether.camera/frames.tcf` behind a 4096-byte sequence-locked header. The library hooks AVFoundation so the app sees live front and back cameras.
  - **[`TetherSimSandbox.dylib`](../Packages/TetherSimulator/SimSandbox/README.md)**: A boot loads this library into the device's `launchd_sim` when a Fleet worker keeps its simulators in a sandbox. It applies a profile that `SimulatorSandbox` compiled, and `SimulatorSandboxCheck` looks at the device from outside before it is offered.
  - **[`TetherDuoAngleWatcher`](../Packages/TetherSimulator/DuoAngleWatcher/README.md)**: Runs inside the simulator through `simctl spawn`. It reads CoreMotion `CMAngleManager` and prints `angle <degrees>` on changes ≥ 0.5°.
  - **[`SimulatorSlimBoot.swift`](../Packages/TetherSimulator/Sources/TetherSimulator/SimulatorSlimBoot.swift)**: Temporarily adds unused background jobs to `disabled.plist` before boot, then restores the file after `launchd_sim` reads it, on iOS and iPadOS simulators from 18.5 on. A backup file recovers from interrupted boots.
  - **[`SimulatorSharedCache.swift`](../Packages/TetherSimulator/Sources/TetherSimulator/SimulatorSharedCache.swift)**: Tells from the file system whether a runtime has a dyld shared cache (inside the runtime, or built on this Mac for the running macOS build), and whether a running simulator started before it was built. [`SimulatorSharedCacheBuilds.swift`](../Packages/TetherSimulator/Sources/TetherSimulator/SimulatorSharedCacheBuilds.swift) runs one `simctl runtime dyld_shared_cache update` per runtime at a time.
  - **[`NetworkRouteHelper.swift`](../Packages/TetherSimulator/Sources/TetherSimulator/NetworkRouteHelper.swift)**: Runs inside the simulator through `simctl spawn`, saves and sets its `SCDynamicStore` proxy, checks what CFNetwork sees and restores the previous settings on stop. If the runtime disallows this, [`NetworkRouteLibrary.swift`](../Packages/TetherSimulator/Sources/TetherSimulator/NetworkRouteLibrary.swift) routes `NSURLSession` in newly launched apps instead. Both binaries are built on demand and cached by SHA-256.

### Real iPhones and iPads

[`Packages/TetherPhysical`](../Packages/TetherPhysical/Sources/TetherPhysical) and `TetherPhysicalBridge` implement real Apple device support.

- **Management**: Tether calls `xcrun devicectl` for discovery, apps, crash reports, settings, pasteboard, location, and fallback screenshots.
- **Display ([`ScreenCaptureDisplay.swift`](../Packages/TetherPhysical/Sources/TetherPhysical/Display/ScreenCaptureDisplay.swift), [`PhysicalDeviceSession.swift`](../Packages/TetherPhysical/Sources/TetherPhysical/PhysicalDeviceSession.swift))**:
  - When the device lists `com.apple.coredevice.feature.startmediastream`, the helper `tether-panel-preview` starts `com.apple.coredevice.displayservice` for the primary display ([`DeviceStream/`](../Packages/TetherPhysical/Sources/TetherPhysical/Display/DeviceStream)). Video arrives as HEVC over RTP/UDP through the CoreDevice tunnel on USB or Wi-Fi: a reorder buffer for each RTP source, a frame assembler that parses each picture's control trailer and refuses frames whose references were lost, RTCP feedback (receiver reports, picture-loss and full-intra requests, a per-frame acknowledgement, and every 50 ms a receiver-control packet whose count of packets has 12 bits: the four above it report packets lost in a row, which makes the device slow the 4:2:0 stream down; the packet count in the device's own reports gives away a last picture that was lost whole), and a VideoToolbox decoder on its own thread behind a bounded queue. `MirrorSourcePolicy` picks the source (Remote Desktop 4:4:4, standard 4:2:0, AVFoundation capture, screenshots; USB before Wi-Fi) with retry pauses that double up to ten minutes, and `ProfileAdaptation` drops from 4:4:4 after three bad seconds. Once that pause is over and the standard stream has been good for ten seconds, the session goes back to 4:4:4 the next time the screen is still: the two profiles cannot run together, and nobody sees the change then. A second is bad when packets are lost or when a picture that has begun to arrive is not shown for half a second; a still screen, for which the device sends nothing, is neither.
  - A 4:4:4 frame is four horizontal strips, one HEVC sequence that travels as four RTP sources: the one the device names in its answer for the top strip, and the next three numbers for the others, each with its own sequence numbers. Every payload carries a two-byte decoding order number after its headers (RFC 7798's `DONL`, which the device repeats in each fragment and does not follow with differences in aggregation packets), and [`StreamFrameAssembler.swift`](../Packages/TetherPhysical/Sources/TetherPhysical/Display/DeviceStream/StreamFrameAssembler.swift) joins the strips by it: a strip that did not change is left out and leaves no gap, so a gap is a strip that was lost. Only the top strip of a fresh frame is an IDR picture. The decoder keeps the last picture of each strip for the frames that leave it out. A 4:2:0 frame is one picture from one source. Both are coded in whole blocks, and the padding on the right and at the bottom is cut off. A device can answer with the same mode for both profiles, so the pixel format it names tells them apart.
  - What ends a stream decides what it costs. A stream that fails to start, or stops by itself within 30 seconds of its first picture, counts against its profile; one that nobody wants any more, or that stops later, does not. When the device turns out to be locked or its screen off, the session waits for it to be unlocked and starts again at once, and seconds that look bad then are not held against 4:4:4. When a stream is about to start and the device is listed on another connection than the session knew, the session follows it there first and chooses again. When the device's one stream server is busy, the session asks again three times, two seconds apart, and then holds both profiles back for 15 seconds, growing to a minute: another viewer, such as Xcode's Device Hub, is no fault of either. With camera access, a mirror over USB moves to the AVFoundation capture meanwhile and stays there until the connection changes.
  - The helper stops its stream when Tether's pipe closes or on a signal, also while the stream is still starting; the device ends a 4:4:4 stream by itself when it stops hearing RTCP. The helper keeps one locked file in Caches for each stream it runs ([`StreamLedger.swift`](../Packages/TetherPhysical/Sources/TetherPhysical/Display/DeviceStream/StreamLedger.swift)). Asked to stop, it unlocks the file first, tries for a few seconds, and exits after 15 at the latest. A file nobody holds stands for a stream that may still run, whether its helper was killed or could not reach the device: the next start stops that stream first, and so does `tether-panel-preview --stop`, which Tether runs, at most once a minute, when it lists such a device as connected.
  - `tether-physical stream` prints the negotiated answer and statistics for a device, and `tether-physical stream-simulate` runs the same receiver against a synthetic sender with configurable loss, bursts and reordering.
  - Otherwise, over **USB**, Tether enables `kCMIOHardwarePropertyAllowScreenCaptureDevices` and opens the device as an `AVCaptureDevice` (`.external`, `.muxed`, excluding Continuity Camera). `AVCaptureVideoDataOutput` outputs `32BGRA` `IOSurface` buffers at ~60 fps. The source is matched by the UDID, then the CoreDevice identifier, then the device's name, which counts only when no other device that is connected has it. Opening the capture makes the device leave USB and come back in another USB configuration. Its network interface over the cable can stay away after that, and CoreDevice then lists the device on Wi-Fi, where the display stream goes on with the cable still plugged in.
  - A capture reports when macOS ends or interrupts it or its device goes. After 5 seconds without a frame, while someone watches and the screen is on, the session also compares its last picture with a screenshot, both as small grey copies without the status bar ([`GreyPicture.swift`](../Packages/TetherPhysical/Sources/TetherPhysical/Display/GreyPicture.swift)), then after pauses that double from 10 seconds to a minute. When it has stopped, or the two clearly differ, the mirror leaves it. Closing the session ends the capture and the streams of its frames.
  - Over **Wi-Fi** (or without camera permission), Tether uses `PollingDisplay` on a 50 ms screenshot loop. `activeDisplayUpdates()` switches between USB and Wi-Fi live.
- **Two-layer control**:
  1. **CoreDevice Live HID ([`RemoteHIDInput.swift`](../Packages/TetherPhysical/Sources/TetherPhysical/RemoteHID/RemoteHIDInput.swift), [`TPBRemoteHID.m`](../Packages/TetherPhysical/Sources/TetherPhysicalBridge/TPBRemoteHID.m))**: Connects over TCP (`TCP_NODELAY`) through CoreDevice's tunnel to `com.apple.coredevice.hid.indigo` and wraps the socket with `RemoteXPC`. Sends live touches (up to 2 fingers), hardware buttons, and US keys. Installs nothing on the device.
  2. **XCUITest Driver (`Packages/TetherPhysical/Driver/TetherDriverUITests/`)**: Optional runner signed with the user's Apple team. Supplies `uiTree()`, foreground app info, Unicode text entry, and `GestureQueue` replay when CoreDevice HID is unavailable.

### Android emulators and real Android devices

[`Packages/TetherAndroid`](../Packages/TetherAndroid/Sources/TetherAndroid) and `TetherAndroidAgent.dex` implement Android support.

- **Pure-Swift clients**: Tether speaks the ADB wire protocol (`AdbConnection`, `AdbServerClient`, `AdbKey`), the Emulator Console, and HTTP/2 gRPC + Protobuf (`GRPCClient`, `EmulatorController`, `SnapshotService`) directly. Emulators need no `adb` binary or Java install. Real devices connect through the ADB server over USB or Wireless Debugging.
- **Emulator display ([`AndroidDisplay.swift`](../Packages/TetherAndroid/Sources/TetherAndroid/AndroidDisplay.swift))**: Calls gRPC `streamScreenshot` with inline pixels by default. Shared memory is opt-in because some emulator builds crash before they can reject an MMAP request. Converts RGBA8888 into a 3-`IOSurface` BGRA ring, removes emulator rotation, and handles both dual-display and sub-region foldables. The emulator sends a frame whenever the guest draws one, so each picture gets a digest over all its pixels, and the display reports how long the picture has stayed the same; after a touch or a button it counts as about to change until the app draws or 120 ms pass. Together with the age of the last on-device read, that lets `return_ui` and `return_diff` read again a screen that was still moving, as on simulators.
- **Sub-region foldables**: Emulators with `hw.displayRegion.0.1` prefer the agent for video and touches in the logical display's coordinates, avoiding letterboxing in the gRPC screenshot stream. gRPC still controls the hinge and supplies video if the agent cannot start or deliver its first frame. On system images without foldable device states, Tether uses `wm size` for the configured cover when closed and restores the previous size when opened or partly opened.
- **On-device agent ([`Main.java`](../Packages/TetherAndroid/Agent/src/dev/tether/agent/Main.java), [`AndroidAgentClient.swift`](../Packages/TetherAndroid/Sources/TetherAndroid/Agent/AndroidAgentClient.swift), [`H264Decoder.swift`](../Packages/TetherAndroid/Sources/TetherAndroid/Display/H264Decoder.swift))**: Real Android devices and emulators without gRPC also use this agent. Tether pushes `TetherAndroidAgent.dex` to `/data/local/tmp/tether-agent.dex` (cached by SHA-256) and starts it with `app_process`. It accepts two `localabstract:` streams over ADB:
  1. **Video**: `VirtualDisplay` feeds Android `MediaCodec` H.264 (≤ 1920 px long edge, 8 Mbps, 60 fps, Annex-B). On macOS, `H264AnnexB` converts NAL units to AVCC. VideoToolbox `VTDecompressionSession` decodes directly into `IOSurface`s and reconfigures on rotation or fold.
  2. **Control**: Binary multi-touch, key, text, and wake commands go through `InputManager`. One-shot CLI modes also set volume (`IAudioService`) and paste Unicode text (`IClipboard` and `KEYCODE_PASTE`).
- **Without a Mac**: [`tether-android-host`](../Core/crates/tether-android-host/src/pictures) gives the
  screen of a Linux worker's emulator to whoever holds it, as JPEG from gRPC `streamScreenshot` or as
  H.264 from Android's own encoder. The agent's
  [`LiveScreen`](../Packages/TetherAndroid/Agent/src/dev/tether/agent/LiveScreen.java) makes the
  latter: it writes each picture with its length to its standard output, turns the picture of a
  turned device back, makes a key picture on request and ends when its input ends.
- On a non-foldable Android 13 or newer emulator, [the UI reader](../Packages/TetherAndroid/Sources/TetherAndroid/Agent/AndroidHierarchyReader.swift)
  keeps an adb stream open while the agent is reading the screen. Each request clears the
  accessibility cache and walks the active window again. After touch-up the next fast read
  gives the app at least 50 ms to respond. If the display is streaming, it also waits for a
  new frame, up to 120 ms total. This adds no delay between consecutive input events. For
  delayed updates use a condition on the expected state. Web views need two complete walks
  with matching layouts. The same stream answers the touch map behind hit testing (which
  element holds a point, and which windows lie above the active one), so a tap by ref does not
  release the reader for a one-shot `TouchMap` process. The reader asks for every interactive
  window during that request only and reads the next hierarchy as if it had just attached. A
  touch-map request that fails ends the stream; the host then answers with the one-shot process
  and reattaches on the next read. The reader releases UiAutomation after 1.8 seconds without a read
  and has its own expiry timer if the host disappears. It also yields to Tether's lock
  screen check, which runs a separate dump. Android allows a single UiAutomation connection.
  If another tool owns it, finish that session and retry. For clients that need
  the original per-call dump, set `TETHER_ANDROID_UI_READER=0` in the host process. Physical
  devices, older emulators and installations without the dex file use the per-call dump. A
  missing dex file is warned about once on the host's standard error and in its log; a reader
  that fails falls back to the dump for that read and is warned about too. The session's
  diagnostics (the inspector's Info card, `tether-android diagnostics`) name the reader in use.
- **Fallback**: Without gRPC or the agent, [`AndroidSession.swift`](../Packages/TetherAndroid/Sources/TetherAndroid/AndroidSession.swift) falls back to `AdbPollingDisplay` (`adb screencap` and `adb input`).

---

## 4. Local mirroring, input and 3D rendering

Inside [`App/`](../App/Sources):

- **[`MirrorNSView.swift`](../App/Sources/Views/MirrorNSView.swift)** draws the device around the picture, places the picture's layers and turns events into input.
- **[`TetherPresentation`](../Packages/TetherCore/Sources/TetherPresentation)**, a library of the TetherCore package, shows the frames, each at a time of its own and none by way of the main thread:
  - `DisplayFeed` carries frames from a display to a `FramePresenter`. Only a change of the display's size or colours goes to the main thread first. A frame keeps the size and colours that its display had when it was drawn, also when it waits while they change (`DeviceDisplay.info(of:)`).
  - `FrameScheduler` keeps the device's rhythm. A frame is due when the device drew it plus one delay, the same for all, within which nearly all recent frames arrived: at most 16 ms. Frames that a stall held up for longer do not count, and once every frame has taken much longer for half a second, as on a connection that has become slower, the delay is learned from those alone. A source without times of its own, such as a simulator, sets the rhythm by when its frames arrive. The first frame after a pause, such as the answer to a tap, is due at once, and so is every frame while someone touches the device: a quick answer counts for more then than an even rhythm.
  - `FrameScheduler` also keeps frames clear of WindowServer's deadline. Once in each refresh WindowServer makes the picture that the next one shows, with the newest frame handed over until then, which is until about half a millisecond after the refresh. Close to that it is left to chance which refresh shows a frame, and a device and a display run at so nearly the same rate that frames can come at such a time for minutes: some are never seen and others stay for two refreshes. So frames that keep the display's rhythm and are due around the deadline wait together until it is over. All others are handed over when they are due. The wait is half a millisecond at most when frames come evenly, and the longer the more unevenly they come: up to about four milliseconds for a few of them when they scatter by 0.6. While someone touches the device, frames keep at most 1.6 ms away from the deadline: when they come very unevenly some more of them are lost then, but the answer to a finger stays quick.
  - `ServerWatch` sees whether WindowServer has taken the last frame. It is late now and then, and a frame that came before it has would take the other's place. So the next one waits, unless that would cost it a refresh. macOS does not say when a frame is taken, but with every one a tiny transparent surface is replaced too, which WindowServer lets go of then. That surface also moves, unseen, while frames come just before the deadline, and while they come for every refresh of a display faster than 60 Hz: a WindowServer with nothing to do sleeps, and then misses about every other frame that comes at the last moment and leaves out some of 120 a second at any.
  - `PresentationThread`, one real-time thread for all mirrors, sets each frame's `IOSurface` as the contents of the presenter's `PictureLayer`s when it is due. Of several due at once only the newest is shown, and at most six wait.
  - WindowServer composites the surface without a copy. `SurfaceCopier` makes one only for a source that draws its next frame into the same surface (simulators) and for surfaces Core Animation would show wrong: rows that are not a multiple of 64 bytes, or no colour tag.
  - [`Tools/MirrorBench`](../Tools/MirrorBench/README.md) measures all of this against showing frames on arrival and against Metal.
- **Frames and 3D Duo**: `DeviceFrameLayers` draws the body, bezels and buttons, and keeps the screen's rounded opening that the picture shows through (see [The drawn device](#the-drawn-device) below). `HingeBendLayers` draws 2D fold shading. For the iPhone Duo, [`FoldableRenderer.swift`](../App/Sources/DeviceFrame/FoldableModel/FoldableRenderer.swift) loads Xcode's `V68.usdz` into RealityKit `RealityRenderer`. It replaces screen meshes with `OcclusionMaterial` holes so video shows through, and renders into a 3-`IOSurface` Metal ring.
- **`DeviceCanvasNSView`**: Places multiple live `MirrorNSView` instances on one zoomable, pannable canvas at relative physical sizes.
- **[`InputPipeline.swift`](../App/Sources/Input/InputPipeline.swift)** sends one event at a time per device. While a delivery is in progress, a new move replaces the last queued move of the same fingers. Presses, releases and keys keep their order. Consecutive Digital Crown turns add up.
- **[`GestureSynthesis.swift`](../App/Sources/Input/GestureSynthesis.swift)** turns a trackpad scroll into a drag. When momentum carries the finger to the screen edge, Tether lifts it there so the device can continue the flick. It also works out the two fingers of a trackpad pinch and of an Option-drag.

### The drawn device

Every iPhone and iPad is drawn as its own model. [`DeviceCatalog.generated.swift`](../App/Sources/DeviceFrame/DeviceCatalog.generated.swift) holds, for each model, its screen in pixels and its scale, the screen's and the body's corner radii, the bezel on each side, the metal band, the Dynamic Island or notch, the Home button and where each side button sits, all in points, and the sRGB colour of the band in each of the model's finishes. [`generate-device-catalog.swift`](../App/Scripts/generate-device-catalog.swift) writes it, and the page's [`deviceCatalog.generated.ts`](../Packages/TetherRemote/Web/src/lib/deviceCatalog.generated.ts), from what Xcode and macOS install on the Mac that runs it (the simulator device types, their chrome descriptions and the colour codes macOS knows per model) and from each model's published body size in millimetres. Only numbers are written; no artwork is copied. Run it from the repository root after a new Xcode adds models: `swift App/Scripts/generate-device-catalog.swift`.

`DeviceShapeCatalog` finds a device's entry by model identifier, then by model name. A model newer than the table is read from the Xcode installed on the Mac at run time (`XcodeDeviceProfileFallback`), and anything else keeps its family's drawing (island, notch, Home button, tablet). A device's colour code picks the band's colour; a simulator, and a device whose colour is not known, gets the model's default finish. Corners use the continuous curve, so the body, the band and the screen run parallel.

The picture is a `PictureLayer` inside `screenLayer`, which clips it to the rounded opening over black. The body and the screen are placed on whole display pixels, and when the picture is drawn within half a pixel of its own size it is drawn at exactly its size, so the opening has no gap or seam at any zoom. `DeviceFrameLayers.scalingFilter` says how Core Animation should resample the picture for its current size, and each layout sets that on the layer with the picture's pixels:

| Display pixels per device pixel, in the direction with fewer | Filter |
| --- | --- |
| Exactly 1 in both directions | `nearest`: every pixel copied unchanged |
| Otherwise from 1 on | `linear` |
| From ½ to 1 | `trilinear`, mipmap bias −0.25 |
| Below ½ | `trilinear`, mipmap bias −0.5 |

The choice was measured, not guessed: small text, one-pixel lines and gradients from iPhone, iPad and Android framebuffers were rendered offscreen through `CARenderer` at the sizes people use, on 1x and 2x displays, and compared with a Lanczos reference (PSNR and SSIM). Plain `linear` breaks thin strokes apart and unbiased `trilinear` is soft; a bias of −0.5 comes closest below half size and −0.25 from half size up, and a stronger bias brings aliasing back. At exactly 1:1 every filter is bit-exact, so only the snapping matters there. A dedicated Lanczos pass on the GPU would be sharper still on 1x displays, at about half a millisecond per frame.

---

## 5. Remote streaming and control

Remote streaming uses four Rust crates (`tether-remote`, `tether-remote-ffi`, `tether-remote-wasm`, `tether-h264-wasm`), [`Packages/TetherRemote`](../Packages/TetherRemote), the browser SPA ([`Packages/TetherRemote/Web`](../Packages/TetherRemote/Web)), shared browser review/flow modules ([`Packages/TetherWebShared`](../Packages/TetherWebShared)), and the iOS app ([`iOS/`](../iOS)).

```text
                ┌───────────────────────────────────────────┐
                │  DeviceDisplay (IOSurface, event-driven)  │
                └─────────────────────┬─────────────────────┘
                                      ▼
                ┌───────────────────────────────────────────┐
                │  FramePacer (token bucket + min spacing   │
                │              + latest-pending slot)       │
                └─────────────────────┬─────────────────────┘
                     ┌────────────────┴────────────────┐
                     ▼                                 ▼
      ┌──────────────────────────────┐  ┌──────────────────────────────┐
      │ VideoEncoder (H.264)         │  │ MjpegEncoder (fallback)      │
      │ VTCompressionSession 4:2:0   │  │ CIContext + Lanczos JPEG     │
      │ ConstrainedHigh, no B-frames │  │ adaptive quality 0.42–0.72   │
      │ restingEncoder for Duo       │  │                              │
      └──────────────┬───────────────┘  └──────────────┬───────────────┘
                     └────────────────┬────────────────┘
                                      │  Rust BitrateController
                                      │  (+ optional Opus SoundPacket)
                                      ▼  (skips encode if send queue full)
                ┌───────────────────────────────────────────┐
                │  tether-remote (Rust sans-I/O framing +   │
                │  Noise KK / XXpsk3 ChaCha20-Poly1305)     │
                └────┬─────────────────────────────────┬────┘
       TCP + Bonjour │                                 │ HTTP/HTTPS + /ws
 RemoteControlServer │                                 │ WebClientServer / Relay
                     ▼                                 ▼
      ┌──────────────────────────────┐  ┌──────────────────────────────┐
      │ iOS App (tether-remote-ffi)  │  │ Browser (tether-remote-wasm) │
      │ AVSampleBufferDisplayLayer   │  │ WebCodecs, tether-h264-wasm, │
      │                              │  │ or MJPEG → Presenter → WebGL2│
      └──────────────────────────────┘  └──────────────────────────────┘
```

### Protocol and security

[`Core/crates/tether-remote`](../Core/crates/tether-remote/src) is a sans-I/O Rust crate with no OS or network dependencies. Native Swift (through `tether-remote-ffi`) and the browser (through `tether-remote-wasm`) run the same state machine.

- **Framing ([`framing.rs`](../Core/crates/tether-remote/src/framing.rs))**: Wire records use `[kind: u8][length: u32 BE][body]` with fixed caps (`Hello` ≤ 4 KiB, Noise frames ≤ 65,535 bytes). Large messages split across chunks with a `FINAL_CHUNK` byte and reassemble up to 64 MiB.
- **Cryptography ([`crypto.rs`](../Core/crates/tether-remote/src/crypto.rs))**:
  - **Pairing**: Runs SPAKE2 (Ed25519) on the 6-digit code so the code never crosses the wire. HKDF-SHA-256 mixes the shared secret and Hello transcript into a PSK for `Noise_XXpsk3_25519_ChaChaPoly_SHA256`, which exchanges long-term X25519 keys. `PairingGate` enforces cooldowns and attempt limits.
  - **Sessions**: Reconnects use `Noise_KK_25519_ChaChaPoly_SHA256` for mutual authentication and forward secrecy. The Noise prologue binds both Hello messages to block downgrade attacks.
- **Versions ([`version.rs`](../Core/crates/tether-remote/src/version.rs))**:
  - **v1**: Device list, video streams, input, screenshots.
  - **v2**: Tool calls (`ListTools`, `CallTool`).
  - **v3**: Foldable posture and display-revision-scoped touches.
  - **v4**: Host-rendered 3D Duo shells (`FoldableModelFrame` + `FoldableModelAck`).
  - **v5**: MJPEG fallback and chunked media uploads.
  - **v6**: Live MCP agent activity feed (`SubscribeAgents` / `Agents`).
  - **v7**: Animation timestamps (`presentationUs`) on 3D shells.
  - **v8**: Explicit `InputRefused` responses.
  - **v9**: Browser app uploads (`AppUploadChunk`, `CancelAppUpload`), installed only after host approval.
  - **v10**: Device sessions for one-person-per-device hosts (`ShowDevices`, `EndSession`, `TakeOver`, `DeviceSessions`, `SessionEnded`).
  - **v11**: Device audio streaming (`Listen`, `DeviceSound`, Opus `SoundPacket`).
  - **v12**: Optional browser microphone input.
  - **v13**: Session links for the holder and exact resume requests.
  - **v14**: Hold-bound takeover confirmation (binds takeover confirmation to one specific hold rather than only a device ID).
  - **v18**: Video frame acknowledgements (`VideoAck`), which show the host what is still on its way to the client and what the link carries.

### Host transports, sessions, video and audio pipeline

- **Transports ([`RemoteControlServer.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/RemoteControlServer.swift), [`WebClientServer.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/WebClientServer.swift))**:
  - Paired iOS apps connect over TCP + Bonjour (and Tailscale if enabled).
  - `WebClientServer` serves the SPA and `/ws` on loopback HTTP (`localhost:48632`). If LAN or Tailscale access is on, it also serves HTTPS with a self-signed certificate (refreshed every 10 s when hostnames change). Strict `Host` and `Origin` checks block DNS rebinding. `/ws` relays bytes through a local `ByteRelay` authenticated by a per-launch `Tether-Relay-Token`.
- **Device sessions and admission ([`DeviceSessions.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/DeviceSessions/DeviceSessions.swift))**:
  - Always active when joined to a Fleet hub, and opt-in standalone via `--device-sessions`.
  - Tracks one holder per device, grace periods after a holder leaves, hold-bound takeover confirmation (v14), serialized device starts, Mac processor/memory load limits (`--load-limit`), and agent device-start caps (`--agent-devices`).
- **Video pipeline ([`StreamPipeline.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/StreamPipeline.swift))**:
  - Consumes `DeviceDisplay.frames()` on demand. An idle screen sends zero frames.
  - **[`FramePacer.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/FramePacer.swift)** uses a token bucket (`burst = max(fps/4, 2)`) and a minimum half-interval gap. One `pending` slot makes sure the last frame of a burst always sends. A simulator publishes many ticks as two updates (the animation's and the app's own, a few milliseconds later); once such pairs recur, each tick is encoded once, after its second update, so the extra updates cannot use up the bucket and leave every later frame waiting. While the viewer touches the simulator (and a second after), both updates of a tick go, at least a quarter of an interval apart or as long as the encoder needs for a picture, and the bucket refills at 90 a second. When it runs low, a tick is again encoded once, after its second update.
  - **[`VideoEncoder.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/VideoEncoder.swift)** encodes H.264 with `VTCompressionSession` (`ConstrainedHigh`, `RealTime: true`, no B-frames, low-latency rate control, 10 s max keyframe). `VTPixelTransferSession` converts frames to 4:2:0 video range. Foldables keep a `restingEncoder` for the inactive screen so cover ↔ inner switches stay fast.
  - **[`MjpegEncoder.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/MjpegEncoder.swift)** encodes scaled JPEGs with `CIContext` (`0.42`–`0.72` quality) when a browser prefers or falls back to MJPEG.
  - **[`bitrate.rs`](../Core/crates/tether-remote/src/bitrate.rs)** starts near `0.06` bpp (500 kbps – 16 Mbps, ceiling 80 Mbps). Every 250 ms it multiplies by `0.75` if more than a tenth of a second of the target (at least 48 KB) is waiting, the client dropped frames, or its frames arrive over 100 ms late. When clear, it probes by `×1.25` up to 85% of the rate that last filled the link, then by 4% a second until 10% past it. A second in which the client got no frame says nothing about the link: while a rate that filled it is known, it neither raises the target nor forgets that rate. While the send queue is full, the pipeline skips encoding. For a client that acknowledges frames (v18), [`flight.rs`](../Core/crates/tether-remote/src/flight.rs) takes the place of the send queue and the reported lateness: a window bounds the bytes on their way, the pipeline skips encoding while it is full, and when frames have been late for half a second the target drops at once to 85% of the rate at which they came. Frames that are as late once less is sent do not wait on a full link but on a long or uneven way: for the next minute that delay counts as the link's own, and the target rises again.
  - **3D Duo**: `Foldable3DAnimator` sends cropped RealityKit shell PNGs, projected screen meshes, and button hit polygons. `FoldableModelAck` paces delivery. While a newer stream of the device is offered to the page, the old stream's shell stands still; if the page keeps the old stream, its shell goes on when the new one ends.
- **Audio and browser microphone ([`DeviceSoundHub.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/Sound/DeviceSoundHub.swift), [`SoundEncoder.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/Sound/SoundEncoder.swift), [`BrowserMicrophone.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/Sound/BrowserMicrophone.swift))**:
  - Off by default until enabled on the host (`--device-sound` or Settings). Captures iOS, iPadOS and watchOS simulator audio via macOS System Audio Recording (muted locally while captured) and Android emulator audio over gRPC.
  - `OpusSoundEncoder` mixes and resamples any device sample rate to 48 kHz stereo and encodes 20 ms Opus packets at 96 kbit/s via AudioToolbox `AudioConverter`, sending `SoundPacket` frames only to clients that subscribed with `Listen`.
  - Optional browser microphone (`--browser-microphone`, v12) receives audio from the browser when explicitly started by the user and feeds Android emulators via gRPC `injectAudio` or experimental loopback capture on iOS/iPadOS simulators.

### iOS companion and browser clients

- **iOS Companion ([`FrameRenderer.swift`](../iOS/Sources/FrameRenderer.swift), [`MirrorSurface.swift`](../iOS/Sources/MirrorSurface.swift), [`VideoDecoder.swift`](../Packages/TetherRemote/Sources/TetherRemoteClient/VideoDecoder.swift))**: Uses `TetherRemoteClient` (`tether-remote-ffi`). Wraps H.264 frames in `CMSampleBuffer` and enqueues them directly onto an `AVSampleBufferDisplayLayer` off the main thread. `MirrorSurface` rotates the layer upright and sends multi-touch and keyboard input back.
- **Browser SPA ([`Packages/TetherRemote/Web/README.md`](../Packages/TetherRemote/Web/README.md), [`mirror.ts`](../Packages/TetherRemote/Web/src/lib/mirror.ts), [`presenter.ts`](../Packages/TetherRemote/Web/src/lib/presenter.ts), [`foldable3d.ts`](../Packages/TetherRemote/Web/src/lib/foldable3d.ts))**:
  - Runs `tether-remote-wasm` for end-to-end Noise encryption over `/ws`.
  - Decodes H.264 with WebCodecs `VideoDecoder`, falls back on demand to software H.264 via [`tether-h264-wasm`](../Core/crates/tether-h264-wasm/src/lib.rs) ([`softwareVideo.ts`](../Packages/TetherRemote/Web/src/lib/softwareVideo.ts)), and falls back to MJPEG when needed.
  - Plays incoming Opus audio through WebCodecs ([`soundPlayer.ts`](../Packages/TetherRemote/Web/src/lib/soundPlayer.ts)) and captures browser microphone input with an AudioWorklet ([`microphone.ts`](../Packages/TetherRemote/Web/src/lib/microphone.ts)).
  - `Presenter` fits a smooth timeline to host capture times and adds a small jitter buffer. During active touch or key input (plus 1 s after), it lowers that delay to keep control fast.
  - Two Web Workers (`shellDecoder.ts`, `shellPng.ts`) decode 3D Duo shell PNGs off the main thread. `foldable3d.ts` warps live video onto the 3D screen mesh in WebGL2.
  - For Android book foldables, [`androidFold3d.ts`](../Packages/TetherRemote/Web/src/lib/androidFold3d.ts) generates the mesh and renders the shell locally. Layout and input use the logical Android screen size even when the H.264 encoder rounds the video to multiples of eight pixels.
  - A device nobody sees gives its stream back after 10 s (`HIDDEN_RELEASE_MS`): in a hidden tab, or out of view on the canvas or in the Grid ([`inView.ts`](../Packages/TetherRemote/Web/src/lib/inView.ts)). `Mirror` keeps the last picture and starts the stream again behind it. That start does not wait for another device that is slow to start, but while nine are starting it waits for a place, because the host would read nothing more from the page until one of them is done. The device stays declared to the host, so its session goes on. Swapping `protocol.ts` and `transport.ts` produces a standalone static demo build.
  - **[`Packages/TetherWebShared`](../Packages/TetherWebShared)** holds build review controls, flow verification checks and the live store shared between Web Remote and the Fleet dashboard, kept independent of the WebAssembly bindings.

---

## 6. Rust core, UniFFI bridge, MCP server, flows and CLI

Platform-independent logic lives in [`Core/`](../Core/README.md) so `Tether.app`, `tether-daemon`, and `tether` share the same tools, locking, approvals, and error handling.

### Swift ↔ Rust bridge (`tether-ffi` and `TetherAgent`)

[`Core/crates/tether-ffi/src/lib.rs`](../Core/crates/tether-ffi/src/lib.rs) generates UniFFI bindings that [`TetherAgentServer.swift`](../Packages/TetherAgent/Sources/TetherAgent/TetherAgentServer.swift) wraps.

- **Swift implements foreign traits**: Core traits cover devices (`FfiDeviceHost`, `FfiSessionHost`), approvals (`FfiApprovalHost`), handoffs (`FfiHandoffHost`), recording (`FfiRecordingHost`), and observation (`FfiServerObserver`). Optional hosts add network, Lookin, prompts, web inspector, window/app settings, browser pairing, and rolling buffer.
- **Rust exports services**: `FfiAgentServer`, `FfiXcodeBuilder`, `FfiBuildHistory`, `FfiNetworkEngine`, accessibility audit, VoiceOver order, and crash summaries.
- **Runtime and cancellation**: Rust runs its async work on one 4-thread Tokio runtime in `tether-ffi`. The network engine has its own runtime. Dropping a Rust future cancels its Swift task. Because UniFFI does not propagate Swift cancellation into Rust, long Rust operations expose an explicit `cancel()` method.

### MCP server, `tether-mcp`, CLI and `tether watch`

- **[`AgentServer`](../Core/crates/tether-core/src/server/mod.rs)** serves MCP (`rmcp`) on a Unix domain socket with one Tokio task per client and per-call cancellation. An adjacent `<socket>.state` file (mode `0600`) stores PID, start time, and on/off state. The server holds an advisory lock on `<socket>.lock` until shutdown finishes, so a second host leaves the listener and its state intact.
- **[`Connection`](../Core/crates/tether-core/src/server/connection.rs)** reads the agent's name for activity and approvals from `initialize` or, with MCP 2026-07-28, from `clientInfo` in the request's `_meta`. Each connection keeps one identity. A different agent needs a new connection and its own session approvals.
- **[`tether-mcp`](../Core/crates/tether-mcp/src/lib.rs)** relays agent stdio to the Unix socket. If no host runs (unless `TETHER_MCP_NO_LAUNCH=1`), it starts `Tether.app --launched-by-agent` (hidden) or `tether-daemon`.
- **`tether` CLI and `tether tunnel`** call the same tools over the Unix socket or over HTTP from another machine. Each failure kind returns its own exit code. See [`docs/cli.md`](./cli.md).
- **[`tether watch`](../Core/crates/tether-cli/src/watch.rs)** is a CLI client that draws a live device mirror in Kitty-protocol terminals. It sends normal MCP tool calls over separate client connections to the same host socket (or `--url`) so slow calls never block video or taps:
  1. **Frames**: Calls `watch_frame` in a loop with the last frame hash and target box size. Still screens return `"unchanged"`.
  2. **Control**: Opens lazily for mouse taps, drags, scrolls, keystrokes, and device menu actions.
  3. **Inspector**: Opens lazily for inspector tab queries. A `build_and_run` call uses its own temporary connection so Stop can close it to cancel the build.

### Tool execution pipeline

Every `tools/call` in [`Core/crates/tether-core/src/tools/`](../Core/crates/tether-core/src/tools/mod.rs) follows seven steps:

```text
  tools/call
    → 1. Validate arguments (tools/call.rs)
    → 2. Resolve target device
    → 3. Approval gate (auto-allow safe reads; prompt for sensitive calls)
    → 4. DeviceLocks (fair per-device Mutex; `batch` holds one turn)
    → 5. UprightSession (rotate outputs upright; map taps back to native)
    → 6. Run on DeviceSession / host (resolve @eN refs, optional settle)
    → 7. Emit activity event to ServerObserver (Agent tab & v6 web feed)
```

- **Human handoff (`request_user`)**: Pauses the tool and prompts the user when Face ID, a passcode, a purchase, or a sign-in with an account the agent was not given needs a person.
- **Temporary simulators**: Tether tracks each temporary simulator by connection `Owner` and deletes it when that connection closes.
- **Tool catalog and touch reachability**: [`catalog.rs`](../Core/crates/tether-core/src/tools/catalog.rs) defines all 156 MCP tools. [`tether-reach`](../Core/crates/tether-reach/src/lib.rs) defines the shared touch-inspection records used by both the core tools and the portable Fleet crates.
- **Tap routing with Jev ([`routing.rs`](../Core/crates/tether-core/src/tools/routing.rs), [`BrowserJevSettings.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/BrowserJevSettings.swift))**: When a tap passes an `intent` instead of an explicit selector, unique exact label and identifier matches resolve locally. On standalone Macs (never when connected to a fleet hub), an opt-in setting can ask OpenCode's `jev-1.13-free` endpoint to choose one visible button on an iOS simulator. The core re-verifies the chosen control against the live tree before dispatching input, and `handoff:*` errors guarantee no tap was sent. See [`Core/README.md#tap-routing`](../Core/README.md#tap-routing).
- **YAML Flows ([`tether-core/src/flow.rs`](../Core/crates/tether-core/src/flow.rs), [`tether-fleet-client/src/flow.rs`](../Core/crates/tether-fleet-client/src/flow.rs))**: Declarative YAML suites validate locally (`tether flow check`) and run over MCP on one device or distributed across a fleet (`tether flow run`), with offline import, browser capture/verification, and optional silent MP4 run videos. See [`docs/flows.md`](./flows.md) and [`docs/run-videos.md`](./run-videos.md).

---

### Where the time of a call goes

With `TETHER_TRACE_FILE` set to a path, the process that runs the tools appends one JSON object per
line and stage ([`trace.rs`](../Core/crates/tether-core/src/trace.rs)):
`{"stage": "hit_testing", "start_ns": 1, "end_ns": 2, "detail": {}}`, in nanoseconds of the Mac's
uptime clock. `tool_call` holds a whole call and names its tool; inside it are `input_dispatch`,
`waiting`, `ui_discovery` and `serialization`, and inside one discovery of a simulator's screen
`accessibility_traversal` and `hit_testing`. Stages nest, so their times must not be added up. No
text from the screen is written.

---

## 7. Tether Fleet (self-hosted hub, host link and client)

Tether Fleet puts one or more Macs behind a single self-hosted web address for a team, coding agents and CI. Macs connect outward to the hub, so they can sit behind home routers or office firewalls. See [`docs/fleet.md`](./fleet.md) and [`docs/fleet-security.md`](./fleet-security.md) for the full design and trust boundaries.

```text
  Team Browser (Fleet/Web + Web Remote)         CI / Remote Agents (`tether-fleet`)
                │ HTTPS + WSS                                 │ HTTPS + Fleet MCP
                ▼                                             ▼
  ┌─────────────────────────────────────────────────────────────────────────────┐
  │  tether-hub / `tether hub` (macOS or Linux, SQLite, no tether-core dep)     │
  │  • Accounts, scoped tokens, build library, reviews, webhooks, run reports   │
  │  • Serves Fleet/Web at /dashboard/ and its own Web Remote copy at /h/<id>/  │
  └────────────────────────────────────┬────────────────────────────────────────┘
                                       │  Outbound WebSockets (tether-hub-link)
                                       │  • Control channel (devices, load, pairing)
                                       │  • Per-request circuits (config.json,
                                       │    Noise ciphertext /ws, downloads, agent holds)
                                       ▼
  ┌─────────────────────────────────────────────────────────────────────────────┐
  │  Joined Mac Hosts (Tether.app or `tether serve --hub`, `HostLink.swift`)    │
  │  • Runs DeviceSessions (one person per device, load limits, agent caps)     │
  │  • Optional single-use disposable workers (--fleet-simulator / --emulator)  │
  └─────────────────────────────────────────────────────────────────────────────┘
```

- **[`tether-hub`](../Core/crates/tether-hub/src/lib.rs)**: Portable server binary (`tether-hub`, also embedded as `tether hub` in `tether-cli`) that builds on Linux as well as macOS and has no dependency on `tether-core`. Stores accounts, invitations, tokens, builds, review state, webhooks, run reports, recordings and Mac load history in SQLite. Serves the React dashboard ([`Fleet/Web`](../Fleet/README.md)) at `/dashboard/` and its own static copy of Web Remote under `/h/<id>/` so a Mac can never serve scripts onto the hub's origin.
- **[`tether-hub-link`](../Core/crates/tether-hub-link/src/lib.rs)** and **[`HostLink.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/HostLink.swift)**: The Mac's outbound connector and wire protocol. Rather than a numeric protocol version, the hub's `Welcome` and the Mac's `Hello` negotiate named feature capabilities (`load`, `sessions`, `admission`, `end_session`). For browser requests the hub asks the Mac to open short-lived byte circuits to its loopback server (`config.json`, `/ws`, `downloads/<reference>`); inside `/ws`, the browser and Mac run the same end-to-end encrypted Noise session as without a hub, so the hub carries only ciphertext. Authorized Fleet agents use a separate device-hold circuit instead of the browser page.
- **[`tether-fleet-client`](../Core/crates/tether-fleet-client/src/lib.rs)**: Shared HTTP client, Fleet API, Fleet MCP server, flow runner and report logic used by both `tether` and `tether-fleet`.
- **[`tether-fleet`](../Core/crates/tether-fleet/src/main.rs)**: Standalone native CLI for Linux or macOS runners (`docs/fleet-cli.md`) that uploads builds, runs flows, serves Fleet MCP and runs local host checks (`doctor`, `setup`, `migrate`) without installing the Mac host or hub.

---

## 8. Supporting subsystems

- **Network capture ([`tether-net`](../Core/crates/tether-net/src/lib.rs))**: Pure-Rust MITM HTTP/HTTPS proxy on its own Tokio runtime, one listener per device. It creates a per-state-directory root CA (`rcgen`) and signs leaf certificates per host. For pinned or refused hosts, it falls back to raw TCP pass-through. It exports HAR/cURL and shapes latency, bandwidth, and failures.
- **Offline simulator network filter ([`TetherNetworkFilter`](../Packages/TetherNetworkFilter/Sources/TetherNetworkFilter/FilterChannel.swift), [`BrowserSimulatorNetwork.swift`](../Packages/TetherRemote/Sources/TetherRemoteHost/BrowserSimulatorNetwork.swift))**: Optional signed and notarized macOS Network Extension (`Tether Network.app`) that blocks new external socket connections for a held iPhone or iPad simulator during a fleet browser session. Mutual Apple team signature checks authenticate the control channel; the host renews each block every 3 seconds and blocks expire within 10 seconds if the host disappears. See [`docs/simulator-network.md`](./simulator-network.md). The package's `SimulatorOwner` library finds which simulator a process or a loopback connection belongs to; the filter uses it, and so do the [ports of a held device](./fleet-files-and-ports.md) through [`HostPorts.swift`](../Packages/TetherHost/Sources/TetherHost/HostPorts.swift).
- **App Metrics ([`TetherNetworkMetrics`](../Packages/TetherNetworkMetrics/README.md))**: Opt-in Debug package that logs `URLSessionTaskMetrics` summaries to the simulator unified log. It reports method, status, duration, and byte totals with no proxy or CA.
- **Recording ([`SurfaceRecorder.swift`](../Packages/TetherRecording/Sources/TetherRecording/SurfaceRecorder.swift), [`RecordingEngine.swift`](../Packages/TetherRecording/Sources/TetherRecording/RecordingEngine.swift), [`IndexedRecordingService.swift`](../Packages/TetherRecording/Sources/TetherRecording/IndexedRecordingService.swift))**: One actor per recording writes `DisplayFrame` surfaces with `AVAssetWriter`. A picture's time in the movie is when the device drew it (`FrameClock`), not when it arrived, so motion is as even in the movie as on the device. When a real device's picture comes from another source (its cable goes in or out), the recording goes on with the session's new `DeviceDisplay` if that has the same pixel size, and waits up to 3 seconds for one after the old display ends; that wait is not in the movie. The movie keeps the colour space it was started with: `PictureColors` converts the pictures of a display that declares another one. It sets rotation on `AVAssetWriterInput.transform` and selects `.hevcWithAlpha` for transparent device frames. `--index` writes a `.index.jsonl` frame-and-input timeline; `tether-recording-inspect` reads it offline.
- **Rolling buffer ([`RollingFrameBuffer.swift`](../Packages/TetherRecording/Sources/TetherRecording/RollingFrameBuffer.swift))**: Samples `DeviceDisplay` into an in-memory ring of JPEG frames aligned with input events. On a real device it moves to the session's new display of the same size, as a recording does, but does not wait for one. Callers inspect recent frames without a movie recording.
- **View inspection ([`TetherViewProbe`](../Packages/TetherViewProbe/PROTOCOL.md), [`TetherLookin`](../Packages/TetherLookin/Sources/TetherLookin/LookinService.swift))**: On simulators, `simctl launch` injects `TetherViewProbe.dylib` with no app SDK. It listens on a mode-`0600` Unix socket, checks `getpeereid`, and redacts secure text fields. It serves UIKit views, Auto Layout constraints, SwiftUI hosting/drawing layers, and per-layer PNGs. `TetherLookin` talks to apps that embed `LookinServer`.
- **Web Inspector ([`TetherWebInspector`](../Packages/TetherWebInspector/PROTOCOL.md))**: Connects to each simulator's `webinspectord_sim` socket (`RWI_LISTEN_SOCKET`). It speaks 4-byte-length binary plist RPC and target-wrapped WebKit Inspector JSON. `WebScreenMapping` maps CSS rectangles to screen points.
- **Prompts ([`TetherPrompts`](../Packages/TetherPrompts/README.md))**: Detects iOS permission alerts and app sheets from `uiTree()`, answers by role or label, and refuses prompts that need a person (`needsPerson`).
- **Audit, Build & Run, Diagnostics, Themes**: `tether-core` runs accessibility audits, VoiceOver order, `xcodebuild`/Gradle Build & Run, and build history. `TetherDiagnostics` scrubs names, paths, and IDs from bug archives. `TetherTheme` shares 29 built-in colour themes and JSON import/export between Mac and browser.

---

## 9. Build and bundling pipeline

[`Makefile`](../Makefile) runs [`Scripts/`](../Scripts) through `Scripts/heavy.sh` (a Mac-wide lock at low priority so concurrent builds stay safe).

1. **Rust core (`Scripts/build-core.sh`)**: Builds `TetherCoreRust.xcframework`, generates UniFFI Swift bindings, and builds `Core/build/{tether,tether-mcp}`.
2. **Remote & web (`Scripts/build-remote-core.sh`)**: Builds `TetherRemoteRust.xcframework` (macOS, iOS, iOS Simulator), compiles `tether-remote-wasm` and `tether-h264-wasm`, and runs the Vite build into `Packages/TetherRemote/Sources/TetherRemoteHost/Web/`.
3. **Fleet dashboard & client**: `make fleet-web` builds [`Fleet/Web`](../Fleet/README.md) into `Fleet/Web/dist/`; `make fleet-cli` and `make package-fleet-cli` build the standalone `tether-fleet` binary for macOS or Linux.
4. **Helpers**:
   - `Scripts/build-sim-camera.sh` → `TetherSimCamera.dylib` (universal iOS Simulator)
   - `Scripts/build-sim-sandbox.sh` → `TetherSimSandbox.dylib` (universal iOS Simulator)
   - `Scripts/build-duo-angle-watcher.sh` → `TetherDuoAngleWatcher` (universal iOS Simulator)
   - `Scripts/build-view-probe.sh` → `TetherViewProbe.dylib` (universal iOS Simulator)
   - `Scripts/build-android-agent.sh` → `TetherAndroidAgent.dex` (`javac` + `d8`)
   - `Scripts/build-recording-inspect.sh` → `tether-recording-inspect`
   - [`Scripts/build-network-filter.sh`](../Scripts/build-network-filter.sh) → optional signed `Tether Network.app` system extension
5. **Packaging and checks**:
   - **Mac app (`make setup && make run`)**: Tuist generates `Tether.xcworkspace` from [`Project.swift`](../Project.swift) and embeds all CLI binaries, helpers, the agent skill, and `DriverProject/` inside `Tether.app`.
   - **Standalone (`make standalone` / [`Scripts/build-standalone.sh`](../Scripts/build-standalone.sh))**: Builds `tether-daemon`, `tether`, `tether-mcp`, `tether-fleet` and helpers and packages `build/standalone/{bin,driver,web}` without `Tether.app`.
   - **CI checks**: [`Scripts/check.sh`](../Scripts/check.sh) checks private-data hygiene, Rust formatting/Clippy/tests and middleware tests; [`Scripts/check-doc-links.mjs`](../Scripts/check-doc-links.mjs) verifies every relative Markdown link and heading anchor across tracked guides; [`Scripts/check-rules.mjs`](../Scripts/check-rules.mjs) looks for private data, for commit messages that credit AI tools and for new tests that wait for real time.
