# The `tether-fleet` command

Use `tether-fleet` on a Linux or macOS runner to talk to an existing [fleet hub](fleet.md).
It needs neither Xcode nor the Tether app, daemon, local MCP helper or `tether` executable.
The Macs in the fleet still host the devices. Use `tether` for local work and `tether-hub` or
`tether hub` to run the server.

For [cloud agents](fleet-cloud-ios.md), `builder local` runs a reviewed project check on the
connected machine. Xcode builds and `builder serve` require a Mac. Use `builder setup`
on the Mac, `builder check` on the agent, then `builder request`, `builder status` and
`builder cancel` from either Linux or macOS. `tether-fleet instructions cloud` includes
the setup and recovery steps. Use `tether-fleet instructions cloud --export-skill DIR` to create
`DIR/tether-cloud` with the guide, references and check script. This works offline and refuses to
overwrite an existing folder.

## Install

On an Apple silicon Mac, the standalone package of releases after 0.6.1 includes `tether-fleet`
next to `tether`, so `brew install tether` from the `ldakhoa/tether` tap puts it on `PATH`, and
`npx @tether-cli/tether tether-fleet <command>` runs it without installing anything. See
[standalone setup](../Tools/tether-distribution/README.md). If `tether-fleet --version` is not
found after installing, the package is 0.6.1 or older: build the client as below.

