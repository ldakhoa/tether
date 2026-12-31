# Review webhooks

The [fleet hub](fleet.md) can notify a service when a build's review changes to **Done** or
**Rejected**. Uploading a build with either status, editing its version or saving the same
status again doesn't send a notification. Reopening and finishing a review sends a new one.

## Approve a destination

Webhooks are off by default. In the hub's state folder, beside `hub.sqlite3`, create
`review-hooks.json` and restart the hub. List only endpoints you operate or trust to receive
review results for **every app**. Listing a URL permits registration; it doesn't subscribe it.

In **Settings ▸ Webhooks**, administrators can expand the count of approved review destinations
and enter an address under **Check a public destination**. The browser checks the format locally
without contacting the receiver. For a new file, copy the JSON array below the field. If the
hub already has approved destinations, append the single entry to the existing array. Keep
the other entries and any private address settings intact. The hub operator must approve the
change, save the file and restart the hub before anyone can register the webhook.

```json
["https://hooks.example.com/reviews"]
```

Use up to 32 distinct, exact HTTPS URLs. Use a lowercase public DNS name, no explicit port and
a path beginning with `/`. Paths may contain letters and numbers from ASCII, `/`, `-`, `.`,
`_` and `~`, without empty interior segments, `.` or `..` segments. Credentials, query strings,
fragments and IP literals aren't accepted. Don't put secrets in paths: the team can see the URL.
An invalid list prevents startup. Removing a URL and restarting disables its registration and
cancels pending deliveries. Restoring approval doesn't re-enable a disabled registration.
Removing the whole file disables every registration on restart. If the file is a link,
restore its target before starting the hub. A broken link stops setup and startup so
the hub can keep the registrations and pending deliveries.

The hub resolves the name for each attempt. It rejects nonpublic addresses, connects directly
to a checked address on port 443, verifies the server certificate for the approved name and
doesn't follow redirects. No hub cookie, access token or signing key travels with the request.

### A receiver inside your network

A CI server or a chat bot on your own network has a private address, which the hub refuses
unless you mark that destination. Write it as an object and make the file readable only by the
hub's user; the hub does not start if a marked file is open to others.

```json
["https://hooks.example.com/reviews", {"url": "https://ci.example.com/reviews", "private": true}]
```

```sh
chmod 600 <state folder>/review-hooks.json
```

The mark allows that destination to resolve to a private or loopback address. Everything else
stays as above: HTTPS on port 443, a certificate the hub's machine trusts for that name (your own
certificate authority must be in its trust store), and a name that does not end in `.local`,
`.internal`, `.localhost` or `.arpa`. It is the same word as in [alerts](fleet-alerts.md).

## Register a webhook

Administrators can expand the destination count in **Settings ▸ Webhooks** to see
the exact addresses loaded when the hub started. **Settings ▸ Hub ▸ Status** also shows whether
the hub has a mail relay configured. Viewing these settings sends no messages.

Administrators, developers and QA members can manage the team's registrations. In **Settings ▸
Webhooks**, choose **New webhook**, enter the approved destination and choose whether to sign
notifications. Start paused if the receiver isn't ready. Filter by destination, delivery or
signing status to find a registration. Pausing cancels pending deliveries; resuming only
subscribes to future review changes. Editing a registration keeps its secret unless you choose
to replace or remove it.

For API requests
use a personal write token as a bearer token, or a signed-in account cookie with a same-origin
`Origin` header on changes. Read-only tokens and Mac tokens can't even list webhooks.

| Method and path | JSON request | Response |
| --- | --- | --- |
| `GET /api/v1/webhooks` | — | Array of registrations |
| `POST /api/v1/webhooks` | `url`, optional `secret` and `enabled` (default `true`) | `201` and the registration |
| `PATCH /api/v1/webhooks/:id` | One or more of `url`, `secret`, `enabled` | Updated registration |
| `DELETE /api/v1/webhooks/:id` | — | `{"ok":true}` |

Each URL can be registered once. The hub returns the following fields, never the signing key:

```json
{"id":1,"url":"https://hooks.example.com/reviews","enabled":true,"has_secret":true,"created_at":1700000000}
```

Use a distinct, randomly generated secret shared with the receiver. The hub accepts up to 512
UTF-8 bytes of nonempty, single-line text. Protect the state folder and backups: the hub must
store the key in retrievable form to sign requests. Omit `secret` on an edit to keep it. Omit
it on creation or send `"secret":null` on an edit for **unsigned** notifications.

## Verify a notification

The hub sends an `application/json` POST like this. Times are Unix seconds.

```json
{"id":"74e061905cdc2c2d0d5a5a8f198ac002","event":"build.reviewed","occurred_at":1700000000,"build":{"id":42,"app_id":3,"status_label":"Done","platform":"android","version_name":"2.1.0","build_number":"57"}}
```

`platform` is `ios` or `android`. `version_name` and `build_number` are those the build had when
its review changed, and `null` when it has none. Retries send the same body. A notification that
a hub from before these fields had queued is sent without them.

1. Read `X-Tether-Timestamp`, the time of this attempt. Reject stale requests, for example
   those more than five minutes from the receiver's clock.
2. For a signed webhook, require `X-Tether-Signature`. Compute HMAC-SHA256 with the shared key's
   UTF-8 bytes over the timestamp header's decimal text, a literal `.` and the **raw request
   body**, before parsing JSON. Compare `sha256=` followed by the lowercase hexadecimal digest
   with the header using a constant-time comparison.
3. Check the body's `id` against `X-Tether-Delivery`. Process each ID once and return a `2xx`
   response, including for an already accepted ID. Retries reuse the ID and event body, but
   the attempt timestamp and signature can change. Notifications can arrive out of order.

The hub queues notifications in the review transaction. A single worker delivers them with a
10-second timeout. Connection failures, timeouts and HTTP `408`, `429` or `5xx` responses trigger
retries after 15 seconds, 1 minute, 5 minutes, 30 minutes, 2 hours and 6 hours. Other non-success
responses end delivery. The queue survives restarts, keeps at most the newest 4,096 pending
deliveries and stops trying after 24 hours. Deleting the build or webhook, disabling the webhook
or changing its URL or key cancels pending deliveries, not a request already in flight.
