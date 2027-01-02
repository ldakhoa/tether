# Fleet HTTP API

The routes of a hub that a script can use. Task guides explain what each feature
is for ([builds](fleet-builds.md), [runs](fleet-runs.md), [device control](fleet-device-control.md),
[people and tokens](fleet-people.md)); this page says exactly what to send and what comes back.

Addresses are paths on the hub's own origin, for example `https://hub.example.com/api/v1/builds`.

What the `tether-hub` and `tether-fleet` commands print, such as `tether-hub status --json` and
`access status --json`, is described with those commands: [running the hub](fleet-operations.md),
[settings](fleet-configuration.md), [alerts](fleet-alerts.md) and
[reaching the hub](fleet-access.md).

## How to call

Send JSON with `content-type: application/json`, except where a route takes a file. A reply is
JSON unless its section says otherwise. An id in a path is written `:id`.

A caller is known to the hub in one of two ways:

- **By a token.** Create one in the browser (**Settings → Tokens**) or with the `token` action of
  [`POST /api/account`](#post-apiaccount-action-token), and send `authorization: Bearer <token>`.
  A token is shown once and never uses cookies. On the build library, runs, recordings and
  webhooks a request that carries an `origin` header must name the hub's own origin. Device,
  booking and session routes accept no `origin` header and no cookie at all.
- **By a signed-in browser.** The cookie the hub sets when someone signs in. A request that
  changes something must also send an `origin` header with the hub's own origin.

A `**Callers:**` line lists everyone who may use a route, spelled as below. Anyone else is
refused; see [Replies and errors](#replies-and-errors).

| Caller | Meaning |
| --- | --- |
| no sign-in | No cookie and no token. |
| admin, developer, qa, viewer | A member signed in with a cookie, by role. [People](fleet-people.md) says what each role may do. |
| view token | A token made without **write**, **devices** and **host**. It reads builds, runs and recordings. |
| write token | A token made with **write**. It reads, uploads builds, comments and runs, and manages review webhooks. |
| device token | A token made with **devices**. It controls devices. |
| host token | A token made with **host**: the one a Mac connects with. |
| operations token | A token made with **operations**. It reads the [operational history](#operational-history), and to every other route it is an unknown token. |
| booking secret | Not a token of an account but the secret of [one booking](#post-apiv1bookingsidhandover), sent the same way. Device, booking and session routes other than its booking's answer it with `403`; elsewhere it is an unknown token. |
| administrator token | A token made with [`POST /api/v1/admin/tokens`](#post-apiv1admintokens). It reaches the [hub administration](#hub-administration), the events and the usage, and nothing else. |
| members | Shorthand for admin, developer, qa and viewer. |
| unknown token | A token the hub does not know or has revoked. |
| anyone | Shorthand for every row above. |

## Replies and errors

A refusal is a JSON object. `error` is a sentence for a person and can change. A script reads the
status and these fields, which every refusal has:

| Field | Type | Meaning |
| --- | --- | --- |
| code | string | Why, as a word from the [table of codes](#codes). A word never changes its meaning. Go by the status for one you do not know. |
| retryable | boolean | Whether the same request can work later: the hub did nothing with it, and what stood in the way can pass. |
| retryAfterSeconds | integer? | When to send it again, where the hub knows. The same number as `retry-after`. |
| outcome | "unknown"? | Only with `outcome_unknown`: the hub cannot say whether it was done. |
| requiredVersion | string? | Only with `client_too_old`: the oldest client version the hub answers. |

A section names a field only when it has more than these. A hub from before these fields sends
`error` alone.

A client may say which program and version it is with the header `x-tether-client`, such as
`x-tether-client: tether-fleet/1.2.0`. A hub that needs a newer one answers every request under
`/api/v1/` with `426` and `client_too_old`. No client is refused today, and one that sends no such
header never is.

These statuses can come from any route, and a section lists a status only when it adds something:

| Status | Meaning |
| --- | --- |
| 400 | The request was not understood: a field missing, of the wrong type or out of range. |
| 401 | The caller is not signed in, or the token is unknown or revoked. |
| 403 | The caller is known but the role or the token's scope may not do this. |
| 404 | There is no such item, or the caller may not know it exists. |
| 408 | An upload took too long. |
| 409 | The request conflicts with what the hub holds: a name in use, a review that is done. |
| 413 | The body is larger than the route accepts. |
| 415 | The body has a content type the route does not take. A route that takes JSON wants `application/json`. A request that names no content type is taken as JSON; `curl -d` names a form, so add `-H 'content-type: application/json'`. |
| 429 | Too many requests. Wait and try again. |
| 500 | The hub could not finish. Nothing was changed unless the route says so. |
| 503 | The hub is busy or a Mac did not answer. |
| 507 | The hub's disk is full. |

Which of `401` and `403` a caller who is not on a route's `**Callers:**` line gets:

| Caller not listed | Library, runs, webhooks and settings | Account changes, your picture, join, leave, watching, changes to a Mac, requests to Macs about components and handing over someone's booking | Devices, bookings, sessions, token and status | Fleet status, account, picture and component reads | Publishing a live view | Operational history | Hub administration |
| --- | --- | --- | --- | --- | --- | --- | --- |
| no sign-in | `401` | `401` | `401` | `401` | `403` | `401` | `401` |
| signed-in member | `403` | `403` | `401` | `401` | `403` | `403` | `403` |
| view, write or device token | `403` | `403` | `403` | `401` | `403` | `403` | `401` |
| host token | `401` | `403` | `401` | `401` | `401` | `401` | `401` |
| administrator token | `401` | `403` | `401` | `401` | `401` | `403` | `403` |
| unknown or revoked token | `401` | `403` | `403` | `401` | `401` | `403` | `401` |

A viewer gets `403` for [readiness](#get-apiaccountreadiness) and for the devices, systems or
saved devices [they could book](#get-apiaccountdevicesexplain). A signed-in member without
administrator access gets `403` for [components](#components) and
[delivery settings](#get-apiaccountdelivery).

The first two columns of the table assume that a request without a token which changes something
carries the hub's own `origin`. Without it the answer is `403`, signed in or not.

An expired token counts as revoked. Account addresses take no token, except for
[your own favorites and saved views](#your-favorites-and-views-from-a-script). The device, booking
and session routes answer `401` to any request with a cookie or an `origin` header, even with a
good token. The operational history answers `403` to a token with another site's `origin`.

`retry-after` is a number of seconds, the same as `retryAfterSeconds`. It comes with `429` for
sign-in, account changes and [signing in a command line](#post-apiv1clilogins), and with the `503`
of an upload, the first download of a build and a device inspection read when the hub has no turn
for them (2 seconds). It also comes with the `503` for booking a device whose Mac is
away: that is when to list devices again (30 seconds). It comes with no other status.

### Codes

The same words stand in a booking's receipt, in the explanation of a device and in the errors of
`tether-fleet`. "Statuses" says which HTTP refusals carry the code; `none` means it stands only in
those other places. "Again" is `retryable`.

| Code | Statuses | Again | Meaning |
| --- | --- | --- | --- |
| `bad_request` | 400 | no | The request was not understood: a field is missing, of the wrong type or out of range. |
| `not_signed_in` | 401 | no | The caller is not signed in, or sent no token this route takes. |
| `forbidden` | 403 | no | The caller may not do this. |
| `not_found` | 404 | no | There is no such item, or the caller may not know it exists. |
| `method_not_allowed` | 405 | no | The address does not take this method. |
| `request_timeout` | 408 | no | The request's body took too long to arrive. |
| `conflict` | 409 | no | The request conflicts with what the hub holds. |
| `gone` | 410 | no | The item existed and is no longer kept. |
| `too_large` | 413 | no | The body is larger than the route accepts. |
| `unsupported_media_type` | 415 | no | The body has a content type the route does not take. |
| `wrong_host` | 421 | no | The hub does not answer at this address. |
| `too_early` | 425 | yes | The item is not ready yet. |
| `upgrade_required` | 426 | no | The address takes only a WebSocket. |
| `too_many_requests` | 429 | yes | Too many requests. Wait before the next one. |
| `internal` | 500 | no | The hub could not finish, and cannot say how far it came. |
| `bad_gateway` | 502 | no | The Mac's answer did not arrive or could not be used. |
| `unavailable` | 503 | no | The hub or a Mac cannot do this now, and the hub cannot say when it can. |
| `gateway_timeout` | 504 | no | The Mac did not answer in time. |
| `storage_full` | 507 | no | The hub's disk is full, or a limit on what it keeps is reached. |
| `disk_reserve` | 507 | no | The upload would leave less free space on the hub's disk than the hub keeps free. |
| `token_revoked` | 403 | no | The hub does not know the token: it was revoked, has expired or was never made here. |
| `wrong_scope` | 403 | no | The hub knows the token, but it was made for something else. |
| `pool_refused` | 403 | no | No device pool gives this token what it asked for. |
| `client_too_old` | 426 | no | The hub needs a newer client. `requiredVersion` says which. |
| `hub_too_old` | none | no | The hub does not have what the client needs. The client's message says which hub version it needs. |
| `hub_busy` | 503 | yes | The hub has no turn free for this request. Nothing was done. |
| `hub_stopping` | 503 | yes | The hub is stopping. Nothing was done. |
| `hub_unavailable` | 503 | yes | The hub could not write the booking down, so it reserved nothing. Send the same booking again. |
| `admission_refused` | 403 | no | The operator's own check refused the booking. |
| `admission_unavailable` | 503 | yes | The operator's own check did not answer, so the hub reserved nothing. |
| `no_such_device` | 404 | no | No device has this session ID for this token. |
| `host_offline` | 503 | no | The Mac is not connected. Nothing was sent to it. To take a device, list devices again once it is: the revision is new then. |
| `platform_unavailable` | 503 | no | The device's Mac cannot run this platform now. List devices again once it can. |
| `stale_revision` | 404, 409 | no | The device changed since it was listed. List devices again. |
| `mac_not_for_agents` | 409 | no | The device's Mac also serves people, and this hub gives agents only Macs that serve agents alone. |
| `requirements` | 409 | no | The device does not meet the requirements. |
| `unreported` | 409 | no | The Mac did not report something the requirements ask about. |
| `unknown_model` | 409 | no | No Mac the token may use has or can make a device of that name. The sentence names the nearest. |
| `ambiguous_model` | 409 | no | The name fits several devices, which the sentence lists. Send the whole name of one. |
| `system_not_installed` | 409 | no | No Mac the token may use has that system version for the device. The sentence says which it has. |
| `agent_drain` | none | yes | The operator paused the Mac for new holds. |
| `updating` | none | yes | Tether on the Mac is being updated. The Mac gives out devices again afterwards. |
| `host_pressure` | 409 | yes | The Mac is over its load limit. |
| `ios_limit` | none | yes | The Mac runs as many simulators as it allows. |
| `android_limit` | none | yes | The Mac runs as many Android emulators as it allows. |
| `running_limit` | none | yes | The Mac runs as many simulators and emulators as it allows. |
| `agent_limit` | none | yes | Agents keep as many devices started on the Mac as it allows them. |
| `memory_budget` | none | yes | What runs on the Mac leaves too little of its memory for this device. |
| `low_memory` | none | yes | The Mac is short of memory, and starts wait until some is free. |
| `load_unknown` | none | yes | The Mac has not reported its load lately, so the hub cannot tell whether it has room. |
| `device_busy` | 409 | yes | Someone uses the device, it is starting, or it is being cleaned. |
| `device_cleaning` | none | yes | The Mac removes what the last hold left on the lab phone. The phone is free afterwards. |
| `device_locked` | none | yes | The lab phone is locked. Someone at the Mac has to unlock it. |
| `device_absent` | none | yes | The Mac does not see the lab phone, or cannot use it as it is. Someone has to look at the phone. |
| `device_blocked` | none | yes | The Mac could not clean the lab phone after its last hold. It tries again and gives the phone to nobody until then. |
| `host_full` | none | yes | The Mac opens as many connections as it can already. |
| `queued` | none | yes | Others wait for the device already. |
| `held` | none | yes | Another hold or booking has the device. |
| `account_full` | none | yes | The account holds as many devices as the hub allows at once. |
| `queue_full` | none | yes | The Mac's queue is full. |
| `account_queue_full` | none | yes | The account waits for as many devices as the hub allows. |
| `stale_id` | 400 | no | The booking ID was made too long ago, or its time is in the future. Make a new one. |
| `stale_run` | 400 | no | The run ID was made too long ago, or its time is in the future. |
| `run_closed` | 409 | no | The run was closed to new bookings. |
| `no_default_length` | 400 | no | The booking gives no length and the hub has no default. Send `leaseSeconds`. |
| `lease_too_long` | 400, 409 | no | The length is over the hub's limit, or over what this booking may be renewed to. |
| `wait_too_long` | 400 | no | The wait asked for is longer than the hub lets a request wait. |
| `invalid_length` | 400, 409 | no | The length is zero, over `maxLeaseSeconds`, or shorter than what the booking has already. |
| `holder_limit` | 429 | yes | The token holds and waits for as many devices as its `max_held` allows. The answer lists them. |
| `limit_reached` | 429 | yes | The account or the hub made as many bookings in the last hour as it may. |
| `changed` | 409 | no | The booking ID was used before with another request. |
| `no_such_booking` | 404 | no | This token has no booking with this ID, or it is no longer kept. |
| `interrupted` | 409 | no | The hub restarted during the booking. Make a new one. |
| `not_ready` | 409 | yes | The booking has no device yet, or is not attached yet. |
| `already_attached` | 409 | no | The booking is attached already. |
| `queue_expired` | none | yes | No device was free before the wait ended. |
| `client_gone` | none | yes | The booking waited until its turn, and nobody asked about it for a minute, so it left the line. |
| `create_failed` | none | yes | The Mac could not make the device for the booking. The receipt's `creation.reason` says why. What it had made of it is deleted. |
| `create_timed_out` | none | yes | The device the Mac made for the booking was not ready in time. It is deleted. |
| `attach_expired` | 409 | no | Nobody attached in time, so the hub let the device go. Make a new booking. |
| `cancelled` | 409 | no | The booking was cancelled. |
| `ended_by_operator` | 409 | no | An administrator ended the hold or the wait. The receipt's `reason` says why, if they did. |
| `hold_ended` | 409, 410 | no | The hold is over, or never began. The receipt says why. |
| `device_releasing` | 503 | yes | The device is being let go. It is free shortly. |
| `not_booted` | 409 | no | The device is not running, so there is nothing to read. |
| `outcome_unknown` | 502, 504 | no | The request reached the Mac and its answer did not come back. It may have been done: look at the device first. |
| `input_unavailable` | none | yes | The way to send input to the device is missing. Nothing was sent. |
| `device_stopped` | none | no | The device stopped by itself during the hold, and the hold has ended. The step did not run or did not finish. Take a device again. |
| `declined` | none | no | A person declined the step. Nothing was done. |
| `nobody_here` | none | no | The step needs a person's approval and nobody could give it. Nothing was done. |
| `action_failed` | none | no | The device or the client could not do it. The message says what is known. |
| `service_tier_unavailable` | none | no | The Mac does not start this kind of device with the service tier asked for. Nothing was started. |
| `watching_off` | none | no | The Mac's owner turned live views off. |
| `nothing_kept` | 409 | no | The device was booked with retention `none`: the hub and the Mac store and share nothing of it. |
| `too_many_builds` | none | yes | The Mac installs as many builds as it takes at once. Nothing was sent to the device. |
| `baseline_save_refused` | none | no | The held device was not saved, for the reason the message gives. Nothing changed, and the hold goes on. |
| `baseline_save_failed` | none | no | The hold ended and the save failed. Check the booking receipt for the reason. Ask the operator to check the requested version in the pool and confirm cleanup of the worker slot. |
| `preload_refused` | none | no | The build was refused before anything was installed. The hold has ended. |
| `preload_failed` | none | no | Installing the build did not succeed, and `installed` is `unknown`: look before you use the device. The hold has ended. |
| `wrong_target` | none | no | The build is made for another kind of device: another platform, a simulator instead of a real device, or the reverse. |
| `wrong_abi` | none | no | The device runs none of the ABIs the APK has native code for. |
| `os_too_old` | none | no | The device's system version is older than the build needs. |
| `profile_refused` | none | no | The build's provisioning profile has expired, does not contain the lab phone, or cannot be read. Nothing was installed. |
| `app_kept` | none | no | The app belongs to the lab phone. A hold does not replace or remove it. |
| `mac_too_old` | none | no | The Mac's Tether is too old for this. Nothing was sent to it. |
| `component_busy` | 409 | yes | Another installation or removal for the platform still runs on the Mac, or the hub has too many requests open. |
| `component_in_use` | none | yes | Devices on the Mac still use the runtime or image. |
| `component_not_owned` | none | no | Tether did not install the runtime or image, or it changed since, so Tether leaves it alone. |
| `component_unknown` | 400 | no | There is no such iOS runtime or Android image for the Mac, or it is not written as a version. |
| `component_installing` | none | yes | A Mac installs the system the booking asks for. The booking waits for it. |
| `installs_off` | 409 | no | The hub or the Mac does not allow installing this runtime or image. `by` says which. |
| `install_failed` | none | yes | The installation of the runtime or image failed. The tool's output is on the Mac. |
| `install_timeout` | none | yes | The installation did not finish within its time limit and was stopped. |
| `insufficient_disk` | none | no | The Mac has too little free disk space for what was asked: a device to make, a runtime or image, a build, a recording or a copied file. |
| `licence_not_accepted` | none | no | The Android image asks for a license that nobody accepted on the Mac. |
| `tools_missing` | none | no | Xcode or the Android SDK's command-line tools are missing on the Mac or do not answer. |
| `remove_failed` | none | yes | The removal of the runtime or image failed. The tool's output is on the Mac. |
| `component_stopped` | none | yes | The installation or removal was stopped on the Mac. A removal that had begun may still finish. |
| `state_unusable` | none | no | The folder on the Mac for the records of installed runtimes and images cannot be used. |
| `usage` | none | no | The command or its settings are wrong. Nothing was sent. |
| `local_use_off` | none | no | The Mac lends its devices to a fleet and takes no local commands. Ask the hub for a device. |
| `local_port_in_use` | none | no | Another program on this computer listens on the local port asked for. No rule was made. |
| `hub_unreachable` | none | yes | The client could not connect to the hub. Nothing was sent. |
| `connection_lost` | none | no | The connection to the hub broke before its answer arrived. Look before you repeat a change. |
| `no_session` | none | no | This machine holds no such device session. |
| `session_busy` | none | yes | Another action runs on the held device. Nothing was sent. |
| `confirmation_needed` | 409 | no | The request does more than it may do unasked: it fits more than one hold or token, or takes something away that the answer names. Nothing was done. Send `yes` to do it. |
| `changed_meanwhile` | 409 | no | Somebody changed it since the caller read it. Nothing was saved. `current` has it as it is now. |
| `local_only` | 403, 409 | no | Only the hub's own computer can do this. |
| `web_administration_off` | 403 | no | The hub's setting `web-administration` is off, so the fleet page changes nothing here. |
| `expired` | 403 | no | The sign-in proxy's token has expired. |
| `not_yet_valid` | 403 | no | The sign-in proxy's token is not valid yet. |
| `wrong_issuer` | 403 | no | The sign-in proxy's token has another issuer. |
| `wrong_audience` | 403 | no | The sign-in proxy's token is for another audience. |
| `algorithm` | 403 | no | The sign-in proxy's token is signed in a way the hub does not take. |
| `unknown_key` | 403 | no | The sign-in proxy's token is signed with a key the hub does not know. |
| `bad_signature` | 403 | no | The signature of the sign-in proxy's token is wrong. |
| `keys_unavailable` | 403 | yes | The hub could not fetch the sign-in proxy's keys. |
| `malformed` | 403 | no | The sign-in proxy's token cannot be read. |
| `not_invited` | 403 | no | The person behind the sign-in proxy has no invitation. |
| `needs_link` | 403 | no | The person has an account. They sign in once and link it. |
| `removed` | 403 | no | The person was removed from the fleet. |
| `not_set_up` | 403 | no | The fleet has no administrator yet. |
| `email_not_verified` | 403 | no | The sign-in proxy does not say that the person's email address is verified. |

## Reading a section

A section says who may call (**Callers**), the statuses its own calls show (**Status**), what it
takes (**Query**, **Body** for JSON, **Parts** for a form) and what it answers (**Reply**). In
Query and Parts a type is `string`, `integer`, `boolean`, `file` or quoted words
(`"asc"\|"desc"`). In Body and Reply it is also `number`, `object`, `array`, `null`, `map` (an object whose
keys are free), `any`, a shape named in [Shapes](#shapes), or a list in brackets. A `?` after a
type means the field may be missing. Nested fields are named `parent.child`, and the fields of
list items `list[].child`. A reply that is only a file is written
`**Reply `200` (`type`)**`; after the table of the same status, that line says the route can
answer such a file instead.

## Build requests

A [personal Mac](fleet-cloud-ios.md) accepts one device token's requests through a separate
write token of the same account. Check for `ios-builder` in the hub features. Use bearer
tokens without cookies or an Origin header. Keep both credentials private. The project
address contains the Mac's public token ID. Only the Mac chooses a repository, branch and
Xcode scheme. No action takes commands or a source URL.

The hub keeps requests for 24 hours. A queued request expires after ten minutes. A claimed
one has 30 minutes including upload and expires after 90 seconds without a heartbeat.
A failure has one of `offline`, `timeout`, `cancelled`, `revoked`, `revision`, `fetch`, `checkout`,
`dependencies`, `compile`, `package`, `upload` or `capacity`. Compiler text is optional.
Treat it as untrusted project data. Only `ready` identifies a build. Compare the project,
commit and request ID before using the returned build number.

To finish, the claiming Mac uploads the simulator app to [Builds](#post-apiv1builds)
with its write token, the commit as `label` and the `builder` part. The hub inspects and
hashes the file and saves the result with the new build in one transaction. A stale claim,
different commit or cancelled request cannot add a build this way. If the reply is lost,
use `pulse` to check the outcome before taking any other action. The build stays in the
team library under its usual access and deletion rules.

### `POST /api/v1/builders` action `check`

Read recent activity for this project and agent without requesting a build. The Mac checks
in by polling. A restart forgets polls. A current job can still show `busy` until it expires.
Pass the intended revision to detect a different approval. A recent poll neither reserves a
slot nor proves the Mac can fetch the revision.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Recent availability for this agent. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `check`. |
| commit | string? | Full lowercase Git commit ID. |
| project | string | Name followed by `@` and the public write token ID. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| agentId | string | Public ID of the caller's device token. |
| availability | string | `ready`, `busy`, `otherRevision` or `notSeen`. The last means no poll in the last 15 seconds and no current build for this agent. |
| project | string | Full project address. |

### `POST /api/v1/builders` action `request`

Queue one revision. Keep the ID before sending. Repeating the same ID and inputs with the same token returns the original request while retained.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Current result. |
| 400 | Invalid fields or revision. |
| 409 | That ID is in use or the request already ended. |
| 429 | Eight pending for this agent, 512 for this account or 8,192 for the hub in 24 hours. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `request`. |
| commit | string | Full lowercase Git commit, 40 or 64 hexadecimal digits. |
| id | string | Request ID, 32 lowercase hexadecimal digits. |
| project | string | Name followed by `@` and the public write token ID. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| job | object | The current request. |
| job.build | integer? | New simulator build number. |
| job.bundle | string? | Bundle ID read from the upload. |
| job.commit | string | Requested Git commit. |
| job.errors | array? | Compiler messages if shared. |
| job.id | string | Request ID. |
| job.project | string | Full project address. |
| job.reason | string? | Why the request failed. |
| job.scheme | string? | Scheme the Mac used. |
| job.sha256 | string? | SHA-256 of the stored archive in lowercase hexadecimal. |
| job.state | string | `queued`, `building`, `ready` or `failed`. |
| job.xcode | string? | Xcode version on the Mac. |

### `POST /api/v1/builders` action `status`

Read the original result after a disconnect. Use the requesting device token.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Current result. |
| 404 | No matching request for this token and selection. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `status`. |
| id | string | Request ID, 32 lowercase hexadecimal digits. |
| project | string? | Require a matching project address when given. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| job | object | The current request. |
| job.build | integer? | New simulator build number. |
| job.bundle | string? | Bundle ID read from the upload. |
| job.commit | string | Requested Git commit. |
| job.errors | array? | Compiler messages if shared. |
| job.id | string | Request ID. |
| job.project | string | Full project address. |
| job.reason | string? | Why the request failed. |
| job.scheme | string? | Scheme the Mac used. |
| job.sha256 | string? | SHA-256 of the stored archive in lowercase hexadecimal. |
| job.state | string | `queued`, `building`, `ready` or `failed`. |
| job.xcode | string? | Xcode version on the Mac. |

### `POST /api/v1/builders` action `next`

Claim the oldest matching request for the permitted agent. A restricted Mac sends the approved commit on every poll. A Mac with no available slot reports that it is busy without claiming work. Retry a lost reply with the same claim. Use a fresh claim for the next job.

**Callers:** write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Current result. |
| 409 | This claim has ended. Check the original request before starting another. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `next`. |
| agent | string | Public ID of the device token the Mac accepts. |
| busy | boolean? | True to report a busy slot without claiming. Defaults to false. |
| claim | string | Random pickup ID, 32 lowercase hexadecimal digits. Keep it on the Mac. |
| commit | string? | When the Mac approves one revision, its full Git commit ID. |
| project | string | Local project name without the writer ID. |
| recover | boolean? | True after a lost pickup to recover an active claim without taking new work. Defaults to false. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| job | null\|object | A claimed request, or `null` if none is available. |
| job.commit | string | Requested Git commit. |
| job.id | string | Request ID. |
| job.project | string | Full project address. |
| job.state | string | `building`. |

### `POST /api/v1/builders` action `pulse`

Refresh a live claim or read its final result. Stop work as soon as the state leaves `building`.

**Callers:** write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Current result. |
| 404 | No matching request for this token and selection. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `pulse`. |
| claim | string | Random pickup ID, 32 lowercase hexadecimal digits. Keep it on the Mac. |
| id | string | Request ID, 32 lowercase hexadecimal digits. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| job | object | The current request. |
| job.build | integer? | New simulator build number. |
| job.bundle | string? | Bundle ID read from the upload. |
| job.commit | string | Requested Git commit. |
| job.errors | array? | Compiler messages if shared. |
| job.id | string | Request ID. |
| job.project | string | Full project address. |
| job.reason | string? | Why the request failed. |
| job.scheme | string? | Scheme the Mac used. |
| job.sha256 | string? | SHA-256 of the stored archive in lowercase hexadecimal. |
| job.state | string | `queued`, `building`, `ready` or `failed`. |
| job.xcode | string? | Xcode version on the Mac. |

### `POST /api/v1/builders` action `fail`

End the claimed request without a build. An identical failure can be sent again.

**Callers:** write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Current result. |
| 404 | No matching request for this token and selection. |
| 409 | That ID is in use or the request already ended. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `fail`. |
| claim | string | Random pickup ID, 32 lowercase hexadecimal digits. Keep it on the Mac. |
| errors | array? | Only with explicit permission for a compile failure. Up to five one-line messages, 320 bytes each. |
| id | string | Request ID, 32 lowercase hexadecimal digits. |
| reason | string | One of the failure reasons above. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| job | object | The current request. |
| job.commit | string | Requested Git commit. |
| job.errors | array? | Compiler messages if shared. |
| job.id | string | Request ID. |
| job.project | string | Full project address. |
| job.reason | string | Why the request failed. |
| job.state | string | `failed`. |

### `POST /api/v1/builders` action `cancel`

Stop an unfinished request. A repeated cancellation returns the same result. Device connections are separate.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Current result. |
| 404 | No matching request for this token and selection. |
| 409 | That ID is in use or the request already ended. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `cancel`. |
| id | string | Request ID, 32 lowercase hexadecimal digits. |
| project | string? | Require a matching project address when given. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| job | object | The current request. |
| job.commit | string | Requested Git commit. |
| job.id | string | Request ID. |
| job.project | string | Full project address. |
| job.reason | string | Why the request failed. |
| job.state | string | `failed` with reason `cancelled`. |

## Builds

Names, labels and version numbers take up to 100 characters on one line.

### `POST /api/v1/builds`

Uploads a build. For iOS send a simulator app, or an app signed for real devices, in a `.zip`,
`.tar.gz` or `.tgz`, or an `.ipa`; for Android an `.apk`. The hub reads from the executable which of
the two an iOS app is and answers it in `target`. It never signs an app. The hub finds the app by
its bundle id for the platform, or adds it. The size limit is `TETHER_MAX_BUILD_BYTES` (500 MiB
unless set). Sending the same file again adds another build.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 201 | The build was added. |
| 400 | The file is not an Android package or an iOS app archive, or is an app for real devices without a provisioning profile. Or the hub could not download the build from `url`, or both `url` and a file were sent. |

**Parts**

| Name | Type | Meaning |
| --- | --- | --- |
| file | file | The build file. Leave it out with `url`. |
| url | string | Instead of `file`: a public HTTPS link the hub downloads the build from, without cookies or a sign-in. A signed `.ipa` works here too. |
| app_id | integer | The app to add it to when no app has the file's bundle id and the app has none for this platform. |
| label | string | A display label for the build. Use the full commit when completing a build request. |
| builder | string | Only for a new requested simulator build. Send JSON containing `id`, `claim`, `commit`, `scheme` and `xcode` as one text part with the file. See [Build requests](#build-requests). |
| comment | string | A first comment, kept with the build. |
| version_name | string | Overrides the version the file declares. |
| build_number | string | Overrides the build number the file declares. |
| status | "Backlog"\|"In Progress"\|"Done"\|"Rejected" | The review status to start in: `Backlog`, `In Progress`, `Done` or `Rejected`. |

**Reply `201`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Build | The stored build. |

### `GET /api/v1/builds`

Lists builds, newest first unless sorted. Everyone who can sign in may read.

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | A page of builds. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| limit | integer | Page size, 1 to 100. Default 20. |
| page | integer | Page number, from 0 (the default). |
| app_id | integer | Only builds of this app. |
| q | string | Only builds whose version name or label contains this text. |
| platform | "ios"\|"android" | `ios` or `android`. |
| target | "simulator"\|"device" | Only iOS builds made for a simulator or for a real device. Every APK is listed with both. |
| status | "Backlog"\|"In Progress"\|"Done"\|"Rejected" | Only builds in this review status: `Backlog`, `In Progress`, `Done` or `Rejected`. |
| sort | "version_name"\|"status_label"\|"uploaded_at" | `version_name`, `status_label`, or (default) upload time. |
| dir | "asc"\|"desc" | `asc` or `desc`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [Build] | The builds of this page. |
| total | integer | How many builds match, over all pages. |

### `GET /api/v1/builds/:id`

If the stored file is missing, the review is still available. Its response includes
the header `tether-build-file: unavailable`.

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The build. |
| 404 | No such build. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Build | The build. |

### `GET /api/v1/builds/:id/preview`

A build with its newest review material, for a quick look.

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The preview. |
| 404 | No such build. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| build | Build | The build. |
| total | integer | How many comments the build has. |
| recordings | integer | How many recordings of the build the hub still keeps. |
| comments | array | The three newest comments, newest first. |
| comments[].id | integer | The comment's id. |
| comments[].author | string | Who wrote it; `Removed member` for someone who left. |
| comments[].authorPicture | string? | Where the author's [picture](#get-apiv1peoplepictures) is, when they have one. Only a signed-in member is told; a token is not. |
| comments[].createdAt | integer | Seconds since 1970 when it was written. |
| comments[].body | string | The text, cut at 280 characters. |
| comments[].truncated | boolean | Whether `body` was cut. |
| comments[].image | boolean | Whether the comment has an image. |

### `GET /api/v1/builds/:id/deletion-preview`

Read the [material tied to one build](fleet-builds.md#previewing-deletion) in one
snapshot. The preview changes nothing, reserves nothing and gives no assurance that
deletion is safe. A running flow blocks immediate deletion. Check with reviewers
before removing history, especially when `build.status_label` is `In Progress`.

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The deletion preview. |
| 400 | The id is invalid. |
| 404 | No such build. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| build | Build | The selected build, including the current version, archive size and deletion schedule. |
| siblings | integer | Other builds of the same app, which would stay. |
| comments | integer | Comments on the build. |
| images | integer | Attached comment images. |
| recordings | integer | Stored review recordings, including expired ones awaiting cleanup. |
| runs | integer | Flow runs, including completed runs and their results. |
| running | integer | How many of those runs are still running. |
| screenshots | integer | Flow screenshots still recorded against those runs. |
| videos | integer | Flow video files still recorded against those runs. |
| deliveries | integer | Queued review notifications for the build. |
| liveUse | string | Always `unknown`. The hub cannot rule out open reviews, preloads, installs or downloads. |

### `PATCH /api/v1/builds/:id`

Changes how a build is shown, or its review status. Send only what changes; `null` or an empty
string clears a field. A cleared version name or build number is read from the file again, and a
cleared status is "not set". Moving to `Done` records the time in
`completed_at`; a review marked `Done` must be reopened before another install.

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The build as changed. |
| 400 | A field is not allowed or out of range. |
| 404 | No such build. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| version_name | string\|null? | The version to show. |
| build_number | string\|null? | The build number to show. |
| version_label | string\|null? | A label to show beside the version. |
| status_label | string\|null? | The review status: `Backlog`, `In Progress`, `Done` or `Rejected`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Build | The build after the change. |

### `POST /api/v1/builds/:id/schedule-deletion`

Marks the build for deletion after the retention period (`TETHER_BUILD_TTL_DAYS`, 7 days unless
set). Calling it again moves the time.

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The deletion is scheduled. |
| 404 | No such build. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |
| delete_after | integer | When the build will be deleted, in seconds since 1970. |

### `DELETE /api/v1/builds/:id/schedule-deletion`

Cancels a scheduled deletion. Cancelling again changes nothing.

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The deletion is cancelled. |
| 404 | No such build. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |
| delete_after | null | Always `null`: nothing is scheduled. |

### `GET /api/v1/builds/:id/file`

Downloads the stored build. A reader who loses access while the download runs gets a cut-short body.

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The file. |
| 404 | No such build. |
| 409 | The review is `Done`. |

**Reply `200` (`application/octet-stream`)**

### `DELETE /api/v1/builds/:id`

Deletes the build, its comments and its recordings. It refuses while a flow run is using the build. A second call answers `404`.

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The build is gone. |
| 404 | No such build. |
| 409 | A flow run is using the build. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

## Apps

An app groups the builds that share a bundle id, per platform.

### `GET /api/v1/apps`

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The apps. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| [] | App | An app. |

### `POST /api/v1/apps`

Adds an app before any build of it exists. The first upload of its bundle id or package name
goes to it.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 201 | The app is added. |
| 400 | The name is empty or the platform is unknown. |
| 409 | An app already uses that bundle id. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| name | string | The app's name. |
| bundle_id_key | string | The bundle id (iOS) or package name (Android). |
| platform | string | `ios`, `android` or `both`. |

**Reply `201`**

| Field | Type | Meaning |
| --- | --- | --- |
| id | integer | The new app's id. |
| ok | boolean | Always `true`. |

### `PATCH /api/v1/apps/:id`

Sending the same change again changes nothing.

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The app is renamed. |
| 404 | No such app. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| name | string | The new name. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

### `POST /api/v1/apps/:id/merge`

Moves one platform of another app into this one, with its builds. The other app is removed when
nothing is left of it.

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The platform moved. |
| 400 | The platform is unknown or the apps cannot be merged. |
| 404 | No such app. |
| 409 | This app already has that platform. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| fromAppId | integer | The app to take the platform from. |
| platform | string | `ios` or `android`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |
| appId | integer | The app that now holds the platform. |
| removedAppId | integer\|null | The app that was removed because nothing was left of it, or `null` when it keeps its other platform. |

### `POST /api/v1/apps/:id/split`

Moves one platform of this app into a new app of its own. Sending it again answers `400`: the app no longer has that platform.

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The new app exists. |
| 400 | The platform is unknown or cannot be split off. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| name | string | The name of the new app. |
| platform | string | `ios` or `android`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |
| appId | integer | The new app's id. |
| removedAppId | null | Always `null`: a split removes nothing. |

### `DELETE /api/v1/apps/:id`

Deletes the app, its builds and their comments and recordings, at once. A second call answers `404`.

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The app is gone. |
| 404 | No such app. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

## Comments

### `POST /api/v1/comments`

Adds a comment to a build, as JSON, or as a form with one PNG, JPEG or WebP image (up to
`TETHER_MAX_COMMENT_BYTES`, 5 MiB). The text is at most 10,000 characters. Each call adds another comment.

**Callers:** admin, developer, qa, viewer, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 201 | The comment is added. |
| 400 | The text is empty or too long, or the image is not accepted. |
| 404 | No such build. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| build_id | integer | The build to comment on. |
| body | string | The text. |

**Parts**

| Name | Type | Meaning |
| --- | --- | --- |
| build_id | integer | The build to comment on. |
| body | string | The text. |
| file | file | The image. |

**Reply `201`**

| Field | Type | Meaning |
| --- | --- | --- |
| id | integer | The new comment's id. |
| body | string | The text as stored, trimmed. |
| created_at | integer | When it was added, in seconds since 1970. |
| author | string | Your name, as the list shows it. |
| authorPicture | string? | Where your picture is, when you have one and you are signed in. |

### `GET /api/v1/comments`

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The build's comments, oldest first. |
| 400 | `build_id` is missing. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| build_id | integer | The build whose comments to list. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| [] | Comment | A comment. |

### `GET /api/v1/comments/:id/image`

Downloads a comment's image.

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The image. |
| 404 | No such image. |

**Reply `200` (`image/png`, `image/jpeg`, `image/webp`)**

### `DELETE /api/v1/comments/:id`

Deletes a comment. Its author and administrators may. A second call answers `404`.

**Callers:** admin, developer, qa, viewer.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The comment is gone. |
| 403 | The caller is neither the author nor an administrator. |
| 404 | No such comment. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

## Recordings

A recording is a screen video of a review. The hub keeps it for 72 hours.

### `POST /api/v1/recordings/upload`

Uploads an MP4 or WebM recording of a build, as a form with one file. The size limit is
`TETHER_MAX_RECORDING_BYTES` (2048 MiB unless set). Each upload adds another recording.

`sessionId` is the `session.id` that [`GET /api/fleet`](#get-apifleet) gives a device you hold in the
browser. A hold made with a device token has none. The hub takes yours only: one you hold now, or
held within the last hour. It remembers past holds in memory, so a restart forgets those that had
ended.

**Callers:** admin, developer, qa, viewer.

**Status**

| Status | Meaning |
| --- | --- |
| 201 | The recording is stored. A new recording answers `201`, not `200`. |
| 400 | The file is not an MP4 or WebM video. |
| 403 | `sessionId` is not a session you hold or held within the last hour. |
| 404 | No such build. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| buildId | integer | The build the recording belongs to. |
| sessionId | string? | The device session it was recorded in. |

**Parts**

| Name | Type | Meaning |
| --- | --- | --- |
| file | file | The video. |

**Reply `201`**

| Field | Type | Meaning |
| --- | --- | --- |
| id | integer | The recording's id. |
| url | string | The path to download it from. |

### `GET /api/v1/recordings`

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The recordings still kept. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| buildId | integer | Only recordings of this build. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| [] | Recording | A recording. |

### `GET /api/v1/recordings/:id`

Downloads a recording.

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The video. |
| 404 | No such recording. |

**Reply `200` (`video/webm`, `video/mp4`)**

## Runs

A run is one report of a flow session: a client (the `tether` command in CI, or a script) creates
it, reports each flow as it starts and ends, and finishes it. The person or token that created a
run is its writer; only the writer may report to it, and a run is writable only while it is
`running`. [Runs](fleet-runs.md) explains what the pages show.

Every call that reports to a run answers `403` to anyone but its writer, `404` for a run that does
not exist, and `409` once the run has finished or its heartbeat deadline has passed (video calls
have their own rules, below). The hub aborts a run that nobody has reported to for 24 hours. A run
without a build is deleted 7 days after it ends; a run of a build is kept as long as the build.

Nothing of a device booked with [retention `none`](#post-apiv1bookingsid) is stored in a run. Every
call that says something about such a device answers `409` with `nothing_kept`: its device, the start
and the result of a flow, a screenshot, a video and a `finish` with an `errorMessage`. The hub knows
the device by `deviceId`, or by what the flow and the run said before. When nobody named a device and
the account held such a one since the run was made, the call is refused too, and the sentence says to
name it. Creating a run, its heartbeat, its test cases and a `finish` without a message are taken. A
result sent along with the flows of a new run or with test cases is checked like one posted on its
own, and when one is refused, the whole call is and nothing of it is stored.

### `POST /api/v1/runs`

Starts a run. Repeating the call starts another run: nothing in the request names the run.

A flow whose result is already final, such as a skipped one or a finished test case, can bring it
along, which saves one call for each. The results follow the rules of
[a result posted on its own](#post-apiv1runsidflowsidx); when one breaks them, the call answers as
that one would and no run is made. A hub that does not answer `resultsStored` ignored them: post
each on its own. The whole request may be 1 MiB.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 201 | The run was started. |
| 400 | No client, no flows or more than 500, a CI link that is not `http` or `https`, a service tier the hub does not know, a result with a field out of range, or a result together with `deferredCases`. |
| 404 | No such build. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| client | string | Who is running, up to 200 characters. |
| flows | [object] | 1 to 500 flows, in the order they will run. |
| flows[].name | string | The flow's name, up to 500 characters. |
| flows[].file | string? | The flow's file, up to 500 characters. |
| flows[].result | map? | The flow's result when it is already final, with the fields of [`POST /api/v1/runs/:id/flows/:idx`](#post-apiv1runsidflowsidx). Not with `deferredCases`. |
| buildId | integer? | The build under test. |
| ci | object? | Where the run happens. |
| ci.provider | string? | The CI product, up to 50 characters. |
| ci.branch | string? | The branch, up to 500 characters. |
| ci.commit | string? | The commit, up to 100 characters. |
| ci.jobUrl | string? | An `http` or `https` link without a user name, up to 2048 characters. |
| resetRequested | boolean? | Whether the client asked for the device to be reset first. |
| heartbeat | boolean? | Whether the client will call `heartbeat`; the run is aborted when it stops for 180 seconds. |
| deferredCases | boolean? | The run has one flow named `External command` whose test cases come later from `cases`. |
| serviceTier | string\|object? | The tier the client asked devices for: a name, or `name` with `keep`. |
| serviceTier.name | string? | The tier's name. |
| serviceTier.keep | [string]? | Services the tier keeps running. |

**Reply `201`**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | The run's id. |
| deferredCases | boolean? | Present and `true` when the request asked for it. |
| heartbeat | boolean? | Present and `true` when the request asked for it. |
| resultsStored | boolean? | Present and `true` when results came with the request. All were stored: none has to be posted again. |

### `POST /api/v1/runs/:id/heartbeat`

Keeps a run alive: it moves the 180-second report deadline. Calling it again moves the deadline
again.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The deadline moved. |
| 404 | No such run, or the run was made without `heartbeat`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

### `POST /api/v1/runs/:id/device`

Says which device the run holds. Calling it again with the same `sessionId` (or `deviceId`)
replaces what was said before. A run keeps up to 64 devices; one more is refused with `400`.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The device was recorded. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| sessionId | string? | The device session. |
| deviceId | string? | The device's id on its Mac. |
| deviceName | string? | The device's name. |
| platform | string? | `ios` or `android`. |
| cold | boolean? | Whether the device was started for this run. |
| runReset | object? | What a reset did. |
| runReset.done | [string]? | Steps that finished, up to 50. |
| runReset.failed | [string]? | Steps that failed, up to 50. |
| watchId | string? | A live view of a device-control session to link to the run. |

Linking needs a token, a `sessionId` of the form `<run id>-<slot>` (slot 0 to 15, one view each) and
the device-control `sessionId` as `deviceId`.

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |
| watchLinked | boolean? | Only for a token that sends `watchId`: whether the view was linked. |

### `POST /api/v1/runs/:id/flows/:idx/start`

Marks flow number `:idx` (from 0) as running. Calling it again keeps the first start time.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The flow is running. |
| 400 | No `sessionId`. |
| 404 | No such flow, or it already has a result. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| sessionId | string | The device session running the flow. |
| deviceId | string? | The device's id on its Mac. |
| deviceName | string? | The device's name. |
| platform | string? | `ios` or `android`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

### `POST /api/v1/runs/:id/flows/:idx`

Reports the result of flow `:idx`. Reporting again replaces the result and removes its screenshot.
The step reports of one run are limited to 8 MiB together (`413`).

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The result was stored. |
| 400 | `status` is not `passed`, `failed` or `skipped`, or a field is out of range. |
| 409 | A `skipped` result for a flow that already passed or failed. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| status | "passed"\|"failed"\|"skipped" | The outcome. |
| durationMs | integer | How long the flow took. |
| steps | [object] | Up to 10,000 steps. |
| steps[].index | integer? | The step's position; the hub numbers them when it is missing. |
| steps[].name | string | The action, such as `tap`. |
| steps[].status | "passed"\|"failed"\|"skipped" | The step's outcome. |
| steps[].durationMs | integer | How long it took. |
| steps[].message | string? | What happened, up to 4000 characters. |
| steps[].reach | string? | How the target was found. |
| steps[].reachNote | string? | A note on it. |
| steps[].effect | string? | What the step changed on screen. |
| steps[].stateChange | string? | For `turn_on` and `turn_off`, one of `already_satisfied`, `changed`, `refused`, `failed` or `uncertain`. See [switch outcomes](fleet-runs.md#switch-outcomes) for the required status, reach and effect. The hub drops unknown or conflicting values and those on the wrong step. |
| steps[].selectorPath | string? | JSON Pointer to the selector as written, including aliases such as `tapOn` or `on`. The step name stays canonical. |
| steps[].sourceSha256 | string? | Lowercase SHA-256 of the original UTF-8 file bytes, before variable expansion. Send only with a shared selector path. A repair that uses an action or target alias, `timeout` or `at` requires this digest. An invalid digest prevents a repair patch. |
| steps[].suggestions | [object]? | Up to three repairs. |
| steps[].suggestions[].yaml | string | Replacement selector as JSON. Keep its `within` or `timeout` and any `at` inside the target. |
| steps[].suggestions[].element | object? | The element it picks. Of this and `expected`, the hub keeps names of up to 128 bytes without control characters and `${`, and drops the rest. |
| steps[].suggestions[].element.id | string? | Its identifier. |
| steps[].suggestions[].element.label | string? | Its label on the screen. |
| steps[].suggestions[].element.role | string? | Its role. |
| steps[].expectations | [object]? | For a failed touch: the checks that failed. |
| steps[].expectations[].group | "appear"\|"gone" | Which list the check came from. |
| steps[].expectations[].entry | integer | The check's number in it, 1 to 64. |
| steps[].expectations[].before | boolean | Whether it held before the touch. |
| steps[].expectations[].numeric | boolean | Whether it compared a number. |
| steps[].expectations[].line | integer? | The line of the flow file that holds the check. |
| steps[].expectations[].expected | object? | What the check asks for, as the flow file writes it. |
| steps[].expectations[].expected.id | string? | The identifier. |
| steps[].expectations[].expected.text | string? | The text. |
| steps[].expectations[].expected.role | string? | The role. |
| steps[].removeLines | [[integer]]? | Up to 16 `[first, last]` line ranges to delete from the flow file to accept the change. Kept only with `expectations`; ranges that are not valid are dropped. |
| failureKind | "product"\|"environment"? | For a failed flow: whether the app or the setup failed. |
| failureMessage | string? | Why it failed, up to 4000 characters. |
| skipReason | string? | Why it was skipped, up to 100 characters. |
| screenshotMissed | "too-large"\|"not-image"\|"storage-full"\|"not-taken"\|"connection-lost"\|boolean? | Why no screenshot will follow. `true` records `not-taken`; `false` records nothing. |
| videoPending | boolean? | Whether a video of the flow will follow. |
| suiteRecording | boolean? | The video is one recording of the whole suite; only for a result without steps. |
| attempts | [object]? | The attempts of a flow that ran again after failing: two to four, only with `status` `failed` and `failureKind` `product`. The first failed for the product and has as many `steps` as the report. |
| attempts[].outcome | "product"\|"environment"\|"passed" | How the attempt ended. |
| attempts[].durationMs | integer | How long it took; they add up to `durationMs`. |
| attempts[].steps | integer | How many steps it ran. |
| sessionId | string? | The device session. |
| deviceId | string? | The device's id on its Mac. |
| deviceName | string? | The device's name. |
| platform | string? | `ios` or `android`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

### `POST /api/v1/runs/:id/cases`

For a run made with `deferredCases`: replaces the one `External command` flow, which must be
running, with the test cases found. It works once; the second call is refused. A case can bring its
result along, as a flow of [a new run](#post-apiv1runs) can. When one is refused, the run keeps
waiting for its cases.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The cases were added. |
| 400 | None, more than 500, or a result with a field out of range. |
| 409 | The run is not waiting for cases. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| flows | [object] | 1 to 500 cases. |
| flows[].name | string | The case's name, up to 500 characters. |
| flows[].result | map? | The flow's result when it is already final, with the fields of [`POST /api/v1/runs/:id/flows/:idx`](#post-apiv1runsidflowsidx). |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |
| resultsStored | boolean? | Present and `true` when results came with the request. All were stored: none has to be posted again. |

### `POST /api/v1/runs/:id/flows/:idx/screenshot`

Attaches a screenshot to a flow that has a passed or failed result. Send the image as the body
(`image/png` or `image/jpeg`, up to 5 MiB). Sending another replaces the first. A larger
body is refused with `413`, and the flow's `screenshotNote` becomes `too-large`.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The screenshot was stored. |
| 409 | The flow has no passed or failed result. |
| 415 | The body is not a PNG or JPEG. The flow's `screenshotNote` becomes `not-image`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

### `GET /api/v1/runs/:id/flows/:idx/screenshot`

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The image. |
| 404 | No such run or flow, or no screenshot. |

**Reply `200` (`image/png`, `image/jpeg`)**

### `GET /api/v1/runs`

Lists runs, newest first, in pages. `before` and `after` take the cursors of an earlier reply.

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | A page of runs. |
| 400 | A filter is out of range, or both `before` and `after` were sent. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| limit | integer | Page size, 1 to 100. Default 50. |
| before | integer | Older runs than this cursor. |
| after | integer | Newer runs than this cursor. |
| ci | "1"\|"0" | `1` for runs made in CI, `0` for the others. |
| build | integer | Only runs of this build. |
| status | string | `running`, `passed`, `failed` or `aborted`. |
| flow | string | Only runs with a flow whose name contains this text. |
| failureKind | "product"\|"environment" | Only runs that failed for this cause. |
| flowFailureKind | "product"\|"environment" | Only runs with a failed flow of this cause. |
| flaky | "1"\|"0" | Whether a flow failed and then passed. |
| hasSelectorPatch | "1"\|"0" | Whether the hub offers a selector repair. |
| context | string | Text found in the run's id, author, app, branch or commit; up to 500 characters. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [Run] | The runs of this page, without `flows` and `deviceReset`; with `hasSelectorPatch=1` each has `selectorPatchTarget`. |
| nextCursor | integer\|null | Pass as `before` for the next older page. |
| prevCursor | integer\|null | Pass as `after` for the next newer page. |

### `GET /api/v1/runs/:id`

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The run with its flows. |
| 404 | No such run. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Run | The run, with `flows`, `deviceReset` and, while it runs, the live views. |

### `POST /api/v1/runs/:id/flows/:idx/video/open`

Starts the video of flow `:idx`. Calling it again for an open video answers `200` with the next
chunk number; after the video ended it is refused. Video may
still be sent for 120 seconds after the run has finished.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | It was already open. |
| 201 | The video was opened. |
| 400 | The format version is not 1, or `notRecorded` is not a known reason. |
| 409 | The video has ended. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| formatVersion | integer | Always 1. |
| notRecorded | "jpeg"\|"no-keyframe"\|null? | Why the video has no picture, if it has none. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |
| nextSeq | integer | The chunk number to send next. |

**Reply `201`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |
| nextSeq | integer | Always 0. |

### `POST /api/v1/runs/:id/flows/:idx/video/chunks/:seq`

Adds chunk `:seq` (0 to 10,000) to the video: send the bytes as the body, up to 8 MiB, with the
headers `x-start-ms` (when the chunk starts, in milliseconds) and `x-keyframe: 1` for a chunk that
starts with a keyframe. A chunk number already stored is answered `200` with `duplicate`, so a
client may repeat a chunk it was unsure about. A video is limited to 100 MiB.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The chunk is stored. |
| 400 | No `x-start-ms`, or the number is out of range. |
| 409 | The video has ended. |
| 410 | The hub has removed this video. |
| 413 | The chunk is larger than 8 MiB, or the video reached 100 MiB, which ends it. |
| 507 | The hub has no room for more video; the video ends with reason `storage-full`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |
| nextSeq | integer | The chunk number to send next. |
| duplicate | boolean? | `true` when the chunk was stored before. |

**Reply `413`**

| Field | Type | Meaning |
| --- | --- | --- |
| reason | string | `chunk-too-large` or `size-limit`. |
| error | string | A sentence for a person. |

**Reply `507`**

| Field | Type | Meaning |
| --- | --- | --- |
| reason | string | `storage-full`. |
| error | string | A sentence for a person. |

### `POST /api/v1/runs/:id/flows/:idx/video/end`

Ends the video. Calling it again changes nothing.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The video ended. |
| 400 | An unknown reason, or `lastSeq` out of range. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| reason | "done"\|"cancelled"\|"size-limit"\|"storage-full"\|"runner-lost"\|"truncated" | Why it ended. |
| lastSeq | integer | The last chunk number sent, or -1 for none. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

### `GET /api/v1/runs/:id/flows/:idx/video/index`

What a player needs to know: where each chunk is, and which are missing.

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The index. |
| 404 | No such run or flow, or it has no video. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| meta | map | What the client sent to `open`. |
| bytes | integer | How much video is stored. |
| ended | boolean | Whether the video is over. |
| endReason | string\|null | Why it ended: a reason of `end`, or `runner-lost`, `truncated`. |
| evicted | boolean | Whether the hub deleted the bytes to make room. |
| chunks | [object] | The stored chunks, by number. |
| chunks[].seq | integer | The chunk number. |
| chunks[].offset | integer | Where it starts in the file. |
| chunks[].length | integer | Its size. |
| chunks[].startMs | integer | When it starts, in milliseconds. |
| chunks[].keyframe | boolean | Whether it starts with a keyframe. |
| gaps | [integer] | Chunk numbers that never arrived. |

### `GET /api/v1/runs/:id/flows/:idx/video`

Downloads the video as one stream of bytes. It takes a `range` header (`bytes=0-99`, `bytes=-100`);
a finished video has an `etag`.

**Callers:** admin, developer, qa, viewer, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The video. |
| 206 | The part asked for. |
| 404 | No such run or flow, or it has no video. |
| 410 | The hub has removed this video: a passed flow past its retention, or the storage cap. |
| 416 | The range is outside the video. |

**Reply `200` (`application/octet-stream`)**

**Reply `206` (`application/octet-stream`)**

### `POST /api/v1/runs/:id/finish`

Ends the run. A run that passed needs every flow passed or skipped and exit code 0. After it ends,
the run takes no more reports.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The run is finished. |
| 400 | No exit code, an unknown status, or `passed` with a failed flow or a nonzero exit code. |
| 409 | The run was already finished (or the hub aborted it). |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| status | "passed"\|"failed"\|"aborted" | The outcome. |
| exitCode | integer | The runner's exit code; 130 and 143 for an interrupted run. |
| failureKind | "product"\|"environment"? | The cause; the hub works it out from the flows when missing. |
| errorMessage | string? | What went wrong, up to 4000 characters. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

## Review webhooks

The hub tells a URL about review events. Only URLs listed in `review-hooks.json` in the hub's
state folder may be used; see [Review webhooks](review-hooks.md). Every route here needs a
caller who may write, even to read.

### `GET /api/account/delivery`

The delivery settings in effect for this hub. A signed-in administrator can see the approved
review destinations, including those without an active registration. Changing the list and
configuring the mail relay require access to the hub computer.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The current configuration. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| email_delivery | boolean | The hub has a mail relay configured. It does not send a test message. |
| approved | [string] | The exact review webhook URLs approved at startup. No signing secrets. |

### `GET /api/v1/webhooks`

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The webhooks. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| [] | Webhook | A webhook. |

### `POST /api/v1/webhooks`

Adds a webhook. At most 32.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 201 | The webhook is added. |
| 400 | The URL is not approved, or the secret is not one line of at most 512 bytes. |
| 409 | A webhook already uses that URL. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| url | string | The address to call. It must be listed in `review-hooks.json` exactly. |
| secret | string? | A key the hub signs each call with. It is never returned. |
| enabled | boolean? | Whether the hub calls it. Default `true`. |

**Reply `201`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Webhook | The new webhook. |

### `PATCH /api/v1/webhooks/:id`

Changes the URL, the secret or whether it is on. Send only what changes; `"secret": null` removes
the secret. Sending the same change again changes nothing.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The webhook as changed. |
| 400 | The URL is not approved, or a value is not allowed. |
| 404 | No such webhook. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| url | string? | The new address. |
| secret | string\|null? | The new signing key, or `null` to remove it. |
| enabled | boolean? | Whether the hub calls it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Webhook | The webhook after the change. |

### `DELETE /api/v1/webhooks/:id`

A second call answers `404`.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The webhook is gone. |
| 404 | No such webhook. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

## Video policy

### `GET /api/v1/settings`

The team's run-video retention and storage. Members only: a token is refused.

**Callers:** admin, developer, qa, viewer.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The settings. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| team_name | string | The team's name. |
| video_pass_retention_days | integer | Days a video of a passed flow is kept; 0 keeps none. |
| video_storage_cap_mb | integer | The most storage run videos may use, in MiB. |
| video_usage_bytes | integer | What run videos use now, in bytes. |
| video_effective_cap_bytes | integer | The cap in force, in bytes, after the hub's own limits. |

### `PATCH /api/v1/settings`

Changes the video policy. Administrators only. Sending the same policy again changes nothing.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The policy is changed. |
| 400 | A value is out of range or the field is not a video setting. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| video_pass_retention_days | integer? | Days to keep videos of passed flows, 0 to 365. |
| video_storage_cap_mb | integer? | The storage cap in MiB, 100 to 10,485,760. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

## Accounts and tokens

A signed-in browser reads its account with `GET /api/account` and changes accounts, people and
tokens by posting an `action` to the same address. No token signs in here.
[People](fleet-people.md) says what each role may do.

#### Your favorites and views from a script

`favorite`, `set_favorites`, `save_device_view` and `delete_device_view` also take a token that
reads (a view, write or device token) and then change its owner's favorites and views only. Send
`authorization: Bearer <token>` and no `origin` header; leave `member` out. Every other action,
and a request with a token the hub does not accept, answers `403` as any request without an
`origin` does.

An action that needs a sign-in answers `401` without one. Wrong passwords (`sign_in`,
`password`, `sign_out_others`, `change_email`) are counted for each network address and email address: after
five, each further try waits longer, and the hub answers `429` with `retry-after`.

### `GET /api/account`

The account behind this browser's session. Without a session it says only whether the hub has
accounts. An administrator also gets the team, the unused links and the disconnect grace period,
and `email_delivery: true` when the hub can send mail ([configuration](fleet-configuration.md)).

A hub with a [sign-in proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy) also
says how that sign-in stands. `path` is the hub page the person wanted, which `signInUrl`
carries back.

**Callers:** anyone.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The account, or what a stranger may know. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| path | string? | A path on this hub, for `signInUrl`; `/` when it is missing or not one. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| initialized | boolean? | Signed out only: whether the first administrator exists. |
| setup | boolean? | Signed out only: whether this request may create the first administrator. |
| profile | Person? | The signed-in member. |
| workspace | string? | The team's name. |
| member_id | string? | The id Macs and device listings know you by. It changes with your password. |
| manual_capture | boolean? | Whether your sessions on a device are recorded from the browser. |
| logo | string\|null? | The path of the workspace logo, if one was uploaded. |
| other_sessions | integer? | How many other browsers are signed in as you. |
| tokens | [object]? | Your tokens. A token itself is never shown again. |
| tokens[].id | string | What `revoke` takes. |
| tokens[].name | string | The name you gave it. |
| tokens[].created | integer\|null | Seconds since 1970; `null` for a token from an old hub. |
| tokens[].last_used | integer\|null | When it was used last, in seconds since 1970 and about a minute behind; for a Mac's token, when the Mac was last connected. `null` when the hub has seen no use. |
| tokens[].host | string\|null | For a Mac's token, the Mac's id. |
| tokens[].write | boolean | Whether it may upload and manage reviews. |
| tokens[].devices | boolean | Whether it controls devices. |
| tokens[].operations | boolean | Whether it reads the operational history. |
| tokens[].admin | boolean | Whether it is an administrator token. |
| tokens[].expires | integer\|null | When it stops working, or `null` for never. |
| tokens[].expired | boolean | Whether it has stopped working. |
| members | [Person]? | Administrators: everyone on the team. |
| invitations | [PendingLink]? | Administrators: unused invitations, newest first. |
| password_resets | [PendingLink]? | Administrators: unused reset links, newest first. |
| email_change | object? | The other address you asked for with `change_email`, until it is confirmed. |
| email_change.email | string | The address. |
| email_change.confirm | "email"\|"administrator" | What it waits for: the link in the mail to it, or an administrator. |
| email_change.expires | integer | When the request ends, in seconds since 1970. |
| email_changes | [object]? | Administrators: people whose new address waits for an administrator, newest first. |
| email_changes[].id | string | What `approve_email_change` and `refuse_email_change` take. |
| email_changes[].person | string | The person's id. |
| email_changes[].name | string | Their name. |
| email_changes[].from | string | The address they have. |
| email_changes[].email | string | The address they want. |
| email_changes[].expires | integer | When the request ends, in seconds since 1970. |
| disconnect_grace | object? | Administrators: how long a device is kept for someone who lost the connection. |
| disconnect_grace.seconds | integer\|null | The team's own value, or `null` for the hub's default. |
| disconnect_grace.default | integer | The hub's default, in seconds. |
| linkedSignIns | [object]? | With a sign-in proxy, signed in: the proxy's sign-ins linked to your account. |
| linkedSignIns[].issuer | string | Who issued it, as the proxy's tokens name themselves. |
| linkedSignIns[].subject | string | The person's id at that issuer. |
| linkedSignIns[].linked | integer | When it was linked, in seconds since 1970. |
| linkedSignIns[].confirmed | boolean | Whether you linked it with your password. |
| proxySession | boolean? | With a sign-in proxy, signed in: whether the proxy opened this session. |
| sessionEndsIn | integer? | Seconds until a session the proxy opened ends. |
| signOutUrl | string? | Where to go after signing out, so that the proxy signs out too. |
| signInUrl | string? | With a sign-in proxy, signed out: where to sign in. |
| reason | string? | Why the proxy's token on this request opened no session, such as `expired` or `needs_link`. |

### `POST /api/account` action `setup`

Creates the first administrator of a new hub and signs them in with a session cookie. It works
only from the hub's own machine while the hub has no public address; otherwise use
`tether-hub admin init` or the variables in [people](fleet-people.md).

**Callers:** no sign-in, members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | A name, email address or password is not acceptable. |
| 403 | The request did not come straight from the hub's own machine. |
| 409 | The hub already has an administrator. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `setup`. |
| name | string | The administrator's name, 1 to 60 characters. |
| email | string | Their email address. |
| password | string | At least 8 characters and at most 1,024 bytes, and not one of the [passwords tried first](fleet-security.md#limits-against-abuse). |

### `POST /api/account` action `sign_in`

Signs in and sets the session cookie, ending the session the request came with. A session lasts
seven days, and an account keeps its 20 newest.

**Callers:** no sign-in, members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | Not an email address. |
| 401 | The email address or password is wrong. |
| 429 | Too many wrong passwords. Wait the seconds in `retry-after`. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `sign_in`. |
| email | string | The account's email address. |
| password | string | Its password. |

### `POST /api/account` action `password`

Changes your password. Every session of yours ends, unused reset links stop working, and this
browser is signed in again with a new cookie. Your administrator tokens end, each with an
`admin.token-revoked` event, because whoever knew the old password could have made one. Your other
tokens keep working, so that no Mac leaves the fleet and no script stops, and the reply says how
many there are. If someone else may have known the old password, look through them and
[revoke](#post-apiaccount-action-revoke) each one you did not create.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done. |
| 400 | The new password is too short, too long or one of the [passwords tried first](fleet-security.md#limits-against-abuse). |
| 401 | The current password is wrong. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `password`. |
| current | string | Your password now. |
| password | string | The new one. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| admin_tokens_ended | integer | How many administrator tokens of yours ended. |
| tokens_kept | integer | How many other tokens of yours still work: API tokens and Mac tokens that have not run out. |

### `POST /api/account` action `sign_out_others`

Signs out every other browser of yours. Repeating it ends nothing more.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done. |
| 401 | The password is wrong. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `sign_out_others`. |
| current | string | Your password. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ended | integer | How many sessions were ended. |

### `POST /api/account` action `change_email`

Asks for another address for your account. It counts once it is confirmed, and until then you sign
in with the one you have. When the hub sends mail, the new address gets a link that works once,
for an hour, in a browser signed in to your account ([`confirm_email`](#post-apiaccount-action-confirm_email)),
and the address you have gets a notice. Otherwise an administrator other than you agrees within
seven days ([`approve_email_change`](#post-apiaccount-action-approve_email_change)). A new request
replaces the one before, and a new password ends it.

The reply is the same whether or not the new address already has an account. If it has one, its
mailbox is told so and gets no link.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The request is made. |
| 400 | Not an email address, or the one you have. |
| 401 | The password is wrong. |
| 429 | Too many wrong passwords, or your fourth request within an hour. Wait the seconds in `retry-after`. |

An account with a sign-in of your company's [sign-in proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy)
answers `403`: its address comes from there.

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `change_email`. |
| current | string | Your password. |
| email | string | The new address. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| email | string | The new address, as the hub writes it. |
| confirm | "email"\|"administrator" | What the request waits for. |
| expires | integer | When it ends, in seconds since 1970. |

### `POST /api/account` action `cancel_email_change`

Withdraws your request for another address. A link that was mailed stops working.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | No request of yours is pending. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `cancel_email_change`. |

### `POST /api/account` action `confirm_email`

Uses the link mailed to a new address, `/confirm-email#<secret>`. Only a browser signed in to the
account that asked can use it. The account then has the new address, your other browsers are signed
out, and unused invitations and reset links for either address stop working. Your tokens keep
working.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The address changed. |
| 400 | The link was used, has expired, belongs to another account or was replaced, or the address was taken since. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `confirm_email`. |
| secret | string | What follows `#` in the link. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| email | string | The address the account has now. |
| ended | integer | How many other sessions were ended. |

### `POST /api/account` action `approve_email_change`

Agrees to the new address of a person on a hub that sends no mail. Check with them first: whoever
reads that mailbox can receive a password reset for the account. It takes effect as `confirm_email`
does; the browser that asked stays signed in.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | The request is no longer pending or is your own, or the address has an account already. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `approve_email_change`. |
| id | string | The request's `id` in `email_changes` of [`GET /api/account`](#get-apiaccount). |

### `POST /api/account` action `refuse_email_change`

Turns down the new address of a person. They can ask again.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | The request is no longer pending. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `refuse_email_change`. |
| id | string | The request's `id` in `email_changes` of [`GET /api/account`](#get-apiaccount). |

### `POST /api/account` action `profile`

Changes your name.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | The name is empty or longer than 60 characters. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `profile`. |
| name | string | Your new name. |

### `POST /api/account` action `manual_capture`

Turns recording of your own browser sessions on or off. Setting what is already set changes
nothing.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The setting now. |
| 403 | `member` is not your own id. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `manual_capture`. |
| member | string | Your own `member_id`. |
| enabled | boolean | On or off. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| manual_capture | boolean | The setting now. |

### `POST /api/account` action `save_device_view`

Saves a search of the device list under a name, or replaces a saved one. A person keeps up to
20, and no two with the same name or the same filters.

**Callers:** members, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Saved. |
| 400 | The name or filters are taken or not acceptable, or `replace` names no view. |
| 403 | `member` is not your own id. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `save_device_view`. |
| member | string? | Your own `member_id`, which it is when left out. |
| name | string | 1 to 60 characters. |
| filters | object | What the view shows. |
| filters.words | string | Search words, up to 160 characters. |
| filters.version | string | A system version, up to 160 characters. |
| filters.factor | "phone"\|"tablet"\|"foldable"\|"watch"\|"tv"\|"headset"\|"other"? | One kind of device. |
| filters.favorites | boolean? | Only favorites. |
| filters.availability | ""\|"free"\|"mine"\|"held"\|"off"? | Only devices in this state. |
| filters.group | ""\|"form"\|"mac"? | How the list is grouped. |
| replace | string? | The `id` of the view to replace. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | The saved view's id. |

### `POST /api/account` action `delete_device_view`

Deletes one of your saved views.

**Callers:** members, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | No such view, perhaps because it was replaced. |
| 403 | `member` is not your own id. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `delete_device_view`. |
| member | string? | Your own `member_id`, which it is when left out. |
| id | string | The view's id in [`GET /api/fleet`](#get-apifleet). |

### `POST /api/account` action `favorite`

Marks one device as your favorite, or unmarks it. You keep up to 512.

**Callers:** members, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | No such Mac, or not a device id. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `favorite`. |
| host | string | The Mac's id. |
| device | string | The device's id, as listings give it. |
| enabled | boolean | Favorite or not. |

### `POST /api/account` action `set_favorites`

Marks or unmarks several devices at once.

**Callers:** members, view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | Nothing is selected, or a Mac or device id is not acceptable. |
| 403 | `member` is not your own id. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `set_favorites`. |
| member | string? | Your own `member_id`, which it is when left out. |
| devices | map | Device ids by Mac id, at least one for each Mac named. |
| enabled | boolean | Favorite or not. |

### `POST /api/account` action `set_visibility`

Hides devices from the team's lists, or shows them again.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | Nothing is selected, or a Mac or device id is not acceptable. |
| 403 | `member` is not your own id. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `set_visibility`. |
| member | string | Your own `member_id`. |
| devices | map | Device ids by Mac id, at least one for each Mac named. |
| hidden | boolean | Hidden or shown. |

### `POST /api/account` action `device`

Changes how the team sees one device. A field you leave out keeps its value.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | No such Mac, or not a device id or name. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `device`. |
| host | string | The Mac's id. |
| device | string | The device's id, as listings give it. |
| name | string? | A name of 1 to 60 characters; empty returns to the device's own. |
| hidden | boolean? | Whether the device is hidden. |
| form_factor | "auto"\|"phone"\|"tablet"\|"foldable"\|"watch"\|"tv"\|"headset"\|"other"? | What kind of device to show it as. |

### `POST /api/account` action `workspace`

Names the team.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | The name is empty or longer than 60 characters. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `workspace`. |
| name | string | The team's name. |

### `POST /api/account` action `remove_logo`

Removes the workspace logo.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `remove_logo`. |

### `POST /api/account` action `disconnect_grace`

Sets how long a device stays reserved for a member who lost the connection.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | Outside 10 to 86400. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `disconnect_grace`. |
| seconds | integer | 10 to 86400. |

### `POST /api/account` action `reset_disconnect_grace`

Returns the grace period to the hub's default.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `reset_disconnect_grace`. |

### `POST /api/account` action `invite`

Invites someone with a role. The reply holds a link to give them; it works once, for seven days,
and replaces an earlier link for the same address. On a hub that can send mail, `email_link: true`
mails the link instead: the reply is then `delivery` (`accepted` or `unconfirmed`) and `expires`,
with `link` only when unconfirmed.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The invitation exists. |
| 400 | Not an email address, someone on the team already has it, or the hub cannot send mail. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `invite`. |
| email | string | Who is invited. |
| role | "admin"\|"developer"\|"qa"\|"viewer" | Their role. |
| email_link | boolean? | Send the link by mail. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| link | string | The link, ending in `#` and a secret that is shown once. It starts with the public address if the hub has one. |
| expires | integer | When it stops working, in seconds since 1970. |

### `POST /api/account` action `revoke_invitation`

Withdraws an unused invitation.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | The invitation is no longer pending. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `revoke_invitation`. |
| id | string | The link's `id` in [`GET /api/account`](#get-apiaccount). |

### `POST /api/account` action `reset`

Makes a link with which a member chooses a new password. It works once, for two hours.
`email_link` behaves as for `invite`.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The link exists. |
| 400 | No such person, or the hub cannot send mail. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `reset`. |
| id | string | The person's `id` in [`GET /api/account`](#get-apiaccount). |
| email_link | boolean? | Send the link by mail. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| link | string | The link, ending in `#` and a secret. |
| expires | integer | When it stops working. |

### `POST /api/account` action `revoke_reset`

Withdraws an unused reset link.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | The reset is no longer pending. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `revoke_reset`. |
| id | string | The link's `id` in [`GET /api/account`](#get-apiaccount). |

### `POST /api/account` action `accept`

Accepts an invitation or a reset link and signs in. A reset changes the password, ignores `name`,
and revokes the member's sessions and tokens. To check a link without using it, send it with an
empty `name` and `password`: the reply is `400` while the link works and `403` once it is used,
revoked or expired.

**Callers:** anyone.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | The password or name is not acceptable. |
| 403 | The secret is wrong, used or expired. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `accept`. |
| secret | string | The part after `#` in the link. |
| name | string | Your name, 1 to 60 characters. |
| password | string | At least 8 characters and at most 1,024 bytes, and not one of the [passwords tried first](fleet-security.md#limits-against-abuse). |

### `POST /api/account` action `role`

Changes someone's role and signs them out. Someone who stops being an administrator loses the
links they made and their Mac tokens; a viewer loses device tokens too. You cannot change your
own.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | No such person, or yourself. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `role`. |
| id | string | The person's `id` in [`GET /api/account`](#get-apiaccount). |
| role | "admin"\|"developer"\|"qa"\|"viewer" | The new role. |

### `POST /api/account` action `remove`

Removes someone, with their sessions, tokens, links and the Macs their tokens connected. You
cannot remove yourself.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | No such person, or yourself. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `remove`. |
| id | string | The person's `id` in [`GET /api/account`](#get-apiaccount). |

### `POST /api/account` action `token`

Makes an API token and shows it once. A Mac's token also adds the Mac under the token's name.
A person keeps up to 100 tokens. Only administrators make Mac tokens, viewers make view tokens
only, and a device token can neither write nor connect a Mac.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The token exists. |
| 400 | The name or lifetime is not acceptable, or the Mac name is taken. |
| 403 | Your role may not make this kind of token, or these scopes cannot be combined. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `token`. |
| name | string | 1 to 60 characters. |
| days | integer? | Lifetime of 1 to 365 days; left out, it does not expire. |
| host | boolean | A Mac's token. |
| write | boolean | May upload and manage reviews. |
| devices | boolean? | Controls devices. |
| operations | boolean? | Reads the operational history and nothing else. Administrators only, and without `host`, `write` or `devices`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| token | string | The token. |

### `POST /api/account` action `revoke`

Revokes one of your tokens. A Mac's token takes its Mac with it.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |
| 400 | No such token. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `revoke`. |
| id | string | The token's `id` in [`GET /api/account`](#get-apiaccount). |

### `POST /api/v1/cli/logins`

Asks to sign in a command line through the browser. The command line shows the user code and the
page, and a signed-in member types the code there to agree. No token is needed for this, which is
why it gives nothing away: until somebody agrees there is nothing to fetch.
[`tether-fleet login --browser`](fleet-cli.md#sign-in-through-the-browser) does all of it.

The hub keeps 64 such requests at once, 8 from one network address, in memory only: a restart ends
them.

**Callers:** anyone.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The request is open. |
| 400 | A field is wrong, or one the hub does not know. |
| 409 | The hub's setting [`cli-logins`](fleet-configuration.md#the-hub) is off, or it has no accounts. |
| 429 | Too many requests are open. Wait the seconds in `retry-after`. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| client | string? | What the command line calls itself, up to 60 characters. The page shows it as something the other side said. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| device_code | string | A secret for `POST /api/v1/cli/logins/token`. Keep it with the command line. |
| user_code | string | The code to show, such as `BCDF-GHJK`. |
| page | string | The path of the page to type it on. |
| expires_in | integer | How many seconds the request lasts: 600. |
| interval | integer | How many seconds to wait between two questions. |

### `POST /api/v1/cli/logins/token`

Asks whether somebody agreed, and fetches the token when they did. It is in one answer only: when
that answer is lost, revoke the token in **Settings → Tokens** and start again.

**Callers:** anyone.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Somebody agreed; the token is made and here. |
| 202 | Nobody decided yet. Wait `interval` seconds and ask again. |
| 400 | A field is wrong, or one the hub does not know. |
| 403 | A member refused, or the account that agreed has another password or role since. |
| 409 | The hub's setting `cli-logins` is off. |
| 410 | The request is unknown, over or used. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| device_code | string | The secret from `POST /api/v1/cli/logins`. |

**Reply `202`**

| Field | Type | Meaning |
| --- | --- | --- |
| status | "pending"\|"slow_down" | `slow_down` when you asked too early, which also makes `interval` 5 seconds longer, up to 60. |
| interval | integer | How many seconds to wait. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | The token's id. |
| token | string | The token. |
| kind | "view"\|"build"\|"device" | What it may do. |
| name | string | What the member called it. |
| person | string | Whose account it belongs to. Show it: a name nobody here knows means that somebody else typed the code. |
| expires | integer | When it ends, in seconds since 1970. |
| ungranted | boolean | Whether the operator still has to add it to a [device pool](fleet-device-control.md#restrict-device-control-by-pool) before it gets a device. |
| pool | object? | The pool the administrator chose for it. |
| pool.name | string | Its name. |
| pool.macs | [string] | The ids of its Macs. |

### `GET /api/account/cli-logins`

What the page for signing in a command line may offer you. Requests that wait are not listed: you
know yours by its code.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The choices. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| enabled | boolean | Whether the setting `cli-logins` is on. |
| kinds | [string] | The kinds of token your role may give: `view`, `build`, `device`. |
| max_days | integer | The longest lifetime. |
| pools | [string]? | Administrators: the names of the device pools. |

### `POST /api/account/cli-logins`

Looks at the request behind a user code, agrees to it or refuses it. You can give a command line
no more than you could make under **Settings → Tokens**.

Five wrong codes a minute are allowed, counted for you and for your network address.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done. |
| 400 | A field is wrong, or one the hub does not know. |
| 403 | Your role may not make this kind of token, or choose a pool. |
| 404 | No request waits with this code. |
| 409 | The hub's setting `cli-logins` is off. |
| 429 | Too many wrong codes. Wait the seconds in `retry-after`. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | "look"\|"approve"\|"deny" | What to do. `look` changes nothing. |
| user_code | string | The code, in either case, with or without the hyphen. |
| kind | string? | With `approve`: `view`, `build` or `device`. |
| days | integer? | With `approve`: how long the token lasts, 1 to 365 days. |
| name | string? | With `approve`: what to call the token. |
| pool | string? | With `approve`, a device token and an administrator: the device pool it is meant for. It gets no device before its ID is in [a row of the pools](#put-apiv1admindevice-pools). |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| client | string | What the command line calls itself. Nobody checked it. |
| address | string\|null | The network address it asked from, if the hub knows it. |
| asked | integer | When it asked, in seconds since 1970. |
| expires | integer | When the request ends. |
| ungranted | boolean? | After `approve`: whether the operator still has to add the token to a device pool. |

### `POST /api/join`

Joins a hub that has no accounts with a [shared invitation](fleet-people.md#shared-invitations-without-accounts),
and sets a session cookie. An invitation is open in up to 100 browsers; more get `409`.

**Callers:** anyone.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Joined. |
| 403 | The secret is wrong or the invitation is gone, as it is once the hub has accounts. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| secret | string | The secret of the invitation link. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| member | string | The invitation's name. |

### `POST /api/v1/hosts/join`

Exchanges the link of a new Mac for the token it joins with, which is what
[`tether join`](fleet-macs.md#join-with-one-command) and
[`tether-fleet join`](fleet-disposable-workers.md#join-with-one-command) do. The link comes from
`POST /api/v1/admin/hosts` or `tether hub host add`, and its secret stands after the `#`. It works
once, within an hour. The token that was shown beside the link stops working. When the answer is
lost, so is the token: remove the Mac and add it again.

**Callers:** anyone.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Exchanged. |
| 400 | The body is not the one field. |
| 403 | The secret is wrong, used or expired, or the Mac was removed. The answer does not say which. |
| 409 | A Mac joined under this name with the first token and is connected now. |
| 429 | Too many requests from strangers wait. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| secret | string | The secret of the link. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| host | object | The Mac. |
| host.id | string | Its id. |
| host.name | string | Its name in the fleet. |
| token | string | The token it joins with, only in this answer. |

### `GET /api/v1/invitations/verify`

Says what an invitation is for before anyone uses it: an invitation to an account, or a shared
invitation of a hub without accounts. Nothing is used up. A link that resets a password is not an
invitation. A request waits its turn as joining does, and gets `429` when that wait is too long.

The secret is in the address here, unlike in the invitation link, so a proxy in front of the hub
that records addresses records it. The hub writes it nowhere.

**Callers:** anyone.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The invitation can still be used. |
| 404 | It cannot: the secret is wrong, used, withdrawn or expired. The answer does not say which. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| token | string | The part after `#` in the invitation link. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| valid | boolean | Always true. |
| role | "admin"\|"developer"\|"qa"\|"viewer"\|null | The role the account will have; `null` for a shared invitation. |
| workspace | string | The workspace's name, empty on a hub without accounts. |

### `POST /api/account/check-link`

Checks a personal invitation or a password reset without using it or starting a session.
The browser sends the fragment in a same-origin JSON request body to keep it out of access logs.
The hub limits concurrent checks in the same way as sign-in requests.

**Callers:** anyone.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The link is valid for this purpose. |
| 400 | The body is missing a field or has the wrong shape. |
| 403 | The link is invalid, expired, used, withdrawn or for a different purpose. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| secret | string | The part after `#` in the personal link. |
| reset | boolean | True for a password reset, false for a personal invitation. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| valid | boolean | Always true. |
| role | "admin"\|"developer"\|"qa"\|"viewer"\|null | The invited role, or `null` for a reset. |
| workspace | string\|null | The workspace name for an invitation, or `null` for a reset. |

### `POST /api/leave`

Signs this browser out and clears the cookie. Without a session it does nothing. Behind a
sign-in proxy it also leaves a mark, so that the proxy's next token does not sign the same person
in again, until `sign_in` on [`/api/account/sign-in-proxy`](#post-apiaccountsign-in-proxy)
clears it.

**Callers:** no sign-in, members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done; the reply is `{}`. |

### `POST /api/account/sign-in-proxy`

For a hub behind a [sign-in proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy);
any other hub answers `404`. `sign_in` signs in again after leaving. `link` ties the proxy's
sign-in on this request to the signed-in account, and `unlink` removes the account's sign-ins
from this proxy; both take the account's password, and too many wrong ones answer `429`.

**Callers:** no sign-in, members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done. |
| 400 | Another action, no password, or `link` without a sign-in from the proxy. |
| 401 | `link` or `unlink` without a session, or the password is wrong. |
| 403 | The proxy's sign-in on this request is refused; the reply says why. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | string | `sign_in`, `link` or `unlink`. |
| password | string? | The account's password, for `link` and `unlink`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| signedIn | boolean? | `sign_in`: whether this browser has a session now. |
| reason | string? | `sign_in`: why the proxy's token opened none. |
| linked | boolean? | `link`: whether the sign-in was not tied to the account before. |
| unlinked | integer? | `unlink`: how many sign-ins were removed. |

**Reply `403`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | A sentence for a person. |
| reason | string? | Present when the proxy's sign-in was refused, such as `expired`. |

### `POST /api/account/logo`

Uploads the workspace logo. The body is the picture itself, with `content-type` `image/png` or
`image/jpeg`: at most 2 MiB and 4096 pixels on a side.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The logo is in use. |
| 400 | Not a PNG or JPEG picture. |
| 413 | Larger than 2 MiB. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| logo | string | Where the logo is now. |

### `GET /api/account/logo/:version`

The workspace logo. The path comes from `logo` in [`GET /api/account`](#get-apiaccount) and
changes with the picture.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The picture. |
| 404 | There is no logo with this version. |

**Reply `200` (`image/png`)**

### `PUT /api/v1/profile/picture`

Sets your own picture; there is no way to set someone else's. The body is the picture itself, with
`content-type` `image/png` or `image/jpeg`: at most 2 MiB and 4096 pixels on a side. The hub stores
it as a PNG without anything else the file held.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The picture is in use. |
| 400 | Not a PNG or JPEG picture. |
| 413 | Larger than 2 MiB. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| picture | string | Where the picture is now. |

### `DELETE /api/v1/profile/picture`

Removes your own picture. Without one it does nothing. A person who is removed from the team loses
theirs with the account.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | You have no picture now. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| picture | null | Always `null`. |

### `GET /api/v1/people/pictures`

Everyone on the team who has a picture. Names and roles stay with administrators, so this gives the
ids that other replies name people by.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The pictures. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| pictures | [object] | One entry for each person with a picture. |
| pictures[].id | string | The person's id. |
| pictures[].member_id | string | The id Macs and device listings know them by. It changes with their password. |
| pictures[].picture | string | Where their picture is. |

### `GET /api/v1/people/:id/picture/:version`

A person's picture. The path comes from `picture` in the two replies above or in a
[`Person`](#shape-person) and changes with the picture, so a browser may keep what it has.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The picture. |
| 404 | This person has no picture with this version. |

**Reply `200` (`image/png`)**

## Fleet status

[The fleet](fleet.md) explains Macs, their load and their devices.

### `GET /api/v1/fleet`

Every Mac with its load and devices.

**Callers:** view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The fleet now. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| hosts | [Host] | The Macs, connected or not. |
| now | integer | The hub's clock, in seconds since 1970. |

### `GET /api/fleet`

What the fleet page shows: the Macs as your role sees them, with your favorites and the names and
hidden devices the team set.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The fleet now. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| member | string | Your name. |
| workspace | string | The team's name. |
| logo | string\|null | The path of the workspace logo. |
| accounts | boolean | Whether the hub has accounts. |
| role | "admin"\|"developer"\|"qa"\|"viewer"\|null | Your role; `null` when you joined by a shared invitation. |
| member_id | string | Your id as Macs know it. |
| device_views | [object] | Your saved views. |
| device_views[].id | string | What `delete_device_view` takes. |
| device_views[].name | string | The view's name. |
| device_views[].filters | object | The saved filters, as `save_device_view` takes them. |
| device_views[].filters.words | string | Search words. |
| device_views[].filters.version | string | System version. |
| device_views[].filters.factor | string? | Kind of device. |
| device_views[].filters.favorites | boolean? | `true` when the view shows favorites only. |
| device_views[].filters.availability | string | State, or empty. |
| device_views[].filters.group | string | Grouping, or empty. |
| manual_capture | boolean | Whether your sessions are recorded. |
| max_build_bytes | integer | The largest build the hub takes. |
| max_unpacked_build_bytes | integer | What the files in a build may add up to once unpacked. |
| max_recording_bytes | integer | The size at which the page is to save a browser recording. |
| session_grace_seconds | integer | How long a lost session is kept. |
| default_grace_seconds | integer | The hub's default for it. |
| hosts | [Host] | The Macs. |
| page | boolean | Whether the hub serves the browser page that opens Macs. |
| now | integer | The hub's clock. |

### `GET /api/hosts/:host/devices/:device/preview`

A small still of a device, at most 320 pixels on its longer side and 64 KiB. `host` and `device`
are the ids in `GET /api/fleet`, which marks a device with `preview` while there is one to ask for.
Only a Mac started with [`--screen-previews`](fleet-sessions.md#previews) answers, and never for a
device a person holds. The hub asks the Mac once in ten seconds at most, however many look, and
keeps a still for up to a minute. The answer has an `etag` and `cache-control: private, no-store`.
When four stills from one Mac are already under way, the answer is `503`.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The still. |
| 304 | You have it already, by its `etag`. |
| 403 | The Mac is reserved for agents. |
| 404 | No such Mac or device. |
| 409 | There is no preview of this device now. The answer never says why. |

**Reply `200` (`image/jpeg`)**

### `POST /api/hosts/:host/drain`

Pauses agents on a Mac, as `tether hub host drain-agents` does: no new agent gets a device there,
and those that have one can finish. People can still open its devices.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The Mac is paused, or was already. |
| 404 | The fleet has no such Mac. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | `true`. |
| draining | boolean | `true`: agents are paused there. |

### `POST /api/hosts/:host/resume`

Lets agents use a paused Mac again.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Agents may use the Mac. |
| 404 | The fleet has no such Mac. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | `true`. |
| draining | boolean | `false`: agents are no longer paused there. |

### `POST /api/hosts/:host/remove`

Takes a Mac out of the fleet, as `tether hub host remove` does. Its token stops working at once and
its sessions end.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The Mac is removed. |
| 400 | `confirm` is not the Mac's name. |
| 404 | The fleet has no such Mac. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| confirm | string | The Mac's name, exactly. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | `true`. |
| removed | string | The Mac's id. |

### `GET /api/resources`

The load history of each Mac that is connected or was recorded in the last 7 days. A point
appears once a minute has passed.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The history. |
| 400 | Another `range`. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| range | "1h"\|"6h"\|"24h"\|"7d"? | How far back; `24h` if left out. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| range | "1h"\|"6h"\|"24h"\|"7d" | The range answered. |
| from | integer | Where the range starts, in seconds since 1970. |
| to | integer | Where it ends. |
| step | integer | The length of one point: 60, 300, 600 or 3600 seconds. |
| now | integer | The hub's clock. |
| hosts | [object] | The Macs. |
| hosts[].id | string | The Mac's id. |
| hosts[].name | string | Its name. |
| hosts[].connected | boolean | Whether it is connected now. |
| hosts[].samples | [object] | The points that have data, oldest first. |
| hosts[].samples[].t | integer | When the point starts. |
| hosts[].samples[].cpu | number | Average processor use in percent. |
| hosts[].samples[].cpu_max | number | The highest in the point. |
| hosts[].samples[].memory | number | Average memory use in percent. |
| hosts[].samples[].memory_max | number | The highest in the point. |
| hosts[].samples[].memory_total_bytes | integer | The Mac's memory. |
| hosts[].samples[].starting | boolean | Whether a device was starting. |
| hosts[].samples[].free | integer | The fewest free devices. |
| hosts[].samples[].devices | integer | The most devices. |

## Components

The iOS runtimes and Android images of the Macs ([what this does and who allows
it](fleet-macs.md#from-the-hub)). For a signed-in administrator only; no token reaches it. The work
belongs to the Macs: the hub forgets its requests when it restarts, the Macs go on.

### `GET /api/components`

What the hub and each Mac allow, what runs on the Macs, and what was asked since the hub started.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Now. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| settings | object | The hub's settings. |
| settings.installs | "off"\|"administrators"\|"bookings" | Who may ask through this hub. |
| settings.ios | string | The iOS versions it allows. |
| settings.android | string | The Android API levels it allows. |
| hosts | [object] | The Macs. |
| hosts[].id | string | The Mac's id. |
| hosts[].name | string | Its name. |
| hosts[].connected | boolean | Whether it is connected. |
| hosts[].installs | string\|null | The Mac's own choice, `off`, `administrators` or `bookings`; `null` when it is away or too old. |
| hosts[].accepts_android_licences | boolean\|null | Whether Tether may accept Android licenses there. |
| hosts[].running | [map] | The installations and removals that run there now: `id`, `action`, `component`, `phase` and `percent`. |
| requests | [ComponentRequest] | Installations and removals asked for, newest first, at most 32. |

### `POST /api/components`

Asks the chosen Macs, all at once. The answer comes before they have finished.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 202 | Asked. Follow it with the reply's `id`. |
| 400 | A field is missing, unknown or not allowed. Nothing was sent. |
| 404 | The fleet has no Mac of a given name. Nothing was sent. |

A hub with 32 installations or 8 lists open answers `409` with the code `component_busy`. A `400`
has `component_unknown` for a version or a tag that is not written as one, else `bad_request`.

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| action | "list"\|"install"\|"remove" | What to do. |
| platform | "ios"\|"android"? | Needed to install or remove; narrows a list. |
| version | string? | An iOS version such as `26.0`, or an Android API level such as `35`. |
| tag | string? | The kind of Android image: `google_apis` if left out, `default`, `google_apis_playstore`, `aosp_atd` or `google_atd`. |
| hosts | [string]? | Macs by id or name. |
| all_hosts | boolean? | Every Mac, instead of `hosts`. |
| seconds | integer? | How long each Mac may take to install, 300 to 21600; 1200 if left out. |
| dry_run | boolean? | With `remove`: only say what would happen. |

**Reply `202`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | ComponentRequest | The request as it stands. |

### `GET /api/components/:id`

How a request stands. Ask about once a second until `settled` is true.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The request. |
| 404 | The hub does not know it, or forgot it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | ComponentRequest | The request as it stands. |

## Devices

The routes for scripts and agents that control simulators and emulators. A token sees the devices
of the Macs it may use. A `sessionId` names a device and stays the same; its `revision` changes
when the Mac reconnects or the device changes, and a claim names both. No request here may carry a
cookie or an `origin` header. [Device control](fleet-device-control.md) explains the whole flow.

### `GET /api/v1/devices`

Lists the devices the token may use. Each filter narrows the list; a filter given twice, an
unknown one or a `minOs` above `maxOs` is refused.

With the header `x-tether-real-devices: 1` it lists enrolled [lab phones](fleet-lab-phones.md)
and nothing else. Another value, or the header twice, is refused, and a hub without
[device pools](fleet-configuration.md) answers `403`. A phone that someone holds, or that its Mac
is cleaning, is `busy`.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The devices. |
| 400 | A filter the hub does not know or given twice, or a bad `x-tether-real-devices`. |
| 401 | No device token, or a request with a cookie or an `origin` header. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| platform | "ios"\|"android"? | `ios` (iOS and iPadOS) or `android`. |
| kind | "simulator"\|"emulator"? | `simulator` or `emulator`. |
| model | string? | The model, exactly, or its key, such as `apple/iphone-17-pro`. |
| minOs | string? | The lowest system version, such as `17.4`. |
| maxOs | string? | The highest system version. |
| capabilities | string? | Names separated by commas; a device needs all of them. [Device control](fleet-device-control.md) lists them. |
| tag | string? | Tags separated by commas; a device needs all of them. A tag comes from the Mac's settings, from the hub or from a lab phone. |
| serviceTier | "stock"\|"lean"\|"slim"? | Only devices whose Mac takes a start with this tier. An Android emulator whose Mac offers no tiers always matches: it starts as it is. |
| pool | string? | Only devices of the Macs the operator gave [this name](fleet-device-control.md#name-groups-of-macs). |
| form | "phone"\|"tablet"\|"foldable"\|"watch"\|"tv"\|"headset"? | The form factor, as the Mac [measured](fleet-device-control.md#what-the-mac-measures) it, or the operator declared it. |
| imageTag | string? | The kind of system image a disposable Android device was made from, such as `google_apis`. |
| baseline | string? | The baseline a disposable device was made from: a name, which means its newest version, or `name@version`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [DeviceRow] | The devices, hidden ones included. |

While the operator gives agents only Macs that serve agents alone (`agents-only-macs`), the reply
also has `excluded`: the devices of the other Macs, as rows with the `reason` `mac_not_for_agents`.
They cannot be claimed.
### `GET /api/v1/launch-defaults`

Lists the apps the hub has [launch defaults](fleet-configuration.md#launch-defaults) for, with the
names of what a launch of each gets on a held device. No value is answered to anyone. A runner of
flows asks before a run, so that what it records of an app that gets variables is kept private.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The apps. Empty without a `launch-defaults.json`. |
| 401 | No device token, or a request with a cookie or an `origin` header. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [object] | The apps by ID, at most 64. |
| items[].app | string | The app ID: a bundle identifier or an Android package name. |
| items[].arguments | [string] | The names of the launch arguments. |
| items[].environment | [string] | The names of the launch variables, which an iOS simulator takes. |

### `GET /api/v1/baselines`

Lists the [baselines](fleet-disposable-workers.md) of the disposable workers the token may use: the
recipes and saved devices they start from. Workers that run the same version are one row. A worker
that is not connected is not counted. Nothing here names a Mac, or what a saved device holds.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The baselines. |
| 401 | No device token, or a request with a cookie or an `origin` header. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [object] | The baselines by name and version, at most 1,024. |
| items[].name | string | The name. |
| items[].version | integer | The version. |
| items[].kind | "recipe"\|"image" | `recipe` makes a fresh device, `image` copies a saved one. |
| items[].platform | "ios"\|"android" | The platform. |
| items[].digest | string | The digest in its pin. Two pools can hold different baselines with one name. |
| items[].stale | string? | Why it no longer fits its Mac: `runtime_missing`, `runtime_changed`, `tier_missing` or `too_old`. |
| items[].workers | integer | How many connected workers have a device made from it. |

### `GET /api/v1/catalog`

Lists devices that do not exist yet and that the disposable workers the token may use could make: a
model with an installed system it runs. A worker reports them only when its operator lets the hub
have devices made, and only what is installed on its Mac and allowed there; nothing is downloaded
for it. The same device on several workers is one row per image and declared location.
Nothing names a Mac.

It takes the filters of [`GET /api/v1/devices`](#get-apiv1devices), which mean the same here. A
device that does not exist has no tags, and a worker whose pool lends only devices with certain tags
is left out.

Each of `items` has `platform` (`iOS`, `iPadOS` or `android`), `kind`, `modelKey`, `name` (the
device's `model` once it exists), `osVersion` and `image` (its `workerImage`), all strings; `form`,
`abi`, `deviceLocation` (`eu` or `us`) and, for Android, `imageTag` when they are known (strings).
`workers` counts how many connected
workers could make it, and `open`, how many of them have no device now and a free place for one of
this `kind` (integers). An answer holds
at most 1,024 rows and a worker reports at most 256. When something was left out, the newest
systems come first and `cut` (boolean) is `true`.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The devices. |
| 400 | A filter the hub does not know or given twice. |
| 401 | No device token, or a request with a cookie or an `origin` header. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| platform | "ios"\|"android"? | `ios` (iOS and iPadOS) or `android`. |
| kind | "simulator"\|"emulator"? | `simulator` or `emulator`. |
| model | string? | The model, exactly, or its key, such as `apple/iphone-17-pro`. |
| minOs | string? | The lowest system version. |
| maxOs | string? | The highest system version. |
| capabilities | string? | Names separated by commas; a device needs all of them. |
| tag | string? | Matches nothing: a device has no tags before it exists. |
| serviceTier | "stock"\|"lean"\|"slim"? | Only devices whose Mac takes a start with this tier. |
| pool | string? | Only devices of the Macs the operator gave [this name](fleet-device-control.md#name-groups-of-macs). |
| form | "phone"\|"tablet"\|"foldable"\|"watch"\|"tv"\|"headset"? | The form factor, as the Mac [measured](fleet-device-control.md#what-the-mac-measures) it, or the operator declared it. |
| imageTag | string? | The kind of system image a disposable Android device was made from, such as `google_apis`. |
| baseline | string? | Matches nothing: a device that is made for a booking starts from no baseline. |
| require | string? | Exact traits as for [explain](#get-apiv1devicesexplain). A worker must satisfy them before creating the device. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [object] | The devices, by platform, model, system image and declared location. |

### `GET /api/v1/devices/explain`

Says whether a claim would work now, and why not. It claims nothing. It also takes every filter
of the list, which then count as requirements. For a model key such as `google/pixel-9`,
the explanation and booking both require a measured match. A device with that display
label alone may appear in the list. For an unversioned baseline, the newest version
is chosen among devices that meet the requirements.

`require` names labels as `key=value`, separated by
commas: `form`, `abi`, `image`, `gpu`, `modelKey`, `network` (any text), `retention` (`discarded`
or `kept`), `metro`, `adb`, `play_services` (`yes` or `no`) and `isolation` (`single_use`, `host` or
`vm`, which no device meets). `tag=<name>` asks for a tag and may be
given up to 16 times, for example `tag=ci,tag=nightly`; the device needs all of them. The tags of
an ordinary device are what its Mac says of it, not something the hub's operator vouches for, unless
an administrator gave them [from the hub](fleet-macs.md#tags-from-the-hub). The `tag` entry in
`requirements` then also has `sources`, as `tagSources` below, and its `source` is `operator` when a
tag asked for comes from the hub alone.

`device_location=eu` or `device_location=us` requires the
[physical location declared by the operator](fleet-device-control.md#device-location).
An absent declaration is unknown. A different one is incompatible. The hub rechecks the same
requirement at grant when sent in `require` for a specific device or `match.require` for a selection.
Location carries no egress or storage guarantee. `egress=system_proxy` requires the option to use
the Android system proxy. The agent must still enable it. `egress=all_traffic` is unsupported.
The `egress` entry in `requirements` reports `supported` (boolean) for the requested mechanism.

What the Mac [measured](fleet-device-control.md#what-the-mac-measures) of `form`, `abi`, `gpu`,
`modelKey` and `retention` comes before a declaration. Where the operator's profile says something
else, the device meets neither value, and the label's `requirements` entry also has `declared` (the
operator's value) and `conflict` (`true`). A label nobody reported gives `unreported`, as with a Mac
from before these traits.

When no device meets the requirements and a Mac could make one that does, the answer has `creatable`:
at most 20 objects with `platform`, `kind`, `model`, `modelKey`, `osVersion`, `image` (strings),
`abi` and `deviceLocation` when known, and `open` (boolean: whether
a slot for it is open now). Book such a device with [`match.create`](#post-apiv1bookingsid). When no
Mac has the system, `advice` names it.

When a Mac could make the device if it [installed that system](fleet-macs.md#for-a-booking) first, the
answer has `downloadable`, an object with the system's `platform` and `version` and for Android its
`tag` (strings), and `macs`, on how many computers it would help (integer). `missing` is `null` when a
booking with `match.allowDownload` gets it installed. Otherwise it says who does not allow that: `hub`
(its `component-installs`), `allowlist` (its list of versions), `pool` (`downloads` in the Mac's row)
or `mac` (the Mac's own `component-installs`). Only Macs the token may use count. Asking installs
nothing.

A device that lacks `adb` from `capabilities` says why in the `message` of its `requirements`
blocker: it is no Android emulator, it is not deleted when its hold ends, or the owner of its machine
or the token's pool does not allow adb. When adb is all it lacks, `advice` says the same.

With `buildId` a device that cannot run the build is `incompatible`: `wrong_target`, `wrong_abi` or
`os_too_old`. Whether the provisioning profile of an iOS build contains a phone only the phone's Mac
can tell, at the installation.

With the header `x-tether-real-devices: 1` it explains [lab phones](fleet-lab-phones.md) and nothing
else. A phone that nobody can have now says why: `device_locked`, `device_absent`, `device_blocked`,
`device_cleaning` or `device_busy`. The phones of the token's Macs that its pool does not name come
along as `pool_refused`, with their alias and platform only and without a `revision`.

A device whose Mac left, or whose Mac lost the platform, less than a day ago is still explained to
a caller that names its `sessionId`: `host_offline` or `platform_unavailable`. After a restart the
hub no longer remembers it.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The answer. |
| 400 | A bad id, label or filter, or `revision` without `sessionId`. |
| 404 | The library has no build `buildId`. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| sessionId | string? | Only this device. |
| revision | string? | The revision you hold; needs `sessionId`. |
| require | string? | Labels the device must have. |
| buildId | integer? | A build of the library that is to run on the device. |
| platform | "ios"\|"android"? | As for the list, and so are the rows below. |
| kind | "simulator"\|"emulator"? | `simulator` or `emulator`. |
| model | string? | The model, exactly, or its key, such as `apple/iphone-17-pro`. |
| minOs | string? | The lowest system version. |
| maxOs | string? | The highest system version. |
| capabilities | string? | Names separated by commas; a device needs all of them. |
| tag | string? | Tags separated by commas; a device needs all of them. |
| serviceTier | "stock"\|"lean"\|"slim"? | Only devices whose Mac takes a start with this tier. |
| pool | string? | Only devices of the Macs the operator gave [this name](fleet-device-control.md#name-groups-of-macs). |
| form | "phone"\|"tablet"\|"foldable"\|"watch"\|"tv"\|"headset"? | The form factor, as the Mac [measured](fleet-device-control.md#what-the-mac-measures) it, or the operator declared it. |
| imageTag | string? | The kind of system image a disposable Android device was made from, such as `google_apis`. |
| baseline | string? | The baseline a disposable device was made from: a name, which means its newest version, or `name@version`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| status | "ready"\|"busy"\|"unknown"\|"incompatible" | The best state among the devices; `unknown` when none is left. |
| advice | string | A sentence on what to do. |
| items | [DeviceRow] | Each device with `requirements`, `unknown`, `status`, `reason`, `blockers` and `missing`. |
| slots | Slots | What the token and its account hold. |
| hosts | [AgentHost] | The Macs the token's pools name, also one that left within a day. |
| available | [object]? | Only when no device meets the requirements: the kinds of device there are instead, at most 100. |
| available[].platform | string\|null | `iOS`, `Android` and so on. |
| available[].kind | string\|null | `simulator` or `emulator`. |
| available[].model | string\|null | The model. |
| available[].osVersion | string\|null | The system version. |
| missingRuntime | boolean\|null? | Likewise: whether none of these Macs has the system version asked for. `null` when no system was asked for or a Mac does not say what it has. |

### `GET /api/v1/token`

Describes the token that asks: what it may do, until when, and which Macs its pools name. It names
no other token.

**Callers:** view token, write token, device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The token. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | Public ID of this token, safe to give the other end of a build request. |
| kind | "device"\|"library" | Whether it controls devices. |
| scope | string | `devices`, `library`, `library changes` or `devices and library changes`. |
| label | string | Its name. |
| expiresAt | integer\|null | When it expires, in seconds since 1970. |
| pools | [object]\|null | The Macs it may use. `null` when the hub has no [device pools](fleet-configuration.md). |
| pools[].host | string | The Mac's name. |
| pools[].mode | string | `shared`, `agents_only` or `single_use`. |
| pools[].maxLeaseSeconds | integer\|null | The longest booking there, when the pool sets one. |
| limits | object | The hub's limits. A limit that is not set is `null`. |
| limits.leaseDefault | integer\|null | The length of a booking that gives none, in seconds. |
| limits.leaseMax | integer | The longest booking, in seconds. |
| limits.leaseIdle | integer | How long a hold lasts without a request, in seconds. |
| limits.devicesPerAccount | integer\|null | How many devices an account may hold at once. |
| limits.iosDevicesPerAccount | integer\|null | How many iOS and iPadOS devices an account may hold in total. Older hubs omit this field. |
| limits.androidDevicesPerAccount | integer\|null | How many Android devices an account may hold at once. Older hubs omit this field. |
| limits.queuePerAccount | integer | How many devices an account may wait for on one Mac. |
| limits.queuePerMac | integer | How many may wait on one Mac. |
| hub | object | The hub. |
| hub.version | string | Its version. |
| hub.features | [string] | What it can do beyond the first version of this API. |

### `GET /api/v1/status`

Counts the Macs and devices the token may use, without naming them.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The counts. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| hosts | object | The Macs of the token's pools. |
| hosts.online | integer | Connected and taking holds. |
| hosts.paused | integer | Connected, paused by the operator. |
| hosts.offline | integer | Left within a day. |
| devices | object | The devices of the connected Macs. |
| devices.total | integer | How many. |
| devices.free | integer | A claim would work now. |
| devices.busy | integer | Something stands in the way of a claim. |
| devices.unknown | integer | The hub cannot tell. |
| slots | Slots | What the token and its account hold. |

### `GET /api/account/readiness`

The same answer for one of your own device tokens, for a signed-in browser. It takes the
filters and `require` of `explain`. `tokenId` is the token's `id` from
[`GET /api/account`](#get-apiaccount), not the token.

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The answer. |
| 400 | A filter given twice. |
| 403 | Not a device token of yours that still works. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| tokenId | string | Your device token's id. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| status | "ready"\|"busy"\|"unknown"\|"incompatible" | As for `explain`. |
| advice | string | A sentence on what to do. |
| items | [DeviceRow] | The devices that token may use. |
| slots | Slots | What the token and its account hold. |
| hosts | [AgentHost] | The Macs that token's pools name, also one that left within a day. |
| available | [object]? | Only when no device meets the requirements: the kinds of device there are instead, at most 100. |
| available[].platform | string\|null | `iOS`, `Android` and so on. |
| available[].kind | string\|null | `simulator` or `emulator`. |
| available[].model | string\|null | The model. |
| available[].osVersion | string\|null | The system version. |
| missingRuntime | boolean\|null? | Likewise: whether none of these Macs has the system version asked for. `null` when no system was asked for or a Mac does not say what it has. |

### `GET /api/account/devices/explain`

What [`GET /api/v1/devices/explain`](#get-apiv1devicesexplain) answers a device token, for the person
signed in: whether they could have a device now, and why not. It counts the devices that any of their
device tokens may use. Whoever has no device token sees what a new one of theirs could use. It takes
the same queries and claims nothing. The optional `tokenId` filter limits the result to one of the
member's active device tokens. Supply only its public ID. The answer includes that token's own
remaining slots alongside the account total.

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The answer. |
| 400 | A bad id, label or filter, a repeated filter, or `revision` without `sessionId`. |
| 404 | The library has no build `buildId`, or `tokenId` does not name an active device token of this member. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| status | "ready"\|"busy"\|"unknown"\|"incompatible" | As for `explain`. |
| advice | string | A sentence on what to do. |
| items | [DeviceRow] | The devices they may use. |
| slots | Slots | What their account holds. |
| hosts | [AgentHost] | The Macs they may use, also one that left within a day. |
| available | [object]? | Only when no device meets the requirements: the kinds of device there are instead, at most 100. |
| available[].platform | string\|null | `iOS`, `Android` and so on. |
| available[].kind | string\|null | `simulator` or `emulator`. |
| available[].model | string\|null | The model. |
| available[].osVersion | string\|null | The system version. |
| missingRuntime | boolean\|null? | Likewise: whether none of these Macs has the system version asked for. `null` when no system was asked for or a Mac does not say what it has. |

### `GET /api/account/catalog`

What [`GET /api/v1/catalog`](#get-apiv1catalog) lists for a device token, for the person signed in: the
devices that do not exist yet and could be made for them. It takes the same filters, and counts what
any of their device tokens may use, as [above](#get-apiaccountdevicesexplain).

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The devices. |
| 400 | A filter the hub does not know or given twice. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [object] | The devices, by platform and model, each once. |

### `GET /api/account/baselines`

What [`GET /api/v1/baselines`](#get-apiv1baselines) lists for a device token, for the person signed in:
the recipes and saved devices of the disposable workers that any of their device tokens may use.

**Callers:** admin, developer, qa.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The baselines. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [object] | The baselines by name and version, at most 1,024. |
| items[].name | string | The name. |
| items[].version | integer | The version. |
| items[].kind | "recipe"\|"image" | `recipe` makes a fresh device, `image` copies a saved one. |
| items[].platform | "ios"\|"android" | The platform. |
| items[].digest | string | The digest in its pin. Two pools can hold different baselines with one name. |
| items[].stale | string? | Why it no longer fits its Mac: `runtime_missing`, `runtime_changed`, `tier_missing` or `too_old`. |
| items[].workers | integer | How many connected workers have a device made from it. |

### `GET /api/v1/devices/:sessionId`

Claims one device. A WebSocket. After the upgrade the connection speaks
[the device protocol](fleet-device-protocol.md). Closing it lets the device go. With `wait` the
claim queues for that many seconds, in the order claims arrive. Without it the hub refuses a busy
device at once, unless the operator set [`queue-wait`](fleet-configuration.md#how-long-a-request-waits):
then the claim queues for that long. A client that means not to wait on such a hub sends the header
`tether-no-wait: 1`.

When claiming a device from a filtered list, pin its session and revision. To have the hub recheck
the group, tags, capabilities, form, model key, Android image tag or baseline version,
append `&filters=1` and at least one of the fields below after the revision and wait,
or after the last candidate. A queue
request for one candidate can be `?wait=20&candidate=SESSION.REVISION&filters=1&tag=ci,fast&pool=mobile`.
Use the IDs from the listing. Each filter can appear once. Use the same values as in the list,
with literal commas between tags or capabilities.

Only a device that still matches every field can receive the claim. This includes candidates added
while a worker waits and an alternative considered before a connection request goes to the Mac.
A hub that predates this suffix rejects the query. Update that hub before using filtered claims.
A change to the group or tags after the grant leaves an existing hold in place.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 101 | The connection is open. |
| 400 | Not a WebSocket request, or `wait` is longer than [`queue-wait-max`](fleet-configuration.md#how-long-a-request-waits) (`wait_too_long`). |
| 404 | No such device. |
| 409 | `revision` is missing or old, or `wait` is not 1 to 3600. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| revision | string | The device's revision. |
| wait | integer? | Seconds to queue, 1 to the hub's `queue-wait-max` (300 unless the operator changed it). |
| filters | "1"? | Start the optional grant filters after the selection. Give at least one filter. |
| tag | string? | All required tags, separated by commas. |
| pool | string? | A group of Macs the operator named. |
| form | string? | The form factor, such as `phone` or `tablet`. |
| imageTag | string? | The Android system image tag, such as `google_apis`. |
| capabilities | string? | Required features, separated by commas. The current pool rules apply. |
| model | string? | A measured model key such as `apple/iphone-17-pro`. |
| baseline | string? | The exact baseline version, such as `shop@3`. |

### `GET /api/v1/devices/any`

Claims whichever of your candidates is free first, in your order of preference. A WebSocket. After
the upgrade the connection speaks [the device protocol](fleet-device-protocol.md). Closing it lets
the device go.
Repeat `candidate` for up to four devices, after `wait`.

A request without `routing=warm` gets the order the hub's
[`routing`](fleet-configuration.md#how-long-a-request-waits) setting says: yours, unless the
operator set `warm`. Send the header `tether-routing: list` to keep your order whatever the
setting, or `tether-routing: ask` to have it kept or not as the setting says. With either, the
[reply that names the device](fleet-device-protocol.md#messages) also says which rule was
used.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 101 | The connection is open. |
| 400 | Not a WebSocket request, or `wait` is longer than `queue-wait-max` (`wait_too_long`). |
| 409 | `wait` is missing or not 1 to 3600, or a candidate is repeated, old or unknown. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| wait | integer | Seconds to queue, 1 to the hub's `queue-wait-max`. It comes first. |
| candidate | string | `sessionId.revision`, repeated. |
| filters | "1"? | Start the optional grant filters after the selection. Give at least one filter. |
| tag | string? | All required tags, separated by commas. |
| pool | string? | A group of Macs the operator named. |
| form | string? | The form factor, such as `phone` or `tablet`. |
| imageTag | string? | The Android system image tag, such as `google_apis`. |
| capabilities | string? | Required features, separated by commas. The current pool rules apply. |
| model | string? | A measured model key such as `apple/iphone-17-pro`. |
| baseline | string? | The exact baseline version, such as `shop@3`. |

### `GET /api/v1/devices/pool`

As `any`, for up to sixteen candidates. With `routing=warm` (right after `wait`, at least two
candidates) the hub tries booted and lightly loaded Macs first.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 101 | The connection is open. |
| 400 | As for `any`. |
| 409 | As for `any`, or `routing=warm` with one candidate. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| wait | integer | Seconds to queue, 1 to the hub's `queue-wait-max`. It comes first. |
| routing | "warm"? | Prefer the quickest candidates. |
| candidate | string | `sessionId.revision`, repeated. |
| filters | "1"? | Start the optional grant filters after the selection. Give at least one filter. |
| tag | string? | All required tags, separated by commas. |
| pool | string? | A group of Macs the operator named. |
| form | string? | The form factor, such as `phone` or `tablet`. |
| imageTag | string? | The Android system image tag, such as `google_apis`. |
| capabilities | string? | Required features, separated by commas. The current pool rules apply. |
| model | string? | A measured model key such as `apple/iphone-17-pro`. |
| baseline | string? | The exact baseline version, such as `shop@3`. |

### `GET /api/v1/lease/channel`

The second connection of a hold, which carries [files and ports](fleet-files-and-ports.md) and
[commands in an emulator](fleet-device-control.md#run-a-command-in-an-emulator). A WebSocket. The `lease_channel` tool on the claim's own connection answers a `key` and what it
allows; open this address with the same token and the key in the `tether-lease-key` header. A key
works once, and a hold has one channel at a time. The hub answers `504` when the Mac does not
open its end. [The lease channel](fleet-lease-channel.md) describes what travels on it.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 101 | The channel is open. |
| 400 | Not a WebSocket request, or no `tether-lease-key`. |
| 403 | The key is unknown, used or another token's, or its hold has ended. |

## Reading a device

Three reads that claim a free, booted device for the moment of the read and let it go again. The
Mac does one at a time. A read that the hub has no turn for answers `503` with `retry-after`, a
Mac that does not answer `504`, a lost connection `502`.

### `GET /api/v1/sessions/:sessionId/screenshot`

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The picture, up to 8 MiB. |
| 400 | Another query. |
| 404 | No such device. |
| 409 | The device is held, starting or not booted, or the Mac is over its load limit. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "png"\|"jpeg"? | `png` (default) or `jpeg`. |

**Reply `200` (`image/png`, `image/jpeg`)**

### `GET /api/v1/sessions/:sessionId/ui-tree`

The accessibility elements on screen, as the Mac reports them, up to 2 MiB. The fields of an
element depend on the platform.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The tree. |
| 404 | No such device. |
| 409 | The device is held, starting or not booted, or the Mac is over its load limit. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| screen | object | The screen's size in points. |
| screen.width | number | Its width. |
| screen.height | number | Its height. |
| elements | [map] | The elements. |

### `POST /api/v1/sessions/:sessionId/reach`

Says for each touch target whether a finger would reach it. Nothing is touched. Send 1 to 64
targets in at most 64 KiB, with no query. Copy `role`, `label` or `identifier` and `frame` from
the UI tree; one of `label` and `identifier` must not be blank.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | One result for each target, in order. |
| 400 | Not 1 to 64 targets as below. |
| 404 | No such device. |
| 409 | The device is held, starting or not booted, or the Mac is over its load limit. |
| 413 | More than 64 KiB. |
| 502 | The Mac could not read the device. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| targets | [object] | The targets. |
| targets[].role | string | The element's role. |
| targets[].label | string? | Its label. |
| targets[].identifier | string? | Its identifier. |
| targets[].rawRole | string? | The platform's own role. |
| targets[].centreOnly | boolean? | Try only the middle. |
| targets[].frame | object | Where it is, in points. |
| targets[].frame.x | number | Left edge. |
| targets[].frame.y | number | Top edge. |
| targets[].frame.width | number | More than 0. |
| targets[].frame.height | number | More than 0. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| results | [object] | The results. |
| results[].state | "reachable"\|"occluded"\|"offscreen"\|"missing"\|"unknown" | What a touch would do. |
| results[].point | [number]? | `reachable`: where to touch, `[x, y]` in points. |
| results[].atCentre | boolean? | `reachable`: whether that is the middle. |
| results[].frame | object? | `reachable`: the element's frame now. |
| results[].frame.x | number | Left edge. |
| results[].frame.y | number | Top edge. |
| results[].frame.width | number | Width. |
| results[].frame.height | number | Height. |
| results[].by | string? | `occluded`: what is in the way, when known. |
| results[].candidates | integer? | `missing`: how many elements nearly matched. |
| results[].reason | string? | `unknown`: why, also when the Mac is too old for this check. |

## Refused claims

These refusals of `POST /api/v1/bookings/:id` and of the three claims above (before the upgrade)
come from the operator's rules, or from the hub while it applies them. See
[Your own rule for who gets a device](fleet-admission.md).

| Status | `code` | `retryable` | Meaning |
| --- | --- | --- | --- |
| 403 | `admission_refused` | false | The operator's program refused. `error` is its sentence. |
| 409 | `mac_not_for_agents` | false | The device's Mac also serves people, and this hub keeps agents off those. |
| 429 | `holder_limit` | true | The token holds and waits for as many devices as its `max_held` allows. Also has `limit`, `total` and `held`, a list of at most 16 with `id`, `label`, `runId`, `kind` (`booking` or `connect`) and `state` (`held` or `waiting`). |
| 503 | `admission_unavailable` | true | The operator's program gave no decision. |
| 503 | `hub_busy` | true | Too many claims wait for the program, of this account (eight) or of all. |
| 503 | `hub_stopping` | true | The hub is stopping. |

A direct claim can carry metadata for the program in the header `tether-metadata`: a JSON object as
in the body of a booking, with characters outside ASCII escaped. The upgrade's answer then has the
same header with `used` or `ignored`. While the program decides, the answer can take 90 seconds.

A direct claim, like a booking, can also say which agent or script makes it, in the header
`tether-agent-label`: a JSON string of 1 to 80 printable characters, escaped the same way. The hub
shows it as `agentLabel` to whoever holds the lease and to administrators, and never logs it. It
grants nothing: a label used again is not the same lease. A header that is no label is ignored, and
a hub from before this ignores the header.

## Bookings

A booking claims a device in two steps, so a client that loses a reply can ask again. You choose its
id: the time now in seconds, ten digits, a hyphen and a lower-case UUID, as in
`1790000000-9b2f6a4e-1c3d-4e5f-8a9b-0c1d2e3f4a5b`. It must be no more than 300 seconds old.
Repeating a call with the same id never books twice. The hub keeps a receipt for an hour by
default, subject to [the booking record limits](fleet-configuration.md). Only the token that
made a booking can see it. After a restart, an earlier booking answers with `status` and
`code`, both `interrupted` (or `409` to attach, renew, follow events, open the screen or hand
it over). A [save result](#shape-booking) can outlast the booking record.

A booking names one device, up to 15 candidates, or what the device must be (`match`). For the last
two the hub picks: a warm device before a cold one and a calm Mac before a busy one. A booking that
waits stands in line for every device that fits, takes the first that is free, and never holds two.
Everything it asked for, what the token may use and the operator's rules are checked again for the
device it gets. `sessionId`, `revision` and `device` of the receipt are `null` until then.

With `match.create` the hub may also have a device made, when none that exists and is free fits and a
Mac's operator [offers it](fleet-disposable-workers.md#slots-that-make-a-device-on-demand). The
booking stands in line for the open slots as well, gets one of its own and is `preparing` until the
device runs, which takes minutes. Only this booking can attach it, within 15 seconds of `reserved`,
and the Mac deletes it afterwards. If it is not made, or the booking is cancelled or loses the Mac
meanwhile, the Mac deletes what there is of it, and the hub does not ask another Mac: book again with
a new id. A hub that can do this lists the feature `booking-create`.

With `match.allowDownload` as well, a Mac may first
[install the system](fleet-macs.md#for-a-booking) the booking names, when nothing that exists fits, not
even something busy, and no Mac can make the device from what it has. The booking then waits as
`pending` with `component_installing` for as long as its own wait allows, and `download` in the receipt
says which system it is. One Mac is asked, and bookings for the same system share one installation. The
booking ends as `unavailable` with `install_failed`, `install_timeout`, `insufficient_disk`,
`licence_not_accepted` or `tools_missing` when no other Mac can do it. A booking that ends or is
cancelled does not stop the installation. If nobody lets a booking install the system, the answer is
`installs_off`, and its sentence says who has to act.

`match.device` and `match.os` say it as a person does: `iPhone 17 Pro` and `27.1`. The hub compares the
name with the models the token may use and those a Mac can make. A model key such as
`apple/iphone-17` must match a reported or catalog key exactly. For a friendly name, the exact name
wins. Otherwise every word must match. One word without a digit, such as `iPad`, names a family.
The hub explains an unavailable or ambiguous choice with `unknown_model`, `ambiguous_model` or
`system_not_installed`.

A booking with `untilMyTurn` has no longest wait. It keeps its place for as long as its owner reads the
receipt: after 15 seconds without that it is passed over and keeps its place, and after a minute it is
over as `expired` with `client_gone`, also while its device is made. Events, and a client the booking was
handed to, do not count as its owner. When the Mac that should make the device has no room
(`low_disk`, `low_memory`, or it is drained), such a booking goes back to `pending` in its old place, that
Mac is left out for a while, and another one may be asked. A hub that restarts forgets its bookings: book
again within a minute with `follows` set to the earlier id, and the new booking stands where that one
stood. `device`, `os`, `untilMyTurn` and `follows` need the feature `booking-borrow`: ask for it first,
since an older hub refuses the body.

### `POST /api/v1/bookings/:id`

Books a device, or returns the receipt when the same body is sent again. The answer comes before
the device is reserved: read the booking until `status` is `reserved`. `pending` and `preparing` both
mean that it is not over.

When the hub grants the booking, it checks the current pool rules even for a
specific device without filters. The lease limit and channel permissions come
from the same rules. Later pool changes cannot move a booking to another device.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The receipt. |
| 400 | A bad id or body, no length and no `lease-default` (`no_default_length`), longer than the hub books a device for (`lease_too_long`), or a `waitSeconds` longer than [`queue-wait-max`](fleet-configuration.md#how-long-a-request-waits) (`wait_too_long`). |
| 403 | [The operator's program refused](#refused-claims). Or `match` asks for real devices and the hub has no [device pools](fleet-configuration.md) (`pool_refused`). |
| 404 | No device with that revision, or none of the candidates. |
| 409 | Another body for this id (`changed`), its run was closed (`run_closed`), no device is what the booking asks for (`requirements`), a Mac did not report something it asks for (`unreported`), or nobody has what `match.device` and `match.os` name (`unknown_model`, `ambiguous_model`, `system_not_installed`). Or only a system that would have to be installed is missing, and that is not allowed (`installs_off`) or the booking does not wait (`system_not_installed`). |
| 503 | [The operator's program gave no decision](#refused-claims), and the id can be used again. Or the booking queues for nothing and the device's Mac, or one that may have a device that fits, is not connected (`host_offline`) or lost the platform (`platform_unavailable`). |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| sessionId | string? | The device. Send it with `revision`, or one of `candidates` and `match` instead. |
| revision | string? | Its revision. |
| preloadBuildId | integer? | With `sessionId` and `revision`, check this positive library build ID for the booted device before booking and at grant. A missing, closed or incompatible build fails with `requirements`. This never installs a build or imports a URL. |
| candidates | [object]? | 1 to 15 different devices, any of which will do. |
| candidates[].sessionId | string | The device. |
| candidates[].revision | string | Its revision. |
| filters | object? | Extra filters on a named device or a list of candidates. The hub rechecks them before granting the booking. With `match`, put the constraints in `match` itself. |
| filters.tag | string? | Tags the device must carry, separated by commas. |
| filters.pool | string? | A group of Macs the operator named. |
| filters.form | string? | The required form factor. |
| filters.imageTag | string? | The required Android system image tag. |
| filters.capabilities | string? | Required features, separated by commas. |
| filters.model | string? | A measured model key such as `apple/iphone-17-pro`. |
| filters.baseline | string? | The same exact baseline version for all candidates, such as `shop@3`. |
| match | object? | What the device must be. Every field given has to hold, and a device whose Mac says nothing about a field does not match it. |
| match.platform | string? | `ios` or `android`. |
| match.kind | string? | `simulator`, `emulator` or `device`. Only `device` books a [lab's real phone](fleet-lab-phones.md), and only from a pool that lends them. |
| match.device | string? | The device by its name, of at most 100 characters: `iPhone 17 Pro`, `Pixel 9` or `iPad`. Not with `model`. |
| match.os | string? | The system by its version: `27.1`, `27` for any 27, `26.2+` for that or newer, `26-27` for a range, `api35` for an Android API level, or `newest` for the newest installed. Not with `osVersion`, `minOs` or `maxOs`. |
| match.model | string? | The exact model label or a model key. A key such as `apple/iphone-17-pro` must match the reported `traits.modelKey` at selection and grant. A label or operator declaration alone cannot satisfy a key. |
| match.osVersion | string? | Exactly this system version. |
| match.minOs | string? | The oldest system version, instead of `osVersion`. |
| match.maxOs | string? | The newest one. |
| match.capabilities | string? | What it can do, separated by commas. |
| match.form | string? | The form factor, such as `phone` or `tablet`. |
| match.require | string? | Traits and tags, written as `require` of `explain`: `tag=ci,gpu=metal`. |
| match.image | string? | The public name of a disposable device's image. |
| match.imageTag | string? | The kind of system image a disposable Android device was made from, such as `google_apis`. |
| match.baseline | string? | The baseline a disposable device was made from: a name, which means its newest version, or `name@version`. |
| match.pool | string? | A [group of Macs](fleet-configuration.md) the operator named. |
| match.create | boolean? | Whether a Mac may make the device when no free one fits. Not with `baseline` or the kind `device`. |
| match.allowDownload | boolean? | Whether that Mac may first install the system that `os`, `osVersion` or `image` names, when no Mac has it. `os` has to be one exact version, such as `27.1` or `api35`. Only with `create`. Never the default. A hub that takes it lists `booking-download` in `hub.features`. |
| serviceTier | object? | The [services](fleet-device-control.md) the device has to run with. A device that cannot is not taken: only simulators have tiers, and Android emulators that list `serviceTiers`. One made from a baseline keeps the tier it was saved with. The hub does not restart the device; send the same `serviceTier` with `boot_device` once you hold it. |
| serviceTier.name | "stock"\|"lean"\|"slim" | The tier. |
| serviceTier.keep | [string]? | Features to leave on. |
| serviceTier.except | [string]? | Features to turn off beside the tier's own; not together with `keep`. Only a Mac that lists `serviceExcept` takes it. |
| label | string? | What the booking is for, in 1 to 80 characters. Shown to you and to administrators, never logged. |
| retention | "none"? | Keep [nothing of the device](fleet-disposable-workers.md#book-a-device-that-leaves-nothing-behind): only one that its Mac measured as `retention=discarded` and lists as `keepsNothing` fits, and nothing of it is recorded, shared or stored. |
| meta | map? | Your own short texts about the booking, such as a ticket: at most 8, each with a key of 1 to 40 letters, digits, `.`, `_` or `-` and a value of 1 to 80 printable characters. Returned to you and to administrators, never logged and not given to the operator's program. A hub that takes them lists `booking-meta` in `hub.features`. |
| leaseSeconds | integer? | How long to hold it once attached, from 1 to the hub's [`lease-max`](fleet-device-control.md#limits-the-hub-sets), an hour unless the operator changed it. Left out, the hub's `lease-default`; a hub without one refuses. |
| maxLeaseSeconds | integer? | The longest `renew` may reach; at least `leaseSeconds`, at most `lease-max`. |
| runId | string? | Groups bookings of one run, in the same form as the id, no older than the longest booking and an hour at least. A run made from a CI service's own IDs has `0000000000` where the time goes; a hub that lists `ci-run` in `hub.features` takes it. |
| waitSeconds | integer? | How long to queue for a busy device, or to wait for one whose Mac is away, from 0 to the hub's [`queue-wait-max`](fleet-configuration.md#how-long-a-request-waits), 300 unless the operator changed it. Left out, the hub's `queue-wait`, and 0 without one. A device that comes back unchanged is taken under its new revision; the receipt keeps the one you sent. A `match` that fits nothing while every Mac is connected is refused at once, however long it may wait. |
| untilMyTurn | boolean? | Wait until it is this booking's turn, however long that takes, while its owner reads the receipt at least once a minute. Only with `match`, and not with `waitSeconds`. |
| follows | string? | With `untilMyTurn`: the id of your booking that a restart of the hub ended, whose place in line this one takes. |
| require | string? | What the device must be, written as `require` of `explain`, whichever way the booking names it. Checked when the booking is made and when it gets a device it waited for; tags the hub's operator changes meanwhile count at once. |
| metadata | map? | Up to 16 texts for the [operator's program](fleet-admission.md#tell-the-program-more), and for nothing else. A repeated call may change it. |

A `match` that names a model no Mac offers is counted, without who asked, for the Macs that
[learn such kinds](fleet-disposable-workers.md#kinds-learned-from-bookings): after three bookings in a
day one may keep such a device. Sending a booking again counts once.

The header `tether-agent-label` says which agent or script books, in the form
[direct claims](#refused-claims) take it. Sending a booking again with another label changes nothing.

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Booking | The receipt. |

### `GET /api/v1/bookings/:id`

With `wait` (1 to 5 seconds) the hub answers a pending booking when it moves on. One such wait per
booking; more answer `429`. Reading a booking never keeps it alive.

**Callers:** device token, booking secret.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The receipt. |
| 400 | A bad id or query. |
| 404 | No such booking. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| wait | integer? | Seconds to wait, 1 to 5. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Booking | The receipt. |

### `GET /api/v1/bookings/:id/attach`

Takes the reserved device within 15 seconds (`attachBy`). The query must be exactly
`sessionId=…&revision=…` of the booking, in that order. A WebSocket. After the upgrade the
connection speaks [the device protocol](fleet-device-protocol.md). Closing it lets the device go.
A booking is attached once.

**Callers:** device token, booking secret.

**Status**

| Status | Meaning |
| --- | --- |
| 101 | The connection is open. |
| 400 | A bad id, or not a WebSocket request. |
| 409 | Another query, or the booking cannot be attached. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| sessionId | string | The booked device. |
| revision | string | The booked revision. |

### `GET /api/v1/bookings/:id/screen`

Shows the attached device while you hold it, and takes your touches, keys and other input as they
happen. A WebSocket for a program of your own: open it with the token that attached the booking
once that connection said `ready`, and keep the attach connection open beside it.
[Below](#the-messages-of-a-screen-socket) is every message, and
[screen.mjs](../Fleet/Client/examples/screen.mjs) is a small program that uses it.

The device offers it when its row lists `screen` in `capabilities`: the Mac's owner turned it on with
[`--fleet-agent-screen`](fleet-configuration.md#a-mac-that-joins-the-hub), or a workers file has
`"screen"` in [`limits.offer`](fleet-configuration.md#the-workers-file), and the pool allows it. A row
that also lists `screen_h264` gives H.264; every one gives JPEG.
Otherwise the hub answers `403`, with a sentence that says who can change that. So it does for a lab
phone, for the owner of a booking somebody else attached, and for a booking secret made without
`screen`. A device taken without a booking has no such address. The hub answers `504` when the Mac
does not open its end.

A booking has one screen socket at a time. It ends with the hold, however that ends, and can be
opened again while the hold goes on. Looking does not keep a hold from its
[idle limit](fleet-device-control.md#limits-the-hub-sets); input does.

**Callers:** device token, booking secret.

**Status**

| Status | Meaning |
| --- | --- |
| 101 | The socket is open. |
| 400 | A bad id or another query. |
| 404 | No such booking. |
| 409 | Not attached yet (`not_ready`), over, or its screen is open already (`already_attached`). |
| 426 | Not a WebSocket request. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| codec | "h264"\|"jpeg"? | `h264` (default) or `jpeg`. |
| fps | integer? | With `codec=jpeg`: pictures a second, 1 to 15. 5 unless you say so. |

#### The messages of a screen socket

Text messages are JSON objects with a `type`. The first one is the hello:

```json
{"type":"hello","version":1,"codec":"h264","width":590,"height":1278,"point_width":393.0,
 "point_height":852.0,"scale":3.0,"orientation":"portrait",
 "features":["touch","scroll","key","text","button","orientation"],"fingers":2}
```

`width` and `height` are the picture's pixels, which the Mac bounds as it bounds the picture in a
browser. `point_width`, `point_height` and `scale` are the screen's own size, the unit of the tools.
`orientation` is `portrait`, `landscape_left`, `landscape_right` or `portrait_upside_down`; the
picture itself is never turned. `features` are the messages this device takes, and `fingers` how
many it takes at once: five on an Android emulator, two on a simulator. Ignore a field or a `type`
you do not know.

The hub and the Mac send:

| Message | Meaning |
| --- | --- |
| `{"type":"format","codec":"h264","width":1278,"height":590,…}` | The pictures from here on look like this. The fields of the hello from `codec` to `orientation`. The next picture is a key picture. |
| `{"type":"orientation","orientation":"landscape_left"}` | The device was turned. |
| `{"type":"accepted","seq":7}` | Your message 7 was done. |
| `{"type":"refused","seq":8,"code":"busy","message":"…"}` | Your message 8 was not done. `seq` is `null` for a message without a readable one. |
| `{"type":"ended","code":"hold_ended","message":"…"}` | Nothing comes after it, and the socket closes. |

Each binary message is one picture: a header of 16 bytes, numbers with the highest byte first, and
the data.

| Bytes | Meaning |
| --- | --- |
| 0 | The version, 1. |
| 1 | 1 for H.264 in Annex B form, 2 for a JPEG file. |
| 2 | Bit 0 is set for a key picture, which starts with its parameter sets. Every JPEG is one. |
| 3 | 0. |
| 4 to 7 | The picture's number. A gap is what was dropped for a reader that was slow. |
| 8 to 15 | When it was taken, in microseconds of a clock that only runs forward. |

A picture is at most 4 MiB including the header. The worker queues up to 4 MiB of pictures
in addition to a write in progress. A reader that falls behind loses pictures up to the next
key picture, or gets only the newest JPEG. A change of format replaces the old queued pictures
and their description. A screen that does not change sends no pictures.

A write blocked for 10 seconds or a client that stops answering pings ends the connection.
The hub sends `stalled` if it can. If the hold ends or a write stalls partway through a
message, the socket can close without an end notice. Discard the unfinished message and
check the booking before reconnecting. Do not repeat input whose result is unknown.

You send, each with a `seq` larger than the last one:

| Message | Meaning |
| --- | --- |
| `{"type":"touch","seq":1,"touches":[{"finger":0,"phase":"begin","x":0.5,"y":0.25}]}` | Fingers 0 to 4 that change together. `phase` is `begin`, `move` or `end`. `x` and `y` run from 0 to 1 across the picture as it is sent. |
| `{"type":"key","seq":2,"key":"return"}` | Presses and releases a key, as `press_key` names it, or a combination such as `cmd+a`. |
| `{"type":"text","seq":3,"text":"hello"}` | Types up to 4096 characters. |
| `{"type":"button","seq":4,"button":"home"}` | Presses a button, as `press_button` names it. `back` uses `go_back`. |
| `{"type":"scroll","seq":5,"direction":"down","distance":0.5}` | One scroll. `distance` is a part of the screen and can be left out. |
| `{"type":"orientation","seq":6,"orientation":"landscape_left"}` | Turns the device, as `rotate` does. |
| `{"type":"keyframe","seq":7}` | Asks for a key picture. |

A message is 16 KiB at most. Messages are done one after the other, and each is answered. Moves that
wait behind each other are joined and answered together. When the Mac falls behind, the hub reads no
more until it caught up.

The device has one order of actions. While a tool of the attach connection runs, input is refused
with `busy`; while a finger is down, a tool is refused, and so is everything but `touch` and
`keyframe` (`finger_down`). Every finger is lifted when the socket ends, whatever ended it, before
anything else gets the device. A key or button is always released in the step that pressed it.

| Code | In | Meaning |
| --- | --- | --- |
| `invalid_request` | refused, ended | Not a message of these, or a value out of its bounds. A binary or too long message ends the socket. |
| `old_sequence` | refused | `seq` is not larger than the last one. |
| `busy` | refused | Another step runs on the device. Send it again. |
| `finger_down` | refused | Lift every finger first. |
| `wrong_finger` | refused | A finger that began twice, or moves or ends without beginning. |
| `unsupported` | refused | The device cannot do that, such as a third finger on a simulator. |
| `device_failed` | refused | The device did not take the touch. Every finger was lifted. |
| `action_failed` | refused | The step failed; `message` is what the tool says. |
| `hold_ended` | refused, ended | The hold is over. |
| `watching_off` | ended | The Mac's owner lets nobody watch its devices. |
| `h264_not_offered` | ended | This device cannot encode H.264. Open the socket again with `codec=jpeg`. |
| `not_booted` | refused, ended | The device does not run. |
| `screen_lost` | ended | The screen or the Mac went away, as when the device restarts. Open the socket again. |
| `stalled` | ended | The pictures were not read for 10 seconds. |

### `POST /api/v1/bookings/:id/renew`

Sets how long the attached booking lasts, counted from when it was attached, so sending it again
changes nothing.

**Callers:** device token, booking secret.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The receipt. |
| 400 | A bad body, or no time. |
| 404 | No such booking. |
| 409 | Not attached, shorter than now or above its longest. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| leaseSeconds | integer | The new total in seconds, at most the booking's `maxLeaseSeconds`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Booking | The receipt. |

### `POST /api/v1/bookings/:id/cancel`

Lets the booking go. `status` is `cancelling` until it has; cancelling again changes nothing.

**Callers:** device token, booking secret.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The receipt. |
| 404 | No such booking. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Booking | The receipt. |

### `GET /api/v1/bookings/:id/events`

What happens to the booking, as server-sent events, until it is over. Listening never keeps it
alive. A listener that lost the connection sends `last-event-id` and goes on after that event; the
hub keeps the last 16 of a booking, and only the last 4 from a minute after its end. At most 8
listeners per token, 32 per account and 256 on the hub; one more gets `429`. Listeners with a booking secret count apart
from the account's own. A listener that does not read for 30 seconds is disconnected. The events:

- `status`: the booking has another `status`;
- `status` comes again while the booking is `preparing`, each time the device is a stage further;
- `granted`: it has a device, which `device` names, and has to be attached by `attachBy`;
- `position`: while it waits, its place in line or what it waits for changed;
- `expires_soon`: the hold ends in a minute or less. A renewed hold is announced again;
- `device_unhealthy`: the device ran and has been stopped for 15 seconds. The hold goes on;
- `device_recovered`: it runs again. Once for each `device_unhealthy`, and never to a listener that
  could not hear of that one;
- `released`: whether the Mac let the device go.

The `data` of every event is one JSON object with the same fields: `at` (seconds since 1970),
`status`, `code`, `queuePosition`, `sessionId`, `revision`, `device`, `attachBy` and `expiresAt` as in
the receipt, and `release`, the state alone. A booking whose device is or was made for it adds
`creation` as in the receipt. A line with only a colon comes every 15 seconds
without an event.

**Callers:** device token, booking secret.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The events. |
| 204 | The booking is over and you have seen all of them. A browser's `EventSource` stops here. |
| 400 | A bad id, or a `last-event-id` that is no event of this booking. |
| 404 | No such booking. |

**Reply `200` (`text/event-stream`)**

### `GET /api/v1/bookings/events`

The same events of all bookings of the token in one stream, those it makes later included, for a
program that would otherwise listen to each. In front of the fields above, the `data` of every
event has `requestId`, the booking's id, and `runId`, its run or `null`.

The first events are what the hub still keeps of the bookings that go on. From then on each one comes
as it happens. A listener that lost the connection sends `last-event-id` and goes on after that
event, with the same 16 and 4 kept for each booking: after a long pause, read
[the bookings](#get-apiv1bookingsactive) again. The stream has no end of its own; it closes with the
token. The limits are those of the stream of one booking, and both count together.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The events. |
| 400 | A `last-event-id` that is no event of this hub. |
| 410 | The hub has restarted since that event. Listen again without `last-event-id`. |

**Reply `200` (`text/event-stream`)**

### `POST /api/v1/bookings/:id/handover`

Makes a secret with which somebody else can finish this booking: send it as `Authorization: Bearer`
to read the booking and its events, attach it, use the device, open its screen when you allow it,
renew it within `maxLeaseSeconds` and cancel it. It is good for nothing else, and cannot be handed on.

A booking can be handed over until somebody attached to it. Whoever attaches first, you or the
other, has the only connection to the device, so its requests always have one order. When you
attach first, the secret stops working. It also ends with the booking, with your token, when you
[revoke](#post-apiv1bookingsidhandoverrevoke) it, and when you make another.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The secret, shown once. |
| 400 | A bad id or body. |
| 404 | No such booking. |
| 409 | Somebody attached already (`already_attached`), or the booking is over. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| allow | [string]? | What the other may do beside the device's tools: `files`, `ports`, `adb`, `commands` and `egress` on its [lease channel](fleet-files-and-ports.md), and `screen` for [its screen](#get-apiv1bookingsidscreen). Nothing unless you say so. `adb` and `commands` are a shell on the device: with `adb` it also installs apps, and nobody is asked. Without them, installing an app still needs what it needs from you. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| secret | string | The secret. The hub keeps only its hash. |
| allow | [string] | What it allows. |
| status | string | The booking's status. |

### `POST /api/v1/bookings/:id/handover/revoke`

Ends the secret. When the other is attached, the booking ends too, and the device is free again.
Without a secret nothing changes.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The receipt. |
| 404 | No such booking. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Booking | The receipt. |

### `POST /api/v1/bookings/:id/close-run`

Here `:id` is a `runId`. Cancels every booking of the run and refuses new ones for it. Sending it
again is safe.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The run is closed. |
| 400 | A bad id. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| status | "closed" | Always `closed`. |
| matched | integer | How many bookings of the run the hub holds. |

### `GET /api/v1/bookings/active`

The token's bookings that have not ended, and without `runId` also the devices it holds without a
booking.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The bookings. |
| 400 | A query other than one `runId`. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| runId | string? | Only this run. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [object] | The bookings, by id. |
| items[].kind | "booking" | Always. |
| items[].requestId | string | The booking's id. |
| items[].runId | string\|null | Its run. |
| items[].status | string | As in a receipt. |
| items[].sessionId | string\|null | The device; `null` until the hub chose one. |
| items[].device | object\|null | What the device is; `null` until the booking has it. |
| items[].device.name | string | Its name. |
| items[].device.host | string | Its Mac's name. |
| items[].device.platform | string | Its platform. |
| items[].device.kind | string | Its kind. |
| items[].device.osVersion | string\|null | Its system version. |
| items[].device.model | string\|null | Its model. |
| items[].device.modelKey | string? | The model key measured by the Mac, when available. |
| items[].device.metro | Metro | The granted device's route, as in a receipt. |
| items[].expiresAt | integer\|null | As in a receipt. |
| items[].code | string\|null | As in a receipt. |
| items[].reason | string\|null | As in a receipt. |
| items[].release | object\|null | As in a receipt; `null` before the end. |
| items[].revision | string\|null | Its revision. |
| items[].grant | string\|null | As in a receipt. |
| items[].readyMs | integer\|null | As in a receipt. |
| items[].grantedMs | integer\|null | As in a receipt. |
| items[].firstFrameMs | integer\|null | As in a receipt. |
| items[].firstReplyMs | integer\|null | As in a receipt. |
| items[].bootReplyMs | integer\|null | As in a receipt. |
| items[].queuePosition | integer\|null | As in a receipt. |
| items[].priority | integer | As in a receipt. |
| items[].waitSeconds | integer? | As in a receipt. |
| items[].untilMyTurn | boolean? | As in a receipt. |
| items[].queueMs | integer\|null | As in a receipt. |
| items[].attachMs | integer\|null | As in a receipt. |
| items[].maxLeaseSeconds | integer | As in a receipt. |
| items[].leaseSeconds | integer\|null | As in a receipt. |
| items[].attachBy | integer\|null | As in a receipt. |
| items[].label | string\|null | As in a receipt. |
| items[].agentLabel | string? | As in a receipt. |
| items[].preloadBuildId | integer? | The owner's requested build, as in a receipt. |
| items[].meta | map? | As in a receipt. |
| items[].handover | "open"\|"attached"\|null | As in a receipt. |
| items[].browserScreen | boolean? | True when the dashboard can open this reserved emulator. |
| items[].serviceTier | object | As in a receipt. |
| items[].serviceTier.asked | object\|null | What the booking asked for. |
| items[].serviceTier.asked.name | string | The tier. |
| items[].serviceTier.asked.keep | [string] | Features left on. |
| items[].serviceTier.asked.except | [string]? | Features turned off as well. |
| items[].serviceTier.reported | string\|null | The tier the device runs with, as its Mac says. |
| items[].serviceTier.confirmed | object\|null | What a `boot_device` of this booking started it with, like `asked`; `null` until one did. |
| direct | [object] | The devices the token connected without a booking, oldest first. Empty with `runId`. |
| direct[].kind | "direct" | Tells it from a booking. |
| direct[].status | "attached" | Always. |
| direct[].agentLabel | string? | The name the connection's `tether-agent-label` header gave. |
| direct[].sessionId | string | The device. |
| direct[].device | object | What the device is. |
| direct[].device.name | string\|null | Its name. |
| direct[].device.host | string\|null | Its Mac's name. |
| direct[].device.platform | string\|null | Its platform. |
| direct[].device.model | string\|null | Its model. |
| direct[].startedAt | integer | Since when, in seconds since 1970. |
| direct[].expiresAt | integer\|null | When the hold ends, in seconds since 1970; `null` for one without an end. |

### `GET /api/account/bookings`

The bookings of your own device tokens that have not ended, and the devices those tokens hold without
one, for a signed-in browser. Whoever has no device token gets two empty lists, and so does a viewer.
What other people hold is not here, for an administrator either: they have
[every hold](#get-apiv1adminholds).

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The bookings. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [object] | The bookings, one token after the other, each token's by id. |
| items[].kind | "booking" | Always. |
| items[].requestId | string | The booking's id. |
| items[].token | object | The device token that made it. |
| items[].token.id | string | Its id, which `tokenId` takes. |
| items[].token.name | string | The name its owner gave it. |
| items[].runId | string\|null | Its run. |
| items[].status | string | As in a receipt. |
| items[].sessionId | string\|null | The device; `null` until the hub chose one. |
| items[].device | object\|null | What the device is; `null` until the booking has it. |
| items[].device.name | string | Its name. |
| items[].device.host | string | Its Mac's name. |
| items[].device.platform | string | Its platform. |
| items[].device.kind | string | Its kind. |
| items[].device.osVersion | string\|null | Its system version. |
| items[].device.model | string\|null | Its model. |
| items[].device.modelKey | string? | The model key measured by the Mac, when available. |
| items[].device.metro | Metro | The granted device's route, as in a receipt. |
| items[].expiresAt | integer\|null | As in a receipt. |
| items[].code | string\|null | As in a receipt. |
| items[].reason | string\|null | As in a receipt. |
| items[].release | object\|null | As in a receipt; `null` before the end. |
| items[].revision | string\|null | Its revision. |
| items[].grant | string\|null | As in a receipt. |
| items[].readyMs | integer\|null | As in a receipt. |
| items[].grantedMs | integer\|null | As in a receipt. |
| items[].firstFrameMs | integer\|null | As in a receipt. |
| items[].firstReplyMs | integer\|null | As in a receipt. |
| items[].bootReplyMs | integer\|null | As in a receipt. |
| items[].queuePosition | integer\|null | As in a receipt. |
| items[].priority | integer | As in a receipt. |
| items[].waitSeconds | integer? | As in a receipt. |
| items[].untilMyTurn | boolean? | As in a receipt. |
| items[].queueMs | integer\|null | As in a receipt. |
| items[].attachMs | integer\|null | As in a receipt. |
| items[].maxLeaseSeconds | integer | As in a receipt. |
| items[].leaseSeconds | integer\|null | As in a receipt. |
| items[].attachBy | integer\|null | As in a receipt. |
| items[].label | string\|null | As in a receipt. |
| items[].agentLabel | string? | As in a receipt. |
| items[].preloadBuildId | integer? | The owner's requested build, as in a receipt. |
| items[].meta | map? | As in a receipt. |
| items[].handover | "open"\|"attached"\|null | As in a receipt. |
| items[].serviceTier | object | As in a receipt. |
| items[].browserScreen | boolean? | True when the dashboard can open this reserved emulator. |
| items[].serviceTier.asked | object\|null | What the booking asked for. |
| items[].serviceTier.asked.name | string | The tier. |
| items[].serviceTier.asked.keep | [string] | Features left on. |
| items[].serviceTier.asked.except | [string]? | Features turned off as well. |
| items[].serviceTier.reported | string\|null | The tier the device runs with, as its Mac says. |
| items[].serviceTier.confirmed | object\|null | What a `boot_device` of this booking started it with, like `asked`; `null` until one did. |
| direct | [object] | The devices the tokens connected without a booking. |
| direct[].kind | "direct" | Tells it from a booking. |
| direct[].token | object | The device token that holds it, as above. |
| direct[].token.id | string | Its id. |
| direct[].token.name | string | Its name. |
| direct[].status | "attached" | Always. |
| direct[].agentLabel | string? | The name the connection's `tether-agent-label` header gave. |
| direct[].sessionId | string | The device. |
| direct[].device | object | What the device is. |
| direct[].device.name | string\|null | Its name. |
| direct[].device.host | string\|null | Its Mac's name. |
| direct[].device.platform | string\|null | Its platform. |
| direct[].device.model | string\|null | Its model. |
| direct[].startedAt | integer | Since when, in seconds since 1970. |
| direct[].expiresAt | integer\|null | When the hold ends, in seconds since 1970; `null` for one without an end. |

### `POST /api/account/bookings/:id`

Reserve a simulator or emulator for one of your own active device tokens. Use a fresh
[booking id](#bookings). Retrying the same request with that id returns its receipt.
The page can follow or cancel the request. Once accepted, run
`tether-fleet device connect phone --booking ID` with the selected token. It waits for the
device. Once the device is reserved, there are 15 seconds to attach.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The receipt. |
| 400 | Invalid id, description, duration or wait. |
| 403 | The hub's admission program refused the request. |
| 404 | No such active device token on your account. |
| 409 | This id has another request, the device is unavailable or no permitted model fits. |
| 503 | The admission program did not answer or the Mac is offline. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| tokenId | string | Your device token's public id. |
| platform | string | `ios` or `android`. |
| device | string? | Model name, model key or family, as in `match.device`. Required unless you give a saved device. |
| baseline | string? | Saved device name or `name@version`. Requires `create` and `allowDownload` to be false. |
| capabilities | string? | Required capabilities separated by commas. Grants no permissions. |
| require | string? | Traits and tags as in `match.require`. |
| imageTag | string? | Android system image tag, such as `google_apis`. |
| serviceTier | object? | Services required on the device. |
| serviceTier.name | "stock"\|"lean"\|"slim" | The service tier. |
| serviceTier.keep | [string]? | Features to keep enabled for lean or slim. |
| serviceTier.except | [string]? | Additional features to turn off for lean or slim. Omit when using `keep`. |
| retention | string? | `none` requires a disposable device and disables saving and sharing session content. |
| os | string? | A version or range as in `match.os`. |
| pool | string? | Name of a group of Macs. |
| label | string? | Up to 80 printable characters describing the work. |
| leaseSeconds | integer | How long to hold the device. |
| maxLeaseSeconds | integer? | Longest total time after renewal. Defaults to the requested duration. |
| waitSeconds | integer | How long to queue, or zero for an immediate answer. |
| create | boolean | Allow a Mac to make a disposable device if no free one fits. |
| allowDownload | boolean | Allow the Mac to install the requested system first. Requires `create` and an exact version. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Booking | The receipt. |

### `GET /api/account/bookings/:id`

A receipt for your own device token. You can still read the result after it leaves the active
list, until the hub forgets the receipt. This does not keep a terminal's place in the queue.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The receipt. |
| 400 | Missing token id. |
| 404 | No such active device token or no record of this booking. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| tokenId | string | Your device token's public id. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Booking | The receipt. |

### `GET /api/account/bookings/:id/:tokenId/screen`

Open the [device page](fleet-device-control.md#open-an-android-emulator-in-the-dashboard)
for a reservation made on this dashboard. The same-origin WebSocket uses the signed-in
member’s cookie and the public token id in the receipt. The hub attaches the booking once,
starts the emulator if needed and speaks [the screen protocol](#the-messages-of-a-screen-socket)
with JPEG pictures. Closing the connection ends the booking. No device token secret is sent to
the page. This route cannot open a handed-over booking or one with retention `none`.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 101 | The page has attached. Wait for the screen hello or an explanation of why startup failed. |
| 404 | No such booking for this member and device token. |
| 409 | The booking no longer offers this screen, or its selection changed. |
| 426 | Expected a WebSocket. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| sessionId | string | The reserved device’s session id. |
| revision | string | Its revision, immediately after `sessionId`. |

### `GET /api/account/booking-stats`

The last hour of booking outcomes and timings in memory for one of your own active device tokens.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Booking figures by device. |
| 400 | Missing token id. |
| 404 | No such active device token on your account. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| tokenId | string | Your device token's public id. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| minimumSamples | integer | Samples a percentile needs. |
| windowSeconds | integer | How far back the figures reach. |
| items | [object] | One entry per device and revision. |
| items[].sessionId | string | The device. |
| items[].revision | string | Its revision. |
| items[].attempts | integer | Bookings made. |
| items[].statuses | map | How many ended in each status. |
| items[].grants | map | How many the Mac answered in each way. |
| items[].grantPercent | integer\|null | How many of those answers were `ready`, from five. |
| items[].totalGrantedMs | integer\|null | Time devices were held, in all. |
| items[].grantedMs | Timing | Time a device was held. |
| items[].queueMs | Timing | Time in the queue. |
| items[].attachMs | Timing | Time to attach. |
| items[].readyMs | Timing | Time until the Mac was ready. |
| items[].firstReplyMs | Timing | Time to the first reply. |
| items[].bootReplyMs | Timing | Time to the first boot reply. |
| items[].firstFrameMs | Timing | Time to the first picture. |

### `POST /api/account/bookings/:id/renew`

[Renews](#post-apiv1bookingsidrenew) a booking of one of your own device tokens. A booking of anybody
else is answered as one that does not exist, to an administrator too.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The receipt. |
| 400 | A bad body, no time, or two of your tokens have a booking with this id and `tokenId` is missing. |
| 404 | None of your tokens has such a booking. |
| 409 | Not attached, shorter than now or above its longest. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| leaseSeconds | integer | The new total in seconds, at most the booking's `maxLeaseSeconds`. |
| tokenId | string? | The token that made the booking. Needed only when two of yours used the same id. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Booking | The receipt. |

### `POST /api/account/bookings/:id/cancel`

Lets a booking of one of your own device tokens go, as [its token could](#post-apiv1bookingsidcancel).
Send `{}` when there is nothing to say.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The receipt. |
| 400 | A bad body, or two of your tokens have a booking with this id and `tokenId` is missing. |
| 404 | None of your tokens has such a booking. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| tokenId | string? | The token that made the booking. Needed only when two of yours used the same id. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Booking | The receipt. |

### `POST /api/account/bookings/:id/handover`

Hand over your own booking before anyone attaches. This replaces any earlier
[booking secret](#post-apiv1bookingsidhandover) and grants no extra permissions.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The secret, shown once. |
| 400 | Missing token ID or invalid request. |
| 404 | None of your current tokens matches this token ID and booking. |
| 409 | Someone is attached or the booking has ended. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| tokenId | string | The ID of your device token that made the booking. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| secret | string | The one-time secret. |
| allow | [string] | Empty. |
| status | string | The booking's status. |

### `POST /api/account/bookings/:id/handover/revoke`

Revoke the handover for your own booking. This ends the booking immediately
if the recipient already connected.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The receipt. |
| 400 | Missing token ID or invalid request. |
| 404 | None of your current tokens matches this token ID and booking. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| tokenId | string | The ID of your device token that made the booking. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Booking | The receipt. |

### `POST /api/account/bookings/:id/close-run`

Select an active **booking** by its ID. After reviewing the run, send the
matching token ID and run ID. This [closes the run](#post-apiv1bookingsidclose-run)
for that token, including requests made during review.

If the hub requested cancellation but could not record the closure, it
returns 503. New bookings may still be accepted. If the booking has gone
from the page, use `tether-fleet bookings close-run <runId>` with the same
device token to finish closing the run.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The run is closed. |
| 400 | Missing token ID, bad run ID or invalid request. |
| 404 | None of your active bookings matches all three IDs. |
| 503 | The hub could not confirm that the run is closed to new bookings. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| tokenId | string | The ID of the token that made the booking. |
| confirmRunId | string | The run ID you reviewed. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| status | "closed" | The hub refuses new bookings for this run and token. |
| matched | integer | How many bookings of this run and token the hub holds. |

### `GET /api/v1/bookings/stats`

How the token's bookings went. Without a query, the bookings the hub holds in memory from the
last hour, for each device. With `since`, such as `90m`, `24h` or `7d` (up to `400d`), the
token's finished grants from the [usage history](fleet-operations.md#usage), which survives a
restart. Percentiles appear from five samples.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The figures. |
| 400 | `since` is not such a duration. |
| 401 | No device token, or a request with a cookie or an `origin` header. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| since | string? | How far back to read the history. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| minimumSamples | integer | Samples a percentile needs. |
| windowSeconds | integer | How far back the figures reach. |
| items | [object]? | Without `since`: one entry per device and revision. |
| items[].sessionId | string | The device. |
| items[].revision | string | Its revision. |
| items[].attempts | integer | Bookings made. |
| items[].statuses | map | How many ended in each status. |
| items[].grants | map | How many the Mac answered in each way. |
| items[].grantPercent | integer\|null | How many of those answers were `ready`, from five. |
| items[].totalGrantedMs | integer\|null | Time devices were held, in all. |
| items[].grantedMs | Timing | Time a device was held. |
| items[].queueMs | Timing | Time in the queue. |
| items[].attachMs | Timing | Time to attach. |
| items[].readyMs | Timing | Time until the Mac was ready. |
| items[].firstReplyMs | Timing | Time to the first reply. |
| items[].bootReplyMs | Timing | Time to the first boot reply. |
| items[].firstFrameMs | Timing | Time to the first picture. |
| since | integer? | With `since`: where the figures start, in seconds since 1970. |
| grants | integer? | With `since`: finished grants. |
| requests | integer? | Finished grants and requests that ended without a grant, counted once each. |
| noGrantOutcomes | map? | With `since`, how many ended without a grant for each outcome. |
| unattributedRefusals | integer? | Earlier or direct refusals without a booking ID, included in refusals only. |
| outcomes | map? | With `since`: how many ended in each way. |
| refusals | map? | With `since`: how many were refused, for each reason. |
| totalGrantedMs | integer? | With `since`: time devices were held, in all. |
| grantedMs | Percentiles? | With `since`: time a device was held. |
| queueMs | Percentiles? | With `since`: time in the queue. |
| attachMs | Percentiles? | With `since`: time to attach. |
| readyMs | Percentiles? | With `since`: time until the Mac was ready. |
| firstReplyMs | Percentiles? | From client attachment to the first forwarded command reply. |
| requestReplyMs | Percentiles? | With `since`, from queue entry to the first forwarded command reply. |
| requestSuccessMs | Percentiles? | From queue entry to the first verified successful command reply. |
| failedFirstReplies | integer? | Bookings where the first forwarded command reply reported failure. |
| unknownFirstReplies | integer? | First replies whose status was unknown, including older records. |
| cleanupMs | Percentiles? | From release or hold end to acknowledged cleanup or verified worker deletion on the original connection. |
| cleanupConfirmed | integer? | Bookings with acknowledged cleanup or verified deletion of the worker that held the device. |
| releaseObserved | integer? | Releases seen in inventory or a deletion notice without a verified cleanup for that booking. |
| cleanupPending | integer? | Bookings still awaiting confirmation at the last update. |
| cleanupUnconfirmed | integer? | Bookings whose release or deletion the hub could not confirm. |
| coldGrants | integer? | Ready grants from disposable workers whose devices were shut down at dispatch. |
| coldStarts | integer? | Cold grants with a confirmed successful boot reply, counted once per booking. |
| warmAvdHits | integer? | Ready grants from Android workers that had already started their virtual device. |
| warmContainerHits | integer? | Ready grants from Android workers that had already started their container. |
| warmX86simHits | integer? | Ready grants from iOS workers that had already started x86sim. |
| unknownWorkerStarts | integer? | Bookings without enough evidence of worker preparation, including older records and other hosts. |
| bootReplyMs | Percentiles? | With `since`: time to the first boot reply. |
| firstFrameMs | Percentiles? | With `since`: time to the first picture. |

## Operational history

What the hub keeps about its Macs and bookings, for whoever runs it
([running the hub](fleet-operations.md#operational-history-over-https)). An administrator reads it
from a signed-in browser, any other program with an operations token. An administrator token reads
the events and the usage. The `GET` routes change nothing; a hub that cannot read its history
answers `503`. Only a signed-in administrator can hand over another member's booking.

### `GET /api/operations/events`

The events `tether-hub logs` prints, oldest first. Without `after`, the latest ones; with it,
those since an earlier reply.

**Callers:** admin, operations token, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The events. |
| 400 | A query the hub does not know, a parameter twice, or `after` together with `since`. |
| 410 | The cursor belongs to another hub, or its events have expired. Read again without `after`. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| lines | integer? | How many, 1 to 512. |
| since | string? | Only events from this time on, in seconds since 1970, or from this long ago, such as `10m`, `2h` or `3d` (up to `400d`). |
| after | string? | The `cursor` of an earlier reply. |
| event | string? | Only events of this name, such as `booking.released`. |
| host | string? | Only events about this Mac, by name or id. |
| format | "json"\|"csv"\|"text"? | `json` (default), comma-separated values, or JSON with `text`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| entries | [map] | Each has `sequence`, `at` (seconds since 1970) and `event`, and what applies of `connection`, `mac`, `label`, `booking`, `device`, `actor`, `reason`, `number`, `repeated`, `pool`, `slot`, `baseline`, `counts`, `keys`, `added`, `removed` and `trigger`, as [the hub's guide](fleet-hub.md#recent-hub-events) says. |
| cursor | string | What `after` takes to read on. |
| truncated | boolean | Whether older events were left out. |
| more | boolean | Whether more events wait after this reply. |
| text | string? | With `format=text`: the events as `tether-hub logs` prints them. |

**Reply `200` (`text/csv`)**

### `GET /api/operations/events/stream`

The same events as server-sent events: first what the list with the same query holds, then every
event within about two seconds of when it happened. The `data` of an event is one entry of the
list. The events have no name of their own, so that a listener also hears of those a newer hub
adds.

The `id` of an event is the `cursor` after it. A listener that lost the connection sends it as
`last-event-id` and goes on there, also after the hub started again; `since` and `after` then count
for nothing. Every 15 seconds without an event comes a line with only a colon, with an `id` that
moves on past events the query left out.

At most 4 listeners per person, their tokens included, and 32 on the hub; one more gets `429`. A
listener that does not read for 30 seconds is disconnected, and nothing in the fleet ever waits for
one. The stream closes when the token or the session ends, and when its owner is no longer an
administrator.

**Callers:** admin, operations token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The events. |
| 400 | A query the hub does not know, a parameter twice, `after` together with `since`, or a `last-event-id` that is no cursor. |
| 410 | The cursor belongs to another hub, or its events have expired. Listen again without it. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| lines | integer? | How many of the latest to begin with, 1 to 512. |
| since | string? | Begin with the events from this time on, in seconds since 1970, or from this long ago, such as `10m`, `2h` or `3d` (up to `400d`). |
| after | string? | Begin after this `cursor` of an earlier reply. |
| event | string? | Only events of this name, such as `booking.released`. |
| host | string? | Only events about this Mac, by name or id. |
| format | "json"\|"text"? | `text` adds `text` to every event: the line `tether-hub logs` prints. |

**Reply `200` (`text/event-stream`)**

### `GET /api/operations/bookings`

Who holds a device and who waits for one, oldest first, at most 200 of each. `total` counts all
of them.

**Callers:** admin, operations token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The bookings now. |
| 400 | A query the hub does not know, or a parameter twice. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "json"\|"csv"\|"text"? | `json` (default), comma-separated values with a row for each booking, or JSON with `text`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| held | object | Bookings that hold a device. |
| held.total | integer | How many there are. |
| held.items | [object] | The oldest of them. |
| held.items[].booking | string | The booking's id. |
| held.items[].token | string\|null | The token's id. |
| held.items[].tokenName | string\|null | Its name. |
| held.items[].member | string\|null | The token owner's id. |
| held.items[].memberName | string\|null | Their name. |
| held.items[].run | string\|null | The run's id. |
| held.items[].mac | string | The Mac's id. |
| held.items[].macName | string\|null | Its name. |
| held.items[].device | string | The device's id on its Mac. |
| held.items[].model | string\|null | Its model. |
| held.items[].platform | string\|null | Its platform. |
| held.items[].label | string\|null | What the booking is for, in its owner's words. |
| held.items[].agentLabel | string? | The name its agent gave itself. |
| held.items[].meta | map? | The `meta` of the booking, when it has any. |
| held.items[].handover | "open"\|"attached"\|null | Whether it was handed over, and whether the other attached. |
| held.items[].status | string | As in a receipt. |
| held.items[].created | integer | When it was booked, in seconds since 1970. |
| held.items[].priority | integer | What the operator's program gave it; 0 without one. |
| held.items[].heldSeconds | integer | How long it has held the device. |
| held.items[].leftSeconds | integer\|null | How long it has left, once attached. |
| waiting | object | Bookings that wait in a queue. |
| waiting.total | integer | How many there are. |
| waiting.items | [object] | The oldest of them. |
| waiting.items[].booking | string | The booking's id. |
| waiting.items[].token | string\|null | The token's id. |
| waiting.items[].tokenName | string\|null | Its name. |
| waiting.items[].member | string\|null | The token owner's id. |
| waiting.items[].memberName | string\|null | Their name. |
| waiting.items[].run | string\|null | The run's id. |
| waiting.items[].mac | string\|null | The Mac's id; `null` for a booking that takes any of several devices. |
| waiting.items[].macName | string\|null | Its name. |
| waiting.items[].device | string\|null | The device's id on its Mac. |
| waiting.items[].model | string\|null | Its model. |
| waiting.items[].platform | string\|null | Its platform. |
| waiting.items[].label | string\|null | What the booking is for, in its owner's words. |
| waiting.items[].agentLabel | string? | The name its agent gave itself. |
| waiting.items[].meta | map? | The `meta` of the booking, when it has any. |
| waiting.items[].handover | "open"\|null | Whether its owner handed it over. |
| waiting.items[].status | string | `pending`, or `preparing` while a Mac makes its device. |
| waiting.items[].created | integer | When it was booked. |
| waiting.items[].code | string\|null | What it waits for: one of the [codes](#codes). |
| waiting.items[].priority | integer | What the operator's program gave it; 0 without one. |
| waiting.items[].position | integer\|null | Its place in the queue; 1 is next. |
| waiting.items[].waitingSeconds | integer | How long it has waited. |
| text | string? | With `format=text`: the bookings as `tether-hub status` prints them. |

**Reply `200` (`text/csv`)**

### `POST /api/operations/bookings/:id/handover`

Hands over somebody's booking for them, such as when its owner's program is gone. The secret is the
one the [owner's route](#post-apiv1bookingsidhandover) makes, and replaces an earlier one. It opens
no files and no ports: only the owner can allow that. The event history names the administrator's
part as `by-administrator`.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The secret, shown once. |
| 400 | No `tokenId`. |
| 404 | That token has no such booking. |
| 409 | Somebody attached already (`already_attached`), or the booking is over. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| tokenId | string | The `token` of the booking in [the list](#get-apioperationsbookings). |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| secret | string | The secret. |
| allow | [string] | Empty. |
| status | string | The booking's status. |

### `POST /api/operations/bookings/:id/handover/revoke`

Ends the secret of a booking, whoever made it, as [its owner can](#post-apiv1bookingsidhandoverrevoke).

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The receipt. |
| 400 | No `tokenId`. |
| 404 | That token has no such booking. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| tokenId | string | The `token` of the booking in the list. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | Booking | The receipt. |

### `GET /api/operations/attention`

What needs someone now: problems first, then warnings, at most 200 items. The list is made when you
ask, from the conditions behind the [alerts](fleet-alerts.md#alerts), and works without an
`alerts.json`. An item goes when its cause does; one about a single event also goes after a day
(`device.lost` after an hour). `pool.below-target` and `device.foreign` stay until the pool's
supervisor says that they are over.

`kind` is the name of an alert, or one of five that raise none: `mac.drained` (`count` bookings wait
on the paused Mac), `device.unavailable`, `alert.failed` (`label` is the destination's name) and
`host.refused`, [something a Mac does not trust](fleet-troubleshooting.md#what-a-host-refuses-to-trust)
(`reason` is `adb-server`, `folder-open` or `device-set`), and `simulator.sandbox-failed`, a
simulator that was not [in its sandbox](fleet-disposable-workers.md#simulators-in-a-sandbox) and is
not offered. The `reason` field explains the failure. A successful check clears the warning for
that pool target or for the individual worker that reported it. Both expire after a day.

**Callers:** admin, operations token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The list now. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| total | integer | How many items there are. |
| items | [object] | The first of them. |
| items[].kind | string | What it is about. |
| items[].severity | "problem"\|"warning" | Whether something does not work now, or needs a look. |
| items[].host_id | string\|null | The Mac's id; `null` when it is about the hub. |
| items[].label | string\|null | The Mac's name. |
| items[].device_id | string\|null | The device's id on its Mac. |
| items[].device | string\|null | Its name, for a device that is listed. |
| items[].file | string\|null | The settings file that was refused. |
| items[].pool | string\|null | The random id of the worker pool it is about. `host_id` is then the worker that said so. |
| items[].slot | integer\|null | The slot in that pool. |
| items[].baseline | string\|null | The baseline whose started devices are missing, or the `create` target whose open slots are, for `pool.below-target`; the target whose simulator failed for `simulator.sandbox-failed`. |
| items[].count | integer\|null | Bookings, GiB free, days left or missing devices, by `kind`. |
| items[].reason | string\|null | Why, as the Mac or the hub says it. |
| items[].since | integer\|null | Since when, in seconds since 1970; `null` when the hub does not know. |
| items[].action | object | What to do about it. |
| items[].action.kind | "guide"\|"resume" | Read a guide, or [let agents use the Mac again](#post-apihostshostresume). |
| items[].action.anchor | string? | The guide and its heading, as in `fleet-macs.md#adding-macs`. |
| now | integer | The hub's clock. |

### `GET /api/operations/usage`

What finished requests used, as `tether hub usage` counts it. Requests without a grant use
the pool and platform the caller named, if known. Earlier and direct refusals without a
booking ID are counted only in totals and token groups. The [timings](fleet-operations.md#usage) are in
milliseconds. Each stage counts only its own observations. A missing reply or frame contributes
no sample. The requested pool can be absent even when the Mac belongs to a pool.

**Callers:** admin, operations token, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The figures. |
| 400 | A query the hub does not know, or a parameter twice. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| since | string? | How far back, such as `90m`, `24h` or `7d` (default), up to `400d`. |
| by | "mac"\|"member"\|"token"\|"model"\|"pool"\|"platform"\|"outcome"? | What to group by; `mac` by default. |
| format | "json"\|"csv"\|"text"? | `json` (default), comma-separated values, or JSON with `text`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| since | integer | Where the figures start, in seconds since 1970. |
| by | "mac"\|"member"\|"token"\|"model"\|"pool"\|"platform"\|"outcome" | What the groups are. |
| minimumSamples | integer | Samples a percentile needs. |
| refusalReasons | map | How many requests were refused, for each reason. |
| unattributedRefusals | integer | Earlier or direct refusals without a booking ID, excluded from the request count. |
| total | object | Everything together. |
| total.key | string\|null | `null`. |
| total.requests | integer | Finished bookings and requests that ended without a grant, counted once each. |
| total.bookings | integer | Finished bookings that reserved a device. |
| total.device_ms | integer | Milliseconds devices were held. |
| total.refusals | integer | Refused bookings. |
| total.queue_ms | Percentiles | Time in the queue. |
| total.connect_ms | Percentiles | Time to ready, falling back to attach. |
| total.expired | integer | Queue waits, reservations or leases that expired. |
| total.missing_frames | integer | Finished bookings with no frame recorded. |
| total.attach_ms | Percentiles | From client attachment to opening the Mac connection. |
| total.ready_ms | Percentiles | From client attachment to ready. |
| total.boot_reply_ms | Percentiles | From the boot request to its reply. |
| total.first_reply_ms | Percentiles | From client attachment to the first forwarded command reply. |
| total.request_reply_ms | Percentiles | From queue entry to the first forwarded command reply. |
| total.request_success_ms | Percentiles | From queue entry to the first verified successful command reply. |
| total.failed_first_replies | integer | Bookings where the first forwarded command reply reported failure. |
| total.unknown_first_replies | integer | First replies whose status was unknown, including older records. |
| total.cleanup_ms | Percentiles | From release or hold end to acknowledged cleanup or verified worker deletion on the original connection. |
| total.cleanup_confirmed | integer | Bookings with acknowledged cleanup or verified deletion of the worker that held the device. |
| total.release_observed | integer | Releases seen in inventory or a deletion notice without a verified cleanup for that booking. |
| total.cleanup_pending | integer | Bookings still awaiting confirmation at the last update. |
| total.cleanup_unconfirmed | integer | Bookings whose release or deletion the hub could not confirm. |
| total.cold_grants | integer | Ready grants from disposable workers whose devices were shut down at dispatch. |
| total.cold_starts | integer | Cold grants with a confirmed successful boot reply, counted once per booking. |
| total.warm_avd_hits | integer | Ready grants from Android workers that had already started their virtual device. |
| total.warm_container_hits | integer | Ready grants from Android workers that had already started their container. |
| total.warm_x86sim_hits | integer | Ready grants from iOS workers that had already started x86sim. |
| total.unknown_worker_starts | integer | Bookings without enough evidence of worker preparation, including older records and other hosts. |
| total.idle | object | Retained retirement notices for the period. Unused workers have no booking or group. |
| total.idle.retirements | integer | Retirement notices, including unclassified ones. |
| total.idle.unclassified | integer | Notices without a verified claim or unused state. |
| total.idle.unused_ms | integer\|null | Total measured warm time of workers retired without a claim, or `null` when none was measured. |
| total.idle.duration_ms | Percentiles | Measured warm intervals for those unused workers. |
| total.first_frame_ms | Percentiles | From client attachment to the first published frame. |
| groups | [object] | One entry per group. |
| groups[].key | string\|null | The group value or `null` when unknown. |
| groups[].name | string\|null | The name the hub has for that id. |
| groups[].requests | integer | Finished bookings and requests that ended without a grant, counted once each. |
| groups[].bookings | integer | Finished bookings that reserved a device. |
| groups[].device_ms | integer | Milliseconds devices were held. |
| groups[].refusals | integer | Refused bookings. |
| groups[].queue_ms | Percentiles | Time in the queue. |
| groups[].connect_ms | Percentiles | Time to ready, falling back to attach. |
| groups[].expired | integer | Queue waits, reservations or leases that expired. |
| groups[].missing_frames | integer | Finished bookings with no frame recorded. |
| groups[].attach_ms | Percentiles | From client attachment to opening the Mac connection. |
| groups[].ready_ms | Percentiles | From client attachment to ready. |
| groups[].boot_reply_ms | Percentiles | From the boot request to its reply. |
| groups[].first_reply_ms | Percentiles | From client attachment to the first forwarded command reply. |
| groups[].request_reply_ms | Percentiles | From queue entry to the first forwarded command reply. |
| groups[].request_success_ms | Percentiles | From queue entry to the first verified successful command reply. |
| groups[].failed_first_replies | integer | Bookings where the first forwarded command reply reported failure. |
| groups[].unknown_first_replies | integer | First replies whose status was unknown, including older records. |
| groups[].cleanup_ms | Percentiles | From release or hold end to acknowledged cleanup or verified worker deletion on the original connection. |
| groups[].cleanup_confirmed | integer | Bookings with acknowledged cleanup or verified deletion of the worker that held the device. |
| groups[].release_observed | integer | Releases seen in inventory or a deletion notice without a verified cleanup for that booking. |
| groups[].cleanup_pending | integer | Bookings still awaiting confirmation at the last update. |
| groups[].cleanup_unconfirmed | integer | Bookings whose release or deletion the hub could not confirm. |
| groups[].cold_grants | integer | Ready grants from disposable workers whose devices were shut down at dispatch. |
| groups[].cold_starts | integer | Cold grants with a confirmed successful boot reply, counted once per booking. |
| groups[].warm_avd_hits | integer | Ready grants from Android workers that had already started their virtual device. |
| groups[].warm_container_hits | integer | Ready grants from Android workers that had already started their container. |
| groups[].warm_x86sim_hits | integer | Ready grants from iOS workers that had already started x86sim. |
| groups[].unknown_worker_starts | integer | Bookings without enough evidence of worker preparation, including older records and other hosts. |
| groups[].first_frame_ms | Percentiles | From client attachment to the first published frame. |
| text | string? | With `format=text`: the figures as `tether-hub usage` prints them. |

**Reply `200` (`text/csv`)**

## Hub administration

What an administrator does without the fleet page. `tether-fleet admin`
([from another computer](fleet-hub.md#from-another-computer)) calls these routes with an
administrator token, and `tether hub` offers the same on the hub's own computer.

An administrator token works only while the setting `admin-tokens` is on, and stops at once when it
expires or is revoked, or when its owner is no longer an administrator. It is taken over HTTPS or
from the hub's own computer; anywhere else the answer is `403`. A proxy in front of the hub has to
send one `X-Forwarded-Proto: https`. When a request carries a token, a
cookie beside it counts for nothing. The events have every use, by the token's id, with
equal reads joined for an hour. A signed-in
administrator uses the same routes with the cookie, and with an `origin` header where something
changes. Only [the hub's log](#get-apiv1adminlogs) is closed to them.

### `GET /api/v1/admin/status`

What `tether-hub status --json` prints, without the path of the database: the hub, its Macs, the
bookings, the storage. [What the hub is doing](fleet-operations.md#what-the-hub-is-doing) names the
fields.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The status now. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | map | The status; with `format=text` also `text`. |

### `GET /api/v1/admin/settings`

Every setting of the running hub with the value in force, what it takes, and whether the fleet page
may change it. A secret, a path or a program is only `set` or `not set`; its value, its length and its
parts are in no reply.

When the hub refuses the settings file as it is now, `fault` (string) says why, in the words of
`tether hub config check`. A file beside the settings that it refuses, such as `device-pools.json`, has
the reason in `refused` (string) of its row; what was in force before stays in force.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The settings. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | HubSettings | The settings. |

### `GET /api/v1/admin/holds`

Who holds a device and who waits for one, oldest first. Nothing in it is about the screen. Someone
who paired with a Mac directly is known to that Mac only and is not listed.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The holds now. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| holds | [object] | The holds and the requests that wait. |
| holds[].id | string | The hold's id, which a release takes. It stays the same until the hold ends. |
| holds[].kind | "booking"\|"token"\|"flow"\|"person" | A booking, a direct connection with a token, one that a run opened for a flow, or a person in the browser. |
| holds[].state | "held"\|"waiting"\|"ending" | Whether it has the device, waits for one, or is over while the Mac cleans up. |
| holds[].host | string\|null | The Mac's id; `null` for a request that takes a device on any of several. |
| holds[].host_name | string\|null | Its name. |
| holds[].device | string\|null | The device's id on its Mac. |
| holds[].device_name | string\|null | Its name. |
| holds[].holder | string\|null | The name of the token, or of the person. |
| holds[].token | string\|null | The token's id. |
| holds[].person | string\|null | The id of the person, or of the token's owner. |
| holds[].run | string\|null | The run the booking named. |
| holds[].booking | string\|null | The booking's id. |
| holds[].label | string\|null | What the booking is for, in its owner's words. |
| holds[].agent_label | string\|null | The name the agent of a booking or a direct connection gave itself. |
| holds[].since | integer | Since when, in seconds since 1970. |
| holds[].until | integer\|null | When it ends unless it is renewed. |
| text | string? | With `format=text`. |

### `POST /api/v1/admin/holds/release`

Ends holds and waiting requests, the way each ends otherwise: the Mac stops what runs and cleans
the device before anyone else gets it. The body names them in exactly one way: `holds`, `token`,
`run`, `host` or `all`. A waiting request that takes a device on any of several Macs has no Mac
yet, so `host` does not match it. The answer comes at once; read how each device came out with the
reply's `id`.

The holder hears that an administrator ended it, with the reason: a booking's
[receipt](#shape-booking) has the code `ended_by_operator` and `reason`. A person in the browser is
told that an administrator ended the session, without the reason.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 202 | The holds are being ended. `items` is empty when none matches. |
| 400 | Not one way to name the holds, an unknown field, or a reason that is too long. |
| 404 | The fleet has no such Mac, or a hold in `holds` is unknown or over. Nothing was released. |
| 409 | More than one hold matches and `yes` is missing. Nothing was released. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| holds | [string]? | The ids of holds. |
| token | string? | Everything held or waited for with this token, by its id. |
| run | string? | Everything of this run. |
| host | string? | Everything on this Mac, by its id or name. |
| all | boolean? | `true` for everything that is [listed](#get-apiv1adminholds). Someone who paired at the Mac itself is not. |
| yes | boolean? | `true` to end more than one. |
| reason | string? | Why, for the holders and the events, up to 200 characters. |

**Reply `202`**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | What `GET /api/v1/admin/releases/:id` takes. |
| settled | boolean | Whether every `result` is final. |
| items | [object] | The holds that are being ended, as [listed](#get-apiv1adminholds) when you asked. |
| items[].id | string | The hold's id, which a release takes. It stays the same until the hold ends. |
| items[].kind | "booking"\|"token"\|"flow"\|"person" | A booking, a direct connection with a token, one that a run opened for a flow, or a person in the browser. |
| items[].state | "held"\|"waiting"\|"ending" | Whether it has the device, waits for one, or is over while the Mac cleans up. |
| items[].host | string\|null | The Mac's id; `null` for a request that takes a device on any of several. |
| items[].host_name | string\|null | Its name. |
| items[].device | string\|null | The device's id on its Mac. |
| items[].device_name | string\|null | Its name. |
| items[].holder | string\|null | The name of the token, or of the person. |
| items[].token | string\|null | The token's id. |
| items[].person | string\|null | The id of the person, or of the token's owner. |
| items[].run | string\|null | The run the booking named. |
| items[].booking | string\|null | The booking's id. |
| items[].label | string\|null | What the booking is for, in its owner's words. |
| items[].agent_label | string\|null | The name the agent of a booking or a direct connection gave itself. |
| items[].since | integer | Since when, in seconds since 1970. |
| items[].until | integer\|null | When it ends unless it is renewed. |
| items[].result | "released"\|"cleaning"\|"unreachable"\|"refused" | What became of it. |
| items[].message | string\|null | With `refused`: why. |
| text | string? | With `format=text`. |

**Reply `409`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | How many match. |
| matches | [string] | A line for each of the first 20. |
| more | integer | How many more there are. |

### `GET /api/v1/admin/releases/:id`

How far a release is. `cleaning` means that the hold is over and the Mac has not yet said that the
device is clean; `released` that it has. `unreachable` means that the Mac is away: it keeps the
device closed by its own rules, and the hub cannot say when it is free. `refused` means that the
session was not ended. After a minute the hub stops waiting for a Mac, and `cleaning` stays. The
hub forgets a release after ten minutes and when it restarts.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The release. |
| 404 | The hub does not know this release, or no longer. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | What `GET /api/v1/admin/releases/:id` takes. |
| settled | boolean | Whether every `result` is final. |
| items | [object] | The holds that are being ended, as [listed](#get-apiv1adminholds) when you asked. |
| items[].id | string | The hold's id, which a release takes. It stays the same until the hold ends. |
| items[].kind | "booking"\|"token"\|"flow"\|"person" | A booking, a direct connection with a token, one that a run opened for a flow, or a person in the browser. |
| items[].state | "held"\|"waiting"\|"ending" | Whether it has the device, waits for one, or is over while the Mac cleans up. |
| items[].host | string\|null | The Mac's id; `null` for a request that takes a device on any of several. |
| items[].host_name | string\|null | Its name. |
| items[].device | string\|null | The device's id on its Mac. |
| items[].device_name | string\|null | Its name. |
| items[].holder | string\|null | The name of the token, or of the person. |
| items[].token | string\|null | The token's id. |
| items[].person | string\|null | The id of the person, or of the token's owner. |
| items[].run | string\|null | The run the booking named. |
| items[].booking | string\|null | The booking's id. |
| items[].label | string\|null | What the booking is for, in its owner's words. |
| items[].agent_label | string\|null | The name the agent of a booking or a direct connection gave itself. |
| items[].since | integer | Since when, in seconds since 1970. |
| items[].until | integer\|null | When it ends unless it is renewed. |
| items[].result | "released"\|"cleaning"\|"unreachable"\|"refused" | What became of it. |
| items[].message | string\|null | With `refused`: why. |
| text | string? | With `format=text`. |

### `GET /api/v1/admin/hosts`

The Macs, without their devices.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The Macs. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| hosts | [object] | One entry for each Mac. |
| hosts[].id | string | The Mac's id. |
| hosts[].name | string | Its name. |
| hosts[].connected | boolean | Whether it is connected. |
| hosts[].agent_draining | boolean | Whether it is paused for agents. |
| hosts[].agent_slots | integer\|null | How many devices agents hold, reserve or are giving back there; `null` while it is away. |
| hosts[].tether_version | string\|null | The Tether version on it, while connected. |
| hosts[].last_seen | integer\|null | When it was last connected, in seconds since 1970. |
| hosts[].level | string | Its load, such as `calm`; `unknown` without a recent report. |
| hosts[].free | integer\|null | Devices free now. |
| hosts[].total | integer\|null | Devices it lists. |
| hosts[].takes_updates | boolean\|null | Whether [the hub may update Tether there](fleet-operations.md#the-macs); `null` while it is away or when it is too old to say. |
| hosts[].newest_version | string\|null | The newest version it could install, once it has looked. |
| hosts[].updating | object\|null | The update that runs there now: `version`, the one it goes to, and `stage`, which is "checking", "copying", "waiting", "installing", "restarting" or "returning". |
| hosts[].update_failed | object\|null | Its last update, when that failed: the `version` it was to go to, the `stage` where it failed, `at` (when it ended, in seconds since 1970, or null), `down` (whether nothing could be started again), and why as a [`reason`](fleet-troubleshooting.md) and as a `message`. |
| hosts[].update_machine | string\|null | A random ID that all workers of one supervisor share: they are updated together. `null` for a Mac that serves its own devices. Only administrators see it. |
| hosts[].retires_at | integer\|null | When this Mac [leaves the list](fleet-operations.md#macs-that-stay-away) unless it comes back, in seconds since 1970. `null` while it is connected, while `host-retention` is off and while something would keep it. |
| hosts[].kept_because | string\|null | Why a Mac that was away for as long as `host-retention` allows is still listed: `paused`, `unconfirmed_hold` (it went away with a hold) or `in_use` (a booking names it). |
| text | string? | With `format=text`. |

### `POST /api/v1/admin/hosts/:host/drain`

Pauses the Mac for agents: nobody gets a new hold there, and those that run go on to their end.
A Mac has exactly one pool, so this also pauses its pool.
`:host` is the Mac's id or its name. It needs no body.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done. |
| 404 | The fleet has no such Mac. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| host | string | The Mac's id. |
| host_name | string | Its name. |
| draining | boolean | `true`: the Mac is paused. |
| text | string? | With `format=text`. |

### `POST /api/v1/admin/hosts/:host/resume`

Lets agents use the Mac again. `:host` is the Mac's id or its name. It needs no body.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done. |
| 404 | The fleet has no such Mac. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| host | string | The Mac's id. |
| host_name | string | Its name. |
| draining | boolean | `false`: the Mac is not paused. |
| text | string? | With `format=text`. |

### `GET /api/v1/admin/baselines`

The versions that disposable devices start from, with the Macs whose pool has them. Each worker of a
pool is a Mac of its own here, and any of them reaches the pool. A Mac that is away is not listed.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The versions. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [object] | The versions by name and number, at most 1,024. Different content under one name is a row of its own. |
| items[].name | string | The name. |
| items[].version | integer | The version. |
| items[].kind | "recipe"\|"image" | `recipe` makes a fresh device, `image` copies a saved one. |
| items[].platform | "ios"\|"android" | The platform. |
| items[].digest | string | The digest in its pin. |
| items[].stale | string? | Why it no longer fits its Mac: `runtime_missing`, `runtime_changed`, `tier_missing` or `too_old`. |
| items[].workers | integer | How many connected workers have a device made from it. |
| items[].hosts | [object] | The Macs that have it, at most 64. |
| items[].hosts[].host | string | The Mac's id. |
| items[].hosts[].host_name | string | Its name. |
| items[].hosts[].removes | boolean | Whether its workers file lets an administrator have a version removed (`remote_remove`). |
| text | string? | With `format=text`. |

### `POST /api/v1/admin/hosts/:host/baselines/remove`

Asks the pool of one Mac to remove a version. `:host` is the Mac's id or its name. Its workers file
has to say [`"remote_remove": true`](fleet-disposable-workers.md#remove-a-version-from-another-computer).
Without `apply` the Mac is not asked, and `result` says whether it would be. With it, the answer
comes from the supervisor there and can take 30 seconds. A Mac that is away, or is no disposable
worker, is answered with `409`, and one that is too busy to be asked with `503`.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | See `result`: it can also be that nothing was removed. |
| 400 | No `name@version`, or an unknown field. |
| 404 | The fleet has no such Mac. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| baseline | string | The version, such as `shop@1`. |
| apply | boolean? | `true` to ask the Mac now. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| host | string | The Mac's id. |
| host_name | string | Its name. |
| baseline | string | The version you named. |
| result | string | `removed`; `removable`: without `apply`, the pool takes such requests; `in_use`: a device, a preparation or a workers file uses it; `not_allowed`: the workers file does not say `remote_remove`; `no_such_version`; `pending`: no answer yet, and it can still be removed within ten minutes; `failed`. |
| text | string? | With `format=text`. |

### `GET /api/v1/admin/pools`

The pool of each Mac: what waits there and what is free. A Mac that keeps devices ready also has
`warm`, with `ready`, `preparing` and `target`.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The pools. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| pools | [object] | One entry for each Mac. |
| pools[].host | string | The Mac's id. |
| pools[].host_name | string | Its name. |
| pools[].connected | boolean | Whether it is connected. |
| pools[].draining | boolean | Whether it is paused for agents. |
| pools[].queue | object | The requests that wait. |
| pools[].queue.waiting | integer | How many. |
| pools[].queue.oldest_seconds | integer\|null | How long the oldest has waited. |
| pools[].mode | string? | While connected: `shared`, `agents_only` or `single_use`. |
| pools[].agents | boolean? | While connected: whether the Mac allows agents. |
| pools[].free | integer? | While connected: devices free now. |
| pools[].total | integer? | While connected: devices it lists. |
| text | string? | With `format=text`. |

### `GET /api/v1/admin/devices`

Every device the hub knows, with its tags from its Mac and [from the hub](fleet-macs.md#tags-from-the-hub).

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The devices, Mac by Mac. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| devices | [object] | One entry for each device. |
| devices[].host | string | The Mac's id. |
| devices[].host_name | string | Its name. |
| devices[].device | string | The device's id on its Mac. |
| devices[].session | string | Its id in the device API, the `sessionId` there. |
| devices[].name | string\|null | Its name; `null` while the hub knows only its id. |
| devices[].kind | string\|null | `simulator`, `emulator` or `physical`. |
| devices[].platform | string\|null | `iOS`, `Android` and so on. |
| devices[].state | "listed"\|"away"\|"unseen" | `listed` by its Mac now; `away` when it or its Mac left less than a day ago; `unseen` when the hub knows only the tags it was given. |
| devices[].mac_tags | [string]\|null | The tags from its Mac; `null` with `unseen`. |
| devices[].hub_tags | [string] | The tags from the hub. |
| devices[].applies | boolean | `false` when another device has this id now, so that the hub's tags do not count. |
| text | string? | With `format=text`. |

### `GET /api/v1/admin/devices/:device/tags`

One device's tags. `:device` is its `session`, or `<mac>/<device>` with the id or name of each and
the slash as `%2F`; the device's id or name alone will do while only one device has it. When several
have it the answer is `409`, with a line for each of the first 20 in `matches`.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The tags. |
| 404 | The hub knows no such device. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| host | string | The Mac's id. |
| host_name | string | Its name. |
| device | string | The device's id on its Mac. |
| session | string | Its id in the device API, the `sessionId` there. |
| name | string\|null | Its name; `null` while the hub knows only its id. |
| kind | string\|null | `simulator`, `emulator` or `physical`. |
| platform | string\|null | `iOS`, `Android` and so on. |
| state | "listed"\|"away"\|"unseen" | `listed` by its Mac now; `away` when it or its Mac left less than a day ago; `unseen` when the hub knows only the tags it was given. |
| mac_tags | [string]\|null | The tags from its Mac; `null` with `unseen`. |
| hub_tags | [string] | The tags from the hub. |
| applies | boolean | `false` when another device has this id now, so that the hub's tags do not count. |
| text | string? | With `format=text`. |

### `PUT /api/v1/admin/devices/:device/tags`

Gives the device exactly these tags from the hub, in place of those it had from there. An empty list
takes them off. The tags of its Mac stay. Holds go on; a booking that waits is decided by the new
tags at once, and may end with `requirements` or `pool_refused`.

A device the hub has not seen is named `<mac>/<device id>`, and the tags count once its Mac lists it.
The answer is `409` for a single-use device, for a name that several devices have, and when 256
devices of the Mac have tags from the hub.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done. |
| 400 | No list, an unknown field, a word that is no tag, one tag twice, or more than 16. |
| 404 | The hub knows no such device or Mac. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| tags | [string] | Up to 16 tags: a lowercase letter or digit, then letters, digits, dots, underscores or hyphens, 32 characters at most. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| host | string | The Mac's id. |
| host_name | string | Its name. |
| device | string | The device's id on its Mac. |
| session | string | Its id in the device API, the `sessionId` there. |
| name | string\|null | Its name; `null` while the hub knows only its id. |
| kind | string\|null | `simulator`, `emulator` or `physical`. |
| platform | string\|null | `iOS`, `Android` and so on. |
| state | "listed"\|"away"\|"unseen" | `listed` by its Mac now; `away` when it or its Mac left less than a day ago; `unseen` when the hub knows only the tags it was given. |
| mac_tags | [string]\|null | The tags from its Mac; `null` with `unseen`. |
| hub_tags | [string] | The tags from the hub. |
| applies | boolean | `false` when another device has this id now, so that the hub's tags do not count. |
| text | string? | With `format=text`. |

### `GET /api/v1/admin/tokens`

Every token of the workspace. A token itself is never shown. The token of a Mac that was added with
`tether-hub host add` belongs to nobody and is not listed.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The tokens. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| tokens | [object] | The tokens. |
| tokens[].id | string | The token's id, which a revocation takes. |
| tokens[].label | string | The name its owner gave it. |
| tokens[].kind | string | `administrator`, `mac`, `operations`, `devices`, `builds` or `read`. |
| tokens[].person | string | Its owner's id. |
| tokens[].person_name | string | Its owner's name. |
| tokens[].host | string\|null | For a Mac's token, the Mac's id. |
| tokens[].created | integer\|null | When it was made, in seconds since 1970; `null` for a token from an old hub. |
| tokens[].last_used | integer\|null | When it was used last, or `null` when the hub has seen no use. |
| tokens[].expires | integer\|null | When it stops working, or `null` for never. |
| text | string? | With `format=text`. |

### `POST /api/v1/admin/tokens`

Makes an administrator token for the signed-in administrator. A token cannot make another. While
the setting `admin-tokens` is off the answer is `409`.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The token. It is in this reply and is never shown again. |
| 400 | No name, or a lifetime that is not 1 to 90 days. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| name | string | What to call it. |
| days | integer | How long it works, 1 to 90. |
| person | string? | Your own id. Only the hub's own computer can name someone else. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | The token's id. |
| token | string | The token. |
| person | string | Whose it is. |
| expires | integer | When it stops working, in seconds since 1970. |
| text | string? | With `format=text`. |

### `POST /api/v1/admin/tokens/revoke`

Revokes tokens and ends what they hold and their connections. The body names them in exactly one
way: `tokens`, `unused_for` or `person`. The token of a Mac goes only by its id, and only for a
signed-in administrator, because the Mac leaves the fleet with it.

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Revoked. `revoked` is empty when none matches. |
| 400 | Not one way to name the tokens, or an unknown field. |
| 403 | An administrator token named the token of a Mac. Nothing was revoked. |
| 404 | A token is unknown, or nobody has the id in `person`. Nothing was revoked. |
| 409 | More than one token matches and `yes` is missing. Nothing was revoked. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| tokens | [string]? | The ids of tokens. |
| unused_for | string? | Every token without a use for this long, such as `90d`. |
| person | string? | Every token of this person, by their id. |
| yes | boolean? | `true` to revoke more than one. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| revoked | [object] | The tokens that no longer work. |
| revoked[].id | string | The token's id, which a revocation takes. |
| revoked[].label | string | The name its owner gave it. |
| revoked[].kind | string | `administrator`, `mac`, `operations`, `devices`, `builds` or `read`. |
| revoked[].person | string | Its owner's id. |
| revoked[].person_name | string | Its owner's name. |
| revoked[].host | string\|null | For a Mac's token, the Mac's id. |
| text | string? | With `format=text`. |

**Reply `409`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | How many match. |
| matches | [string] | A line for each of the first 20. |
| more | integer | How many more there are. |

### `GET /api/v1/admin/events/stream`

[The stream of events](#get-apioperationseventsstream) for an administrator token, with the same
query, places and limits. `tether-fleet admin events --follow` reads it. The list itself is
[`GET /api/operations/events`](#get-apioperationsevents).

**Callers:** admin, administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The events. |
| 400 | A query the hub does not know, a parameter twice, `after` together with `since`, or a `last-event-id` that is no cursor. |
| 410 | The cursor belongs to another hub, or its events have expired. Listen again without it. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| lines | integer? | How many of the latest to begin with, 1 to 512. |
| since | string? | Begin with the events from this time on, in seconds since 1970, or from this long ago, such as `10m`, `2h` or `3d` (up to `400d`). |
| after | string? | Begin after this `cursor` of an earlier reply. |
| event | string? | Only events of this name, such as `booking.released`. |
| host | string? | Only events about this Mac, by name or id. |
| format | "json"\|"text"? | `text` adds `text` to every event: the line `tether-hub logs` prints. |

**Reply `200` (`text/event-stream`)**

### `GET /api/v1/admin/logs`

The newest lines of the hub's own log, oldest first, for an administrator token. The hub keeps the
last 1,000 since it started, of the levels its [`log-level`](fleet-hub.md#how-much-the-hub-logs)
lets through. A line that may name an address, a file or a person never leaves the hub's computer:
it is not shortened but left out, and `keptHere` counts it.

**Callers:** administrator token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The lines. |
| 400 | A query the hub does not know, or a parameter twice. |
| 403 | Asked with the cookie of the fleet page, whoever is signed in there. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| since | string? | Only lines from this time on, in seconds since 1970, or from this long ago, such as `10m`, `2h` or `3d`. |
| level | "error"\|"warn"\|"info"\|"debug"? | Only lines of this level and the graver ones; all of them by default. |
| limit | integer? | How many, 1 to 1000; 100 by default. |
| format | "json"\|"text"? | `text` adds `text`: the lines as `tether-fleet admin logs` prints them. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| lines | [object] | The lines. |
| lines[].at | integer | When it was written, in seconds since 1970. |
| lines[].level | "error"\|"warn"\|"info"\|"debug" | Its level. |
| lines[].text | string | What it says. |
| earlier | integer | How many more lines fit the query before these. |
| keptHere | integer | How many lines fit it that are only in the hub's own log. |
| text | string? | With `format=text`. |

## Hub administration on the fleet page

What an administrator does on the fleet page that otherwise takes the hub's own computer. Every route
here takes the cookie of an administrator, and every one that changes something also the hub's own
`origin`. An administrator token is refused with `403`: whoever finds one must not widen what it
reaches. [The hub's guide](fleet-hub.md#from-the-fleet-page) says what of the hub cannot be changed
from a page at all, and [`GET /api/v1/admin/settings`](#get-apiv1adminsettings) lists it in
`at_the_hub`.

- **A change is made to what was read.** The reply that shows something has its `version`, and the
  change sends it back. When somebody else changed it in between, on the page or on the hub's
  computer, the answer is `409` with `changed_meanwhile`, nothing is saved, and `current` holds what
  is there now, to look at before the change is made again. A version is good until the hub restarts.
- **The command does the same.** A change here goes through the same checks, writes the same file and
  has the same effect at once as the command on the hub's computer. A refused change leaves the file
  as it was.
- **Secrets go in and never come out.** The address and the secret of an alert destination, and the
  values of launch defaults, are in no reply and in no event.
- **It can be turned off.** With the [setting](fleet-configuration.md#the-hub)
  `web-administration` set to `off`, every route here that changes something answers `403` with
  `web_administration_off`. Reading goes on.
- **Who asks is checked three times**: when the request arrives, after its body, and right before the
  change. An administrator who lost the role in between changes nothing.
- **It is written down.** Each change has the event `admin.changed` with who made it, what kind of
  change it was and the names it was about, never a value.

Every route here also takes `format=text`, which adds `text`: the reply as the commands print it.

### `PATCH /api/v1/admin/settings`

Changes settings of the hub, all that `set` names or none. A running hub applies them at once. Only
settings whose `editable` is `true` can be changed. `admin-tokens`, `cli-logins` and
`web-administration` can be turned off here and on again only on the hub's computer, so turning one off
needs `yes`.

With `dry_run` nothing is saved and the answer has `dry_run` (`true`), `version` and `changes`, a list
with `key`, `from` and `to` for each setting that would change; `from` and `to` are the text in the
file, or `null` where the file leaves the setting out. Otherwise the answer is the settings as they are
now, like [the reply of `GET`](#get-apiv1adminsettings).

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Changed, or with `dry_run` what would change. |
| 400 | No such setting, a value it does not take, or values that do not go together. |
| 403 | The setting is changed on the hub's own computer only (`local_only`). |
| 409 | Somebody changed the settings (`changed_meanwhile`), the setting applies only after a restart or was given to the hub as a variable or an option (`local_only`), or `yes` is missing (`confirmation_needed`). |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | The `version` of the reply the change is made to. |
| set | map | The new value for each setting by its `key`, as text or a whole number; `null` takes it out of the file, so that its default applies. |
| dry_run | boolean? | `true` to be told what would change. |
| yes | boolean? | `true` to turn off what cannot be turned on again here. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | map | The settings, or the changes. |

**Reply `400`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | Why nothing was saved. |
| key | string? | The setting it is about. |

**Reply `403`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | Why nothing was saved. |
| key | string | The setting it is about. |

**Reply `409`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | Why nothing was saved. |
| key | string? | The setting it is about. |
| current | HubSettings? | With `changed_meanwhile`: what is there now. |
| matches | [string]? | With `confirmation_needed`: what is lost, at most 20 lines. |
| more | integer? | How many more lines there are. |

### `POST /api/v1/admin/hosts`

Adds a Mac, as `tether hub host add` does, and answers with a command and a token, either of which
joins it. Both are shown only this once. Whoever has it can offer the fleet a computer, which is why the name is sent twice.
An administrator adds at most ten Macs in an hour.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Added. |
| 400 | A field is missing, or the name has no letter or digit. |
| 409 | `confirm` is not the name (`confirmation_needed`), or the fleet has a Mac of that name. |
| 429 | Ten Macs were added within the hour. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| name | string? | The name of the Mac. |
| confirm | string? | The same name again. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| host | object | The Mac. |
| host.id | string | Its id, made from the name. |
| host.name | string | Its name. |
| token | string | The token it joins with, shown only here. |
| command | string | The command that joins it to this hub, which reads the token from a file. |
| grants | string | What the token lets its holder do, in a sentence. |
| join | object | A link to use instead of the token. |
| join.command | string | The command that joins the Mac with the link, shown only here. |
| join.linux_command | string | The same for a Linux machine, or for WSL 2 on a Windows PC. |
| join.expires_in | integer | How many seconds the link works: 3600. It works once, and ends `token`. |

### `POST /api/v1/admin/hosts/update`

Updates Tether on Macs, one after the other, as `tether hub host update` does. Only released versions
up to the hub's own can be installed, and only on a Mac whose settings allow it. The hub goes on when
the page is closed, stops at the first Mac that fails, and stops before the next one when the
administrator loses the role. One update runs at a time.

With `dry_run` no Mac is asked for anything. The `result` of each is then `update`, or what it comes to
without one, and `runs` is the version it has.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | With `dry_run`: what would happen. |
| 202 | Begun. |
| 400 | Not one way to name the Macs, no released version, or one newer than the hub. |
| 404 | The fleet has no such Mac. Nothing was begun. |
| 409 | An update runs already; `id` is its id. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| hosts | [string]? | The Macs, by id or name. |
| all | boolean? | `true` for every Mac, in place of `hosts`. |
| version | string? | The version; the hub's own by default. |
| now | boolean? | `true` not to wait until agents are done with the devices. |
| dry_run | boolean? | `true` to be told what would happen. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| dry_run | boolean | `true`. |
| version | string | The version. |
| hosts | [object] | The Macs. |
| hosts[].id | string | The Mac's id. |
| hosts[].name | string | Its name. |
| hosts[].result | "update"\|"current"\|"newer"\|"skipped" | `update` when it would be asked. |
| hosts[].runs | string\|null | The version it runs; `null` when it is not connected. |
| hosts[].reason | string? | With `skipped`: why, in a word. |
| hosts[].message | string? | The same in a sentence. |

**Reply `202`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | HostUpdate | The update as it begins. |

**Reply `409`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | Why nothing was saved. |
| id | string | The update that runs. |

### `GET /api/v1/admin/hosts/updates/:id`

How far an update is. `latest` in place of the id is the one asked for last. The hub remembers the last
eight until it restarts. A Mac that was at it then goes on by itself, and
[the list of Macs](#get-apiv1adminhosts) says which version each runs.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The update. |
| 404 | The hub does not know it, or not any more. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | HostUpdate | The update. |

### `GET /api/v1/admin/invites`

The invitations of a hub without accounts, without their links. A hub with accounts, which is every hub
somebody can sign in to as an administrator, invites people by email address
[in the account settings](#post-apiaccount-action-invite). What is listed here is from before its
accounts and lets nobody in, so it can be removed.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The invitations. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| invites | [object] | The invitations. |
| invites[].id | string | Its id. |
| invites[].name | string | Its name. |
| invites[].created | integer | When it was made, in seconds since 1970. |
| accounts | boolean | Whether the hub has accounts. |
| text | string? | With `format=text`. |

### `POST /api/v1/admin/invites`

Makes such an invitation. The hub refuses it as soon as it has accounts, here and with
`tether hub invite add`, so an administrator on the page gets `409`.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 400 | The name is missing. |
| 409 | The hub has accounts. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| name | string? | A name for the invitation. |

### `DELETE /api/v1/admin/invites/:name`

Removes an invitation by its name or id. Takes no body.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Removed. |
| 404 | There is no such invitation. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| removed | object | The invitation. |
| removed.id | string | Its id. |
| removed.name | string | Its name. |

### `GET /api/v1/admin/alerts`

Where the hub sends [alerts](fleet-alerts.md) and how each destination fares. Neither an address nor a
secret is in the reply. When the hub refuses `alerts.json` as it is now, `refused` (string) says why,
and the destinations are the ones it goes on with.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The destinations. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | AlertDestinations | The destinations. |

### `PUT /api/v1/admin/alerts/:name`

Adds a destination or changes the one of that name. `type` and `events` are sent every time. `url` and
`secret` stay as they are when they are left out; a new destination and another `type` need a `url`. The
hub looks the address up and refuses one that is not public, and looks again at each delivery.

A destination in your own network has `"private": true` in `alerts.json`. That is written on the hub's
computer only, and such a destination gets no other address here. A secret that is in a file of its own
is changed in that file.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Saved. |
| 400 | A field is missing, an alert has no such name, or the hub finds no public address for `url`. |
| 409 | Somebody changed the destinations (`changed_meanwhile`), or this change is for the hub's computer (`local_only`). |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | The `version` of the reply the change is made to. |
| type | "slack"\|"webhook" | What kind of destination it is. |
| url | string? | Its `https://` address. |
| secret | string\|null? | What a webhook is signed with; `null` takes it away. |
| events | [string] | The alerts it gets, or `*` for all of them. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | AlertDestinations | The destinations as they are now. |

**Reply `409`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | Why nothing was saved. |
| current | AlertDestinations? | With `changed_meanwhile`: what is there now. |

### `DELETE /api/v1/admin/alerts/:name`

Takes a destination away.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Taken away. |
| 400 | `version` is missing. |
| 404 | There is no destination of that name. |
| 409 | Somebody changed the destinations. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | The `version` of the reply the change is made to. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | AlertDestinations | The destinations as they are now. |

**Reply `409`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | Why nothing was saved. |
| current | AlertDestinations? | With `changed_meanwhile`: what is there now. |

### `POST /api/v1/admin/alerts/:name/test`

Sends a test alert now, as `tether hub alerts test` does. It answers `200` also when the destination did
not take it. Takes no body. An administrator sends at most ten in ten minutes.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Tried. |
| 404 | There is no destination of that name. |
| 429 | Ten were sent within ten minutes. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| name | string | The destination. |
| delivered | boolean | Whether it took the alert. |
| result | "delivered"\|"rejected"\|"no-answer"\|"private-address" | What came of it. |
| message | string | The same in a sentence. |

### `GET /api/v1/admin/launch-defaults`

The apps that get [launch defaults](fleet-configuration.md#launch-defaults), with the names of what they
get. No reply has a value. When the hub refuses `launch-defaults.json` as it is now, `refused` (string)
says why, and the apps are the ones it goes on with.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The apps. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | LaunchDefaults | The apps. |

### `PUT /api/v1/admin/launch-defaults/:app`

Sets launch arguments and variables of one app, named by its bundle or package id. The next launch gets
them. A name that is left out stays as it is; `null` takes it away. The limits and the names that are
refused are those of the file.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Saved. |
| 400 | No name was sent, or a name or value the file does not take. |
| 409 | Somebody changed the defaults (`changed_meanwhile`), or the hub reads the variable from its own environment (`local_only`). |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | The `version` of the reply the change is made to. |
| arguments | map? | Launch arguments by name: text, a number, `true` or `false`, or `null`. |
| variables | map? | Variables by name: text, or `null`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | LaunchDefaults | The apps as they are now. |

**Reply `409`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | Why nothing was saved. |
| current | LaunchDefaults? | With `changed_meanwhile`: what is there now. |

### `DELETE /api/v1/admin/launch-defaults/:app`

Takes everything away that launches of this app get.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Taken away. |
| 400 | `version` is missing. |
| 404 | The app has no launch defaults. |
| 409 | Somebody changed the defaults. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | The `version` of the reply the change is made to. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | LaunchDefaults | The apps as they are now. |

**Reply `409`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | Why nothing was saved. |
| current | LaunchDefaults? | With `changed_meanwhile`: what is there now. |

### `GET /api/v1/admin/device-pools`

Which device tokens reach which Macs: the [device pools](fleet-device-control.md#restrict-device-control-by-pool) as they
are in `device-pools.json`, with the names that go with the ids. When the hub refuses the file as it is
now, `pools` is `null` and `refused` (string) says why; the rules it had stay in force.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The pools. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | DevicePools | The pools. |

### `PUT /api/v1/admin/device-pools`

Replaces the rules, all of them at once. They count from the next claim on, and there is no moment
without rules. Whoever holds a device keeps it for as long as it was granted; a renewal beyond the new
longest hold is refused, and a booking that waits is decided by the new rules. A hub without
`device-pools.json` gets one, after which a token reaches only what a row gives it. The file itself is
taken away on the hub's computer only: an empty list closes every Mac to every token.

With `dry_run` nothing is saved. The answer then has `dry_run` (`true`), `version`, `changes`, `problems`
(what of the new rules would have no effect), `losses` (a sentence for each thing somebody loses) and
`needs_yes` (whether there are any). Each of `changes` is about one Mac:

- `mac` (the id in the rules, or `null`), `host` (its id in the fleet) and `name`;
- `gained` and `lost`: up to 20 tokens with `id`, `name` and `person`, and how many there are in
  `gained_count` and `lost_count`;
- `alone_before`: the token that had the Mac to itself and will share it, or `null`;
- `mode`: `from` and `to` in the rules, and `now`, what the Mac itself says it runs as;
- `settings`: which other fields of its row change, and `names_changed`, whether its pool names do;
- `people`: what the change means for people who use the Mac from the fleet page, or `null`.

Otherwise the answer is the pools as they are now, like [the reply of `GET`](#get-apiv1admindevice-pools).

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Saved, or with `dry_run` what would change. |
| 400 | The rules are not what the file takes. |
| 409 | Somebody changed the rules (`changed_meanwhile`), somebody loses something and `yes` is missing (`confirmation_needed`), or the hub refuses the file as it is now (`local_only`). |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | The `version` of the reply the change is made to. |
| pools | [map] | The rows, with the fields [the file](fleet-configuration.md#device-pools) has. |
| names | map? | Names for groups of Macs, as in the file. |
| dry_run | boolean? | `true` to be told what would change. |
| yes | boolean? | `true` to take something from somebody. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | map | The pools, or the changes. |

**Reply `409`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | Why nothing was saved. |
| current | DevicePools? | With `changed_meanwhile`: what is there now. |
| matches | [string]? | With `confirmation_needed`: what is lost, at most 20 lines. |
| more | integer? | How many more lines there are. |

### `GET /api/v1/admin/sign-in-links`

Who signs in through the [sign-in proxy](fleet-people.md#people-who-sign-in-through-a-company-sign-in-proxy), as
`tether hub sign-in-proxy list` prints it.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The links. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | SignInLinks | The links. |

### `POST /api/v1/admin/sign-in-links`

Links the identity `subject` of the sign-in proxy to the account of `email`, as
`tether hub sign-in-proxy link` does. Whoever signs in there with that identity gets into the account
without its password, so give it to the right person. Your own account you link
[with your password](#post-apiaccountsign-in-proxy).

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Linked. |
| 400 | There is no such account, or the identity cannot be linked to it. |
| 409 | Somebody changed the links (`changed_meanwhile`), the hub has no sign-in proxy that works (`local_only`), it is your own account, or it is the last administrator who signs in without the proxy. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | The `version` of the reply the change is made to. |
| email | string | The address of the account. |
| subject | string | Who the person is to the sign-in proxy: the `sub` of its token. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | SignInLinks | The links as they are now. |

**Reply `409`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | Why nothing was saved. |
| current | SignInLinks? | With `changed_meanwhile`: what is there now. |

### `DELETE /api/v1/admin/sign-in-links`

Takes the linked sign-ins of an account away and ends its sessions from the proxy. The account and its
password stay. Someone whose account the proxy made has no password; they need a
[reset](#post-apiaccount-action-reset) to get in again.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Taken away. |
| 400 | A field is missing, or there is no such account. |
| 409 | Somebody changed the links, or it is your own account. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | The `version` of the reply the change is made to. |
| email | string | The address of the account. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| . | SignInLinks | The links as they are now. |

**Reply `409`**

| Field | Type | Meaning |
| --- | --- | --- |
| error | string | Why nothing was saved. |
| current | SignInLinks? | With `changed_meanwhile`: what is there now. |

### `GET /api/v1/admin/access`

The hub's address and certificate, for whoever wonders why a browser complains. Nothing here names a
file, a key or the DNS provider, and all of it is changed on the hub's own computer.

`certificate` is about a certificate that `tether hub access` set up: `origin`, `names` (what it is for),
`issued` (the last renewal that worked) and `expires` in seconds since 1970, `renewal` (`automatic`,
`by_hand` or `paused`), `renew_soon` (`true` when it is due; if that stays so, renewals fail) and
`problem`, a sentence or `null`. When the record cannot be read there is only `problem`. `served` is the
certificate the hub answers with: `expires` and `problem`. `tunnel` has `state`, `since` and `connected`.

**Callers:** admin.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The address. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| format | "text"? | Adds `text`: the reply as the commands print it. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| origin | string\|null | The address people open. |
| https | boolean | Whether the hub itself answers over HTTPS; otherwise something in front of it may. |
| certificate | map\|null | The certificate the hub keeps; `null` without one. |
| served | map\|null | The certificate in use; `null` when the hub does not answer over HTTPS itself. |
| tunnel | map\|null | The tunnel; `null` when it is off. |
| text | string? | With `format=text`. |

## Live views

A run can show what its devices do, and a signed-in member can watch. These are WebSockets.
A publisher sends PNG pictures as binary messages, each at most 1 MiB with sides of at most
`maxLongEdge` pixels, and steps as text messages of at most 512 bytes: `flow` and `step` (from 1),
`action`, `status` (`running`, `passed` or `failed`) and, for touches, `point` and `end` between 0
and 1. It must send something every 35 seconds; anything else closes it. A viewer only listens
(and answers pings). The hub ends a connection by dropping it: there are no close codes.

A device booked with [retention `none`](#post-apiv1bookingsid) has no live view: `share_live` on its
connection fails, a run's view of it is refused with `409` `nothing_kept`, and so is a view without a
run while the account holds such a device.

### `GET /api/v1/watch`

Publishes a live view that belongs to no run yet. It closes if no picture arrives within 120
seconds. The first message is the reply below. A request with an `origin` header is refused.

**Callers:** write token.

**Status**

| Status | Meaning |
| --- | --- |
| 101 | The connection is open; the first message follows. |
| 400 | Not a WebSocket request. |

**Reply `101`**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | The view's id, for the watch link and `watchId`. |
| maxLongEdge | integer | The longest side a picture may have. |
| origin | string\|null | The hub's public address, when it has one. |

### `GET /api/v1/runs/:run/watch/:slot`

Publishes one of a run's up to six devices: `slot` is 0 to 5. Only the run's creator, while it
runs. It ends when the run does. One person publishes at most twelve views and a hub 32.

**Callers:** write token.

**Status**

| Status | Meaning |
| --- | --- |
| 101 | The connection is open; the first message follows. |
| 400 | Not a WebSocket request, or another slot. |
| 404 | No such run. |
| 409 | The slot is taken or no view is free. |

**Reply `101`**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | The view's id. |
| maxLongEdge | integer | The longest side a picture may have. |
| origin | string\|null | The hub's public address, when it has one. |

### `GET /api/watch/:id`

Watches one view from a signed-in browser, with the hub's own `origin`. A view takes up to four
connections in total and up to two per person. Watch and Live Grid share the latest picture
of a feed (up to 1 MiB). Each viewer writes one message at a time. A viewer that falls behind
skips older pictures, and a write blocked for four seconds closes only that viewer's connection.
After the first message come the pictures, the steps, `lagged` when
steps were dropped, `stalled` when nothing came from the device for 30 seconds, and `ended`. When a
stalled view goes on, `live` comes again and then the latest picture. States may be added: ignore
one you do not know.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 101 | The connection is open; the first message follows. |
| 400 | A bad id, or not a WebSocket request. |

**Reply `101`**

| Field | Type | Meaning |
| --- | --- | --- |
| state | "live"\|"ended"\|"full" | `ended` for a view that is over or unknown, `full` when no place is free. |
| runId | string? | The run, when the view belongs to one. |

### `GET /api/grid/:id`

As `watch`, for a card of the Live Grid (`id` from `GET /api/account/live`). Steps carry only
what the grid shows. `live` also has `owner`, the member whose token holds the device (never the
agent's name), and `ends_in_seconds`, how long the hold lasts unless it is renewed. Each is missing
when it is not known. `live` comes again when the hold is renewed.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 101 | The connection is open; the first message follows. |
| 400 | A bad id, or not a WebSocket request. |

**Reply `101`**

| Field | Type | Meaning |
| --- | --- | --- |
| state | "live"\|"ended"\|"full" | As for `watch`. |

### `GET /api/watch/device/:host/:device`

Says when a device is shared with the team, for a page that stays with one device. `host` and
`device` are the ids in `GET /api/fleet`. The first message is `waiting`. When whoever holds the
device shares it with the team, `{"state":"live","grid":"<id>"}` follows, with the id for
`GET /api/grid/:id`, and `waiting` again when that ends. A watch link that is not shared with the
team is never mentioned, and neither is a device the hub does not know: both stay `waiting`. A link
stays open for 30 minutes and then says `ended`; one person has two at once and a hub 32. It only
listens, as `watch` does.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 101 | The connection is open; the first message follows. |
| 400 | A bad device id, or not a WebSocket request. |
| 404 | No such Mac. |

**Reply `101`**

| Field | Type | Meaning |
| --- | --- | --- |
| state | "waiting"\|"live"\|"ended"\|"full" | Whether the device is shared now; `full` when no place is free. |

### `GET /api/account/overview`

In **Mac resources**, expand the free device count to see the devices by state and the recent
load across reporting Macs. **Sessions ▸ My bookings** shows how many live and waiting sessions
belong to you.

The fleet in numbers, from what the hub knows now. A device counts once: a person or an agent holds
it, a booking has it reserved, it is out of use, it is starting, or it is free. `unknown` counts the
running devices of a Mac too old to say who holds them. The devices of a Mac that went away count as
`offline`, as many as it listed last, until the hub restarts. A booking of someone else is counted
and never described.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The numbers now. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| devices | object | The devices by what they are doing. |
| devices.total | integer | All of them. |
| devices.free | integer | Nobody uses them. |
| devices.person | integer | A person holds them. |
| devices.agent | integer | An agent holds them. |
| devices.reserved | integer | Given to a booking that has not connected yet. |
| devices.starting | integer | Starting, or waiting for their turn to. |
| devices.unavailable | integer | They cannot be used. |
| devices.offline | integer | Their Mac is not connected. |
| devices.unknown | integer | Their Mac does not say. |
| macs | object | The Macs. |
| macs.connected | integer | Connected now. |
| macs.total | integer | In the fleet. |
| load | object | The load of the Macs that reported in the last 20 seconds. |
| load.cpu | number\|null | Their mean processor use in percent. A computer connected several times counts once here. |
| load.memory | number\|null | Their mean memory use in percent. |
| load.level | "unknown"\|"calm"\|"busy"\|"overloaded" | The load of the busiest one in a word. |
| load.macs | integer | How many computers reported. |
| waiting | object | Bookings that wait for a device. |
| waiting.total | integer | Everyone's. |
| waiting.mine | [object] | Your own, oldest first, at most 200. |
| waiting.mine[].booking | string | The booking's id. |
| waiting.mine[].label | string\|null | What the booking is for, in its owner's words. |
| waiting.mine[].agentLabel | string? | The name its agent gave itself. |
| waiting.mine[].host_id | string\|null | The Mac's id; `null` for a booking that takes any of several devices. |
| waiting.mine[].host | string\|null | The Mac's name. |
| waiting.mine[].device_id | string\|null | The device's id on its Mac. |
| waiting.mine[].device | string\|null | The device's name on its Mac. |
| waiting.mine[].model | string\|null | The device model. |
| waiting.mine[].platform | string\|null | The device's platform. |
| waiting.mine[].run_id | string\|null | The run the booking named. |
| waiting.mine[].created | integer | When it was booked, in seconds since 1970. |
| waiting.mine[].position | integer\|null | Its place in the queue; 1 is next. |
| waiting.mine[].waiting_seconds | integer | How long it has waited. |
| sessions | object | Device sessions under way, with a device reserved for a booking that has not connected yet. |
| sessions.live | integer | Everyone's. |
| sessions.mine | integer | Your own. |
| now | integer | The hub's clock. |

### `GET /api/account/live`

The devices an agent is controlling now, for the Live Grid. Each card has `id`, `host`,
`device`, `platform`, `elapsed` (seconds), `latest` (the last step, or `null`) and `age` of that
step in seconds (or `null`). `owner` is the member whose token holds the device, and
`ends_in_seconds` how long the hold lasts unless it is renewed; each is missing when it is not
known.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The cards. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | array | The cards. |

### `GET /api/account/sessions`

The device sessions under way, or those that ended, newest first. A session is an agent's hold on a
device, booked or not, or a person's session in the browser. A member gets their own; an
administrator gets everyone's, with `owner`. Someone who paired with a Mac directly is not a
member, so their session is not listed. A session that ends is listed as ended about a second
later, for as long as the hub [keeps usage](fleet-operations.md#usage).

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | One page. |
| 400 | An unknown query, or a cursor that is not from this list. |

**Query**

| Name | Type | Meaning |
| --- | --- | --- |
| state | "live"\|"ended"? | Which list; `live` by default. |
| limit | integer? | Sessions on a page, 1 to 100; 50 by default. |
| cursor | string? | `next_cursor` of the page before. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [object] | The sessions. |
| items[].id | string | Tells the session from the others in the same list. |
| items[].state | "live"\|"ended" | Which list it is in. |
| items[].kind | "agent"\|"person" | Who held the device. |
| items[].host_id | string | The Mac's id. |
| items[].host | string\|null | The Mac's name, or the one it had. |
| items[].device_id | string\|null | The device's id; `null` for a session recorded by an older hub. |
| items[].device | string\|null | The device's name on its Mac. |
| items[].model | string\|null | The device model. |
| items[].platform | string\|null | The device's platform. |
| items[].started | integer | When it began, in seconds since 1970. |
| items[].run_id | string\|null | The run the booking named. |
| items[].label | string? | For a session under way: what its booking is for, when that was said. |
| items[].agentLabel | string? | For a session under way: the name its agent gave itself. |
| items[].ends_in_seconds | integer? | For a session under way that has an end: how long it lasts unless it is renewed. |
| items[].ended | integer? | When it ended, in seconds since 1970. |
| items[].reason | string? | Why it ended, as a code: `ended`, `cancelled`, `lease-expired`, `revoked`, `unavailable`, `unconfirmed`, `device-absent` (the Mac no longer has the device), `mac-lost` or `ended-by-administrator`. |
| items[].owner | string\|null? | For administrators: the member; `null` when they have left the team. |
| next_cursor | string\|null | Where the next page starts; `null` on the last. |

## Other addresses

The hub also answers addresses that belong to its own pages and to its Macs. They are not part of
this page and may change with any version: `/api/hosts/…` (the buttons of the fleet page, other
than the preview, and pausing, resuming and removing a Mac, all described above),
`/h/:id/…` (a Mac's browser page), `/hub/v1/…` (how Macs connect), `/healthz` (what
`tether-hub health` asks) and the pages themselves.

## Shapes

### Shape `Build`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| id | integer | The build's id. |
| app_id | integer | The app it belongs to. |
| name | string | The app's display name from the file. |
| platform | string | `ios` or `android`. |
| bundle_id | string | The bundle id or package name. |
| process_name | string | The process name the app runs as. |
| version_name | string\|null | The edited version or the one in the file. `null` if neither is available. |
| build_number | string\|null | The edited build number or the one in the file. `null` if neither is available. |
| version_label | string\|null | A label shown beside the version, if one was given. |
| status_label | string\|null | The review status: `Backlog`, `In Progress`, `Done` or `Rejected`. |
| binary | object | What the file itself declares, whatever was edited. |
| binary.version_name | string\|null | The version in the file, or `null` if absent. |
| binary.build_number | string\|null | The build number in the file, or `null` if absent. |
| abis | [string]\|null | The ABIs of an APK's native libraries; empty when it has no native code, `null` for an iOS build or one uploaded before the hub read them. |
| target | "simulator"\|"device"\|null | What an iOS build is made for; `null` for an APK, which serves both. |
| minimum_os | string\|null | The oldest iOS version the app declares, if it does. |
| uploader | string | Who uploaded it; `Removed member` for someone who left. |
| uploaded_at | integer | Seconds since 1970 when it was uploaded. |
| completed_at | integer\|null | When the review was marked `Done`, if it was. |
| delete_after | integer\|null | When the build will be deleted, if a deletion is scheduled. |
| bytes | integer | The stored size. |

### Shape `App`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| id | integer | The app's id. |
| name | string | The app's name. |
| created_at | integer | Seconds since 1970 when it was added. |
| unassigned | boolean | Whether the app has no builds and no platform yet. |
| bundle_ids | object | The app's bundle id for each platform. |
| bundle_ids.ios | string\|null | The iOS bundle id, if the app has one. |
| bundle_ids.android | string\|null | The Android package name, if the app has one. |
| build_platforms | array | The platforms that have builds, `ios` and `android`. |
| latest_build_id | integer\|null | The newest build's id. |
| latest_uploaded_at | integer\|null | When the newest build was uploaded. |
| version_name | string\|null | The newest build's version. |
| build_number | string\|null | The newest build's number. |
| status_label | string\|null | The newest build's review status. |

### Shape `Comment`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| id | integer | The comment's id. |
| body | string | The text. |
| created_at | integer | Seconds since 1970 when it was written. |
| author | string | Who wrote it; `Removed member` for someone who left. |
| authorPicture | string? | Where the author's [picture](#get-apiv1peoplepictures) is, when they have one. Only a signed-in member is told; a token is not. |
| can_delete | boolean | Whether the caller may delete it. |
| attachments | array | The comment's image, if it has one. |
| attachments[].id | integer | The attachment's id. |
| attachments[].file_path | string | The path to download it from. |
| attachments[].mime | string | The image's content type. |

### Shape `Recording`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| id | integer | The recording's id. |
| buildId | integer | The build it belongs to. |
| author | string | Who uploaded it; `Removed member` for someone who left. |
| createdAt | integer | Seconds since 1970 when it was uploaded. |
| expiresAt | integer | When the hub deletes it, 72 hours after upload. |
| fileSize | integer | Its size in bytes. |
| mime | string | `video/mp4` or `video/webm`. |
| url | string | The path to download it from. |
| sessionId | string? | The device session it was recorded in, when the upload named one. |

### Shape `Webhook`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| id | integer | The webhook's id. |
| url | string | The address the hub calls. |
| enabled | boolean | Whether the hub calls it. |
| has_secret | boolean | Whether calls are signed. The secret itself is never returned. |
| created_at | integer | Seconds since 1970 when it was added. |

### Shape `Run`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | The run's id. |
| status | "running"\|"passed"\|"failed"\|"aborted" | Where the run is. |
| failureKind | "product"\|"environment"\|null | Why it failed. |
| errorMessage | string\|null | What the client or the hub said when it ended. |
| createdAt | integer | Seconds since 1970 when it started. |
| finishedAt | integer\|null | When it ended. |
| createdBy | string | Who started it. |
| finishedBy | "client"\|"hub"\|null | Who ended it; `hub` when the reports stopped. |
| client | string | The client's name. |
| exitCode | integer\|null | The runner's exit code. |
| isCi | boolean | Whether it came with CI details. |
| ci | object\|null | The CI details sent when it started. |
| ci.provider | string\|null | The CI product. |
| ci.branch | string\|null | The branch. |
| ci.commit | string\|null | The commit. |
| ci.jobUrl | string\|null | The job's link. |
| build | object\|null | The build under test, if one was named. |
| build.id | integer | The build's id. |
| build.appName | string\|null | Its app. |
| build.versionName | string\|null | Its version. |
| build.buildNumber | string\|null | Its build number. |
| build.platform | string | `ios` or `android`. |
| total | integer | How many flows. |
| passed | integer | How many passed. |
| failed | integer | How many failed. |
| skipped | integer | How many were skipped. |
| flakyCount | integer | How many failed and then passed. |
| failureGroups | map | Failed flows by cause (`product`, `environment`, `flaky`, `unknown`): `count` and `first` flow. |
| serviceTier | object\|null | The tier the client asked for. |
| serviceTier.name | string | The tier's name. |
| serviceTier.keep | [string] | Services it keeps. |
| resetRequested | boolean | Whether the client asked for a reset. |
| deviceReset | object? | Only in a single run: what the reset did. |
| deviceReset.requested | boolean | Whether a reset was asked for. |
| deviceReset.devices | [object] | What each device reported with `device`. |
| deviceReset.devices[].sessionId | string\|null | The client's name for the device session. |
| deviceReset.devices[].deviceId | string\|null | The device's id. |
| deviceReset.devices[].deviceName | string\|null | The device's name. |
| deviceReset.devices[].platform | string\|null | The platform the client reported. |
| deviceReset.devices[].cold | boolean\|null | Whether the device was started cold. |
| deviceReset.devices[].runReset | object | What the reset did on this device. |
| deviceReset.devices[].runReset.done | [string] | The steps that worked. |
| deviceReset.devices[].runReset.failed | [string] | The steps that did not. |
| flows | [object]? | Only in a single run: the flows, in order. |
| flows[].idx | integer | The flow's number, from 0. |
| flows[].name | string | The flow's name. |
| flows[].file | string\|null | The flow's file. |
| flows[].status | "pending"\|"running"\|"passed"\|"failed"\|"skipped"\|"not-run" | Where the flow is; `not-run` for a flow of a finished run that never started. |
| flows[].startedAt | integer\|null | When it started. |
| flows[].device | object\|null | The device that ran it. |
| flows[].device.sessionId | string\|null? | The client's name for the device session. |
| flows[].device.deviceId | string\|null? | The device's id. |
| flows[].device.deviceName | string\|null? | The device's name. |
| flows[].device.platform | string\|null? | The platform the client reported. |
| flows[].hasScreenshot | boolean | Whether a screenshot is stored. |
| flows[].durationMs | integer? | How long it took. |
| flows[].steps | [object]? | The steps reported. |
| flows[].steps[].index | integer | The step's position. |
| flows[].steps[].name | string | The action. |
| flows[].steps[].status | string | `passed`, `failed` or `skipped`. |
| flows[].steps[].durationMs | integer | How long it took. |
| flows[].steps[].message | string\|null | What happened. |
| flows[].steps[].reach | string\|null | How the target was found. |
| flows[].steps[].reachNote | string\|null | A note on it. |
| flows[].steps[].effect | string\|null | What the step changed. |
| flows[].steps[].stateChange | string? | The [reported switch outcome](fleet-runs.md#switch-outcomes), when available. An absent field says nothing about whether a press occurred. |
| flows[].steps[].suggestions | [object] | Repairs offered, up to three. |
| flows[].steps[].suggestions[].yaml | string | A replacement selector. |
| flows[].steps[].suggestions[].element | object? | The element it picks, when the runner shared it. |
| flows[].steps[].suggestions[].element.id | string? | Its identifier. |
| flows[].steps[].suggestions[].element.label | string? | Its label on the screen. |
| flows[].steps[].suggestions[].element.role | string? | Its role. |
| flows[].steps[].suggestions[].patch | [object]? | A JSON Patch for the last failed step of a product failure. A suggestion with repeated fields stays available as text only, including in older reports. |
| flows[].steps[].suggestions[].patch[].op | string | The operation, `replace`. |
| flows[].steps[].suggestions[].patch[].path | string | A JSON Pointer into the flow. |
| flows[].steps[].suggestions[].patch[].value | map | The new selector. Check the original wait and `at` position before replacing. An offset outside the selector stays outside the patch. |
| flows[].steps[].suggestions[].patch[].sourceSha256 | string? | Verify the original file bytes against this digest before editing. Required for action or target aliases and for replacements with `timeout` or `at`. Older patches can omit it and need manual revision review. |
| flows[].steps[].expectations | [object]? | The checks that failed, for the last step of a product failure. |
| flows[].steps[].expectations[].group | "appear"\|"gone" | Which list. |
| flows[].steps[].expectations[].entry | integer | The check's number. |
| flows[].steps[].expectations[].before | boolean | Whether it held before the touch. |
| flows[].steps[].expectations[].numeric | boolean | Whether it compared a number. |
| flows[].steps[].expectations[].line | integer? | The check's line in the flow file. |
| flows[].steps[].expectations[].expected | object? | What the check asks for, when the runner shared it. |
| flows[].steps[].expectations[].expected.id | string? | The identifier. |
| flows[].steps[].expectations[].expected.text | string? | The text. |
| flows[].steps[].expectations[].expected.role | string? | The role. |
| flows[].steps[].removeLines | [[integer]]? | Ranges of flow file lines, first and last, to delete to accept what the app does now. |
| flows[].failureKind | string\|null? | `product` or `environment`. |
| flows[].failureMessage | string\|null? | Why it failed. |
| flows[].skipReason | string\|null? | Why it was skipped. |
| flows[].screenshotNote | string\|null? | Why there is no screenshot. |
| flows[].flaky | boolean? | Whether it failed and then passed. |
| flows[].attempts | [object]? | The attempts, when it ran again. |
| flows[].attempts[].outcome | string | `product`, `environment` or `passed`. |
| flows[].attempts[].durationMs | integer | How long it took. |
| flows[].attempts[].steps | integer | How many steps it ran. |
| flows[].suiteRecording | boolean? | The video covers the whole suite. |
| flows[].video | object\|null | The flow's video, if one was announced. |
| flows[].video.bytes | integer | How much is stored. |
| flows[].video.ended | boolean | Whether it is over. |
| flows[].video.endReason | string\|null | Why it ended. |
| flows[].video.notRecorded | string\|null | Why it has no picture. |
| flows[].video.evicted | boolean | Whether the hub deleted it to make room. |
| selectorPatchTarget | object\|null? | Only in a list with `hasSelectorPatch=1`: the first flow and step that has a repair. |
| selectorPatchTarget.flow | integer? | The flow's number. |
| selectorPatchTarget.step | integer? | The step's number. |
| watchSessionId | string\|null? | While the run is running: its first live view. |
| watchSessionIds | [string]? | While it runs: its live views. |
| watchDevices | [object]? | While it runs: the devices with a live view. |
| watchDevices[].id | string | The view's id. |
| watchDevices[].slot | integer | Its slot. |
| watchDevices[].sessionId | string | The run id and the slot, `<run id>-<slot>`. |

### Shape `Person`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | The person's id, which `role`, `reset` and `remove` take. |
| name | string | Their name. |
| email | string | Their email address. |
| role | "admin"\|"developer"\|"qa"\|"viewer" | Their role. |
| joined | integer | When they joined, in seconds since 1970. |
| picture | string\|null | The path of [their picture](#get-apiv1peopleidpictureversion), if they have one. |

### Shape `PendingLink`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | What `revoke_invitation` or `revoke_reset` takes. |
| email | string | Who it is for. |
| role | "admin"\|"developer"\|"qa"\|"viewer" | The role. |
| issuer | string\|null | The id of the administrator who made it. |
| expires | integer | When it stops working. |

### Shape `Host`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | The Mac's id. |
| name | string | Its name. |
| connected | boolean | Whether it is connected. |
| tether_version | string\|null | The version it runs, while connected. |
| last_seen | integer\|null | When it was last connected, in seconds since 1970. |
| load | object\|null | Its latest load report. |
| load.cpu | number | Processor use in percent. |
| load.memory | number | Memory use in percent. |
| load.memory_total_bytes | integer | Its memory. |
| load.starting_device | boolean | Whether it is starting a device. |
| load.reported_at | integer | When it reported. |
| load.stale | boolean | Whether the report is old. |
| level | "unknown"\|"calm"\|"busy"\|"overloaded" | The load in one word. |
| free | integer | Devices a person could take. |
| total | integer | Devices listed. |
| sessions | boolean | Whether it keeps one person per device. |
| disconnect_grace | boolean | Whether it keeps a lost session for the grace period. |
| admission | boolean | Whether it applies the fleet's load limit. |
| load_limit | integer\|null | That limit in percent. |
| overload | object\|null | `cpu` and `memory` booleans for what is over the limit. |
| ends_sessions | boolean | Whether a member can end their session there from the fleet page. |
| transfers_sessions | boolean | Whether a session can be taken over. |
| manages_devices | boolean | Whether devices can be started and stopped from the hub. |
| device_agent | boolean | Whether scripts may control its devices. |
| browser_disabled | boolean? | `true` for a Mac that takes no browser: it runs for agents only, or for one lease. |
| restart_with_build | boolean | Whether it restarts a device together with the build under test. |
| restart_settings | boolean | Whether that restart takes the [launch defaults](fleet-configuration.md#launch-defaults) of the app. |
| service_tiers | [string]? | The service tiers it starts a simulator with. Left out when it takes all of them. |
| watching | boolean? | `false` when nobody may open a live view of its devices; otherwise left out. |
| system | "linux-x86_64"\|"linux-arm64"? | What it runs when it is not a Mac: [a Linux machine](fleet-configuration.md#an-android-worker-without-a-mac) that serves Android emulators to agents. Left out for a Mac. |
| capacity | object? | How much runs on it, as the Mac last said, with [its own limits](fleet-sessions.md#limits-of-a-mac). Left out for an older Mac. |
| capacity.ios | PlatformCapacity | Its simulators. |
| capacity.android | PlatformCapacity | Its Android emulators. |
| capacity.limit | integer? | How many of both may run together. |
| capacity.over_limit | boolean? | `true` while more run than that. |
| capacity.agents | object? | What agents keep started. |
| capacity.agents.held | number | What those devices count together. |
| capacity.agents.limit | number | How much they may count. |
| capacity.weights | object | What one device counts there. |
| capacity.weights.ios | number | A simulator. |
| capacity.weights.slim | number | A simulator with fewer services. |
| capacity.weights.android | number | An Android emulator. |
| capacity.memory | object? | Only when the Mac keeps memory free. |
| capacity.memory.estimated_gb | number | What runs and starts takes, by the Mac's estimate. |
| capacity.memory.budget_gb | number | What devices may take. |
| capacity.start_seconds | integer? | The longest a start may take there; left out at the usual 360. |
| runtimes | object? | For administrators in `GET /api/fleet`, when the Mac reports them. |
| runtimes.available | [string] | The simulator runtimes and system images it has. |
| runtimes.missing | [string] | Platforms it has none for. |
| rescan_after | integer? | For administrators in `GET /api/fleet`, when the Mac can look for runtimes again: seconds until it takes the next request. |
| events_url | string? | For administrators in `GET /api/fleet`: where the Mac's [events](#get-apioperationsevents) are. |
| computer | string? | For administrators in `GET /api/fleet`, when one computer is connected several times: the id of the first of those Macs, the same on each. Their `load` is that one computer's. |
| devices | [Device] | Its devices. |

`GET /api/fleet` adds two lists when there is something to say:

- `recently_removed`: the devices that left a connected Mac's list in the last hour (the hub's
  `removed-devices` setting, which can be `off`), newest first, at most 64 for each Mac, until the
  hub restarts. Each has `id`, `name`, `model`, `platform`,
  `removed_at` (seconds since 1970) and `reason`: `retired` for the device of a disposable worker,
  otherwise `gone`. Administrators see all of them, a member those they held last.
- `pool`, for administrators, on a disposable worker that reports events: for each kind of device
  (`platform`, `model`) how many are `ready`, how many are `preparing` and how many it keeps
  (`target`). Every such worker is a Mac of its own with one device, so add up the Macs for the
  whole pool; a device that boots before its worker connects is not in it yet.

### Shape `PlatformCapacity`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| running | integer | How many run, whoever started them. |
| starting | integer | How many more are starting. |
| agents | integer | How many of the running ones agents keep started. |
| limit | integer? | How many may run. |
| over_limit | boolean? | `true` while more run than that. Nothing is stopped for it. |
| next | string? | Why the next start would wait now: `ios_limit`, `android_limit`, `running_limit`, `agent_limit`, `memory_budget` or `low_memory`. |

### Shape `ComponentRequest`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | What `GET /api/components/:id` takes. |
| action | "list"\|"install"\|"remove" | What was asked. |
| origin | "administrator"\|"booking" | Who asked: an administrator, or a [booking](fleet-macs.md#for-a-booking) that allows it. |
| component | string\|null | Which one, such as `ios-26.0` or `android-35-google_apis`; `null` for a list. |
| name | string\|null | The same for a person: `iOS 26.0`. |
| started_at | integer | When it was asked, in seconds since 1970. |
| settled | boolean | Whether every Mac has an answer. A Mac that was lost can still change its own afterwards. |
| hosts | [map] | One for each Mac: `id`, `name` and `result`, and what applies of the fields below. |

`result` is `working`, `installed`, `already_installed`, `removed`, `not_installed`,
`would_remove`, `listed`, `refused`, `failed`, `skipped` or `unknown`
([what they mean](fleet-macs.md#from-the-hub)). While it works, `phase` is `waiting`, `joined`,
`downloading`, `installing` or `removing`, with `percent` when it is known. Everything but a success
has `code`, one of [the codes](#codes) ([what to do about
each](fleet-troubleshooting.md#ios-runtimes-and-android-images)), `retryable`, and `message`, a
sentence. `by` says whether the `hub` or the `mac` refused, and `missing_bytes`, `licence` and
`devices` give the facts of their codes. An installed component has `size_bytes`. After a list,
`components` holds a row for each component and `unavailable` the platforms whose tools are missing.

### Shape `Device`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | The device's id on its Mac. |
| name | string | Its name, or the team's name for it. |
| originalName | string? | Its own name, when the team gave it another. |
| kind | string | `simulator`, `emulator` or `physical`. |
| platform | string | `iOS`, `Android` and so on. |
| os_version | string? | The system version. |
| service_tier | string? | The service tier its Mac gives it. |
| capabilities | [string]? | What it can do. |
| tags | [string]? | Its tags: up to 32 from its Mac and up to 16 from the hub. Left out when it has none. |
| tag_sources | map? | For each tag who gives it: `mac`, `hub` or both, in a list. Left out when the hub gives none. |
| state | string | `booted`, `shutdown`, `unavailable` and so on. |
| model | string? | Its model. |
| unavailable_reason | string? | Why it cannot be used. |
| session | object? | Who holds it; left out when free. |
| session.id | string? | The session. |
| session.state | string | `held`, or `waiting` for a holder who lost the connection. |
| session.holder | string | `member`, `local` or `agent`. |
| session.member | object? | The member, when a member holds it. |
| session.member.id | string | Their `member_id`. |
| session.member.name | string | Their name. |
| session.since | integer | When the session started. |
| session.until | integer? | When a waiting session ends. |
| start | object? | A start that waits for its turn. |
| start.reason | string | `another_starting`, `low_memory`, or the limit of the Mac it waits for: `ios_limit`, `android_limit`, `running_limit` or `memory_budget`. |
| start.until | integer | When the wait ends. After `another_starting` and `low_memory` a person's start then goes ahead; after a limit it is refused. |
| preview | boolean? | `true` when its [preview](#get-apihostshostdevicesdevicepreview) can be asked for now (signed-in listings only). |
| favorite | boolean? | Whether it is your favorite (signed-in listings only). |
| hidden | boolean? | Whether the team hid it (signed-in listings, when it has team settings). |
| form_factor | string? | The kind of device the team chose (signed-in listings). |
| traits | object? | What its Mac [measured](fleet-device-control.md#what-the-mac-measures) of it. Left out when it measured nothing. |
| traits.abi | [string]? | The architectures it runs, its own first. |
| traits.gpu | string? | `hardware` or `software`. |
| traits.form | string? | `phone`, `tablet`, `foldable`, `watch`, `tv` or `headset`. |
| traits.model_key | string? | Its model's one name on every Mac, such as `google/pixel-9`. |
| traits.retention | string? | `discarded` when it is deleted after one lease, otherwise `kept`. |
| lab | object? | Only an enrolled [lab phone](fleet-lab-phones.md). |
| lab.tags | [string] | The operator's tags. |
| lab.state | string | `ready`, `held`, `cleaning`, `absent` or `blocked`. |
| lab.reason | string? | Why it is absent, such as `unplugged` or `locked`. |
| lab.form | string? | `phone` or `tablet`. |

For a signed-in member, a session in which a build from the library was installed also has
`session.build`: `id`, `name`, `bundle_id`, `version_name`, `build_number` and `version_label`.

### Shape `Metro`

The private [Metro route](fleet-files-and-ports.md#reach-a-development-server-from-the-app)
offered by a particular hold. The hub cannot check a listener on the runner. Only a successful
`device_ports` check on the attached client reports `prepared`.

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| mechanism | "reverse"\|null | A private reverse rule or `null` without one. |
| devicePort | integer | The app connects to port 8081 on the device's loopback interface. |
| preparation | "unavailable"\|"unprepared"\|"check_client"\|"ended" | Whether a route is unavailable, needs preparation, must be checked on the attached client or belonged to a hold that ended. |
| prerequisites | [string] | What the runner needs for the route. |
| next | string | The next action for this offer. |

### Shape `DeviceRow`

A device as `GET /api/v1/devices` lists it. A Mac that is paused for agents, disposable workers and
device profiles add: `agentDraining` (an administrator paused it) or `updating` (Tether on the Mac
is being updated), each with `agentHeld` (booleans), `workerImage` (string), `baseline` (what
a disposable worker's device was made from, as [`GET /api/v1/baselines`](#get-apiv1baselines) lists
it, without `workers`), `keepsNothing` (`true` when a booking with retention `none` can have it),
`madeForBooking` (`true` for a device that was made for a booking of yours; only that booking can have
it), `saveBaseline` (`true` when whoever books it can
[save it](fleet-disposable-workers.md#save-the-device-you-hold)) and `declared` (the operator's labels,
including `device_location` when known). `conflicts` (array of strings) names
the labels where the operator declared something else than the Mac measured. A device that others wait for has
`queue`: how many are `waiting` and the highest `priority` among them (integers).

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| sessionId | string | The device's id for claims. |
| revision | string\|null | Changes when the Mac reconnects or the device changes. `null` only in `explain`, for a lab phone the token may not have. |
| host | string | The Mac's name. |
| name | string | The device's own name. |
| displayName | string | The name the team sees. |
| platform | string | `iOS`, `Android` and so on. |
| osVersion | string\|null | The system version. |
| state | string | `booted`, `shutdown`, `unavailable` and so on. |
| kind | "simulator"\|"emulator"\|"physical" | `physical` is a lab phone, listed only when asked for. |
| busy | boolean | Held, starting, claimed or paused. |
| hostLoad | string | `unknown`, `calm`, `busy` or `overloaded`. |
| hostStarting | boolean | Whether the Mac is starting a device. |
| hostOverLimit | boolean | Whether the Mac is over its load limit. |
| serviceTier | string\|null | The service tier its Mac gives it. |
| model | string\|null | Its model. |
| capabilities | [string] | What it can do. `files`, `ports`, and `adb`, `commands` and `egress` (these three only on Android devices that are deleted with their hold) say what a hold's [lease channel](fleet-files-and-ports.md) can do, and `screen` that a booking has a [screen socket](#get-apiv1bookingsidscreen). |
| tags | [string]? | Its tags, from its Mac and from the hub. Left out when it has none. |
| tagSources | map? | For each tag who gives it: `mac`, `hub` or both, in a list. Left out when the hub gives none. |
| traits | object? | What its Mac [measured](fleet-device-control.md#what-the-mac-measures) of it. A field it did not measure is left out, and so is `traits` when it measured nothing. |
| traits.abi | [string]? | The architectures it runs, its own first: `arm64-v8a` on Android, `arm64` on a simulator. |
| traits.gpu | string? | `hardware` or `software`. |
| traits.form | string? | `phone`, `tablet`, `foldable`, `watch`, `tv` or `headset`. |
| traits.modelKey | string? | Its model's one name on every Mac, such as `google/pixel-9`. `model` takes it too. |
| traits.retention | string? | `discarded` when it is deleted after one lease, otherwise `kept`. |
| serviceTiers | [string]? | The service tiers its Mac starts it with. Left out for a simulator whose Mac takes all of them, and for an Android emulator whose Mac [offers none](fleet-sessions.md#service-tiers-of-android-emulators). |
| restartSettings | boolean? | `true` when a restart together with a build takes the [launch defaults](fleet-configuration.md#launch-defaults) of the app. |
| serviceExcept | boolean? | `true` when a booking may name features to turn off beside the tier (`except`). |
| pools | [string]? | The names the operator gave groups that its Mac is in. Left out when there is none. |
| watching | boolean? | `false` when nobody may open a live view of it; otherwise left out. |
| hostSystem | "linux-x86_64"\|"linux-arm64"? | What the machine that has it runs when that is not a Mac. |
| metro | Metro? | The offered route on a connected device, subject to its pool and the actual grant. A stale revision reports `unavailable`. An operator's `metro=yes` label alone proves no route. |
| startSeconds | integer? | The longest a start of it may take, when its Mac allows more than the usual 360 seconds. |
| hidden | boolean | Whether the team hid it. |
| favorite | boolean | Whether the token's owner marked it. |
| requirements | map? | Only from `explain` and `readiness`. Each requested label has `actual` (or `null`, with a list for `tag`) and `source` (`connector`, `operator` or `unknown`). A revision mismatch sets `stale` to `true`. A measurement from a disconnected worker can have `stale` and `lastKnown` while `actual` remains unknown. |
| unknown | [string]? | Likewise: labels nobody reported. |
| status | "ready"\|"busy"\|"unknown"\|"incompatible"? | Likewise: this device's state. |
| blockers | [object]? | Likewise: everything that would refuse or hold up a claim now, the first being `reason`. |
| blockers[].code | string | One of the [codes](#codes). |
| blockers[].message | string | The same for a person. |
| blockers[].retryable | boolean | Whether waiting can help. |
| reason | string? | Likewise: `available`, or the first of the [codes](#codes) that would refuse or hold up a claim, such as `held`. |
| missing | [string]? | Likewise: what was asked and is not met. |
| restartWithBuild | boolean? | Whether its Mac restarts it together with the build under test; left out when it cannot. |
| idleTimeoutSeconds | integer? | How long an agent's hold lasts without a request; left out at five minutes. |
| queueWaitSeconds | integer? | What a claim or booking that names no wait queues for, from the hub's [`queue-wait`](fleet-configuration.md#how-long-a-request-waits); left out when the hub has none. |
| maxLeaseSeconds | integer? | The longest a booking of this device can last; left out at the usual hour. |
| lab | map? | Only a lab phone: its `tags`, `state` and `form`, and the `reason` when it is absent. |
| connectMs | object\|null? | How long finished bookings of this model on this Mac took to be ready. |
| connectMs.recent | object | The last 15 minutes. |
| connectMs.recent.samples | integer\|null | How many bookings, from five. |
| connectMs.recent.median | integer\|null | The median, in milliseconds, from five. |
| connectMs.recent.last | integer\|null | The latest, from five. |
| connectMs.week | object | The last 7 days. |
| connectMs.week.samples | integer\|null | How many bookings, from five. |
| connectMs.week.p50 | integer\|null | The median, in milliseconds, from five. |
| connectMs.week.p90 | integer\|null | What nine of ten stayed under, from five. |
| connectMs.minimumSamples | integer | Samples a figure needs. |

### Shape `Booking`

A booking with `retention` has two more fields. `retention` is what it asked for, `none`.
`deviceDeleted` is `null` until the hold is over and the hub knows, then `yes` when the Mac said that
it deleted the device, or `unconfirmed` when it did not say so within two minutes. `release` of such a
booking is `done` only with that word, so it can stay `pending` for as long.

A booking whose device is made for it has `creation`, an object. Its `stage` is `asked`, `creating`,
`booting`, `ready` or `failed`, and `ms` the time since the Mac was asked, up to the end of the
preparation (integer). `limitMs` is the most `ms` can become (integer): the hub gives up then, so wait
that long for the device. `device` is what is made: `host`, `platform`, `kind`, `model` and `osVersion`.
`reason` is `null`, or with `failed` a word for why: `not_offered` (the Mac's own rules do not allow
it), `busy`, `pool_full`, `low_disk`, `low_memory`, `create` or `boot` (that step failed), `cancelled`,
`timed_out`, `disconnected` (the Mac), `mismatch` (it is not what was asked for) or `unknown`.
`queueMs` of such a booking is the wait for the slot.

A booking that has a Mac install its system has `download`, an object with the system's `platform` and
`version`, for Android its `tag`, and a `state`: `installing`, `installed` or `failed`. It never names
the Mac.

If the owner requested a baseline through `match.baseline` or `filters.baseline`,
the owner’s receipt and active booking list include `device.baselineId` after
grant. This string is the exact starting version, such as `shop@2`, even if
the request gave only a name. It stays the same when the worker reports a
different version later. Read the receipt with the original device token.
Guests, booking events and the response to revoking a handover omit this
field. On older hubs, ask for an exact version from the start.

When the holder asks to [save the device as a baseline](fleet-disposable-workers.md#save-the-device-you-hold),
the hub keeps the `baseline` object for a day from the save request, even across a restart.
Once the booking record expires, read the status with the original device token or give
its `tokenId` to `GET /api/account/bookings/:id` when signed in as its owner. The reply
then contains only `status` and `code` (both `interrupted`) and the `baseline` result.
The device cannot be attached again.
If the hub cannot identify the save, it returns `404` after the booking record expires.

`asked` names the requested version. The result can take several minutes after the hold ends.
Check the booking again while `state` is `saving`. Booking events omit the result.

Check that `asked` is the exact version you requested. A `saved` result includes the version's
`digest`, 64 hexadecimal digits. A report missing that digest leaves the request in
`saving` until a complete report arrives or the receipt expires. If the result cannot be
confirmed, check the pool with the operator before taking any other action. Do not repeat
the request.

A `failed` result can give a `reason`, one of
`name_taken`, `not_allowed` (the workers file no longer allows the name), `not_quiet` (the device was
still busy after the longest wait), `not_shut_down`, `no_room` (on the disk), `pasteboard_sync` (the
Simulator app shared the Mac's clipboard with it), `runtime_gone`, `interrupted` (the worker, its
supervisor or the Mac stopped first), `mismatch` (the request did not fit the device) or `not_sealed`.

Check cleanup separately after either result. On the worker host, run
`tether-fleet worker status ~/FleetWorkers/workers.json` with your workers file's absolute path.
If the slot shows `save_needs_inspection`, [inspect it before recovery](fleet-operations.md#a-parked-worker-slot).

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| kind | "booking" | Tells it from a [direct hold](#get-apiv1bookingsactive). |
| status | string | `pending`, `preparing` (a Mac makes its device), `reserved` (attach within 15 seconds), `attaching`, `attached`, `cancelling`, then `cancelled`, `ended`, `expired`, `busy`, `unavailable`, `revoked` or `unconfirmed`. |
| code | string\|null | While `pending`, what it waits for, such as `held` or `host_pressure`; once over, why it ended, such as `queue_expired`, `create_failed`, `attach_expired`, `hold_ended` or `ended_by_operator`. See the [codes](#codes). |
| label | string\|null | What you said the booking is for. |
| agentLabel | string? | The name the booking's `tether-agent-label` header gave. Left out of the answer to somebody the booking was [handed to](#post-apiv1bookingsidhandover). |
| preloadBuildId | integer? | The owner's requested library build, kept when the same request is repeated. Omitted for a guest. An install still needs explicit approval. |
| meta | map? | The `meta` you booked with, when you sent any. Left out of the answer to somebody the booking was [handed to](#post-apiv1bookingsidhandover). |
| sessionId | string\|null | The device; `null` until the hub chose one. |
| revision | string\|null | Its revision. |
| device | object\|null | What the device is; `null` until the booking has it. |
| device.name | string | The name the team sees. |
| device.host | string | Its Mac's name. |
| device.platform | string | Its platform. |
| device.kind | string | `simulator`, `emulator` or `physical`. |
| device.osVersion | string\|null | Its system version. |
| device.model | string\|null | Its model. |
| device.modelKey | string? | The model key measured by the Mac, when available. |
| device.metro | Metro | The granted device's route. A guest without port rights sees `unavailable`. |
| serviceTier | object | The services of the device. |
| serviceTier.asked | object\|null | What the booking asked for. |
| serviceTier.asked.name | string | The tier. |
| serviceTier.asked.keep | [string] | Features left on. |
| serviceTier.asked.except | [string]? | Features turned off as well. |
| serviceTier.reported | string\|null | The tier the device runs with, as its Mac says. |
| serviceTier.confirmed | object\|null | What a `boot_device` of this booking started it with, like `asked`; `null` until one did. |
| handover | "open"\|"attached"\|null | Whether the booking was [handed over](#post-apiv1bookingsidhandover), and whether the other attached. |
| browserScreen | boolean? | True on an eligible dashboard reservation while the member can [open its screen](#get-apiaccountbookingsidtokenidscreen). |
| grant | string\|null | How the Mac answered the claim; `ready` when it granted it. |
| readyMs | integer\|null | Milliseconds until it was ready. |
| grantedMs | integer\|null | Milliseconds the device was held, once ended. |
| firstFrameMs | integer\|null | Milliseconds to the first picture. |
| firstReplyMs | integer\|null | Milliseconds to the first reply. |
| bootReplyMs | integer\|null | Milliseconds to the first boot reply. |
| queuePosition | integer\|null | Your place while `pending`. |
| waitSeconds | integer? | Only when the booking named no wait and the hub's [`queue-wait`](fleet-configuration.md#how-long-a-request-waits) gave it one: the seconds it queues. |
| untilMyTurn | boolean? | Only when you sent it: the booking waits until it is its turn. |
| priority | integer | What the [operator's program](fleet-admission.md) gave the booking; 0 without one. |
| metadata | "used"\|"ignored"? | Only when you sent metadata: whether the hub has a program that read it. |
| queueMs | integer\|null | Milliseconds in the queue. |
| attachMs | integer\|null | Milliseconds to attach. |
| maxLeaseSeconds | integer | The longest the booking may last. |
| leaseSeconds | integer\|null | How long it lasts, once attached. |
| expiresAt | integer\|null | When it ends, in seconds since 1970. |
| attachBy | integer\|null | When the reservation lapses. |
| reason | string\|null | With `ended_by_operator`: what the administrator said about it, or `null`. |
| release | object\|null | Once a booking that had the device is over: whether its Mac let the device go. |
| release.state | "pending"\|"done"\|"unconfirmed" | `done` when the Mac confirmed it or no longer lists the hold. `unconfirmed` when the hub cannot say, 30 seconds after the end or once the Mac is gone. |
| release.at | integer | Since when, in seconds since 1970. |

### Shape `Slots`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| token | object | This token. |
| token.held | integer | Devices it holds. |
| token.waiting | integer | Devices it waits for. |
| token.left | integer\|null | How many more it may hold; `null` without a limit. The smaller of what the account has left and what the token's own [`max_held`](fleet-admission.md) leaves, which also counts what it waits for. |
| account | object | The account the token belongs to, with all its tokens. |
| account.held | integer | Devices it holds. |
| account.waiting | integer | Devices it waits for. |
| account.limit | integer\|null | How many it may hold at once. |
| account.left | integer\|null | How many more. |
| account.waitingPerMac | integer | How many devices it may wait for on one Mac. |

### Shape `AgentHost`

A Mac that serves agents.

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| host | string | The Mac's name. |
| state | "online"\|"paused"\|"offline" | `paused` when the operator paused it for new holds, or while Tether on it is updated. |
| seenAt | integer\|null | When the hub last heard from it, in seconds since 1970. |
| capacity | "free"\|"busy"\|"full"\|"unknown" | `free` when a device can be taken now, `busy` when every device is taken, `full` when the Mac itself takes no more. |
| system | "linux-x86_64"\|"linux-arm64"? | What it runs when it is not a Mac; left out while it is away. |
| platforms | [object] | What it can run. Empty for a Mac that was away when the hub started. |
| platforms[].platform | "ios"\|"android" | The platform. |
| platforms[].available | boolean\|null | Whether it can run it now; `null` when the Mac does not say. |
| platforms[].reason | string\|null | `host_offline` or `platform_unavailable`. |
| platforms[].since | integer | Since when, in seconds since 1970. |

### Shape `Timing`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| samples | integer | How many times were measured. |
| last | integer\|null | The latest, in milliseconds. |
| p50 | integer\|null | The median, from five samples. |
| p90 | integer\|null | The 90th percentile, from five samples. |

### Shape `Percentiles`

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| samples | integer | How many times were measured. |
| p50 | integer\|null | The median in milliseconds, from five samples. |
| p90 | integer\|null | The 90th percentile, from five samples. |

### Shape `HubSettings`

The settings of the hub.

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | What a change sends back. |
| settings | [object] | One entry for each setting, variable and settings file. |
| settings[].key | string | Its name: a [setting](fleet-configuration.md), a variable or a file. |
| settings[].value | string | The value in force, or `set` or `not set`. |
| settings[].source | "default"\|"file"\|"variable"\|"option" | Where the value comes from. |
| settings[].applies | "live"\|"restart" | Whether a change applies at once or after a restart. |
| settings[].restart_needed | boolean | Whether the settings file has another value that waits for a restart. |
| settings[].editable | boolean\|"local_only"\|"restart"\|"pinned" | `true` when [the fleet page](#patch-apiv1adminsettings) may change it. `local_only`: only the hub's computer; `restart`: it takes one, so the same; `pinned`: `source` gives it, and the file changes nothing. |
| settings[].kind | "count"\|"span"\|"days"\|"size"\|"choice"\|"list"\|"flag"\|"path"\|"address"\|"program"\|"text"? | For a setting: what its value is. A `span` is a time such as `90s` or `2h`, `days` whole days such as `30d`, a `size` an amount such as `20GB`. |
| settings[].choices | [string]? | For a setting: the words it takes, if it takes only some. |
| settings[].default | string? | For a setting: what applies without a value. |
| settings[].about | string? | For a setting: what it does. |
| settings[].least | integer? | The least it takes, in units, seconds, days or bytes. |
| settings[].most | integer? | The most it takes. |
| file_refused | boolean | Whether the hub refuses the settings file as it is now, and keeps the values above. |
| at_the_hub | [object] | What only the hub's own computer can do. |
| at_the_hub[].ability | string | What it is. |
| at_the_hub[].command | string | The command or the variable there. |
| at_the_hub[].why | string | Why the page cannot. |
| text | string? | With `format=text`. |

### Shape `HostUpdate`

An update of Tether on Macs, one after the other. A Mac at work also has `from` (the version it had) and `stage`; one that failed also `down`, whether it is out of the fleet since. A machine that only runs workers is one row: `workers` lists its hosts, each with `id` and `name`, and `shared_installation` is `true` when workers of another supervisor there run from the same installation.

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| id | string | The id of the update. |
| version | string | The version. |
| started_at | integer | When it was asked for, in seconds since 1970. |
| settled | boolean | Whether the hub is through with it. |
| hosts | [object] | The Macs in their order. |
| hosts[].id | string | The Mac's id. |
| hosts[].name | string | Its name. |
| hosts[].result | string | `waiting`, `working`, `updated`, `current`, `newer`, `failed`, `skipped`, `refused`, `unknown` or `not_started`. |
| hosts[].reason | string? | Why it is not updated, in a word. |
| hosts[].message | string? | The same in a sentence. |
| text | string? | With `format=text`. |

### Shape `AlertDestinations`

Where the hub sends alerts.

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | What a change sends back. |
| destinations | [object] | The destinations. |
| destinations[].name | string | Its name. |
| destinations[].type | "slack"\|"webhook" | What kind it is. |
| destinations[].events | [string] | The alerts it gets. |
| destinations[].private | boolean | Whether it may be on a private address, which only the hub's computer allows. |
| destinations[].url | "set" | It has an address, which is not shown. |
| destinations[].secret | "set"\|"not set"\|"local_only" | Whether it has a secret; `local_only` when that is in a file on the hub's computer. |
| destinations[].state | "unused"\|"delivered"\|"failing" | What became of the last alert. |
| destinations[].last_error | map\|null | The last failure while it fails: `at` (seconds since 1970) and `reason`. |
| destinations[].last_delivered | integer\|null | When it last took one, in seconds since 1970; `null` since the hub started. |
| events | [object] | The alerts there are. |
| events[].name | string | Its name. |
| events[].lasting | boolean | Whether it lasts until its cause is gone. The others are sent once. |
| most | integer | How many destinations there may be. |
| text | string? | With `format=text`. |

### Shape `LaunchDefaults`

What launches of apps get without asking, by name.

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | What a change sends back. |
| apps | [object] | The apps. |
| apps[].app | string | The bundle or package id. |
| apps[].arguments | [string] | The names of its launch arguments. |
| apps[].variables | [string] | The names of its variables. |
| apps[].from_hub | [string] | The names of variables whose values the hub reads from its own environment. They can be taken away on the page and not changed. |
| most_apps | integer | How many apps there may be. |
| most_variables | integer | How many variables each may have. |
| text | string? | With `format=text`. |

### Shape `DevicePools`

Which device tokens reach which Macs.

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | What a change sends back. |
| configured | boolean | Whether there are rules. Without, every device token reaches every Mac that lends devices. |
| pools | [map]\|null | The rows as they are in [the file](fleet-configuration.md#device-pools): `mac`, `mode`, `tokens` and more. `null` while the hub refuses the file. |
| names | map | Names for groups of Macs. |
| macs | [object] | The Macs of the fleet, for the ids in the rows. |
| macs[].id | string\|null | What `mac` in a row says; `null` for a Mac of an account whose token has ended or whose owner is no administrator any more, which no row can name. |
| macs[].host | string | Its id in the fleet. |
| macs[].name | string | Its name. |
| macs[].mode | string\|null | What it runs as: `shared`, `agents_only` or `single_use`; `null` while the hub has not heard it. |
| tokens | [object] | The device tokens that work now, for the ids in the rows. |
| tokens[].id | string | What `tokens` in a row says. |
| tokens[].name | string\|null | Its name. |
| tokens[].person | string\|null | Its owner's name. |
| problems | [string] | What of the rules has no effect now, a sentence each. |
| text | string? | With `format=text`. |

### Shape `SignInLinks`

Who signs in through the sign-in proxy.

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| version | string | What a change sends back. |
| links | [object] | The linked accounts. |
| links[].email | string | The account's address. |
| links[].role | string | Its role. |
| links[].issuer | string | Who vouches for the person. |
| links[].subject | string | Who the person is there. |
| links[].linked | integer | Since when, in seconds since 1970. |
| issuer | string\|null | Whom a new link is for; `null` without a sign-in proxy that works. |
| removed_people | integer | How many people who were removed cannot come back through the proxy. |
| removed_people_full | boolean | Whether that list is full. |
| text | string? | With `format=text`. |
