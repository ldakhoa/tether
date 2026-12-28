# Trusted reverse proxies for a fleet hub

By default the [fleet hub](fleet-hub.md#over-https) uses the IP address of the machine that connected
to it. Behind a reverse proxy, everyone can therefore share the same sign-in delay for an account,
and the same limits on sign-ins from one address.
Keep the default if you don't control the proxy. No address, not even loopback, is trusted to set
forwarding headers unless you list it.

The hub cannot know that a proxy stands in front of it. When an account request with forwarding
headers comes from an address that is not listed, it logs a warning that names the address, once
for each of the first four such addresses. If the address is your proxy's, list it. If it is a
visitor's, who can write such headers too, nothing is wrong.

For a proxy on the hub machine that connects from `127.0.0.1`:

```sh
tether-hub serve --listen 127.0.0.1:48640 \
  --public-origin https://fleet.example.com \
  --trusted-proxies 127.0.0.1
```

`tether hub serve` takes the same option. Use one comma-separated list of exact IPv4 or IPv6
addresses, or set `TETHER_HUB_TRUSTED_PROXIES=192.0.2.4,2001:db8::1`. The option replaces the
environment value. Use addresses as the hub sees them, without ports, brackets, names or network
prefixes. `127.0.0.1` and `::1` are separate addresses, and so is the `::ffff:192.0.2.4` that a
hub listening on `[::]` sees for an IPv4 proxy: list that form then.

**Only list addresses that the proxies control.** Anyone connecting from a listed address can
report a client IP. This includes other programs on the same machine for loopback and potentially
many clients behind a shared network gateway. Keep the hub port private and restrict access to the
proxy. Set up the first administrator with `tether-hub admin init`: a trusted proxy connection can
never use local `/setup`, even over loopback with no forwarding headers.

## Automatic device queues

On WebSocket upgrades to `/api/v1/devices/any`, forward
`Tether-Automatic-Queue`, `Tether-Queue-Remaining-Ms`, `Tether-Queue-Refresh`
and `Tether-Queue-Idle` unchanged when present. Avoid buffering the upgrade
request. Stripping all four requires every submitted revision to remain
valid, loses subsecond precision and prevents adding candidates while
waiting. Forwarding an optional header without automatic mode yields
HTTP 400. The idle extension also requires the refresh header. Stripping
only the idle header limits automatic selection to four submissions.
The hub checks device access independently of these headers.

On every WebSocket upgrade under `/api/v1/devices/`, also forward `Tether-No-Wait` and
`Tether-Routing`. Without the first, a claim that wants no wait queues on a hub with a
[`queue-wait`](fleet-configuration.md#how-long-a-request-waits); without the second, a caller
that wants its devices tried in order may get the hub's own rule.

## Browser video transport

Keep WebSocket upgrades enabled even if your public proxy offers HTTP/3. Fleet carries
control messages and video on the same ordered, encrypted session. The browser speaks
WebSocket to the hub. No UDP listener is required for this traffic.

WebTransport datagrams can arrive out of order or go missing. The hub cannot identify
which encrypted messages are safe to skip. The Noise session advances its message counter
for each chunk, so a missing chunk also prevents authentication of the next one.
The `encrypted_video_requires_ordered_reliable_delivery` test in `tether-remote` checks
this with a multi-chunk video frame. Splitting ordered bytes into 1,200-byte reads
succeeds. Removing, repeating or swapping encrypted chunks closes the session before
the client emits a frame.

A single reliable WebTransport stream would still wait for lost bytes and require
HTTPS with HTTP/3 support at the edge. Independent delivery would require a separately
authenticated media channel with loss recovery at the Mac and browser. Fleet currently
[adapts the video rate and resolution](remote.md#browsers-and-the-stream) at the endpoints.

## Check a certificate replacement

After replacing a certificate, verify the hostname, chain and expiration
from a teammate's network over a new connection. Check the hub response
and then open a fresh authenticated Watch session. A browser with a
pooled connection might still be using the previous certificate.
Keep TLS verification enabled.

```sh
curl --fail --show-error --include https://fleet.example.com/healthz
```

Expect HTTP 200, the header `X-Tether-Hub: ok` and body `ok`.
Also check the proxy's renewal logs and alert before expiry.

To exercise the handoff locally, build the standalone and Fleet CLIs on
a Mac with Node 26, Caddy 2, OpenSSL 3 or newer and the corresponding
[virtual device prerequisites](fleet-cli.md). Run one platform at a time.

```sh
TETHER_TEST_FLEET_HTTPS=1 JOBS=4 bash Scripts/test-flow-live.sh ios-frame
TETHER_TEST_FLEET_HTTPS=1 JOBS=4 bash Scripts/test-flow-live.sh android-frame
```

The fixture starts its own loopback Caddy instance with a private Unix
admin socket. After QA sign-in it replaces the certificate and key under
the same temporary CA, reloads the proxy and checks the new fingerprint.
It then checks Watch access and receives a WSS frame. Only the Node test
process trusts the temporary CA. MCP uses loopback HTTP. This test does
not exercise public ACME issuance, DNS or renewal of an active stream.

Add `TETHER_TEST_FLEET_RACE=1` to either command to race the admin and QA
accounts for the same device. While the winner holds it, the other token
queues through Caddy with a 15-second query and 250 ms remaining. The check
expects the hub's queue expiry reply within five seconds. A second WSS
request with four seconds remaining opts into candidate refresh. It must
receive a refresh prompt, return an empty update and expire with the
original owner still holding the device. After the owner
exits and its successor releases, the test requires a WSS grant for the
same session and revision, a release acknowledgement and an idle device.

## What to send

1. Serve HTTPS at the public origin, accept only its host and port, and pass WebSocket upgrades
   and the browser's `Origin` unchanged. Do not manufacture an `Origin` when it is absent.
2. **Strip incoming forwarding headers at the public edge** (`Forwarded`, `X-Forwarded-*`,
   `X-Real-IP` and `Via`). Set `X-Forwarded-For` from the client's actual socket address, not
   from a value the client sent. Use a bare IP, without a port or IPv6 brackets.
3. Preserve the public `Host` if possible. If the proxy replaces it with a backend name such as
   `hub:48640`, set one `X-Forwarded-Host: fleet.example.com` from the validated public host.
   Include the public port when it is not 443. Send no scheme, path or list of hosts.
4. Set one `X-Forwarded-Proto` to the scheme the client used, `https`. The hub takes an
   [administrator token](fleet-hub.md#from-another-computer) only with it, so that a proxy which
   also passes plain HTTP on never lets one through. This holds for a proxy on the hub's own
   machine that is not listed as well. Nothing else needs the header. Caddy sends it by itself.

With several proxies, the edge starts a fresh list. Each internal proxy accepts it only from the
preceding trusted proxy, appends that peer's IP to the same `X-Forwarded-For` field and keeps a
single validated public host and the edge's `X-Forwarded-Proto`. For example, if the edge is `192.0.2.4` and the last proxy connects
to the hub from `2001:db8::1`, list both. For `X-Forwarded-For: 198.51.100.7, 192.0.2.4`, the
hub skips the trusted hop on the right and counts attempts against `198.51.100.7`.

## What the hub checks

- Only a listed **direct TCP peer** can supply either value. For sign-in and password-change
  delays, the hub uses the first unlisted IP from the right, and never reads what is farther
  left: if a proxy adds to an `X-Forwarded-For` the client sent, whatever the client put there,
  malformed or long, changes nothing. Repeated fields are read as one list, in order. If,
  reading from the right, an entry before the first unlisted IP is not a bare IP, more than 15
  listed proxies come first, or every address is listed, the hub uses the direct peer.
  `Forwarded` and `X-Real-IP` are not alternatives. A reported address never grants local access.
- A peer that is **not listed** counts as the client itself, whatever forwarding headers it
  sends. When it is a reverse proxy, everyone behind it shares its address and every sign-in
  limit kept per address: five wrong passwords for an account make that account's sign-ins wait
  for all of them, its owner included. The hub logs a warning that names such a peer the first
  time it sends an account request with forwarding headers.
- A listed peer that sends no `X-Forwarded-For` at all leaves the client unknown, and the hub
  logs a warning the first time. It cannot tell those clients apart, so they share every sign-in
  limit: five wrong passwords for an account from any one of them make that account's sign-ins
  wait for all of them, its owner included, for up to 15 minutes at a time and for as long as
  someone keeps it up, and one of them can keep the turns that check passwords busy for all the
  others. Other accounts are not held up by such a wait. Configure the proxy to send
  `X-Forwarded-For` as described above: until it does, the hub cannot keep the people behind it
  from locking each other out.
- A listed peer that passes on the `X-Forwarded-For` it received, without adding the address it
  was connected from, is worse: the hub then counts each client by whatever address that client
  wrote. A client can give a new address with every guess, so no sign-in limit applies to it,
  and it can put someone else's address into a wait. The hub cannot detect this and logs
  nothing. nginx does it by default: `proxy_pass` forwards the client's header unchanged unless
  you set `proxy_set_header X-Forwarded-For $remote_addr;`, as the second point of
  [What to send](#what-to-send) asks.
- For [browser video](fleet-sessions.md#live-picture-quality), the hub uses the same first unlisted IP
  and the configured public origin, not a forwarded scheme. A trusted peer with a missing or
  invalid chain gets the external limit. The page receives the connection category, not the IP.
- For a trusted peer with a non-loopback HTTPS public origin, the hub requires one valid `Host`.
  `X-Forwarded-Host`, if present, must be a single authority matching the configured public host
  and port; otherwise `Host` itself must match. A mismatch returns HTTP 421, whose answer names
  the header and the host it held, and the hub logs it (see
  [When the hub refuses a request](fleet-hub.md#when-the-hub-refuses-a-request)). Other peers still
  face the normal `Host` check and cannot override it. Forwarding cannot set the public origin,
  change cookie security or satisfy the `Origin` checks for browser changes and WebSockets.

## Sign in through your company's sign-in proxy

A company that puts an access proxy with single sign-on in front of its services can let people
into the hub with that sign-in. The proxy adds a signed token (a JSON Web Token) to each request
it lets through, and the hub reads who the person is from the token. Passwords and invitations
keep working beside it.

Write `sign-in-proxy.json` in the hub's state folder, readable by the hub's user alone
(`chmod 600`):

```json
{
  "version": 1,
  "header": "x-auth-token",
  "keys_url": "https://sso.example.com/certs",
  "issuer": "https://sso.example.com",
  "audience": "tether-hub",
  "sign_in_url": "https://fleet.example.com/sso/login?return={path}",
  "sign_out_url": "https://fleet.example.com/sso/logout",
  "new_people": [
    { "email": "lead@example.com", "role": "admin" },
    { "claim": "groups", "value": "mobile-qa", "role": "qa" },
    { "email_domain": "example.com", "role": "viewer" }
  ]
}
```

| Key | Required | What it is |
| --- | --- | --- |
| `version` | yes | `1`. |
| `header` | yes | The request header the proxy puts the token in. With `authorization`, only a `Bearer` value shaped like a signed token is the proxy's; any other bearer is a Tether token. |
| `keys_url` | yes | Where the proxy publishes its public keys (a JWKS document). HTTPS, or HTTP on loopback only. |
| `issuer` | yes | The token's `iss`, matched exactly. |
| `audience` | yes | The token's `aud` must be this value or a list that holds it. |
| `sign_in_url` | no | Where the page sends a person who is not signed in. `{path}` becomes the hub page they wanted, URL-encoded. |
| `sign_out_url` | no | Where the page sends a person after **Sign Out**, so that the proxy ends its own session too. |
| `provider_verifies_email` | no | `true` when your identity provider lets nobody use an email address it has not verified, but its tokens do not say so. Off by default. Only `admin` rules need it (see [What the hub accepts](#what-the-hub-accepts)). |
| `new_people` | no | Who gets an account on the first sign-in, and with which role; the first matching rule wins. A rule has `email`, `email_domain`, or `claim` and `value`, and a `role` (`admin`, `developer`, `qa` or `viewer`). The `admin` role is allowed only in an `email` rule. Without rules, only people with an account or an invitation get in. Until the hub has an administrator, only an `admin` rule's email gets in (see below). |

The file is at most 64 KiB and refuses keys it does not know. The hub reads it at start, and a
hub with a file it cannot use does not start. While it runs, it reads the file again when it
changes. A damaged file keeps the last good settings for the sessions that are open and opens no
new ones, and the hub logs it; removing the file turns proxy sign-in off. Proxy links and the
list of removed people live in `hub.json`. An older hub that runs on that file drops both the
next time it changes it, so after the next upgrade a removed person could join again through a
rule: to go back to an older hub, restore the backup taken before the upgrade. Check a file with
`tether-hub sign-in-proxy check`, and a token with `tether-hub sign-in-proxy test < token.txt`
(see [the commands](fleet-cli.md#sign-in-proxy-commands)).

On the sign-in page, open **Company sign-in**. **Settings → Profile** lists your
linked identities. Use your password there to confirm or unlink your company sign-in.
Administrators manage other accounts under **Settings → Hub → Sign-in links**.
Verify the issuer and subject with the member first. Unlinking ends their company
sessions and they may need a password reset to get back in.

### What the hub accepts

- **Tokens.** RS256 keys of 2048 to 8192 bits and ES256, with the algorithm taken from the key.
  The hub refuses unsigned tokens, HMAC, the `crit` header, tokens over 8 KiB, repeated names,
  padding and characters outside base64url. `exp` is required; `exp`, `nbf` and `iat` get 60
  seconds of leeway. `sub` is 1 to 120 characters and `email` a valid address. `email_verified`
  may be missing, `true` or `"true"`; any other value refuses the token.
- **`admin` rules need a verified email.** An `admin` rule lets a person in only when the token
  says `email_verified: true`, or when you set `provider_verifies_email` to `true`. Set it only
  if the provider lets nobody use an address it has not verified: otherwise whoever enters the
  rule's address there becomes an administrator. Without either, that person's sign-in answers
  `email_not_verified`, and no later rule applies to them. `tether-hub sign-in-proxy check` says
  which of the two each `admin` rule relies on. Other rules take a token without the claim.
- **Keys.** Fetched with the system's certificate checks, no redirects, within 10 seconds and
  256 KiB, at most 32 keys. A token with an unknown key ID fetches the keys again, at most once a
  minute for the whole hub. When the key address cannot be reached, the keys the hub has stay in
  use for an hour. A key you remove from the address, for example because it leaked, can still
  sign people in for up to an hour after the hub last fetched the keys; restart the hub to drop
  it at once. A slow key server holds up only new proxy sign-ins.
- **A hub without an administrator.** Until the hub has an administrator, the proxy opens
  nothing and answers `not_set_up`: set one up with `tether-hub admin init` or the setup page
  first. The one exception is an `admin` rule for one exact email, which the operator wrote down
  by name: that person's first sign-in makes the hub's first administrator. Like `admin init`,
  that ends the hub's shared invitation links. Sessions opened with a shared invitation link are
  not touched by a refused token.
- **People.** A person is the token's issuer and subject. On the first sign-in the hub links
  them to the account with the same email, unless that account is an administrator's or already
  has a sign-in from this issuer. Without an account, `new_people` decides. Someone removed from
  the team stays out until they are invited again, also with an address their account had before.
  While they are on the team, an earlier address of theirs makes no second account (`needs_link`).
- **Administrators** are reached only by a sign-in someone confirmed: signed in through the
  proxy, they confirm with their password, the operator runs
  `tether-hub sign-in-proxy link <email> <subject>`, or the `admin` rule for their email made the
  account. When a member becomes an administrator, the sign-ins that were linked by email,
  invitation or another rule stop reaching the account (`needs_link`) until they are confirmed
  one of those ways. A member may confirm their sign-in before that, with their password.
- **A new password unlinks sign-ins.** A password reset unlinks every sign-in of the account. A
  password change keeps only the one the proxy sent with that request, if it was linked before.
  So nobody who linked their own sign-in with a password they found out stays. A member's own
  sign-in links again by email on their next request. An administrator confirms theirs again
  with the new password, also when an `admin` rule made the account.
- **Linked sign-ins.** `GET /api/account` lists the signed-in person's own as `linkedSignIns`:
  `issuer`, `subject`, `linked` (seconds since 1970) and `confirmed`. A person who was removed
  from the team cannot link their sign-in to someone else's account.
- **Sessions.** A token opens an ordinary hub session, which ends with the token (`exp` plus 60
  seconds) and never later than a password session. A newer token moves the end, in steps of at
  least 30 seconds. A token of another person ends the session the browser had. A session belongs
  to the sign-in that opened it: unlinking that sign-in, or making the person an administrator,
  ends it and closes its connections, even when another sign-in is linked at once. Password
  sessions stay. Sessions need HTTPS, except for a browser that connects to the hub on loopback
  itself; behind a trusted proxy, set an HTTPS `--public-origin`.
- **Requests another site caused.** A request whose `Sec-Fetch-Site` is `cross-site` opens and
  joins no session, unless it opens a page of its own (`Sec-Fetch-Mode: navigate` with
  `Sec-Fetch-Dest: document`). A link from another site still signs the person in; a frame on
  another site does not.
- **Signing out.** **Sign Out** leaves a mark in the browser, so that the proxy's next token
  does not sign the same person in again; the page then opens `sign_out_url`. **Sign In** clears
  the mark.

### Short token lives

Some proxies sign a token for a few minutes and a new one with each request. The hub's session
then lasts as long as the newest token. `GET /api/account` answers `sessionEndsIn`, in seconds,
and the page asks again before that time, which brings a newer token through the proxy. A page
that asks nothing before the end, such as one that holds only a device's live connection, loses
that connection when the session ends.

### Routes the proxy must let through

A proxy that asks every request for a person's sign-in stops Macs and programs. Let these through
without a person's sign-in, or give those programs service headers (next section):

| Route | Used by |
| --- | --- |
| `/healthz` | Health checks, `tether-fleet doctor hub`. |
| `/hub/v1/control`, `/hub/v1/circuits/…` | Each Mac's link to the hub (WebSocket). |
| `/api/v1/…` | Agents, CI, `tether-fleet` and its MCP server, with API tokens. |

Each of those routes checks its own token, whatever the proxy does.

## Service headers for Macs and programs

An access proxy can admit a program by a service token it sends in headers of its own. Put those
headers in a JSON file of your own, readable by you alone (`chmod 600`) and not a link, at most
8 of them:

```json
{ "X-Access-Client-Id": "…", "X-Access-Client-Secret": "…" }
```

- A Mac: `tether serve --hub <address> --hub-headers <file>` (and `tether hub serve --join
  --hub-headers <file>`), or the file `TETHER_HUB_HEADERS_FILE` names in the environment that
  starts the Mac's service.
- `tether-fleet`, its MCP server and the flow and run commands: `TETHER_FLEET_HEADERS_FILE`.
- The Node client: `fleetClient(origin, token, { headers })`.

The headers go with every request and WebSocket to the hub's origin and to nothing else. They
cannot set `Authorization`, `Cookie`, `Host`, `Origin`, `Connection`, `Upgrade`, `Content-…`,
`Transfer-Encoding`, `Sec-…`, `Forwarded`, `X-Forwarded-…`, `X-Real-IP`, `Via`, `Proxy-…` or
`Tether-…`, and a value is printable text of at most 4 KiB. The hub ignores them. Their values
never appear in arguments, logs or errors; `tether-fleet doctor hub` sends them with its health
check and shows their names. When the proxy still answers with a sign-in page, or with a redirect
to another host or to another path on the hub's own host and port, the program says so and names
the setting; it never follows the redirect. A redirect to another port of the hub's host keeps its
status. A proxy's own error page (a 502 while the hub restarts, a 413 for a large upload) stays
the error it is, and a Mac connects again within seconds.

To rotate the service token, replace the file (write a new one and rename it over the old): a Mac
reads it again on its next connection to the hub, and the fleet programs on their next request,
without a restart. A file that can no longer be used (removed, damaged, readable by others) keeps
the last good headers in use, and the reason shows in `doctor hub` and in the sign-in message.

## Out through a forward proxy

The proxies above stand in front of the hub. A forward proxy stands on the other side: in some
networks a program reaches the internet only through one. `tether-fleet`, its MCP server, `tether`
when it talks to a hub or to another host over HTTPS, and a Mac's link to its hub read the usual
variables, in lowercase before uppercase:

| Variable | What it does |
| --- | --- |
| `HTTPS_PROXY` | The proxy for `https://` addresses: `http://proxy.example.com:3128`, with `user:password@` before the name when it asks for them. Percent-encode special characters. |
| `ALL_PROXY` | The same, when `HTTPS_PROXY` is not set. A SOCKS address here is ignored. |
| `NO_PROXY` | What to connect to directly, with commas between: a name (also for every name under it), an IP address, a range such as `192.0.2.0/24`, or `*`. An entry may end in a port. |

- The proxy must be an HTTP proxy that opens tunnels (`CONNECT`) to the hub's port. It looks up the
  hub's name, so this computer does not have to know it.
- TLS runs inside the tunnel and is checked as always. A proxy that opens TLS signs with an
  authority of its own, which this computer [has to trust](fleet-operations.md#a-private-certificate-authority).
- Holding a device needs a WebSocket. A proxy that opens TLS may refuse the upgrade although
  `doctor hub` passes: have it pass the hub's name through unopened.
- A hub on this computer is never reached through a proxy, and neither is an `http://` address.
- Files named by a web address are [downloaded](fleet-files-and-ports.md#a-file-or-a-build-from-a-web-address) directly, because this
  computer checks where the address leads before it connects.
- A Mac's link [installed as a service](fleet-configuration.md#variables-a-service-keeps) keeps the variables that were set
  when it was installed. A proxy address with a user name or password is left out, because a
  service's file holds no secret, and `install` says so: such a Mac needs a proxy that asks for
  none. Install the service again after the proxy changes.
- [Disposable workers](fleet-disposable-workers.md#logs) do not get these variables and connect to
  the hub directly.

A message that names "the proxy at …" is about this proxy and never shows its password. HTTP 407
means that it wants a user name and password; any other status means that it does not allow the hub.
