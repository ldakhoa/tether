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

Two exceptions: a viewer who asks for [readiness](#get-apiaccountreadiness) gets `403`, and so does
every member but an administrator who asks for [components](#components).

The first two columns of the table assume that a request without a token which changes something
carries the hub's own `origin`. Without it the answer is `403`, signed in or not.

An expired token counts as revoked. Account addresses take no token, except for
[your own favorites and saved views](#your-favorites-and-views-from-a-script). The device, booking
and session routes answer `401` to any request with a cookie or an `origin` header, even with a
good token. The operational history answers `403` to a token with another site's `origin`.

`retry-after` is a number of seconds, the same as `retryAfterSeconds`. It comes with `429` for sign-in and account changes, and
with the `503` of an upload, the first download of a build and a device inspection read when the
hub has no turn for them (2 seconds). It also comes with the `503` for booking a device whose Mac is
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
| `service_tier_unavailable` | none | no | The Mac does not start simulators with the service tier asked for. Nothing was started. |
| `watching_off` | none | no | The Mac's owner turned live views off. |
| `nothing_kept` | 409 | no | The device was booked with retention `none`: the hub and the Mac store and share nothing of it. |
| `too_many_builds` | none | yes | The Mac installs as many builds as it takes at once. Nothing was sent to the device. |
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
| `installs_off` | none | no | The hub or the Mac does not allow installing this runtime or image. `by` says which. |
| `install_failed` | none | yes | The installation of the runtime or image failed. The tool's output is on the Mac. |
| `install_timeout` | none | yes | The installation did not finish within its time limit and was stopped. |
| `insufficient_disk` | none | no | The Mac has too little free disk space for what was asked: a runtime or image, a build, a recording or a copied file. |
| `licence_not_accepted` | none | no | The Android image asks for a license that nobody accepted on the Mac. |
| `tools_missing` | none | no | Xcode or the Android SDK's command-line tools are missing on the Mac or do not answer. |
| `remove_failed` | none | yes | The removal of the runtime or image failed. The tool's output is on the Mac. |
| `component_stopped` | none | yes | The installation or removal was stopped on the Mac. A removal that had begun may still finish. |
| `state_unusable` | none | no | The folder on the Mac for the records of installed runtimes and images cannot be used. |
| `usage` | none | no | The command or its settings are wrong. Nothing was sent. |
| `local_port_in_use` | none | no | Another program on this computer listens on the local port asked for. No rule was made. |
| `hub_unreachable` | none | yes | The client could not connect to the hub. Nothing was sent. |
| `connection_lost` | none | no | The connection to the hub broke before its answer arrived. Look before you repeat a change. |
| `no_session` | none | no | This machine holds no such device session. |
| `session_busy` | none | yes | Another action runs on the held device. Nothing was sent. |
| `confirmation_needed` | 409 | no | The request fits more than one hold or token, which the answer lists. Nothing was done. Send `yes` to do it. |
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

## Builds

Names, labels and version numbers take up to 100 characters on one line.

### `POST /api/v1/builds`

Uploads a build. For iOS send a simulator app, or an app signed for real devices, in a `.app.zip`,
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
| label | string | A display label for the build. |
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
name it. Creating a run, its heartbeat, its test cases and a `finish` without a message are taken.

### `POST /api/v1/runs`

Starts a run. Repeating the call starts another run: nothing in the request names the run.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 201 | The run was started. |
| 400 | No client, no flows or more than 500, a CI link that is not `http` or `https`, or a service tier the hub does not know. |
| 404 | No such build. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| client | string | Who is running, up to 200 characters. |
| flows | [object] | 1 to 500 flows, in the order they will run. |
| flows[].name | string | The flow's name, up to 500 characters. |
| flows[].file | string? | The flow's file, up to 500 characters. |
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
| steps[].selectorPath | string? | Where the selector is in the flow file; used to offer a repair. |
| steps[].suggestions | [object]? | Up to three repairs. |
| steps[].suggestions[].yaml | string | A replacement selector. |
| steps[].expectations | [object]? | For a failed touch: the checks that failed. |
| steps[].expectations[].group | "appear"\|"gone" | Which list the check came from. |
| steps[].expectations[].entry | integer | The check's number in it, 1 to 64. |
| steps[].expectations[].before | boolean | Whether it held before the touch. |
| steps[].expectations[].numeric | boolean | Whether it compared a number. |
| steps[].expectations[].line | integer? | The line of the flow file that holds the check. |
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
running, with the test cases found. It works once; the second call is refused.

**Callers:** admin, developer, qa, write token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The cases were added. |
| 400 | None, or more than 500. |
| 409 | The run is not waiting for cases. |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| flows | [object] | 1 to 500 cases. |
| flows[].name | string | The case's name, up to 500 characters. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| ok | boolean | Always `true`. |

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
`password`, `sign_out_others`) are counted for each network address and email address: after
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
| password | string | At least 8 characters and at most 1,024 bytes. |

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
tokens keep working.

**Callers:** members.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | Done. |
| 400 | The new password is too short or too long. |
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
| password | string | At least 8 characters. |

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
| serviceTier | "stock"\|"lean"\|"slim"? | Only devices whose Mac takes a start with this tier. An Android emulator has one tier and always matches. |
| pool | string? | Only devices of the Macs the operator gave [this name](fleet-device-control.md#name-groups-of-macs). |
| form | "phone"\|"tablet"\|"foldable"\|"watch"\|"tv"\|"headset"? | The form factor, as the Mac [measured](fleet-device-control.md#what-the-mac-measures) it, or the operator declared it. |
| imageTag | string? | The kind of system image a disposable Android device was made from, such as `google_apis`. |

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
for it. The same device on several workers is one row, and nothing names a Mac.

It takes the filters of [`GET /api/v1/devices`](#get-apiv1devices), which mean the same here. A
device that does not exist has no tags, and a worker whose pool lends only devices with certain tags
is left out.

Each of `items` has `platform` (`iOS`, `iPadOS` or `android`), `kind`, `modelKey`, `name` (the
device's `model` once it exists), `osVersion` and `image` (its `workerImage`), all strings; `form`,
`abi` and, for Android, `imageTag` when they are known (strings); `workers`, how many connected
workers could make it, and `open`, how many of them have no device now (integers). An answer holds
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

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| items | [object] | The devices, by platform and model, each once. |

### `GET /api/v1/devices/explain`

Says whether a claim would work now, and why not. It claims nothing. It also takes every filter
of the list, which then count as requirements. `require` names labels as `key=value`, separated by
commas: `form`, `abi`, `image`, `gpu`, `modelKey`, `network` (any text), `retention` (`discarded`
or `kept`), `metro`, `adb`, `play_services` (`yes` or `no`) and `isolation` (`single_use`, `host` or
`vm`, which no device meets). `tag=<name>` asks for a tag and may be
given up to 16 times, for example `tag=ci,tag=nightly`; the device needs all of them. The tags of
an ordinary device are what its Mac says of it, not something the hub's operator vouches for, unless
an administrator gave them [from the hub](fleet-macs.md#tags-from-the-hub). The `tag` entry in
`requirements` then also has `sources`, as `tagSources` below, and its `source` is `operator` when a
tag asked for comes from the hub alone.

What the Mac [measured](fleet-device-control.md#what-the-mac-measures) of `form`, `abi`, `gpu`,
`modelKey` and `retention` comes before a declaration. Where the operator's profile says something
else, the device meets neither value, and the label's `requirements` entry also has `declared` (the
operator's value) and `conflict` (`true`). A label nobody reported gives `unreported`, as with a Mac
from before these traits.

When no device meets the requirements and a Mac could make one that does, the answer has `creatable`:
at most 20 objects with `platform`, `kind`, `model`, `osVersion` (strings) and `open` (boolean: whether
a slot for it is open now). Book such a device with [`match.create`](#post-apiv1bookingsid). When no
Mac has the system, `advice` names it: only a Mac's operator can install one.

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

### `GET /api/v1/devices/:sessionId`

Claims one device. A WebSocket. After the upgrade the connection speaks
[the device protocol](fleet-device-protocol.md). Closing it lets the device go. With `wait` the
claim queues for that many seconds, in the order claims arrive. Without it the hub refuses a busy
device at once, unless the operator set [`queue-wait`](fleet-configuration.md#how-long-a-request-waits):
then the claim queues for that long. A client that means not to wait on such a hub sends the header
`tether-no-wait: 1`.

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

### `GET /api/v1/lease/channel`

The second connection of a hold, which carries [files and ports](fleet-files-and-ports.md) and
[commands in an emulator](fleet-device-control.md#run-a-command-in-an-emulator). A WebSocket. The `lease_channel` tool on the claim's own connection answers a `key` and what it
allows; open this address with the same token and the key in the `tether-lease-key` header. A key
works once, and a hold has one channel at a time. The hub answers `504` when the Mac does not
open its end.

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
Repeating a call with the same id never books twice. A receipt is kept for an hour. The hub
remembers bookings for the token that made them, and no other token can see them. After a restart
a booking from before answers only `status` and `code`, both `interrupted` (or `409` to attach, to
renew, to its events and to a handover).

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

### `POST /api/v1/bookings/:id`

Books a device, or returns the receipt when the same body is sent again. The answer comes before
the device is reserved: read the booking until `status` is `reserved`. `pending` and `preparing` both
mean that it is not over.

**Callers:** device token.

**Status**

| Status | Meaning |
| --- | --- |
| 200 | The receipt. |
| 400 | A bad id or body, no length and no `lease-default` (`no_default_length`), longer than the hub books a device for (`lease_too_long`), or a `waitSeconds` longer than [`queue-wait-max`](fleet-configuration.md#how-long-a-request-waits) (`wait_too_long`). |
| 403 | [The operator's program refused](#refused-claims). Or `match` asks for real devices and the hub has no [device pools](fleet-configuration.md) (`pool_refused`). |
| 404 | No device with that revision, or none of the candidates. |
| 409 | Another body for this id (`changed`), its run was closed (`run_closed`), no device is what the booking asks for (`requirements`), or a Mac did not report something it asks for (`unreported`). |
| 503 | [The operator's program gave no decision](#refused-claims), and the id can be used again. Or the booking queues for nothing and the device's Mac, or one that may have a device that fits, is not connected (`host_offline`) or lost the platform (`platform_unavailable`). |

**Body**

| Field | Type | Meaning |
| --- | --- | --- |
| sessionId | string? | The device. Send it with `revision`, or one of `candidates` and `match` instead. |
| revision | string? | Its revision. |
| candidates | [object]? | 1 to 15 different devices, any of which will do. |
| candidates[].sessionId | string | The device. |
| candidates[].revision | string | Its revision. |
| match | object? | What the device must be. Every field given has to hold, and a device whose Mac says nothing about a field does not match it. |
| match.platform | string? | `ios` or `android`. |
| match.kind | string? | `simulator`, `emulator` or `device`. Only `device` books a [lab's real phone](fleet-lab-phones.md), and only from a pool that lends them. |
| match.model | string? | The device model. |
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
| serviceTier | object? | The [services](fleet-device-control.md) the device has to run with. A device that cannot is not taken: only simulators have tiers, and one made from a baseline keeps the tier it was saved with. The hub does not restart the device; send the same `serviceTier` with `boot_device` once you hold it. |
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
| require | string? | What the device must be, written as `require` of `explain`, whichever way the booking names it. Checked when the booking is made and when it gets a device it waited for; tags the hub's operator changes meanwhile count at once. |
| metadata | map? | Up to 16 texts for the [operator's program](fleet-admission.md#tell-the-program-more), and for nothing else. A repeated call may change it. |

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
to read the booking and its events, attach it, use the device, renew it within `maxLeaseSeconds`
and cancel it. It is good for nothing else, and cannot be handed on.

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
| allow | [string]? | What the other may do with the device's [lease channel](fleet-files-and-ports.md): `files`, `ports`, `adb`, `commands`. Nothing unless you say so. Installing an app still needs what it needs from you. |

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
| items[].queueMs | integer\|null | As in a receipt. |
| items[].attachMs | integer\|null | As in a receipt. |
| items[].maxLeaseSeconds | integer | As in a receipt. |
| items[].leaseSeconds | integer\|null | As in a receipt. |
| items[].attachBy | integer\|null | As in a receipt. |
| items[].label | string\|null | As in a receipt. |
| items[].agentLabel | string? | As in a receipt. |
| items[].meta | map? | As in a receipt. |
| items[].handover | "open"\|"attached"\|null | As in a receipt. |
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
| outcomes | map? | With `since`: how many ended in each way. |
| refusals | map? | With `since`: how many were refused, for each reason. |
| totalGrantedMs | integer? | With `since`: time devices were held, in all. |
| grantedMs | Percentiles? | With `since`: time a device was held. |
| queueMs | Percentiles? | With `since`: time in the queue. |
| attachMs | Percentiles? | With `since`: time to attach. |
| readyMs | Percentiles? | With `since`: time until the Mac was ready. |
| firstReplyMs | Percentiles? | With `since`: time to the first reply. |
| bootReplyMs | Percentiles? | With `since`: time to the first boot reply. |
| firstFrameMs | Percentiles? | With `since`: time to the first picture. |

## Operational history

What the hub keeps about its Macs and bookings, for whoever runs it
([running the hub](fleet-operations.md#operational-history-over-https)). An administrator reads it
from a signed-in browser, any other program with an operations token. An administrator token reads
the events and the usage. The `GET` routes change nothing; a hub that cannot read its history
answers `503`. Only a signed-in administrator can hand over a booking.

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
| entries | [map] | Each has `sequence`, `at` (seconds since 1970) and `event`, and what applies of `connection`, `mac`, `label`, `booking`, `device`, `actor`, `reason`, `number`, `repeated`, `pool`, `slot`, `baseline`, `counts` and `keys`, as [the hub's guide](fleet-hub.md#recent-hub-events) says. |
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

`kind` is the name of an alert, or one of three that raise none: `mac.drained` (`count` bookings wait
on the paused Mac), `device.unavailable` and `alert.failed` (`label` is the destination's name).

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
| items[].baseline | string\|null | The baseline whose started devices are missing, or the `create` target whose open slots are, for `pool.below-target`. |
| items[].count | integer\|null | Bookings, GiB free, days left or missing devices, by `kind`. |
| items[].reason | string\|null | Why, as the Mac or the hub says it. |
| items[].since | integer\|null | Since when, in seconds since 1970; `null` when the hub does not know. |
| items[].action | object | What to do about it. |
| items[].action.kind | "guide"\|"resume" | Read a guide, or [let agents use the Mac again](#post-apihostshostresume). |
| items[].action.anchor | string? | The guide and its heading, as in `fleet-macs.md#adding-macs`. |
| now | integer | The hub's clock. |

### `GET /api/operations/usage`

What finished bookings used, as `tether hub usage` counts it. Refusals are counted per token, so
the groups hold them only with `by=token`.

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
| by | "mac"\|"member"\|"token"\|"model"? | What to group by; `mac` by default. |
| format | "json"\|"csv"\|"text"? | `json` (default), comma-separated values, or JSON with `text`. |

**Reply `200`**

| Field | Type | Meaning |
| --- | --- | --- |
| since | integer | Where the figures start, in seconds since 1970. |
| by | "mac"\|"member"\|"token"\|"model" | What the groups are. |
| minimumSamples | integer | Samples a percentile needs. |
| refusalReasons | map | How many bookings were refused, for each reason. |
| total | object | Everything together. |
| total.key | string\|null | `null`. |
| total.bookings | integer | Finished bookings. |
| total.device_ms | integer | Milliseconds devices were held. |
| total.refusals | integer | Refused bookings. |
| total.queue_ms | Percentiles | Time in the queue. |
| total.connect_ms | Percentiles | Time until the device was ready. |
| groups | [object] | One entry per group. |
| groups[].key | string\|null | The id or model; `null` when a booking had none. |
| groups[].name | string\|null | The name the hub has for that id. |
| groups[].bookings | integer | Finished bookings. |
| groups[].device_ms | integer | Milliseconds devices were held. |
| groups[].refusals | integer | Refused bookings. |
| groups[].queue_ms | Percentiles | Time in the queue. |
| groups[].connect_ms | Percentiles | Time until the device was ready. |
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

Every setting of the running hub with the value in force. A secret, a path or a program is only
`set` or `not set`; its value, its length and its parts are in no reply.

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
| settings | [object] | One entry for each setting, variable and settings file. |
| settings[].key | string | Its name: a [setting](fleet-configuration.md), a variable or a file. |
| settings[].value | string | The value in force, or `set` or `not set`. |
| settings[].source | "default"\|"file"\|"variable"\|"option" | Where the value comes from. |
| settings[].applies | "live"\|"restart" | Whether a change applies at once or after a restart. |
| settings[].restart_needed | boolean | Whether the settings file has another value that waits for a restart. |
| file_refused | boolean | Whether the hub refuses the settings file as it is now, and keeps the values above. |
| text | string? | With `format=text`. |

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

Watches one view from a signed-in browser, with the hub's own `origin`. Four people watch a view
at once, two connections each. After the first message come the pictures, the steps, `lagged` when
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
| load.cpu | number\|null | Their mean processor use in percent. |
| load.memory | number\|null | Their mean memory use in percent. |
| load.level | "unknown"\|"calm"\|"busy"\|"overloaded" | The load of the busiest one in a word. |
| load.macs | integer | How many reported. |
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
| version_name | string | The version shown: an edit if there is one, else the file's. |
| build_number | string | The build number shown, likewise. |
| version_label | string\|null | A label shown beside the version, if one was given. |
| status_label | string\|null | The review status: `Backlog`, `In Progress`, `Done` or `Rejected`. |
| binary | object | What the file itself declares, whatever was edited. |
| binary.version_name | string | The version in the file. |
| binary.build_number | string | The build number in the file. |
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
| flows[].steps[].suggestions | [object] | Repairs offered, up to three. |
| flows[].steps[].suggestions[].yaml | string | A replacement selector. |
| flows[].steps[].suggestions[].patch | [object]? | A JSON Patch that applies it, on the last failed step of a product failure. |
| flows[].steps[].suggestions[].patch[].op | string | The operation, `replace`. |
| flows[].steps[].suggestions[].patch[].path | string | A JSON Pointer into the flow. |
| flows[].steps[].suggestions[].patch[].value | map | The new selector. |
| flows[].steps[].expectations | [object]? | The checks that failed, for the last step of a product failure. |
| flows[].steps[].expectations[].group | "appear"\|"gone" | Which list. |
| flows[].steps[].expectations[].entry | integer | The check's number. |
| flows[].steps[].expectations[].before | boolean | Whether it held before the touch. |
| flows[].steps[].expectations[].numeric | boolean | Whether it compared a number. |
| flows[].steps[].expectations[].line | integer? | The check's line in the flow file. |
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
| devices | [Device] | Its devices. |

`GET /api/fleet` adds two lists when there is something to say:

- `recently_removed`: the devices that left a connected Mac's list in the last hour, newest first, at
  most 64 for each Mac, until the hub restarts. Each has `id`, `name`, `model`, `platform`,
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

### Shape `DeviceRow`

A device as `GET /api/v1/devices` lists it. A Mac that is paused for agents, disposable workers and
device profiles add: `agentDraining` (an administrator paused it) or `updating` (Tether on the Mac
is being updated), each with `agentHeld` (booleans), `workerImage` (string), `baseline` (what
a disposable worker's device was made from, as [`GET /api/v1/baselines`](#get-apiv1baselines) lists
it, without `workers`), `keepsNothing` (`true` when a booking with retention `none` can have it),
`madeForBooking` (`true` for a device that was made for a booking of yours; only that booking can have
it) and `declared` (the operator's labels). `conflicts` (array of strings) names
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
| capabilities | [string] | What it can do. `files`, `ports`, `adb` and `commands` (both only on Android devices that are deleted with their hold) say what a hold's [lease channel](fleet-files-and-ports.md) can do. |
| tags | [string]? | Its tags, from its Mac and from the hub. Left out when it has none. |
| tagSources | map? | For each tag who gives it: `mac`, `hub` or both, in a list. Left out when the hub gives none. |
| traits | object? | What its Mac [measured](fleet-device-control.md#what-the-mac-measures) of it. A field it did not measure is left out, and so is `traits` when it measured nothing. |
| traits.abi | [string]? | The architectures it runs, its own first: `arm64-v8a` on Android, `arm64` on a simulator. |
| traits.gpu | string? | `hardware` or `software`. |
| traits.form | string? | `phone`, `tablet`, `foldable`, `watch`, `tv` or `headset`. |
| traits.modelKey | string? | Its model's one name on every Mac, such as `google/pixel-9`. `model` takes it too. |
| traits.retention | string? | `discarded` when it is deleted after one lease, otherwise `kept`. |
| serviceTiers | [string]? | A simulator's: the service tiers its Mac starts it with. Left out when the Mac takes all of them. |
| serviceExcept | boolean? | `true` when a booking may name features to turn off beside the tier (`except`). |
| pools | [string]? | The names the operator gave groups that its Mac is in. Left out when there is none. |
| watching | boolean? | `false` when nobody may open a live view of it; otherwise left out. |
| hostSystem | "linux-x86_64"\|"linux-arm64"? | What the machine that has it runs when that is not a Mac. |
| startSeconds | integer? | The longest a start of it may take, when its Mac allows more than the usual 360 seconds. |
| hidden | boolean | Whether the team hid it. |
| favorite | boolean | Whether the token's owner marked it. |
| requirements | map? | Only from `explain` and `readiness`: for each label asked, `actual` (or `null`; for `tag`, the list of the device's tags) and `source`: `connector`, `operator` or `unknown`. |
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

**Fields**

| Field | Type | Meaning |
| --- | --- | --- |
| kind | "booking" | Tells it from a [direct hold](#get-apiv1bookingsactive). |
| status | string | `pending`, `preparing` (a Mac makes its device), `reserved` (attach within 15 seconds), `attaching`, `attached`, `cancelling`, then `cancelled`, `ended`, `expired`, `busy`, `unavailable`, `revoked` or `unconfirmed`. |
| code | string\|null | While `pending`, what it waits for, such as `held` or `host_pressure`; once over, why it ended, such as `queue_expired`, `create_failed`, `attach_expired`, `hold_ended` or `ended_by_operator`. See the [codes](#codes). |
| label | string\|null | What you said the booking is for. |
| agentLabel | string? | The name the booking's `tether-agent-label` header gave. Left out of the answer to somebody the booking was [handed to](#post-apiv1bookingsidhandover). |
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
| serviceTier | object | The services of the device. |
| serviceTier.asked | object\|null | What the booking asked for. |
| serviceTier.asked.name | string | The tier. |
| serviceTier.asked.keep | [string] | Features left on. |
| serviceTier.asked.except | [string]? | Features turned off as well. |
| serviceTier.reported | string\|null | The tier the device runs with, as its Mac says. |
| serviceTier.confirmed | object\|null | What a `boot_device` of this booking started it with, like `asked`; `null` until one did. |
| handover | "open"\|"attached"\|null | Whether the booking was [handed over](#post-apiv1bookingsidhandover), and whether the other attached. |
| grant | string\|null | How the Mac answered the claim; `ready` when it granted it. |
| readyMs | integer\|null | Milliseconds until it was ready. |
| grantedMs | integer\|null | Milliseconds the device was held, once ended. |
| firstFrameMs | integer\|null | Milliseconds to the first picture. |
| firstReplyMs | integer\|null | Milliseconds to the first reply. |
| bootReplyMs | integer\|null | Milliseconds to the first boot reply. |
| queuePosition | integer\|null | Your place while `pending`. |
| waitSeconds | integer? | Only when the booking named no wait and the hub's [`queue-wait`](fleet-configuration.md#how-long-a-request-waits) gave it one: the seconds it queues. |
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
