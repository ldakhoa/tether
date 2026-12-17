# Frozen Tapflow source register

Use with [the production checklist](READINESS.md). Snapshot date 2026-12-15.
Git tree [`6995cc7a31d84f8fe309b9af5795ea4504fed495`](https://github.com/jo-duchan/tapflow/tree/6995cc7a31d84f8fe309b9af5795ea4504fed495).
The [v0.34.0 tag](https://github.com/jo-duchan/tapflow/tree/027f66887b9f4731db86c36f056692ee7b2537ff) resolves to
`027f66887b9f4731db86c36f056692ee7b2537ff`. Use the later pinned tree for
[ROADMAP.md](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md), [VISION.md](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/VISION.md), [CHANGELOG.md](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md) and documentation.
Read [the historical releases](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L131) for earlier shipped behavior.
English documentation defines the inventory. Translation and behavioral differences
remain open under CONTRACT. No upstream code or dependencies are imported.

Each entry below is **open for individual verification** unless explicitly closed
with evidence. Its gate ID joins it to the observable acceptance criteria, Tether
implementation, test targets and remaining work in READINESS. For each documented
operation reproduce the success result and error behavior, check denied and invalid
requests leave state unchanged, and record any intentionally different interface.
For a bug reproduce the stated trigger and confirm the undesired effect is absent.
For a platform-specific mechanism document the equivalent safety property and proof.
No umbrella result closes an individual case automatically.

The [agent operation register](AGENT-OPERATIONS.md) records each pinned
provider declaration and its verification scope. Its checksums include
the declaration files and relay in addition to the documentation index.

## Fleet integration evidence

The [L1 and VID checks](READINESS.md) include local stream admission and
frame delivery after integrating Tether main a7c20280 in E45, queued input in E46 and dedicated host admission
in E47. L4 covers pressure changes before allocation in E48. E49 and E55 cover hosted iOS smoke tests for CI and VID.
E50–53 cover L5–6 private worker provisioning, retirement and local
Android turnover. E54 tests L3 saturation on a single simulated host.
E56 covers L3 and FLOW during real Android replenishment. E57 covers
L4 transport capacity with synthetic Macs. E58 checks late changes and L3 rotation.
E59 tracks a Core CI regression and E60 covers SET remote diagnosis.
E61 exercises local HTTPS and WSS for OPS, SET and P1-04.
E62 covers L6 simulator deletion acknowledgements. E63 records hosted iOS on c8c3b1c4.
E64 tracks L6 and P1-02 for negotiated runner reporting deadlines.
E65 expands Android P0-03 device isolation checks. E66 covers L6 preboot
termination and E67 covers L1 takeover and revocation. E68 records hosted
checks and E69 covers AUTH for agent spectators and idle tabs.
E70 covers AUTH and L1 roster ordering and administrator authority.
E71 repeats the local Android worker check and tracks loopback failures.
E72 covers L1 and L2 for a replacement on the same Mac connection.
E73 extends L1 and AUTH over HTTPS. E74 checks L4 dispatch under contention.
E75 covers L3 and L4 on identity loss before dispatch.
E76 records hosted PR checks for 6378d7c3. E77 covers release during worker retirement.
E78 records the local Android replenishment retest after the release fix.
E79 and E80 cover L6 and L7 using the [provider contract](PROVIDERS.md).
E81 and E82 cover observed Mac holder changes and a two-daemon restart.
E83 repeats local virtual device checks. E84 records hosted checks and runner capacity failure.
E85 and E86 cover L1 stale browser access and the hub side of session confirmation.
E87 and E88 cover negotiated Mac admission and Chrome on a demo Fleet.
E89 repeats local HTTPS and WSS checks on iOS and Android virtual devices.
E90 and E91 cover a separate admin browser and the initial hold deadline.
E92 exercises explicit agent takeover and browser ownership after MCP exit.
E93 covers marker identity and permissions for L6 simulator cleanup.
E94 records hosted checks through E86 only.
E95 checks queue deadlines and boot state at dispatch.
E96 covers local PERF process samples around Watch leases.
E97 and E98 cover L6 Android signed sessions and iOS sync monitoring.
E99 records hosted checks through E93.
E100 exercises local L1 and L3 ownership under process loss.
E101–102 cover L6 hub restarts and offline Android worker retirement.
E103 tests L3 delayed polling against the original deadline.
E104 records hosted checks through E98 and macOS runner capacity.
E105 repeats L1 ownership checks. E106–107 test L4 and L5 worker capacity.
E108 covers two stopped Android workers on the same Mac.
E109 adds paired warm Watch measurements under memory pressure.
E110 records hosted checks for 7dbb903a only.
E111 covers local MCP taps through Watch PNG arrival on both virtual platforms.
E112 records Android cold worker loss, restart refusal and manual quarantine.
E113 tests SDK idle expiry and the dedicated worker heartbeat.
E114 covers SIGKILL after a warm Android Watch frame and observed guest exit.
E115 repeats idle expiry via the device harness. E116 distinguishes macOS runner capacity from test execution.
E117 covers worker identity checks at grant and storage refusal on a disposable APFS image.
E118 repeats login and Keystore isolation with warm grant checks enabled.
E119 covers iOS simulator app markers, Keychain and camera on shared test devices.
E120 adds operator-bounded agent lifetimes and verifies expiry under activity.
E121 covers pool deadlines on local Android and iOS devices and the expanded demo suite.
E122 records Chrome and queued CI contention on a demo host (568a51aa).
E123 covers local private Android command interruption (a792f953) and dedicated workflow lint (b9ff840b).
E124 covers local device token revocation under queue pressure (bd350c0d).
E125 records all five hosted checks at 6a9f151b and the CoreDevice fallback.
E126 records active QA demotion and permanent device-token refusal (2388c8d2).
E127 records interrupted cold Android boot on hub restart, three failures and two successful repeats (79dc624c, 7391f66b).
E128 covers local private Android retirement across a hub restart (1363135c).
E129 separates hosted passes and unassigned ARM64 jobs at 1841abdf.
E130 records native preparation reporting, SIGINT, read-only denial and restart expiry (58f73235, 70b9f956).
E131 records the shared iOS native suite and local demo regression checks after 58f73235.
E132 records unavailable hosted ARM64 capacity and completed Linux, dashboard and image checks at b99ae324.
E133 covers Android daemon SIGTERM during cold boot and SIGKILL during retirement (fb506ce8).
E134 tracks the independent Linux hub CI job and local protocol test commands (7e4df054).
E135 Mac native Run mock and one-report assertions at b8dce89b.
E136 Read-only worker diagnostics cfb38011 and Android crash probe db6c145a.
E137 Stopped iOS worker diagnostics and process death at 03f4b470 and be1b78f0.
E138 6c456bc5 dedicated worker state lock, cold collision and warm replacement.
E139 71f7d3a9 daemon admission matrix and 8dd4d664 worker generation logs.
E140 Hosted da3bc73e iOS frame passed, cold login check failed. Local demo rerun on 8dd4d664.
E141 257d8df6 iOS login probe readiness and private diagnostics.
E142 Offline rollback simulation and token reconciliation at 9888ed25.
E143 Local loopback Caddy rotation and Watch at dae55ec4.
E144 CI fixture cleanup at c14f6588 and 683130ff.
E145 Hosted db592813 Rust, Docker and dashboard checks.
E146 Shared developer and CI state directory exclusion at 5b27338f.
E147 Transport timeouts under stalled output and exact idle deadline at 13f70c86.
E148 Warm pair with emulator CPU and RSS at 947d1403 on binaries 13f70c86.
E149 Six consecutive Android warm Watch windows at 58b417b0.
E150 Hosted iOS job 152777481157 at db592813, Apple simulator 26.5, including failed cold launch and separate stopped provisioning check.
E151 Local iOS suite, signed fixture and simulated launch timeout tests at 287b3d79.
E152 Local queue revision regression in fleet/circuit_tests.rs at eb18b11b.
E153 Local hub admission and expiry regressions at aed7263f.
E154 Local Fleet CLI release acknowledgement failures, including product and signal precedence at c6fc6501.
E155 Local pool expiry integration at 07aa101b with c6fc6501 binaries.
E156 Android shared discovery and direct access regression at cf3a745c, real Android 15 idle retirement and provider tests.
E157 Real two-account Android worker turnover with cf3a745c after shared discovery exclusion.
E158 Local shared and dedicated custom CoreSimulator set contention at b09d0872.
E159 Hosted Fleet checks at 64254f74, Core job logs and image and dashboard workflows.
E160 Local signed cold simulator regression after custom set locking at ed2983e7.
E161 Hosted 64254f74 iOS failure after launch and marker verification, separate frame and stopped provider results.
E162 Bounded iOS fixture timing, local 26.3 suite and synthetic deadline tests at 5c177a7b.
E163 U2 L4–6 · Local pool contention and crash fencing in FleetWorkerPoolTests.swift, daemon supervision and CLI forwarding tests at 3c42484c.
E164 U2 L5–6 · Android 15 local replenishment via Scripts/test-flow-fleet.mjs and preflight refusal tests in FleetWorkerPoolTests.swift.
E165 U2 L6 · doctor/worker.rs, CLI integration and FleetWorkerPoolLiveTests check a single logged pool slot during stopped Android provisioning, retirement and process loss.
E166 Hosted cec6c761 · Core run 49623067499 and Fleet image run 49623067470, including YAML release uncertainty and authenticated watch on a fresh volume.
E167 CI · fleet-frame.yml runs worker contention, measurement, simulator cleanup and probe regression checks.
E168 Local L4–6 · 6c2f267e parallel warm Android worker test, Fleet/watch-pair-pool-2026-12-16.json and WATCH-MEASUREMENTS.md.
E169 Hosted iOS 26.5 · cec6c761 run 49623067533, job 152823342627. CLI exit 2 during signed probe without confirmed termination result.
E170 P1-02 and hosted failure diagnosis · external.rs proof deadline and Scripts/fixtures/fleet-diagnostics.mjs allowlisted CLI classifications.
E171 P1-02 L1 L6 · external.rs and cli/external.rs exercise loss of ownership between periodic checks for commands shorter than one second.
E172 Hosted a49b56f5 · Fleet dashboard 49628918914 and hub image 49628918936.
E173 GitHub setup-node v7.2.0 action.yml at 8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce, migration from Node 20 action runtime in the four Fleet workflows.
E174 U2 L3 · queue.rs and release_before_head_expiry_does_not_require_polling_the_stalled_owner in circuit_tests.rs.
E175 Hosted Core 49628918921 at a49b56f5 and local b10ea4d0 signed iOS probe using the default simulator set.
E176 P0-03 P1-02 · Android 15 warm login, policy rotation and lease expiry on b10ea4d0 CLI with 7f48f5e9 hub.
E177 Local L1–4 · Scripts/test-flow-fleet.mjs with TETHER_TEST_FLEET_BROWSER=1 and debug builds through 7f48f5e9.
E178 P0-02 P0-03 · GitHub Actions 49628919219 job 152844296153 at a49b56f5, hosted macOS and iOS 26.5.
E179 L6 · a49589eb, d1a60058, ecc09bbc. FleetWorkerPool.swift, doctor/worker.rs and separateDaemonsShareCapacityBeforeProvisioning.
E180 Local P1-02 restart regression in FleetWorkerPoolLiveTests and preflight coverage in FleetSimulatorSlotTests.
E181 Local P1-02 and L6 restart checks in FleetWorkerPoolTests at 6fd45229 and dd4c8f8e.
E182 Hosted 0d8e96e9 Dashboard and image workflows. Both precede 6fd45229.
E183 Local Android 15 worker reuse and contention, harness a6619000 with dd4c8f8e debug binaries. See WATCH-MEASUREMENTS.md and watch-pair-dd4c8f8e.json.
E184 Hosted Core workflow 49635521315 at 0d8e96e9, before E181 and the queue changes.
E185 Local iOS 26.3 frame race with dd4c8f8e debug binaries and a6619000 harness.
E186 Hosted iOS at 0d8e96e9, local listening tests at 2492f48f.
E187 Local P1-01, L2–4. Automatic queue selection in 0b5e5467 and ab06f753.
E188 Local demo loopback CLI and hub checks, debug binaries rebuilt at 4211665a.
E189 Local P1-01 and L3–4 at 0ec17e77 and e80e75cb. See hub library device tests and Scripts/test-flow-fleet.mjs.
E190 L3 and P1-02, d9ca337c and d3d5053c. Local loopback hub, dialer and CLI tests.
E191 Local P1-04 and L3. Caddy and virtual devices on one Mac with a96fa252 and d9ca337c debug binaries. Commands in docs/fleet-proxy.md.
E192 Workflow fleet-frame.yml, Scripts/fixtures/check_fleet_slots.py and test_check_fleet_slots.py at 89a47e97. Local Swift xUnit reports and actionlint.
E193 Local Fleet queue and circuit tests 6d1130eb. Hosted Core run 49642513582 at cae2af1e predates that change.
E194 Hub refresh exchange 9dca04a9, CLI and demo 485b4e24. Local four-crate suite and Scripts/test-flow-fleet.mjs queue subset.
E195 Scripts/fixtures/fleet-https.mjs at 72a30d54, sequential live ios-frame and android-frame with TETHER_TEST_FLEET_HTTPS=1 and TETHER_TEST_FLEET_RACE=1.
E196 fd702511 Android instrumentation and Scripts/fixtures/fleet-driver.mjs. Local Android 15 cold pair and warm replenish invocations from docs/fleet-cli.md with signed session fixture.
E197 Hosted iOS 49642513791 at cae2af1e and local 7eabfa08 signed probe budget tests.
E198 FleetWorkerPool.swift and movedOccupancyStillFencesItsStateAfterProcessLoss at 3be27f10. CLI doctor worker sibling scan and Swift cross-check at 6de9e260.
E199 271c96c6 Swift Testing exit fixture with real SIGKILL before guest creation. Separate Scripts/test-flow-live.sh android-clipboard and network invocations on the local Mac.
E200 Shared device shutdown restart and hosted runner evidence from SessionCleanupTests, FleetHost, Daemon and Actions at 9dbeda96.
E201 Local shared daemon recovery and CLI admission evidence from Scripts/test-flow-fleet.mjs at 4ede03dd.
E202 Local iOS cold release and timeout through CoreSimulator at 57b2a2fb. Demo video reruns on an isolated temporary volume.
E203 Live shared shutdown contention from Scripts/test-flow-fleet.mjs and docs/fleet-cli.md at f8088012.
E204 Android 15 shutdown contention and guest process checks in Scripts/test-flow-fleet.mjs at 66b250c5.
E205 Shared daemon crash during native cleanup on iOS and Android from Scripts/fixtures/fleet-shutdown.mjs at 19422e70.
E206 Local Node 24.22.3 recovery checks and dedicated workflow 2c88987d. Hosted 0c68a5bf capacity failures recorded separately.
E207 DeviceSessions boot admission and SessionCleanupTests at bf3995c9. Reproduction on d537f8e7.
E208 Shared cold boot interruption via Scripts/test-flow-fleet.mjs and Scripts/fixtures/fleet-shutdown.mjs at 030019e2.
E209 Browser authorization and restart coverage at c4d225e7, gated self-hosted workflow at 9bd23cf5 and local shutdown repeats on bf3995c9.
E210 Chrome QA boot and session continuity with Scripts/fixtures/fleet-browser.mjs at 96e71e18. Hosted d537f8e7 workflow outcomes.
E211 P0-03 / P1-01 · Composite action 74ad7980, docs ececcfc7. Local loopback tests in .github/actions/fleet-flow/test.py.
E212 P0-01 and P1-03 · Hosted PR checks for 82c268aa, dashboard 49658889016 and hub image 49658889015.
E213 P0-03 / P1-01 · 8558dc0c, Scripts/fixtures/fleet-action.mjs, docs/fleet-cli.md and opt-in fleet-devices.yml. Local Android 15.
E214 P0-03 · c6627c89, FleetDeviceSet.verifyForAccess and FleetSimulatorSlotTests. Local iOS 26.3 stopped private set and fake device operations.
E215 P0-03 · 208823ab, daemon device-directory binding and substituted-directory regression. docs/fleet.md covers recovery.
E216 Hosted Core at 82c268aa, Actions 49658888983. Counts are per job and overlap.
E217 P0-04 / P1-02 · b18891d2 local rebuild. iOS 26.3 shared recovery with Node 24.22.3, daemon tests with Android 15 and iOS stopped provisioning.
E218 P0-02 · 82c268aa, GitHub Actions iOS 26.5 job 152951771566. Hosted pass following E197. Separate from newer directory guards.
E219 P0-03 · f759d3ac, d5ed5e55, b696f81b. Scripts/test-flow-live.sh ios-private-suite, docs/fleet-cli.md. Hosted positive run pending.
E220 L3–4 / P1-01 · f6193998, 6cd8216a, 87c4dd3b. Scripts/test-flow-fleet.mjs five-host loopback regression and fleet/circuit_tests.rs. Hosted test of this change pending.
E221 L3 · a7c0e74d, local cargo test -p tether-hub --lib rotating_supply_under_continuous -- --nocapture.
E222 Hosted CI at 6b0bc288. Core 49664953075, Dashboard 49664953033 and hub image 49664953072. Subsequent scheduler changes local.
E223 PERF · c3fb37cf, bdf0a7f0 and 8ad4c59d. Local WSS input trials with controlled daemon delay. See Fleet/WATCH-MEASUREMENTS.md.
E224 PERF · 39de345e and 8fdbce80. Fleet/watch-delay-2026-12-16.jsonl and Fleet/WATCH-MEASUREMENTS.md include short and long local results.
E225 Hosted iOS 26.5 at 6b0bc288, Actions run 49664953048, job 152973390658. Both suite failures remain open.
E226 df5da4ff cold boot budgets, agent transport tests and local four-crate regression.
E227 3cfbfdfa local external CLI fault injection, loss of a boot reply and stalled proof against loopback WebSocket.
E228 Local shared iOS 26.3 cold suite at fa7bb791, hosted Linux and dashboard checks at 23d288c3.
E229 9f4165cb P0-03 private iOS pasteboard probe and safety checks in Scripts/fixtures/ios-session, docs/fleet-cli.md.
E230 9edc7f1b resolves Node 26.15.0 half-close failure in the local delay fixture. Hosted run 49671807177 failed before simulator setup.
E231 14811b2e NET/L6 replay checks after loss of local filter state. Real process identity and simulated filter replies tested separately.
E232 fa277116 L5/L6, original simulator directory removal via NOTE_DELETE, slot retirement and hosted XML coverage.
E233 35cf5998 tests timeout and cancellation through the slot, plus prior strict daemon regression on d9a78479.
E234 bd6256e1 and d3c94aaf P0-03 Simulator pasteboard preference parsing and CI receipts.
E235 Hosted [iOS run 49674429399](https://github.com/ldakhoa/tether/actions/runs/49674429399) at ede6938f, private suite still red. Local diagnostic checks at 879f3ee2.
E236 P1-02 · a06004b1, local macOS external suite process group lifetime regression and CLI checks.
E237 P0-03 / L6 · fa14c58d, independent simulator data identity and retirement observations.
E238 L5, L6, P1-02 · 37e19450 Android 15 cold interruption and warm replenishment, PID evidence and E38 follow-up.
E239 Hosted c2093f53 [iOS](https://github.com/ldakhoa/tether/actions/runs/49679702369) and local delayed deletion and inventory checks at 0ee2a18b / e6415bcd.
E240 L1 / L6 / P1-02 · 05adb70a and 4c0f034c, delayed-timer renewal and competing boot regressions on macOS.
E241 P0-04 / L6 · bf52bed9 local shared shutdown races and d549ab1a positive CI checks.
E242 Local late reply and pre-launch lease loss regressions at 8e9f0c88 / 9c09cca3.
E243 Local #202 headless portrait video checks at 42b1dbe6 using 9c09cca3 debug binaries.
E244 Hosted 41e0e9a1 [iOS](https://github.com/ldakhoa/tether/actions/runs/49684561220) and local retirement diagnostics / Swift sampling checks.
E245 Local two-member Watch regression for E244 at 47ad38bb.
E246 Local provider deadline and replacement checks at 58a13242 and f26499c5, with shutdown races on both virtual platforms.
E247 Local multi-process contention at 1d5cca1b using 58a13242 debug binaries.
E248 Local suite boot measurements at dbdfcb71 and 77b5e1d7. Raw data and reproduction in fe75c146.
E249 Hosted 6e145760 [iOS](https://github.com/ldakhoa/tether/actions/runs/49690301334), local CI evidence split 0d32e1e3 and Swift compatibility 276f5b3d.
E250 Local simulator helper deadlines and shared iOS 26.3 login at e0617691. Required hosted test inventory f2deea25.
E251 Local iOS 26.3 readiness and shutdown checks 0a3c5526, mandatory hosted readiness checks 0232c254.
E252 Hosted 1812b4b9 frame, pool, clipboard and cleanup passed. Both live suite ownership checks timed out.
E253 Local ownership proof timing 78d7784d and bounded CI diagnostics 497d5681. Hosted E252 cause unresolved.
E254 Private iOS simulator late session and retirement fencing 5bcb5ae6. Provider fake races and stopped iOS 26.3 provisioning only.
E255 Android worker terminal claim checks b4aeb64a and stopped AVD gate c9d4719b. Local Android 15 warm suite and expiry.
E256 Hosted 512242e0 iOS 26.5 Xcode 26.6 [job](https://github.com/ldakhoa/tether/actions/runs/49701651389/job/153100196526) passed cold and two-account private suites with independent retirement evidence.
E257 Local joined-Mac agent boot persistence efda6cd0, deadline guard 835aeff4 and CLI crash drills 869bea3c on iOS 26.3 and Android 15.
E258 8c184c82 shared start journal substitution checks, local iOS 26.3 and Android 15 CLI interruption reruns.
E259 Hosted 3da32c6b [iOS](https://github.com/ldakhoa/tether/actions/runs/49706502328) private proof timed out after local send. Core macOS retried after runner allocation failure.
E260 P1-03 · 340d9688 syncs main 0.6.0 and fixes PR workspace lock drift. Local locked metadata and notices passed.
E261 P0-03 / L6 · 3aaec9ca local ownership proof measurements include the in-flight Watch frame wait. Hosted attribution pending.
E262 P0-04 / P1-02 · 6a217842 local Chrome QA boot interruption on iOS 26.3 and Android 15 plus local CLI regression.
E263 P0-04 / P1-01 · 8332a61e local admission regression fixed. Hosted 79dafc81 shared suite passed, private boot lost its connection.
E264 L6 / P1-02 · 2033071b and 5e7f52c3 local APFS ENOSPC boot refusal and recovery, Android 15 storage pressure. Hosted coverage pending.
E265 P1-02 / L6 · d771de33 and e4dad21b separate renewal timeout, owner refusal and peer loss. Local iOS shared circuit verified. Hosted attribution pending.
E266 AUTH / L1 / L3 · 0bb5447b blocks late grants following token revocation during Mac preparation. Local loopback and demo coverage.
E267 L1 / P1-02 · 2531a507 charges circuit setup against the selected Mac lifetime. Paused clock and local demo coverage.
E268 P0-03 / L6 · GitHub iOS 26.5 run 49715445139 on 06dbc036 failed both cold boots before native verification.
E269 L6 / P1-02 · 15d13a5e guards Mac lease mutation after Swift cancellation. Reproduced with local SessionCleanupTests.
E270 AUTH / L6 · b2b7f7b0 checks link generation during renewal. Local iOS 26.3 cold shared suite and Swift evidence.
E271 L6 / P0-03 / P1-02 · Android API 35 local warm worker login and native expiry on the b2b7f7b0 debug build.
E272 L1 / L3 / L6 · 9c476ced lost circuit setup across loopback WebSockets and a fresh successor request.
E273 AUTH / L1 · d54e5e5d rechecks device credentials and live lease on writes to the Mac. Local blocked stream fixture.
E274 AUTH / L1 · c3383c6c checks the reverse path under backpressure. Rebuilt local hub and demo CLI suites.
E275 P0-03 / P1-02 · Hosted efb3b3a3 iOS 26.5 passed both private accounts, shared runner proof timed out after installation.
E276 PERF / P1-02 · c6524c17 adds iOS suite scheduling gap and total host CPU observations, including failures.
E277 L1 / L2 / L7 · 4a726956 and aa6dd08b reject duplicate device IDs in Swift and Rust. Local provider fakes.
E278 L1 / L2 / L7 · 4c8946ba requires complete direct provider lookup for pinned actions. Local iOS and Android MCP contention and recovery.
E279 L1 / P0-04 · 11f2974b pins maintenance across Mac teardown. Local suspended-open provider replacement regression.
E280 L1 / P0-04 · e8ab1970 rejects teardown spanning observed ID disappearance or temporary collision. Four fake inventory transitions tested locally.
E281 P0-04 / L1 · 515525ba excludes new registry work while Mac maintenance is in flight. Successful and failed shutdown exercised locally.
E282 P0-04 / L1 · 958d33fb requires five registry tests in hosted simulator workflow. Local xUnit check and workflow lint passed.
E283 P0-04 / L1 · 57a50268 excludes teardown and duplicate boot while the Mac registry starts a device. Local iOS 26.3 and Android API 35 loopback races passed.
E284 P0-02 / P1-02 · 557608fd bounds the Fleet harness pre-test bootstatus wait. Local iOS 26.3 boot timing and verified removal.
E285 P0-04 / L1 · c5ba481f and 352a8061 pin delayed shutdown to a registration and retire replaced holds. Two fake race variants plus live local loopback checks.
E286 P0-04 / L1 · 8601914d invalidates device grants before registry updates arrive. Frozen-consumer regression and local Swift suites.
E287 L1 / P0-04 · Debug 60c7d771 passed local iOS 26.3 and Android 15 pinned contention after synchronous registration invalidation.
E288 P0-02 / P0-03 / PERF · ae8c0531 separates the first shared iOS login boot from restart measurements. Three live iOS 26.3 cases and Node fixtures passed locally.
E289 P0-02 / P0-03 / P1-02 · Hosted e2f7c870 simulator run 49723502275 failed setup and two renewals. Three other workflows passed.
E290 L3 / L4 / P1-01 · 26b1c891 returns unused alternatives to parallel workers after a confirmed grant. Three demo Macs and earlier MCP ticket exercised.
E291 P0-02 / P1-02 · d0f2ed19 separates hosted frame account setup from first boot. Local ordinary and contested iOS frames passed.
E292 P0-04 / P1-02 / L6 · c762779f retains both turns during a dispatched boot. e4f5f99b tests hub restart on shared devices. Local iOS recovery passed.
E293 L6 / P1-02 · Local Android 15 shared emulator recovery passed the same e4f5f99b hub interruption test as iOS.
E294 P0-04 / P1-02 / L6 · ba6eb959 kills the temporary hub during shared shutdown and tests revision fencing, native exit and reuse locally on both platforms.
E295 P0-02 / P0-03 / P0-04 / P1-02 · Hosted 6ca38063 passed frame, cold shared suite, two private iOS leases and named cleanup suites under high aggregate CPU use.
E296 L3 / L4 / P1-01 · 062b6aa6 and 7d53ce97 recheck a previously saturated Mac without moving existing tickets or extending their deadline.
E297 AUTH / L1 / L3 · bf405c21 retires idle Watch feeds and blocked sends. ba6a03cd verifies queued QA tokens stay invalid after immediate role restoration.
E298 User-reported purple dashboard to blue Web Remote transition. Reference Packages/TetherRemote/Web/src/style.css and local Chrome against an isolated hub.
E299 PERF · Local alternating QA and admin MCP grants, Scripts/test-flow-fleet.mjs at cef73537. Fleet/WATCH-MEASUREMENTS.md and anonymized handoffs-2026-12-16.jsonl at 59414f2e.
E300 L7 · Local credential checks in Scripts/test-flow-fleet.mjs and limits in Fleet/PROVIDERS.md at 92bfbe3b.
E301 P0-02 / P1-02 · Hosted iOS 49735546327 at 1e550418, local priority inheritance and lock checks in 11b5944c.
E302 UX1–3 · User requested Settings in the sidebar footer and a theme selector in Settings. Local Chrome checks with hub and built Fleet assets at 0b94fab5, f50f6fad and 1bcbf67b.
E303 P1-02 / L6 · Interrupted native suites on shared iOS and Android at e99d77b8 and 66a46b65. UX3 standalone package verification for E302.
E304 P0-02 / P1-02 hosted e3d849e6 lease renewal failure, cold simulator removal and private two-account control.
E305 P1-02 / L6 · Agents-only reusable AVD exit policy, SDK heartbeat and pre-teardown death observation on local Android API 35.
E306 L7 / P1-02 · Joining daemon child credential boundary measured with isolated API, writer and MCP values on a disposable API 35 emulator.
E307 P1-02 / L6 · Booted private iOS daemon interruption, identity-bound test cleanup and refusal checks at 29e02be3 and e5507330.
E308 L6 / P1-02 · b8b73650 managed Android active command through two SDK timer periods, fresh Watch connection and post-loss exit.
E309 P1-02 / L6 · 9f267802 and d57c11e2 shared boot interruption and missing run setup acknowledgement.
E310 P1-02 / RUN · e55c77a4 distinguishes pre-launch interruption from a driver that had already started.
E311 P0-02 / P1-02 · Hosted 40a6503e shared and private simulator proof timeouts before the scheduling trial.
E312 P1-02 / P0-04 · 41011cb6, SessionCleanupTests.renewalRechecksAfterScopeLookup, required by check_fleet_slots.py --leases.
E313 P1-02 / P0-04 · 3dd70a0c, SessionCleanupTests.startRechecksAfterRegistration, required by check_fleet_slots.py --leases.
E314 P1-02 / P0-04 · 96d815e4, SessionCleanupTests, HubLinkTests, check_fleet_slots.py --leases and eight targeted test-flow-fleet.mjs demo cases.
E315 P1-02 / L6 · 96d815e4, Scripts/test-flow-live.sh shared boot loss, local iOS 26.3 and Android 15.
E316 P1-02 / P0-04 · 6c43edae HubLinkTests.replacingTheLinkDuringAdmissionPreservesTheUnusedWorker, 4a40a461 fleet-frame.yml and check_fleet_slots.py --link.
E317 P0-03 · 13cebdca, Scripts/fixtures/ios-session/SessionProbe.m, probe.mjs and the shared iOS 26.3 login suite.
E318 P0-03 · 54b78ef2, Scripts/fixtures/ios-session/SessionProbe.m, private.test.mjs and docs/fleet-cli.md, local iOS 26.3.
E319 L1 / L3 / P0-04 · dfe2d475, 15d2c7ae, DeviceSessions+Starts.swift, hub_link/agent.rs and the Fleet MCP cold boot regression.
E320 L1 / P0-04 / P1-02 · 9ae70497, interruptQueuedBoot in Scripts/test-flow-fleet.mjs, fleet-devices.yml and docs/fleet-cli.md.
E321 P0-02 / P1-02 · Hosted 49750119508 at 228a88fa and 1580a6a7 Scripts/fixtures/live-report.mjs and tests.
E322 L1 / MEDIA · 95699dfb, local Scripts/test-flow-fleet.mjs and separate APFS volume video checks.
E323 P0-04 / L6 · 27a4d88a Core/crates/tether-fleet/src/doctor/worker.rs and tests/cli.rs, SessionShutdownStore.swift, docs/fleet-cli.md.
E324 P0-04 / P1-02 · 832a270e Scripts/fixtures/fleet-shutdown.mjs, Scripts/test-flow-fleet.mjs, local iOS and Android interruption drills.
E325 P1-02 / L6 · a3f8b52c Core/crates/tether-hub-link/src/agent.rs and agent/tests.rs, paused Tokio clock.
E326 P1-02 / L1 · 36f484bf Core/crates/tether-hub/src/http/devices/live.rs, devices.rs and tests/library/devices.rs.
E327 L6 / P1-02 · af3453ba make standalone-cli fleet-cli DEBUG=1 JOBS=4, E320 native drills and tether-hub history::tests::measures_a_month --ignored.
E328 P0-03 / L6 · af96b033 Scripts/fixtures/android-session/SessionProbe.java, receipt.mjs and tests, fleet-driver.mjs, Scripts/test-flow-fleet.mjs and docs/fleet-cli.md.
E329 P0-02 / P0-03 · 2a48cd28 Scripts/fixtures/ios-session/Info.plist and SessionProbe.m, local FLOW_IOS=27-0 and 26-3 Scripts/test-flow-live.sh.
E330 L1 / L2 · bfe715d2 H/src/fleet.rs and fleet/circuit_tests.rs, DeviceSummary in tether-hub-link/src/protocol.rs.
E331 L2 · e5f1fd7e H/src/http/devices.rs and docs/fleet-cli.md, e7760861 runs 49757011738, 49757011886 and 49757011746.
E332 L1–4 / MEDIA · dc5f6f85 Makefile test-flow-fleet and Scripts/test-flow-fleet.mjs, E322 volume procedure.
E333 P0-02 / P0-03 / P1-02 · e7760861 hosted 49757011749 and 93c7d17c Scripts/fixtures/fleet-simulator.mjs and tests, TETHER_TEST_FLEET_RACE=1 ios-frame.
E334 MEDIA / P1-02 · 800c57fa Core/crates/tether-ffi/src/hub_link/agent.rs, tether-hub-link/src/agent.rs and tests, Scripts/test-flow-fleet.mjs static-device case.
E335 MEDIA / L6 · 800c57fa Scripts/test-flow-fleet.mjs external suite, Scripts/fixtures/check-suite-video.swift and E322 volume procedure.
E336 SES-EXP · 65cc3f4e DeviceSessions.swift, SessionCleanupTests.swift, check_fleet_slots.py and docs/fleet.md.
E337 SES-PIN · 9647b93e R/Web/src/{App.tsx,lib/deviceLink.ts}, web-device-link, web-fleet-build and Scripts/fixtures/fleet-browser.mjs.
E338 CONTRACT · [Behavior checks](BEHAVIORS.md) and READINESS include the 16 Dec review of Fleet 89364d1e and both Sessions fixes.

E339 SES / P0-04 · 9647b93e, Scripts/test-flow-live.sh, Scripts/test-flow-fleet.mjs interruptQueuedBoot and Scripts/fixtures/fleet-browser.mjs.

E340 SES-END · H/src/fleet.rs, H/tests/sessions.rs, Packages/TetherAgent HubLink and HubLinkTests, Core/crates/tether-hub-link/src/connector.rs.

E341 L4-COUNT · R/Sources/TetherRemoteHost/DeviceSessions, SessionCleanupTests, Scripts/fixtures/check_fleet_slots.py and docs/fleet.md.

E342 L4-WAIT · C/src/flow/runner/fleet.rs and fleet/admission_tests.rs, docs/flows.md.

E343 SES / UX1 · Scripts/fixtures/fleet-browser.mjs, FLOW_IOS=26-3 TETHER_TEST_BROWSER_BOOT_LOSS=1 bash Scripts/test-flow-live.sh ios-suite.

E344 L5-MCP · Packages/TetherAgent HubLink.beginAgentStart and HubLinkTests, Scripts/test-flow-fleet.mjs, .github/workflows/fleet-frame.yml, docs/fleet.md.

E345 CI · .github/workflows/fleet-frame.yml steps 9 and 10, GitHub Actions for 89364d1e.

E346 U1 / L1–4 · pinned CHANGELOG.md L276–277 and L283–285, R/Tests/TetherRemoteTests/DeviceSessionsAdmissionTests.swift, R/Sources/TetherRemoteHost/DeviceSessions+Starts.swift within DeviceSessions, Fleet/Tests/web-fleet-hub.test.ts.

E347 SAFE-CONTROL · H/src/{control.rs,control/writer_tests.rs,fleet.rs,fleet/control_wait_tests.rs,http.rs}, H/tests/sessions.rs and Core/crates/tether-hub-link/src/connector.rs.

E348 SES-PROMPT · Core/crates/tether-remote{,-ffi,-wasm}, R/Sources/TetherRemoteHost/HostClientSession+Sessions.swift, DeviceSessions, TetherRemoteClient/RemoteSession.swift, R/Tests/TetherRemoteTests/HostSessionsTests.swift.

E349 L4-LIVE · R/Sources/TetherRemoteHost/DeviceSessions/DeviceSessions+Starts.swift, SessionWording, DeviceSessionsAdmissionTests and SessionCleanupTests. Pinned packages/relay/src/RelayServer.ts L3648–3683 and __tests__/hostBootGate.relay.test.ts L684–705.

E350 P0-04 · TETHER_TEST_BROWSER_BOOT_LOSS=1 bash Scripts/test-flow-live.sh ios-suite and android-suite on the local Mac. Same demo checks as E337 and E344.

E351 SAFE · swift test --package-path Packages/TetherRemote -j 4 with and without --no-parallel. BrowserAccessTests.swift, EmulatorNetworkRecoveryTests.swift and related loopback suites.

E352 CI · job 153330688063 on macos-26. Scripts/test-flow-fleet.mjs externalSuite, fleet-diagnostics.mjs, tether-hub-link/src/agent.rs run_claimed. Compare E295, E311 and E333.

E353 L4 L6 · R/Sources/TetherRemoteHost/DeviceSessions/DeviceSessions.swift update. R/Tests/TetherRemoteTests/SessionCleanupTests.swift outsideBootCannotConsumeCapacityOrBeEvicted, browserRestartAndHandoffKeepOriginalBootOwnership and joinedMacLeavesOutsideAndPreexistingBootsRunning.

E354 L4 U2 · R/Sources/TetherRemoteHost/DeviceSessions/DeviceSessions+Starts.swift, HostClientSession.startsDevice, tether-core/src/tools/session.rs. DeviceSessionsAdmissionTests.idleLocalGuestStaysWhileAnyBrowserIsWatching and RemoteToolTests.browserBootToolJournalsBeforeDispatch.

E355 SES · R/Web/src/lib/pageSessions.ts and sessions.ts, App.tsx, components/Sessions.tsx and CanvasPanel.tsx. Scripts/fixtures/fleet-browser.mjs checkMemberTabs, Scripts/test-flow-fleet.mjs two browser accounts and browser cold boot with TETHER_TEST_FLEET_BROWSER=1.

E356 CI SAFE · tether-hub-link/src/agent/local.rs LeaseTrace, agent.rs run_claimed and Scripts/fixtures/fleet-diagnostics.mjs leaseEndings. TETHER_TEST_PROOF_TIMING=1 in debug builds only.

E357 CI L1 · .github/workflows/fleet-frame.yml, Scripts/fixtures/check_fleet_slots.py --leases and R/Tests/TetherRemoteTests/SessionCleanupTests.swift renewingAgentReschedulesExpiryWithoutWakingMembers and renewingAgentKeepsEarlierConfirmationDeadline.

E358 SAFE · R/Sources/TetherRemoteKit/RemoteChannel.outgoing, TetherRemoteHost/WebClientServer.relay and TetherRemoteClient/RemoteSession. BrowserAccessTests.relayCanDialAFormerClientPort and LoopbackTests. swift test --package-path Packages/TetherRemote -j 4 with and without --no-parallel.

E359 SES SAFE · Scripts/test-flow-live.sh ios-suite and android-suite, FLOW_IOS=26-3, FLOW_ANDROID_API=35 and TETHER_TEST_BROWSER_BOOT_LOSS=1. Protocol 14, E356 timing, E358 loopback.

E360 L1 SAFE · H/src/fleet.rs, fleet/circuit_tests.rs pending_circuit and inspection_requires, fleet/queue.rs and http/devices/inspect.rs. Paused-time synthetic inventories, cargo test -p tether-hub.

E361 L4 L5 · R/DeviceSessions.retireIdleWorker, TetherDaemonCore/FleetWorkerCapacity, FleetWorkerPool, Daemon, SessionCleanupTests, DaemonShutdownTests and FleetWorkerPoolTests. Compare pinned packages/relay/src/RelayServer.ts freeOneForMemory and admission/capacity.ts.

E362 CI L5 · Scripts/test-flow-live.sh android-pressure, FleetPressureLiveTests, .github/workflows/fleet-devices.yml and Scripts/fixtures/check_fleet_slots.py --slots and --leases. Hosted results pending a later push.

E363 L3 / L4 · 3a7ba38c C/src/flow/fleet.rs group_queued, flow/runner/fleet.rs and Scripts/test-flow-fleet.mjs, two waiting workers.

E364 L5 / L6 · 2273a9f3 TetherDaemonCore FleetWorkerPool.swift and pool tests including unconfirmedExitAndUnexpectedContentBlockReuse.

E365 AUTH · 3e25c4f6 H/tests/accounts.rs, local HTTP and persisted state.

E366 AUTH / OPS · 20f16008 Scripts/fixtures/fleet-restore.mjs, Scripts/test-flow-fleet.mjs offline snapshot and docs/fleet.md.

E367 SAFE · 1a94423c tether-hub-link/src/protocol.rs, connector.rs, H/src/http.rs, http/devices.rs and control/writer_tests.rs.

E368 MCP · 7eaca1fd C/src/fleet_mcp/devices.rs, tether-hub-link/src/agent.rs, tether-core/src/tools/session.rs, docs/fleet.md.

E369 CONTRACT · Dated linked work supplement below and Fleet/BEHAVIORS.md.

E370 SAFE / WATCH · d648911a H/src/http/watch.rs, H/tests/library/watch.rs and tests/library.rs.

E371 L4 · 1d357932 DeviceSessions+Starts.swift, DeviceSessionsAdmissionTests.swift and Scripts/fixtures/check_fleet_slots.py --leases.

E372 L4 / MCP · 39d48d4f tether-hub-link/src/agent.rs with_deadline and H/src/http/devices.rs. 0981617b C/src/fleet_mcp/devices.rs late_grant_and_boot_reply_do_not_restore_the_connection.

E373 CI · c3aaf2b3 hosted [Core](https://github.com/ldakhoa/tether/actions/runs/49782590599), [dashboard](https://github.com/ldakhoa/tether/actions/runs/49782590080), [image](https://github.com/ldakhoa/tether/actions/runs/49782590471), [iOS](https://github.com/ldakhoa/tether/actions/runs/49782590210).

E374 CI-FRAME · 522f920c Scripts/fixtures/fleet-input, live-report.mjs and Scripts/test-flow-fleet.mjs. First iOS run predates final harness.

E375 CI-FRAME · 6ed93326 .github/workflows/fleet-android-agent.yml, Scripts/fixtures/android-agent-ci and [native measurements](WATCH-MEASUREMENTS.md#direct-android-agent-coverage).

E376 L4-BOOT · f3f3b309 and cf1ada81 DeviceRegistry.virtualDeviceCheck, HubLink, FfiAgentRequest, FleetLocalProofTimer and live-report.mjs. See E373 for the earlier timeout.

E377 L1-CACHE · b7d9b83b TetherCore/DeviceRegistry.swift, DeviceIdentityTests.swift, Scripts/fixtures/check_fleet_slots.py.

E378 CI-FRAME · 76fd6452 Scripts/fixtures/fleet-input, [targeted trials](WATCH-MEASUREMENTS.md#targeted-touch-and-field-readback).

E379 CI-FRAME · 9a7e2dd3 fleet-frame.yml and fleet-devices.yml. See E375 for fleet-android-agent.yml.

E380 AUTH · a81feb26 H/tests/library.rs, H/src/accounts.rs and H/src/library.sql. Compare pinned CHANGELOG L45 and packages/relay/src/lib/removedMember.ts.

E381 AUTH / UX · 2a146720 H/web/account.js, W/Members.tsx and Scripts/fixtures/fleet-team.mjs. Run TETHER_TEST_FLEET_BROWSER=1 with Chrome and Scripts/heavy.sh node --test --test-name-pattern='^stale Team ' Scripts/test-flow-fleet.mjs on the rebuilt CLIs.

E382 AUTH-LINK · f18b288b H/tests/accounts.rs, legacy H/src/accounts.rs at 0c9acf3a and docs/fleet.md. See E365–366 and pinned CHANGELOG L125.

E383 L5 / L6 · c9145098 AndroidBackend.provisionWorker, DedicatedEmulator, FleetAVDHome, FleetFileOperations, FleetEmulatorSlot and related Swift tests. TETHER_TEST_FLEET_IMAGE=system-images/android-35/google_apis/arm64-v8a/ with FleetEmulatorSlotTests and FleetAVDHomeTests. FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-pressure.

E384 L3-SPREAD · e661068e C/src/flow/fleet.rs group_queued and scheduling_tests. Scripts/test-flow-fleet.mjs with opt-in browser cases. E363 covers the original balanced example.

E385 CI-FRAME · fbb42f47, workflow run 49792695573 and Scripts/fixtures/android-agent-ci/probe.py. Follow the running macOS run 49792695424 separately.

E386 SES · Fleet/Web and R/Web npm test, make standalone-web DEBUG=1 JOBS=4, Scripts/test-flow-fleet.mjs with TETHER_TEST_FLEET_BROWSER=1 and test names starting browser cold boot and two browser accounts. TetherRemote swift test --no-parallel filtered to DeviceSessionsTests, DeviceSessionsAdmissionTests, HostSessionsTests, SessionCleanupTests, SessionConfirmationTests and RemoteToolTests/browserBootToolJournals. Scripts/fixtures/check_fleet_slots.py --leases. cargo test -p tether-hub --test sessions. Follow up against pinned CHANGELOG L214, L230, L907, L934 and L969.

E387 CONTRACT · Fleet/Tests/check_reference.py. The offline source index covers all 630 behavior links, documentation paths, API and CLI lines and linked work IDs. The optional content check hashes each relative UTF-8 path, NUL and binary SHA-256 digest, in sorted order, for README.md, VISION.md, ROADMAP.md, CHANGELOG.md and 104 product Markdown files under docs. Repository instructions are excluded. Issue timestamps and PR context remain dated observations. An open source row inherits the named READINESS gate and requires individual evidence for its stated outcome, error behavior and differences.

E388 SAFE-WS · tether-hub-link/src/byte_stream.rs, H/src/http/devices.rs relay, Scripts/fixtures/fleet-diagnostics{,.test}.mjs and Scripts/test-flow-fleet.mjs. TETHER_TEST_FLEET_WIRE=1 is limited to debug interactive input plus keyboard. Raw local samples and commands in WATCH-MEASUREMENTS.md. Does not measure the hub control channel.

E389 L5 L6 · TetherDaemonCore FleetWorkerPool.PressureLock and FleetWorkerCapacity.Retirement, FleetWorkerPoolTests.pressureUnlockDoesNotWaitForInheritedDescriptors, Scripts/fixtures/check_fleet_slots.py --slots. Use fleet-frame.yml stopped provisioning step with FLOW_IOS=26-3 locally. Hosted run 49792695424 predates this fix.

E390 CI-FRAME · Scripts/fixtures/fleet-input/timing{,.test}.mjs and Scripts/test-flow-fleet.mjs. A simulated late success, timeout, duplicate, stopped or replaced simulator must not cause a launch or retry. Local command from WATCH-MEASUREMENTS.md interactive circuit section. No production ownership or lease deadline changed.

E391 CI-FRAME · Scripts/fixtures/fleet-input/Pulse.java, android-agent-ci/{probe.py,hosted.py,test_probe.py}. Use the direct probe docstring with a new avdmanager Pixel 5 Google APIs 35, TETHER_ISOLATED_TEST_DEVICES and the Mac with-emulator wrapper. E388 interactive command for full Fleet. Previous hosted x86_64 failure in E385.

E392 L5 L6 · FleetSimulatorSlot.retire, FleetSimulatorSlotTests.lateProviderCleanupStillRequiresBothOriginalDirectories, FleetSimulatorSlotLiveTests, Scripts/test-flow-fleet.mjs and docs/fleet.md. Follow the E389 command. Only runs with TETHER_TEST_FLEET_RUNTIME exercise the 47 s delayed filesystem case. Live stopped simulator measurement reported independently.

E393 AUTH-MEMBER · H/web/library.js, Packages/TetherWebShared/FleetReview.tsx and the two web-fleet-hub and web-fleet-review test suites. The review responses keep the existing string types when the name is absent.

E394 L1 L4 AUTH · Core/crates/tether-core/tests/device_holds.rs pinned_tap_intents_stay_local_and_recheck_ownership_after_hit_testing, tools/exec.rs, tools/routing.rs, TetherDaemonCore/DaemonBrowser.swift, BrowserCaptureTests, BrowserJevSettings and JevAPIKeyStoreTests. Check both explicit targeting and post-tap observations with cargo test -p tether-core -p tether-ffi, run the named Swift suites and Scripts/test-flow-fleet.mjs with TETHER_TEST_FLEET_BROWSER=1.

E395 L1 USB · App/Tests/FleetUSBTests.swift, TetherCore/DeviceRegistry and TetherRemoteHost/DeviceSessions+Registry. Run xcodebuild test for the macOS Tether scheme with -only-testing:TetherTests/FleetUSBTests. Verify independent unshare and unplug paths, a fresh session and denial of stale grants.

E396 AUTH-MEMBER · H/src/accounts.rs, H/src/history.rs migration 11, H/src/http/library.rs, H/src/library.rs and H/tests/library.rs. From Core run cargo test --locked -p tether-hub --lib --test library contributor. Follow docs/fleet.md for backup and restore. Compare pin #1327 and CHANGELOG L45, including images and deletion rights.

E397 AUTH-MEMBER UX · Scripts/fixtures/fleet-team.mjs and Scripts/test-flow-fleet.mjs. With standalone and Fleet clients built, run TETHER_TEST_FLEET_BROWSER=1 Scripts/heavy.sh node --test --test-name-pattern='^review after contributor|^offline snapshot|^stale Team' Scripts/test-flow-fleet.mjs using agent-browser and Chrome. The synthetic stream uses no camera, microphone or personal profile.

E398 CI-FRAME · .github/workflows/core.yml, fleet-frame.yml and fleet-android-agent.yml. Reproduce the guide check from Core with cargo test --locked -p tether-cli --test cli skill::. See WATCH-MEASUREMENTS for the direct hosted DEX test and E391 for its local counterpart.

E399 L2 L1 L3 L4 · tether-hub-link/src/device_filter.rs and protocol.rs, H/src/fleet.rs and http/devices.rs, H/tests/library/devices.rs, H/src/fleet/circuit_tests.rs, tether-cli/tests/flow/fleet.rs, C/src/flow/fleet.rs and fleet_mcp/devices.rs. From Core run cargo test --locked -p tether-hub -p tether-hub-link -p tether-fleet-client -p tether-ffi -p tether-cli --no-fail-fast. Compare pinned CHANGELOG L429 and packages/agent-core/src/types.ts L94. See PROVIDERS.md and docs/fleet-cli.md for selection and authority.

E400 AUTH L1 CI-FRAME · Packages/TetherDaemon/Sources/TetherDaemonCore/Daemon.swift and DaemonBrowser.swift, BrowserCaptureTests, TetherRemote/Tests/TetherRemoteTests/JevAPIKeyStoreTests.swift and TetherCore/JevScope.swift. Reproduce with the Core workspace tests, Swift package tests under Scripts/heavy.sh, Mac SettingsNavigationTests, JevSettingTests, FleetModelTests and FleetUSBTests, both web npm test scripts and make standalone-web. Tether base 78f9f87b is unrelated to the frozen comparison pin.

E401 CI-FRAME PERF · Scripts/fixtures/fleet-input/keyboard.mjs and keyboard.test.mjs. Run node --test Scripts/fixtures/fleet-input/*.test.mjs. The iOS reproduction uses the E388 interactive configuration and an isolated fresh simulator. Do not intentionally fill a shared host for this test.

E402 L2 L4 L7 · Packages/TetherCore Device and DeviceSession, TetherSimulator SimulatorMapping, TetherAndroid AndroidBackend, TetherAgent HubLink, Core/crates/tether-ffi/src/hub_link.rs and Scripts/test-flow-fleet.mjs. Rebuild both CLIs with DEBUG=1. Run the provider device features test with node --test, the two E388 jobs and the suites in the E402 entry. The per-provider table in PROVIDERS.md distinguishes static support from live checks.

E403 L1 L3 AUTH CI-FRAME · Core/crates/tether-hub-link/src/connector.rs HostActions and Link::publish, tether-ffi/src/hub_link.rs Actions, Packages/TetherAgent HubLink and HubLinkTests, Scripts/fixtures/check_fleet_slots.py and fleet-frame.yml. From Core run cargo test --locked -p tether-hub-link -p tether-ffi -p tether-hub. Repeat reports_each_status_until_it_is_stopped, stopping_before_welcome_still_reports_the_initial_and_terminal_status_once, session_changes_are_dropped_with_their_control_connection and wakes_subscribers_only_when_the_state_changes. Run swift test with the workflow filter and verify the generated XML with --link. Run Scripts/test-flow-fleet.mjs with TETHER_TEST_FLEET_BROWSER=1 and a separate isolated APFS run for the reserve and shutdown checks.

E404 CONTRACT L2 L7 · AGENT-OPERATIONS.md links to the three pinned declaration files and the relay. Verify Fleet/Tests/check_reference.py both offline and with a local copy of the pinned tree. Run python3 -I -B -m unittest discover -s Fleet/Tests -p test_check_reference.py for missing, duplicated and renamed operations, wrong platforms, incomplete evidence and source drift.

E405 BETA · User question on 16 Dec about launch readiness. See the proposed invitation criteria in READINESS.md, the five GitHub Actions links at E403 and E405, docs/fleet.md for isolated backup and restore, and fleet-devices.yml for the restricted self-hosted path. Collect all results against the same candidate before a go decision.

E406 SAFE-WS · Core/crates/tether-hub-link/src/{protocol,byte_stream,watch}.rs, tether-hub/src/http/devices.rs and tests/{hub.rs,support/mod.rs}. See PROVIDERS.md for circuit verification. From Core run cargo test --offline --locked -p tether-hub-link -p tether-hub -p tether-fleet-client. Repeat the holds_back_a_mac test with --nocapture. Rebuild both debug CLIs and repeat the E388 guest commands.

E407 SAFE-WS · Packages/TetherRemote/Sources/TetherRemoteKit/RemoteChannel.swift and Tests/TetherRemoteTests/RemoteChannelTests.swift. Run Scripts/heavy.sh swift test --package-path Packages/TetherRemote -j 4 -Xswiftc -warnings-as-errors on macOS. The loopback listener uses a fresh relay identity for each pair and synthetic binary messages.

E408 CI-FRAME · Scripts/test-flow-fleet.mjs, Scripts/fixtures/fleet-input/{session,keyboard}.mjs and their tests. Run the fixture step in fleet-frame.yml and the two E388 commands. Preserve errors both before and during release. Compare exact flag shapes including late matches and unrelated screens. Keep input, credentials, guest data and raw MCP errors out of the logs. The full GitHub job and step links apply only to 202de47e.

E409 L1 L2 L7 · Core/crates/tether-hub-link/src/{protocol,connector}.rs, tether-ffi/src/hub_link.rs, tether-hub/src/{control,fleet,http/devices}.rs, fleet/circuit_tests.rs and tests/hub.rs. See PROVIDERS.md for targeted checks. Run locked tests and Clippy for tether-hub-link, tether-hub, tether-ffi and tether-fleet-client. For the separate input failure use the E388 Android command with the E408 diagnostic and a fresh API 35 guest.

E410 L1 L6 · CHANGELOG L481, L1181, H/src/fleet.rs AgentLease, H/src/http/devices.rs and devices/inspect.rs. From Core run `../Scripts/heavy.sh cargo test --locked -p tether-hub --test library devices::replacement::`. H/tests/library/devices/replacement.rs waits on provider events. See E410 for limits and the deliberate shutdown difference.

E411 CI-FRAME SAFE · Scripts/fixtures/fleet-input/{Pulse.java,timing.mjs,timing.test.mjs}, android-session/build.sh and Scripts/test-flow-fleet.mjs. E388 commands and WATCH-MEASUREMENTS record first-use interference and the bounded keyboard runs. Check `node --test Scripts/fixtures/*.test.mjs Scripts/fixtures/*/*.test.mjs` and the Python suites test_flow_simulator, test_check_fleet_slots and android-agent-ci/test_probe. No raw keys, screen text or device logs in failure diagnostics.

E412 L2 L3 SES · CHANGELOG L1033. Scripts/test-flow-fleet.mjs and Fleet/README.md. Use `TETHER_TEST_FLEET_BROWSER=1 Scripts/heavy.sh node --test --test-name-pattern='^an offline Mac|^reconnecting a Mac|^provider device features|^parallel flow queue respects' Scripts/test-flow-fleet.mjs` with the built CLIs, Web Remote and an isolated Chrome session.

E413 SAFE-WS L1 VID · CHANGELOG L1260. Scripts/fixtures/fleet-browser.mjs, fleet-input/web-wire.js and web-wire.test.mjs, live-report, Scripts/test-flow-fleet.mjs. Packages/TetherRemote/Web/src/lib/{bench,connection,mirror}.ts provide the timeline. Use the Web Remote commands in WATCH-MEASUREMENTS. No production interface changes.

E414 CI-FRAME P0-03 L6 · Scripts/fixtures/fleet-input/keyboard{,.test}.mjs, Scripts/test-flow-fleet.mjs. Run ios-frame with TETHER_TEST_FLEET_RACE, TETHER_TEST_FLEET_INPUT, TETHER_TEST_FLEET_KEYBOARD and TETHER_TEST_FLEET_WIRE set to 1 on an isolated guest. Repeat ios-suite separately with TETHER_TEST_IOS_LOGIN=1. SimulatorSession.prepareAccessibility can initialize guest preferences before the first read. Test rejected a late or wrong tree, closed Watch and missing reply without retry.

E415 U3 U4 · User clarification on 16 Dec 2026 defers standalone iOS and Android Fleet apps. Keep browser journeys, device support and the existing verification fixtures in scope. No new client application is required for this phase.

E416 CI-FRAME P0-03 L6 · SimulatorBackend.reportBootStage, SimulatorControlsTests.sharedBootReportsOnlyStagesActuallyReached, Daemon.backends and Scripts/test-flow-fleet.mjs. See docs/fleet-cli.md for the shared cold test with TETHER_TEST_IOS_LOGIN=1. Existing simulatorBootStages accepts complete records and fixed event and stage values. Dedicated sets retain their own callback.

E417 CI-FRAME L4-PROOF SAFE-RENEW · .github/workflows/fleet-frame.yml. [Xcode 26.4 release notes](https://developer.apple.com/documentation/xcode-release-notes/xcode-26_4-release-notes) describe slowdowns during runtime scans and shared cache generation. On GitHub-hosted macOS use `xcrun simctl runtime dyld_shared_cache update --all` once, without force, and report time and free space. This changes preparation only. No private simulator is prebooted.

E418 CI-FRAME U4 · Scripts/fixtures/fleet-input/timing{,.test}.mjs and Scripts/test-flow-fleet.mjs. Run ios-frame with TETHER_TEST_FLEET_RACE, TETHER_TEST_FLEET_INPUT and TETHER_TEST_FLEET_KEYBOARD set to 1. No guest setting changes or extra install, launch or input. No changes to production service readiness, authorization, renewal or timeout behavior.

E419 CI-FRAME L4-PROOF SAFE-RENEW · Scripts/fixtures/fleet-simulator{,.test}.mjs and Scripts/test-flow-fleet.mjs. Use the E418 frame command. Verify one boot, original name, UDID, state and data directory before access, with no repeated inventory on timeout. See the linked GitHub job for the independent cold and private suites.

E420 CI-FRAME SAFE-RENEW L4-PROOF · Scripts/fixtures/fleet-input/timing{,.test}.mjs, Scripts/test-flow-fleet.mjs and .github/workflows/fleet-frame.yml. Add TETHER_TEST_IOS_STABILITY=1 to the E418 interactive command. Use TETHER_TEST_IOS_LOGIN=1 separately for ios-suite. The host and guest readouts cover the test VM only. No application release or mobile client build is needed.

E421 CI-FRAME SAFE-RENEW · Scripts/fixtures/fleet-input/keyboard{,.test}.mjs and Scripts/test-flow-fleet.mjs. Repeat the E420 iOS commands. Fleet Watch reports focusMs from the acknowledged tap and keyboardStableMs from first observed focus. The guest must still display, hide and echo the exact synthetic text. See the E421 job for the previous timing failure.

E422 CI-FRAME SAFE-RENEW · Scripts/fixtures/fleet-simulator.mjs, Scripts/fixtures/fleet-input/timing{,.test}.mjs and Scripts/test-flow-fleet.mjs. Repeat E420 and inspect Pulse iOS inventory and the terminal guest removal check. For Android set TETHER_TEST_FLEET_RACE, TETHER_TEST_FLEET_INPUT and TETHER_TEST_FLEET_KEYBOARD to 1 with bash Scripts/test-flow-live.sh android-frame. The Linux job covers the agent directly. For late renewals use TETHER_TEST_PROOF_TIMING=1 and cargo test --locked -p tether-hub-link --lib agent:: in Core.

E423 CI-FRAME SAFE-RENEW · Scripts/fixtures/fleet-input/keyboard{,.test}.mjs, Scripts/test-flow-fleet.mjs and WATCH-MEASUREMENTS. Use E420 and E422. Pulse.m publishes the first responder suffix on editing changes. SimulatorSession.typeText uses hardware keystrokes for these digits. The hosted observation establishes the keyboard state after entry, without proving what caused it. For a local interruption trial, use a temporary ios-frame wrapper. Immediately after the only type_text reply, verify the focused value and a visible keyboard, dismiss it once through the same MCP session, then continue the unmodified keyboard checks. Require one submission and keyboardHiddenAfterTyping set to true. This extra action is limited to the controlled trial.

E424 CI-FRAME L4-PROOF SAFE-RENEW · Scripts/fixtures/fleet-input/{timing,session}{,.test}.mjs and Scripts/test-flow-live.sh. Repeat E420 and E422. Compare Pulse iOS readiness maxPairMs with maxReadMs. Only the GitHub-hosted iOS path using the E301 runner priority flag emits VM counters. Compare swap and page-out deltas using the VM page size and record missing counters separately. See agent/tests.rs in tether-hub-link and http/devices/live.rs in tether-hub for the seven Watch cases.

E425 L4-BOOT CI-FRAME P0-03 SAFE-RENEW · Packages/TetherSimulator SimulatorBackend.swift and SupportTests.swift, Scripts/fixtures/check_fleet_slots.py and docs/fleet.md. Repeat E420 and the iOS workflow filters with fresh xUnit reports. On a dedicated Mac account with Simulator clipboard sync disabled, run ios-private-suite normally and with TETHER_TEST_PRIVATE_COMMAND_LOSS=1. See E239 for the single post-boot listing in Core/crates/tether-fleet/src/external.rs. For the local Rust subset, run cargo test --locked -p tether-fleet -p tether-fleet-client -- external:: probe:: from Core.

E426 CI-FRAME L4-BOOT SAFE-RENEW · Scripts/{test-flow-live,heavy,with-simulator}.sh and Scripts/fixtures/fleet-priority.test.mjs. Compare TETHER_SIM_WAIT_LEVEL and TETHER_SIM_WAIT_SECONDS with the two settings handed to heavy.sh. Use node --test Scripts/fixtures/fleet-priority.test.mjs on macOS and repeat E425 on a disposable hosted Mac. Compare the initial VM pressure level with the memory wait message. Each is a separate sample.

E427 CI-FRAME SAFE-RENEW · Scripts/fixtures/fleet-input/keyboard{,.test}.mjs, Scripts/test-flow-fleet.mjs and Fleet/WATCH-MEASUREMENTS.md. See GuestPreparation.passwordAutoFill and SimulatorSession.typeText in Packages/TetherSimulator, SimulatorGuest.swift, RemoteToolLimits.timeout in Packages/TetherRemote and Request.operation_limit in Core/crates/tether-hub-link/src/agent.rs. Repeat E420 for iOS and E418 for android-frame on API 35. For the local delay case only, use a temporary copy of the Node test. Pause the MCP stdout reader immediately before the single type_text write and resume it 13 seconds later. Verify one submission and typeReplyMs of at least 13000. Keep Watch open and check readback on the same lease. Run CI without this delay.

The frozen reference and individual upstream issue statuses remain unchanged.
The case inventory covers pinned ROADMAP and CHANGELOG entries separately.

### Dated linked work supplement

E369 covers the ten previously uncached issues named in the 30 pinned
changesets. Fetched 16 December 2026 via the GitHub issues and comments API.
All ten were closed. All 17 visible comments and issue bodies had last-update
timestamps before 16 December UTC. Use the linked changelog row in BEHAVIORS
for per-case evidence. Each open item still requires the comparison described.
Live links can change. This cannot reconstruct deleted comments or private work.

| Issue and last update UTC | Gate and pinned row | Status and code to inspect | Observable acceptance and remaining checks |
|---|---|---|---|
| [#195](https://github.com/jo-duchan/tapflow/issues/195) · 2026-12-13T17:21:09Z | PERF · [L18](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L18) | Open · R/Web/src/lib/bench.ts | Measure first unsent change through encode and touch return under motion at a fixed frame cap. Require a measured gain without quality loss. |
| [#1126](https://github.com/jo-duchan/tapflow/issues/1126) · 2026-12-12T16:55:24Z | INPUT · [L20](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L20) | Open · tether-hub-link/src/agent.rs | Use modified Android keys including Shift+Tab below API 33. Deliver the exact chord or report an environment limitation with zero bare keystrokes. Fleet currently takes a single key. |
| [#1218](https://github.com/jo-duchan/tapflow/issues/1218) · 2026-12-12T05:01:01Z | CAP · [L31](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L31) | Open · R/Web and C/src/fleet_mcp | Compare search and captured swipe directions in physical pixels on portrait and landscape displays. Check a borderline diagonal on both. |
| [#1297](https://github.com/jo-duchan/tapflow/issues/1297) · 2026-12-11T17:33:45Z | MCP · [L36](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L36) | Open · tether-core/src/tools/accessibility.rs | On iOS 27 capture, verify, reset and reinstall. Recover the current app tree without treating a genuine missing app as stale. |
| [#1327](https://github.com/jo-duchan/tapflow/issues/1327) · 2026-12-10T10:35:15Z | AUTH · [L45](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L45) | Partial · E380–381 H/src/accounts.rs Action::Remove, H/web/account.js | Remove a contributor with builds, comments and recordings. Check references and UI errors including role changes (L46). No lost content or silent refusal. |
| [#1399](https://github.com/jo-duchan/tapflow/issues/1399) · 2026-12-10T17:20:07Z | MCP · [L51](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L51) | Open · C/src/fleet_mcp/devices.rs | Exercise slow first tree reads after launch on iOS 26.5 and 27. Return a useful retryable read error distinct from an unsupported host. Never repeat launch. |
| [#1402](https://github.com/jo-duchan/tapflow/issues/1402) · 2026-12-10T12:55:05Z | WATCH · [L49](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L49) | Open · H/src/http/watch.rs | Join an already booted device without boot_device and receive a live frame before the viewer deadline. Check stale inventory and every holder type. |
| [#1410](https://github.com/jo-duchan/tapflow/issues/1410) · 2026-12-11T06:26:27Z | DEV · [L50](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L50) | Open · H/src/fleet.rs | Start and stop externally after registration. Refresh status without a manual reload or implicit boot. Keep active lease ownership intact. |
| [#1420](https://github.com/jo-duchan/tapflow/issues/1420) · 2026-12-11T15:13:19Z | MCP · [L37](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L37) | Open · tether-core/src/tools/reach.rs | Tap both web link and text references sharing a label and rectangle. Check a button and a partially covered native row too. Reject ambiguity. |
| [#1428](https://github.com/jo-duchan/tapflow/issues/1428) · 2026-12-12T14:10:24Z | CAP · [L30](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L30) | Open · R/Web and C/src/fleet_mcp | Capture taps and swipes in each iPhone landscape, replay on the opposite side and verify the same targets. Test Android body mode separately. |

## Product documentation

| Source | Gates | Sections to check |
|---|---|---|
| [get-started/introduction](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/get-started/introduction.md) | SET | 5 |
| [get-started/quick-start](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/get-started/quick-start.md) | SET | 10 |
| [get-started/teammates](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/get-started/teammates.md) | AUTH | 7 |
| [ai-agents/agent-flow-capture](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/ai-agents/agent-flow-capture.md) | CAP | 9 |
| [ai-agents/exploratory-runs](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/ai-agents/exploratory-runs.md) | WATCH | 4 |
| [ai-agents/mcp-server](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/ai-agents/mcp-server.md) | MCP | 12 |
| [automation/ci](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/automation/ci.md) | CI | 3 |
| [automation/flows](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/automation/flows.md) | FLOW | 6 |
| [automation/runs](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/automation/runs.md) | RUN | 4 |
| [operate/agents](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/agents.md) | DEV | 8 |
| [operate/ci-distribution](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/ci-distribution.md) | BUILD | 7 |
| [operate/configure](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/configure.md) | SET | 11 |
| [operate/deployment](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/deployment.md) | OPS | 7 |
| [operate/docker](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/docker.md) | OPS | 7 |
| [operate/environment-setup](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/environment-setup.md) | SET | 3 |
| [operate/external-access](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/external-access.md) | OPS | 3 |
| [operate/https](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/https.md) | OPS | 7 |
| [operate/network-extension](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/network-extension.md) | NET | 4 |
| [operate/relay-operations](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/relay-operations.md) | OPS | 5 |
| [operate/requirements](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/requirements.md) | SET | 3 |
| [operate/scaling](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/scaling.md) | L4 | 5 |
| [operate/streaming-quality](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/streaming-quality.md) | VID | 5 |
| [operate/team-and-roles](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/team-and-roles.md) | AUTH | 6 |
| [operate/webhooks](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/operate/webhooks.md) | REVIEW | 6 |
| [reference/api](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md) | CONTRACT | 25 |
| [reference/cli](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md) | CONTRACT | 22 |
| [reference/configuration](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/configuration.md) | SET | 12 |
| [reference/keyboard-shortcuts](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/keyboard-shortcuts.md) | UX1 | 5 |
| [reference/performance](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/performance.md) | PERF | 8 |
| [reference/security](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/security.md) | AUTH | 7 |
| [reference/sustainability](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/sustainability.md) | BASE | 6 |
| [testing/app-center](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/testing/app-center.md) | BUILD | 10 |
| [testing/audio](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/testing/audio.md) | AUDIO | 7 |
| [testing/comments](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/testing/comments.md) | REVIEW | 6 |
| [testing/deep-links](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/testing/deep-links.md) | INPUT | 5 |
| [testing/device-controls](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/testing/device-controls.md) | INPUT | 13 |
| [testing/flow-capture](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/testing/flow-capture.md) | CAP | 9 |
| [testing/network-control](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/testing/network-control.md) | NET | 8 |
| [testing/qa-session](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/testing/qa-session.md) | SES | 9 |
| [testing/screenshots-and-recordings](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/testing/screenshots-and-recordings.md) | MEDIA | 6 |
| [troubleshooting/accounts](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/troubleshooting/accounts.md) | AUTH | 8 |
| [troubleshooting/android-emulator](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/troubleshooting/android-emulator.md) | DEV | 3 |
| [troubleshooting/builds](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/troubleshooting/builds.md) | BUILD | 4 |
| [troubleshooting/install-and-agents](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/troubleshooting/install-and-agents.md) | SET | 5 |
| [troubleshooting/ios-simulator](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/troubleshooting/ios-simulator.md) | DEV | 4 |
| [troubleshooting/streaming](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/troubleshooting/streaming.md) | VID | 3 |
| [ai-agents](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/ai-agents.md) | CONTRACT | 5 |
| [automation](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/automation.md) | CONTRACT | 4 |
| [contributing](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/contributing.md) | CONTRACT | 3 |
| [index](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/index.md) | CONTRACT | 0 |
| [testing](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/testing.md) | CONTRACT | 6 |
| [troubleshooting](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/troubleshooting.md) | CONTRACT | 3 |

## Reference operations

A separate line for each REST heading and CLI command. Descriptions, subcommands,
defaults and examples at the linked lines remain in scope.

| Pinned operation | Gate |
|---|---|
| [`GET /api/v1/auth/status`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L81) | AUTH |
| [`POST /api/v1/auth/init`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L97) | AUTH |
| [`POST /api/v1/auth/login`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L125) | AUTH |
| [`POST /api/v1/auth/logout`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L147) | AUTH |
| [`GET /api/v1/auth/me`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L161) | AUTH |
| [`POST /api/v1/auth/change-password`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L182) | AUTH |
| [`GET /api/v1/invitations/verify`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L206) | AUTH |
| [`POST /api/v1/invitations/accept`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L225) | AUTH |
| [`GET /api/v1/auth/reset-password/verify`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L254) | AUTH |
| [`POST /api/v1/auth/reset-password`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L273) | AUTH |
| [`POST /api/v1/team/members/:id/send-reset`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L295) | AUTH |
| [`GET /api/v1/apps`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L313) | BUILD |
| [`POST /api/v1/apps`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L348) | BUILD |
| [`PATCH /api/v1/apps/:id`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L371) | BUILD |
| [`DELETE /api/v1/apps/:id`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L390) | BUILD |
| [`POST /api/v1/apps/:id/merge`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L404) | BUILD |
| [`POST /api/v1/apps/:id/split`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L433) | BUILD |
| [`POST /api/v1/builds`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L464) | BUILD |
| [`GET /api/v1/builds`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L531) | BUILD |
| [`GET /api/v1/builds/:id`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L579) | BUILD |
| [`PATCH /api/v1/builds/:id`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L607) | BUILD |
| [`POST /api/v1/builds/:id/schedule-deletion`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L633) | BUILD |
| [`DELETE /api/v1/builds/:id/schedule-deletion`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L647) | BUILD |
| [`GET /api/v1/webhooks`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L665) | REVIEW |
| [`POST /api/v1/webhooks`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L683) | REVIEW |
| [`PATCH /api/v1/webhooks/:id`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L704) | REVIEW |
| [`DELETE /api/v1/webhooks/:id`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L725) | REVIEW |
| [`GET /api/v1/comments`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L741) | REVIEW |
| [`POST /api/v1/comments`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L771) | REVIEW |
| [`DELETE /api/v1/comments/:id`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L808) | REVIEW |
| [`GET /api/v1/team/members`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L820) | AUTH |
| [`POST /api/v1/team/invite`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L842) | AUTH |
| [`PATCH /api/v1/team/members/:id`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L866) | AUTH |
| [`DELETE /api/v1/team/members/:id`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L885) | AUTH |
| [`GET /api/v1/tokens`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L897) | AUTH |
| [`POST /api/v1/tokens`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L920) | AUTH |
| [`DELETE /api/v1/tokens/:id`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L945) | AUTH |
| [`PATCH /api/v1/profile`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L957) | AUTH |
| [`PATCH /api/v1/me/preferences`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L982) | AUTH |
| [`GET /api/v1/settings`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1005) | SET |
| [`PATCH /api/v1/settings`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1026) | SET |
| [`POST /api/v1/recordings/upload`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1055) | MEDIA |
| [`GET /api/v1/recordings`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1086) | MEDIA |
| [`GET /api/v1/recordings/:filename`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1115) | MEDIA |
| [`POST /api/v1/runs`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1141) | RUN |
| [`POST /api/v1/runs/:id/device`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1167) | RUN |
| [`POST /api/v1/runs/:id/flows/:idx/start`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1189) | RUN |
| [`POST /api/v1/runs/:id/flows/:idx`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1209) | RUN |
| [`POST /api/v1/runs/:id/flows/:idx/screenshot`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1246) | RUN |
| [`POST /api/v1/runs/:id/finish`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1262) | RUN |
| [`GET /api/v1/runs`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1284) | RUN |
| [`GET /api/v1/runs/:id`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1338) | RUN |
| [`GET /api/v1/runs/:id/flows/:idx/screenshot`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1358) | RUN |
| [`POST /api/v1/runs/:id/flows/:idx/video/open`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1383) | MEDIA |
| [`POST /api/v1/runs/:id/flows/:idx/video/chunks/:seq`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1399) | MEDIA |
| [`POST /api/v1/runs/:id/flows/:idx/video/end`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1431) | MEDIA |
| [`GET /api/v1/runs/:id/flows/:idx/video/index`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1451) | MEDIA |
| [`GET /api/v1/runs/:id/flows/:idx/video`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1475) | MEDIA |
| [`GET /api/v1/agents`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1487) | DEV |
| [`GET /api/v1/agents/:name/resources`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1501) | DEV |
| [`PUT /api/v1/device-prefs`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1526) | DEV |
| [`PUT /api/v1/device-favourites`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1548) | DEV |
| [`DELETE /api/v1/device-favourites`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1568) | DEV |
| [`GET /api/v1/sessions/:sessionId/screenshot`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1587) | MCP |
| [`GET /api/v1/sessions/:sessionId/ui-tree`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1602) | MCP |
| [`POST /api/v1/sessions/:sessionId/reach`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1640) | MCP |
| [`POST /api/v1/sessions/:sessionId/capture/snapshot`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1682) | CAP |
| [`GET /api/v1/sessions/:sessionId/capture/snapshot`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1698) | CAP |
| [`DELETE /api/v1/sessions/:sessionId/capture/snapshot`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1706) | CAP |
| [`PUT /api/v1/sessions/:sessionId/capture/thumbnails/:requestId`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1720) | CAP |
| [`GET /api/v1/sessions/:sessionId/capture/snapshot/thumbnails/:requestId`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1743) | CAP |
| [`PUT /api/v1/sessions/:sessionId/capture/pause`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1753) | CAP |
| [`DELETE /api/v1/sessions/:sessionId/capture/pause`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1767) | CAP |
| [`GET /api/v1/relay/host`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1783) | OPS |
| [`GET /api/v1/logs`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/api.md#L1808) | LOG |
| [`tapflow doctor`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L47) | SET |
| [`tapflow setup`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L77) | SET |
| [`tapflow init`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L106) | SET |
| [`tapflow admin init`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L153) | AUTH |
| [`tapflow start`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L189) | SET |
| [`tapflow relay start`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L209) | OPS |
| [`tapflow agent start`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L231) | DEV |
| [`tapflow devices`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L258) | DEV |
| [`tapflow boot`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L267) | DEV |
| [`tapflow reset`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L285) | DEV |
| [`tapflow status`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L296) | DEV |
| [`tapflow logs`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L325) | LOG |
| [`tapflow flow run`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L340) | FLOW |
| [`tapflow flow import`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L400) | IMPORT |
| [`tapflow token set`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L429) | AUTH |
| [`tapflow token status`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L446) | AUTH |
| [`tapflow migrate`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L458) | SET |
| [`tapflow migrate data-dir`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L477) | SET |
| [`tapflow migrate net-filter`](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/docs/reference/cli.md#L495) | NET |

## Changelog regression cases

Each line number opens a single change in the pinned file. Lines 8–52 cover work
already present beyond the tag. Lines 53–130 cover v0.34.0.

| Gate | Changelog lines |
|---|---|
| MCP | [12](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L12), [35](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L35), [36](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L36), [37](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L37), [51](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L51), [99](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L99), [103](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L103), [106](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L106), [109](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L109), [120](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L120) |
| CAP | [13](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L13), [21](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L21), [29](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L29), [30](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L30), [31](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L31), [32](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L32), [43](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L43), [48](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L48), [58](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L58), [65](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L65), [72](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L72), [73](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L73), [74](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L74), [104](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L104), [111](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L111), [112](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L112), [113](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L113), [114](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L114), [115](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L115), [116](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L116), [117](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L117), [118](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L118), [119](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L119) |
| WATCH | [14](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L14), [22](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L22), [49](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L49), [64](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L64), [67](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L67), [68](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L68), [69](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L69), [71](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L71) |
| VID | [18](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L18), [19](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L19), [27](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L27) |
| INPUT | [20](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L20), [23](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L23), [28](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L28), [47](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L47), [100](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L100), [105](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L105) |
| L6 | [33](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L33), [40](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L40) |
| LOG | [34](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L34), [59](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L59) |
| DEV | [38](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L38), [50](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L50), [94](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L94) |
| OPS | [42](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L42), [86](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L86), [91](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L91), [95](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L95), [97](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L97), [129](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L129) |
| UX3 | [44](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L44), [46](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L46), [92](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L92), [93](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L93), [107](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L107) |
| AUTH | [45](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L45), [96](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L96), [125](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L125), [127](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L127) |
| IMPORT | [57](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L57) |
| SET | [60](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L60), [84](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L84), [89](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L89), [90](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L90), [110](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L110) |
| RUN | [66](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L66), [70](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L70) |
| REVIEW | [78](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L78), [101](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L101) |
| UX1 | [79](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L79) |
| MEDIA | [80](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L80), [81](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L81), [85](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L85) |
| BUILD | [82](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L82), [88](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L88), [121](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L121) |
| CONTRACT | [83](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L83), [87](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L87), [108](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L108) |
| NET | [98](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L98) |
| SAFE | [102](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L102), [128](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L128) |

## Linked work and open issue inventory

Git does not freeze issue bodies, labels or project boards. The register captures
IDs, titles and last-update timestamps from the 15 Dec GitHub snapshot, including
all numbered ROADMAP links and the cached open issue list. PRs are contextual
proposals only. The links themselves remain mutable. Reconcile issue edits, nested
tasks and private project fields before closing CONTRACT. Keep subsequent work separate.

| Source | Snapshot title | Updated UTC | Gate |
|---|---|---|---|
| [#1454](https://github.com/jo-duchan/tapflow/issues/1454) | iOS: inputText into a WKWebView field passes while the field stays empty | 2026-12-15T00:57:07Z | INPUT |
| [#1453](https://github.com/jo-duchan/tapflow/issues/1453) | iOS: React Native text fields likely fall back to paste instead of the in-app insert | 2026-12-15T00:57:05Z | INPUT |
| [PR 1452](https://github.com/jo-duchan/tapflow/pull/1452) | feat(ios-agent): type through the app observer instead of the pasteboard (#1404) | 2026-12-14T19:15:36Z | INPUT |
| [PR 1451](https://github.com/jo-duchan/tapflow/pull/1451) | fix(mcp-server): align query_ui_tree frames with the screenshot on iOS landscape | 2026-12-14T18:00:53Z | MCP |
| [#1450](https://github.com/jo-duchan/tapflow/issues/1450) | Run the streaming benchmark on maintainer-labelled PRs (Mac mini) | 2026-12-14T17:30:07Z | PERF |
| [#1448](https://github.com/jo-duchan/tapflow/issues/1448) | iOS screenshots fail on the iPhone Duo: `simctl io screenshot` needs `--display` on a two-panel device | 2026-12-14T18:20:21Z | MCP |
| [#1444](https://github.com/jo-duchan/tapflow/issues/1444) | iOS stream: shorten the encode stage of a tap's answer (VideoToolbox latency, 1280 downscale) | 2026-12-13T17:20:59Z | PERF |
| [#1443](https://github.com/jo-duchan/tapflow/issues/1443) | iOS: a browser paste into a field that refuses paste answers done while nothing lands | 2026-12-13T16:11:03Z | INPUT |
| [PR 1440](https://github.com/jo-duchan/tapflow/pull/1440) | fix(ios-agent): verify UI-tree response matches the requested running app (#432) | 2026-12-15T00:21:28Z | MCP |
| [PR 1439](https://github.com/jo-duchan/tapflow/pull/1439) | fix(clipboard): press fallback copy/cut chord inside per-device queue | 2026-12-13T22:15:36Z | INPUT |
| [PR 1438](https://github.com/jo-duchan/tapflow/pull/1438) | fix(cli): support Linux relay hosts for rathole tunnel | 2026-12-15T00:23:58Z | OPS |
| [PR 1430](https://github.com/jo-duchan/tapflow/pull/1430) | chore: P2 housekeeping — static dir stat guard, .next clean script, large-upload progress UX | 2026-12-15T00:20:10Z | BUILD |
| [#1404](https://github.com/jo-duchan/tapflow/issues/1404) | iOS: type text through the app observer (insertText:) instead of the pasteboard | 2026-12-14T19:32:48Z | INPUT |
| [PR 1396](https://github.com/jo-duchan/tapflow/pull/1396) | fix(dashboard): name the overloaded Mac card and say why it cannot be picked (#979) | 2026-12-10T13:24:11Z | L4 |
| [#1378](https://github.com/jo-duchan/tapflow/issues/1378) | Hash invitation and password-reset tokens at rest | 2026-12-09T08:14:49Z | AUTH |
| [PR 1356](https://github.com/jo-duchan/tapflow/pull/1356) | fix(relay): warn when data-dir .env cannot be read | 2026-12-11T23:32:53Z | OPS |
| [#1349](https://github.com/jo-duchan/tapflow/issues/1349) | Relay silently skips a data-dir .env it cannot read (Docker, file not owned by node) | 2026-12-10T13:24:23Z | OPS |
| [PR 1343](https://github.com/jo-duchan/tapflow/pull/1343) | fix(cli): doctor checks the configured port and recognises a running relay | 2026-12-08T14:49:41Z | SET |
| [#1335](https://github.com/jo-duchan/tapflow/issues/1335) | tapflow doctor checks port 4000 only and fails (with a kill hint) when the relay is running | 2026-12-10T13:24:18Z | SET |
| [PR 1328](https://github.com/jo-duchan/tapflow/pull/1328) | test(ios-agent): capture observer requests in the fake app | 2026-12-04T18:08:42Z | MCP |
| [#1324](https://github.com/jo-duchan/tapflow/issues/1324) | Flaky test: AppObserver 'names the app it asks about' misses the request on CI | 2026-12-08T12:56:54Z | MCP |
| [#1318](https://github.com/jo-duchan/tapflow/issues/1318) | rathole tunnel cannot start on a Linux relay host | 2026-12-12T20:25:51Z | OPS |
| [#1292](https://github.com/jo-duchan/tapflow/issues/1292) | Raise the Node.js floor from 22 to 24 before Node 22 reaches EOL (2027-04-30) | 2026-12-01T13:31:19Z | BASE |
| [#1284](https://github.com/jo-duchan/tapflow/issues/1284) | test: cover translate.mjs brief() slices and its marker guard | 2026-11-29T17:53:50Z | BASE |
| [#1254](https://github.com/jo-duchan/tapflow/issues/1254) | Tapflow Relay Docker does not come with aapt installed | 2026-11-27T12:22:29Z | BUILD |
| [#1252](https://github.com/jo-duchan/tapflow/issues/1252) | relay: pending invitations can't be listed or revoked, and outlive the Admin who created them | 2026-11-27T08:57:03Z | AUTH |
| [#1250](https://github.com/jo-duchan/tapflow/issues/1250) | mcp-server: screenshot, UI tree and reach classify the same session state differently | 2026-11-27T07:50:03Z | MCP |
| [#1241](https://github.com/jo-duchan/tapflow/issues/1241) | App logs: investigate and reduce noise in the QA session log box | 2026-11-24T14:45:27Z | LOG |
| [#1234](https://github.com/jo-duchan/tapflow/issues/1234) | App log viewer: focus falls to the page when the log box closes under it | 2026-12-12T04:53:41Z | LOG |
| [#1212](https://github.com/jo-duchan/tapflow/issues/1212) | flow run: re-run failed flows and mark them flaky | 2026-11-22T06:21:17Z | FLOW |
| [#1211](https://github.com/jo-duchan/tapflow/issues/1211) | Ship an official GitHub Action for flow runs and a complete CI recipe | 2026-11-22T06:21:15Z | CI |
| [#1210](https://github.com/jo-duchan/tapflow/issues/1210) | flow run: link a CI run to its Flow Runs page without exposing the relay's address | 2026-11-22T06:21:13Z | FLOW |
| [#1209](https://github.com/jo-duchan/tapflow/issues/1209) | Flow runner in CI: close the gaps to a PR-first workflow | 2026-11-22T06:21:10Z | CI |
| [#1202](https://github.com/jo-duchan/tapflow/issues/1202) | relay: set a WebSocket `maxPayload` sized to the largest message an agent or browser sends | 2026-11-22T06:21:24Z | SAFE |
| [#1148](https://github.com/jo-duchan/tapflow/issues/1148) | Flow Capture: let a person remove or relax an expect anchor, in Edit and when a run fails on one | 2026-11-22T06:21:07Z | CAP |
| [#1138](https://github.com/jo-duchan/tapflow/issues/1138) | Measure Flow Capture's field reads and set-text on React Native and Flutter | 2026-11-22T06:21:09Z | CAP |
| [#1125](https://github.com/jo-duchan/tapflow/issues/1125) | Flow Capture: save a QA session as a replayable flow | 2026-12-09T15:16:21Z | CAP |
| [#1119](https://github.com/jo-duchan/tapflow/issues/1119) | MCP: query_ui_tree frames do not match the screenshot on an iOS app drawn in landscape | 2026-12-14T18:02:32Z | MCP |
| [#1118](https://github.com/jo-duchan/tapflow/issues/1118) | Android: screencap on a multi-display device prepends a warning, so screenshots are corrupt | 2026-11-30T06:40:32Z | MCP |
| [#1117](https://github.com/jo-duchan/tapflow/issues/1117) | iOS: tree normalization assumes the app's window fills the screen (iPad windowed apps) | 2026-11-22T06:21:20Z | MCP |
| [#1116](https://github.com/jo-duchan/tapflow/issues/1116) | iOS: taps placed from the UI tree miss on iPhone Duo, growing to the right | 2026-11-22T06:21:22Z | MCP |
| [#1095](https://github.com/jo-duchan/tapflow/issues/1095) | Migrate code-based test suites (Appium, Espresso, XCUITest) into tapflow flows | 2026-11-22T06:21:42Z | IMPORT |
| [#1087](https://github.com/jo-duchan/tapflow/issues/1087) | Sessions panel + stateful session URLs: resume, take over or kill active sessions | 2026-11-22T06:21:46Z | SES |
| [#1085](https://github.com/jo-duchan/tapflow/issues/1085) | Device management in the dashboard: add, remove, organise simulators and emulators | 2026-11-22T06:21:48Z | DEV |
| [#1065](https://github.com/jo-duchan/tapflow/issues/1065) | Video recording through mcp | 2026-10-27T05:31:40Z | MEDIA |
| [#979](https://github.com/jo-duchan/tapflow/issues/979) | Accessibility gaps found while writing component specs | 2026-12-11T05:43:13Z | UX1 |
| [#914](https://github.com/jo-duchan/tapflow/issues/914) | Toolbar ⋯ menu for hardware buttons on both platforms (blocked on toolbar design) | 2026-10-04T04:57:55Z | INPUT |
| [#851](https://github.com/jo-duchan/tapflow/issues/851) | config: relay and agent Macs share one file name but not one scope | 2026-11-22T06:21:32Z | SET |
| [#813](https://github.com/jo-duchan/tapflow/issues/813) | Android: rotate hides the picture for 400ms on the scrcpy backend | 2026-09-18T20:36:27Z | VID |
| [#799](https://github.com/jo-duchan/tapflow/issues/799) | Network control setup and offline behaviour mislead: silent install, missed approval, filter left off, open connections not cut | 2026-09-16T19:13:04Z | NET |
| [#797](https://github.com/jo-duchan/tapflow/issues/797) | Support macOS 27 / Xcode 27, then foldables (iPhone Duo, Android) | 2026-09-19T10:55:06Z | HW |
| [#762](https://github.com/jo-duchan/tapflow/issues/762) | The extension version bumps on comments, because it is decided from a source hash rather than from the binary | 2026-11-22T06:22:00Z | NET |
| [#731](https://github.com/jo-duchan/tapflow/issues/731) | Confirmation deadline is sized from n=5, and migrate now exits non-zero on it | 2026-11-22T06:22:02Z | NET |
| [#711](https://github.com/jo-duchan/tapflow/issues/711) | Shell hook halves grep raw text where the parser is already loaded | 2026-08-31T07:42:23Z | BASE |
| [#705](https://github.com/jo-duchan/tapflow/issues/705) | iOS network control: the surface left open after #607 | 2026-11-22T06:21:34Z | NET |
| [#676](https://github.com/jo-duchan/tapflow/issues/676) | The netfilter XPC listener accepts any local process without validating the peer | 2026-11-22T06:21:36Z | NET |
| [#674](https://github.com/jo-duchan/tapflow/issues/674) | netfilter shipped.json records no property of the signature it depends on | 2026-11-22T06:21:38Z | NET |
| [#670](https://github.com/jo-duchan/tapflow/issues/670) | Decide what happens to installed netfilter copies if the Developer ID certificate is revoked or rotated | 2026-11-22T06:21:40Z | NET |
| [#588](https://github.com/jo-duchan/tapflow/issues/588) | agents: no total boot ceiling exists, so the clients' margin is an allowance rather than a bound | 2026-11-22T06:21:29Z | L4 |
| [#585](https://github.com/jo-duchan/tapflow/issues/585) | agents: answer a relay-lost boot at the bump, while the socket is still open | 2026-11-22T06:21:31Z | L4 |
| [#577](https://github.com/jo-duchan/tapflow/issues/577) | scripts: clientInboundDisposition certifies a settles claim from a log-only comparison | 2026-11-22T06:22:04Z | BASE |
| [#551](https://github.com/jo-duchan/tapflow/issues/551) | ios-agent: observing the agent's socket after a reconnect never resolves, and it may not be a test problem | 2026-11-09T14:21:20Z | BASE |
| [#464](https://github.com/jo-duchan/tapflow/issues/464) | native helper binaries are arm64-only — Intel (x86_64) Macs fail with "spawn unknown error" (EBADARCH) | 2026-08-19T06:41:09Z | HW |
| [#436](https://github.com/jo-duchan/tapflow/issues/436) | mcp-server: authoring a flow means re-explaining the whole workflow every time | 2026-11-22T06:21:50Z | CAP |
| [#435](https://github.com/jo-duchan/tapflow/issues/435) | relay: no way to delete a single build — only a TTL or the whole app | 2026-07-27T23:36:14Z | BUILD |
| [#432](https://github.com/jo-duchan/tapflow/issues/432) | ios-agent: the UI-tree empty guard passes a well-formed response for the wrong app | 2026-12-13T01:26:31Z | MCP |
| [#430](https://github.com/jo-duchan/tapflow/issues/430) | Clipboard paste on Firefox is unverified — it may do nothing at all | 2026-08-19T06:41:11Z | INPUT |
| [#421](https://github.com/jo-duchan/tapflow/issues/421) | Clipboard: the fallback chord bypasses the per-device queue | 2026-12-12T20:55:55Z | INPUT |
| [#351](https://github.com/jo-duchan/tapflow/issues/351) | Verify LAN HTTPS cert issuance against Let's Encrypt production | 2026-08-19T06:41:14Z | OPS |
| [#334](https://github.com/jo-duchan/tapflow/issues/334) | feat: audio input (browser → device, mic injection) for simulator/emulator | 2026-11-22T06:21:52Z | AUDIO |
| [#284](https://github.com/jo-duchan/tapflow/issues/284) | Add Route53 DNS-01 provider (hand-rolled SigV4, zero deps) | 2026-08-19T06:41:16Z | OPS |
| [#266](https://github.com/jo-duchan/tapflow/issues/266) | perf(streaming): adaptive bitrate/fps/resolution control loop (ABR) | 2026-11-22T06:21:56Z | VID |
| [#265](https://github.com/jo-duchan/tapflow/issues/265) | perf(streaming): external-profile bitrate/fps caps + XFF-based external detection (S2+S5) | 2026-11-22T06:21:58Z | VID |
| [#264](https://github.com/jo-duchan/tapflow/issues/264) | chore: P2 housekeeping — async static stat, .next leftover cleanup, large-upload progress UX | 2026-12-12T04:23:39Z | SAFE |
| [#261](https://github.com/jo-duchan/tapflow/issues/261) | chore(build): replace manual && build chain with a topological graph (turbo / pnpm --topological) | 2026-08-19T06:41:20Z | BASE |
| [#202](https://github.com/jo-duchan/tapflow/issues/202) | iOS simulator recording resolution is much lower than Android — record at native frame resolution | 2026-08-19T06:41:18Z | MEDIA |
| [#156](https://github.com/jo-duchan/tapflow/issues/156) | feat: evaluate WebTransport as transport layer for relay→browser streaming | 2026-09-28T07:22:43Z | VID |
| [#153](https://github.com/jo-duchan/tapflow/issues/153) | feat(dashboard): app log viewer in QA session | 2026-11-23T17:02:58Z | LOG |
| [#152](https://github.com/jo-duchan/tapflow/issues/152) | feat: physical device connection support | 2026-11-22T06:21:54Z | HW |
| [#151](https://github.com/jo-duchan/tapflow/issues/151) | feat: physical device connection — Android | 2026-09-28T07:22:09Z | HW |
| [#150](https://github.com/jo-duchan/tapflow/issues/150) | feat: physical device connection — iOS | 2026-09-28T07:22:06Z | HW |
| [#133](https://github.com/jo-duchan/tapflow/issues/133) | feat: UI accessibility tree query for LLM agents (Issue #123 Item 3) | 2026-07-05T10:08:41Z | MCP |
| [#44](https://github.com/jo-duchan/tapflow/issues/44) | Tier 2 integration tests: real simulator/emulator smoke tests in CI | 2026-08-19T06:41:22Z | CI |
