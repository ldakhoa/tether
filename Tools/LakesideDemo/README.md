# Lakeside

Lakeside is a made-up booking app for a cabin on a lake, built to demonstrate and test Tether: a
native iOS app (SwiftUI, for iPhone, iPad and iPhone Duo), a native Android app (framework views)
and a small Apple Watch app. The iOS and Android apps have the same screens, labels, identifiers,
launch arguments, links and log lines, so one test or one prompt runs on both, and every Tether
tool has something in Lakeside to act on: fields to fill, a booking to make, notifications, a
location, a web view, a camera, Face ID, the Keychain, files, logs, a crash, accessibility faults
and two languages.

Nothing in it is real. There is one listing, one test account and no payment. The app talks to no
external service: a booking is decided inside the app, or, when you ask for it, by `server.py` on
your Mac.

- **Sign in**: Email, Password and Sign in over the photo. Only the test account signs in.
- **Listing**: the full-bleed photo (swipe between two), Back and Save to favorites over it, and
  the details sheet: Lakeside Cabin, Dolomites, Italy, ★ 4.9, Jun 12 – 15, 2 adults, $384 and
  Reserve.
- **Outcome**: "You’re booked!" with View trip, "Booking failed" with Try again, "No connection"
  with Try again, or "Not confirmed" with Try again when Face ID or a fingerprint was asked for and
  not given.
- **Your trip**: the confirmation number LK-2048, Remind me (a notification five seconds later),
  Show distance (how far the device is from the cabin) and Done.
- **Stays**: where Back goes; the cabin's row (with a heart when saved, and "Booked, LK-2048" when
  a booking was remembered), House rules, Check in (iOS) and Sign out at the top.
- **House rules**: a bundled web page in a web view, with an I agree button.
- **Check in** (iOS): a camera preview that checks you in when it sees the code on the
  confirmation (`Assets/checkin-code.png`).
- **Watch**: the trip at a glance (photo, status, dates, confirmation number) and Save to
  favorites.

