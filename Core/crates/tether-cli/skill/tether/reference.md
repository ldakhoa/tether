# Tether tool reference

Most tools take an optional `device` (an id or name from `list_devices`; leave it out when
exactly one device is booted). `list_devices` and `list_schemes` take none, and `boot_device`
and `shutdown_device` require it. Arguments marked * are required. Ask `tools/list` (or
`tether tools --json`) for the exact schema of the Tether you are talking to: a newer
Tether may offer more tools than this file lists.

## Devices

- `list_devices`: `state` (`booted` | `all`).
- `boot_device`, `shutdown_device`: `device`*.
- `create_simulator`: `name`*, `model`* (a device type name or identifier), `os_version`
  (such as `26.3`), `temporary` (default false). Creates it shut down. A temporary simulator is
  deleted, without asking, when the connection that made it closes, when Tether quits, and on
  Tether's next launch after a crash (by id, never by name). The result says so.
- `delete_simulator`: `device`*. Asks the person first; simulators only. A temporary simulator
  that this same connection made is deleted without asking.
- `remove_device_from_list`: `device`*. Simulators and emulators only; not deleted, and the
  list shows it again while it runs.
- `unpair_device`: `device`*. A paired real iPhone or iPad only. Closes its mirror and session,
  then this Mac stops trusting it (a cable and Trust on the device bring it back). Always asks
  the person; no answer for the session, always-allowed entry or `--allow all` covers it. Only when
  the person asks.

## Tether's window (rarely needed; for the person watching)

- `select_device`: `device`. Selects it in Tether's sidebar.
- `start_mirroring`, `stop_mirroring`, `reconnect_mirroring`: `device`. Booted devices only;
  stopping leaves the device running.
- `get_tether_settings`: no arguments. Settings an agent may read, one JSON line each (key, value,
  accepted values), and the keys only the person changes.
- `set_tether_setting` (asks the person; names the old and new value): `key`*, `value`*. Only a few
  harmless settings: appearance, sound for requests, slim simulators, menu bar item, device
  frame, show touches, and screenshot and recording options. Safety, Automation, remote access, the
  MCP switch, login item, command-line tool and updates are refused, naming the Settings pane.
- `export_diagnostics`: `folder` (an absolute path; default ~/Downloads). Writes the scrubbed
  diagnostics zip of Help ▸ Export Diagnostics… and returns its path and sections. No approval, no
  window, nothing sent.

## Looking

- `screenshot`: `resolution` (`points` | `native`), `format` (`png` | `jpeg`).
- `save_screenshot`: `path` (a file ending .png/.jpg/.jpeg, or a folder).
- `describe_ui`: `interactive_only`.
- `wait_for`: `label`, `identifier`, `value`, `role`, `timeout_ms`, `gone`.
- `get_foreground_app`.

## Touch and keys

- `tap`, `double_tap`: `label`, `identifier`, or `x` with `y`. A label that matches no element
  matches a text field (text field, secure text field, text area, search field) whose value is
  exactly that text (on a simulator a field with no label is named by its placeholder instead,
  and its value is what was typed). `tap`, `double_tap`, `long_press` and `fill` look again for
  up to about 3 seconds before failing. With the on-screen keyboard up they refuse an element
  that is partly under it, a label that only a heading matches, or a label that matches nothing,
  since iOS leaves what the keyboard covers out of the tree: call `hide_keyboard` first.
- `long_press`: the same, and `duration_ms`.
- `swipe`: `from_x`, `from_y`, `to_x`, `to_y`, or `path` (2 to 500 points of `x`,`y`), and `duration_ms`.
- `drag`: the same as `swipe`, and `hold_ms`.
- `pinch`: `scale`*, `x`, `y`, `duration_ms`.
- `scroll`: `direction`* (`up` | `down` | `left` | `right`), `distance` (0 to 1).
- `type_text`: `text`*, `clear` (empty the focused field first), `submit`.
- `fill`: `fields`* (each `label` or `identifier`, `text`*, `clear`), `submit`.
- `press_key`: `key`* (return, escape, tab, space, delete, an arrow, home, end, pageup,
  pagedown or one character), `modifiers` (`shift`, `control`, `option`, `command`).