On Linux, download the [universal package](fleet-hub.md#install-on-linux) for x64 and ARM64.
For CI or a worker service, install just the native, statically linked executable from it.
The top-level `bin/tether-fleet` is a launcher that needs the rest of the package.
Choose a [release](https://github.com/ldakhoa/tether/releases) with the universal archive
and enter its version without the leading `v`.

```sh
(
  set -eu
  printf 'Release version: '
  read -r version
  case $(uname -m) in
    x86_64) arch=x64 ;;
    aarch64|arm64) arch=arm64 ;;
    *) echo "Unsupported processor" >&2; exit 1 ;;
  esac
  archive=tether-$version-linux.tar.gz
  base=https://github.com/ldakhoa/tether/releases/download/v$version
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
  cd "$work"
  curl -fsSLO "$base/$archive"
  curl -fsSLO "$base/SHA256SUMS"
  awk -v file="$archive" '$2 == file' SHA256SUMS | sha256sum -c -
  tar -xzf "$archive" "$arch/bin/tether-fleet"
  mkdir -p ~/.local/bin
  install -m 700 "$arch/bin/tether-fleet" ~/.local/bin/tether-fleet
  ~/.local/bin/tether-fleet --version
)
```

The program checks the hub's certificate against the system's certificate store. A minimal
container image may have none: install its CA certificates package (`ca-certificates` on Debian).

For an Intel Mac, an older release, or to build what is not released yet, build the client alone.
With a Rust toolchain and a C compiler, run one of these from the repository root:

```sh
make install-fleet-cli                    # ~/.local/bin/tether-fleet (override PREFIX if needed)
cargo install --locked --path Core/crates/tether-fleet
```

`make fleet-cli` builds `build/fleet/bin/tether-fleet` without installing it. To ship the binary
to another runner with the same OS and architecture, `make package-fleet-cli` also uses Node.js
to collect dependency notices and produces `build/tether-fleet-<target>.tar.gz`. Extract it and
put its `bin` directory on `PATH`. `tether-fleet --version` does not contact the hub.

To package just the client for an Intel Mac from another Mac, run:

```sh
rustup target add x86_64-apple-darwin
make package-fleet-cli FLEET_TARGET=x86_64-apple-darwin
```

This builds `build/tether-fleet-x86_64-apple-darwin.tar.gz` with a separate staging directory,
leaving `build/fleet/bin/tether-fleet` native. To host devices instead, see the
[standalone Intel host](standalone.md#intel-macs).

## Save or inspect a worker baseline

Use [`tether-fleet baseline create`, `list` and `show`](fleet-disposable-workers.md#save-a-versioned-baseline)
for versioned device recipes on the worker host. `tether-fleet baseline prepare` and `save` keep
[a device you set up](fleet-disposable-workers.md#save-a-device-you-set-up), so that every worker starts
from its own copy; `check` and `remove` [look after both kinds](fleet-disposable-workers.md#check-and-remove-baselines).
Each accepts `--json`. These commands work without hub access. `prepare` and `save` need a Mac, `save`
asks before it saves (`--yes` answers), and `remove` changes nothing without `--apply`.

`tether-fleet baselines` lists what the hub's connected workers offer. With an administrator token,
`tether-fleet admin baselines` adds the Macs that have each version, and `tether-fleet admin baselines
remove shop@1 --host NAME --apply` [has a Mac's pool remove one](fleet-disposable-workers.md#remove-a-version-from-another-computer)
where its workers file allows that.

## Supervise disposable workers

`tether-fleet worker check|setup|run|status|forget|recover|empty <workers-file>` keeps a Mac's
disposable devices ready from one private file, one worker process per device. Each accepts
`--json`; `recover` and `empty` change nothing without `--apply`, and both work beside a running
supervisor. `worker run` exits with 13 when a drain leaves a worker running or a slot parked.
`worker status` also names the [kinds learned from bookings](fleet-disposable-workers.md#kinds-learned-from-bookings)
and why each is there; `worker forget` clears them and the learned counts. See
[One supervisor for a Mac's workers](fleet-disposable-workers.md#one-supervisor-for-a-macs-workers)
and [A parked worker slot](fleet-operations.md#a-parked-worker-slot).

`tether-fleet join` puts a Linux machine, or a Windows PC through WSL 2, in a fleet with the link an
administrator gets for it, and sets up the workers by itself:
[Join with one command](fleet-disposable-workers.md#join-with-one-command).

On [a Linux machine](fleet-disposable-workers.md#workers-on-a-linux-machine) the same commands keep
Android emulators ready. The supervisor starts one `tether-fleet worker serve` per device there;
`tether-fleet worker serve --help` lists its options. `tether-fleet service
install|status|start|stop|restart|logs|print|remove` runs the supervisor as a service of this user;
see [Workers of a Linux machine](fleet-operations.md#workers-of-a-linux-machine).

`tether-fleet update --check [--json]` shows the installed version, the latest release and the
last update. `tether-fleet update [--version <x.y.z>] [--now] [--json]` updates the Linux user service
from the release archive, using the latest release by default. It waits for agents to finish unless
you pass `--now`, which ends their holds. To allow a hub administrator to start the same update, see
[Linux worker updates](fleet-operations.md#linux-worker-updates).

## Check a host locally

```sh
tether-fleet doctor ios --json       # Xcode and iOS tools, optional filter
tether-fleet doctor android          # SDK, image and device checks
tether-fleet doctor android --serve  # can this machine serve emulators without the app?
tether-fleet doctor hub --listen 48641 --json  # only the local hub port
tether-fleet doctor hub --hub https://fleet.example.com --json
tether-fleet doctor worker --state-dir "$STATE" --json
tether-fleet doctor workers ~/FleetWorkers/workers.json  # a pool against its records
tether-fleet doctor net-filter       # require a working filter, skip the hub port check
tether-fleet doctor service --json   # the services `tether service` installed
```

`tether-fleet doctor` checks Android on all supported systems and iOS on macOS. Specify a
platform on a single-platform host: an iOS-only Mac without the Android SDK fails the combined
check. This is not a prerequisite for remote clients.

A wrong argument exits with code 2 and three lines: what was wrong (an unknown check or option,
a missing value, an option given twice, or options that cannot go together), the form to type
for that check, and a pointer to `tether-fleet doctor --help`. The message never repeats the
values you passed. `tether-fleet doctor worker --help` shows the worker check's help.

For a shared host or dedicated worker, run `doctor worker` as its macOS user. Set
`STATE` to the absolute path passed to the daemon's `--state-dir`.
Use the existing private directory. A missing, linked or non-private
directory fails. The command reports `worker_state`, `emulator_cleanup`,
`simulator_cleanup` and `shared_cleanup` in the JSON `common` group when the directory
can be inspected. It exits 1 if `FleetAVDs` exists, the private
`FleetDevices` set contains a pending marker or UUID entry, `FleetSeed` exists
(a worker is copying a saved device, registering its apps or left a copy behind), or inspection
fails. With `--pool-slot` it also reports `baselines`, a warning when a baseline of
that pool no longer fits this Mac. The shared check also exits 1 if `FleetShutdown` contains any entry
or cannot be verified as a directory owned by this user with mode `0700`.
A missing directory counts as no markers. The check reads directory entries
without opening markers or reporting device identifiers. Active sessions can
hold markers. A clear snapshot cannot prove that the guest stopped or that
you selected the correct state directory.

For a [local capacity pool](fleet-disposable-workers.md#limit-simultaneous-disposable-workers),
use [pool status, drain and resume](fleet-disposable-workers.md#drain-a-local-worker-pool)
to manage admission locally. To check retirement, match the worker generation
in your daemon log to its numbered slot.
For example, if `pool_slot` was `1`, include the slot in the same check.

```sh
tether-fleet doctor worker --state-dir "$STATE" --pool-slot "$pool/1" --json
```

With this option, `pool_slot_cleanup` fails if the selected slot has an
occupancy marker or the private pool or slot cannot be verified. This
can catch an interrupted startup even before guest creation. If the selected
slot is empty, doctor also checks the other numbered slots in that pool.
A marker matching the original state and marker directories blocks the
check even after a slot was renumbered. Unrelated workers can occupy
other slots. Linked or inaccessible slot directories prevent verification.
Missing or damaged metadata may hide a relationship to a different slot.
A slot can be reused by a later generation, so check
the current logs and verify the state directory belongs to that worker.
When the marker metadata matches the state directory, slot number and
original slot and marker directories, `pool_slot_cleanup.worker_generation`
identifies the recorded generation in the corresponding JSON check.
The check still fails while the marker exists. A mismatched state directory,
old marker, changed filesystem identity or unreadable attribute leaves the
generation unknown. Keep the slot closed until you can establish ownership
and guest exit independently. Without the option, doctor checks only the
state directory.

The check reads directory metadata and simulator entry names only.
It does not contact the hub, take a lock or invoke device tools. Exit 0
means no such markers were observed at that instant. Verify process exit,
device inventory and ownership [before recovery](fleet-sessions.md#recover-a-shared-device-after-interrupted-shutdown). The daemon
rechecks its own admission conditions independently.

### Compare a worker pool with its records

```sh
tether-fleet doctor workers ~/FleetWorkers/workers.json
tether-fleet doctor workers ~/FleetWorkers/workers.json --json
```

looks at every slot of a [supervisor's](fleet-disposable-workers.md#one-supervisor-for-a-macs-workers)
workers file and says where the devices in the pool's private folders and the supervisor's records
do not agree. Run it on the machine that hosts the devices, as the account of the supervisor, which
may run meanwhile. Each finding says what is there and what to do next, with the full command:

| Check | Status | What it found |
| --- | --- | --- |
| `slot_parked` | fail | The slot is parked. The message has the reason, what is left on the slot and the `tether-fleet worker recover` command for it. |
| `slot_unexpected` | fail | A free slot, or one that is open and has made no device yet, holds a device or other traces that no record knows. `worker recover` takes parked slots only, so this one is yours to look at and remove. |
| `slot_without_device` | fail | A ready or held slot has no device, another one than its worker made, or more than one. |
| `device_foreign_state` | warning | The slot's device runs although it should wait unstarted, or is stopped although it should be started: something other than Tether did that. The message says how to clear the slot with `worker recover`. |
| `slot_lost` | fail | A slot is in use in its record, but no worker and no supervisor runs. |
| `slot_beyond_total` | fail, or warning while a worker runs there | A slot above `limits.total` still holds something. |
| `slot_stalled` | warning | A phase takes much longer than usual (`limits.stalled_after`, `limits.stalled_factor`). |
| `slot_unfollowed`, `slot_unknown`, `slot_in_use` | warning | A process runs on the slot that the supervisor does not follow. |
| `pool_record_damaged` | fail | A pool slot is marked occupied without a record Tether can read. |
| `pool_record_foreign` | warning | A worker of none of this file's slots occupies a pool slot. That is right when several share the pool. |
| `pool_entries` | warning | The pool folder holds things that are not Tether's. They are counted, not named. |
| `simulator_sandbox` | ok, warning or fail | Only for a file with [simulators in a sandbox](fleet-disposable-workers.md#simulators-in-a-sandbox). Fail: this Mac lacks the library or cannot compile the profile. Warning: the slot's last simulator was not in its sandbox, and why. |
| `workers_file`, `pool`, `pool_records` | fail | The workers file, the pool or its records cannot be read. |

`supervisor` says whether one runs, and `slots` lists the slots that fit their records. The check
opens and lists folders and asks `ps` which simulators and emulators run. It changes nothing, starts nothing
and does not contact the hub. While a supervisor runs, a difference is looked at again after two
seconds, at most twice, so that a device that is just being made or removed is not reported. The
[saved devices](fleet-disposable-workers.md#save-a-device-you-set-up), preparations and recipes in
a pool belong there. Exits 1 when a check fails.

### The platform checks

`tether-fleet doctor ios` checks the system Xcode selection, first launch, `simctl` and the
availability of iOS runtimes. No available iOS runtime is a failure. If a runtime is available
but it is too old for lean and slim boots or has no configured simulator, the check warns.
It also warns about a runtime with no shared cache on this Mac (its simulators use several
times the memory and start more slowly) and names the command that builds it.
A missing or inactive network filter also warns. Use `doctor net-filter` instead to require
the filter for offline tests. On Linux the iOS section only warns that a Mac is needed.

`tether-fleet doctor android` checks the local JDK, Android SDK command-line tools, adb,
emulator, aapt, system image and virtual device configuration. It does not run SDK tools,
start adb or boot anything. A missing image or device is a warning, not a failure. On Linux
this checks the SDK, and asks the system's loader whether the machine lacks a library the
emulator needs (`emulator_libraries`); hosting devices for people still takes a Mac. With
`--serve` it says instead whether this machine, Linux included, could serve emulators itself: see
[An Android worker without a Mac](fleet-configuration.md#an-android-worker-without-a-mac).

The common checks use `--listen`, then `TETHER_HUB_LISTEN`, then `127.0.0.1:48640`.
Pass the same address as `tether-hub serve` (a port alone means IPv4 loopback). Use
`doctor hub` for this check alone. A free port or an already running Fleet hub passes.
On a busy loopback port, doctor requests `/healthz` with a one-second timeout, without
credentials or redirects. A healthy reply without the Fleet marker warns, as older hubs
may omit it. An unrelated or unresponsive service fails. Wildcard addresses are checked
on loopback only; specific non-loopback addresses are skipped with a warning.

To check access from a teammate’s machine, use `doctor hub --hub <origin>`.
This explicit option replaces the port check. It ignores saved origins and
`TETHER_HUB_LISTEN` and cannot be combined with `--listen`. It uses system TLS
trust, accepts plain HTTP only on loopback and sends no credentials.
It expects HTTP 200, a single `X-Tether-Hub: ok` header and the Fleet health
body at `/healthz` within eight seconds. Redirects and missing markers fail.
A failed TLS handshake says whether the certificate comes from an authority
this machine does not trust, has expired or is not valid yet, or is not issued
for the host name, and what to do about it; see
[a private certificate authority](fleet-operations.md#a-private-certificate-authority).
If an access gateway requires sign-in even for health checks, verify its
routing with the operator. A passing health check still leaves login,
WebSocket upgrades and device interaction to verify.

The platform checks also look for Node.js in standard system and Homebrew locations on `PATH`.
Node.js 22.18+ is only needed to build the web client from source, so this is advisory.
`--json` prints `ok` and the `common`, `ios` and `android` check lists. Unchecked sections
are `null`. Each check has `id`, `status` (`ok`, `warning`, `fail`) and `message`. Both forms
exit 1 for failed checks and 0 otherwise. No hub URL or credentials are needed.

### Check and repair the services

To see how desktop login affects a Mac, run `tether-fleet service availability --example`.
Add `--json` for structured output. These [offline examples](fleet-operations.md#what-can-run-before-login-on-a-mac)
show when the hub, workers, Simulator, streams and approvals can be available. They do not
check or change any service.

`tether-fleet doctor service` checks the hub, Mac and workers services of this user, as
[`tether service`](fleet-operations.md#start-at-login) installed them. Besides what
`tether service status` says, it fails on:

- a unit, state folder, token file or log that others can read or write, or that belongs to
  another user or is a link;
- a Mac service whose socket the Tether app serves, or a socket file left by a process that is
  gone;
- a service that is stopped, or broken because its program is gone.

On a Linux machine that systemd does not run, such as a WSL distribution without it, no service can
run. The check says so with what turns systemd on, as a failure when a service is installed.

It warns about a program path that changes with the next upgrade (a `Cellar` or `/nix/store`
folder), a unit edited since Tether wrote it, a service that runs an older program than the one
installed, and, on macOS, an `fseventsd` that uses more than 1 GB of memory, which slows every file
watcher (it only says so; a restart of the Mac clears it).

`tether-fleet doctor --fix` offers the repairs it can make, one question each, showing exactly what
it will do, and checks again afterwards. Name checks to limit it: `--fix permissions`, `socket`,
`program` or `service`. `--yes` makes them without asking. The repairs are a closed list, and none
loses anything:

| Check | Repair |
| --- | --- |
| `permissions` | Sets `600` on Tether's own file or `700` on its own folder: that one path, never through a link, never another user's, never into a folder. |
| `socket` | Removes a socket file nothing answers on, whose process is gone. |
| `program` | Points the unit at the program's path now, found on `PATH`, and restarts the service. Only for a unit Tether wrote and nobody edited. |
| `service` | Starts a stopped service. |

It never installs anything, deletes state, devices or logs, or changes a system setting. Exits 1
while a check still fails.

## Prepare host tools

Use a local terminal. Setting `CI` or redirecting either stdin or stdout lists missing steps
without installing anything. SSH is refused. Setup reports `SETUP COMPLETE` (exit 0) or
`SETUP INCOMPLETE` (normally exit 1). The filter installer has [additional exit codes](simulator-network.md#update-recover-or-remove).
Apart from `setup agent`, these local commands do not accept `--hub`, and only `doctor` accepts
`--json`.

`tether-fleet setup` selects iOS on macOS, and Android where the SDK already contains `adb`.
In a local terminal it asks whether to add Android if `adb` is missing. Use an explicit
platform to skip detection. With no target there is nothing to do and setup exits 0.

### Android

`tether-fleet setup android` checks `ANDROID_HOME`, `ANDROID_SDK_ROOT` and the default SDK
location (`~/Library/Android/sdk` on macOS, `~/Android/Sdk` on Linux). It prefers an SDK
with the emulator. Set `JAVA_HOME` if it does not find a JDK. On a Mac with Homebrew, it can
offer to install a JDK and the SDK command-line tools. Otherwise install them first. Only
approve tools from a trusted SDK and JDK. Setup offers to run `sdkmanager` for missing
components, including an API 35 Google APIs image if no native image is installed. Review
licenses in the SDK manager.

After finding the tools, setup can show and append `ANDROID_HOME` and `PATH` exports to
`~/.zshrc` or `~/.bashrc`. This has a separate confirmation and is optional. It skips custom
zsh configuration directories and does not replace existing Android settings or follow profile
links. Open a new shell to pick up the exports. For other shells, add `platform-tools`,
`emulator` and `cmdline-tools/latest/bin` under the SDK directory to `PATH` yourself.

When the AVD directory is empty, setup offers to create four stopped devices: `Tether-Compact`,
`Tether-Phone`, `Tether-Large` and `Tether-Tablet`. It selects the newest native phone image
from the standard Google APIs, Play Store and default packages. It respects `ANDROID_AVD_HOME`,
then `ANDROID_EMULATOR_HOME/avd`, `ANDROID_USER_HOME/avd` and `~/.android/avd`. Existing
registrations and device folders, even broken ones, prevent automatic creation. After a partial
failure, check Device Manager. Setup does not remove, replace or start a device. Unlike
`doctor`, Android setup needs a configured device and a phone image to report completion.

### iOS

`tether-fleet setup ios` offers to open the App Store for Xcode, select Xcode in Applications
(an administrator change), open Xcode for license review and first launch, and download an
iOS runtime if missing. It rechecks the tools after each change and never boots a simulator.
For audio, grant permission when using sound in a session, not to the setup command.

Setup also checks [Tether Network](simulator-network.md). A missing filter counts as incomplete
for setup, even though normal sessions do not need it. Use `tether-fleet migrate net-filter` to
install or update only the filter from the signed app in Applications. Installation and upgrades
require confirmation at that Mac and can briefly interrupt connections.

### Connect a coding agent

`tether-fleet setup agent <client>` shows the change to the MCP configuration and skill folder of
`claude-code`, `codex`, `antigravity`, `cursor` or `vscode`, and makes it with `--write`; `json`
prints an entry for another client. It takes `--hub` (else the saved one), the switches of
`tether-fleet mcp`, `--token-file`, `--scope user|project`, `--remove` and `--json`. No token is
written. It also runs over SSH and in scripts. [Connect an agent](fleet-agents.md#3-connect-an-agent)
lists the files and what it refuses.

## Manage iOS runtimes and Android images

`tether-fleet component` works on this Mac only and needs no hub.
[Adding and watching Macs](fleet-macs.md#ios-runtimes-and-android-images) explains it, and how a hub does
the same on many Macs.

| Command | What it does |
| --- | --- |
| `component list [--platform ios\|android] [--json]` | Lists what is installed, its size, whether Tether installed it and when, and how many devices use it. |
| `component install ios <version>` | Installs an iOS runtime, such as `26.0`. |
| `component install android <level> [--tag <tag>]` | Installs an Android image, such as `35`. The tag is `google_apis` unless you give `default`, `google_apis_playstore`, `aosp_atd` or `google_atd`. |
| `component remove ios <version>`, `component remove android <level> [--tag <tag>]` | Removes one that Tether installed and no device uses. Needs `--yes`, or `--dry-run` to only look. |

`install` also takes `--timeout` (5 minutes to 6 hours, waiting included; 20 minutes without it)
and `--accept-android-licenses`. Progress goes to stderr and the result to stdout. `--json` prints
one object and no progress: a success to stdout, a failure to stderr
([Exit statuses](#exit-statuses)). Installed already is a success. Control-C stops the installer.

## Connect

Choose **Settings → Tokens → New token** on the hub. Viewers can create read-only tokens.
Developers, QA and administrators can also choose build write or device control. Only
administrators can connect a Mac. The form starts at read-only and 30 days; a token can last 1 to
365 days or not expire. Filter by name or expiration to review tokens due within seven days.
Revoking a Mac token disconnects that Mac.

Supply the API token as `TETHER_HUB_API_TOKEN`
through a secret manager or masked job variable. Never put a token in arguments or a URL.
Or keep it in a file only you can read (`chmod 600`) and name the file with `--token-file` or
`TETHER_HUB_API_TOKEN_FILE`: a long-running command then picks up a replaced token by itself
([which one wins](fleet-configuration.md#the-tether-fleet-command-and-its-mcp-server)).
On a Mac that lends its devices with [`tether lend`](fleet-lend-and-borrow.md) no variable is needed:
the address and a device control token for that hub are saved.
Use an HTTPS origin without a path, credentials, query or fragment. Plain HTTP works only on
loopback. The client verifies TLS and does not follow redirects.

```sh
tether-fleet login https://fleet.example.com
tether-fleet builds list --limit 5
tether-fleet runs list --status failed --failure-kind product --json
tether-fleet runs list --context release/ios --flow Checkout --flow-failure-kind environment
tether-fleet runs list --flaky true --flow Checkout
tether-fleet runs list --has-selector-patch true --flow Checkout --json
tether-fleet logout
```

`--failure-kind` checks the run as a whole. `--flow-failure-kind` matches individual
failed flows, even before the run finishes. Both accept `product` or `environment`.
Use both to find a run with one overall cause and a flow with another. `--context`
matches part of a branch, commit, app name, author or run ID. The corresponding
MCP `list_runs` parameters are `failureKind`, `flowFailureKind` and `context`.

`--has-selector-patch true` finds a failed flow with a selector patch validated by
the hub. Text-only suggestions do not count. In **Runs → Filters**, choose **With selector patches**
and follow **Review selector patch** to the first matching step. The API uses
`hasSelectorPatch=1` or `0`. MCP `list_runs` accepts the boolean `hasSelectorPatch`.
Positive matches include `selectorPatchTarget` with zero-based `flow` and `step` positions.
Use the run detail to read the actual suggestion.

The flow name and flow cause narrow the set of flows checked by both boolean filters.
When both are true, one flow must match both. A false value excludes any run with
that property in the selected set. A run without a patch may still have failed, for
example when the runner kept suggestions local.

`--flaky true` finds runs where at least one matching flow passed on retry.
`--flaky false` excludes those runs; it does not imply a pass. With `--flow`, only
matching names count for this filter. Counts still describe the entire run, and
retry recoveries still fail CI. With a flow cause selected, the flaky filter
checks only flows with that cause. Flaky recoveries count as product failures
for filtering. The JSON `failureGroups` separates them from other product failures
and gives a count and zero-based first flow index for each group.
MCP `list_runs` accepts the same `flaky` boolean.

`login` checks that the token can read the library before saving **only the origin** in
`$XDG_CONFIG_HOME/tether/fleet-origin` (default `~/.config/tether/fleet-origin`). Keep the
token in the environment for each invocation. `logout` removes that file, not the token on the
hub or any environment variable. A failed login leaves the previous origin unchanged.

### Sign in through the browser

Instead of making a token in Settings and copying it, let a signed-in member give one to the
command line:

```sh
tether-fleet login https://fleet.example.com --browser --token-file ~/.config/tether/fleet-token
```

It prints the page's address and a code, on standard error. Open the page on any computer, sign in,
type the code and choose **Check code**. Compare the address and time with your request.
Anyone can choose the name shown. Deny the request if you do not recognize it. Choose the
access and lifetime, then **Approve sign-in**. A pool choice tells the operator where to grant
access once the token is made. The command waits for that, up to
10 minutes, writes the token to the file and saves the origin as above. From then on pass the same
`--token-file`, or set `TETHER_HUB_API_TOKEN_FILE`. An existing file is replaced only when it is
private, yours, and holds a token or nothing.

- `--print` prints the token once on standard output instead, for a secret manager. One of the two
  is needed, and nothing else ever holds the token: if it gets lost on the way, revoke it in
  Settings and start again.
- `--name "Build machine"` is what the page and the list of tokens call this command line. Without
  it that is `tether-fleet on Linux` or `tether-fleet on macOS`; the computer's name is not sent.
- `--json` prints the page and the code as one JSON line on standard error, and the result on
  standard output, without the token unless you pass `--print`.
- The command says whose account it was signed in to. If that is not you, somebody else typed the
  code: delete the file and start again.

A hub from before this, or one whose operator turned it off, says so at once.

Using a password reset link signs the member out and revokes their tokens. In **Settings →
Team**, administrators can filter members by name, email or role, then choose **… → Reset
password** beside a member. Check the email before confirming. Administrators can cancel
an unused reset under **Pending links** without interrupting
existing sessions or CLI tokens. A new link replaces the previous one. Changing the member’s
role also invalidates any pending reset, even if their previous role is restored later.

In CI, skip login. Set `TETHER_HUB_URL` in trusted job configuration or pass `--hub <origin>`.
An explicit origin takes precedence over the environment, then the saved origin. Never let
an untrusted change choose where a job sends credentials. No connection falls back to the
local Mac, `TETHER_DEVICE`, a local MCP socket or a `tether connect` profile.

| Task | Token in `TETHER_HUB_API_TOKEN` |
| --- | --- |
| Login, list builds or runs, read-only MCP | View access |
| Upload a build | Build-write access |
| List eligible devices, run flows or use MCP device tools | Device control, with [Mac opt-in](fleet-device-control.md#control-a-virtual-device-from-an-agent) |
| Check or import flows offline | None |

### Check a token

```sh
tether-fleet whoami
tether-fleet token status --hub https://fleet.example.com --json
```

Both print what the hub knows of the token in use: whether it controls devices or only reads the
library, when it expires, the Macs its pools name, the hub's limits and the hub's version. The hub
must be newer than version 0.7.0; the command says so when it is not.

### Through an access proxy

When an access proxy in front of the hub admits programs by service token, put its headers in a
JSON file only you can read and name the file in `TETHER_FLEET_HEADERS_FILE`:

```sh
chmod 600 ~/.config/tether/fleet-headers.json
export TETHER_FLEET_HEADERS_FILE=~/.config/tether/fleet-headers.json
tether-fleet doctor hub --hub https://fleet.example.com
```

`tether-fleet`, its MCP server and `flow run` send them with every request and WebSocket to the
hub, and to nothing else. `doctor hub` sends them with its health check and names them, never
their values. See [Service headers](fleet-proxy.md#service-headers-for-macs-and-programs).

### Through a network's own proxy

On a computer that reaches the internet only through an HTTP proxy, as in many company networks and
cloud containers, `tether-fleet` uses the proxy that `HTTPS_PROXY` names:

```sh
export HTTPS_PROXY=http://proxy.example.com:3128
tether-fleet doctor hub --hub https://fleet.example.com
```

`tether`'s commands for a hub or another host and a Mac's link to its hub do the same. See
[Out through a forward proxy](fleet-proxy.md#out-through-a-forward-proxy) for the other variables
and what the proxy has to allow.

## Sign-in proxy commands

`tether-hub` (or `tether hub`) checks and manages
[sign-in through a proxy](fleet-proxy.md#sign-in-through-your-companys-sign-in-proxy), on the hub
machine, with the hub's `--state-dir`:

| Command | What it does |
| --- | --- |
| `sign-in-proxy check` | Reads `sign-in-proxy.json`, prints what it says, and for an `admin` rule whether it needs `email_verified` in the token, then fetches the keys once and says how many it found, or fails and says why there are none. |
| `sign-in-proxy test < token.txt` | Checks one token from standard input (a bare token, or `Bearer …`) against the file and the keys, and says whose it is, when it expires and what the hub would do: which account, invitation or rule lets the person in, or the `reason` it would refuse them with. It never prints the token. |
| `sign-in-proxy link <email> <subject>` | Links the account with this email to the sign-in with this subject from the configured issuer, also for an administrator. |
| `sign-in-proxy unlink <email>` | Removes that account's proxy sign-ins and, within seconds, ends the sessions they opened, also when you link another sign-in at once. Its next proxy sign-in links by email again, unless the account is an administrator's. |
| `sign-in-proxy list` | Lists the linked sign-ins, tab-separated, and how many removed people are remembered. |

The hub remembers up to 4096 removed people. Once that list is full, only invited people join
through the proxy, and the `new_people` rules let nobody in; the hub logs it.

## Upload a build

In the dashboard, **Builds → Upload Build** shows the hub’s file size limit.
During transfer, choose **Cancel upload** or press Escape to stop and keep your
file selection and labels. Once the browser has sent the file, **Stop waiting**
ends the wait for confirmation. The hub can still finish processing the build.
Check the library before uploading again if you stopped waiting or lost the connection.

In the upload job, supply a **build-write** token. The client streams one regular file up to
500 MiB. Use a simulator app in a `.zip`, `.tar.gz` or `.tgz` archive, a signed `.ipa` for
[real devices](fleet-builds.md#builds-for-real-devices) or an Android `.apk`. A hub or proxy can
impose a smaller limit. The hub checks the archive before accepting it.

```sh
tether-fleet builds upload Notes.app.zip --label staging --comment "Smoke test" --json
tether-fleet builds list --platform ios --page 0 --limit 10 --json
tether-fleet builds latest --app-id 7 --platform ios --label staging
tether-fleet builds latest --app-id 7 --platform ios --target device
```

An app can exist before its first build, so that a job knows its ID ahead. The first upload of
that bundle ID or package name goes to it, and a second app with the same one is refused:

```sh
tether-fleet apps create --name Notes --bundle-id com.example.notes --platform ios --json
tether-fleet apps list
```

The response includes the build `id` and `app_id`. Pass the build ID to the test job, **not**
the writer token. Use `--app-id`, `--version-name`, `--build-number` and `--status` to set
optional metadata. If the connection fails during an upload, check the library before repeating
it: the hub may have stored the file even if the response was lost.

`builds latest` prints only the newest build ID for the required numeric app ID and platform,
or its build object with `--json`. An optional `--label` matches exactly, including case,
across up to 10,000 recent builds. Use a consistent upload label for each branch. A missing
match is an error, not a fallback to another branch. For iOS it is the newest simulator build
unless you say `--target device`. Selection uses upload time, then build
ID, not version numbers. A completed review still needs reopening before a test run.

## Run and inspect tests

In the test job, supply a **device control** token. To publish reports, set a separate write
token in `TETHER_HUB_RUN_TOKEN`. Use `--no-record` to disable automatic reporting. Without the
token the run is not recorded, and before it starts the command says so on standard error (one
line that names `TETHER_HUB_RUN_TOKEN`; `--no-record` leaves it out); standard output and the
exit code do not change. The run still produces local results if the hub cannot store the
report: it says why on standard error and in the summary, keeps its exit code, and sets the
JSON report's `reporting` field (see [reporting](flows.md#run-on-a-fleet)). For local
validation use `flow check` without `--hub`.

```sh
tether-fleet flow check ./flows --json
tether-fleet devices list --json
tether-fleet flow run ./flows --build 42 --parallel 4 --junit results.xml --json
tether-fleet flow run smoke.yml --device 'Test Pixel' --no-record
tether-fleet runs list --build 42 --status failed --json
```

To narrow the device list, combine any of these constraints.

```sh
tether-fleet devices list --platform ios --kind simulator --model 'iPhone 17' --min-os 26 --max-os 26.3.1 --json
tether-fleet devices list --platform android --capabilities end_session,disconnect_grace
tether-fleet devices list --platform android --capabilities ui_tree,logs,foldable --json
tether-fleet devices list --platform android --form tablet --image-tag google_apis
tether-fleet devices list --baseline shop
```

The hub only issues agent revisions for simulators reporting iOS, iPadOS,
watchOS, tvOS or visionOS and emulators reporting Android. An unknown or
contradictory platform prevents a claim, even with a pinned ID.
Fleet agents can resolve, install and launch library builds by ID on iOS
and iPadOS simulators or Android emulators. A watchOS, tvOS or visionOS
simulator does not qualify for an iOS build by simulator kind alone.

`ios` includes iPadOS. `--model` matches the exact reported model, including case, or its
[key](fleet-device-control.md#what-the-mac-measures), such as `apple/iphone-17-pro`, which is the
same on every Mac.
OS versions compare numerically with inclusive bounds and zero-filled missing
components. For example, `18.10` is newer than `18.9` and `--max-os 18` means
at most `18.0.0`. A device missing required data is excluded. The supported
Mac features are `agents_only`, `single_use`, `manage_devices`, `end_session`, `transfer_session` and
`disconnect_grace`. Every requested feature must be present. A capability
does not grant permission to use it. Use `--json` to see model and capabilities.

Fleet chooses a device from the filtered list and never changes its OS version. The OS bounds
only narrow the list: a claim that carries an OS version is refused, and the hub does not
install or switch an OS to satisfy a request.

Device features apply to a single simulator or emulator. Combine them with
Mac features in the same comma-separated list. For instance, `single_use,ui_tree`
requires a disposable worker whose device reports accessibility tree support.
A device with missing features or no revision cannot satisfy a device feature
filter. Older Macs report no device features. A device may support more after
boot than the provider can confirm at discovery. For example, a native iOS
simulator can report `app_data` while stopped. Its display needs a live
session, so filtering on `display` would exclude it. `abi_arm64` marks an emulator on a Mac with
Apple silicon, which runs `arm64-v8a` native code only, and `abi_x86_64` one on a Linux machine
with an Intel or AMD processor whose image runs no ARM code. Both come from the same measurement as
the `abi` trait. `screen_h264` marks a device whose
[live screen](fleet-device-control.md#show-a-held-device-in-your-own-program) comes as H.264 and
not only as JPEG. Android requires a
configured hinge and a second display or display region for `foldable`.
`sandboxed` requires a [sandbox](fleet-disposable-workers.md#simulators-in-a-sandbox) on every
boot. A running simulator has passed this boot's check. A simulator that is off or still to be
created must pass before use. Apps can still reach the network.
See the [provider vocabulary](../Fleet/PROVIDERS.md#device-features).

Use `--capabilities agents_only` to restrict a job to automation hosts that
disable browser pairing and local MCP. These hosts can keep device state.
Use `--capabilities single_use` for a disposable worker that retires after
one lease. For example, to exclude developer devices from a parallel run, use

```sh
tether-fleet flow run flows/*.yaml --parallel 2 --platform android --capabilities single_use
```

Both filters require an updated Mac and hub that advertise the policy and
a device revision. A Mac switching modes must reconnect, invalidating the
old revision. If a named booking waits for the same simulator or emulator to return,
the hub checks the requested host capabilities again. A booking that requires
`agents_only` cannot continue on a Mac that returns in shared mode.
These are operator-reported policies. They do not attest to
the Mac's integrity or restrict who can claim a worker. Configure [device pools](fleet-device-control.md#restrict-device-control-by-pool) to limit
each credential. Without a filter, all compatible targets permitted by the hub remain eligible. A single lease
can run several files. For isolation between files, add
[`--reset device`](flows.md#a-new-device-for-each-flow): each file gets a new disposable device.

Both `tether-fleet flow run` and `tether-fleet run` accept `--kind`, `--model`,
`--min-os`, `--max-os` and `--capabilities` as additional constraints on the
initial selection. Other selection rules still apply. A mismatched `--session`
fails even if another device qualifies. On hubs that report a device
`revision`, both runners send it on each claim attempt. A change to the
reported name, kind, model, platform, OS or device features, a reported removal, or
a Mac reconnect invalidates the selection. A power-state change alone does
not. Older hubs lack this check. The hub can only detect changes it observes.

They also take `--pool` for a [group of Macs](fleet-device-control.md#name-groups-of-macs),
`--baseline name` or `name@version` for the baseline a disposable device starts from (a name means
its newest version, and `TETHER_FLEET_BASELINE` is used where the option is left out), `--form phone`
(or `tablet`, `foldable` and so on) for the form factor, `--image-tag google_apis` for the kind of
Android system image a disposable device was made from, and `--except`
beside `--service-tier lean` or `slim` for features to turn off as well. `--keep` and `--except` do
not go together. A device whose Mac cannot do what you ask is left out, and an older hub refuses
`--except`.

The MCP tool `list_devices` and HTTP `GET /api/v1/devices` accept the string
fields `platform`, `kind`, `model`, `minOs`, `maxOs`, `capabilities`, `form`, `imageTag` and
`baseline`. The list can include busy or hidden devices. Listing creates no hold. Older hubs may
ignore query parameters. The current CLI and MCP server recheck each result.

### See what could be made

```sh
tether-fleet devices catalog --platform ios --min-os 26
tether-fleet devices catalog --platform android --require 'device_location=us,abi=arm64-v8a'
```

`devices catalog` lists devices that do not exist yet: every model and installed system that a
disposable worker you may use could make a device of, with how many workers could (`workers`) and
how many of them have no device now (`open`). Distinct images and declared locations have their own
counts. It takes the filters of `devices list` and the `--require` traits of `devices explain`. The MCP tool
`list_devices` answers the same with `catalog: true`. A worker is in it only when its operator
[lets the hub have devices made](fleet-disposable-workers.md#slots-that-make-a-device-on-demand). To
get one, [book it with `--create`](#have-a-device-made). A system that is installed nowhere is not
listed: a Mac's operator [installs it](#manage-ios-runtimes-and-android-images), or a booking
[asks for it](#have-a-missing-system-installed). A hub from before the catalog is named as the reason.

### Follow a long MCP call

Fleet MCP callers can include `_meta.progressToken` in the parameters of
`tools/call`. While the call is pending, Fleet sends `notifications/progress`
with the same token, an increasing counter and a generic message. The first
update is due after one second and subsequent updates every five seconds.
These updates describe time spent waiting. They cannot confirm a device
action or predict completion. A missing update is never a reason to repeat
input. Omit the token for quiet operation.

### Check a request before claiming

Run `tether-fleet devices explain --platform android --capabilities ui_tree --json`
with a device control token. Use the same filters as `devices list`. Add
`--session ID --revision REV` to check one selection. In **Your tokens**, expand
**Check device readiness** on your device control token to check its pool.
The dashboard uses your signed-in account and the token ID. Never paste a token.

Fleet MCP with `--allow-devices` offers `explain_devices`. Like
`GET /api/v1/devices/explain`, it takes the list fields plus optional `sessionId`
and `revision` (requires `sessionId`). Read `status` even on a successful query.
Each visible row includes a reason and any missing requirements. `blockers` names everything that
stands in the way, each with a [code](fleet-api.md#codes) and whether waiting can help. `hosts` lists
the Macs of the token's pools, also one that left within a day (`host_offline`) or lost a platform
(`platform_unavailable`), and `slots` says how many devices the token and its account hold. When no
device meets the requirements, `available` lists the kinds there are, and `missingRuntime` whether no
Mac has the system version. `creatable` lists what a Mac could make instead, for a booking with
[`--create`](#have-a-device-made). When a Mac would first have to install the system, `downloadable`
says so, on how many computers, and in `missing` who does not allow it. The summary
prefers `ready`, then `busy`, then `unknown` and finally `incompatible`.
No visible target, a changed revision or missing fresh load under a load
limit means readiness is unknown. A cold device can be ready to claim.
Reported features describe support. Only the Mac can confirm availability
and approvals. A check never queues or boots a device. Claim with the returned
revision and handle refusal even after a ready response.

For an exact inventory check, add `--require 'abi=arm64-v8a,form=phone,metro=yes'`
to `devices explain`. Use the same string in the dashboard's **Device traits**
field, or as `require` in HTTP and MCP. Use public labels only. Supported label
keys are `form`, `abi`, `image`, `gpu`, `modelKey`, `retention` and `network`. An updated Mac
[measures](fleet-device-control.md#what-the-mac-measures) most of them. Use yes or no for
`metro`, `adb` and `play_services`. Use `tag=ci` for a [tag](fleet-macs.md#tags), once for each tag
the device must carry. Matching is case-sensitive. The JSON
report identifies the source and actual value for each requested trait.
Use `device_location=eu` or `device_location=us` for the worker's
[declared physical location](fleet-device-control.md#device-location). Repeat the requirement
when booking. Tags, network labels and storage policy are separate. Use `egress=system_proxy`
to check whether an Android emulator offers the proxy. You still need to turn it on.
`egress=all_traffic` is unsupported.
For example, use `--require 'image=android-35.google_apis.arm64-v8a'`
to match the exact Android catalog ID. A single-use worker can report
`workerImage` and the Android ABI directly, and a running one on a Linux machine
its `gpu` (`hardware` or `software`). For a required installed image,
check that the source is `connector` and pass the same session ID and
revision when claiming.
[Operator declarations](fleet-device-control.md#device-profiles) describe the
inventory at configuration time. Check on the device before relying on them.
They do not change automatic routing, enable a tunnel or establish isolation.

Use `isolation=single_use` to check the connector's single-use mode.
A disposable guest still runs on the host. A request for `isolation=host`
remains unknown without independent proof, and nothing meets `isolation=vm`: no
device has [a virtual machine of its own](fleet-disposable-workers.md#what-a-fresh-guest-is-and-is-not).
Stop on unknown requirements.

### Book by what you need

Say what the device must be, and the hub chooses it:

```sh
request=$(tether-fleet bookings new-id)
tether-fleet bookings create "$request" --platform ios --os-version 26.0 --tag ci --pool mobile --lease-seconds 600 --wait-seconds 120 --label "Nightly checkout"
tether-fleet bookings wait "$request"
tether-fleet device connect phone --booking "$request"
```

`create` takes the filters of `devices list` and `--os-version`, `--image` and `--require`. Every one
has to hold, and a device whose Mac says nothing about one does not match it. `--kind device` asks for a [lab's real phone](fleet-lab-phones.md); without it you
never get one. `--candidates ID:REVISION,ID:REVISION` takes the first free one of up to 15 devices
you chose from the list. A device that is running comes before one that has to start. A booking that
waits stands in line for every device that fits and takes the first that is free, never two.

When the last device that fits goes away, a booking with criteria waits on until its time is over,
since another one may come; its `code` says what it waits for. One with `--candidates` ends when none
of them is left. If nothing fits while every Mac is connected, `create` is refused at once.

If a booking waits for a particular device while its Mac is offline, the hub checks the device
against the original listing when the Mac returns. A replacement that reuses the same ID cannot
take its place. If the listing changes during that check, the hub looks again within the original
wait time. This also applies to each device you named with `--candidates`.

`--service-tier lean` with `--keep push` or `--except photos` books only a device whose Mac can run it
so. `device connect` starts the device in that tier once you hold it, never before. A device made
from a baseline keeps the tier it was saved with. An Android emulator has tiers where its Mac [offers
them](fleet-sessions.md#service-tiers-of-android-emulators). `--label` shows in your `bookings list`
and to the hub's administrators, up to 80 characters. Do not put a secret in it. `--retention none`
books only a device that is deleted afterwards, and
[nothing of it is kept](fleet-disposable-workers.md#book-a-device-that-leaves-nothing-behind).

`--booking-meta ticket=QA-1`, up to 8 times on `bookings create` or `device connect`, keeps your own
short pairs with the booking: a key of 1 to 40 letters, digits, `.`, `_` or `-` and a value of 1 to
80 printable characters. `bookings status` and `list` answer with them as `meta`, and the hub's
administrators see them beside the booking. Somebody you hand the booking to does not. They are not
`--meta`, which tells the operator's admission program about a request and is never kept. A hub
that takes them lists the feature `booking-meta`; with an older one the command says so and books
nothing.

These options need a hub with the feature `booking-match`, and `--retention` one with
`booking-retention`; with an older one the command says so and asks for nothing.

### Have a device made

```sh
request=$(tether-fleet bookings new-id)
tether-fleet bookings create "$request" --platform ios --model apple/iphone-17-pro --min-os 26 --create --lease-seconds 900 --wait-seconds 120
tether-fleet bookings wait "$request"
tether-fleet device connect fresh --booking "$request"
```

`--create` lets a Mac make a device when no free one fits. An existing device still comes first.
The hub picks the newest system that fits, on a Mac whose operator
[offers it](fleet-disposable-workers.md#slots-that-make-a-device-on-demand); `devices catalog` shows
what there is. When every slot is taken, the booking waits in line for one.

The booking is `preparing` while the Mac makes and boots the device, which can take several minutes;
`--wait-seconds` of `bookings create` counts only the wait before that. `creation` in the receipt says
how far it is. Then you have the usual 15 seconds to attach. The device is yours alone and is deleted
when the hold ends, or at once when you cancel. If it could not be made, the booking ends with
`create_failed` or `create_timed_out` (exit 11), and nothing is tried again for you.

`device connect NAME --create` does all of it in one command, and an agent passes `create` in the
`match` of `connect_device`. Add `--retention none` to have [nothing of it
kept](fleet-disposable-workers.md#book-a-device-that-leaves-nothing-behind) either. `--create` goes
neither with `--baseline` nor with a device you name, and needs a hub with the feature `booking-create`.

### Have a missing system installed

```sh
tether-fleet device connect old --platform ios --os-version 26.0 --create --allow-download --wait 1200
```

With `--allow-download` beside `--create`, a Mac may first install the system you name when no Mac has
it. Name one exact version, with `--os-version` or `--image`. It happens only if the hub and the Mac
[allow it for bookings](fleet-macs.md#for-a-booking), and never when something else fits, even something
busy. Without the option nothing is ever installed for a booking.

The booking stays `pending` with the code `component_installing`, and `download` in the receipt names the
system. This counts against your wait, so ask for a long one; the hub's `queue-wait-max` is five minutes
unless its operator raised it, while [`borrow`](#borrow-and-return) waits without an end. When the wait is
over (exit 11) the Mac goes on, and a later booking finds the system there. An installation that fails
ends the booking with the reason when no other Mac can do it: `install_failed` or `install_timeout`
(exit 1), or `insufficient_disk`, `licence_not_accepted` or `tools_missing` (exit 10). If somebody does not
allow it, the answer is `installs_off` (exit 10) and says who.

`flow run` takes no `--allow-download`, as it runs on devices that exist. Let `borrow` get the device
instead, or book it and run the flow with `device flow`. The option needs a hub with the feature
`booking-download`.

### Follow a booking

`tether-fleet bookings wait "$request"` returns once the booking has its device (exit 0), is over
(the [exit status](#exit-statuses) says how) or `--wait-seconds` have passed (exit 11). Without
`--wait-seconds` that is 300 seconds, and longer while a Mac makes the device: as long as the hub
allows for it, which the receipt says as `creation.limitMs`. With `--any-change` it returns at the
next change, such as another place in line, a renewal or the end. Interrupting it leaves the booking
as it is.

A program can listen instead: `GET /api/v1/bookings/{id}/events` sends
[each change as it happens](fleet-api.md#get-apiv1bookingsidevents), also that the time is nearly up
and that the device stopped. A listener that lost its connection goes on after the last event it
saw. The [Node client](../Fleet/Client/README.md) does this with `follow`. A program with many
bookings follows [all of its token's](fleet-api.md#get-apiv1bookingsevents) in one stream. Neither reading nor
listening keeps a booking alive.

### Hand a booking over

One process can book a device and another one use it, without the second one having your token:

```sh
tether-fleet bookings handover "$request" --allow files
TETHER_HUB_API_TOKEN="$secret" tether-fleet device connect phone --booking "$request"
tether-fleet bookings revoke-handover "$request"
```

`handover` prints a secret once. In place of a token it reads that booking and its events, attaches
it, uses the device, renews it up to its own limit and cancels it. It sees no other booking, makes
none and cannot be handed on. Files, ports, adb, commands, the live screen (`screen`) and egress stay
closed to it unless you name them in `--allow`, and an install needs the same approval as yours.

`adb` gives the other side a shell on the device, and nobody is asked about what runs there: it can
install apps, read what your apps stored and change the device until the hold ends. So can a command
with `commands`, which the Mac may ask about. Name either only for somebody you would give the device
itself, and put nothing in the device first that they should not see.

A booking has one connection to its device, whoever makes it. So hand it over before anybody
attached: whoever attaches first has the device, and if that is you the secret stops working. It
also ends with the booking, with your token and when you make another. `revoke-handover` ends it, and
the hold too if the other side has the device. The other side has the usual 15 seconds to attach once
the booking is `reserved`, so hand over while it still waits, or start the other side first.

### Recover a reservation

Node runners can use the [typed client](../Fleet/Client/README.md) to
check requirements and manage the same token-scoped bookings.

For a pinned device, save an ID **before** requesting it. Use the session ID
and revision from discovery. Use the same device token on every request.

```sh
request=$(tether-fleet bookings new-id)
tether-fleet bookings create "$request" --session "$session" --revision "$revision" --lease-seconds 300 --wait-seconds 30
tether-fleet bookings status "$request"
```

`--meta KEY=VALUE`, up to 16 times, tells the hub operator's [admission program](fleet-admission.md)
more about a claim. `bookings create`, `device connect` and `flow run` take it. A hub without such
a program ignores it and says so.

If the create response is lost, check status. Repeating creation with identical
parameters returns the existing receipt. Changed parameters conflict. While
`pending` or `preparing`, use `tether-fleet bookings wait "$request"` or run `tether-fleet bookings cancel "$request"`.
While queued, `queuePosition` starts at one and can change as accounts take turns.
The optional queue wait is 0 seconds up to the hub's
[longest wait](fleet-configuration.md#how-long-a-request-waits), 300 unless its operator raised
it. Zero asks for immediate admission. Left out, the hub's `queue-wait` applies, which is zero
unless its operator set one.

To wait for admission on an existing ticket, use
`tether-fleet bookings status "$request" --wait-seconds 5` or Fleet MCP
`get_booking` with `--allow-devices`, `bookingId` and optional `waitSeconds`.
This makes one `GET /api/v1/bookings/{id}?wait=5`. Use 1–5 whole seconds.
It returns as soon as the ticket leaves pending, or the current receipt on
timeout. A queue position change alone does not wake the request. One wait
per ticket and 128 across the hub can be active. On HTTP 429, omit the wait
to read status immediately. Waiting never extends the queue or attach deadline.

Once `reserved`, attach within 15 seconds using Fleet MCP `connect_device`
with `bookingId` set to the request ID. Fleet checks the device kind, even if you also
give a session and revision. If an older receipt has both fields but no device summary,
a plain attach requires an exact match for both fields in the current device list. Only a server started with `--physical` can attach a lab phone.
It cannot attach a simulator or emulator. A mismatch leaves the reservation with its owner.
For a plain attachment to an older hub that omits both `sessionId` and `revision`, supply both
from the original reservation. An install needs the hub to confirm them.
Use `disconnect_device` to finish. Cancellation also closes an attached connection.
When you use `device connect --booking`, you can also provide the exact `--session` and
`--revision` from the booking. Pass both or omit both. Empty values stop the command.
A booking cannot be attached twice. If an attach or action reply goes missing,
inspect status and the device before proceeding. Never replay an uncertain action.

To check an approved library build before booking, add `--preload-build 42` to
`tether-fleet bookings create "$request" --session "$session" --revision "$revision"`.
Use a booted simulator or emulator. The hub checks build 42 against the exact device before
booking and at grant. An absent or closed build, an incompatible platform, target or known
ABI, or a device that stopped can prevent the grant. Keep the same request ID and build
on retry. A receipt's `preloadBuildId` records your request. No installation has been requested
by that check. Importing a URL into the library needs separate approval.

For React Native, check `metro` in the device list and `device.metro` on the reserved or
recovered booking. [Prepare the route](fleet-files-and-ports.md#reach-a-development-server-from-the-app)
on the client that holds the device. Only iOS and iPadOS simulators and Android
emulators can offer this private route. A watchOS simulator cannot offer it.

To install an approved library build as you attach, start Fleet MCP with
`--allow-devices --allow-installs` and leave live sharing off. Choose a booted
device with a compatible build. Pass its numeric `preloadBuildId` alongside
`bookingId`, `sessionId` and `revision`. Omit `capture` and finish any open capture for
this device first. The Mac checks install permission after it grants the
booking. Success returns `preloadedBuildId`. Launch the app separately.
A mismatched session, revision or approved build ID stops the request before attach.
If the Mac refuses the install after attach, the connection closes and the attachment
is consumed. A lost reply may mean the build was installed. Check before taking any
further action.

To let the user watch the install, add `--share-live`. Fleet MCP refuses
`preloadBuildId` with live sharing before booking or attaching. Omit both
`preloadBuildId` and `installUrl` from `connect_device`. Give the user `watchUrl`,
then call `install_app` with the returned `sessionId` and the exact approved library
`buildId`. If the hold changes, check the new device and permission before acting.
A [direct APK install](fleet-files-and-ports.md#a-file-or-a-build-from-a-web-address)
needs its own approval and runs before Watch starts.

While waiting for a device, keep calling `connect_device` with the returned
`bookingId`. A valid replacement request can cancel the existing booking.
Fleet MCP checks the format of direct pins, APK addresses and digests before
giving up your place. A later download or attachment failure cannot restore it.

Use `tether-fleet bookings list` to find unfinished requests owned by this
device token. Add `--run "$run"` to inspect one CI run. Fleet MCP with
`--allow-devices` offers `list_bookings` with an optional `runId`. The API is
`GET /api/v1/bookings/active` with an optional `?runId=ID`. Each item includes
`requestId`, `runId` (null if ungrouped) and the current receipt. A cancellation
can remain visible until the relay stops. This snapshot excludes finished and
interrupted requests. Keep the original IDs to check their final status.
Devices the token holds without a booking stand after them, marked `direct`; the API lists them
under `direct`.
An empty list cannot establish device cleanup or prevent a late booking.
Use `close-run` to stop new arrivals.

The bearer API uses `POST /api/v1/bookings/{id}` with JSON fields `sessionId` and
`revision` (or [`candidates` or `match`](fleet-api.md#post-apiv1bookingsid)), optional `leaseSeconds` (1–43200) and optional `waitSeconds`. Leave
`leaseSeconds` out to get the hub's default length, if its operator set one
(`lease-default`). A length above the hub's longest booking (`lease-max`, one
hour unless the operator changed it) is refused with a sentence that names that
limit, and the commands print the sentence. Use GET on
the same path for status and POST to its `/cancel` suffix to cancel.
Upgrade `/attach?sessionId=ID&revision=REV` under that path for one connection.
`attachBy` is a Unix time in seconds. `queueMs` measures hub admission and
`attachMs` measures circuit setup, excluding device boot and Mac approval.
The pool can shorten the requested lease. Its timer includes circuit setup.

The booking receipt also reports the first Mac reply to the claim in
`grant`. A value of `ready` means the hub forwarded a grant. The values
`waiting` and `refused` mean the Mac did not grant control. A missing
measurement is `null`. Zero means less than one millisecond.

| Field | Time measured at the hub |
| --- | --- |
| `readyMs` | From attachment through forwarding a Ready reply |
| `firstReplyMs` | From attachment through forwarding the first complete host response to a command, excluding disconnect |
| `bootReplyMs` | From handling the first boot command that gets a complete response through forwarding that response |
| `firstFrameMs` | From attachment to the first valid Watch frame published to a subscribed feed |
| `grantedMs` | From forwarding Ready until the booking relay ends, available only for finished grants |

Frame timing includes the wait for a viewer. It measures hub publication.
Viewer delivery, decoding and display are separate. Without a viewer or
a frame the hub leaves this measurement empty.

Reply timings include transport and can include a failed operation. They
cannot establish a successful boot, a visible frame or receipt by the client.
Read the actual response before taking the next step.

To allow renewal, add `--max-lease-seconds 900` when creating a 300-second
booking. The ceiling must be at least the requested time and at most the hub's
longest booking. Lowering that limit later never ends a booking that is running:
it keeps its own ceiling for renewals.
The hub returns the effective ceiling in `maxLeaseSeconds`. Without an explicit
ceiling, the original duration is the limit. While attached, use
`tether-fleet bookings renew "$request" --lease-seconds 600` to request
600 seconds **total** from attachment. The API accepts a POST to the booking's
`/renew` suffix with `{"leaseSeconds":600}`. Repeating the same total leaves
the deadline unchanged. A shorter duration, one above the ceiling or renewal
after disconnect or expiry fails. Check `expiresAt` (Unix seconds) and
`leaseSeconds` on the receipt. Renewal cannot restore a connection or change
the device, owner or Mac approval.

### Inspect booking outcomes

Use `tether-fleet bookings stats`, Fleet MCP `booking_stats` with device
access, `GET /api/v1/bookings/stats` or the Node
client's `bookingStats()`. Each row describes one session and revision for
the current token. The report includes retained bookings with IDs generated
in the past hour, since the last hub restart. It excludes requests rejected
before a booking was stored. Repeated submissions count once.

`attempts` counts all those bookings. `statuses` counts each current state,
including busy, expired and cancelled bookings. `grants` counts only Mac
replies to claims. `grantPercent` is the share of those replies that were
Ready, rounded to the nearest integer. A booking that never reached the Mac
does not count toward this rate.

`totalGrantedMs` adds the measured durations of finished Ready grants
in this group, including cancellations and interrupted connections.
Divide by 60,000 for minutes. It excludes time in the queue, pending
reservations, active grants, refusals and cleanup after the relay closes.
With no finished grants the total is `null`. The hub does not extrapolate
from the requested lease or charge for refused bookings.

Each timing reports `samples` and the value for the most recently admitted
booking with a measurement in `last`. The median (`p50`) and 90th percentile
(`p90`) use nearest rank. Percentiles require five samples per timing.
The grant rate requires five claim replies. Smaller samples return `null`
for those estimates.

`tether-fleet bookings stats --since 7d` (or `GET /api/v1/bookings/stats?since=7d`) reads
the same token's finished bookings from the hub's history instead, so it covers restarts:
`grants`, `outcomes`, `refusals` by reason, `totalGrantedMs`, and `queueMs`, `attachMs`,
`readyMs`, `firstReplyMs`, `bootReplyMs`, `firstFrameMs` and `grantedMs` with `samples`, `p50`
and `p90`. Give a duration from `1m` to `400d`. A hub from before the history refuses it; the
command says so. `devices list --json` and `devices explain` add `connectMs` to each device:
`recent` (the last 15 minutes on that Mac for that model: `samples`, `median`, `last`) and
`week` (7 days: `samples`, `p50`, `p90`), each empty below five samples. See
[Usage](fleet-operations.md#usage).

### Group a job's bookings

A run is a group of bookings that `close-run` ends together. In CI you do not have to name it:
`bookings create`, `device connect` and the MCP server make the run's ID from the service's own
variables, so every job of one CI run arrives at the same ID, on whichever machine, and a second
attempt gets another one. Only a hash of the values reaches the hub. The command says once, on
standard error, where the run came from.

| CI service | The ID is made of |
| --- | --- |
| GitHub Actions | `GITHUB_REPOSITORY`, `GITHUB_RUN_ID`, `GITHUB_RUN_ATTEMPT` |
| GitLab CI | `CI_PROJECT_ID`, `CI_PIPELINE_ID` |
| Azure Pipelines | `SYSTEM_TEAMPROJECTID`, `BUILD_BUILDID`, `SYSTEM_STAGEATTEMPT` |
| CircleCI | `CIRCLE_WORKFLOW_ID` |
| Buildkite | `BUILDKITE_BUILD_ID` |
| Bitrise | `BITRISE_APP_SLUG` with `BITRISEIO_PIPELINE_ID`, or `BITRISE_BUILD_SLUG` outside a pipeline |
| TeamCity | `TEAMCITY_PROJECT_NAME`, `TEAMCITY_BUILDCONF_NAME`, `BUILD_NUMBER` |
| Jenkins | `BUILD_TAG`, `JENKINS_URL` |

`--run ID` wins over `TETHER_FLEET_RUN`, and the variable over CI. `--no-run` books without a run.
Outside CI nothing changes. A CI run needs a hub that lists `ci-run` among its features; with an
older one the bookings have no run, and the command says so. `tether-fleet run` and `flow run` hold
their devices only while they run, without a booking, so they have no run to close.

Close the run in a last job, after every job that books:

```sh
run=$(tether-fleet bookings new-id --from-ci)
tether-fleet bookings close-run "$run"
```

GitLab and Buildkite keep the ID when you retry one job. After `close-run` the hub refuses that
job's booking for a day: give it `TETHER_FLEET_RUN` with a new ID, or `--no-run`. TeamCity gives
each build configuration a run of its own.

### Close a CI run

Elsewhere, or to group by your own rule, generate a second ID with
`run=$(tether-fleet bookings new-id)` before starting a group of jobs. Keep it in the CI coordinator's private state. Pass
`--run "$run"` to each `bookings create` in that group, with a distinct
request ID per booking. Use a new run ID for each attempt. It accepts new
bookings for an hour from generation, or for as long as the hub's longest booking
when that is longer. This ID is independent of a Runs report.

In the coordinator's cleanup step, call `tether-fleet bookings close-run "$run"`
with the same token. This requests cancellation of all matching connections,
reservations and waits, and closes the group to late requests even after a
hub restart. Other tokens and unrelated jobs are unaffected. Repeat for
each token if the jobs use different ones. Avoid sharing credentials between
independent workers. To close just one booking use `bookings cancel`.

The API takes optional `runId` on creation. Send a POST to
`/api/v1/bookings/{runId}/close-run` to close it. A `closed` receipt counts
matching in-memory records in `matched`, including completed ones. That count
can fall to zero after restart. Poll individual request IDs to check outcomes.
If storage fails or the marker limit is reached, cancellation is still requested
but the group can accept new bookings. Stop producers and retry cleanup.

Only a Ready reply confirms a Mac grant. Terminal status describes the hub
connection and cannot confirm that a device operation finished or cleanup succeeded.

Create IDs within five minutes with synchronized clocks. The hub keeps detailed
receipts in memory for at least an hour from ID creation. Before queueing it
records hashes of the token-scoped request and selection plus the creation time
in its private database. These records are kept for the time the operator set
(`booking-records`, one hour unless changed, up to 24 hours) and are pruned
periodically. Repeating a JSON field is an error.

After a hub restart, a recognized request returns `interrupted` even if its
previous connection had already ended. The hub cannot recover the outcome
or reattach the old lease. Changed parameters still conflict. Check the
original device and run before creating a new request. Treat missing status
as unknown, including after storage loss or an abrupt power failure.

To keep an eye on a group of devices during testing, open **Devices** in the
dashboard, filter and group the list, then choose **Views → Save view** or press
Option/Alt + V. Search for its name with ⌘K or Ctrl+K from the fleet dashboard.
Each account can keep 20 views. **Edit view** renames or deletes the current
view. To replace its filters, change them and select the existing name under
**Save as**. These preferences have no effect on CLI device selection.

The link button beside **Views** copies the search text, system, status, form
factor, **Favorites only** setting and grouping. Review the search text before
sharing. The link omits your private view name, favorite device IDs and
**Show hidden**. Each recipient sees current devices, with **Mine** and
**Favorites only** evaluated for their own account.

Choose **Select** to update several favorites together. Check individual rows,
a group or all matching devices, then choose **Favorite** or **Unfavorite**.
Devices that leave the results are dropped from the selection. The hub saves
the selection in one update to your account. If the request exceeds 4 KiB,
select fewer devices. Each account can keep up to 512 favorites.

To find active sessions, press ⌘K or Ctrl+K and enter `sessions Studio phone`
to search across device names, Macs, systems, holders and installed builds.
Choose **Disconnected** to narrow the results. The link beside the filter
shares the search text and session filter with other fleet members. It opens
a list, even for a single result. **My sessions** always refers to the person
opening the link. The separate link on a session row can resume your own device.

For CI, `--summary <path>` appends a numbered Markdown report without the hub address. Add
`--dashboard-origin <https-origin>` only to publish links to the run and its failed steps
on purpose. A created run returns `run_id` in JSON. With `--dashboard-origin`, it also
returns `run_url` and, if any flow failed, `first_failure_url`. The latter points to the
first failed flow in report order and its first failed step, even for a flaky recovery.
See [the upload and test recipe](flows.md#from-a-ci-build-to-a-run-report).

`check` and `run` take files or directories. Each directory expands recursively to `.yaml` and
`.yml` files sorted by path. Hidden entries and links inside directories are skipped. Empty
directories supplied as inputs are errors. The limit is 500 files per command. A parallel run
requires a build or `--platform ios|android`, never both. Add `--queue-seconds 60`
to wait for matching devices even when all are busy. Each parallel worker
queues on up to four distinct devices within its admission budget. The
CLI keeps each worker’s first choice and spreads alternatives across
Macs where possible. It uses reported host names as scheduling hints.
Only the selected device ID and revision identify a target. With a
current hub, a worker can also try up to four more idle devices while it waits.
These extra candidates never take queue slots or bypass an earlier waiter.

When you give `flow run` or `device connect` a model key such as
`--model apple/iphone-17-pro`, the host must report that key. A device can
appear in the list by label alone and still be ineligible for the claim.
A display name such as `--model "iPhone 17 Pro"` still matches by label.

For `--pool` and `--tag`, the runner sends the list filters with the claim.
It also sends measured model keys and capability requirements that
can change with the pool or an ABI update. When you request a baseline by name,
the flow runner selects the newest version that fits the request, including any
local Mac and service tier you specified. A busy device still counts when choosing
that version. The runner sends the exact version with the request. A queue refresh
cannot move the run to a newer version. To choose again, start a new run.

For a disposable flow with `--retention none`, the reservation must confirm one
of the selected device IDs and its revision, as well as the retention request.
If the hub reports a different starting baseline, the runner cancels its booking
before attaching.

An updated hub checks every candidate again before handing it to the worker, including
when the job asks for `--retention none`. If an older hub refuses a filtered claim, update the hub
and check the list before starting a new job. Keep the original constraints.

The hub checks the latest CPU and memory report at allocation and again before
requesting the Mac connection. An over-limit candidate can wait while
another eligible candidate wins. If all tickets disappear and the hub
confirms it never dispatched the claim, an automatic worker can discover
new matches within the original wait budget. A pinned target stays pinned. During
boot only the CPU threshold is suspended. A stale report stops blocking
the queue, and the Mac still checks ownership and local capacity.
`--build` installs the build unless
`--no-install` is given. Holds and Mac approval requirements apply to both CLIs. See
[flow selection, admission, sharing and cleanup](flows.md#run-on-a-fleet) and the
[offline importer](flows.md#import-a-mobile-yaml-suite). For XCUITest, Espresso or Appium,
[review source files](flows.md#review-a-code-suite-offline) without executing them. Code
imports return reports with gaps (exit 1), never runnable YAML. To have your own agent write what
is missing on a Fleet device, use
[`flow import --finish-with`](flows.md#finish-an-import-with-your-own-agent).

On an Android emulator, Fleet turns off airplane mode on boot and checks it before each file.
If the Mac can't confirm it is off, no steps run on that worker. This does not change proxy
conditions or guarantee connectivity. Use `flow check` for validation without touching a device.

Add `--share-video` to `flow run` only when the team may see the entire device screen. This
[records silent videos](run-videos.md#record-a-fleet-flow) for step-by-step playback in **Runs**.
It needs `TETHER_HUB_RUN_TOKEN` and is disabled for all files if any one contains a secret step.

`--json` writes structured results to stdout. Lists include an `items` array. Build pages start
at zero; use `nextCursor` with `runs list --before` and `prevCursor` with `--after`.
Flow exit codes are 0 for success, 1 for product failures or import gaps, 2 for setup or
environment failures, and 130 or 143 for cancellation by SIGINT or SIGTERM during a fleet run.

### Run an external test suite on a Fleet device

Run on the joined Mac as the user running Tether. Update the Mac host and hub first. Set a device
control token in `TETHER_HUB_API_TOKEN` and a separate write token in `TETHER_HUB_RUN_TOKEN`.
Use `--platform` or `--build` to prefer a free, already running device and boot a matching
simulator or emulator if needed. Use `--device` or `--session` to target one directly. Without
any of those options, only running devices qualify. If several Macs match the platform,
specify the local Mac with `--mac` or select a session ID.

Before requesting a boot, the CLI checks the held device against local simctl or AVD
configuration. Normal Mac approval and capacity rules apply. The CLI checks the identity
again after boot and resolves the running UDID or adb serial before starting the command.
On release the host shuts down a device started by this session and leaves a previously
running device on. Reusing a device can expose state from earlier jobs.

```sh
tether-fleet run --mac "QA Mac" --platform android --junit results.xml -- \
  python3 -m pytest --junitxml=results.xml
tether-fleet run --platform ios --build 42 --share-live --share-video -- \
  /bin/sh -c 'xcodebuild test -scheme Example -destination "platform=iOS Simulator,id=$TETHER_DEVICE_ID"'
```

The CLI runs the arguments after `--` locally, with normal terminal output. Configure your
driver to use `TETHER_DEVICE_ID` (simulator UDID or adb serial). For Android, the CLI also
sets `ANDROID_SERIAL`. `TETHER_PLATFORM` is `ios` or `android` and `TETHER_FLEET_SESSION` is
the Fleet device ID. The child inherits your environment with Fleet credentials and stale
device overrides removed. Run only trusted commands and keep the driver in the foreground.

Fleet verifies the Mac, user and device before installation. `--build` installs through
the usual Mac approval path. Use `--no-install` with it to associate an existing installation.
The post-boot lookup asks the default simulator set for booted devices only.
During a slow simulator lookup the CLI checks that the same local
device is still held. A lost check stops the read. The check does not extend the
inventory deadline or replace the fresh proof before starting the driver.
After reserving a report, the CLI records the failed preparation stage
when it can still reach the hub. A missing boot acknowledgement means the
device may have started. Check its state before retrying. If the hub does
not acknowledge device attachment or run start, the CLI attempts release
and closes the pending report without launching the command. An expired
report heartbeat alone does not establish whether the command ran.

Fleet sends no test input or app resets. On lost ownership, SIGINT or SIGTERM, it stops the
command's process group. Leave the assigned device booted until the CLI releases it.
Wait for all helpers and finish writing JUnit before the main command exits.
When it exits, Fleet sends SIGKILL to remaining processes in its group before
releasing the device. Helpers that detach or change privileges may escape
cleanup. Use a dedicated worker for suites that need isolation.
With `--share-video`, Fleet verifies ownership again after recording starts and
before launching the command. If the check fails, the command never starts,
the CLI skips video collection and the run is interrupted. A run can
enter Running before the driver starts. If ownership verification, video
setup or process creation fails at that point, the run and case messages
explicitly say that the command did not start.
After the command exits, the CLI checks that the same Mac still holds the booted
device for this run, even for commands shorter than one second. If that check
fails, Fleet skips video retrieval and JUnit publication, reports an interrupted
run and returns [12](#exit-statuses) for a successful command. A nonzero child exit code is
preserved.
The CLI attempts release before uploading results. If that attempt also
fails after an interruption, the run and its failed case both retain the
original reason and warn that release was not confirmed. Check the Mac's
state before retrying the command.

For local measurements, add `--timings` before `--`. After verifying
the native target, the CLI writes one `tether-fleet: Admission ` line
followed by a JSON object on stderr. `requestToGrantUs` measures from
the first admission attempt to receipt of the final Mac grant. It includes
retry waits and excludes initial discovery and local inventory. `grants`
counts successful claims including those released after a busy boot reply.
`bootRequestUs` measures only the final successful boot request through its
reply, including transport and host readiness checks. It is null if no boot
was requested. These durations use a monotonic clock, in microseconds.
They exclude the later test command. A sample alone cannot establish a
successful run. Check exit status and cleanup separately.

For iOS, `--timings` also writes a `tether-fleet: Inventory ` JSON line after
the simulator lookup that precedes driver launch, even when that lookup
fails. `elapsedUs` measures the lookup in microseconds, including time
spent checking the hold. `proofAttempts` counts those ownership checks.
The CLI makes one fresh lookup at this stage, separate from initial device
selection. A failed or late reply stops the run before the driver starts.

With the same flag, after the command's release attempt the CLI writes
a separate `tether-fleet: Ownership ` JSON line. `checks` counts proofs
before, during and after the command, excluding admission. `maxReplyUs`
is the longest completed local tag check that returned a tag, or zero if
none did. For the last check, `lastSentUs`, `lastReplyUs` and `lastElapsedUs`
measure time from its start to local send completion, decoded reply and
the final deadline check. A missing send or reply is null. A local send
does not prove receipt at the Mac. A late reply cannot authorize work.
These measurements stay on stderr and include no device identifiers.

Use `--command-timeout SECONDS` before `--` to limit the command to 1–86400 whole
seconds (default 3600). This clock starts at command launch, after admission, boot and
installation. Verification of continued ownership uses the remaining time. At expiry
Fleet terminates the process group, escalates to a kill after 250 ms, discards partial
JUnit results and reports an interrupted run with exit code 2. The final ownership
check (up to five seconds), video collection, release and reporting can take
additional time after command exit. Processes that detach into another
group are outside this guarantee.

Open **Runs** to follow setup and execution. After proving the device is local,
the runner creates one report before boot or installation. A pending command
has not started. The same report survives admission retries. If setup fails,
the CLI tries to close it as aborted. When a hub supporting heartbeats is
unreachable, check again after the reporting deadline. A closed report alone
does not establish cleanup. Check the Mac's retirement event for disposable
workers. Failures before locality verification or run creation still require
CLI diagnostics.

With live sharing enabled, the device and write tokens must belong to the same
member for the watch link to appear. Once the command exits, Fleet replaces
the running command with the cases from its report.

Without `--junit`, Runs shows one result based on the exit status. With it, choose a new file
path for each run. See the JUnit limits below. The CLI returns the child's exit status.
A setup or reporting failure after an otherwise successful command returns 2. Interrupts
return 130 or 143. Check Runs for test failures even when the test command exits zero.

Only use `--share-live` or `--share-video` when teammates may see the entire screen.
The live view is read-only. The silent recording covers the command. Choose **Play suite video**
above the flows, even when filtering to failures. A report with only skipped tests has no clip. Treat test names as public to the team.

#### Test the external runner on a Mac

From a source checkout, build both CLIs and the daemon with
`make standalone-cli fleet-cli DEBUG=1`. With Node 24 or newer and the relevant device tools installed,
run either check from the repository root.

```sh
FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-suite
FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite
```

Set `TETHER_TEST_SUITE_VIDEO=1` on either shared suite command above to
check recording on macOS. The test downloads the authenticated MP4 after
shutdown and uses AVFoundation through `xcrun swift` to decode a frame near
the midpoint. It requires a single H.264 video track, no audio and the
native portrait dimensions. The driver checks the assigned simulator's
model against known iPhone display sizes or queries Android's physical
display size with `wm size`. Only the first JUnit case should own the video.
If the hub volume is below its free space reserve, set
`TETHER_TEST_VIDEO_TMPDIR` to an existing writable directory on another
volume with enough space. The test creates a temporary hub directory
there and removes it after the test processes exit.

The iOS check uses an installed iPhone 17 runtime. Android uses the Google APIs arm64
image for the selected API. Each check creates its own virtual device and loopback hub,
starts the suite with the device shut down, and verifies the driver's UDID or adb serial.
It waits for a PNG frame through the authenticated watch connection, checks that a second
runner cannot take the device, then verifies the JUnit cases and release. The test removes
the temporary device and hub state on exit. For iOS, cleanup checks the
created UUID and exact generated name before deletion and confirms absence
in the same runtime inventory afterwards. An ambiguous result fails the
test without retrying deletion. Inspect the test simulator inventory before
manually removing any remaining test devices.

To check the interval after release while the device is still shutting down,
run one cold suite at a time with a competing MCP client and a second command that times out.

```sh
TETHER_TEST_SHUTDOWN_RACE=1 TETHER_TEST_SUITE_TIMEOUT=1 FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-suite
TETHER_TEST_SHUTDOWN_RACE=1 TETHER_TEST_SUITE_TIMEOUT=1 FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite
```

The second client uses a different token and pins the current revision.
The check requires the hub to report the device unavailable without a holder,
and the Mac's shutdown marker to remain present through the denial. Missing
this window fails the check. After both the successful suite and the timeout,
the hub must report an idle stopped device, the temporary shutdown directory
must be empty and the native device must be stopped. The iOS check queries
CoreSimulator by UDID. Android checks that the daemon’s emulator process
for the exact test AVD exited.

For hub loss during shutdown, replace `TETHER_TEST_SHUTDOWN_RACE=1` with
`TETHER_TEST_SHUTDOWN_HUB_LOSS=1` and keep the timeout flag. The harness
waits for the original CLI to succeed and the competing claim to fail.
It kills only the temporary hub and requires the shutdown marker to
survive hub exit. After restart the device must remain unavailable until
the Mac confirms shutdown. The first inventory may already show a stopped
device if cleanup finished before reconnect. The old revision must be
rejected by both the hub (HTTP 409) and MCP. The second command must run,
time out and leave the device stopped again.

For daemon loss during shutdown, replace `TETHER_TEST_SHUTDOWN_RACE=1` with
`TETHER_TEST_SHUTDOWN_LOSS=1` and keep the timeout flag. The harness kills
only its temporary daemon after the first CLI exits successfully and the
competing claim fails. A replacement daemon must deny access even after
the simulator or emulator stops. The test then stops the replacement,
checks the native state again and removes only the matching test marker.
A fresh daemon must be able to run the second command on that same device.
See [shared device recovery](fleet-sessions.md#recover-a-shared-device-after-interrupted-shutdown)
for the manual procedure on a real host.

To test daemon loss while a native command is running, use a disposable
shared test device. Run one command at a time.

```sh
TETHER_TEST_SHARED_COMMAND_LOSS=1 FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-suite
TETHER_TEST_SHARED_COMMAND_LOSS=1 FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite
```

To require SDK exit **before** wrapper cleanup on a reusable agents-only
Android host, add `TETHER_TEST_AVD_IDLE_EXIT=1` to the Android command.
This enables `--fleet-avd-idle-exit` and polls for the original emulator
process to disappear while the device stays quarantined.

For a longer check, use `TETHER_TEST_AVD_LONG_IDLE=1` with
`TETHER_TEST_SHARED_COMMAND_LOSS=1`. The harness closes its Watch
connection for 250 seconds while the native command holds the device.
It checks the original emulator PID, busy revision and running report,
then requests another frame before interrupting the daemon. This mode
includes the SDK exit check. Allow up to 15 minutes.

After the native identity check, a Watch frame and a rejected competing
runner, the harness kills only its temporary daemon. The driver must exit
without writing JUnit, Watch must end and the hub must show an aborted run
with release unconfirmed. A replacement daemon using the same state must
keep the device unavailable and reject the old revision. The harness
disposes of the test device without lifting quarantine for another job.
A shared emulator can continue running after daemon loss. The Android
test checks quarantine for up to 30 seconds while the emulator runs and
verifies process exit after the test wrapper cleans up. That final check
does not prove autonomous recovery. For a shared Mac, follow the
[manual recovery procedure](fleet-sessions.md#recover-a-shared-device-after-interrupted-shutdown).

To interrupt a shared Fleet agent boot before command dispatch, run
either of these separately from the shutdown drills.

```sh
TETHER_TEST_SHARED_BOOT_LOSS=1 FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-suite
TETHER_TEST_SHARED_BOOT_LOSS=1 FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite
```

After one successful suite and shutdown, the test starts a second job on
the same device. It checks the native boot and pending job, kills only the
temporary daemon and reconnects using the same state. The replacement must
deny a competing token, the command must never run and the report must mark
the job aborted with an unknown boot outcome, no command dispatch and
cleanup unconfirmed. The harness retires its own test
device on exit. Production recovery still requires operator verification.

To test hub loss while the Mac stays online, run each platform separately.

```sh
TETHER_TEST_SHARED_HUB_LOSS=1 FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-suite
TETHER_TEST_SHARED_HUB_LOSS=1 FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite
```

After the first successful shutdown, the harness waits for native startup
and a pending report for the next job. It kills only the temporary hub
and restarts it with the same state. The original runner must exit with
code 2 without starting its command. The harness checks the new inventory
revision, native shutdown and removal of the Mac's pending marker before
running a fresh suite on the same device. A stale revision must fail.
The aborted report describes what the interrupted runner knew at exit.
Later cleanup is verified independently on the Mac.

To interrupt a local agent boot on the same joined Mac, replace
`TETHER_TEST_SHARED_BOOT_LOSS=1` with `TETHER_TEST_LOCAL_BOOT_LOSS=1`.
After the first suite shuts down, the harness calls `boot_device` on
the temporary daemon's local socket, waits for its marker and native
startup, then kills that daemon. The local command must fail. The
replacement must retain the marker and deny a separate Fleet token.
This local command does not create a second Fleet run.

For a queued Fleet MCP boot, use `TETHER_TEST_MCP_BOOT_LOSS=1` on its own
with `ios-suite` or `android-suite`. After the initial shutdown, the harness
connects to the same device using its current revision and interrupts the
temporary daemon during native startup. The MCP call must fail, the old Watch
must end and the old connection must lose device access. A second token must
be unable to claim the device after the daemon restarts.

For a browser-initiated boot, use `TETHER_TEST_BROWSER_BOOT_LOSS=1`
instead. Build the standalone web assets first and put `agent-browser`
on PATH with Chrome available. The harness accepts a temporary QA invite
in a separate browser session, opens the uniquely named test device and
selects Start. After native startup begins, it interrupts the temporary
daemon and checks that the replacement reports the device as unavailable,
retains the shutdown marker and refuses a competing MCP claim. This drill
does not authorize clearing markers on a production host.

To verify [pool lease expiry](fleet-device-control.md#restrict-device-control-by-pool)
on a booted test device, run each command separately.

```sh
TETHER_TEST_LEASE_EXPIRY=1 FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-frame
TETHER_TEST_LEASE_EXPIRY=1 FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-frame
```

The temporary hub limits its test Mac to ten seconds per device-control
lease. Two MCP processes share one token. The first must receive a Watch
image and lose access at expiry. The second must claim the same revision
and receive its own image while the first can no longer issue commands.
The reported duration includes the initial claim and polling for release.
This case uses a shared host and runs separately from contention, restart,
HTTPS and timing checks.

To watch a hub, a joined Mac and an emulator under sustained shared use, give an
Android frame run a length in seconds (30 to 14400) and a folder for its ledger.

```sh
TETHER_SUSTAINED_SECONDS=1800 TETHER_SUSTAINED_DIR=/path/to/ledger FLOW_ANDROID_API=35 \
  bash Scripts/test-flow-live.sh android-frame
```

Three MCP clients on separate tokens queue for the one device, each holding it for a few
seconds with a Watch open while it taps, swipes and reads the UI tree, then releasing it, until
the time is up. The run then makes three rounds of faults. Each ends clients with SIGKILL (once
with a waiter queued, once with none, once in the middle of input), stops the hub while a client
holds the device and restarts it, kills the hub and restarts it, and kills the Mac's daemon and
starts it again. After each, a client that never held the device must take it, and the run records
how long that took from the fault. It passes only if no turn, queued request or input failed
during the shared use, every one of those takes succeeds and the hub then shows the device free.
Like the other live cases it keeps the device slot and the build lock for its whole length, so on
a Mac that others share keep it to half an hour.

The ledger folder holds what a sampler outside the run needs: `pids.txt` (a role and a process
id per line, rewritten when the hub or the daemon restarts), `phase.txt` (`sustained`,
`interruption` or `final`), `clients.txt`, `hub-state.txt` (the hub's state folder, for
`tether hub status`) and `events.csv`, one line per recovery with its times. The run keeps no
samples itself. This case needs a loopback hub, so it does not combine with HTTPS, keyboard,
handoff or resource sampling.

To check iOS reinstall behavior, repeat the cold suite on fresh simulators.

```sh
TETHER_TEST_IOS_LOGIN=1 FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-suite
```

The login probe gives Fleet a newly created simulator in the Shutdown
state. Fleet performs the first boot. The ordinary shared suite without
`TETHER_TEST_IOS_LOGIN` still tests a simulator that was booted once
and then shut down. Keep these two boot timings separate.

The login probe prints the last boot stages observed on its joined Mac.
With `--json`, a shared Mac using `--device-set` emits `simulator_boot`
for each stage reached. A dedicated simulator uses the same event.
`starting` precedes lookup. The host then waits for `state`, `bootstatus`,
`display` and `interface`. A `ready` event means the Simulator backend
finished its UI check. The run must still verify the local device and
lease before starting its command. Stage times include observer delay.
They cannot identify an owner, confirm a release or distinguish concurrent
boots. Use one isolated guest when diagnosing a slow stage.

The native driver verifies the assigned UDID and generated device name.
It installs a temporary simulator app with a test-only Keychain group.
The first launch must find no session file, Keychain entry or cookie for
the test host. Camera, microphone and location permissions must all be
undecided. The app writes synthetic markers, including a persistent Secure
cookie for `login.fleet.invalid`. It checks the cookie header locally and
waits for URLSession to flush the cookie store before reporting success.
The cookie check makes no network request. Using simctl, the driver grants
camera and while-in-use location access and denies microphone access. All three
markers and all three decisions must survive termination and an in-place reinstall.
The app reads permission states without starting sensors. Each invocation
creates a different device.
The fixture shares a 480-second budget across its simctl commands and status
checks. The first launch can use up to 240 seconds on a cold simulator.
Other commands get at most 120 seconds each. A timed-out command fails
the check without retrying it.
This reproduces why reinstalling on a shared simulator cannot establish
a clean CI session. It does not test the dedicated worker's private set,
external identity providers or clipboard isolation.

For the two-account iOS check, use a dedicated Mac account with Simulator
pasteboard sync disabled and the requested iPhone 17 runtime installed.

```sh
FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-private-suite
```

This command leaves local Simulator preferences unchanged. The hosted
workflow disables sync on its disposable GitHub VM before starting Simulator.
The test uses one temporary hub and restarts the dedicated daemon in the
same state directory after the first worker retires. Admin and QA device
tokens each request a single-use lease. Each account uses a separate token to write its
report. Both native jobs must receive distinct UDIDs, use the private set,
pass the sandbox, Keychain and permission checks above, receive a Watch frame
and reject a competing command. Each retirement must clear the provisioning
marker and leave no simulator UUID entries. If cleanup is uncertain, inspect
the retained test directory using the [worker recovery instructions](fleet-disposable-workers.md#disposable-workers).

To interrupt the first private iOS command after login checks, Watch
and contention, run the same command with `TETHER_TEST_PRIVATE_COMMAND_LOSS=1`.
This separate drill kills only the temporary worker. The driver must stop
without writing JUnit. Expect the old Watch to end, the run to report an
unconfirmed release and the old device to disappear from inventory.
The doctor and replacement daemon must reject the original state both
while the guest is booted and after the harness removes that test guest.
The harness checks the original set, marker, device and data directories
before issuing scoped shutdown and delete commands. Only after the second
refusal does it discard its temporary marker. This simulates operator
cleanup. Production recovery still requires inspection.
Before each launch the driver checks that Simulator pasteboard sync is still
off. On each private simulator the probe requires an empty general pasteboard
at first launch, writes one local-only synthetic item and checks its type
after relaunch and reinstall. It never reads the contents. An existing item
fails the check before the probe writes anything.

Each private lease also checks the fixture app's disk-backed HTTP response
cache independently of the login cookie. The first launch must find no
inherited cache directory. It chooses a temporary IPv4 loopback port for
that lease, makes one HTTP exchange and caches the verified response.
After relaunch and in-place reinstall the probe must find that response
at the same URL with the listener closed. The fixture also checks the simulator's
launch environment outside the app container. Tether's proxy address fields
must start unset. The driver sets them to a loopback marker on the private
simulator and the next two app launches must see it. No routing library
or certificate is installed. The fixture leaves the system proxy and VPN
untouched and sends no external traffic.

To test idle expiry followed by two disposable Android jobs on the same Mac, run

```sh
TETHER_TEST_FLEET_WORKER=1 FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite
```

Run `make test-android-clipboard FLOW_ANDROID_API=35` separately to check
the private worker backend without a hub. It boots two fresh headless
emulators in succession. The first reads back a random text marker through
gRPC and the second must have an empty clipboard. This case never reads
the Mac pasteboard or prints device clipboard text.

In the hub test above, the first worker must retire unclaimed. Two jobs then reuse the same hub and
daemon state directory. The harness uses Python 3 and OpenSSL to sign one
temporary APK for both jobs. It declares camera access and has no executable
code. Only the first job gets a camera permission grant, an app data marker,
a background execution AppOps override, a loopback HTTP proxy and airplane mode. The second lease uses
a new device and a separate QA account with its own control and reporting tokens.
Between jobs the test restarts its loopback hub with a required pool policy
granting only the QA token access. The first token must see an empty list and
receive HTTP 404 on the new device and screenshot routes. QA checks for a fresh install
and the absence of those overrides. Both workers must exit and remove their AVDs.
If cleanup is uncertain, inspect the reported directory before retrying. This test
does not open the camera or verify clipboard isolation, other permissions or saved credentials.

To exercise a synthetic signed session across those same two accounts,
install Android SDK Platform 35 and Build Tools 35.0.0, set `ANDROID_HOME`
and put a JDK and `zip` on PATH. Run

```sh
TETHER_TEST_FLEET_LOGIN=1 TETHER_TEST_FLEET_WORKER=1 FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite
```

This also builds a second disposable APK once and installs the same signed
file on both workers. Use an image with a working Android WebView provider.
The probe checks for an empty login preference, no Android Keystore alias
and no WebView cookie for `https://login.fleet.invalid/`. The first job
signs a synthetic account identifier with an app key, saves the token and
flushes a persistent Secure, HttpOnly cookie. It verifies both after a
force-stop and again after reinstalling the same signed APK with `-r`.
No page is loaded. The driver grants microphone
and approximate location permissions on that private emulator only. The app
checks both permissions are initially denied, granted after the change and
still granted after process restart and reinstall. It never records audio
or reads location. The QA job must start with both permissions denied
and find no key, token or cookie.

Both jobs check for an empty guest clipboard in the focused app on an unlocked
emulator. Each then writes a random marker, verifies that it is present, reads it
back and clears it. This catches denied reads that appear empty. After reinstalling
the app, the first job leaves another marker for the isolation check. Before each
operation the driver verifies the private AVD, headless emulator and ADB transport.
The guest also checks its name and boot ID in the same shell that runs the command.
No clipboard text is reported.

No external account is used. Cloud backup,
system accounts, identity providers and hardware-backed keys need separate
verification.

To test a full Mac shutdown journal after building the standalone CLI on macOS,
use a disposable demo daemon. Allow 512 MiB free on the temporary volume.

```sh
TETHER_TEST_JOURNAL_FULL=1 Scripts/heavy.sh node --test --test-name-pattern='^full shutdown journal' Scripts/test-flow-fleet.mjs
```

Only the demo daemon's state uses the temporary 128 MiB APFS image.
The test verifies that both file writes and directory creation return
`ENOSPC`. A cold flow must stop before its first step with a storage error.
After space returns, the device stays unavailable until the demo daemon
restarts. This case covers refusal before boot. A pending shutdown marker
on an actual host still requires [operator recovery](fleet-sessions.md#recover-a-shared-device-after-interrupted-shutdown).

To test free space changing after provisioning, run

```sh
TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_WORKER_STORAGE=1 FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite
```

This adds a cold worker on a temporary 4480 MiB APFS sparse image.
It requires 8 GiB free on the Mac's temporary volume. The harness
first adds an unexpected file in the disposable AVD home and verifies
refusal without claiming the worker. It removes the test file,
allocates 512 MiB inside the image, checks that the Mac refuses the
claim below 4 GiB free, removes the file and claims the same
revision. This extra worker never boots. If retirement fails, inspect
the image at the reported path before removing it. The normal pair
of cold jobs runs on the regular temporary volume.

To restart a disposable hub while its reserved Android device boots, run

```sh
TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_WORKER_BOOT_LOSS=1 \
  FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite
```

The test uses two fresh cold workers in sequence. For each it checks
for a busy, booting device twice, three seconds apart. A missed boot
window fails the test. The first runner receives SIGINT and must report
exit 130. The second loses its test hub, which restarts on the same port
and state directory. The runner must exit 2. Neither command may start.
The test checks for aborted reports, retirement and deletion of the
private AVD before the next jobs. If the runner loses the connection
before reporting, allow three minutes for heartbeat expiry.

Set `TETHER_TEST_WORKER_READ_ONLY=1` with `TETHER_TEST_FLEET_WORKER=1`
to test a valid device token paired with a read-only reporting token.
The runner must exit 2, leave no Run or command marker, and allow the
private worker to retire. The dedicated workflow runs this case before
the two interruptions.

To test graceful daemon shutdown while a cold job is booting, run

```sh
TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_WORKER_STOP_BOOT=1 \
  FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite
```

The test sends SIGTERM to the private test daemon while the hub stays
available. It expects the CLI to report an environment interruption
with exit 2, the command to remain unstarted, and the daemon to
confirm retirement before a replacement is provisioned.

For hub loss during a warm single-use lease, run

```sh
TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_FLEET_WARM=1 TETHER_TEST_WORKER_HUB_LOSS=1 \
  FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite
```

The harness takes an extra lease and kills its own hub after a Watch
frame. It waits for the daemon's retirement event, clean process exit
and removal of the private AVD directory before restarting the hub.
The old Watch session must be ended, the original MCP client must lose
access and no device may reappear until a new worker starts.

A second case disconnects from a fresh worker and waits for the hub
to withdraw it from inventory. The test kills the hub and requires
the identified emulator process and private directory to still exist
at that point. After restart it checks that the old revision cannot
be claimed, the process exits, the private directory disappears and
Watch ends. Add `TETHER_TEST_FLEET_LOGIN=1` to exercise the signed login check on the
following pair of jobs. This case requires a single worker without
automatic replenishment. A crash of the daemon itself still requires
inspection of its private storage.

To verify reuse of one local capacity slot across three generations, run

```sh
TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_FLEET_WARM=1 \
TETHER_TEST_FLEET_REPLENISH=1 TETHER_TEST_FLEET_LOGIN=1 FLOW_ANDROID_API=35 \
bash Scripts/test-flow-live.sh android-suite
```

The two native jobs use the same control account here. The first creates a
signed session and the second must start without its token or key. A third
job joins the queue while the host is offline and runs on the next device.
The harness checks distinct generation IDs, matching retirement events and
an empty slot after the last job. Use the separate two-account test above
to check access revocation.

Add `TETHER_TEST_FLEET_ACTION=1` to the command above to run the third
job through the GitHub Action's Run flows script. Install `jq` first.
Only the temporary worker daemon in this test allows automated installation
of the generated APK. The script uploads the build, requests a single-use
worker, then checks the recorded run against the build, JSON, JUnit and
step summary. This exercises the local CLI and loopback hub. It does
not test GitHub's runner environment or Action installation.

To test contention between two warm workers on one Mac, replace
`TETHER_TEST_FLEET_REPLENISH=1` with `TETHER_TEST_TWO_WORKERS=1`.
Allow at least 12 GiB free and enough memory to boot both guests. The
test requires normal memory pressure before starting the pair. It checks
that a pinned claim fails on a busy device, an alternate claim succeeds,
and the other Watch feed remains usable after the first worker retires.
A stop due to memory pressure leaves this check unverified.

To exercise a pool deadline during a native command, run

```sh
TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_FLEET_WARM=1 \
TETHER_TEST_WORKER_LEASE_EXPIRY=1 FLOW_ANDROID_API=35 \
bash Scripts/test-flow-live.sh android-suite
```

After the two normal jobs retire, the harness restarts its temporary
hub with a ten-second lease limit for the QA token and starts a fresh
private emulator. It checks that a long-running command starts once,
exits under supervision, and leaves an aborted run with an environment
failure. It also checks that Watch ends and the private AVD disappears.
Use a single warm worker without automatic replenishment or crash
injection. This exercises a connected Mac with a healthy daemon.

The manual Fleet virtual devices workflow combines this check with
`TETHER_TEST_FLEET_LOGIN=1`. Its dedicated Mac needs a JDK with
`javac` and `keytool` on PATH, Android SDK platform 35 and Build
Tools 35.0.0 under `ANDROID_HOME` to sign the disposable test APK.
The selected emulator API does not change these build dependencies.
The workflow requires the default branch, `TETHER_DEVICE_CI=1` and
the `tether-virtual-devices` runner group. After each platform’s normal
cold suite, it interrupts the hub and the daemon in separate runs during
both boot and shutdown.

For daemon loss with a leased but stopped Android device, run

```sh
TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_WORKER_HOST_LOSS=1 \
  FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite
```

The harness kills only its own worker after confirming a busy, stopped
device. It checks that inventory and Watch retire, then restarts against
the same state directory. The restart must refuse the old home and
preserve the original directory, AVD and pointer file identities. After
both processes exit, the harness moves that stopped test home aside,
checks that the original session and revision cannot claim the replacement
and runs the normal cold suites. The dedicated CI workflow includes this case.

The test uses disposable storage and never boots the interrupted AVD.
For an operational worker, follow the [private AVD recovery guidance](fleet-disposable-workers.md#disposable-workers)
before restarting. A missing hub entry alone cannot establish that a running
emulator has stopped.

To exercise daemon loss with a running guest, add
`TETHER_TEST_FLEET_WARM=1` to the command above. Use an Apple silicon
Mac and Android Emulator 37.3.10. Allow several minutes for SDK idle
shutdown. The test verifies a Watch frame, identifies the headless child
by its parent and AVD announcement, and kills only the test daemon.
It waits for the original process to disappear before moving the private
test directory. If exit cannot be confirmed, leave the directory offline
and inspect the process and storage. This case runs separately from hub
loss, storage pressure and automatic replenishment.

To interrupt the daemon during retirement, use

```sh
TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_FLEET_WARM=1 \
TETHER_TEST_WORKER_RETIRE_LOSS=1 FLOW_ANDROID_API=35 \
bash Scripts/test-flow-live.sh android-suite
```

This variant releases the lease and waits for the worker to disappear
from inventory. It requires the original guest to still exist before
killing the test daemon. The same restart refusal, process exit and
storage identity checks apply. Only the test harness moves its own
disposable directory after verifying the guest has exited. Operational
workers remain blocked pending inspection.

### Publish a JUnit report

After an external suite finishes, set `TETHER_HUB_RUN_TOKEN` to a Fleet write token and run
`tether-fleet runs import report.xml --build 42 --json`. Omit `--build` for an unlinked run.
Each invocation creates a new run. This command reads a finished file and has no device access.

Review test names and class names before publishing. Fleet shares both, along with durations
and outcomes. Add `--share-messages` only if the team may read the first 4,000 characters of
failure and error message attributes. Stack traces in element bodies, console output and
properties stay local. A message attribute can itself contain a stack trace or credentials.

Use a regular UTF-8 XML file up to 16 MiB with 1–500 named test cases across nested suites.
The combined class and test name must fit 500 UTF-8 bytes. Use standard `failure`, `error`
and `skipped` child elements. Fleet maps failures to product issues and errors to environment
issues. Inconsistent totals and unsupported retry elements stop the import before publication.

The command exits 0 for a passing run, 1 for test failures or errors, and 2 for an invalid
report, publication error or a run where every test was skipped. An interrupted upload can
leave a partial run. Check **Runs** before importing again.

## Borrow and return

`borrow` gets a device by its name and `return` gives it back. [Lend and borrow
devices](fleet-lend-and-borrow.md) is the short guide; this section has the details. `tether borrow`
and `tether return` are the same commands.

```sh
tether-fleet borrow "iPhone 17 Pro" --os 27.1
tether-fleet device elements
tether-fleet return
tether-fleet borrow "Pixel 9" -- npm run e2e
```

`borrow` is [`device connect`](#hold-a-device-from-the-shell) with other defaults, so everything
that acts on a held device works on a borrowed one:

| What | `borrow` | `device connect` |
| --- | --- | --- |
| Which device | A name and a system, read by the hub | The filters of `devices list`, or a session |
| None is free | A Mac makes one, else it waits in line | Refused, unless `--create` or `--wait` says otherwise |
| Shut down | Started | Started with `--boot` |
| Wait | No end; `--wait` or `--no-wait` sets one | `--wait`, or the hub's own wait |
| Ends without a command | After 15 minutes, or the Mac's shorter limit | After the Mac's limit, or `--idle` |
| Ends at the latest | `--keep-for`, or the hub's longest hold | After its lease; renewed only with `--keep` |

- **The name** is compared with the models of the devices your token may use and with those a Mac can
  make. A model key such as `apple/iphone-17` must match a reported or catalog key exactly.
  For a friendly name, the exact name wins. Otherwise every word must match. One word without a
  digit, such as `iPad`, names a family. If several models fit, the answer names them.
- **`--os`** takes `27.1`, `27`, `26.2+`, `26-27` or `api35`. Without it the newest installed system
  is taken.
- **More filters**: `--platform`, `--pool` and `--tag` narrow the choice as in
  [Book by what you need](#book-by-what-you-need), where `bookings create` and `device connect` take
  the rest.
- **`--allow-download`** with one exact `--os` lets a Mac [install that
  system](#have-a-missing-system-installed) when none has it. The wait then says once what is installed.
- **The place in line** stays yours while the command runs, also when the hub restarts. After a
  minute without a word from it the request ends with `client_gone`, and no device is made for it. If
  the hub cannot be reached, `borrow` asks again for five minutes.
- **A Mac without room**: when the Mac that should make the device is short of disk space or memory,
  or is being drained, the request goes back to its place in line and another Mac may take it. That
  Mac is left out until it reports room again. A device that did not start is a failure and ends the
  request with `create_failed`: nothing is tried again for you.
- **`--name`** defaults to `TETHER_FLEET_DEVICE`, else to the device's name in lower case with `-`.
- **With `-- COMMAND`** the hold lasts as long as the command, up to `--keep-for`. The command gets
  the variables of `device env` and no token. If the hold ends first, the command is stopped and the
  exit status is 12.
- **`return`** takes a name, else `TETHER_FLEET_DEVICE`, else the only hold of this computer.
  `--all` returns every one.

It needs a hub with the feature `booking-borrow`; with an older one the command says so and asks for
nothing.

## Hold a device from the shell

`tether-fleet device` holds one Fleet device for a script, a CI job or an agent that runs shell
commands, and acts on it with one command per action. It needs a device control token in
`TETHER_HUB_API_TOKEN`.

```sh
tether-fleet device connect phone --platform ios --allow-screenshots --lease-seconds 900
tether-fleet device launch com.example.lakeside
tether-fleet device elements
tether-fleet device tap "Book a cabin"
tether-fleet device type "Two nights"
tether-fleet device screenshot cabin.png
tether-fleet device flow checkout.yaml
tether-fleet device disconnect phone
```

`connect NAME` books a device that fits the filters of `devices list` (`--platform`, `--kind`,
`--model`, `--min-os`, `--max-os`, `--capabilities`, `--tag`, `--pool`, `--form`, `--image-tag`,
`--baseline`) and `--os-version`, `--image` and `--require`, and attaches it. The hub chooses it,
[as for `bookings create`](#book-by-what-you-need); an older hub lists its devices and the command
chooses. `--session` with `--revision`, or `--device`, names one instead.
`--tag ci,gpu` and `--require device_location=eu` together require both tags and the declared
location. Give each tag once. The hub checks all of them at grant, including for a named
simulator or emulator. A change while you wait can end a pinned booking even if the revision
stays the same. Set these filters when booking. You cannot add them with `--booking`.

The command prefers a free booted device. It waits for a busy device only if `--wait SECONDS`
or the hub's `queue-wait` allows it. `--boot` boots a device that is shut down. `--service-tier lean` with
`--service-keep` or `--service-except` starts it with fewer services once it is held, and restarts
one that runs in another tier. `--label` says what the hold is for. `--retention none` takes only a
device that is deleted afterwards and
[keeps nothing of it](fleet-disposable-workers.md#book-a-device-that-leaves-nothing-behind).
The client cancels its own booking if the hub does not confirm this retention request.
For an existing `--booking`, any session or revision the hub reports must agree with a
pin you provide. A mismatch leaves that booking with its owner.
`--create` has a Mac [make a device](#have-a-device-made) when none fits, and `--allow-download` lets it
[install the system](#have-a-missing-system-installed) for that. To attach a reservation you made
with `bookings create`, or one that was [handed over](#hand-a-booking-over) with its secret in
`TETHER_HUB_API_TOKEN`, pass `--booking ID`; an older hub also needs its
`--session ID --revision REV`. If that fails, the booking stays as it is. When the device is held, `connect` prints its name,
session, booking and time left, and returns. `--lease-seconds` is the time to ask for, up to the
hub's longest booking (`lease-max`, one hour unless its operator changed it, 12 hours at most).
Without it the hub's default length (`lease-default`) applies; where the hub has none, `connect`
asks for 10 minutes, or for the hub's longest booking if that is shorter. A refusal is shown in the
hub's own words. A small background process, the holder, keeps the connection and answers later
commands; it is the only process with the token.

Use `device connect NAME --watch-private` to give the device token’s owner a view-only link. Check for `watchAudience` set to `owner` and give that person the link before acting. See [Watch from a shell without interactive input](fleet-cloud-ios.md#watch-from-a-shell-without-interactive-input) for a bounded session with separate install, launch, check and disconnect commands.

The actions are `elements`, `screenshot [FILE]`, `tap TEXT|@eN` (or `--id`, `--label`, `--x`
and `--y`, with `--hold-ms` for a long press and `--at X,Y` for a place inside the element as
fractions from 0 to 1), `swipe --from X,Y --to X,Y`, `type TEXT [--clear]`
(or `--stdin`, or `--file PATH`, which keep a password out of the process list), `key NAME`,
`button NAME`, `keyboard hide|toggle`, `rotate ORIENTATION`, `boot`, `shutdown`, `install BUILD_ID`,
`launch BUNDLE_ID` (or `--build ID`; `--env APP_NAME=VALUE` restarts the app with that variable and
`--arg NAME=VALUE` with that argument; `--wait-seconds` bounds the wait for it to draw),
`terminate BUNDLE_ID`, `open URL` (someone at the Mac approves it, unless its owner allowed it),
`restart BUILD_ID`, which restarts the device, installs the build this hold installed again, clears
the app's data and launches it (`--allow-installs` and `--allow-clear-state`), `flow FILE` and `record start` / `record stop FILE`. They follow the same rules as Fleet MCP's
device tools.
Screenshots, installs, recordings, app data clears and live sharing each need their switch at
`connect`, as for `tether-fleet mcp`; they cannot be added later. A screenshot or recording never
replaces an existing file unless you pass `--force`.
`connect --typing auto|direct|keys` chooses how `type` enters text for the whole hold; see
[field actions](flows.md#field-actions). `direct` needs the Mac operator's opt-in.

A command acts on `--name NAME`, else on `TETHER_FLEET_DEVICE`, else on the only session on the
machine; with several and neither given, it refuses. `device list` shows every session and
`device status [NAME]` shows the device, when the hold began, the time left, the last action and
its outcome, and why the hold ended. Both read local files and do not ask the hub. `disconnect`
names the session it ends, also when you did not. Without `--json`, control characters in text from
a hub or a Mac are replaced before it is printed. Screenshots and recordings are written with the
permissions your umask gives a new file.

`device env [NAME]` prints what a shell or script needs to use a held session:

```sh
eval "$(tether-fleet device env phone)"
tether-fleet device elements                 # acts on phone
```

It sets `TETHER_FLEET_DEVICE`, `TETHER_FLEET_SESSION`, `TETHER_FLEET_BOOKING`, `TETHER_HUB_URL`
and `TETHER_PLATFORM`, which is `ios` or `android` as `tether-fleet run` sets it; a lab phone held
without a booking has no `TETHER_FLEET_BOOKING`.
`--shell fish` and `--shell powershell` write those shells' form, and `--shell json` or `--json`
one object. Nothing in it grants access: every command still reads your own token. For a session
that has ended it prints nothing on standard output and exits with 8.

Once `tether-fleet device adb` opened [adb on a held
emulator](fleet-files-and-ports.md#adb-on-a-held-emulator), `device env` also sets
`ADB_SERVER_SOCKET`, `ANDROID_ADB_SERVER_PORT` and `ANDROID_SERIAL`, so that your own `adb`, Gradle,
Maestro or Appium in that shell uses the held device. It does not open adb itself. When adb ended
before the hold it leaves them out and says so on standard error. There is no such address for
`simctl`: use the `device` commands on a simulator.

One action runs at a time; a second is refused. A command stopped with Control-C leaves its
action running: `device status` shows its outcome, and `device disconnect` stops it, releases the
device and returns once the name is free, so `disconnect` and `connect` of the same name can
follow each other in a script. While `device connect` still waits for its device, actions are
refused and `device disconnect` cancels the booking. It signals the connecting process only when
that process is still the one the session recorded; a session started by an older `tether-fleet`
is left to end its wait, and the command says so. `disconnect --all` releases every session of
your user on this machine; on a shared CI runner that includes other jobs' holds, so a job names
its own.

A hold ends for good when it is disconnected, when its time runs out, when the hub ends it (a
takeover, a revoked token, a restart), when the connection is lost, when `--idle SECONDS` pass
without a command (time while an action runs does not count), when the process given to
`--bind-pid` exits, or when the holder receives SIGTERM, which disconnects first. The holder
never connects again on its own. A name is a local label. Reusing it does not select the
previous device. Check `device status NAME` and confirm the device and its current revision
before making a new request with the original requirements.
Without `--keep` nothing is renewed; with it, the booking is renewed when half a lease is left,
up to `--max-lease-seconds`. The Mac also ends a hold after 5 minutes without an action, or after the
hub's `lease-idle` when its operator changed it, with or without `--keep` and whatever `--idle`
says, and reading status does not count as one. `device status` shows a limit that is not the usual
one. A booking
you renew with `tether-fleet bookings renew` keeps its hold for the new time.

`connect NAME --physical` holds a real phone from a Mac's lab instead, one that a device pool names
for your token ([Lab phones](fleet-lab-phones.md#hold-a-phone-from-an-agent)). Without the option a
phone is never chosen, and with it a virtual device never is. A phone the hub chooses is booked like
any other device, so `--keep`, `--run` and `--label` work. If any matching phone is acceptable,
use `--tag` or `--require` with `--physical` on a hub that books lab phones. A phone you name
with `--session` or `--device`, and any phone of an older hub, is claimed directly. Direct claims
refuse both filters because the hub cannot recheck them. `--run`, `--keep` and
`--max-lease-seconds` do not apply then, and the holder itself counts `--lease-seconds` (the hub's
longest hold without it). A hub that does not lend phones is reported as such. With
`--allow-installs`, `device install BUILD_ID` takes
[builds for real devices](fleet-builds.md#builds-for-real-devices) and `device uninstall BUNDLE_ID`
removes an app again, on a virtual device after `connect --allow-device-changes`.
`devices list --physical` lists the phones, and `devices explain --physical --build ID` says why one
cannot be had or does not run a build.

Behind an access proxy, set `TETHER_FLEET_HEADERS_FILE` when connecting
([Service headers](fleet-proxy.md#service-headers-for-macs-and-programs)). The holder reads the file
itself and sends the headers with its bookings and its device connection.

If the connection or the holder is lost while an action runs, the command says that the outcome
is unknown and exits with [status 8](#exit-statuses). Check the original booking and the
effect on the same device. Do not repeat the action while its outcome is unknown.

### Work inside the device from the shell

`connect --allow-device-changes` lets the session read and change the device's apps, permissions,
preferences, settings and location and send it notifications. `--allow-logs` lets it read logs and
crash reports, and `--allow-guest-commands` lets it run commands in an Android emulator that is
deleted with its hold (`--capabilities single_use`). They are for virtual devices, not for
`--physical`.

`connect --allow-save-baseline` lets it keep a disposable device as a
[saved device](fleet-disposable-workers.md#save-the-device-you-hold) for later bookings:

```sh
tether-fleet device connect prep --baseline phone@2 --boot --allow-save-baseline
tether-fleet device save-baseline shop@1 --name prep
```

The confirmation prompt says who can read the saved data. With `--json` or without a terminal,
pass `--yes` to confirm. A refusal leaves the hold open. Once the save starts, the hold ends
and the command waits up to `--wait` seconds (default 1200). On success it prints
`Saved shop@1` with the digest.

[Status 8](#exit-statuses) means the outcome is unknown. The save may still be running,
or the receipt did not confirm the requested version and its complete digest.
Use the original booking ID with `tether-fleet bookings status ID`, even if the holder stopped
or the reply was lost. The local name can refer to another booking. Check `baseline.asked`,
`baseline.state` and `baseline.digest`. Do not repeat the save. For status 1
(`baseline_save_failed`), check `baseline.reason` and ask the operator to check the requested
version in the pool and confirm cleanup of the worker slot.

```sh
tether-fleet device connect ci --platform ios --allow-device-changes --allow-logs
tether-fleet device settings set appearance dark
tether-fleet device language fr --region CA
tether-fleet device defaults com.example.lakeside set showTour false
tether-fleet device logs --process Lakeside --last 60
```

`tether-fleet device --help` lists the commands and `tether-fleet device logs --help` the options of
one. [Work inside the held device](fleet-device-control.md#work-inside-the-held-device) says what each
one does, what goes back when the hold ends and what the Mac asks about.

`device shell -- COMMAND` ends with the command's own exit status, which can equal one of
[those below](#exit-statuses); the sentence on standard error tells them apart. Unlike the other device
commands, it ends its command when you stop it with Control-C.

### Files and ports from the shell

`connect --allow-files FOLDER` and `connect --allow-ports` let the session keep
[files on the held device's Mac](fleet-files-and-ports.md) and connect its `localhost` ports with
this machine, where the Mac and the pool offer that. `--allow-adb` leads `adb` and the tools
built on it to a held single-use Android emulator. They are for virtual devices, not for
`--physical`.

```sh
tether-fleet device connect phone --platform ios --allow-files ./device-files --allow-ports
tether-fleet device files put ./device-files/cabins.json
tether-fleet device files push-app cabins.json com.example.lakeside Documents/cabins.json
tether-fleet device files list
tether-fleet device reverse 8081
tether-fleet device forward 9000:9000
tether-fleet device ports
tether-fleet device reverse --close 8081
```

| Command | What it does |
| --- | --- |
| `device files list` | What this hold keeps on the Mac. |
| `device files put FILE [NAME]`, `get NAME FILE`, `delete NAME` | Copies a file or folder to the Mac or back, or deletes it there. `FILE` stays inside the folder given to `--allow-files`. |
| `device files put --url URL [NAME]` | [Downloads the file here](fleet-files-and-ports.md#a-file-or-a-build-from-a-web-address) over `https`, then sends it. `--sha256 DIGEST` checks it. |
| `device files push-app NAME APP PATH`, `pull-app APP PATH NAME` | Copies between the kept files and an app's data folder. |
| `device files add-media NAME`, `install NAME` | Adds a photo or video to the device, or installs the app. Someone at the Mac approves an install, unless its owner allowed it. |
| `device reverse DEVICE_PORT[:LOCAL_PORT]` | Apps on the device reach this machine's `localhost:LOCAL_PORT` at their own `localhost:DEVICE_PORT`. |
| `device reverse DEVICE_PORT:HOST:PORT` | The same for a host this machine reaches, when `connect --allow-hosts HOST[:PORT],…` named it ([Reach a private host](fleet-files-and-ports.md#reach-a-private-host-from-the-app)). |
| `device forward [LOCAL_PORT:]DEVICE_PORT` | Programs on this machine reach the device's `localhost:DEVICE_PORT` at `localhost:LOCAL_PORT`. Without `LOCAL_PORT` a free one is chosen and printed. |
| `device reverse --close DEVICE_PORT`, `device forward --close DEVICE_PORT` | Ends that rule and its connections. |
| `device egress on`, `device egress off` | Leads the web traffic of an Android emulator that is deleted with its hold through this machine, and ends that. Needs `connect --allow-ports --allow-egress` ([what goes through](fleet-files-and-ports.md#lead-an-emulators-web-traffic-through-your-machine)). |
| `device ports` | The rules, and why one ended or its last connection failed. |
| `device adb [NAME]` | Prints the environment that leads [adb, Gradle, Maestro or Appium](fleet-files-and-ports.md#adb-on-a-held-emulator) of this machine to the held emulator, as `export` lines for `eval "$(tether-fleet device adb)"`. `--json` prints them as JSON. The server behind it lasts until the session ends. |

`device connect NAME --allow-installs --install-url URL` downloads an `.apk`, holds an Android
emulator and installs it, where the Mac and the pool offer files. A match is restricted to
Android emulators even when you omit `--platform` and `--kind`. A conflicting option stops
the request before download. A named device stays pinned. The booking must confirm an
Android emulator before attachment. A download that fails holds nothing. An address on this machine or a private network needs `--allow-private-downloads`
([details](fleet-files-and-ports.md#a-file-or-a-build-from-a-web-address)).

`--force` lets `put`, `get` and `pull-app` replace what is there. A refusal by the Mac ends with its
code, such as `(port_in_use)`. These codes are the lease channel's own, and the guide
[lists them](fleet-files-and-ports.md#when-something-is-refused): `declined` exits with status 4,
`needs_approval` with 7 and every other one with 1. The holder keeps the rules open between commands
and closes them when the session ends. A forwarded port is open to every program and user of this
machine while the rule lasts, and the adb server while the session does.

The holder keeps its files in `$XDG_STATE_HOME/tether/fleet-devices` (`~/.local/state/…` without
it), a folder only you can open: a record per session, a lock that tells a live holder from one
that is gone, a socket that only your user may use, and a short log of event names without
screen text, typed text, IDs or tokens. A holder from another version of `tether-fleet` refuses
commands and says how to stop it. It runs on macOS and Linux. The holder's socket protocol is
private to `tether-fleet`; programs use the [device protocol](fleet-device-protocol.md) or the
[typed client](../Fleet/Client/README.md) instead.

## Exit statuses

Every command of `tether-fleet`, and the commands of `tether` that ask a hub, end with one of these.
The codes are those of [the HTTP reference](fleet-api.md#codes).

| Exit status | Meaning | Codes |
| --- | --- | --- |
| 0 | Done. | |
| 1 | The device or the client could not do the action, or a test failed. Part of an action may have happened. If saving a held device failed, [check the receipt and worker slot](fleet-disposable-workers.md#save-the-device-you-hold). For other actions, check the device before repeating them. | `action_failed`, `input_unavailable`, `too_many_builds`, `preload_failed`, `install_failed`, `install_timeout`, `remove_failed`, `component_stopped`, `baseline_save_failed` |
| 2 | The command or its settings are wrong, or the hub could not finish. | `usage`, `local_port_in_use`, `confirmation_needed`, `method_not_allowed`, `request_timeout`, `wrong_host`, `too_early`, `too_many_requests`, `internal`, `bad_gateway`, `unavailable`, `gateway_timeout`, `storage_full`, `disk_reserve`, `hub_busy`, `hub_stopping`, `hub_unavailable`, `admission_unavailable`, `keys_unavailable` |
| 3 | The hub could not be reached, or the connection broke before its answer arrived. | `hub_unreachable`, `connection_lost` |
| 4 | Someone at the Mac declined the step. | `declined` |
| 5 | Only `tether`: the running Tether does not have the tool. | |
| 6 | Only `tether`: another Tether runs already. | |
| 7 | Nobody at the Mac could approve the step, or a worker's operator does not allow it. | `nobody_here` |
| 8 | The hold has ended, or it ended during the action and its outcome is unknown: check the device rather than repeat the action. | `hold_ended`, `ended_by_operator`, `device_stopped`, `interrupted`, `outcome_unknown`, `cancelled` |
| 9 | No device session on this machine has that name. | `no_session` |
| 10 | Refused: the token, a device pool or a policy does not allow it, or it is not possible as asked. The same command is refused again, except with `session_busy`, `component_busy` and `component_in_use`. | every other code |
| 11 | There was no device to have before the wait ended. | `host_offline`, `platform_unavailable`, `agent_drain`, `updating`, `host_pressure`, `load_unknown`, `device_busy`, `device_cleaning`, `device_locked`, `device_absent`, `device_blocked`, `host_full`, `queued`, `held`, `component_installing`, `ios_limit`, `android_limit`, `running_limit`, `agent_limit`, `memory_budget`, `low_memory`, `account_full`, `queue_full`, `account_queue_full`, `holder_limit`, `queue_expired`, `client_gone`, `create_failed`, `create_timed_out`, `attach_expired`, `device_releasing`, `not_ready` |
| 12 | Only `run` and `borrow` with a command: the hold ended while the command was running, or could no longer be confirmed. The command was stopped. | |

`flow run` and `runs import` report on tests and use only 0, 1 and 2, as their sections say.
`flow import --finish-with` ends with 1 when at least one test is not finished, and with a status
from the table when one cause, such as no free device, kept every open test from going on.
`tether-fleet run -- <command>` and `tether-fleet borrow … -- <command>` end with the command's own
status when that is not zero, so a command that exits with 10 looks like a refusal; the sentence on
standard error tells them apart.
`doctor`, `setup` and `worker` have their own statuses, described with them. A command ends with 141
when the program that reads its output ends first, as in `tether-fleet devices list | head -1`.

With `--json` a command that fails prints one JSON object to standard error and nothing to standard
output:

```json
{"code":"queue_expired","message":"No device was free before the wait ended.","retryable":true,"exitStatus":11}
```

`retryable` is true only when nothing was done and the same command can work later.
`retryAfterSeconds`, `requiredVersion` and `outcome` stand beside them when there is something to
say, as in [the hub's errors](fleet-api.md#replies-and-errors).

## Agent access

Two agents of one person are told apart by their labels: `--agent-label "checkout review"` on
`bookings create`, `device connect`, `run`, `flow run` and `mcp`, or `TETHER_FLEET_AGENT` for every
command of a session. The MCP server without one takes its client's name and four characters for the
connection. The hub shows the label to you and to administrators beside the booking or the held
device, and to nobody else. It is a name, not a key: it grants nothing, and using it again restores
nothing.

`tether-fleet instructions` prints what an agent should know before it tests, and
`tether-fleet instructions flows`, `migration` or `ci` the guides for writing or repairing a
flow, converting a test suite and running flows from CI. They are the texts the MCP server's
`get_testing_guide` gives, they need no hub and no token, and `--json` prints one object.

[`tether-fleet setup agent`](fleet-agents.md#3-connect-an-agent) writes a client's entry. By hand,
set the MCP client's command to `tether-fleet` with arguments `mcp --hub https://fleet.example.com`.
Pass a view-only token in the client's private environment. This starts a stdio server, not an
HTTP listener. It exposes read-only reports by default. Use a device token and `--allow-devices`
only with permission. Reading local flow files, requesting installs or app data clears, live
sharing and screenshots have separate switches. See [Fleet MCP](fleet-device-control.md#control-a-virtual-device-from-an-agent)
and `tether-fleet mcp --help`. Do not add `--json` to the MCP command. With `--allow-devices`
the command asks the hub once at the start whether the token may control devices; if the hub
refuses the token, the same sentence as for `devices list` goes to standard error, which an MCP
client usually shows in its server log.

For [flow authoring](flows.md#author-a-flow-from-an-agent), `--allow-devices` offers the
`author_flow` prompt. Add `--allow-save-flows` only in a trusted project to allow local
creation of `.tether/flows/*.yaml`. Reading files requires a separate `--allow-flow-files`.

For [files of a held device](fleet-files-and-ports.md), add `--allow-files <folder>` to
`--allow-devices`. Local paths stay inside that folder; the Mac needs `--fleet-agent-files`.
For its [ports](fleet-files-and-ports.md#the-device_ports-tool), add `--allow-ports`; the Mac needs
`--fleet-agent-ports`. `--allow-hosts api.internal:443` next to it lets a port lead to
[a private host](fleet-files-and-ports.md#reach-a-private-host-from-the-app) this machine reaches,
and `--allow-egress` lets it lead
[an emulator's web traffic](fleet-files-and-ports.md#lead-an-emulators-web-traffic-through-your-machine) there.
For [adb](fleet-files-and-ports.md#adb-on-a-held-emulator) on a single-use Android emulator, add
`--allow-adb`; its machine needs `--fleet-agent-adb`.

To [work inside the held device](fleet-device-control.md#work-inside-the-held-device), add
`--allow-device-changes`, `--allow-logs` or `--allow-guest-commands` to `--allow-devices`.
To let the agent [keep a disposable device as a saved one](fleet-disposable-workers.md#save-the-device-you-hold),
add `--allow-save-baseline`.

For [local video from MCP](run-videos.md#record-a-device-over-mcp), add `--allow-recordings`
to `--allow-devices`. This exposes the whole screen in a local file, independently of
`--allow-screenshots` and `--share-live`. Never use it on private data.

For Fleet MCP, adding [`--live-grid`](fleet-device-control.md#share-with-everyone-on-the-team)
to `--allow-devices --share-live` shows the unredacted screen and redacted
steps to every signed-in teammate in **Sessions → Live Grid**. Get separate
permission before enabling it.

`--share-live` exposes the device screen and a redacted timeline. For captures, the
[Watch page](fleet-device-control.md#watch-a-fleet-agent) shows verification attempts. Sharing flow names
and verified YAML requires `--share-verified-flows` in addition to `--allow-devices`,
`--allow-clear-state` and `--share-live`. Use only synthetic data safe for the whole team.

Fleet MCP with `--allow-devices --physical` offers the enrolled lab phones the token's pool names
([Lab phones for agents and CI](fleet-lab-phones.md)). Omit `match.kind` on this server.
A request that specifies a simulator or emulator stops before claiming a phone.

## Words you may know from other device tools

| If you want to | Use |
| --- | --- |
| Get a device by its name | `tether-fleet borrow "iPhone 17 Pro"`, then `tether-fleet return` |
| Hold a device in the background with your own limits | `tether-fleet device connect <name> --keep`, then `device disconnect <name>` |
| Run your own program against a held device | `tether-fleet run -- <command>` |
| Reserve a device and wait in line | `tether-fleet bookings create` with `--wait-seconds` |
| List everything | `tether-fleet devices list`, `bookings list`, `builds list`, `apps list` and `runs list`; on the hub `tether-hub status`, `host list` and `invite list`. There is no single `list` |
| Grant a permission, set a location, send a notification or read the log | `tether-fleet device permissions`, `location`, `push` and `logs`; [the table](fleet-device-control.md#what-you-know-from-simctl-and-adb-and-what-to-use-here) has every `simctl` and `adb` command |
| Show a held device's screen in your own program, and touch it | [The screen socket](fleet-api.md#the-messages-of-a-screen-socket), with [an example](../Fleet/Client/examples/screen.mjs) |
| Run a command in an Android emulator | `tether-fleet device shell -- <command>`, or the tool `run_in_guest`, in one that is [deleted with its hold](fleet-device-control.md#run-a-command-in-an-emulator) |
| Use your own `adb`, Gradle or Maestro on a held emulator | `eval "$(tether-fleet device adb)"`, or the tool `device_adb` ([adb on a held emulator](fleet-files-and-ports.md#adb-on-a-held-emulator)) |
| Copy files to and from a held device, or reach its ports | `tether-fleet device files`, `device forward` and `device reverse`, or the tools `device_files` and `device_ports` ([Files and ports of a held device](fleet-files-and-ports.md)) |

Some things are left out on purpose:

- Agents get no `simctl`, and no `adb` on a device that stays. Their tools act on the device they
  hold, through the typed calls of [device control](fleet-device-control.md), so an agent cannot
  reach another device or the Mac behind it. The shell of an Android emulator runs in the
  emulator, never on the Mac ([why](fleet-security.md#commands-inside-a-held-device)). Only an emulator that is deleted after the hold can
  have [adb](fleet-files-and-ports.md#why-only-a-disposable-emulator), when its owner turns it on.
- No command runs a program on a Mac from the hub. A Mac decides what it offers, and what a paired
  browser or agent may do is limited by its approvals.
