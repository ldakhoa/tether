# Fleet dashboard

See the [closed beta decision](READINESS.md#closed-beta-decision) before inviting a team.
See the [production readiness checklist](READINESS.md) for scope, evidence and remaining work.
The [behavior checks](BEHAVIORS.md) track the pinned roadmap and release history.
The [source register](SOURCES.md) covers documentation, CLI, API and linked work.
Start a handoff with the [prioritized audit](READINESS.md#active-release-blockers-after-the-sessions-check).
Run `python3 Fleet/Tests/check_reference.py` to check the comparison index.
Supply the local Tapflow reference tree as an argument to check the pinned documents too.

From the repository root, run `make test-fleet-web` with Node.js 22.18 or newer.
It installs the locked dependencies, type-checks the dashboard, builds it into
`Fleet/Web/dist/` and runs the tests in `Fleet/Tests/`. This works without Xcode,
WebAssembly, a running hub or connected devices.

For subsequent edits, run these commands from `Fleet/Web/`.

```sh
npm run build
npm test
```

## Where to edit

- [Web/src/main.tsx](Web/src/main.tsx) mounts the React dashboard. Its shadcn/ui
  components use Base UI. [components.json](Web/components.json) places new controls
  in `Web/src/components/ui/`. Fleet owns its Tailwind scan and theme.
- [The hub](../Core/crates/tether-hub/web/) supplies HTML, routing and data controllers.
  The dashboard subscribes to the hub's updates. The device picker uses the same load
  and session reports as the device list.
- [TetherWebShared](../Packages/TetherWebShared/) contains build review controls,
  flow checks and the live store used by both browser clients. Each app resolves React
  from its own installation. Keep the shared files independent of the WebAssembly bindings.
- [Web Remote](../Packages/TetherRemote/Web/) owns the device page, stream and canvas.
  Its connection and pairing tests stay with that client.

## Run with the hub

On a Mac configured to build Tether, run `make standalone` and follow the
[local fleet guide](../docs/fleet.md). For dashboard changes alone, `make standalone-web`
refreshes the web distribution. Restart the local hub to load the new files.

The combined build serves the dashboard at `/dashboard/` alongside Web Remote.
It includes the lazy YAML comparison module, license notices and compressed assets.
The hub supplies the page shell, so the dashboard distribution alone has no index page.
Run `make test-web` to check both browser clients and the middleware together.

### Check browser ownership on a demo Mac

With `agent-browser` on PATH and its browser installed, build both CLIs and the
web distribution. Set `AGENT_BROWSER_EXECUTABLE_PATH` to use a local Chrome
executable. Run from the repository root.

```sh
make standalone-cli fleet-cli standalone-web DEBUG=1 JOBS=4
TETHER_TEST_FLEET_BROWSER=1 Scripts/heavy.sh node --test \
  --test-name-pattern='^two browser accounts|^an offline Mac' Scripts/test-flow-fleet.mjs
```

The ownership test starts a disposable loopback hub and demo daemon. QA opens and
resumes a Fake iPhone. A separate admin browser tries the same URL before
and after pairing. An admin device token checks screenshot refusal while
QA has the phone and a PNG after release. The ended URL must stay closed.
QA then watches an MCP agent. The agent can still read the UI tree with
the takeover dialog open. After QA confirms, the old agent loses access
and its exit must leave the new browser session intact. This check does
not exercise native devices or public TLS.

The offline test uses two demo Macs with identically named devices. Keep the
dashboard open and the CLI and MCP clients connected while the first Mac
disconnects. Its devices must disappear from every list. Pinned requests
must fail. Only the neighbor can run an automatic job. Cancel the job and
check that its hold clears before the next run. On reconnection, the first
device keeps its ID, gets a new revision and rejects the old one.
