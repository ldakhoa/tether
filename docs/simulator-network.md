# Offline tests on iPhone and iPad simulators

Use **Take Offline** in a fleet browser session to block new external socket connections from
the simulator you hold. **Bring Online** releases it. This is a macOS Network Extension, not
airplane mode, a proxy setting or a change to the Mac's network interfaces. Android devices use
[airplane mode](remote.md) instead.

Test with a **new connection**, not just a new request on an existing connection. An open socket,
including a web view's pooled connection, can still work. The filter alone does not tell an app its
reachability changed or close its open sockets. Loopback connections (including local development
servers), UDP port 53 and traffic the Mac cannot attribute to the simulator pass through. DNS over
TCP has no special exemption. Do not use this for isolation of untrusted software.

## Tell the app under test

The filter alone does not tell an app anything. A session can also name the app under test.
Tether then restarts that app with a small library that tells it, and only it, that it is
offline:

- `SCNetworkReachabilityGetFlags` and `nw_path_get_status` report no connection, and the app's
  `SCNetworkReachability` callbacks and `nw_path_monitor` update handlers are called when the
  state changes, both ways.
- Its open TCP connections and connected UDP sockets (QUIC) to other hosts are closed at once,
  so a pooled connection fails instead of hanging. Loopback stays.
- New connections to other hosts fail with "Network is down" (`ENETDOWN`) inside the app.

This works on a Mac without the filter too: then only that app is offline. An app that was not
told on a Mac without the filter is refused, because nothing would be offline. Bringing the
simulator online, the hold ending, or turning off offline tests brings the app back online. A
missing state file always means online, and so does one whose Tether process is gone, so a crash
on the Mac cannot leave the app offline.

A second, optional library covers Swift's `NWPathMonitor` update handlers and `NWPath.status`,
which an app reaches through Network.framework's Swift symbols and not through the C functions
above. `appTold` does not promise this part: the answer lists it only after the app's own calls
went through the library. When it is not listed, assume that Swift path code still sees the real
state and that the app learns from failed connections.

The Mac lists the capability `simulator_network_app` next to `simulator_network` when it offers
this. That takes what launching an app takes: a browser that may use `launch_app` without a
question at the Mac. The page sends `simulator_network` with
`{"offline":true,"app":"com.example.lakeside"}` and gets, for example:

```json
{"offline":true,"scope":"device","app":"com.example.lakeside","appTold":true,"appParts":["sockets","reachability","paths"]}
```

- `scope` is `device` when the filter blocks the whole simulator, `app` when only the app is
  offline.
- `appParts` names what the app confirmed: `sockets`, `reachability` (`SCNetworkReachability`),
  `paths` (the C path functions) and `swift_paths`. The library checks each part inside the app.
- `appTold` is true only when the first three are all there. With the filter, an answer can be
  offline with `appTold` false: the simulator is blocked and the app was not told everything.

`{}` reads the state, and the Mac asks the app again rather than remembering its last answer. If
the app has ended, a Mac without the filter answers `{"offline":false,"appTold":false,"appParts":[]}`.
`{"offline":false,"app":"com.example.lakeside"}` brings the app back and answers
`{"offline":false,"appTold":true,"appParts":["sockets","reachability","paths"]}`. A plain
`{"offline":false}` does the same and answers `{"offline":false}`.