- `go_back`.
- `hide_keyboard`.
- `rotate`: `orientation`* (`portrait`, `landscape_left`, `landscape_right`,
  `portrait_upside_down`, `left`, `right`). Simulators and Android emulators.
- `press_button`: `button`* (`home`, `lock`, `volume_up`, `volume_down`, `siri`, `app_switcher`,
  `side`, `action`), `hold_ms` (hold before releasing, 1 to 10000). On an iPhone or iPad
  simulator a volume button moves its volume a sixteenth; `set_device_setting` `volume` 0 mutes it.
- `rotate_crown` (Apple Watch only; listed while a watch is known): `amount`* (crown units,
  positive toward the end of a list; 100 scroll Settings about three rows), `duration_ms`
  (default 300).
- `system_action`: `action`* (`control_center`, `notification_center`, `spotlight`, `shake`,
  `toggle_mute`).
- `batch`: `steps`* (each `tool`*, `arguments`, `include_image`); up to 200 steps;
  `batch` and `request_user` cannot be steps.

## Alerts (offered for iOS family devices)

- `get_alert`: `device`. The permission prompt or app alert on screen: kind, permission, app,
  title, message, buttons (label, role, enabled) and whether only the person can answer it.
- `handle_alert`: `action`* (accept, dismiss, a button's role such as `allowOnce` or a button's
  label), `device`. Taps that button and says what showed next. Refuses prompts that need the
  person (Face ID, passcode, Apple Account, purchase); ask them with `request_user`.

## Web views (offered when Tether can inspect them; simulators only)

Where a tool takes `page`, give an id from the listing, an app's bundle id, or part of the
page's URL or title; leave it out when the simulator has one web view.

- `list_webviews`: `device`. Every inspectable page by app: id, kind, title, URL. An empty list
  says why.
- `inspect_webview_element`: `selector`* (CSS), `page`, `device`. The first match's tag,
  attributes, text, rectangle in the page, match count and the point to tap in device points.
- `get_webview_html`: `selector`, `max_length` (characters, default 20000), `page`, `device`.
  The outer HTML of the first match, or of the document.
- `get_webview_console`: `limit` (the newest, default 100), `page`, `device`. The page's console
  messages, oldest first.
- `evaluate_webview_js`: `expression`*, `page`, `device`. The result by value, or the error it
  threw. Asks the person every time, unless they ticked Don't ask again for this agent (Settings ▸
  Safety undoes it); no answer for the session or `--allow all` covers it.
- `open_web_inspector`: `page`, `device`. Shows the person the page in Tether's Web Inspector
  window (or brings it forward) and returns the window's title. For the person: measure pages
  with `inspect_webview_element`. Needs Tether's window, so it fails when Tether runs headless.

## Apps

- `list_apps`: `include_system`, `running_only`.
- `launch_app`: `bundle_id` or `name`, `arguments`, `environment`, `terminate_running`. It and
  `build_and_run` wait up to 5 seconds for the app's first screen; the result says when it was
  not drawn yet (then use `wait_for`).
- `terminate_app`, `uninstall_app`: `bundle_id`*.
- `install_app`: `path`* (absolute: a `.app` or `.ipa` for Apple devices, an `.apk` for Android).
- `open_url`: `url`*.
- `download_app_data`: `bundle_id`*, `destination` (an absolute folder).
- `start_recording`: `path` (.mov or .mp4).
- `stop_recording`.

## Diagnostics

- `read_logs`: `process`, `subsystem`, `text`, `level` (`debug` | `info` | `notice` | `error` |
  `fault`), `last_seconds`, `limit`.
