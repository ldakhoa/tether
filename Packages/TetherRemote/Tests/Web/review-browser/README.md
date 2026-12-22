# Browser review tests

This opt-in suite runs the Review panel in the mounted browser app with synthetic
devices, in-memory storage and a local clipboard stub. It runs separately from
the production browser build, the usual demo and `npm test`.

## Build and run

Use Node.js 22.18.0 or newer. Install the Web dependencies and build the WebAssembly
modules under `Packages/TetherRemote/Web/src/pkg` first. From the repository root,
choose a fresh output directory outside the source and production trees. Its parent
must exist and may not be a symbolic link. The builder refuses an existing destination.

```sh
out="$(mktemp -d)/review-demo"
Scripts/heavy.sh node Packages/TetherRemote/Tests/Web/review-browser/build.mjs --out "$out"
```

After the build succeeds, start a loopback server outside the build lock.

```sh
python3 -m http.server 0 --bind 127.0.0.1 --directory "$out"
```

Open the printed address to run all 39 scenarios. Each uses a fresh 1280 × 800
iframe. Stop the server with Control-C when finished.

| Query | What runs |
| --- | --- |
| `?case=all` | All scenarios, the default |
| `?case=ownerLost` | One named scenario with an optional `&timeoutMs=15000` |
| `?case=all&subset=visible,tabs` | Two scenarios, with an expected failure for incomplete coverage |

Save the JSON from `#review-results` or `window.__reviewBrowserResults` once the
run finishes. A single-case result verifies only that case. To validate the saved
result and run the separate local checks for the builder and result reader, use
the following commands.

```sh
Scripts/heavy.sh node Packages/TetherRemote/Tests/Web/review-browser/build.mjs --verify-results results.json
Scripts/heavy.sh node Packages/TetherRemote/Tests/Web/review-browser/verify.mjs
```

## Scenarios

| Group | Names |
| --- | --- |
| Core | `visible`, `tabs`, `pending`, `cancelled`, `navigation`, `version`, `lateEdit`, `copy`, `malformed`, `busy`, `ceilings`, `freeze` |
| Recovery and editing | `recovery`, `noChanges`, `refreshOnce`, `mirrorSave`, `failedRefresh`, `tabExit`, `filter`, `replacedImage` |
| Same-device handover | `ownerLost`, `ownerLate`, `ownerReturn`, `ownerRenew`, `ownerPending`, `ownerDirectGuestChange`, `ownerDirectGuestPendingAndRecovery` |
| Pending requests | `requestStandalone`, `requestSubmit`, `requestApproveDecline`, `requestEnded`, `requestReplaced`, `requestRefusedAndUnknown`, `requestLateDisconnectAndHold`, `requestEvictedAndGenuineEnd`, `requestReversedPendingReads`, `requestCancelledRefreshPending`, `requestDelayedSaveOrderingAndBusy`, `requestUnknownSaveInspectHistory` |
