# TetherPrompts

Recognises system prompts and app alerts in a device's accessibility tree (`UIElement`, what
`DeviceSession.uiTree()` returns), watches a session for them, and answers them by tapping a
button. Depends only on `TetherCore`.

- `PromptRecognizer.recognize(_:)` → `Prompt?`: kind, permission, app, title, message, buttons
  with roles and frames, layout, `needsPerson`, `matchedText`.
- `Prompt.button(for:)` → the button an answer taps (`accept`, `dismiss`, a role or a label).
- `PromptResponder.answer(_:to:)` taps it through the session and confirms from fresh trees
  that the prompt went away (or reports the prompt that followed).
- `PromptWatcher.events()` → `.appeared(Prompt)` / `.disappeared(Prompt)`, once per prompt.
- `TetherPromptsTesting.ScriptedPromptSession`: a `DeviceSession` whose screen is a list of
  trees and changes on a tap.
- `tether-prompts`: the same from a terminal, on a tree saved by `tether-sim ui --json`.

## What the simulator shows (iPhone 17, iOS 26.3)

- A **system prompt** (permissions, "Open in") makes SpringBoard the frontmost process. The
  tree's root is an `Application` with no label, and nothing of the app is in it: just the
  alert's texts and buttons and the status bar. The prompt persists if the app is terminated.
- An **app alert** keeps the app's root (labelled with the app's name) but hides the app's
  content: the tree holds the alert and the status bar.
- **Alert geometry**: texts 260 pt wide at x 71, buttons 48 pt tall, either a pair of 140 pt
  (negative left) or a column of 288 pt (negative last).
- **Photos and Calendars** draw a preview between the text and the buttons, with its own texts
  outside the alert's width. **Contacts** asks twice: an alert ("Continue" / "Don't Allow"),
  then a full-width sheet ("Select Contacts" / "Share All N Contacts") with no refusal.
- A SwiftUI **confirmation dialog** is a centred menu over a "dismiss popup" region
  (`PopoverDismissRegion`), without a Cancel button; dismissing taps outside the menu.
- **Face ID**: the scan HUD is not in the tree at all (only the app's uncovered elements are).
  No "allow to use Face ID" prompt appears on the simulator. Enrol and match from the command
  line: `xcrun simctl spawn <udid> notifyutil -s com.apple.BiometricKit.enrollmentChanged 1`,
  `… notifyutil -p com.apple.BiometricKit.enrollmentChanged`, then
  `… notifyutil -p com.apple.BiometricKit_Sim.pearl.match` (or `pearl.nomatch`).
- **Bluetooth** reports allowed without asking; **local network** never asks.

## How recognition works

Structure first (`Recognizer.swift`):

1. Ten or more buttons labelled with a single digit ("2 ABC") are a passcode keypad.
2. An element with the role `Alert`, `Sheet` or `Dialog` (what XCUITest reports on an iPhone)
   is the prompt.
3. Otherwise, action buttons (40–64 pt tall, at least 90 pt wide, below the status bar) are
   grouped into same-size rows and same-width columns; the lowest group centred on the screen
   is the prompt's. In an app's tree it must be narrower than 300 pt and have centred text just
   above it (so a full-width "Continue" on an onboarding screen is not an alert); in
   SpringBoard's tree full-width sheets count, and all text above within the buttons' width is
   the prompt's.
4. A secure text field in a system prompt makes it an Apple Account (password) request.
5. With no button group, SpringBoard text naming a prompt that needs the person (Face ID,
   purchase, passcode, Apple Account) is still reported.

Then text (`Vocabulary.swift`, `PromptVocabulary.english`): phrases in the title or message name
the permission or kind, a name in quotes is the app, and button labels map to roles. Matching
ignores case, curly quotes and the ellipsis character.

### Other languages

Add a `PromptVocabulary` and pass `PromptRecognizer(vocabularies: [.english, .german])`. On a
device in a language no vocabulary covers, prompts are still found but `matchedText` is false:
system prompts are `.systemAlert`, app ones `.appAlert`/`.appActionSheet`, roles are `.other`,
and the passcode keypad and password field still come out as `.passcode` and `.appleAccount`.
Face ID scans and purchase sheets, known only from their words, are then **not** flagged as
needing the person, so Automation must answer only prompts with `matchedText`. Accept and
dismiss fall back to positions: in a pair, dismiss is the left button and accept the right; in a
column, dismiss is the last; accept on a column of three or more, or on an app's own alert, is
ambiguous and needs a label.

## Accept and dismiss

| Kind | accept | dismiss |
|---|---|---|
| location | Allow While Using App | Don't Allow |
| photos, calendars | Allow Full Access | Don't Allow |
| contacts | Continue, then Share All N Contacts | Don't Allow (step 2: Select Contacts) |
| tracking | Allow | Ask App Not to Track |
| other permissions, VPN | Allow (or OK) | Don't Allow |
| allow paste | Allow Paste | Don't Allow Paste |
| profile | Allow | Ignore |
| open in app | Open | Cancel |
| app alert | the one button that is not Cancel, else a label is needed | Cancel, else a lone button |
| app action sheet | a label is needed unless one action | tap outside the menu |
| Face ID/Touch ID, passcode, Apple Account, purchase | refused: `PromptError.needsPerson` | refused |

Location accepts with **While Using**, not **Allow Once**: a one-time grant lapses when the app
goes to the background, so the prompt would return in the middle of an agent's run. Pass the
role `allowOnce` (or the label) for the other.

## Watcher cost

One `uiTree()` read per interval plus a walk of the tree. The interval starts at 1 s, doubles
up to 4 s while the tree is unchanged, and returns to 1 s on any change or while a prompt shows.
A simulator read takes 0.5–1 s of its accessibility service. Failed reads are skipped; the
stream ends when the device cannot read its tree.

## tether-prompts

```
tether-sim ui <udid> --json > tree.json
tether-prompts recognize tree.json         # or --json, or read from stdin
tether-prompts answer accept tree.json     # "tap <x> <y>" and the button
tether-prompts answer allowOnce tree.json
tether-prompts answer "Don't Save" tree.json
tether-prompts element status-camera tree.json
```

Exit status: 0 done, 1 usage or unreadable tree, 2 no prompt, 3 needs the person, 4 no button
fits.

## Live check

`Fixture/live-check.sh [--record <dir>]` builds the fixture app (one button per permission, app
alerts with two and three buttons, an action sheet, Face ID, the `tetherprompts` URL scheme, a
label per permission), creates `TetherTest-Prompts`, and in one `Scripts/with-simulator.sh`
session triggers, recognises, answers and checks each prompt from the app's labels, then
deletes the simulator. `Tests/TetherPromptsTests/Fixtures/live` holds the trees it recorded.

Recognised from text and structure only, never seen on a simulator: passcode, Apple Account,
purchase, Allow Paste, VPN, profile, the Face ID permission and scan, location Always, local
network, Bluetooth, motion, critical alerts. The tests use made-up trees for them.
