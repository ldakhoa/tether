# Lab phones for agents and CI

A Mac in a fleet can lend real iPhones, iPads and Android phones to the hub's agents and CI, as it
lends simulators and emulators. Only phones enrolled locally on that Mac are ever offered.
A phone nobody enrolled is never listed to an agent, never held and never changed, whatever tool,
alias or booking an agent tries.

This page covers enrollment on the Mac, offering the phones to a hub, the hub's pool rules, what a
holder may do, and the cleanup after each hold. [Device control for agents and
CI](fleet-device-control.md) covers virtual devices.

## Before you start

- Use a Mac that does nothing else. Every tool on that Mac can see a phone plugged into it, which is
  why a Mac that lends phones takes agents and nobody else (`--fleet-agents-only`).
- Use iOS or iPadOS 17 or later, or Android 10 or later. Tether checks the current system
  at enrollment, when offering the phone and again before a hold or cleanup. Plugging in a
  phone alone grants no access. Keep automatic enrollment off unless every phone on the
  cables is a dedicated test device.
- Use phones that are only for testing. Cleanup removes every app that was not on the phone when you
  enrolled it, with its data. It undoes nothing else ([What cleanup does not
  undo](#what-cleanup-does-not-undo)), so give a phone only to tokens that trust each other.
- An iPhone or iPad must trust the Mac and have Developer Mode on. If Xcode reports conflicting
  Developer Mode values, the Mac keeps the phone out of automatic enrollment and refuses to
  lend it. Check Developer Mode on the phone and reconnect it.
- An Android phone must allow USB debugging from the Mac.
- A locked phone is not lent. On an iPhone or iPad, remove the passcode, or set Auto-Lock to
  Never (Settings > Display & Brightness). On an Android phone, set the screen lock to None
  (Settings > Security) and turn on Stay awake (Developer options): Tether counts any lock
  screen as locked, a swipe-only one included.
- Never enroll a phone over the network unless the network holds test phones only: anyone's own phone
  that answers at that address would lose its apps. That is why a network phone needs
  `--allow-network` and is never enrolled automatically.

## Set up in this order

An iPhone or iPad answers taps and keys only once control of it is set up, with the same state
folder the Mac serves from. Without it an agent gets the phone's picture only. Android phones need
nothing set up.

1. Start `tether serve` without `--hub` on the state folder the Mac will serve from (the same
   `--state-dir`, or none for the default).
2. Run `tether control on <device>` for each iPhone or iPad (see [the CLI guide](cli.md)).
3. Stop `tether serve`.
4. Enroll the phones with `tether lab enroll` (below). It says whether control is set up.
5. Start `tether serve --hub … --lab-devices` on the same state folder.

## Enroll a phone

Enrollment happens on the Mac the phone is plugged into, with `tether lab`. No tool, hub or browser
can enroll a phone.

```sh
tether lab attached                   # phones connected now that are not enrolled
tether lab enroll <id> --tags ci,ios  # asks for the last four characters of the ID
tether lab list --json
tether lab tag <alias> ci,smoke
tether lab unenroll <alias>
```

- `attached` lists each connected real phone's platform and exact ID: the CoreDevice identifier of
  an iPhone or iPad, the `adb` serial of an Android phone. Simulators and emulators are never
  listed. If the Mac cannot tell whether an iPhone or iPad is connected by cable or over the
  local network, Tether leaves it out.
- `enroll` takes the exact ID, never a name. It checks the phone first and refuses with a code:
  `not_found`, `not_trusted`, `locked`, `developer_mode_off`, `usb_debugging_not_allowed`,
  `virtual_device`, `same_phone_other_id`, `unsupported_os`, `enrolled_elsewhere`,
  `network_needs_allow_network`, `no_hardware_id`, `shared_serial`, `not_confirmed`,
  `state_unknown`, `too_many_phones`, `too_many_apps`, `apps_unreadable`, `other_users`, `busy`,
  `new_apps`, `cannot_list_phones` or `storage`; `tag` and `unenroll` refuse a phone that is not
  enrolled with `not_enrolled`. Then it says what Tether does after each hold, including after the
  phone was unplugged, locked or away, and asks you to type the last four characters of the ID;
  `--yes` skips the question in a script. Tether checks the phone again after
  confirmation and after reading its apps. If two phones report the same ID,
  the hardware changes or the Android lock state is unclear, enrollment stops
  with `state_unknown`. Connect only the intended phone and unlock it before retrying.
- Enrolling records the apps installed now, at most 2000. They are the apps the phone keeps:
  cleanup never removes them. For an Android phone it also records when each was first installed,
  to notice one that was replaced. iOS bundle IDs are compared without regard to case.
  Android package names are case-sensitive.
- On an iPhone or iPad, Tether's own test runner is always kept, and no holder may install an app
  under its ID: `<prefix>.TetherDriverUITests.xctrunner`, with the prefix that `tether control on`
  uses with this state folder. Another app whose ID ends like that is an app like any other.
- `apps_unreadable` means that Tether cannot read the phone's apps, or that one has an ID it could
  not remove the app by. Enrollment and cleanup stop if Android returns an unreadable
  package line or if the Mac cannot tell whether a listed iOS app could be removed.
  An iOS lock or app report that names a different device also stops the check.
  Check the device tools and try again with a complete app list.
- An Android phone with a second user or a work profile is refused (`other_users`), because Tether
  does not clean their apps. So is one whose serial number is a placeholder that other phones share,
  such as `0123456789ABCDEF` (`shared_serial`).
- Turn off wireless debugging on an Android phone before you enroll it. Tether takes a phone
  enrolled with it on as meant that way.
- Enrolling an emulator is refused, whatever name it reports.
- Each phone gets an alias such as `lab-ios-0123abcd` or `lab-android-89abcdef`. The alias is
  random and says nothing about the phone. The hub and agents only ever see the alias.
- Enrolling again keeps the alias and the tags unless you give `--tags`. It is refused while the
  phone is held or cleaned. Apps installed since the last enrollment, on Android also those
  uninstalled and installed again, are listed, and Tether asks whether to keep them between holds or
  have the next cleanup remove them. Your answer applies to the app IDs shown. If that list
  changes before you confirm, enrollment stops without saving changes. Run the command
  again to review the new list. With `--yes`, specify `--keep-new-apps` or
  `--remove-new-apps`, or the command refuses with `new_apps`.
- A phone reached over the network, not by cable, needs `--allow-network`.
- `tag` replaces a phone's tags: up to 16, each 1–32 lowercase letters, digits, `-` or `_`. A
  held phone keeps its old tags in the hub until the hold ends, so a running job keeps the phone
  it was given; the command says so.
- `unenroll` removes the phone. Automatic enrollment never adds it back. It is refused only while
  a running Mac holds or cleans the phone. If the last cleanup had not finished (the phone was
  away, or blocked), the command warns that apps the last holder installed may remain.

The enrollment file is `LabPhones.json` in the Mac's state folder
(`~/Library/Application Support/Tether/standalone` unless `--state-dir` says otherwise). It is
readable by your user only (mode 0600). Tether refuses a state folder that other users can write
to; `chmod 700` it. One phone can be enrolled in one state folder at a time.

If Tether says the file is damaged, it no longer knows which phones wait for a cleanup:

1. Stop `tether serve`.
2. Look through the phones and remove apps that do not belong there. Enrolling keeps whatever is
   installed.
3. Move the file out of the folder.
4. Enroll the phones again. They get new aliases, so update the hub's pool file.

## Offer the phones to a hub

```sh
tether serve --hub https://fleet.example.com --hub-token-file ~/.tether/hub-token \
  --fleet-agent-access --fleet-agents-only --lab-devices
```

- `--lab-devices` needs `--fleet-agent-access` and `--fleet-agents-only`: a Mac that lends real
  phones takes agents and nobody else. It cannot run a single-use worker. `--real-devices` stays
  refused with `--fleet-agent-access`: only enrolled phones are offered.
- The Mac lists only enrolled phones to its own tools. Any other phone plugged in is not listed,
  not asked for its properties and not opened, so an agent cannot reach it by ID, name or alias.
- One `tether serve` at a time offers the phones of a state folder. A second one on the same folder
  names the process that has it and does not start.
- `--auto-enroll` adds ready phones plugged in by cable, with no tags. It never adds a phone
  someone unenrolled by hand, nor one reached over the network. If Xcode reports duplicate
  device IDs or contradictory hardware, pairing or connection details, the Mac
  leaves those entries out. Check the cable and the device listing before retrying.
- The Mac checks its enrolled phones every ten seconds, and asks nothing of any other phone
  (with `--auto-enroll` it also looks for new ones). The hub sees each phone's alias, model, system
  version, form (phone or tablet), tags and state, never its serial, UDID, name or address.
- A hub that does not know lab phones never receives them. A Mac that does not run with
  `--lab-devices` never sends them. The hub refuses lab phones from Linux hosts, including
  those running under WSL 2.

A phone's state is one of:

| State | Meaning |
| --- | --- |
| `ready` | Connected, unlocked, trusted and clean. A holder may take it. |
| `held` | A holder has it. |
| `cleaning` | Tether is cleaning it: after a hold, after it was out of sight, or because `tether serve` started. |
| `absent` | Two consecutive checks found `unplugged`, `locked`, `untrusted`, `developer_mode_off` or `state_unknown`. A single report of `different_phone` or `unsupported_os` suffices. |
| `blocked` | Cleanup failed. Tether tries again; after the fifth failure it stops, and enrolling the phone again releases it once you have checked it. An install that does not end within ten minutes after its hold blocks the phone the same way, at once. |

No phone is `ready` until the Mac has checked it once. Only a `ready` phone is given to a holder. A
`held` or `cleaning` one is listed as busy, and a claim that waits gets it once it is `ready` again.
[Why a phone cannot be had](#why-a-phone-cannot-be-had) says how agents see the states.

A phone that was out of Tether's sight is cleaned before it is offered again, whoever used it
meanwhile: one that was `absent`, every free phone when the Mac slept or did not check for more than
a minute, and every phone when `tether serve` starts.

A hold on an `absent` phone ends in any of these cases.

- The phone has been absent for a minute, for example when locked or when an iPhone is unplugged.
- `adb` stops listing an Android phone, for example when it is unplugged.
- A check finds another phone under its ID, as at a network address that changed hands.
  The other phone is never cleaned.
- An otherwise ready phone reports an unsupported or missing system version. Check the
  version and the Mac's device tools. Cleanup waits for the enrolled phone to report
  a supported system again.

When one tool (`devicectl` or `adb`) fails once, its phones keep their last state; after two
failures in a row they are `absent` with `state_unknown`, and holds on them end after a minute at
the latest. When the tool answers again, they are cleaned like any phone that was away. Phones of
the other platform keep their state, and a tool is not run at all when no phone of its platform is
enrolled.

## Name the phones in a device pool

The hub gives a real phone only to a token whose [device
pool](fleet-device-control.md#restrict-device-control-by-pool) names it. Without
`device-pools.json`, no token gets a real phone. Add `lab_phones` to the Mac's entry, which must use
mode `agents_only`:

```json
[
  {
    "mac": "0123456789012345678901",
    "mode": "agents_only",
    "tokens": ["abcdefghijabcdefghij_-"],
    "lab_phones": ["lab-ios-0123abcd", "tag:ci"]
  }
]
```

Each entry is an alias or `tag:<tag>`. A grant with `lab_phones` in another mode makes the file
invalid.

## Hold a phone from an agent

```sh
tether mcp fleet https://fleet.example.com --allow-devices --physical
```

With `--physical`, `list_devices`, `explain_devices` and `connect_device` see only the lab phones
the token's pool names, never simulators or emulators. Without it they see only virtual devices.
One answer never mixes the two. `connect_device` takes a `match`, and the hub books a phone that
fits. Warm routing offers virtual devices only.

The same mode applies when someone gives you a `bookingId`. Before attaching,
Fleet MCP checks the device kind on the receipt. If the mode does not match,
it leaves the reservation alone. Check `get_booking` and confirm the requested
device with its owner. Older receipts may include a session and revision without
a device summary. For a plain attach, Fleet MCP then checks both fields against
the current device list. If it cannot confirm the kind, update the hub. An
install always needs confirmation from the booking itself.

From a shell or a CI job, one command per action:

```sh
tether-fleet device connect lab --physical --platform ios --lease-seconds 900 --allow-screenshots
tether-fleet device tap "Book a cabin" -n lab
tether-fleet device disconnect lab
```

The hub chooses a phone that fits and books it, so `--keep` renews the hold and
[`bookings handover`](fleet-cli.md#hand-a-booking-over) can give it to somebody else.
`bookings create --kind device` books one without holding it yet. A phone you name with `--session` or
`--device`, and any phone of an older hub, is claimed without a booking: nothing renews that hold,
and the command's background process counts `--lease-seconds` and releases the phone then. A phone
someone holds, or that is being cleaned, is busy: `--wait SECONDS` queues for it. The rest is as in
[Hold a device from the shell](fleet-cli.md#hold-a-device-from-the-shell).

A holder may read the screen and UI tree, tap, swipe, type, press keys and buttons, go back,
rotate, launch apps, end an app a person installed, replay flows and record them. With approval on
the Mac it may open an address, [install a build](#install-a-build-on-a-phone), uninstall an app and
clear an app's data.

Tether's tools do not boot, restart or shut down a phone, change its settings or a foldable's
posture, choose a service tier, or keep files and open ports for the hold. A flow takes the phone's
keyboard and network settings as they are, where a simulator gets its own set for the run.
`flow run`, which books its devices itself, runs on virtual devices only: on a phone, use
`tether-fleet device flow` or `run_flow` during a hold.

That limits the tools, not the phone. A holder who can tap can do on the screen what a person holding
the phone can: open Settings or an app store, install an app, restart the phone.

Every call checks, on the Mac, that the phone is enrolled there and held by the caller's own
hold. Anything else is refused as if the device did not exist.

### Why a phone cannot be had

```sh
tether-fleet devices explain --physical
tether-fleet devices explain --physical --build 42
```

`explain_devices` answers the same to an agent. Each phone of the Macs your token may use comes with
a `status` and the reasons in its way:

| Code | Why the phone cannot be had |
| --- | --- |
| `device_busy` | Another holder has it. |
| `device_cleaning` | It is being cleaned and is free afterwards. |
| `device_locked` | It is locked. Someone has to unlock it. |
| `device_absent` | Check the connection, trust, Developer Mode and reported system version at the Mac. |
| `device_blocked` | Its cleanup failed. The operator has to look at it if the next attempts fail too. |
| `pool_refused` | Your token's device pool does not name it. Only its alias and platform are shown. |
| `wrong_target` | With `--build`: the build is for a simulator or for the other platform. |
| `wrong_abi` | With `--build`: the phone runs none of the ABIs the APK has native code for. |
| `os_too_old` | With `--build`: the app needs a newer iOS. |

A phone that nobody enrolled is in none of these answers.

## Install a build on a phone

Upload the app as [a build for real devices](fleet-builds.md#builds-for-real-devices): for an iPhone
or iPad the signed `.ipa`, for Android the APK. Then install it from the library into a hold that
may install:

```sh
tether-fleet devices explain --physical --build 42
tether-fleet device connect lab --physical --platform ios --lease-seconds 900 --allow-installs \
  --allow-clear-state
tether-fleet device install 42 -n lab
tether-fleet device launch --build 42 -n lab
tether-fleet device flow smoke.yaml -n lab
tether-fleet device uninstall com.example.lakeside -n lab
tether-fleet device disconnect lab
```

An agent needs `--allow-installs` beside `--physical` for `install_app` and `uninstall_app`.

- **Approval.** The Mac asks before it installs, uninstalls or clears an app, as for a simulator. A
  Mac that only lends phones can allow installs in advance with `tether serve … --allow install_app`.
  Uninstalling an app and clearing its data are asked every time, so someone has to be at the Mac or
  at the terminal that runs `tether serve`. The cleanup after the hold asks nobody.
- **What is refused.** The hub refuses a build for a simulator, for the other platform, for another
  ABI or for a newer iOS before it sends anything. The Mac reads the file it received and refuses it
  again if it is not for this phone, and also when the provisioning profile has expired, does not
  contain the phone or cannot be read (`profile_refused`). The answer names nothing from the
  profile. An app Tether cannot read an exact ID from is refused too.
- **Apps of the phone.** An app that the phone keeps between holds is neither replaced nor
  uninstalled (`app_kept`). Neither is Tether's own test runner.
- **Signing.** Tether never signs an app and stores no signing identity. Sign the build with a
  profile that contains the phone before you upload it.
- **After the hold** the cleanup removes every app the hold installed.

### Clear an app's data

A flow that starts with `clear_state` clears the app's data when the hold has `--allow-clear-state`.
What the Mac does depends on the platform:

- **Android** clears the data of this one app, for the active user. That can be an app the phone
  keeps, too. Apps that came with the system or share their user ID are refused.
- **iPhone and iPad** have no such step. Tether uninstalls the app and installs the same build again,
  after one approval, and the answer says so. It works for the build this hold installed last. For
  any other app the answer says to install it first, and nothing is changed. Items the app left in
  the Keychain may still be there. If the second half fails, the answer says that the app is gone.

For this the Mac keeps the installed iOS build until the hold ends, at most eight at a time for all
its phones. A hold beyond that installs as usual and cannot clear.

## Cleanup after a hold

Tether writes the hold to the enrollment file before the holder gets the phone, then holds the
phone in its device sessions as it holds a simulator. When the hold ends, for whatever reason (the
holder released it, its connection or the hub link was lost, it expired, the Mac stopped), the
device sessions let the phone go, Tether waits until the calls under way returned and what they
started was stopped, and the phone shows `cleaning`. When it is the phone's turn, or the Mac starts
again after stopping during a hold or a cleanup, Tether cleans it.

An install that was cut off can still finish on the phone, because the phone's own system does the
last part. Tether notes every install on the disk before it begins. While one may still be going on,
the cleanup waits, also after Tether was started again, so that an app that lands late is removed
too. Until then the phone stays `cleaning` and goes to nobody.

The cleanup:

1. checks that the same phone answers under the enrolled ID, and stops if it does not;
2. removes every app that is not on the phone's kept list, including those the hold installed,
   checking the phone again before each removal. On Android it reads the user list before
   each uninstall. It stops if it cannot read the list or if another user or work profile
   appears. Removal targets user 0 only, even if the list changes during the command.
3. lists the apps again and fails if any of them remains;
4. on Android, fails if a kept app was uninstalled and installed anew (`kept_app_replaced`), if
   debugging over the network was turned on (`wireless_debugging_on`), or if the phone has a second
   user or a work profile (`other_users`);
5. reports how many kept apps are missing, so the operator can restore them. They are not put
   back.

On iOS, cleanup sees the apps developer tools can see: apps from the App Store and TestFlight are
invisible to them and never touched. On Android it sees the user-installed apps. To keep an app
between holds, install it and enroll the phone again.

Tether never erases, resets, restarts or unpairs a phone, changes its settings, or reads its
messages, photos, contacts, accounts or notifications, and offers no tool that does.

### What cleanup does not undo

Cleanup removes apps. Everything else a holder changed stays for the next one:

- settings, such as the language, the keyboard, a proxy, a VPN or accessibility services;
- accounts signed in to, and certificates and profiles added;
- the data of the apps the phone keeps, and files, photos and browser history;
- a passcode.

If someone set up [network capture](standalone.md#capture-network-traffic-without-the-app)
on an iPhone or iPad, have the operator stop capture, restore the previous Wi-Fi proxy
and remove any test certificate before handover. A lab hold never grants permission
to configure that proxy.

So all tokens that may hold a phone must trust each other. Where they do not, give each its own
phones, with aliases or tags in the [device pool](#name-the-phones-in-a-device-pool), and reset a
phone yourself before it changes hands.

On an iPhone or iPad Tether cannot tell that a kept app was replaced by another one with the same ID.
An ordinary update of a kept app is fine on either platform.

A holder can also put a phone out of service, with a passcode or an app that is a device
administrator: it stays `absent` or `blocked` until you have looked at it.

### When cleanup fails

A phone whose cleanup failed is `blocked`, and the log says why. Tether tries again after 30
seconds, then 1, 2 and 4 minutes, and stops after the fifth failure. An unplugged phone counts no
attempt; it is cleaned when it returns. One phone's slow cleanup does not hold up the others.

A cleanup that waits ten minutes for an install does not start any more: the phone is `blocked`
with the reason `operation_unfinished`, and Tether does not try again by itself. Look at the phone,
remove any app that does not belong there and enroll it again. `tether lab list` shows the reason of
every blocked phone, with `--json` as `reason`.

When the state folder takes no writes (a full disk, say), a hold still ends at once, and the phone
stays `cleaning` until Tether can write again and has cleaned it.

The Mac logs `lab_hold_started`, `lab_hold_ended`, `lab_phone_absent`, `lab_phone_returned`,
`lab_phone_cleaned`, `lab_cleanup_failed` and `lab_phone_enrolled` with aliases and counts only.
The hub [records](fleet-hub.md#recent-hub-events) every cleanup as `lab-phone.cleaned`, with how many
apps were removed and how many of the enrolled ones are gone.

## Limits

- A Mac with an older Tether lends its phones without builds. The hub says that the Mac is too old
  before it sends one (`mac_too_old`).
- On an iPhone, an app that App Store or TestFlight installed is invisible to developer tools, so
  Tether can neither uninstall it nor clear its data.
- A lab phone reports no `capabilities`, so a request that filters by them finds none. Leave the
  filter out, and choose phones by platform, model or system version.
