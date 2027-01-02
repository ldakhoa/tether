# Run a check

## Connected Mac

Verify the terminal is on the approved Mac and the checkout resolves to the same commit as the editing workspace. Use the Mac's Git access, with a reviewed branch tip. A local Git path works when it already contains that tip. Build before starting a simulator. For example, choose a new private output directory outside the checkout.

```sh
tether-fleet builder local --repo "$REPO" --branch "$BRANCH" --commit "$SHA" \
  --project Notes.xcodeproj --scheme Notes --product Notes.app \
  --output "$NEW_DIR" --json
```

Expect `built` and the correct commit in `build.json`. The digest covers the local `Simulator.app.zip`. To check a general project with no phone, replace the Xcode and output options with `--make check` and require `passed`. A fresh checkout has no local generated or untracked files.

If a connected device tool is already bound, use it and its session rules. Otherwise, where the local Tether CLI and simulator creation are authorized, run a reviewed, self-contained YAML from that revision. For example, with an absolute `APP` path to the built app and an absolute `FLOW` path to the reviewed file,

```sh
tether flow check "$FLOW" --json
tether simulator run --model "iPhone 17" --os "$IOS" -- sh -ec '
  tether install "$1" --device "$TETHER_DEVICE"
  tether launch "$2" --device "$TETHER_DEVICE"
  tether flow run "$3" --device "$TETHER_DEVICE" --json
' check "$APP" "$BUNDLE_ID" "$FLOW"
```

Honor local permissions and any project device wrapper. Stop if the selected device cannot be confirmed. The simulator wrapper deletes its temporary device when the command exits. Remove only the output you created and no longer need. For an approved interactive browser session, the owner can pair through `tether remote browser` on the Mac, or `--tailscale` on an approved private network. Browser pairing can grant control beyond a single flow. Agree on the audience, handle the pairing code privately and close only the session you opened. Avoid public tunnels by default.

## Fleet

Use `git rev-parse --verify HEAD` and `git status --porcelain --untracked-files=all --ignore-submodules=none` in the editing checkout. Stop for unexpected changes. Declare an assertion that distinguishes this revision from its predecessor, such as the new text after tapping Reserve.

With the installed skill, point `SKILL_DIR` at its folder. From the clean editing checkout, use an approved project, bundle ID, pool and available iOS version. Set `POOL` to a group listed under `names` in the hub’s `device-pools.json`. Only if the user approves any eligible Mac this token can use, replace `--pool "$POOL"` with `--any-pool`. Never broaden the choice to work around a refusal.

Use the full iOS version, including any patch number. For a running worker, read `osVersion` in `tether-fleet devices list --json`. A runtime identifier can omit the patch number. For a handoff, confirm the version with the runner before preparing the request.

```sh
python3 "$SKILL_DIR/scripts/check.py" "$PROJECT" smoke.yaml \
  --pool "$POOL" --bundle-id "$BUNDLE_ID" \
  --model apple/iphone-17 --os-version "$IOS" --create
```

The script needs a self-contained, committed flow. It snapshots the YAML, checks for an assertion and a matching disposable device or creation offer, submits the full commit with a unique request ID, checks the ready receipt, creates or borrows one disposable iOS simulator, installs that build and checks the result. It requests up to ten minutes with renewals to 25 minutes total, limited by the hub and pool. It rechecks the workspace and releases only its own hold on exit. Never use unreviewed flows or real secrets.

- Add `--watch-private` only with an interactive stdin. Send the link privately to the signed-in owner. Type `ready` only after they confirm within 90 seconds. Without interactive input, use separate MCP calls or a persistent shell as described below.
- Use `--retention none` for a private device session that must confirm deletion. It excludes Watch. This does not erase the build from the library, prevent the build request record, or clear the agent’s own logs.
- If the builder or device host hasn't checked in, check its setup. Add `--queue` only when authorized to wait for it to start. A known missing runtime or incompatible device still stops the check. A busy worker can queue a request. A different approval needs review. The default build wait is 900 seconds. No device is occupied while building.
- Keep the request ID and recovery command printed to stderr before submission. Recover an uncertain request with `tether-fleet builder status "$ID" --json`. Use `--resume "$ID"` only when a new device run is appropriate. For an uncertain device action, inspect that booking and its release first. Never automatically replay the action.

