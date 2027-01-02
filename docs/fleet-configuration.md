# Fleet configuration reference

This page lists what you can set on the hub, on a Mac that joins it, and in the `tether-fleet`
command, with the default of each and the limits that are fixed. For how to use a setting, follow
the link in its row. A check in the repository fails when the code reads a `TETHER_HUB_…` or
`TETHER_FLEET_…` variable that this page does not name.

An option wins over its variable, and a variable wins over the hub's [settings file](#the-settings-file).
Without any of them the default applies. The settings in the hub table below can be kept in that file,
and a Mac has [a settings file of its own](#a-macs-settings-file); every other row is an option, a
variable or a fixed limit.

## The hub

Administrators can open **Settings → Hub** to find a setting by name, value or source.
The page shows which changes need a restart. Choose **Edit** on one or more rows,
then **Review changes** to check them together before saving. **Use default** removes
a value from the file. If someone else saves first, review their new values alongside
your draft before trying again. The commands under **On the hub computer** cover
settings that can only be changed there.

`tether hub serve` and `tether-hub serve` read every setting below. `health` uses the listen
address. `status`, `logs`, `events`, `usage`, `access`, `admin`, `host` and `invite` use `--state-dir`.

| Option | Variable | Default | What it does |
| --- | --- | --- | --- |
| `--https <ip>` | `TETHER_HUB_HTTPS` | off | Serve [HTTPS and WSS](fleet-access.md) on one loopback or private IP using the port in `--public-origin`. Requires an imported certificate. Keep HTTP on loopback. |
| `--state-dir <folder>` | `TETHER_HUB_STATE_DIR` | `$XDG_STATE_HOME/tether-hub`, else `~/.local/state/tether-hub` | The folder that holds everything the hub keeps ([below](#the-state-folder)). |
| `--listen <address>` | `TETHER_HUB_LISTEN` | `127.0.0.1:48640` | The address the hub listens on. A port alone, or `localhost:<port>`, means that port on `127.0.0.1`. An address other computers can reach needs an `https://` public origin. |
| `--public-origin <origin>` | `TETHER_HUB_PUBLIC_ORIGIN` | none | The address people open, such as `https://fleet.example.com`, with no path. It must use `https://`, except for a loopback name such as `localhost`. Without it the hub answers only to loopback names. See [Over HTTPS](fleet-hub.md#over-https). |
| `--trusted-proxies <ips>` | `TETHER_HUB_TRUSTED_PROXIES` | none | A comma-separated list of the exact IP addresses of reverse proxies whose forwarding headers the hub believes: no ports, no prefixes. See [Trusted reverse proxies](fleet-proxy.md). |
| `--tunnel <file>` | `TETHER_HUB_TUNNEL` | off | Publish the hub through an [SSH reverse tunnel](fleet-access.md#reach-the-hub-through-an-ssh-tunnel) to a server whose HTTPS proxy serves the `https://` public origin. The file is private JSON settings; check it with `access tunnel-check`. |
| `--web-root <folder>` | `TETHER_HUB_WEB_ROOT` | `web/` beside the `bin/` folder the program is in | The folder with the browser page the hub serves. A folder you give must hold a built `index.html`, or the hub does not start. The default folder is used only when it holds one; without it the hub starts, logs that it has no page, and members cannot open a Mac. |
| `--session-grace <time>` | `TETHER_HUB_SESSION_GRACE` | `5m` | How long a device session survives a lost connection. Seconds, or a number with `s`, `m` or `h`, from 10 seconds to 24 hours. See [One person per device](fleet-sessions.md#one-person-per-device) and [the two graces](#a-lost-connection-and-the-two-graces). |
| `--load-limit <percent>` | `TETHER_HUB_LOAD_LIMIT` | `90` | The share of processor or memory use, in percent, above which a Mac hands out no free device. A number from 1 to 99, or `off`. See [When a Mac is full](fleet-sessions.md#when-a-mac-is-full). |
| `--agent-devices <number>` | `TETHER_HUB_AGENT_DEVICES` | `auto` | How many devices agents may keep started on each Mac: a number from 1 to 64, or `auto`, which lets each Mac work it out from its memory (half its memory in gigabytes, from 1 to 8, an Android emulator counting as two). |
| `--lease-default <time>` | `TETHER_HUB_LEASE_DEFAULT` | none: a client states its length | The length of a [booking](fleet-device-control.md#hold-a-device-from-an-agent-discovery-queueing-and-release) when the client sends none: 30 seconds up to `--lease-max`. Applies without a restart when set in the settings file. |
| `--lease-max <time>` | `TETHER_HUB_LEASE_MAX` | `1h` | The longest a booking may last, renewals included: 1 minute to 12 hours. A Mac's `max_lease_seconds` in `device-pools.json` still lowers it. A client that asks for more is refused with the real ceiling. Applies without a restart when set in the settings file. |
| `--lease-idle <time>` | `TETHER_HUB_LEASE_IDLE` | `5m` | An agent's hold ends after this long without a request: 30 seconds to 1 hour. A Mac that predates this setting keeps its own five minutes ([older Macs](fleet-device-control.md#limits-the-hub-sets)). Applies without a restart when set in the settings file. |
| `--queue-per-mac <number>` | `TETHER_HUB_QUEUE_PER_MAC` | `32` | How many requests may wait for one Mac: 1 to 256. Applies without a restart when set in the settings file. |
| `--queue-per-account <number>` | `TETHER_HUB_QUEUE_PER_ACCOUNT` | `4` | How many requests one account may have waiting for one Mac, across all its tokens: 1 to 64. Applies without a restart when set in the settings file. |
| `--devices-per-account <number>` | `TETHER_HUB_DEVICES_PER_ACCOUNT` | `off` | How many devices one account may hold at once over all Macs and tokens: 1 to 256, or `off`. A request over the limit waits in the queue and blocks no other account. Applies without a restart when set in the settings file. |
| `--ios-devices-per-account <number>` | `TETHER_HUB_IOS_DEVICES_PER_ACCOUNT` | `off` | One account may hold 1 to 256 iOS and iPadOS devices combined, or `off` for no platform limit. Applies across Macs and tokens without a restart when set in the settings file. |
| `--android-devices-per-account <number>` | `TETHER_HUB_ANDROID_DEVICES_PER_ACCOUNT` | `off` | One account may hold 1 to 256 Android devices, or `off` for no platform limit. Applies across Macs and tokens without a restart when set in the settings file. |
| `--admission-command <path>` | none | `off` | [Your own program that decides on each new claim](fleet-admission.md): an absolute path, or a JSON list of the path and its arguments. Never run through a shell. Only root and the hub's user may be able to change it. Applies without a restart when set in the settings file. |
| `--admission-timeout <time>` | `TETHER_HUB_ADMISSION_TIMEOUT` | `5s` | How long that program may take: 1 second to 1 minute. Applies without a restart when set in the settings file. |
| `--agents-only-macs <on\|off>` | `TETHER_HUB_AGENTS_ONLY_MACS` | `off` | `on` gives agents and CI [only devices on Macs that serve agents alone](fleet-admission.md#two-limits-without-a-program). Applies without a restart when set in the settings file. |
| `--admin-tokens <on\|off>` | `TETHER_HUB_ADMIN_TOKENS` | `off` | `on` lets administrators make [administrator tokens](fleet-hub.md#from-another-computer), which see and end holds, pause Macs and revoke tokens from another computer. Turning it off stops the ones that exist at once. Applies without a restart when set in the settings file. |
| `--cli-logins <on\|off>` | `TETHER_HUB_CLI_LOGINS` | `on` | `on` lets members give a command line a token by [typing its code on the page](fleet-people.md#sign-in-a-command-line). With `off`, tokens are made in Settings only. Applies without a restart when set in the settings file. |
| `--web-administration <on\|off>` | `TETHER_HUB_WEB_ADMINISTRATION` | `on` | `on` lets an administrator signed in on the fleet page [change what the hub's own computer can](fleet-hub.md#from-the-fleet-page): settings, alerts, launch defaults, device pools, invitations and sign-in links, and add and update Macs. With `off` the page still shows them and changes none. It can be turned off on the page and on again only here. Applies without a restart when set in the settings file. |
| `--booking-records <time>` | `TETHER_HUB_BOOKING_RECORDS` | `1h` | How long an ended booking and its ID are remembered, so a repeated request gets the same answer: 1 hour to 24 hours. Applies without a restart when set in the settings file. |
| `--booking-records-max <count>` | `TETHER_HUB_BOOKING_RECORDS_MAX` | `16384` | The ended bookings the hub remembers at once, the oldest of those over an hour old going first, and the booking records of one hour beside which a run can still be closed: 1000 to 100000. Applies without a restart when set in the settings file. |
| `--inspection-release-wait <time>` | `TETHER_HUB_INSPECTION_RELEASE_WAIT` | `10s` | How long the hub waits for a Mac to say it has [let an inspected device go](fleet-device-control.md#read-a-virtual-device-over-http) before it lets others have it anyway: 1 second to 1 minute. Applies without a restart when set in the settings file. |
| `--removed-devices <time\|off>` | `TETHER_HUB_REMOVED_DEVICES` | `1h` | How long a device that left a Mac's list stays in [`recently_removed`](fleet-api.md): 1 minute to 24 hours, or `off`. The list is kept in memory, so a restart empties it. Applies without a restart when set in the settings file. |
| `--component-installs <who>` | `TETHER_HUB_COMPONENT_INSTALLS` | `off` | Who may have this hub ask its Macs to install or remove [iOS runtimes and Android images](fleet-macs.md#from-the-hub): `off`, `administrators`, or `bookings`, which also lets [a booking that says so](fleet-macs.md#for-a-booking) have a system installed. Each Mac must allow it too. Applies without a restart when set in the settings file. |
| `--component-ios <list>` | `TETHER_HUB_COMPONENT_IOS` | `any` | The iOS versions Macs may be asked to install: `any`, `none`, or up to 16 versions such as `18,26.0`, where `18` stands for every 18.x. Applies without a restart when set in the settings file. |
| `--component-android <list>` | `TETHER_HUB_COMPONENT_ANDROID` | `any` | The Android API levels Macs may be asked to install: `any`, `none`, or up to 16 such as `34,35:google_apis`, where `34` stands for every kind of image. Applies without a restart when set in the settings file. |
| `--recording-limit <MiB>` | `TETHER_HUB_RECORDING_LIMIT` | `512` | The size at which the hub tells the page to save a browser recording: 64 to 2048. The hub offers a little under its own limit on an uploaded recording (`TETHER_MAX_RECORDING_BYTES`) when that is lower. A page that does not read this value saves at 512 MiB. Applies without a restart when set in the settings file. |
| `--host-reply-wait <time>` | `TETHER_HUB_HOST_REPLY_WAIT` | `30s` | How long a request the hub passes on to a Mac's page may take before the hub answers that the Mac did not (HTTP 504): 5 seconds to 2 minutes. It covers the start of a connection to the page, the page's settings and the start of a download from it. Device operations, bookings and installs keep their own limits, and so do pairing a Mac and ending its sessions (20 seconds). Applies without a restart when set in the settings file. |
| `--queue-wait <time>` | `TETHER_HUB_QUEUE_WAIT` | `off` | How long a booking or a connection that [names no wait](#how-long-a-request-waits) waits for a busy device: 1 second to 1 hour, at most `--queue-wait-max`, or `off`. Applies without a restart when set in the settings file. |
| `--queue-wait-max <time>` | `TETHER_HUB_QUEUE_WAIT_MAX` | `5m` | The longest wait a caller may ask for: 1 second to 1 hour. A longer one is refused with the code `wait_too_long` and the limit in the sentence. Applies without a restart when set in the settings file. |
| `--routing <list\|warm>` | `TETHER_HUB_ROUTING` | `list` | Which of several acceptable devices a request gets when it does not say: `list`, the order it named them in, or `warm`, a started one with the shortest queue first. A request that says wins. Applies without a restart when set in the settings file. |
| `--load-history <days>` | `TETHER_HUB_LOAD_HISTORY` | `30` | How many days of each Mac's [load samples](fleet-macs.md#history) `hub.sqlite3` keeps, from 1 to 365. A month of one Mac takes about 4.4 MB, a year about 53 MB. Applies without a restart when set in the settings file. |
| `--host-retention <days>` | `TETHER_HUB_HOST_RETENTION` | `off` | After how many days a Mac nobody saw [leaves the list](fleet-operations.md#macs-that-stay-away): `1d` to `400d`, or `off`, which keeps every Mac. Its token ends with it. Applies without a restart when set in the settings file. |
| `--build-unpacked-max <size>` | `TETHER_HUB_BUILD_UNPACKED_MAX` | the build size limit | What the files in an uploaded archive or APK may add up to once unpacked: `1MiB` to `20GiB`. The upload itself and the copy the hub keeps stay within `TETHER_MAX_BUILD_BYTES`. Applies without a restart when set in the settings file. |
| `--min-free-disk <size>` | `TETHER_HUB_MIN_FREE_DISK` | `64MiB` | What an upload of a build, a comment image, a recording or a run's screenshot must leave free on the disk of the state folder: `0` to `1TiB`. Otherwise it is refused with HTTP 507 and the code `disk_reserve`. Run videos keep this much free too, and never less than a tenth of the disk or 1 GiB. Applies without a restart when set in the settings file. |
| `--event-days <days>` | `TETHER_HUB_EVENT_DAYS` | `30` | How many days of [hub events](fleet-hub.md#recent-hub-events) `hub.sqlite3` keeps, from 1 to 365. It never keeps more than 100,000 events. |
| `--usage-days <days>` | `TETHER_HUB_USAGE_DAYS` | `90` | How many days of [usage figures](fleet-operations.md#usage) `hub.sqlite3` keeps, from 1 to 400. It never keeps more than 200,000 finished bookings. |
| `--log-level <level>` | `TETHER_HUB_LOG_LEVEL` | `info` | What the hub writes to standard error: `error`, `warn`, `info` or `debug` (every event by name and IDs), and which lines `tether-fleet admin logs` can show. See [How much the hub logs](fleet-hub.md#how-much-the-hub-logs). |
| none | `TETHER_HUB_ADMIN_EMAIL`, `TETHER_HUB_ADMIN_PASSWORD` | none | When the hub starts with no account, creates the administrator from them. Set both or neither. Once an account exists they are ignored. See [Adding people](fleet-people.md). |
| none | `TETHER_HUB_REQUIRE_DEVICE_POOLS` | unset | When set to any value, even an empty one, the hub requires a valid `device-pools.json`. See [Restrict device control by pool](fleet-device-control.md#restrict-device-control-by-pool). |
| none | `TETHER_HUB_SMTP_CONFIG` | disabled | Private JSON configuration for [email invitations and password resets](fleet-people.md#email-invitations-and-password-resets). Use this file or the individual SMTP settings below. |
| none | `TETHER_HUB_SMTP_HOST`, `TETHER_HUB_SMTP_FROM` | disabled | Relay host and sender address. Both are required for individual settings. |
| none | `TETHER_HUB_SMTP_SECURE`, `TETHER_HUB_SMTP_PORT`, `TETHER_HUB_SMTP_CA_FILE` | TLS, port 465, system trust | Set secure to `false` for mandatory STARTTLS on port 587 by default. The optional CA file supplies trust for the relay. |
| none | `TETHER_HUB_SMTP_USER`, `TETHER_HUB_SMTP_PASSWORD_FILE` | no authentication | Supply a username and a path to a private password file together. The hub refuses inline passwords in `TETHER_HUB_SMTP_PASS` and `TETHER_HUB_SMTP_PASSWORD`. |
| none | `TETHER_MAX_BUILD_BYTES` | 500 MiB | The size above which the hub refuses a build upload. |
| none | `TETHER_MAX_COMMENT_BYTES` | 5 MiB | The size above which the hub refuses a comment. |
| none | `TETHER_MAX_RECORDING_BYTES` | 2048 MiB | The size above which the hub refuses a recording. |
| none | `TETHER_BUILD_TTL_DAYS` | 7 | How many days a build lasts after someone chooses **Schedule Deletion**; at most 36500. A build nobody schedules is kept until it is deleted. |

The three size variables and `TETHER_BUILD_TTL_DAYS` take a whole number; a value that is not a
number, or is zero, is ignored and the default applies. A size such as `<size>` above is a whole
number of bytes, or a number with `KiB`, `MiB`, `GiB` or `TiB`. See [Builds and reviews](fleet-builds.md).

In **Settings ▸ Hub ▸ Settings**, find the variable and expand **Preview a change**. The browser
converts whole MiB or GiB to bytes for the three upload limits. For scheduled deletion, enter
days. The preview stays in the browser. Set the resulting environment variable on the hub
computer and restart the hub. Changing the delay leaves existing deletion dates unchanged.

### A lost connection and the two graces

Two clocks run when a connection breaks. They do not know of each other:

| Question | A person's session | A Mac's link to the hub |
| --- | --- | --- |
| What broke | The last browser that shows the device closed, or its connection did | Nothing arrived from the Mac |
| How long | `--session-grace`, 5 minutes by default | 45 seconds; it cannot be changed. The hub asks every 15 seconds |
| Who counts | The Mac | The hub, and the Mac in the same way for a hub that went silent |
| Until then | The device waits for that person | The hub still shows the Mac as connected |
| Afterwards | The session ends, and a device it started shuts down | The hub shows the Mac as not connected and sends nobody to it. The Mac dials again by itself |

So a Mac that slept or lost its network for a few minutes keeps its sessions: when it joins again
within the grace, whoever comes back goes on with the same one. The 45 seconds end no session, and
the Mac joining again does not restart a grace that already runs. With a grace below 45 seconds a
session can end before the hub counts its Mac as gone. In the hub's records, what people held on a
Mac that stays away for 15 minutes counts as over (`mac-lost`), whatever the grace is.

An agent's hold has no grace. It ends with the agent's connection to the device, and with the Mac's
link: at once when the link closes, after the 45 seconds when it goes silent. The Mac puts back what
the hold changed, and the next one can have the device. A booking that had its device is over then,
so book again.

### Commands

| Command | What it does |
| --- | --- |
| `access import`, `replace`, `status`, `rollback` | [Check and rotate the HTTPS certificate](fleet-access.md) on this machine. |
| `access resume` | Lets [DNS renewals](fleet-access.md#rotate-and-restore) replace a certificate again after a rollback. |
| `access dns-check`, `issue`, `renew` | Check private settings offline, then [use DNS-01](fleet-access.md#issue-and-renew-with-dns-01) with an operator-installed lego 5. `issue --staging` [tries it](fleet-access.md#try-it-first) with a test authority and keeps nothing. |
| `access publish-address` | Writes or removes [the DNS record](fleet-access.md#publish-the-hubs-address) that leads the public name to the hub's private address. |
| `config list`, `get`, `set`, `unset`, `check`, `path` | Reads and changes the hub's [settings file](#the-settings-file). |
| `serve` | Runs the hub. Add `--join` through `tether hub serve` to run a Mac in the same command ([One Mac, one command](fleet-hub.md#one-mac-one-command)). |
| `health` | Asks the hub on the address to listen on whether it is up. Exits 0 when it answers, 1 when it does not. |
| `status [--json]` | Says what the hub is doing, by asking the running hub on its status socket, and it works from the state folder alone ([Status](fleet-macs.md#status)). |
| `logs` or `events` | Reads [hub events](fleet-hub.md#recent-hub-events) from the state folder's history, with `--event`, `--host` and `--csv`. |
| `holds`, `release` | Lists who holds or waits for a device, and [ends holds](fleet-hub.md#end-a-hold). They ask the running hub, as do `settings` and `token`. |
| `device list`, `device tag` | Lists the devices with their tags, and gives one [tags from the hub](fleet-macs.md#tags-from-the-hub). |
| `settings` | Prints every setting in force and where it came from ([The settings file](#the-settings-file)). |
| `token list`, `revoke`, `create` | Lists and [revokes tokens](fleet-hub.md#tokens-nobody-uses), and makes an [administrator token](fleet-hub.md#from-another-computer) (`--admin`) or a [view, build or device token](fleet-hub.md#tokens-without-the-fleet-page) (`--kind`). |
| `usage` | Prints [usage figures](fleet-operations.md#usage): `--since 7d`, `--by mac\|member\|token\|model\|pool\|platform\|outcome`, `--json` or `--csv`. |
| `admission test --request <file>` | Runs the [admission program](fleet-admission.md#try-it-by-hand) once with the request in the file and prints its decision. Books nothing. |
| `launch-defaults check`, `launch-defaults list` | Checks [`launch-defaults.json`](#launch-defaults), or lists what a launch of each app gets, without the values. |
| `alerts list`, `alerts check`, `alerts test <name>` | Lists the [alert destinations](fleet-alerts.md), checks `alerts.json`, or sends a test alert now. |
| `component list`, `install`, `remove` | Lists, installs or removes [iOS runtimes and Android images](fleet-macs.md#from-the-hub) on the Macs of the running hub, chosen with `--host` or `--all-hosts`. |
| `init` | [Sets up a hub](fleet-operations.md#set-up-a-hub): asks for what no option gives, creates the first administrator and writes the settings file. Every setting above that has an option goes with it, except `--state-dir`, which it uses and does not write. Its own options are `--admin-email`, `--admin-password-file`, `--join` (on a Mac, through `tether hub init`), `--service`, `--yes` and `--force`. |
| `admin init` | Creates the first administrator account alone. |
| `host add`, `host list`, `host remove` | Adds, lists and removes the Macs, and prints a Mac's token once ([Adding Macs](fleet-macs.md#adding-macs)). |
| `invite add`, `invite list`, `invite remove` | Manages shared invitation links ([Shared invitations](fleet-people.md#shared-invitations-without-accounts)). |
| `sign-in-proxy check`, `test`, `link`, `unlink`, `list` | Checks and manages [sign-in through a proxy](fleet-cli.md#sign-in-proxy-commands). |

Every command takes `--state-dir`.

### Container image

The image built from `Tools/tether-distribution/hub/Dockerfile` sets `TETHER_HUB_LISTEN` to
`0.0.0.0:48640`, `TETHER_HUB_STATE_DIR` to `/var/lib/tether-hub` (a volume) and
`TETHER_HUB_WEB_ROOT` to `/usr/local/share/tether-hub/web`. It runs as user 65532, exposes port
48640 and checks itself with `tether-hub health`. See [In a container](fleet-hub.md#in-a-container).

### Addresses and ports

| Address | Port | Who uses it |
| --- | --- | --- |
| The hub's `--listen` address | 48640 | Browsers and the `tether-fleet` command, through the proxy that serves HTTPS. Macs open their control channel here. |
| The hub's optional `--https` address | Public origin port | Browsers, agents and Mac control connections on a private network. |
| A Mac's page | 48632 | The Mac's own `tether serve` page, on loopback. The hub's circuits to a Mac end here; the address must be a loopback address such as `127.0.0.1:48632`. |

## The settings file

Every row of the hub table with an option can also be kept in `settings.json` in the state folder, so
a change survives a restart without editing a service definition. The precedence is: option, then
variable, then file, then default. The state folder itself is never read from the file.

`init --service` saves the proposed settings in the file. If a shell variable would make
the installer or the service use a different value, setup stops before writing and names
the variable. Unset it or make it match the proposed setting. If someone changes the file
while you review the plan, even `--force` stops. Review the new file and run `init` again.

The file is a JSON object with a version and the settings by key, for example:

```json
{ "version": 1, "settings": { "lease-max": "2h", "queue-per-account": 8 } }
```

The hub keeps it private (mode 0600, written atomically) and refuses to start when it is damaged, is
not a regular file, belongs to another user, is readable by others, is larger than 64 KiB, has a
newer version, or names a key or value that is not valid. The message names the file and the
setting. It holds no secrets, and no paths other than the web root and the admission program.

A file that sets everything a team usually changes, at its default value except where noted:

```json
{
  "version": 1,
  "settings": {
    "listen": "127.0.0.1:48640",
    "session-grace": "5m",
    "load-limit": "90",
    "agent-devices": "auto",
    "event-days": 30,
    "usage-days": 90,
    "log-level": "info",
    "lease-max": "1h",
    "lease-idle": "5m",
    "queue-per-mac": 32,
    "queue-per-account": 4,
    "devices-per-account": "off",
    "ios-devices-per-account": "off",
    "android-devices-per-account": "off",
    "booking-records": "1h",
    "recording-limit": 512
  }
}
```

`public-origin`, `https`, `trusted-proxies`, `web-root`, `tunnel` and `lease-default` have no
value by default: add them only when you need them. The same goes for `admission-command`,
`admission-timeout` and `agents-only-macs`, which are described in
[Your own rule for who gets a device](fleet-admission.md), and for `admin-tokens`,
`cli-logins` and `web-administration`. To keep the file in version control, copy it into the state folder and run `chmod 600` on it, then `tether-hub config check`.

Use `config` instead of editing it by hand. `tether-hub config …` and `tether hub config …` do the
same, and take `--state-dir`:

| Command | What it does |
| --- | --- |
| `config list [--json]` | Shows each setting with its effective value, where the value comes from (`option`, `variable`, `file` or `default`), and whether a change applies at once or after a restart. A file value that a variable hides is marked. |
| `config get <key>` | Prints the effective value of one setting. |
| `config set <key> <value>` | Checks the value as the option does and writes it. An invalid value is refused with the option's own message and the file is left alone. |
| `config unset <key>` | Removes the setting from the file. |
| `config check` | Checks the settings together, the database schema, a specified or bundled browser page, tunnel and certificate files and any SMTP configuration in this environment. It checks mail files and TLS settings offline, without connecting or sending. Prints the first fault. Also warns about rows in [`device-pools.json`](#device-pools) whose Mac has left the fleet and pools with no Macs. |
| `config path` | Prints the file's path. |

`set` and `unset` work while the hub runs, and two of them at once never lose a change. A running
hub reads the file every second. The limits (`lease-default`, `lease-max`, `lease-idle`,
`queue-per-mac`, `queue-per-account`, `devices-per-account`, `ios-devices-per-account`,
`android-devices-per-account`, `booking-records`,
`booking-records-max`, `inspection-release-wait`, `removed-devices`, `recording-limit`,
`host-reply-wait`, `queue-wait`, `queue-wait-max`, `routing`, `load-history`,
`host-retention`, `build-unpacked-max`, `min-free-disk`), `admin-tokens`, `cli-logins`,
`web-administration` and the three `component-` settings apply at once and never end a booking or an
installation that is running; a limit given by an option or a variable keeps that value until the hub
restarts. Every other setting applies after a restart. An invalid file that appears while
the hub runs is ignored: the hub keeps its last good limits, records `config.failed` with the
reason `settings-json` in [its events](fleet-hub.md#recent-hub-events), says what is wrong in its
log, raises the [alert](fleet-alerts.md) `settings.refused`, and records `config.reloaded` when it
can use the file again. When other users can read or change the file,
check what it says and run `chmod 600` on it; the hub notices without another edit, and `config set`
does not write such a file.

`config list` shows what the file and this terminal's variables would give the hub at its next
start. `tether hub settings` asks the running hub instead: every setting with the value in force,
where it came from, and whether a change in the file still waits for a restart. It also names the
variables above that have no option and the hub's other private files. Whatever is a path, a program
or could hold a secret appears only as `set` or `not set`.

`status --json` shows, under `hub.settings`, the settings that differ from their defaults, without
paths.

### How long a request waits

A claim or a booking for a busy device can queue for it. The caller says how long, with `wait` or
`waitSeconds` ([API](fleet-api.md#bookings)). Three settings say what happens around that:

- `queue-wait` is what a request that names no wait gets. Off by default, so such a request is
  refused at once while the device is busy. With `queue-wait 10m` it queues for ten minutes. The
  device list shows the value as `queueWaitSeconds`, and a booking that took it says so in its
  receipt. A caller that asks for 0 never queues.
- `queue-wait-max` is the longest a caller may ask for, five minutes unless you raise it, up to an
  hour. A longer wait is refused with the limit in the sentence (`wait_too_long`). `queue-wait`
  cannot be longer than it.
- `routing` says which device a request for any of several gets when it does not choose a rule
  itself. `list` takes the caller's order; `warm` tries started devices on lightly loaded Macs
  first. `--routing warm` or `list` on the call wins.

A queued claim is a WebSocket that stays silent until the device is granted. A reverse proxy that
closes silent connections has to allow at least the longest wait; otherwise the caller loses its
place when the proxy gives up. A booking is not affected, because the caller asks for its receipt
again and again.

## Launch defaults

A team often wants its app under test to start against the same server, whoever starts it. The
hub adds launch arguments and variables to the launch of an app on a device it lends, from
`launch-defaults.json` in the state folder. Only its owner may be able to read or write the file
(`chmod 600`).

```json
{
  "com.example.Notes": {
    "arguments": {"demo": true},
    "environment": {"APP_SERVER": "https://staging.example.com"},
    "environment_from": {"APP_TOKEN": "NOTES_STAGING_TOKEN"}
  }
}
```

Each app ID, a bundle identifier or an Android package name, takes the three keys of the
[file a set of flows reads](flows.md#launch-defaults-for-a-set-of-flows), with the same rules and
limits: at most 64 apps, 32 variables for each and 64 KiB in all. A device of the hub takes only
variables named `APP_` or `QA_` followed by capitals, digits or underscores.
`environment_from` names variables of the hub's own environment, as a mapping from the app's name
or, where both are the same, a list. No `TETHER_` variable can be named: those are Tether's own,
and the hub's secrets are among them.

`tether hub launch-defaults check --state-dir <folder>` reads the file as the hub will, and
`launch-defaults list` prints what each app gets, by name. An administrator can also set and remove
arguments and variables [on the fleet page](fleet-hub.md#from-the-fleet-page), which never shows a
value again and cannot name a variable of the hub's environment. The hub refuses to start with a file
it cannot use, or one that names a variable it does not have. It reads a changed file within a
second. A file that is then refused leaves the last good defaults in force: the hub records
`config.failed` with the reason `launch-defaults-json`, raises the
[alert](fleet-alerts.md) `settings.refused` and says what is wrong in its log. A variable that
`environment_from` names is read when the file is read, so a changed value needs a restart of the
hub. A [service](#variables-a-service-keeps) does not keep the variables of the shell that
installed it: add them to the service yourself, or write the value in the file.

**Which launches get them.** `launch_app` on a held device, from the API, the MCP server,
`tether-fleet device launch` and the Node client, and each launch of a flow that runs on the hub,
which includes the launch after a build is installed for QA, and the launch at the end of
[`restart_with_build`](fleet-device-control.md#restarting-with-the-build-under-test). Not a
person's own launch in Web Remote, where the hub only passes the person's screen and input on, and
never an app that has no entry.

**Who wins.** What the caller gives, name by name; then the flows' `launch-defaults.yaml`; then
this file. A list of launch arguments is not merged: it is the caller's whole answer.

**What changes.** An app that gets anything is restarted if it runs, so that the settings reach
it. A launch that says `terminate_running: false` is refused. A launch with variables asks for a
fresh approval on the Mac, as every launch with variables does. Variables reach iOS simulators
only: on an Android emulator the app starts with the arguments, and the answer names the
variables it did not get. A Mac too old for launch arguments, or to take them with a restart,
does what was asked without the defaults and says so.

**Who can see the values.** The answer of a launch names what the hub added, and the record of a
flow run carries that line. No log, event, record, answer or error of the hub holds a value: about
a launch it added to, the hub says in its own sentences whether the app was launched and, if not,
which kind of failure it was, and it never repeats the Mac's text. The app receives the values,
though. **Everyone who may install an app on a device of the hub can read what a launch of it
receives**: they can install one with the same app ID, from the hub's builds or another way. An
app may also show on screen what it was given. Put nothing here that those people may not know.

**Flow runs.** A flow run in which a launch gets a variable of the hub is
[private](flows.md#variables-and-private-input) from its first step. If the hub begins to give one
while a run is under way, the run ends with that launch, before the next step, and shares nothing
more; the next run is private. Launch arguments do not make a run private, and an app may show or
log them, so they are no place for a secret. A runner of Tether 0.7.0 or earlier knows nothing of
launch defaults and keeps sharing what it was asked to share, so update the runners before you
give an app variables here.

## The state folder

The hub creates the folder with access for its owner only (mode 0700) and every file in it the
same (0600). A second hub on the same folder is refused. See
[Back up and restore](fleet-operations.md#back-up-and-restore) and
[Addresses and folders](fleet-operations.md#addresses-and-folders).

| Entry | Holds |
| --- | --- |
| `hub.json` | The Macs and their token hashes, the invitations, the team's accounts and the public origin. |
| `sessions.json` | The members' browser sessions. |
| `settings.json` | Optional: the hub's settings ([below](#the-settings-file)). |
| `settings.json.<time>` | The settings file that `init --force` replaced, with the UTC time it did. The hub never reads it; delete it when you no longer need it. |
| `.init-unfinished` | Marks a setup that stopped halfway. `init` removes it when it finishes; run it again to continue. |
| `hub.lock` | The hub's lock file. |
| `launch-defaults.json` | Optional: what a launch of an app gets without asking ([above](#launch-defaults)). The fleet page changes it too. Only the hub's user may read it. |
| `alerts.json` | Optional: where [alerts](fleet-alerts.md) go. The fleet page changes it too. Only the hub's user may read it (`chmod 600`). |
| `hub.sqlite3` | The hub's database: the load history the fleet page draws (samples older than `load-history`, 30 days by default, are removed every hour), and the catalogue of builds, comments, recordings, flow runs, review hook deliveries and queued alerts, the [hub events](fleet-hub.md#recent-hub-events) and the [usage figures](fleet-operations.md#usage). |
| `library/` | The uploaded files: builds, recordings, comment images, and run screenshots and videos. |
| `access-address.json` | Optional: which DNS record `access publish-address` wrote, and how the last attempt ended. |
| `hub.sock` | The socket `status` asks the running hub on. The folder's path must be short enough for a socket. |
| `tunnel-<random>/` | With `--tunnel`: the private folder `ssh` runs in, holding the socket its forward ends at. Removed when the hub stops, and at the next start after a crash. Never back it up. |
| `this-mac.token` | The Mac token that `tether hub serve --join` creates for the Mac it starts beside the hub. |
| `device-pools.json` | Optional: which devices which tokens may control ([below](#device-pools)). |
| `review-hooks.json` | The destinations that receive review events ([Review hooks](review-hooks.md)). |
| `sign-in-proxy.json` | Optional: [sign-in through your company's sign-in proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy). Keys `version`, `header`, `keys_url`, `issuer`, `audience`, `sign_in_url`, `sign_out_url`, `provider_verifies_email` and `new_people`; at most 64 KiB, mode 0600. Read again when it changes. |

### Device pools

Open **Settings → Hub → Pools** to inspect worker queues and edit device access.
Add a rule for each Mac and check the device tokens it should serve. You can require device tags,
limit ports, list enrolled phones on an agents-only Mac and add device profiles.
With **Restrict device ports** on, an empty list blocks every port. Turn it off to use the Mac's
limits. Select **Keep in draft**, then **Review access**.
The first rules close every Mac you leave out. Review the list of people and tokens gaining
or losing access before saving. An empty list closes all Macs to device tokens.

`device-pools.json` must be a regular file of at most 65536 bytes. A running hub follows it, and
[the fleet page](fleet-hub.md#from-the-fleet-page) can change it. The hub refuses it, keeps the rules
it had and does not start with it when it holds an unknown field, a Mac twice, an invalid ID,
a `max_lease_seconds` that is zero, null or not a whole number, a `max_held` outside 1 to 512, an
`allow` list with a name other than `files`, `ports`, `adb`, `commands`, `screen` and `egress`, or
`limits.ports` that is not a list of at most 32 ports and ranges from 1024 to 65535. The message is
"Invalid device-pools.json. Check Mac IDs, modes, device token IDs, max_held from 1 to 512, profiles,
optional positive lease limits, allow lists, port limits and tags. Names have 1 to 32 letters, digits, dots,
hyphens or underscores, and list Macs that have a row."
Without the file the hub allows everything, unless `TETHER_HUB_REQUIRE_DEVICE_POOLS` is set; a file
holding `[]` allows nothing. Token IDs are 22 characters of letters, digits, `_` and `-`. A Mac ID is
that of the Mac's token, or the Mac's ID in the fleet, such as `studio-mac`, for a Mac that [no account
owns](fleet-device-control.md#restrict-device-control-by-pool). A grant in mode `agents_only` may list `lab_phones`: lab phone aliases or `tag:<tag>`, at most
256; no token gets a real phone without the file ([Lab phones](fleet-lab-phones.md)).
A grant may list up to 16 `tags`: it then covers only devices that have all of these, from their
Mac or from the hub ([Tags](fleet-macs.md#tags)).
With `"downloads": false` in a grant no booking has that Mac
[install a system](fleet-macs.md#for-a-booking); without it the hub's and the Mac's settings decide.
The file is a list of grants, or an object with that list as `pools` and up to 64 `names` for groups
of its Macs ([Name groups of Macs](fleet-device-control.md#name-groups-of-macs)).
See [Restrict device control by pool](fleet-device-control.md#restrict-device-control-by-pool).

## A Mac that joins the hub

`tether serve` takes these options to join a fleet. `tether hub serve --join` takes the same ones,
plus `--name`, `--port`, `--mac-state-dir` (the Mac's own state folder, since `--state-dir` is
the hub's) and `--mac-component-installs` (the Mac's `--component-installs`, for the same reason).

| Option | Variable | Default | What it does |
| --- | --- | --- | --- |
| `--hub <address>` | none | none | Joins the hub at this address. Needs the Mac's token. |
| `--hub-token-file <path>` | `TETHER_HUB_TOKEN` | none | The Mac's token, as `tether hub host add` printed it. The file must be a regular file, not empty, and readable by you alone (`chmod 600`). The variable holds the token itself; the file is the safer form. The daemon removes the variable from its environment once it has read it. |
| `--hub-headers <path>` | `TETHER_HUB_HEADERS_FILE` | none | A private JSON file (`chmod 600`) of at most 8 headers that an access proxy in front of the hub asks for. Sent with every connection to the hub and nowhere else; only the path reaches the daemon, in `TETHER_HUB_HEADERS_FILE`. See [Service headers](fleet-proxy.md#service-headers-for-macs-and-programs). |
| `--fleet-agent-access` | none | see [Connect agents and CI](fleet-agents.md) | Lets agents use this Mac. |
| `--fleet-agent-files` | none | see [Files and ports of a held device](fleet-files-and-ports.md) | Keeps files for each held device, behind its lease channel. Needs `--fleet-agent-access`. |
| `--fleet-agent-ports` | none | see [Files and ports of a held device](fleet-files-and-ports.md) | Connects `localhost` ports of a held simulator or emulator with the agent's machine. Needs `--fleet-agent-access`. |
| `--fleet-agent-port-list <list>` | none | any port from 1024 | With `--fleet-agent-ports`: the only ports of the device a rule may use, as numbers and ranges such as `8081,3000-3999`, at most 32 entries. See [Allow only some ports](fleet-files-and-ports.md#allow-only-some-ports). |
| `--fleet-agent-screen` | none | off | Lets the program that holds a device show its live screen and touch it, over [a WebSocket of the hub](fleet-api.md#the-messages-of-a-screen-socket). Needs `--fleet-agent-access`. Not with `--watching off`. |
| `--fleet-agent-adb` | none | see [adb on a held emulator](fleet-files-and-ports.md#adb-on-a-held-emulator) | Lets the agent that holds a disposable Android worker's emulator use adb on it: a shell runs any command there without being asked. adb and commands can show and record the screen, also where `screen` is not allowed or with `--watching off`. Needs `--fleet-agent-access` and `--fleet-emulator`, an Android baseline or `--fleet-create` with rules for Android. |
| `--screen-previews` | none | off | Lets the hub ask this Mac for small stills of devices no person holds, for the fleet page. Not with `--fleet-agents-only` or `--watching off`. See [Previews](fleet-sessions.md#previews). |
| `--hub-updates` | none | off | Lets the hub's administrators update Tether on this Mac to a version they name. See [Update Tether](fleet-operations.md#update-tether). Not with a single-use worker, nor with `tether hub serve --join`: a hub's own computer is updated there. |
| `--fleet-agents-only` | none | see [Connect agents and CI](fleet-agents.md) | The Mac takes agents only, not people. |
| `--lab-devices` | none | see [Lab phones](fleet-lab-phones.md) | With `--fleet-agents-only`: offers the phones enrolled with `tether lab enroll` to agents whose device pool names them, and cleans each phone after a hold. Lists only enrolled phones to the Mac's own tools. One host per state folder: a second one names the first and does not start. Not with a single-use worker. |
| `--auto-enroll` | none | see [Lab phones](fleet-lab-phones.md) | With `--lab-devices`: enrolls ready phones plugged in by cable, never one unenrolled by hand or reached over the network. |
| `--component-installs <who>` | `TETHER_SERVE_COMPONENT_INSTALLS` | `off` | Who may have the hub install and remove [iOS runtimes and Android images](fleet-macs.md#from-the-hub) on this Mac: `off`, `administrators`, or `bookings`, which also lets [a booking that says so](fleet-macs.md#for-a-booking) have a system installed here. Not with `--demo` or a single-use worker. |
| `--accept-android-licenses` | `TETHER_SERVE_ACCEPT_ANDROID_LICENSES` | off | With `--component-installs`: lets Tether accept, in your name, the licenses an Android image asks for. |
| `--fleet-simulator`, `--fleet-emulator` | none | see [Adding Macs](fleet-macs.md#adding-macs) | With `--fleet-agents-only`: creates one private simulator (`<type>@<runtime>`) or emulator (`<profile>@<system image>`), retires it after the first lease and exits. See [Capacity and single-use workers](fleet-disposable-workers.md). |
| `--fleet-simulator-sandbox` | none | off | With `--fleet-simulator`, or a `--fleet-create` that allows iOS: runs the simulator [in a sandbox](fleet-disposable-workers.md#simulators-in-a-sandbox) of macOS, and offers it only while it is in it. |
| `--fleet-simulator-sandbox-ports <list>` | none | no port | With `--fleet-simulator-sandbox`: the ports of this Mac's `localhost` that its apps reach, such as `8081,3000-3010`. At most 32 entries from 1024 on and 1024 ports together. |
| `--fleet-avd-idle-exit` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | Stops an Android emulator after it has been idle. |
| `--fleet-baseline <name@version[#digest]>` | none | [Local baselines](fleet-disposable-workers.md#save-a-versioned-baseline) | Select one saved recipe or saved device in a private worker pool. Requires agent-only mode. Mutually exclusive with a direct simulator or emulator specification. |
| `--fleet-create <rules>` | none | [Slots that make a device on demand](fleet-disposable-workers.md#slots-that-make-a-device-on-demand) | Start without a device and make one when a booking asks for it. The rules are the JSON of a `create` target, at most 4096 bytes; `tether-fleet worker run` passes them. Needs `--fleet-agents-only` and `--fleet-worker-pool`. Not with a baseline, `--fleet-worker-warm`, `--fleet-worker-idle` or `--fleet-worker-limit`. |
| `--fleet-worker-pool <path>` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | The single-use worker pool folder: an absolute path, given once. |
| `--fleet-worker-limit <number>` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | How many single-use workers run at once: 1 to 16. Needs `--detached` and `--fleet-worker-warm`. |
| `--fleet-worker-warm` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | Keeps a prepared worker. Needs `--fleet-worker-idle`. |
| `--fleet-worker-idle <time>` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | How long an unused worker waits: 10 seconds to 24 hours. |
| `--recover-simulators` | none | off | Ends Xcode's simulator service when it is broken, ending it can help, and no simulator, `xcodebuild`, Simulator or Xcode's Device Hub is in use, at most once in ten minutes. See [Simulators on a Mac](fleet-troubleshooting.md#simulators-on-a-mac). |
| `--platforms`, `--offer`, `--virtual-devices`, `--tags`, `--ios-tags`, `--android-tags`, `--service-tiers`, `--service-tier`, `--slim-keep`, `--slim-disable`, `--watching` | `TETHER_SERVE_…` | everything is offered | What this Mac offers ([A Mac's settings file](#a-macs-settings-file)). Refused with a single-use worker. |
| `--simulator-window` | `TETHER_SERVE_SIMULATOR_WINDOW` | off | Opens Simulator.app for a simulator Tether starts ([Simulator's window](fleet-sessions.md#simulators-window)). Refused with a single-use worker and with `--device-set`. |
| `--android-service-tier` | `TETHER_SERVE_ANDROID_SERVICE_TIER` | off | How the Mac's Android emulators start ([Service tiers of Android emulators](fleet-sessions.md#service-tiers-of-android-emulators)). A single-use worker takes it too, with `stock` as its default. |
| `--allow-display-sleep` | `TETHER_ALLOW_DISPLAY_SLEEP` | see [Staying awake](fleet-macs.md#staying-awake) | Lets the display sleep. The variable counts as set for `1`, `true`, `yes` or `on`. |
| `--real-devices`, `--no-real-devices` | `TETHER_SERVE_REAL_DEVICES` | see [Real devices](fleet-macs.md#real-devices) | Whether USB devices are offered. |
| `--session-grace`, `--load-limit` | `TETHER_SERVE_SESSION_GRACE`, `TETHER_SERVE_LOAD_LIMIT` | the hub's value | The same settings as on the hub. Used until the Mac joins a hub; a joined Mac uses the hub's value. |
| `--agent-devices` | `TETHER_SERVE_AGENT_DEVICES` | the hub's value | The same setting as on the hub. The Mac's own value wins over the hub's. |
| `--ios-devices`, `--android-devices`, `--running-devices`, `--device-weight`, `--device-memory`, `--reserve-memory`, `--existing-simulators`, `--existing-emulators`, `--starts-at-once`, `--ios-start-timeout`, `--slim-start-timeout`, `--android-start-timeout`, `--create-timeout` | `TETHER_SERVE_…` | no limit | How much runs on this Mac ([Limits](#limits-on-what-runs)). Refused with a single-use worker. |
| `--command-timeout` | `TETHER_SERVE_COMMAND_TIMEOUT` | off | The longest one command on a device may take ([Time, disk and pressure](#time-disk-and-pressure)). Refused with a single-use worker. |
| `--ios-fps`, `--ios-max-size`, `--android-fps`, `--android-max-size` | `TETHER_IOS_FPS`, `TETHER_IOS_MAX_SIZE`, `TETHER_ANDROID_FPS`, `TETHER_ANDROID_MAX_SIZE` | auto | Limits of the picture a browser gets ([The picture](#the-picture-a-browser-gets)). Refused with a single-use worker. |
| `--adb`, `--android-dns`, `--android-grpc-port` | `TETHER_SERVE_ADB`, `TETHER_SERVE_ANDROID_DNS`, `TETHER_SERVE_ANDROID_GRPC_PORT` | auto | Which adb real Android devices use, and the name servers and first gRPC port of the emulators Tether starts ([Android tools](#android-tools)). Refused with a single-use worker. |
| `--idle-shutdown`, `--idle-delete` | `TETHER_SERVE_…` | off | What happens to devices nobody uses ([Time, disk and pressure](#time-disk-and-pressure)). Refused with a single-use worker. |
| `--free-disk` | `TETHER_SERVE_FREE_DISK` | 4G | The disk space this Mac keeps free ([Time, disk and pressure](#time-disk-and-pressure)). A single-use worker takes it too. |
| `--pressure`, `--warm-pressure`, `--warm-free-memory` | `TETHER_SERVE_…` | critical, critical, off | When device starts wait for memory ([Time, disk and pressure](#time-disk-and-pressure)). A single-use worker takes them too. |
| `--device-sessions`, `--device-sound`, `--no-device-sound`, `--browser-microphone`, `--device-set`, `--android-only`, `--boot-avd`, `--allow` | `TETHER_SIM_DEVICE_SET` for `--device-set`, `TETHER_SERVE_DEVICE_SOUND` for the sound | see [Using a device in the browser](fleet-sessions.md) | Which devices and features the page offers. |
| `--state-dir <folder>` | none | `~/Library/Application Support/Tether/standalone` | The Mac's own state folder. |
| `--port <number>` | none | 48632 | The Mac's page port. |
| `--detached` | none | see [Operating a fleet](fleet-operations.md) | Reads no answers from a terminal; `tether service install` adds it. |
| `--log-file <absolute-path>` | none | none | Writes what the command and its daemon print to this file ([Services](#services)). |
| `--demo` | none | see [One Mac, one command](fleet-hub.md#one-mac-one-command) | Runs the Mac with demo devices. |

Settings of the Mac's own page and streams are described where they belong:
`TETHER_SIMULATOR_NETWORK` in [Network filter](simulator-network.md), `TETHER_MAX_SIZE` and the
related size variables in [Browsers and the stream](remote.md#browsers-and-the-stream), and
`TETHER_ANDROID_EMULATOR_TRANSPORT` in [Standalone](standalone.md).

### A Mac's settings file

A Mac keeps its settings in `serve-settings.json` in its state folder, so that they survive a restart
and an update of the service. `tether serve` and this Mac's side of `tether hub serve --join` read it.
Each setting is an option, a variable and a key of the file, and the first of these that gives it
counts; without any, the default applies. The key is the option without `--`.

| Key | Variable | Values | Default | What it does |
| --- | --- | --- | --- | --- |
| `platforms` | `TETHER_SERVE_PLATFORMS` | `all`, `ios`, `android` | `all` | Whose devices the Mac serves. The other platform's tools are not started. `--android-only` means `android`. |
| `offer` | `TETHER_SERVE_OFFER` | up to 64 device names or IDs, or `all` | `all` | Only these devices exist for the page, the hub and agents ([Offering part of a Mac](fleet-macs.md#offering-part-of-a-mac)). |
| `virtual-devices` | `TETHER_SERVE_VIRTUAL_DEVICES` | `all`, `ios`, `android`, `none` | `all` | Which virtual devices are offered. `none` leaves the real ones. |
| `tags` | `TETHER_SERVE_TAGS` | up to 16 tags, or `none` | `none` | [Tags](fleet-macs.md#tags) on every device of the Mac. |
| `ios-tags`, `android-tags` | `TETHER_SERVE_IOS_TAGS`, `TETHER_SERVE_ANDROID_TAGS` | up to 16 tags each, or `none` | `none` | More tags for its simulators, or for its emulators. |
| `service-tiers` | `TETHER_SERVE_SERVICE_TIERS` | `stock`, `lean`, `slim`, or `all` | `all` | The [service tiers](fleet-sessions.md#service-tiers-of-a-mac) a start may ask for. |
| `service-tier` | `TETHER_SERVE_SERVICE_TIER` | `stock`, `lean` or `slim` | `stock` | What a simulator start gets that names no tier. While it is not set, the Mac's Slim Simulators setting decides, as before. |
| `android-service-tier` | `TETHER_SERVE_ANDROID_SERVICE_TIER` | `off`, `stock`, `lean` or `slim` | `off` | What an Android emulator's start gets that names no tier. With `off` emulators keep their apps, and a request for a tier is refused ([Service tiers of Android emulators](fleet-sessions.md#service-tiers-of-android-emulators)). |
| `slim-keep` | `TETHER_SERVE_SLIM_KEEP` | feature names as `--keep` takes them, or `none` | `none` | Stays on in every lean or slim start of a device that has the feature. |
| `slim-disable` | `TETHER_SERVE_SLIM_DISABLE` | service names from a fixed list, or `none` | `none` | Also left off in slim starts. A feature that is kept wins, and a service the device or Tether needs is refused by name. |
| `watching` | `TETHER_SERVE_WATCHING` | `on`, `off` | `on` | `off`: nobody can open a live view. Devices can still be held and used, and screenshots still work. |
| `simulator-window` | `TETHER_SERVE_SIMULATOR_WINDOW` | `on`, `off` | `off` | `on`: [Simulator's window](fleet-sessions.md#simulators-window) opens for a simulator Tether starts. The option is the flag `--simulator-window`; `TETHER_SERVE_SIMULATOR_WINDOW=off` turns a saved `on` off for one run. |
| `real-devices` | `TETHER_SERVE_REAL_DEVICES` | `on`, `off`, `auto` | `auto` | `auto` serves [real devices](fleet-macs.md#real-devices) until the Mac joins a hub. With `--fleet-agent-access`, `on` in the file does not count, and the start says so. |
| `device-sound` | `TETHER_SERVE_DEVICE_SOUND` | `on`, `off` | `off` | Whether a browser hears the device it shows. |
| `session-grace` | `TETHER_SERVE_SESSION_GRACE` | 10 seconds to 24 hours | `5m` | How long a device waits for its person. A hub's value wins. |
| `load-limit` | `TETHER_SERVE_LOAD_LIMIT` | 1 to 99, or `off` | `90` | [When a Mac is full](fleet-sessions.md#when-a-mac-is-full). A hub's value wins. |
| `agent-devices` | `TETHER_SERVE_AGENT_DEVICES` | 1 to 64, or `auto` | `auto` | How many devices agents may keep started. Wins over a hub's value. |
| `allow-display-sleep` | `TETHER_ALLOW_DISPLAY_SLEEP` | `on`, `off` | `off` | [Staying awake](fleet-macs.md#staying-awake). |
| `component-installs` | `TETHER_SERVE_COMPONENT_INSTALLS` | `off`, `administrators`, `bookings` | `off` | Who may have the hub install and remove [iOS runtimes and Android images](fleet-macs.md#from-the-hub) here; `bookings` includes administrators. With `tether hub serve --join` the option is `--mac-component-installs`. Does not count without a hub. |
| `accept-android-licenses` | `TETHER_SERVE_ACCEPT_ANDROID_LICENSES` | `on`, `off` | `off` | Lets Tether accept, in your name, the licenses such an Android image asks for. Counts only while `component-installs` is not `off`. |

#### Limits on what runs

These keys say how much runs on the Mac. [Limits of a Mac](fleet-sessions.md#limits-of-a-mac) says how
they work together.

| Key | Variable | Values | Default | What it does |
| --- | --- | --- | --- | --- |
| `ios-devices` | `TETHER_SERVE_IOS_DEVICES` | 1 to 64, or `off` | `off` | How many simulators may run, whoever started them. |
| `android-devices` | `TETHER_SERVE_ANDROID_DEVICES` | 1 to 64, or `off` | `off` | The same for Android emulators. |
| `running-devices` | `TETHER_SERVE_RUNNING_DEVICES` | 1 to 64, or `off` | `off` | The same for both together. |
| `device-weight` | `TETHER_SERVE_DEVICE_WEIGHT` | `ios=`, `slim=`, `android=`, each 0.25 to 16 in steps of 0.25 | `ios=1,slim=1,android=2` | What one device counts in `agent-devices`. `slim` is a simulator started `lean` or `slim`. |
| `device-memory` | `TETHER_SERVE_DEVICE_MEMORY` | `ios=`, `slim=`, `android=`, each a size from `0.25G` | `ios=1.5G,slim=1G,android=4G` | What one running device is counted with for `reserve-memory`: an estimate, not a measurement. |
| `reserve-memory` | `TETHER_SERVE_RESERVE_MEMORY` | a size such as `8G`, up to the Mac's memory, or `off` | `off` | Memory the devices leave free. No device starts when the estimate of all that run would exceed the rest. |
| `existing-simulators` | `TETHER_SERVE_EXISTING_SIMULATORS` | 1 to 256, or `off` | `off` | Tether creates no further simulator when the Mac has so many. |
| `existing-emulators` | `TETHER_SERVE_EXISTING_EMULATORS` | 1 to 256, or `off` | `off` | The same for Android emulators. |
| `starts-at-once` | `TETHER_SERVE_STARTS_AT_ONCE` | 1 to 4 | `1` | How many devices may start at the same time on a Mac that keeps one person per device. |
| `ios-start-timeout` | `TETHER_SERVE_IOS_START_TIMEOUT` | 30 seconds to 15 minutes, or `auto` | `auto` | How long a simulator's whole start may take. `auto` keeps a time for each stage. |
| `slim-start-timeout` | `TETHER_SERVE_SLIM_START_TIMEOUT` | the same | `auto` | The same for a `lean` or `slim` start. |
| `android-start-timeout` | `TETHER_SERVE_ANDROID_START_TIMEOUT` | the same | `auto` | The same for an Android emulator. |
| `create-timeout` | `TETHER_SERVE_CREATE_TIMEOUT` | 30 seconds to 15 minutes | `2m` | How long creating or copying a simulator may take. |

In `device-weight` and `device-memory` a kind that is left out keeps its default.

#### The picture a browser gets

These keys limit every live view of this Mac's devices, whoever watches: less for the Mac to encode and
for the network to carry. A browser that asks for less gets less, and a screen is never enlarged.

| Key | Variable | Values | Default | What it does |
| --- | --- | --- | --- | --- |
| `ios-fps` | `TETHER_IOS_FPS` | 1 to 60, or `auto` | `auto` | The most frames per second of an iPhone or iPad. `auto`: what the browser asks for. |
| `ios-max-size` | `TETHER_IOS_MAX_SIZE` | 160 to 16384, `off` or `auto` | `auto` | The longest side of an iPhone's or iPad's picture in pixels, rounded down to an even number. `auto`: `TETHER_MAX_SIZE` where it is set. `off`: no limit, even then. |
| `android-fps` | `TETHER_ANDROID_FPS` | 1 to 60, or `auto` | `auto` | The same as `ios-fps` for Android. `auto`: 30 through a hub, else what the browser asks for. |
| `android-max-size` | `TETHER_ANDROID_MAX_SIZE` | 160 to 16384, `off` or `auto` | `auto` | The same as `ios-max-size` for Android. |

```sh
tether serve config set android-max-size 1280
tether serve config set ios-fps 30
```

These variables are older than the file: a wrong value in one is ignored, as it always was, and the file
counts then. A wrong option or a wrong value in the file stops the start. The other variables of the
picture are in [Browsers and the stream](remote.md#browsers-and-the-stream).

#### Android tools

| Key | Variable | Values | Default | What it does |
| --- | --- | --- | --- | --- |
| `adb` | `TETHER_SERVE_ADB` | an absolute path, or `auto` | `auto` | The adb Tether uses for real Android devices. `auto`: the first that runs on this Mac, from the SDK, Homebrew or `PATH`. |
| `android-dns` | `TETHER_SERVE_ANDROID_DNS` | up to 4 IP addresses separated by commas, or `auto` | `auto` | The DNS servers of the emulators Tether starts. `auto`: what the emulator takes from the Mac. |
| `android-grpc-port` | `TETHER_SERVE_ANDROID_GRPC_PORT` | 1024 to 65535, or `auto` | `auto` | The first gRPC port of the emulators Tether starts. `auto`: [a free one](devices.md#managing-simulators-and-emulators). |

```sh
tether serve config set adb /opt/homebrew/bin/adb
tether serve config set android-dns 192.0.2.53,192.0.2.54
tether serve config set android-grpc-port 8554
```

- **A named adb is the only one.** When it is missing, is no program or is made for another processor,
  Tether says so as it starts and serves no real Android devices, instead of trying another. The rest of
  the Mac works. An adb server that already runs on the Mac is used as it is, whichever adb started it.
- **`android-grpc-port` begins a range.** The first emulator gets that port, the next one the port two
  higher and so on (8554, 8556, 8558, …), up to 30 above the first: 16 ports, one for each emulator
  that adb can list. A port that is taken is passed over, and when all are, a start is refused and says
  so. For a firewall rule, count one port for each emulator that may run at once
  ([`android-devices`](fleet-sessions.md#limits-of-a-mac)): 8554, 8556 and 8558 for three. Allow all 16 where other
  programs may take one of them. With `android-devices` at 1 only the first port is ever used, as long
  as nothing else has it.
- A disposable worker always chooses a free port for its emulator, and refuses the option.
- An emulator that already runs keeps the name servers and the port it was started with.

#### Time, disk and pressure

These keys say what the Mac does with devices nobody uses, when its disk fills and when it is short of
memory. The rules are in [Devices nobody uses](fleet-sessions.md#devices-nobody-uses),
[When the disk fills](fleet-sessions.md#when-the-disk-fills),
[When memory is short](fleet-sessions.md#when-memory-is-short) and
[A command that takes too long](fleet-sessions.md#a-command-that-takes-too-long).

| Key | Variable | Values | Default | What it does |
| --- | --- | --- | --- | --- |
| `idle-shutdown` | `TETHER_SERVE_IDLE_SHUTDOWN` | 1 minute to 24 hours, or `off` | `off` | Shuts down a virtual device that Tether started once nobody has held, shown or waited for it this long. |
| `idle-delete` | `TETHER_SERVE_IDLE_DELETE` | 10 minutes to 30 days, or `off` | `off` | Deletes a virtual device that Tether made on this Mac once it has been shut down and unused this long. With less than `free-disk` left, an hour is enough. |
| `free-disk` | `TETHER_SERVE_FREE_DISK` | `1G` to `500G` | `4G` | Disk space this Mac keeps free. Below it nothing new fills the disk: no new device, app install, recording, file copy or [command in an emulator](fleet-device-control.md#run-a-command-in-an-emulator). |
| `command-timeout` | `TETHER_SERVE_COMMAND_TIMEOUT` | 10 seconds to 30 minutes, or `off` | `off` | The longest one command on a device may take. A shorter limit of the command itself stays. |
| `pressure` | `TETHER_SERVE_PRESSURE` | `off`, `warn`, `critical` | `critical` | The macOS memory pressure at which a device start waits. |
| `warm-pressure` | `TETHER_SERVE_WARM_PRESSURE` | `off`, `warn`, `critical` | `critical` | The memory pressure at which a [warm worker](fleet-disposable-workers.md) starts no device ahead of a booking, and gives back one that nobody took. |
| `warm-free-memory` | `TETHER_SERVE_WARM_FREE_MEMORY` | 1 to 90 percent, or `off` | `off` | The share of memory that must be free before a warm worker starts a device ahead of a booking. |

A time is a number with `s`, `m`, `h` or `d`: `90s`, `5m`, `12h`, `30d`.

```sh
tether serve config list
tether serve config set offer 'Test iPhone,Test Pixel'
tether serve config set service-tiers stock,lean
tether serve config unset offer
tether serve config check
```

`list`, `get`, `set`, `unset`, `check` and `path` do what [the hub's](#the-settings-file) do, with the
same rules for the file: private (mode 0600), versioned, at most 64 KiB, and refused whole when a key
or value is not valid. A change counts from the next start. `set` and `unset` say so, and name the
command that restarts the Mac's [service](#services) when it is installed. For a Mac with a folder of
its own add `--state-dir <folder>`, the one `tether hub serve --join` calls `--mac-state-dir`.

- **The file is this Mac's own.** No tool an agent can call and no hub request reads or changes it.
- **Some things are never a key**: tokens, the hub's address, `--allow`, `--run-goal`,
  `--browser-network-capture`, `--browser-saved-passcodes` and `--browser-microphone`. They give others more power, so they are
  said at each start. `component-installs` is a key all the same: what it allows is a short fixed
  list of installations. An `off` at the start wins over the file.
- **A single-use worker reads only what protects the Mac**: `free-disk`, `pressure`, `warm-pressure` and
  `warm-free-memory`, since its device fills the same disk and memory, and `android-service-tier`, since
  its emulator's apps are nobody's. It takes them as options, as variables and from the file in its own
  state folder, and leaves every other key and variable alone: its command says all of what it offers. `--demo` without `--state-dir` does not read the file either.
- `Settings.json` in the same folder holds [the app's settings](standalone.md#settings-without-the-app)
  and is another file.

### What a Mac removes from the environment

The daemon unsets `TETHER_HUB_TOKEN`, `TETHER_HUB_API_TOKEN`, `TETHER_HUB_RUN_TOKEN` and
`TETHER_AUTH_TOKEN` once it has started, so no process it launches inherits them.

### Android on the Mac

The Mac reads `ANDROID_HOME` to find the Android SDK. A host whose SDK is missing or has no
emulator says so when it starts: see [Android on this Mac](fleet-troubleshooting.md#a-mac-does-not-appear-is-not-connected-is-full-or-is-on-a-different-version).

## Services

`tether service <verb> hub|mac|workers` runs the hub, a Mac or its workers as a service of the
logged-in user ([Start at login](fleet-operations.md#start-at-login)). `tether hub service` and
`tether-hub service` take the same verbs and options for the hub alone, and `tether-fleet service`
for the workers alone, on a machine that has no `tether`.

| Verb and option | What it does |
| --- | --- |
| `install <kind> [<options of the service>]` | Checks the options as `tether hub serve`, `tether serve` or `tether-fleet worker run <file>` would, writes the unit, starts it and waits up to 20 seconds for a real answer. Leaves nothing installed when the service does not come up. Run again, updates the unit and restarts the service. |
| `install … --force`, `remove … --force` | Replaces or removes a unit Tether wrote and someone edited since, keeping the edited file beside it as `<unit>.edited`. A unit Tether did not write is never replaced or removed. |
| `print <kind> [<options>]` | Shows the unit `install` would write and changes nothing. |
| `print hub --system [<options>]` | Shows a hardened systemd system unit for a Linux server, as a starting point. |
| `print workers --system <file>` | The same for the workers of a Linux machine, with `/dev/kvm` as the only device they may open. The file has to be in `/var/lib/tether-fleet`. |
| `status [<kind>] [--json]` | One line per installed service: `running`, `stopped`, `broken` (its program is gone), `not_loaded` (nobody logged in) or `not_installed`. Exits 0 only when every installed service runs. |
| `start`, `stop`, `restart <kind>` | Stop waits for the cleanup: 60 seconds for the hub, 2 minutes for a Mac or a hub with `--join`, 30 minutes for workers. |
| `logs <kind> [--lines <n>] [--follow]` | The last lines (50 by default), and with `--follow` what comes after. |
| `remove <kind> [--log]` | Stops the service, deletes its unit and lists what stays. `--log` deletes the log too. State is never deleted. |
| `--state-dir <folder>` | With `start`, `stop`, `restart`, `logs` and `remove`: which of two services of one kind, told apart by their state folder. |

`tether serve` and `tether hub serve` take `--log-file <absolute-path>`, which `install` sets on
macOS: the command writes everything it and its daemon print to that file, a time on each line,
keeping 10 MiB and one older file. On Linux the journal keeps the log instead.

| What | macOS | Linux |
| --- | --- | --- |
| Unit | `~/Library/LaunchAgents/dev.tether.Tether.service.<kind>.plist` | `~/.config/systemd/user/tether-<kind>.service` (`$XDG_CONFIG_HOME` when set) |
| Log | `~/Library/Logs/Tether/<kind>.log` | `journalctl --user -u tether-<kind>` |
| Restarted after a crash | after 10 seconds | after 10 seconds |
| Mode of the unit | `0600` | `0600` |

A Debug build uses `dev.tether.Tether.debug` and `tether-debug-<kind>`, and `Tether Debug` for the
log folder. A second service of the same kind with another state folder gets eight more characters
in its label, from that folder.

A service never runs as root: `install` refuses under `sudo`. `--http-port`, `--auth-token`,
`--url` and `--save-script` are refused, since they put a secret or a one-off file in the unit.

### Variables a service keeps

For a hub, `init --service`, `service install` and `service print` check the SMTP configuration
that the new unit would keep. Starting or restarting an installed service checks its saved
variables. Ordinary `init` checks the current environment. These checks validate local files and
settings without attempting delivery. Local service checks also verify the imported certificate
and tunnel settings when configured, without binding a listener or starting SSH.
When the HTTP and HTTPS listeners use the same address, choose different ports.
A tunnel needs room for its entire socket path, including its private folder under
the state directory.
`service print hub --system` describes another machine and skips these local checks.

Setup, `admin init`, `config check` and local service checks read the roster, sessions,
sign-in proxy settings, launch defaults, review hooks, device pools and database schema before
making changes. Restore `hub.json` and `sessions.json` as regular files. A dangling link
could otherwise make a restored hub appear to have no administrator.
The hub resolves `environment_from` variables when it starts. Check them separately
with `launch-defaults check` in the environment the service will use. Before upgrading
history, the hub also takes the roster lock and checks any initial administrator
against the current team. A missing launch variable, an unusable lock or an address
already on the team stops startup before the upgrade.

If the service requires `device-pools.json`, restore it before starting the hub.
The presence of `TETHER_HUB_REQUIRE_DEVICE_POOLS` matters even if it is empty.
A restart checks the installed unit. If an older installation omitted an empty
setting, reinstall the unit with the setting present.

The check accepts earlier hub schemas that can be upgraded. It stops on missing
columns and on names needed by a pending migration, including names used by
views, indexes or generated columns. Startup applies the pending migrations in
one transaction. If a migration fails, the schema stays at its previous version.
The roster is a separate file. A later disk error while saving it can leave an upgraded
database. Keep the original backup. Use a clean copy to roll back or if a restored
copy contains only part of a migration.

If the database has a nonempty write-ahead log, the check reads both files in a private
temporary directory. Allow enough free space there for the database and log. If the files
keep changing during the check, retry when the hub is idle or stopped.

For local service activation, give the HTTP listener a fixed port. An automatically
assigned port (`0`) works for foreground use, but the service manager needs the address
in advance to check that the hub started.

The unit gets only these variables, from the environment of the command that installs it. `PATH`
keeps its absolute folders and is left out when none is left. `install` names each other `TETHER_…`
variable it leaves out.

- For a Mac's service, the [network's own proxy](fleet-proxy.md#out-through-a-forward-proxy):
  `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY`, also in lowercase. One whose address holds a user name
  or password is left out and named.
- Locations: `PATH`, `LANG`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME`,
  `XDG_CACHE_HOME`, `ANDROID_HOME`, `ANDROID_SDK_ROOT`, `ANDROID_AVD_HOME`, `ANDROID_USER_HOME`,
  `ANDROID_EMULATOR_HOME`, `ANDROID_SDK_HOME`, `ANDROID_ADB_SERVER_PORT`, `JAVA_HOME`,
  `DEVELOPER_DIR`, `TETHER_DAEMON`, `TETHER_BUNDLE_ID`.
- The hub's settings in the tables above, except the secrets below.
- The Mac's settings: the variables of [its settings file](#a-macs-settings-file),
  `TETHER_SIM_DEVICE_SET`, `TETHER_SIMULATOR_NETWORK`,
  `TETHER_ALLOW_DISPLAY_SLEEP`, `TETHER_ANDROID_EMULATOR_TRANSPORT`, and the picture's
  `TETHER_MAX_SIZE`, `TETHER_IOS_MAX_SIZE`, `TETHER_ANDROID_MAX_SIZE`, `TETHER_MAX_SIZE_LAN`,
  `TETHER_IOS_FPS` and `TETHER_ANDROID_FPS`.
- The workers' `TETHER_ANDROID_AGENT_DEX` (see
  [An Android worker without a Mac](#an-android-worker-without-a-mac)).
- `TETHER_MCP_SOCKET` goes into the unit as `--socket`.

Secrets never go into a unit. `install` refuses while `TETHER_HUB_TOKEN` is set for a Mac (use
`--hub-token-file`), and while `TETHER_HUB_ADMIN_EMAIL`, `TETHER_HUB_ADMIN_PASSWORD`,
`TETHER_HUB_SMTP_PASSWORD` or `TETHER_HUB_SMTP_PASS` is set for the hub (create the administrator
first; name the SMTP password's file in `TETHER_HUB_SMTP_PASSWORD_FILE`). It leaves out
`TETHER_HUB_ADMIN_TOKEN`, `TETHER_HUB_API_TOKEN`, `TETHER_HUB_RUN_TOKEN` and `TETHER_AUTH_TOKEN`.
`TETHER_DEVICE`, `TETHER_FLEET_AGENT`, `TETHER_FLEET_BASELINE`, `TETHER_FLEET_BOOKING`,
`TETHER_FLEET_RUN`, `TETHER_FLEET_SESSION`, `TETHER_HUB_ADMIN_TOKEN_FILE`,
`TETHER_HUB_API_TOKEN_FILE` and `TETHER_HUB_URL` belong to the commands a person runs.

## A single-use simulator with an external launcher

For the [experimental iPhone worker](fleet-disposable-workers.md#experimental-single-use-iphone-worker),
run `tether-fleet worker serve` with `--x86sim <absolute executable path>`,
`--x86sim-model <iPhone model>` and optionally `--x86sim-os <version>` in place of
`--fleet-baseline`. Supply `--hub`, `--state-dir`, `--fleet-worker-pool` and `--idle`.
The same pressure, approval and lease limits below apply. This worker refuses
`--fleet-agent-adb` and `--fleet-agent-screen`.

## An Android worker without a Mac

A Linux machine with KVM serves Android emulators to agents through the hub with one program,
`tether-fleet`: no Tether app, no `tether` command and no Mac. The machine runs
[a supervisor](fleet-disposable-workers.md#workers-on-a-linux-machine) that starts one
`tether-fleet worker serve` per device. A machine without KVM can serve
[Android in a container](fleet-disposable-workers.md#android-in-a-container-without-kvm), which this
`doctor` does not look at; `worker check` does. `doctor android --serve` says whether the machine is ready:

```sh
tether-fleet doctor android --serve
tether-fleet doctor android --serve --json
```

It checks what a worker needs: the SDK with adb and the emulator, the system image a lease gets (the
newest for this processor, `google_apis` before the Play Store), hardware acceleration (`/dev/kvm`
present and openable by this user on Linux, the hypervisor on a Mac), free disk in your home folder
(it fails below 4 GiB, where no emulator starts, and warns below 8 GiB), 4 GiB of memory, and
whether the machine is itself virtual. On Linux it also names the libraries the emulator lacks: a
failure when the emulator without a window, which a worker starts, cannot run. In
[WSL](fleet-disposable-workers.md#a-windows-pc) it checks the distribution: WSL 2, systemd, and an SDK
that is not on a Windows drive. A worker needs no JDK and no command-line tools. With
`--json`, the lines about the machine have ids starting with `serve_`. It installs nothing and
starts nothing.

For containers, set `limits.container_disk_bytes` in the workers file to reserve free space
per Android data volume on the engine's disk. The default is 536870912 bytes (512 MiB).
Use a positive whole number of bytes that leaves room for the 4 GiB floor in a 64-bit
unsigned count. Two volumes at the default need 5 GiB free. This check governs new starts.
It does not limit what a running guest can write. See
[Isolation between sessions](fleet-security.md#isolation-between-sessions).

The supervisor passes this setting to the worker as `TETHER_FLEET_CONTAINER_DISK_BYTES`.
It ignores that variable in its own environment.

A worker takes these options. The supervisor gives it the first group and its host token, which it
reads from `TETHER_HUB_TOKEN` only:

| Option | Default | What it does |
| --- | --- | --- |
| `--hub <origin>` | required | The hub to join. |
| `--state-dir <path>` | required | The worker's own private folder. |
| `--fleet-worker-pool <path>` | required | The pool whose numbered slots limit how many workers run. |
| `--fleet-baseline <name@version>` | required | The pool's Android baseline to make the device from. One for iOS is refused. |
| `--fleet-worker-warm` | off | Start the device before joining the hub. Needs `--idle`. |
| `--idle <duration>` (or `--fleet-worker-idle`) | none | Give up a device nobody took in this time. |
| `--warm-pressure <off\|warn\|critical>` | critical | With `--fleet-worker-warm`: the memory pressure at which no device starts ahead and one that nobody took is given back. The workers file sets it with `limits.pressure`. |
| `--warm-free-memory <percent>` | off | With `--fleet-worker-warm`: the share of memory that must be free before a device starts ahead, 1 to 90. The workers file sets it with `limits.free_memory`. |
| `--allow <tools>` | none | What agents may do without being asked, such as `install_app,launch_app`, or `all`. Everything else is refused, because nobody is at this machine. What erases data, such as `clear_app_data`, is refused even when it is named here. The workers file sets it with `limits.approve`. |
| `--fleet-agent-adb` | off | Let the agent that holds the device use [adb on it](fleet-files-and-ports.md#adb-on-a-held-emulator): a shell runs any command there without being asked, and can show and record the screen. The device then [has no network](#what-a-leased-app-can-reach). The workers file sets it with `limits.offer`. |
| `--load-limit <percent>` | 90 | Give nobody the device above this processor or memory use, or `off`. The hub's own limit replaces it. |
| `--memory-limit <percent>` | off | The same for memory alone, whatever the hub says. |
| `--max-lease <duration>` | none | End a lease after this time even when its agent is busy. |
| `--fleet-agent-screen` | off | Lets the program that holds the device show its live screen and touch it, over [a WebSocket of the hub](fleet-api.md#the-messages-of-a-screen-socket). The workers file sets it with `limits.offer`. |
| `--json` | off | Write events as JSON lines, with the names a Mac's worker uses. |

Nobody is at this machine to answer, so a tool that asks first on a Mac is refused unless `--allow`
names it, with a sentence that says so. `all` does not cover what asks every time, and nothing
covers erasing a device.

**What this host does not offer.** The device is for agents: a browser cannot control it, because
hands-on control needs a Mac, though pictures of a lease and its
[watch link](fleet-runs.md) work, and with `--fleet-agent-adb`
[adb for the holder](fleet-files-and-ports.md#adb-on-a-held-emulator).
[Files and ports](fleet-files-and-ports.md) (and with ports the `forward` and `reverse` of that adb),
[commands in the emulator](fleet-device-control.md#run-a-command-in-an-emulator), videos of a flow,
folding, the on-screen keyboard switch and shutting the device down while it starts are refused or
missing from its capabilities, so `--capabilities` never picks this host for them. `traits.abi` names
the native code the device runs. On an x86-64 machine that is `x86_64`, and `arm64-v8a` too where the
image translates it; one that does not is marked `abi_x86_64`. A build with none of that code is
refused before it is installed. Most
[steps inside the held device](fleet-device-control.md#on-a-linux-worker) work.

A step or an install that `--allow` does not name is refused too, because nobody is there to ask.
The refusal names `limits.approve` of the workers file and ends the command with exit status 7.

One worker process holds one emulator for one lease. It keeps everything in its own folder (mode
0700): its own `ANDROID_AVD_HOME`, and its own adb server listening on a Unix socket in that folder,
so the machine's other adb servers and devices are neither seen nor disturbed and no other user
reaches it. The emulator is told to look for adb on port 1, where nothing listens, so it announces
itself to nobody's adb server. Before an emulator starts, the worker writes a marker for it; after a
crash it stops only processes whose boot, start time and command line match a marker, and deletes
only the virtual devices it made.
Each lease gets a new emulator, started without window, sound, saved state or usage reports, and
deleted when the process has ended. A worker on a shared machine reserves its ports through lock
files in `/tmp/tether-android-<uid>`, so two workers of one user never take the same ports. It
starts no emulator while less than 4 GiB of disk is free, while macOS reports critical memory
pressure, or on Linux while less memory is available than the emulator takes.

The emulator's console, adb and gRPC ports listen on the machine's loopback, so every other user of
the machine can connect to them. The console asks for the token in the worker's folder and gRPC for
the one in the emulator's announcement. The adb port of a `google_apis` or `default` image asks for
nothing: whoever reaches it has a root shell in that emulator. Serve from a machine whose other
users you trust. What a leased app reaches is another matter, below.

`TETHER_ANDROID_AGENT_DEX` points at Tether's on-device program (`TetherAndroidAgent.dex`) when it is
not beside the executable. Without it the UI tree comes from `uiautomator`, and the live screen is
JPEG only: the device's row lists `screen` and not `screen_h264`. On Linux, emulators draw in software
(`lavapipe`) unless a lease asks for the host's graphics. The emulator package brings Lavapipe
with it, so the machine needs no graphics packages. Emulator 36.4.9 made it the default for
software drawing, and the workers are checked with 37.3.10: update an older emulator. When an
emulator crashes, the kernel writes no core dump of it, which would hold gigabytes of the guest's
memory.

### What a leased app can reach

Inside an emulator `10.0.2.2` and `fec0::2` stand for the worker machine's loopback. There listen
the console, adb and gRPC ports of the machine's other emulators and whatever else you run. The
worker closes that way before it offers a device:

| | On a Mac | On Linux |
| --- | --- | --- |
| What closes it | The emulator's process runs in a sandbox (`sandbox-exec`) that refuses every connection to the Mac itself, and IPv6 to anywhere. | Firewall rules inside Android, set over adb and read back before the device is offered and every 30 seconds. |
| Whom it holds against | Everything in the guest, a root shell included. | Every app. Not a shell on the device: whoever has one can become root and remove the rules. |
| What stays open | Port 8081 (Metro) and port 53 (a name server), TCP and UDP. | Port 8081 (TCP) and port 53. |
| The Mac's or the machine's address on the local network | Closed as well. | Open: a service that listens on it is reachable, as from any other machine. |

On both, a rule in the guest also closes Android's own adb daemon, which would give an app a root
shell on its own device. The worker's own adb connection does not come that way and keeps working,
and so do [port rules](fleet-files-and-ports.md) where a host offers them. More rules keep the
guest's own loopback (`127.0.0.0/8` and `::1`) inside it: such an address neither arrives nor leaves
on any other interface.

- A Metro bundler on the worker machine's `localhost:8081` is `10.0.2.2:8081` inside. An app reaches
  a server on another port there only through the machine's address on the network, on Linux, or
  through a port rule.
- A device whose rules cannot be set or read back is not offered, and the emulator is stopped when
  it loses them for good. If Android's network daemon crashes, its rules are gone until the next
  look, at most 30 seconds.
- A device that does not say five times in a row whether it has its rules is stopped too, which
  takes between two and a half and five minutes. A machine that is only slow, for example while
  another emulator starts, answers in between and keeps its device.
- On Linux, setting the rules needs an image that gives root: `google_apis` or `default`. A Play
  Store image is offered there only with the device's network blocked. On a Mac it is offered as it
  is, since its adb daemon asks for a key.
- A lease with its network blocked reaches nothing at all, on both systems. A Linux worker with
  `--fleet-agent-adb` starts every emulator that way, because the shell adb gives could remove the
  rules inside Android.
- Restarting Android ends the emulator, and with it the lease.
- The machine's network and the internet stay reachable, as from the machine itself. On a Mac that
  is over IPv4 only, because the sandbox cannot tell every IPv6 way to write the Mac's own address
  from other addresses. An app that needs a server with nothing but IPv6 does not reach it.

Close the rest yourself:

- Keep nothing on ports 53 and 8081 of that loopback that a leased app must not reach.
- On Linux, run the workers as a user of their own, and let a firewall judge that user's
  connections: what a guest opens leaves the machine as its emulator's process. This `nftables`
  table keeps guests from what other users run on the loopback, also when one has removed the rules
  in Android. It has to leave the ports of the workers' own emulators open (consoles and adb on 5600
  to 5681, gRPC on 8600 to 8780), because the worker connects to them as the same user, so it does
  not separate the emulators from each other. The rules in Android do that:

```text
table inet tether_fleet {
  chain output {
    type filter hook output priority 0; policy accept;
    oifname != "lo" accept
    meta skuid != "tether-fleet" accept
    ct state established,related accept
    tcp dport { 5600-5681, 8600-8780 } accept
    ip daddr 127.0.0.53 meta l4proto { tcp, udp } th dport 53 accept
    reject
  }
}
```

  When the hub runs on the same machine and the workers reach it on the loopback, add its port to
  the line of `tcp dport` (`48640` unless you changed it). Without it, workers stay connected until
  the hub restarts and cannot come back.

- Where somebody holds a shell on the devices of a Linux machine and must not reach the next
  device, run one emulator on that machine, or one machine per tenant.
- To keep guests off your internal network too, put the machine in a network of its own. A rule by
  user has to leave the hub's address and the name server open.

#### From Android in a container

A worker whose baseline names [a container image](fleet-disposable-workers.md#android-in-a-container-without-kvm)
has other limits, because its Android shares the kernel of the machine and runs in a privileged
container. Root in it is root on the machine. So before it offers a device, the worker makes sure
that nothing in this Android becomes root, and offers none where that does not hold:

- The image's `su` is covered, and Android starts with `ro.debuggable=0`, so its adb daemon refuses
  `adb root`.
- The daemon accepts the key of this worker alone, and the dialog in which somebody could accept
  another key is turned off.
- No port is published. The worker reaches the daemon through the engine, and the port it opens on
  the machine's loopback for its own adb server asks for that key.
- Android cannot change the settings, the clock or the modules of the machine's kernel, nor see its
  keyboards, sound cards, graphics cards and USB devices.

What is left open: an app can write lines to the machine's kernel log, and it can open the device
files that every account of a Linux machine can, such as `/dev/fuse` and `/dev/net/tun`.

These are the limits of Android itself. A fault in Android or in the machine's kernel that gives an
app root gives it the machine.

What an app reaches from there:

| | From a container |
| --- | --- |
| The machine's loopback (`localhost`) | Closed: the container has a loopback of its own. A Metro bundler on the machine has to listen on all its addresses. |
| Another leased device | Closed: each container has a network of its own. |
| The machine's addresses, and services that listen on all of them, such as SSH | Open. |
| The local network and the internet | Open, as from the machine itself. |
| The address where a cloud keeps a machine's credentials (`169.254.169.254`) | Open. |

On a rented machine, turn off or restrict its metadata service and give the machine no role that
matters. To close more, add rules to Docker's `DOCKER-USER` chain, which covers what containers send
to other machines, and to the machine's `INPUT` chain, which covers the machine itself.

## `tether lend`

[Lend and borrow devices](fleet-lend-and-borrow.md) is the guide. `lend` alone sets up or changes the
lending, `status`, `stop` and `remove` take no other options than `--json` and, for `remove`, `--yes`.

| Option or variable | Default | What it does |
| --- | --- | --- |
| `--devices <n>` | what the Mac carries | How many devices at once, 1 to 16. The Mac's own number is its memory less 6 GB, divided by 3 GB for a simulator and 4 GB for an emulator, and at most one simulator for every two processor cores and one emulator for every four. |
| `--allow-installs` | off | Lets borrowers install apps. |
| `--hub <origin>` | a hub on this Mac | Lends to a hub elsewhere. Needs `--hub-token-file`. |
| `--hub-token-file <path>` | none | A private file (`chmod 600`) with a Mac's token of that hub on each line, one for each device. |
| `--port <port>` | `48640` | The loopback port of a hub that is made. A hub that exists keeps its own. |
| `--state-dir <path>`, `TETHER_HUB_STATE_DIR` | as for `tether hub` | The state folder of this Mac's hub. |
| `--foreground` | off | Runs the hub and the workers in this terminal until Control-C. |
| `--yes` | off | Does not ask. Without a terminal it is needed. |
| `--json` | off | Prints one object. It never asks, so changing something needs `--yes` too. |

A hub that `tether lend` makes keeps an unused device for 15 minutes (`lease-idle`) instead of 5.

What it makes for itself is in `$XDG_STATE_HOME/tether-lend` (`~/.local/state/tether-lend` without
the variable), a folder only you can read: `lend.json` (what `remove` may delete), `workers.json` (a
[workers file](#the-workers-file)), `tokens` (a Mac's token for each device), and `pool` and `state`
(the devices and the workers' own state). Change it with `tether lend`, not by hand.

The exit status is 0 when it is done, when you answer no and when nothing was left to do; 1 when it
failed, and for `status` when the devices should be lent and are not; 2 for a wrong option and when
`--yes` is missing where nobody can answer.

## The `tether-fleet` command and its MCP server

| Option or variable | Default | What it does |
| --- | --- | --- |
| `--hub <origin>` | none | The hub to talk to. It overrides `TETHER_HUB_URL` and the saved origin. HTTPS only, except for a loopback address. |
| `TETHER_HUB_URL` | none | The hub's origin, when `--hub` is not given. |
| `tether-fleet login <origin>` | none | Checks `TETHER_HUB_API_TOKEN` against the hub and saves only the origin, in `$XDG_CONFIG_HOME/tether/fleet-origin` (`~/.config/tether/fleet-origin` without it). The file must be yours alone. `logout` forgets it without revoking any token. |
| `tether-fleet login <origin> --browser` | none | Gets a token by [agreeing on the hub's page](fleet-cli.md#sign-in-through-the-browser). `--token-file <path>` says where it is written, or `--print` prints it once; `--name <text>` is what the page and the token call it. |
| `TETHER_HUB_API_TOKEN` | none | The API token the command uses. Read once, then removed from the command's environment. Never accepted as an argument. |
| `--token-file <path>` | none | A private file (`chmod 600`, yours alone) that holds the API token and nothing else. It wins over both variables. |
| `TETHER_HUB_API_TOKEN_FILE` | none | The same file, when neither `--token-file` nor `TETHER_HUB_API_TOKEN` is set. |
| `$XDG_CONFIG_HOME/tether/fleet-token` | none | A device control token and the one hub it is for, saved by [`tether lend`](#tether-lend) in a file only you can read (`~/.config/tether/fleet-token` without the variable). Used for exactly that hub when none of the three above gives a token. `tether lend remove` deletes it. |
| `TETHER_HUB_RUN_TOKEN` | none | A separate Build write token with which `flow run` records its results. Without it a run is not recorded. |
| `TETHER_HUB_ADMIN_TOKEN`, `TETHER_HUB_ADMIN_TOKEN_FILE` | none | The [administrator token](fleet-hub.md#from-another-computer) of `tether-fleet admin`, or the private file (`chmod 600`, yours alone) that holds it. No other command uses them. |
| `TETHER_FLEET_HEADERS_FILE` | none | A private JSON file (`chmod 600`) of at most 8 headers an access proxy in front of the hub asks for, sent with every request and WebSocket to the hub. See [Service headers](fleet-proxy.md#service-headers-for-macs-and-programs). |
| `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` | none | The network's own HTTP proxy, through which the hub is reached, and what to reach without it. See [Out through a forward proxy](fleet-proxy.md#out-through-a-forward-proxy). |
| `TETHER_FLEET_SESSION` | set by `tether-fleet run` | The ID of the held device session, given to the test command that `run` starts. |
| `--run <id>`, `TETHER_FLEET_RUN` | [from CI](fleet-cli.md#group-a-jobs-bookings), else none | The run that `bookings create`, `device connect` and the MCP server put their bookings into, so that `bookings close-run` ends them together. An ID from `bookings new-id`. `--run` wins over the variable, and the variable over CI. `--no-run` books without one. |
| `--agent-label <text>`, `TETHER_FLEET_AGENT` | the MCP client's name, else none | Which agent or script this is, 1 to 80 printable characters. The hub shows it to you and to administrators beside the booking or hold. It grants nothing. |
| `--baseline <name[@version]>`, `TETHER_FLEET_BASELINE` | none | The [baseline](fleet-disposable-workers.md#save-a-versioned-baseline) a disposable device starts from, for `bookings create`, `device connect`, `devices list` and `explain`, `run` and `flow run`. A name means the newest version offered. The variable applies when the option is left out, and to `connect_device` of the MCP server, which reads it when it starts. It is never used with `--physical`, with `--create` or for a device you name with `--session` or `--device`. A command that uses it says so once on standard error. |
| `--json` | off | Prints machine-readable output. |

[`tether-fleet setup agent`](fleet-agents.md#3-connect-an-agent) takes `--hub`, `--token-file`,
`--json`, the switches of `mcp` and these. It reads `TETHER_HUB_API_TOKEN`,
`TETHER_HUB_API_TOKEN_FILE` and `TETHER_FLEET_HEADERS_FILE` only to name them in the entry, never
their values.

| Option or variable | Default | What it does |
| --- | --- | --- |
| `--scope user\|project` | `user` | Your account's configuration, or that of the project in the current folder. |
| `--write` | off | Makes the change that is shown. |
| `--remove` | off | Takes the entry and the skill out again. |
| `--home <folder>` | `HOME` | Another folder in place of your home folder, to try the command out. `CODEX_HOME`, `COPILOT_HOME` and `CLAUDE_CONFIG_DIR` are not read then. |
| `CODEX_HOME` | `~/.codex` | Where Codex keeps your configuration. |
| `COPILOT_HOME` | `~/.copilot` | Where VS Code's agent keeps your configuration and skills. |
| `CLAUDE_CONFIG_DIR` | none | When set, the entry for your Claude Code account is printed and not written. |

When the hub refuses a token that came from a file, the command reads the file again once and
repeats the refused request with the new token. So a long MCP server or a device hold goes on after
the file is replaced. A build upload is not repeated.

The external test runner (`tether-fleet run` and `flow run` over an external command) removes `TETHER_AUTH_TOKEN`, `TETHER_HUB_API_TOKEN`, `TETHER_HUB_API_TOKEN_FILE`,
`TETHER_HUB_RUN_TOKEN`, `TETHER_HUB_ADMIN_TOKEN`, `TETHER_HUB_ADMIN_TOKEN_FILE`, `TETHER_HUB_TOKEN`, `TETHER_DEVICE`, `ANDROID_SERIAL` and the ADB variables from
the environment of the test command it starts.

### Tokens

| Kind | May | Variable |
| --- | --- | --- |
| Read-only | Read what the hub shows. | `TETHER_HUB_API_TOKEN` |
| Build write | Upload builds and record runs. | `TETHER_HUB_RUN_TOKEN` to record runs |
| Device control | Control devices and run flows. | `TETHER_HUB_API_TOKEN` |
| Mac | Join a Mac to the hub. The hub does not accept it as an API token. | `TETHER_HUB_TOKEN` |
| Administrator | [Run the hub from another computer](fleet-hub.md#from-another-computer). The hub does not accept it as an API token. | `TETHER_HUB_ADMIN_TOKEN` |

API tokens start with `thub_api_`, Mac tokens with `thub_host_` and administrator tokens with
`thub_admin_`. An API token lasts 1 to 365
days, or does not expire. See [Connect agents and CI](fleet-agents.md#2-create-a-token).

### The MCP server

`tether-fleet mcp [origin]` serves on stdio and is read-only unless you switch more on.

| Switch | What it adds |
| --- | --- |
| `--allow-devices` | Controlling devices. |
| `--physical` | Only the enrolled lab phones the token's pool names, instead of virtual devices ([Lab phones](fleet-lab-phones.md)). |
| `--allow-installs` | Installing builds. |
| `--allow-private-downloads` | Letting a [download by URL](fleet-files-and-ports.md#a-file-or-a-build-from-a-web-address) reach this computer and private networks. |
| `--allow-clear-state` | Clearing an app's data. |
| `--allow-files <folder>` | Keeping [files on the held device's Mac](fleet-files-and-ports.md), with local paths inside this folder only. |
| `--allow-ports` | Connecting `localhost` ports of the held device with this machine ([Files and ports](fleet-files-and-ports.md#the-device_ports-tool)). |
| `--allow-hosts <host[:port],…>` | With `--allow-ports`, the hosts beyond this machine that such a port may lead to ([Reach a private host](fleet-files-and-ports.md#reach-a-private-host-from-the-app)). |
| `--allow-egress` | With `--allow-ports`, leading the web traffic of a held Android emulator that is deleted with its hold through this machine, to the hosts of `--allow-hosts`, or without that list to every host this machine reaches ([what goes through](fleet-files-and-ports.md#lead-an-emulators-web-traffic-through-your-machine)). |
| `--allow-adb` | An adb server on this machine for a held single-use Android emulator ([adb on a held emulator](fleet-files-and-ports.md#adb-on-a-held-emulator)). `adb forward` and `adb reverse` need `--allow-ports` as well. |
| `--allow-device-changes` | Reading and changing the held device's apps, permissions and settings, and sending it notifications ([Work inside the held device](fleet-device-control.md#work-inside-the-held-device)). |
| `--allow-logs` | Reading the held device's logs and crash reports. |
| `--allow-guest-commands` | [Running commands](fleet-device-control.md#run-a-command-in-an-emulator) in the shell of a held Android emulator that is deleted with its hold. |
| `--allow-save-baseline` | [Saving the held disposable device](fleet-disposable-workers.md#save-the-device-you-hold) for later bookings of its pool, which ends the hold. |
| `--share-live` | Sharing the live view with the run's viewers. |
| `--live-grid` | With Fleet MCP `--share-live`, showing the unredacted screen and redacted steps in Sessions to every signed-in teammate. Off by default. |
| `--share-verified-flows` | Showing watchers of the live view the names and verified YAML of flows (selectors, app IDs and non-secret input). Needs `--share-live` and `--allow-clear-state`. |
| `--allow-flow-files` | Reading flow files from disk. |
| `--allow-save-flows` | Saving flows. |
| `--allow-recordings` | Recording video. |
| `--allow-screenshots` | Sharing up to four images of failed flows per run with the hub; with `--allow-devices`, also taking screenshots. |

Each switch but `--allow-screenshots` needs `--allow-devices`.

### `flow run`

| Option | Default | What it does |
| --- | --- | --- |
| `--hub`, `--session`, `--build` | none | The hub, an existing session, the build to install. |
| `--no-install` | off | Skips installing the build. |
| `--no-record` | off | Does not record the run on the hub. |
| `--retention none` | off | Uses only devices that are deleted afterwards, and [keeps nothing of them](fleet-disposable-workers.md#book-a-device-that-leaves-nothing-behind): no run record and no `--share-…` option. Needs `--hub`. |
| `--parallel <n>` | 1 | How many devices run at once: 1 to 16. |
| `--queue-seconds <n>` | see [Flow runs](fleet-runs.md) | How long to wait in a device's queue: 1 to 3600, and at most the hub's `queue-wait-max`. Needs `--parallel`, and must fit within `--admission-timeout`. |
| `--admission-timeout <seconds>` | 600 | How long to wait for a Mac to take the session; 0 tries once; at most 86400. |
| `--retries <n>` | 0 | Retries of a failed flow: 0 to 3. |
| `--reset <what>` | `app` | `device` runs each file on [a new disposable device](flows.md#a-new-device-for-each-flow); `app` keeps the device, and a file's `clear_state` resets its app. |
| `--within <seconds>` | 10 | How long a step waits; at most 600. |
| `--launch-defaults <file>` | `launch-defaults.yaml` beside each flow, if there is one | Launch arguments and environment added to each launch of an app, by app ID, under the flow's own. `environment_from` names variables of the runner whose values stay out of the file and every report. See [Launch defaults](flows.md#launch-defaults-for-a-set-of-flows). |
| `--share-selectors`, `--share-screenshots`, `--share-video`, `--share-live` | off | What the recorded run shares. `--share-video` needs `TETHER_HUB_RUN_TOKEN`. |

See [Flow runs](fleet-runs.md) and [The `tether-fleet` command](fleet-cli.md).

### `flow import --finish-with`

| Option | Default | What it does |
| --- | --- | --- |
| `--finish-with <agent>` | none | Who writes the missing steps: `claude-code`, `codex`, `antigravity` or the absolute path of a program. Needs `--hub` and `--build`, and takes the device options of `flow run` except `--session`, `--platform` and `--no-install`. |
| `--minutes <n>` | 20 | How long the agent may work on one test: 1 to 60. |
| `--limit <n>` | all | How many tests the agent is given: 1 to 500. |
| `--accept-dropped` | off | Replays and saves flows whose dropped assertions you have read. |
| `--yes` | off | Answers the question before the start. Needed without a terminal. |

See [Finish an import with your own agent](flows.md#finish-an-import-with-your-own-agent).

### `device`

`tether-fleet device connect NAME` holds one device in a background process; later `device`
commands act on it. See [Hold a device from the shell](fleet-cli.md#hold-a-device-from-the-shell).

| Option or variable | Default | What it does |
| --- | --- | --- |
| `TETHER_FLEET_DEVICE` | none | The device session a `device` command acts on when `--name` is not given. Without either, the only session on the machine. |
| `TETHER_FLEET_BOOKING` | written by `device env` | The booking that holds the device, for your own scripts. No command reads it. |
| `ADB_SERVER_SOCKET`, `ANDROID_ADB_SERVER_PORT`, `ANDROID_SERIAL` | written by `device adb`, and by `device env` while that is open | Lead your own `adb`, Gradle, Maestro or Appium to [the held emulator](fleet-files-and-ports.md#adb-on-a-held-emulator). |
| `--shell <sh\|fish\|powershell\|json>` | `sh` | How `device env` writes the variables. |
| `--name <name>`, `-n` | see above | The device session to act on: 1 to 40 letters, digits, `.`, `_` or `-`. |
| `--lease-seconds <n>` | the hub's `lease-default` | Connection time from the attachment: 1 to 43200, up to the hub's `lease-max`. Where the hub has no default, 600 or the hub's longest booking if that is shorter. With `--physical`, the longest hold the hub lists for the phone. |
| `--max-lease-seconds <n>` | the lease; the hub's longest booking with `--keep` | The total that renewals may reach: 1 to 43200, up to the hub's `lease-max`. |
| `--keep` | off | Renews when half a lease is left, up to `--max-lease-seconds`. The Mac still ends a hold after 5 minutes without an action, or after the hub's `lease-idle`. |
| `--wait <seconds>` | the hub's `queue-wait`, else 0 | How long to queue for a busy device: 0 to 3600, and at most the hub's `queue-wait-max`. |
| `--idle <seconds>` | none | Disconnects after this long without a command, not counting time while an action runs: 1 to 86400. The Mac ends a hold after the hub's `lease-idle` (300 seconds unless changed) anyway. |
| `--physical` | off | Holds an enrolled [lab phone](fleet-lab-phones.md) that a device pool names for the token, claimed without a booking, and never a virtual device. |
| `--bind-pid <pid>` | none | Disconnects when this process exits. Its start time is checked, so a reused number does not count. |
| `--allow-screenshots`, `--allow-installs`, `--allow-clear-state`, `--allow-recordings`, `--share-live`, `--live-grid`, `--share-verified-flows`, `--allow-private-downloads` | off | What the session may do, as for the MCP server. Fixed when connecting. |
| `--install-url <url>`, `--sha256 <digest>` | none | With `connect` and `--allow-installs`: [download an `.apk`](fleet-files-and-ports.md#a-file-or-a-build-from-a-web-address), hold an emulator and install it. |
| `--allow-files <folder>`, `--allow-ports` | off | [Files and ports](fleet-cli.md#files-and-ports-from-the-shell) of the held device. Not with `--physical`. Fixed when connecting. |
| `--allow-hosts <host[:port],…>` | none | With `--allow-ports`, the hosts `device reverse` may lead to beyond this machine: at most 64, a leading `*.` as the only wildcard ([Reach a private host](fleet-files-and-ports.md#reach-a-private-host-from-the-app)). Not with `--physical`. Fixed when connecting. |
| `--allow-egress` | off | With `--allow-ports`, allows `device egress on`, which leads [an emulator's web traffic](fleet-files-and-ports.md#lead-an-emulators-web-traffic-through-your-machine) through this machine. Not with `--physical`. Fixed when connecting. |
| `--allow-adb` | off | `device adb`, an adb server on this machine for [a held single-use Android emulator](fleet-files-and-ports.md#adb-on-a-held-emulator). `adb forward` and `adb reverse` need `--allow-ports` as well. Not with `--physical`. Fixed when connecting. |
| `--allow-device-changes`, `--allow-logs`, `--allow-guest-commands` | off | [Work inside the held device](fleet-device-control.md#work-inside-the-held-device). Not with `--physical`. Fixed when connecting. |
| `--allow-save-baseline` | off | `device save-baseline`, which [saves the held disposable device](fleet-disposable-workers.md#save-the-device-you-hold). The Mac's workers file and the hub's pool must allow it too. Not with `--physical`. Fixed when connecting. |
| `$XDG_STATE_HOME/tether/fleet-devices` | `~/.local/state/tether/fleet-devices` | The private folder (mode 700) that holds each session's record, lock, log and socket. Sessions that ended more than a day ago are removed when you connect. |

### The `doctor` command

`tether-fleet doctor [ios|android|hub|net-filter|worker]` checks the host without starting devices,
and `tether-fleet doctor workers <file>` compares a worker pool with
[its records](fleet-cli.md#compare-a-worker-pool-with-its-records).
`doctor hub --hub <origin>` asks `/healthz` over HTTPS within 8 seconds and follows no
redirect. It sends no token, only the
[service headers](fleet-proxy.md#service-headers-for-macs-and-programs) in the file
`TETHER_FLEET_HEADERS_FILE` names, if any, so that it can pass an access proxy. A warning leaves
the exit status 0; a failure makes it 1. See
[Check a host locally](fleet-cli.md#check-a-host-locally).

`tether-fleet doctor service [--json]` checks the services of this user and the files around them.
`tether-fleet doctor --fix [service|permissions|socket|program] [--yes]` offers its repairs, one
question each; `--yes` makes them without asking. See
[Check and repair the services](fleet-cli.md#check-and-repair-the-services).

### The workers file

`tether-fleet worker check|setup|run|status|forget|recover|empty <file>` reads one JSON file that
must be a regular file owned by you, `chmod 600`, at most 64 KiB, with no field the command does
not know. Folders are absolute paths without `.` or `..`, and `pool`, `state` and `tokens` are
separate. See [One supervisor for a Mac's workers](fleet-disposable-workers.md#one-supervisor-for-a-macs-workers).

| Field | Default | What it does |
| --- | --- | --- |
| `version` | required | `1`. |
| `hub` | required | The hub's origin: `https://`, or `http://` on this Mac. |
| `pool` | required | The private worker pool. `worker setup` creates it. |
| `state` | required | The supervisor's private folder: status, learned counts and kinds, and per slot its record, logs and the worker's state folder. Short enough that `state/slots/16/s` fits in 103 bytes. |
| `tokens` | required | A private folder with one host token per slot, in files `1` to `total`, each `chmod 600`. |
| `daemon` | `tether` next to `tether-fleet`; on Linux `tether-fleet` itself | The program that runs each worker. A `tether-fleet` here serves Android without `tether`. |
| `limits.total` | 3 | Devices at once on this Mac, 1 to 16. Also the number of slots. |
| `limits.ios`, `limits.android` | 3, 2 | Devices at once per platform, 0 to 16 (not both 0). |
| `limits.boots` | 1 | Devices provisioning or booting at once, 1 to 16. `setup` writes it as the pool's boot limit when the pool has none; `check` warns when the pool's limit differs. |
| `limits.reserve_gb` | 6 | Memory kept for macOS and everything else, 0 to 1024. |
| `limits.ios_gb`, `limits.android_gb` | 3, 4 | Estimated memory of one device, 0.5 to 256. An estimate, not a reservation. |
| `limits.free_disk_gb` | 30 | Free disk space below which nothing starts, 4 or more. |
| `limits.pressure` | `warn` for the supervisor | The memory pressure at which the supervisor starts nothing ahead and gives unused started devices back: `off`, `warn` or `critical`. Its workers get it as `--warm-pressure`; when the file does not say it, each worker keeps its own `critical`. |
| `limits.free_memory` | none | The share of memory in percent that must be free before anything starts ahead, 1 to 90. Devices that are ready stay. Its workers get it as `--warm-free-memory`. |
| `limits.on_demand` | 0 | Slots kept for unstarted devices of either platform. |
| `limits.on_demand_ios`, `limits.on_demand_android` | 0 | Slots kept for unstarted devices of that platform, up to `ios` or `android`. With `on_demand`, fewer than `total` together. `setup` marks the slots it creates last; `check` says when existing slots do not match. |
| `limits.learn_after` | 3 | Leases a `"learn"` baseline needs in 30 days before it keeps any started, 1 to 100. |
| `limits.resume_after` | `60s` | How long memory and disk readings must be normal before anything starts again, `0s` to `1h`. |
| `limits.stalled_after`, `limits.stalled_factor` | `2m`, 3 | A phase is marked stalled at this many times its usual length (1 to 20), and no sooner than this, `10s` to `1h`. |
| `limits.idle` | `15m` | How long an unused started device waits before it retires, 10 seconds to 24 hours. |
| `limits.fill_delay` | `10s` | Time between two starts, up to 1 hour. |
| `limits.drain_grace` | `10m` | How long a held device keeps its lease during a drain, up to 24 hours. |
| `limits.baseline_max_age` | none | Age at which a saved device counts as stale (`too_old`), in days or hours such as `30d` or `12h`, up to `3650d`. A warning only. |
| `limits.approve` | none | Tools agents may use without approval on the Mac, as for `tether serve --allow`. |
| `limits.offer` | none | What agents may use of the device they hold: `"files"`, `"ports"`, `"screen"` and `"adb"`, as [their options](#a-mac-that-joins-the-hub) on `tether serve`. `"adb"` goes to Android workers alone. Where the workers are `tether-fleet worker serve`, only `"screen"` and `"adb"`. |
| `save` | none | The names under which somebody who holds a device of this pool may [save it](fleet-disposable-workers.md#save-the-device-you-hold): up to 32, each a baseline's name without a version (`"shop"`) or the beginning of one (`"qa-*"`). Needs a Mac. |
| `remote_remove` | `false` | Whether an administrator of the hub may have [a version removed](fleet-disposable-workers.md#remove-a-version-from-another-computer) that nothing here uses. |
| `hub_updates` | `false` | Whether an administrator of the hub may have [this machine's Tether updated](fleet-operations.md#machines-that-only-run-workers) to a version they name, with every service of the installation the supervisor runs from. Needs a workers service on a Mac or a [Linux installation](fleet-operations.md#linux-worker-updates) with the default worker program. |
| `targets[].baseline` | required, or the next row | A saved baseline, `name@version`, best with `#digest`. Each baseline once; 1 to 16 targets. |
| `targets[].platform`, `targets[].model`, `targets[].os` | none | In place of `baseline`, all three together: `ios` or `android`, a device model or profile, and an OS version or API level. The recipe is made from what is installed. |
| `targets[].create` | none | In place of a baseline: `platform` (`ios`, `android`, or `any` for [either](fleet-disposable-workers.md#slots-for-either-platform)), `models` and `os`, each a list of 1 to 32 patterns, for devices that are [made on demand](fleet-disposable-workers.md#slots-that-make-a-device-on-demand). With `any`, `limits.ios` and `limits.android` are at least 1 and together no less than `limits.total`. Each set of rules once. Needs a Mac. |
| `targets[].learn_kinds` | none | Alone in one target, beside at least one other: `["ios"]`, `["android"]` or both. Keeps a started device of each [kind that bookings asked for often](fleet-disposable-workers.md#kinds-learned-from-bookings) and nobody offered. `ios` needs a Mac. |
| `targets[].sandbox` | `false` | For simulators: `true`, or `{"ports": [8081, "3000-3010"]}`, runs them [in a sandbox](fleet-disposable-workers.md#simulators-in-a-sandbox) whose apps reach only these ports of the Mac's `localhost`. At most 32 ports and ranges from 1024 on, 1024 ports together. Not for Android or with `learn_kinds`. |
| `targets[].slots` | required with `create` | How many workers wait for such a booking or serve one: 1 to 16. |
| `targets[].ready` | required, not with `create` | Unused devices of this baseline to keep, 1 to 16; held devices do not count once every target has `ready` devices. |
| `targets[].started` | 0 | How many free devices to boot ahead: a number up to `ready`, or `"learn"` (which counts held devices too). |
| `targets[].most` | none | With `"learn"`: the most to boot ahead, 1 to `ready`. |

Durations are a number followed by `s`, `m` or `h`. The supervisor's own fixed limits: replacement
after a failure waits 10 seconds, doubling up to 10 minutes, and stops after 3 failures in a row;
learned leases are kept 30 days, at most 10,000; a kind is learned after 3 bookings within a day and
kept until nobody used it for 7 days;
a slot's event log and error log are each emptied past 10 MiB and one previous of each is kept; a
worker log line over 64 KiB is counted and skipped; a worker that has not stopped 5 minutes after a
drain asked it is left running, and a retirement is left to finish after `drain_grace` plus 5
minutes; `status.json` is rewritten at least every 10 seconds; `empty --apply` waits up to 10
minutes for workers to retire, and a supervisor takes its request only within 30 seconds of when
it was written; each `simctl` call in recovery may take a minute; a slot record is at most 64 KiB.

`worker run` exits with 0 after a drain in which every worker retired and 13 when a worker is still
running or a slot was parked. `worker empty` exits with 0 when every slot it touched is clean and 1
otherwise. `worker check` exits with 1 when it finds a problem. Every `worker` command exits with 2,
with a sentence that says why, when it refuses to start or stops before it changes anything.
`worker status --json` gives each slot's `hub` link (`connecting`, `connected`,
`reconnecting`, `refused`, `failed` or null before the worker says) and `bookable`, and each
target's `bookable` count. `kinds` lists the learned kinds and why each is there.

`tether-fleet baseline create` takes, for an Android recipe only, `--cores` (1 to 16, at most this
machine's cores), `--memory-mb` (512 to 65536, at most half its memory) and `--gpu` (`auto`,
`host` or `swiftshader_indirect`). See
[Save a versioned baseline](fleet-disposable-workers.md#save-a-versioned-baseline). The worker
passes them to `tether-daemon` as `--fleet-emulator-hardware cores=<n>,memory=<MB>,gpu=<mode>`.

A [saved device](fleet-disposable-workers.md#save-a-device-you-set-up) keeps the hardware of the recipe
it was prepared from. The limits of saving and copying are fixed: a device is quiet below 0.3 of one
processor core for 20 seconds, and the wait ends after five minutes; a saved device holds at
most 500,000 files and folders; and a Mac tells the hub about at most 64 baselines of a pool.

## Fixed limits

None of these can be changed. (Limits an operator can change are in the hub table above.)

| Limit | Value |
| --- | --- |
| Connections the hub holds at once | 4096 |
| Time a client has to send its request headers | 20 seconds |
| Time a Mac has to answer a request passed on to it, and to send `config.json` | 30 seconds |
| Time a launch waits for an app to draw: by default, and at most when the launch asks | 30 seconds; 120 seconds |
| Time a Mac waits for the person to answer a link to open | 170 seconds |
| Size of an API request body; of a request about components | 4 KiB; 64 KiB |
| Size of a request below `/api/v1/admin/`; holds one release ends; releases the hub remembers, and for how long | 64 KiB; 500; 32, 10 minutes |
| Time the hub waits for a Mac to confirm the end of a hold an administrator released | 1 minute |
| Installations and removals the hub remembers; lists | 32; 8 |
| Time a Mac has to take an installation; to answer a list | 60 seconds; 150 seconds |
| Size of a Mac's `config.json` | 64 KiB |
| Heartbeat of a Mac's control channel; silence after which it counts as lost | 15 seconds; 45 seconds. See [the two graces](#a-lost-connection-and-the-two-graces) |
| Time a new Mac has to say hello; time for a write | 10 seconds; 5 seconds |
| Size of one control message | 1 MiB |
| Circuits waiting to be joined by a Mac | 32 |
| Time to pair a circuit; time to end one | 20 seconds; 20 seconds |
| Uploads at once; per person; wait for a place | 8; 4; 5 seconds |
| Duration of an upload; slowest rate it may fall to | 20 minutes; 32 KiB/s over each minute (less for a small file, never under 4 KiB/s) |
| Build downloads at once; per person | 8; 4 |
| Recordings are kept | 72 hours |
| Watch feeds; per person | 32; 12 |
| Watchers of one live view; per person | 4; 2 |
| Inspections at once across the hub, counted once the Mac says the device is ready | 8 |
| Inspections at once per Mac, counted from when the hub asks the Mac, including devices kept while the Mac lets them go; per Mac that stalled in the last minute, plus one for each success let in since | 4; 1 |
| Time from the hub's first request to a Mac in an inspection before the inspection's end can count as a stall | 3 seconds |
| Inspections waiting for their Macs to answer, across the hub | 4 per connected Mac |
| Time a device is kept after the hub closes an inspection mid-request | 5 seconds |
| Run videos: the grace after a run; total size; highest chunk number; size of a chunk | 120 seconds; 100 MiB; 10,000; 8 MiB |
| Run reports: silence after which a run counts as lost; time without an update after which a run is ended; runs without a build are removed after | 180 seconds; 24 hours; 7 days |
| Review hook destinations | 32 |
| Alert destinations; alerts to one an hour; of those about one Mac; alerts waiting to be sent; single alerts kept while the database cannot take them | 16; 30; 10; 1,000; 256 |
| Events a Mac keeps while it cannot send them; before its link starts; time a retiring worker waits for them to go; events the hub takes from one Mac a minute | 256; 32; 3 seconds; 120 |
| Events the supervisor of a worker pool keeps for the hub; size of their file; how far back one may be dated | 256; 256 KiB; 30 days |
| Review hook retries; how long they continue; timeout of one | 15 seconds, 1, 5, 30 minutes, 2 and 6 hours; 24 hours; 10 seconds |
| Devices a Mac reports | 500 |
| Addresses in a forwarded chain the hub reads | 16 |
| Invitation link lifetime; reset link lifetime | 7 days; 2 hours |
| Account sessions; kept per account | 7 days; 20 |
| Shared invitation sessions; open at once per invitation | 30 days; 100 |
| Failed sign-ins before a block; longest block | 5; 15 minutes |
| API tokens per account | 100 |
| Hub events kept; waiting to be written; repeats collapsed within | 100,000; 4,096; 1 minute |
| Finished bookings kept for usage figures; waiting to be written | 200,000; 1,024 |
| Samples before a usage or connect-time figure is shown | 5 |
| Held and waiting bookings listed by `status` and `/api/operations/bookings` | 200 each |
| Time to resolve the hub's name on a Mac | 10 seconds |
| `flow import --finish-with`, for each test: answers of the agent; restarts; source sent; screen text sent in one turn; time your own program has for one answer | 120; 3; 128 KiB; 32 KiB; 120 seconds |

See [Security](fleet-security.md#limits-against-abuse) for what the limits on sign-ins and uploads
protect against.
