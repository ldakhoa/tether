# Fleet security

This page says what a fleet trusts and to whom, what each credential is and how long it lasts, what
the hub can see, how the hub is exposed to a network, how sessions are kept apart and what the hub
stores. To report a weakness in Tether, follow [SECURITY.md](../SECURITY.md): it asks for a private
report through the repository's Security tab, not a public issue.

## Who is trusted with what

| Who | Is trusted with | Is not trusted with |
| --- | --- | --- |
| The hub's operator, who runs the hub and holds its state folder | Who becomes a member, which Macs may connect, the page members run, the pairing codes members ask Macs for, and everything uploaded to the hub. | Reading a paired session as it passes through: the hub forwards only ciphertext. An operator who changes the page it serves, or pairs a browser of their own, could still see a session, so run a hub only where you trust its operator. |
| A Mac, and whoever holds its host token | Showing members the devices and pictures on its own address. | Running script on the hub's origin, reading or replacing what the browser keeps for other Macs, or acting as a member on the hub. |
| A member | What their role allows: see [Adding people](fleet-people.md). Members hold a device one person at a time. On a Mac that allows installs, a member's build in an iOS simulator runs as that Mac's user: see [What an installed build can reach](#what-an-installed-build-can-reach). | A device that someone else holds. |
| A token | What its kind allows: a read-only token reads; a Build write token uploads builds and records runs; a Device control token controls devices and runs flows. See [Create a token](fleet-agents.md#2-create-a-token). | Anything beyond its kind: a read-only token only reads, and the other kinds also read. A Mac's token is not accepted as an API token. |

A Device control token can take any eligible virtual device unless you restrict it by
[device pool](fleet-device-control.md#restrict-device-control-by-pool).

## What the hub can and cannot see

The hub is trusted with who gets in, and with the page:

- It decides who is a member (individual accounts or shared invitations) and which Macs may
  connect (host tokens).
- It serves the page members run, so whoever runs the hub decides what a browser runs.
- It passes on the pairing codes members ask Macs for, so whoever runs the hub could pair a
  browser of their own with any Mac in the fleet. Such a pairing is the member the hub names,
  with the rights the hub gives that member: the hub also sends the Mac its list of members and
  administrators, so a hub that is not trustworthy can name its own member as an administrator,
  who may create and delete simulators on the Mac, and can end or move any member's session.
  The Mac never stores such a pairing; it ends when the Mac leaves the hub, when `tether serve`
  stops, or when the hub's list of members no longer names that member. Nor does the Mac show a
  code opened for a member, or hand it to an agent, so nobody at the Mac pairs as that member. A
  member's unused code holds off the Mac's own requests for a code for about 20 seconds at most:
  a request refused meanwhile holds the next code for the Mac, so a hub or members who keep
  asking cannot keep it out. A Mac that also has `--network` or `--tailscale` accepts connections
  on that network that do not pass through the hub ([Adding Macs](fleet-macs.md#adding-macs)).
- Build uploads, reviews, recordings and [run reports](fleet-runs.md#flow-runs) go to the hub itself. Unlike
  a paired remote-control session, live flow sharing and fleet agent control let the hub see the
  screen. The hub also sees agent requests and replies. Only share test data that is safe for
  the entire team and the operator.

A Mac is trusted with less. Every Mac's address is under the hub's one origin, so nothing a Mac
sends may run there, and nothing does:

- The page, its script and its styles are the hub's. A Mac cannot replace them, add files beside
  them, redirect the member or set cookies: the hub never passes a Mac's response headers on,
  except a download's length, ranges and validators.
- `config.json` reaches the browser only as the hub's own JSON, under the hub's headers. Anything
  else a Mac answers there is an error.
- A download is always saved, never shown: it is sent as an attachment, under a policy that
  sandboxes it, with `nosniff`, and as one of a few file types Tether makes or as plain bytes.
  The file name is cut to its last part and stripped of characters that could disguise it.
- Over the encrypted session a Mac sends the page data (device lists, pictures, replies), which
  the page shows as data, as it does without a hub.
- What the browser keeps for each Mac (its pairing, the canvas, the agent calls cleared) is filed
  under the Mac's address on the hub as well as the host id the Mac states, so a Mac that gives
  another Mac's host id reaches only what is kept for its own address.

So a Mac in the fleet, or whoever holds its host token, can show a member wrong devices and
pictures on its own address, but cannot run script on the hub's origin, read, replace or remove
the pairings the browser keeps with other Macs, or act as the member on the hub.

The hub forwards the paired browser connection without reading its picture or input. A download
from a Mac passes through without being stored. **Shared material is different:** when you upload
a build, attach a picture, share a recording or report a flow run, the hub stores it for the team.
Keep private data off the screen before recording. Protect the state folder and its backups: they
also contain account details, password hashes, hashed access credentials and [load history](fleet-macs.md#history).

## Credentials

| Credential | Lifetime | Kept as | How to end it |
| --- | --- | --- | --- |
| Password | Until changed. 8 characters at least, at most 1,024 bytes. | A salted PBKDF2-HMAC-SHA512 hash, 220,000 rounds, in `hub.json`. | A reset link lasts 2 hours. |
| Invitation link for an account | 7 days | In `hub.json`. | It expires; an administrator can send a new one. |
| Shared invitation link | Until it is removed with `tether-hub invite remove`, or until the hub's first administrator account is created, which turns shared invitations off. See [Shared invitations](fleet-people.md#shared-invitations-without-accounts) | In `hub.json`. | `tether-hub invite remove`, which also signs out every browser that joined with it. A removed link answers "This invite link is not valid (any more). …" |
| Browser session of a member | 7 days; the newest 20 per account are kept | `sessions.json`. In the browser, a cookie named `__Host-tether-hub` under HTTPS, else `tether-hub`, with `Path=/`, `HttpOnly` and `SameSite=Strict`, and `Secure` under HTTPS. | It expires and the hub keeps only the newest 20. A password reset ends a person's sessions and revokes their tokens, and removing a member revokes their tokens ([Adding people](fleet-people.md)). |
| Browser session of a shared invitation | 30 days; at most 100 per invitation | `sessions.json`. The same cookie. | It expires; removing the invitation signs out every browser that joined with it. |
| API token (`thub_api_…`) | 1 to 365 days, or no expiry; at most 100 per account | Only a SHA-256 hash. It carries 256 random bits. | Revoke it in **Settings ▸ Tokens**. A password reset or removal of the person who created it ends it too. |
| Mac token (`thub_host_…`) | Until the Mac is removed, or its token expires | Only a SHA-256 hash, in `hub.json`. The Mac keeps it in a file only its owner can read, or in `TETHER_HUB_TOKEN`. | `tether-hub host remove`. The Mac is told "This Mac was removed from the fleet. …" A password reset, removal or demotion below administrator of the person who created a Mac token from Settings removes that Mac too. |

A token is never accepted as an argument to `tether-fleet`: it comes from the environment, which
the command and the Mac's daemon then clear. The
test command that `tether-fleet run` starts gets none of the tokens either. See
[The `tether-fleet` command and its MCP server](fleet-configuration.md#the-tether-fleet-command-and-its-mcp-server).


## What is end-to-end encrypted and what is not

| Traffic | Who can read it |
| --- | --- |
| The remote-control session between a browser and a Mac (pictures, input, device lists): a Noise session | The browser and the Mac. The hub forwards ciphertext, though the page itself comes from the hub. |
| The Mac's `config.json` | The hub: it reads it and sends the member its own copy. |
| The pairing codes members ask Macs for | The hub passes them on. |
| Build uploads, reviews, recordings, run reports | The hub, which stores them. |
| Live flow sharing and fleet agent control, and the requests and replies of agents | The hub. |
| A download from a Mac | The hub passes it on without storing it. |
| Everything between a browser or client and the hub | Whoever sits between them, unless it is HTTPS: see below. |

## Network exposure

- The hub does not serve HTTPS itself. It refuses to listen on an address other computers can
  reach unless it is given an `https://` public origin, and the public origin itself must use
  `https://` (a loopback name such as `localhost` may use `http://`), because invitation links,
  cookies and the Macs' tokens would otherwise cross the network in the clear. Put a reverse proxy in front: see
  [Over HTTPS](fleet-hub.md#over-https).
- The hub answers only to its public origin and to loopback names, takes WebSockets only from
  pages of that origin and refuses the rest (HTTP 421, 403 and 426). See
  [When the hub refuses a request](fleet-hub.md#when-the-hub-refuses-a-request).
- Behind a proxy, `--trusted-proxies` takes a comma-separated list of exact IP addresses, without
  ports or prefixes. Only a listed peer may tell the hub a client's address or host name; a
  reported address never grants local access. See [Trusted reverse proxies](fleet-proxy.md).
- A Mac opens the control channel to the hub, and keeps serving its own page on its own loopback
  port.
- The hub's state folder and its files are readable by the user the hub runs as only (mode 0700
  and 0600).

## Isolation between sessions

- **One person per device.** A device has one holder at a time, however many browsers that holder
  uses; every local agent on a Mac shares one holder. A Mac and hub that both support it
  confirm each hold with the hub before the Mac sends a picture or accepts input; older Macs or
  hubs, and pairings made at the Mac itself, rely on the Mac alone. See
  [One person per device](fleet-sessions.md#one-person-per-device).
- **Between holders.** Before the next person gets a device, the Mac withdraws the last
  session's calls and stops the recording or network capture it started. A simulator or emulator
  that the session started is shut down; one that was already running stays running, and a real
  device is never turned off. Nothing is erased: apps, app data, sign-ins and files stay for the
  next holder. Until this is done the device is refused as being cleaned up. For a clean device per
  job, use [single-use workers](fleet-disposable-workers.md#disposable-workers). See
  [One person per device](fleet-sessions.md#one-person-per-device).
- **What a device pool restricts.** With a `device-pools.json`, a Device control token reaches only
  the devices of the pools it is listed in, for at most the pool's lease limit. Without the file,
  any such token can take any eligible device; `TETHER_HUB_REQUIRE_DEVICE_POOLS` makes a missing
  file a refusal. See [Restrict device control by pool](fleet-device-control.md#restrict-device-control-by-pool).
- **What a single-use simulator worker guarantees.** It is for a dedicated macOS account and an isolated
  hub, and it checks Simulator's pasteboard sync before it boots, before it advertises and when it
  opens a session, and retires instead of serving if sync is on. Polling cannot catch a change
  between two checks. See [Disposable workers](fleet-disposable-workers.md#disposable-workers).
- **What a shared device does not isolate.** With Simulator's **Automatically Sync Pasteboard** on,
  every simulator on a Mac shares the Mac's clipboard, so a holder can paste what anyone last copied
  there, and what they copy reaches the Mac. See
  [Simulators and the Mac's clipboard](fleet-sessions.md#simulators-and-the-macs-clipboard).

## What an installed build can reach

An app in an iOS simulator is not inside a separate machine. It is a process of the macOS user who
runs the simulator, and it can read and write that user's files outside the simulator: source
code, keys, the Tether state folder. An Android emulator is a virtual machine, and an app in it
does not see the Mac's files.

Unless told otherwise, a Mac asks the person at it before an install. Once it installs without
asking (the host was started with `--allow install_app` or `--allow all`, or the person at the Mac
answered **Always**), those the answer covers can run code as that user: members who hold one of
that Mac's iOS simulators, and tokens that may
[install a build](fleet-device-control.md#installing-from-an-agent). So:

- Join a Mac that installs without asking under a macOS account made for the fleet, or use a Mac
  that holds nothing else. Keep source code, signing keys and personal files out of that account.
- Leave installs on asking on a Mac that someone also works on, and approve builds you know.
- Give Build write and Device control tokens only to jobs you would let run a script on those
  Macs.

## What the hub stores, and how to delete it

Nearly everything is in the state folder: accounts and password hashes, hashed tokens, sessions,
the Macs, load history (samples kept for 30 days), builds, comments, recordings, flow run reports
and review hooks. See [the state folder](fleet-configuration.md#the-state-folder). Builds are kept
until they are deleted, or until the deadline set by **Schedule Deletion** (`TETHER_BUILD_TTL_DAYS`
days, 7 unless set); recordings are kept for 72 hours. The hub's log goes to standard error, outside
the folder, and names the addresses and paths of the requests it refused.

To delete everything the hub holds, stop it, then remove its state folder and its log. `host remove`
disconnects one Mac and stops its token, but keeps its load history until it is 30 days old. Each
Mac keeps its own state folder, which is deleted separately. A backup of the folder holds
everything the folder holds: protect it the same way. See
[Back up and restore](fleet-operations.md#back-up-and-restore) and
[Remove a Mac or the hub](fleet-operations.md#remove-a-mac-or-the-hub), which says how to delete a
Mac's state folder.

## Limits against abuse

- **Sign-in.** Five failed sign-ins to one account from one address (an IPv4 address or an
  IPv6 /64), or twenty to one account from one IPv6 /48, make each further try wait: 30 seconds
  at first, doubling up to 15 minutes. The answer is "Too many attempts. Try again later."
  (HTTP 429). Only four password checks run at once for people who are not signed in, and a
  sign-in that cannot start within 5 seconds is also answered 429. The hub keeps the failures of
  4,096 account and address pairs in full, and the waits of up to 200,000 more.
- **Account changes.** Four changes by signed-in members run at once (passwords, roles, invitations,
  tokens, removing a member), and one per member: a member who sends many at once waits behind
  their own, and holds up nobody else's. Four more of a member's changes may wait for their turn;
  any more are answered 429 at once. A change that cannot start within 5 seconds is answered 429.
- **Connections.** At most 4,096 at once. A client must send its request headers within 20
  seconds, and a Mac must answer a request the hub passes on within 30. The 4,096 are for every
  client together, with no share for each address: the hub drops any connection over the limit,
  a Mac's or a member's included, so one address that opens thousands keeps the others out for
  as long as it holds them. Where people you do not trust can reach the hub, limit the
  connections of one address in front of it
  ([HTTPS](fleet-operations.md#https) shows it for nginx).
- **Requests.** An API request body may be 4 KiB; a Mac's `config.json` 64 KiB.
- **Uploads.** 8 at once and 4 per person, each at most 20 minutes and averaging at least 32 KiB/s
  over each minute (less for a small file, never under 4 KiB/s), and the sizes in
  [Fixed limits](fleet-configuration.md#fixed-limits). A busy hub answers
  "The hub is busy. Try again in a moment."
- **Devices.** Queues are 32 per Mac and 4 per account, and watchers 4 per live view and 2 per
  person.

