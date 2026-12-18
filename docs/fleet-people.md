# Adding people

Invite people to the hub of a [fleet](fleet.md), with an account each or with a shared invitation.

For a team, set up individual accounts before sharing the address. Run `tether-hub admin init`
in a terminal on the hub machine, using the same state folder as `serve`. It asks for an email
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

- **Administrators** manage the workspace and members under **Settings → Team**. Invite a person
  with their email and role, then send them the one-time link privately. It expires in seven days.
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
- **Settings → Profile** changes your name and password. **Settings → Tokens** creates an API
  token with view, build write or virtual device control access. Viewers can create only view
  tokens; developers and QA also build write and device control tokens; only administrators can
  issue a token for a Mac. A device control token has no other access. A refused token says
  which kinds your role may create. Save a token when it appears; it won't be shown a second
  time. Revoking a Mac's token disconnects that Mac.
- In **Devices**, use the star to add a personal favorite. Choose **Select** to update
  multiple devices across Macs. Shift-click a second checkbox to select a range of visible
  rows. The checkbox in the action bar selects all matching devices, including collapsed groups.
- Administrators can choose **Hide…** or **Show…** for a selection. Review the affected
  devices and Macs before confirming. Hiding changes the team's default list and leaves
  access and active sessions unchanged. Turn on **Show hidden** to find hidden devices.
  Use the device menu to change a display name without affecting automation.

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
