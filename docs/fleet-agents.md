# Connect agents and CI to a fleet

A short path from a working [fleet](team-simulators.md) to an agent or a CI job that uses its
devices. [Flow runs](fleet-runs.md#flow-runs) and [Flows](flows.md) have the details and the security
limits behind each step.

To [build a change on your own Mac](fleet-cloud-ios.md), start with the cloud agent guide.
It covers a connected Mac and Fleet clients that need a native build before they borrow a simulator.

## 1. Let agents use a Mac

Fleet agents are off until the person running the Mac turns them on. In the app, enable
**Settings ▸ Remote ▸ Allow Fleet Agents**. For a standalone host, choose the line that fits:

| The Mac is for | Add to `tether serve --hub …` or `tether hub serve --join` |
| --- | --- |
| People and agents together, with someone at the Mac to approve | `--fleet-agent-access` |
| People and agents, nobody at the Mac | `--fleet-agent-access --detached --allow install_app` |
| Automation only | `--fleet-agent-access --fleet-agents-only --detached --allow install_app` |

Without `--allow install_app`, a CI run with a build stops with "Build installation needs
approval on the Mac, and nobody there could give it", followed by the option to add. Someone at
the Mac can also approve the install in Tether and choose **Always**.

An app installed in an iOS simulator runs as the Mac's user, with that user's files. Before a Mac
installs without asking, read
[What an installed build can reach](fleet-security.md#what-an-installed-build-can-reach).

Add `--fleet-agent-screen` when a program of your own should
[show the device live and touch it](fleet-device-control.md#show-a-held-device-in-your-own-program).
Workers take `"screen"` in the `limits.offer` of their file for it, on a Linux machine too.

On all three, a device keeps its apps, accounts and data after a session. For CI that must start
clean every time, use [disposable workers](fleet-disposable-workers.md#disposable-workers).

## 2. Create a token

Choose a token in the hub's **Settings ▸ Tokens**. Give each agent and each CI job its own, so you
can revoke one without stopping the others.

| To | Access | Who can create it |
| --- | --- | --- |
| Read builds and run reports | Read only | Everyone |
| Control devices and run flows | Device control | Administrators, developers and QA |
| Upload builds and record runs | Build write | Administrators, developers and QA |

CI needs two: one to control devices and one to write. Neither can do the other's work.

## 3. Connect an agent

On a Mac that lends its devices with [`tether lend`](fleet-lend-and-borrow.md) the address and a
device control token are saved already: go straight to `tether-fleet setup agent`.

The MCP server runs beside the agent and talks to the hub over HTTPS. It works on any computer:
no Mac, simulator or Tether app needed. `tether-fleet mcp` and `tether mcp fleet` are the same
server. [`tether-fleet`](fleet-cli.md) sets your agent up, on Linux and macOS.

Start with reports only, with a read-only token. Put it in `TETHER_HUB_API_TOKEN`, save the hub
once, and look at what would change:

```sh
tether-fleet login https://fleet.example.com
tether-fleet setup agent claude-code
```

Nothing is written until you add `--write`:

```sh
tether-fleet setup agent claude-code --write
```

The command shows the client's `tether-fleet` entry as it is and as it would be, where the
[agent skill](../Core/crates/tether-cli/skill/tether/SKILL.md) goes, the switches the server gets and where the token comes from.
`--json` prints the same for a script.

| Client | Your account | A project (`--scope project`) | Skill folder of your account |
| --- | --- | --- | --- |
| `claude-code` | `~/.claude.json` | `.mcp.json` | `~/.claude/skills/tether` |
| `codex` | `~/.codex/config.toml`, or in `$CODEX_HOME` | `.codex/config.toml`, read in projects you trust | `~/.agents/skills/tether` |
| `antigravity` | `~/.gemini/config/mcp_config.json` | `.agents/mcp_config.json` | `~/.gemini/config/skills/tether` |
| `cursor` | `~/.cursor/mcp.json` | `.cursor/mcp.json` | `~/.cursor/skills/tether` |
| `vscode` | `~/.copilot/mcp-config.json`, or in `$COPILOT_HOME` | `.mcp.json` | `~/.copilot/skills/tether` |
| `json` | Printed only | Printed only | Not installed |

With `--scope project` the skill goes into the project's `.claude/skills`, `.agents/skills`,
`.cursor/skills` or `.github/skills`. For Claude Code, quit it before `--write`: it rewrites its
own file while it runs. With `CLAUDE_CONFIG_DIR` set, the entry for your account is only printed.

- **No token is written.** The entry names `TETHER_HUB_API_TOKEN` (or `TETHER_HUB_API_TOKEN_FILE`
  when that is what you have set) for the client to fill in, or the private file you give with
  `--token-file`. Antigravity's documents do not say how a server gets variables, and Cursor may
  not fill in every name: if the server reports a missing token there, use `--token-file`.
- **Only the `tether-fleet` entry changes.** Other servers, comments and settings stay, and the
  earlier file is kept beside it as `<file>.tether-backup`. In a project, do not commit that copy.
- **It stops rather than guess** at a file that is damaged, a link, read-only or another
  account's, at an entry that holds a token or reaches a server over the network, and at a
  `tether` skill folder it did not write.
- **Removing** is `tether-fleet setup agent claude-code --remove --write`. A skill file you have
  edited stays.

To write the entry by hand instead:

```json
{
  "mcpServers": {
    "tether-fleet": {
      "command": "tether-fleet",
      "args": ["mcp", "--hub", "https://fleet.example.com"],
      "env": { "TETHER_HUB_API_TOKEN": "${TETHER_HUB_API_TOKEN}" }
    }
  }
}
```

For Claude Code, save it as `.mcp.json` in the project. It fills in `${TETHER_HUB_API_TOKEN}` from
the environment it was started in, so the file holds no secret. For another client, check how it
passes secrets before you put the token in a file, and never commit one.

For Codex, in `~/.codex/config.toml`:

```toml
[mcp_servers.tether-fleet]
command = "tether-fleet"
args = ["mcp", "--hub", "https://fleet.example.com"]
env_vars = ["TETHER_HUB_API_TOKEN"]
```

To replace a token without restarting the client, keep it in a file only you can read and set
`TETHER_HUB_API_TOKEN_FILE` to its path instead.

To let the agent control devices, use a device control token and add switches, either to `args`
or to the command, which replaces the entry with what you ask for:

```sh
tether-fleet setup agent claude-code --allow-devices --allow-screenshots --write
```

| Switch | The agent can |
| --- | --- |
| `--allow-devices` | Read the screen's elements, tap, type, open a link, end an app, rotate and run flows on a device it holds. Opening a link needs the Mac's approval, and ending an app works only on one a person installed |
| `--allow-screenshots` | See the screen as an image, which goes to its model provider |
| `--allow-installs` | Ask to install a build from the library |
| `--share-live` | Give teammates a link to watch |

Try it with "Get an iPhone from the fleet, open Settings and tell me the OS version." The device is
free again when the agent disconnects or its client quits.

The agent calls `connect_device` with the [device's name](fleet-lend-and-borrow.md), as in
`{"device": "iPhone 17 Pro", "os": "27.1"}`. A free one comes at once, a Mac makes one when none is
free, and while every Mac is full the request waits in line. One call waits 45 seconds at most, or
`waitSeconds`. An answer with `held: false` has the place in line and a `bookingId`; the next call
with only that `bookingId` goes on waiting. The request leaves the line five minutes after the last
call, or when the agent asks for another device.
If several calls wait for the same request, only one receives the grant and its
private links. The others can return `already_attached`. A refusal goes to
every call still waiting. Cancelling a poll leaves the line for that request
only. Other calls still waiting on it see `cancelled`. A later request keeps its
place even if it asks for the same model.
While this server has a pending request or an uncollected grant, it refuses
a different `bookingId`. Finish or cancel the pending request first, or
use another server to collect the other booking. You can still ask for
another device by name to replace your wait. While the server gives up the old
request and starts its replacement, a simultaneous connection can return
`session_busy`. The same reply means the old request took too long to end.
No new booking starts in that case. Wait for the change to finish and use
the current booking ID to continue polling.

### What each Fleet client can do

Start `tether-fleet mcp` or `tether mcp fleet` with the least access the job needs. The default
server reads reports. `--allow-devices` adds device control. The other switches below grant
independent operations on that hold. The hub and the Mac still decide whether to allow each request.
Permission to control a device never implies permission to install, reset or share its screen.

The command names below follow `tether-fleet`. The [Node client](../Fleet/Client/README.md)
books and attaches to a device separately. Its `call` sends one device request at a time.
A successful reply confirms the request completed. Read the next screen to check the outcome.

| Task | MCP call and result | CLI and Node behavior |
| --- | --- | --- |
| Review a build | `get_testing_guide`, `list_builds`, `list_runs`, `get_run` read the guide, build ID and run status | `instructions testing` prints the guide. `builds list` and `runs list` read the same records as `builds()`, `runs()` and `run(id)` |
| Choose a device | `list_devices`, then `connect_device` with the selected `sessionId` and `revision` | `device connect notes --session "$session" --revision "$revision"`. Pass a unique booking ID, label and pin to `create`. Call `attach` with that ID and pin |
| Start or end the app | `boot_device`, `launch_app`, `terminate_app` send one request each | `device boot`, `device launch`, `device terminate`. Node calls the same device operations |
| Read and interact | `query_ui_tree`, then `tap` with `text` set to `Save` resolves one enabled element. No match or multiple matches send no tap | `device elements`, `device tap Save`, `device swipe` and `device type`. In Node, read the tree and pass a reviewed `ref` or label to `tap`, then use `swipe` or `type_text` |
| Record and verify | `connect_device` with `capture: true` starts a draft. `list_captured_steps` shows candidates. `capture_flow` requires `--allow-clear-state` and returns YAML only after verification | Launch a library build installed on that hold. Check a new result after the action. A series of Node calls alone creates no verified draft |
| Migrate and replay | `get_testing_guide` with topic `migration` gives review instructions. `run_flow` returns the result of one reviewed YAML flow | Preview with `flow import --from maestro source.yaml --preview --json`. Run with `device flow reviewed.yaml`. Node callers can use the CLI for these operations |
| Install or clear | `install_app` needs `--allow-installs` and a build ID. A flow with `clear_state` needs `--allow-clear-state`. `restart_with_build` needs both | Enable the relevant switches at `device connect`. Use `device install 7` for build 7 and obtain approval for every reset. Node can send `install_app` with the build ID |
| Inspect images or logs | `screenshot` returns an image with `--allow-screenshots`. `device_logs` with `action: read` needs `--allow-logs` | `device screenshot screen.png` saves a file. `device logs --last 60` reads recent messages. Treat image bytes and logs as private in any client |
| Stop a pending action | Supply a progress token to receive updates. Cancel the request by ID. A lost reply leaves the action's effect unknown | A Node abort after dispatch ends the attachment with `OutcomeUnknownError`. Inspect state on a new hold before deciding what to do |
| Release | `disconnect_device` ends the hold. A second call reports that the device is no longer connected | `device disconnect notes` and Node `close()` can be repeated. Each sends at most one release. Cancel an outstanding booking by its original ID |

Use only approved public `APP_` or `QA_` test variables on an iOS simulator. They restart
the app. End capture before passing them. Never send private values in command arguments or
agent prompts. Fleet MCP does not expose `run_goal`. On a separately authorized local Tether
session, `tether goal "Find Save" --max-steps 2` limits an enabled model to two replies.
A step limit is an unfinished goal.

To repeat the [loopback exercises](../Scripts/fixtures/fleet-client-exercises.mjs) from the
repository root, use Node 22.18 or newer. They create private temporary homes and use a synthetic
device. The Rust tests start both `tether mcp fleet` and `tether-fleet mcp` over stdio.
Each program runs the three permission profiles and four individual opt-ins.
Each MCP process must exit cleanly when input closes. The checks also inspect
output written during shutdown for the synthetic private values. The
standalone client also runs device commands. These checks cannot establish how an
actual app renders, or whether a person will approve a request.

```sh
Scripts/heavy.sh node --test --test-concurrency=4 Fleet/Tests/node-fleet-exercises.test.ts Scripts/fixtures/fleet-client-exit.test.mjs
TETHER_TEST_NODE="$(command -v node)" Scripts/heavy.sh cargo test --manifest-path Core/Cargo.toml --locked -j 4 -p tether-cli -p tether-fleet --test client_exercises -- --nocapture
```

## 4. Run flows from CI

On GitHub, use the [fleet-flow action](flows.md#reusable-github-action). Anywhere else, build the
app, then:

```sh
export TETHER_HUB_URL=https://fleet.example.com
# From the job's secrets: TETHER_HUB_API_TOKEN (device control) and TETHER_HUB_RUN_TOKEN (build write).
build=$(TETHER_HUB_API_TOKEN="$TETHER_HUB_RUN_TOKEN" tether-fleet builds upload MyApp.app.zip --json | jq -er .id)
tether-fleet flow run tests/mobile --build "$build" --parallel 2 --queue-seconds 120
```

| Exit code | Means |
| --- | --- |
| 0 | Every flow passed |
| 1 | The app failed a check |
| 2 | The run could not be done: no free device, a refused token, a refused install, no connection |

Treat 2 as a problem with the fleet, not the app. The other commands tell a refusal (10) from a
fleet without a free device (11): see [Exit statuses](fleet-cli.md#exit-statuses).

What a job books with `bookings create` or `device connect` belongs to one run for each CI run,
without being told, and `close-run` in a last job ends it all:
[Group a job's bookings](fleet-cli.md#group-a-jobs-bookings).

### One action per command, on Linux CI

`tether-fleet device` holds a device for the length of a job, so each step is one shell command.
It runs on Linux and macOS runners and needs only the hub's address and a device control token.

```yaml
# GitHub Actions, on ubuntu-latest
env:
  TETHER_HUB_URL: https://fleet.example.com
  TETHER_HUB_API_TOKEN: ${{ secrets.TETHER_HUB_API_TOKEN }}
  # One name per job (at most 40 characters): jobs on one runner must not share it.
  TETHER_FLEET_DEVICE: ci-android-${{ github.run_id }}-${{ strategy.job-index }}
steps:
  - run: tether-fleet device connect "$TETHER_FLEET_DEVICE" --platform android --wait 120 --lease-seconds 600 --keep --max-lease-seconds 1800 --allow-screenshots
  - run: tether-fleet device launch com.example.lakeside
  - run: tether-fleet device tap "Sign In"
  - run: printf '%s' "$LAKESIDE_PASSWORD" | tether-fleet device type --stdin
    env:
      LAKESIDE_PASSWORD: ${{ secrets.LAKESIDE_PASSWORD }}
  - run: tether-fleet device flow tests/mobile/booking.yaml
  - run: tether-fleet device screenshot booking.png
  - if: always()
    run: tether-fleet device disconnect "$TETHER_FLEET_DEVICE"
```

Text given to `device type` on the command line shows in the process list; `--stdin` and
`--file PATH` keep a password out of it. The cleanup step names the job's own hold: on a
self-hosted runner every job of one user shares the folder of holds, and
`tether-fleet device disconnect --all` would release the other jobs' devices too.
`device disconnect` also stops an action that hangs, and returns once the name is free. The exit
statuses are in [Fleet from the command line](fleet-cli.md#exit-statuses); 8 means the hold
ended or an action's outcome is unknown: check the device rather than repeat it.

### Let one job book for another

A coordinator can queue for the devices before the test jobs start and give each job one, so that the
jobs need no token of their own:

```sh
request=$(tether-fleet bookings new-id)
tether-fleet bookings create "$request" --platform ios --tag ci --lease-seconds 900 --wait-seconds 300 --label "Checkout tests"
secret=$(tether-fleet bookings handover "$request" --json | jq -er .secret)
```

The test job starts now and connects with the secret as its `TETHER_HUB_API_TOKEN` as soon as the
booking has its device: `tether-fleet bookings wait "$request"`, then
`tether-fleet device connect "$TETHER_FLEET_DEVICE" --booking "$request"`. Pass the secret like any other,
never in an argument or a log. [Hand a booking over](fleet-cli.md#hand-a-booking-over) says what it
can do and when it ends.

### Say what a job is for

If the hub's operator set up [a rule for who gets a device](fleet-admission.md), a job can tell it
more, for example to go ahead of nightly runs:

```sh
tether-fleet flow run tests/mobile --build "$build" --meta job=release
tether-fleet device connect "$TETHER_FLEET_DEVICE" --platform android --wait 120 --meta job=release
```

An agent passes the same as `metadata` when it connects to a device. Never put a secret there. A
claim may take up to 90 seconds longer while the rule decides.

## Exploratory runs in CI

An agent can judge a scenario that is hard to write down, such as "a new visitor can book a cabin
without reading the help". Use it sparingly: a [flow](flows.md) is the better check for anything
you can write down, because it does the same thing every time, costs nothing to run and names the
step that failed. An agent's verdict can differ between runs.

The job needs `tether-fleet`, your own agent client signed in with your own subscription, a
[device control token](#2-create-a-token) and a Mac that [lets agents in](#1-let-agents-use-a-mac).
The screens the agent reads go to the provider of its model, including anything a test account
shows there, so use made-up data.

Write the scenario with a fixed ending, for example in `scenario.md`:

```text
Connect to a free iOS simulator of the fleet. Open Lakeside and book one night in any cabin as a
new visitor. When you are done, or cannot go on, end your answer with exactly one line:
VERDICT: PASS or VERDICT: FAIL, after a line saying why.
```

This script runs the agent and turns its last line into the job's result. `AGENT_COMMAND` is your
client's command for a single non-interactive answer that reads the prompt from standard input,
set up with the [fleet MCP server](#3-connect-an-agent) and `--allow-devices`. A missing verdict,
two verdicts or a failed client all fail the job.

```sh
#!/bin/sh
# exploratory.sh
set -u
: "${AGENT_COMMAND:?set AGENT_COMMAND}"
mkdir -p exploratory
$AGENT_COMMAND <scenario.md >exploratory/transcript.txt 2>&1
status=$?
if [ "$status" -ne 0 ]; then
  echo "the agent ended with status $status" >&2
  exit 1
fi
if [ "$(grep -Ec '^VERDICT: (PASS|FAIL)$' exploratory/transcript.txt)" -ne 1 ]; then
  echo "the answer needs exactly one VERDICT line" >&2
  exit 1
fi
grep -qx 'VERDICT: PASS' exploratory/transcript.txt
```

Give the step a time limit, keep the transcript as evidence even when the job fails, and do not
put the job on pull requests from forks:

```yaml
      - name: Exploratory run
        timeout-minutes: 15
        env:
          TETHER_HUB_API_TOKEN: ${{ secrets.TETHER_HUB_API_TOKEN }}
          AGENT_COMMAND: ${{ vars.AGENT_COMMAND }}
        run: sh exploratory.sh
      - if: always()
        uses: actions/upload-artifact@v4
        with:
          name: exploratory
          path: exploratory
```

## Keep the selected device and check what happened

For one specific device, carry both `sessionId` and `revision` from the listing into the claim.
Use `tether-fleet device connect phone --session ID --revision REV`, MCP `connect_device` with
both fields, or Node `fleet.create(id, { sessionId, revision })`. Keep the booking ID. A device
name, filters or alternatives let the hub choose. Never fall back to them for a pinned request.

Read the [hub's code](fleet-api.md#codes) alongside the HTTP status. With `--json`, a failed
fleet request prints `message`, `code`, `retryable` and `exitStatus` on standard error. A coded
MCP error sets `isError` and gives `error`, `code` and `retryable` in `structuredContent`.
[Node](../Fleet/Client/README.md) (22.18+) exposes HTTP failures as `FleetError` with
`status`. A proxy or an older hub may omit the code. Check the receipt's `status` even on HTTP
200. The dashboard uses the signed-in account at `POST /api/account/bookings/:id` and shows
the reason or status in Bookings.

| Operation | Request or tool | What to do |
| --- | --- | --- |
| Discovery | `GET /api/v1/devices`, `devices list`, `list_devices`, `fleet.devices()` | For `not_signed_in` check the device token. For `hub_unreachable` check the origin and tunnel with `tether-fleet doctor hub --hub URL`. |
| Claim | `POST /api/v1/bookings/:id`, `bookings create`, `connect_device`, `fleet.create()` | For `device_busy` wait for the selected device. For `host_offline` it is unavailable. After reconnection or `stale_revision`, list again and confirm the same device before using its new revision. For `admission_unavailable` the operator's check failed. Respect `retryAfterSeconds` when given. |
| Attach | WebSocket `/api/v1/bookings/:id/attach`, `device connect phone --booking ID`, `connect_device` with `bookingId`, Node `attach()` | Attach once with the reserved session and revision by `attachBy` (15 seconds). For `attach_expired` the hub let the device go. Confirm release before requesting a fresh booking. |
| Setup | `devices explain`, `explain_devices`, `fleet.explain()` | For `system_not_installed` check the requested runtime. For `installs_off` ask the operator about download policy. Keep downloads off without explicit permission. |
| Launch | `device launch`, `launch_app`, Node `device.call()` | A launch with environment variables may need Mac approval. Stop on `declined`. Node can return a `failed` reply with just a message. |
| Read | `device elements`, `query_ui_tree` | For `no_session` check `device status` on the machine holding the device and verify the booking ID. |
| Action | `device tap`, `tap`, `rotate` | For `session_busy` wait for the current action. For `action_failed` inspect the device. If rotation is unsupported, ask someone to turn the same real device by hand. For `outcome_unknown` or Node `OutcomeUnknownError` stop and check the effect. Never replay a dispatched action. |
| File transfer | `device files put`, `device_files` | Use only the approved `--allow-files` directory on a virtual device hold. If installing the file returns `nobody_here`, arrange approval with the Mac owner. |
| Watch | MCP `--share-live` and `watchUrl` | Share the read-only link only with approval. For `watching_off` leave sharing off. |
| Update | `x-tether-client` | HTTP 426 with `client_too_old` gives `requiredVersion`. For `hub_too_old` leave the feature off and ask the operator about upgrading. |
| End | `device disconnect`, `disconnect_device`, Node `device.close()` | For `interrupted`, `hold_ended` or `connection_lost`, check the original receipt with `GET /api/v1/bookings/:id` or `fleet.status(id)`. After a lost tunnel confirm release and any pending action's outcome before proceeding. |

A disconnected Mac may still be running. Have its owner check `tether service status` and
`tether-fleet doctor service` locally for a stopped service. Local device setup takes no
`--hub`. It refuses SSH and only reports missing steps in CI. `setup agent` configures the
client separately.

For a **new** virtual device, `--allow-download` requires `--create` and an exact system.
The hub must offer `booking-download` and the pool and Mac must allow it. On the hub machine
`tether-hub config get component-installs` reads the policy. `match.allowDownload` belongs to a
booking. Use `tether-hub config get state-dir` to see the active settings folder. Only
`--state-dir` or `TETHER_HUB_STATE_DIR` can select a different folder. `config set state-dir`
refuses to write it to the [settings file](fleet-configuration.md#the-settings-file).

## When it doesn't work

| What you see | What to check |
| --- | --- |
| A sentence of your own team, such as "Nightly jobs run between 18:00 and 09:00." | The hub's operator refuses this claim by [a rule of their own](fleet-admission.md). Trying again gives the same answer until the rule allows it. |
| "This hub could not decide on the request. Try again, or ask its operator." | The operator's rule failed. The operator finds the reason with `tether-hub logs --event admission.failed`. |
| "This token may hold and wait for … at once" | The token is at its `max_held`. Check the listed holds. Release only a finished hold belonging to this job. |
| "This hub gives agents only devices on Macs that serve agents alone" | The operator turned on `agents-only-macs`. Check whether the selected device is under `excluded` and ask the operator about its eligibility. |
| "the hub did not accept the token (HTTP 401)" | The token was revoked or has expired, or it is a Mac's token. Create a new one in **Settings ▸ Tokens**. |
| "the token is not allowed to do this (HTTP 403)" | A read-only or build-write token was used to control devices, or a device control token to upload builds or record runs. A device request with a device control token that was revoked or has expired gets this answer too: create a new one. |
| No devices listed | The Mac doesn't allow fleet agents, or a [device pool](fleet-device-control.md#restrict-device-control-by-pool) leaves this token out. |
| "Build installation needs approval on the Mac" | Start the Mac's host with `--allow install_app`, or approve the install at the Mac and choose **Always**. |
| "The Mac declined the build installation" | Someone at the Mac declined it, or the device hold ended. |
| "Build installation failed on the Mac" | The build has to match the device's platform, architecture and minimum OS. An approval that nobody at the Mac answered in time ends this way too. |
| "signed by a certificate authority … does not trust" | The hub uses a private certificate authority, or does not send its intermediate certificates. Trust the root certificate on this machine, or serve the full chain: see [Operating a fleet](fleet-operations.md#a-private-certificate-authority). |
| "has expired" or "is not issued for" | Renew the hub's certificate, or use the host name it names. |
| "the token is not allowed to do this (HTTP 403)" in the MCP server's log, at its start | `--allow-devices` was given with a read-only or build-write token. The hub is asked once when the server starts; use a Device control token. |
| "Cannot reach" | Check the address, the port and the network, then run `tether-fleet doctor hub --hub https://fleet.example.com`. |
| "the proxy at … refused to connect to …" | The network's proxy, from `HTTPS_PROXY`, does not allow the hub. Have it allow the hub's name, or list the name in `NO_PROXY` if this computer can reach the hub directly: see [Out through a forward proxy](fleet-proxy.md#out-through-a-forward-proxy). |
| "this run is not recorded on the hub because TETHER_HUB_RUN_TOKEN is not set" | The run went ahead without a run token, so `runs list` will not show it. Set `TETHER_HUB_RUN_TOKEN` to a Build write token to record it, or pass `--no-record` if you do not want that. |
| "The hub did not record this run" | `TETHER_HUB_RUN_TOKEN` was refused or may not record runs, or the hub could not be reached. The sentence says which; the result of the flows still counts. |