- `list_crash_reports`: `kind` (`crash` | `hang` | `diagnostic` | `all`), `app`, `limit`,
  `wait_seconds` (0 to 120: keep looking until a report newer than the call appears; a report can
  take up to a minute to be written after a crash).
- `read_crash_report`: `id`, or `latest` (the newest crash report) with `app` and
  `wait_seconds` (as above); `raw`.

## Build

- `list_schemes`: `project`* (absolute path; takes no device).
- `build_and_run`: `project`*, `scheme`, `configuration`.

## Asking the person

- `request_user`: `message`*, `device`, `reason` (`authentication` | `device_locked` | `other`).

## Network capture (offered when Tether can record traffic)

Simulators and Android emulators are routed automatically. On an emulator Tether puts its
certificate in the system store when the image allows root (google_apis images do), so HTTPS is
read in apps that trust system certificates; otherwise `network_status` gives the person one
step, after which only apps that trust user certificates (such as Chrome) are read.

- `network_start`, `network_stop`, `network_status`, `network_clear`.
- `network_requests`: `url_contains`, `method`, `status`, `after_id`, `limit`.
- `network_request`: `id`*, `body` (`none` | `request` | `response` | `both`),
  `max_body_bytes`, `curl`.
- `network_export_har`: `path` (a file ending .har, or a folder).

## View inspection (offered when Tether has LookinServer access)

- `lookin_status`.
- `lookin_hierarchy`: `bundle_id`, `root`, `max_depth`, `include_hidden`, `include_text`, `limit`.
- `lookin_view_attributes`: `bundle_id`, `id`*.
- `lookin_view_image`: `bundle_id`, `id`, `include_subviews`.
- `lookin_find_views`: `bundle_id`, `class`, `text`, `accessibility`, `view_controller`,
  `hidden`, `zero_size`, `limit`.
- `lookin_modify_view`: `bundle_id`, `id`*, `attribute`*, `value`*.

## Settings and location

- `get_device_settings`. On a foldable (iPhone Duo or foldable Android) it adds the posture, the
  hinge angle and the display in use (Cover when closed, Inner when open), whose points touches use.
- `set_device_setting`: `setting`* (`appearance`, `text_size`, `increase_contrast`,
  `reduce_motion`, `reduce_transparency`, `show_borders`, `voice_over`, `slow_animations`,
  `color_filter`, `liquid_glass`, `volume`; on a foldable `posture`: "closed", "half_open" or "open"
  (180°), and `hinge_angle`: degrees from 0 to 180), `value`* (its description lists what each
  takes). Folding waits for the display to change and answers with the posture, the angle and
  the display now in use. Works on foldable Android emulators and iPhone Duo simulators (Xcode 27+).
  If Xcode reports the Clear and Tinted presets for a simulator, `liquid_glass` values below 0.5
  select Clear and values from 0.5 select Tinted. An iPhone or iPad simulator's `volume` is its
  own level, applied on top of the Mac's volume and moved in sixteenths with its volume buttons:
  0 mutes its apps without touching the Mac's volume, output device or other apps, until the
  simulator restarts (which sets 0.6 again).
- `set_location`: `latitude`*, `longitude`*.
- `clear_location`.
- `play_route`: `points`* (each `latitude`, `longitude`), `speed` (metres per second).
- `set_device_language`: `language`, `region` or `locale` (not both forms; at least one).
  Changes the whole device; `get_device_settings` lists the current language and region. For
  one launch of one app use `launch_app` with `language` or `locale`.

## App files (simulators and Android emulators)

- `list_app_files`: `bundle_id`*, `path`, `group`, `limit` (1 to 1000, default 200), `sort`
  (`name` | `size` | `modified`).
- `read_app_file`: `bundle_id`*, `path`*, `group`, `max_chars` (default 20000), `destination`
  (an absolute path on the Mac: a folder or the file to write).
- `write_app_file` (asks the person; a replaced file is kept on the Mac first): `bundle_id`*,
  `path`*, `group`, and `content` (text) or `source` (an absolute path on the Mac). With `source`
  it asks every time, unless the person ticked Don't ask again for this agent; an "always" for
  `content` writes does not cover it.

