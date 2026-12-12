# Remote control: the companion app and the browser page

The devices Tether shows on the Mac can be mirrored and controlled from somewhere else: from an
iPhone or iPad with the companion app, or from any browser with nothing to install. Both pair with
the Mac first, and the person at the Mac decides who gets in.

## The companion app

A companion iPhone and iPad app (in [`iOS/`](../iOS)) mirrors and controls the Mac's devices over
the network. Pair with a code, a QR code or a link. It needs iOS or iPadOS 26.

## The browser page

Settings ▸ Remote ▸ Open in Browser opens a page that mirrors and controls the devices, with
nothing to install. [`tether serve`](standalone.md) serves the same page on a Mac without the app.

### Mirror and control

- A single device, or a live grid of several devices.
- Trackpad and mouse scrolling are forwarded, a trackpad pinch zooms, and scrolling up from the
  bottom edge goes Home.
- Shake, Mute, Control Center, Notification Center and Spotlight for iPhone and iPad simulators;
  Quick Settings and the notification shade for Android emulators; Siri or Assistant.
- The Digital Crown of a watchOS simulator: scroll over its screen, or press ⌘↑ and ⌘↓.
- The Design Tools' Magnifier and an orientation picker.
- Media import into a simulator's Photos or an Android emulator's gallery, by drag and drop or
  More Actions ▸ Import Media….

### Creating and managing devices

The + menu makes a new iOS, iPadOS, watchOS, tvOS or visionOS simulator, or an Android emulator
when the Mac has an Android SDK with a system image, as the Mac's New Simulator sheet does, or
starts a simulator or emulator that is shut down.

A device's context menu follows the Mac's: Open in New Window (a second window of the page showing
that device), Reconnect, Stop Mirroring, Copy Identifier, Rename…, Edit…, Duplicate…, Wipe Data…,
Delete…, Shut Down…, Start and Cold Boot, plus Restart, with what does not apply to the device
right now greyed out. Delete… and Wipe Data… ask in the page, in the Mac's words, and not again on
the Mac: a paired browser can erase any simulator or Android emulator on the Mac, never a real
device.

### Debugging tools beside the mirror

Beside the mirror, the page has a panel of debugging tools. The panel uses the browser's paired
access, and each call shows in the activity list under the browser's name. Settings ▸ Remote ▸
Allow Debugging Tools in the Browser controls access to the panel.

- **Web views**: read-only WebKit inspection, with the page list, the console, the DOM's HTML,
  highlighting by CSS selector and picking an element by pointing at the mirror.
- **Apps**: installed apps with the Mac's scopes, launch and quit controls, Copy Bundle
  Identifier, and read-only views of an app's User Defaults (on a simulator) and data container
  (on a simulator or emulator, with downloads).
- **App actions**: simulator permissions for the app in front, the camera's placeholder and
  mirroring, and Core Animation debug overlays.
- **Reports**: recent logs, and crash, hang and diagnostic reports to filter, read as summaries or
  originals, and save.
- **Settings**: the device's appearance, accessibility options, sound and simulated location
  (preset places, coordinates or a GPX route played at the route editor's walking, cycling,
  driving or typed speed), with controls for the options that device supports.
- **Accessibility**: the audit of the screen and the walk through it in VoiceOver's order, as in
  the Mac app's Accessibility tab.
- **View Inspector** (More Actions ▸ Inspect Views…): read-only; see
  [Inspecting views and web pages](inspecting.md#in-the-browser-page).
- **Agent**: there on the Mac app's page and `tether serve`'s alike. It shows whether the MCP
  server is on, how many agents are connected, how to connect one to that host, and the last 100
  calls agents made, as they happen (the tool, a summary, the device, times and outcome, never the
  arguments). An MCP pill in the bottom bar pulses while an agent drives the device on screen.
  Only the person at the Mac turns the server on or off, and Clear empties the list in that
  browser only.
- **Network**: starts and stops capture on a simulator or emulator and follows the requests live,
  with headers, bodies, timing, network conditions, Copy URL, Copy as cURL, header copies, Save
  Body… and Export HAR…, which the page builds and the browser saves. Settings ▸ Remote ▸ Allow
  Network Capture in the Browser turns it off, and a capture the browser started stops a minute
  after the last browser leaves. `tether serve` captures too, for the CLI and agents; because
  captured traffic shows credentials, its page offers capture only when it is started with
  `--browser-network-capture`, and otherwise says so.

### Screenshots, recordings and settings

The page's screenshots can include the device frame, and a recording made from the browser is
saved on the Mac and downloaded by the browser that made it, with nothing else on the Mac
reachable that way.

The page has a Settings window of its own (More Actions ▸ Settings…, or ⌘,) with panes like the
Mac app's: the device frame, touches and stream codec, its appearance and colour theme (the Mac
app's built-in themes), and the frame around screenshots. They are kept in the browser.

### Browsers and the stream

The page prefers H.264 with WebCodecs and falls back automatically to encrypted MJPEG on browsers
or virtual machines without WebCodecs (More Actions ▸ Stream Codec switches between Auto, H.264
and MJPEG).

## Reaching the page from another machine

Tether serves the page on the Mac's `localhost`. Every way of reaching it from elsewhere, the
browser still pairs with a code.

- **The same network**: with Settings ▸ Remote ▸ Allow on This Network on, Tether also serves the
  page over HTTPS at `https://<name>.local:<port>/` to machines on the same local network, with a
  certificate Tether makes for itself and keeps. The browser warns about that certificate the
  first time: compare the SHA-256 fingerprint it shows with the one in Settings ▸ Remote before
  going on.
- **An SSH forward**: `ssh -L 9000:localhost:<port> your-mac`, then `http://localhost:9000/` on
  the other machine.
- **A tunnel**: `tether remote browser --tunnel`, or `tether serve --tunnel` without the Mac app.
- **An HTTPS reverse proxy** on the Mac that forwards to `localhost:<port>`, such as Tailscale
  Serve, with its name added under Settings ▸ Remote ▸ Also Allow These Addresses.
- **A development server**: [`Tools/tether-middleware`](../Tools/tether-middleware/README.md)
  mounts the page on one.

### On a Mac nobody sits at

`tether headless --remote-browser` or `tether serve` turns the page on for that run, and
`tether remote browser` (or an agent's `start_browser_pairing`) prints the link, an SSH forward
and a pairing code to hand to someone elsewhere. The person at the Mac approves each pairing
unless the run was started with `--allow start_browser_pairing`, and nothing of it is saved in
Settings.
