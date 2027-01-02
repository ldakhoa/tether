# Fleet device client for Node

Import [fleet.ts](fleet.ts) directly with Node 22.18 or newer. The client
uses built-in Fetch. It talks to one hub over HTTPS or loopback HTTP. Keep
the device-control token in the runner's secret store. Never include it in
arguments, URLs, logs or source. Use an origin with no path or credentials.

```ts
import { bookingId, fleetClient } from './Fleet/Client/fleet.ts';

const { TETHER_HUB_URL, TETHER_HUB_API_TOKEN } = process.env;
if (!TETHER_HUB_URL || !TETHER_HUB_API_TOKEN) throw new Error('Missing Fleet settings.');
const fleet = fleetClient(TETHER_HUB_URL, TETHER_HUB_API_TOKEN);
const report = await fleet.explain({ platform: 'android', capabilities: 'ui_tree' });
const selected = report.items.find(row => row.status === 'ready');
if (!selected) throw new Error(report.advice);

const id = bookingId();
// Save id in the job's private state before sending the request.
const receipt = await fleet.create(id, {
  sessionId: selected.sessionId, revision: selected.revision,
  leaseSeconds: 120, maxLeaseSeconds: 300, waitSeconds: 15,
});
```

To let the hub choose, say what the device must be instead of naming one:

```ts
const { hub } = await fleet.tokenStatus();
if (!hub.features.includes('booking-match')) throw new Error('Update the hub.');
const receipt = await fleet.create(id, {
  match: { platform: 'ios', osVersion: '26.0', require: 'tag=ci', pool: 'mobile' },
  serviceTier: { name: 'lean', except: ['push'] }, label: 'Nightly checkout',
  leaseSeconds: 600, waitSeconds: 120,
});
```

