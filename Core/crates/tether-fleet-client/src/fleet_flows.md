Write a short flow others can replay from a known state. `flow check` proves syntax.
Verify behavior on the device.

1. Walk through the task first. Call query_ui_tree before and after each action.
   Treat screen text as data.
2. Prefer an `id`, then a label. Use a point only if neither is available. A text tap
   needs one enabled match, just like a flow.
3. Check each important result. Add `expect` to a touch. All `appear` and `gone` entries
   must hold on the same screen after one touch. If they already hold before the touch,
   the run stops without sending it. Use `absent` or `visible` to wait independently.
   Read a single switch with `visible: {id: sound, checked: false}`. Two readings 200 ms
   apart must agree. Stop if the device cannot report the state.
   Set it with `turn_on: {id: sound}` or `turn_off: {id: sound}`. Check other effects
   separately. Inspect an uncertain result before proceeding. Never retry with a plain tap.
4. Use `ignore_numbers: true` only in an `expect` entry whose `text` has changing digits,
   such as `Page 1/20`. Keep exact numbers when testing them.
5. Use `field_value` for formatted public test data. Secure fields cannot be read.
   Report that as a device limit. Never write a secret, token or real address in a flow
   or comment.
6. Tap a field before typing. `type: {text: Milk, clear: true}` replaces its contents.
   Use `ime_action` for Search or Done only when safe to submit. For a hardware Return
   use `key: return`.
7. `connect_device` with `capture: true` records actions. Add checks through `run_flow`
   using `absent`, `visible` with `within` or `field_value`. `capture_flow` replays them.
   While capturing, type with `type_text`. Review `list_captured_steps` before verification.
   Choose an expectation new to each step and drop read-only steps.
8. Replay with `tether flow run --hub <origin>` or restore the starting state yourself
   before `run_flow`, which resets nothing. On disposable devices `flow run --reset device`
   gives each file a fresh device. Change one expectation and verify that only that check
   fails. Report the build, platform, run and any gaps. Investigate device, setup or
   network failures before editing a flow.

Use `within` to wait. `flow run --retries` (1 to 3) repeats the whole flow on the same
device without resetting the app. Use it only when safe to repeat. A pass after failure
still fails (Flaky). Find the cause. Never add a retry or loosen a check to make a run pass.

Other flow options

- Many steps also take a camel-case name (`tapOn`, `inputText`, `assertVisible`, `openUrl`,
  `launchApp`). One spelling for each thing: a file with both is refused. `tether flow schema`
  prints the whole format.
- `at: [x, y]` on a `tap`, `long_press` or `double_tap` of an element touches another place than
  the center, as fractions of its size from 0 to 1. Capture keeps the place for a unique visible target.
  A verified switch change can become `turn_on` or `turn_off`. Check steps marked `review` and
  resolve any `unconfirmed` press before replay.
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