## The `tether` command for each tool

| Command | Tool |
| --- | --- |
| `tether devices [--booted]`, `tether boot <device>`, `tether shutdown <device>`, `tether sim-create <name> --model <type> [--os v]`, `tether sim-delete <device>` | `list_devices`, `boot_device`, `shutdown_device`, `create_simulator`, `delete_simulator` |
| `tether simulator run [--model <type>] [--os v] [--name n] [--keep] -- <command…>` | `create_simulator` (temporary), `boot_device`, then the command with `TETHER_DEVICE=<id>`, then `delete_simulator` |
| `tether devices select [<device>]`, `tether devices remove <device>`, `tether devices unpair <device>`, `tether mirror start\|stop\|reconnect [<device>]` | `select_device`, `remove_device_from_list`, `unpair_device`, `start_mirroring`, `stop_mirroring`, `reconnect_mirroring` |
| `tether screenshot [-o file]`, `tether elements [--interactive]` | `screenshot`, `describe_ui` |
| `tether tap`, `tether double-tap`, `tether long-press`, `tether swipe`, `tether drag`, `tether scroll`, `tether pinch` | `tap`, `double_tap`, `long_press`, `swipe`, `drag`, `scroll`, `pinch` |
| `tether type [--clear]`, `tether fill`, `tether key`, `tether press [--hold ms]`, `tether crown <amount> [--ms]`, `tether system`, `tether rotate <orientation>`, `tether fold <closed\|half-open\|open\|degrees>`, `tether back`, `tether hide-keyboard` | `type_text`, `fill`, `press_key`, `press_button`, `rotate_crown`, `system_action`, `rotate`, `set_device_setting`, `go_back`, `hide_keyboard` |
| `tether alert [<action>]` | `get_alert`, `handle_alert` |
| `tether webviews`, `tether webviews open [id]`, `tether web-element <selector> [--page]`, `tether web-html [selector] [--page] [--max]`, `tether web-console [--page] [--limit]`, `tether web-eval <expression> [--page]` | `list_webviews`, `open_web_inspector`, `inspect_webview_element`, `get_webview_html`, `get_webview_console`, `evaluate_webview_js` |
| `tether wait-for <label> [--gone] [--within s]` | `wait_for` |
| `tether apps [--system] [--running]`, `tether launch`, `tether terminate`, `tether install`, `tether uninstall`, `tether open-url`, `tether foreground` | `list_apps`, `launch_app`, `terminate_app`, `install_app`, `uninstall_app`, `open_url`, `get_foreground_app` |
| `tether crashes [--wait s]`, `tether crash <id> \| --latest [--app name] [--wait s]`, `tether logs`, `tether app-data` | `list_crash_reports`, `read_crash_report`, `read_logs`, `download_app_data` |
| `tether app-files <bundle id> [folder]`, `tether app-file-read <bundle id> <path> [--to path]`, `tether app-file-write <bundle id> <path> (--text t \| --from file)` | `list_app_files`, `read_app_file`, `write_app_file` |
| `tether language <language \| locale> [--region code]` | `set_device_language` |
| `tether settings`, `tether settings set <key> <value>`, `tether diagnostics [--output folder]` | `get_tether_settings`, `set_tether_setting`, `export_diagnostics` |
| `tether record start`, `tether record stop` | `start_recording`, `stop_recording` |
| `tether network start\|stop\|status\|clear`, `tether network requests [--url t] [--method m] [--status s] [--after id] [--limit n]`, `tether network request <id> [--body b] [--max-bytes n] [--curl]`, `tether network har [--path file]`, `tether network conditions [<preset>] [--latency ms] [--down kbps] [--up kbps] [--failure pct] [--offline] [--hosts a,b]` | `network_start`, `network_stop`, `network_status`, `network_clear`, `network_requests`, `network_request`, `network_export_har`, `network_set_conditions` |
| `tether schemes <project>`, `tether build-run <project>` | `list_schemes`, `build_and_run` |
| `tether tools [<tool>]` | none: the list, or one tool's full description and arguments |
| `tether call <tool> key=value …` | any tool, including the view inspection and settings tools |
| `tether app open [--hidden \| --headless]`, `tether app quit`, `tether headless`, `tether mcp [status]`, `tether mcp on\|off`, `tether mcp setup claude\|codex [--print] [--headless]`, `tether mcp config` | no tool: they act on Tether itself, without its MCP server |

