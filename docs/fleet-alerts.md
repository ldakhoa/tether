# Fleet alerts

The hub can tell a Slack channel or a webhook when something in the [fleet](fleet.md) needs a
person: a Mac that went offline, a device that could not be cleaned up, a booking that waits too
long. Without an `alerts.json` it sends no alerts.

## Destinations

List the destinations in `alerts.json` in the hub's state folder. The file holds Slack's secret
URLs, so the hub reads it only when nobody but the hub's user can (`chmod 600 alerts.json`). An
administrator can also add, change, test and remove destinations on public addresses
[on the fleet page](fleet-hub.md#from-the-fleet-page), which writes this file.

```json
{
  "destinations": [
    {
      "name": "ops-slack",
      "type": "slack",
      "url": "https://hooks.slack.com/services/…",
      "events": ["*"]
    },
    {
      "name": "pager",
      "type": "webhook",
      "url": "https://alerts.example.com/tether",
      "events": ["mac.offline", "cleanup.unconfirmed", "certificate.due"],
      "secret_file": "pager.secret"
    }
  ]
}
```

| Field | What it is |
| --- | --- |
| `name` | Letters, digits and `-`, at most 64. Events and commands use it. |
| `type` | `slack` (an incoming webhook) or `webhook` (typed JSON). |
| `url` | An `https://` URL with a host name and a path. |
| `events` | The alerts it gets (see below), or `["*"]` for all of them. |
| `secret_file` | For a webhook: a file in the state folder (or an absolute path) with one line, the signing secret. Also `chmod 600`. |
| `secret` | For a webhook, in place of `secret_file`: the signing secret itself, one line of up to 512 bytes. The fleet page writes it here. |
| `private` | `true` to allow a destination on a private or loopback address, such as a receiver inside your network. Off by default, and set only in this file. |

The file may list at most 16 destinations and nothing else; a field the hub does not know is an
error. The hub reads the file when it starts and again within a few seconds of a change to it or to a
secret file, including a change of permissions. A file
it cannot use is refused as a whole: the hub keeps the destinations it had, records
`config.failed` with the reason `alerts-json`, and logs what is wrong without the URL.

## Alerts

| Alert | Lasts | When |
| --- | --- | --- |
| `mac.offline` | yes | A Mac of the fleet that has connected before has been gone for two minutes, counted from when it was last seen or, after a restart of the hub, from the start; `alert.cleared` when it is back. A Mac removed from the fleet, one whose token expired or was revoked, and a disposable worker that closed its link after its one job are not reported, also after a restart. A worker that went away or stopped answering is. A Mac still away when the hub restarts keeps its alert and is not announced back; one that has been removed or whose token ended loses it without a message. |
| `mac.refused` | no | The hub refused a Mac it knows because its token expired. A token the hub does not know is recorded as `worker.refused` without a name and alerts nobody. |
| `cleanup.unconfirmed` | no | A Mac could not confirm that a used device was cleaned up, or gave a cleanup up (`cleanup.abandoned`), so the device waits for a person (per device). The same for a [slot of a worker pool](fleet-operations.md#a-parked-worker-slot) that could not be cleared (`device.purge_failed`, `device.recovery_failed`, per slot and device). |
| `memory.pressure` | yes | A Mac's memory pressure has been above normal for five minutes; it ends when the Mac reports normal, is removed or its token ends. A Mac that disconnects keeps an alert already sent until it reports its level again, and the five minutes start again with its next report. |
| `disk.low` | yes | A Mac reports under 4 GiB free; it ends 15 minutes after the last report (after a restart of the hub, 15 minutes after the start), or when the Mac is removed or its token ends. |
| `device.lost` | no | A device stopped by itself, or left its Mac's list, while someone held it (per device). The Mac says so at once, with the reason. The hub also notices a device that leaves the list, for every Mac except a disposable worker, whose list is empty after its one hold as a rule. Both are one alert. A device that stopped because the simulator service did, or that a person or a tool turned off, sends none. |
| `pool.below-target` | no | A worker pool has had too few started devices of a baseline, or too few open slots of a `create` target, [for at least five minutes](fleet-disposable-workers.md#when-a-pool-stays-below-its-target) (per pool and baseline). |
| `device.foreign` | no | A device in a worker pool that no record names, or one that something other than Tether [started, stopped or deleted](fleet-disposable-workers.md#devices-the-supervisor-did-not-start) (per slot and device). |
| `booking.waiting` | yes | A booking for a Mac has waited over ten minutes; it ends when no booking for that Mac has. |
| `certificate.due` | yes | The hub's own HTTPS certificate expires within 14 days, or has expired. |
| `settings.refused` | yes | The hub refused a changed `hub.json`, `alerts.json`, `settings.json`, `launch-defaults.json` or `device-pools.json` (per file); it ends when a changed file loads or the one in force is put back. |
| `history.failing` | yes | The hub cannot write its samples or its events. This one is sent straight from memory, not through the queue, since the queue is in the database that fails. |

An alert that lasts is sent when it begins, again every 24 hours while it lasts, and only
`mac.offline` says when it ends. Once it has ended, it is sent again as soon as it begins again.
An alert that does not last is a single event: it is sent once per Mac (and device) in 24 hours.
Without destinations the hub keeps only what lasts, so nothing builds up.

A destination gets at most 30 alerts an hour, at most 10 of them about one Mac. Each alert held back after that counts once, however
long it lasts; one that lasts is sent once there is room again. At the start of the next hour the
destination gets one summary that names the kinds held back with their numbers and says to look
with `tether hub logs`.

`memory.pressure`, `disk.low`, `cleanup.unconfirmed`, `pool.below-target` and `device.foreign` come
from what the Macs report, so Macs from before the event reports send none of them. What a pool's
supervisor found arrives with the next worker of that pool that is connected. Each Mac that has joined a fleet, from the app or
as a worker, reports its memory pressure each time it connects (`normal` too) and when it
changes, and low disk every five minutes while the volume of its home folder has under 4 GiB
free.

An administrator can read what holds now, with or without destinations, from
[`GET /api/operations/attention`](fleet-api.md#get-apioperationsattention).

## What is sent

Slack gets one plain sentence with the Mac's label and a link to the fleet page, for example
"Tether hub: Studio Mac has been offline for over two minutes." A webhook gets JSON:

```json
{
  "event": "alert.raised",
  "delivery": "5b0e…",
  "alert": "mac.offline",
  "occurred_at": 1767225600,
  "mac": "8b1f…",
  "label": "Studio Mac",
  "count": null,
  "fleet": "https://fleet.example.com/fleet"
}
```

`event` is `alert.raised`, `alert.cleared`, `alert.summary` or `alert.test`. A summary has `count`
alerts held back and `held`, the number of each kind. `count` is the GiB left for `disk.low` and
the days left for `certificate.due`. `device.lost` and `cleanup.unconfirmed` add `device`, and
`settings.refused` adds `file`. An alert about a worker pool adds `pool`, its random ID, and `slot`
(`null` when it is about the whole pool); `pool.below-target` adds `baseline`, and its `count` is the
number of devices or slots missing. In Slack text the label's `&`, `<` and `>` are escaped.
Alerts never carry a member's name or email address, app content, a token or an IP address.

Webhook requests are signed as [review hooks](review-hooks.md) are: `X-Tether-Signature` is
`sha256=` and the hex HMAC-SHA256, with the secret, of the `X-Tether-Timestamp` value, a dot and
the body. `X-Tether-Delivery` is the message's id, the same for every attempt and the same as
`delivery` in the body, so a receiver can drop a repeat.

## Delivery

Alerts wait in a queue in `hub.sqlite3` (at most 1,000; the oldest go first). Each destination
has a sender of its own that sends one message at a time, so a slow or dead destination holds up
no other, and never a booking, a release, a cleanup or the hub's shutdown. A sender with nothing
due rests until a new message is queued or the next retry is due, so a quiet hub reads and writes
nothing for alerts. Messages for a destination taken out of `alerts.json` are dropped when the
file loads without it. Each attempt has 10 seconds. A timeout or a server error (or 408 or 429) is tried
again after 15 seconds, 1 minute, 5 minutes, 30 minutes, 2 hours and 6 hours, within 24 hours.
Redirects are not followed. A destination that resolves to a private, loopback or other
non-public address is refused unless it is marked `"private": true`. When the hub gives up, it
records `alert.failed` with the destination's name as the label and a reason:
`retries-exhausted`, `rejected` or `private-address`.

## Commands

```sh
tether hub alerts check --state-dir <folder>       # is alerts.json valid?
tether hub alerts list --state-dir <folder>        # name, type, host, alerts
tether hub alerts test pager --state-dir <folder>  # send a test alert now
```

`list` shows the host of each URL, never the URL. `test` sends from the machine you run it on,
with the same checks, and says whether the destination took it.
