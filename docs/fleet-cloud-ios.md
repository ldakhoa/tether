# Use your Mac from a cloud agent

Keep editing in the cloud. Use Xcode on your Mac for the native build and borrow a simulator only when the app is ready.

**First time on the Mac** — give an agent with the Tether Cloud skill this prompt.

> Set up this project for cloud checks. Show me the branch, scheme, who can request a build and who can see the simulator. Wait for my approval before granting access.

**For each change** — from your cloud workspace, try this prompt.

> Check this commit on an iPhone 17. Let me watch privately before you install. Tap Reserve, verify that the confirmation says “Trip details”, and return the simulator. Tell me exactly which commit ran.

Replace the device, action and expected result with yours. An agent can run the whole check when its environment has access to the repository, a working Mac connection and a disposable device. For build-only work, leave out the device and Watch.

## Choose the connection you already have

| What the agent can use | Where to start |
| --- | --- |
| A terminal on a Mac you trust | [A connected Mac](#a-connected-mac) for one project command or an Xcode build |
| A Linux or macOS shell, or a stdio MCP server beside the agent | [A private Fleet project](#a-private-fleet-project) for a Mac that polls for approved work |
| HTTPS from your own integration | [Build request API](fleet-api.md#build-requests) for the same queue. Use a Fleet client for device control. |
| A shell that cannot reach the private hub | [Hand off a check](#hand-off-a-check) to a trusted runner with access. No network changes are required. |
| Only repository and CI results | Check a trusted job for this exact revision. Use its simulator artifact when available. Report any native work that still needs a runner. |

### Give the agent the skill

Choose **Tether Cloud** from Tether’s plugin catalog. For an Agent Skills client, [install the Fleet CLI](fleet-cli.md#install) and run this on the machine where the agent reads skills. Substitute its skills directory if different.

```sh
tether-fleet instructions cloud --export-skill "$HOME/.agents/skills"
```

This creates `tether-cloud` including the check script. It needs no credentials and leaves any existing copy untouched. For an agent that reads instructions directly, use `tether-fleet instructions cloud` or the MCP tool `get_testing_guide` with topic `cloud`. The agent’s tools and network permissions determine which route it can use.

## A connected Mac

Use this route only if the agent is allowed to run commands as the Mac user. Check the working tree in the **editing** workspace. A committed revision must contain the intended edits. Get approval before committing, pushing or sharing code. If the changes are still local, run compatible checks there and use a supported preview while you decide what to publish.

On the Mac, set `REPO` to a trusted Git URL or absolute Git path, `BRANCH` to the reviewed branch and `SHA` to its full lowercase tip commit. The Mac needs Git access to that tip. For an existing project with a `check` target, run

```sh
tether-fleet builder local --repo "$REPO" --branch "$BRANCH" --commit "$SHA" \
  --make check --json
```

For an app, choose a new output directory outside the checkout. Replace the app names with yours.

```sh
tether-fleet builder local --repo "$REPO" --branch "$BRANCH" --commit "$SHA" \
  --workspace Notes.xcworkspace --scheme Notes --product Notes.app \
  --output "$NEW_DIR" --json
```

Use `--project Notes.xcodeproj` for a project without a workspace. The command fetches a fresh checkout, checks the commit and builds for iOS Simulator. It leaves the operator's open checkout alone. The output includes the app, `Simulator.app.zip` and a `build.json` receipt with the archive digest. No hub is involved. Check the app on an approved disposable device using the connected session. The cloud instructions include a `tether simulator run` example.

A local check has one hour. Make and Xcode search the system directories first, followed by absolute directories on the Mac owner’s `PATH`. Project commands inherit a limited environment. They still have the Mac user’s file access.

Browser pairing on the connected Mac can allow control. Review who can connect and what they can reach before sharing. For a view-only page limited to your account, use Fleet below.

## A private Fleet project

Use matching versions of the hub, `tether-fleet` and the optional skill. The Mac needs Xcode, the iOS Simulator SDK, and repository and dependency access. Both ends need outbound access to the same [hub](fleet-hub.md). A loopback-only hub is local to one machine. Use an approved private HTTPS address for remote clients. For native UI tests, [lend disposable devices](fleet-lend-and-borrow.md) and give the agent access to one pool with the required runtime. You can run a build without a pool.

### Connect once

1. Under **Settings → Tokens** in the hub, create two separate credentials on the same account. On the Mac choose **View the fleet and write builds**. For each agent choose **View the fleet and control virtual devices**. Put each side's credential in its secret store as `TETHER_HUB_API_TOKEN`, or use `TETHER_HUB_API_TOKEN_FILE` for a private token file. Set `TETHER_HUB_URL` on both. Keep tokens out of chat and source control.
2. On the Mac run `tether-fleet builder setup notes`. This prints a public project address, changes no settings and runs no project code. Give the agent that full address as `PROJECT`. Use `--json` for MCP arguments.
3. On the agent run `tether-fleet builder check "$PROJECT" --json`. Give the Mac owner just the public `agentId` as `AGENT_ID`. A new project says `notSeen` until the Mac starts polling. An MCP-only client can obtain this ID with `get_build_access`.

Use the interface available **where the agent runs**. A product may offer different tools on the desktop and in a hosted session.

| Agent environment | How to connect |
| --- | --- |
| Claude Code or Codex with a configurable local MCP server | Preview `tether-fleet setup agent claude-code --build-project "$PROJECT"` or substitute `codex`. Add `--write` after reviewing the [configuration changes](fleet-agents.md#3-connect-an-agent). |
| T3 Code, Orca or another client with stdio MCP support | Use `tether-fleet setup agent json --build-project "$PROJECT"` to see the command, arguments and environment. Supply them through the client’s MCP configuration. |
| A hosted task with a Linux shell | Put the Fleet CLI and skill in the task environment. Check the task can reach the hub after setup. Use the shell helper below. |
| An integration with no local process | Use the authenticated HTTPS API for builds. A Node integration can use `fleet.buildProject(project)`. Device control needs a Fleet connection. |

For a stdio client that will install and watch, run the server with the agent’s own environment and these options. The same options work with `setup agent`.

```sh
tether-fleet mcp --build-project "$PROJECT" --allow-devices --allow-installs --watch-private
```

For build requests alone omit all three device switches. For testing without live viewing omit `--watch-private`. A device token may have other Fleet permissions outside MCP. Restrict it to the intended pool.

### Offer one simulator if needed

Skip this step if you already have an approved disposable pool or need only a build. To try a new worker on a Mac with `tether` installed, ask the hub administrator for a separate **Connect a Mac** token. Save it in a private file on that Mac. Follow [Lend to a hub that runs elsewhere](fleet-lend-and-borrow.md#lend-to-a-hub-that-runs-elsewhere) to restrict it to the intended pool. Review the proposal before accepting.

```sh
tether lend --foreground --devices 1 --allow-installs \
  --hub "$TETHER_HUB_URL" --hub-token-file "$MAC_TOKEN_FILE"
```

This terminal lends one device at a time until Control-C. Everyone allowed to borrow it can request installations. Use a separate terminal for the builder.

### Approve a build on the Mac

Choose the trusted source and full commit as for a connected Mac. Keep the following command running while the agent requests its build.

```sh
tether-fleet builder serve notes --allow-agent "$AGENT_ID" \
  --repo "$REPO" --branch "$BRANCH" --commit "$SHA" \
  --project Notes.xcodeproj --scheme Notes --product Notes.app
```

The Mac polls outward, accepts only the approved agent and commit, then stops after one build. It waits up to ten minutes for a matching request. Only the Mac chooses the project settings. A fresh checkout must contain the project and shared scheme. Submodules and unresolved Git LFS files require a different, trusted build job.

**Trust the code before approving it.** Build scripts and simulator apps run with the Mac user's access. A separate checkout protects your working files from ordinary Git operations. It does not isolate untrusted code. On a dedicated account, if every writer is trusted to run code on the Mac, `--trust-branch` can replace `--commit "$SHA"` to serve successive tips until stopped. Optional `--share-errors` sends up to five compiler messages, which can include source text. A completed app is uploaded to the team’s build library. Press Control-C to stop the builder. To withdraw access, revoke the relevant token in **Settings → Tokens**.

### Ask for the check

Use the prompt above, or run one command from a clean checkout with a committed, self-contained [flow](flows.md) that asserts the change. For the booking example, this `smoke.yaml` assumes the app opens on the listing. Check both the outcome and the changed button text. An old build that still says “View trip” must fail.

```yaml
version: 1
name: Booking confirmation
steps:
  - tap: {label: Reserve, role: button, within: 5}
  - visible: {label: "You’re booked!", exact: true, within: 5}
  - visible: {label: Trip details, role: button, exact: true, within: 5}
```

The helper uses Python 3.9+, Git and `tether-fleet`. Set `SKILL_DIR` to the installed `tether-cloud` directory and substitute your app’s bundle ID and an available iOS version. Set `POOL` to a [named group of Macs](fleet-device-control.md#name-groups-of-macs) such as `mobile`. If you have no named group and you approve **any** eligible Mac available to this token, replace `--pool "$POOL"` with `--any-pool`. Both choices require a disposable iOS simulator.

```sh
python3 "$SKILL_DIR/scripts/check.py" "$PROJECT" smoke.yaml \
  --pool "$POOL" --bundle-id "$BUNDLE_ID" \
  --model apple/iphone-17 --os-version "$IOS" --create
```

Before requesting a build, the helper checks the committed flow, requires at least one UI assertion and checks for a matching device or creation offer. It prints a recovery command and the request ID to standard error before it submits. Keep that line in case the session ends during the build.

The helper verifies the commit, project, bundle and archive digest format before taking a hold. It requests up to ten minutes, renewable to a total of 25 minutes. A shorter [hub limit](fleet-configuration.md) reduces both times. A Mac can further shorten the lease. It installs and launches by build ID, requires a passed UI assertion, disconnects and checks the release. A passing JSON result includes the commit, request and build IDs, archive digest, device, OS, assertion count and cleanup state. The hub digest covers the inspected, repackaged simulator app. It can differ from the ZIP produced by a local build.

- **Watch with me.** Add `--watch-private` from an interactive terminal. Open the [view-only link](fleet-device-control.md#watch-a-fleet-agent) while signed in as the device token's owner, then enter `ready` within 90 seconds. The screen is unredacted. The link ends when the hold ends. For MCP, ask for the link before installation and confirm viewing in chat. A [shell without interactive input](#watch-from-a-shell-without-interactive-input) can use separate commands.
- **Keep the device session private.** Add `--retention none` instead of watching. The helper requires confirmed deletion. Build requests and the shared build library have independent retention.
- **Build only.** Use `tether-fleet builder request "$PROJECT" --commit "$SHA" --wait 0 --json`. Save the returned ID. Read the original job with `tether-fleet builder status "$ID" --wait 120 --json`. Only `state: ready` identifies a completed build. With MCP, keep the ID supplied by `get_build_access`, call `request_build` once with that ID and commit, then `get_build_request`.

### Hand off a check

If your cloud environment cannot reach the private hub, a runner you trust can perform the native check. Both sides need the same clean revision, Git, Python 3.9+, the Fleet CLI and this skill. Only the runner needs Fleet access.

In the cloud, choose the short project name and write the JSON file outside the checkout. Set `REQUEST` to a new private file path.

```sh
python3 "$SKILL_DIR/scripts/check.py" notes smoke.yaml --prepare \
  --bundle-id "$BUNDLE_ID" --model apple/iphone-17 --os-version "$IOS" > "$REQUEST"
```

This checks the committed flow locally. It sends nothing and does not request a build. Share the request through an approved channel. The file contains the short project name, revision, flow digest, assertion count, target and a fresh request ID.

On the trusted runner, review the commit and flow independently. Select the project address and pool from your own configuration. Use the same Mac approval as for a direct check. Run once from the reviewed checkout, with `REQUEST` pointing to the received file.

```sh
python3 "$SKILL_DIR/scripts/check.py" "$PROJECT" smoke.yaml --handoff "$REQUEST" \
  --pool "$POOL" --bundle-id "$BUNDLE_ID" --model apple/iphone-17 --os-version "$IOS"
```

The helper compares the request with local inputs before any hub call. A mismatch stops the check. Add `--create` only if a disposable simulator may be created. If interrupted, check the original request and booking before trying again. A repeated check can take a new hold.

Send the successful JSON result back through the trusted channel. It omits the hold, booking, full project address and device name. Verify the request ID, revision, flow digest, bundle, target, assertions, archive digest and cleanup. The report relies on trust in the runner and channel. A handoff does not give the cloud session live access or prove that its network can reach the Mac.

### Watch from a shell without interactive input

Use this when the shell keeps background processes alive between turns. Otherwise, use an MCP server that stays connected or report that live viewing is unavailable. Wait for the approved build to be ready first. Check its project, exact commit, archive digest and bundle ID. Use its numeric ID as `BUILD`. Choose a fresh, unique hold name as `HOLD` and keep the same name throughout.

```sh
tether-fleet device connect "$HOLD" --platform ios --kind simulator \
  --pool "$POOL" --model apple/iphone-17 --os-version "$IOS" \
  --capabilities single_use --create --boot --allow-installs --no-run \
  --lease-seconds 300 --watch-private --json
```

This example allows creating a simulator and requests five minutes. Respect your hub’s limits. Save the returned `bookingId` and `sessionId`. Check that the device matches the request, the hold is active and `watchAudience` is `owner`. Give `watchUrl` privately to that owner and wait for confirmation. Before acting, recheck `tether-fleet device status "$HOLD" --json` against both IDs and the original commit against the editing workspace.

```sh
tether-fleet device install "$BUILD" --name "$HOLD" --json
tether-fleet device launch --build "$BUILD" --name "$HOLD" --json
tether-fleet device flow smoke.yaml --build "$BUILD" --name "$HOLD" --json
```

Run one command at a time. Stop on any uncertain result. Check that the expected UI assertion passed. On every exit, including refusal or a missed confirmation, disconnect your own hold with `tether-fleet device disconnect "$HOLD"`. Verify release with `tether-fleet bookings status "$BOOKING_ID" --json`. The lease limits the hold if the workspace disappears.

## If a check stops

| What happened | What to do |
| --- | --- |
| `notSeen` | No recent worker poll for this agent. Check the address, token, Mac power and worker. The helper stops early unless you explicitly pass `--queue`. |
| No matching simulator | Verify the group under `names` in `device-pools.json`. Check the pool, model and OS with `tether-fleet devices explain`. Use the full `osVersion` from `tether-fleet devices list --json` for a running worker. A runtime identifier can omit the patch number. Add `--create` only when a new simulator is allowed. |
| `busy` | Keep the existing request while the Mac finishes other work. No simulator is needed to wait. |
| `otherRevision` or `revision` | Check the approved commit, branch tip and editing workspace. Do not use a similarly named build. |
| Watch says the session ended | Check which account is signed in. Only the device token’s owner can watch a private link. The hold must still be active. |
| `capacity` or `compile` | Check available resources or compiler diagnostics on the Mac. Continue compatible tests in the cloud. |
| A reply was lost or the wait expired | Read the same request or booking before doing anything again. `--resume "$ID"` reuses a matching build request for a **new** device run. It cannot resume an old tap. |
| Work is no longer needed | Cancel your pending request with `tether-fleet builder cancel "$ID"` or `cancel_build`. Disconnect only your own hold. Verify release or deletion with `tether-fleet bookings status "$BOOKING_ID" --json`. |

The hub keeps the request for 24 hours. Pickup expires after ten minutes. A claimed build has 30 minutes including upload. The worker allows 19 minutes for checkout, compilation and packaging, leaving 11 minutes for upload and confirmation. A claim expires after 90 seconds without a heartbeat. A client wait can expire earlier. A sleeping or unreachable Mac cannot provide a native result.
