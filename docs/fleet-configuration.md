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
| `--session-grace <time>` | `TETHER_HUB_SESSION_GRACE` | `5m` | How long a device session survives a lost connection. Seconds, or a number with `s`, `m` or `h`, from 10 seconds to 24 hours. See [One person per device](fleet-sessions.md#one-person-per-device). |
| `--load-limit <percent>` | `TETHER_HUB_LOAD_LIMIT` | `80` | The share of processor or memory use, in percent, above which a Mac hands out no free device. A number from 1 to 99, or `off`. See [When a Mac is full](fleet-sessions.md#when-a-mac-is-full). |
| `--agent-devices <number>` | `TETHER_HUB_AGENT_DEVICES` | `auto` | How many devices agents may keep started on each Mac: a number from 1 to 64, or `auto`, which lets each Mac work it out from its memory (half its memory in gigabytes, from 1 to 8, an Android emulator counting as two). |
| `--lease-default <time>` | `TETHER_HUB_LEASE_DEFAULT` | none: a client states its length | The length of a [booking](fleet-device-control.md#hold-a-device-from-an-agent-discovery-queueing-and-release) when the client sends none: 30 seconds up to `--lease-max`. Applies without a restart when set in the settings file. |
| `--lease-max <time>` | `TETHER_HUB_LEASE_MAX` | `1h` | The longest a booking may last, renewals included: 1 minute to 12 hours. A Mac's `max_lease_seconds` in `device-pools.json` still lowers it. A client that asks for more is refused with the real ceiling. Applies without a restart when set in the settings file. |
| `--lease-idle <time>` | `TETHER_HUB_LEASE_IDLE` | `5m` | An agent's hold ends after this long without a request: 30 seconds to 1 hour. A Mac that predates this setting keeps its own five minutes ([older Macs](fleet-device-control.md#limits-the-hub-sets)). Applies without a restart when set in the settings file. |
| `--queue-per-mac <number>` | `TETHER_HUB_QUEUE_PER_MAC` | `32` | How many requests may wait for one Mac: 1 to 256. Applies without a restart when set in the settings file. |
| `--queue-per-account <number>` | `TETHER_HUB_QUEUE_PER_ACCOUNT` | `4` | How many requests one account may have waiting for one Mac, across all its tokens: 1 to 64. Applies without a restart when set in the settings file. |
| `--devices-per-account <number>` | `TETHER_HUB_DEVICES_PER_ACCOUNT` | `off` | How many devices one account may hold at once over all Macs and tokens: 1 to 256, or `off`. A request over the limit waits in the queue and blocks no other account. Applies without a restart when set in the settings file. |
| `--admission-command <path>` | none | `off` | [Your own program that decides on each new claim](fleet-admission.md): an absolute path, or a JSON list of the path and its arguments. Never run through a shell. Only root and the hub's user may be able to change it. Applies without a restart when set in the settings file. |
| `--admission-timeout <time>` | `TETHER_HUB_ADMISSION_TIMEOUT` | `5s` | How long that program may take: 1 second to 1 minute. Applies without a restart when set in the settings file. |
| `--agents-only-macs <on\|off>` | `TETHER_HUB_AGENTS_ONLY_MACS` | `off` | `on` gives agents and CI [only devices on Macs that serve agents alone](fleet-admission.md#two-limits-without-a-program). Applies without a restart when set in the settings file. |
| `--booking-records <time>` | `TETHER_HUB_BOOKING_RECORDS` | `1h` | How long an ended booking and its ID are remembered, so a repeated request gets the same answer: 1 hour to 24 hours. Applies without a restart when set in the settings file. |
| `--component-installs <who>` | `TETHER_HUB_COMPONENT_INSTALLS` | `off` | Who may have this hub ask its Macs to install or remove [iOS runtimes and Android images](fleet-macs.md#from-the-hub): `off`, `administrators`, or `bookings`, which today allows the same as `administrators`. Each Mac must allow it too. Applies without a restart when set in the settings file. |
| `--component-ios <list>` | `TETHER_HUB_COMPONENT_IOS` | `any` | The iOS versions Macs may be asked to install: `any`, `none`, or up to 16 versions such as `18,26.0`, where `18` stands for every 18.x. Applies without a restart when set in the settings file. |
| `--component-android <list>` | `TETHER_HUB_COMPONENT_ANDROID` | `any` | The Android API levels Macs may be asked to install: `any`, `none`, or up to 16 such as `34,35:google_apis`, where `34` stands for every kind of image. Applies without a restart when set in the settings file. |
| `--recording-limit <MiB>` | `TETHER_HUB_RECORDING_LIMIT` | `512` | The size at which the hub tells the page to save a browser recording: 64 to 2048. The hub offers a little under its own limit on an uploaded recording (`TETHER_MAX_RECORDING_BYTES`) when that is lower. A page that does not read this value saves at 512 MiB. Applies without a restart when set in the settings file. |
| `--event-days <days>` | `TETHER_HUB_EVENT_DAYS` | `30` | How many days of [hub events](fleet-hub.md#recent-hub-events) `hub.sqlite3` keeps, from 1 to 365. It never keeps more than 100,000 events. |
| `--usage-days <days>` | `TETHER_HUB_USAGE_DAYS` | `90` | How many days of [usage figures](fleet-operations.md#usage) `hub.sqlite3` keeps, from 1 to 400. It never keeps more than 200,000 finished bookings. |
| `--log-level <level>` | `TETHER_HUB_LOG_LEVEL` | `info` | What the hub writes to standard error: `error`, `info` or `debug` (every event by name and IDs). See [How much the hub logs](fleet-hub.md#how-much-the-hub-logs). |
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
number, or is zero, is ignored and the default applies. See [Builds and reviews](fleet-builds.md).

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
| `usage` | Prints [usage figures](fleet-operations.md#usage): `--since 7d`, `--by mac\|member\|token\|model`, `--json` or `--csv`. |
| `admission test --request <file>` | Runs the [admission program](fleet-admission.md#try-it-by-hand) once with the request in the file and prints its decision. Books nothing. |
| `alerts list`, `alerts check`, `alerts test <name>` | Lists the [alert destinations](fleet-alerts.md), checks `alerts.json`, or sends a test alert now. |
| `component list`, `install`, `remove` | Lists, installs or removes [iOS runtimes and Android images](fleet-macs.md#from-the-hub) on the Macs of the running hub, chosen with `--host` or `--all-hosts`. |
| `admin init` | Creates the first administrator account. |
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
    "load-limit": "80",
    "agent-devices": "auto",
    "event-days": 30,
    "usage-days": 90,
    "log-level": "info",
    "lease-max": "1h",
    "lease-idle": "5m",
    "queue-per-mac": 32,
    "queue-per-account": 4,
    "devices-per-account": "off",
    "booking-records": "1h",
    "recording-limit": 512
  }
}
```

`public-origin`, `https`, `trusted-proxies`, `web-root`, `tunnel` and `lease-default` have no
value by default: add them only when you need them. The same goes for `admission-command`,
`admission-timeout` and `agents-only-macs`, which are described in
[Your own rule for who gets a device](fleet-admission.md). To keep the file in version control, copy
it into the state folder and run `chmod 600` on it, then `tether-hub config check`.

Use `config` instead of editing it by hand. `tether-hub config …` and `tether hub config …` do the
same, and take `--state-dir`:

| Command | What it does |
| --- | --- |
| `config list [--json]` | Shows each setting with its effective value, where the value comes from (`option`, `variable`, `file` or `default`), and whether a change applies at once or after a restart. A file value that a variable hides is marked. |
| `config get <key>` | Prints the effective value of one setting. |
| `config set <key> <value>` | Checks the value as the option does and writes it. An invalid value is refused with the option's own message and the file is left alone. |
| `config unset <key>` | Removes the setting from the file. |
| `config check` | Checks what the hub checks before it starts: every value, how the values go together, and the tunnel and certificate files they name. Prints the first fault. |
| `config path` | Prints the file's path. |

`set` and `unset` work while the hub runs, and two of them at once never lose a change. A running
hub reads the file every second. The limits (`lease-default`, `lease-max`, `lease-idle`,
`queue-per-mac`, `queue-per-account`, `devices-per-account`, `booking-records`,
`recording-limit`) and the three `component-` settings apply at once and never end a booking or an
installation that is running; a limit given by an option or a variable keeps that value until the
hub restarts. Every other setting applies after a restart. An invalid file that appears while
the hub runs is ignored: the hub keeps its last good limits, records `config.failed` with the
reason `settings-json` in [its events](fleet-hub.md#recent-hub-events), says what is wrong in its
log, raises the [alert](fleet-alerts.md) `settings.refused`, and records `config.reloaded` when it
can use the file again. When other users can read or change the file,
check what it says and run `chmod 600` on it; the hub notices without another edit, and `config set`
does not write such a file.
`status --json` shows, under `hub.settings`, the settings that differ from their defaults, without
paths.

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
| `hub.lock` | The hub's lock file. |
| `alerts.json` | Optional: where [alerts](fleet-alerts.md) go. Only the hub's user may read it (`chmod 600`). |
| `hub.sqlite3` | The hub's database: the load history the fleet page draws (samples older than 30 days are removed every hour), and the catalogue of builds, comments, recordings, flow runs, review hook deliveries and queued alerts, the [hub events](fleet-hub.md#recent-hub-events) and the [usage figures](fleet-operations.md#usage). |
| `library/` | The uploaded files: builds, recordings, comment images, and run screenshots and videos. |
| `access-address.json` | Optional: which DNS record `access publish-address` wrote, and how the last attempt ended. |
| `hub.sock` | The socket `status` asks the running hub on. The folder's path must be short enough for a socket. |
| `tunnel-<random>/` | With `--tunnel`: the private folder `ssh` runs in, holding the socket its forward ends at. Removed when the hub stops, and at the next start after a crash. Never back it up. |
| `this-mac.token` | The Mac token that `tether hub serve --join` creates for the Mac it starts beside the hub. |
| `device-pools.json` | Optional: which devices which tokens may control ([below](#device-pools)). |
| `review-hooks.json` | The destinations that receive review events ([Review hooks](review-hooks.md)). |
| `sign-in-proxy.json` | Optional: [sign-in through your company's sign-in proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy). Keys `version`, `header`, `keys_url`, `issuer`, `audience`, `sign_in_url`, `sign_out_url`, `provider_verifies_email` and `new_people`; at most 64 KiB, mode 0600. Read again when it changes. |

### Device pools

`device-pools.json` must be a regular file of at most 65536 bytes. The hub reads it as invalid, and
refuses device control for every token, when it holds an unknown field, a Mac twice, an invalid ID,
a `max_lease_seconds` that is zero, null or not a whole number, a `max_held` outside 1 to 512, or
an `allow` list with a name other than `files`, `ports` and `adb`. The message is "Invalid
device-pools.json. Check Mac IDs, modes, device token IDs, max_held from 1 to 512, profiles,
optional positive lease limits, allow lists and tags."
Without the file the hub allows everything, unless `TETHER_HUB_REQUIRE_DEVICE_POOLS` is set; a file
holding `[]` allows nothing. Mac IDs and token IDs are 22 characters of letters, digits, `_` and
`-`. A grant in mode `agents_only` may list `lab_phones`: lab phone aliases or `tag:<tag>`, at most
256; no token gets a real phone without the file ([Lab phones](fleet-lab-phones.md)).
A grant may list up to 16 `tags`: it then covers only devices whose Mac gives them all of these
([Tags](fleet-macs.md#tags)).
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
| `--screen-previews` | none | off | Lets the hub ask this Mac for small stills of devices no person holds, for the fleet page. Not with `--fleet-agents-only` or `--watching off`. See [Previews](fleet-sessions.md#previews). |
| `--fleet-agents-only` | none | see [Connect agents and CI](fleet-agents.md) | The Mac takes agents only, not people. |
| `--lab-devices` | none | see [Lab phones](fleet-lab-phones.md) | With `--fleet-agents-only`: offers the phones enrolled with `tether lab enroll` to agents whose device pool names them, and cleans each phone after a hold. Lists only enrolled phones to the Mac's own tools. One host per state folder: a second one names the first and does not start. Not with a single-use worker. |
| `--auto-enroll` | none | see [Lab phones](fleet-lab-phones.md) | With `--lab-devices`: enrolls ready phones plugged in by cable, never one unenrolled by hand or reached over the network. |
| `--component-installs <who>` | `TETHER_SERVE_COMPONENT_INSTALLS` | `off` | Who may have the hub install and remove [iOS runtimes and Android images](fleet-macs.md#from-the-hub) on this Mac: `off`, `administrators`, or `bookings`, which today allows the same as `administrators`. Not with `--demo` or a single-use worker. |
| `--accept-android-licenses` | `TETHER_SERVE_ACCEPT_ANDROID_LICENSES` | off | With `--component-installs`: lets Tether accept, in your name, the licenses an Android image asks for. |
| `--fleet-simulator`, `--fleet-emulator` | none | see [Adding Macs](fleet-macs.md#adding-macs) | With `--fleet-agents-only`: creates one private simulator (`<type>@<runtime>`) or emulator (`<profile>@<system image>`), retires it after the first lease and exits. See [Capacity and single-use workers](fleet-disposable-workers.md). |
| `--fleet-avd-idle-exit` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | Stops an Android emulator after it has been idle. |
| `--fleet-baseline <name@version[#digest]>` | none | [Local baselines](fleet-disposable-workers.md#save-a-versioned-baseline) | Select one saved recipe or saved device in a private worker pool. Requires agent-only mode. Mutually exclusive with a direct simulator or emulator specification. |
| `--fleet-worker-pool <path>` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | The single-use worker pool folder: an absolute path, given once. |
| `--fleet-worker-limit <number>` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | How many single-use workers run at once: 1 to 16. Needs `--detached` and `--fleet-worker-warm`. |
| `--fleet-worker-warm` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | Keeps a prepared worker. Needs `--fleet-worker-idle`. |
| `--fleet-worker-idle <time>` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | How long an unused worker waits: 10 seconds to 24 hours. |
| `--recover-simulators` | none | off | Ends Xcode's simulator service when it is broken, ending it can help, and no simulator, `xcodebuild`, Simulator or Xcode's Device Hub is in use, at most once in ten minutes. See [Simulators on a Mac](fleet-troubleshooting.md#simulators-on-a-mac). |
| `--platforms`, `--offer`, `--virtual-devices`, `--tags`, `--ios-tags`, `--android-tags`, `--service-tiers`, `--service-tier`, `--slim-keep`, `--slim-disable`, `--watching` | `TETHER_SERVE_…` | everything is offered | What this Mac offers ([A Mac's settings file](#a-macs-settings-file)). Refused with a single-use worker. |
| `--allow-display-sleep` | `TETHER_ALLOW_DISPLAY_SLEEP` | see [Staying awake](fleet-macs.md#staying-awake) | Lets the display sleep. The variable counts as set for `1`, `true`, `yes` or `on`. |
| `--real-devices`, `--no-real-devices` | `TETHER_SERVE_REAL_DEVICES` | see [Real devices](fleet-macs.md#real-devices) | Whether USB devices are offered. |
| `--session-grace`, `--load-limit` | `TETHER_SERVE_SESSION_GRACE`, `TETHER_SERVE_LOAD_LIMIT` | the hub's value | The same settings as on the hub. Used until the Mac joins a hub; a joined Mac uses the hub's value. |
| `--agent-devices` | `TETHER_SERVE_AGENT_DEVICES` | the hub's value | The same setting as on the hub. The Mac's own value wins over the hub's. |
| `--ios-devices`, `--android-devices`, `--running-devices`, `--device-weight`, `--device-memory`, `--reserve-memory`, `--existing-simulators`, `--existing-emulators`, `--starts-at-once`, `--ios-start-timeout`, `--slim-start-timeout`, `--android-start-timeout`, `--create-timeout` | `TETHER_SERVE_…` | no limit | How much runs on this Mac ([Limits](#limits-on-what-runs)). Refused with a single-use worker. |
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
| `slim-keep` | `TETHER_SERVE_SLIM_KEEP` | feature names as `--keep` takes them, or `none` | `none` | Stays on in every lean or slim start. |
| `slim-disable` | `TETHER_SERVE_SLIM_DISABLE` | service names from a fixed list, or `none` | `none` | Also left off in slim starts. A feature that is kept wins, and a service the device or Tether needs is refused by name. |
| `watching` | `TETHER_SERVE_WATCHING` | `on`, `off` | `on` | `off`: nobody can open a live view. Devices can still be held and used, and screenshots still work. |
| `real-devices` | `TETHER_SERVE_REAL_DEVICES` | `on`, `off`, `auto` | `auto` | `auto` serves [real devices](fleet-macs.md#real-devices) until the Mac joins a hub. With `--fleet-agent-access`, `on` in the file does not count, and the start says so. |
| `device-sound` | `TETHER_SERVE_DEVICE_SOUND` | `on`, `off` | `off` | Whether a browser hears the device it shows. |
| `session-grace` | `TETHER_SERVE_SESSION_GRACE` | 10 seconds to 24 hours | `5m` | How long a device waits for its person. A hub's value wins. |
| `load-limit` | `TETHER_SERVE_LOAD_LIMIT` | 1 to 99, or `off` | `80` | [When a Mac is full](fleet-sessions.md#when-a-mac-is-full). A hub's value wins. |
| `agent-devices` | `TETHER_SERVE_AGENT_DEVICES` | 1 to 64, or `auto` | `auto` | How many devices agents may keep started. Wins over a hub's value. |
| `allow-display-sleep` | `TETHER_ALLOW_DISPLAY_SLEEP` | `on`, `off` | `off` | [Staying awake](fleet-macs.md#staying-awake). |
| `component-installs` | `TETHER_SERVE_COMPONENT_INSTALLS` | `off`, `administrators`, `bookings` | `off` | Who may have the hub install and remove [iOS runtimes and Android images](fleet-macs.md#from-the-hub) here. With `tether hub serve --join` the option is `--mac-component-installs`. Does not count without a hub. |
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
  `--browser-network-capture` and `--browser-microphone`. They give others more power, so they are
  said at each start. `component-installs` is a key all the same: what it allows is a short fixed
  list of installations. An `off` at the start wins over the file.
- **A single-use worker does not read it**, nor the `TETHER_SERVE_…` variables. Its command says all
  of what it offers. `--demo` without `--state-dir` does not read the file either.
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
`tether-hub service` take the same verbs and options for the hub alone.

| Verb and option | What it does |
| --- | --- |
| `install <kind> [<options of the service>]` | Checks the options as `tether hub serve`, `tether serve` or `tether-fleet worker run <file>` would, writes the unit, starts it and waits up to 20 seconds for a real answer. Leaves nothing installed when the service does not come up. Run again, updates the unit and restarts the service. |
| `install … --force`, `remove … --force` | Replaces or removes a unit Tether wrote and someone edited since, keeping the edited file beside it as `<unit>.edited`. A unit Tether did not write is never replaced or removed. |
| `print <kind> [<options>]` | Shows the unit `install` would write and changes nothing. |
| `print hub --system [<options>]` | Shows a hardened systemd system unit for a Linux server, as a starting point. |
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

The unit gets only these variables, from the environment of the command that installs it. `PATH`
keeps its absolute folders and is left out when none is left. `install` names each other `TETHER_…`
variable it leaves out.

- Locations: `PATH`, `LANG`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME`,
  `XDG_CACHE_HOME`, `ANDROID_HOME`, `ANDROID_SDK_ROOT`, `ANDROID_AVD_HOME`, `ANDROID_USER_HOME`,
  `ANDROID_EMULATOR_HOME`, `ANDROID_SDK_HOME`, `ANDROID_ADB_SERVER_PORT`, `JAVA_HOME`,
  `DEVELOPER_DIR`, `TETHER_DAEMON`, `TETHER_BUNDLE_ID`.
- The hub's settings in the tables above, except the secrets below.
- The Mac's settings: the variables of [its settings file](#a-macs-settings-file),
  `TETHER_SIM_DEVICE_SET`, `TETHER_SIMULATOR_NETWORK`,
  `TETHER_ALLOW_DISPLAY_SLEEP`, `TETHER_ANDROID_EMULATOR_TRANSPORT`, and the size variables
  `TETHER_MAX_SIZE`, `TETHER_IOS_MAX_SIZE`, `TETHER_ANDROID_MAX_SIZE` and `TETHER_MAX_SIZE_LAN`.
- `TETHER_MCP_SOCKET` goes into the unit as `--socket`.

Secrets never go into a unit. `install` refuses while `TETHER_HUB_TOKEN` is set for a Mac (use
`--hub-token-file`), and while `TETHER_HUB_ADMIN_EMAIL`, `TETHER_HUB_ADMIN_PASSWORD`,
`TETHER_HUB_SMTP_PASSWORD` or `TETHER_HUB_SMTP_PASS` is set for the hub (create the administrator
first; name the SMTP password's file in `TETHER_HUB_SMTP_PASSWORD_FILE`). It leaves out
`TETHER_HUB_API_TOKEN`, `TETHER_HUB_RUN_TOKEN` and `TETHER_AUTH_TOKEN`. `TETHER_DEVICE`,
`TETHER_FLEET_SESSION`, `TETHER_HUB_API_TOKEN_FILE` and `TETHER_HUB_URL` belong to the commands a person runs, and
`TETHER_ANDROID_AGENT_DEX` to [an Android worker without a Mac](#an-android-worker-without-a-mac),
which no service runs yet.
## An Android worker without a Mac

A Linux machine with KVM, or a Mac, will serve Android emulators to the hub without the Tether app.
Joining a hub this way is not finished yet; today `doctor android --serve` says whether the machine
is ready:

```sh
tether-fleet doctor android --serve
tether-fleet doctor android --serve --json
```

It checks what a worker needs: the SDK with adb and the emulator, the system image a lease gets (the
newest for this processor, `google_apis` before the Play Store), hardware acceleration (`/dev/kvm`
present and openable by this user on Linux, the hypervisor on a Mac), free disk in your home folder
(it fails below 4 GiB, where no emulator starts, and warns below 8 GiB), 4 GiB of memory, and
whether the machine is itself virtual. A worker needs no JDK and no command-line tools. With
`--json`, the lines about the machine have ids starting with `serve_`. It installs nothing and
starts nothing.

One worker process holds one emulator for one lease. It keeps everything in its own folder (mode
0700): its own `ANDROID_AVD_HOME`, and its own adb server listening on a Unix socket in that folder,
so the machine's other adb servers and devices are neither seen nor disturbed and no other user
reaches it. The emulator is told to look for adb on port 1, where nothing listens. Before an
emulator starts, the worker writes a marker for it; after a crash it stops only processes whose
boot, start time and command line match a marker, and deletes only the virtual devices it made.
Each lease gets a new emulator, started without window, sound, saved state or usage reports, and
deleted when the process has ended. A worker on a shared machine reserves its ports through lock
files in `/tmp/tether-android-<uid>`, so two workers of one user never take the same ports. It
starts no emulator while less than 4 GiB of disk is free, while macOS reports critical memory
pressure, or on Linux while less memory is available than the emulator takes.

The emulator's console, adb and gRPC ports listen on the machine's loopback, so another user or a
guest of the same machine can connect to them. The console asks for the token in the worker's
folder and gRPC for the one in the emulator's announcement; which adb keys are let in is up to
Android. Serve from a machine whose other users you trust.

`TETHER_ANDROID_AGENT_DEX` points at the UI tree reader when it is not beside the executable;
without it the tree comes from `uiautomator`. On Linux, emulators draw in software
(`swiftshader`) unless a lease asks for the host's graphics.

An app in the emulator reaches the worker machine's loopback through `10.0.2.2` (a Metro bundler
on `localhost:8081` is `10.0.2.2:8081` inside), so keep nothing on that loopback that a leased app
must not reach.

## The `tether-fleet` command and its MCP server

| Option or variable | Default | What it does |
| --- | --- | --- |
| `--hub <origin>` | none | The hub to talk to. It overrides `TETHER_HUB_URL` and the saved origin. HTTPS only, except for a loopback address. |
| `TETHER_HUB_URL` | none | The hub's origin, when `--hub` is not given. |
| `tether-fleet login <origin>` | none | Checks `TETHER_HUB_API_TOKEN` against the hub and saves only the origin, in `$XDG_CONFIG_HOME/tether/fleet-origin` (`~/.config/tether/fleet-origin` without it). The file must be yours alone. `logout` forgets it without revoking any token. |
| `TETHER_HUB_API_TOKEN` | none | The API token the command uses. Read once, then removed from the command's environment. Never accepted as an argument. |
| `--token-file <path>` | none | A private file (`chmod 600`, yours alone) that holds the API token and nothing else. It wins over both variables. |
| `TETHER_HUB_API_TOKEN_FILE` | none | The same file, when neither `--token-file` nor `TETHER_HUB_API_TOKEN` is set. |
| `TETHER_HUB_RUN_TOKEN` | none | A separate Build write token with which `flow run` records its results. Without it a run is not recorded. |
| `TETHER_FLEET_HEADERS_FILE` | none | A private JSON file (`chmod 600`) of at most 8 headers an access proxy in front of the hub asks for, sent with every request and WebSocket to the hub. See [Service headers](fleet-proxy.md#service-headers-for-macs-and-programs). |
| `TETHER_FLEET_SESSION` | set by `tether-fleet run` | The ID of the held device session, given to the test command that `run` starts. |
| `--json` | off | Prints machine-readable output. |

When the hub refuses a token that came from a file, the command reads the file again once and
repeats the refused request with the new token. So a long MCP server or a device hold goes on after
the file is replaced. A build upload is not repeated.

The external test runner (`tether-fleet run` and `flow run` over an external command) removes `TETHER_AUTH_TOKEN`, `TETHER_HUB_API_TOKEN`, `TETHER_HUB_API_TOKEN_FILE`,
`TETHER_HUB_RUN_TOKEN`, `TETHER_HUB_TOKEN`, `TETHER_DEVICE`, `ANDROID_SERIAL` and the ADB variables from
the environment of the test command it starts.

### Tokens

| Kind | May | Variable |
| --- | --- | --- |
| Read-only | Read what the hub shows. | `TETHER_HUB_API_TOKEN` |
| Build write | Upload builds and record runs. | `TETHER_HUB_RUN_TOKEN` to record runs |
| Device control | Control devices and run flows. | `TETHER_HUB_API_TOKEN` |
| Mac | Join a Mac to the hub. The hub does not accept it as an API token. | `TETHER_HUB_TOKEN` |

API tokens start with `thub_api_` and Mac tokens with `thub_host_`. An API token lasts 1 to 365
days, or does not expire. See [Connect agents and CI](fleet-agents.md#2-create-a-token).

### The MCP server

`tether-fleet mcp [origin]` serves on stdio and is read-only unless you switch more on.

| Switch | What it adds |
| --- | --- |
| `--allow-devices` | Controlling devices. |
| `--physical` | Only the enrolled lab phones the token's pool names, instead of virtual devices ([Lab phones](fleet-lab-phones.md)). |
| `--allow-installs` | Installing builds. |
| `--allow-clear-state` | Clearing an app's data. |
| `--allow-files <folder>` | Keeping [files on the held device's Mac](fleet-files-and-ports.md), with local paths inside this folder only. |
| `--allow-ports` | Connecting `localhost` ports of the held device with this machine ([Files and ports](fleet-files-and-ports.md#the-device_ports-tool)). |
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
| `--parallel <n>` | 1 | How many devices run at once: 1 to 16. |
| `--queue-seconds <n>` | see [Flow runs](fleet-runs.md) | How long to wait in a device's queue: 1 to 300. Needs `--parallel`, and must fit within `--admission-timeout`. |
| `--admission-timeout <seconds>` | 600 | How long to wait for a Mac to take the session; 0 tries once; at most 86400. |
| `--retries <n>` | 0 | Retries of a failed flow: 0 to 3. |
| `--within <seconds>` | 10 | How long a step waits; at most 600. |
| `--launch-defaults <file>` | `launch-defaults.yaml` beside each flow, if there is one | Launch arguments and environment added to each launch of an app, by app ID, under the flow's own. `environment_from` names variables of the runner whose values stay out of the file and every report. See [Launch defaults](flows.md#launch-defaults-for-a-set-of-flows). |
| `--share-selectors`, `--share-screenshots`, `--share-video`, `--share-live` | off | What the recorded run shares. `--share-video` needs `TETHER_HUB_RUN_TOKEN`. |

See [Flow runs](fleet-runs.md) and [The `tether-fleet` command](fleet-cli.md).

### `device`

`tether-fleet device connect NAME` holds one device in a background process; later `device`
commands act on it. See [Hold a device from the shell](fleet-cli.md#hold-a-device-from-the-shell).

| Option or variable | Default | What it does |
| --- | --- | --- |
| `TETHER_FLEET_DEVICE` | none | The device session a `device` command acts on when `--name` is not given. Without either, the only session on the machine. |
| `--name <name>`, `-n` | see above | The device session to act on: 1 to 40 letters, digits, `.`, `_` or `-`. |
| `--lease-seconds <n>` | the hub's `lease-default` | Connection time from the attachment: 1 to 43200, up to the hub's `lease-max`. Where the hub has no default, 600 or the hub's longest booking if that is shorter. With `--physical`, the longest hold the hub lists for the phone. |
| `--max-lease-seconds <n>` | the lease; the hub's longest booking with `--keep` | The total that renewals may reach: 1 to 43200, up to the hub's `lease-max`. |
| `--keep` | off | Renews when half a lease is left, up to `--max-lease-seconds`. The Mac still ends a hold after 5 minutes without an action, or after the hub's `lease-idle`. |
| `--wait <seconds>` | 0 | How long to queue for a busy device: 0 to 300. |
| `--idle <seconds>` | none | Disconnects after this long without a command, not counting time while an action runs: 1 to 86400. The Mac ends a hold after the hub's `lease-idle` (300 seconds unless changed) anyway. |
| `--physical` | off | Holds an enrolled [lab phone](fleet-lab-phones.md) that a device pool names for the token, claimed without a booking, and never a virtual device. |
| `--bind-pid <pid>` | none | Disconnects when this process exits. Its start time is checked, so a reused number does not count. |
| `--allow-screenshots`, `--allow-installs`, `--allow-clear-state`, `--allow-recordings`, `--share-live`, `--live-grid`, `--share-verified-flows` | off | What the session may do, as for the MCP server. Fixed when connecting. |
| `--allow-files <folder>`, `--allow-ports` | off | [Files and ports](fleet-cli.md#files-and-ports-from-the-shell) of the held device. Not with `--physical`. Fixed when connecting. |
| `$XDG_STATE_HOME/tether/fleet-devices` | `~/.local/state/tether/fleet-devices` | The private folder (mode 700) that holds each session's record, lock, log and socket. Sessions that ended more than a day ago are removed when you connect. |

### The `doctor` command

`tether-fleet doctor [ios|android|hub|net-filter|worker]` checks the host without starting devices.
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
| `state` | required | The supervisor's private folder: status, learned counts, and per slot its record, logs and the worker's state folder. Short enough that `state/slots/16/s` fits in 103 bytes. |
| `tokens` | required | A private folder with one host token per slot, in files `1` to `total`, each `chmod 600`. |
| `daemon` | `tether` next to `tether-fleet` | The `tether` command that runs each worker. |
| `limits.total` | 3 | Devices at once on this Mac, 1 to 16. Also the number of slots. |
| `limits.ios`, `limits.android` | 3, 2 | Devices at once per platform, 0 to 16 (not both 0). |
| `limits.boots` | 1 | Devices provisioning or booting at once, 1 to 16. `setup` writes it as the pool's boot limit when the pool has none; `check` warns when the pool's limit differs. |
| `limits.reserve_gb` | 6 | Memory kept for macOS and everything else, 0 to 1024. |
| `limits.ios_gb`, `limits.android_gb` | 3, 4 | Estimated memory of one device, 0.5 to 256. An estimate, not a reservation. |
| `limits.free_disk_gb` | 30 | Free disk space below which nothing starts, 4 or more. |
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
| `targets[].baseline` | required, or the next row | A saved baseline, `name@version`, best with `#digest`. Each baseline once; 1 to 16 targets. |
| `targets[].platform`, `targets[].model`, `targets[].os` | none | In place of `baseline`, all three together: `ios` or `android`, a device model or profile, and an OS version or API level. The recipe is made from what is installed. |
| `targets[].ready` | required | Unused devices of this baseline to keep, 1 to 16; held devices do not count once every target has `ready` devices. |
| `targets[].started` | 0 | How many free devices to boot ahead: a number up to `ready`, or `"learn"` (which counts held devices too). |
| `targets[].most` | none | With `"learn"`: the most to boot ahead, 1 to `ready`. |

Durations are a number followed by `s`, `m` or `h`. The supervisor's own fixed limits: replacement
after a failure waits 10 seconds, doubling up to 10 minutes, and stops after 3 failures in a row;
learned leases are kept 30 days, at most 10,000;
a slot's event log and error log are each emptied past 10 MiB and one previous of each is kept; a
worker log line over 64 KiB is counted and skipped; a worker that has not stopped 5 minutes after a
drain asked it is left running, and a retirement is left to finish after `drain_grace` plus 5
minutes; `status.json` is rewritten at least every 10 seconds; `empty --apply` waits up to 10
minutes for workers to retire, and a supervisor takes its request only within 30 seconds of when
it was written; each `simctl` call in recovery may take a minute; a slot record is at most 64 KiB.

`worker run` exits with 0 after a drain in which every worker retired and 13 when a worker is still
running or a slot was parked. `worker empty` exits with 0 when every slot it touched is clean and 1
otherwise. `worker check` exits with 1 when it finds a problem. Every `worker` command exits with 2, with a sentence that says why, when it refuses to
start or stops before it changes anything. `worker run` refuses on a system other than
macOS. `worker status --json` gives each slot's `hub` link (`connecting`, `connected`,
`reconnecting`, `refused`, `failed` or null before the worker says) and `bookable`, and each
target's `bookable` count.

`tether-fleet baseline create` takes, for an Android recipe only, `--cores` (1 to 16, at most this
Mac's cores), `--memory-mb` (512 to 65536, at most half this Mac's memory) and `--gpu` (`auto`,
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
| Installations and removals the hub remembers; lists | 32; 8 |
| Time a Mac has to take an installation; to answer a list | 60 seconds; 150 seconds |
| Size of a Mac's `config.json` | 64 KiB |
| Heartbeat of a Mac's control channel; silence after which it counts as lost | 15 seconds; 45 seconds |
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
| Time to wait for a Mac to let an inspected device go; time a device is kept after the hub closes an inspection mid-request | 10 seconds; 5 seconds |
| Run videos: the grace after a run; total size; highest chunk number; size of a chunk | 120 seconds; 100 MiB; 10,000; 8 MiB |
| Run reports: silence after which a run counts as lost; time without an update after which a run is ended; runs without a build are removed after | 180 seconds; 24 hours; 7 days |
| Review hook destinations | 32 |
| Alert destinations; alerts to one an hour; of those about one Mac; alerts waiting to be sent; single alerts kept while the database cannot take them | 16; 30; 10; 1,000; 256 |
| Events a Mac keeps while it cannot send them; before its link starts; time a retiring worker waits for them to go; events the hub takes from one Mac a minute | 256; 32; 3 seconds; 120 |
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

See [Security](fleet-security.md#limits-against-abuse) for what the limits on sign-ins and uploads
protect against.
