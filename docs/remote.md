# Remote control: the companion app and the browser page

The devices Tether shows on the Mac can be mirrored and controlled from somewhere else: from an
iPhone or iPad with the companion app, or from any browser with nothing to install. Both pair with
the Mac first, and the person at the Mac decides who gets in.

## The companion app

A companion iPhone and iPad app (in [`iOS/`](../iOS)) mirrors and controls the Mac's devices over
the network. Pair with a code, a QR code or a link. It needs iOS or iPadOS 26.

Try the Demo, on the app's first screen, shows what it does without a Mac: a made-up Demo Mac
whose iPhone, iPad and Apple Watch simulators are listed like a real Mac's, boot and shut down,
and show a picture of the Lakeside sample app when opened. Nothing is paired or sent over the
network; Leave Demo in the Mac menu goes back to the first screen.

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

### Finding a Fleet device

In **Devices**, group by system version, form factor or Mac. Select a group heading to
collapse it. Favorites appear once, above the groups. Filter by version, status and form factor
independently of grouping. Select the star next to the filters for **Favorites only**. This
groups your favorites by the same setting as the full list. Use **Add filter** for system
and form factor and **Display options** for grouping. The address remembers these choices
and the search text. **Show hidden devices** stays local to this page. **Free** means
a Mac reports no holder or known load block for that device. Macs without session reporting don't claim
their devices are free. The Mac still checks availability when you open a device.

On a wide screen, opening a specific Fleet device starts with the device list hidden.
Use **Show Sidebar** to pick another device. **Open Mac** in Resources starts with the
list visible. The inspector keeps its own visibility setting.

