# Fleet dashboard

Start with the [Fleet setup guide](../docs/fleet-macs.md) to connect a Mac to a hub.
See the [provider contract](PROVIDERS.md) for device capabilities and ownership checks.
Use disposable devices and test accounts for the checks below.

From the repository root, run `make test-fleet-web` with Node.js 22.18 or newer and pnpm.
It installs the locked dependencies, type-checks the dashboard, builds it into
`Fleet/Web/dist/` and runs the tests in `Fleet/Tests/`. This works without Xcode,
WebAssembly, a running hub or connected devices.

For subsequent edits, run these commands from `Fleet/Web/`.

```sh
pnpm run build
pnpm test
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

## Dashboard type and spacing

Use the Fleet theme in [style.css](Web/src/style.css) for workspace content. Use
`text-sm` (14/20) for headings, row titles and values, and `text-xs` (13/18) for
supporting text and compact actions. Use weight and color to distinguish headings.
Reserve `text-caption` for keycaps.

Use whole Tailwind spacing steps (4px each). The page inset is 8px, the gap
between sections is 12px and the card inset is 16px. Use `--page-inset`,
`--section-gap` and `--card-inset` for those roles.

Buttons, filter tabs and toolbar fields share `--control-height` (28px) on
desktop, tablet and phone. Center header controls in a `--touch-target` (44px)
hit area on touch screens. It already includes 8px above and below the button.
A single header row measures 45px with its divider.

At tablet widths, use the same spacing as desktop. Each expanded sidebar link
fills a 28px row with a 1px gap between links. Keep the collapsed sidebar links
44px tall on touch screens. Phone tabs center a 24px icon in a 48px tall target
and keep the label available to screen readers. Full-width disclosure
rows in Resources use 8px above and below the label on desktop and tablet.

On tablets, adjacent icons in the sidebar and Devices controls share the 4px
gap so each tap target is 32px wide. When the Devices filters stack, each row
uses half the 8px gap for a 36px tall target. Check that tapping either side of
a gap activates the intended control. Keep these gaps when screen cutouts
narrow the workspace. Check that the sidebar clears the status bar and home
indicator even after scrolling.

Check the Devices page with device creation, tags and selection enabled. Compare
it with Builds, which uses the hub's HTML buttons. Test the smallest phone
width, check long status messages and tap near both edges of each control.

## Run with the hub

On a Mac configured to build Tether, run `make standalone` and follow the
[local fleet guide](../docs/fleet-hub.md#one-mac-one-command). For dashboard changes alone, `make standalone-web`
refreshes the web distribution. Restart the local hub to load the new files.

The combined build serves the dashboard at `/dashboard/` alongside Web Remote.
It includes the lazy YAML comparison module, license notices and compressed assets.
The hub supplies the page shell, so the dashboard distribution alone has no index page.
Run `make test-web` to check both browser clients and the middleware together.

### Check the dashboard on Linux or macOS

Install `/usr/bin/zip` and put `agent-browser` on PATH with its browser
installed. Set `AGENT_BROWSER_EXECUTABLE_PATH` to select a local Chrome.
Run from the repository root.

```sh
make test-fleet-dashboard JOBS=4
```

Each test starts a fresh hub on loopback with synthetic accounts. The checks
cover tablet insets, phone navigation, workspace branding, removed contributors
and conflicting team changes at desktop and phone widths. This run serves the
built dashboard without Web Remote, a device daemon or a connected device.

### Check a staged Release build

Run the **Fleet simulator frame** workflow manually on the branch under review.
The job prints the product and check commit IDs before it builds.

| Suite | Release source | Simulator selection |
| --- | --- | --- |
| `installed-current` | Selected commit | Available iPhone 17 runtimes on macOS 26 |
| `installed-current-27` | Selected commit | iPhone 17 on iOS 27.0 with Xcode 27.2 |
| `installed` | Original candidate at `473c632b9` | Same selection as `installed-current` |

The Xcode 27 check uses the same developer directory for runtime selection,
the build and both installed daemons. It stops before building if iOS 27.0
is missing. The macOS 26 checks prefer iOS 26.3.1 and 27.0. If neither is
installed, they report the missing versions and exercise the latest
compatible installed runtime.

The hosted Mac stages the CLI, daemon and dashboard in a temporary directory.
Every suite checks tablet and phone layouts in Chrome. Both current builds
run three more checks with local demo hosts. They cover a Mac going offline, starting
and releasing a stopped device, and two browser accounts competing with an MCP
client and a queued CI job. The stopped tablet check waits for an unobstructed
Start button in the same position across two animation frames. It clicks once,
checks the session and shutdown marker through reload, then ends that session.
On failure, the picture check reports whether the click reached Start, the page
showed a start failure and the active device still had its marker.

All three suites exercise keyboard input on disposable iOS simulators. After
boot, the Mac must have a spare CPU across five consecutive five-second
intervals before the guest check and again after the guest responds. Both waits
share 20 minutes. The job reports the host and guest timings separately.

The guest check has seven minutes from its first listing. If a listing times
out, the check discards the partial response and allows one fresh listing
within the same deadline. It verifies the same guest and requires three new
quick responses. A second timeout stops the check. It never repeats a boot
or an edit.

The approved profile taps the code field by identifier, as in
the native delegate test. Both profiles wait for three readings of the same
focused, nonsecure field. The test checks each result before typing again and stops if
an edit cannot be verified. Check the job log for the runtimes exercised.
The job does not publish a release.

### Check browser ownership and tablet layout on a demo Mac

With `agent-browser` on PATH and its browser installed, build both CLIs and the
web distribution. Set `AGENT_BROWSER_EXECUTABLE_PATH` to use a local Chrome
executable. Run from the repository root.

```sh
make standalone-cli fleet-cli standalone-web DEBUG=1 JOBS=4
TETHER_TEST_FLEET_BROWSER=1 Scripts/heavy.sh node --test \
  --test-name-pattern='^two browser accounts|^an offline Mac|^tablet workspace' Scripts/test-flow-fleet.mjs
```

The tablet test supplies nonzero safe area insets to the dashboard stylesheet
in a desktop browser and checks the sidebar and content bounds before and after
scrolling. Also check a full-screen tablet browser with the status bar visible.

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

### Check HTTPS and Watch with two accounts

On a Mac with the standalone CLI, daemon and Fleet CLI built, put Node 26,
OpenSSL 3 and Caddy 2 on PATH. Run one check at a time with the matching
runtime installed.

```sh
TETHER_TEST_FLEET_HTTPS=1 FLOW_ANDROID_API=35 JOBS=4 bash Scripts/test-flow-live.sh android-frame
TETHER_TEST_FLEET_HTTPS=1 FLOW_IOS=26-3 JOBS=4 bash Scripts/test-flow-live.sh ios-frame
```

The harness starts a loopback hub behind Caddy. Only the Node test process
trusts the temporary certificate. A QA account accepts an invitation over
HTTPS and receives a Watch frame over WSS. While QA holds the device, the
admin's screenshot request must return HTTP 409. After QA disconnects, the
same request must return HTTP 200 and release its hold.

The daemon and MCP client connect directly over loopback. This check does
not cover their TLS connections or access from another machine.
