# The `tether` command

`tether` runs the tools Tether gives an agent from a shell, a script or CI. It talks to the Mac app,
or to the [standalone host](standalone.md) on a Mac without it. Install it from Settings ▸ Agents
in the app, or with Homebrew or npm as the standalone guide says.

Tether Nightly installs `tether-nightly`. Use that command in place of `tether` in the examples
below to work with Nightly. For example, `tether-nightly app quit` leaves stable Tether running.
Each command saves its own `connect` address. Explicit overrides such as `--socket` and
`TETHER_URL` still take precedence.

For a CI runner or developer machine that only needs a remote fleet, install
[`tether-fleet`](fleet-cli.md) instead. It does not run a hub, start Tether or use a local
MCP socket. Its [host checks and setup](fleet-cli.md#check-a-host-locally) work on the machine
where you run them, not the remote hub. The `tether hub`, `tether flow run --hub` and
`tether mcp fleet` commands still work.

## Install two local builds

`tether install-pair Notes.app notes.apk --ios-device "$SIM" --ios-id com.example.Notes --android-device "$EMU" --android-id com.example.notes`
requires two exact IDs. Unset `TETHER_DEVICE` first. Use a local socket. Tether stages private
copies without symlinks and checks the simulator bundle's platform, executable and ID and
the APK manifest's package before installing either one. Each device gets its own approval
request under the host policy. If the second install fails, the first stays installed.
Inspect the recipients before trying again.

## A sample of the commands

```sh
tether devices
tether elements --refs                        # the screen as text with @eN element refs
tether tap @e2 --settle                       # tap and wait for the UI to settle with a diff
tether scroll down --distance 0.4 --stop-before-lift  # pause before lifting to reduce glide
tether wait-for "Welcome" --within 20
tether screenshot -o shot.png
tether watch                                  # the live screen in the terminal, to click and type in
tether record start --index                   # record with a frame/input timeline sidecar
tether record changes movie.mp4               # inspect recordings offline (frame, diff, changes)
tether buffer start --seconds 15              # opt-in rolling frame history
tether permissions grant notifications com.example.app
tether camera placeholder                     # animated test pattern, mirror mode, or movie capture
tether ca-debug color-blended on              # Core Animation debug overlays & memory warnings
tether add-media photo.png                    # import photos/videos into Photos or Android's gallery
tether copy                                   # copy the device's selection and print it
tether clipboard get | pbcopy                 # the device's pasteboard text; `set` or `send` writes it
tether fold half-open                         # an iPhone Duo simulator
tether toggle-keyboard                        # show or hide a simulator's on-screen keyboard
tether device-settings set appearance dark    # appearance, text size, accessibility options
tether device-settings set airplane-mode on   # an Android device off the network, until set off
tether location set 51.5007 -0.1246           # or play a route, then clear
tether status-bar clean                       # 9:41 and full bars, for screenshots
tether push com.example.app --title Hello     # a push notification on a simulator
tether defaults com.example.app               # what the app saved in UserDefaults
tether emulator duplicate "Pixel 9" "Clean"   # copy, edit or wipe a stopped emulator
tether restart "Test iPhone"                  # a simulator or emulator, off and on again
tether shutdown --all                         # every simulator and emulator Tether started (asks first)
tether erase "Test iPhone"                    # every app and all its data (asks first)
tether snapshots save "Signed in"             # a running emulator's state, to load back later
tether audit --largest-text                   # accessibility problems on this screen
tether views tree --depth 4                   # live UIKit views of apps with LookinServer
tether logs --level error --last 60
tether network requests --status error        # recorded HTTP and HTTPS traffic
tether build-run MyApp.xcodeproj --scheme MyApp
tether simulator run -- ./ui-tests.sh         # a temporary simulator for one job
tether headless --device-set /tmp/sims        # no window; approvals in the terminal
tether serve --demo                           # standalone daemon without Tether.app
tether serve --device-sessions                # keep each device for one person at a time
tether serve --device-sound                   # let paired browsers hear simulators and emulators
tether release "iPhone 17"                    # the agents are done with a device
tether control on "Test iPhone" --team ABCDE12345  # let the standalone host control a real iPhone
tether join                                   # put this Mac's own simulators in a fleet (docs/fleet-macs.md)
tether serve --hub https://fleet.example.com --hub-token-file ~/.config/tether-hub-token
                                              # join a team's fleet hub (docs/fleet-macs.md)
tether lab enroll <id> --tags ci              # lend a real phone to the fleet's agents (docs/fleet-lab-phones.md)
tether hub serve --join                       # run a fleet hub with this Mac joined
tether hub init --join --service              # set up a fleet hub, its administrator and its service
tether hub admin init                         # set up individual accounts on the hub machine
tether hub invite add "Design team"           # shared access on a hub without accounts
tether hub status                             # the hub's Macs, their load and devices
tether flow import --from maestro tests/mobile/  # convert local suites; check reports for gaps
tether flow import --from xcuitest LoginTests.swift  # offline review only; also espresso or appium
tether flow run .tether/import/home.report.json --promote-import home.py --reviewed-import "$REVIEWED_CHECKSUM" --hub "$TETHER_HUB_URL" --build 7 --parallel 1 --capabilities single_use
tether flow check smoke.yaml                  # validate a flow without connecting
tether flow run smoke.yaml --device "Test iPhone" --junit results.xml
tether flow run flows/*.yaml --hub https://hub.example.com --build 42 --parallel 3 --admission-timeout 90
tether clear-app-data com.example.Notes --device <id>  # permanently clear one test app's data after approval
tether mcp fleet https://hub.example.com       # read fleet reports over stdio, with a view token
tether mcp replay --device <id>                # allow one local virtual device to be driven by flows
tether remote browser                         # a link and a code for remote control in a browser
tether remote clients                         # list browsers connected to tether serve
tether remote rotate                          # replace the pairing link, keeping current sessions
tether remote disconnect <id>                 # revoke one browser pairing
tether remote disconnect --all                # revoke all browser pairings
```

`tether devices` adds a note under the table for simulators whose runtime has no shared cache
(they use several times the memory and start more slowly), and for those that need a restart to
use one just built. `tether sim-cache` lists the installed simulator runtimes with their shared
caches, `tether sim-cache build <runtime or simulator>` builds one (Tether asks you first; a few
minutes and about 4 GB), and `tether sim-info [device]` says whether a simulator runs slim and
whether its runtime has a cache. `tether restart <device> --slim` or `--full` restarts a
simulator the other way. See [Shared cache](devices.md#shared-cache).

For [direct fleet runs](flows.md#run-on-a-fleet), set `TETHER_HUB_API_TOKEN` to a device control
token. An optional, separate `TETHER_HUB_RUN_TOKEN` records results on the same hub.
For a dedicated iOS or iPadOS 18.5+ simulator, or an Android emulator whose Mac [offers
tiers](fleet-sessions.md#service-tiers-of-android-emulators), `--service-tier stock|lean|slim`
overrides the Mac's boot preference. `--keep push,photos` retains features under `lean` or `slim`. Changing the
tier or feature list restarts the device before the run.
See [Running a flow](flows.md) for the file format, private inputs, reports, [live sharing](flows.md#sharing-a-live-run) and flow exit codes,
and [A fleet](fleet.md) for team access, builds, reviews and the separate
[fleet MCP server](fleet-runs.md#read-reports-from-an-agent). The latter uses
`TETHER_HUB_API_TOKEN`, never the saved remote device connection. It reads reports by default.
Only with permission, [enable remote device control](fleet-device-control.md#control-a-virtual-device-from-an-agent)
with `--allow-devices` and a separate device control token. This includes [fleet replay](flows.md#replaying-on-a-fleet-device)
from inline YAML; `--allow-flow-files` also permits reading local flow files. To let a trusted
agent [request library installs](fleet-device-control.md#installing-from-an-agent), add `--allow-installs`.
For [in-memory flow capture](flows.md#capture-a-fleet-agents-steps), use `capture: true` when
connecting. For verification, enable `--allow-installs` and `--allow-clear-state`. Get Mac
approval for the installation on this hold and for each reset.
Fleet MCP can also list explicitly shared sessions in [Live Grid](fleet-device-control.md#share-with-everyone-on-the-team).
Add `--live-grid` to `--allow-devices --share-live` only with permission to
show the entire screen and redacted steps to every signed-in teammate.

To [watch the held device](fleet-device-control.md#watch-a-fleet-agent), add `--share-live` only with permission
to show the unredacted screen to signed-in teammates with the link. Watch shows capture and
verification progress. Adding `--share-verified-flows` with `--allow-clear-state` and
`--share-live` also shares capture names and verified YAML, including non-secret input.
The separate [replay server](flows.md#replaying-one-flow-from-an-agent) can perform actions;
configure it only for an agent trusted to control the selected test device. Its optional
[`--watch-hub` setting](flows.md#watching-one-agent-replay) allows live screen sharing.

## Request an unlock

`tether unlock` unlocks a real iPhone or iPad with the passcode saved on this Mac:

```sh
tether unlock --device "Test iPhone"             # use the saved passcode, or ask a person
tether unlock --device "Test iPhone" --enter     # type the passcode here, without saving it
tether unlock --device "Test iPhone" --remember  # type it here and save it behind Touch ID
tether unlock --device "Test iPhone" --remember-without-touch-id
tether unlock --device "Test iPhone" --status    # is it locked, and how is its passcode saved
tether unlock --device "Test iPhone" --forget    # remove the saved passcode from this Mac
```

A passcode saved with Touch ID needs a fingerprint at this Mac each time. One saved without it
needs your approval each time an agent or a command uses it, unless you let agents use it in
Settings. `--allow all` does not cover that approval; `--allow unlock_device` does. With nothing
saved, Tether asks the person at the Mac to unlock the device, or asks for the passcode in this
terminal when nobody is there.

The passcode can have any length up to 128 characters and contain letters and symbols of a US
keyboard. It is not shown while you type, and Return alone declines. It is sent to the device once:
if the device stays locked, Tether does not try again and does not save it. No option takes a passcode, and Tether never asks for one through `--url` or a hub: enter it
on the Mac that has the device, or on its browser page.

A device that is not locked but shows a prompt for its passcode, as iOS does before it lets Tether's
test runner start, takes it from the same commands. `--status` says when there is such a prompt.

Agents have the same command as the tool `unlock_device`. They see whether the device was
unlocked, never the passcode, and cannot supply one.

With `tether serve --browser-saved-passcodes`, every paired browser that may control a device can
unlock it with a passcode saved without Touch ID. Without it, only a browser where the passcode was
entered to be remembered can. It cannot be combined with `--hub`: devices of a fleet have no unlock. See [Unlocking an iPhone or
iPad](devices.md#unlocking-an-iphone-or-ipad) for the Mac app and the browser page.

## Targeting elements

Use the accessibility label, an identifier or a ref from the last snapshot. A standalone label
tries an exact match first, then a substring. Combine a label with a role, identifier or state to
match all those fields on the same element. An assertion always uses exact fields, ignoring case
and accents. It checks immediately and exits unsuccessfully if the condition is false.

```sh
tether scroll down --inside '#inbox' --until '{"label":"Receipt","role":"Button"}' --max-passes 6
tether wait-for Receipt --role Button --state enabled
tether assert enabled Receipt --role Button
tether tap Receipt --role Button --state enabled
tether slider Volume --value 75
tether picker @e2 --value 9 --return-ui
tether drag @e1 @e2 --hold 600
```

`scroll --until` drags without momentum, so each read sees the content at rest. A target the
tree already places beyond the edge is brought to the middle in one drag, whichever way it lies;
otherwise the list is paged through with overlap, so no row is skipped. When the content stops
moving, the command fails and says which end it reached instead of using up `--max-passes`.

`visible` checks the element's position in the visible area, including scroll containers and
known overlays. `exists` also accepts offscreen nodes. `hidden` accepts a missing or obscured
node and `absent` requires no match in the tree. State predicates include `enabled`, `disabled`,
`selected`, `focused`, `checked` and `unchecked`. For a value check, use
`tether assert exists --id total --value '42'`.

Scroll checks the target before the first swipe. It stops when the target appears, the list stops
moving or it reaches the swipe limit (default 10, maximum 50). Both ends of a drag are resolved
on one live tree. The slider command needs a horizontal slider with a readable percentage or
normalized value. It checks the result within one percentage point. The Mac and browser inspectors
offer these actions in **Accessibility → Elements**.

On iOS Simulator, `picker` accepts a current `PickerWheel` ref or selector. It checks the
wheel before each touch and verifies the final value. Give the exact row text or a leading
integer. For text rows, add `--direction next` or `--direction previous`. It stops after 12
changes by default (`--max-steps` accepts 1 to 60). A failed call may have changed the
selection. Read the wheels again and check the whole time before saving.

## Gestures, keyboard layouts and replay

```sh
tether gesture rotate --degrees 90
tether gesture pan --dy -100
tether gesture transform --degrees -45 --scale 1.5 --dx 20
tether gesture path --samples '0:100,200:200,200 150:90,220:210,180 400:80,230:220,170'
tether fold --keyframes '0:0 1000:90 2000:180'
tether type --layout fr "Café à Paris"
tether key-sequence cmd+a delete tab
tether tap "Sign In" --save-script smoke.jsonl
tether assert visible Welcome --save-script smoke.jsonl
tether replay smoke.jsonl --device "Test iPhone"
```

A path sample gives the time in milliseconds and one or two points on the upright screen.
Keep the same finger count throughout. Paths accept up to 1,024 samples. A fold sequence takes
2–32 pairs of milliseconds and degrees on a device with a controllable hinge. Both start at zero
and run for up to 60 seconds. A slow display change can delay the next fold.

Hardware typing uses the active Apple keyboard layout. Match it with `us`, `fr`, `de` or `gb`.
The command checks the entire string before typing. A key sequence accepts up to 200 presses.
In the browser, use **Settings → Hardware Keyboard**. On the Mac, choose **Accessibility →
Elements** for hardware typing, key sequences and two-finger gestures. The Mac also has a
hinge timeline editor in **Device → Posture**.

`--save-script` appends the successful call and its arguments as plain text. Potentially sensitive
input, including `type` and `fill` inside `steps`, also needs `--save-script-input`. Leave
recording off for secrets. To record steps for several devices, save one device's
commands and choose the recipient each time you replay them.

A hand-written `run_on_devices` call names its own recipients. It can be the only
step in a regular replay with no `--device` or `TETHER_DEVICE`. The host verifies
each selection before sending commands. Recording, appending to that file, mixing
it with other steps and streaming it are refused.

The current host checks the selected device when replay connects, including for streamed
input. The script can restart that device and continue when the host verifies the same
simulator or emulator. Listing devices during startup keeps the selection. A replacement
stops the script, even if it uses the same name and ID. Direct commands waiting for
a device and batch steps waiting for approval also keep their original selection.
When names match, check the ID in the prompt. Use labels or identifiers that will still be valid. Replay asks for
the usual approvals and stops at the first failure. Only replay files you trust.

For an interactive client, `tether replay - --stream` keeps one session open. Send one
complete tool call per line. Each newline commits that step, and the CLI flushes one JSON
result before reading the next step. The CLI rejects an unfinished line at EOF. Earlier
steps may have run when a later line fails. Send only trusted, validated actions.

```jsonl
{"tool":"tap","arguments":{"identifier":"settings","wait_for":{"label":"Account"}}}
{"tool":"tap","arguments":{"label":"Account","return_ui":true}}
```

If the steps are known in advance, `tether batch steps.json` accepts an object like this.
A failed condition stops the batch. The last action must be one that can return the screen.
The first text block contains the verified final action and UI, followed by earlier results.
The UI is text, one element per line; with `--json`, or `"format": "json"` on the last step, it
is JSON.

```json
{
  "steps": [
    {"tool":"tap","arguments":{"identifier":"settings"},"wait_for":{"label":"Account"}},
    {"tool":"tap","arguments":{"label":"Account"},"wait_for":{"label":"Account details"}}
  ],
  "return_ui": true
}
```

A step can also depend on the screen. `when` runs it only if an element condition holds on a
live read taken right before the step (the same fields as `wait_for`, with `gone`, judged once
unless it has a `timeout_ms`); otherwise the step is skipped, the result says so, and the batch goes
on. `repeat_until` runs a step again until its condition holds, at most `max_times` (1 to 20). The
condition is judged before the first run, so a step whose condition already holds runs zero times.
After each run the screen is read until it has changed and come to rest; a run that leaves it
unchanged stops the batch instead of sending the input again. With `return_ui`, a batch whose last
step was skipped or repeated returns the live screen that decided it, marked `skipped=true`
(`"skipped": true` in JSON) for a skipped step.

```json
{
  "steps": [
    {"tool":"tap","arguments":{"label":"Not Now"},"when":{"label":"Not Now","role":"Button"}},
    {"tool":"tap","arguments":{"label":"Wi-Fi"},"when":{"label":"Wi-Fi","value":"0"}},
    {"tool":"tap","arguments":{"label":"Next"},"repeat_until":{"label":"Get Started","max_times":5}}
  ],
  "return_ui": true
}
```

For several actions on the screen you have just read, `tether steps` (the `run_steps` tool) is
shorter. It takes one command per line, from a file, from standard input with `-`, or with
`--text`:

```sh
tether steps --text 'fill #email "someone@example.com"
fill #password "example-password"
tap "Sign In"'
```

The commands are `tap <target>`, `fill <target> "<text>"`, `type "<text>"`, `back`,
`hide_keyboard`, `scroll <down|up|left|right> [until <target>]`, `wait <target> [value "<text>"] [gone]`,
`alert <accept|dismiss|"button label">` and `launch "<bundle id or app name>"`. A target is
`#identifier`, a ref such as `@e3` from the last screen read, or a `"quoted label"`; quoted text
takes `\"`, `\\` and `\n`. Blank lines, Markdown fences and leading bullets or numbers are
ignored. The result repeats the text of a `fill` or `type` only when it went into a field that is
not for a password, and writes `(text hidden)` otherwise. Every line is read before anything runs: one line that is not a command refuses the
whole text, and nothing is done. Each command runs as the tool it stands for, with that tool's
approvals and its entry in the activity feed, and consecutive fills go out as one fill.

The commands are meant for one page. After each command Tether compares the screen the action
left with the one before, and stops, without an error, when it is no longer the same page:
another app is in front, the screen's title changed, or most of the elements it identified by
name have gone or are new (for a scroll, only what stays outside the scrolled list counts).
A tap or fill whose element is missing or disabled stops the run before it. A command that
fails stops the run with an error, and nothing is sent again. The result has one line for each
command that ran, the line where it stopped, and the screen as text with refs, so the next
commands can be written from it.

Three commands say themselves that another page follows: `launch`, `back`, and `wait <target>`
without `gone`, which names something the next page shows (with `value "<text>"`, an element that holds
that value). A `wait` runs even after a command that left
the page, and the commands after any of them run on the screen it ends on, each tap or fill
only if its element is there:

```sh
tether steps --text 'tap "Continue"
wait "Payment"
fill #cardholder "Someone Example"'
```

Add `wait` only when the next screen takes time to appear, and `wait <target> gone` only for
something known to disappear, such as a spinner or a sheet.

A run that crosses pages this way may come to a page and leave it again. The result then also
tells what that page showed when the run left it (its elements, without refs, because nothing
can act on them any more), between the commands and the screen the run ends on, so a value on
a page along the way can still be read. The page the run starts on is not told again.

### The same steps on several devices

Repeat `--device` to run the commands on 2 to 8 booted devices at the same time (the
`run_on_devices` tool). When names match, check the exact ID in each approval.
A device that disappears and returns under the same ID needs a new run.

```sh
tether steps login.txt --device 'Test iPhone' --device 'Test Pixel'
```

Each device gets its own run with the checks above. A device that stops or fails does not end the
others. The answer starts with one line per device and then has what each one did and its screen.
The command exits with an error when any device failed. Refs are refused here, because a ref
belongs to one device's screen.

An agent can also give a device commands of its own, for an app whose identifier or labels differ
between iOS and Android. Ask it for a goal on several devices in plain words, such as "Log in on
the iPhone and the Pixel", and it should choose this tool itself: the server's instructions, the
tool's description and the [agent skill](../Core/crates/tether-cli/skill/tether/SKILL.md) all
point it there. To run a saved test on several devices, use
[`tether flow run --each-device`](flows.md#every-file-on-every-device).

On x86-64 Linux, `tether serve --no-web --android-only --boot-avd left=phone@android-35`
starts a [private Android emulator](standalone.md#private-android-emulators). Wait for the boot
result and use the exact ID with `--device`.

### Handing a goal to a model

`tether goal` (the `run_goal` tool) takes a goal in words instead of commands. Tether reads the
screen and asks a small, fast model to write `tether steps` commands toward the goal, runs each
reply as `tether steps` would, shows the model what happened and the new screen, and repeats until
the model writes `done "<answer>"` or `handoff "<why a person is needed>"`, or runs out of replies:

```sh
tether goal "Sign in as someone@example.com with password example-password, open Trips and report the first trip's dates" \
  --app com.example.app
```

The result starts with a status (`done`, `handoff`, `step_limit`, `failed`, `declined`, `taken`
or `model_error`), then the answer, every command that ran by reply, and the screen with refs.
`--max-steps` caps the replies (15 by default, 40 at most); raise `--timeout` for a goal that may
take more than five minutes. The model's `wait` commands run only for something the goal names or
a screen has shown it, so name in the goal what a slow step ends on ("until Paid shows").

A goal has ten minutes from the moment it takes its turn on the device,
including model startup, approvals and every reply. A longer client
`--timeout` cannot extend that limit. When time runs out, Tether stops
requesting commands and cancels the current one. An action already sent
can finish. Tether keeps the turn until that action settles, so the error
can arrive later. A timeout returns `Status: timeout` without a screen or
replay script. Inspect the device before continuing. Never repeat an action
whose outcome is uncertain.

A goal that ends `done` also returns the commands that reached it as one text for `tether steps`,
and `--save <file>` writes that text to a file, so the same steps can be done again without a
model:

```sh
tether goal "Sign in as someone@example.com with password example-password and open Trips" \
  --app com.example.app --save flows/sign-in.steps
tether steps flows/sign-in.steps
```

The file name must end in `.steps`. The file holds the commands as they ran, whatever they typed
included, passwords too, so Tether creates it readable only by you (mode 0600). An existing file is
replaced only when it is a regular file of yours with no other name and no permission for anyone
else; a symbolic link is never followed, and a file others could read is refused before the model
starts. The commands are written with the app's launch first and a `wait` for the new page's title
(or another element only it has) wherever the model went on from a page a command had just opened,
to another app included. A ref is written as its element's identifier or label. `tether steps`
stops, without an error, where a screen is not what it was that time; hand the goal to the model
again from there. It repeats the actions, not the answer: read what the model reported from the
result of `tether steps`, which tells what each page the run passed showed and returns the screen it
ends on. Nothing is written for a goal that ended another way, or when a command named its element
by a ref that no identifier or label stands for.

It is off until the person turns it on: in the Mac app, Settings ▸ Agents ▸ Goals ▸ "Let Agents
Hand Goals to a Model"; with `tether serve`, the same switch in the paired browser page's Settings ▸
Agents, or `tether serve --run-goal` to start with it on. Both list Claude Code, Codex and
Antigravity and say whether each one's program was found. Agents cannot change the setting, and an
agent sees a change the next time it connects.

Tether never asks for an API key: the model is a small one of the agent that asked, run through
that agent's own command-line program and the subscription it is signed in with, in an empty
folder, to answer in text and use nothing else. How closely Tether can hold each program to that
differs. Claude Code runs with no tools, no MCP servers and none of the person's settings, memory
files or hooks, and the goal stops if the program reports a tool or a server. Codex runs with its
shell, web search, browser, apps, plugins and hooks off, every MCP server the person set up off,
and a read-only sandbox, and Tether refuses its requests to run anything; Tether cannot check that
no built-in tool that only reads, such as an image viewer, is left. Antigravity runs with no MCP
servers and no way to reach files or a terminal through Tether, its requests for permission are
refused, and the goal stops as soon as the model starts a tool, though a tool the program runs
without asking may have begun by then. The text of each screen the model works on goes to that
agent's vendor as part of the person's use of it.

That use is the person's own. Each reply of the model counts against the limits of their plan
with that vendor, and the vendor's terms for its program decide whether another tool may run it
this way. The terms differ from one vendor to the next and change, and Tether cannot check them:
read the ones for the agents you use before turning the setting on. `run_steps` and
`tether steps` start no model and no vendor program, so none of this applies to them.

| Agent | Program | Model |
| --- | --- | --- |
| Claude Code | `claude` | Haiku, medium effort |
| Codex | `codex` | Codex's small model, medium effort |
| Gemini in Antigravity | `agy` (or `antigravity`, as some installs name it) | Gemini's small, fast model |

An MCP client is recognised by the name it gives when it connects, and any other agent is not
offered the tool. `tether goal` uses Claude Code's model when Claude Code runs it; from Codex or
Antigravity, pass `--agent codex` or `--agent antigravity`, or set `TETHER_AGENT`.

Tether looks for each program in `~/.local/bin`, `/opt/homebrew/bin`, `/usr/local/bin` and then
on `PATH`. A file named `run-goal.json` in Tether's Application Support folder
(`~/Library/Application Support/dev.tether.Tether/`, or the state folder of `tether serve`), or the
file `TETHER_RUN_GOAL_CONFIG` names, changes a program, a model or an effort without a rebuild,
and is read again for every goal:

```json
{
  "codex": {"model": "a-model-name", "effort": "low"},
  "antigravity": {"program": "/Users/someone/bin/agy"}
}
```

The keys are `claude_code`, `codex` and `antigravity`, each with any of `program` (an absolute
path), `model` and `effort` (an empty effort sends none). Codex and Gemini agents are told to
prefer `run_goal` for a task of several steps and `tether steps` for actions they already know,
in the server's instructions and at the start of the tool's description; Claude Code drives the
tools itself.

## Device and simulator controls

| Command | Where and what it changes |
| --- | --- |
| `tether biometric face-id enroll`, then `tether biometric face-id match` | iOS simulator with the matching sensor. Also accepts `touch-id`, `nonmatch` and `unenroll`. |
| `tether alert`, then `tether alert accept` | Apple alerts or recognized Android system permission dialogs. Check the available choices first. |
| `tether timezone Asia/Singapore` | Android or iOS simulator. Use `reset` to restore the default. Relaunch simulator apps to pick up the zone. |
| `tether radio wifi off` | Android. Also accepts `bluetooth`, `airplane` and `mobile-data`. Use USB before disabling a wireless connection. |
| `tether clear-app-data com.example.app --device <id>` | Android package or developer-installed iOS simulator app. Keeps the app installed. On iOS it preserves Keychain and shared groups. |
| `tether split-view left`, then `tether split-view status` | Supported iPad or open iPhone Duo in landscape. Choose the second app separately. Use `swap` or `full-right` to change the layout. |
| `tether sim-clone "Test iPhone" "Test Copy"`, `tether sim-erase "Test Copy"` | Shut-down Apple simulators. Cloning copies data. Erasing resets content and settings while retaining the device. |
| `tether contacts import people.vcf`, `tether contacts list`, `tether contacts clear` | iOS simulator contacts. Clearing removes the whole address book. |
| `tether photos clear` | iOS simulator photo library. Items may remain in Recently Deleted. |
| `tether notifications list com.example.app`, `tether notifications clear com.example.app` | Delivered notifications for one iOS simulator app. |
| `tether media-feed --front face.mov --back road.mov --bundle-id com.example.app` | Independent front and rear images or looping videos in a simulator app. |
| `tether media-feed --audio voice.wav --bundle-id com.example.app` | Loop a PCM WAV through `AVCaptureAudioDataOutput`. Use `tether media-feed --stop` to stop all inputs. |

See [simulated media](../Packages/TetherSimulator/SimCamera/README.md) for capture API support.
Local files must be readable by the host running Tether.

## Every tool, and what an exit status means

Every tool has a command of its own, and `tether <command> --help` shows an example. `tether tools`
lists the tools, `tether tools <tool>` shows one with its arguments and `tether call <tool>
key=value …` runs any of them by name. The clipboard commands work on Android emulators and on iOS
and iPadOS simulators. [remote.md](remote.md) says when a simulator's clipboard is left alone.
Exit status 1 means a tool failed and 3 means the server is unavailable. A script should stop
when a person declines an approval (4) or nobody is there to approve (7).

A single MCP call can send input, wait for an expected change and return the screen that
matched. For example, a tap can wait until the app reports a saved item.

```json
{"identifier":"save","wait_for":{"identifier":"save","value":"Saved"},"return_ui":true}
```

The returned screen is text, one element per line with its ref. Add `"format": "json"` to read
it from a program.

Wait only for something you have already seen on screen or that is documented, and never guess the
labels of a screen you have not seen: without `wait_for`, `return_ui` returns whatever the next screen is.
Choose a condition that only becomes true **after** the action. A control that was
already present can match immediately. With asynchronous content such as a web view,
the display can be quiet while the page is still loading. Use `wait_for` on the new content
before relying on a returned screen. `return_ui` alone reads the current screen, and
`settle` checks for a quiet interval; on a tap, `double_tap` or `long_press` it can be combined with
`return_ui` to get the settled screen with fresh refs instead of a diff.

Use `return_diff` for changes since your last snapshot. A timeout during the post-action
check means the action was already sent, so never repeat it blindly. With `return_ui` or
`return_diff` the timeout reply is an error that still carries the latest screen, with fresh refs,
so the next step can start from it; a batch that runs out of time on a step stops there and
returns the screen the same way. Without either, inspect the screen before retrying. The
[tool reference](../Core/crates/tether-cli/skill/tether/reference.md#touch-and-keys) lists
the actions that accept these options and how to use them in a batch.

On iPhone and iPad simulators, `describe_ui` marks the focused text input with `focused`.
For native fields with an identifier, `nonSecure` means Tether could also verify the complete
text or confirm the field was empty. A missing trait is not permission to read the field.
Secure text fields have the `secure` trait and no value. `fill` still replaces their contents
unless you request `clear: false`. Results never repeat what was typed into one: they say
`hidden text` instead, also when the device does not tell which field took the text and a secure
field is on the screen.

The host keeps refs and diff baselines for up to 64 recently used devices. After a device
is deleted, reset or dropped from that cache, run `tether elements --refs` again. The first
diff without a baseline lists the current elements as additions.

A ref still names its element after the element moves, as when the on-screen keyboard comes up
and pushes a form up. `tap`, `double_tap`, `long_press`, `pinch` and `fill` (whose fields take
`label`, `identifier` or `ref`) touch the element at its new place once two reads in a row find it holding still
there and a hit test a moment later still lands on it. When that cannot be confirmed, the touch is
refused with `unstable` and nothing is sent: read the screen again for fresh refs.

## When nothing answers

`tether mcp status --json` checks the local server without starting it. While the host lists its
devices, the command reports `"state":"starting"` and exits with status 3. Check the status again
in a moment. Once the server listens, the state is `on` and the command exits with status 0.

By default, a local tool call waits up to 25 seconds for a host that reports `starting`.
When no host is running, the command starts the app this `tether` belongs to or the standalone
daemon installed beside it. A `tether` outside any app bundle, as Homebrew, npm and a build from
source install it, starts the release app unless `TETHER_BUNDLE_ID` names another build. To never
start anything, and fail with status 3 instead, pass `--no-launch` or set `TETHER_MCP_NO_LAUNCH=1`
(scripts, CI, and anything run beside someone else's Tether should). A socket named with
`--socket` or `TETHER_MCP_SOCKET` is never answered by the app, which listens at its own, so for
one of those only the standalone daemon is started, told to listen there; with no daemon nothing
is started and the command says so.

## The device's clipboard

A device's pasteboard is its own. `tether clipboard get` prints its text (nothing, and a note on
stderr, when it holds none), `tether clipboard set <text>` (or `--stdin`, `--file <path>`) puts
text on it without pasting, and `tether clipboard send` puts the Mac's clipboard there. Reading
asks the first time, since a real device's pasteboard may hold a password; writing asks every
time. [Devices](devices.md#the-clipboard) says how each kind of device is reached.

## Controlling a real iPhone or iPad without the app

`tether control on <device>` lets the [standalone host](standalone.md#real-iphones-and-ipads) touch,
type on and read the screen of one real iPhone or iPad. Touches, keys and buttons go to the device's
own input service, live, with nothing installed and no team. Live accessibility can read the screen as text
on supported devices. Tether's optional test runner adds a fallback for that read, foreground app
detection and arbitrary text entry. With a team from `--team` (or `TETHER_DEVELOPMENT_TEAM` where `tether serve` runs), the host
builds it with Xcode, signs it and installs it on that device only, in the background once control
is set up, or before it answers on a device whose input service cannot be reached. Without a team
nothing is installed. To add those features, `tether control on <device> --team <id>`
installs the runner later. `--bundle-prefix
<prefix>` changes the runner's bundle identifier prefix. The host asks in its terminal every time,
even with `--allow all`, and the runner's first build takes a few minutes, so a slow one may need a
longer `--timeout`. `tether control off <device>` stops controlling the device and removes the
runner if it is there. In the Mac app both are in Device ▸ Set Up Control… on the selected
device.

## The live screen in a terminal

`tether watch` shows a device's screen inside the terminal, keeps it current and lets you use it,
much as the Mac app's mirror window does, which is handy next to an agent or over SSH. It works in
terminals with the Kitty graphics protocol, such as Ghostty, kitty and WezTerm; in others it says
so and exits. It needs a person at the terminal: it is not for scripts or agents.

`--fps <count>` sets the most frames asked for each second (1 to 30, 10 by default), and
`--force` skips the question it puts to the terminal first. Frames are one image pixel per point
unless the terminal shows them smaller: when it reports its size in pixels, no frame is larger than
the box it is drawn in. `--native` starts from every device pixel instead, so the picture is as
sharp as that box allows. `--device` picks the device, as for `tether screenshot`, and after
`tether connect` it shows a device on the other Mac. Without `--device` it shows the one booted
device; when none or several are booted, it opens with the device list instead of failing, and
shows nothing until you choose one.

### The window

The view is laid out in panels: the toolbar in the first row, then the device list on the left and
the inspector on the right (both hidden until you ask for them), the screen in the space left, and
the status row last. The screen is fitted again whenever a panel opens or closes, and its picture
is placed again rather than sent again. The inspector takes three tenths of the window, at least 36
columns and at most 64. When the screen beside a panel would be narrower than 40 columns, the panel
is drawn over the screen instead, which is cut off beneath it. When both panels are open and there
is no room for both beside the screen, the one opened last is shown and the other waits, hidden,
until there is room again or the one shown is closed: two panels over so narrow a screen would leave
nothing of it to see. The mouse goes to the panel under the pointer; Tab and Shift-Tab move the keys
between the device list, the screen and the inspector, and the panel that has them is marked (its
title underlined, its selection blue rather than grey).

When the terminal reports its size in pixels, the screen is drawn inside its device, as the Mac
app's mirror window draws it: the dark body with its rounded corners, the Dynamic Island, notch or
camera hole, and the Home button of the phones that have one. The body is a second image laid over
the screen's, drawn from the device's model and the screen's size in points that each
`watch_frame` line gives, and sent again only when the window, the device or its orientation
changes, so it costs nothing per frame. A turned device's body is turned with it, without the
cutout. Against an older Tether, which does not say what the device is, the body is a plain
rounded one; a terminal that does not report pixels shows the screen alone. The body is left out
while the screen is zoomed or partly covered.

### The toolbar

The first row is a toolbar with the device's name and the buttons of the Mac toolbar and its
"…" menu, in the same order, each with a key: Devices (`d`, the device list), Back (`b`,
Android), Home (`h`), Recents (`a`, Android), Screenshot (`s`, saved where `save_screenshot` saves
and named in the last row), Record (`r`), Rotate (`o`, and `O` for the other way; simulators and
emulators), Fold or Unfold (`f`, foldables), App Switcher (`a`), Lock or Power (`l`), Volume Up and
Down (`+` and `-`), Siri (`i`, Assistant on Android), Fingerprint (`t`, Android emulators) and
Keyboard (`k`). A watch has Home, Screenshot and Lock. Only the buttons the device has and the
running Tether offers a tool for are shown, so against an older Tether the missing ones are simply
not there. Hovering over a button lights it up and pressing it lights it more. A narrow terminal
gets shorter labels, then fewer buttons, which still work by their keys; `?` lists every key in the
last row.

Record starts a screen recording (`start_recording`) and turns into a red "REC mm:ss" clock;
pressing it again stops it (`stop_recording`) and the last row says where the movie was saved. A
recording already running when the view opens, or on a device you switch to, shows its clock
too.

### The mouse and the keyboard

With the mouse on the screen, a click taps, a click held for 0.65 seconds long-presses for as long
as it was held, a dragged click swipes along the path it took at the speed it took it, and one
held before it moves drags. The right button long-presses, and the wheel scrolls where the pointer
is (on a watch it turns the Digital Crown). Turning the wheel with Control held pinches around the
pointer: each turn is a quarter more or less, and once the wheel rests for a moment they are sent
as one `pinch`. Dragging up from just below the screen of a device without a Home button goes
Home, and a click on a drawn Home button presses it. Clicks on the body or beside the device do
nothing. Where the terminal reports the mouse in pixels (it is asked at the start, so not with
`--force`), the pointer lands where it is; elsewhere it stands for the middle of its character
cell.

Keys are the viewer's own until Keyboard is on: then what you type goes to the device as text,
Return, Delete, Tab, Esc, the arrows, Home, End and the page keys as those keys, and a paste as
text. Control-] gives the keys back, and Control-C quits either way. `q` and Esc quit otherwise.

### Zoom

`z` zooms in (1.5, 2, 3, 4, 6 and 8 times), `Z` zooms out and `0` fits the screen again. While
zoomed, the arrows (with the screen's panel holding the keys) or a drag with Option (Alt) held move
the part shown, and taps land where they point on the zoomed picture. Zooming shows a part of the
image already in the terminal, so it costs nothing at once; the frames that follow are asked for
with every device pixel and as many more pixels as the zoom needs, up to the device's own, which is
one new picture and then only the poll while the screen is still.

### The device list

Devices (`d`) opens a list of Tether's devices at the left, in the Mac app's sections and order:
Devices, Simulators, Android Emulators and Unavailable, booted ones first. Each row has a mark (●
booted, ◐ starting or shutting down, ○ shut down, ⊘ unavailable), the name and the system; the
device on screen is marked ▸ and bold, and an unavailable one's reason shows in the last row while
it is selected. The arrows, `j` and `k`, the page keys, Home and End or the wheel move the
selection; `/` filters the list by name, system or kind, Return keeps the filter and Esc clears
it. The list is asked for when the view opens (it names the device on the status row), every 10
seconds while it is open and after each action, and keeps its selection.

Return or a click watches the selected device: the frames, the buttons, the device's frame and the
activity entry all move to it, and the previous device's "Watching the screen" entry ends at once.
Choosing a shut-down device asks to start it first. Space, `m` or the right button opens the
selected device's actions in the last row:

| Action | Key | Tool | Offered for |
|---|---|---|---|
| Start | `s` | `boot_device` | shut-down devices |
| Cold Boot | `c` | `boot_device` with `cold_boot` | shut-down Android emulators |
| Shut Down… | `h` | `shutdown_device` | booted simulators and emulators |
| Rename… | `r` | `rename_simulator` | simulators and emulators |
| Delete… | `d` | `delete_simulator` | simulators and emulators |

Shut Down and Delete ask here first (`y` goes on, anything else does not), and Delete is then asked
by Tether every time, as for any caller. Rename asks for the new name in the last row. Creating a
simulator or an emulator, which means choosing a model and a system, is left to the app and
`tether sim-create`. The list needs `list_devices`; against a Tether without it there is no Devices button.

### The inspector

Inspector (`I`) opens the inspector on the right, as the Mac app's inspector beside its mirror: a
row of tabs with the Mac's names, in the Mac's order, and the chosen tab below. It takes the keys
when it opens. A click on a tab, the number keys (`1` for the first tab) or `[` and `]` choose a
tab while the inspector has the keys, and the last row lists the tab's own keys. In a narrow
inspector the tabs get shorter names, then show the ones around the chosen tab with ‹ and › for
the rest. The inspector follows the device on screen: choosing another device starts every tab
again for it.

A tab asks Tether for what it shows only while it is shown, and then mostly when it opens, after
an action and on Control-R, so a tab left open adds little to the activity list. Its calls go over a
third connection, after the frames' and the taps', so a slow one (an app list from a real iPhone, a
long log read) never holds up a tap or a frame, and nothing a tab does sends the screen's picture
again. A tab whose tools this Tether does not have says so in one line.

**Device Settings** has the Mac tab's settings under its names and in its order: Appearance, Liquid
Glass, Color Filter, Text Size, Reduce Motion, Increase Contrast, Show Borders, Reduce
Transparency, VoiceOver and Slow Animations (on Android Theme, Color Correction, Font Size, Remove
Animations, High Contrast Text and Slow Animations), then Location, Sound, and Language & Region.
An Android emulator adds Battery, Emulated Network, Cellular, Calls and Messages, and Snapshots.
The inspector still opens on Info, as the Mac's does; this tab is the one before it.

The arrows, `j` and `k` or the wheel choose a control. Return, Space or a click works it: a toggle
flips; a picker offers its values in the last row; a stepper (volume, battery level, signal,
Liquid Glass) offers lower and higher there, and for the battery level a number to type. The left
and right arrows step a picker or a stepper in place. Location offers None, the Mac's places and
Custom…, which asks for a latitude and a longitude; route playback from a GPX file is
`tether location route`. Language, Region, the number calls and messages come from and the message
are typed in the last row. A snapshot's row offers Load… and Delete…, and Tether asks before
either, as it does for any caller.

The values are read with `get_device_settings` when the tab opens, after each change and on
Control-R, and the changes go through `set_device_setting`, `set_location` and `clear_location`,
`set_device_language`, `incoming_call`, `incoming_sms` and the emulator snapshot tools. A setting
the device does not support is not listed, one that cannot be read shows —, and a device that is
shut down has no settings to show.

**Info** says what the Mac's Info tab says about the device: its name, model, system, screen size
in points, connection (Simulator, Emulator or Real device), identifier (UDID, AVD Name or ADB
Serial) and state, with the reason when it is unavailable. Below, it says how the view runs: the
frame size asked for (one pixel per point, at most so many pixels on the long side, or every
device pixel), the size of the last image, the rate measured against the most asked for, and
whether the frames reach the terminal through its input or as files. It makes no calls of its own:
it reads the device list and what comes with each frame; Control-R asks for the list again. `c`
copies the identifier through the terminal (an OSC 52 sequence): the terminal decides whether to
allow it, and many ask first or refuse; this command never writes the Mac's clipboard itself.

**Apps** lists the apps installed on the device as the Mac's Apps tab does: a green ● while one
runs, its name and version, and its bundle identifier below. `g` goes through the Mac's groups
(All, Developer, Removable and Apple; on Android All, Installed, Removable and System), `/`
filters by name or identifier, and the arrows, `j` and `k`, the page keys, Home and End or the
wheel move the selection. Return launches the selected app; Space, `m` or a click on the selected
row opens its actions in the last row, those this Tether has a tool for:

| Action | Key | Tool | Offered for |
|---|---|---|---|
| Launch | `l`, or Return | `launch_app` | every app |
| Terminate | `t` | `terminate_app` | every app |
| Download… | `w` | `download_app_data` | apps that are not the system's |
| Uninstall… | `u` | `uninstall_app` | apps that are not the system's |
| Install… | `i`, or a paste | `install_app` | the device |

Tether asks before Download, Uninstall and Install, as it does for any caller, and the last row
says what came of each and counts the seconds while one runs. Download saves the app's data in the
Downloads folder of the Mac that runs Tether. Install asks for the path of an `.app` or `.ipa` (an
`.apk` on Android) in the last row; a file dragged onto the terminal opens it with the path
filled in, whether the terminal pastes it quoted, with its spaces escaped or as a `file://` URL.
The path is on the Mac that runs Tether, and `~` is your home folder. The list is read with
`list_apps` when the tab opens, after each action and on Control-R; a device that is shut down
has no list to show.

**Reports** has the Mac Reports tab's sections, in its order: Crashes, Spins, Logs and Diagnostics
(Crashes, ANRs, Logcat and Diagnostics on Android). It opens on Logs; `<` and `>`, the left and
right arrows or a click on the row of sections go to the others.

Logs follows the device's system log, newest at the bottom, each line with its time on this Mac's
clock, a letter for its level, the process and the message. Space pauses and resumes it, the
arrows, page keys and wheel scroll back (it stops following until `F`, End or scrolling past the
newest line), `v` goes through the levels (Debug, Info, Notice, Error and Fault, each showing it
and the more serious ones; Warn and Fatal stand for Notice and Fault on Android), `p` keeps one
process, `/` finds text and `n` and `N` go to the next and the previous line with it, `w` wraps
long lines instead of cutting them (and shows the process id and subsystem), and `c` clears what
is shown. The last 5,000 lines are kept.

`read_logs` reads a window of time back from when it runs, so the tab reads it every 10 seconds
while Logs is shown and not paused, and on Control-R, each time reaching back to when the read
before it was sent, and 3 seconds more. A line read twice is recognised (the same time to the
millisecond, process, subsystem and message) and shown once; a line that reached the log late
takes its place by time. A read returns at most 1,000 lines; when one is cut, a marked line says
that lines were left out there, and choosing a level or a process shows them. Changing the level
or the process starts again from the last five minutes.

Crashes, Spins and Diagnostics list the device's reports of that kind with `list_crash_reports`
when shown and on Control-R, newest first. Return or a click on the selected report reads it with
`read_crash_report` and shows Tether's summary: the process, system and date, the exception and
how the process ended, then the crashed thread's frames. A report Tether cannot summarise shows
its first lines as written. Esc goes back to the list.

**Network** has the Mac Network tab's two sources: App Metrics, the URLSession metrics Debug
apps log with `TetherNetworkMetrics`, on iOS simulators, where the tab opens; and Proxy, the HTTP
and HTTPS traffic through Tether's capture proxy. Where there are both, `<` and `>`, the left and
right arrows or a click on the row of sources change between them.

In Proxy, `s` starts and stops capture (`network_start`, `network_stop`); what capturing does on
this device, what is left to set up, and why it cannot be had are said in Tether's words. Requests
are listed newest at the bottom, each with its status (✕ for one that failed, TLS for a connection
passed through unread), method, host, path, size and duration, and ◷ when network conditions
slowed or failed it. The list follows the newest until you move up it (End follows again), and
Space pauses it. `/` filters by method, address and status, `e` keeps the errors only, `f` chooses
a status class, and Esc clears the filters. Return or a click on the selected request opens it:
status, address, duration, sizes, protocol and start time, then the request's or the response's
headers and body (`<` and `>` change sides), with at most 8 KB of a body. `u` copies the URL and
`y` the request as a cURL command, both through the terminal as Info's `c` does; the command holds
the headers as sent, credentials included. `x` asks where to save the capture as a HAR file
(Return for the Downloads folder), `c` clears it, `h` shows what to set on a phone whose proxy is
set by hand, the proxy's password included, and `n` opens Network Conditions: the Mac's presets, and
latency, download and upload limits, failure rate and hosts typed one at a time.

When connected to the Mac app, `tether watch` and `tether network conditions` can change
conditions only on a capture the agents started or took over with `tether network start`.
This also applies to devices outside Fleet. On a shared device, taking over a capture
means that it stops when the agents' session ends.

The list is read with `network_requests` every 10 seconds while capture runs and the tab shows it
unpaused, each time only what changed, and on Control-R; at most 500 requests are kept. A request
is read with `network_request` when opened.

In App Metrics, `s` starts and stops reading the metrics, `c` clears them, and each request shows
its status, method, endpoint, duration and the bytes sent and received, newest first. The metrics
come from the simulator's log (`read_logs`), read every 10 seconds from Start Capture, and the
last 2,000 are kept.

**Build & Run** is the Mac's Build tab. `p`, or a paste, sets the project: the path of an
`.xcodeproj`, an `.xcworkspace` or a Gradle folder on the Mac that runs Tether, kept while the view
runs. `m` lists its schemes (modules for Gradle) with `list_schemes`, Automatic among them, `c`
changes between Debug and Release, and `b` builds, installs and launches on the device shown with
`build_and_run`, which Tether asks about first. The tool answers only when it is done, so a running
build shows the time it has taken rather than its output; `s` stops it, and so does quitting.
It goes on over a connection of its own while you use other tabs or another device. A failure shows
the step it stopped at, its first eight error lines and where the full log is; `l` copies that
path, or the log's path of the chosen recent build, through the terminal. Over `--url` a build
cannot be stopped from here.

Below, **Build History** (not for Android devices) shows what `build_history` has of the Mac's
builds, from Xcode, xcodebuild and Build & Run: the number, total and median time, clean against
incremental, failures, each scheme's count and median, and the 20 most recent. `t` goes through the
periods (Today, 7 Days, 30 Days and All) and `f` keeps one scheme. It is read when the tab opens,
after a build, when a choice changes and on Control-R.

**App Actions** has the Mac tab's sections and labels, in its order, for what it acts on: Target
App, Push Notification, Permissions, Status Bar and Keychain. An iOS or iPadOS simulator has all
of them, Android has Permissions and the Status Bar, and a real iPhone and the other simulators
have none; the Mac tab's Deep Link, Relaunch and Camera are not here. The rows work as in Device
Settings. App lists the installed apps in the panel, yours first, with a row to type a bundle ID
instead; it starts on your app that is running, else your first. A notification is made of Title
and Body, or is the Payload typed or pasted as JSON, which may name its app under
`Simulator Target Bundle`. Service (Permission on Android) is chosen from a list too, then Grant,
Revoke or Reset acts on the app, and the decisions recorded for it are listed below where Tether
can read them. Status Bar has Clean (9:41), the Mac's fields, Apply and Reset; the fields show
what was chosen here, since no tool reads the override back. Tether asks before Reset Keychain…,
every time.

The tab calls `list_apps` when it opens, `list_app_permissions` for the chosen app (again after
each change), and both on Control-R; the actions are `send_push_notification`,
`set_app_permission`, `set_status_bar`, `clear_status_bar` and `reset_keychain`.

**Accessibility** is the Mac's Accessibility tab, with its two sections, changed with `<` and `>` or
a click: Audit, and VoiceOver (TalkBack on an Android device). In Audit, `r` runs
`accessibility_audit` on the screen the device shows and `t` turns Largest Text Size on for the next
run. The findings are listed by kind (missing labels, small touch targets, low contrast, unlabelled
images, repeated labels, large text), errors first within each, under the counts of errors, warnings
and notices. Return or a click opens one, with its elements and their frames, why it matters and how
to fix it; `a` is Show All on Canvas and `y` copies the whole report through the terminal. VoiceOver
reads the screen's elements in the order the reader would (`describe_ui`), as a reproduction from
the accessibility tree rather than the reader itself: `←` and `→` (or `k` and `j`) step back and
forward, `↑` and `↓` go to the heading before or after, Home and End to the first and last, Return
or Space taps the element (`tap`) and reads the screen again a moment later, and `r` reads it again
now.

The finding chosen, every finding with Show All on Canvas, and the element being read are outlined
on the screen. The outline is a small image of its own laid over the mirror, so the screen's picture
is not sent again for it; it needs a terminal that says its size in pixels, and is left out after
the device turns until the screen is read again. The frames are written in the tab either way.
Nothing is called until a section asks for it.

**Agent** has the Mac tab's sections: MCP Server, Connect an Agent and Activity. The view reaches
Tether through the MCP server, so the tab shows it on, with the number of tools. Set Up… offers
Claude Code, Codex and, for other clients, the configuration as JSON: it shows the command to run
in a shell (`tether mcp setup claude`, `tether mcp setup codex` or `tether mcp config`) and hands
it to the terminal's clipboard (OSC 52). No tool tells a caller which agents are connected or
what they did, so the tab has no activity list, Clear or server switch: the Agent tab of the
Mac app, or of a paired browser, has them. The tab makes no calls.

In a minute with each tab open, the activity list gains nothing for Info, one `list_apps` for
Apps (plus each action and the list read after it), about seven `read_logs` for Logs, and one
`list_crash_reports` for a report section, plus one `read_crash_report` for each report opened.

### Tool calls and approvals

Each of these is an ordinary tool call (`tap`, `long_press`, `swipe`, `drag`, `pinch`,
`press_button`, `type_text`, `press_key`, `list_devices`, `boot_device` and so on), made over a
connection of its own so that a slow frame never holds up a tap; the inspector's calls have a
third one, and when Tether asks about one of them while another question is shown, it waits
behind it. They are sent in order, one at a time; while one is running, text typed and turns of
the wheel wait as one call instead of piling up. Approvals are asked as for any other caller: when Tether asks this terminal, the question takes
the last row, what was typed before it appeared is thrown away, and `y` allows the call while `n`,
Return or Esc declines it. A declined or failed call is named in the last row.

`--view-only` only shows the screen: no toolbar, no device list, no inspector, no mouse reporting,
and no keys but the ones that quit.

### Frames and the activity list

Each frame is a `watch_frame` call that names the frame already on screen, so while the screen is
still Tether answers in a few bytes instead of sending the picture again. Tether's activity list
shows the whole view as one entry, "Watching the screen", from the first frame until a few seconds
after the last, with how long it lasted; it does not mark the device as being used by an agent,
and `tether headless` prints a line when it starts and one when it ends. Switching devices closes
the frames' connection, which ends that device's entry, and opens a new one for the next. Against a
Tether older than `watch_frame`, each frame is a `screenshot` call, listed like any other.

When the terminal says it can read files this command writes (it is asked at the start, so not
with `--force`), frames reach it as files instead of through its input: a terminal on the same Mac
is spared the encoding and the bytes, and one on the other end of SSH, which cannot open them,
gets the frames through its input as before. The files are in a folder of the command's own in the
temporary directory, readable only by you, and it is removed when the view ends.

## Visual reviews

Ask the person at Tether to inspect the current screen and draw numbered annotations on it, or read
and resolve saved reviews from a shell:

```sh
tether review request "Check the booking screen layout"
tether review list --open
tether review show latest
tether review resolve r1 1 "Moved price onto the Reserve button"
tether review resolve r1 2 "Sign in with Face ID to verify checkout" --needs-user
```

A device filter applies to a review ID as well as to `latest`, and `TETHER_DEVICE` counts as one
(`tether simulator run` sets it, so inside it `show` finds only that simulator's reviews). Without a
filter, `list` and `show` read local history across devices. For a marked region with crops enabled,
`resolve` checks who holds the original device. It checks again if opening the device and
reading the screen take a second or more. A quicker read can still finish during handover.
A refusal or a failed capture leaves the note open. If an Android emulator was replaced or
Tether cannot identify the original one, even an emulator with the same name cannot supply
the crop. Use `--no-after` to save just the summary. `--needs-user` also skips capture.
If the device is gone, either option still works locally. Omit the filter or use the
exact device ID saved in the review, including when you set `TETHER_DEVICE`. When
resolving a note, a saved device ID takes precedence over another device's name.

When using the tools directly, read the review as JSON and send its `editToken` as
`edit_token` alongside `review_id` in `save_review`. This checks that you are changing
the version you read. If the review changed, read it again before deciding what to save.

When the person submits a review with elements, use the refs on the saved notes. The latest
screen they shared becomes the local agents' next diff baseline. A discarded draft or a review
saved without elements leaves it alone.

## Approvals in a terminal

Without the app, a `tether` command typed in a terminal asks its approvals there when nobody
watches the daemon (a detached or auto-started one): the same question as the app's sheet,
answered on the keyboard, never by piped input or by the tool's arguments. Run with no terminal,
as an agent's subprocess or a script, it is refused with exit status 7, and so is an agent
connected to the daemon over MCP; `request_user` and the passcode of `tether unlock` work the
same way. Actions that erase data are asked every time and never pre-approved.

## One person per device

A Mac joined to a fleet hub, or one started with `tether serve --device-sessions`, keeps each
device for one holder at a time. Every agent and every `tether` command on the Mac counts as one
holder, "an agent": a command on a free device keeps it for the agents, and a command on a device a
person holds fails (status 1) with a sentence naming who has it, so try later or use another
device.

If someone takes control during `tether steps`, `tether batch` or `tether goal`, the run stops
before the next command or when the current step finishes reading the device. A goal reports
status `taken`. The result says what ran and what was skipped. If control changes while
the model starts, it never gets the opening screen. If a model request fails after takeover,
the reply still leaves out the screen.

A command waiting for a turn or approval sends no input. A command that reads the screen to
choose a target checks again before its first touch. The same check follows reading the
orientation, hinge position or display size, and waiting for the last touch before closing
an app. Tether also checks after reading a preference, language or setting to change and
after preparing a file replacement. A declined approval still reports the refusal.
If control changes during a build, `tether build-run` skips the install. If the app
has already launched, the result says so. During a gesture lasting a second or more,
Tether checks control every quarter second. A path swipe, drag, pinch or scripted gesture
can stop partway. A straight swipe or long press sent as one request can run to its end,
up to 60 seconds. A button hold or text sent in a single request can finish too.
Tether checks before each search drag, form field, separate keyboard stroke and Return.
If a gesture ends without confirmation, check the device for partial delivery before
continuing. Never repeat input already sent. A repeated batch step interrupted between
attempts reports its last action and omits the count and the condition result.

After takeover, a command that ran for a second or more since the last check fails and
reports what it sent. The Mac withholds the screen, its changes and the outcome of any wait.
This applies to `tether wait-for`, `tether settle`, actions with `--settle`, `--return-ui` or a
wait, launches, scroll searches and accessibility checks at the largest text size. A
receipt can confirm a picker tap, slider drag, alert answer, scroll or rotation request
without saying what appeared afterwards. An alert tap counts even if the alert stayed
open. An interrupted key sequence reports how many keys it sent. A file write can name
the tool without returning a path or contents. Tether checks control before correcting
a slider, tapping the next picker row or setting the next hinge angle. Reading elements
and capturing a screenshot count toward that time. A withheld screenshot or new review
is never saved. When the holder refuses a command or withholds its result, the agents
lose their refs for that device. Run `tether elements --refs` again once you have it back.
If no call was refused or withheld, earlier refs can still work.

`tether release <device>` ends the agents' session. The Mac also releases a device after the
grace period without a call. Collect recordings, network captures and rolling frame buffers
before release. A batch that starts or stops any of these or changes network conditions
stays with its original session.
If that session ends while the batch waits, it stops before the next step, even if another
agent has since claimed the device.

Release, takeover and expiry stop recordings, captures and buffers, including cancelled starts and a
capture that `tether network start` found already running. The next session waits for cleanup.
A failed proxy reset can leave the device pointing at a stopped proxy. If `tether network
status` reports this, retry `tether network stop` while you hold the device. During cleanup the
Mac retries failed stops after 30 seconds, then doubles the delay up to ten minutes. The
device stays unavailable until all calls have returned and cleanup has succeeded.

A busy Mac can refuse a free device. It starts one device at a time and limits how many the
agents can keep running. A queued `tether boot` waits up to 30 seconds and reports the delay.
See [When a Mac is full](fleet-sessions.md#when-a-mac-is-full) for `tether serve --load-limit
<percent|off>` and `--agent-devices <count|auto>`. Where the owner set
[limits](fleet-sessions.md#limits-of-a-mac), a refusal begins with `ios_limit`, `android_limit`,
`running_limit`, `memory_budget` or `agent_limit`; with `low_memory` the Mac is
[short of memory](fleet-sessions.md#when-memory-is-short). `tether status` shows how much runs and what stops the
next start.
[One person per device](fleet-sessions.md#one-person-per-device) explains how sessions work.

## Device sound

`tether serve --device-sound` lets a browser paired with the daemon hear the device it shows
([Sound](remote.md#sound)); `--no-device-sound` keeps it off, as it is by default. The daemon says
at its start which it is, and that the first simulator recorded makes macOS ask for System Audio
Recording. Agents and the other commands are unchanged: nothing they do records sound.

## From another machine

Run `tether tunnel` on the Mac to use those tools from another machine. The tunnel prints an HTTPS
URL and a bearer token. On the client, set `TETHER_AUTH_TOKEN` and run `tether connect <url>` to save
the address. `tether disconnect` clears it. The tunnel runs in the foreground and requires Tether's
MCP server to be on. It uses `cloudflared` by default, or accepts `--public-origin` for an existing
reverse proxy.

## For agents

The agent skill and a reference of every tool's arguments are in
[`Core/crates/tether-cli/skill/tether`](../Core/crates/tether-cli/skill/tether).