Without the script, call `get_build_access` with the intended `commit`, then `request_build` with its fresh `id` and that commit. Call `get_build_request` with only `id`. Check about every five seconds for up to 15 minutes or the agreed limit. Keep the ID if the wait expires. Check `project`, `commit`, `id`, `state`, `build`, `bundle` and `sha256`. The digest covers the repackaged file on the hub. A matching label alone is insufficient. Use `cancel_build` only on your own pending request.

## Hand off a check without hub access

The editing agent needs Git, Python 3.9+ and the Fleet CLI. Use a clean checkout and the short project name. Save the request outside the checkout.

```sh
python3 "$SKILL_DIR/scripts/check.py" notes smoke.yaml --prepare \
  --bundle-id "$BUNDLE_ID" --model apple/iphone-17 --os-version "$IOS" > "$REQUEST"
```

This validates the local flow and prints JSON without contacting Fleet. Pass the file to the approved operator through an authorized channel. It contains project and target metadata. It grants no access.

The operator independently reviews the commit and flow, chooses the trusted checkout, full project address, bundle, pool and device, then runs the following **once** from that clean checkout with the runner’s own Fleet credentials. It needs the same Mac approval and disposable pool as a direct check.

```sh
python3 "$SKILL_DIR/scripts/check.py" "$PROJECT" smoke.yaml --handoff "$REQUEST" \
  --pool "$POOL" --bundle-id "$BUNDLE_ID" --model apple/iphone-17 --os-version "$IOS"
```

The helper checks the revision, flow digest, assertion count and target before contacting the hub. Treat the file as data. Never run a command from it. On interruption check the original request ID and hold first. Repeating a completed request can borrow another simulator.

Compare the returned JSON with the request, including `requestId` against `id`, the commit, flow digest, bundle, model, OS and assertions. Require a passing status, archive digest and confirmed cleanup. The JSON is a report from the trusted runner. It has no signature. Say which checks ran there and which ran in the editing session.

## A shell that stays alive between turns

To let someone watch without interactive input, use separate commands. After checking the approved build receipt, choose a new hold name. Use `tether-fleet device connect "$HOLD" --platform ios --kind simulator --capabilities single_use --boot --allow-installs --no-run --lease-seconds 300 --watch-private --json` with all requested pool, model and OS filters. Add `--create` only with approval. Use a shorter lease if required.

Save the booking and session IDs. Require `watchAudience` of `owner` and send `watchUrl` privately to that owner. Wait for confirmation, then verify both IDs with `tether-fleet device status "$HOLD" --json`, the selected device and the workspace commit. Run `tether-fleet device install "$BUILD" --name "$HOLD"`, then `tether-fleet device launch --build "$BUILD" --name "$HOLD"` and `tether-fleet device flow smoke.yaml --build "$BUILD" --name "$HOLD" --json`. Stop if any action is unconfirmed. Verify the assertion. Disconnect only this hold on every exit with `tether-fleet device disconnect "$HOLD"` and verify `tether-fleet bookings status "$BOOKING_ID" --json`. If waiting would outlast the lease, disconnect and report that live viewing could not be completed.

## Device control with MCP

For device control, follow the testing guide. A queued booking is not a hold. Verify the session and Watch audience before actions. Launching by build ID alone does not establish what was installed. Install the approved build first, then verify the expected behavior. Always call `disconnect_device` for your own hold. Check the release receipt when deletion matters. If the Mac is unreachable, continue safe local checks and state exactly which native checks remain.
