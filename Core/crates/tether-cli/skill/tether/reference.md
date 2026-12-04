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
  (such as `26.3`). Creates it shut down.
- `delete_simulator`: `device`*. Asks the person first; simulators only.
- `remove_device_from_list`: `device`*. Simulators and emulators only; not deleted, and the
  list shows it again while it runs.

## Tether's window (rarely needed; for the person watching)

- `select_device`: `device`. Selects it in Tether's sidebar.
- `start_mirroring`, `stop_mirroring`, `reconnect_mirroring`: `device`. Booted devices only;
  stopping leaves the device running.

## Looking

- `screenshot`: `resolution` (`points` | `native`), `format` (`png` | `jpeg`).
- `save_screenshot`: `path` (a file ending .png/.jpg/.jpeg, or a folder).
- `describe_ui`: `interactive_only`.
- `wait_for`: `label`, `identifier`, `value`, `role`, `timeout_ms`, `gone`.
- `get_foreground_app`.

## Touch and keys

- `tap`, `double_tap`: `label`, `identifier`, or `x` with `y`.
- `long_press`: the same, and `duration_ms`.
- `swipe`: `from_x`, `from_y`, `to_x`, `to_y`, or `path` (2 to 500 points of `x`,`y`), and `duration_ms`.
- `drag`: the same as `swipe`, and `hold_ms`.
- `pinch`: `scale`*, `x`, `y`, `duration_ms`.
- `scroll`: `direction`* (`up` | `down` | `left` | `right`), `distance` (0 to 1).
- `type_text`: `text`*, `submit`.
- `fill`: `fields`* (each `label` or `identifier`, `text`*, `clear`), `submit`.
- `press_key`: `key`* (return, escape, tab, space, delete, an arrow, home, end, pageup,
  pagedown or one character), `modifiers` (`shift`, `control`, `option`, `command`).
- `go_back`.
- `hide_keyboard`.
- `rotate`: `orientation`* (`portrait`, `landscape_left`, `landscape_right`,
  `portrait_upside_down`, `left`, `right`). Simulators and Android emulators.
- `press_button`: `button`* (`home`, `lock`, `volume_up`, `volume_down`, `siri`, `app_switcher`,
  `side`, `action`), `hold_ms` (hold before releasing, 1 to 10000).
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
  threw. Asks the person first.

## Apps

- `list_apps`: `include_system`, `running_only`.
- `launch_app`: `bundle_id` or `name`, `arguments`, `environment`, `terminate_running`.
- `terminate_app`, `uninstall_app`: `bundle_id`*.
- `install_app`: `path`* (absolute: a `.app` or `.ipa` for Apple devices, an `.apk` for Android).
- `open_url`: `url`*.
- `download_app_data`: `bundle_id`*, `destination` (an absolute folder).
- `start_recording`: `path` (.mov or .mp4).
- `stop_recording`.

## Diagnostics

- `read_logs`: `process`, `subsystem`, `text`, `level` (`debug` | `info` | `notice` | `error` |
  `fault`), `last_seconds`, `limit`.
- `list_crash_reports`: `kind` (`crash` | `hang` | `diagnostic` | `all`), `app`, `limit`.
- `read_crash_report`: `id`*, `raw`.

## Build

- `list_schemes`: `project`* (absolute path; takes no device).
- `build_and_run`: `project`*, `scheme`, `configuration`.

## Asking the person

- `request_user`: `message`*, `device`, `reason` (`authentication` | `device_locked` | `other`).

## Network capture (offered when Tether can record traffic)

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

- `get_device_settings`. On a foldable (iPhone Duo) it adds the posture and the display in use;
  the posture is read-only on simulators.
- `set_device_setting`: `setting`* (`appearance`, `text_size`, `increase_contrast`,
  `reduce_motion`, `reduce_transparency`, `show_borders`, `voice_over`, `color_filter`,
  `liquid_glass`, `volume`), `value`* (its description lists what each takes).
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
  `path`*, `group`, and `content` (text) or `source` (an absolute path on the Mac).

## The `tether` command for each tool

| Command | Tool |
| --- | --- |
| `tether devices [--booted]`, `tether boot <device>`, `tether shutdown <device>`, `tether sim-create <name> --model <type> [--os v]`, `tether sim-delete <device>` | `list_devices`, `boot_device`, `shutdown_device`, `create_simulator`, `delete_simulator` |
| `tether devices select [<device>]`, `tether devices remove <device>`, `tether mirror start\|stop\|reconnect [<device>]` | `select_device`, `remove_device_from_list`, `start_mirroring`, `stop_mirroring`, `reconnect_mirroring` |
| `tether screenshot [-o file]`, `tether elements [--interactive]` | `screenshot`, `describe_ui` |
| `tether tap`, `tether double-tap`, `tether long-press`, `tether swipe`, `tether drag`, `tether scroll`, `tether pinch` | `tap`, `double_tap`, `long_press`, `swipe`, `drag`, `scroll`, `pinch` |
| `tether type`, `tether fill`, `tether key`, `tether press [--hold ms]`, `tether crown <amount> [--ms]`, `tether system`, `tether rotate <orientation>`, `tether back`, `tether hide-keyboard` | `type_text`, `fill`, `press_key`, `press_button`, `rotate_crown`, `system_action`, `rotate`, `go_back`, `hide_keyboard` |
| `tether alert [<action>]` | `get_alert`, `handle_alert` |
| `tether webviews`, `tether web-element <selector> [--page]`, `tether web-html [selector] [--page] [--max]`, `tether web-console [--page] [--limit]`, `tether web-eval <expression> [--page]` | `list_webviews`, `inspect_webview_element`, `get_webview_html`, `get_webview_console`, `evaluate_webview_js` |
| `tether wait-for <label> [--gone] [--within s]` | `wait_for` |
| `tether apps [--system] [--running]`, `tether launch`, `tether terminate`, `tether install`, `tether uninstall`, `tether open-url`, `tether foreground` | `list_apps`, `launch_app`, `terminate_app`, `install_app`, `uninstall_app`, `open_url`, `get_foreground_app` |
| `tether crashes`, `tether crash <id>`, `tether logs`, `tether app-data` | `list_crash_reports`, `read_crash_report`, `read_logs`, `download_app_data` |
| `tether app-files <bundle id> [folder]`, `tether app-file-read <bundle id> <path> [--to path]`, `tether app-file-write <bundle id> <path> (--text t \| --from file)` | `list_app_files`, `read_app_file`, `write_app_file` |
| `tether language <language \| locale> [--region code]` | `set_device_language` |
| `tether record start`, `tether record stop` | `start_recording`, `stop_recording` |
| `tether schemes <project>`, `tether build-run <project>` | `list_schemes`, `build_and_run` |
| `tether call <tool> key=value …` | any tool, including the network, view inspection and settings tools |
| `tether app open [--hidden]`, `tether app quit`, `tether mcp [status]`, `tether mcp on\|off`, `tether mcp setup claude\|codex [--print]`, `tether mcp config` | no tool: they act on Tether itself, without its MCP server |
