# Remote control: the companion app and the browser page

The devices Tether shows on the Mac can be mirrored and controlled from somewhere else: from an
iPhone or iPad with the companion app, or from any browser with nothing to install. Both pair with
the Mac first, and the person at the Mac decides who gets in.

## The companion app

A companion iPhone and iPad app (in [`iOS/`](../iOS)) mirrors and controls the Mac's devices over
the network. Pair with a code, a QR code or a link. It needs iOS or iPadOS 26.

The app finds a Mac on the same local network through Bonjour. To reach one over Tailscale, turn
on Settings ▸ Remote ▸ Allow over Tailscale on the Mac: its pairing QR code and link then also
carry the Mac's MagicDNS name and tailnet addresses, which the app tries when Bonjour does not see
the Mac. Macs ▸ Add a Mac by Address… pairs with a Mac at an address typed by hand, such as
`<name>.<tailnet>.ts.net` (the port defaults to the release app's). The app keeps the addresses a
Mac answered at, and tries them again whenever that Mac is not nearby.

## The browser page

Settings ▸ Remote ▸ Open in Browser opens a page that mirrors and controls the devices, with
nothing to install. [`tether serve`](standalone.md) serves the same page on a Mac without the app.
A [fleet hub](fleet.md) serves the page for many Macs from one address for a team.

### Mirror and control

- A single device, a live grid of several devices, or a canvas of up to nine (below).
- Trackpad and mouse scrolling are forwarded, a trackpad pinch zooms, and scrolling up from the
  bottom edge goes Home. With a mouse, hold Option (Alt) and drag to pinch with two fingers either
  side of the centre of the screen.
- **Show Touches** draws your own taps and drags on the picture as marks that fade. It is on until
  turned off in Settings or More Actions.
- The buttons on the sides of the drawn iPhone, iPad or Android device work: volume, lock or power,
  and an iPhone's Ring/Silent switch, which mutes a simulator. On an iPhone or iPad simulator,
  holding the mouse on the lock button and letting go holds it on the device for as long (Siri, or
  the power-off sheet). A device shows only the buttons Tether can press: a real iPhone or iPad has
  no lock button here, and an Apple Watch no volume. The canvas draws no side buttons.
- Beside the frame rate, the bar below the mirror says whether the picture is **Live**, **Idle**
  (few frames arrive, as from a still screen) or **Stalled** (Tether has stopped answering, or
  frames arrive and none is shown), whether the keys you type go to the **Device** or stay on the
  **Page**, and whether the picture is **H.264** or the **JPEG** fallback. Click JPEG for what to
  change to get H.264. Where the bar is short of room, the dot and the keyboard's icon stand for
  those words.
- Shake, Mute, Control Center, Notification Center and Spotlight for iPhone and iPad simulators;
  Quick Settings and the notification shade for Android emulators; Siri or Assistant.
- The Digital Crown of a watchOS simulator: scroll over its screen, or press ⌘↑ and ⌘↓.
- The Design Tools' Magnifier and an orientation picker.
- **Open URL** (the link button below the mirror, or ⌃⌘U): a custom scheme, a universal link or an
  Android intent URL, opened in whatever app the device chooses. It opens without a question on the
  Mac, since the person in the browser typed it, and shows in the activity list.
- **Toggle Software Keyboard** (More Actions, or ⌘K) on an iPhone or iPad simulator: a simulator
  takes the Mac's keyboard as attached, so a focused field may come up without the on-screen one.
- Keyboard shortcuts for the toolbar, the Mac app's where its menus have the action: ⇧⌘H Home,
  ⌘S Screenshot, ⌥⌘R start and stop recording, ⌘← and ⌘→ rotate, ⌃⌘U Open URL, ⌘K the software
  keyboard and ⌃⌘S the sidebar.
  [The rules](../Packages/TetherRemote/Web/README.md#keyboard-shortcuts) say when they act.
- Media import into a simulator's Photos or an Android emulator's gallery, by drag and drop or
  More Actions ▸ Import Media….

### Copy and paste

Text goes both ways between the device and the computer the page is on, while the device has the
keys (the bar says **Device**):

- **⌘C** and **⌘X** (Ctrl+C and Ctrl+X on a keyboard without ⌘) copy or cut on the device, and the
  text lands on your computer's clipboard. A browser lets a page write the clipboard over HTTPS or
  on `localhost` only; opened any other way, the text stays on the device and the page says so. It
  also says when nothing was copied, as with nothing selected, and when the device has not answered
  in 5 seconds.
- **⌘V** (Ctrl+V) types your computer's clipboard text into the device's focused field, 1 MB at
  most. Pressed while a copy is still on its way, it waits for that copy (up to its 5 seconds) and
  types what it brought.

| Device | Copy and cut to your computer | Paste |
| --- | --- | --- |
| Android emulator that Tether controls over gRPC | Yes, 32 KiB at most | Any text |
| iOS or iPadOS simulator | Yes | What a US keyboard types; other text while the Mac does not sync pasteboards (below), 256 KiB at most |
| watchOS or visionOS simulator | No | What a US keyboard types |
| Real iPhone or iPad, real Android device, emulator without gRPC | No | What the device can type |

Where copying does not work, the keys go to the device as any other and the page says once why. On a
simulator, and on an emulator that has a window of its own, copying the text its clipboard already
holds reads as nothing copied. An emulator's clipboard passes 32 KiB of text at most to and from the
Mac: a longer copy stays on the device, setting more is refused, and a longer paste goes in as
several. An emulator with a window of its own, one not started by Tether, shares its clipboard
with the Mac's, so Tether writes nothing there: a paste types what the emulator's keys can type and
refuses the rest, as a simulator does while the Mac syncs pasteboards.

Simulator's **Edit ▸ Automatically Sync Pasteboard**, on the Mac, keeps every simulator's
pasteboard and the Mac's clipboard the same. A simulator's pasteboard is then the Mac's clipboard,
so Tether does not write it: text a US keyboard cannot type is refused, with that reason. Turn the
setting off in Simulator, or with
`defaults write com.apple.iphonesimulator PasteboardAutomaticSync -bool false`, to paste it. Tether
reads the setting each time and never changes it. A Mac that serves several people should have it
off: with it on, what one person copies in a simulator reaches the Mac's clipboard and the other
simulators, and `tether serve --device-sessions` says so when it starts.

Agents and the `tether` command can copy the selection too, and read and set a device's clipboard;
reading it asks you first ([The `tether` command](cli.md)).

### Sound

The page can play the sound of the device it shows: an app's sounds, web audio, system sounds. A
host sends none until whoever runs it turns it on, with **Let Browsers Hear Devices** in the Mac
app's Settings ▸ Remote or `tether serve --device-sound`. With it off, Tether records nothing and
macOS asks for no permission.

The speaker button under the device turns the sound on or off for that browser, which remembers
the choice. Browsers play nothing before a click, so a page opened with the sound on waits for the
first click or key press anywhere on it. The button says its state in words as well, in its
tooltip and to screen readers: off, on, waiting for a click, that the device has no sound and why,
that the host sends none, that only the person using the device hears it, and that the Mac lacks
the permission below. One device plays at a time, the selected one, also when the page shows
several. In a hidden tab the page plays nothing, but keeps listening, so the Mac stays silent while
you look at another tab.

| Device | Sound in the page |
| --- | --- |
| iOS, iPadOS or watchOS simulator | Yes, once macOS allows Tether to record system audio (below) |
| Android emulator that Tether controls over gRPC | Yes |
| Real iPhone or iPad, real Android device, emulator without gRPC | No |

- **Emulators** give their sound over gRPC. An emulator Tether starts runs without a window and
  without sound on the Mac, so nothing it plays is heard here; its sound reaches only the page. An
  emulator started some other way plays on the Mac as it always did, and Tether leaves that alone.
- **Simulators** are recorded with a Core Audio process tap on the simulator's processes, which
  also mutes them on the Mac while it records. On a Mac without device sessions, a simulator is
  recorded only while a browser listens to it, so someone at the Mac hears their simulator as
  usual whenever nobody listens from afar. On a Mac that keeps
  [one person per device](#one-person-per-device), a simulator someone holds is recorded, and so
  silent on the Mac, for as long as they hold it, whether or not they listen: a Mac in an office
  does not play a device out loud between listeners. A simulator nobody holds still plays on the
  Mac.
- **The permission.** The first recording makes macOS ask for **System Audio Recording**, with
  the sentence "Tether sends a simulator's sound to the browser you paired while it listens, and
  keeps the simulator silent on this Mac meanwhile." For `tether serve`, macOS asks on behalf of the
  terminal app it was started from. Refused, or never answered, the page says so; allow Tether (or
  the terminal) in System Settings ▸ Privacy & Security ▸ Screen & System Audio Recording, under
  **System Audio Recording Only**, then turn the sound on again. A host that serves only Android
  devices (`tether serve --android-only`) never asks.

The sound travels in the same encrypted connection as the picture: Opus at 96 kbit/s, 48 kHz
stereo, in packets of 20 ms that carry the host's clock as frames do. macOS encodes it and the
browser decodes it with WebCodecs; a browser without WebCodecs, or a page opened over plain HTTP
anywhere but `localhost`, gets no sound and the button says so. The page plays each packet about
60 ms after it arrives, drops a packet that took much longer on its way than the others, and drops
what waits beyond 160 ms, so the sound catches up instead of drifting behind the picture. On the
host each browser has a queue of four packets that is sent only while the connection has little
waiting: when it is busy, sound is dropped first and a frame never waits behind it.

Recordings stay without sound, the iPhone app plays none, and agents and the `tether` command get
nothing new; `tether serve` says when it starts whether sound is on.

### The canvas

The Several Devices button in the title bar lays several devices side by side on one dotted
surface, each live and controlled where it stands; a second click goes back to one device. Its
context menu chooses between the canvas, which is what the button shows until you choose, and the
Grid of equal tiles, and the browser remembers the choice. The browser also remembers whether the
canvas shows, which devices are on it and where, separately for each Mac it pairs with.

- The first time it shows, the canvas takes the running devices. The + button beside the toolbar
  adds a running device, or starts a stopped simulator or emulator and adds it; a device's context
  menu, in the sidebar or on its name, has Add to Canvas and Remove from Canvas, and the context
  menu of the empty space adds a device, arranges the devices and zooms to fit. A sidebar row
  dragged onto the canvas is added where it is dropped. Delete removes the selected device, unless
  the device has the keyboard (after a click on the device itself, or with Capture Keyboard on); a
  click on its name or on the empty space takes the keyboard back. A device on the canvas that is
  not running shows a Start button in its place.
- The canvas holds nine devices, and takes up to four by itself the first time. Neither the Mac
  app nor `tether serve` limits the streams one browser runs; each device on the canvas costs the
  Mac a capture and an encoder and the browser a decoder, so the page stops there.
- Arrange lines the devices up in one row at their real proportions. Drag a device's name to move
  it; the handle at the selected device's corner resizes it. A device that turns or folds keeps its
  place and size.
- Scroll or drag the background to pan, and pinch or ⌘-scroll (Control-scroll) to zoom; the
  title bar's zoom buttons zoom the canvas, and Zoom to Fit shows every device. Scrolling or
  pinching over a device goes to the device, as a touch does.
- Clicking a device selects it and clicking the empty space selects nothing. The inspector, the
  toolbar and the keyboard follow the selected device: screenshots, recording, the web element picker and the View Inspector act on
  it. The Design Tools need the device shown alone. Choosing a device on the canvas in the
  sidebar brings it into view; choosing another one shows it alone.
- The selected device streams at up to 60 frames a second and the others at 30, each sized for
  how large it is drawn; leaving the canvas or removing a device stops its stream.

### One person per device

A Mac joined to a [fleet hub](fleet.md#one-person-per-device), or one started with `tether serve
--device-sessions` ([standalone](standalone.md#one-person-per-device)), keeps each device for one
person at a time. Without either, nothing here shows and every browser can use every device.

- **Each device says who has it**, in words, under its name in the sidebar: Free, Yours, In use by
  a named person, An agent is driving it, or Waiting for a named person with the minutes left.
  Opening a free device, running or not, makes it yours.
- **Someone else's device** shows who has it and since when instead of its picture. While it
  waits for its person, Take Over… asks first and then gives it to you; its person is told who
  took it and when as soon as they come back. A person who is still connected keeps their
  device.
- **A device an agent drives** shows its live picture with a line above it saying so; it takes no
  input from the page until you choose Take Control… and confirm, after which the agents' calls
  on it are refused until your session ends.
- **On a device someone else has**, an agent or a person, what acts on it is switched off with
  the reason at the top of the menu: in More Actions, in its row's context menu, and the keyboard
  shortcuts that act (Home, rotating, Open URL, the software keyboard). What only looks, such as
  Copy Screen, a screenshot or Reconnect, stays.
- **Your own device** has a line above it with End Session, which frees it at once; a simulator or
  emulator your session started is then shut down, and one that was already running keeps
  running.
- **Leaving** keeps the device for you for the grace period: closing the tab, reloading, a minute
  of sleep or a dropped network, and on the canvas each of its devices you leave alone, all only
  start the wait. Coming back within it, from any browser you joined with or from the device's
  own link (Open in New Window), resumes the session. When a session ended while you were away,
  the page says once why and when.
- **A busy Mac** gives no free device while it is over its load limit, and says why in the
  device's place; it starts one device at a time, so a device you start may first say "Another
  device is starting on this Mac; yours is next." ([When a Mac is full](fleet.md#when-a-mac-is-full)).
- **The Grid** draws only your own devices and those an agent drives, so opening it takes no
  free device; Focus opens one.
- Hosts and pages from before protocol version 10 do none of this: an older page is refused
  someone else's device with a sentence saying who has it.

### Creating and managing devices

The + menu makes a new iOS, iPadOS, watchOS, tvOS or visionOS simulator, or an Android emulator
when the Mac has an Android SDK with a system image, as the Mac's New Simulator sheet does, or
starts a simulator or emulator that is shut down.

A device's context menu follows the Mac's: Open in New Window (a second window of the page showing
that device), Reconnect, Stop Mirroring, Copy Identifier, Rename…, Edit…, Duplicate…, Wipe Data…,
Delete…, Shut Down…, Start and Cold Boot, plus Restart… and Erase All Content and Settings…, with
what does not apply to the device right now greyed out. Delete…, Wipe Data… and Erase All Content
and Settings… ask in the page, in the Mac's words, and not again on the Mac: a paired browser can
erase any simulator or Android emulator on the Mac, never a real device.

**Restart…** and **Erase All Content and Settings…** are also in the toolbar's **More Actions** for
the device in front. Both ask first. Restart closes everything running on the device and keeps its
apps and their data; an Android emulator starts from cold, not from its saved state. Erase removes
every app and all the data. The page says what is happening in place of the picture and comes back
to the same device by itself. A device that does not come back is reported with the reason, and one
that takes longer than the host waits is still followed when it arrives. Tether does the whole
restart or erase itself, so closing the page does not leave the device off. A real device has no
such items: Tether can neither restart nor erase one.

**Take Offline**, the airplane button in the toolbar (in **More Actions** on a phone-width window),
turns on an Android device's airplane mode, and **Bring Online** turns it off. The button shows what
the device itself reports, asked when the device is selected, when it has started and when you come
back to the page; a change made elsewhere in the meantime shows then. Airplane mode is the device's
own setting: it stays on after the page is closed and through a restart, so the button stays lit
until someone turns it off. A change that the device has not answered within 8 seconds is reported
as unchanged as far as Tether can tell, and the answer is shown when it comes. A real Android device
connected over Wi-Fi is left alone, since airplane mode would cut Tether off from it. On an iPhone
or iPad, simulated or real, the button does nothing and says why: a simulator uses the Mac's network
connection, and Apple offers nothing that switches a real one's. The Network tab's "offline"
condition is something else: it fails only the requests Tether's proxy is capturing.

### Debugging tools beside the mirror

Beside the mirror, the page has a panel of debugging tools. The panel uses the browser's paired
access, and each call shows in the activity list under the browser's name. Settings ▸ Remote ▸
Allow Debugging Tools in the Browser controls access to the panel.

- **Web views**: read-only WebKit inspection, with the page list, the console, the DOM's HTML,
  highlighting by CSS selector and picking an element by pointing at the mirror.
- **Apps**: installed apps with the Mac's scopes, launch and quit controls, Copy Bundle
  Identifier, and read-only views of an app's User Defaults (on a simulator) and data container
  (on a simulator or emulator, with downloads). Drop an `.ipa` or `.apk` on the mirror, or choose
  **Add Apps…**, to [install it](../Packages/TetherRemote/Web/README.md#installing-apps) once the
  person at the Mac allows it. **Uninstall…** in the menu of an app you installed removes it and
  its data, once the person at the Mac allows that too.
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
- **The Mac's Tailscale tailnet**: with Settings ▸ Remote ▸ Allow over Tailscale on, machines on
  the same tailnet open the page at `https://<name>.<tailnet>.ts.net:<port>/` (the Mac's MagicDNS
  name) or its `100.x.y.z` address, over HTTPS with the same certificate. This switch is separate
  from Allow on This Network: either one serves the page, and a connection from the tailnet is
  only accepted while this one is on and only when it arrives on the Mac's own tailnet address.
  Tether reads the MagicDNS name from the system, or from the `tailscale` command when the system
  has none, and adds it to the certificate; when the certificate is made again for a new name,
  Settings says so, and browsers that accepted the old one warn again.
- **An SSH forward**: `ssh -L 9000:localhost:<port> your-mac`, then `http://localhost:9000/` on
  the other machine.
- **A tunnel**: `tether remote browser --tunnel`, or `tether serve --tunnel` without the Mac app.
- **An HTTPS reverse proxy** on the Mac that forwards to `localhost:<port>`, such as Tailscale
  Serve, with its name added under Settings ▸ Remote ▸ Also Allow These Addresses. This is the
  way to a certificate browsers trust without a warning.
- **A development server**: [`Tools/tether-middleware`](../Tools/tether-middleware/README.md)
  mounts the page on one.

### On a Mac nobody sits at

`tether headless --remote-browser` or `tether serve` turns the page on for that run, and
`tether remote browser` (or an agent's `start_browser_pairing`) prints the link, an SSH forward
and a pairing code to hand to someone elsewhere. The person at the Mac approves each pairing
unless the run was started with `--allow start_browser_pairing`, and nothing of it is saved in
Settings.
