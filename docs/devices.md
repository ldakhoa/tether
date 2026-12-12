# Devices: what works where

What Tether can do with each kind of device, cell by cell. The README has a
[shorter version of this table](../README.md#what-works-where); this one is the reference, and the
sections below it say how simulators, emulators and foldables are managed.

| | iOS simulator | Real iPhone or iPad | Android emulator | Real Android device |
| --- | --- | --- | --- | --- |
| Mirror, screenshots | Yes | Yes | Yes (gRPC or 60 fps H.264) | Yes (60 fps H.264 agent over ADB) |
| Touch, keys, buttons, the screen as text | Yes | After Set Up Control… (below) | Yes (multi-touch, fingerprint sensor) | Yes (multi-touch) |
| CLI from another machine | Via `tether tunnel` | Via `tether tunnel` | Via `tether tunnel` | Via `tether tunnel` |
| Apps and crash reports | Yes | Yes | Yes | Yes |
| Logs | Yes | Not yet | Yes | Yes |
| Device settings, simulated location | Yes (volume is the simulator's own, on top of the Mac's; 0 mutes it) | Yes | Yes (appearance, text size, reduce motion, slow animations, contrast, colour filters, volume, location & routes, battery, network speed & latency, cellular state, incoming calls & SMS) | Yes (appearance, text size, reduce motion, slow animations, contrast, colour filters, volume) |
| Liquid Glass | Clear/Tinted or opacity, as reported by Xcode | Opacity, on supported versions of iOS and iPadOS | No | No |
| Network capture | [App Metrics](../Packages/TetherNetworkMetrics/README.md) or automatically routed Proxy | You set the proxy and trust the certificate on the device; Tether lists the steps (a browser cannot start it) | Routed automatically | Routed automatically via `adb reverse` (a browser cannot start it) |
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

## Real iPhones and iPads

A real iPhone or iPad must be paired with the Mac, have Developer Mode on and be unlocked.
Controlling one (touch, typing, reading its screen as text) uses a small UI-test runner that Tether
builds with Xcode, signs with your own developer team and installs when you choose Set Up Control….
Over USB its mirror is the live screen stream macOS offers for connected iPhones and iPads, about
60 frames a second, which macOS puts behind camera access and asks about once. Over Wi-Fi, or
without that access, the mirror is a series of screenshots and much slower.

## Real Android devices

A real Android device (phone, tablet, book foldable or flip foldable) works over USB or Wireless
Debugging once USB debugging is enabled and authorized. Tether connects to the local ADB server and
streams H.264 video decoded with VideoToolbox alongside binary multi-touch and keyboard injection.

## Managing simulators and emulators

Create, rename, boot, shut down and delete simulators and Android emulators without opening Xcode
or Android Studio, in the Mac app, from a row's context menu in the browser page, and for agents
(who must ask you before deleting).

An emulator can also start with a cold boot, without the state it saved when it last stopped, have
its apps and data wiped once it is shut down (agents must ask you first; the browser page asks in
its own dialog), and show its AVD folder in Finder.

While it is shut down, Edit… changes its name, memory, processor cores and boot option (quick or
cold) for its next start, and Duplicate… copies it with its apps and data under a new name and AVD
ID, in the Mac app, from the row's context menu in the browser page, and for agents without asking.

## What the Device Settings tab adds for an Android emulator

Beside the settings every device has, the tab shows an Android emulator's battery (level, charger,
status, health), the speed and latency of its whole network link, and its cellular radio (data and
voice state, signal strength), and makes calls and text messages arrive on it. It also lists the snapshots
of a running emulator: save its state under a name, load a snapshot back or delete one, each after
you confirm it.

## iPhone Duo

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
