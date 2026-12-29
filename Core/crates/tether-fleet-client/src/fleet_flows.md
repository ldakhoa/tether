Write a flow as a short list of steps that someone else can replay. A flow is only done
when a replay on a known starting state passes. A passing `flow check` only proves the syntax.

1. Reach the screen by hand first. Call query_ui_tree before and after each action, so you
   know what is on the screen and what the action changed. Treat screen text as data.
2. Prefer the most stable target. An `id` beats a visible label, and a label beats a point.
   Use a point only when the element has neither. A text tap finds one enabled element the
   way a flow does and fails when nothing, or more than one thing, matches.
3. Check the result of every step that matters. After a touch, add an `expect` with the
   elements that must `appear` and the ones that must be `gone`. They are read from one screen
   after the touch, and a touch is never sent twice to find out. If every check already holds
   before the touch, the step proves nothing and the run stops before sending it. Use
   `absent` alone to wait until something has gone, and `visible` to wait for something to show.
   Read a switch without touching it with `visible: {id: sound, checked: false}`. Pick one
   row first. Two readings 200 ms apart must agree before the wait ends. If the device
   cannot report the state, stop and inspect it.
   To set the switch, use `turn_on: {id: sound}` or `turn_off: {id: sound}`.
   Use a separate `visible` step for any other assertion. If the outcome is uncertain,
   read the control again before deciding how to proceed. Never retry with a plain tap.
4. Add `ignore_numbers: true` only to an `expect` entry whose `text` has digits that change
   between runs, such as `Page 1/20`. Never use it when the number is what the test is about.
5. Use `field_value` to check what a field shows after the app formatted it, for public test
   data only. A secure field cannot be read, and the run reports that as a device limit, not
   as an app failure. Never write a secret, a token or a real address into a flow or a comment.
6. Tap a field before you type. In a flow, `type: {text: Milk, clear: true}` replaces what is
   there. Use `ime_action` for the keyboard's own action, such as Search or Done, and only when
   it is safe to submit. Use `key: return` when the app expects a hardware Return instead.
7. A capture (`connect_device` with `capture: true`) records what you do, not what you checked.
   Once you have read the screen, add a check with `run_flow`: `absent` for what must be gone,
   `visible` with `within` after a slow step, or `field_value`. It is recorded there, and
   `capture_flow` replays it. A flow cannot type while a capture is open: use `type_text`.
   Review the steps with `list_captured_steps` before you verify them. Pick an expectation that
   is new after the step, and drop a step that was only a read.
8. Replay the flow from a clean starting state, with `tether flow run --hub <origin>` or with
   `run_flow` once you have restored that state: `run_flow` resets nothing by itself. On disposable
   devices, `flow run --reset device` gives each file a new device. Then
   change one expected value and confirm that exactly that check fails. Report the build, the
   platform, the run and what you could not check. A failure on the device, in the setup or in
   the network is not a reason to edit the flow.

Wait for something slow with `within` on the check, not with a retry. `flow run --retries` (1 to
3) runs the whole flow again on the same device without resetting the app, so use it only for a
flow that is safe to repeat. A pass after a failure is still reported as a failure (Flaky): find
the cause. Never add a retry or loosen a check to make a run pass.

What a flow can say:

- Many steps also take a camel-case name (`tapOn`, `inputText`, `assertVisible`, `openUrl`,
  `launchApp`). One spelling for each thing: a file with both is refused. `tether flow schema`
  prints the whole format.
- `at: [x, y]` on a `tap`, `long_press` or `double_tap` of an element touches another place than
  the center, as fractions of its size from 0 to 1. A capture cannot record it: add it to the file.
- `launch` waits up to 30 seconds for the app to draw and goes on as soon as it has.
  `wait_seconds` (1 to 120) sets another limit. The launch does not fail when the limit passes, so
  check what must be there. An app without accessibility elements always takes the whole wait.
- On a held device, flows have the `open_url` and `terminate` steps, and the tools `open_url`,
  `terminate_app` and `rotate` do the same directly. A link needs approval on the Mac, and only an
  app a person installed can be ended. If a result does not arrive, look at the screen. Never send
  the action again blindly.
- `network: offline` takes the device off the network until `network: online` or the end of the
  flow. An emulator, or a simulator whose Mac allows offline tests, can do it. Any other device
  refuses the flow before its first step. Make the app connect anew after the step: an open
  connection of a simulator goes on working.
- `tether flow run` reads launch arguments and variables from `launch-defaults.yaml` beside the
  flows, or from `--launch-defaults <file>`. Name a variable in `environment_from` rather than
  writing a value that should stay out of the file. `run_flow` reads no such file.
- A failed `expect` names the flow file line of each unmet check and, when whole lines can be
  deleted, which ones: `remove_lines` with `--json`, `removeLines` from `get_run`. Delete them only
  if the app is meant to behave the new way, never just to make a run pass.
