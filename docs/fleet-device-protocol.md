# Fleet device protocol

This page describes the connection a client opens to a Fleet hub to drive one booked device: the
WebSocket behind `tether-fleet device connect`, the MCP `connect_device` tool and `attach()` in the
[Node client](../Fleet/Client/README.md). Use it to write a client in another language. Reserving
the device first is described in [Fleet from the command line](fleet-cli.md#recover-a-reservation).
The hub's other addresses, with their fields and statuses, are in the [Fleet HTTP API](fleet-api.md).

## Open the connection

A booking reaches `reserved` through `POST /api/v1/bookings/{id}`. Attach it once, within the
`attachBy` deadline of its receipt (about 15 seconds):

```
GET /api/v1/bookings/{id}/attach?sessionId={sessionId}&revision={revision}
Authorization: Bearer <device-control token>
Connection: Upgrade
Upgrade: websocket
```

- `{id}` is the booking ID (`<unix seconds>-<UUID>`), and `sessionId` and `revision` are the ones
  the booking was made with, in that order.
- The token goes only in the `Authorization` header, never in the URL. Browsers cannot set that
  header on a WebSocket, so this connection is for programs: Node 22 and newer, Rust, Python and
  the like.
- The hub answers `409 Booking cannot be attached.` when the booking is not reserved, was
  attached before, or names another device. It answers 401 for a wrong token. A booking attaches
  once: after a dropped connection, make a new booking.
- Behind an access proxy that admits programs by service token, send the proxy's headers with this
  request as with every other ([Service headers](fleet-proxy.md#service-headers-for-macs-and-programs)).

### Lab phones

A booking is for a simulator or an emulator. An enrolled real phone that the token's
[device pool](fleet-lab-phones.md#name-the-phones-in-a-device-pool) names is claimed directly,
without a booking. Send the header `x-tether-real-devices: 1` with the listing and with the claim:

```
GET /api/v1/devices
GET /api/v1/devices/{sessionId}?revision={revision}&wait={seconds}
```

The second is a WebSocket that speaks the same protocol. `wait` is optional, as for any other
device. The hub answers 403 when it has no device pools. A hub from before lab phones ignores the header and lists
its virtual devices, so accept only rows whose `kind` is "physical" and that have a `lab` object.
The hub does not count a lease for such a hold unless the pool sets a limit: end it yourself with
`disconnect_device`.

A phone refuses `boot_device`, `shutdown_device`, `restart_with_build`, `save_baseline`, `fold`,
`toggle_keyboard` and the `environment` of `launch_app`. Of the steps inside a device it takes only `uninstall_app`. It
installs only builds whose `target` in the library is "device", and any APK that has code for it.
[Lab phones](fleet-lab-phones.md#install-a-build-on-a-phone) says the rest.

## Framing

Every message in either direction is one JSON object, sent as a 4-byte big-endian length followed
by that many bytes of UTF-8 JSON. Frames travel in **binary** WebSocket messages, and they are a
byte stream: one frame can span several WebSocket messages and one message can carry the end of
one frame and the start of the next. A text message ends the connection.

| Limit | Value |
| --- | --- |
| Largest request (client to hub) | 64 KiB |
| Largest reply (hub to client) | 12 MiB |
| Length 0 | refused |
| Idle time before the hold ends | 300 seconds without a request, or `idleTimeoutSeconds` in the device's row when the hub's operator changed it |
| Longest operation | 180 seconds, 360 for `boot_device` or `startSeconds` in the device's row when its Mac allows more, 630 for `restart_with_build` (750 when the hub adds launch variables) after up to 120 in which the hub sends the build |
| Requests in flight | one: send the next only after the reply |

## Messages

The first frame comes from the hub once the Mac has the device:

```json
{"status":"ready"}
```

Instead of `ready`, the hub can send `{"status":"failed","message":"…"}` (the Mac refused) or
`{"status":"waiting","reason":"load"}` (the Mac is busy; the reason is `load`, `another_starting`,
`low_memory` or `capacity`). Both end the connection.

A claim of [`any` or `pool`](fleet-api.md#get-apiv1devicesany) gets
`{"status":"selected","session":"…","revision":"…","cold":false}` in place of `ready`, which names
the device taken; `cold` says that it had to be started. A program that sent the header
`tether-routing` also reads `routing`, "list" or "warm": the rule the device was chosen by. An
older hub leaves it out.

A Mac can have [limits of its own](fleet-sessions.md#limits-of-a-mac). A program that sends the header
`tether-limit-reasons: 1` with the claim also reads which one is reached: `ios_limit`,
`android_limit`, `running_limit` or `memory_budget`. Without the header the reason is `capacity`. `low_memory` needs no
header.

After `ready`, the client sends requests:

```json
{"tool":"tap","arguments":{"x":120,"y":540}}
```

and reads exactly one reply for each:

| Reply | Meaning |
| --- | --- |
| `{"status":"done","text":"…"}` | The action finished. `text` is plain text or a JSON document. |
| `{"status":"image","mime":"image/png","data":"<base64>"}` | A screenshot. |
| `{"status":"failed","message":"…"}` | The Mac refused the action, or it failed. Part of it may have happened: look at the device before repeating it. |
| `{"status":"released"}` | The answer to `disconnect_device`: the device is free. |

Requests and replies refuse unknown fields. The tools a client can send, and their arguments
(names in code type; values in quotes):

| Tool | Arguments |
| --- | --- |
| `boot_device` | none, or `admission` "immediate" (start now or not at all) with an optional `serviceTier` ({"name":"lean","keep":[]}) |
| `shutdown_device` | none |
| `query_ui_tree` | none (the screen's elements with refs such as "@e3"), or only `reach`: an array of targets to check |
| `screenshot` | `format`: "png" or "jpeg" |
| `tap` | Use `x` and `y`, `label`, `identifier` or `ref`. Optional `holdMs` (1 to 60000) gives a long press. With an element, `at` [0.9,0.5] sets the position as fractions of its width and height. For a guarded press send only `ref` and `if_checked` (true or false). |
| `double_tap` | `x` and `y`, or `ref`, with an optional `at` as for a tap |
| `swipe` | `from_x`, `from_y`, `to_x`, `to_y`, optional `duration_ms` |
| `pinch` | `x` and `y`, or `ref`; `scale`, optional `duration_ms` |
| `scroll` | `direction`, optional `distance` and `stop_before_lift` |
| `settle` | optional `timeout_ms` and `format` |
| `go_back` | none |
| `rotate` | `orientation`, optional `timeout_ms` (up to 600000) |
| `fold` | only `value`: the posture of a foldable device |
| `hide_keyboard` | none |
| `toggle_keyboard` | none |
| `type_text` | `text`, optional `clear` (true or false) and `typing` ("auto", "direct" or "keys"); a Mac too old for `typing` refuses the call |
| `press_key` | `key`: "return", "enter", "tab", "space", "backspace", "delete", "forwarddelete", "escape", "esc", "up", "down", "left", "right", "home", "end", "pageup" or "pagedown" |
| `press_button` | `button`, as the device offers it ("home", "lock" and the like) |
| `clear_app_data` | `bundle_id`: one exact app; the Mac asks for approval. On a lab iPhone it uninstalls the app and installs the build of this hold again, and the reply says so |
| `install_app` | only `buildId`: a build uploaded to the hub; the Mac asks for approval |
| `restart_with_build` | only `buildId`: the build this hold installed. Restarts the device, installs the build again, clears its app's data and launches it, after one approval, and one more when the hub's launch defaults add variables. Only when the device's row has restartWithBuild true |
| `terminate_app` | `bundle_id`: one running app that a person installed |
| `open_url` | `url`: an address with a scheme, never file:; the Mac asks for approval |
| `launch_app` | `bundle_id`, or `buildId` of an installed build; optional `arguments` (an object), `terminate_running` (true or false), `wait_seconds` (1 to 120, 30 without it) for the app to draw, and `environment`: up to 32 variables named APP_… or QA_…, iOS simulators only, which needs `terminate_running` true |
| `list_apps` | none, or `include_system` and `running_only` (true or false) |
| `get_foreground_app` | none |
| `uninstall_app` | `bundle_id`: one app a person installed; the Mac asks for approval every time. On a lab phone, never an app the phone keeps |
| `set_app_permission` | `bundle_id`, `action` ("grant", "revoke" or "reset") and `service`, such as "photos" or "all" |
| `list_app_permissions` | `bundle_id` |
| `get_user_defaults` | `bundle_id`, optional `domain` (an app group of the app) and `key` |
| `set_user_default` | `bundle_id`, `key` and `value` (any JSON but null, up to 48 KiB), optional `domain` and `type`: "string", "integer", "real", "bool", "date", "data", "array" or "dictionary" |
| `delete_user_default` | `bundle_id` and `key`, optional `domain` |
| `get_device_settings` | none |
| `set_device_setting` | `setting`, a name from the answer to the row above, and `value` |
| `set_device_language` | Simulator only. `language`, `region` or both, or only `locale`, such as "fr_CA" |
| `set_time_zone` | `zone`, such as "Asia/Singapore" |
| `set_location` | `latitude` and `longitude` in degrees |
| `clear_location` | none |
| `play_route` | `points`: 2 to 500 objects with a latitude and a longitude; optional `speed` in metres per second (0.1 to 1000) |
| `set_status_bar` | at least one of `time`, `data_network`, `wifi_mode`, `wifi_bars` (0 to 3), `cellular_mode`, `cellular_bars` (0 to 4), `operator_name`, `battery_state`, `battery_level` (0 to 100) and `clean` (true or false) |
| `clear_status_bar` | none |
| `reset_keychain` | none; the Mac asks for approval every time |
| `simulate_memory_warning` | none |
| `simulate_biometric` | `sensor` ("face_id" or "touch_id") and `action` ("enroll", "unenroll", "match" or "nonmatch"); the Mac asks for approval every time |
| `send_push_notification` | `bundle_id` and `payload`, an object of up to 8 KiB |
| `incoming_call` | `action` ("ring" or "end") and `number` |
| `incoming_sms` | `number` and `text` |
| `read_logs` | none, or `process`, `subsystem`, `text`, `level` ("debug", "info", "notice", "error" or "fault"), `last_seconds` (1 to 86400) and `limit` (1 to 1000) |
| `list_crash_reports` | none, or `kind` ("crash", "hang", "diagnostic" or "all"), `app`, `limit` (1 to 200) and `wait_seconds` (0 to 120) |
| `read_crash_report` | `id` from the list, or `latest` (true) with optional `app` and `wait_seconds`; optional `raw` (true or false) |
| `save_baseline` | `name`: a new version such as "shop@1" that keeps this disposable device ([Save the device you hold](fleet-disposable-workers.md#save-the-device-you-hold)), as told below |
| `disconnect_device` | none: release the device and end the booking |

Use `if_checked` with the **current** state of a switch or checkbox from `query_ui_tree`.
The Mac checks the ref, state and hit target before pressing. Read the control again to
verify the result. If the request fails or the connection drops, inspect the device
before deciding what to do. Never fall back to an unguarded press. Fleet MCP clients
can set the desired state through a [flow](flows.md) with `turn_on` or `turn_off`.

The hub can add tools and arguments; an older hub answers an unknown one with `failed`. A Mac that is
older than `open_url`, `terminate_app`, `restart_with_build` or `save_baseline`, or than builds for lab phones, is
never asked: the hub answers `failed` and says so. The same goes for the tools from `list_apps` to
`read_crash_report`, which act [inside the device](fleet-device-control.md#work-inside-the-held-device).
They are for simulators and emulators, except that a lab phone takes `uninstall_app`. Their readings answer with a JSON document, which has
`"cut":true` when there was more, and their changes with a sentence.

`save_baseline` is only for whoever made the booking, and only for a device whose row has
`saveBaseline` true. `done` says that the save began, and ends the hold; how the save ends is in the
booking's `baseline`. A refusal is `failed` with a sentence that begins with
`baseline_save_refused: `, and the hold goes on.

On a device booked with [retention
`none`](fleet-disposable-workers.md#book-a-device-that-leaves-nothing-behind), `share_live`,
`watch_activity`, `start_flow_video` and `save_baseline` fail with a sentence that says so, and the hold goes on.

One more request, `lease_channel` without arguments, asks the hub for a second connection that
carries the files and ports of the held device, and the commands of an emulator. What it answers and
how the channel works is in [Files and ports of a held device](fleet-files-and-ports.md#how-it-works).
[The lease channel](fleet-lease-channel.md) has its format.

The live screen is not part of this connection. It is
[a WebSocket of its own](fleet-api.md#the-messages-of-a-screen-socket), opened beside this one.

## A worked example

```
client → GET /api/v1/bookings/1767225600-…/attach?sessionId=…&revision=… (upgrade)
hub    ← 101 Switching Protocols
hub    ← 00 00 00 12 {"status":"ready"}
client → 00 00 00 2C {"tool":"tap","arguments":{"x":120,"y":540}}
hub    ← 00 00 00 20 {"status":"done","text":"Done."}
client → 00 00 00 32 {"tool":"screenshot","arguments":{"format":"png"}}
hub    ← 00 00 00 3B {"status":"image","mime":"image/png","data":"iVBORw0KGgo="}
client → 00 00 00 2B {"tool":"disconnect_device","arguments":{}}
hub    ← 00 00 00 15 {"status":"released"}
```

The lengths count the bytes of the JSON after them. A real screenshot's `data` is the whole image
in base64, up to the 12 MiB reply limit.

## When the outcome is unknown

A request whose reply never arrives (the connection closed, the client gave up waiting, the
process stopped) may or may not have run on the device. Report it as unknown and **never send it
again** on its own: a repeated `type_text` types twice, a repeated `install_app` installs twice, a
repeated `open_url` can order twice and a repeated `send_push_notification` arrives twice.
Look at the device (a screenshot or `query_ui_tree` on a new booking) before deciding.

There is no reconnection. When the connection drops, the hub ends the booking and frees the device
after its own cleanup. Close the connection with `disconnect_device` and wait for `released`; a
client that only closes the socket leaves the release to the hub, which also works but is slower.

The booking keeps its own time limit. Renew it with `POST /api/v1/bookings/{id}/renew` and a total
`leaseSeconds` counted from the attachment, up to the booking's `maxLeaseSeconds`. A booking made
without `leaseSeconds` has the hub's default length, or is refused where the operator set none; the
receipt says what it got. The hub's own ceiling is one hour unless its operator changed it (12 hours
at most). Watch
`GET /api/v1/bookings/{id}`: any status other than `attached` means the hold has ended.

## Stability and versions

The attach URL carries no version today. The rules this protocol keeps:

- Within version 1, the hub only adds: new tools, new optional arguments, new reply kinds that
  answer only new requests. A reply to a request that exists today keeps its shape.
- A client sends only the fields listed here. Fields it does not know in a reply are a sign of a
  newer, incompatible hub: end the connection and report it rather than guess.
- An incompatible change gets a new path (for example `/api/v1/bookings/{id}/attach2`) next to
  the old one, so an existing client keeps working until its owners move.
