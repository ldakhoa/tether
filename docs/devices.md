# Devices: what works where

What Tether can do with each kind of device, cell by cell. The README has a
[shorter version of this table](../README.md#what-works-where); this one is the reference, and the
sections below it say how simulators, emulators and foldables are managed.
The table describes the Mac host. The [standalone Linux host](standalone.md#private-android-emulators)
offers private Android emulators with lifecycle, APK installation, launch, screenshots,
element inspection and input through the CLI and MCP. Its optional [paired page](standalone.md#pair-a-browser-on-linux)
streams Android over loopback and accepts touch input and APK uploads.
The iOS simulator column describes a Mac. Fleet's [experimental single-use iPhone
worker](fleet-disposable-workers.md#experimental-single-use-iphone-worker) offers agents
screenshots, elements, taps, swipes, text and basic app operations only.

| | iOS simulator | Real iPhone or iPad | Android emulator | Real Android device |
| --- | --- | --- | --- | --- |
| Mirror, screenshots | Yes | Yes (over USB, the Mac app can play the device's sound: [Real iPhones and iPads](#real-iphones-and-ipads)) | Yes (gRPC or 60 fps H.264, [Fleet browser control on Linux and WSL 2](fleet-device-control.md#open-an-android-emulator-in-the-dashboard)) | Yes (60 fps H.264 agent over ADB) |
| [Share from the Mac app with a fleet](fleet-macs.md#real-devices) | When joined | Opt in per USB device; Set Up Control… for input | When joined | Opt in per USB device; authorize USB debugging |
| Touch, keys, buttons, the screen as text | Yes | After Set Up Control… in the Mac app or standalone browser, or `tether control on` (below). The screen as text uses live accessibility when available or a signed runner | Yes (multi-touch, fingerprint sensor) | Yes (multi-touch) |
| [Unlock keypad](#unlocking-an-iphone-or-ipad) (Mac app, browser page, `tether serve`, `tether unlock`), and Remember Passcode with or without Touch ID | No | With control enabled; digits or letters, up to 128 characters | No | No |
| [Accessibility touch checks](flows.md#touch-checks) for element gestures | Yes, through the simulator display | No | Primary display on Android 8 or later with the Android helper | No |
| [Capture Flow in the browser](flows.md#capture-a-flow-in-the-browser) | Capture and replay | Capture only | Capture and replay | Capture only |
| [Flow keyboard action](flows.md#field-actions) | Visible action key on iPhone and iPad | No | Android 11+ with the helper; field replacement requires Android 13+ | No |
| On-screen keyboard bounds (`describe_ui` with `keyboard_only`) | iPhone and iPad | No | Android 11+ with the helper, main display only | No |
| [Capture a fleet agent's steps](flows.md#capture-a-fleet-agents-steps) | Capture and verify | No | Capture and verify | No |
| [Start QA from a build](fleet-device-control.md#start-qa-from-a-build) | iOS and iPadOS simulator builds | No | APKs | No |
| [Run a suite on a fleet](flows.md#run-on-a-fleet) | Yes, including simulator builds | No | Yes, including APKs | No |
| [Record silent fleet flow videos](run-videos.md#record-a-fleet-flow) | With `--share-video` | No | With `--share-video` | No |
| Slim Simulators (fewer background services; Settings, or `tether settings`) | iOS and iPadOS 18.5 or later; applies when the simulator next starts | No | Ignored | No |
| [Service tiers for a fleet run](flows.md#run-on-a-fleet) | iOS and iPadOS 18.5 or later; a change restarts the simulator | No | [Where the Mac offers them](fleet-sessions.md#service-tiers-of-android-emulators): bundled Google apps stay off | No |
| [MCP tap by intent](../Core/README.md#tap-routing) | Local matching and optional standalone Jev button selection across all apps (Mac or browser Settings → Agents → Jev) | Local matching with a UI tree | Local matching | Local matching |
| CLI from another machine | Via `tether tunnel` | Via `tether tunnel` | Via `tether tunnel` | Via `tether tunnel` |
| Apps and crash reports | Yes | Yes | Yes | Yes |
| [Named launch arguments](flows.md#actions) in flows and agent calls | `-key value` pairs | `-key value` pairs | Typed intent extras | Typed intent extras |
| Install an app file (Mac app, CLI and agents; browser page) | `.app` or `.ipa` built for the simulator; the page takes `.ipa` | Signed `.app` or `.ipa`; the page takes `.ipa` | `.apk` | `.apk` |
| [Clear one app's data](flows.md#clearing-one-app) with approval, keeping the app installed | Development app's private container only | No | Non-system app with its own UID, active user only | No |
| Logs | Yes | Not yet | Yes | Yes |
| Device settings, simulated location | Yes (volume is the simulator's own, on top of the Mac's; 0 mutes it) | Yes | Yes (appearance, text size, reduce motion, slow animations, contrast, colour filters, volume, location & routes, battery, network speed & latency, cellular state, incoming calls & SMS) | Yes (appearance, text size, reduce motion, slow animations, contrast, colour filters, volume) |
| Clipboard: copy and cut the selection (browser page, CLI and agents), read and set (CLI and agents; reading asks you) | iOS and iPadOS, not watchOS or visionOS; setting it only while the Mac does not sync pasteboards ([Copy and paste](remote.md#copy-and-paste)) | No: pasting types the text | Yes, over gRPC | No: pasting types the text |
| Sound in the browser page (off until the host turns it on) | iOS, iPadOS and watchOS, after macOS allows System Audio Recording; silent on the Mac while recorded ([Sound](remote.md#sound)) | No | Yes, over gRPC; one Tether started is never heard on the Mac | No |
| [Browser microphone](remote.md#browser-microphone) (opt-in) | Experimental on iOS and iPadOS with a dedicated virtual loopback | No | Yes, with gRPC `injectAudio` | No |
| Liquid Glass | Clear/Tinted or opacity, as reported by Xcode | Opacity, on supported versions of iOS and iPadOS | No | No |
| Network capture | [App Metrics](../Packages/TetherNetworkMetrics/README.md) or [automatic proxy](standalone.md#capture-network-traffic-without-the-app), including Safari and web views when the simulator allows its proxy to be set | You set the proxy, with [the password Tether shows](standalone.md#capture-network-traffic-without-the-app), and trust the certificate on the device; Tether lists the steps (a browser cannot start it) | Routed automatically | Routed automatically via `adb reverse` (a browser cannot start it) |
| Rotate | Yes | With CoreDevice orientation support or a signed runner | Yes | Yes (via `user_rotation`) |
| Rename, delete | Yes (Mac app, browser page and agents) | No | Yes, and wipe its data while shut down (Mac app, browser page and agents; agents must ask you before deleting or wiping) | No |
| Restart (browser page, CLI and agents) | Yes | No | Yes, from cold | No |
| [Shared cache](#shared-cache) warning and build (Mac app, browser page, CLI and agents; agents must ask you) | iOS, iPadOS, watchOS, tvOS and visionOS runtimes | No | No | No |
| Erase All Content and Settings (browser page, CLI and agents; agents must ask you) | Yes | No | Yes | No |
| Take offline with airplane mode (Mac app, browser page, CLI and agents) | No: a simulator uses the Mac's connection | No | Yes | Yes, when connected with USB |
| [Block new external connections](simulator-network.md) in a fleet browser session | iPhone and iPad simulators with the optional Mac filter | No | Use airplane mode | Use airplane mode over USB |
| [Offline steps in a flow](flows.md#testing-without-a-network) | iPhone and iPad simulators held through a fleet, with the optional Mac filter | No | Yes | No |
| Edit hardware settings, duplicate | Clone or erase while shut down | No | While shut down (Mac app, browser page and agents) | No |
| Snapshots | No | No | While running: list, save, load and delete (the browser page lists and saves only; agents must ask you before loading or deleting) | No |
| Foldables | iPhone Duo, with Xcode 27 or later | iPhone Duo: read-only Cover/Inner tracking | Book & flip foldables (dual-display & sub-region), posture presets, hinge angles when the AVD has a sensor, and 3D bend; WebGL2 in the browser for book foldables | Live posture & Cover/Inner tracking, 3D bend; WebGL2 in the browser for book foldables |
| Build & Run | Xcode projects, including [approved Fleet builds](fleet-cloud-ios.md) | Xcode projects | Android Gradle projects | Android Gradle projects |
| App actions | Push, rich permissions (TCC, notifications, location) & listing, status bar, keychain, CA debug overlays, memory warning, media import (except in the [Fleet sandbox](fleet-disposable-workers.md)), Unicode paste | No | Permissions & listing for one app, status bar (Demo Mode), memory warning, media import, Unicode paste | Permissions & listing for one app, status bar (Demo Mode), memory warning, media import, Unicode paste |
| Simulated camera and microphone | Separate front and rear files, Mac camera, placeholder, preview mirroring, movie recording and PCM WAV input for supported capture APIs | No | No | No |
| Enroll and simulate biometrics | Face ID or Touch ID on supported models | No | Fingerprint touch | No |
| Change time zone | New processes until reboot | No | Yes | Yes |
| Toggle radios | No | No | Wi-Fi, mobile data, Bluetooth and airplane mode where supported | Same, subject to shell permissions |
| Clear one app’s data | Developer-installed apps | No | Yes | Mac app, CLI and MCP |
| Manage contacts, clear photos, inspect delivered notifications | Yes, subject to runtime support | No | No | No |
| Split View | Supported iPads and iPhone Duo | With the necessary control and accessibility services | No | No |
| Web view tools and Web Inspector | Yes | No | No | No |
| View Inspector | Views and constraints of apps Tether relaunches for inspection, or that include LookinServer; accessibility elements of others; in the browser page, apps that include LookinServer and accessibility elements | Accessibility elements, once control is set up | Accessibility elements | Accessibility elements |
| An app's files | Yes | No | Debuggable apps | Debuggable apps |
| [Files of a held fleet device](fleet-files-and-ports.md) (opt-in on the Mac and in the agent) | Keep, push into apps, add as media, install | No | Keep, push into debuggable apps, add as media, install | No |
| [Ports of a held fleet device](fleet-files-and-ports.md#the-device_ports-tool) (opt-in on the Mac and in the agent) | Forward and reverse | No | Forward and reverse, and lead the web traffic of an emulator deleted with its hold through the agent's machine | No |
| [Your own `adb`, Gradle or Maestro on a held fleet device](fleet-files-and-ports.md#adb-on-a-held-emulator) (opt-in on the Mac and in the agent) | No | No | Emulators that are deleted after the hold | No |
| [Work inside a held fleet device](fleet-device-control.md#work-inside-the-held-device) (opt-in in the agent) | Apps, permissions, preferences, settings, events, logs and crash reports | No | The same, and commands in its shell (approved at the Mac) | No |
| Send and Get Clipboard (below) | Yes (Xcode may also sync the pasteboard with the Mac's) | Yes, with nothing installed | Yes | Yes, through Tether's ADB agent |

## New system and Xcode releases

Apple and Google release new systems every year, and Tether drives some of Apple's tools through
private interfaces that can change with them. Tether needs macOS 26 or later. The automated checks
build and test the app and the Swift packages with Xcode 27.2 on GitHub's `xcode-27` runners. The
live simulator tests run on its `macos-26` runners with their default Xcode. A newer Xcode or
system can work before any check covers it.

"Experimental" means that the part is built and may work, but is not exercised by the checks and
has not been confirmed on that hardware or version. Treat a failure there as a bug to report, not
as something that is meant to work.

To report a problem after an update, [open an issue](../CONTRIBUTING.md) with the device model and
its system version, your macOS and Xcode versions, the Tether version and the steps that led to it.
`tether-fleet doctor ios` shows what Xcode and `simctl` answer on the Mac.

## Device controls in the Mac app

- Pinch or rotate on the trackpad over a device that takes several fingers. With a mouse, hold
  Option and drag: one finger is under the pointer and the other mirrors it about the middle of the
  screen, and both are marked before you press. Hold Shift too to move the two fingers together.
- In **Accessibility → Elements**, check a state, scroll to an element, drag between two
  elements or set a horizontal slider. Use a label or `#identifier`. The Action menu also
  offers two-finger gestures, key sequences and Apple hardware keyboard layouts.
- In **Device Settings**, choose **Connectivity** for Android radios or **Time Zone** to
  change the device clock’s time zone. Connect a wireless Android device over USB before
  turning Wi-Fi off or airplane mode on.
- On an iOS simulator, **Device Settings → Biometrics** lets you enroll a supported sensor
  and send a matching or nonmatching scan when an app asks. **Simulator Data** in the same
  tab lets you manage contacts, import a vCard or clear the photo library.
- In **Apps**, open an app’s menu for **Clear App Data…** or **Delivered Notifications…**.
  Clearing a simulator app’s data leaves its Keychain items and shared app groups intact.
- In **App Actions → Camera and Microphone**, choose **Set Up…** beside **Input Files**.
  Choose separate camera files or a PCM WAV recording. See [supported capture APIs](../Packages/TetherSimulator/SimCamera/README.md).
- For **Split View**, open **Device Settings** on an iPad or on an unfolded iPhone Duo
  in landscape. Use **Status** to inspect the layout and **Arrange** to move an app.
  Some actions use English system menu labels. On physical devices, window identification
  may require an updated test runner.

The [browser page](remote.md) offers a subset of these controls. The
[CLI guide](cli.md#targeting-elements) includes examples and explains how to save and replay steps.

## The clipboard

A device's pasteboard is its own. While the mirror has the keyboard, Command-C, Command-X and
Command-V reach the device as keystrokes, so copy and paste work within the device as they do on it.
On a device Tether cannot type on, Command-C copies the screen as an image instead, as **Edit ▸ Copy
Screen** always does. **Edit ▸ Send Clipboard** (Option-Command-V) puts the text on the Mac's
clipboard on the device's pasteboard, without pasting it, and **Edit ▸ Get Clipboard**
(Option-Command-C) puts the text on the device's pasteboard on the Mac's clipboard. Only text moves.

| | How Tether reaches the pasteboard |
| --- | --- |
| iOS simulator | `devicectl device pasteboard copy` and `paste` |
| Real iPhone or iPad | The same, over CoreDevice's connection: no runner and no Set Up Control… |
| Android emulator | The emulator's gRPC `setClipboard` and `getClipboard` |
| Real Android device | Tether's ADB agent, as the shell user |

Agents use `paste_text` with `insert` false to write it and `get_pasteboard` to read it; the first
read asks you, since a real device's pasteboard may hold a password. From a shell,
`tether clipboard get`, `tether clipboard set <text>` and `tether clipboard send` (the Mac's
clipboard) do the same. The browser page has **Send Clipboard** and **Get Clipboard** in More
Actions, which use the browser's clipboard, and the clipboard of the computer it runs on.

## Real iPhones and iPads

A real iPhone or iPad must be paired with the Mac, have Developer Mode on and be unlocked.
To pair one, connect it with a cable, select it in the sidebar, choose **Pair** and tap Trust on it.
Controlling one (touch, typing, buttons, reading its screen as text) starts with Set Up Control….
Touches and hardware buttons (Home, lock, Siri, volume, the App Switcher) then go to the device's
own input service, over the connection CoreDevice keeps to it on USB or Wi-Fi, and nothing is
installed for them: each touch reaches the device while the finger is still down here, with up to
two fingers. When the device offers that service, setting up asks only for your consent and
checks that the service opens: no developer team, no Xcode and no Enable UI Automation.

On a device with live input, Tether checks for a separate accessibility service after you grant
control. When available, it reads the screen as text without installing a runner. If a read fails,
Tether can fall back to a configured UI-test runner. Floating iPad windows may need that fallback
when the device cannot report the window’s screen coordinates reliably.

The test runner is also needed to identify the foreground app and to type arbitrary text beyond
the selected hardware layout. To add it, choose a developer team in Control Settings. Tether builds
the runner with Xcode, signs it and installs it in the background. On a device without the live
input service, setup requires a team and starts the runner before it finishes.

Keys go to the input service first, with or without a runner, so modifiers are held as on the Mac
and shortcuts such as ⌘A reach whatever has focus. Normal typing uses the US layout and
the runner handles the remaining text. For explicit hardware input, match the device’s layout
with `tether type --layout` or **Accessibility → Elements → Type with Layout**.
The runner types only
into the app it takes for the one in front, so with the input service unreachable, a text field
may need a tap in the mirror first. The
runner plays a touch once the last finger lifts, as the whole gesture with its path and timing, so
a scroll keeps its speed and curve and flings when released fast, and a pinch moves both fingers;
it lands a moment after it ends in the window, and a second gesture plays after the first. When an
update of Tether changes the runner, it is built and installed again the next time it starts. The
inspector's Input row says which way input goes ("Live · CoreDevice HID", the runner, or both).
When the device's iOS offers CoreDevice's display stream, the mirror is that stream: HEVC video at
up to 60 frames a second, over USB or Wi-Fi, through the same connection CoreDevice keeps for the
input service. Tether asks for the sharper of two profiles the Mac and device can both handle:
full-colour 4:4:4 at 20–60 Mbit/s when the Mac decodes HEVC 4:4:4 in hardware, otherwise the
standard 4:2:0 profile at up to 6 Mbit/s. It prefers USB, moves to Wi-Fi when the cable goes and
back when it returns, keeping the window, the selected device and control throughout; screenshots
fill the moment between the two streams, and a recording goes on in the same movie. A lost packet
costs a short blemish: Tether asks the device for a fresh picture and never shows one built on a
missing frame. When the 4:4:4 profile keeps
losing packets or freezing, Tether drops to the standard profile and says why, and goes back to
4:4:4 later, at a moment when the screen is still. The inspector shows what was negotiated and
measured, for example "HEVC 4:4:4 · 60 fps · 28 Mbit/s · USB". The device sends a picture only when
its screen changes, so the frame rate follows what is on it: an app that draws 40 times a second is
mirrored at 40, and a still screen sends nothing. The stream stops when Tether quits,
even if it is killed. A device that refuses it while its camera or microphone is in use, or a stream
that fails, is tried again after a pause that grows each time, and the mirror falls back meanwhile. A
device streams its screen to one viewer at a time: while another one has it, such as Xcode's Device
Hub, Tether falls back too. Over Wi-Fi, or without camera access, that means screenshots, and Tether
tries again at least once a minute. Over USB with camera access it is the screen stream macOS offers,
where the mirror stays until the connection changes. When a locked device sends no picture, the
stream starts as soon as the device is unlocked.

A mirror keeps the device's screen on. **Stop Mirroring**, in the device's context menu, ends it,
and Tether remembers that for each real device: it stays stopped when the device connects again and
when Tether opens again, until you choose **Start Mirroring** or **Reconnect**.

Without the display stream, over USB the mirror is the live screen stream macOS offers for
connected iPhones and iPads, about 60 frames a second, which macOS puts behind camera access and
asks about once. Over Wi-Fi, or without that access, the mirror is a series of screenshots and much
slower. When only the device's name tells which of the screens macOS offers is its own, and another
connected device has the same name, Tether opens none of them: rename one of the devices.

When the macOS screen stream stops, or stands still for 5 seconds while a screenshot shows that the
screen has moved on, the mirror goes back to the display stream, or to screenshots where there is
none.

The macOS screen stream carries the device's sound, and Tether plays it through the Mac's audio
output while the device is open in a mirror window or on the canvas. Adjust the volume on the Mac.
Screenshots carry no sound, and neither does the display stream: a device mirrored that way plays
its own. To hear a device on USB from the Mac, choose **With Sound** under **Settings ▸ General ▸
Mirror over USB**: Tether then mirrors it from the macOS screen stream instead. The setting takes
effect at once. Without camera access, or when that stream stops or shows nothing for 8 seconds
although the device is on and unlocked, the display stream goes on without the sound. The sound is
not added to recordings or remote streams.

Opening the macOS screen stream takes the device off USB for a moment, and CoreDevice can go on over
Wi-Fi afterwards although the cable is still plugged in. If the inspector says Wi-Fi then, plug the
cable in again.

When the screen turns off, the Mac window and device canvas hide the last frame. **Wake** presses
Home. Once a fresh lock screen arrives you can tap and swipe it. If USB video pauses, Tether tries
screenshots instead. Audio playback is independent of the lock screen.

### Unlocking an iPhone or iPad

On a device with control set up and live keyboard and button support, choose **Unlock…** to press
Home and open a numeric keypad on the Mac, even if the mirror doesn't show the device's keypad.
This also removes digits left in the device's passcode field, for example by a click on the
mirror. Digits go out in the order you click them, and Tether checks that the device still
requires a passcode before it sends any. Manual entry never saves the passcode. The device decides
whether to unlock, and the keypad closes when it does. If the device doesn't accept keys or requires
the first unlock after a restart, unlock it on the device itself.

A passcode with digits can have any length: press the keypad's Return after one that isn't 4 or 6
digits long. For a passcode with letters or symbols, choose **Keyboard** and type it in the field.
Tether sends it in one piece, followed by Return. It types the characters of a US keyboard, up to 128
of them.

To remember a code, check **Remember Passcode** before typing. On the keypad, choose 4 or 6 digits,
or **Other** and press Return after the last digit. Tether empties the field on the device, sends
the code in one piece and saves it only after the device reports an unlock. If it stays locked,
check the code and enter it again. Tether never retries on its own. iOS reports lock state, so
Tether cannot distinguish a simultaneous Face ID unlock.

Leave **Require Touch ID** on to protect the copy with your fingerprint, then choose **Unlock with
Touch ID** to use it once. This requires Secure Enclave and enrolled Touch ID, and the Mac’s
Keychain stores an encrypted copy. If you change the enrolled fingerprints, forget the old copy
and save it again.

Turn **Require Touch ID** off, or use a Mac without Touch ID, to keep the copy in the Keychain
alone. **Unlock with Saved Passcode** then uses it with one click, so anyone using your unlocked
Mac can unlock the device.

Both need a team-signed Mac app; one you built without a team says so in the keypad. They are kept
apart from the passcodes in **Settings ▸ Automation**. Choose **Forget Passcode** in the keypad to
remove the copy, also to change between the two.

The same passcodes work outside the app's window:

- In a [paired browser](remote.md#mirror-and-control), **Unlock…** opens the same keypad. A
  passcode saved without Touch ID works in the browser where you entered it with **Remember
  Passcode** on. **Settings ▸ Remote ▸ Let Browsers Use Saved Passcodes** allows every paired browser.
- [`tether unlock`](cli.md#request-an-unlock) uses the saved passcode, or asks for one at a hidden
  prompt in your terminal.
- An agent calls `unlock_device`. It can use a saved passcode but never read one or send one of its
  own. With Touch ID, the prompt on the Mac names the agent. Without it, the Mac asks you each time,
  unless **Settings ▸ Automation** already lets agents use saved passcodes.
- With no saved passcode, an agent's request appears over the device in the Mac app and the browser
  page, with **Unlock…**, as with `request_user`. A remembered entry that unlocks the device
  finishes the request. After manual entry, choose **I’m Done**.

Only one keypad types on a device at a time. While somebody uses another one, yours says so, and
your next digit starts a new entry once they have paused for ten seconds.

A saved passcode is sent once. If Tether does not see it unlock the device, browsers, agents and
`tether unlock` do not send it again until you save it anew, forget it, use it successfully in the
app's keypad, or restart Tether.

Passcodes saved in **Settings ▸ Automation** are used when the keypad has none for the device.
Forgetting a passcode from a browser, an agent or `tether unlock --forget` removes both.

### When a device needs you

While an agent works, a device may ask for something only you can give: its passcode, Face ID, an
Apple Account password or a purchase. The Mac app and the browser page show it over the device, and
both can notify you while you look elsewhere. For a passcode you can type it there: Tether sends it
to the device once, and keeps it only if you tick **Remember passcode** and the device took it. The
next time one click enters it, also one you saved in the Unlock keypad. When
the prompt stays a while before it goes, someone may have cancelled it, so the passcode is not kept.
A prompt that goes away on the device goes away in Tether too. The passcode page of a locked device
is not such a prompt: the mirror has its **Unlock…** button for that.

Tether's own test runner can be the one that asks. When it starts on a device it was set up on, iOS
may show **Enter iPhone Passcode for “XCTest”** first, also while no agent works, and the runner
fails when nobody answers within about a minute. Tether shows that prompt like the others, where it
can read the screen without the runner. `tether unlock` and `unlock_device` answer it too, with the
saved passcode or one you type. To stop iOS asking, turn on **Settings ▸ Developer ▸ Enable UI
Automation** on the device.

The browser page notifies you after you choose **Notify Me**, for as long as the page is open.
Browsers allow that only over HTTPS or on `localhost`. Elsewhere the page's title counts the
requests.

### Real devices without the Mac app

Without the Mac app, `tether serve` lists, mirrors and controls real iPhones and iPads the same way
(see [Tether without the Mac app](standalone.md#real-iphones-and-ipads)). On the standalone page, open **Info** for that
device, choose **Set Up Control…** and approve in the host terminal. **Control Settings…** lets you
add a signed test runner or **Remove Control**. The commands `tether control on` and
`tether control off` work on the named device too. Camera access, for the macOS screen stream, belongs to the app the
host runs in, such as Terminal. `tether serve --no-real-devices` leaves real devices out, and a
standalone Mac joined to a [fleet hub](fleet-macs.md#real-devices) leaves them out unless `--real-devices`
is given. In the Mac app, use **Settings ▸ Remote ▸ Fleet ▸ Share…** for one USB device at a time.

When a device refuses input, the Mac app writes why to the system log (category `RemoteInput` for
the browser page and the iPhone app), and the browser page and the iPhone app show the reason once,
not once per touch.

## Real Android devices

A real Android device (phone, tablet, book foldable or flip foldable) works over USB or Wireless
Debugging once USB debugging is enabled and authorized. Tether connects to the local ADB server and
streams H.264 video decoded with VideoToolbox alongside binary multi-touch and keyboard injection.

## Managing simulators and emulators

Create, rename, boot, shut down and delete simulators and Android emulators without opening Xcode
or Android Studio, in the Mac app, from a row's context menu in the browser page, and for agents
(who must ask you before deleting).

A running or stopped simulator or emulator can be erased in one step, from the browser page, with
`tether erase` or by an agent: Tether shuts it down if it runs, erases it and starts it again, and
a stopped one stays stopped. `tether restart` turns a running one off and on again; an emulator
starts from cold, so nothing that was open comes back.


For a shut-down Apple simulator, choose **Duplicate…** on the Mac or in the browser
to copy the device, including its apps and data, under a new ID in the same device
set. Erasing content and settings keeps the original ID. Both interfaces ask you to confirm
an erase, and an agent must ask each time.

An emulator can also start with a cold boot, without the state it saved when it last stopped, have
its apps and data wiped once it is shut down (agents must ask you first; the browser page asks in
its own dialog), and show its AVD folder in Finder.

Tether reserves separate console, adb and gRPC ports while starting each emulator. By default,
the gRPC port starts at the console port plus 3000 (usually 8554 for the first emulator). Set
`TETHER_ANDROID_GRPC_PORT` on the Mac to choose a different first port, from 1024 to 65535.
If a port is busy, Tether tries the next one two numbers higher, up to 51 choices, without
wrapping past 65535. This only affects new launches; Tether uses the port and authentication
token a running emulator reports. To open a few ports only, set
[`android-grpc-port`](fleet-configuration.md#android-tools): Tether then uses that port and the 15 after
it in steps of two, or none. The same section names the adb to use and the emulators' DNS servers.

If the emulator closes its screen stream but keeps the gRPC connection open, Tether restarts
the stream automatically. It switches to inline frames immediately if shared memory is refused.
Repeated failures without a frame back off from half a second to four seconds. A still screen
doesn't trigger a restart. If the whole connection closes, reopen the device to reconnect.

While it is shut down, Edit… changes its name, memory, processor cores and boot option (quick or
cold) for its next start, and Duplicate… copies it with its apps and data under a new name and AVD
ID, in the Mac app, from the row's context menu in the browser page, and for agents without asking.

### Shared cache

A simulator runtime normally comes with a shared cache: one file holding the system libraries,
which every process of the simulator maps once. A runtime without one, for this version of macOS,
makes each process load its own copy, so its simulators use several times the memory and start
more slowly. Tether reads the runtime's folders (it never builds anything to find out) and, when
the cache is missing, shows a **Shared Cache: Missing** row on the Info tab of the Mac app and the
browser page, for a running simulator or a shut-down one. Its (i) button says what the cache is,
and **Build Cache…** asks first, then builds it with
`xcrun simctl runtime dyld_shared_cache update <runtime>`. That takes a few minutes and about
4 GB, once per runtime for this macOS version; a macOS update can mean building it again. While
a build runs, every Info tab of that runtime's simulators says **Building…**, whoever started it,
also after the browser page reloads. Tether watches the cache folders, so a cache built or
deleted in Terminal shows within seconds. Simulators that were running during the build show
**Restart Needed** until they restart.

**Restart as Slim Simulator** (or **Full Simulator**) on the Info tab is remembered, in the Mac
app and the browser page alike: the simulator starts that way from then on, whoever starts it.
An agent's `restart_device` with `slim` lasts one start and leaves that choice alone.

`tether devices` notes the simulators whose runtime has no cache, `tether sim-cache` lists every
runtime, and `tether sim-cache build "iOS 26.3"` (or a simulator's name) builds one. Agents see
the same in `list_devices` and must ask you before `build_shared_cache`. When Tether can't tell,
it says nothing. `xcrun simctl runtime dyld_shared_cache remove <runtime>` deletes a cache.

### Android emulator streaming

Set `TETHER_ANDROID_BACKEND` before starting the Mac host to choose how it connects to
emulators. This affects all clients of that host, not physical Android devices.

- `auto` (default): try gRPC first. If the emulator has no working control service, try
  Tether's H.264 agent over adb, then periodic screenshots.
- `grpc`: require the emulator's gRPC service. Use this when a test needs device sound,
  microphone input, snapshots or access to the emulator clipboard.
- `agent`: skip gRPC and require the bundled H.264 agent over adb. This is useful when the
  emulator's control service answers but its screen stream doesn't work. Tether copies its
  agent into the emulator and runs it as the Android shell user. Features that require gRPC
  are unavailable.

An explicit choice fails to open the session if the selected backend cannot start. To restore
automatic selection, unset the variable and restart the host.

## What the Device Settings tab adds for an Android emulator

Beside the settings every device has, the tab shows an Android emulator's battery (level, charger,
status, health), the speed and latency of its whole network link, and its cellular radio (data and
voice state, signal strength), and makes calls and text messages arrive on it. It also lists the snapshots
of a running emulator: save its state under a name, load a snapshot back or delete one, each after
you confirm it.

## The device canvas

In the Mac app's main window, Canvas in the toolbar (or View > Show Canvas, Shift–Command–C) puts
several devices side by side on one dotted surface. Each is a live mirror in its frame and takes
clicks, touches, typing and the device's own gestures where it stands. Device windows and the
compact window have no canvas.

- **Which devices.** The canvas keeps its own list. The first time it opens with nothing on it,
  it takes the devices that are running, up to four. The + button under the canvas, the View
  menu's Add Device to Canvas, and Add to Canvas in a sidebar row's context menu or the Device
  menu add more: a running device is added as it is, and a stopped simulator or emulator chosen
  from + is started and added. A device dragged from the sidebar onto the canvas is added where
  it is dropped. A device on the list that is not running shows Start. Remove from Canvas takes
  one off: it is in the same menus, and the small button beside the name of the selected device,
  or of the one under the pointer, does the same. A device that no longer exists drops off by
  itself.
- **Menus and keys.** A right-click on a device's name offers Open Alone, which leaves the canvas
  for that device, Start for a stopped simulator or emulator, and Remove from Canvas; a
  right-click on the empty space offers Add Device, Arrange Devices and Zoom to Fit. After a click
  on a name or on the empty space the canvas has the keyboard: Delete removes the selected device,
  the arrow keys select the one before or after it, and Return or Space gives the keyboard to the
  selected device. A click on a device itself also gives it the keyboard, and keys are then typed
  on it.
- **Layout.** Arrange (beside +, or View > Arrange Devices) puts the devices in one row at their
  relative physical sizes with even gaps. Drag a device's name to move it; drag the handle at the
  selected device's corner to resize it, keeping its proportions. Turning or folding a device
  keeps its centre and size. Positions and sizes are kept between launches.
- **Moving around.** Zoom and pan apply to the whole canvas. The zoom control and the View menu's
  zoom commands zoom it, Zoom to Fit shows every device, and Actual Size and Physical Size centre
  the selected one. Pinch or scroll with Command held to zoom about the pointer; scroll or drag the
  background to pan, or hold Option–Command and drag from anywhere. Over a device, scrolling,
  pinching, dragging with Option and the Digital Crown go to the device.
- **Selection.** Clicking a device selects it (and is a touch on it), and clicking the empty space
  selects nothing; dragging there pans and keeps the selection. Selecting a device on the canvas
  in the sidebar selects and reveals it there, and selecting one that is not on the canvas leaves
  the canvas. The keyboard, paste and copy,
  Capture Keyboard, Type Text, dropped files, the design overlays, the inspector, the bar under
  the canvas and the notices all belong to the selected device, which is drawn with an accent
  outline and name.
- **Cost.** Every device on the canvas is a live mirror, with the same cost as showing it in its
  own window: simulators share the frames they draw already, while Android devices and real
  iPhones and iPads decode their full-resolution video for each one. Panning only moves the
  mirrors; zooming redraws them at the new size. Tether cannot ask a device for a smaller stream,
  so several Android or real devices together use more processor time than one.

## iPhone Duo

- On supported physical devices, **Device → Open in Device Hub** opens Apple's live viewer
  in a separate Mac window. Connecting a cable does not launch it. Close that window to stop
  the viewer. No iPhone app or extension is needed. This does not change Tether's video source.
- The inner screen of a physical iPhone Duo arrives at three quarters of its size (1408×2002 for
  1878×2670 pixels), because the device scales it down for the stream; the cover display arrives at
  its own.
- Fold or unfold a physical Duo by hand. Tether follows the active built-in screen and reports
  Closed or Open, not the exact hinge angle. On USB the Mac app and standalone `tether serve`
  first request live HEVC video for that panel over the paired CoreDevice tunnel. This needs
  compatible Xcode components, not an open Device Hub window. Connecting the cable alone
  does not start a stream. Mirroring can temporarily interrupt camera or microphone use.
  Tether releases its stream when the last viewer leaves or the active panel changes.
  If live streaming is unavailable, Tether tries a matching Mac capture source, then driver
  JPEGs or per-display screenshots. Explicit screenshots still use the original PNG. A Duo keeps
  this per-panel stream; other devices use the display stream described under
  [Real iPhones and iPads](#real-iphones-and-ipads).
- An iPhone Duo simulator folds and unfolds from the bar under the mirror: Closed, Partially Open
  or Open, or any hinge angle with the slider that takes the buttons' place while Option is held.
- On a foldable with an adjustable hinge, **Device → Posture → Hinge Timeline…** plays
  2–32 angles over up to one minute. Start at 0 ms. A display switch can delay the next
  angle. In the browser, **Device Settings → Fold Sequence** offers presets.
- With its frame shown, a Duo is drawn with Xcode's own model of the device, read from the Xcode
  the simulators run from, and folds, unfolds and turns between its screens as in Device Hub, at
  one scale open or closed. Without that model, an open Duo is drawn bent at its hinge. The
  mirror shows whichever screen is lit, the cover or the inner one, the right way up.
- The simulator takes from a tenth of a second to about two seconds to draw on a screen it has
  just turned on, more the longer that screen was off. Until it does, the Mac window shows that
  screen dark, as Device Hub does. The browser page shows what the screen showed when it was last
  on instead, once Tether has seen that screen on since it began showing the simulator.
- Clicks, touches and the screen as text follow the screen that is lit, so a tap lands on the
  point drawn under the pointer on either half.
- Agents and scripts fold it too (`tether fold half-open`, or a hinge angle in degrees) and are
  told which screen is in use. Folding needs Xcode 27 or later.

In a fleet, enrolled real phones can be lent to agents and CI, which install signed builds there, run
flows and record them: see [Lab phones for agents and CI](fleet-lab-phones.md).
