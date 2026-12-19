# Troubleshoot a fleet

Find the place where you are stuck, then the message or state you see. Each entry says why it
happens, what to do, and where the guide that explains it is. The messages are quoted as the hub,
the Mac or the browser page shows them; where one varies with a name or a number, `…` stands for
the part that varies. The tables in [Running the hub](fleet-hub.md) hold the same answers for the
hub's own refusals; this page gathers them with the rest.

- [The hub does not start or refuses requests](#the-hub-does-not-start-or-refuses-requests)
- [A Mac does not appear, is not connected, is full or is on a different version](#a-mac-does-not-appear-is-not-connected-is-full-or-is-on-a-different-version)
- [A person cannot sign in or use an invitation](#a-person-cannot-sign-in-or-use-an-invitation)
- [A device does not open, shows no picture, is busy or the session ended](#a-device-does-not-open-shows-no-picture-is-busy-or-the-session-ended)
- [Builds and uploads](#builds-and-uploads)
- [Agents](#agents)
- [CI and flow runs](#ci-and-flow-runs)
- [Collect diagnostics](#collect-diagnostics)

## The hub does not start or refuses requests

The hub writes to its standard error, one line per event, each starting with a UTC time.

| What you see | Why | What to do |
| --- | --- | --- |
| "Cannot use the state folder …: …. The hub needs a folder it can write to, on a disk with free space; choose one with --state-dir." | The folder cannot be created or written. | Run the hub as the folder's owner, free space, or choose another folder. See [When the hub cannot write its state folder](fleet-hub.md#when-the-hub-cannot-write-its-state-folder). |
| "Another hub is running with the state folder …" | A hub already uses the folder. | Stop that hub, or give this one its own `--state-dir`. |
| "Cannot listen on …: …." | The address is in use or does not belong to this computer. The message names the remedy. | Choose another `--listen` address. See [Settings](fleet-hub.md#settings). |
| "The hub would listen on …, which other computers can reach, but it does not serve HTTPS itself." | `--listen` is open to the network and no public origin is set. | Put a proxy that serves HTTPS in front, listen on loopback, and give `--public-origin`. See [Over HTTPS](fleet-hub.md#over-https). |
| "The public origin must use https://: …" | `--public-origin` starts with `http://`. | Use the `https://` address people open. |
| "“…” is not an origin. Give the address people open, such as https://fleet.example.com, without a path." | `--public-origin` has a path or is not an address. | Give scheme and host only. |
| "Set both TETHER_HUB_ADMIN_EMAIL and TETHER_HUB_ADMIN_PASSWORD, or neither." | Only one of the two is set. | Set both or neither. |
| "… started without the browser page, so members cannot open a Mac: build it with `make standalone-web` …" in the log | The hub found no `index.html` in its web root. | Point `--web-root` at a folder with the page. See [In a container](fleet-hub.md#in-a-container). |
| "The page folder … has no built index.html. Build the page with `make standalone-web` and give its folder, build/standalone/web." | The hub does not start: the folder given with `--web-root` or `TETHER_HUB_WEB_ROOT` holds no built page. | Build the page and give its folder. See [In a container](fleet-hub.md#in-a-container). |
| "Invalid device-pools.json. Check Mac IDs, modes, device token IDs and optional positive lease limits." | The pool file is not valid, so device control is refused. | Fix the file. See [Restrict device control by pool](fleet-device-control.md#restrict-device-control-by-pool). |
| "Could not open the hub's database, …: the database is from a newer version of the hub" | A newer hub used this folder. | Run that version or a later one, or use another folder. |

A request the hub refuses gets an answer that says what it received and what it expected.

| What you see | Why | What to do |
| --- | --- | --- |
| "This hub answers to …, not to “…”" (HTTP 421) | The address in the browser is not the public origin. Without one the hub answers to loopback names only. | Open the hub at its public origin, or start it with `--public-origin`. A proxy that changes `Host` must pass the public name on, or send it in `X-Forwarded-Host`. See [Over HTTPS](fleet-hub.md#over-https). |
| "This hub answers requests that come through its proxy only to …, not to “…”" (HTTP 421) | A trusted proxy sent a different host name. | Make the proxy pass the public host name on. See [What to send](fleet-proxy.md#what-to-send). |
| "A WebSocket must come from the hub's own pages, …" or "This request must come from the hub's own page, …" (HTTP 403) | The proxy drops or rewrites the browser's `Origin` header. | Pass `Origin` on unchanged. |
| "This address takes a WebSocket, and this request was not a WebSocket upgrade. If a proxy is in front of the hub, make it pass WebSocket upgrades on (the Upgrade and Connection headers)." (HTTP 426; HTTP 400 on a Mac's address) | The proxy does not pass WebSocket upgrades on. The device picture, the page's live connection and the Macs' control channels all need them. In the browser this shows as "This link is no longer available. …" on first opening a Mac and as "The connection to Tether was lost." afterwards (see [A device does not open](#a-device-does-not-open-shows-no-picture-is-busy-or-the-session-ended)). | Pass the `Upgrade` and `Connection` headers. See [What to send](fleet-proxy.md#what-to-send). |

The hub logs one line of each kind of refusal a minute, then says how many it left out. A hub that
cannot be reached at all answers neither: check `tether-hub health` on its own computer, then the
proxy. See [Collect diagnostics](#collect-diagnostics).

## A Mac does not appear, is not connected, is full or is on a different version

Start with `tether-fleet doctor` on the Mac; see [Collect diagnostics](#collect-diagnostics).

| What you see | Why | What to do |
| --- | --- | --- |
| "--hub needs this Mac's host token, as `tether-hub host add` printed it: put it in a file only you can read and pass `--hub-token-file <path>`, or set TETHER_HUB_TOKEN." | The Mac was started with `--hub` and no token. | Pass the token as the message says. See [Adding Macs](fleet-macs.md#adding-macs). |
| "The hub token file … can be read by other users. Make it yours alone with `chmod 600 …`, then start again." | The token file is open to others. | Run the `chmod`. |
| "The hub token file … is empty." / "… is not a regular file." / "Cannot read the hub token file …" | The path holds nothing, a link or a folder, or cannot be read. | Put the token, as one line, in a regular file. |
| "The host token is empty or not a single line of text." | The token has extra lines or is blank. | Save it again without extra lines. |
| "The page address must be a loopback address such as 127.0.0.1:48632." | The Mac was told to serve its page on a non-loopback address. | Use a loopback address. |
| "the name did not resolve within 10 seconds" | The Mac cannot find the hub's host name. The Mac stops waiting for a name after ten seconds, then reports it. | Check the Mac's DNS and the name in `--hub`. |
| A certificate explanation: untrusted issuer, expired, not yet valid, wrong name, revoked | The hub's certificate does not pass the Mac's check. | Fix the certificate or, for a private authority, see [A private certificate authority](fleet-operations.md#a-private-certificate-authority). |
| "The hub no longer accepts this token." | The Mac was removed or its token replaced or expired. The hub also tells the Mac which: "This Mac was removed from the fleet. …" or "This Mac's token expired. …". | Add the Mac again with `tether-hub host add` and use the new token. See [Remove a Mac or the hub](fleet-operations.md#remove-a-mac-or-the-hub). |
| "Another connection with this Mac's token took its place on the hub." | Two Macs, or two processes on one Mac, use one token. | Give each Mac its own token and start one process. |
| "The hub runs a version of Tether this Mac cannot talk to." | The Mac and the hub differ too much. | Update the older one. See [Macs and hubs of different versions](fleet-macs.md#macs-and-hubs-of-different-versions). |
| "The hub stopped answering." / "The link to the hub failed: …" / "The hub closed the link: …" | The network or the proxy dropped the link. The Mac reconnects by itself. | If it does not, check the proxy passes WebSocket upgrades. |
| "This Mac is not connected to the hub right now." (HTTP 503) | A person or agent asked for a Mac whose link is down. | Wait for it to reconnect, or find why it cannot (above). |
| "This Mac has too many requests waiting; try again." (HTTP 503) | The Mac's link is saturated. | Try again. |
| "Tether on this Mac is newer than the fleet hub’s copy of this page. Ask whoever runs the hub to update the page it serves." / "Tether on this Mac is too old for the fleet hub’s copy of this page. Update Tether on this Mac." | The Mac and the hub's page are from different versions. | Update the hub's page or the Mac. See [Keeping the page and the Macs in step](fleet-macs.md#keeping-the-page-and-the-macs-in-step). |

### The Android SDK on this Mac

A Mac that offers only Android must have an SDK that can run emulators. When it does not, the Mac
says so at the start:

| What you see | What to do |
| --- | --- |
| "The Android SDK is not installed, so Android emulators are not available." | Install Android Studio and open it once, or set `ANDROID_HOME` to an SDK folder. |
| "The Android SDK at … has no emulator." | Install the Android Emulator from Android Studio's SDK Manager. |
| "ANDROID_HOME names …, which has no emulator, so Tether uses the Android SDK at … instead." | Fix `ANDROID_HOME` or install the emulator there. |

Each is followed by "Run tether-fleet doctor android to see everything Android needs on this Mac."

## A person cannot sign in or use an invitation

| What you see | Why | What to do |
| --- | --- | --- |
| "The email or password is incorrect." | The email or password is wrong. The hub does not say which. | Check both. An administrator can send a reset link. |
| "Too many attempts. Try again later." (HTTP 429, with `Retry-After`) | Too many failed sign-ins to this account from this address. A block lasts up to 15 minutes. | Wait. If many people share one address, see [Trusted reverse proxies](fleet-proxy.md). |
| "This link is invalid or has expired. Ask your administrator for a new one." | An invitation link lasts 7 days and a reset link 2 hours. | Ask an administrator for a new one. See [Adding people](fleet-people.md). |
| "This fleet already has an administrator." | An administrator already exists. | Sign in with that account. |
| "The hub's disk is full; free some space on it and try again." / "The hub could not save the account change." | The hub could not write the change. | See [When the hub cannot write its state folder](fleet-hub.md#when-the-hub-cannot-write-its-state-folder). |
| "This invite link is not valid (any more). Ask whoever runs the hub for a new one." (HTTP 403) | The shared invitation was removed, or the hub now has accounts, which turns shared invitations off. | Create a new one with `tether-hub invite add`. See [Shared invitations without accounts](fleet-people.md#shared-invitations-without-accounts). |
| "This invite link is already open in as many browsers as it may be. Ask whoever runs the hub for a new one." (HTTP 409) | The invitation is in use in 100 browsers. | Create another invitation. |
| Signed out after a hub restart | The hub could not save the members' sessions. The log says "could not save the members' sessions". | Free space. The hub logs "saved the members' sessions again" when it can; wait for that line before you restart it. |
| A device link opens "Sign In to See This Fleet" | Your sign-in in this browser has ended, or you have not signed in there yet. | Choose Sign In, sign in on the fleet page, then open the device again from Devices. On a hub without accounts the page says "Join This Fleet" instead: open the invite link you were given. |

## A device does not open, shows no picture, is busy or the session ended

| What you see | Why | What to do |
| --- | --- | --- |
| "This link is no longer available. Open Devices and choose the device again." | The page could not pair with the Mac. The usual cause on a new set-up is a proxy that does not pass WebSocket upgrades: the hub then logs "refused a request from … with HTTP 426 for /h/…: it was not a WebSocket upgrade". It also appears when the page was opened without a pairing or saved code, or when the Mac refused or did not answer the pairing. | Check the hub's log for HTTP 426 and pass the `Upgrade` and `Connection` headers ([What to send](fleet-proxy.md#what-to-send)); otherwise open Devices and choose the device again. |
| "The connection to Tether was lost." (repeating) | A browser that has paired with this Mac before could not keep its connection, and keeps trying. Behind a new proxy the cause is the same: it does not pass WebSocket upgrades. | Check the hub's log for HTTP 426 and pass the `Upgrade` and `Connection` headers ([What to send](fleet-proxy.md#what-to-send)). |
| "The fleet’s hub cannot be reached. This page reconnects by itself when it is back." | A device page that was open lost the hub: it stopped or restarted, or the network or proxy between the browser and it dropped. The page tries again with growing waits and opens the device again once the hub answers. | Wait, or choose Try Now. If it stays, check `tether-hub health` on the hub's computer and the proxy. |
| "This Mac is too busy to take another device now: …. Try again later, or pick another Mac." | The Mac's processor or memory use is above the load limit (80 percent unless changed); the reason names which, as "its processor is over 80% in use" or "over 80% of its memory is in use". | Try later, choose another Mac, or change `--load-limit`. See [When a Mac is full](fleet-sessions.md#when-a-mac-is-full). |
| "Another device is starting on this Mac; yours is next." | Only one device starts at a time. | Wait. |
| "This Mac is short of memory; your device starts as soon as some is free, within a minute." | The Mac is short of memory. | Wait. |
| "Another device is still starting on this Mac, and only one starts at a time. Nothing was started. Try again in about 30 seconds." | The Mac gave up waiting for the other device. | Try again. |
| "Agents already keep … devices started on this Mac, and it allows them …" | The limit for agents on this Mac is reached. | Wait for an agent to finish, or raise `--agent-devices`. |
| "… is in use by …. Try again later, or use another device." | One person holds a device at a time. | Choose another. See [One person per device](fleet-sessions.md#one-person-per-device). |
| "… is shutting down after the previous session. Try again shortly." / "… is being cleaned up after the previous session. Try again shortly." | The Mac is shutting the device down, or stopping what the last session started on it. | Wait a moment. |
| "The Mac could not shut down …" / "The Mac could not finish cleaning up …" | The Mac could not stop what the last session started, or could not shut the device down. | See [Recover a shared device after interrupted shutdown](fleet-sessions.md#recover-a-shared-device-after-interrupted-shutdown). |
| "An agent is driving …" | An agent holds the device. | Wait, or choose another device. |
| "This session ended while the page was disconnected, for example because the Mac restarted. Open the device to start a new one." | An open device page lost its connection, and when it was back the Mac no longer held that session: the Mac restarted, the session ran past its limit while the page was away, or an administrator ended it. The page cannot tell which. | Choose Open Device, or open the device again from Devices. |
| "You have no session on …" | The session ended or belongs to another person. | Open the device again. |
| "The fleet is busy. Try again." / "The Mac is busy." (HTTP 503) | The hub or the Mac has too many requests at once. | Try again in a moment. |
| "The hub is busy. Try again in a moment." (HTTP 503, with `Retry-After: 2`) | The hub has too many uploads or downloads at once. | Try again. |
| A session ended without you ending it | The hub or the Mac ended it, or the connection stayed lost past the grace period (5 minutes unless changed). | See [Ending a session from the hub](fleet-sessions.md#ending-a-session-from-the-hub) and [One person per device](fleet-sessions.md#one-person-per-device). |
| A device opens but shows no picture, behind a proxy | Not known from the hub's side. | See [Browser video transport](fleet-proxy.md#browser-video-transport) and the proxy entries [above](#the-hub-does-not-start-or-refuses-requests). |

## Builds and uploads

| What you see | Why | What to do |
| --- | --- | --- |
| "This upload exceeds the hub’s size limit." (HTTP 413) | The file is larger than `TETHER_MAX_BUILD_BYTES` (500 MiB), `TETHER_MAX_COMMENT_BYTES` (5 MiB) or `TETHER_MAX_RECORDING_BYTES` (2048 MiB). | Make the file smaller, or raise the variable on the hub. See [Fleet configuration](fleet-configuration.md#the-hub). |
| "The upload took too long." (HTTP 408) / "The upload is too slow." | An upload lasts at most 20 minutes and must keep a minimum speed. | Upload over a faster link. |
| "The upload is incomplete or malformed." (HTTP 400) | The file arrived incomplete or in a form the hub does not accept. | Upload it again. See [Uploading from CI](fleet-builds.md#uploading-from-ci). |
| "The hub needs more free space for this upload." (HTTP 507) | The hub's disk is full. | Free space: delete builds you no longer need, or schedule their deletion. |
| "This item is no longer available." (HTTP 404) | The build or recording was removed or has expired. | Upload it again. |
| "the token is not allowed to do this (HTTP 403). …" | The token is not a Build write token. | Create one. See [Create a token](fleet-agents.md#2-create-a-token). |

## Agents

| What you see | Why | What to do |
| --- | --- | --- |
| The MCP server lists no devices | Check these: the token is a Device control token, a Mac is connected, and `device-pools.json` does not exclude the token. | Check the token's kind, `tether-hub status` and `device-pools.json`. See [Connect agents and CI](fleet-agents.md#when-it-doesnt-work). |
| "the hub did not accept the token (HTTP 401): it is wrong, expired or revoked, or it is a Mac's token. Create a new one in the hub's Settings ▸ Tokens" | The token is wrong, expired, revoked, or it is a Mac's. | Create a new API token. |
| "the token is not allowed to do this (HTTP 403). Controlling devices and running flows need a Device control token; uploading builds and recording runs need a Build write token …" | The token's kind does not fit the call. | Create a token of the right kind. |
| "the hub does not answer to this host name (HTTP 421). Use the origin the hub was started with (--public-origin)" | The origin is not the hub's public origin. | Use the public origin. |
| "the hub refused too many attempts (HTTP 429); try again in a minute" | Too many failed attempts. | Wait. |
| "the hub is busy, or a proxy in front of it could not reach it (HTTP 503). Try again in a moment" | The hub is busy or unreachable. | Try again. |
| "Cannot reach the hub. Check DNS, port and network access." / "Cannot reach …: …. Check the address, the port and the network." | The address cannot be reached. | Check DNS, the port, and the proxy. |
| "set TETHER_HUB_URL, pass `--hub <origin>`, or run `tether-fleet login <origin>`" | No hub is configured. | Do one of the three. |
| A write tool is missing | The MCP server is read-only unless a switch is given. | Add the switch. See [The MCP server](fleet-configuration.md#the-mcp-server). |

## CI and flow runs

| What you see | Why | What to do |
| --- | --- | --- |
| "this run is not recorded on the hub because TETHER_HUB_RUN_TOKEN is not set; …" | Runs are recorded only when this variable holds a Build write token. | Set it from the job's secrets. See [Run flows from CI](fleet-agents.md#4-run-flows-from-ci). |
| "The hub did not record this run: it did not accept TETHER_HUB_RUN_TOKEN (wrong, expired or revoked). …" | The token is not valid. | Create a new one. |
| "… may not record runs. Use a Build write token …" | The token is of another kind. | Use a Build write token. |
| "--share-video requires fleet reporting with TETHER_HUB_RUN_TOKEN" | Sharing video needs the recording token. | Set the variable. |
| The run waits in a queue | A device is held by someone else. `--queue-seconds` (1 to 300) and `--admission-timeout` (600 seconds unless changed) decide how long the run waits. | Raise the waits, add devices, or run fewer in parallel. See [Hold a device from an agent](fleet-device-control.md#hold-a-device-from-an-agent-discovery-queueing-and-release). |
| A run shows as Cancelled (status `aborted` in the API) | The runner did not report for 180 seconds ("Runner heartbeat expired. Device cleanup is unconfirmed.") or for 24 hours ("The runner stopped reporting."). | Run it again. Cleanup is unconfirmed, so also check the device: see the row below. See [Flow runs](fleet-runs.md). |
| "Device ownership check timed out." (the run is reported as interrupted) | While a run holds a device, the CLI asks the Mac about once a second, and again before and after the command, to prove the run still holds it, and waits up to five seconds for each answer. When the Mac, the hub or the computer running the CLI is too busy to answer in time, the CLI stops the command, or does not start it, rather than go on with a device the run may no longer hold. | Run it again. If it happens again, run fewer suites or devices on that Mac at once, or give the Mac and the hub more CPU and memory. See [Run an external test suite on a Fleet device](fleet-cli.md#run-an-external-test-suite-on-a-fleet-device). |
| A device is left in a bad state after an interrupted run | The worker did not clean up. | See [Recover a shared device after interrupted shutdown](fleet-sessions.md#recover-a-shared-device-after-interrupted-shutdown) and `tether-fleet doctor worker`. |

## Collect diagnostics

On the Mac:

```sh
tether-fleet doctor ios
tether-fleet doctor android
tether-fleet doctor worker --json
```

On the hub's computer:

```sh
tether-hub health
tether-hub status
tether-fleet doctor hub --hub https://fleet.example.com
```

`doctor hub --hub` asks `/healthz` over HTTPS with no credentials. A warning does not change the
exit status; a failure makes it 1. See [Check a host locally](fleet-cli.md#check-a-host-locally).
`status` says what the hub is doing and works on a copy of the state folder. The fleet page shows
each Mac's load and history ([The fleet page](fleet-macs.md#the-fleet-page)).

When you ask for help, include the hub's version and the Macs', the output above, and the hub's
log lines around the problem. Leave out every token, invitation link, host token and password, and
the contents of the state folder.

To report a vulnerability, follow [SECURITY.md](../SECURITY.md) and do not post it publicly.
