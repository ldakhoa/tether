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
- [Video hitches or an emulator has no picture](#video-hitches-or-an-emulator-has-no-picture)
- [Doctor checks](#doctor-checks)
- [Simulators on a Mac](#simulators-on-a-mac)
- [Builds and uploads](#builds-and-uploads)
- [Agents](#agents)
- [CI and flow runs](#ci-and-flow-runs)
- [A Windows PC lends nothing](#a-windows-pc-lends-nothing)
- [A service does not run](#a-service-does-not-run)
- [An update does not go through](#an-update-does-not-go-through)
- [Collect diagnostics](#collect-diagnostics)

## The hub does not start or refuses requests

The hub writes to its standard error, one line per event, each starting with a UTC time.

| What you see | Why | What to do |
| --- | --- | --- |
| "Cannot use the state folder …: …. The hub needs a folder it can write to, on a disk with free space; choose one with --state-dir." | The folder cannot be created or written. | Run the hub as the folder's owner, free space, or choose another folder. See [When the hub cannot write its state folder](fleet-hub.md#when-the-hub-cannot-write-its-state-folder). |
| "Another hub is running with the state folder …" | A hub already uses the folder. | Stop that hub, or give this one its own `--state-dir`. |
| "Cannot listen on …: …." | The address is in use or does not belong to this computer. The message names the remedy. | Choose another `--listen` address. See [Settings](fleet-hub.md#settings). |
| "The hub would listen on …, which other computers can reach over HTTP." | `--listen` is open to the network and no public origin is set. | Keep HTTP on loopback. Use a proxy or [an imported certificate](fleet-access.md) with an HTTPS public origin. |
| "The public origin must use https://: …" | `--public-origin` starts with `http://`. | Use the `https://` address people open. |
| "“…” is not an origin. Give the address people open, such as https://fleet.example.com, without a path." | `--public-origin` has a path or is not an address. | Give scheme and host only. |
| "Set both TETHER_HUB_ADMIN_EMAIL and TETHER_HUB_ADMIN_PASSWORD, or neither." | Only one of the two is set. | Set both or neither. |
| "… started without the browser page, so members cannot open a Mac: build it with `make standalone-web` …" in the log | The hub found no `index.html` in its web root. | Point `--web-root` at a folder with the page. See [In a container](fleet-hub.md#in-a-container). |
| "The page folder … has no built index.html. Build the page with `make standalone-web` and give its folder, build/standalone/web." | The hub does not start: the folder given with `--web-root` or `TETHER_HUB_WEB_ROOT` holds no built page. | Build the page and give its folder. See [In a container](fleet-hub.md#in-a-container). |
| "Invalid device-pools.json. Check Mac IDs, modes, device token IDs, max_held from 1 to 512, profiles, optional positive lease limits, allow lists and tags. Names have 1 to 32 letters, digits, dots, hyphens or underscores, and list Macs that have a row." | The pool file is not valid. The hub does not start with it; one that runs keeps the rules it had. | Fix the file on the hub's computer. See [Restrict device control by pool](fleet-device-control.md#restrict-device-control-by-pool). |
| "This hub takes such changes on its own computer only: its setting web-administration is off." | An administrator changed something on the fleet page, and the operator does not allow that. | Use the command on the hub's computer, or run `tether hub config set web-administration on` there. See [From the fleet page](fleet-hub.md#from-the-fleet-page). |
| "Somebody changed this since you opened it. Nothing was saved. …" | Another administrator, or somebody at the hub's computer, was faster, or the hub has started again since. | Look at what is there now and make the change again. |
| A device's `files`, `ports`, `screen` or `adb` is missing from its `capabilities` | Its machine runs without `--fleet-agent-files`, `--fleet-agent-ports`, `--fleet-agent-screen` or `--fleet-agent-adb` (for workers, the word in `limits.offer` of the workers file), or the pool's `allow` list leaves it out. Only an Android emulator that is deleted with its hold has `adb`. | See [Files and ports of a held device](fleet-files-and-ports.md#when-something-is-refused) and [Show a held device in your own program](fleet-device-control.md#show-a-held-device-in-your-own-program). |
| "Could not open the hub's database, …: the database is from a newer version of the hub" | A newer hub used this folder. | Run that version or a later one, or use another folder. |

`tether hub init` changes nothing until you agree to its plan, and says "Nothing was changed." when
it stops before that. See [Set up a hub](fleet-operations.md#set-up-a-hub).

| What you see | Why | What to do |
| --- | --- | --- |
| "Nobody is at a terminal to answer, so give … as well." | `init` runs in a script, or its input or error output is redirected. | Give the options it names, or run it in a terminal. |
| "… is set up already. …" | The state folder holds settings, an administrator, Macs or join links. | Change settings with `tether hub config set`, or replace them all with `--force`. For another hub, give another `--state-dir`. |
| "The hub in … has Macs or join links but no administrator. …" | The hub works with shared join links, and an administrator ends them. | Run `tether hub admin init`, then `init` again. |
| "The setup is not finished. Once that is settled, run … again and it continues." | Something failed while `init` wrote, such as a full disk. The line above says what. | Settle it and run the same command again. |
| "The password file … can be …. Fix it with chmod 600 …" / "The password file … must hold the password alone, on one line." | The file given with `--admin-password-file` is open to other users, or holds more than the password. | Run the `chmod`, or save the password alone. |
| "The hub cannot start with --https before it has a certificate. …" | `--service` was given with `--https`, and no certificate is imported. | Run it without `--service`. Its next steps are the import and the command that installs the service. |
| "The hub is set up, but its service does not run. …" | The hub's settings and administrator are in place; installing the service failed for the reason above the message. | Settle the reason and run the command it prints. Do not run `init` again. |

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
| "Another connection with this Mac's token took its place." | Two Macs, or two processes on one Mac, use one token. | Give each Mac its own token and start one process. |
| "This hub speaks version … of the link and the Mac version …; update the older one." / "The hub runs a version of Tether this Mac cannot talk to." | The Mac and the hub speak different versions of the link. The first sentence is the hub's; the second is the Mac's own, when the hub gave no reason. The Mac waits between two and a half and five minutes before it asks again. | Update the older one. See [Macs and hubs of different versions](fleet-macs.md#macs-and-hubs-of-different-versions). |
| "Expected hello." / "Unreadable message." | The hub could not read what arrived on the Mac's link: the first message was not the Mac's greeting, or a later one was not a message of the link. Something other than Tether, or a proxy that rewrites traffic, is on the link. The hub closes only that link; every other Mac stays connected. | Connect the Mac to the hub directly, or check that the proxy passes WebSocket traffic unchanged. The Mac tries again within thirty seconds. |
| "The hub is shutting down." | The hub was stopped or restarted. A booking made before it answers `interrupted`, and asking again with the same ID does not take a device again. | Nothing for the Mac: it joins again within thirty seconds of the hub coming back. Make a new booking for the work that was cut off. |
| "The hub stopped answering." / "The link to the hub failed: …" / "The hub closed the link: …" / "The hub is restarting." | The network or the proxy dropped the link. The Mac reconnects by itself. | If it does not, check the proxy passes WebSocket upgrades. |
| "This Mac is not connected to the hub right now." (HTTP 503) | A person or agent asked for a Mac whose link is down. | Wait for it to reconnect, or find why it cannot (above). |
| "This Mac has too many requests waiting; try again." (HTTP 503) | The Mac's link is saturated. | Try again. |
| "Tether on this Mac is newer than the fleet hub’s copy of this page. Ask whoever runs the hub to update the page it serves." / "Tether on this Mac is too old for the fleet hub’s copy of this page. Update Tether on this Mac." | The Mac and the hub's page are from different versions. | Update the hub's page or the Mac. See [Keeping the page and the Macs in step](fleet-macs.md#keeping-the-page-and-the-macs-in-step). |
| "This Mac lends its devices to a fleet and takes no local commands. Ask for a device through …." (`local_use_off`) | `tether` or an agent's MCP helper ran on a Mac that serves only the hub (`--fleet-agents-only`). | Ask the hub for a device. To use the Mac locally, stop its host, or start it without `--fleet-agents-only`. See [Automation-only Mac](fleet-device-control.md#control-a-virtual-device-from-an-agent). |

### The Android SDK on this Mac

A Mac that offers only Android must have an SDK that can run emulators. When it does not, the Mac
says so at the start:

| What you see | What to do |
| --- | --- |
| "The Android SDK is not installed, so Android emulators are not available." | Install Android Studio and open it once, or set `ANDROID_HOME` to an SDK folder. |
| "The Android SDK at … has no emulator." | Install the Android Emulator from Android Studio's SDK Manager. |
| "ANDROID_HOME names …, which has no emulator, so Tether uses the Android SDK at … instead." | Fix `ANDROID_HOME` or install the emulator there. |

Each is followed by "Run tether-fleet doctor android to see everything Android needs on this Mac."

### iOS runtimes and Android images

What `tether-fleet component`, `tether-hub component` and [the API](fleet-api.md#components) say when an
installation or removal does not go through. The word is `code` in `--json`.

| Code | Why | What to do |
| --- | --- | --- |
| `installs_off` | The hub or the Mac does not allow it, or the hub's list leaves this version out. The answer says which side. | On the hub, set `component-installs` and check `component-ios` and `component-android`. On the Mac, run `tether serve config set component-installs administrators` and start `tether serve` again. For a booking both have to be `bookings`, and the Mac's row of the device pools must not say `"downloads": false`. See [From the hub](fleet-macs.md#from-the-hub) and [For a booking](fleet-macs.md#for-a-booking). |
| `component_busy` | Another installation or removal for this platform still runs, or the hub has too many requests open. | Wait for it, then ask again. |
| `component_in_use` | A simulator or emulator uses it. | Delete the device, or keep the component. |
| `component_not_owned` | Tether did not install it, or it was changed or replaced since. | Remove it in Xcode's Settings or the Android SDK Manager. |
| `component_unknown` | Apple or Google offers no such version for this Mac, or it is not written as a version. | Check the number: `26.0` for iOS, `35` for Android. |
| `insufficient_disk` | Too little free space, before or during the download. The answer says how much is missing when it is known. | Free that much and ask again. |
| `licence_not_accepted` | The Android image asks for a license nobody accepted on this Mac. The answer names it. | Read it on the Mac with `sdkmanager --licenses` and accept it there, or allow Tether to with `accept-android-licenses` on the Mac. |
| `install_failed`, `remove_failed` | The vendor's tool reported a failure. | Read `~/.local/state/tether/components` on the Mac: the tool's output is in the log there. Often the network; ask again. |
| `install_timeout` | It took longer than the time limit and was stopped. | Ask again with a longer `--timeout`, up to 6 hours. |
| `tools_missing` | Xcode, the SDK command-line tools or a JDK is missing or does not answer. | Run `tether-fleet setup` at the Mac. |
| `component_stopped` | `tether serve` or the command ended, or someone pressed Control-C. | Ask again. |
| `state_unusable` | Tether cannot write `~/.local/state/tether/components`, or other users can. | Make the folder yours alone with `chmod 700`. |
| `host_offline`, `mac_too_old` | Nothing was sent to the Mac. | Connect it, or update its Tether. |
| `outcome_unknown` | The Mac may still finish the work. | Wait until it is back, then look with `tether-hub component list`. Do not count it as failed. |

`tether-fleet component list` calls an Android image `incomplete` when an installation was
interrupted. Install it again to complete it.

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

### Signing in through a sign-in proxy

With [a sign-in proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy), a person
the hub does not sign in gets a `reason` in `GET /api/account`, and the hub logs it at most once
a minute for each reason. `tether-hub sign-in-proxy test < token.txt` gives the same answer for
one token.

| `reason` | Why | What to do |
| --- | --- | --- |
| `expired` | The token's `exp` is more than 60 seconds ago. | Open the hub again through the proxy, which signs a new token. |
| `not_yet_valid` | The token's `nbf` or `iat` is more than 60 seconds ahead. | Check the clocks of the hub and the proxy. |
| `wrong_issuer` | The token's `iss` is not `issuer`. | Copy the issuer from the token exactly, with or without its last `/`. |
| `wrong_audience` | The token's `aud` does not hold `audience`. | Set `audience` to the proxy application's audience. |
| `algorithm` | The token is not RS256 or ES256, or names another algorithm than its key. | Use RS256 (2048 to 8192 bits) or ES256 keys at the proxy. |
| `unknown_key` | No key at `keys_url` has the token's key ID, even after fetching again. The hub asks again at most once a minute. | Check `keys_url`; after a key rotation, wait a minute. |
| `bad_signature` | The signature does not match the key. | Check that `keys_url` belongs to the proxy that signs the tokens. |
| `keys_unavailable` | The hub has had no keys for an hour or more. `sign-in-proxy check` says why: no answer in 10 seconds, a redirect, more than 256 KiB, or no key list. | Let the hub reach `keys_url` directly, with no redirect. |
| `malformed` | The header holds no signed token the hub reads, the token lacks `sub` or a valid `email`, `email_verified` is not `true`, or the header came twice. | Check `header`, and what the proxy puts in it. |
| `not_invited` | No account, invitation or `new_people` rule matches the person. | Invite them, or add a rule. |
| `needs_link` | The email belongs to an administrator, or to an account linked to another sign-in from this issuer, or the member became an administrator after their sign-in was linked by email, invitation or rule, or the administrator has a new password. | The owner signs in with their password and links the sign-in (a person without a password gets a password reset link first), or run `tether-hub sign-in-proxy link <email> <subject>`. |
| `removed` | The person was removed from the team. | Invite their email again. |
| `email_not_verified` | An `admin` rule names the person, but the token does not say `email_verified: true`. | Have the provider send the claim. If it lets nobody use an address it has not verified, set `provider_verifies_email` to `true` in `sign-in-proxy.json`. |
| `not_set_up` | The hub has no administrator yet, so the proxy signs nobody in. | Run `tether-hub admin init` on the hub's machine, or add an `admin` rule for one exact email to `new_people`. |
| The hub does not start: "… sign-in-proxy.json …" | The file is not private, too large, not JSON, has an unknown key or a value the hub refuses. The message names it. | Fix the file and run `tether-hub sign-in-proxy check`. |
| The hub logs "opened no session through the proxy over plain HTTP: …" | The proxy is in `--trusted-proxies`, and the hub has no HTTPS public origin. | Start the hub with `--public-origin https://…`. |
| A person signs in again right after signing out | The browser lost the sign-out mark (another browser, or cookies cleared), and the proxy still lets them through. | Sign out at the proxy too: set `sign_out_url`. |
| A device page loses its live connection after some minutes | The proxy's tokens are short, and the page asked the hub nothing before the session's end. | See [Short token lives](fleet-proxy.md#short-token-lives). |
| "An access proxy in front of the hub asks for a sign-in. …" from a Mac, `tether-fleet` or the Node client | The proxy answered with a sign-in page or a redirect to another host. | Give the program [service headers](fleet-proxy.md#service-headers-for-macs-and-programs), or let its routes through. |

## A device does not open, shows no picture, is busy or the session ended

| What you see | Why | What to do |
| --- | --- | --- |
| "This link is no longer available. Open Devices and choose the device again." | The page could not pair with the Mac. The usual cause on a new set-up is a proxy that does not pass WebSocket upgrades: the hub then logs "refused a request from … with HTTP 426 for /h/…: it was not a WebSocket upgrade". It also appears when the page was opened without a pairing or saved code, or when the Mac refused or did not answer the pairing. | Check the hub's log for HTTP 426 and pass the `Upgrade` and `Connection` headers ([What to send](fleet-proxy.md#what-to-send)); otherwise open Devices and choose the device again. |
| "The connection to Tether was lost." (repeating) | A browser that has paired with this Mac before could not keep its connection, and keeps trying. Behind a new proxy the cause is the same: it does not pass WebSocket upgrades. | Check the hub's log for HTTP 426 and pass the `Upgrade` and `Connection` headers ([What to send](fleet-proxy.md#what-to-send)). |
| "The fleet’s hub cannot be reached. This page reconnects by itself when it is back." | A device page that was open lost the hub: it stopped or restarted, or the network or proxy between the browser and it dropped. The page tries again by itself and opens the device again once the hub answers. While it is in view it waits at most 3 seconds between tries, or 10 seconds after 10 minutes without an answer. A hidden page waits up to 30 seconds, and tries at once when you return to it. | Wait, or choose Try Now. If it stays, check `tether-hub health` on the hub's computer and the proxy. |
| "This Mac is too busy to take another device now: …. Try again later, or pick another Mac." | The Mac's processor or memory use is above the load limit (80 percent unless changed); the reason names which, as "its processor is over 80% in use" or "over 80% of its memory is in use". | Try later, choose another Mac, or change `--load-limit`. See [When a Mac is full](fleet-sessions.md#when-a-mac-is-full). |
| "service_tier_unavailable: …" | The Mac's owner [does not accept](fleet-sessions.md#service-tiers-of-a-mac) the service tier the start asks for, or no matching Mac does. Nothing was started. | Leave `--service-tier` out, choose another tier, or change `service-tiers` on the Mac, and `android-service-tier` for [its emulators](fleet-sessions.md#service-tiers-of-android-emulators). |
| "Live views are turned off on this Mac." | The Mac runs with `watching` off. | Use tools and screenshots, choose another Mac, or run `tether serve config set watching on` on the Mac and restart it. |
| "This device was booked with retention none, so nothing of it is recorded, shared or stored. Nothing was kept." | The booking asked for [retention `none`](fleet-disposable-workers.md#book-a-device-that-leaves-nothing-behind). | Fetch what you need to your own computer, or book without `--retention none`. |
| "The account holds or held a device booked with retention none, and this request does not say which device it is about. …" | A report or a live view named no device, and the account holds such a device or held one since the run was made. | Send `deviceId` with the device of the run, or report from another account. |
| "Another device is starting on this Mac; yours is next." | Only one device starts at a time. | Wait. |
| "This Mac is short of memory; your device starts as soon as some is free, within a minute." | The Mac is short of memory. | Wait. |
| "Another device is still starting on this Mac, and only one starts at a time. Nothing was started. Try again in about 30 seconds." | The Mac gave up waiting for the other device. | Try again. |
| "agent_limit: Agents already keep … devices started on this Mac, and it allows them …" | The limit for agents on this Mac is reached. | Wait for an agent to finish, or raise `--agent-devices`. |
| "ios_limit: …", "android_limit: …", "running_limit: …", "memory_budget: …" | The Mac's owner limits how much runs there, and there was no place within the wait. Nothing was started. | Stop a device you no longer need, wait, choose another Mac, or change the limit: `tether status` on the Mac shows which one is reached. See [Limits of a Mac](fleet-sessions.md#limits-of-a-mac). |
| "low_memory: …" | macOS was short of memory for the whole wait. Nothing was started. | Close what uses the memory, wait, or choose another Mac. The owner chooses the level with `pressure` ([When memory is short](fleet-sessions.md#when-memory-is-short)). |
| "… was stopped after …, the longest this Mac allows one command. …", "The Mac stopped this command at its time limit. …" | The Mac's owner limits how long one command may take (`command-timeout`). It may have taken effect. | Look at the device before you repeat it. Split the work into shorter commands, or raise the limit. See [A command that takes too long](fleet-sessions.md#a-command-that-takes-too-long). |
| "The adb named in this Mac's settings cannot run: …" | The Mac's owner named the adb to use, and no other is tried. Real Android devices are missing. | Correct it with `tether serve config set adb <path>` or take it back with `tether serve config unset adb`, then restart the host. See [Android tools](fleet-configuration.md#android-tools). |
| "This Mac starts Android emulators on gRPC ports … to … only, and all of them are in use. …" | `android-grpc-port` is set, and other emulators or programs have every port of its [range](fleet-configuration.md#android-tools). | Shut down an emulator, or choose another first port. |
| "This Mac has … simulators, and Tether creates none when there are …" | The Mac's owner limits how many devices exist there (`existing-simulators`, `existing-emulators`). | Delete one, or raise the limit. |
| "… is in use by …. Try again later, or use another device" | One person holds a device at a time. | Choose another. See [One person per device](fleet-sessions.md#one-person-per-device). |
| "… is shutting down after the previous session. Try again shortly." / "… is being cleaned up after the previous session. Try again shortly." | The Mac is shutting the device down, or stopping what the last session started on it. | Wait a moment. |
| "The Mac could not shut down …" / "The Mac could not finish cleaning up …" | The Mac could not stop what the last session started, or could not shut the device down. | See [Recover a shared device after interrupted shutdown](fleet-sessions.md#recover-a-shared-device-after-interrupted-shutdown). |
| "An agent is driving …" | An agent holds the device. | Wait, or choose another device. |
| "This session ended while the page was disconnected, for example because the Mac restarted. Open the device to start a new one." | An open device page lost its connection, and when it was back the Mac no longer held that session: the Mac restarted, the session ran past its limit while the page was away, or an administrator ended it. The page cannot tell which. | Choose Open Device, or open the device again from Devices. |
| "You have no session on …" | The session ended or belongs to another person. | Open the device again. |
| "This Mac is installing other builds right now. Nothing was sent to the device. Try again later." | Eight builds for the devices of this Mac are being installed at once. | Call `install_app` again; the session still holds the device. |
| "The fleet is busy. Try again." / "The Mac is busy." (HTTP 503) | The hub or the Mac has too many requests at once. | Try again in a moment. |
| "The hub is busy. Try again in a moment." (HTTP 503, with `Retry-After: 2`) | The hub has too many uploads or downloads at once. | Try again. |
| A session ended without you ending it | The hub or the Mac ended it, or the connection stayed lost past the grace period (5 minutes unless changed). | See [Ending a session from the hub](fleet-sessions.md#ending-a-session-from-the-hub) and [One person per device](fleet-sessions.md#one-person-per-device). |
| A device opens but shows no picture, behind a proxy | Not known from the hub's side. | See [Browser video transport](fleet-proxy.md#browser-video-transport) and the proxy entries [above](#the-hub-does-not-start-or-refuses-requests). |

## Video hitches or an emulator has no picture

| What you see | Why | What to do |
| --- | --- | --- |
| The picture of a device hitches about twice a second while the Mac or the browser is on Wi-Fi. | Wi-Fi is shared. On a Mac, Apple Wireless Direct Link (AirDrop, Handoff, AirPlay) also uses the radio from time to time. | Connect the Mac to the network with a cable, the Mac to the hub over a wired link if you can. Turn AirDrop, Handoff and AirPlay Receiver off on the Mac and see whether it stops. |
| The picture is slow or behind on one Mac only. | The Mac is busy encoding and running devices. | Check the Mac's card and **Resources** page, keep fewer devices started, lower `--load-limit`, or close other work on the Mac. See [When a Mac is full](fleet-sessions.md#when-a-mac-is-full). |
| An Android emulator shows no picture, or the picture freezes. | The screen stream from the emulator's control service ended or never started. Tether asks for it again, with growing waits. | Wait a few seconds. If it stays, end the session and open the device again. On the Mac, set `TETHER_ANDROID_BACKEND=agent` and restart the host to use Tether's video agent instead ([Android emulator streaming](devices.md#android-emulator-streaming)). |
| Colours look different on an emulator or in the browser than on a phone. | The live picture is compressed video that keeps colour at half the resolution: thin coloured lines and small coloured text blur, and strong colours can shift a little. An emulator also draws with its own renderer, on the computer's GPU or in software, and a phone's screen applies its own colour profile. | Judge colours on screenshots, which are PNG files and lose nothing: connect with `--allow-screenshots` and run `tether-fleet device screenshot cabin.png` ([Hold a device from the shell](fleet-cli.md#hold-a-device-from-the-shell)). Compare the pixel values of two screenshots, not a screenshot with a phone's screen by eye. |
| A Mac drops out of the fleet and returns when someone touches it. | It went to sleep: closing a laptop's lid sleeps it even while it is joined. | Leave the lid open, or use an external display and power adapter; see [Staying awake](fleet-macs.md#staying-awake). |
| Sessions end or stall when a laptop runs on battery. | macOS saves power on battery. | Keep a Mac that serves a fleet on its power adapter. |

## Doctor checks

`tether-fleet doctor ios|android|worker|workers|hub` print these checks; `--json` gives each an `id` and a
`status`. A failed check makes the command exit 1, a warning does not.

| Check | Command | Meaning when it is not `ok` | Fix |
| --- | --- | --- | --- |
| `node` | `ios`, `android` | Node.js 22.18+ is not in a standard location | Only needed to build the browser page from source |
| `hub_port` | `ios`, `android`, `hub` | The hub's address is taken by something else, or cannot be checked | Stop the other program or give the hub another `--listen` |
| `xcode` | `ios` | Full Xcode is not selected | Install Xcode and run `xcode-select` |
| `first_launch` | `ios` | Xcode's first launch is not finished | Open Xcode, accept the license, install the components |
| `simctl` | `ios` | `simctl` does not list simulators | Run `xcrun simctl list --json` and fix what it says |
| `runtime` | `ios` | No iOS runtime is available | Download one in Xcode Settings → Components |
| `simulator` | `ios` | No iOS simulator is configured | Create one in Xcode → Window → Devices and Simulators |
| `service_tiers` | `ios` | No runtime is 18.5 or newer | Lean and slim boots need one; install a newer runtime |
| `shared_cache` | `ios` | A runtime has no shared cache | Run the command the check prints |
| `net_filter` | `ios`, `net-filter` | The network filter is missing or off | Needed only for offline tests; see [Offline tests](simulator-network.md) |
| `macos` | `ios` | This machine is not a Mac | Run the check on the Mac that hosts simulators |
| `jdk` | `android` | No JDK was found | Install one or set `JAVA_HOME` |
| `sdk` | `android` | No Android SDK was found | Install it or set `ANDROID_HOME` |
| `cmdline_tools` | `android` | `sdkmanager` or `avdmanager` is missing | Install the command-line tools (latest) |
| `adb` | `android` | `adb` is missing | Install Platform-Tools |
| `emulator` | `android` | The emulator is missing | Install the Android Emulator in SDK Manager |
| `emulator_libraries` | `android` | The machine lacks a library an emulator program is linked to | Install the packages the message names. With `--serve` it is a warning when only the emulator with a window needs it |
| `aapt` | `android` | `aapt` is missing | Install Build-Tools |
| `image` | `android` | No phone image for this processor | Install a system image that matches the processor |
| `avd` | `android` | No virtual device is configured | Create one in Device Manager or with `avdmanager` |
| `serve_image`, `serve_acceleration`, `serve_disk`, `serve_memory`, `serve_virtual` | `android --serve` | This machine cannot serve emulators to a hub | Do what the message says: an image, hardware virtualization, disk or memory |
| `serve_helper` | `android --serve` | Tether's on-device program is missing: live screens are JPEG only and reading the screen is slow | Put `TetherAndroidAgent.dex` beside `tether-fleet`, or name it in `TETHER_ANDROID_AGENT_DEX` |
| `serve_wsl` | `android --serve`, `workers` | This WSL distribution cannot keep workers running | See [A Windows PC lends nothing](#a-windows-pc-lends-nothing) |
| `worker_state` | `worker` | The state folder is missing, linked or open to others | Use an existing private folder of the worker's account |
| `emulator_cleanup` | `worker` | An emulator may still run or was not cleaned up (`FleetAVDs` on a Mac, `FleetWorld` on a Linux machine, also for a container) | Check for a running worker and confirm the guest exited before recovery |
| `simulator_cleanup` | `worker` | A disposable simulator may be left over | Inspect the private device set and creation log |
| `shared_cleanup` | `worker` | A shared device's shutdown is unfinished | [Recover a shared device](fleet-sessions.md#recover-a-shared-device-after-interrupted-shutdown) |
| `pool_slot_cleanup` | `worker` | The pool slot is marked occupied | Verify the worker ended and its guest is gone before reuse |
| `workers_file` | `workers` | The workers file cannot be read or says something that is not allowed | Fix what the message names in the file |
| `slot_parked` | `workers` | A slot of the worker pool is parked | Run the `worker recover` command in the message |
| `slot_unexpected`, `slot_without_device`, `device_foreign_state`, `slot_lost`, `slot_beyond_total`, `slot_stalled` | `workers` | A slot's devices do not fit its record | Do what the message says; see [Compare a worker pool with its records](fleet-cli.md#compare-a-worker-pool-with-its-records) |
| `pool_record_damaged`, `pool_record_foreign`, `pool_entries` | `workers` | The pool holds a marker or a file that no slot of the workers file accounts for | As above |
| `hub_health` | `hub --hub` | The hub did not answer as a healthy hub | The message says why: address, certificate or proxy |
| `service_headers` | `hub --hub` | The file of extra headers is unusable | Fix the file named by `TETHER_FLEET_HEADERS_FILE` |

`tether-fleet doctor service` has its own list: see [A service does not run](#a-service-does-not-run).

### What a host refuses to trust

A host writes one line when it does not trust something of its own machine: an event in
`tether serve --json` and in the log of a worker's slot, or the sentence in a terminal. The line
names no folder. A worker ends with an `error` after the first two and the last; a host goes on after
the third.

| Event | Why | What to do |
| --- | --- | --- |
| `root_rejected` | A disposable worker's state folder or its pool belongs to another account, can be opened by others, is a link, or was replaced while the worker ran. | Look at who owns the folder and why it changed. Then give it back to the account that runs the worker, with `chmod 700`, or use a new folder. [`tether-fleet doctor worker`](fleet-cli.md#check-a-host-locally) checks both. |
| `sandbox_rejected` | The private storage that keeps the worker's device apart from every other one failed its check: it is open to others, was changed or replaced, or holds something else. | Do not start the worker again in this folder. Inspect it, then see [Verify retirement](fleet-disposable-workers.md#verify-retirement). |
| `adb_server_rejected` | A program that is not an adb server answers on adb's port, 5037 or `ANDROID_ADB_SERVER_PORT`, so the Mac lists no real Android devices. | Find it with `lsof -nP -iTCP:5037 -sTCP:LISTEN` and stop it. The Mac finds adb again by itself and writes `adb_server_accepted`. An adb server is used whoever on this Mac started it. |
| `simulator_sandbox_failed` | A simulator that has to run [in a sandbox](fleet-disposable-workers.md#simulators-in-a-sandbox) was not in it, or this Mac lacks what that needs. `problem` says which. No simulator is offered. | Look `problem` up in the [table](fleet-disposable-workers.md#simulators-in-a-sandbox). |
| `simulator_sandbox_passed` | The named simulator passed the sandbox check for this boot. | A pass clears the pool warning for the target. A warning from an individual worker clears when that worker passes. Starting a worker alone does not clear either warning. |

A Mac joined to a hub also tells the hub, once until it is over: `host.refused` and
`host.refusal_ended` in the [recent events](fleet-hub.md#recent-hub-events), with the reason
`folder-open`, `device-set` or `adb-server`, and `host.refused` in the
[attention list](fleet-api.md#get-apioperationsattention). The Tether app tells the third too, and
writes it to its log. A worker that refuses its folders ends before it has a connection, so the
pool's supervisor tells the first two for it, and they are over when a later worker of the slot
finds its folders in order. Two cases stay on the Mac: a worker started without `tether-fleet worker
run`, and a pool folder that the supervisor itself refuses.

## Simulators on a Mac

Xcode's simulator service (CoreSimulator) is shared by every simulator, Xcode build and Simulator
window of the Mac's user. When it breaks, the Mac names the problem in one sentence: as the reason
on the device in the fleet page and the device list, and as a `simulator_service_problem` event in
`tether serve --json`. A `simulator_service_recovered` event follows once the device or the
service works again.

The Mac never restarts the service on its own. With `tether serve --recover-simulators` it ends a
broken service, and launchd starts a fresh one, but only when ending it can help, no simulator of
any device set is booted, no `xcodebuild`, Simulator or Xcode's Device Hub runs, and it did not do
so in the last ten minutes (event `simulator_service_restarted`). When it cannot tell whether a
simulator is in use, it leaves the service alone. After a restart it waits at most 30 seconds for
`simctl` to answer. A failed device list is then read again, once; a failed boot, create or clone is
not repeated, and its answer asks you to try again.

The service counts as working again (`simulator_service_recovered`) only once `simctl` answered
after a restart or a simulator booted: the device list alone can come from what the framework kept
from before.

| What you see | Why | What to do |
| --- | --- | --- |
| "The simulator service on the Mac is older than the selected Xcode expects, as after an Xcode update; when no simulator is in use, run `killall -9 com.apple.CoreSimulator.CoreSimulatorService` on the Mac." | CoreSimulator said "Service version (A) does not match expected service version (B)" with A older than B: Xcode was updated while the old service kept running. | Stop the simulators, quit Xcode and Simulator, run the command, then try again. Or start the Mac with `--recover-simulators`. |
| "The simulator service on the Mac is newer than the one this Tether process loaded, as after an Xcode update; quit and reopen Tether, or restart tether serve. Ending the service does not help." | The same message with A newer than B: Tether started before Xcode was updated. | Quit and reopen Tether, or restart `tether serve`. The Mac never ends the service for this. |
| "The simulator service on the Mac and this Tether process expect different versions of Xcode; …" | The versions in the message could not be compared. | Quit and reopen Tether. If that does not help, end the service with the command above when no simulator is in use. |
| "The simulator framework on the Mac is not fully installed for the selected Xcode; run `xcodebuild -runFirstLaunch` on the Mac, then quit and reopen Tether." | CoreSimulator said "CoreSimulator is out of date", or could not read the version of the service on disk. | Run the command, then quit and reopen Tether. |
| "The simulator service on the Mac stopped answering; when no simulator is in use, run `killall -9 com.apple.CoreSimulator.CoreSimulatorService` on the Mac." | The connection to the service became invalid or was interrupted, the service could not be reached, or a call failed with a Mach error that means the service died. | As for an older service. If it comes back, restart the Mac. |
| "The Mac's service that mounts simulator runtimes stopped answering, so no runtime can be used; restart the Mac." | `simdiskimaged`, which mounts the runtimes' disk images, is unavailable. Ending the simulator service does not restart it. | Restart the Mac. |
| "… Tether did not restart it because a simulator is running." (or "Xcode is building, or Simulator or Xcode's Device Hub is open", or "it could not tell whether a simulator is in use") | `--recover-simulators` is on, but ending the service now would stop someone's work. | Wait until the simulators are shut down and the build ends, or end the service yourself when it is safe. |
| "… Tether restarted it less than ten minutes ago and will not do so again yet." | The service broke again soon after a restart. | Look at the Mac: a repeated failure usually means a broken Xcode install. Run `xcrun simctl list` there to see the error. |
| "Tether restarted the simulator service, but it did not answer within 30 seconds. …" | The new service did not start. | Run `xcrun simctl list` on the Mac. Run `xcodebuild -runFirstLaunch` to finish installing Xcode's components. |
| "The simulator's data folder is gone from the Mac; erase it with `xcrun simctl erase <id>` or delete it." | The device's folder under CoreSimulator was removed while the device stayed listed. The device shows as unavailable for five minutes after each failed start. | Erase or delete that simulator on the Mac, then start it again. A disposable worker erases the simulator it created, once, before anyone can hold it; it never erases another device. |
| "The simulator's runtime is not installed on the Mac; install it in Xcode > Settings > Components, or with `xcodebuild -downloadPlatform iOS`." | The runtime was removed, or a device or a create asked for one that is not there. | Install the runtime, or use a device whose runtime is installed. A device whose start failed for this shows as unavailable for five minutes, then can be started again. |
| Typed text arrives in pieces, or with characters changed, on a simulator with an older iOS. | On older iOS versions the simulator's keyboard and its input method (auto-correction, smart punctuation, predictive text, or a language's input method) can split a long string into several edits or change characters before the app sees them. | On that simulator turn off Auto-Correction, Smart Punctuation and Predictive in Settings, General, Keyboard, and keep the keyboard language English (US). For a test app, use [direct typing](remote.md#direct-unicode-typing). Check the field after typing. |

## Builds and uploads

| What you see | Why | What to do |
| --- | --- | --- |
| "This upload exceeds the hub’s size limit." (HTTP 413) | The file is larger than `TETHER_MAX_BUILD_BYTES` (500 MiB), `TETHER_MAX_COMMENT_BYTES` (5 MiB) or `TETHER_MAX_RECORDING_BYTES` (2048 MiB). | Make the file smaller, or raise the variable on the hub. See [Fleet configuration](fleet-configuration.md#the-hub). |
| "The upload took too long." (HTTP 408) / "The upload is too slow." | An upload lasts at most 20 minutes and must keep a minimum speed. | Upload over a faster link. |
| "The upload is incomplete or malformed." (HTTP 400) | The file arrived incomplete or in a form the hub does not accept. | Upload it again. See [Uploading from CI](fleet-builds.md#uploading-from-ci). |
| "The hub needs more free space for this upload." (HTTP 507) | The hub's disk is full. | Free space: delete builds you no longer need, or schedule their deletion. |
| "This item is no longer available." (HTTP 404) | The build or recording was removed or has expired. | Upload it again. |
| "This build is for real devices and has no provisioning profile. …" (HTTP 400) | An iOS app for real devices is not signed. | Export it from Xcode signed, with a profile that contains the lab phones. See [Builds for real devices](fleet-builds.md#builds-for-real-devices). |
| "This build mixes simulator and device slices. …" (HTTP 400) | The app was merged from two builds. | Upload one build for simulators and one for real devices. |
| "This build is for simulators, and this is a real device. Nothing was installed." and the reverse | Each iOS build runs on one of the two. | Choose a build with the right `target`. See [Install a build on a phone](fleet-lab-phones.md#install-a-build-on-a-phone). |
| "The build's provisioning profile does not contain this phone. …" / "… has expired. …" | The app cannot run on this lab phone as it is signed. | Add the phone to the profile, or renew it, sign the app again and upload it. |
| "the token is not allowed to do this (HTTP 403). …" | The token is not a Build write token. | Create one. See [Create a token](fleet-agents.md#2-create-a-token). |

## Agents

| What you see | Why | What to do |
| --- | --- | --- |
| "This Mac is too old for this step inside the device. …" | The Mac runs a version from before these steps. Nothing was sent. | Update Tether on the Mac. See [Work inside the held device](fleet-device-control.md#work-inside-the-held-device). |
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
| The run waits in a queue | A device is held by someone else. `--queue-seconds` (at most the hub's [longest wait](fleet-configuration.md#how-long-a-request-waits)) and `--admission-timeout` (600 seconds unless changed) decide how long the run waits. | Raise the waits, add devices, or run fewer in parallel. See [Hold a device from an agent](fleet-device-control.md#hold-a-device-from-an-agent-discovery-queueing-and-release). |
| A run shows as Cancelled (status `aborted` in the API) | The runner did not report for 180 seconds ("Runner heartbeat expired. Device cleanup is unconfirmed.") or for 24 hours ("The runner stopped reporting."). | Run it again. Cleanup is unconfirmed, so also check the device: see the row below. See [Flow runs](fleet-runs.md). |
| "Device ownership check timed out." (the run is reported as interrupted) | While a run holds a device, the CLI asks the Mac about once a second, and again before and after the command, to prove the run still holds it, and waits up to five seconds for each answer. When the Mac, the hub or the computer running the CLI is too busy to answer in time, the CLI stops the command, or does not start it, rather than go on with a device the run may no longer hold. | Run it again. If it happens again, run fewer suites or devices on that Mac at once, or give the Mac and the hub more CPU and memory. See [Run an external test suite on a Fleet device](fleet-cli.md#run-an-external-test-suite-on-a-fleet-device). |
| A device is left in a bad state after an interrupted run | The worker did not clean up. | See [Recover a shared device after interrupted shutdown](fleet-sessions.md#recover-a-shared-device-after-interrupted-shutdown) and `tether-fleet doctor worker`. |

## A Windows PC lends nothing

The workers of [a Windows PC](fleet-disposable-workers.md#a-windows-pc) run in WSL 2. In the
distribution, run `tether-fleet doctor workers <workers.json>`.

| What you see | Why | What to do |
| --- | --- | --- |
| "This is WSL 1, where no emulator can start." | The distribution was made for the first generation of WSL. | `wsl --set-version <distribution> 2` in PowerShell. |
| "/dev/kvm is missing: nested virtualisation is off." | Windows 10, virtualization turned off in the firmware, or `nestedVirtualization=false` in `.wslconfig`. | Do what the message says, then `wsl --shutdown`. |
| "/dev/kvm is missing, as it is without systemd …" or "systemd does not run in this WSL distribution …" | `/etc/wsl.conf` does not turn systemd on. | Add the lines `[boot]` and `systemd=true`, then `wsl --shutdown`. |
| "/dev/kvm is present but this user cannot open it." | The account is not in the group `kvm`, or its services started before it was. | `sudo usermod -aG kvm "$USER"`, then `wsl --shutdown`. |
| "The Android SDK is on a Windows drive." or "The workers file puts … on a Windows drive …" | Folders under `/mnt/c` belong to Windows: they are slow and open to all. | Use folders of the distribution, such as in your home folder. |
| "This distribution has … GB of memory, enough for … device(s) …" | WSL gets half of the PC's memory by default. | Set `memory=` in `.wslconfig`, or lower `limits.reserve_gb` or `limits.total`. |
| The PC leaves the fleet seconds after you close the terminal, or after Windows restarts | Windows ended the distribution, or did not start it. | Add the scheduled task of [step 7](fleet-disposable-workers.md#a-windows-pc). |

## A service does not run

Start with `tether service status` and `tether-fleet doctor service`; `tether service logs <kind>`
shows what the service printed. See [Start at login](fleet-operations.md#start-at-login).

| What you see | Why | What to do |
| --- | --- | --- |
| "… did not start: …" then "Nothing was installed." | The service did not answer within 20 seconds. The message shows the lines this attempt wrote. | Fix what the lines say and run `install` again. Run the same command in a terminal (`tether hub serve …`) to watch it start. |
| "… did not start: …" then "The service as it was before is in place and started again." | An update did not come up, so the previous unit was put back. | As above; the old service keeps running meanwhile. |
| "Nobody is logged in to this Mac's desktop, so there is no session to run the service in …" | An SSH login has no desktop session to run a LaunchAgent in. | Log in at the Mac or with Screen Sharing, then run `install` again. |
| "systemd does not run in this WSL distribution …" or "systemd does not run this machine …" | A service needs systemd. | In WSL, do what the message says. Elsewhere start the program from the service manager the machine has. |
| "There is no systemd user manager for this login …" | Linux has no user manager for this login. | Log in on the machine, or have an administrator run `loginctl enable-linger <user>`. |
| "Run tether service as the user the service is for, without sudo …" | A service runs as the logged-in user, never as root. | Run it without `sudo`. |
| "… did not start: it was refused. It said: “The fleet hub at … refused this Mac: …”" then "Nothing was installed." | The Mac answered, but the hub refused it: the token is wrong or the Mac was removed. Waiting does not fix that. | Fix what the hub's sentence says (a new token from `tether hub host add`, saved with `chmod 600`) and run `install` again. |
| "… cannot start: something answers on … already" or "another hub is running with the state folder …", then "Nothing was installed." | A hub or `tether serve` started in a terminal already answers where the service would, so its answer would not be the service's. | Stop that program (Control-C in its terminal), or give the service another `--listen`, `--state-dir` or `--socket`. On an update the message ends "The service as it was before is in place and started again." |
| "This Mac cannot start: something serves … already (the Tether app, or tether serve in a terminal)." | The Mac service would use the socket the Tether app serves. | Quit the app, or give the service its own `--socket`. A Mac for agents only (`--fleet-agents-only`) opens no socket and runs beside the app. |
| "A service cannot run with --fleet-simulator: it makes a disposable worker …" (or another `--fleet-worker-…`, `--fleet-emulator`, `--fleet-baseline`, `--fleet-create` option) | A disposable worker ends after its leases, and a service that ends cleanly is not started again. | `tether service install workers <workers.json>`. |
| "The hub service on this Mac runs with --join …" or "A mac service is installed on this Mac …" | A hub with `--join` and a Mac service would both offer this Mac's devices. | Remove one of them first, as the message says. |
| `install mac` ends with "Link: not joined to … yet" | The Mac runs, but the hub has not taken it within 30 seconds, usually because the hub cannot be reached yet. The Mac keeps trying. | `tether service logs mac --follow` shows when it joins, or why not. |
| "A service cannot run with --http-port: …" (or `--auth-token`, `--url`, `--save-script`, `--log-file`) | The option would put a secret or a one-off file in the unit. | Leave it out; the message says what to use instead. |
| "Give the Mac's token in a file with --hub-token-file \<path> (mode 600) …" or "The token file … is open to others" | A Mac service reads its token from a private file only. | Save the token in a file and `chmod 600` it. |
| "… was not written by Tether, so Tether does not replace it." | A unit of the same name is someone else's. | Move it away yourself, or keep using it. |
| "… was edited since Tether wrote it. Run the command again with --force …" | Someone changed the unit. | `--force` replaces it and keeps the edited file beside it. |
| `status` says `broken: … is gone` | The program moved, usually with an upgrade that installs each version in its own folder. | `tether-fleet doctor --fix program`, or run `install` again from the program's path on `PATH`. |
| `status` says `not_loaded` | Nobody is logged in, so the service manager cannot run it. | Log in; on a Mac turn on automatic login, on Linux enable linger. |
| `status` says `stopped` | Someone stopped it, or it exited cleanly. A clean exit is not restarted until `start` or the next login. | `tether service start <kind>`. |
| `status` says it keeps crashing | It exits with an error, and starts again every 10 seconds. | `tether service logs <kind>` shows why. |
| `status` says a restart is due | The program was upgraded and the service still runs the older one. | `tether service restart <kind>`. |
| `doctor service` says the Tether app serves the socket | The app and the Mac service use the same socket, and the second to start stops. | Quit the app on that account, or give the service its own `--socket`. |
| `doctor service` says a file is open to others | A unit, state folder, token file or log has a loose mode. | `tether-fleet doctor --fix permissions`. |
| The service is gone after a restart of the Mac | macOS asked about the new login item, and it was turned off. | Allow it in System Settings ▸ General ▸ Login Items & Extensions. |

## An update does not go through

What `tether update` and `tether hub host update` say. The word is `reason` in `--json`, and `refused`
when nothing was started. [What an update does](fleet-operations.md#what-an-update-does) lists the
stages. Unless the answer says otherwise, the version from before still runs.

| Code | Why | What to do |
| --- | --- | --- |
| `app`, `checkout`, `container`, `npx`, `project_package`, `other_tap`, `unknown_install` | This installation cannot update itself. | Do what the message says. See [Installed another way](fleet-operations.md#installed-another-way). |
| `not_owned`, `manager_missing` | The installation or the package manager belongs to another user, is open to a group or to everyone, or is gone. | Have whoever installed it update it; Tether never uses `sudo`. When it is yours, `chmod go-w` the package's folder, the package manager and the folder that one is in. See [what an update may not do](fleet-security.md#updating-tether-on-a-mac). |
| `no_service` | No service runs from this installation. | Update it with its package manager. |
| `updates_off` | The Mac does not take updates from the hub. | At the Mac, install the service again with `--hub-updates`, or run `tether update`. |
| `updated_by_its_machine` | The host is a [disposable worker](fleet-operations.md#machines-that-only-run-workers), and its machine does not take updates from the hub. | On that machine, set `"hub_updates": true` in the workers file. Run `tether update` on a Mac or `tether-fleet update` on Linux for a local update. |
| `no_supervisor` | The supervisor that keeps the worker did not take the request. | On that machine, look at `tether-fleet service status` and `tether-fleet worker status`. |
| `too_old`, `host_offline` | Nothing was sent to the Mac. | Update it there once, or connect it. A disposable worker from before `hub_updates` answers `too_old` too. |
| `hub_here` | The Mac runs from the same installation as the hub. | On that computer, run `tether update --backup <folder>`. |
| `update_busy` | Another update runs on the Mac. | Wait for it: `tether update --check`. |
| `older_version`, `version_unavailable` | The version is older than the one that runs, or the package manager does not offer it. | Name another version, or none. Homebrew offers only its newest. |
| `release_unavailable` | The Linux archive, its `SHA256SUMS` or `SHA256SUMS.sig` could not be downloaded. | Check the selected [release](https://github.com/ldakhoa/tether/releases), HTTPS access and the system’s CA certificates. The universal archive must finish downloading within 10 minutes. A release is signed a little after its archive appears: try again later. |
| `invalid_release` | The archive, checksum, signature of the checksums or version did not match. | Keep the previous version and check the [Linux release](fleet-operations.md#linux-worker-updates) with its publisher. |
| `lookup_failed` | The package manager did not answer. | Check that the machine reaches the internet. |
| `backup_needed`, `backup_failed` | A hub needs a folder for its backup, or its state cannot be copied there. | Name a folder with enough space, one you may write to, with `--backup`. The lines below the message say more. |
| `unit_edited`, `service_down`, `restart_due` | A service is not as Tether installed it, does not run, or runs another version than the installed one. | Put it right first; see [A service does not run](#a-service-does-not-run). |
| `cannot_pause` | The Mac's Tether or its hub is too old to keep devices back during the update. | Run `tether hub host drain-agents` for the Mac, wait until its slots are free, and update with `--now`. |
| `holds_remain`, `workers_remain` | Agents or workers did not finish in time. | Try later, or with `--now`, which ends the agents' holds. |
| `insufficient_disk`, `copy_failed` | The present version could not be copied aside. | Free some space. |
| `install_failed`, `install_timeout`, `wrong_version` | The package manager failed, took too long, or left another version. | At the Mac, read `~/Library/Application Support/Tether/Update/output.log`. |
| `not_stopped`, `not_started`, `not_joined` | A service did not stop, or the new version did not answer or did not reach its hub. | At the Mac, `tether update --check` and `tether service logs <kind>` say more. |
| `not_returned`, or `down` is true | The version from before did not start again either. | At the Mac, look at `tether service status`, then run `tether service start` for each service that is stopped. See [Going back by hand](fleet-operations.md#going-back-by-hand). |
| `interrupted` | The machine restarted, or something ended the updater. | Run `tether update` again. |
| `state_unusable` | Tether cannot use its private update folder. | Make it yours alone with `chmod 700`. |
| `outcome_unknown` | The Mac did not say how it ended, or still worked on it after two hours. | Wait until it is connected again; `tether hub status` then says so. For one that is still at work, run `tether update --check` there. |

An agent's request that meets a Mac in the middle of its update answers `updating`. Ask again later.

## Collect diagnostics

On the Mac:

```sh
tether-fleet doctor ios
tether-fleet doctor android
tether-fleet doctor worker --json
tether-fleet doctor service
tether service status
```

On the hub's computer:

```sh
tether-hub health
tether-hub status
tether-hub logs --lines 30
tether-fleet doctor hub --hub https://fleet.example.com
```

`doctor hub --hub` asks `/healthz` over HTTPS with no token, only the service headers in
`TETHER_FLEET_HEADERS_FILE`, if any. A warning does not change the exit status; a failure makes
it 1. See [Check a host locally](fleet-cli.md#check-a-host-locally).
`status` says what the hub is doing and works on a copy of the state folder. The fleet page shows
each Mac's load and history ([The fleet page](fleet-macs.md#the-fleet-page)).
Use [recent hub events](fleet-hub.md#recent-hub-events) to check whether a worker
reconnected or a configuration change took effect. This needs the running hub.
For earlier events or a failed start, read the service log.

When you ask for help, include the hub's version and the Macs', the output above, and the hub's
log lines around the problem. Leave out every token, invitation link, host token and password, and
the contents of the state folder.

To report a vulnerability, follow [SECURITY.md](../SECURITY.md) and do not post it publicly.