Limits: a web view's networking process, extensions, widgets and other apps are separate
processes and are not told (the filter still blocks them when it is installed). The library is
loaded only into an app restarted for it; launching the app again normally removes it. A library
that Tether adds to a single launch, such as the simulated camera's, is not in the restarted app.
Android is unchanged: airplane mode already does all of this. A flow on
a held simulator uses the filter with [`network: offline`](flows.md#testing-without-a-network),
which tells no app and restarts none.
[OfflineProbe](../Tools/OfflineProbe/README.md) is a small app that logs what an app sees.

## Set up the host

This option needs a signed host and a separately signed and notarized **Tether Network.app**
from the same developer. A source or ad hoc build alone cannot enable it. Only install a filter
you trust: macOS presents new socket flows across the Mac to the extension, including process
and destination information. The extension checks metadata locally. It doesn't request payload
bytes, write traffic logs or send flow information to the hub.

1. Schedule downtime. Stop simulators, emulators and Tether servers on the Mac, including any
   `tether hub serve` process. Installing or replacing a filter can briefly disrupt other Mac
   connections, including remote shells. Work at the Mac, not through SSH or CI.
2. Put **Tether Network.app** in **Applications**. In a local terminal run `tether-fleet migrate net-filter`
   (or `tether-fleet setup ios` to also check Xcode and the simulator runtime).
   Confirm the prompt. macOS may ask an administrator to approve the extension in **System Settings
   → General → Login Items & Extensions → Network Extensions** and to allow filtering network content.
   The manager waits up to two minutes for extension approval. If that expires, finish approval
   and rerun the command. Installation alone does not select any simulator for filtering.
3. Run `tether-fleet doctor net-filter`. Check that the extension is approved, enabled and responding and
   that its version matches the app. This checks the control connection, **not** traffic blocking.
4. In the Mac app, join a fleet and turn on **Settings → Remote → Allow Debugging Tools in the
   Browser** and **Allow Offline Tests on Simulators**. The latter is off by default and resets
   when you disable debugging tools, pause fleet access or quit. A signed standalone host instead
   reads `TETHER_SIMULATOR_NETWORK=1` when starting `tether serve` with fleet sessions. Neither
   option requires browser network capture. Reload an already open browser after granting access.

Select a running simulator and wait for the live mirror. The toolbar's airplane button is in
**More Actions** in a narrow window. A click cannot acquire a session, install an extension or
turn on a disabled Mac filter. A failed check is not proof of offline operation. **Retry Network
Check** only reads the current state. If the page warns that the block ended or cannot be
confirmed, repeat any affected tests. Browser **Match** and **Verify** release the current
session's block before replaying a flow. When simulator network control is enabled
and the host has no local block, replay asks the filter to confirm the simulator is
online. If another session holds a block or the filter cannot answer, replay stops
before sending input. Use **Retry Network Check** after the prior session ends or the
filter recovers. This check cannot activate a disabled filter or lift another
session's block. An online report only confirms the absence of a filter block.
It does not verify internet access.

The filter checks the Mac user, simulator identifier and running simulator process tree. It
doesn't reapply an old block to another boot or holder. A live host renews a block every three
seconds. Permission loss, the last browser leaving the live session or an interrupted control
connection closes the channel. Without renewals a block expires after at most ten seconds, even
if the host disappears. A filter restart starts with no blocks.

## Update, recover or remove

Before replacing the app, stop the hosts and switch filtering off from the existing app:

```sh
"/Applications/Tether Network.app/Contents/MacOS/TetherNetwork" --off
```

Replace the app, then run `tether-fleet migrate net-filter`. It refuses a downgrade or ambiguous
installed versions. `--ignore-running-devices` skips the process check only; use it only after
confirming the Mac is idle. The manager checks for running `tether` commands as well as servers.
If a replacement interrupts Mac connectivity, run `--off` locally before retrying the upgrade.

`doctor net-filter` exits nonzero if the filter isn't ready or versions differ. Add `--json` to
check the filter alone in automation, without probing the default hub port. During installation,
exit 2 means approval is still needed, 3 means restart the Mac, 6 means macOS hasn't answered
in 45 seconds, and 8 means the service hasn't answered within 30 seconds of enabling it. Check
Network Extensions and run the check again before testing. A general failure returns 1.

To remove it, stop the hosts, run `--off`, move the app to the Trash and approve removal of its
system extension. Check **Network Extensions** for any remaining entry and restart the Mac if
requested. If the app is already missing but the extension remains, resolve that entry before
installing a new copy. There is no need to disable system protections.

## Building the optional app

`Scripts/build-network-filter.sh --stage-only` builds both executables and stages the app and
entitlement files under `build/network-filter`. It does not use a signing identity, activate the
extension or change any network settings. Do not install that output.

For distribution, register `dev.tether.Tether.Network` and `dev.tether.Tether.Network.Filter`
with one Apple developer team. Both need Developer ID provisioning for the content filter system
extension and the shared app group named by the team prefix followed by the extension identifier.
The containing app also needs System Extension installation. Set `TETHER_DEVELOPMENT_TEAM`,
`TETHER_SIGN_IDENTITY` (Developer ID Application), `TETHER_FILTER_APP_PROFILE` and
`TETHER_FILTER_SERVICE_PROFILE` (paths to the matching provisioning profiles). Keep them outside
the repository. Increment `TETHER_FILTER_BUILD` for each release. With no mode the script exits
before building.

Run `Scripts/build-network-filter.sh --sign` to sign the extension first and then its containing
app. Before signing, the script decodes both profiles and checks their expiry, team, app IDs
and network filter permissions. It rejects profiles restricted to test devices or permitting
debugging, and checks the manager's installation permission and any group restrictions.
Signing requests a secure timestamp from Apple. This mode checks both signatures and leaves
a local app without submitting it for notarization.

To prepare a distribution ZIP, explicitly set `TETHER_FILTER_BUILD` and set
`TETHER_NOTARY_PROFILE` to a Keychain profile for `notarytool` in addition to the signing
variables. Once authorized to sign and submit to Apple, run
`Scripts/build-network-filter.sh --sign-and-notarize` on the release Mac. It builds and signs
a fresh app, waits for acceptance, staples the ticket and packs the app again. It extracts the
new ZIP, checks both signatures, validates the ticket and runs Gatekeeper before printing the
path to `Tether Network.zip`. If signing or notarization fails, the script reports the stage
and discards the temporary package. It never installs or publishes the app.

Run `Scripts/heavy.sh bash Scripts/fixtures/network-filter.test.sh` on a Mac to check the
release steps with mock tools. Linux CI runs the same fixture without Apple credentials.

The control connection requires matching Apple team signatures in both directions. The host must
be the release Mac app or a separately signed `tether-daemon` with signing identifier
`dev.tether.tether-daemon`. The default standalone build isn't signed for this purpose.
Before deployment on a test Mac, check a fresh external connection on the selected simulator,
another simulator and the Mac, then check recovery after **Bring Online**, session loss and a
simulator restart. An enabled switch or a successful status check is not a substitute for this test.