## Running Tether headless

## A temporary simulator for one command

`tether simulator run [--model <type>] [--os v] [--name n] [--keep] -- <command…>` makes a
temporary simulator (`--model` defaults to `iPhone 17 Pro`, `--name` to `tether-run-<pid>`),
boots it, runs the command with `TETHER_DEVICE=<id>` in its environment, deletes the simulator
and exits with the command's status. Control-C and termination reach the command, and the
simulator is still deleted. The connection stays open for the whole run, so Tether also deletes
the simulator if `tether` is killed. `--keep` makes an ordinary simulator and leaves it: it
prints the id after the command and does not delete it. Every `tether` command that takes
`--device` reads `TETHER_DEVICE` when no device is given, so the command's own `tether tap` or
`tether screenshot` reaches that simulator without naming it. In a CI job:
`tether simulator run --model "iPhone 17" -- ./run-ui-checks.sh`.

`tether headless` runs Tether in the terminal that started it, with no window, Dock icon or menu
bar item, and its MCP server on for the run (the saved switch does not change). It prints one
line per event: start and stop, devices coming and going, tool calls, approvals, requests for the
person and their answers. Control-C quits it as Quit does. If another Tether is running it
refuses with exit status 6 and leaves that copy alone; `tether app quit` stops the other copy,
and `--socket <path>` runs a second one beside it.

The person answers in the terminal: **y** allows once, **a** allows the tool for the rest of the
run (not for `evaluate_webview_js` or `write_app_file` with `source`, which take **d**, don't ask
again for that agent, instead), **n** denies an approval or declines a request, **done** says a request for the person is
finished, **status** shows the server and the devices, **quit** quits. Open requests are numbered;
with several open, add the number (`y 2`). Approvals and requests also come as Mac notifications
with buttons; whichever answer comes first wins and the other goes away.

Options: `--allow all` or `--allow open_url,install_app` runs those tools without asking for this
run (an action that erases data still asks; `--allow all` leaves out `evaluate_webview_js` and
`write_app_file` with `source`, so name them to allow them; an unknown name is refused with the
valid ones listed); `--json` prints one JSON object per line; `--verbose` adds the app's log;
`--no-notifications` answers only in the terminal; `--socket <path>` sets where the MCP server
listens. It is a Unix socket, not a port: only processes on this Mac that can open the file
reach it, and the file's permissions guard it.

`tether app open --headless` starts it in the background, writing its events to
~/Library/Logs/Tether/Headless.log; answers then come only from notifications, and
`tether app quit` stops it. `tether mcp setup claude --headless` (or codex) makes the agent's
helper start Tether headless instead of hidden. While Tether is headless the server's
instructions say so, and the window tools are not offered: show the person screenshots of the
steps that matter.

## A Debug build of Tether (contributors)

A Debug build is `dev.tether.Tether.debug` ("Tether Debug") with its own socket
(~/Library/Application Support/Tether Debug/mcp.sock), folders, Keychain items and quit request,
so it never touches the release app. Signed ad hoc, it keeps remote control's keys in a file in
its folder and passcodes only until it quits, instead of in the Keychain. The `tether` and `tether-mcp` inside it reach it; any other
copy reaches the release unless `TETHER_BUNDLE_ID=dev.tether.Tether.debug` is set, with
`--socket` (or `TETHER_MCP_SOCKET`) pointing at the Debug socket.
