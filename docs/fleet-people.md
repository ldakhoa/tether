# Adding people

Invite people to the hub of a [fleet](fleet.md), with an account each or with a shared invitation.

For a team, set up individual accounts before sharing the address. A hub set up with
[`tether hub init`](fleet-operations.md#set-up-a-hub) has its first administrator already. For any
other, run `tether-hub admin init` in a terminal on the hub machine, using the same state folder as
`serve`. It asks for an email
and password without echoing the password. When running locally without a public origin or a
proxy, you can instead open `/setup` directly on the hub machine. For a new container, supply
`TETHER_HUB_ADMIN_EMAIL` and `TETHER_HUB_ADMIN_PASSWORD` from a secret store for the first start,
then remove them. They don't change an existing administrator's password.

**Creating the first administrator disables shared join links and signs out their members.**
Open `/account` to sign in. The browser opens **Builds** after sign-in; choose **Devices** to go
straight to a device. A page of the hub that sent you to sign in, such as a device's page, opens
again instead. An account session lasts seven days, and an account keeps its 20 newest
sessions: signing in on one more browser signs out the oldest. After five failed sign-ins for an
account from the same network peer, each further try waits progressively longer, up to 15
minutes. An IPv6 peer counts by its /64 network, and by its /48 as well, which allows 20 failed
sign-ins for an account before the waits start. The hub answers with HTTP 429 and a
`Retry-After` value in seconds. Trying other accounts never shortens a wait: the hub keeps the
full record of up to 64 accounts for a peer and the failures and waits of the rest, up to
200,000 records for all peers together, and it never drops a record that still waits. Should all
of those wait at once, which would take some 800 password checks a second kept up for half an
hour, anyone who tries an account the hub has no record for is refused until the first wait
ends. Short of that, a new account is never refused because others wait. When many sign-ins
arrive at once, each waits up to five seconds for its turn, and one peer, or one IPv6 /48, gets
at most two of the four turns that check passwords. One of the four is kept for peers with no
failed sign-in in the last 15 minutes, so peers that keep failing cannot keep out someone whose
peer has not, however many addresses they use. Signing in takes a peer off that record only when
all its failures were at the account signed in to, so an account of one's own does not buy the
kept turn back between guesses at someone else's. Someone who brings a new IPv4 address or IPv6 /48 for about
every two wrong passwords can still make everyone's sign-in wait, or be refused, for as long as
they keep that up. Changes by signed-in members have turns of their own. A wrong sign-in takes
as long whether or not the account exists. Behind a proxy, the peer is the proxy unless you
[configure trusted proxies](fleet-proxy.md) and the proxy sends `X-Forwarded-For`; until then,
everyone behind it counts as one peer, and five wrong passwords from any of them make an account
wait for all of them.

- **Administrators** manage the workspace and members under **Settings → Team**. Set the Fleet
  name and choose **Upload Logo** or **Replace Logo**. Use a PNG or JPEG up to 2 MB and
  4096 pixels per side. The hub keeps one thumbnail without the original metadata.
  Signed-in members see it in the dashboard header. **Remove Logo** restores the Tether
  icon and keeps the workspace name.
  Invite a person with their email and role, then send them the one-time link privately. It expires in seven days.
  A password reset link lasts two hours. Using it ends the person's sessions and revokes their tokens.
  Removing a member also revokes their tokens. Role changes close existing connections.
  Downloads of builds, recordings and videos end when their member is removed or signs out, and
  within a second when the token they use is revoked or expires.
  Removing or demoting an administrator invalidates links attributed to them.
  Older installations did not record who issued a link. Review pending invitations
  and resets after an upgrade. Revoke any unverified links and issue new ones as needed.
- **Developers and QA**, like administrators, can manage apps, builds and reviews. **Viewers**
  can open devices, test builds, leave comments, share recordings and read run results. These
  roles do not override device holds or the Mac's approvals.
- **Settings → Profile** changes your name and password; an address is [changed](#change-an-email-address)
  only once it is confirmed. A new password ends your other sessions and your administrator
  tokens. Your other tokens keep working, so that no Mac leaves the fleet and no script stops,
  and the page says how many there are: if someone else may have known the old password, revoke
  each one you did not create. **Settings → Tokens** creates an API
  token with view, build write or virtual device control access. Viewers can create only view
  tokens; developers and QA also build write and device control tokens; only administrators can
  issue a token for a Mac. A device control token has no other access. A refused token says
  which kinds your role may create. Save a token when it appears; it won't be shown a second
  time. Revoking a Mac's token disconnects that Mac.
- Use **Settings → Profile → Add picture** to choose a PNG or JPEG up to 2 MiB.
  You can also open your profile after accepting an invitation by selecting **Add a
  profile picture after joining**. The hub keeps one small copy without the original
  metadata and deletes it with the account. Members of the workspace see it, and only its owner can
  change it ([the routes](fleet-api.md#put-apiv1profilepicture)).
- In **Devices**, use the star to add a personal favorite. Choose **Select** to update
  multiple devices across Macs. Shift-click a second checkbox to select a range of visible
  rows. The checkbox in the action bar selects all matching devices, including collapsed groups.
- Administrators can choose **Hide…** or **Show…** for a selection. Review the affected
  devices and Macs before confirming. Hiding changes the team's default list and leaves
  access and active sessions unchanged. Turn on **Show hidden** to find hidden devices.
  Use the device menu to change a display name without affecting automation.
- A script keeps your own favorites and saved views with any API token of yours that reads; see
  [the API reference](fleet-api.md#your-favorites-and-views-from-a-script). It cannot hide or
  rename devices, or change anything else about your account.

## Change an email address

In **Settings → Profile**, choose **Change email**. You can cancel a pending
request here. Administrators review requests under **Settings → Team**. Verify the
address with the member before approving it. Whoever can read that mailbox may
receive a password reset for the account. The hub asks for your password again, and the new
address counts only once it is confirmed:

- **When the hub [sends mail](#email-invitations-and-password-resets)**, the new address gets a
  link that works once, for an hour, in a browser that is signed in to your account. The address
  you have gets a notice. If it was not you who asked, change your password: that ends the request.
- **Without mail**, another administrator agrees or refuses within seven days. An administrator
  cannot agree to their own request.

You can ask three times an hour. The hub does not say whether an address has an account; if it has
one, only its mailbox is told. After the change your other browsers are signed out, unused
invitations and reset links for either address stop working, and your tokens keep working.
[The API reference](fleet-api.md#post-apiaccount-action-change_email) has the requests.

On the hub's own computer its operator changes an address without mail and without anyone's
agreement, for example for the only administrator:

```sh
tether hub account email old@example.com new@example.com
```

The person then signs in again with the new address and the same password. The address of an account
with a linked [proxy sign-in](#people-who-sign-in-through-a-company-sign-in-proxy) comes from that
sign-in and cannot be changed here. The hub remembers the earlier addresses as hashes, so that
nobody who was removed comes back with one, and takes at most 16 of them. The event history records
each change as `account.email-changed` with the person's ID, never an address.

## Sign in a command line

`tether-fleet login --browser` gets a token without anyone copying it out of the browser
([the command](fleet-cli.md#sign-in-through-the-browser)). It shows an address and a code of eight
letters, such as `BCDF-GHJK`. Open the address, sign in and type the code. The page then shows what
the command line calls itself and the network address it asks from. Choose what the token may do
and for how many days, up to 365, and agree.

**Type a code only when you started the command yourself a moment ago.** Whoever sends you a code
gets a token of your account if you type it. The name on the page is what the other side says about
itself and proves nothing.

- You can give no more than you could make under **Settings → Tokens**: a viewer gives read-only
  tokens. An administrator can also choose the device pool the token is for. An administrator still
  adds the token to the [device pools](fleet-device-control.md#restrict-device-control-by-pool),
  on the page or in the file, when the hub has them, and the command prints the token's ID for that.
- A code works once, for 10 minutes. Five wrong ones a minute are allowed.
- The token stands under **Settings → Tokens** like any other. Revoke it there.
- The operator turns all of this off with `tether-hub config set cli-logins off`.

## Flow capture preference

Each account has one preference for capturing flows through the hub, and it is **off by default**.
The [`manual_capture` account action](fleet-api.md#post-apiaccount-action-manual_capture) turns it
on or off for your own account. While it is off, the hub answers that capture is not enabled for
a session you hold. It never covers anyone else's sessions, and changing or resetting your
password turns it off again.

## Email invitations and password resets

Manual links are the default. If your team wants the hub to send an individual
invitation or reset link by email, set the hub's `--public-origin` to the HTTPS
address recipients can open. The hub uses this address even behind a proxy.
It ignores request headers when building the link.

In **Settings → Hub → Status**, open **Prepare mail settings** to preview
the relay DNS name, sender, encryption and port as JSON. The preview stays
in the browser. Closing the section clears it. Add authentication and
private CA settings on the hub computer. The preview never contacts the relay.

Set `TETHER_HUB_SMTP_CONFIG` to the absolute path of a JSON file like this one
and restart the hub. Substitute your own relay and sender.

```json
{
  "host": "smtp.example.com",
  "port": 465,
  "secure": true,
  "from": "fleet@example.com",
  "user": "fleet@example.com",
  "password_file": "/run/secrets/fleet-smtp"
}
```

Use a plain sender address. Omit both `user` and `password_file` for a relay
that accepts mail from this hub without authentication. Put only the SMTP
password in the secret file, on one line, up to 4096 bytes including the
optional final newline. Mount it read-only from your secret store with mode
`0400` or `0600`. Keep it out of the hub's state folder and its backups.
For a private relay CA, point `ca_file` at its PEM certificate. This selects
that CA for mail only. Otherwise the relay uses the system trust store.

All three file paths must be absolute. Use regular files owned by the service
account or root. The hub refuses symbolic links and files writable by other
users. Restart after changing a setting or rotating credentials.

Alternatively, set the following variables without `TETHER_HUB_SMTP_CONFIG`.
Mixing the two sources prevents startup.

| Setting | Environment variable | Meaning |
| --- | --- | --- |
| `host` | `TETHER_HUB_SMTP_HOST` | Required relay name matching its TLS certificate |
| `from` | `TETHER_HUB_SMTP_FROM` | Required sender address |
| `secure` | `TETHER_HUB_SMTP_SECURE` | `true` starts TLS immediately (default). `false` requires STARTTLS before authentication or mail. |
| `port` | `TETHER_HUB_SMTP_PORT` | Defaults to 465 for immediate TLS or 587 for STARTTLS |
| `user` | `TETHER_HUB_SMTP_USER` | Optional SMTP account |
| `password_file` | `TETHER_HUB_SMTP_PASSWORD_FILE` | Path to the private password file for that account |
| `ca_file` | `TETHER_HUB_SMTP_CA_FILE` | Optional private CA for the relay |

When delivery is configured, administrators see `email_delivery: true` in
`GET /api/account`. For an individual `invite` or `reset` request to
`POST /api/account`, add `"email_link": true` only when you want to send the
email. The hub sends to the invited address or the current member's registered
address. A shared invitation has no email recipient.

A response with `delivery` set to `accepted` means the relay accepted the
message. It does not guarantee arrival. If the response says `unconfirmed`,
the relay might already have it. The same link is available once in the
response for private delivery. Never retry automatically. Creating another
link invalidates the first one. After losing the response, check pending links
and revoke the previous one before deliberately issuing a replacement.

## People who sign in through a company sign-in proxy

When the hub sits behind your company's access proxy, people can sign in with the company's
sign-in instead of a password: see
[Sign in through your company's sign-in proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy).

- **Who gets in.** A person with an account is linked by email on their first proxy sign-in. A
  person with an open invitation accepts it. Anyone else gets an account only when a rule in
  `new_people` matches their email, email domain or a claim of the token, with that rule's
  role; without rules, only invited people get in.
- **Administrators** are never linked by email alone. Signed in through the proxy, an
  administrator confirms with their password on the account page; the operator can instead run
  `tether-hub sign-in-proxy link <email> <subject>`, and so can another administrator
  [on the page](fleet-hub.md#from-the-fleet-page). An `admin` rule for one exact email makes
  an administrator whose sign-in counts as confirmed; it needs an email the token or the operator
  says was [verified](fleet-proxy.md#what-the-hub-accepts).
- **Making a member an administrator** ends the sessions the proxy opened for them and stops
  their unconfirmed proxy sign-in from reaching the account: the next sign-in answers
  `needs_link` until they confirm it with their password. A person who never had a password
  needs a password reset link from an administrator first, or the operator's
  `sign-in-proxy link`. A member can confirm their sign-in earlier, while still a member, and
  then keeps it through the promotion.
- **Until the hub has an administrator**, nobody signs in through the proxy, except the person
  an `admin` rule names by email.
- **Removing a member** also keeps their proxy sign-in out until someone invites their email
  again, even if the proxy still lets them through. End their access at the provider as well: the
  hub does not remember a sign-in that was unlinked before the removal. A role change and the
  limit of 20 sessions apply as for a password sign-in.
- **A new password** also unlinks proxy sign-ins: a reset unlinks all of them, a change all but
  the one the person is using the hub with. A member is linked again by email on their next
  request. An administrator confirms their sign-in again with the new password, also one whose
  account an `admin` rule made. If someone else may have known the password, that is what puts
  them out.
- **Signing out** in the page keeps the browser signed out even while the proxy still lets the
  person through; **Sign In** signs them in again. With `sign_out_url`, the page also signs them
  out at the proxy.
- An account can have a password and proxy sign-ins (up to 8, one per issuer) at once.

## Shared invitations without accounts

For a temporary fleet without accounts, the following command still works. People using the
same link share an identity and device sessions. They don't have a build library or run history.

```sh
tether-hub invite add "Design team"
```

It prints a join link once, `https://fleet.example.com/join#<secret>`. Whoever opens it joins the
fleet in that browser for 30 days. One link can be open in up to 100 browsers at once; opening it
again in a browser that has joined replaces that browser's session. With all 100 places taken,
the hub refuses another browser (HTTP 409) rather than sign anyone out, until someone signs out
or a session ends. Anyone who has the link can take its free places, so share it as you would a
password. The secret stays in the part of the address after `#`, which browsers do not send;
the page posts it to the hub and removes it from the address bar.
`tether-hub invite remove "Design team"` signs out everyone who joined with that link; add a new
invitation to start again with a new link.

Changes made with `host` and `invite` apply to a running hub without a restart.