Light and dark follow the device, so `set_device_setting appearance dark` restyles both apps. The
app's texts are in English and Japanese and follow the device's language (see
[Languages](#languages)).

On a wide screen (wider than tall, or at least 700 points or dp wide: an iPad, the inner display
of an iPhone Duo, a phone in landscape) every screen splits in two: the photo fills the left half
and the sheet sits in the right half. Phones in portrait and the Duo's cover display show one
column, the sheet over the bottom of the photo.

## Build

From the repository root. Each script prints the path of what it built and keeps it in
`Tools/LakesideDemo/build/`, which git ignores:

```sh
Scripts/heavy.sh Tools/LakesideDemo/build-ios.sh       # build/ios/LakesideDemo.app (iOS Simulator)
Scripts/heavy.sh Tools/LakesideDemo/build-watchos.sh   # build/watchos/LakesideWatch.app (watchOS Simulator)
Scripts/heavy.sh Tools/LakesideDemo/build-android.sh   # build/android/LakesideDemo.apk
```

The iOS and watch scripts need Xcode and compile with `swiftc`, without an Xcode project. The
Android script needs an Android SDK with a platform (android-29 or newer) and build-tools, and a
JDK 17 or newer (Android Studio's bundled one is found by itself). It is built with `aapt2`,
`javac`, `d8` and `apksigner` straight from the SDK: no Gradle and nothing downloaded. It packs
`Assets/house-rules.html` as an asset and makes a debuggable APK, signed with
`~/.android/debug.keystore` when there is one, else with a key made in the output folder
(`LAKESIDE_KEYSTORE=<file>` picks another; the store and key passwords must be `android`).

Each platform also has a real project, which is what Tether's Build & Run (`build_and_run`, or
`tether build-run <project>`) builds onto a device:

- **Xcode** (Tuist): `Project.swift` describes the project with the schemes `Lakeside` (the iOS
  app) and `Lakeside Watch` (the watch app), built from the same files as the scripts. Generate it
  with `tuist generate --path Tools/LakesideDemo --no-open`, then open
  `Tools/LakesideDemo/Lakeside.xcworkspace` in Xcode or pick it in Build & Run. Simulator builds
  need no team. A build for a real device takes the team from the command line, never from the
  project (the command is in the header of `Project.swift`). The generated project is not
  committed.
- **Gradle**: `Android/` is also an Android Gradle project (Android Gradle Plugin 8.13, Gradle 9.5
  through the included wrapper, JDK 17 or newer) that builds the same app from the same sources,
  resources and `Assets`. Open it in Android Studio, or pick the folder in Build & Run: Tether
  runs `gradlew :assembleDebug`, installs `build/outputs/apk/debug/LakesideDemo-debug.apk` and
  launches `com.example.lakeside`. From a shell:
  `cd Tools/LakesideDemo/Android && ANDROID_HOME=~/Library/Android/sdk ./gradlew assembleDebug`
  (a shell build needs `ANDROID_HOME` or a `local.properties`; Build & Run sets `ANDROID_HOME`
  itself). The first build downloads Gradle and the plugin from Gradle's and Google's
  repositories.

| | iOS | Android | Apple Watch |
| --- | --- | --- | --- |
| App id | `com.example.LakesideDemo` | `com.example.lakeside` | `com.example.LakesideDemo.watchkitapp` |
| Name on the home screen | Lakeside | Lakeside | Lakeside |
| Runs on | iOS 26 and newer simulators: iPhone, iPad, iPhone Duo | Android 10 (API 29) and newer, emulators | watchOS 10 and newer simulators, on its own (no iPhone app needed) |
| Seen on | iPhone 17 (iOS 26), portrait and landscape; iPad (iOS 26), landscape and portrait, with the device in English and in Japanese; iPhone Duo (iOS 27.1), cover and inner display | Pixel 5 profile, Android 15 (API 35), portrait and landscape | Apple Watch SE 40 mm (watchOS 10.0), Series 9 45 mm and Ultra 2 49 mm (watchOS 10.2) simulators, in English and Japanese, through its [UI tests](#the-watch-apps-ui-tests) |

## The watch app's UI tests

`WatchUITests/` checks on a watch simulator what this page says about the watch app: the trip in
English and in Japanese (by `-LakesideLanguage` and by the device's language, for which the launch
argument `-AppleLanguages` stands in), the cabin photo, `-LakesideFavorite YES`, pressing Save to
favorites, a relaunch forgetting it, and the Digital Crown scrolling down to it. From the
repository root, with the name of a watch simulator you have:

```sh
tuist generate --path Tools/LakesideDemo --no-open
Scripts/heavy.sh xcodebuild test -jobs 8 \
    -workspace Tools/LakesideDemo/Lakeside.xcworkspace -scheme "Lakeside Watch" \
    -destination 'platform=watchOS Simulator,name=Apple Watch Series 9 (45mm)' \
    -derivedDataPath Tools/LakesideDemo/build/watch-tests \
    -resultBundlePath Tools/LakesideDemo/build/watch-tests/results.xcresult
```

Each test keeps screenshots in the result bundle, named for the language and what they show;
`xcrun xcresulttool export attachments --path <results.xcresult> --output-path <folder>` copies
them out. The first test also keeps `en-top-elements`, the accessibility elements on its first
screenshot, `en-top`; Tether's demo shows that pair on its Apple Watch
(`App/Scripts/import-demo-screens.py`). No test reads the [log](#logs).

A watch simulator takes no status bar override (`simctl status_bar` refuses watchOS), so the clock
in a screenshot is this Mac's. For a picture that reads 9:41 like the other devices', run
`-only-testing:LakesideWatchUITests/LakesideWatchUITests/testShowsTheTripInEnglishByDefault` at
that minute.

## Install and launch

With Tether (or the same tools from an agent: `install_app`, `launch_app`):

```sh
tether install "$PWD/Tools/LakesideDemo/build/ios/LakesideDemo.app"     -d "iPhone 17"
tether install "$PWD/Tools/LakesideDemo/build/android/LakesideDemo.apk" -d "Pixel 9"
tether install "$PWD/Tools/LakesideDemo/build/watchos/LakesideWatch.app" -d "Apple Watch"

tether launch com.example.LakesideDemo --restart -- -LakesideSignedIn YES
tether launch com.example.lakeside     --restart -- -LakesideSignedIn YES -LakesideScenario reject
```

Each launch starts from its launch arguments, and nothing is saved unless you ask for it with
`-LakesideRemember YES`, so `--restart` (or `terminate_running` with `launch_app`) is a full
reset. On Android a launch that reaches the app while it runs also resets it when it carries
arguments.

## Launch arguments

The same on both platforms. Tether passes them to an Android app as the `tether.arguments`
extra, which Lakeside reads.

| Argument | Values (default first) | What it does |
| --- | --- | --- |
| `-LakesideSignedIn` | `NO`, `YES` | Start on the listing instead of Sign in. |
| `-LakesideScreen` | `start`, `stays`, `trip`, `rules`, and on iOS `checkin` | Where the launch starts. Anything but `start` starts signed in on that screen; `trip` is Your trip as after a booking that succeeded. |
| `-LakesideScenario` | `success`, `reject`, `offline`, `slow` | How Reserve ends; see below. |
| `-LakesideServer` | none, a URL | Book through `server.py` at this URL instead of inside the app. |
| `-LakesideFavorite` | `NO`, `YES` | Start with the listing saved to favorites (also on the watch). |
| `-LakesideAppearance` | `system`, `light`, `dark` | Override the device's appearance. |
| `-LakesideSmallSaveButton` | `NO`, `YES` | Draw Save to favorites at 22–24 points with no larger hit area, a target too small for accessibility guidelines. |
| `-LakesidePhoto` | `cabin` on iOS, `lake` on Android | The photo shown first (as on the landing page). |
| `-LakesideRemember` | `NO`, `YES` | Keep the session and the bookings; see [Remembering](#remembering-the-keychain-and-the-apps-files). |
| `-LakesideAuditFaults` | `NO`, `YES` | Put three faults on the listing for the accessibility audit; see below. |
| `-LakesideLanguage` | `system`, `en`, `ja` | The language of the app's own texts; see [Languages](#languages) (also on the watch). |
| `-LakesideConfirm` | `none`, `biometrics` | Ask for Face ID or a fingerprint before each booking; see [Confirming with Face ID or a fingerprint](#confirming-with-face-id-or-a-fingerprint). |

Scenarios:

| Scenario | First Reserve | Try again |
| --- | --- | --- |
| `success` | "You’re booked!" after 0.8 s | |
| `reject` | "Booking failed" after 0.8 s | fails again |
| `offline` | "No connection" after 0.9 s, nothing sent | books |
| `slow` | "You’re booked!" after 3 s | |

With `-LakesideServer` the server decides instead (`offline` still fails the first attempt in the
app, before anything is sent). To fail one platform only, launch that one with
`-LakesideScenario reject`, or run the server with `--reject android`.

With `-LakesideAuditFaults YES` the listing has three faults for Tether's accessibility audit: the
small Save to favorites target (what `-LakesideSmallSaveButton YES` does), "Dolomites, Italy" in a
grey with too little contrast against the sheet (`#B8BCC4` in light, `#4A4D55` in dark), and the
photo without an accessibility label.

## Deep links

Tether's `open_url` changes the state without a relaunch. On the iOS simulator iOS first asks
"Open in “Lakeside”?"; answer it with `tap` Open (each link opened asks once):

| URL | What it does |
| --- | --- |
| `lakeside-demo://reset` | Back to how the app was launched. |
| `lakeside-demo://configure?signedIn=yes&scenario=reject` | Apply these settings and reset. It takes the launch argument names without `-Lakeside`, in any case: `signedIn`, `scenario`, `server`, `favorite`, `appearance`, `smallSaveButton`, `photo`, `screen`, `remember`, `auditFaults`, `language`, `confirm`. A change of `language` redraws the screen at once, an open House rules page included. |
| `lakeside-demo://stays`, `lakeside-demo://trip`, `lakeside-demo://rules` | Go to that screen, signing in if needed. |
| `lakeside-demo://checkin` (iOS) | Go to Check in, signing in if needed. |
| `lakeside-demo://forget` | Erase the remembered session and `trips.json` (logging `session removed` if there was a session), then reset with the settings in force: what `configure` set stays. |
| `lakeside-demo://crash` | Log `deep_link crash` and crash on the main thread with the message "Lakeside demo crash (lakeside-demo://crash)", so that there is a crash report to read. Nothing else crashes the app. |

## The test account

| Email | Password |
| --- | --- |
| `sam@example.com` | `lakeside42` |

Any other pair shows "Email or password is incorrect."; empty fields show "Enter your email and
password."

## Compare a checkout

Start with a simulator and an emulator on the listing in English. Use the local success
scenario with confirmation off. [checkout.yaml](checkout.yaml) checks **Reserve**, taps
it once, then checks **View trip** and **You’re booked!**. Both outcomes have an
`outcome_title`, so its presence alone says nothing about success. The two platforms
share the visible labels. Android resource IDs also include the app package.

With explicitly selected running devices, [install the two builds](../../docs/cli.md#install-two-local-builds)
using `com.example.LakesideDemo` for iOS and `com.example.lakeside` for Android.
On a simulator that takes launch arguments, use `-LakesideSignedIn YES` to start
on the listing. On x86Sim, sign in with the synthetic account in the app.
[Compare the two runs](../../docs/flows.md#every-file-on-every-device), then repeat with
`-LakesideScenario reject` on Android alone. After checking the Android failure, bring
only that app back to the listing with `-LakesideScenario success` and rerun its failure.

## Labels and identifiers

Every control has the same label on both platforms and an identifier: the accessibility identifier
on iOS, the view's resource id on Android (`com.example.lakeside:id/<name>`, so `reserve` is
`com.example.lakeside:id/reserve`). Tether matches Android identifiers in full: `tap` identifier
`reserve` finds nothing there, `com.example.lakeside:id/reserve` does. Labels are the same on both,
so a label works everywhere: `fill` `Email=…` finds the field on Android too, where the field's
hint is its only text. The labels below are the English ones; identifiers do not change with the
language.

| Screen | Label | Identifier |
| --- | --- | --- |
| Sign in | Welcome back (heading) | `sign_in_title` |
| | Email (field) | `email` |
| | Password (secure field) | `password` |
| | the error under the fields | `sign_in_error` |
| | Sign in, then Signing in… | `sign_in` |
| Listing | Photo 1 of 2 on iOS, Photo 2 of 2 on Android (swipe for the other) | `photo_pager` |
| | Back | `back` |
| | Save to favorites (selected when saved; value Saved or Not saved) | `save_favorite` |
| | Lakeside Cabin (heading) | `listing_title` |
| | Dolomites, Italy | `location` |
| | Rated 4.9 out of 5 | `rating` |
| | Dates, Jun 12 – 15 | `dates` |
| | Guests, 2 adults | `guests` |
| | Total, $384 | `total` |
| | Reserve, then Confirming… (Face ID or fingerprint) and Reserving… | `reserve` |
| Outcome | You’re booked!, Booking failed, No connection or Not confirmed (heading) | `outcome_title` |
| | the line under it | `outcome_message` |
| | The server answered 422. (server only) | `outcome_detail` |
| | View trip or Try again | `outcome_action` |
| Your trip | Confirmed | `trip_status` |
| | Your trip (heading) | `trip_title` |
| | Confirmation, LK-2048 | `trip_code` |
| | Dates, Jun 12 – 15 | `trip_dates` |
| | Paid, $384 | `trip_total` |
| | Remind me, then Reminder set or Notifications are off | `trip_reminder` |
| | Show distance, then Locating…, "N km away", You’re here or Location is off | `trip_distance` |
| | Done | `trip_done` |
| Stays | Stays (heading; static text on Android) | `stays_title` on Android |
| | the Lakeside Cabin row | `stay_lakeside_cabin` |
| | Booked, LK-2048 (the row's second line, when a booking was remembered) | `stay_status` |
| | Check in (iOS) | `check_in` |
| | House rules | `house_rules` |
| | Sign out | `sign_out` |
| House rules | Back | `back` |
| | House rules (heading) | `house_rules_title` |
| | the web view | `house_rules_web` |
| Check in (iOS) | Back | `back` |
| | Check in (heading) | `check_in_title` |
| | Point the camera at the code on your confirmation. | `check_in_hint` |
| | Checked in (after the code was read) | `check_in_status` |
| | the camera preview, or Camera access is off, or This device has no camera | `check_in_camera` |
| Watch | Lakeside Cabin | `listing_title` |
| | Dolomites, Italy | `location` |
| | Confirmed | `trip_status` |
| | Dates, Jun 12 – 15 | `dates` |
| | Confirmation, LK-2048 | `trip_code` |
| | Save to favorites (value Saved or Not saved) | `save_favorite` |

Inside the House rules page (find them with the web view tools): the list of rules `#rules`, the
line under it `#status`, and the button `#agree` (I agree, then Agreed).

## Your trip: a reminder and the distance

- **Remind me** asks for permission to send notifications the first time it is pressed. Allowed:
  five seconds later a notification arrives, also as a banner while the app is in front: "Your
  stay is confirmed", "Lakeside Cabin, Jun 12 – 15. Confirmation LK-2048.", and the row reads
  Reminder set. Refused: Notifications are off. Opening the notification shows Your trip. On iOS
  the system schedules it; on Android 13 and newer the app asks for `POST_NOTIFICATIONS`, the
  notification comes on the high-importance channel "Trip reminders", and the five seconds are
  counted in the app's process, so the notification is lost if the process ends before.
- **Show distance** asks for the location while the app is in use the first time it is pressed
  (Android asks for fine and coarse together; an approximate location also works). Allowed: the
  row reads Locating…, then the great-circle distance to the cabin at 46.6944, 12.0853 in whole
  kilometres with the locale's digit grouping ("8,412 km away"), or You’re here under one
  kilometre, and it follows the device as it moves. Refused: Location is off. When the app already
  has the permission as Your trip opens (granted beforehand, by Tether for example), the row starts
  at Locating… by itself.
- On an iPhone in landscape Your trip scrolls, so Done is reached by scrolling. Android keeps
  each screen's main button at the bottom of the right column in landscape, with the rest
  scrolling above it, and puts the two rows side by side.
- On iOS a remote notification sent to the simulator shows too. `Assets/trip-push.apns` is a
  ready payload: "Check-in opens tomorrow", the same body, and the key `link`
  (`lakeside-demo://trip`), which Lakeside follows when the notification is opened.

## House rules: a web view

House rules shows the bundled page `Assets/house-rules.html` in a web view with JavaScript on,
inspectable from Tether's web view tools, Safari's Web Inspector (iOS) and `chrome://inspect`
(Android). The app sets `data-theme="light|dark"` and `data-lang="en|ja"` on the page's `<html>`
element, so the page follows the app's look and language, also when they change while it is open.
I agree marks the rules agreed for this visit; nothing is saved. Both apps make the web view again
when the layout changes (a rotation, and on Android a switch to dark too) and load the page again,
but it stays agreed: the page's button also tells the app (iOS through the script message handler
`lakesideAgreed`, Android through `lakesideApp.agreed()`), which presses the button of the page
loaded again. Leaving House rules and opening it again starts unagreed. The layout follows each
platform's other screens: the photo with Back over it, and the heading and the web view on the
sheet, in two columns when wide.

## Check in: the camera (iOS)

Check in asks for the camera when it opens and reads the code on the confirmation
(`Assets/checkin-code.png`, a QR code for `LK-2048`) from the camera's frames. It uses only what
Tether's simulator camera feeds, so on a simulator give it a picture with `set_camera_feed`
(`source` `image`, `path` the PNG, `bundle_id` `com.example.LakesideDemo`, which relaunches the
app with the feed). A simulator without Tether's feed shows This device has no camera; a refused
permission shows Camera access is off.

## Remembering: the Keychain and the app's files

With `-LakesideRemember NO` (the default) nothing is read or written. With `YES`:

- Signing in through the Sign in form stores the session (the email): on iOS a Keychain generic
  password, service `com.example.LakesideDemo`, account `session`; on Android the
  SharedPreferences file `lakeside`, key `session`. A later launch with `-LakesideRemember YES`
  that finds a session starts signed in. Starting signed in through an argument or a link stores
  nothing. Sign out removes the session.
- Each booking that succeeds is appended to `trips.json`, a JSON array in the app's documents
  folder (iOS `Documents/trips.json`, Android `files/trips.json`):
  `{"id": "LK-2048", "listing": "Lakeside Cabin", "dates": "Jun 12 – 15", "total": 384, "bookedAt": "2026-06-01T09:30:00Z"}`
  (`bookedAt` in ISO 8601, UTC). The file is always in English.
- When `trips.json` has an entry, the cabin's row on Stays reads "Booked, " and the latest
  booking's id (`stay_status`).
- `lakeside-demo://forget` erases both.

On Android, read them with `adb shell run-as com.example.lakeside cat files/trips.json` and
`shared_prefs/lakeside.xml`. The iOS simulator's Keychain takes items only from an app whose
signature carries an application identifier, as Xcode's builds do; `build-ios.sh` embeds one
(`<team>.com.example.LakesideDemo` with no team) when it signs.

## Confirming with Face ID or a fingerprint

With `-LakesideConfirm biometrics` (or `configure?confirm=biometrics`) every press of Reserve, and
of a Try again that books again, first asks the person to confirm with the device's biometrics, and
books only when they do. Without it nothing about this shows.

- iOS: Face ID through `LAContext` with no passcode fallback, reason "Confirm your booking", and
  the usage description "Lakeside confirms your booking with Face ID.", which iOS shows in an alert
  the first time. Android: the framework's `BiometricPrompt`, title "Confirm your booking", button
  Cancel (in Japanese 予約を確認 and キャンセル). It accepts any enrolled fingerprint or face
  (`BIOMETRIC_WEAK`), not the device's PIN, and `USE_BIOMETRIC` is granted at install with no
  alert.
- While the prompt is up, Reserve is disabled and reads Confirming….
- Confirmed: the booking goes on as without the argument (Reserving…, then the scenario's
  outcome).
- Not confirmed: no request is sent, and the Outcome shows "Not confirmed", "We couldn’t confirm
  it’s you." and Try again, which goes back to the listing. With no biometrics set up (none
  enrolled, no sensor, no screen lock) the line reads "Biometrics are not set up on this device.".
  The log says why: `reason=cancelled` for Cancel (on Android also Back or a tap outside the
  prompt), `reason=failed` when the system gives up after faces or fingers that do not match (on
  Android five, which locks fingerprints for 30 seconds), `reason=unavailable` when nothing is
  enrolled, and then no prompt appears.
- Android's prompt is a secure window: screenshots and recordings show it black, but its texts are
  in the accessibility tree, and the app's Confirming… sits behind it.

On an iOS simulator, enrol Face ID and answer the prompt from Simulator's Features ▸ Face ID menu,
or post the notifications that menu posts:

```sh
xcrun simctl spawn <udid> notifyutil -s com.apple.BiometricKit.enrollmentChanged 1 -p com.apple.BiometricKit.enrollmentChanged  # enrol
xcrun simctl spawn <udid> notifyutil -p com.apple.BiometricKit_Sim.pearl.match     # a matching face
xcrun simctl spawn <udid> notifyutil -p com.apple.BiometricKit_Sim.pearl.nomatch   # a face that does not match
```

A face that does not match leaves the prompt up with Try Face ID Again (Cancel ends it), so on a
simulator the outcome is "Not confirmed" after Cancel, and `reason=failed` does not occur there.

On an Android emulator, enrol a fingerprint once:

```sh
adb shell locksettings set-pin 1234     # a fingerprint needs a screen lock
# open Settings › Security & privacy › Device unlock › Fingerprint, and each time it asks:
adb emu finger touch 1 && adb emu finger remove    # about a dozen times
```

Then `adb emu finger touch 1` (Tether's `system_action` `touch_fingerprint`) answers the prompt
with the enrolled finger, and `adb emu finger touch 2` with one that does not match. With a PIN
set, a cold boot stops at the lock screen; `adb shell locksettings clear --old 1234` removes the
PIN, and the fingerprint with it.

## Languages

Lakeside is in English and Japanese. It follows the device: Japanese when the device's first
language is Japanese, English for every other language. On Android 13 and newer a language set for
Lakeside alone counts as the device's: in Settings › System › Languages › App languages (the app
declares both in `res/xml/locales_config.xml`), or with
`adb shell cmd locale set-app-locales com.example.lakeside --locales ja-JP`. `-LakesideLanguage
en|ja|system` (or `configure?language=…`) shows the app's own texts in that language whatever the
device's is; `system`, the default, follows the device.

What changes: every label, value, message and accessibility label, the reminder notification, the
name and description of Android's notification channel (in the language the app last showed), the
House rules page, the watch's texts, and the Face ID reason or the fingerprint prompt. Japanese
shown on a device in another language still uses Japanese glyphs for Han characters. Dates and
distances use the device's number format ("9,477 km先"). What does not: identifiers, launch
arguments, links, file names, `trips.json`, the server protocol, the name Lakeside under the icon,
the test account, $384, LK-2048, `Assets/trip-push.apns` (a payload someone sends), and the log
lines, apart from the `launch` line's `language=`.

System alerts follow the device's language, not `-LakesideLanguage`: the permission alerts and
their buttons, "Open in “Lakeside”?", the Face ID sheet's own texts, Android's fingerprint sensor
hint. On iOS that includes the reasons in permission alerts, which iOS takes from the language the
system picked for the app; Android's permission alerts carry no reason from the app at all. To see
all of it in Japanese, change the device's language (`set_device_language` `ja`, or
`tether language ja`).

On the iOS 26.3 simulator runtime the House rules page shows boxes in place of Japanese text, with
the device in Japanese or not: the runtime's web content process does not draw the Japanese fonts.
iOS 27 simulators draw it, and the app's own screens show Japanese on both.

## Logs

One line per event, the same text on both platforms: on iOS through `Logger`, subsystem
`com.example.LakesideDemo`, category `app`, values public; on Android through `android.util.Log`,
tag `Lakeside`. Lines marked error use the error level, the rest info.

```
launch screen=<start|stays|trip|rules> signedIn=<yes|no> scenario=<name> server=<url|none> remember=<yes|no> language=<en|ja>
sign_in ok
sign_in failed reason=<wrong_credentials|empty_fields>          (error)
confirm start
confirm ok
confirm failed reason=<cancelled|failed|unavailable>            (error)
reserve start attempt=<n>
reserve booked id=LK-2048 duration_ms=<n>
reserve failed status=<http status|none> duration_ms=<n>        (error)
reserve offline duration_ms=<n>                                 (error)
favorite <saved|removed>
deep_link <reset|configure|stays|trip|rules|forget|crash>
notifications <granted|denied>
reminder scheduled
reminder opened
location <granted|denied>
distance km=<n>
rules loaded
session <stored|restored|removed>
trips saved count=<n>
```

- `language=` is the language shown, not the argument.
- `confirm` lines appear only with `-LakesideConfirm biometrics`; `reserve start` comes after
  `confirm ok`, so an attempt that was not confirmed has no `reserve` line.
- `notifications` and `location` are logged when the person presses the row and the answer is
  known (after the alert, if one appears), not when Your trip opens with the permission already
  granted.
- `distance km=` is logged each time the number shown changes; `0` is You’re here.
- `rules loaded` is logged once per visit to House rules, also when a rotation loads the page
  again.
- iOS also logs `screen=checkin` and `deep_link checkin`, and on Check in `camera <granted|denied>`
  and `check_in ok`.
- The watch logs one line as it starts,
  `launch screen=trip signedIn=yes scenario=success server=none remember=no language=<en|ja>`,
  and `favorite <saved|removed>` when Save to favorites is pressed.

## What to try with each Tether tool

The `tether` command next to each tool does the same from a shell.

| Tool or inspector tab | What to do on Lakeside | What you should see |
| --- | --- | --- |
| `describe_ui`, `wait_for`, `tap`, `fill` | Sign in with the test account (`fill` `email` and `password` with `submit`), `tap` `reserve`, `wait_for` `outcome_title`. | The listing, then You’re booked! (or what the scenario says). |
| `launch_app` with arguments | `-LakesideScreen trip`, `-LakesideScenario reject`, any argument above. | The app starts where and as asked. |
| `open_url` | `lakeside-demo://configure?scenario=offline`, `lakeside-demo://rules`. | The app changes without a relaunch. |
| `set_device_setting` `appearance` | Switch to dark on any screen. | Both apps, the House rules page included, turn dark. |
| `rotate`, `set_device_setting` `posture` | Rotate a phone, or open an iPhone Duo or a foldable emulator. | Two columns when wide, one when narrow. |
| `set_device_language` (Device Settings ▸ language and region) | Set `ja`, then launch Lakeside. | Every screen in Japanese, the system's alerts too. `launch_app` with `language` does the same for one launch. |
| `get_alert`, `handle_alert` | Press Remind me or Show distance the first time. | The permission alert, then Reminder set or Notifications are off, a distance or Location is off. |
| `set_app_permission` | Grant `location` (or `notifications`) before opening Your trip, or revoke `camera` before Check in. | Show distance starts at Locating… by itself; Check in shows Camera access is off. |
| `set_location`, `play_route`, `clear_location` | Set 46.6944, 12.0853, then somewhere else, with Your trip open after Show distance. | You’re here, then "N km away", following the device; `distance km=` lines in the log. |
| `send_push_notification` | Send `Assets/trip-push.apns` to `com.example.LakesideDemo`, then open it. | The banner "Check-in opens tomorrow"; opening it shows Your trip. |
| Face ID (simulator) | Launch with `-LakesideConfirm biometrics`, press Reserve. `handle_alert` refuses the Face ID prompt, so ask the person (`request_user`) or answer it as in [Confirming](#confirming-with-face-id-or-a-fingerprint). | Matched: the booking goes on. Cancelled, or not enrolled: Not confirmed. |
| `system_action` `touch_fingerprint` (Android emulator) | Launch with `-LakesideConfirm biometrics`, press Reserve, touch an enrolled finger. | The booking goes on; another finger fails, and Cancel shows Not confirmed. |
| `set_camera_feed` (iOS simulator) | Feed `Assets/checkin-code.png` to `com.example.LakesideDemo`, then open Check in. | Checked in, and `check_in ok` in the log. |
| `list_webviews`, `get_webview_html`, `evaluate_webview_js`, `inspect_webview_element`, `get_webview_console`, `open_web_inspector` | Open House rules; run `document.getElementById('agree').click()`. | The page `house-rules.html`; after the click, "Thanks. See you at the lake." and Agreed. |
| `read_logs` | Subsystem `com.example.LakesideDemo` on iOS, tag `Lakeside` on Android, while you use the app. | The lines in [Logs](#logs). |
| `list_crash_reports`, `read_crash_report` | Open `lakeside-demo://crash`. | A new crash report for Lakeside, crashed on the main thread. |
| `reset_keychain` | Launch with `-LakesideRemember YES`, sign in, then reset the Keychain and launch again. | Sign in again instead of the listing. |
| `list_app_files`, `read_app_file`, `write_app_file`, `download_app_data` | Book with `-LakesideRemember YES`, then read `Documents/trips.json` (iOS) or `files/trips.json` (Android). | The booking as JSON; Stays shows Booked, LK-2048. Write a different `id` and relaunch to see it on Stays. |
| `accessibility_audit` | Launch signed in with `-LakesideAuditFaults YES` in light and in dark. | A target too small, text with too little contrast, and an image with no label. |
| View Inspector (`lookin_hierarchy` and the other view tools, or the accessibility elements) | Inspect any screen. | The SwiftUI or Android views, with the identifiers above. |
| `network_start`, `network_requests`, `network_request`, `network_set_conditions` | Book through `server.py` (below). | `POST /bookings` with its status, headers and bodies; offline gives No connection. |
| `build_and_run`, `list_schemes` | Pick `Tools/LakesideDemo/Lakeside.xcworkspace` (scheme `Lakeside` or `Lakeside Watch`) or `Tools/LakesideDemo/Android`. | The app built, installed and launched. |
| `rotate_crown` (Apple Watch) | Launch the watch app and turn the crown. | The trip scrolls to Save to favorites. |
| `screenshot`, `start_recording` | Any of the above. | |

## A real POST /bookings

`server.py` is a small booking server (Python 3, standard library only) that listens on this Mac
only and keeps nothing. Start it, then launch the apps with `-LakesideServer`:

```sh
python3 Tools/LakesideDemo/server.py                    # every booking is confirmed (201)
python3 Tools/LakesideDemo/server.py --reject android   # Android gets 422, as on the landing page
python3 Tools/LakesideDemo/server.py --port 8788 --delay-ms 500
```

```sh
tether launch com.example.LakesideDemo --restart -- -LakesideSignedIn YES -LakesideServer http://127.0.0.1:8787
adb reverse tcp:8787 tcp:8787        # once per emulator boot, so the emulator's 127.0.0.1:8787 reaches the Mac
tether launch com.example.lakeside --restart -- -LakesideSignedIn YES -LakesideServer http://127.0.0.1:8787
```

The app sends `POST /bookings` with a JSON body (listing, dates, guests, total, platform, attempt)
and the headers `X-Lakeside-Platform`, `X-Lakeside-Scenario` and `X-Lakeside-Attempt`. The
server answers 201 with `{"id": "LK-2048", "status": "confirmed", …}`, or 422 with
`{"error": "dates_unavailable", …}` when the scenario is `reject` or `--reject` names the
platform; `slow` waits three seconds. `GET /bookings` lists what it answered, `POST /reset` forgets
it, and each request is printed. An answer that is not 2xx shows "Booking failed"; no answer at all
(the server stopped, or `network_set_conditions` offline) shows "No connection".

Start Tether's network capture (`network_start`) before launching the app so its requests are
recorded; `network_requests` then lists `POST /bookings` with its status (201, or 422 with the
`reject` scenario), and `network_request` shows its headers and bodies.

On the iOS simulator `http://127.0.0.1:8787` is the Mac itself, with capture on or off. On an
emulator use `adb reverse` and the same URL. Without `adb reverse` an emulator reaches the server
at `http://10.0.2.2:8787`, but only while capture is off: with capture on, the request never gets
an answer (the app shows "No connection" and the request stays pending in `network_requests`).

## Prompts to try

The four tasks on the landing page, for an agent connected to Tether with Lakeside installed on an
iOS simulator and an Android emulator:

- **Checkout.** "Launch Lakeside on both devices signed in, with `-LakesideScenario reject` on
  Android only. Test checkout on iOS and Android: find Reserve, tap it on both, wait for the
  result and save a screenshot of any failure." Expected: iOS shows You’re booked!, Android
  Booking failed. With the server (`--reject android`) and capture on, `network_requests` shows
  `POST /bookings → 422` for Android.
- **Sign in.** "Launch Lakeside on both devices, sign in with sam@example.com and lakeside42, and
  wait for Lakeside Cabin." Expected: both show the listing.
- **Dark mode.** "Switch both devices to dark appearance, check the controls on the listing and
  run an accessibility audit." Launch Android with `-LakesideSmallSaveButton YES` and the audit
  reports the small Save to favorites target there only.
- **Offline.** "Launch Lakeside signed in with `-LakesideScenario offline`, tap Reserve, then Try
  again, and report both results." Expected: No connection, then You’re booked! With the server,
  use `network_set_conditions` offline instead, then restore it before Try again.

Useful one-liners: `wait_for` label `You’re booked!` or identifier `outcome_title`; `tap`
identifier `reserve`; `fill` fields `email` and `password` with `submit`.

More, for the newer parts:

- **Japanese.** "Switch the iPhone to Japanese, launch Lakeside signed in and check that nothing on
  the listing, Your trip and Stays is cut off." Expected: every screen in Japanese, $384 and
  LK-2048 unchanged.
- **Face ID.** "Launch Lakeside signed in with `-LakesideConfirm biometrics`, press Reserve and
  report what happens." Expected: Reserve reads Confirming…, the agent asks the person to look at
  the device, and the booking goes on only after a match.
- **Logs and crashes.** "Open `lakeside-demo://crash` in Lakeside and tell me what the crash
  report and the app's log say." Expected: `deep_link crash` in the log and a new crash report.

## Where iOS and Android differ

- Check in, its link and `screen=checkin` are on iOS only.
- Sign out is the button at the top of Stays on both, and House rules is the list's last row
  (on iOS under Check in).
- Android's reminder waits its five seconds in the app's process, so the notification is lost if
  the process ends before; iOS hands it to the system.
- The photo shown first is the cabin on iOS and the lake on Android (as on the landing page).
- The House rules screen's layout follows each platform's other screens.

## Files

- `iOS/`: the iOS app. `Sources/App` starts it, `Sources/Model` holds the options and the state,
  `Sources/Services` the booking, Keychain, files, notifications, location, camera, Face ID and
  logs, `Sources/Views` the screens; `Resources/` the Japanese texts, the permission reasons and the
  app icon; `Info.plist`.
- `Watch/`: the watch app's sources, its Japanese texts, its copy of the cabin photo and
  `Info.plist`.
- `WatchUITests/`: the watch app's [UI tests](#the-watch-apps-ui-tests).
- `Shared/`: what the iOS and watch apps share (the language).
- `Android/`: the Android app (manifest, resources, Java sources) and its Gradle project.
- `Project.swift`: the Tuist project for the iOS and watch apps.
- `Assets/cabin.webp`, `Assets/lake.webp`: the photos, copied into the iOS and Android apps by
  their builds.
- `Assets/house-rules.html`: the House rules page, shared by both apps.
- `Assets/trip-push.apns`: a remote notification for the iOS simulator.
- `Assets/checkin-code.png`: the code Check in reads.
- `build-ios.sh`, `build-watchos.sh`, `build-android.sh`: the quick builds.
- `server.py`: the booking server.
- `record.sh`: films Tether's clips (see below).
- `film-window.swift`: films one window for `record.sh`.
- `film-helper.swift`: lists a process's windows, and presses or slides the controls of one of
  them through Accessibility, for `record.sh`.

## Filming Tether's clips

`record.sh` films the recording at the top of Tether's README and the short clips made for its
landing page: the Debug build of Tether, running live (not its demo mode), mirrors a simulator
running Lakeside while the `tether` command drives it, and the script films Tether's window. The
header of `record.sh` says what each scene shows and what the script does, step by step.

```sh
Tools/LakesideDemo/record.sh                                  # rehearse the agent scene, no film
SCENE=all OUT=~/Desktop/clips Tools/LakesideDemo/record.sh    # film every clip
SCENE=hinge OUT=/tmp/clips TETHER_APP=/path/Tether.app Tools/LakesideDemo/record.sh
```

The scenes are `agent`, `requests`, `layers`, `hinge` and `themes`. Each writes `<scene>.mp4`
(1600 × 1014, 30 fps, H.264, no sound, under about 2.5 MB, looping) and `<scene>.webp`, a still
of the same size, to `OUT`. Each clip runs from a mark the script sets as the scene starts to one
after it ends; a scene that took longer than 8 s plays evenly faster, so the agent's steps keep
their order and their real proportions. The `agent` scene also writes `agent-sign-in.webp`, the
whole scene at the speed it happened as an animated WebP (1500 × 950, 15 frames a second), which
is the README's recording (`App/Screenshots/agent-sign-in.webp`).

The script creates its own simulators (`TetherTest-LakesideFilm`, an iPhone 17 on iOS 26, and
`TetherTest-LakesideFilmDuo`, an iPhone Duo) and deletes them when it ends. It renames them "Test
iPhone" and "Test iPhone Duo" for the window's title, hides Tether's device sidebar and keeps its
device canvas closed (both would show this Mac's other devices), pins the status bar to 9:41 and
never shows the home screen. Tether is filmed in its default theme (the `themes` scene changes it
through Settings) with times and numbers in English formats, whatever is set on this Mac. The
script puts the Debug app's preferences back as they were when it ends.

`film-window.swift` makes the film from screenshots of the window, up to thirty a second, rather
than from a capture stream: while a stream films a window, macOS draws a sharing badge over its
close, minimize and zoom buttons. `window-helper.swift` finds Tether's window and saves and restores the Debug app's preferences. The process
running it needs Screen Recording and Accessibility permission, and ffmpeg with libx264, cwebp and
img2webp (Homebrew's `ffmpeg` and `webp`).

## Photo credits

Both photos come from Unsplash and are used under the
[Unsplash License](https://unsplash.com/license), cropped from their 2400-pixel-wide renditions to
1400 × 1600 and compressed to WebP. The watch app carries `Watch/Resources/cabin.jpg`, a smaller
JPEG of `cabin.webp`, because watchOS 10 simulators cannot decode WebP.

- `cabin.webp`: the boathouse on Lago di Braies, by
  [Luca Bravo](https://unsplash.com/photos/zAjdgNXsMeg)
  (<https://images.unsplash.com/photo-1470770841072-f978cf4d019e>)
- `lake.webp`: boats on the Pragser Wildsee, by
  [Pietro De Grandi](https://unsplash.com/photos/T7K4aEPoGGk)
  (<https://images.unsplash.com/photo-1501785888041-af3ef285b470>)
