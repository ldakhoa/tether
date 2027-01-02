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
| An administrator, signed in on the fleet page | Members, their roles and invitations, everyone's holds, and, unless `web-administration` is off, [the hub's settings, alerts, launch defaults and device pools, new Macs and updates](#what-an-administrator-can-change-from-afar). | What only the hub's own computer can do: addresses, certificates, programs, mail, sign-in rules and private alert addresses. Reading a secret that was entered before. |
| An administrator token, when the operator allows them | A [named part](fleet-hub.md#from-another-computer) of what an administrator does: reading the hub's status, settings and events, ending holds, pausing Macs, giving devices tags and revoking tokens. | People, invitations, passwords, new tokens, adding or removing Macs, webhooks, builds, recordings, and any screen or device. |
| Any other token | What its kind allows: a read-only token reads; a Build write token uploads builds and records runs; a Device control token controls devices and runs flows. See [Create a token](fleet-agents.md#2-create-a-token). | Anything beyond its kind: a read-only token only reads, and the other kinds also read. A Mac's token is not accepted as an API token. |

A Device control token can take any eligible virtual device unless you restrict it by
[device pool](fleet-device-control.md#restrict-device-control-by-pool).

### Letting an agent build on your Mac

With [a Fleet build project](fleet-cloud-ios.md), the owner starts a worker on the Mac
and chooses a repository, branch, scheme and one agent’s public token ID. The agent’s
Device control token can submit a Git commit. The worker checks that the requested
commit is approved and matches the branch tip it fetched. The Mac’s separate Build
write token uploads the result to the team library. Device pool limits govern device
access. They do not restrict what an Xcode build script can do on the Mac.

Review the code, scripts and dependencies before approving a commit. A fresh checkout
and a cleared environment still leave the build running as the Mac user. Use an isolated
account and keep signing keys and personal files out of it. Standing approval with
`--trust-branch` lets every writer of that branch supply code. Stop the worker to pause
builds. Revoke an agent’s token to withdraw its access. Compiler diagnostics can contain
source text and are shared with the requesting token only if you opt in with `--share-errors`.

[Private Watch](fleet-device-control.md#watch-a-fleet-agent) limits live viewing to
the account that owns the agent’s token. Anyone signed in to that account who has
the link can watch. Screens are unredacted. The live audience, device retention and
access to the uploaded build are separate settings.

### What an administrator can change from afar

A signed-in administrator can do [most of what the hub's own computer
can](fleet-hub.md#from-the-fleet-page). So whoever gets hold of an administrator's session or password
can, until it is noticed:

- open device pools to a token, or close them, and change limits and other settings that need no
  restart;
- add a Mac under a name of their choice and offer its devices to the team;
- send the hub's alerts to an address of theirs, which then learns the names of Macs and devices;
- have apps start with other launch arguments and variables, such as another server;
- link a sign-in of theirs to somebody else's account, on a hub with a sign-in proxy.

They cannot read an alert address, a secret or a launch variable that is there already, reach a
private address through an alert, run a program on the hub, install anything but a released Tether on
a Mac whose owner allows updates, or undo a protection that was turned off for the page. What limits
the harm:

- Every change needs the cookie and a request from the hub's own page, asks for the role again right
  before it is made, and is recorded as `admin.changed` with who made it. No administrator token can
  make one.
- A person who loses the role changes nothing from that moment on. A password reset ends their
  sessions. What they changed stays, so read the [events](fleet-hub.md#recent-hub-events) and look at
  the links, destinations, pools and Macs after an account was taken over.
- `tether hub config set web-administration off` refuses all of these changes, at once and to every
  administrator. It can be turned off from the page and on again only on the hub's computer. Use it
  where the people who administrate the team should not administrate the hub.

### With a sign-in proxy

With [sign-in through a proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy), the
hub also trusts:

- **The keys at `keys_url`.** Whoever can sign a token with one of them, for the configured
  issuer and audience, can sign in as any person `new_people` lets in, or as anyone already
  linked. Keep the key address on HTTPS under your company's control.
- **The identity provider's email check.** The first sign-in links a person to the account with
  the same email (an administrator's account excepted: only a sign-in the owner, the operator or
  an `admin` rule for that exact email confirmed reaches it, and promoting a member drops the
  ones nobody confirmed; a promoted member without a password needs a reset link or the
  operator's `sign-in-proxy link`). When tokens carry no `email_verified`
  claim, the hub trusts the provider to have checked the address; a provider that lets people
  set an unchecked email lets them take over a member's account on its first proxy sign-in. An
  `admin` rule does not trust such a token, unless you set `provider_verifies_email`: then the
  same provider would let them become an administrator.
- **The proxy itself, for whom it lets through.** The hub checks the token's signature, not how
  the request reached it, so a token that leaks lets its holder in until the token's `exp` plus
  60 seconds, wherever they send it from. The session it opens ends then too, unless newer
  tokens keep arriving. What the holder made in it stays: an API token they created works until
  it expires or is revoked, so check **Settings ▸ Tokens** after a leak.

What ends access, and what does not:

- **Removing a person** keeps them out: their email and the sign-ins linked at that moment are
  remembered (as hashes) and refused until they are invited again. Their access at the provider
  has to end too, because a sign-in that was unlinked before the removal is not remembered.
- **A password reset** unlinks every sign-in of the account, and a password change all but the
  one that came with the request. That puts out a stranger who linked their own sign-in with a
  password they found out. An administrator then confirms their sign-in again with the new
  password, also one an `admin` rule made.
- **Ending a member's sessions**, with a password reset or by signing them out on every
  browser, does not keep out the member themselves while they still pass the proxy: the next
  token links them by email and signs them in again. Remove them from the team, or stop them at
  the proxy.
- **Stopping a person at the proxy** ends their session with their last token, not the API tokens
  they made. Remove them from the team, or reset their password, to end those too.
- **Removing `sign-in-proxy.json`** stops new proxy sign-ins; sessions already open last until
  their token's end.
- A damaged file opens no new sessions and keeps the open ones until their tokens end.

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
- A Mac started with `--screen-previews` sends the hub [small stills](fleet-sessions.md#previews)
  of its simulators and emulators while a member looks at them. This is off unless the Mac's owner
  asks for it. Every member who can open the Mac can see them, viewers included, and a still shows
  whatever is on that screen. A device a person holds is never pictured, and neither is a real
  device. The Mac checks that before it takes a still and once more before it sends it; the hub
  checks again before it answers and throws away a still that arrives after a person took the
  device. Stills are kept in the hub's memory for a minute at most: not on disk, not in backups and
  not in any log. What a person left on the screen can be pictured once they give the device back.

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
| Password | Until changed. 8 characters at least, at most 1,024 bytes, and not one of the [passwords tried first](#limits-against-abuse). | A salted PBKDF2-HMAC-SHA512 hash, 220,000 rounds, in `hub.json`. | A reset link lasts 2 hours. |
| Invitation link for an account | 7 days | Only its hash in `hub.json`. With [email delivery](fleet-people.md#email-invitations-and-password-resets), the selected relay and recipient also receive the link. | Revoke the pending invitation or issue another one. |
| Password reset link | 2 hours | Only its hash in `hub.json`. Email delivery has the same disclosure as an invitation. | Revoke the reset, issue another one or change the password. |
| Shared invitation link | Until it is removed with `tether-hub invite remove`, or until the hub's first administrator account is created, which turns shared invitations off. See [Shared invitations](fleet-people.md#shared-invitations-without-accounts) | In `hub.json`. | `tether-hub invite remove`, which also signs out every browser that joined with it. A removed link answers "This invite link is not valid (any more). …" |
| Browser session of a member | 7 days; the newest 20 per account are kept | `sessions.json`. In the browser, a cookie named `__Host-tether-hub` under HTTPS, else `tether-hub`, with `Path=/`, `HttpOnly` and `SameSite=Strict`, and `Secure` under HTTPS. | It expires and the hub keeps only the newest 20. A password reset ends a person's sessions and revokes their tokens, and removing a member revokes their tokens ([Adding people](fleet-people.md)). |
| Browser session through a sign-in proxy | Until the token's `exp` plus 60 seconds, at most 7 days; a newer token moves the end | `sessions.json`, with the time it began and a hash of the issuer and subject. The same cookie. A second cookie, `__Host-tether-hub-signed-out` (else `tether-hub-signed-out`), `HttpOnly`, `SameSite=Lax`, holds a hash of the issuer and subject after **Sign Out**. | It expires with the token; removing the person, a role change or a password reset ends it as for any session, and so does unlinking the sign-in that opened it. |
| Browser session of a shared invitation | 30 days; at most 100 per invitation | `sessions.json`. The same cookie. | It expires; removing the invitation signs out every browser that joined with it. |
| API token (`thub_api_…`) | 1 to 365 days, or no expiry; at most 100 per account | Only a SHA-256 hash. It carries 256 random bits. | Revoke it in **Settings ▸ Tokens**. A password reset or removal of the person who created it ends it too. A password change does not: the page then says how many tokens of that person still work, so that they can revoke one they did not create. |
| [Sign-in of a command line](fleet-people.md#sign-in-a-command-line) that waits for a member, on unless the operator turns off `cli-logins` | 10 minutes and one use; at most 64 at once, 8 from one address | Only hashes of its two codes, in memory. The user code is one of 25.6 billion, and five wrong ones a minute are allowed for a member and an address. The API token is made when the command line fetches it. | Refuse it on the page, restart the hub or wait. |
| Administrator token (`thub_admin_…`), off unless the operator turns on `admin-tokens` | 1 to 90 days | Only a SHA-256 hash. It carries 256 random bits. | Revoke it in **Settings ▸ Tokens** or with [`tether hub token revoke`](fleet-hub.md#tokens-nobody-uses), or turn `admin-tokens` off. It stops when its owner is no longer an administrator; a password reset, a password change or removal of the owner ends it too. |
| Service headers file (`--hub-headers`, `TETHER_HUB_HEADERS_FILE`, `TETHER_FLEET_HEADERS_FILE`) | Until the access proxy revokes its service token | A JSON file only its owner can read. The values are never printed, logged or passed as arguments. | Revoke the service token at the proxy, then delete the file. |
| Mac token (`thub_host_…`) | Until the Mac is removed, or its token expires | Only a SHA-256 hash, in `hub.json`. The Mac keeps it in a file only its owner can read, or in `TETHER_HUB_TOKEN`. | `tether-hub host remove`, or an administrator over HTTPS with [`POST /api/hosts/:host/remove`](fleet-api.md#post-apihostshostremove). The Mac is told "This Mac was removed from the fleet. …" A password reset, removal or demotion below administrator of the person who created a Mac token from Settings removes that Mac too. |

A token is never accepted as an argument to `tether-fleet`: it comes from the environment, which
the command and the Mac's daemon then clear. The
test command that `tether-fleet run` starts gets none of the tokens either. See
[The `tether-fleet` command and its MCP server](fleet-configuration.md#the-tether-fleet-command-and-its-mcp-server).

[`tether-fleet setup agent`](fleet-agents.md#3-connect-an-agent) writes no token into a coding
agent's configuration: the entry names a variable or a private file. It changes a file only with
`--write`, keeps the earlier one beside it with the same permissions, and hides values written into
an existing entry when it shows them. The backup holds whatever the file held before, including
secrets of your other servers, so treat it like the file.

## What is end-to-end encrypted and what is not

| Traffic | Who can read it |
| --- | --- |
| The remote-control session between a browser and a Mac (pictures, input, device lists): a Noise session | The browser and the Mac. The hub forwards ciphertext, though the page itself comes from the hub. |
| The Mac's `config.json` | The hub: it reads it and sends the member its own copy. |
| The pairing codes members ask Macs for | The hub passes them on. |
| Build uploads, reviews, recordings, run reports | The hub, which stores them. |
| Live flow sharing and fleet agent control, and the requests and replies of agents | The hub. |
| A download from a Mac | The hub passes it on without storing it. |
| [Files and ports of a held device](fleet-files-and-ports.md) over its lease channel | The hub: TLS ends there, and it forwards the bytes without reading or keeping them. They are not encrypted from end to end, unless what goes through a port is. |
| [The live screen of a held device](fleet-api.md#the-messages-of-a-screen-socket) and the input sent to it | The hub, which forwards them without reading or keeping them. |
| Steps and commands [inside a held device](fleet-device-control.md#work-inside-the-held-device), with their logs and output | The hub, which forwards them without keeping them. |
| Everything between a browser or client and the hub | Whoever sits between them, unless it is HTTPS: see below. |

## Network exposure

- Use [a private HTTPS listener](fleet-access.md) or a
  [reverse proxy](fleet-hub.md#over-https) to protect invitation links, cookies
  and Mac tokens. A public origin outside loopback requires `https://`.
  The `--listen` socket always uses HTTP. Keep it on loopback when using `--https`.
  With a separate proxy, restrict access to that socket to the proxy itself.
- The hub answers only to its public origin and to loopback names, takes WebSockets only from
  pages of that origin and refuses the rest (HTTP 421, 403 and 426). See
  [When the hub refuses a request](fleet-hub.md#when-the-hub-refuses-a-request).
- The hub asks a DNS provider or a certificate authority only when an operator runs `access issue`,
  `renew` or `publish-address`. A certificate puts the public name in public logs, and
  [publishing the address](fleet-access.md#publish-the-hubs-address) lets everyone who knows the
  name look up the hub's private address. The provider gets the name, the address and a record
  comment that says a Tether Fleet hub wrote it. Tokens go to the provider only, and its answers
  are never printed or logged.
- Behind a proxy, `--trusted-proxies` takes a comma-separated list of exact IP addresses, without
  ports or prefixes. Only a listed peer may tell the hub a client's address or host name; a
  reported address never grants local access. See [Trusted reverse proxies](fleet-proxy.md).
- A Mac opens the control channel to the hub, and keeps serving its own page on its own loopback
  port.
- The hub's state folder and its files are readable by the user the hub runs as only (mode 0700
  and 0600). Keep the folder outside your checkout. When the hub creates the folder it adds
  a `.gitignore` that ignores everything inside it. Existing folders keep their own rules.
  This precaution cannot protect files already tracked by Git or added with force.

## Isolation between sessions

- **One person per device.** A device has one holder at a time, however many browsers that holder
  uses; every local agent on a Mac shares one holder. A Mac and hub that both support it
  confirm each hold with the hub before the Mac sends a picture or accepts input; older Macs or
  hubs, and pairings made at the Mac itself, rely on the Mac alone. See
  [One person per device](fleet-sessions.md#one-person-per-device).
- **Dashboard reservations on Linux and WSL 2.** The signed-in owner can take the one
  connection of an eligible [emulator reservation](fleet-device-control.md#open-an-android-emulator-in-the-dashboard).
  This uses the device token's pool permissions. As with the agent screen socket, the hub relays
  the pictures and input in the clear inside the two transport connections. Use a trusted hub
  and HTTPS. There is no Mac pairing or saved browser access.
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
- **What an admission program decides.** With [`admission-command`](fleet-admission.md) the
  operator's own program can refuse a claim or change its place in the queue. It can only narrow
  what the hub allows: every check of the hub is made before it runs and again after it.
- **What a single-use simulator worker guarantees.** It is for a dedicated macOS account and an isolated
  hub, and it checks Simulator's pasteboard sync before it boots, before it advertises and when it
  opens a session, and retires instead of serving if sync is on. Polling cannot catch a change
  between two checks. See [Disposable workers](fleet-disposable-workers.md#disposable-workers).
- **What a fresh guest does not isolate.** A single-use worker deletes its simulator or emulator
  after one lease (`retention=discarded`). The Mac, its macOS account, the runtime or system image and the
  network stay the same for the next one. It is not a fresh virtual machine, and
  `isolation=vm` never matches. See
  [What a fresh guest is, and is not](fleet-disposable-workers.md#what-a-fresh-guest-is-and-is-not).
- **What retention `none` promises.** A [booking that asks for
  it](fleet-disposable-workers.md#book-a-device-that-leaves-nothing-behind) gets only a guest that is
  deleted afterwards. The hub and the Mac refuse to store or share anything of it, and the receipt says
  whether the Mac confirmed the deletion. The installed build stays in the library, and what the caller
  fetches is the caller's to protect.
- **What copies of a saved device share.** Each worker made from a
  [saved device](fleet-disposable-workers.md#save-a-device-you-set-up) gets its own copy and is deleted
  after its lease, so nothing passes from one lease to the next. All copies start with the accounts,
  app data, saved passwords and in-app identifiers of the device that was saved, and whoever holds a
  copy can use them. Save only test accounts. The files stay on that Mac in a folder that only the
  worker's account can read, and are not encrypted beyond what the disk does. The hub learns a
  baseline's name, version and digest, never what is in it.
- **Who can add a saved device.** The person who runs the Mac, and, where three people agreed, whoever
  [holds one of its disposable devices](fleet-disposable-workers.md#save-the-device-you-hold): the
  Mac's owner names the versions in the workers file, the hub's operator adds `"baselines"` to the
  pool, and the caller connects with `--allow-save-baseline`. All three are off by default. What such a
  device holds is then readable by every token whose pool has that Mac: accounts, messages, app data
  and whatever else the job left in it. Nobody checks the contents. A device in which commands or adb ran, or
  whose apps got the hub's launch defaults, is refused, because nobody could say what it carries. A
  booking with retention `none` and one that was handed over cannot save. A version never replaces
  another, and it is offered only once the workers file names it as a target. From then on every
  worker of that local pool may start from it. When their tokens lie in different pools of the hub,
  what was saved in one of them reaches the others.
- **Who can remove a version.** The person who runs the Mac and, only where the workers file says
  `"remote_remove": true`, an administrator of the hub. Such a request [names one
  version](fleet-disposable-workers.md#remove-a-version-from-another-computer) and nothing else; the
  Mac's supervisor makes the checks it makes for its owner, stops nothing for it and leaves whatever is
  in use. A device token cannot ask. The Mac never learns who did, and the hub's events say it.
- **Files of a held device.** With `--fleet-agent-files`, the Mac keeps each hold's files in a
  folder of its own, which only the token that holds the device reaches through the hub, with a
  key used once. The Mac deletes the folder before the next person gets the device. Apps in every
  simulator on a Mac run as the same macOS user, so an app an adjacent job installed could read
  files of that user, these included. Other clients cannot reach them through the hub or Tether.
  See [Files and ports of a held device](fleet-files-and-ports.md#what-this-does-not-isolate).
- **Ports of a held device.** With `--fleet-agent-ports`, the token that holds a virtual device can
  connect its `localhost` ports with ports of its own machine, up to 8 at a time. The Mac's owner
  and the hub's operator can [name the only ports](fleet-files-and-ports.md#allow-only-some-ports)
  it may use. On the Mac, Tether
  listens on the loopback interface only and serves a connection only when macOS says that a process
  of a simulator with a rule for that port made it; it connects only to a port that a process of the
  held simulator listens on. Nothing else on the Mac can be reached through a rule. The rules are
  closed before the next person gets the device. On an emulator no rule leads to the adb daemon, but
  an app there can pass a connection on to one that asks for no key, unless the device is
  disposable, where the daemon is closed to apps. On the agent's machine a forwarded port is open to
  every program and user there. Rules do not change what an app in a simulator or an emulator can
  reach by itself, which for a simulator and for an emulator that is not disposable includes the
  Mac's own `localhost`. See
  [What this does not isolate](fleet-files-and-ports.md#what-this-does-not-isolate).
- **adb of a held emulator.** With `--fleet-agent-adb`, the token that holds a single-use Android
  emulator can run any command in it, as root on most images, without a question at the Mac. Tether
  passes on a fixed list of adb services to that one emulator and never to another device or to the
  machine's own adb server. The emulator is deleted after the hold and cannot be saved, so nothing a
  shell did there reaches the next one. Nor does the shell reach the loopback of the machine that
  runs the emulator, where other emulators and adb servers listen: adb is offered only where that way
  is closed outside of Android, as the next point says. See
  [Why only a disposable emulator](fleet-files-and-ports.md#why-only-a-disposable-emulator).
- **The live screen of a held device.** With `--fleet-agent-screen`, or `"screen"` in the
  `limits.offer` of a workers file, the token that holds a simulator or an emulator can watch its
  screen and touch it, through the hub and for the length of the hold.
  Whoever holds a device can already take screenshots and tap with the tools; this adds everything
  that shows in between, such as a notification or a password while it is typed. The hub looks up the
  hold and the token again each second, so a revoked token loses the picture too. Every finger is
  lifted before the next person gets the device. Nothing is stored, and touches are not in the Mac's
  list of activity, unlike what a tool did. Lab phones never offer it. See
  [Show a held device in your own program](fleet-device-control.md#show-a-held-device-in-your-own-program).
- **What separates disposable emulators on one machine.** An emulator image for development gives a
  root shell to whoever reaches its adb port, so the way from a guest to the machine's loopback is
  closed before the device is offered. On a Mac the emulator's process cannot connect to the Mac at
  all except on ports 53 and 8081. It cannot connect anywhere over IPv6. These limits also apply
  to a root shell in the guest and cover an adb server on port 5037. On Linux, rules inside
  Android protect against apps. A shell on the device can change those rules, so a Linux
  emulator that offers adb has no network. On both systems, apps cannot reach their own device's adb
  daemon. Not guaranteed: anything on ports 53 and 8081, the machine's local network, other users of
  the machine, who reach every emulator's ports, up to 30 seconds after a crash of Android's network
  daemon, and an emulator that a person started. See
  [What a leased app can reach](fleet-configuration.md#what-a-leased-app-can-reach).
- **Android in a container is held in by less.** A Linux worker without KVM can lend a
  [privileged container](fleet-disposable-workers.md#android-in-a-container-without-kvm), where root
  in Android is root on the machine and the kernel is shared. The worker closes the known ways to
  root before it offers the device and never offers adb on it, but one fault in Android or the
  kernel is enough. Its account may use the container engine, which is as good as root too. Use a
  machine that holds nothing else.
- **Plan for the engine's disk as well as the worker's.** On a Linux worker using a local Docker
  Engine, `limits.free_disk_gb` covers the worker state folder. For Android data volumes the
  worker checks the engine's own data root. It keeps a 4 GiB floor plus
  `limits.container_disk_bytes` for **each** Fleet volume (default 536870912 bytes, or 512 MiB).
  For example, set `"container_disk_bytes": 1073741824` in `limits` for 1 GiB per device. Two
  volumes then need 6 GiB free. The worker checks again after it creates the volume and before
  starting Android. Existing volumes keep the amount they started with across restarts.
  This check controls admission. It cannot limit writes by running guests or other programs.
  Use the engine's standard local volume storage on the same filesystem as its data root.
  Separate mounts, remote engines and Docker Desktop's virtual disk are outside this check.
- **An interrupted cleanup can leave a claim.** If the disk or a volume's claim cannot be
  verified, the worker refuses a new device. Check the engine and run `tether-fleet worker check`
  with the workers file. For a stopped slot, preview `tether-fleet worker recover workers.json 1`
  with your file and slot, then use `--apply` if the report matches. Recovery requires the private
  record and verifies the Fleet label on every remaining resource before removing any. A changed
  owner or an unavailable engine leaves the slot for inspection.
- **What a shared device does not isolate.** With Simulator's **Automatically Sync Pasteboard** on,
  every simulator on a Mac shares the Mac's clipboard, so a holder can paste what anyone last copied
  there, and what they copy reaches the Mac. See
  [Simulators and the Mac's clipboard](fleet-sessions.md#simulators-and-the-macs-clipboard).

## Commands inside a held device

An agent never gets `simctl`, and that is not caution about single commands. A program that a
simulator starts is a process of the Mac: it runs as the Mac's user and can read and write that
user's files. `simctl` itself also copies from and to paths of the Mac. A way to run either would be
a way to run anything on the Mac. So a job names a step, such as a permission or a location, and the
Mac runs its own tool for it on the held device only. No step takes a device, a path of the Mac or
the words of a command ([Work inside the held device](fleet-device-control.md#work-inside-the-held-device)).

An Android emulator is a virtual machine, and its shell stays in the guest. What a command changes
there cannot be listed, and so not put back for the next person. A job may therefore run any command,
but only in the emulator of a [single-use worker](fleet-disposable-workers.md#disposable-workers) on a
Mac, which serves one hold and is deleted with it. An emulator that stays refuses commands.

Three people have to agree: the agent's operator with `--allow-guest-commands`, the person at the Mac
at the first command of each hold or with `--allow run_in_guest`, and the hub's operator, whose pool
can leave `"commands"` out. No answer at the Mac is remembered for a later hold. Tether opens the
connection to the emulator's adb daemon itself, for one command at a time, and never hands it to the
agent. A worker on a Linux machine offers no commands.

- **What a step tells about the Mac.** A failed step gives a fixed sentence. In answers, logs and
  crash reports the paths of the Mac and its user name are replaced. This works on text: a log line
  in which an app wrote such a path in another form, encoded for example, passes. Logs and crash
  reports also contain whatever the apps of the hold wrote there, and an agent's model reads it.
- **What a command can reach.** The guest's network, as an app in it can: the internet and the
  machines on the Mac's network. The worker's sandbox refuses the emulator every connection to the
  Mac itself but ports 53 and 8081, also from a root shell. [What a leased app can
  reach](fleet-configuration.md#what-a-leased-app-can-reach) has the details.
- **What outlives a command.** Ending a command ends the processes it started, found by a mark in
  their environment. One that removes the mark goes on until the hold ends. Then the emulator is
  stopped and its folder deleted, with its files, accounts and logs. If the worker is ended before
  that, the emulator is offered to nobody again, and a new worker starts with a new one.
- **What a command can use up.** One is refused while the Mac has less free space than its owner
  keeps. One that already runs can fill the emulator's own disk, which has a fixed size.
- **What outlives the hold.** Nothing of a disposable device. On a device that stays, the Mac puts
  settings, permissions, language and location back and keeps the device from everyone who comes
  through the hub until that worked, also when Tether was ended in between. Data of an app stays.

## What a held device reaches through the agent's machine

With `--allow-ports`, an app on the held device reaches the ports of the agent's machine that a
`reverse` rule names, and nothing else there. `adb reverse` makes such a rule and is refused without
the option, also with `--allow-adb`. `--allow-hosts` adds hosts that machine reaches, for a
staging server on a private network. The device is the less trusted side, so the agent's machine
decides alone, and by address:

- Only a listed host is reached, on the listed port. The list is fixed when the hold or the MCP
  server starts, so what an agent reads on a page or a screen cannot widen it.
- A name is looked up for every connection, and the connection goes to the address that was checked.
  A name that starts to answer with `127.0.0.1` or a metadata address leads nowhere.
- The agent's machine itself, link-local, multicast and cloud metadata addresses are never reached,
  also when an IPv6 address wraps them.
- The hub and the Mac are not told the host. They carry the bytes, so what is not encrypted can be
  read there.

The host sees the agent's machine as the one that asks, with whatever that machine's address opens.
List a host only when every app on the held device may use it.

`--allow-egress` goes further, for a disposable Android emulator only: its whole web traffic goes
through the agent's machine while the agent wants it to. The same checks hold for each request, and
these besides:

- Without `--allow-hosts` every host the agent's machine reaches is open, its private network
  included. In a network the app has no business in, give the list.
- The proxy opens no port on the agent's machine. It answers only what comes through the hold's own
  port rule, so no other program or person there can use it. Whoever runs the Mac that carries the
  hold could send requests through it as the app does, for as long as the hold lasts.
- A connection carries one request to one server, chosen from the request line alone. The `Host`
  the server gets is the one that was checked, and a request that two programs could read
  differently is refused, so that nothing reaches a second host behind the first.
- A proxy somebody else set on the emulator is neither replaced nor taken away.
- It is not a filter for the app. What does not follow the system proxy leaves the emulator its own
  way.

## What an installed build can reach

An app in an iOS simulator is not inside a separate machine. It is a process of the macOS user who
runs the simulator, and it can read and write that user's files outside the simulator: source
code, keys, the Tether state folder. An Android emulator is a virtual machine, and an app in it
does not see the Mac's files.

An app in a simulator can also open the Mac's `localhost` ports and that user's Unix sockets, start
the Mac's own programs, end that user's processes, and read the arguments and environment they were
started with, tokens included. The data of every other simulator of that user is open to it too, so
an app one person installs can read what another person's app stored on a different simulator of the
same Mac.

A macOS account made for the fleet limits this to what that account has. The files of the other
accounts are closed to it when their home folders are: other accounts can often list a home folder,
so set it to its owner only (`chmod 700 ~`). macOS does not let it end processes of other accounts
or read their environment. What the account does not change: every `localhost` port of the Mac stays
open to it, whichever account listens there, and simulators in the same account can still read each
other's data. Do not make it an administrator, because administrators can change what is in
`/Applications`.

A single-use worker can keep its simulators [in a sandbox](#simulators-in-a-sandbox), which closes
most of this.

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

[`tether lend`](fleet-lend-and-borrow.md) follows this: it asks once, before anything is lent, and
borrowers cannot install a build unless you give `--allow-installs`. The hub it makes listens on
loopback only and has an owner from the start, so nobody can claim it. Its token for this user
borrows and returns devices and does nothing else.

An installed build also receives what the hub's
[launch defaults](fleet-configuration.md#launch-defaults) give its app ID. Whoever may install an
app on a device, from the hub's builds or another way, can install one with that ID that shows or
sends the values, so keep them to what those people may know. That holds for arguments as much as
for variables, and arguments do not make a flow run private.

### Simulators in a sandbox

With [`"sandbox"`](fleet-disposable-workers.md#simulators-in-a-sandbox) a single-use worker runs its
simulators in a sandbox of macOS. The kernel then refuses their apps, and everything else on the
device:

- reading and writing files outside the device's own folders, except the runtime and the parts of
  macOS every program reads. That includes the data of other simulators and the Tether state folder;
- starting the Mac's own programs;
- ending processes outside the device, reading their memory and listing them;
- outbound connections to the Mac's `localhost`, except the ports the target names and one port
  per device for Tether's capture proxy. The proxy refuses loopback destinations.
- outbound connections over IPv6 and multipath TCP to anywhere but those ports. The sandbox cannot
  tell every IPv6 way to write the Mac's own address from other addresses. An app that needs a
  server with nothing but IPv6 does not reach it.
- outbound connections to Unix sockets outside the device's own folders, except the system
  sockets for `mDNSResponder` and `syslog`.

**What it does not cover:**

- **The arguments and environment of the user's other processes can be read** by an app that guesses
  a process number. macOS does not ask the sandbox about it. A token that a program was started with
  is open to the app. Only a macOS account of its own closes this.
- **The local network and the internet stay open over IPv4.** Apps may be able to reach services on
  the Mac's network addresses. They can also bind ports and accept incoming connections on the Mac's addresses.
- **An allowed loopback port can change hands.** The sandbox checks port numbers. It cannot tell
  which service is listening. The capture proxy's port is chosen at boot and is free between
  captures. Keep sensitive services off the declared ports and the proxy range (30000–39999).
- **Apps can read the user's global preferences.**
- **Shared memory of the user's other programs** can be opened by an app that knows its name.
- **The Mac's process manager answers.** The device needs the system service `runningboard` to install
  apps, so an app can talk to it. An app can also ask for a task name port, which tells who a process
  is and gives no control over it.
- **The kernel, the graphics card and the simulator service are shared.** The sandbox is not a
  virtual machine, and `isolation=vm` does not match such a device.
- **It rests on functions of macOS that Apple does not document.** A new macOS or Xcode can stop it.
  Tether checks each device after every boot and while it runs, and then offers none.
- Between two checks, ten seconds apart, a device that got out of its sandbox would not be noticed.
- Tether itself is outside the sandbox. It refuses to follow a symbolic link in a device's folder,
  but an app that swaps a folder for a link in the instant after that look could redirect one of its
  reads or writes.

So use it together with an account made for the fleet, not in place of one: the account protects
what the sandbox leaves open, and the sandbox keeps the simulators of one account apart.

## What an admission program can reach

The [admission program](fleet-admission.md) runs on the hub's computer as the hub's user, so it can
read what that user can read, the state folder included. Treat it as part of the hub:

- Only root and the hub's user may be able to change it or a folder above it. The hub checks before
  each run and refuses the claims when that is no longer so.
- Only the settings file and the hub's command line can name it. No request, account or token can.
- It starts with none of the hub's variables but `PATH` and `HOME`, and with none of its open files
  or sockets. It is told names and IDs, never a token, its hash, an address or an email address.
- What a client sends as `metadata` reaches only the program: the hub does not store, list or log
  it. Any holder of a token can write anything there, so it proves nothing about who asks.
- At most 8 run at once and 64 claims wait. One account has at most 4 that run and 8 in all, so it
  cannot take every turn. Each run takes at most `admission-timeout`.
- A client whose claim fails learns only that it failed. The reason is in the hub's events.

## Installing runtimes and images

A hub's administrators can install and remove
[iOS runtimes and Android images](fleet-macs.md#from-the-hub) on a Mac only after the
person at that Mac allowed it with `component-installs`, and only while the hub's own setting of
the same name allows it. Both are off by default. No API token can ask, except for
[a booking](#what-a-booking-can-have-installed) where both sides say `bookings`.

What it lets an administrator do to such a Mac: use its disk and network for a runtime or an image
from Apple's or Google's own tools, and remove one that Tether installed and no device uses.

What it does not:

- **Run anything else.** The hub sends an action, a platform, a version, a kind of image, a time
  limit and a request ID. The Mac reads each into its own checked value and builds one of a fixed
  list of `xcodebuild`, `simctl` and `sdkmanager` commands from them, without a shell. A version is
  digits and dots, an API level is digits, the kind comes from a list of five. There is no field for
  a path, an address, a package name or an option.
- **Fill the disk.** The Mac refuses when an installation would leave less than it keeps free.
- **Accept a license.** Only `--accept-android-licenses` on the Mac does, and the Mac's log says
  which one.
- **Remove what others installed or use.** Tether keeps a private record of what it installed and
  leaves alone everything that is not in it or changed since.
- **Read the tools' output.** It stays in a bounded private log on the Mac, in
  `~/.local/state/tether/components`. The hub gets a reason from a fixed list.

Simulators of another macOS account on the same Mac count as devices in use only while they run,
because their folders are private to that account. On a Mac that several accounts use, look there
before you remove a runtime.

### What a booking can have installed

With `component-installs` at `bookings` on the hub and on the Mac, whoever holds a device control token
can have a Mac [install a system](fleet-macs.md#for-a-booking) for a booking that says so. That is all
it adds: such a request never lists or removes anything, and the Mac checks that itself.

- **The disk of your Macs** is what a member could fill. Name the versions you want with `component-ios`
  and `component-android`. A Mac installs one system for each platform at a time and keeps its free
  space, at most two installations run for one account and eight in all, and one that failed is not
  tried again on that Mac for ten minutes. Nothing deletes a system by itself.
- **A token causes work only on the Macs it may use**: the computer whose worker would make the device.
  `"downloads": false` in the Mac's row of the device pools forbids it for that Mac.
- **Nobody learns of other Macs.** `explain` and the refusals speak of the Macs the token may use, never
  by name, and a receipt never says which Mac installs.
- **The hub trusts the Mac's word** that a system is there only until the Mac should offer the device. If
  it does not within three minutes, the booking goes on without that Mac.
- **The events** say which system was asked for because of a booking, without the booking or a person,
  so a booking that [leaves nothing behind](fleet-disposable-workers.md#book-a-device-that-leaves-nothing-behind)
  is not named there.

## Updating Tether on a Mac

A hub's administrators can [update Tether on a Mac](fleet-operations.md#the-macs) only when the
person at that Mac started it with `--hub-updates`: on the hub's own computer, or signed in on the
fleet page while the hub's setting `web-administration` is on. No API token and no other member can
ask. A machine that only runs [workers](fleet-operations.md#machines-that-only-run-workers) needs
`"hub_updates": true` in its workers file instead.

An administrator can ask the machine to install a newer released version of Tether, up to the
hub’s own, and restart its Tether services. On [Linux and WSL 2](fleet-operations.md#linux-worker-updates)
the user can also opt in through `tether-fleet join`. The worker downloads the matching archive,
`SHA256SUMS` and `SHA256SUMS.sig` from the same GitHub release over HTTPS. The checksum detects a
damaged or mismatched archive. The signature is made when the release is, with the key that signs
the Mac app’s updates; its private half is kept off GitHub, and the worker holds the public half. A
release whose files were changed on GitHub afterwards, or that has no signature, is not installed.
The signature covers updates only: the first [install](fleet-cli.md#install) of `tether-fleet` is
checked against `SHA256SUMS` alone.

What it does not:

- **Choose where it comes from.** The hub sends a request ID, a version of three numbers, and
  whether to wait for agents. There is no field for an address, a package, a channel, an option or a
  command. The Mac finds out itself how Tether was installed, and runs that package manager with
  fixed words, a small environment and a time limit. On Linux Tether uses `/usr/bin/curl` with
  HTTPS-only redirects, checks the archive and replaces just the service user’s own
  `~/.local/bin/tether-fleet`. It refuses a link in place of the program, `.local` or `bin`.
- **Go back to an older version**, which could have a fault that was mended since.
- **Use more rights.** Everything runs as the user of the service, never with `sudo`. An
  installation is left alone when another user owns the package's folder, the package manager or the
  folder that one is in, or when everyone or a group may write to one of the three. Three groups
  do not count: `admin` on a Mac, which Homebrew gives its folders to; on Linux, the group a user
  has to themselves; and the group of a system folder such as `/usr/local/bin` that root opened to
  it. Tether looks at these places, not at each file of the package or at the folders above them.
- **Read what the package manager prints.** It stays in a private file on the Mac. The hub gets a
  stage and a reason from fixed lists.

A worker cannot update anything. It leaves the request, which holds an ID, a version, whether to wait
for agents and the time, in a private folder of the supervisor. The supervisor reads its own workers
file again, uses a request once, drops one that is older than a minute or was left for an earlier
supervisor, and starts the updater, which makes every check above itself. An app in a simulator runs
as the same user and could write to that folder; with `hub_updates` on it could so start an update to
a newer released version, and nothing else. One file allows the update of the whole installation: a
second supervisor or a service that runs from it restarts too, whatever its own setting is. The
random ID the workers of a machine share is told to the hub, which shows it to its administrators
only: it says which workers sit on one machine, and is not made from the hardware.

Whoever controls the package a Mac installs controls that Mac's Tether, with or without this option.
Leave it off where each version has to be looked at first.

## What the hub stores, and how to delete it

Nearly everything is in the state folder: accounts and password hashes, hashed tokens, sessions,
the Macs, load history (samples kept for 30 days unless `load-history` says otherwise), builds,
comments, recordings, flow run reports and review hooks. See [the state folder](fleet-configuration.md#the-state-folder). Builds are kept
until they are deleted, or until the deadline set by **Schedule Deletion** (`TETHER_BUILD_TTL_DAYS`
days, 7 unless set); recordings are kept for 72 hours. The [hub events](fleet-hub.md#recent-hub-events)
(30 days, at most 100,000) and the [usage figures](fleet-operations.md#usage) (90 days) hold typed
names, IDs, Mac names, reason codes and numbers: no addresses, paths, request text, member names,
email addresses or credentials. The one text kept as it was typed is the reason an administrator
gives for [ending a hold](fleet-hub.md#end-a-hold). Only administrators and tokens made for it read them.
[Alerts](fleet-alerts.md) carry a kind, a Mac's ID and name, a number and the fleet page's link;
their destinations and Slack's secret URLs are in `alerts.json`, which only the hub's user may
read, and a destination on a private address needs `"private": true`. The hub's log goes to standard error, outside
the folder, and names the addresses and paths of the requests it refused.

What a caller says about itself, a booking's `--label` and an agent's label, is kept only in memory
with the booking or the held device. The hub shows both to its owner and to administrators, and
`--label` also to somebody the booking is handed to. It never writes them to its events, its log or
a webhook. Both are names the caller chose: nothing is decided by them. A run ID made in CI is a
hash, but of values somebody who knows the repository may guess, so treat it as public.

Which [kinds of device](fleet-disposable-workers.md#kinds-learned-from-bookings) bookings asked for in
vain is kept in memory for a day, as numbers without who asked, and told to the Macs whose workers may
learn them. Only the pools the booking's token may use hear of it.

To delete everything the hub holds, stop it, then remove its state folder and its log. `host remove`
disconnects one Mac and stops its token, but keeps its load history until it is as old as the history
the hub keeps (30 days by default). `host-retention` does the same to
[Macs that stay away](fleet-operations.md#macs-that-stay-away); it is off by default. Each Mac keeps
its own state folder, which is deleted separately. A backup of the folder holds everything the folder
holds: protect it the same way. See
[Back up and restore](fleet-operations.md#back-up-and-restore) and
[Remove a Mac or the hub](fleet-operations.md#remove-a-mac-or-the-hub), which says how to delete a
Mac's state folder.

## What leaves your network

The hub and the Macs send nothing about their use to the Tether project: there is no telemetry,
crash reporting or license check. These are the connections they make outward, and each but the
update check of the Mac app happens only when someone set it up or asked for it.

| What | When | What is in it | How to turn it off |
| --- | --- | --- | --- |
| [Review webhooks](review-hooks.md) | A build's review changes | The IDs of the build and its app, the platform, the version and the new status, signed when the webhook has a key | Leave `review-hooks.json` out |
| [Alerts](fleet-alerts.md) | A Mac or booking needs a person | The kind of alert and when, a Mac's ID and name, a device's ID or a settings file's name where it is about one, a number and the fleet page's address | Leave `alerts.json` out |
| Mail relay | An invitation or password reset is emailed | The recipient's address and the one-time link | Configure no mail server |
| [Certificate authority and DNS provider](fleet-access.md) | An operator runs `access issue`, `renew` or `publish-address` | The public name, and for `publish-address` the hub's address | Do not run those commands; import your own certificate |
| [SSH tunnel](fleet-access.md#reach-the-hub-through-an-ssh-tunnel) | The hub runs with `--tunnel` | The hub's traffic, to the server you control | Leave `--tunnel` out |
| Sign-in proxy keys | The hub uses a [sign-in proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy) | A request for the proxy's public keys | Leave `sign-in-proxy.json` out |
| Quick tunnel | A Mac runs `tether serve --tunnel` | The browser page's traffic, through `cloudflared` | Leave `--tunnel` out |
| Update check of the Mac app | The Tether app looks for a new version | A request to the project's GitHub releases | Turn off automatic checks in the app |
| Updates of a standalone Tether | Someone runs `tether update`, or an administrator updates a Mac that allows it | A request to Homebrew's or npm's servers, by that package manager | Do not run it; leave `--hub-updates` out |
| Runtime and tool downloads | Someone runs `tether-fleet setup`, or downloads a runtime in Xcode | A request to Apple, Google or Homebrew | Do not run setup; install by hand |
| [Jev tap routing](../Core/README.md#tap-routing) | A standalone Mac, with the setting on, cannot match an intent locally | The request and the visible button labels, to OpenCode's model service | Off by default; a Mac joined to a hub never uses it |
| An agent's model | A person connects their own agent | What the agent reads: screen text, and screenshots, logs and the output of commands when allowed | Do not connect an agent, or leave out `--allow-screenshots`, `--allow-logs` and `--allow-guest-commands` |
| `run_goal` | `tether serve --run-goal` | Screen text, to the agent's vendor | Off by default |

Run records and videos are kept on the hub. Reports without a build are deleted seven days after
they finish, others with their build. Videos of passed flows are kept 3 days by default and the
whole store is limited to 20,480 MiB, both set in **Settings → Defaults**. See
[Flow runs](fleet-runs.md) and [Videos on flow reports](run-videos.md).

## Limits against abuse

- **Sign-in.** Five failed sign-ins to one account from one address (an IPv4 address or an
  IPv6 /64), or twenty to one account from one IPv6 /48, make each further try wait: 30 seconds
  at first, doubling up to 15 minutes. The answer is "Too many attempts. Try again later."
  (HTTP 429). Only four password checks run at once for people who are not signed in, and a
  sign-in that cannot start within 5 seconds is also answered 429. The hub keeps the failures of
  4,096 account and address pairs in full, and the waits of up to 200,000 more.
- **Passwords.** The waits leave someone who guesses a few hundred tries a day for an account
  from each address they have, so no account may have a password those tries would go to: a
  common word, alone or with a few digits and signs around it (`Welcome@2026`, `P@ssw0rd!`), one
  character or group repeated, or a run along the keyboard, the alphabet or the digits
  (`qwerty123`, `1qaz2wsx`). The hub knows a short list of English words and nothing about the
  person, so a name or a birthday still passes, and a password chosen before this rule stays
  until it is changed. The hub has no second factor of its own: where you need one, put the hub
  behind a [sign-in proxy](fleet-proxy.md) whose provider asks for it.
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
- **Requests.** An API request body may be 4 KiB; an administrator's change to the hub and a
  Mac's `config.json` 64 KiB.
- **Changes from the fleet page.** An administrator adds at most ten Macs an hour and sends ten test
  alerts in ten minutes. One update of Macs runs at a time.
- **Uploads.** 8 at once and 4 per person, each at most 20 minutes and averaging at least 32 KiB/s
  over each minute (less for a small file, never under 4 KiB/s), and the sizes in
  [Fixed limits](fleet-configuration.md#fixed-limits). A busy hub answers
  "The hub is busy. Try again in a moment."
- **Devices.** Queues are 32 per Mac and 4 per account, and watchers 4 per live view and 2 per
  person. Standing links, which say when a device is shared with the team, are 32 at once and 2 per
  person, for 30 minutes each.
- **Learned kinds.** Where a Mac's workers file says [`learn_kinds`](fleet-disposable-workers.md#kinds-learned-from-bookings),
  whoever may book there can make it keep up to 15 more kinds of device by asking for them. They
  are made only from what is installed, stay within the Mac's limits and give way to what the file itself
  asks for. The hub counts 64 kinds for a worker pool and 256 pools, in memory.
- **Previews.** One request to a Mac per device in ten seconds and four under way per Mac, however
  many members look. The hub keeps the stills of 256 devices at most, each up to 64 KiB.

Lab phones: a Mac lends only the real phones its operator enrolled, under random aliases, to tokens
a device pool names, and cleans each phone after a hold ([Lab phones for agents and
CI](fleet-lab-phones.md)). Every operation passes one check on the Mac: the device is virtual, or
it is enrolled there and held by the caller's own hold. A build for real devices is stored as it was
signed. The hub and the Mac never sign one and have no place for a signing identity, and of the
provisioning profile the Mac reads only when it expires and whether it contains the phone. An app
installed on a phone runs in the phone's own sandbox and not on the Mac, but it can reach what the
phone can, such as the network it is on.
