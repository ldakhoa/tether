# The `tether-fleet` command

Use `tether-fleet` on a Linux or macOS runner to talk to an existing [fleet hub](fleet.md).
It needs neither Xcode nor the Tether app, daemon, local MCP helper or `tether` executable.
The Macs in the fleet still host the devices. Use `tether` for local work and `tether-hub` or
`tether hub` to run the server.

## Install

On an Apple silicon Mac, the standalone package of releases after 0.6.1 includes `tether-fleet`
next to `tether`, so `brew install tether` from the `ldakhoa/tether` tap puts it on `PATH`, and
`npx @tether-cli/tether tether-fleet <command>` runs it without installing anything. See
[standalone setup](../Tools/tether-distribution/README.md). If `tether-fleet --version` is not
found after installing, the package is 0.6.1 or older: build the client as below.

For a Linux runner, an Intel Mac, or a machine that has nothing else of Tether, build the client
alone. With a Rust toolchain and a C compiler, run one of these from the repository root:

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

## Check a host locally

```sh
tether-fleet doctor ios --json       # Xcode and iOS tools, optional filter
tether-fleet doctor android          # SDK, image and device checks
tether-fleet doctor hub --listen 48641 --json  # only the local hub port
tether-fleet doctor hub --hub https://fleet.example.com --json
tether-fleet doctor worker --state-dir "$STATE" --json
tether-fleet doctor net-filter       # require a working filter, skip the hub port check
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
`FleetDevices` set contains a pending marker or UUID entry, or inspection
fails. The shared check also exits 1 if `FleetShutdown` contains any entry
or cannot be verified as a directory owned by this user with mode `0700`.
A missing directory counts as no markers. The check reads directory entries
without opening markers or reporting device identifiers. Active sessions can
hold markers. A clear snapshot cannot prove that the guest stopped or that
you selected the correct state directory.

For a [local capacity pool](fleet-disposable-workers.md#limit-simultaneous-disposable-workers),
match the worker generation in your daemon log to its numbered slot.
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
this checks the SDK only; the Fleet device host still runs on a Mac.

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

## Prepare host tools

Use a local terminal. Setting `CI` or redirecting either stdin or stdout lists missing steps
without installing anything. SSH is refused. Setup reports `SETUP COMPLETE` (exit 0) or
`SETUP INCOMPLETE` (normally exit 1). The filter installer has [additional exit codes](simulator-network.md#update-recover-or-remove).
These local commands do not accept `--hub`. Only `doctor` accepts `--json`.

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

## Connect

Choose **Settings → Tokens → New token** on the hub. Viewers can create read-only tokens.
Developers, QA and administrators can also choose build write or device control. Only
administrators can connect a Mac. The form starts at read-only and 30 days; a token can last 1 to
365 days or not expire. Filter by name or expiration to review tokens due within seven days.
Revoking a Mac token disconnects that Mac.

Supply the API token as `TETHER_HUB_API_TOKEN`
through a secret manager or masked job variable. Never put a token in arguments or a URL.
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

## Upload a build

In the dashboard, **Builds → Upload Build** shows the hub’s file size limit.
During transfer, choose **Cancel upload** or press Escape to stop and keep your
file selection and labels. Once the browser has sent the file, **Stop waiting**
ends the wait for confirmation. The hub can still finish processing the build.
Check the library before uploading again if you stopped waiting or lost the connection.

In the upload job, supply a **build-write** token. The client streams one regular file up to
500 MiB. Use a simulator `.app.zip`, `.tar.gz` or `.tgz` archive or an Android `.apk`. A hub
or proxy can impose a smaller limit. The hub checks the archive before accepting it.

```sh
tether-fleet builds upload Notes.app.zip --label staging --comment "Smoke test" --json
tether-fleet builds list --platform ios --page 0 --limit 10 --json
tether-fleet builds latest --app-id 7 --platform ios --label staging
```

The response includes the build `id` and `app_id`. Pass the build ID to the test job, **not**
the writer token. Use `--app-id`, `--version-name`, `--build-number` and `--status` to set
optional metadata. If the connection fails during an upload, check the library before repeating
it: the hub may have stored the file even if the response was lost.

`builds latest` prints only the newest build ID for the required numeric app ID and platform,
or its build object with `--json`. An optional `--label` matches exactly, including case,
across up to 10,000 recent builds. Use a consistent upload label for each branch. A missing
match is an error, not a fallback to another branch. Selection uses upload time, then build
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
```