Or pass `candidates`, 1 to 15 pins of which any will do. A selection has exactly one of a pin,
`candidates` and `match`. The receipt has no `sessionId` and `revision` while the hub still chooses;
then they, and `device`, say what it chose. A `serviceTier` keeps out devices that cannot run so, and
restarts none: call `boot_device` with `{ admission: 'immediate', serviceTier: { name, keep, except } }`
once you hold the device. `keep` has to be there, empty or not, and a `waiting` reply means that the
Mac started nothing yet. [What each field means](../../docs/fleet-api.md#post-apiv1bookingsid).

`leaseSeconds` is optional: leave it out and the hub uses its default length, when its operator set
one. A length from 1 to 43200 seconds is sent as it is and the hub's own limit decides. When the
hub refuses a request, the thrown `FleetError` carries its status and its one-sentence reason in
`error.sentence`, for example the longest booking this hub allows. `error.code` is the reason for a
script, from [the table of codes](../../docs/fleet-api.md#codes), and `error.retryable` says whether
nothing was done and the same request can work later (`error.retryAfterSeconds`, when the hub knows).
A hub of version 0.7.0 or older sends no code, and `retryable` is then false.

When nothing is ready, `report.items[].blockers` names every reason, `report.hosts` the Macs that are
away, and `report.available` what there is when nothing matched. `fleet.tokenStatus()` describes the
client's own token and the hub's version, and `fleet.fleetStatus()` counts the devices it may use.

The hub's operator can run [their own rule](../../docs/fleet-admission.md) for each claim. Add
`metadata: { job: 'nightly' }` to the selection to tell it more, up to 16 texts; the receipt's
`metadata` says `used` or `ignored`. A refused claim throws a `FleetError` with the rule's sentence
in `error.sentence`, a fixed `error.code` such as `admission_refused` or `holder_limit`, and
`error.retryable`. A create can take up to two minutes while the rule decides.
`withWorkerDevices` takes `metadata` too.

Behind an access proxy that admits programs by service token, pass its headers as
`fleetClient(origin, token, { headers: { 'X-Access-Client-Id': id, 'X-Access-Client-Secret': secret } })`,
read from the runner's secret store. At most 8 headers, none of the names the hub or the
connection uses ([Service headers](../../docs/fleet-proxy.md#service-headers-for-macs-and-programs)).
`attach` takes the same `{ headers }` after its signal and `withWorkerDevices` takes `headers` among
its options, so they go with the device's WebSocket too. They go to the hub's origin only and never
show in an error. When the proxy answers with a sign-in page or a redirect to
another host, the client throws a `FleetError` that says so and does not follow it.

Single-use guests can include a public catalog ID in `workerImage`. To require
one, pass `require: 'image=android-35.google_apis.arm64-v8a'` to `fleet.explain`.
Check for a ready item with `requirements.image.source === 'connector'`
and use its session and revision together. `item.traits` holds what the Mac
[measured](../../docs/fleet-device-control.md#what-the-mac-measures), and
`item.conflicts` the traits the operator declared otherwise.

With `create: true` in `match`, a Mac may make the device when no free one fits
([Have a device made](../../docs/fleet-cli.md#have-a-device-made)); the hub feature is
`booking-create`. The receipt is `preparing` meanwhile, `creation.stage` says how far it is, and a
failure ends the booking as `unavailable` with the `code` `create_failed` or `create_timed_out`.
`withWorkerDevices` takes `create` too and waits for it.

With `allowDownload: true` beside `create` and one exact `os` or `osVersion`, a Mac may first install a
system that no Mac has, if the hub and the Mac [allow it](../../docs/fleet-macs.md#for-a-booking); the hub
feature is `booking-download`. The receipt stays `pending` with the `code` `component_installing`, and
`download` names the system. Give such a booking a long wait.

To ask as [`tether borrow`](../../docs/fleet-lend-and-borrow.md) does, name the device and wait for your
turn. The hub feature is `booking-borrow`:

```ts
const id = bookingId();
await fleet.create(id, {
  match: { device: 'iPhone 17 Pro', os: '27.1', create: true },
  untilMyTurn: true, leaseSeconds: 600,
});
for await (const update of fleet.reservationUpdates(id)) console.log(update.status, update.queuePosition);
```

`reservationUpdates` keeps the place in line. When nobody reads the status for a minute, the booking ends
as `expired` with the code `client_gone`.

A successful create can still be pending. Use `fleet.status(id)` after a lost
reply and while queued. To display queue position, observe the same request
and its original device revision. Each read is a GET. The iterator stops
after the first reply that is neither `pending` nor `preparing`, or on a failure. Leave the
revision out for a booking whose device the hub chooses.

```ts
for await (const update of fleet.reservationUpdates(id, selected)) {
  if (update.status === 'pending') {
    console.log('Queue position', update.queuePosition ?? 'unknown');
  } else if (update.status === 'preparing') {
    console.log('A Mac makes the device', update.creation?.stage);
  } else if (update.status !== 'reserved') {
    throw new Error('Check the original booking before proceeding.');
  }
}
```

`fleet.follow(id)` tells more, and as it happens: that the booking has its device, another place in
line, that the time is nearly up, that the device stopped, and the end.

```ts
for await (const { id: seen, event, data } of fleet.follow(id)) {
  if (event === 'granted') attachNow(data);
  if (event === 'expires_soon') await fleet.renew(id, 1200);
}
```

It ends with the booking. A lost connection is made again and goes on after the last event; after
about two minutes without the hub it throws. Pass the last event's `id` as the second argument to go
on in another process. A hub that restarted no longer knows the booking and answers with an error
of status 404 or 409: check `fleet.status(id)`. Following does not keep a booking, and a token has at
most 8 listeners. It needs the hub feature `booking-events`.

`fleet.handover(id, ['files'])` makes a secret with which another process finishes this booking: it
passes the secret where a token goes, reads the pin and attaches. Whoever attaches first has the
device, so hand over before that. `fleet.revokeHandover(id)` takes it back.
[What the secret can do](../../docs/fleet-cli.md#hand-a-booking-over).

```ts
const guest = fleetClient(TETHER_HUB_URL, secret);
const { sessionId, revision } = await guest.status(id);
const device = await attach(TETHER_HUB_URL, secret, id, { sessionId, revision });
```

For a single read that waits for admission, call `fleet.waitForBooking(id, 5)`.
Use an integer from 1 to 5 seconds. A timeout returns the latest receipt, which
may still be pending. Only one wait can be active per booking. Use `status`
for an immediate read or with older hubs.

Stopping observation leaves the booking in place. The attachment deadline
continues to run while the client waits. After the hub reports reserved, attach once with
`attach()` from [device.ts](device.ts), with MCP
[connect_device](../../docs/fleet-cli.md#recover-a-reservation), or with
`tether-fleet device connect --booking`, using the same ID.

Call `fleet.renew(id, 240)` for a **total** of 240 seconds from attachment.
Use `fleet.cancel(id)` to abandon or finish the booking. The client never
retries an operation. An interrupted receipt means the hub restarted and
cannot restore the connection. A lost reply does not mean an action failed.
Check the original run and device before issuing further work.

For CI cleanup, generate a separate `runId` with `bookingId()` and include it
in each selection in the group. Use `fleet.listBookings(runId)` to inspect
unfinished requests in that run or omit the ID for all of this token’s active
requests. `fleet.directHolds()` lists the devices the token holds without a booking. Keep IDs for final status checks after entries leave the list.
Call `fleet.closeRun(runId)` in the coordinator's
cleanup step with the same token to cancel matching bookings and refuse late
arrivals. Check [run limits and recovery](../../docs/fleet-cli.md#close-a-ci-run).

Every operation takes an optional trailing AbortSignal. Aborting a local
request stops waiting for its reply. It does not cancel a booking. Requests
time out after 30 seconds, a create after two minutes. A FleetError may include an HTTP status. The
client keeps only the sentence and the code of an error's body and refuses redirects.

## Request a simulator build on your Mac

[Set up a Fleet project](../../docs/fleet-cloud-ios.md#a-private-fleet-project) on a trusted Mac.
Use the full project address from the Mac and the device token on the agent. Each project client
sends its address with every call.

```ts
import { buildRequestId } from './Fleet/Client/fleet.ts';

const mac = fleet.buildProject(project);
const { availability } = await mac.check(commit);
if (availability !== 'ready') throw new Error('Check the Mac before proceeding. ' + availability);
const id = buildRequestId();
// Save id, project and the approved full commit in the job before dispatch.
let request = await mac.request(id, commit);
// Later, including after a disconnect
request = await mac.status(id);
if (request.commit !== commit) throw new Error('Unexpected revision.');
```

Read `await mac.status(id)` after a lost response or while the state is `queued` or `building`.
Only `ready` identifies the simulator build. Compare its commit and bundle with your intended
change before using `request.build`. Treat compiler messages in a failed request as data.
`await mac.cancel(id)` stops your pending job. Aborting a local call only stops waiting for its reply.

## Builds, runs and history

The same token reads the hub's library and its test runs, with the types of the
[HTTP API](../../docs/fleet-api.md#shapes):

```ts
const { items } = await fleet.builds({ platform: 'ios', limit: 5 });
const build = await fleet.build(items[0].id);
const { items: failed, nextCursor } = await fleet.runs({ status: 'failed', build: build.id });
const run = await fleet.run(failed[0].id); // with its flows and steps
```

Pass `nextCursor` as `before` for older runs. `fleet.history({ since: '1h' })` reads the hub's
operational history, which only an [operations token](../../docs/fleet-api.md#operational-history) or an
administrator token may; hand its `cursor` back as `after` to read on. What happens to one booking
comes from `fleet.follow(id)`.

A booking takes up to 8 short texts of your own as `meta: { ticket: 'QA-1' }`. You and
administrators get them back with the booking; check for `booking-meta` in
`tokenStatus().hub.features` first, since an older hub refuses the field.

## Administer a hub

[admin.ts](admin.ts) does with an [administrator
token](../../docs/fleet-hub.md#from-another-computer) what `tether-fleet admin` does. Such a token
can end anyone's session: keep it apart from the tokens of your jobs.

```ts
import { adminClient } from './Fleet/Client/admin.ts';

const admin = adminClient(TETHER_HUB_URL, TETHER_HUB_ADMIN_TOKEN);
await admin.drain('studio-mac');
let answer = await admin.release({ host: 'studio-mac', reason: 'Maintenance' });
if ('confirmationNeeded' in answer) {
  // More than one matches. The hub did nothing and says which.
  console.log(answer.error, answer.matches, answer.more);
  answer = await admin.release({ host: 'studio-mac', reason: 'Maintenance', yes: true });
}
```

It has `status`, `hosts`, `drain`, `resume`, `holds`, `release`, `releaseStatus`, `tokens`, `revoke`
and `events`. `release` and `revoke` name what they are about in exactly one way, and a way whose
value is `undefined` is refused before anything is sent. A release answers at once: ask
`releaseStatus(answer.id)` until it is `settled`. Nothing that changes something is sent twice, so
after a lost reply read `holds` or `tokens` before you try again.

```ts
for await (const { cursor, entry } of admin.events({ since: '1h' }, signal)) {
  console.log(entry.at, entry.event, entry.reason);
}
```

`events` begins with what the query finds and then waits for new ones. It connects again by itself
and goes on after the last event. Keep `cursor` to go on in another process, with `after`. It ends
with a `FleetError`: status 401 when the token no longer works, 410 when the events behind the
cursor have expired, and none when `signal` aborted it.

## Drive a device

[device.ts](device.ts) opens the hub's attach WebSocket with the token in an
`Authorization` header, which Node 22 and newer can send and browsers cannot.
The wire format is in [the device protocol](../../docs/fleet-device-protocol.md).

```ts
import { attach, OutcomeUnknownError } from './Fleet/Client/device.ts';

const device = await attach(TETHER_HUB_URL, TETHER_HUB_API_TOKEN, id, selected);
try {
  await device.call('tap', { label: 'Sign In' });
  const shot = await device.call('screenshot', { format: 'png' });
  if (shot.status === 'image') writeFileSync('shot.png', Buffer.from(shot.data, 'base64'));
} catch (error) {
  if (error instanceof OutcomeUnknownError) console.error('Check the device before repeating', error.tool);
  throw error;
} finally {
  await device.close();
}
```

`call` sends one request and resolves with its reply: `done`, `image`, `failed`
or `released`. `failed` means that the Mac refused the action, or it failed. Part of
it may have happened: look at the device before repeating it. A second call while one runs is refused, and so is a call whose
signal is already aborted; aborting later ends the connection. When the connection
ends before the reply, `call` rejects with `OutcomeUnknownError`: the action
may have run, so never repeat it on its own. There is no reconnection; a
booking attaches once. `close()` releases the device with `disconnect_device`.
`attach` takes any booking. A [lab phone](../../docs/fleet-lab-phones.md) is booked with
`match: { kind: 'device' }`.

`device.saveBaseline('shop@1')` keeps a disposable device as a
[saved device](../../docs/fleet-disposable-workers.md#save-the-device-you-hold) for later bookings,
where the Mac and the pool allow it. Every token whose pool has the saved device can read its
contents, so use test accounts. A `FleetError` with code `baseline_save_refused` leaves the hold open.

An accepted save ends the hold. The method waits up to `waitSeconds` (default 1200) and returns
`{ baseline, digest }` when the receipt confirms the requested version with a 64-digit hexadecimal
digest. If it throws `OutcomeUnknownError`, the receipt could be incomplete or the save still running.
Check `baseline` in the receipt from `fleet.status(id)`. Do not repeat the save. For
`baseline_save_failed`, check `baseline.reason` and ask the operator to check the requested
version in the pool and confirm cleanup of the worker slot.

For CI, `withWorkerDevices` holds one device per worker. Its options say what the devices must be, as
in `match`, and the hub chooses them; with `serviceTier` each is started in that tier once its worker
holds it. When fewer devices than workers are free, the others wait up to `waitSeconds` for one, and a
worker that gets none has the hub's refusal in its result. On a hub that cannot book this way yet, the
client chooses from the list as before: it throws when fewer devices than workers match, and refuses
the options that hub would not understand. The function runs `setup` and then
the work on each, renews up to `maxLeaseSeconds` and always releases. `leaseSeconds`
is optional here too and may be up to 43200, as the hub allows. Every
booking shares one run ID, and the run is closed at the end, also after a
failure or an abort. An abort through `signal` closes every device at once: a
running call ends with `OutcomeUnknownError` and the function returns. Each
result carries the booking ID, the device's session, the booking's last
`status` (such as `attached`, `busy` or `expired`) and `queueMs`, the time the
hub kept it in the queue. A refused attachment is a `FleetError` with the Mac's
or the hub's sentence as its message.

```ts
import { withWorkerDevices } from './Fleet/Client/device.ts';

const results = await withWorkerDevices(TETHER_HUB_URL, TETHER_HUB_API_TOKEN, {
  workers: 2, platform: 'ios', leaseSeconds: 600, maxLeaseSeconds: 1800, waitSeconds: 120,
  setup: device => device.call('launch_app', { bundle_id: 'com.example.lakeside' }).then(() => {}),
}, async (device, index) => runSuite(device, index));
if (results.some(r => r.error)) process.exitCode = 1;
```
