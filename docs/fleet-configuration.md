# Fleet configuration reference

This page lists what you can set on the hub, on a Mac that joins it, and in the `tether-fleet`
command, with the default of each and the limits that are fixed. For how to use a setting, follow
the link in its row. A check in the repository fails when the code reads a `TETHER_HUB_…` or
`TETHER_FLEET_…` variable that this page does not name.

An option wins over its variable. Nothing on this page is read from a configuration file, except
where a row says so.

## The hub

`tether hub serve` and `tether-hub serve` read every setting below. `tether hub health`,
`status`, `admin`, `host` and `invite` read only `--state-dir`, and `health` the address.

| Option | Variable | Default | What it does |
| --- | --- | --- | --- |
| `--state-dir <folder>` | `TETHER_HUB_STATE_DIR` | `$XDG_STATE_HOME/tether-hub`, else `~/.local/state/tether-hub` | The folder that holds everything the hub keeps ([below](#the-state-folder)). |
| `--listen <address>` | `TETHER_HUB_LISTEN` | `127.0.0.1:48640` | The address the hub listens on. A port alone, or `localhost:<port>`, means that port on `127.0.0.1`. An address other computers can reach needs an `https://` public origin. |
| `--public-origin <origin>` | `TETHER_HUB_PUBLIC_ORIGIN` | none | The address people open, such as `https://fleet.example.com`, with no path. It must use `https://`, except for a loopback name such as `localhost`. Without it the hub answers only to loopback names. See [Over HTTPS](fleet-hub.md#over-https). |
| `--trusted-proxies <ips>` | `TETHER_HUB_TRUSTED_PROXIES` | none | A comma-separated list of the exact IP addresses of reverse proxies whose forwarding headers the hub believes: no ports, no prefixes. See [Trusted reverse proxies](fleet-proxy.md). |
| `--web-root <folder>` | `TETHER_HUB_WEB_ROOT` | `web/` beside the `bin/` folder the program is in | The folder with the browser page the hub serves. A folder you give must hold a built `index.html`, or the hub does not start. The default folder is used only when it holds one; without it the hub starts, logs that it has no page, and members cannot open a Mac. |
| `--session-grace <time>` | `TETHER_HUB_SESSION_GRACE` | `5m` | How long a device session survives a lost connection. Seconds, or a number with `s`, `m` or `h`, from 10 seconds to 24 hours. See [One person per device](fleet-sessions.md#one-person-per-device). |
| `--load-limit <percent>` | `TETHER_HUB_LOAD_LIMIT` | `80` | The share of processor or memory use, in percent, above which a Mac hands out no free device. A number from 1 to 99, or `off`. See [When a Mac is full](fleet-sessions.md#when-a-mac-is-full). |
| `--agent-devices <number>` | `TETHER_HUB_AGENT_DEVICES` | `auto` | How many devices agents may keep started on each Mac: a number from 1 to 64, or `auto`, which lets each Mac work it out from its memory (half its memory in gigabytes, from 1 to 8, an Android emulator counting as two). |
| none | `TETHER_HUB_ADMIN_EMAIL`, `TETHER_HUB_ADMIN_PASSWORD` | none | When the hub starts with no account, creates the administrator from them. Set both or neither. Once an account exists they are ignored. See [Adding people](fleet-people.md). |
| none | `TETHER_HUB_REQUIRE_DEVICE_POOLS` | unset | When set to any value, even an empty one, the hub requires a valid `device-pools.json`. See [Restrict device control by pool](fleet-device-control.md#restrict-device-control-by-pool). |
| none | `TETHER_MAX_BUILD_BYTES` | 500 MiB | The size above which the hub refuses a build upload. |
| none | `TETHER_MAX_COMMENT_BYTES` | 5 MiB | The size above which the hub refuses a comment. |
| none | `TETHER_MAX_RECORDING_BYTES` | 2048 MiB | The size above which the hub refuses a recording. |
| none | `TETHER_BUILD_TTL_DAYS` | 7 | How many days a build lasts after someone chooses **Schedule Deletion**; at most 36500. A build nobody schedules is kept until it is deleted. |

The three size variables and `TETHER_BUILD_TTL_DAYS` take a whole number; a value that is not a
number, or is zero, is ignored and the default applies. See [Builds and reviews](fleet-builds.md).

### Commands

| Command | What it does |
| --- | --- |
| `serve` | Runs the hub. Add `--join` through `tether hub serve` to run a Mac in the same command ([One Mac, one command](fleet-hub.md#one-mac-one-command)). |
| `health` | Asks the hub on the address to listen on whether it is up. Exits 0 when it answers, 1 when it does not. |
| `status [--json]` | Says what the hub is doing, by asking the running hub on its status socket, and it works from the state folder alone ([Status](fleet-macs.md#status)). |
| `admin init` | Creates the first administrator account. |
| `host add`, `host list`, `host remove` | Adds, lists and removes the Macs, and prints a Mac's token once ([Adding Macs](fleet-macs.md#adding-macs)). |
| `invite add`, `invite list`, `invite remove` | Manages shared invitation links ([Shared invitations](fleet-people.md#shared-invitations-without-accounts)). |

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
| A Mac's page | 48632 | The Mac's own `tether serve` page, on loopback. The hub's circuits to a Mac end here; the address must be a loopback address such as `127.0.0.1:48632`. |

## The state folder

The hub creates the folder with access for its owner only (mode 0700) and every file in it the
same (0600). A second hub on the same folder is refused. See
[Back up and restore](fleet-operations.md#back-up-and-restore) and
[Addresses and folders](fleet-operations.md#addresses-and-folders).

| Entry | Holds |
| --- | --- |
| `hub.json` | The Macs and their token hashes, the invitations, the team's accounts and the public origin. |
| `sessions.json` | The members' browser sessions. |
| `hub.lock` | The hub's lock file. |
| `hub.sqlite3` | The hub's database: the load history the fleet page draws (samples older than 30 days are removed every hour), and the catalogue of builds, comments, recordings, flow runs and review hook deliveries. |
| `library/` | The uploaded files: builds, recordings, comment images, and run screenshots and videos. |
| `hub.sock` | The socket `status` asks the running hub on. The folder's path must be short enough for a socket. |
| `this-mac.token` | The Mac token that `tether hub serve --join` creates for the Mac it starts beside the hub. |
| `device-pools.json` | Optional: which devices which tokens may control ([below](#device-pools)). |
| `review-hooks.json` | The destinations that receive review events ([Review hooks](review-hooks.md)). |

### Device pools

`device-pools.json` must be a regular file of at most 65536 bytes. The hub reads it as invalid, and
refuses device control for every token, when it holds an unknown field, a Mac twice, an invalid ID,
or a `max_lease_seconds` that is zero, null or not a whole number. The message is "Invalid
device-pools.json. Check Mac IDs, modes, device token IDs and optional positive lease limits."
Without the file the hub allows everything, unless `TETHER_HUB_REQUIRE_DEVICE_POOLS` is set; a file
holding `[]` allows nothing. Mac IDs and token IDs are 22 characters of letters, digits, `_` and
`-`. See [Restrict device control by pool](fleet-device-control.md#restrict-device-control-by-pool).

## A Mac that joins the hub

`tether serve` takes these options to join a fleet. `tether hub serve --join` takes the same ones,
plus `--name`, `--port` and `--mac-state-dir` (the Mac's own state folder, since `--state-dir` is
the hub's).

| Option | Variable | Default | What it does |
| --- | --- | --- | --- |
| `--hub <address>` | none | none | Joins the hub at this address. Needs the Mac's token. |
| `--hub-token-file <path>` | `TETHER_HUB_TOKEN` | none | The Mac's token, as `tether hub host add` printed it. The file must be a regular file, not empty, and readable by you alone (`chmod 600`). The variable holds the token itself; the file is the safer form. The daemon removes the variable from its environment once it has read it. |
| `--fleet-agent-access` | none | see [Connect agents and CI](fleet-agents.md) | Lets agents use this Mac. |
| `--fleet-agents-only` | none | see [Connect agents and CI](fleet-agents.md) | The Mac takes agents only, not people. |
| `--fleet-simulator`, `--fleet-emulator` | none | see [Adding Macs](fleet-macs.md#adding-macs) | With `--fleet-agents-only`: creates one private simulator (`<type>@<runtime>`) or emulator (`<profile>@<system image>`), retires it after the first lease and exits. See [Capacity and single-use workers](fleet-disposable-workers.md). |
| `--fleet-avd-idle-exit` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | Stops an Android emulator after it has been idle. |
| `--fleet-worker-pool <path>` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | The single-use worker pool folder: an absolute path, given once. |
| `--fleet-worker-limit <number>` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | How many single-use workers run at once: 1 to 16. Needs `--detached` and `--fleet-worker-warm`. |
| `--fleet-worker-warm` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | Keeps a prepared worker. Needs `--fleet-worker-idle`. |
| `--fleet-worker-idle <time>` | none | see [Capacity and single-use workers](fleet-disposable-workers.md) | How long an unused worker waits: 10 seconds to 24 hours. |
| `--allow-display-sleep` | `TETHER_ALLOW_DISPLAY_SLEEP` | see [Staying awake](fleet-macs.md#staying-awake) | Lets the display sleep. The variable counts as set for `1`, `true`, `yes` or `on`. |
| `--real-devices`, `--no-real-devices` | none | see [Real devices](fleet-macs.md#real-devices) | Whether USB devices are offered. |
| `--session-grace`, `--load-limit` | none | the hub's value | The same settings as on the hub. Used until the Mac joins a hub; a joined Mac uses the hub's value. |
| `--agent-devices` | none | the hub's value | The same setting as on the hub. The Mac's own value wins over the hub's. |
| `--device-sessions`, `--device-sound`, `--no-device-sound`, `--browser-microphone`, `--device-set`, `--android-only`, `--boot-avd`, `--allow` | `TETHER_SIM_DEVICE_SET` for `--device-set` | see [Using a device in the browser](fleet-sessions.md) | Which devices and features the page offers. |
| `--state-dir <folder>` | none | `~/Library/Application Support/Tether/standalone` | The Mac's own state folder. |
| `--port <number>` | none | 48632 | The Mac's page port. |
| `--detached` | none | see [Operating a fleet](fleet-operations.md) | Runs the Mac's service in the background. |
| `--demo` | none | see [One Mac, one command](fleet-hub.md#one-mac-one-command) | Runs the Mac with demo devices. |

Settings of the Mac's own page and streams are described where they belong:
`TETHER_SIMULATOR_NETWORK` in [Network filter](simulator-network.md), `TETHER_MAX_SIZE` and the
related size variables in [Browsers and the stream](remote.md#browsers-and-the-stream), and
`TETHER_ANDROID_EMULATOR_TRANSPORT` in [Standalone](standalone.md).

### What a Mac removes from the environment

The daemon unsets `TETHER_HUB_TOKEN`, `TETHER_HUB_API_TOKEN`, `TETHER_HUB_RUN_TOKEN` and
`TETHER_AUTH_TOKEN` once it has started, so no process it launches inherits them.

### Android on the Mac

The Mac reads `ANDROID_HOME` to find the Android SDK. A host whose SDK is missing or has no
emulator says so when it starts: see [Android on this Mac](fleet-troubleshooting.md#a-mac-does-not-appear-is-not-connected-is-full-or-is-on-a-different-version).

## The `tether-fleet` command and its MCP server

| Option or variable | Default | What it does |
| --- | --- | --- |
| `--hub <origin>` | none | The hub to talk to. It overrides `TETHER_HUB_URL` and the saved origin. HTTPS only, except for a loopback address. |
| `TETHER_HUB_URL` | none | The hub's origin, when `--hub` is not given. |
| `tether-fleet login <origin>` | none | Checks `TETHER_HUB_API_TOKEN` against the hub and saves only the origin, in `$XDG_CONFIG_HOME/tether/fleet-origin` (`~/.config/tether/fleet-origin` without it). The file must be yours alone. `logout` forgets it without revoking any token. |
| `TETHER_HUB_API_TOKEN` | none | The API token the command uses. Read once, then removed from the command's environment. Never accepted as an argument. |
| `TETHER_HUB_RUN_TOKEN` | none | A separate Build write token with which `flow run` records its results. Without it a run is not recorded. |
| `TETHER_FLEET_SESSION` | set by `tether-fleet run` | The ID of the held device session, given to the test command that `run` starts. |
| `--json` | off | Prints machine-readable output. |

The external test runner (`tether-fleet run` and `flow run` over an external command) removes `TETHER_AUTH_TOKEN`, `TETHER_HUB_API_TOKEN`,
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
| `--allow-installs` | Installing builds. |
| `--allow-clear-state` | Clearing an app's data. |
| `--share-live` | Sharing the live view with the run's viewers. |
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
| `--share-selectors`, `--share-screenshots`, `--share-video`, `--share-live` | off | What the recorded run shares. `--share-video` needs `TETHER_HUB_RUN_TOKEN`. |

See [Flow runs](fleet-runs.md) and [The `tether-fleet` command](fleet-cli.md).

### The `doctor` command

`tether-fleet doctor [ios|android|hub|net-filter|worker]` checks the host without starting devices.
`doctor hub --hub <origin>` asks `/healthz` over HTTPS within 8 seconds, with no credentials and
no redirects. A warning leaves the exit status 0; a failure makes it 1. See
[Check a host locally](fleet-cli.md#check-a-host-locally).

## Fixed limits

None of these can be changed.

| Limit | Value |
| --- | --- |
| Connections the hub holds at once | 4096 |
| Time a client has to send its request headers | 20 seconds |
| Time a Mac has to answer a request passed on to it, and to send `config.json` | 30 seconds |
| Size of an API request body | 4 KiB |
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
| Devices waiting in a Mac's queue; per account | 32; 4 |
| Inspections at once across the hub, counted once the Mac says the device is ready | 8 |
| Inspections at once per Mac, counted from when the hub asks the Mac, including devices kept while the Mac lets them go; per Mac that stalled in the last minute, plus one for each success let in since | 4; 1 |
| Time from the hub's first request to a Mac in an inspection before the inspection's end can count as a stall | 3 seconds |
| Inspections waiting for their Macs to answer, across the hub | 4 per connected Mac |
| Time to wait for a Mac to let an inspected device go; time a device is kept after the hub closes an inspection mid-request | 10 seconds; 5 seconds |
| Run videos: the grace after a run; total size; highest chunk number; size of a chunk | 120 seconds; 100 MiB; 10,000; 8 MiB |
| Run reports: silence after which a run counts as lost; time without an update after which a run is ended; runs without a build are removed after | 180 seconds; 24 hours; 7 days |
| Review hook destinations | 32 |
| Review hook retries; how long they continue; timeout of one | 15 seconds, 1, 5, 30 minutes, 2 and 6 hours; 24 hours; 10 seconds |
| Devices a Mac reports | 500 |
| Addresses in a forwarded chain the hub reads | 16 |
| Invitation link lifetime; reset link lifetime | 7 days; 2 hours |
| Account sessions; kept per account | 7 days; 20 |
| Shared invitation sessions; open at once per invitation | 30 days; 100 |
| Failed sign-ins before a block; longest block | 5; 15 minutes |
| API tokens per account | 100 |
| Time to resolve the hub's name on a Mac | 10 seconds |

See [Security](fleet-security.md#limits-against-abuse) for what the limits on sign-ins and uploads
protect against.