The hub only issues agent revisions for simulators reporting iOS, iPadOS,
watchOS, tvOS or visionOS and emulators reporting Android. An unknown or
contradictory platform prevents a claim, even with a pinned ID.
Fleet agents can resolve, install and launch library builds by ID on iOS
and iPadOS simulators or Android emulators. A watchOS, tvOS or visionOS
simulator does not qualify for an iOS build by simulator kind alone.

`ios` includes iPadOS. `--model` matches the exact reported model, including case.
OS versions compare numerically with inclusive bounds and zero-filled missing
components. For example, `18.10` is newer than `18.9` and `--max-os 18` means
at most `18.0.0`. A device missing required data is excluded. The supported
Mac features are `agents_only`, `single_use`, `manage_devices`, `end_session`, `transfer_session` and
`disconnect_grace`. Every requested feature must be present. A capability
does not grant permission to use it. Use `--json` to see model and capabilities.

Device features apply to a single simulator or emulator. Combine them with
Mac features in the same comma-separated list. For instance, `single_use,ui_tree`
requires a disposable worker whose device reports accessibility tree support.
A device with missing features or no revision cannot satisfy a device feature
filter. Older Macs report no device features. A device may support more after
boot than the provider can confirm at discovery. For example, a native iOS
simulator can report `app_data` while stopped. Its display needs a live
session, so filtering on `display` would exclude it. Android requires a
configured hinge and a second display or display region for `foldable`.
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
old revision. These are operator-reported policies. They do not attest to
the Mac's integrity or restrict who can claim a worker. Configure [device pools](fleet-device-control.md#restrict-device-control-by-pool) to limit
each credential. Without a filter, all compatible targets permitted by the hub remain eligible. A single lease
can run several files. Use separate invocations for isolation between files.

Both `tether-fleet flow run` and `tether-fleet run` accept `--kind`, `--model`,
`--min-os`, `--max-os` and `--capabilities` as additional constraints on the
initial selection. Other selection rules still apply. A mismatched `--session`
fails even if another device qualifies. On hubs that report a device
`revision`, both runners send it on each claim attempt. A change to the
reported name, kind, model, platform, OS or device features, a reported removal, or
a Mac reconnect invalidates the selection. A power-state change alone does
not. Older hubs lack this check. The hub can only detect changes it observes.

The MCP tool `list_devices` and HTTP `GET /api/v1/devices` accept the string
fields `platform`, `kind`, `model`, `minOs`, `maxOs` and `capabilities`. The list
can include busy or hidden devices. Listing creates no hold. Older hubs may
ignore query parameters. The current CLI and MCP server recheck each result.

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
The hub
checks the latest CPU and memory report at allocation and again before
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
imports return reports with gaps (exit 1), never runnable YAML.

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
run and returns 2 for a successful command. A nonzero child exit code is preserved.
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
cache independently of the login cookie. The first launch must find no entry
for the same synthetic URL on either lease. It makes one HTTP exchange with
its own temporary IPv4 loopback listener and caches the verified response.
After relaunch and in-place reinstall the probe must find that response in
the cache with the listener closed. The fixture also checks the simulator's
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

## Agent access

Set the MCP client's command to `tether-fleet` with arguments `mcp --hub https://fleet.example.com`.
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

For [local video from MCP](run-videos.md#record-a-device-over-mcp), add `--allow-recordings`
to `--allow-devices`. This exposes the whole screen in a local file, independently of
`--allow-screenshots` and `--share-live`. Never use it on private data.

`--share-live` exposes the device screen and a redacted timeline. For captures, the
[Watch page](fleet-device-control.md#watch-a-fleet-agent) shows verification attempts. Sharing flow names
and verified YAML requires `--share-verified-flows` in addition to `--allow-devices`,
`--allow-clear-state` and `--share-live`. Use only synthetic data safe for the whole team.