Select **Search** beside your name or press **/** outside a text field
to find devices and sessions across the fleet. Team accounts can also find apps,
builds by version or label, and runs by branch, commit, app, author or run ID.
Choose a category to narrow the results. **Add filter** limits matches to names.
**Display options** changes the sort order and shows or hides details.
Use the arrow keys to select a result and Enter to open it. Escape clears the query.
Press Escape again to return to Devices.

Press **⌘K** (**Ctrl+K** on Windows or Linux) on the dashboard to switch pages, refresh
the fleet or clear device filters. Search by device, system or Mac across connected Macs,
even outside the current filters. **Open device** starts the usual pairing flow; a session
result shows its details instead. On Builds and Runs you can also search the current list.
Use the arrow keys and Enter to choose a result, or Escape to dismiss the menu.

Type `runs release/ios` in **⌘K** and choose **Search run history** to search across
all pages. Replace `release/ios` with part of a branch, commit, app name, author or run ID.
On **Runs**, click a branch or commit to start a new search. A short commit label searches
for the full recorded commit. Combine this search with the flow name, source, status,
failure cause and flaky filters. The address includes the search terms for sharing.
Open a run or a failure from its preview, then choose **Back to results** or press
**Escape** to return to that row. The tab remembers your filters and page. A shared
run link opens the report directly and leaves your search terms out.

Use **Any run cause** to filter by the overall result or **Any flow cause** to
find runs containing a particular kind of failure. For example, choose **Product
failures** and **Environment in flow** to find a run that failed a product check
and also had a setup problem. Flow name, flow cause and stability apply together.
The counts cover the whole run. Choose a count to open the first flow in that
group. Flaky recoveries appear separately and match the product flow filter.

**Live updates** checks the run list every five seconds when it shows a running job
and every 15 seconds otherwise, including when no runs match yet. If new runs arrive
while you’re reading further down the list or previewing a run, choose **Show updated
runs** to jump to the latest results. Turn off **Live updates** to hold the list in place.
You can still refresh it manually. Open reports continue to follow running jobs and
unfinished videos. Automatic checks pause while the tab is hidden.

On Devices, Sessions, Builds and Flow Runs, choose the magnifying glass in the filter bar
or press **⌘F** (**Ctrl+F** on Windows or Linux) to search the current list. Press **Escape**
in that field to clear the query. From the filter, **↓** jumps to the first available
result and **↑** to the last.
Use the arrows to move, **Home** or **End** to jump, **Enter** to open, or **Escape** to
return to the filter. Closed groups are skipped. Tab still reaches the other row actions.

From a build, choose **Test…** to see how many compatible devices you can open on each
Mac. A busy Mac can still let you resume your own session. When several Macs match,
choose **Browse devices on all Macs** to search by Mac, device or model, filter by
system version and show **Available only**. Turn that filter off to see why a device
is unavailable.

On a hub with **Start QA**, opening a build link lets you review the target first.
Choose **Start QA…** and check the Mac, device and build before confirming. A clean
start, when offered for a disposable simulator or emulator, clears the selected app’s
data after installation. Leave it unchecked to keep existing data. Approve installation
on the Mac. After installation, choose **Launch** to open the app. If the connection
drops, check the device and session before starting again.

The dashboard estimates form factor from the model and platform, not the display name.
Unrecognized devices appear under **Other**. An admin can choose **Edit Device Details**
on a device to override its form factor for the team, or select **Automatic** to reset it.
These labels don't change the device, command names or build compatibility.

Admins can expand **Runtimes and images** on a connected Mac to check which installed
runtimes and Android system images can create devices. The Mac checks once a minute.
If a platform offers device models but no compatible runtime, the list says where to
install one. Older Macs and Macs that cannot report a catalog omit this section.

### Joining a fleet

1. Ask the hub administrator to choose **Add computer** in the dashboard’s **Settings → Hub**, or to
   run `tether hub host add "Studio Mac"`, and to give you the `tether join` command privately. Its
   link works once, within an hour. Before copying it,
   turn off **Edit ▸ Automatically Sync Pasteboard** in Simulator so a member cannot paste
   [your Mac’s clipboard](fleet-sessions.md#simulators-and-the-macs-clipboard) in a shared simulator.
2. In the Mac app, open **Settings ▸ Remote** and turn on **Allow Remote Control**. An agent
   turning it on for this run does not count. You need neither **Allow on This Network** nor
   **Allow over Tailscale** for the hub.
3. Choose **Join Fleet…** and paste the command or its link in **Join Link**. Choose whether the
   fleet gets all simulators and emulators, also new ones, or only the ones you tick. Then choose
   **Join Fleet**. **Fleet Status** shows the name the hub gave this Mac or why the connection failed
   and whether Tether will retry.

With **Use a host token instead**, enter the hub’s origin (for example `https://fleet.example.com`, or
`http://127.0.0.1:48640` for a hub on this Mac) and the host token that is shown beside the command. It
is not a member invitation or an API token.

**Shared Devices** changes the choice later. A device you leave out is in no list of the fleet. While
only chosen ones are shared, nobody in the fleet can make or delete a simulator or an emulator on this
Mac, and an emulator you make again under the name of a deleted one has to be chosen again. Changing
the choice connects again and turns **Allow Fleet Agents** off.

**Join only a hub you trust.** Every member can pair a browser without asking you. Members see
the Mac’s load and the simulators and emulators you share. Real devices are private by default.
The browser permissions in Remote still apply: check the debugging tools, network capture (which can reveal credentials),
device sound and browser microphones before joining. [One person per device](fleet-sessions.md#one-person-per-device) applies
to these remote clients and local agents. Switching fleet access on or off disconnects remote
clients. While it’s on, even direct remote connections use the fleet’s device list and separate,
temporary pairings. Turning it off restores the usual paired devices. A member’s request for a
pairing code replaces a code the pairing sheet has shown for 20 seconds or more. While a member’s
code is open, the sheet says that a hub member is pairing a browser with this Mac instead of
showing a code, and shows one of your own once theirs is used, ends or has gone unused for 20
seconds; **Show a New Code** opens one at once, which stops theirs from working. **Open in
Browser** and agents also leave a member’s code opened in the last 20 seconds. After such a
refusal, members are told to try again for up to 20 seconds, so the next code is yours.

To [share a real device](fleet-macs.md#real-devices), connect it by USB, leave **Allow Fleet Agents**
off and choose **Share…** next to that device in **Fleet**. Check the hub and device before
confirming. Members can capture the whole screen, including notifications, and control the device
where supported. **Stop Sharing** ends access immediately. Unplugging, switching to Wi-Fi,
disconnecting from the hub or quitting also ends sharing. You must opt in again after reconnecting.

**Allow Fleet Agents** separately lets [agents with device control tokens](fleet-device-control.md#control-a-virtual-device-from-an-agent)
read virtual device screens, send input and request installs from the fleet library. Normal
install approval rules apply. Changing the switch reconnects the hub. It starts
off and turns off when you disable browser debugging tools, pause fleet access or quit.

Tether keeps the token and hub address together in the login Keychain and reconnects at launch
while **Allow Fleet Access** is on. A build signed ad hoc keeps them only in memory until it
quits. Turn off **Allow Fleet Access** to disconnect without forgetting the token. Turning off
**Allow Remote Control** also turns fleet access off. **Leave Fleet…** disconnects and removes
the saved token. To revoke it on the hub too, have the administrator remove the Mac with
`tether hub host remove "Studio Mac"`.

In the Mac app, new pairing codes expire after 60 minutes by default. Change this under
Settings ▸ Remote ▸ New Pairing Codes Expire After. Each code pairs one device or browser
and allows five attempts. With `tether serve`, the private link stays available for new
browsers until the server stops or five attempts fail.

A connection has ten seconds to say who it is. The Mac lets eight iPhones and iPads get that far
at once, two of them from one address, so that one machine on the network cannot keep the other
devices out by connecting and sending nothing. Browser pages are counted apart from devices,
eight at once: they all arrive through the page server on the Mac.

### Mirror and control

- On the [standalone page](standalone.md#real-iphones-and-ipads), select a connected iPhone or
  iPad and choose **Set Up Control…** in **Info** or the device menu. Approve in the terminal
  running `tether serve`. **Control Settings…** lets you add the optional test runner or choose
  **Remove Control**. These actions are available while someone can answer at the terminal.
  When using Tether.app, set up control in the Mac window.

- **Unlock…** on a real iPhone or iPad with control set up opens the same keypad as the
  [Mac app's mirror](devices.md#unlocking-an-iphone-or-ipad). Type the passcode,
  with **Keyboard** if it has letters, or check **Remember Passcode** to save it on the Mac, with or without Touch ID, once it has unlocked the device. Digits go to
  the device through the paired connection and are not kept. A saved passcode is used at the Mac
  and never sent to the page. The button is on the device's screen, only while the device is locked.
  - One saved with Touch ID asks for a fingerprint on the Mac's sensor, and the prompt names the
    browser that is asking.
  - One saved without Touch ID works in a browser once you have entered the right passcode there with
    **Remember Passcode** on, until the passcode is forgotten or changed, or the browser is no longer
    paired. Other browsers have to do the same. To allow every paired browser at once, turn on
    **Settings ▸ Remote ▸ Let Browsers Use Saved Passcodes** in the Mac app, or start `tether serve`
    with `--browser-saved-passcodes`.
  - **Ask Someone at the Mac** sends a request for that device to the person at the
    [Mac app](devices.md#unlocking-an-iphone-or-ipad) or the
    [standalone terminal](standalone.md#remembering-an-unlock-code). It is there while someone can answer.
  - Devices of a fleet, simulators and emulators have no keypad.
- When a device needs you, for its passcode in an app's prompt or before Tether's test runner may
  start, or because an agent says it is your turn, a card on the page says so and takes the passcode
  or your answer. **Notify Me** on the card, or **Settings ▸ General ▸ Notifications** on the page,
  lets the browser tell you while the page is hidden; browsers allow that only over HTTPS or on the
  Mac itself. Tether types a passcode from the card on a
  real iPhone or iPad with control set up and on an Android emulator, and can use a saved one under the
  same rules as the keypad. The Mac shows the same requests, and an answer on either side counts for
  both. Pages of a fleet or of a server that shares its devices out have no such card.
- A single device, a live grid of several devices, or a canvas of up to nine (below).
- Trackpad and mouse scrolling are forwarded, a trackpad pinch zooms, and scrolling up from the
  bottom edge goes Home. With a mouse, hold Option (Alt) and drag to pinch with two fingers either
  side of the centre of the screen. Hold Shift too to move the two fingers together.
- **Show Touches** draws your own taps and drags on the picture as marks that fade. It is on until
  turned off in Settings or More Actions.
- The buttons on the sides of the drawn iPhone, iPad or Android device work: volume, lock or power,
  and an iPhone's Ring/Silent switch, which mutes a simulator. On an iPhone or iPad simulator,
  holding the mouse on the lock button and letting go holds it on the device for as long (Siri, or
  the power-off sheet). A device shows only the buttons Tether can press: a real iPhone or iPad has
  no lock button here, and an Apple Watch no volume. The canvas draws no side buttons.
  In a single Fleet mirror, choose **More Actions ▸ Volume Up** or **Volume Down**.
  The menu stays open so you can click again or press Enter repeatedly. Escape returns
  focus to More Actions.
- Open the inspector (⌥⌘I) and choose **Info ▸ Session** to see the frame rate, latency,
  bitrate, keyboard destination (**Device** or **Page**) and decoder. **Idle** means the
  screen is still. A dash in **Latency** means the browser has no recent frame to measure.
  A **Stalled** warning appears above the device if Tether stops answering or frames arrive
  without being displayed, even when the inspector is closed.
  **H.264** (**Smooth** in Fleet) uses the browser's decoder. **H.264 SW** (**Standard**
  in Fleet) uses Tether's software decoder. The info button beside the decoder explains
  how the browser displays the picture and when it falls back to **JPEG**.
- Shake, Mute, Control Center, Notification Center and Spotlight for iPhone and iPad simulators;
  Quick Settings and the notification shade for Android emulators; Siri or Assistant.
- The Digital Crown of a watchOS simulator: scroll over its screen, or press ⌘↑ and ⌘↓.
- The Design Tools' Magnifier and an orientation picker.
- In the title bar, open **More Actions** (…) for **Open URL**, browser sound, microphone
  sharing and **Review Screen**. The menu follows the selected device, including in Canvas.
  Home, screenshot, recording and rotation stay below the picture.
- Use **Open URL** (More Actions or ⌃⌘U) for a custom scheme, a universal link or an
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
  types what it brought. If you switch devices, leave the page or lose keyboard control while
  waiting, the page drops the pending paste. Copy again after reconnecting.

| Device | Copy and cut to your computer | Paste |
| --- | --- | --- |
| Android emulator that Tether controls over gRPC | Yes, 32 KiB at most | Any text |
| iOS or iPadOS simulator | Yes | US keyboard text, plus up to 256 KiB of other text with sync off or [direct typing](#direct-unicode-typing) enabled |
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
so Tether does not write it. By default, text a US keyboard cannot type is refused. Turn the
setting off in Simulator, or with
`defaults write com.apple.iphonesimulator PasteboardAutomaticSync -bool false`, to paste it. Tether
reads the setting each time and never changes it. A Mac that serves several people should have it
off: with it on, what one person copies in a simulator reaches the Mac's clipboard and the other
simulators, and `tether serve --device-sessions` says so when it starts.

For text sent through the simulator pasteboard (up to 4 KiB), Tether checks twice whether the
focused field still shows its previous value. On iPhone and iPad simulators the same check applies
to 2–4,096 printable ASCII characters sent together as keystrokes, such as a code pasted from
the browser. Single keys, Tab and Return bypass the typing check.

If an accessibility read times out or returns an incomplete tree, Tether tries that read
once more. It never repeats the input automatically. If the field stays unchanged, Tether
warns you to check it before retrying.

The check needs a readable, named, nonsecure field. It skips uncertain
cases such as a focus change or replacing identical text. A change alone cannot confirm that
every character arrived.

Agents and the `tether` command can copy the selection too, and read and set a device's clipboard;
reading it asks you first ([The `tether` command](cli.md)).

#### Direct Unicode typing

On iOS and iPadOS 17 or later, the Mac operator can enable direct typing for trusted test apps.
Set `TETHER_SIMULATOR_TEXT_APPS=dev.example.one,dev.example.two` in the environment of the
Tether host before starting it. Use exact bundle IDs. System apps and wildcards are excluded.
Quit the test app and launch it through that host so it loads the bundled typing helper.
Repeat after restarting the host. Launching with View Inspector takes precedence and requires
a separate launch for direct typing.

With this setting, text outside the US layout goes directly to the focused UIKit text field
(including secure fields) or text view. UIKit checks the edit as a single insertion. This
doesn't simulate individual keys. Neither clipboard is used. Tether refuses this input in
other apps, web views, or when it cannot identify the foreground app or active field.
If delivery is uncertain, check the field before retrying. Tether never resends the text
automatically. US keyboard input and explicit clipboard actions are unchanged.

For direct typing with `clear`, the helper asks the app to replace the whole field in one
edit. This includes replacements where `auto` or `fill` selects direct typing. Tether checks
that the same app process is still in front. For automatic replacements the helper also
checks that the original field still has focus, including inside a web page. If the helper
predates that check, relaunch the app through Tether. If a populated field already has keyboard focus,
`fill` checks the field again and skips the tap that would collapse the selection.
A refusal does not trigger a separate Delete.
In a web view the helper must be able to verify the full selection before replacing a
nonempty field. Some inputs, including email fields, may not expose that selection.

Automatic typing and `fill` check the simulator's input route before clearing a field.
For text outside the US layout, Tether stops before Select All or Delete if pasteboard
sync prevents pasting or a direct typing policy excludes the app. The simulator sandbox
also blocks the direct typing helper, including for printable text in opted-in web views.
Use `typing: keys` for US keyboard input. A focus change or a later failure can still
interrupt an edit. Check the field before retrying.

Flutter and React Native text fields in the same trusted apps can also receive
Unicode directly. After 200 ms, the helper checks the original Flutter text
client or React Native field again. This gives the app time to apply a formatter
or restore a controlled value from JavaScript. A formatter
that removes the whole edit stops replay. If it keeps only some characters, the
change counts as input. Use a separate assertion when the exact value matters.
A focus change during this check can leave the edit unconfirmed even when
the app received it. A later reset can go undetected.

On Flutter 3.50.3 with semantics enabled and iOS 26.3, the accessibility tree
reported field identifiers and the secure trait on the password field, but
didn't report which field had focus. Flow Capture keeps typed values private
when it can't verify focus and a nonsecure field. Direct typing doesn't grant
permission to export those values.

With [React Native 0.85.3](../Scripts/fixtures/react-native/) on iOS 26.3, the
simulator reported focus and the value of the ordinary field. The password field
reported focus and its secure trait without returning the value.

For apps that embed trusted pages, set `TETHER_SIMULATOR_WEB_TEXT_APPS=dev.example.web`
and follow the same launch steps. This enables both native and WKWebView edits for those
bundle IDs. The setting covers every page the app loads. Only enable it if you trust
those pages to receive the text, including through page event handlers.

In these apps, direct typing also checks strings of two or more printable ASCII characters.
Single US keys and US keyboard sequences containing Tab or Return still use keyboard events.
Tap the field first. The helper targets the focused text area or text, password, search,
telephone, URL or email input in the top document. Frames, custom editors and
`contenteditable` are unsupported. A canceled edit, a focus change during insertion or
an unchanged field can stop replay. The helper checks shortly after insertion and cannot
detect a later reset by the page. Only a status leaves the helper.

### Sound

The page can play the sound of the device it shows: an app's sounds, web audio, system sounds. A
host sends none until whoever runs it turns it on, with **Let Browsers Hear Devices** in the Mac
app's Settings ▸ Remote or `tether serve --device-sound`. With it off, Tether records nothing and
macOS asks for no permission.

Choose **More Actions ▸ Turn Sound On** to hear the selected device in this browser.
The browser remembers your choice. To change the device's own volume, use the inspector.
If the page opens with sound enabled, playback waits for the first click or key press.
Choose **Sound Unavailable** for an explanation. Screen readers announce changes to playback.
Only the selected device plays, even when the page shows several. In a hidden tab the page
keeps listening without playing sound, so the Mac stays silent while you look at another tab.
On a host that keeps sessions, listening follows a device you already hold. Your sound
preference stays on when a session ends. Changing layouts or unlocking audio cannot reopen
the device.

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
anywhere but `localhost`, shows **Sound Unavailable**. The page plays each packet about
60 ms after it arrives, drops a packet that took much longer on its way than the others, and drops
what waits beyond 160 ms, so the sound catches up instead of drifting behind the picture. On the
host each browser has a queue of four packets that is sent only while the connection has little
waiting: when it is busy, sound is dropped first and a frame never waits behind it.

Recordings stay without sound, the iPhone app plays none, and agents and the `tether` command get
nothing new; `tether serve` says when it starts whether sound is on.

### Browser microphone

To test a voice feature, enable **Settings ▸ Remote ▸ Allow Browser Microphones** on the Mac or
start `tether serve --browser-microphone`. This is off by default and independent of the speaker.
Use HTTPS or localhost. Open one supported device, choose **More Actions ▸ Share Microphone
with Device** and allow microphone access in your browser. The app on the device needs its
own microphone permission. Any app on that device with access to its microphone can hear the input.

A microphone button appears beside the recording controls while you grant access. Click it to
cancel. It turns red when sharing starts. Click it to stop. Hiding the tab, closing or replacing the
mirror, changing device, losing control or disconnecting stops sharing. It never starts again on
its own. Only one browser can send to a device at a time, and on a fleet it must be the holder.
The canvas, grid, watch-only pages, physical devices and the iPhone companion do not offer it.

- **Android emulators** need the emulator's gRPC `injectAudio` service. Leave the emulator's
  host microphone off: another active input can prevent injection. Tether does not enable it.
- **iOS and iPadOS simulators (experimental)** need a dedicated, two-channel 48 kHz virtual
  loopback audio device on the Mac. Set **I/O ▸ Audio Input** in Simulator to that device, leave
  **Audio Output** elsewhere and launch the host with `TETHER_SIMULATOR_MICROPHONE_DEVICE` set to
  that simulator's UDID and `TETHER_SIMULATOR_MICROPHONE_UID` to the virtual device's Core Audio
  UID. Tether does not install a driver or change any audio route. It refuses physical devices,
  aggregate devices and the Mac's default routes. Do not route other apps or simulators to this
  loopback: other clients of the same virtual input could hear the audio too.

The page sends mono 48 kHz, signed 16-bit PCM in 20 ms packets over the encrypted connection
(about 0.8 Mbit/s upstream). It drops late audio rather than waiting for a backlog. Tether does not
save the samples in recordings, flow steps or logs. A browser and host need protocol 12 or later.

### The canvas

**Compare Devices** on the directly paired canvas runs a short YAML flow on two chosen
iPhone simulators or Android emulators. Add the pair, get control of both, then start the
stopped devices. If only one boot fails, start that device again. Selection includes
the host’s registration even before a device starts. If the host cannot verify it, start
the device on the canvas and choose it again. A replacement with the same ID requires a
new selection before either device can receive input. Paste the
[Lakeside example](../Tools/LakesideDemo/checkout.yaml) from the listing screen, or use
up to 100 `tap`, `visible` and `absent` steps with an `id` or `label`. The host checks
every step for both selections before input. The results show the first difference and
each step's duration. **Inspect** reveals the device on the canvas. After a failed check,
put just that device back on the starting screen and confirm the reset to run it again.
Each result shows the exact device ID. Closing a running comparison stops it. Losing
control stops that device’s attempt. A disconnect never replays input. The open page
keeps both results, including a completed sibling, while it reconnects to the same host.
Regain control of the original device and confirm its reset again before a single retry.
A replacement with the same ID cannot take the retry. Reloading the page clears the results.
For the full YAML grammar, private failure files
or JUnit output, use [the command line](flows.md).

The Several Devices button in the title bar lays several devices side by side on one dotted
surface, each live and controlled where it stands; a second click goes back to one device. Its
context menu chooses between the canvas, which is what the button shows until you choose, and the
Grid of equal tiles, and the browser remembers the choice. The browser also remembers whether the
canvas shows, which devices are on it and where, separately for each Mac it pairs with.

- The first time you open the canvas, it shows up to four running devices. On a Mac that keeps
  [one person per device](#one-person-per-device), the canvas and Grid wait for the session list
  and preview only your devices and those an agent drives. If all are free, the canvas starts
  empty. Restoring a saved layout, switching views or reconnecting leaves free devices free.
  Choose **Open** on an existing tile, **Add to Canvas** or **Focus** in the Grid to open one.
  Automatic previews on a Mac that keeps sessions need protocol 15 on both ends. With an older
  Mac, choose devices individually or update the Mac and reload Web Remote.
- The + button beside the toolbar adds a running device or starts a stopped simulator or emulator
  and adds it. Open the context menu on a device's name or sidebar row to add it to the canvas
  or remove it. Use the context menu on the empty space to add a device, arrange the devices
  or zoom to fit. Drag a sidebar row onto the canvas to place the device where you drop it.
  Delete removes the selected device, unless
  the device has the keyboard (after a click on the device itself, or with Capture Keyboard on); a
  click on its name or on the empty space takes the keyboard back. A device on the canvas that is
  not running shows a Start button in its place.
- The canvas holds nine devices. Each stream needs a capture and an encoder on the Mac and a
  decoder in the browser. The page sets this limit. Neither the Mac app nor `tether serve`
  limits the number of streams one browser runs.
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
- Each canvas device streams at up to 60 frames a second, sized for how large it is drawn.
  Selecting another device keeps the streams running. Leaving the canvas or removing a device
  stops its stream. Several moving screens can use more bandwidth and encoding capacity.
- A device that has been out of view for ten seconds, or in a hidden tab, stops streaming until it
  comes back. It keeps its last picture meanwhile, and nothing else changes: you still hold it.
  The Grid does the same. The selected device goes on while the page shows, and so does one with a
  recording, a flow, a shared microphone or a touch in progress.
- The host handles browser input in order on each device. A slow fold or screenshot on
  one device no longer holds up touches or keystrokes on the other devices. The host can
  process input for up to nine devices at once per browser connection.

### One person per device

A Mac joined to a [fleet hub](fleet-sessions.md#one-person-per-device), or one started with `tether serve
--device-sessions` ([standalone](standalone.md#one-person-per-device)), keeps each device for one
person at a time. Without either, nothing here shows and every browser can use every device, also
while an agent works on it. An agent's tap on a label or ref then finds its element again just before
the touch. Its tap at bare coordinates is refused if you used the device, from the Mac app or a paired
page, after the agent last read the screen: what was there may be something else now. A touch already
sent cannot be called back, and Tether does not see touches in Simulator.app or on a real device's
own screen. Clicks in `tether watch` go by the picture shown there, and are not refused for something
you did elsewhere before it. They are not counted as your use, since `tether watch` connects as an
agent does.

- **Each device says who has it**, in words, under its name in the sidebar: Free, Yours, In use by
  a named person, An agent is driving it, or Waiting for a named person with the minutes left.
  Opening a free device, running or not, makes it yours. The browser remembers the selected
  row when you reload. If that device is free, choose **Open** to start a session. If the
  device disappears, the page waits for your choice instead of opening a different one.
- **Someone else's device** shows who has it and since when instead of its picture. While it
  waits for its person, Take Over… asks first and then gives it to you; its person is told who
  took it and when as soon as they come back. A person who is still connected keeps their
  device.
- **A device an agent drives** shows its live picture with a line above it saying so; it takes no
  input from the page until you choose Take Control… and confirm, after which the agents' calls
  on it are refused until your session ends. The browser discards keys, taps and scrolls made
  while watching. After confirmation, repeat only the input you still intend to send.
- **When a session ends**, however it ends (you end it, someone takes the device over, its time
  runs out or your access is removed), what it started on the device ends with it before anyone
  else gets the device. Its live pictures stop. Calls, flow steps, app installs and media imports
  still waiting never run. A recording it started on the Mac stops if it still runs, and the movie
  stays on the Mac, offered to no one. A network capture it started stops if it still runs, and
  the device's network settings are put back. One that already stopped another way (at the Mac,
  by an agent, or with the device) needs nothing, and one someone else started since goes on. A
  call that has reached the device can still finish. The Mac waits for its time limit plus
  ten seconds before starting cleanup if the call is still running. It retries each failed
  stop after 30 seconds, doubling the delay up to ten minutes. It waits for a stop still in
  progress before trying again. The device becomes available when all the calls have returned
  and cleanup has succeeded. Other devices remain available.
- **Captured requests** are read per session: in a session, the Network tab, its details, bodies
  and Export HAR… show only the requests that started after the session began and the cleanup
  after the last one was done, also from a capture started at the Mac, so nobody reads what the
  person before them did. The person at the Mac and agents see every request.
- **Ending a session or taking a device over** answers at once when nothing needs cleaning up,
  and otherwise after at most ten seconds; the page stays responsive meanwhile. Asking again
  after that wait gives you the device once it is free.
- **Reloading or closing the page** stops waiting for its calls but does not cancel them: a call
  under way finishes on the device. Only the end of the session withdraws it.
- **Watching an agent**: the picture stays while the agent lets the device go and nobody else
  takes it, and ends as soon as someone else holds the device.
- **Saving a review** on this Mac from a browser requires protocol 16 or later.
  Update the Mac and reload Web Remote together. If a guest is replaced, the page
  discards its unfinished review even when the replacement uses the same ID.
  Confirm the selected device and start a new review. Saved history stays available.
  A pending request for the retired guest cannot be answered on its replacement.
- **Take Control** and **Take Over** need protocol 14 or later on both ends.
  The Mac checks the exact agent session or the current period of absence.
  If the holder changes or returns, review the new state before confirming again.
  Older peers can still list sessions. Update the Mac and reload Web Remote to
  take control. The separate administrator transfer in Fleet uses session IDs.
- **On a device someone else has**, an agent or a person, what acts on it is switched off with
  the reason at the top of the menu: in More Actions, in its row's context menu, and the keyboard
  shortcuts that act (Home, rotating, Open URL, the software keyboard). Inspector tools that
  query the device wait until you have control. You can still watch an agent's picture.
- **Your own device** has a line above it with End Session. This ends your hold immediately.
  The next person can use the device once cleanup and any shutdown finish. A simulator or
  emulator your session started shuts down. One that was already running stays on.
  The page says the session ended and offers Use Again. It does not take the
  device again by itself, not even after someone else has used it and freed it. The same holds
  for a session the Mac or the hub ended while you were connected (the page says why and offers
  Try Again), and when the network drops and comes back, or the hub restarts, in between: the
  tab says what it said before. Switching layouts or changing the video codec also leaves that
  picture stopped. When a connection returns, the canvas and Grid check the current sessions
  before resuming a preview. A frozen review belongs to the session where you started it.
  Save notes before ending the session. If it ends in another tab, start a new review on the
  current screen.
- **Leaving** keeps the device for you for the grace period: closing the tab, reloading, a minute
  of sleep or a dropped network, and on the canvas each of its devices you leave alone, all only
  start the wait. Coming back within it, from any browser you joined with or from the device's
  own link (Open in New Window), resumes the session. When a session ended while you were away,
  the page says once why and when.
- **Sessions** in Fleet lists connected and interrupted sessions on reporting Macs, including
  the holder, start time and time left to reconnect. Your interrupted sessions appear first.
  **Waiting for you** in the workspace sidebar shows your earliest disconnect deadline.
  On small screens it appears below the navigation. Open it to see just your interrupted
  sessions, soonest expiry first. Devices and Builds also show the countdown, installed build
  and session link. Choose **Resume** before time runs out, or **End…** and confirm
  to release the device. If the countdown expires, wait for the Mac's next report.
  Filter by holder, Mac, device, system or connection state. After a successful Fleet build
  install, **Installed** links to the review. Search by app, bundle ID, version or build number
  in Sessions or the command menu. On Macs that report a session ID, search for
  **Resume** in the command menu to return directly to your interrupted session.
  Resume restores the review without reinstalling the app.
  The hub checks the package digest and build ID against the downloaded artifact. This shows
  the last matching browser install in that session, not the foreground app. A different
  browser install, a takeover or deletion of the build clears the link.
  Open a session name to see details. Use **J** and **K** or the arrow buttons to browse
  sessions in the current results or **Waiting for you**. Browsing skips expired sessions
  and Macs without individual session IDs. It leaves device control unchanged. Press **Esc**
  to return to the list.
  You can bookmark the detail link. On Macs reporting individual session IDs, **Copy session link** shares
  that exact session with teammates. Opening a bookmark for your own active session or
  selecting **Resume** reconnects you, pairing the browser if needed. Teammates see the
  details, not your controls. A link does not grant access to Fleet.
  With protocol 13 or later on the Mac and browser, the single-device view keeps the
  session in its address. Reloading asks the Mac to verify your membership and the exact
  device and session before showing it. An expired or replaced session cannot start a
  new one. Older Macs without session IDs only support manual device selection.
  A Fleet device link opens the single-device view without changing your saved canvas.
  If the Mac no longer lists that device, Web Remote shows **Device Unavailable**.
  Wait for it to return, open Sessions or choose a different device yourself.
  **End…** disconnects your browsers from the device. On Macs reporting individual session
  IDs, admins can also end another fleet member's connected or waiting session. The Mac
  checks the session ID again, notifies connected browsers, and shuts down only devices
  started by that session. This does not apply to agents or local pairings.
  Admins can use **Review takeover…**
  to open an agent's or absent member's device and confirm there. This shortcut doesn't
  change who may take control on the Mac. For a connected fleet member on an updated Mac,
  an admin can choose **Take over…** in Sessions. After confirmation, the Mac notifies the
  previous holder, disconnects their browsers from that device and reserves a new session for
  the admin without a restart. If opening the device fails, resume it before the disconnect
  grace period ends. The previous session link no longer works.
- **Settings → Defaults → Disconnected sessions** lets admins reserve a device for a
  disconnected member for 10–86,400 seconds. Updated Macs apply the change to new waits
  without restarting. Existing deadlines stay fixed. Older Macs, local pairings and agent
  inactivity use the hub's `--session-grace`. **Use hub default** removes the override.
- **A busy Mac** gives no free device while it is over its load limit, and says why in the
  device's place; it starts one device at a time, so a device you start may first say "Another
  device is starting on this Mac; yours is next." ([When a Mac is full](fleet-sessions.md#when-a-mac-is-full)).
- **The Grid** draws only your own devices and those an agent drives, so opening it takes no
  free device; Focus opens one.
- Hosts and pages from before protocol version 10 do none of this: an older page is refused
  someone else's device with a sentence saying who has it.

### Creating and managing devices

In **Fleet → Devices**, **Refresh Devices** reads the hub's latest reports. To check for
devices created outside Fleet or newly installed runtimes and Android system images,
administrators can choose **Rescan** on a connected Mac's card or search for “Rescan” and
the Mac's name in **Jump to**. This requires a hub and Mac that support rescanning.
The Mac checks its backends without pairing, booting a device or taking a session.
“Rescan requested” means the hub queued the request, not that every backend responded.
The list updates as changes arrive. If a device backend fails, its previous list can remain
visible. Each Mac accepts one request every 15 seconds.

In **Fleet → Devices**, an administrator can choose **New device…**, select a connected Mac
and choose from its installed runtimes or Android system images. To permanently delete a free
virtual device and its data, choose **… → Delete from Mac…** and confirm the device's original
name. Opening the dialog does not claim the device. If another person or an agent takes it,
deletion is refused. The dashboard updates without restarting the Mac's connection.

These actions require a current hub and Mac, device sessions and browser tools enabled on the
Mac. The Mac checks administrator membership for creation, duplication and deletion by fleet
members, including calls from the browser page. Shared invitations confer no administrator
rights. Direct pairings outside Fleet still have the permissions described below.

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
back to the page. If an offline device reports that airplane mode is off or Wi-Fi is back on,
the page warns you to recheck tests that needed it offline. This is not continuous monitoring.
**Retry Network Check** after a failed read only checks the setting; it never changes it. On
a Mac that keeps sessions, only the active holder can use this control. Switching devices or
losing the session stops follow-up checks, not a change already sent. Leaving a session doesn't
turn airplane mode off. On the next managed emulator start, restart or flow replay, the Mac
checks for airplane mode, turns it off if permitted and verifies the result. Opening an already
running emulator doesn't change it. Without device sessions, and on physical Android devices,
airplane mode stays on through a restart until someone turns it off. A change that the device
has not answered within 8 seconds is reported
as unchanged as far as Tether can tell, and the answer is shown when it comes. A real Android device
connected over Wi-Fi is left alone, since airplane mode would cut Tether off from it.

In a fleet session on an iPhone or iPad simulator, the same button can ask the optional
[Tether Network filter](simulator-network.md) to block **new external connections**. It requires
permission on the Mac and a live mirror held by you. Existing connections can still work. While
the page is visible it rechecks a reported block every four seconds and warns if it ends or can
no longer be confirmed. Ending the session or replaying a flow in the browser releases its filter. Real Apple devices and Apple
Watch simulators have no such switch. The Network tab's "offline" condition is separate: it
fails only the requests Tether's proxy is capturing.

A paired browser can clone a stopped Apple simulator, including its apps and data.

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
  **Clear App Data…** resets one app on a simulator or emulator and keeps it installed.
  Someone at the Mac must approve each reset. You can also inspect and clear delivered
  notifications for a simulator app.
- **App actions**: simulator permissions for the app in front, the camera's placeholder and
  mirroring, and Core Animation debug overlays.
- **Reports**: recent logs, and crash, hang and diagnostic reports to filter, read as summaries or
  originals, and save. In **Logs**, **Process** starts on the build's main process when known.
  Choose **All Processes** for the device log, or **Other Process…** to enter an exact process
  name. Turn off **Follow** to stop refreshing while you read.

  While you hold a Fleet device, **Follow** watches the build's main process while the
  page is visible, even with Reports closed. With a live mirror and a Mac that offers
  **Follow App Logs**, the page reads recent history and the Mac streams new lines from
  the simulator or emulator. The Mac batches lines for delivery, keeping at most 500 lines
  and about 64 KB between reads. It stops the watch when you pause, hide the page or lose
  access, and expires abandoned watches after eight idle seconds. Reading logs must already
  be allowed without approval. A watch cannot claim a device.

  When the build identifies its app and the Mac also allows **List Apps** without approval,
  the Mac checks for its process about once a second. **App running** marks an app already
  open at the first check. **App started** and **App exited** mark changes, even if the app
  writes nothing. A replacement PID produces both an exit and a start. The times are when
  the Mac observed each change, not exact launch or crash times. A run between checks can
  be missed. An exit alone doesn't tell you whether the app crashed. If the Mac is busy,
  Follow retries after three seconds. A refusal clears the log and stops the watch.

  Older Macs and devices whose log stream ends use three-second snapshots, which can miss
  short runs. Other processes and direct connections only refresh in the Logs panel. Each
  change of process ID (PID) in the visible build logs gets a heading. This can show a
  relaunch from the home screen, but isn't proof that the previous process exited. Android
  uses the process list and available process start and death events from the system server.
  Lines without an identifiable process are left out of process-specific results.

  With structured logs, the page keeps recent lines from PIDs no longer in the Mac's reply
  in memory, within the selected window and up to 500 lines. Changing the process, level,
  time window or hold, installing an app, disconnecting or losing access resets that history.
  The Mac can still return earlier lines within the requested window.

  For the Fleet build process, **Show framework lines** reveals matching debug and info lines
  from known Apple subsystems and Android tags. Notices, warnings and errors stay visible at
  the selected level. Filtering happens in the browser so you can reveal lines while paused
  without reloading or changing what agents receive. The Mac's log size limit still applies.
  Older Macs without structured logs show all matching lines.
- **Settings**: the device's appearance, accessibility options, sound and simulated location
  (preset places, coordinates or a GPX route played at the route editor's walking, cycling,
  driving or typed speed), with controls for the options that device supports. The page also
  offers biometric events, Android radios, time zones, Split View, keyboard layouts, key sequences, two-finger gestures and fold
  sequences. Radio and time zone changes from the browser are limited to virtual devices.
- **Accessibility**: the audit of the screen and the walk through it in VoiceOver's order, as in
  the Mac app's Accessibility tab. Choose **Elements** to check a state, scroll to a target,
  drag between elements or set a slider. Enter the label or a `#identifier` and an optional role.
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
  Body… and Export HAR…, which the page builds and the browser saves. Under Settings ▸ Remote,
  turn on **Allow Network Capture in the Browser** as well as browser debugging tools. Turning
  off either setting or stopping Remote ends captures started by browsers. A capture started
  on the Mac keeps running.

  When the last tab of the paired browser closes, the Mac waits one minute for it to reconnect
  before stopping its capture. If this fails, the Mac retries after one second and doubles the
  delay up to one minute, even if another paired browser keeps the session open. Ending a
  managed session starts cleanup immediately and takes over any retries for that session.

  On a direct connection, the Mac also retries a failed network reset after you click Stop
  or a capture fails to start, even while the tab stays open. A retry leaves a newer capture
  alone. If the Mac refuses the change before it reaches the proxy, there is nothing to reset.

  Captured traffic can include credentials. The page served by `tether serve` offers capture
  only when you start it with `--browser-network-capture`. The CLI and agents can use capture
  independently of that option.

### Recording a test

On team hubs that offer it, turn on **Settings ▸ Profile ▸ Manual QA ▸ Automatic capture** to
record eligible actions as you work in a device session you control. This setting is
off by default. Use **Pause** to stop recording or **Review…** to choose a range
and save a flow. A draft stays in the current tab for up to 30 seconds during a
disconnect. Recording stops while disconnected. The tab can recover the draft only
if you regain control of the same session. Save the flow before leaving the page
or turning off automatic capture.

On a live device you control, choose **More Actions ▸ Capture Flow…**. Review the actions,
add checks and save a YAML file for the CLI. Optional [step pictures](flows.md#step-pictures)
stay in the tab and let Match pause before acting on a different screen. On simulators and emulators, **Match…** and
**Verify…** can replay it with browser tools enabled. They send real input and, in managed sessions,
bring the device out of offline mode first. With **Launch first** on a managed iPhone or iPad
simulator, replay also resets the last keyboard selection for newly launched apps.
See [Capture a flow](flows.md#capture-a-flow-in-the-browser) for private inputs, position steps
and what to check before replaying.


Use the Mac app or CLI to choose local media and contact files, manage simulator contacts or
clear a photo library. The browser cannot open these files by path on the Mac.

### Screenshots, recordings and settings

The page's screenshots can include the device frame. When connected directly to a Mac, a
recording is saved on that Mac and downloaded by the browser that made it, and, with [one person
per device](#one-person-per-device), only in the session that made it. No other files on the Mac
are reachable that way.

For recording and network capture, the page sends the exact device ID from the Mac.
The Mac rejects a display name or an ID with different casing or extra spaces so it
can match each recording or capture to the device that started it.

On a fleet, the browser records the device picture without sound. Use the recording control or
⇧⌘Y to start and stop. On iPhone, iPad and Android the page requests the screen's own resolution
even in a small window, subject to [stream limits](#browsers-and-the-stream). The visible device
frame adds pixels around the screen. The browser scales down large pictures to fit the encoder
budget and a maximum of 4,096 pixels on the longer side. A foldable in 3D records the rendered
view instead. Wait for the timer before starting your test. You can cancel during setup. The original
frame size stays fixed if you rotate or fold the device. The browser stops and saves when
the encoded video reaches the [hub's recording limit](fleet-configuration.md), 512 MiB by
default. The last frames can push the file over that size. Start another recording to continue.

The browser saves an MP4 or WebM depending on its encoder. When you open a build for testing, the
browser also shares the recording with the team for 72 hours. Keep the page open until saving
finishes. A failed upload doesn't prevent a local download. Stop before leaving the session:
losing access to the device discards an unfinished capture. Choose **Build Review → Recordings**
to download a shared recording, or **Comments** to leave a note or image for the team without
leaving the device. See [Builds and reviews](fleet-builds.md#builds-and-reviews).

The page has a Settings window of its own (More Actions ▸ Settings…, or ⌘,) with panes like the
Mac app's: the device frame, touches and stream codec, its appearance and colour theme (the Mac
app's built-in themes), and the frame around screenshots. They are kept in the browser.

### Browsers and the stream

In **Settings ▸ General ▸ Stream Codec**, **Auto** prefers H.264 with WebCodecs. If the browser
has no video decoder or cannot play the stream, Tether loads a software H.264 decoder in a web
worker. This can use more CPU on the viewing computer. If neither decoder works, or the host
cannot encode H.264, Auto tries MJPEG, which typically uses more bandwidth. **H.264** allows
either H.264 decoder but never switches to MJPEG. **MJPEG** skips both. The stream stays
encrypted in all three modes.

The mirror normally adapts to its displayed size, requesting no more than 3,200 pixels on the
longer side (576 in the Grid). Fleet recordings can request more on iPhone, iPad and Android.
The mirror resumes adapting to the window when you stop or cancel.
The encoder never enlarges a smaller screen. A fleet hub can suggest a
[lower limit for the connection](fleet-sessions.md#live-picture-quality).

In a live Fleet session, three consecutive seconds of delayed frames, slow decoding or
decoder backlog can lower the requested frame rate to 24 and then 15 fps. If the problem
continues, the browser reduces resolution in two steps. Each ten seconds of consistently
smooth video lets it try one step back toward the original settings. These adjustments
respect the configured limits. A change waits while you touch the device or a flow uses it.
If the host refuses a change, the current stream stays live.

The browser pauses these adjustments while recording, in a hidden tab, in 3D or while
showing a foldable posture. Grid previews and direct connections skip these adjustments.

To tune browser streams, set these environment variables on the Mac **before starting the
host**, for example `TETHER_ANDROID_FPS=24 TETHER_MAX_SIZE=960 tether serve`. Restart the host
to pick up changes. The settings don't change streams to the native iPhone client.

| Variable | Effect |
| --- | --- |
| `TETHER_IOS_MAX_SIZE`, `TETHER_ANDROID_MAX_SIZE` | Limit iOS and iPadOS, or Android. A platform value overrides the global and network values. |
| `TETHER_MAX_SIZE` | Limit every browser stream unless a platform value is set. Overrides the network suggestion. |
| `TETHER_MAX_SIZE_LAN`, `TETHER_MAX_SIZE_EXTERNAL` | Replace the Fleet suggestions for plain HTTP on a private network and for outside connections, respectively. |
| `TETHER_ANDROID_FPS` | Limit the Android stream to 1–60 frames per second. |
| `TETHER_IOS_H264_BITRATE`, `TETHER_ANDROID_H264_BITRATE` | Set the maximum adaptive target in bits per second, from 500000 to 80000000. This is not a hard limit on network traffic. |
| `TETHER_IOS_CODEC=jpeg` | Prefer MJPEG on iOS and iPadOS if the browser offers it. |
| `TETHER_JPEG_QUALITY` | Maximum JPEG quality, greater than 0 and at most 1. Defaults to 0.8 for Fleet and 0.72 otherwise. |

Size values are long-side pixels from 160 to 16384, rounded down to an even number. `0`
removes the corresponding limit, keeping the browser's own sizing. Invalid values are ignored.
The Mac enforces global and platform limits; the browser applies the network suggestion.

If an Android emulator gives the Mac no picture, you can also [choose the emulator streaming
backend](devices.md#android-emulator-streaming). This changes the connection between the emulator
and the Mac, separately from the browser's codec.

If an established connection drops, the page tries to reconnect immediately. Repeated failures
space out the retries: a page in view waits at most 3 seconds between tries, so it is back soon
after Tether or the Mac is, and 10 seconds after 10 minutes without an answer. A hidden page waits
up to 30 seconds and tries at once when you return to it. The waits also grow to 30 seconds while
the host answers but each new session is lost again. Coming back online prompts another attempt too.

A visible page also reconnects after eight unanswered one-second pings. During video streaming this
drops to four if the page has received at least five pongs, the round trip is under 100 ms, no
request is pending and no data arrives during those probes. Suspended timers do not count.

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
