# Fleet production readiness

**Release blocked.** Baseline assessment on 2026-12-15 against Fleet `149ea404`. Follow-up evidence below.
This file is the persistent checklist. Update it and the [source register](SOURCES.md)
at each milestone, including when work resumes in a new context. Keep later upstream
work in a separate section. No release percentage until all underlying cases have evidence.

## Scope and decision rules

Build a self-hosted mobile development and QA platform for people, AI agents and CI.
Cover every shipped Tapflow behavior and unfinished roadmap item through Phase 5+
at [6995cc7](https://github.com/jo-duchan/tapflow/tree/6995cc7a31d84f8fe309b9af5795ea4504fed495),
including v0.34.0 and changes already in that tree. Preserve Tether's stronger local
tools, remote control, explicit approvals, scoped credentials and privacy defaults.
Keep Fleet's React/shadcn dashboard, Tether identity and existing Web Remote canvas.
Use Linear's approach to hierarchy, keyboard use and progressive disclosure. Reopen
completed UI only for an observed problem. Defer commercial providers and billing.
Defer standalone native iOS and Android Fleet apps (E415). Mobile journeys
use the browser dashboard and Web Remote. Keep simulator and emulator
support and verify both locally and in CI with existing test fixtures.
Work in small reviewed commits on `fleet`. Merging into main requires user approval.
The approved integration for [PR #2](https://github.com/ldakhoa/tether/pull/2)
is a single squash commit after CI passes on the exact PR head. Keep the
branch for follow-up work. Integration does not authorize a beta or release.

Each row is a release gate. Source IDs refer to the register, R1–R5+ to ROADMAP phases,
U to the revised user brief, S to [Simlock](https://github.com/callstackincubator/simlock/tree/94bad376431232e54d87191e9e472afcd6b384aa)
(exclusive leases, provisioning and queues) and D to [DeviceRouter](https://github.com/callstack/agent-device/blob/6bbe304bbb0bece034bfee102b273b724db2ade1/website/docs/docs/device-clouds.md#devicerouter)
(provider-independent selection and different capabilities). Acceptance cases below
are proposed where the brief gives no numeric target. Review thresholds before release.
**Open** means missing work or proof. **Partial** means some behavior exists.
**Local** covers only the stated local check. A named suite without a recorded result
is a test target. No status implies hosted success. Resolve every discrepancy explicitly.

Paths below use H = Core/crates/tether-hub, C = Core/crates/tether-fleet-client,
F = Core/crates/tether-fleet, W = Fleet/Web/src, R = Packages/TetherRemote.
Test paths relative to the same crate use tests/. UI tests live in Fleet/Tests
and R/Tests/Web. Read the implementation and evidence columns together with each
source entry. A matching screen, endpoint or tool name alone cannot close a case.

## Continuation and priority order

The revised goal supersedes the earlier open-ended brief. Preserve completed work.
Use this checklist with [individual behavior checks](BEHAVIORS.md),
[agent operations](AGENT-OPERATIONS.md) and the [source register](SOURCES.md)
after each context change. Reference date 15 Dec
2026. The tag, post-tag work inside the pin and later upstream work are distinct.
Every milestone needs the affected IDs, implementation revision, local and hosted
evidence, unresolved differences and next checks. A running job is unverified.

1. Preserve the Sessions navigation work in 149ea404. E1, E336, E337 and E386 cover
   filtered browsing, deadline enforcement and target pinning. E348 and E355
   cover stale confirmation and cross-browser demo resume. Keep SES open for
   admin transfer, takeover notices and real mobile and mixed-version clients.
2. Fix stale authority and capacity races below before extending the product.
   Recheck fair queuing and selection with humans, agents and CI simultaneously
   on two independent Macs. Keep automatic reselection strictly before dispatch.
   A timeout cannot authorize replay. Require Mac approval and current ownership.
3. Validate developer-shared state separately from clean CI pools, including
   preboot, disposable replacement, expiry, pressure and interrupted cleanup.
   Keep provider contracts extensible. Defer commercial clouds and billing.
4. Close remaining reference gaps and deliver a clean install, team onboarding,
   HTTPS and remote access. Run the keyboard, desktop and mobile journeys below.
   Preserve Tether, shadcn, Web Remote and canvas behavior. Require a reproducible
   usability or correctness problem before revisiting finished UI.
5. Run real simulator and emulator checks locally and in CI. Complete the
   measurement protocol and release report. Review each increment and push
   only to fleet. Never merge into main without explicit user approval.

### Closed beta decision

**Hold invitations.** The last assessed remote Fleet revision is `5690c0a0`.
A developer can demonstrate the local flow with disposable virtual devices,
synthetic accounts and test data. Avoid exposing the demo to the Internet or
connecting it to a team's repositories, real credentials or shared devices.

The proposed first beta audience is one invited team
using self-hosted virtual devices for browser sessions, agents and CI. The
decision below covers that scope only. Full production approval still requires
the whole checklist. No release or invitation is authorized by this assessment.

| Gate and source | Required observations on one candidate | Implementation, status and evidence | Remaining proof |
| --- | --- | --- | --- |
| Build and guests · CI, CI-FRAME, U4 | A clean installation serves both clients. A real iOS simulator and Android emulator each complete owner handoff, frame, tap, text verification, CI run and teardown locally and in CI. | Blocked · fleet-frame, fleet-android-agent, fleet-devices and Core workflows. E402–403, E405, E408, E411, E414, E416–427. | Recheck both platforms on the next candidate. Android agent-only coverage omits the hub, Mac provider and CI lease. Keep the self-hosted runner's trust restrictions. |
| Exclusive control · L1–4, AUTH, U2 | Race a person, MCP and a CI job on the same device. One owner wins. Another device progresses. Revoke the winner mid-session. Reconnect never restores stale rights or repeats a command. | Partial · Hub lease and queue, Mac DeviceSessions, HubLink, member and token enforcement. E384, E396–397, E399, E402–403, E409. | Two independent Macs, active viewer, role loss, withheld reply and queue pressure on the candidate. |
| Recovery · L5–6, SAFE, U2 U4 | Interrupt boot, input and cleanup. Lose the hub or Mac. A fresh CI lease sees no previous login, clipboard, permissions or network state. Shared developer state survives. | Partial · FleetWorkerPool, DeviceSessions, worker journals and guest fixtures. E361–364, E389, E392, E403. | Exercise both guest types under real contention, full disk and reboot. Confirm quarantined devices stay unavailable until reconciled. |
| Bounded sessions · SAFE-WS, PERF, U4 | Stall and cancel a reader during a transfer. Neighboring control stays responsive. Memory stabilizes, connections end and all leases return. | Partial · hub circuits and RemoteChannel. E367, E370, E388, E405–407. | Publish sustained CPU, memory, latency and cleanup measurements for the offered concurrency. |
| Team setup and exit · SET, OPS, UX1–3, U3 U4 | A new operator installs the candidate and invites a teammate over trusted HTTPS. On desktop and phone they join, use Web Remote, end a session and find its result. Restore the previous build with its matching state and reconcile revoked access before reconnecting. | Partial · Fleet setup, doctor, proxy, Team, Sessions and Web Remote. E142, E366, E386, E397. | Clean host, real certificate and WSS, remote mobile browser, support contact, documented limits and a rollback rehearsal using the actual version pair. |

Pause a trial on unexpected control, action replay, residual private data,
unbounded growth or lost cleanup. Stop new admissions, isolate affected workers,
preserve redacted evidence and follow the [rollback procedure](../docs/fleet.md).
Record candidate SHA, package and image identities, operator, observed failures
and the decision before inviting anyone.

### Active release blockers after the Sessions check

The goal above still applies after a handoff. Start with the first unverified P0
item that can advance. Use the original gates and case links for the full scope.
Keep distinct results for local fixtures, real local guests, hosted CI and
independent machines. Never promote a case using a build, an inventory count
or a suite result without exercising that case. For each entry, the gate links
its source, owner in the code, checks and remaining work. Record each change in
the evidence ledger and adjust affected rows in BEHAVIORS and SOURCES.

| Priority and source | Required observation | Status and implementation | Evidence and next check |
|---|---|---|---|
| P0 CI-FRAME · U4 #44 | A newly provisioned guest shows the known target, responds to one tap and retires. Interactive jobs must also confirm focus, keyboard transitions and exact text. Record failures by stage. | Partial · fleet-frame.yml, fleet-android-agent.yml, Scripts/fixtures/fleet-input and android-agent-ci. The Linux job exercises the Android agent directly. | E378–379, E385, E387, E389–391, E398. E401 missed a tree deadline under disk pressure. E402 passed both fresh local runs. E403 records hosted Android DEX success. E408 records a disconnect failure that could mask earlier errors. E406 and E409 missed Android typed-text confirmation locally. E411 verifies four fresh keyboard trials with handwriting disabled. E414 records failures on 40c17729. E417–418 separate runtime and guest preparation after the 5690c0a0 timeout. E419 failed before handoff on a post-boot listing. E420 restored hosted inventory but missed the first tree deadline. E421 missed keyboard stability. E422 failed on inventory after Pulse installation. E423 observed an exact edit while the keyboard was hidden. E424 passed the full interactive flow once and failed the first tree on another VM. E425 passed both hosted interactive runs. E426 verified the edit and missed the aggregate deadline. E427 hit a client timeout during typing on GitHub. Verify reliable input and release, plus the full Android Fleet path in CI. |
| P0 L1 L3 L4 · U2 S | Simultaneous users, MCP and CI on the same target produce one authorized winner. A different device progresses. Stalled or cancelled tickets cannot strand capacity. A lost reply after dispatch never retargets the action. | Partial · H/src/fleet.rs reserves under the hosts lock, fleet/queue.rs rotates principals, H/src/http/devices.rs rechecks the token. Browser holds still depend on the Mac. | E247, E360, E384, E386, E403, E409–410. Exercise late admission and capacity changes on independent Macs with new and pinned clients. A single process or two demo daemons cannot establish this. |
| P0 L2 · U2 D #1085 | Same Mac, same platform and model, only one device reports a required capability. Only that device may be selected. Withdrawing the capability before dispatch invalidates its revision. Old hosts and unknown requirements fail closed. | Partial · DeviceSummary and DeviceFilter share a device feature set. H/src/http/devices.rs combines it with authenticated host flags. H/src/fleet.rs retires outdated revisions. | E5–7, E387, E399, E402. CLI and MCP agree on mixed inventory. Both local native guests passed. Verify on two independent Macs, older peers, foldables and hosted workers. |
| P0 L5 L6 · U2 U4 #588 | Expire or interrupt each stage of a cold or warm claim. Confirm guest exit and cleanup before replacing it. A different guest, device folder or Mac cannot be erased by recovery. | Partial · TetherDaemonCore FleetWorkerPool, FleetAVDHome, FleetEmulatorSlot and DeviceSessions. Interrupted workers require reconciliation. | E361–364, E383, E389, E392. Recheck pressure unlock and delayed iOS storage removal on hosted runners. Test boot races, login and clipboard isolation with both native providers. Keep shared developer state separate. |
| P0 AUTH-MEMBER · U1 U4 #1327 | After removal keep media and comments, mask attribution and deny old credentials and same-email account ownership, including after restart. | Partial · H/src/history.rs schema 11 and H/src/library.rs use the current roster and stable IDs. Legacy build and recording names cannot establish ownership. | E380–382, E393, E396–397. Local API and dashboard checks passed. Exercise an open Web Remote review and real mobile on upgrade. |
| P0 SAFE-WS · U4 #1202 | Measure complete binary messages in each direction. Check exact limit and one byte over, a stalled stream, cancellation and a live neighbor. | Partial · tether-hub-link/src/byte_stream.rs, H/src/http/devices.rs. Separate the circuit chunk limit from the application payload and the control socket. | E367, E387–388, E402, E405–407. Circuit and browser boundaries, stalled producer, disconnect and live neighbor passed locally. E413 measures real Web Remote joins and reloads. Exercise motion and sustained load. |
| P1 SES-RETURN · U3 #1087 | Confirm visible return notice, routed transfer, focus and no surprise claim on a stale URL. | Partial · Sessions.tsx, H/web/fleet.js and R/Web. Preserve 149ea404 and its later exact-hold guards. | E1, E336–337, E348, E355, E386. Exercise mobile and canvas with a person displaced by an administrator. |
| P1 SET OPS UX1–3 · U3 U4 R4 | New team can install, reach a trusted HTTPS address, join, run a first test, diagnose a failure and recover without losing context. | Partial · F setup and doctor, docs/fleet-proxy.md, W and Web Remote. | E61, E143, E366, E381. Rehearse non-default ports, certificate renewal, backup and restore and the journeys below. |
| P1 CONTRACT PERF · U1 U4 R1–5+ | Every comparison has positive and negative evidence or an explicitly unresolved difference. Publish the measured distributions and deployment limitations. | Open · SOURCES, BEHAVIORS, WATCH-MEASUREMENTS, CI workflows. | E338, E369, E387, E404. Complete provider operations, flags, translations, nested links, release regressions and Phase 5+ including actual USB, Intel and microphone proof. Keep billing and commercial integrations deferred. |

**Journey checks.** Run UX1–3 with keyboard only, mouse and touch at desktop
and 320–390 px widths, landscape, 200% zoom and a real mobile browser. Start
from a deep link and from the sidebar. Check a visible current page, a clear
next action, focus recovery on Escape, Back and row removal, filter retention
and readable empty, loading and refusal states. Test stale role, missing
artifact, disconnected host, expired hold and slow readback. Verify shortcut
isolation while typing or in a dialog and that scrolling does not hide the
only action. Never count a resized desktop as a mobile device. Preserve the
existing shadcn dashboard and Web Remote canvas. Change completed UI only
after a reproducible problem.

**Inventory checks.** Run `python3 Fleet/Tests/check_reference.py` for the
frozen keys and linked evidence. Pass a local checkout or extracted archive
at the specified SHA as its sole argument to check document bytes, sections,
operation headings and roadmap and release lines. No upstream code runs.
The index is deliberately independent of evolving evidence and grouping.
A later upstream reference belongs under Later upstream changes.

### P0 findings from the 16 Dec review

These findings use user requirements U2 and U4 and the indicated local code at
89364d1e. Static findings are test hypotheses. Keep them open until reproduced
or disproved and reviewed. Pinned acceptance details follow the main gates.

| ID · source | Observable acceptance | Status and implementation | Evidence and remaining work |
|---|---|---|---|
| SES-EXP · SES L1 L6 #1087 | At the deadline, ordinary show, open, takeover and exact resume cannot revive a hold. Retire once, preserving previously running guests. | Local · 65cc3f4e R/Sources/TetherRemoteHost/DeviceSessions | E336 reproduced resurrection and missed shutdown. Verify real sleep, in-flight output and hosted execution. |
| SES-PIN · SES L2 UX1 | With A missing and B running, a link to A keeps B free even after reload, with a saved canvas or build. | Local · 9647b93e R/Web/src/App.tsx and lib/deviceLink.ts | E337 demo and unit checks. Verify mobile browsers, delayed return of A and old hosts. |
| SES-END · SES AUTH L1 | A delayed, device-only end cannot release a newer session. A replaced link cannot mutate the current holder. | Partial · 47d7fd76 H/src/fleet.rs, e7ed3e8c HubLink and aaf33876 connector.rs | E340 local. Test mixed versions, late native callback delivery and real reconnects. Idless legacy hosts retain a risk. |
| SES-PROMPT · SES L1 | Display takeover for A, release A, grant B on the same device, submit the old confirmation. B must retain control. | Local · 270dd0f3 Mac protocol and 0598aadf Web Remote | E348, E355. Test older peers, mobile and canvas takeover. |
| L3-SPREAD · L3 L4 U2 | Two queued workers can claim both devices released on one host without replay or borrowing pinned targets. | Local · 3a7ba38c, e661068e C/src/flow/fleet.rs | E363, E384. Check repeated host names, mixed pressure, longer queue runs and real Macs. |
| L4-PROOF · L1 L4 P0-02 | Under cold boot load, renew only the named hold on the same link, registration and state. Reject late, replaced, conflicted or physical targets. | Partial · f3f3b309, cf1ada81 DeviceRegistry, HubLink and FFI | E373, E376, E417, E419–421, E424. Hosted proof deadlines were missed on E420 and E424. Verify repeated boots on the release candidate. |
| L1-CACHE · L1 L6 U2 | Replace a booted registration during open or use. Only the new registration can acquire its session. Stale ID bytes cannot open, close or boot it. | Local · b7d9b83b DeviceRegistry | E377. Exercise real hot replacement. |
| L4-COUNT · L4 L6 | At cap, finish a cold start before inventory refresh. A second start must wait or fail. Count Android twice. Release restores capacity without stopping a developer guest. | Local · 9b5ebe6e DeviceSessions+Starts.swift | E341. Verify actual pressure and lag. A failed cold boot can temporarily retain its weight. |
| L4-WAIT · L3 L4 | Apply a positive admission budget from the first attempt, including a delayed grant and pre-boot checks. Zero permits one attempt. Never truncate an issued boot. | Local · 6571cd0a C/src/flow/runner/fleet.rs, 1d357932 DeviceSessions+Starts.swift | E342, E371–372. Verify actual slow registry, load and independent hosts. |
| L5-MCP · L5 MCP | A named, authorized remote MCP owner can start a cold automation guest under worker policy. Deny local agents, browsers, stale owners and over-capacity starts. | Local · 49dc673a HubLink.beginAgentStart | E344. Repeat on real dedicated iOS and Android workers and CI. |
| SAFE-CONTROL · SAFE AUTH | Stall host writes or fill the control queue. Requests finish within budget, dead capacity disappears and pending requests are reclaimed without affecting a replacement. | Local · f81ef696 and 8113661c | E347 deterministic pressure, disconnect and sign-out tests. Verify live network failure, real delayed callbacks and ongoing service under resource exhaustion. |
| L4-LIVE · L1 L4 #1087 | Fill a Mac, delay renewal for 61 s within a longer lease, challenge from another agent. The owner retains control. | Local · db36f457 DeviceSessions+Starts.swift | E349. Verify live delayed renewals. |
| L4-EXTERNAL · L4 L6 U2 | A developer starts a previously cold held simulator outside Fleet. A cap check, release or expiry must leave it running. | Local · 1e2c3f3b DeviceSessions.update | E353. Check native guests and outside boots racing an existing admission marker. |
| L4-OBSERVE · L4 U1 L283 | A person watching an automation guest cannot lose it to a new start for lack of recent tool calls. After leaving, only eligible idle state may be reclaimed. | Local · 09c8711a DeviceSessions+Starts.swift | E354. Check disconnect with a stale viewer and sustained pressure. |
| L4-BOOT-TOOL · L4 L6 U2 | A browser boot request during shutdown must record and obtain start admission before device dispatch. | Local · 79e3c701 HostClientSession.startsDevice | E354. Verify native overlap and failure cleanup. |
| L1-PENDING · L1 L4 U2 | Withdraw a pending open on replacement, human takeover or expiry. A stale inspection must not consume a stopped worker. Keep valid cold automation eligible. | Local · ce1d7498 and 9e21daae H/src/fleet.rs | E360. Verify the Mac when state changes before the next hub report. |
| L4-RECLAIM · L4 L5 U2 L283 | Under critical pressure retire one idle warm worker per pool at a time. Recheck before retirement, keep live claims and release only after cleanup. | Partial · 40e5f1c2, 913d125b, b0cf5ee3 TetherDaemonCore | E361–362. Verify polling, iOS and real pressure. Check differences in thresholds and ordering. |
| L5-PRISTINE · L5 L6 P0-03 | Refuse to boot, expose or recursively erase a never-launched worker if a configuration is replaced or userdata appears. Preserve evidence until reconciled. | Local · c9145098 FleetAVDHome.Files and FleetEmulatorSlot | E383. Test interruptions and concurrent filesystem changes. |
| AUTH-MEMBER · AUTH #1327 | Remove a contributor without losing shared content or transferring deletion rights. Mask removed attribution. Reload refused Team edits and preserve error and focus. | Partial · H/tests/library.rs, H/src/library.rs and H/web/account.js | E380–381, E393, E396–397. Exercise long lists, an open remote review and actual mobile. |
| L5-SLOT · L5 L6 U4 | A live reservation and orphan marker block reuse. After a clean exit or verified recovery an inherited descriptor cannot strand capacity. | Local · 2273a9f3 FleetWorkerPool.swift | E364. Confirm across real exec, crash and recovery. E362 remains unexplained. |
| SAFE-RENEW · U2 U4 L6 | Hosted shared and private cold suites must keep valid ownership through boot, fail closed on a late renewal, and confirm release or quarantine. | Blocked · tether-hub-link/src/agent.rs and DeviceSessions.swift | E352 failed. E356–357 are local checks. E417 lost a renewal during boot. E419 passed shared and private logins. E420 lost a shared proof during seed termination. E421 passed both suites. E422 lost a private renewal on the second boot and E423 on the first. E424 passed the shared suite only on the second run. Both attempts lost a private renewal. E425 recorded timely renewals through both failures, one during inventory and one during boot. E426 lost renewals during shared and private boot. E427 passed shared and both private logins. Keep the 4 s deadline and verify repeatability under load. |
| SAFE-LOOP · U4 | Full remote suite succeeds under ordinary parallel and serial execution. | Local · a6246e44 RemoteChannel.outgoing and WebClientServer | E351 failures, E358 regression, parallel and serial passes. Verify other OS versions and sustained concurrency. |

## P0 — ownership, isolation and recovery

Humans, MCP and CI can contend for one device. H/src/http/devices.rs currently builds
a permission-filtered snapshot with a stable target ID derived from host and device.
C/src/flow/fleet.rs ranks the initial inventory. Parallel workers share a bounded
set of alternates. C/src/flow/runner/fleet.rs can switch after explicit contention
before a grant. An ambiguous response cannot redirect an action. The hub reserves a
virtual target before contacting the Mac for agent control or an HTTP inspection.
The reservation ends with that request. Browser control and final ownership remain
with the Mac. A snapshot and a stable device ID do not confer an exclusive lease.

| ID · source | Observable acceptance | Status and implementation | Evidence and remaining work |
|---|---|---|---|
| L1 · U2 S #1087 | Race browser, agent and CI on one target. Exactly one grant binds principal, Mac connection, device and generation. Stale release or renew cannot affect its successor. | Partial · H/src/fleet.rs AgentLease, H/src/http/devices.rs and devices/inspect.rs, Mac holds | E4 covers competing agent requests. E28 rejects Mac-reported holders before dispatch. E45 fences delayed browser stream starts. E46 covers queued input and screenshots. E67 fixes reentrant takeover and batch revocation. E72 cancels live leases on observed identity loss. E81–82 cover Mac owner changes and reconnects. E85–86 cover stale tabs and hub acknowledgements. E87–88 cover Mac enforcement and demo browser contention. E90–91 check two browser accounts and pending expiry. E92 checks demo MCP takeover. E100 races real MCP processes on both virtual platforms. E120 adds a pool lifetime cap independent of renewal. E267 and E272 include circuit setup. E269–270 cover cancelled and stale renewals. E122 races browser and CI on a demo host. E403 checks reconnect and pre-welcome membership invalidation. E409 covers case collisions and active circuit cancellation. E410 replaces a connection during reads, release and boot. Verify renewal and crash recovery across multiple Macs. Mac remains final authority. |
| L2 · U2 D #1085 | Match platform, kind, model, OS bounds and required capabilities. Reject unknown required fields and incompatible builds. Explicit host/device pins never move. | Partial · H/src/http/devices.rs, tether-hub-link/src/device_filter.rs and C/src/library.rs | E5 covers discovery and E6 covers preselection in C/src/flow/fleet.rs. E7 checks reported revisions at claim. E32 checks real Android worker policy selection. E399 checks per-device features on synthetic providers. E402 adds native reports and CLI/MCP checks. E412 checks removal and return across Chrome, MCP, CLI and queued selection. Verify older hosts, hidden hardware, independent Macs and dynamic-only features. |
| L3 · U2 S | Bound queue size and wait. Serve oldest compatible requests fairly across principals. Disjoint pools progress. Cancelled or timed-out requests never receive a grant. | Partial · H/src/fleet/queue.rs and MCP waitSeconds | E13 verifies bounded per-Mac queues and FIFO per pinned device. E15 limits pending claims across an account’s tokens. E35 rotates waiting accounts per device. E42 queues explicit MCP alternatives. E44 queues parallel CI files. E54 isolates saturated queues from idle siblings. E56 waits for initial supply and E57 covers circuit limits and E58 tests 1,024 grants. E95 checks the deadline at dispatch and E103 applies it to each candidate. E152–153 evict replaced targets and ignore expired tickets before waiters resume. E174 advances behind a stalled queue head even after an earlier release. E187 preserves valid automatic choices when a sibling disappears before upgrade. E189 supports new supply when the entire automatic group disappears before dispatch. E190–191 bound the fractional wait on current hubs. E193 tests in-memory ticket additions. E194 wires this into live automatic queues with room for more submissions. E220 uses new idle arrivals even after four tickets. E247 adds repeated multi-account handoffs on two demo hosts. E290 returns unselected alternatives to waiting parallel workers only after a confirmed grant. E296 retries saturated candidates while a sibling ticket remains live. Verify sustained contention, starvation and memory pressure on independent Macs. |
| L4 · U2 S #588 #585 | Use fresh CPU, RAM, disk, device limits and in-flight boots. Prefer ready capacity. Retry another eligible target only before dispatch. After ambiguous dispatch report uncertainty and never replay. | Partial · H/src/fleet.rs load, C/src/flow/runner/fleet.rs | E48 rechecks fresh pressure at reservation and dispatch. E57 tests circuit saturation. E58 checks late load changes. E74–75 cover dispatch and stale preselection. H/tests/sessions.rs load checks, local cold smoke E2 and parallel ranking E13. E14 verifies bounded fallback against a stub hub. E27 covers a bounded refresh after contention. E15 checks the load age boundary. E36 adds disposable host capacity gates. E163 limits simultaneous provisioning across cooperating local processes. E106–107 recheck at grant and exercise real disk pressure. E117 adds private storage and process validation. E95 samples boot state at dispatch. Test failed boot, old Mac reconnect, lost acknowledgement and exact one action. Distinguish explicit new test attempts. |
| L5 · U2 S | Developer pool keeps shared state and requires approvals. Dedicated CI permits policy-bounded warm stock, replenishment and disposable instances. Never erase an existing developer device for CI. | Partial · DaemonOptions, DeviceSessions and HubLink | E2 verifies local identity. E8 covers host access. E10 verifies reinstall behavior. E12 covers the iOS slot provider. E26 covers private Android storage and child ownership. E29 exercises separate users. E32 adds explicit worker filters. E34 adds credential grants. E39 verifies one-host grant rotation. E47 blocks browser entry to dedicated workers. E50 verifies one prebooted slot. E52 verifies bounded sequential replenishment. E163 bounds simultaneous local workers. E164 verifies three Android generations in one slot. E168 exercises two simultaneous slots under memory pressure. E138 guards dedicated state across replenishment. E146 adds mutual exclusion with updated shared daemons. E156 excludes private guests from shared Android control. E158 locks custom simulator sets. Dynamic fleet-wide pool sizing remains open. Verify multi-host denial, provisioning provenance, limits and cleanup. |
| L6 · U2 S | Clean sessions verify reset, apps, data, clipboard, permissions and network state before reuse. Expiry, owner exit, lost heartbeat, restart and shutdown release or quarantine. Destroy only owned ephemeral devices. | Partial · R host disconnect grace, explicit flow reset and E18 dedicated worker marker | E9, E17 and E21 cover external command timeout. E11 and E12 fence released boots and single-use hosts. E18 blocks restarts after interrupted provisioning. E30 and E31 cover unused worker expiry. E53 checks SIGTERM and cleanup refusal. E62 fences acknowledged and ambiguous simulator deletes. E66 covers termination during preboot. E93 checks the private simulator marker and directory modes. E112 covers a stopped Android daemon crash with manual quarantine. E114 observes SDK exit after daemon loss. E123 verifies native command interruption and retirement on pool expiry. E136–137 check Android crash and stopped iOS diagnostics. E139 correlates terminal cleanup logs. E163 retains the local slot after process loss. E165 checks it alongside guest state. E179 correlates the original directory identities with a generation after SIGKILL. E198 fences moved reservations within the same pool. E232–233 require removal of the original iOS worker directory before successful retirement. Recovery after process loss still needs operator review. Fence late messages, reconcile abandoned grants on restart, retry cleanup idempotently and test failures at every transition. |
| L7 · U2 D R3 | A fake second provider advertises capabilities, reserves, prepares, renews, cancels and disposes through one contract. No provider secrets reach clients. | Partial · [Provider contract](PROVIDERS.md), HostActions and DeviceAgent | E79–80 cover release, timeouts, cancellation, unsupported operations and fake provider ownership. E246 covers delayed replies and replacement during an active read. E300 checks literal test credentials in demo inventory, output and flow reports. E306 checks the reusable Android emulator environment. E409 bounds identity reports at the connector and hub. Verify adapter secrets across logs and reports and recovery after provider process loss. Commercial integration remains deferred. |
| AUTH · U4 R3 #1378 #1252 | Exercise admin, developer, QA, viewer, read/write/device tokens and lost roles on every transport. Expired, used or revoked invitations and resets fail. No reusable token in logs or database exports. | Partial · H/src/accounts.rs, secrets.rs, origin.rs, W/Members.tsx and Tokens.tsx | H/src/accounts.rs stores Link.hash and supports pending-link revocation. H/tests/accounts.rs, proxy.rs, web-fleet-tokens. E69–70 cover Mac-side roster changes and administrator checks. E124 covers queued and active token revocation. E126 tests active QA demotion and restoration. E297 covers idle Watch expiry, blocked writes and queued QA demotion across two demo Macs. Verify scopes, invite lifecycle, demotion during actions, CSRF, trusted proxies and recovery backups end to end. |
| SAFE · U4 R1 #1202 | Slow readers, oversized messages, disk reserve, memory pressure and shutdown preserve service and bounded resources. No orphan streams, workers or helper processes. | Partial · H/src/fleet.rs, H/src/runs, R transport | H/src/fleet/circuit_tests.rs and H/tests/library/videos.rs. E147 bounds stalled control and Watch output. E405–407 cover slow consumers. Stress many clients, interrupted downloads, upload exhaustion, disconnect storms and actual process termination. |
| CI · U4 R4 #44 #1209 #1211 | Run disposable iOS and Android jobs locally and on hosted CI. Verify cold start, contention, parallel isolation, watch retirement, cancellation and cleanup even after failure. | Partial · .github/workflows/fleet-{devices,frame,web}.yml, .github/actions/fleet-flow | E2 is local only. fleet-devices requires default branch, opt-in and a self-hosted ARM64 Mac. fleet-frame targets hosted macos-26 for iOS. Archive hosted job URLs, exact images, JUnit and cleanup evidence. Check untrusted PRs cannot receive secrets. |

## P1 — deploy and use the product

| ID · source | Observable acceptance | Status and implementation | Evidence and remaining work |
|---|---|---|---|
| SET · U4 R2 R4 #1335 #851 | On a clean supported host install, configure, diagnose in JSON, join, pause, leave and upgrade. Diagnose wrong port, missing SDK, running hub and failed migration without losing data. | Partial · F/src/{setup,doctor}.rs, docs/fleet-cli.md, Mac Remote settings | F/tests/{setup,cli}.rs. Verify nondefault locations, signed and ad hoc persistence, unattended setup and Windows Android setup from 0.34. Linux/macOS CLI support alone leaves Windows open. |
| OPS · U4 R4 #351 #284 #1318 | A second teammate reaches the hub over valid HTTPS/WSS from LAN and remotely. Renew certs, rotate access, restore a backup and roll back a failed upgrade. | Partial · Tools/tether-distribution/hub/Dockerfile, docs/fleet.md, docs/fleet-proxy.md | H/tests/proxy.rs. Exercise Docker volume permissions, DNS-01 including Route53, Linux tunnel lifecycle, direct TLS, cert expiry, logs and restore drill. Document differences from rathole and Litestream. |
| DEV · R4 #1085 #797 | Discover new runtimes, create and organize devices, hide, favorite, rename, boot, restart, reset and remove. External changes appear. No actions hit a stale target. | Partial · W/DeviceSelection.tsx, DeviceViews.tsx, H/web/fleet.js | web-fleet-hub, E2. Verify each lifecycle action on both platforms, admin constraints, duplicates, disconnect and capacity explanations. |
| SES · R4 #1087 | Open, resume and safely transfer an exact session. Expired links never claim a replacement. Other users see only authorized controls. | Partial · W/Sessions.tsx, H/web/fleet.js, H/src/fleet.rs and R/Web/src/lib/pageSessions.ts | E1, E336–337, E340, E348, E355, E386. Check live admin transfer and return notices across browsers, mobile clients and older peers. |
| VID · R3 R4 #156 #265 #266 #813 | Stream on LAN/WAN, rotate and reconnect with slow viewers. Verify adaptive quality, fallback decoding, bounded backlog and keyframe recovery. Record WebTransport evaluation. | Partial · R/Web, docs/remote.md, docs/fleet-proxy.md | web-fleet-quality, web-software-video, E2. Measure codec/browser matrix, H.264/WebCodecs/WASM and JPEG behavior, Android rotation gaps and WebTransport tradeoffs. |
| INPUT · R4 #914 #430 #421 #1404 | Touch, multi-touch, hold, swipe, hardware keys, keyboard, clipboard both ways, deep links, location and orientation work with no duplicate input. Uncertain delivery is visible. | Partial · R/Web, Packages/TetherSimulator, TetherAndroid | R/Tests/Web, E3. Retest secure fields, clipboard contention, Firefox, native, RN, Flutter, WebView and landscape/fold transitions on actual runtimes. |
| AUDIO · R4 R5+ #334 | Hear only owned device audio. Denial, mute, handoff and revoke stop packets. Browser mic reaches selected target and stops on leave. | Partial · R, docs/remote.md | web-microphone and E3. Verify real host silence, permissions, Android gRPC, latency and no audio leakage to recordings. |
| NET · R4 #799 #705 #676 | Explain installation and approval. Offline blocks fresh and established connections on only the selected device. Recovery restores prior connectivity. | Partial · docs/simulator-network.md, R | web-network tests. Known iOS gap documented in docs/simulator-network.md. Existing sockets can persist and DNS, loopback and unattributed traffic can pass. Verify actual filter signing, update and uninstall, denied permissions, offline sockets, agent loss and other-device isolation. |
| LOG · R4 #153 #1241 #1234 | Open app logs, filter noisy sources, copy and close. Restore keyboard focus. Never expose another session's output. | Partial · R/Web, docs/remote.md | web-log-reader. Exercise native logs and development servers on both systems, reconnect, rotation and high volume. |
| MEDIA · R4 #202 #1065 | Save screenshots and silent recordings with correct dimensions, touches and rotation. Review and expire shared media. Support headless capture. | Partial · R/Web, C/src/flow/video.rs, H/src/runs, docs/run-videos.md | web-session-recording, H/tests/library/videos.rs. The browser requests native size but caps the long side at 4096 and respects encoder and stream limits. E243 checks headless portrait dimensions locally. Check landscape, browser encoding, background tabs, broken chunks, retention and MCP parity. |
| BUILD · R3 R4 #435 #1254 | Upload from CI and browser, identify app, group/split builds, install a compatible build after approval, review and schedule/cancel deletion. Reject bad platforms and unsafe archives. | Partial · H/src/archive.rs, library.rs, W/Builds.tsx and TestBuild.tsx | H/tests/library.rs and web-fleet-build. Validate APK metadata, legacy Mach-O, large progress, cancellation, unknown IDs and deletion cascades on Linux and Mac. |
| REVIEW · R4 | A teammate can discuss a build, add image-only comments, remove attachments, change status and receive a signed webhook once per transition with safe retries. | Partial · H/src/webhooks.rs, W/Webhooks.tsx, R review | H/tests/webhooks.rs, web-fleet-hooks and web-fleet-review. Operator allowlist required. Exercise receiver outage, duplicates, deleted authors and attachment cleanup. |
| MCP · R5 #133 #1119 #1250 | Authenticated screenshot, tree, reach and actions target the right app. Map tree frames to displayed pixels in portrait, landscape, split windows and multiple displays. | Partial · H/src/http/devices/inspect.rs, C/src/fleet_mcp, Packages/TetherAgent | H/tests/library/devices.rs, E2. Test stale app identity, multi-display, timeout classification, SDK versions and coordinate errors across devices. |
| WATCH · R5 | Observe agent actions and Verify live in order with read-only controls. Retire links, redact secrets and avoid durable action history. | Partial · W/WatchActivity.tsx, H/web/watch.js, H/src/http/watch.rs | E2 covers frames and retirement. Verify late join, no storage, action ordering, verified flow downloads and access loss. |
| FLOW · R5 #1212 #1210 | Deterministic YAML replay on CLI and MCP includes reset, waits, assertions, variables, secret handling, tags, retry classification, screenshots and JUnit. No inference call during replay. | Partial · C/src/flow, docs/flows.md | C flow tests, Scripts/test-flow-fleet.mjs. Compare every action and failure mode, flaky retry visibility, parallel ordering and safe CI links. |
| IMPORT · R5 #1095 | Import Maestro suites with diagnostics. Review code suites and run supported drivers without changing target. Report any unsupported conversion explicitly. | Partial · C/src/flow/import, F/src/external.rs | F/tests/cli/external.rs and E2. Validate Appium, Espresso, XCUITest fixtures and distinguish external execution from full conversion. |
| CAP · R5 #1125 #1148 #1138 #436 | From manual or MCP exploration select range, edit steps and expectations, preserve usable selectors, identify fragile coordinates, verify by replay and distinguish manual unverified export from verified MCP output. Explain reset scope. | Partial · R/Web, C/src/fleet_mcp, docs/flows.md | web-flow-* tests. Check redaction, permission prompts, rotation, scrolling, pause/resume, cross-client snapshots, thumbnail APIs and replay after reset. |
| RUN · R5 | Show live and historic runs with build, steps, product vs environment first, failure image, video and validated selector patch. Filter, read via MCP and delete with build. | Partial · H/src/runs.rs, C/src/flow/patch.rs, W/Runs.tsx | E1 suite, web-fleet-selector-review, H/tests/library/videos.rs. Exercise real CI uploads, missing media, patch uniqueness, privacy opt-ins, interrupted streams and cascade. |
| HW · R5+ #150 #151 #152 #464 | Explicitly opt in USB iOS and Android, stream and control alongside virtual devices, revoke on unplug. Exercise Intel Mac helpers and clean macOS/Xcode 27 plus foldables. | Partial · Packages/TetherPhysical, TetherAndroid, docs/fleet.md | Physical unit tests only as targets. No live hardware or Intel proof. H device-agent targets currently restrict to simulators/emulators. Retain hardware consent and reset restrictions. |

## P1 — journey and release checks

Run UX checks on desktop with keyboard and pointer and on a 320 CSS pixel viewport
with touch. Include narrow landscape, light/dark, screen reader, 200% zoom,
disabled character shortcuts, empty, loading, unauthorized, stale and error states.
No horizontal page overflow, inaccessible actions, surprising mutation or lost focus.
Show the primary next action first. Keep less common controls discoverable on demand.

| ID · source | Observable acceptance | Status and implementation | Evidence and remaining work |
|---|---|---|---|
| UX1 · U3 #979 | Join → choose eligible device → inspect → resume → disconnect → recover. Search, keyboard, URL and Back preserve context. Explain busy devices and provide a way out. | Partial · W/main.tsx, DeviceViews.tsx, Sessions.tsx, ShortcutGuide.tsx | E1 covers one segment. Run the full matrix including mobile dialogs, queues and expired links. |
| UX2 · U3 | Build → install → review → failed run → patch → return. Primary failure and owner are visible before raw logs. Deep links and focus survive live updates. | Partial · W/Builds.tsx, Runs.tsx and PreviewDialog.tsx | web-fleet-hub, web-fleet-list-keys. Verify cross-page browsing, missing artifacts and deleted builds in a deployed hub. |
| UX3 · U3 | Invite → adjust roles → revoke → diagnose a busy Mac. Watch → inspect verification → return. Confirm destructive actions and announce errors. | Partial · W/Members.tsx, Overview.tsx, WatchActivity.tsx | E1 suite only. Complete real multi-user and assistive technology checks. |
| PERF · U4 R4 #1450 #1444 | Reproduce input-to-picture latency, CPU, RAM, density, allocation and cold/warm boot distributions on both systems. Include degraded links and contention. | Partial · Scripts/bench-web.sh, H/src/history.rs | E2 durations include test harness time. E40 measures MCP grant and first Watch PNG only. E96 samples process CPU and RSS. E223–224 add delayed Watch input trials and raw results. E248 adds cold iOS and cold and warm Android boot samples. E299 records 200 local handoffs. Complete the protocol below and agree budgets. |
| BASE · R1–3 U1 | Clean shutdown, typed failures, leveled logs, invalid config rejection, atomic schema upgrades, CLI smoke, input protocol and transform tests, platform registration, lint and build gates. | Partial · H/src/store.rs, F, Packages/TetherSimulator, .github/workflows/core.yml | F/tests/cli.rs, E3. Check each foundation bullet, fault-inject migrations, inventory platform-specific assumptions and document equivalent tooling. |
| CONTRACT · U1 R1–5+ | Map every documented CLI verb, API operation, error, flag, default and shortcut to a tested Fleet outcome. Include historical release regressions and open work. | Open · H/src/http, F/src/main.rs, C/src/spec.rs, docs/fleet-cli.md | Source register is an inventory. No wire compatibility claim. Test request shapes, privileges, malformed input, equivalent alternatives and remaining gaps individually. |

## Pinned acceptance details

These checks refine the parent gates at Fleet `89364d1e`. Sources use the 15 Dec
snapshot in [SOURCES.md](SOURCES.md). Ranges after file names are line numbers
in Tapflow `6995cc7`. Nested issue numbers below identify work named by a
snapshot parent. Their independent histories still need review. Paths and
named tests without a result record static inspection only. The snapshot's
`phase-5-plus` label includes #284 and #1125 alongside #152, #334 and #464.
ROADMAP.md:197–203 also names #150 and #151, closed under the open #152.

| Priority · ID · source | Observable acceptance | Status and implementation | Evidence and remaining work |
|---|---|---|---|
| P0 · SAFE-WS · #1202 | Record the largest valid message in each direction on both platforms, including trees, screenshots and keyframes. Accept valid boundary messages, reject a byte over the limit, and keep a sibling session responsive. | Partial · tether-hub-link/src/protocol.rs and byte_stream.rs bound each data circuit message and frame to 64 KiB. Control JSON and Watch PNG each have separate 1 MiB limits. H/src/http/watch.rs caps viewer input at 128 bytes. | E147, E367, E370, E388, E402, E406–407. Control, fragmented data, private browser listener and Watch sibling tests passed locally. E413 measured inner Web Remote messages with Pulse. Verify high-entropy frames and sustained contention. |
| P0 · L4-BOOT · #588 #585 | Bound the entire boot. Stall discovery, startup and readiness separately. On connection loss, report failure on the original channel when possible. A late reply must never grant ownership or trigger replay. | Partial · tether-hub-link/src/agent.rs defines 360 s for boot, 375 s for host reply and 400 s for the client. C/src/flow/runner/fleet.rs distinguishes waiting from an unknown outcome. | E309, E333, E352, E371–372, E425–426. Local grant, reply and dedicated screen deadlines verified. Hosted cold failures remain open. Exercise the full deadline through each entry point on both systems and verify retirement or quarantine. |
| P0 · CI-FRAME · R4 #44 | A PR test boots each guest and fails if no frame arrives in time. Verify a known touch against the changed screen, toggle the software keyboard and read back typed text. | Partial · fleet-frame.yml runs iOS on hosted macOS. fleet-devices.yml runs full Android on a trusted Mac only. fleet-android-agent.yml targets Linux video and touch using the DEX path (E375). | E335, E368, E373–379. Local targeted touch, focus and exact field checks passed. E385 hosted Android failed before touch. E419–424 passed direct Android. E425 verified hosted iOS input twice and Android agent input after a setup failure. Verify interactive Fleet on both platforms. Preserve the trusted-runner boundary. |
| P0 · AUTH-LINK · #1252 #1378 | List and revoke pending links privately. Demote or remove the issuer, then restore their role. Previously issued links stay invalid. Verify backup and restore never expose usable bearer values. | Partial · H/src/accounts.rs Link stores a hash and issuer. H/tests/accounts.rs covers issuer loss, replacement IDs and legacy links. | E142, E365–366, E382. Synthetic pre-issuer pending links verified. Test actual version upgrades. Restores still require isolated reconciliation of post-snapshot revocations. |
| P1 · SES-RETURN · #1087 | After disconnect show device, OS, build, holder, start, remaining grace and a recovery action. Resume the same URL on another authorized browser. On takeover notify the old holder. End frees only the owned session. | Partial · W/Sessions.tsx and main.tsx, H/web/fleet.js. Grace is configurable. Ending preserves a pre-existing boot or physical device. | E1, E90–92 and E122 cover local fixtures and demo contention. Check notice, grace changes, stale links and incompatible host versions on real runtimes. |
| P1 · CAP-MANUAL · R5+ docs/testing/flow-capture.md:8–29,111–125, #1125 #1148 | After failed Verify allow explicit unverified export. Editing invalidates the pass. Show which expected change failed, remove it or ignore changing numbers, and replay the edit. | Partial · R/Web/src/components/ReplayFlow.tsx and ExpectedChanges.tsx, W/Runs.tsx. Tether opts into capture and limits reset to avoid erasing unrelated developer state. | docs/flows.md describes Export Anyway and review commands. Verify under both orientations from Edit, Verify and a failed run on both platforms. |
| P1 · CAP-AGENT · R5 R5+ #1125, docs/ai-agents/agent-flow-capture.md:68–72 | Withhold YAML after failed initial replay. If refinement alone fails, return only the verified version and explain. Reject mismatched coordinate targets before reset. Record actual reset scope and hide private values. | Partial · C/src/flow/replay/capture/verify.rs and C/src/fleet_mcp/devices.rs require permission and limit app clearing. | capture/tests.rs covers these branches. Check two same-platform devices and both Watch pages. Reconcile #1125 follow-ups including #1126, #1218, #1246, #1290 and #1400 individually. |
| P1 · LOG-NOISE · #1241 #1234 | Measure which lines survive the default filter on a sample and a real app per platform. Preserve app events and errors, reveal hidden framework lines and return keyboard focus when closing. | Partial · R/Sources/TetherRemoteHost/BrowserLogWatch.swift and R/Web. docs/remote.md documents browser filtering and older-host fallback. | web-log-reader is a test target. Record before/after counts and focus behavior during a process restart. |
| P1 · HW-IOS · R5+ #152 #150 | Choose a compatible build, Mac and opted-in USB iPhone. Show waiting and connected states, control the phone alongside a simulator and stop on unplug. | Open · Packages/TetherPhysical exists. H/web/library.js:295–297 allows only simulator builds on iOS. docs/fleet.md excludes device IPA files. | No live evidence. Define a compatible signed-device build path with explicit Mac consent. Never send simulator binaries to a phone. |
| P1 · HW-ANDROID · R5+ #152 #151 | Choose an APK, Mac and opted-in USB Android. Show waiting and connected states, approve installation, stream alongside an emulator and revoke on unplug. | Open · Packages/TetherAndroid exists. H/web/library.js:295–297 excludes physical Android devices from Test. | No live evidence. Verify denial, device identity after replug and no automatic reset. Keep agent access separate from browser consent. |
| P1 · HW-INTEL · R5+ #464 | On Intel macOS 26 launch a compatible simulator build from the dashboard. Exercise capture, touch, keyboard, rotation and audio from the distributed host. | Partial · docs/standalone.md documents an experimental x86_64 source build. Cross-compiling the CLI alone cannot prove host support. | P0-02 covers architecture checks only for the relevant helpers. Validate distribution, signatures and execution on Intel hardware. |
| P1 · AUDIO-IN · R5+ #334 | With consent send a known browser signal to the selected app. Check silence after denial, switch or revoke. Compare video latency, frame drops and resource use with mic off and on under matched load. | Partial · BrowserMicrophone.swift, SimulatorMicrophone.swift and EmulatorMicrophone.swift. docs/remote.md requires explicit loopback routing for iOS and gRPC injection on Android. | E196 and E317 cover permission state. E335 checks silent recordings. Live injection, sibling isolation and the video performance comparison remain open. |
| P1 · OPS-DNS · R5+ #284 #351 | Discover the Route 53 zone, create and remove only the intended DNS challenge, and demonstrate certificate issuance against a real authorized staging zone. Verify trusted production LAN access separately. | Open · docs/fleet-proxy.md uses a TLS proxy. No native Route 53 provider identified. | E143 and E191 cover local certificate replacement. Verify provider registration, request signing, repeatable cleanup, optional address publication and actual issuer and subject. Commercial device providers remain deferred. |

## Independent audit follow-up

[15 Dec 2026 report](t3-thread://v2/5e79db7f-c76e-415d-b51a-93106357e11b/mcp:launch:f613fce7e598d7d0228a6f4a6cebf251d20fab81638f0317886c397a866d15a2)
at [3032fb63](https://github.com/ldakhoa/tether/commit/3032fb6301333949b430350a578351dbd2b37bb4), checked against b46b405d.
Implementation references below use 3032fb63 unless superseded by a listed commit.
[Hosted Core](https://github.com/ldakhoa/tether/actions/runs/49481480451) passed there.
No virtual device workflow result established at that SHA. Request independent review again before merge.

| Finding and gate | Observable acceptance | Implementation, status and evidence still needed |
| --- | --- | --- |
| P0-01 CI | make test-fleet-web discovers and executes every test on supported Node including 24 | Failed [hosted](https://github.com/ldakhoa/tether/actions/runs/49481480476/job/152325783737) and [again](https://github.com/ldakhoa/tether/actions/runs/49483441961/job/152332323329). Reproduced locally on 24.22.3. d28e9a94 uses an explicit glob. Local make test-fleet-web passed 143 tests on 24.22.3 and npm test passed 143 on 22.18.0 and 26.8.1. [Hosted Node 24 passed](https://github.com/ldakhoa/tether/actions/runs/49488445198/job/152348886261) at 8c61c5b1. |
| P0-02 CI | Strict two-architecture camera build and hosted ios-frame and ios-suite complete | [Hosted compile failed](https://github.com/ldakhoa/tether/actions/runs/49481480914/job/152325785512) on deprecated orientation storage in TetherSimCamera.m with SDK 26.5. Both runtime steps skipped. a85d8cb6 preserves legacy accessors with NSInteger storage. Local SDK 27.2 strict arm64 and x86_64 build, signature verification and standalone-cli plus fleet-cli debug builds passed. [Hosted retry](https://github.com/ldakhoa/tether/actions/runs/49488773424/job/152350109290) passed camera compilation and failed later when Xcode 26 lipo parsed the binary path as an architecture. 146778bf puts the file first. All seven arm64 checks and three missing-slice negatives verified locally. [Hosted df3ad005](https://github.com/ldakhoa/tether/actions/runs/49491371998/job/152358609035) built successfully. iOS 26.5 frame test failed with an unlabelled TimeoutError after 120.2 s. Cold suite skipped. Local iOS 26.3 frame and cold suite passed in 5.25 s and 20.11 s on the rebuilt Mac CLI. These are test durations, not latency measurements. [Hosted 291cbd05](https://github.com/ldakhoa/tether/actions/runs/49494606293/job/152369364721) ran both tests. Both timed out during target discovery after successful credential setup, before watch or suite execution. [Hosted 91d01505](https://github.com/ldakhoa/tether/actions/runs/49498524131/job/152382711093) aligned the explicit set, Xcode and HOME. The Mac connected in both tests but the device API returned zero devices. Frame hit the test deadline and the suite timed out during discovery. E25 and E26 diagnose the SDK failures. Verified on hosted 0abd762e in E30. Signed suite failed at E169, passed on a49b56f5 at E178 and hit the first launch limit at E197. Hosted recheck required. |
| P1-03 OPS | Build Docker image from clean checkout, start as nonroot, load both clients and authenticated watch | Static defect in Tools/tether-distribution/hub/Dockerfile and context. ed83f42c includes both clients, dependencies and shared code. Local git archive plus existing wasm built with Node 24 and five nonempty assets verified. actionlint passed. No local Docker daemon. [Hosted build](https://github.com/ldakhoa/tether/actions/runs/49488445292/job/152348887390) failed unpacking serde concurrently (.cargo-ok already exists). 595d44f4 locks shared registry mounts. [Hosted image](https://github.com/ldakhoa/tether/actions/runs/49488773397/job/152349951736) passed build, nonroot startup, health and browser asset checks at 5fc64450. eb90332f adds a fresh-volume check for the authenticated remote index and assets, denied anonymous subscription and authenticated publisher-to-viewer PNG delivery. Passed on a local standalone hub and [hosted Linux image](https://github.com/ldakhoa/tether/actions/runs/49491371874/job/152358603329) at df3ad005. No live device control in the container test. |
| P0-04 L6 | Delay shutdown, deny browser and agent claims until completion. Expose failure and prevent unsafe reuse | Race reproduced locally on d28e9a94 using a gated shutdown in SessionCleanupTests. Agent claim, browser view and takeover succeeded during cleanup. 0af5b508 guards grants, starts and removal, quarantines failed stops for the actor lifetime and reports the reason. Local swift test --package-path Packages/TetherRemote passed 357 tests including delayed shutdown, failure, sibling access and reuse before inventory refresh. 4083591b reports cleanup as unavailable to the hub and refreshes observers at completion. Local filters passed 66 session and 14 HubLink tests. 85ce1c47 and E11 fence named Fleet starts during release. E38 covers an Android transport crash during retirement. E51 withdraws spent workers. E200 persists shared shutdown markers within one state directory. E201–203 exercise demo operator recovery and contention during real iOS shutdown. E204–205 verify shared Android contention and manual recovery after daemon death during native shutdown on both platforms. E207–208 verify interrupted named agent boots on both platforms. E209 covers browser boot at the host layer. E257 covers local agent boot interruption on both platforms and browser callback matching. E258 covers substituted storage during operation. E262 and E339 cover local browser boot interruption with mixed results. Repeat on both platforms and verify native cancellation and disk exhaustion. |
| P0-03 L5 L6 | A logs in, B installs same app on clean CI. Verify no inherited login, keychain, permissions, clipboard or network settings. Preserve developer state and explicit resume | Local 87e0dd14 and E10 reproduce byte retention after reinstall on both platforms. AndroidSession install -r and SimulatorSession install preserve developer state. capture/verify.rs resets one app only. E29 and E32 cover Android app data, one AppOps override and airplane mode across Admin and QA. E36 checks Simulator clipboard settings before access. E37 checks an Android runtime camera grant. E65 checks Android clipboard and HTTP proxy state. E97 checks Android synthetic login and Keystore. E196 checks microphone and approximate location grant state across local workers. E98 monitors active iOS workers. E119 verifies fresh and retained Keychain and camera state on disposable test simulators. E256 verifies two dedicated iOS workers with fresh sandbox, Keychain, camera and clipboard on hosted CI. E254–255 cover local retirement fencing. E425 verified two private accounts once. The repeat failed during the second boot. External login, other permissions and broader network state remain unverified against pinned docs/testing/qa-session.md and docs/automation/flows.md. |
| P1-01 L1–4 | With A now busy, auto-select B before action. Honor pins and never replay uncertain dispatch | Partial. E4–E7 through b46b405d fence agent admission. E13 adds load preference and pinned MCP waits. E14 and E27 verify parallel fallback and one fresh listing against a stub hub. E108–109 cover two local agents on separate cold and warm Android workers. E194 covers adding a new matching demo Mac mid-wait. E195 checks empty refresh over local WSS. Physical two-host races, stale inventory and capacity changes still need evidence. |
| P1-02 L6 RUN | Bound hung command, kill runner, drop network and restart hub during boot or cleanup. Report final owner, cleanup and termination accurately | Partial · 3b3bb173, E9, E17 and E21 bound external commands and fail on unconfirmed release. E64 bounds negotiated reports and tests runner loss. Older reports still use 24-hour pruning. E154 propagates unconfirmed YAML worker releases to local and hub results. E101–102 cover hub loss after first frame and offline Android retirement. E112–114 cover Android daemon loss while stopped and after first frame. E127–128 cover hub restart during cold Android boot and warm retirement. E130 records native setup after local proof. E171 rechecks ownership after native command exit. E267 includes circuit setup in pool expiry. E236 stops leftover helpers in the same group before final proof. E133 covers Android daemon loss during retirement and shutdown during boot. E180–181 prevent repeated reservation after guest creation and after publication in the same pool. E303 verifies active shared command interruption on both platforms. E305 observes managed AVD exit with quarantine retained. Private iOS daemon loss while booted, earlier admission diagnostics and unattended recovery remain open. |
| P1-04 OPS SET | New teammate connects via HTTPS/WSS, receives frame and controls device. Exercise renewal, restore and rollback | Partial. F/src/doctor.rs checks local ports and explicit origins (E60), H/src/lib.rs expects proxy TLS. Pinned docs/operate/https.md native certificate provisioning and import absent. E61 verifies local HTTPS sign-in, inventory and WSS. E142 tests offline restore with a simulated incompatible schema. E143 checks proxy certificate replacement before Watch. Cross-machine input and public renewal proof missing. |
| P1-05 NET | Block new and pooled connections and WebSockets, isolate siblings and restore after exit | Partial. E231 verifies replay confirmation after channel loss. SimulatorFilter.handleNewFlow and docs/simulator-network.md leave open sockets at risk. Exercise established traffic. |
| P2-01 UX2 | Explain Done build Test restriction and next action visibly, via keyboard, touch and screen reader | Static issue in W/Builds.tsx disabled title. Assistive checks outstanding. |
| P2-02 UX2 | Space opens preview, filter or remove row, close to nearest row or search | W/PreviewDialog.tsx and Runs.tsx lack confirmed fallback. Sessions 149ea404 does not cover this. Test live removal. |
| P2-03 UX2 | Trace failed build, step, private patch, revision and verified replay result without manual lookup | Partial. W/Runs.tsx local comparison and export. Missing replay linkage and end-to-end evidence. |

For UX2 include 320–390px, landscape, 200% zoom, soft keyboard and long content.
Check touch targets and legibility of style.css mobile navigation at 10px.
Roadmap reconciliation includes shipped MCP capture, activity timeline and suggestions.
Treat capture-edit-checks and watch-capture-phases changesets as post-release work inside the pin.

## Evidence ledger

- E1 · Local 2026-12-15, Sessions change in 149ea404. Fleet/Web production build
  and 143/143 tests passed, including expiry boundary, replacement, legacy IDs and
  filtering. Production assets with a loopback fake fleet in Chrome 149. Desktop
  J/K and Escape retained Waiting for you, removing a focused session restored
  its back link. At 320 × 680, next, modal Escape, disabled shortcuts and filtered
  return worked with no width overflow. Zero POSTs observed. No real pairing tested.
- E2 · Local prior runs at 2625ca99 / 3032fb63. iOS 26.3 simulator and Android 15
  emulator each passed one live watch frame test and one cold external suite test.
  The latter exercised driver identity, authenticated watch, contention, JUnit,
  release and retired links. Repeat using the two fleet device workflows. These
  local logs do not establish hosted CI, multi-host fairness or boot performance.
- E3 · Prior local regression record at f922ee21 reported 757 Web Remote and
  12 FramePacer tests passing. Re-run on release candidate. No hosted result recorded.

- E4 · Local f927af9a, 2026-12-15. In Core, `cargo test -p tether-hub`
  passed 149 tests with one ignored. `cargo clippy -p tether-hub --all-targets -- -D warnings`
  and `cargo fmt -p tether-hub --check` passed. Eight concurrent reservations produced
  one winner. Other devices and Macs progressed independently. Old-generation
  cleanup left the new owner intact. A loopback Mac double accepting all claims
  received no duplicate claim during agent control or a stalled HTTP tree read.
  Verified listing busy status, permission revocation and cancellation of pending
  circuits. No live host, browser-agent race, fairness or hosted CI evidence here.

- E5 · Local f3b9b1c8 and 2168bd68, 2026-12-15. In Core, `cargo test -p tether-hub-link -p tether-hub`
  passed 214 with one manual benchmark ignored. `cargo test -p tether-fleet-client -p tether-fleet`
  passed 129. Both groups passed Clippy with warnings denied. Tests cover numeric OS
  ordering, missing metadata, duplicate filters, all required Mac features, URL escaping,
  MCP opt-in, older hubs ignoring queries and discovery without a claim. Mac features
  describe supported operations. They do not guarantee a device sensor or a user's access.
  These totals include earlier suites and must not be summed across milestones.

- E6 · Local 789b4506, 2026-12-15. From Core, `cargo test -p tether-fleet-client -p tether-hub-link -p tether-hub -p tether-fleet`
  passed 344 with one manual benchmark ignored. Same four packages passed Clippy
  with warnings denied and fmt checks. CLI fixtures exercised missing metadata,
  conflicting pins, ambiguous names, platform selection and a matching external
  command. Device discovery precedes admission. Live device revalidation remains open.

- E7 · Local 6482f146 and dd44add4, 2026-12-15. In Core, `cargo test -p tether-hub -p tether-fleet-client -p tether-fleet`
  passed 280 with one ignored. Clippy with warnings denied and formatting passed.
  The hub rejects stale device revisions. Tests cover Mac replacement, model changes,
  disappearance and return, duplicate identities, stable power-state updates, malformed
  revisions, cold-suite retries and legacy connections without revisions. Revisions
  are optional for MCP. Old hubs and unobserved changes cannot provide this guarantee.
  A reservation stops competing agent requests but does not queue them. Next P0
  checks are L3 and L4, including a race between two independent CI principals,
  bounded cancellation and alternate candidates only before any action is sent.

- E8 · Local 3b28970a and 59f4233f, 2026-12-15. Automation-only mode requires
  explicit Fleet agent access, refuses pairing and takeover, starts without local
  MCP or persisted pairing credentials and requires a named virtual-device owner.
  On macOS, 64 DeviceSessions and 9 HubOptions tests passed. The tether-cli tests
  passed 529 cases. Scripts/test-flow-fleet.mjs passed 10 loopback cases including
  a successful dedicated-host flow, denied pairing and absent local socket.
  Both recording cases initially skipped for disk reserve passed separately on
  a fresh 3 GB temporary APFS volume using the same reserve policy. These two
  silent clips with step timing used demo simulator and emulator backends. Device tokens still span the fleet.
  Other host processes and users of the local OS are outside this control.
  This policy preserves state, so it does not satisfy clean CI by itself.

- E9 · Local 3b3bb173, 2026-12-15. From Core, cargo test -p tether-fleet-client
  -p tether-fleet --locked passed 134 tests. After extending the CLI harness,
  cargo test -p tether-fleet --test cli external:: passed all six cases including
  partial JUnit at timeout and release before publication. Clippy with warnings
  denied passed for fleet, fleet-client and CLI. The external command deadline
  defaults to 3600 seconds, configurable from 1 to 86400. Admission, installation,
  reporting and cleanup are outside that bound. Real-device timeout still open.

- E10 · Local 87e0dd14, 2026-12-15. Run bash Scripts/test-flow-live.sh ios
  and bash Scripts/test-flow-live.sh android with the built CLI. TouchReachLiveTests
  on iPhone 17 iOS 26.3 passed in 126.25 s and AndroidScrollLiveTests on Pixel 5
  Android 15 API 35 passed in 125.34 s. Both read the exact marker after reinstall
  and verified removal through explicit CLI, import, match and verify resets.
  These were isolated virtual devices and a single principal. No hosted result.

- E11 · Local 85ce1c47, 2026-12-15. On 2094a6a1 a deterministic Swift test
  released during a named Fleet boot, admitted a new holder and recorded zero
  stops. With the fix, SessionCleanupTests passed including wrong-owner completion,
  missing callback, late release and preserving a warm developer simulator. The
  full parallel TetherRemote run had one failure in 362 tests. TailscaleTests.swift
  line 166 timed out waiting for the immediate lookup. On 5b23563b a serial rerun (swift test --package-path Packages/TetherRemote
  --no-parallel) passed all 363 tests including this lookup. The parallel timeout
  remains unexplained. The 72 focused DeviceSessions and SessionCleanup tests
  also passed, including denial of competing owners and of any subsequent claim
  after first release on a single-use host.
  Quarantine lasts for the actor lifetime. A native boot that outlives its
  callback still needs runtime fault injection.

- E12 · Local 2948d9ba and e8353fdd, 2026-12-15. With
  TETHER_TEST_FLEET_RUNTIME=com.apple.CoreSimulator.SimRuntime.iOS-26-3,
  swift test --package-path Packages/TetherDaemon --filter 'FleetSimulatorSlot|HubOptionsTests'
  passed 15 tests. A private CoreSimulator set created and retired a stopped iPhone
  17. Fakes verified denial of unrelated IDs, catalog mismatch, identity changes
  and repeat retirement. File tests covered simultaneous workers and symlink denial.
  The dedicated daemon requires pasteboard sync off, checks for leftover devices
  and exposes only its own new simulator. A two-second interval allows the release
  reply to flush before disconnect. It does not guarantee delivery. Verify late
  replies and actual host teardown. 8b733114 exposes the option in both Mac
  CLI commands and a3f5f0ba selects the explicit set for native suite proofs.
  Local tests passed 344 tether-cli library cases and 9 external suite cases.
  Clippy passed for both CLIs with warnings denied. Pasteboard sync is enabled on the local test
  Mac and was left unchanged. Live single-use boot, multiple principals, clean
  app state, permission and network proof, orphan recovery and Android still open.

- E13 · Local 60b3e890, 27a72f87 and a8c85e8a, 2026-12-15. From Core,
  cargo test --locked -p tether-hub -p tether-fleet-client passed 239 tests
  with one benchmark ignored. Clippy passed with warnings denied. Hub tests
  exercise the admission revision, per-token bound, FIFO ordering, cancellation,
  timeout, disjoint grants and Mac replacement. The control API exposes recent
  load bands, active boot and over-limit flags. The runner prefers available Macs
  and distributes comparable parallel choices. MCP waitSeconds opts into a
  1–300 s wait for a specific revision, capped at four waiters per token and
  32 per connected Mac. The Mac still makes the final decision. Verify live MCP
  contention and multi-host load, disk pressure and per-user quotas.

- E14 · Local 710b95e4, 2026-12-15. From Core, cargo test --locked
  -p tether-cli --test cli flow_fleet:: passed 32 tests. Clippy passed for
  tether-hub and tether-fleet-client with warnings denied. The stub hub
  observed one dispatch to B after A reported pressure or an existing
  reservation. The report identified B. A pin, zero retry budget or ambiguous
  action response prevented fallback. Only parallel workers share spares
  from the initial snapshot, bounded to one spare per worker overall.
  A first grant fixes that worker's target even if boot subsequently fails.
  Live multi-Mac contention and refreshed capacity remain open.

- E15 · Local ebd0a609 and 203af866, 2026-12-15. Repeated E13 Cargo
  and Clippy checks. 240 tests passed, one benchmark ignored. The scheduler
  and overload signal share one observation time. Tests cover the last valid
  instant and one nanosecond past expiry. A waiter first polled again after both
  expiry and release cannot win. The four pending requests per Mac now apply
  across tokens belonging to one account. The 32 per Mac limit is unchanged.
  E19 exercises loopback MCP clients. Physical multi-host contention remains a separate gate.

- E16 · At 91d01505 the hosted dashboard, Docker image and Linux client
  passed. [Core failed](https://github.com/ldakhoa/tether/actions/runs/49498524140/job/152382710753)
  in tether-net. The recorded HTTP duration exceeded client elapsed time by
  22.708 µs. ce714822 checks proxy wall timestamps between request and
  observation of the completed record, since the client can see EOF first.
  Client throughput and HAR limits are unchanged. Local cargo test --locked
  -p tether-net --test conditions passed all ten tests on three consecutive
  runs. Await a new hosted Core run.

- E17 · Local 7d65cec2, 2026-12-15. With debug binaries run
  `TETHER_TEST_SUITE_TIMEOUT=1 JOBS=4 bash Scripts/test-flow-live.sh ios-suite`.
  iOS 26.3 iPhone 17 completed the first cold suite and shut down. The next
  command wrote partial JUnit then slept. Its one-second deadline produced
  exit 2 and an aborted hub run carrying the timeout reason. Partial JUnit
  remained local. The device returned to shutdown without a holder.
  Test duration 32.21 s. A separate local Android 15 API 35 Pixel 5
  android-frame smoke passed in 4.04 s. These are test durations. Neither
  proves recovery after runner death, power loss or hub restart.

- E18 · Local 6be7c261, 2026-12-15. Repeated the E12 Swift filter with
  TETHER_TEST_FLEET_RUNTIME=com.apple.CoreSimulator.SimRuntime.iOS-26-3.
  18 tests passed. A private iPhone 17 was created, retired and its directory
  reopened. Simulated interrupted provisioning, a substituted marker, a
  replaced directory and a UUID absent from inventory blocked reuse. The
  marker requires manual inspection after interruption. E20 covers a process kill. No filesystem
  power-loss durability, automatic reaping or booted
  cross-user isolation proven.

- E19 · Local 37dbf8c6, 2026-12-15. Run
  `node --test --test-name-pattern='MCP queue' Scripts/test-flow-fleet.mjs`
  with rebuilt debug binaries. The older binary failed the two-token check
  before the account limit was included. Both loopback tests then passed.
  While held, five MCP clients using two credentials from the same account
  saw one full queue and four expirations. A later claim succeeded. A separate
  pair checked expiry, waiting through release, refusal of the old owner and
  final release. The Mac was simulated. Multiple independent accounts and
  network loss remain open.

- E20 · Local d91d5e09, 2026-12-15. The E18 filter passed 19 tests.
  An isolated test subprocess received SIGKILL with the marker set before
  simulator creation. A new worker refused the directory. After inspecting
  and clearing the marker, the test reopened it without a stale lock. Kill
  during native boot and teardown still needs proof. f89d018c adds initial
  host inventory counts, filtered backend diagnostics and comparison with
  the browser inventory for the hosted discovery failure. The local debug
  daemon built and the Node syntax check passed. [Hosted Core e8536c74](https://github.com/ldakhoa/tether/actions/runs/49551970339/job/152568354362) passed, including cancelling_kills_the_build.

- E21 · Local development checkout during the 0e9dcf4e integration, 2026-12-15.
  With the 7d65cec2 harness run `TETHER_TEST_SUITE_TIMEOUT=1 JOBS=4 bash
  Scripts/test-flow-live.sh android-suite`. An isolated Pixel 5 on Android 15
  API 35 passed in 31.86 s. The first cold job established native identity,
  delivered a Watch frame, refused a competing command, reported JUnit and
  retired Watch. The second job exceeded its one-second command timeout, exited
  2, preserved the partial file and reported aborted. Both returned to shutdown
  with no holder. The f89d018c discovery probe in `ios-frame` reported 46 local
  simulators, one matching target and a successful frame test in 3.06 s.
  These are individual test durations from local builds during integration.
  Repeat on the release SHA. Neither hosted discovery nor cross-user data
  isolation is established by these results.

- E22 · Integration at 2ce21b7f and 6c92bf90, 2026-12-15. Standalone
  session pairing stays separate from Fleet credentials. Browser app data
  resets still require fresh Mac approval on an exact virtual target. Hosts
  advertising both erase tools show a single device erase action. Simulator
  overlay and replay checks share native coordinate conversion and reject
  mid-check display changes. Verify landscape and rotation live under INPUT.
  Local Web Remote typecheck and 772 Node tests passed. From Core, cargo fmt
  and workspace Clippy with warnings denied passed. The locked workspace
  run recorded 2,156 passes, one ignored benchmark and one failure.
  The tether-mcp helper took 2.137 s to report server off against a 1.8 s
  limit. All five helper tests passed on three unchanged retries. Dedicated
  simulator directory reopening failed intermittently in local Swift tests.
  [Hosted simulator job](https://github.com/ldakhoa/tether/actions/runs/49508492226/job/152416757949)
  built successfully. Both runtime checks failed. See E25.

- E23 · Local 507bab11, 2026-12-15. On 6c92bf90 immediate reacquisition
  failed in two daemon runs and once in twelve additional runs. In a separate
  Swift probe using the same implementation with descriptor visibility changed,
  `dup` retained the lock after dropping the owner until the duplicate closed.
  Explicit unlock allowed immediate reacquisition while a live owner still
  excluded another worker. This reproduces one mechanism for the failure.
  The original failing test did not trace child file descriptors. Run
  `swift test --package-path Packages/TetherDaemon --filter
  'HubOptionsTests|theDaemonOffersEveryToolButThoseThatNeedTheApp|FleetSimulatorSlot'`.
  In each of 25 consecutive runs, 19 tests passed including process death
  with pending cleanup. One opt-in simulator test skipped each time. This does
  not establish recovery during native boot. Local TetherAgent with warnings
  treated as errors passed 248 tests and skipped 11 opt-in device tests.

- E24 · Local 258839e0 and ea84d58c, 2026-12-15. Swift Testing includes
  skips in the summary total. The daemon filter FleetAVDHomeTests,
  FleetSimulatorSlot and HubOptionsTests passed 23 with one live simulator
  skip. Five AVD tests exercised fresh names, abandoned homes, symlinks,
  altered paths, inode substitution, revoked privacy and sibling preservation.
  Storage tests alone cannot establish process ownership or guest isolation.
  The initial Mac app run failed on the old approval list. The revised
  `make test-app DEBUG=1 JOBS=4` passed 809, skipped two live checks.
  Four cases exercise Mac approval and denial for both browser reset and
  uninstall. Local `make test-web DEBUG=1 JOBS=4` passed 772 Remote,
  143 Fleet and 10 middleware tests with no skips.
  At 6c92bf90 hosted [Core and Linux](https://github.com/ldakhoa/tether/actions/runs/49508491982),
  [image](https://github.com/ldakhoa/tether/actions/runs/49508492010)
  and [dashboard](https://github.com/ldakhoa/tether/actions/runs/49508492054) passed.
  These jobs predate follow-up local changes.

- E25 · Hosted 6c92bf90, local 50c1b9ce and 99b3b608, 2026-12-15.
  Both hosted iOS steps reported zero simulators, one connected agent host
  and “Xcode is not installed”. That message meant no candidate passed the
  SimulatorKit location check. The hosted framework location remains unknown.
  Discovery and loading now use the same resolver. The workflow reports the
  selected Xcode and framework directories. Local XcodeLocatorTests passed
  two tests including three fixture layouts, app paths and symlinks. Node syntax
  and actionlint passed. Hosted frame and cold job remain open.
  For SAFE, local `swift test --package-path Packages/TetherRemote -j 4
  -Xswiftc -warnings-as-errors` passed 363 tests both before and after
  filtering temporary entries by name before allocating paths. With about
  185,000 entries, the startup cleanup test took 12.274 s before and 1.127 s
  after. One observation each on a shared Mac with varying load. No controlled
  performance conclusion or multi-host density measurement.

- E26 · Local 8a58e9a5, 11ea94c0 and 43b4a3fe, 2026-12-15. On an
  isolated Android 15 arm64 Google APIs image, DedicatedEmulatorLiveTests
  started the owned process, checked the native connection, refused a second
  start and denied stale access after stopping twice (17.67 s for the case).
  The daemon worker filter passed 25 tests with one iOS skip, including
  creating and retiring two distinct SDK AVDs without booting. CLI tests
  passed 351 unit and 193 integration cases. Clippy passed. This does not
  verify hub retirement, guest data isolation or hosted Android.
  [Hosted 720aea86](https://github.com/ldakhoa/tether/actions/runs/49514947200/job/152439044257)
  located SimulatorKit under Xcode 26.6 Developer/Library/PrivateFrameworks.
  Swift failed to resolve removefileat and its flags in FleetAVDHome.
  Both device steps skipped. 8abfc383 with explicit removefile.h
  passed local Clang syntax checks against macOS SDK 26.5 and the same
  daemon filter on Xcode 27.2 (25 passed, one iOS skip). Hosted build,
  framework loading and runtime checks remain open.

- E27 · Local 44dcb7ec and ff18b3f8, 2026-12-15. The CLI integration
  filter `cargo test -p tether-cli --test cli flow_fleet` passed 35 cases.
  Clippy passed for tether-cli and tether-fleet-client with warnings denied.
  Two stub workers forced to see the same refreshed list chose distinct
  sessions. One stalled refresh closed at the admission deadline. Tests
  cover zero wait, pins, changed revisions, duplicate IDs, excluded busy
  and hidden rows, and lost acknowledgement. Only parallel flows refresh,
  once per worker after explicit contention. No retry after a grant.
  Cross-host fairness and real load transitions remain open.
  With the pre-8abfc383 daemon on Xcode 27.2, the opt-in
  `TETHER_TEST_FLEET_WORKER=1 bash Scripts/test-flow-live.sh android-suite`
  ran one cold Pixel 5 Android 15 suite in 28.03 s on a loopback hub. It
  verified native serial and AVD identity, Watch frame, runner contention,
  JUnit, Watch end, clean daemon exit, private directory removal and empty
  inventory. This single job did not test isolation between jobs.

- E28 · Local d856efef, 2026-12-15. A test on f058eca0 reproduced a
  provisional hub reservation after a member hold arrived for the same
  device revision. This did not demonstrate simultaneous control on the Mac.
  The hub now checks the latest session, start queue and device state under
  the host lock at reservation and again before requesting a circuit.
  The test injects member, local and agent holders between those checks and
  confirms no request reaches the Mac channel. It also covers queued starts,
  boot, shutdown, unavailable and unknown states. Explicit pre-dispatch Busy
  permits reselection. Ambiguous circuit failures still close without retry.
  Local `cargo test -p tether-hub` passed 151 with one ignored benchmark.
  Clippy passed with warnings denied. A browser claim that has not yet
  reached the hub still depends on Mac arbitration. There is no joint
  browser and agent lease protocol yet.

- E29 · Local 64093f60 and 2dfb9ff9, 2026-12-15. Repeating the E27
  Android command with the rebuilt daemon and d856efef hub passed two
  cold Pixel 5 API 35 jobs in 39.74 s with two tokens, then 39.81 s with
  separate Admin and invited QA accounts. Same Mac, loopback hub, host
  identity and state directory. Each job proved native identity, Watch,
  contention, JUnit and retirement. Distinct device names and session IDs.
  The second job found the debug package absent before install, no private
  file marker after install, no RUN_IN_BACKGROUND ignore override and
  airplane mode disabled. The first job confirmed all three changes before
  release. The debug APK requests no camera permission and attempts to
  persist a camera override failed. Runtime permission reset remains open.
  No login, keystore, clipboard, crash recovery or iOS isolation claim.
  The self-hosted workflow now includes this check and passed actionlint.
  No hosted Android execution. Local `make test-flow-fleet DEBUG=1 JOBS=4`
  passed 12 with two video skips due to the disk reserve. Both skipped demo
  cases passed separately on a temporary 2 GiB APFS volume with the same
  binaries and unchanged reserve policy. The volume was detached and removed.

- E30 · Hosted 0abd762e, 2026-12-15. [iOS job](https://github.com/ldakhoa/tether/actions/runs/49517570580/job/152448169412)
  on macOS 26 with Xcode 26.6 and iOS 26.5 passed the strict build,
  authenticated Watch frame (73.65 s) and cold native suite with Watch
  and JUnit (80.70 s). Each ran once with zero skips. Both found one match
  among 61 simulators. [Core and Linux](https://github.com/ldakhoa/tether/actions/runs/49517570390),
  [dashboard](https://github.com/ldakhoa/tether/actions/runs/49517570394)
  and [image](https://github.com/ldakhoa/tether/actions/runs/49517570445) passed.
  This closes P0-02 at that SHA. It predates the admission changes.
  Local 96a799ab with d856efef binaries passed iOS 26.3 frame (6.66 s)
  and cold suite (20.18 s) plus the regular Android 15 suite (19.45 s).
  These are case durations, not streaming or allocation latency.
  Local 137a0529, 6738c2b5 and d367395c introduce opt-in pre-claim
  expiry. TetherRemote passed 365 tests with no skips, including late
  timer versus first grant, refused claims, shared hosts and renewal.
  The daemon filter passed 26 with one private iOS skip. CLI passed 351
  unit and 196 integration tests and Clippy. Active lease expiry, orphan
  recovery and automated replenishment require separate proof.

- E31 · Local 15a46944 and 8f816991, 2026-12-15. The E27 Android
  command with d367395c binaries now checks three private workers. With
  `--fleet-worker-idle 10s` the first appeared at 1.49 s and retired
  unclaimed by 14.05 s from test start. Both subsequent jobs held their
  devices past the initial idle window and completed the E29 checks.
  52.75 s for one complete test on a shared Mac. Each daemon reported
  retirement, exited zero, removed its private directory and left empty
  hub inventory. This does not test active owner death or a host crash.
  Merged main 3afb265b into fleet. The Toolbar resolution keeps narrow
  wrapping and adopts main's CSS for padding and overflow. Local web
  build and 774 Remote, 143 Fleet dashboard and 10 middleware tests passed with no skips.

- E32 · Local 600d630e, f5c7a3c7 and ada5fdd9, 2026-12-15. Host
  policy crosses Swift FFI, connector and hub. CLI and MCP selection
  require a revision for `agents_only` and `single_use`. The hub withholds
  disposable revisions on inconsistent inventory. Across tether-hub,
  tether-hub-link, tether-fleet-client, tether-ffi and tether-cli, 893
  Rust tests passed, one history benchmark ignored, Clippy clean.
  Scripts/test-flow-fleet.mjs passed 12 demo cases including shared
  and automation-only hosts. Two disk-gated video cases passed separately
  on a temporary APFS volume. E31 Android command passed with explicit
  single_use selection, 54.20 s total for three workers, 13.19 s to first
  unclaimed retirement. Filters alone do not restrict credentials or
  attest the host. Unfiltered jobs can still select these workers.

- E33 · Hosted 4ea957ca, 2026-12-15. GitHub runs 49524266972
  (Core and Linux), 49524266827 (dashboard), 49524266937 (image)
  and [49524266243](https://github.com/ldakhoa/tether/actions/runs/49524266243)
  passed. iOS 26.5 simulator Watch test 21.06 s and cold external
  suite 97.57 s with zero skips. These are test durations. Optional
  CoreDevice preview failed to link and fell back to devicectl. No
  hosted Android or physical-device evidence. Local 294e9dc9
  `make test-app DEBUG=1 JOBS=4` succeeded after FFI changes,
  809 passed, two live emulator/fold tests skipped.

- E34 · Local 4b09927e and a027e594, 2026-12-15. Optional
  device-pools.json restricts device-control targets to specific
  Mac and device token IDs and an exact host mode. Set
  TETHER_HUB_REQUIRE_DEVICE_POOLS to fail startup on missing policy.
  `cargo test --locked -p tether-hub` passed 153 with one ignored
  history benchmark. Clippy passed with warnings denied. Loopback
  tested two tokens for one user, known session routes including
  queue and screenshot, hub restart and wrong host mode. File tests
  cover malformed, oversized and empty policies. Dashboard build and
  143 tests passed. Token ID disclosure UI awaits browser verification.
  No host attestation, live policy reload or changes to browser, Watch,
  library or local access. Verify real CI credential rotation and restore.

- E35 · Local f8c04977, 2026-12-15. A deterministic three-account
  contention test failed on f843fc3d when the first account took
  consecutive grants. It now observes P Q R P Q from queued P P Q Q R
  after cancellation and expiry checks. Per-account FIFO replaces E13's
  strict global FIFO for one device. The hub suite passed 153 with one
  ignored benchmark and Clippy clean. This covers pinned agent waiters,
  leaving multi-host matching, browser admission and long-load trials open.

- E36 · Local cc9859ba and e74f7190, 2026-12-15. In Packages/TetherDaemon,
  `swift test -j 4 -Xswiftc -warnings-as-errors --filter Fleet` passed
  15, skipping two opt-in live tests. A fake preference change prevents
  disposable iOS boot and session open while allowing shutdown and deletion.
  No Mac clipboard settings changed. Active sessions remain exposed to later
  preference changes. Both disposable providers now check the state volume
  and memory pressure before creation and boot. Synthetic boundary cases
  cover 4 GiB, one byte below, unknown and critical pressure. The floor is
  provisional. Measure actual usage, concurrent provisioning, real low
  storage, recovery and per-host coordination before release.

- E37 · Local 00320aed harness with E32 binaries, Android 15 API 35,
  2026-12-15. The E31 command passed in 52.96 s after correcting the
  initial assumption that a never-granted permission always has a row.
  The test signs one no-code APK, confirms the CAMERA declaration, user
  and runtime permission section, requires an explicit positive grant
  after pm grant and checks that no grant survives in the next worker.
  Both AVDs were removed. This measures package permission state only.
  No camera capture, hosted Android or live iOS permission result.
  Hosted f843fc3d Core and Linux 49527841232, image 49527841067
  and dashboard 49527841002 passed. iOS 49527841079 cancelled while queued.

- E38 · Local 47ac969c, 5cb00910 and 9c37e29b, 2026-12-15.
  With both E12 and E26 runtime/image variables enabled the E36
  daemon filter passed 17 with zero skips. On 47ac969c a real Android
  retirement failed with SIGTRAP. The crash report identified an ADB
  open continuation resumed twice during orientation polling. A failed
  socket write and concurrent stream close now use one atomic stream
  removal. TetherAndroid Swift tests passed 221, skipped 10 live cases.
  Injected reader-first and writer-first failures, open/write and
  overlapping sends exercise the race. Rebuilt both CLIs and daemon.
  Two E37 Android runs passed in 58.45 and 54.15 s. Six workers exited
  normally, including two idle retirements. These timings include test
  setup and cleanup. Stress and abrupt process failure remain open.

- E39 · Local 30a17af7, 2026-12-15. E37 Android command passed
  in 52.13 s with a loopback hub restart between jobs and mandatory
  device-pools.json. Old Admin device token still authenticated, saw
  an empty list and received 404 for the replacement device and its
  screenshot. Newly permitted QA completed the run and cleanup.
  This was a planned restart after retirement, with no live lease.
- E40 · Local bb38756c, 2026-12-15. See [raw samples and
  conditions](WATCH-MEASUREMENTS.md). Ten authenticated Watch
  connections each on iOS 26.3 and Android 15. Median repeat claim
  time 4.96 and 2.77 ms respectively. First Watch PNG after initial
  grant 2126.10 and 576.07 ms. Repeat median 249.46 and 220.86 ms.
  One shared Mac, no browser or network impairment. Measure actual
  input-to-picture and concurrent load separately. Twelve demo cases
  passed, two disk-gated video cases passed on a separate APFS volume.

- E41 · Hosted 47ac969c, 2026-12-15. Core and Linux 49530399347,
  dashboard 49530399254, image 49530399270 and iOS 49530399373
  passed. On iOS 26.5 the Watch test took 20.65 s and the cold
  external suite took 171.55 s with no skips. CoreDevice preview
  again fell back to devicectl. This predates the E38 ADB fix,
  E39 grant rotation harness and E40 instrumentation.

- E42 · Local 85500f13 and a7f92999, 2026-12-15. MCP can opt into
  a primary and up to three revision-bound alternatives. Per-account
  tickets compete until one hub reservation wins. The caller validates
  the returned session and revision. No retries after Mac dispatch.
  E32 five-package tests passed 896, one ignored benchmark, Clippy clean.
  Thirteen demo tests passed including two daemon processes on one Mac
  where the second target became free first and the first remained usable.
  Two video cases passed separately on a temporary APFS volume. Hub
  tests cover cancellation, ordering, stale choices and duplicate IDs.
  No separate physical hosts, automatic flow queue or browser ticket proof.

- E43 · Hosted 2364415d, 2026-12-15. Core and Linux 49533347930,
  dashboard 49533347927, image 49533347995 and iOS 49533347934
  passed. The hosted iOS Watch harness reported one sample of 144.82 ms
  request to grant and 2677.16 ms grant to first 589 × 1280 PNG.
  The cold external suite took 90.57 s. No iOS skips. CoreDevice
  preview fallback as in E41. This precedes the E42 queue changes.

- E44 · Local 12d371a4 and ddb80e24, 2026-12-15. Parallel flow
  workers can opt into 1–300 s queues within their admission budget.
  Each ranks up to four disjoint authorized targets. The hub checks
  boot state again before circuit dispatch. E32 package suite passed
  896 with one ignored history benchmark and Clippy clean. Fifteen
  demo tests passed including model matching, all candidates occupied,
  timeout, SIGINT, refusal of pins and invalid budgets, second Mac
  released first, and cold boot and cleanup. Two disk-gated video tests
  passed on a temporary APFS volume. A static group cannot follow a new
  worker or borrow an idle candidate from another group. Mac refusal
  after dispatch remains terminal. Test multiple physical hosts, queue
  saturation, boot races, policy rotation and lost acknowledgements.

- E45 · Local 69821f9b, 2026-12-15. Integrated main a7c20280.
  SilentClientTests reproduced a late stream after ending a session during
  backend open. DeviceSessions now captures the hold grant at admission.
  HostClientSession checks it before opening and after suspension before
  publishing the stream. The gated loopback test passed. Earlier parallel
  runs exposed timing failures in frame statistics, initial 3D render and
  slider ordering. Tests now synchronize the clock before measuring, ACK
  the actual initial sequence and submit slider changes in order. Final
  TetherRemote Swift run passed 370 tests with warnings treated as errors.
  make test-web passed 793 Remote, 143 dashboard and 10 middleware tests.
  Rebuilt standalone and Fleet CLIs. Local test-flow-live.sh ios-frame
  and android-frame each passed once. Request to grant and grant to Watch
  PNG took 6.05 and 1900.02 ms on iOS, 7.19 and 628.28 ms on Android.
  No rendered browser latency or hosted device claim. Check queued input
  and screenshots across ownership changes separately.

- E46 · Local bd905db1, 2026-12-15. Reproduced stale rotation, text
  and successful screenshot across two successive holds by the same
  browser at b04341ae. DeviceSessions.admit returns the original grant.
  HostInputQueue preserves it across dispatch and coalesces moves only
  within one grant. HostClientSession checks it around slow device open
  and before returning screenshots. All 372 TetherRemote tests passed
  with warnings as errors, including the delayed open, fresh screenshot
  and cross-grant drag tests. Fake backend and loopback only. Already
  dispatched device effects cannot be undone. Check live ownership
  turnover, in-flight tools and atomic admission across the Mac and hub.

- E47 · Local b72594ea and 0917610b, 2026-12-15. The dashboard previously
  offered manual tests on idle automation hosts even though the daemon
  refuses pairing. Dedicated advertisements now disable manual entry.
  The hub rejects Web Remote, pairing and browser circuits even for admins,
  checks the pairing generation after waiting and refuses inconsistent
  automation claims. Hub tests passed 156 with one ignored benchmark,
  Clippy clean. make test-fleet-web passed 144 including live picker
  changes. Chrome with synthetic shared and dedicated inventory at 1440,
  390 and 320 px showed the capacity label, disabled both dedicated Open
  controls and enabled both shared controls with no page overflow.
  No physical mobile test. Host reporting remains trusted. Pool policy
  still scopes agent credentials independently of browser and Watch roles.

- E48 · Local 62f42955, 2026-12-15. Before the change a two-host
  queue selected the first Mac even after a new CPU report exceeded
  its configured limit. The hub now applies the same memory and CPU
  checks as the Mac before granting and opening a circuit. A second
  eligible Mac wins, a pin waits, and recovery or report expiry wakes
  waiters. A cold boot suspends only the CPU threshold. No new retry
  on uncertain dispatch. Hub suite passed 157 with one ignored benchmark,
  formatting and Clippy clean. Loopback tests with synthetic load saw
  HTTP conflict and retryable Load with zero Mac claims. Run multi-Mac
  saturation tests and measure CPU, RAM and disk during replenishment.

- E49 · Hosted 67307c55, 2026-12-15. [iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49539654870/job/152525124604)
  passed both frame and cold suite with zero skipped. One 589×1280 Watch
  sample took 130.86 ms from request to grant and 1700.92 ms from grant to
  PNG. CoreDevice preview unavailable, devicectl fallback. Core and Linux
  (49539654803), dashboard (49539654726) and Docker (49539654740) passed.
  This SHA predates E47–48. No hosted Android or rendered latency result.
- E50 · Local d2e83df2 and 84f59dbb, 2026-12-15. Unattended browser
  discovery advertised clear_app_data despite denial. Now both that tool
  and uninstall_app are absent and direct calls refused. Daemon suite
  passed 100 with four skipped. CLI passed 351 and Clippy. A DEBUG Android
  15 run with TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_FLEET_WARM=1 and
  Scripts/test-flow-live.sh android-suite booted three fresh private AVDs
  in 15943, 13651 and 15012 ms before advertisement. Idle retirement,
  seed job, credential rotation, next job, Watch and cleanup passed.
  This run preceded the attendance fix. iOS warmup covered with fakes only.
  Host pasteboard sync enabled, left unchanged. No pool density claim.

- E51 · Local 82022799 and 941b556b, 2026-12-15. A spent worker can
  have zero holds and no pending shutdown while flushing the last reply.
  HubLink now omits these devices from the next report. SessionCleanupTests
  cover the inventory after expiry, after release without boot and on
  a shared host. All 372 Remote tests passed. No measured propagation time.
  On the 7db8a14c build, cold Android 15 passed. The warm case passed
  inside Node but the shell still required a cold JUnit name. After fixing
  the exact-name gate the whole warm command passed with zero skips.
  Local boot checks took 15893, 14423 and 14995 ms. These two runs predate
  the withdrawal change.

- E52 · Local 1f49159d, 324327f2 and c1c99c79, 2026-12-15. DEBUG on
  Android 15 arm64 with TETHER_TEST_FLEET_WORKER=1 TETHER_TEST_FLEET_WARM=1
  TETHER_TEST_FLEET_REPLENISH=1 JOBS=4 bash Scripts/test-flow-live.sh android-suite
  passed the exact JUnit gate. One idle AVD retired without replacement.
  A second daemon served two jobs, each on a new AVD and session ID.
  Verified event order through deletion before replacement, native identity,
  app data, camera permission, background policy, airplane mode, contention,
  Watch and final exit with no private AVD home. Boot checks in order took
  18157, 14954 and 14440 ms. Both jobs used the same principal. CLI 351 unit
  and 197 integration tests, Clippy, Remote 372 and daemon 100 passed
  (four daemon skips). Opt-in device workflow extended, no hosted Android
  result. This is one sequential slot, bounded to 1–16 devices per invocation.
  No evidence yet for iOS turnover, multiple simultaneous hosts, interrupted
  replacement or operator recovery. Keep credentials in one trust domain.

- E53 · Local 7fb54182, 2026-12-15. Repeated E52 with SIGTERM during an
  active MCP hold. Confirmed retirement, no private directory, zero exit,
  no replacement, then two more jobs in a new daemon. In a separate
  Android 15 image test an unexpected file in a stopped private AVD home
  blocked retirement, visibility, boot and replacement. The fixture owner
  removed that file and retried cleanup. Daemon tests with
  TETHER_TEST_FLEET_IMAGE=system-images/android-35/google_apis/arm64-v8a/
  passed 102 with three skipped. No abrupt power-loss or SIGKILL proof.
- E54 · Local 5abb5170, 2026-12-15. With eight principals and four
  pending tickets each for A, wait_agent incorrectly refused idle B as
  Busy. Hub now checks immediate eligibility under the same lock before
  charging a waiting slot. Regression verifies no extra waiter can join,
  jump ahead of A or take an occupied B, and cancellation frees capacity.
  Hub tests passed 157 with one ignored benchmark. Clippy passed. Synthetic
  contention only, sustained fairness and real multi-Mac load still open.

- E55 · Hosted 7db8a14c, 2026-12-15. [iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49543200029/job/152537538922)
  passed frame and cold suite with zero skips. One 589×1280 sample took
  178.34 ms from request to grant and 3059.72 ms from grant to Watch PNG.
  Core and Linux (49543199991), dashboard (49543200169) and image
  (49543200028) passed. This excludes subsequent replenishment and queue
  work. Local 83db6034 corrected an outdated pairing expectation after
  observing the hub return 403 before reaching the Mac. Dedicated demo
  pairing denial and Fleet flow passed together.

- E56 · Local 2f43c769 and bf217ca7, 2026-12-15. Queued parallel flows
  previously exited immediately between workers. Discovery now polls at
  one-second intervals within the queue budget until a match appears.
  Before a ticket exists there is no FIFO position. Wire waits round
  remaining time up to whole seconds, bounded by the original admission
  deadline. No rediscovery after submission. Fleet CLI and client passed
  137 Rust tests and Clippy. All 18 demo loopback tests passed on a
  temporary 2 GiB APFS volume, including timeout, Ctrl-C, immediate mode,
  restart and video. The regular volume skipped two video cases due to
  its reserve and initially failed the pairing expectation fixed in E55.
  Repeated E53 with a three-device limit. Two native jobs completed, the
  third YAML flow started with no advertised device and ran successfully
  on the replacement Android 15 AVD. Verified final retirement and zero
  skipped live tests. No hosted Android or cross-host result.
- E57 · Local bec667fc, 2026-12-15. A synthetic Mac with all 32 pending
  circuit slots occupied won over an idle compatible Mac before the fix.
  Now a flexible request selects the second Mac and a pinned ticket wakes
  on release on the first. No dispatch during selection. Hub suite passed
  159 with one ignored benchmark, Clippy passed. Circuit capacity can still
  change between selection and dispatch. Exercise this with real hosts.

- E58 · Local b6e01a29 and b0519bdd, 2026-12-15. Injected CPU pressure
  after reservation on Mac A. An unexpired flexible request opened on B.
  Dropping B’s reply never dispatched to C. Pins and expired alternatives
  stayed on A. Separately exercised 1,024 grants with 32 waiting requests
  continuously refilled across eight principals. Verified rotation and
  per-account FIFO, then dropped all waiters and reclaimed immediately.
  Synthetic hosts, deterministic task polling, no network latency or memory
  profile. Hub passed 161 tests with one ignored benchmark and Clippy.
  Rebuilt standalone hub passed all 18 loopback scenarios on temporary
  APFS. Repeat under multiple real Macs and long-running load.

- E59 · [Hosted Core on c8c3b1c4](https://github.com/ldakhoa/tether/actions/runs/49546717212/job/152549811686)
  failed in cancelling_kills_the_build. The test could cancel after seeing
  the PID file before receiving the first compile event. 12680acc waits
  for both signals before exercising cancellation and checking child death.
  Local tether-core build tests and Clippy passed, including 50 extra runs
  of this case. Real build fixture opt-in off. [Hosted Core e8536c74](https://github.com/ldakhoa/tether/actions/runs/49551970339/job/152568354362) passed, including cancelling_kills_the_build.

- E60 · Local 0e0c3e74, 2026-12-15. Fleet CLI and client passed 138 tests
  and Clippy. Ran tether-fleet doctor hub --hub against a loopback HTTP
  hub (exit 0) and a temporary untrusted HTTPS endpoint (TLS failure,
  exit 1). The probe sends no credentials, refuses redirects and requires
  the Fleet marker and exact health body. Test trusted TLS with the Rust
  platform verifier on a deployed origin before signing off SET.

- E61 · Local 0e1de6c9, 2026-12-15. Ran the two optional commands in
  [Watch measurements](WATCH-MEASUREMENTS.md) with Caddy 2.10.0 and Node
  26.8.1. QA invite, sign-in, cookie flags, token, inventory, missing
  member (401), foreign origin (403), Watch PNG and release passed on
  Android 15 and iOS 26.3. Single observations in ms (grant, then PNG)
  were 7.93 and 480.39 at 591×1280 on Android and 5.38 and 1560.69 at
  589×1280 on iOS. Direct loopback MCP and host, WSS viewer behind
  loopback TLS. No real browser, WAN, remote input or hosted coverage.
  All 18 default demo cases passed on a temporary APFS volume.

- E62 · Local d4bd26a4, 2026-12-15. Ran TetherDaemon with compiler
  warnings as errors and TETHER_TEST_FLEET_RUNTIME set to
  com.apple.CoreSimulator.SimRuntime.iOS-26-3. 103 passed, four skipped
  (physical browser, Android slots and Android network). Created and
  deleted a real stopped private simulator. Fakes injected stale inventory,
  a missing reply after deletion and leftover UUID files. Only confirmed
  deletion plus empty inventory and clear filesystem released quarantine.
  A repeated retirement did not replay deletion. This addresses a risk
  found by inspection. No real lost acknowledgement or booted clean iOS
  session was exercised. Recovery after process loss still needs review.

- E63 · Hosted c8c3b1c4. [macOS 26](https://github.com/ldakhoa/tether/actions/runs/49546717140/job/152549811716)
  passed build, iOS 26.5 Watch frame and cold external suite, both with
  zero skips. One direct WS observation at 589×1280 took 168.14 ms to
  grant and 2408.64 ms from grant to PNG. Dashboard, image and Linux
  passed. Core failed as recorded in E59. No hosted Android result.

- E64 · Local 27a3ca9d, f62544d5, 7c224cb5. Hub 163 passed (one
  ignored benchmark), Fleet CLI and client 139 passed, Clippy clean,
  tether-cli flow_record 19 passed. The new schema preserves legacy
  runs. SQLite restart, exact deadline, token isolation, dropped Watch
  subscriptions and HTTP 503 recovery tested. Ran
  `TETHER_TEST_RUN_EXPIRY=1 node --test --test-name-pattern="a killed runner" Scripts/test-flow-fleet.mjs`
  after a debug build. Killed the actual CLI at 35 s with a demo Mac.
  Device released and shut down, report still active at 195 s, then
  aborted by hub with environment failure and unknown cleanup. Test
  duration 220.2 s. This preceded the Watch reconciliation addition.
  All 18 default loopback scenarios passed with that addition. Repeat
  with real devices, hub restart mid-boot and network partitions.
  Report expiry does not terminate a hung process or release its lease.

- E65 · Local Android 15, 90ea23fc and 9d473e66. The first Swift
  clipboard case passed but the harness failed while its script was
  being edited. A clean rerun via `make test-android-clipboard DEBUG=1 JOBS=4`
  passed including JUnit validation. Verified an initially empty clipboard,
  gRPC marker round trip and empty clipboard on a distinct replacement
  in the same state directory. No window or host clipboard inspection.
  Ran `bash Scripts/test-flow-live.sh android-suite` with
  TETHER_TEST_FLEET_WORKER=1 both alone and with TETHER_TEST_FLEET_WARM=1
  and TETHER_TEST_FLEET_REPLENISH=1. Both passed. Seeded a loopback
  proxy in Android global settings. The next private AVD had no configured
  proxy, including after the Admin to QA rotation and hub policy reload.
  This checks configuration, not network traffic. No hosted Android run.

- E66 · Local b8966d14. SIGTERM one second after Android provisioning
  previously produced exit 1 after the warm-up. With cancellation the
  Android 15 replenishment test reached confirmed retirement 5.4 s after
  harness start, with no warmed, started or replenishing event from that
  daemon. Verified exit 0, removed private home and empty inventory.
  The same test completed idle retirement, termination during a claim,
  two native jobs and one queued flow. TetherDaemon with the private
  iOS 26.3 creation test passed 106, skipped five. Unit tests cover
  pre-cancel, swallowed cancellation and provider failure. Missing live
  SIGTERM during iOS warm-up and a noncooperative provider timeout.

- E67 · Local d181a99c. Two deterministic session listener tests failed
  before the fix. Disconnect during agent takeover restored the departed
  connection, which could then claim a sibling. Batch revocation could
  end a successor’s hold on another device while notifying the old owner.
  DeviceSessions now completes ownership changes before callbacks, checks
  the exact grant after takeover and refuses unknown connections. All 374
  TetherRemote tests passed with warnings as errors. Actor tests used
  controlled callbacks. No claim of cross-Mac browser race coverage.

- E68 · Hosted e8536c74. [Core and Linux](https://github.com/ldakhoa/tether/actions/runs/49551970339),
  [dashboard](https://github.com/ldakhoa/tether/actions/runs/49551970221),
  [Docker](https://github.com/ldakhoa/tether/actions/runs/49551970236) and
  [iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49551970283)
  passed. Frame and cold suite each ran with zero skips. One direct WS
  sample was 150.15 ms to grant, 1627.90 ms to a 589×1280 PNG. No hosted
  coverage for E64–67 or E69 on this SHA.

- E69 · Local 6e3d271a. Reproduced a removed member reclaiming through an
  idle connection and retaining observer access at the Mac session actor.
  The regression checks now reject both, preserve unrelated viewers and
  allow a fresh connection after readmission. WebSocket loopback against a
  gated fake backend refused a pending and subsequent screenshot without
  releasing the agent. Full Remote passed 376 after adding timeout
  diagnostics. Earlier runs had five, three and one intermittent timeout
  issues respectively across different existing tests, including a serial
  run. A serial subset passed 75. With typed diagnostics (3ed4ef6c),
  five consecutive local runs each passed 41 loopback tests. Root cause open. Verify roster delivery
  and browser revocation under real multi-Mac disconnects.

- E70 · Local AUTH and L1. A scripted hub with a delayed host callback
  reproduced pairing before either of two roster changes had applied.
  1a3317e6 applies them in order before later messages and disconnects on
  timeout. 9dae3097 refreshes queued lists at send time so an old snapshot
  cannot restore a removed administrator. A Mac actor test reproduced a
  takeover with stale authority. 4ab818c8 requires a current administrator
  for transfer and ending another member’s hold. Passed 68 session tests,
  67 hub-link tests, 164 hub tests (one additional benchmark ignored) and
  Clippy on both Rust crates. Test an actual reconnect with delayed FFI
  callbacks, a suspended Mac and concurrent demotion. No unified browser
  lease at the hub yet.
- E71 · Local 6378d7c3. Rebuilt both standalone debug CLIs and repeated
  E66 on an Android 15 Pixel 5 emulator in 122 s. No hosted Android result.
  Full Remote runs had six issues then one, including WebSocket timeouts
  before pairing and a listener address conflict. An instrumented run
  after 4ab818c8 passed 377. Intermittent failures remain open.

- E72 · Local L1 and L2, b3979c27. Before the fix, a changed model with
  the same ID left the original lease live. Immediate and queued leases
  now use per-device cancellation tied to the Mac connection. The unit
  regression covers a changed model, removal, unaffected sibling, boot
  state, delayed drop and replacement. A loopback WebSocket with a fake
  Mac closed and released its hold on a model change without a new call.
  The same credential could connect again. Passed 165 hub tests, one
  ignored benchmark, Clippy and a separate repeat of the socket test.
  No proof for replacement with identical metadata and no inventory gap.
  Cancellation cannot undo a dispatched operation. E71 also passed 377
  Remote tests without instrumentation at 013ce2f9. Root cause still open.

- E73 · Local L1, AUTH and P1-04. Debug binaries built from b3979c27
  with 7f436f8e harness. Two accounts behind loopback Caddy on one Mac.
  During a QA agent lease an admin device token received HTTP 409 for
  screenshot. After disconnect the identical request returned HTTP 200,
  PNG signature and content type. The inspection released its reservation.
  One Watch sample each, request to grant and grant to first PNG in ms.
  Android 15 Pixel 5 (591×1280) 5.43 and 797.48. iOS 26.3 (589×1280)
  9.12 and 1717.56 following a memory pressure wait. See
  [reproduction](WATCH-MEASUREMENTS.md#optional-local-reverse-proxy-check).
  Direct local MCP and host, HTTPS inspections, WSS Watch. No browser
  control, cross-machine or hosted result here.
- E74 · Local L4, 525f4373. Code review found a gap between the final
  admission checks and enqueue. Both now use one host lock. A full control
  channel leaves no pending slot or circuit. Passed 166 hub tests and
  Clippy, one benchmark ignored. No live saturation measurement.

- E75 · Local L3 and L4, 1b8d8fdc. A two-host regression reproduced an
  automatic request stopping when its first reservation lost the device
  before opening a circuit. The hub now selects a compatible authorized
  alternative from the same list within budget. Pins never move. An
  expired queue and a missing reply after dispatch have distinct outcomes.
  Passed 167 hub tests and Clippy, one benchmark ignored, including no
  dispatch on expiry and no third Mac after the second lost its reply.
  Simulated host channels only. Verify actual simultaneous Mac failures.

- E76 · Hosted PR checks on 6378d7c3, before E70 and E72–75.
  [Core and Linux](https://github.com/ldakhoa/tether/actions/runs/49556822331),
  [image](https://github.com/ldakhoa/tether/actions/runs/49556822353),
  [dashboard](https://github.com/ldakhoa/tether/actions/runs/49556822304)
  and [iOS](https://github.com/ldakhoa/tether/actions/runs/49556822507)
  passed. iOS 26.5 Watch and cold suite each passed without skips.
  One loopback sample recorded 96.90 ms to grant and 1546.52 ms to a
  589×1280 PNG. No hosted Android result.

- E77 · Local L1 and L6. With b3979c27 a fake Mac withdrawing inventory
  before acknowledging release caused a WebSocket reset. Android 15 also
  exited 2 at suite completion after a successful Watch frame and contention
  check. The earlier harness did not identify the cause of that exit.
  7079bf8f preserves only the terminal release exchange on inventory loss
  and keeps the slot exclusive. Mac replacement still cancels the lease.
  Passed 168 hub tests, one ignored benchmark and Clippy. Seven device
  integrations passed again with delayed inspection and agent release.
  Debug standalone builds passed. a9c6b10b distinguishes release errors
  without emitting driver output.
- E78 · Local L5 and L6 with 7079bf8f binaries. Android 15 private warm
  replenishment passed in 129.30 s without skips. Two native jobs and one
  queued flow retired three distinct workers. Boot times for the first
  two jobs were 14,437 and 14,331 ms. The run also checked pre-admission
  termination, idle expiry and termination during an active agent lease.
  This does not establish the cause of the earlier Android exit or verify
  hosted Android, multi-Mac behavior or warm iOS.

- E79 · Local L6 and L7. Paused-clock tests reproduced duplicate provider
  release on circuit abort and lost confirmation when renewal interrupted
  cleanup. 2f14626f dispatches one release independently of the circuit and
  stops renewal before waiting up to five seconds for acknowledgement.
  Interrupted preparation previously held the connector for ten seconds.
  28500cdf exits on circuit closure. A real loopback client abandoning a
  fake Mac still exceeded three seconds until 4073a1c9 propagated its
  disconnect while awaiting Ready. Passed 71 connector tests, 168 hub
  tests (one benchmark ignored) and Clippy. A process exit can still
  interrupt cleanup. A hung provider can outlive the acknowledgement wait.
- E80 · Local L7, 6489ea99. An independent in-memory HostActions and
  DeviceAgent implementation advertises automation-only capacity, reserves
  and prepares, rejects a second owner and an unsupported operation, renews,
  cancels work spawned outside the request and disposes once. Synthetic
  credential absent from inventory and expected responses. Passed 72
  connector tests and Clippy. No external provider, crash recovery or
  end-to-end log and report redaction proof.

- E81 · Local L1, 2ef73616. A synthetic member takeover left a
  dispatched agent slot active before the fix. The hub now permits one
  dispatch per reservation and stops forwarding when the Mac reports a
  human owner, or when an observed agent session disappears or changes
  ID. Passed 169 hub tests, one ignored benchmark and Clippy. Expanded
  focused test passed for early takeover and duplicate open. Legacy Macs
  without session IDs cannot distinguish two successive agent holders by
  ID. Mac reports can lag local grants. Hub browser admission remains open.
- E82 · Local L1, L4 and L6, 4240f969 with 2ef73616 debug binaries.
  Two demo daemons, three MCP clients, one hub. Terminating and restarting
  the first daemon preserved a neighbor’s active session. The stale
  revision was refused, the old agent failed to read and the new agent
  retained access. Both devices returned to free. Passed two focused
  tests and all 19 CLI integrations without skips on an isolated APFS
  volume. No physical second Mac or external network.

- E83 · Local 2ef73616 binaries. Repeated E78 with the Mac hold and
  connector changes. Android 15 replenishment passed in 116.55 seconds,
  two native jobs and one queued flow on three retired workers. E73 on
  iOS 26.3 passed again including the admin screenshot refusal and release.
  One loopback MCP and Caddy WSS sample measured 13.85 ms to grant and
  3108.70 ms to a 589×1280 PNG. No hosted or cross-machine inference.
- E84 · Hosted 21ff63e5.
  [Core and Linux](https://github.com/ldakhoa/tether/actions/runs/49561902005),
  [image](https://github.com/ldakhoa/tether/actions/runs/49561902065) and
  [dashboard](https://github.com/ldakhoa/tether/actions/runs/49561901953)
  passed. [iOS](https://github.com/ldakhoa/tether/actions/runs/49561901938/job/152603600688)
  failed to acquire a hosted macOS ARM64 runner after 15 minutes. Zero
  steps ran. No iOS result for this SHA. This predates E79–83.

- E85 · Local L1, e5583469. Reproduced stale member access in a Swift
  actor test on 4a07442e. After simulated link loss a browser could take
  another device and a late connection could end the original hold.
  Member grants now check the connection that supplied the roster.
  A replacement roster detaches old tabs even for an unchanged member.
  Exact resume from a fresh tab, spectator frame suppression, local access
  and continuing agent ownership passed. Ran `swift test --package-path
  Packages/TetherRemote -j 4 -Xswiftc -warnings-as-errors` with 379 passes,
  no skips. Fake connection state, no live browser disconnect. Legacy
  links without a roster and coalesced status notifications need separate proof.
- E86 · Local L1, 48f067d2. `cargo test --locked -p tether-hub` in Core
  passed 171 tests, one ignored benchmark. Clippy with all targets and
  warnings denied passed. Hand-driven loopback control WebSocket tested
  negotiation, exact member hold and empty replacement. Unit tests cover
  rejected duplicate devices, waiting sessions, removed identities and
  hosts, stale generation, sibling availability and no agent dispatch
  after a member claim. Hub side only. Connector support and bounded waiting follow in E87.
- Hosted 4a07442e interim checks · [Linux](https://github.com/ldakhoa/tether/actions/runs/49565556634),
  [image](https://github.com/ldakhoa/tether/actions/runs/49565556729) and
  [dashboard](https://github.com/ldakhoa/tether/actions/runs/49565556819)
  passed. Core and [iOS](https://github.com/ldakhoa/tether/actions/runs/49565556672)
  were cancelled after the next push. These jobs predate E85 and E86.
- E87 · Local L1, 8238ac30 and 7520d85d. DeviceSessions reserves the
  local hold during confirmation and rechecks the exact grant after waiting.
  Confirmations apply in control order over HubLink and UniFFI. Local Swift
  TetherRemote tests passed 381 with warnings as errors, including input and
  audio waiting, wrong identity, cancellation, revocation, ten-second expiry
  and late confirmation after reuse. TetherAgent HubLink filter passed 14.
  Cargo tests passed 73 in tether-hub-link and 39 in tether-ffi. Clippy
  passed on both with all targets and warnings denied. Legacy peers retain
  Mac-only admission. Spectators still use read-only Mac grants.
- E88 · Local L1 and UX, 7520d85d. Built with `make standalone-cli fleet-cli
  DEBUG=1 JOBS=4`. In Chrome on loopback, opened Fake iPhone from Devices,
  inspected a rendered canvas frame, reloaded with the original session ID,
  ended it and reloaded the old URL. The page refused the ended session.
  Repeated with an admin device token requesting the same screenshot before
  and after End Session. HTTP 409 during browser ownership, then HTTP 200
  with PNG signature using the same token. The stopped Fake iPad refused
  inspection. Isolated demo state removed. `node --test Scripts/test-flow-fleet.mjs`
  passed all 19 demos with disposable APFS storage. No evidence here for
  two independent browser accounts, real browser input or crash recovery.

- E89 · Local 7520d85d, `TETHER_TEST_FLEET_HTTPS=1 JOBS=4 bash Scripts/test-flow-live.sh`
  with ios-frame and android-frame separately. Disposable iPhone 17 on
  iOS 26.3 and Pixel 5 on Android 15 passed two-account HTTPS inspection
  contention and Caddy WSS Watch. Request to grant and grant to first PNG
  measured 32.14 ms and 4184.16 ms on iOS (589 × 1280), 7.46 ms and
  444.15 ms on Android (591 × 1280). One sample each. MCP used loopback
  HTTP. No hosted result or browser input measurement in these checks.

- E90 · Local L1, a04062a5. The opt-in [Chrome test](README.md#check-browser-ownership-on-a-demo-mac)
  passed three consecutive times and in a 20-test demo run with zero skips.
  An initial test expected a wrong-member refusal on an unpaired admin
  browser. Observed the pairing prompt instead. Now the test checks that
  prompt, pairs via Open Mac and checks the refusal again. The QA tab
  retains its session, only a released phone permits admin inspection and
  the ended URL stays closed. These checks use a demo daemon on loopback.
- E91 · Local L1, b6fe644a. Reproduced a reconnect extending a provisional
  hold beyond ten seconds. Disconnect at second eight and rejoin at nine
  blocked agent access at second ten. The original deadline now survives
  reconnect. The unconfirmed phone expires while a confirmed tablet keeps
  its ordinary grace window. TetherRemote passed 382 tests with warnings
  denied and no skips, using a manual clock for this regression.

- E92 · Local L1, 0e32e681 against rebuilt b6fe644a binaries. Extended
  the E90 test with a separate tether-fleet MCP subprocess. QA watched a
  held phone, opened Take Control and confirmed. The agent read the tree
  before and during the dialog. After confirmation it was refused. Closing
  its stdin and waiting for process exit preserved the exact new QA session
  through reload. End Session freed the phone. The focused test and all
  20 demos with TETHER_TEST_FLEET_BROWSER=1 passed with no skips. This is
  explicit takeover on a shared demo Mac. Simultaneous initial access on
  separate native hosts, process crashes and partition recovery remain open.

- E93 · Local L6, ce82d94e. A replacement empty directory at
  .tether-pending previously allowed the fake provider to delete its device
  and the daemon to remove the replacement. FleetDeviceSet now keeps the
  original marker open, checks device and inode and rechecks owner and
  POSIX permissions on both directories. Replacement and permission changes
  stop retirement. Ran Swift tests in Packages/TetherDaemon with warnings
  denied and TETHER_TEST_FLEET_RUNTIME=com.apple.CoreSimulator.SimRuntime.iOS-26-3.
  108 passed, including creation and retirement of a stopped simulator,
  five skipped (physical browser, Android slots, clipboard and network).
  No live tampering test. Checking and removing a directory are separate
  system calls. Protect the host account and keep operator review after
  abrupt exits. No automatic orphan deletion.

- E94 · Hosted 5f929b42, through E86 only.
  [Core and Linux](https://github.com/ldakhoa/tether/actions/runs/49567459996),
  [image](https://github.com/ldakhoa/tether/actions/runs/49567460017),
  [dashboard](https://github.com/ldakhoa/tether/actions/runs/49567460078)
  and [iOS](https://github.com/ldakhoa/tether/actions/runs/49567460014/job/152623507942)
  passed. One iOS Watch and one cold suite passed without skips.
  Single loopback sample 45.54 ms to grant and 1124.39 ms to first
  589 × 1280 PNG. No hosted Android result. GitHub annotated an
  actions/setup-node@v4 runtime deprecation and ARM64 capacity pressure.

- E95 · Local L3 and L4, 12b457fd. Code inspection found that reading
  the boot state and checking the queue budget preceded the final host lock.
  The hub now observes power state and checks the deadline for both pinned
  and flexible waits under the dispatch lock. Only a failed dispatch may
  choose another approved candidate. Once enqueued, any lost reply is
  terminal. Tests change power state in both directions, expire a deadline
  before enqueue and drop a pending circuit. No production race reproduced.
  Cargo test -p tether-hub passed 172 tests with one benchmark ignored.
  Clippy passed with all targets and warnings denied. Rebuilt both debug
  CLIs and passed all 20 local integrations including Chrome with no skips.
  No evidence of simultaneous failures on separate physical Macs.

- E96 · Local PERF, 4b59429f and 64c6c0e7 with 12b457fd debug binaries.
  [Resource samples and commands](WATCH-MEASUREMENTS.md#cpu-and-memory-around-sequential-leases)
  include both one-lease pilots, an incomplete Android trial and three
  completed consecutive leases per platform after correcting the check
  for duplicate frames. Two parser tests and 20 demo integrations with
  Chrome passed without skips. The third window on each live device
  had no additional PNGs. Check motion separately. The first iOS frame
  took 6597.58 ms under shared host load. Longer memory recovery,
  device density and interactive latency remain open.

- E97 · Local P0-03 and L6, e2bd609f with 12b457fd binaries.
  [Android worker checks](../docs/fleet-cli.md) on Android 15 arm64,
  SDK 35 and Build Tools 35.0.0. TETHER_TEST_FLEET_LOGIN=1 with
  TETHER_TEST_FLEET_WORKER=1 passed cold in 57.35 s and with
  TETHER_TEST_FLEET_WARM=1 in 75.74 s. Warm boot readings in order
  were 14417 ms (expired unused), 14315 ms (Admin) and 13827 ms (QA).
  Both trials used one signed APK per pair. Admin could resume after
  force-stop and the fresh-state probe detected the seeded login. QA
  had neither the token nor the app's Android Keystore key. Both runs
  verified previous token exclusion and retirement. No external identity
  service, cloud restore, hardware-backed key or hosted Android evidence.

- E98 · Local P0-03 and L6, bf30e3d1. Repeated E93 daemon tests with
  warnings denied. 110 passed, five skipped (Android and physical device
  cases). Fake preference changes finish the shutdown stream and prevent
  another boot. Cancelling a monitor on normal retirement preserves the
  next generation. Stopped iOS 26.3 provisioning and disposal passed.
  No preference change or live iOS pasteboard access. Periodic checks
  cannot exclude exposure before detection or short-lived changes.

- E99 · Hosted PR checks for a59e8220, before E95–98.
  [iOS](https://github.com/ldakhoa/tether/actions/runs/49572649303/job/152642080512)
  passed both frame and cold suite tests with zero skips. One loopback
  sample measured 86.25 ms to grant and 1586.09 ms to a 589×1280 PNG.
  [Linux](https://github.com/ldakhoa/tether/actions/runs/49572649342/job/152642080354),
  [dashboard](https://github.com/ldakhoa/tether/actions/runs/49572649239/job/152642078715)
  and [image](https://github.com/ldakhoa/tether/actions/runs/49572649423/job/152642080335)
  passed. [Core](https://github.com/ldakhoa/tether/actions/runs/49572649342/job/152642080896)
  failed to acquire a hosted macOS ARM64 runner. Zero steps ran.

- E100 · Local L1, L3 and P1-02. Harness 27572fc8, 84c1eb8a debug builds.
  Added TETHER_TEST_FLEET_RACE=1 to each E89 command. Admin and QA
  concurrently requested the same revision on an iPhone 17 iOS 26.3
  simulator and Pixel 5 Android 15 emulator on one Mac, separately.
  Exactly one grant each. The losing MCP client saw busy, timed out on
  a one-second wait and acquired on a fresh request after SIGKILL to
  the owner. The old Watch URL reported ended, successor WSS sent a PNG
  and the same revision returned to free. Admin inspection checks then
  passed. Loopback MCP, local Caddy, no browser input. All 21 demo
  integrations including Chrome passed without skips. Workflow b952dcca
  passes actionlint. Its race uses two tokens of one account. No CI
  result for the new case yet. No multi-Mac or partition claim.

- E101 · Local L1, L6 and P1-02 with e2279a9f and 84c1eb8a debug binaries.
  Added TETHER_TEST_HUB_RESTART=1 to each E89 command separately.
  On iOS 26.3 and Android 15 a SIGKILL after the first WSS frame
  terminated the loopback hub. The Mac reconnected to a replacement
  on the same port and state. The device ID survived with a different
  revision. A stale claim and the old owner's UI read failed. The old
  Watch URL returned ended, the new one delivered a PNG and release
  returned the device to free. Two QA tokens, one Mac, no in-flight input.

- E102 · Local L5, L6 and P1-02, 504a127e with 84c1eb8a debug binaries.
  [Warm Android worker hub loss](../docs/fleet-cli.md) with login enabled
  passed in 99.96 s. Boot times were 17486 ms idle, 15447 ms interrupted,
  15951 ms Admin and 15365 ms QA. After SIGKILL of the hub, the daemon
  reported retirement, exited successfully and left no private AVD home
  before hub restart. No old inventory, Watch access or agent read after
  restart. E97 login checks passed again. Moved the incompatible flag
  guard before provisioning afterwards. All 22 demo integrations with
  Chrome passed without skips. No daemon crash or partition tested.

- E103 · Local L3, 0b8d124a. A delayed first poll on 83b2af97
  obtained an internal reservation after the caller's wait budget.
  E95 already prevented dispatch on expiry. Candidate selection and
  each ticket now use the same absolute deadline as dispatch. The
  regression returns QueueExpired with both devices immediately
  reservable. From Core, cargo test --locked -p tether-hub passed
  173 tests with one ignored benchmark. Formatting and Clippy on all
  hub targets passed with warnings denied. Rebuilt the debug CLIs
  and reran all 22 demo integrations including Chrome without skips.
  The wait budget starts after upgrade. Mac response time is separate.

- E104 · Hosted PR checks on 84c1eb8a, before E100–103.
  [Core](https://github.com/ldakhoa/tether/actions/runs/49577598801/job/152659824070),
  [Linux](https://github.com/ldakhoa/tether/actions/runs/49577598801/job/152659823500),
  [dashboard](https://github.com/ldakhoa/tether/actions/runs/49577598737/job/152659822062)
  and [image](https://github.com/ldakhoa/tether/actions/runs/49577598734/job/152659821993)
  passed. The [iOS job](https://github.com/ldakhoa/tether/actions/runs/49577598688/job/152659831877)
  failed to acquire a hosted macOS ARM64 runner after 15 minutes.
  No iOS step ran. E99 covers a different revision.

- E105 · Local 0b8d124a debug builds. Both E100 frame commands passed
  again without HTTPS, matching the two-token single-account workflow
  configuration. Real iOS 26.3 simulator and Android 15 emulator, one
  Mac, zero skips. The iOS harness waited on host memory pressure.

- E106 · Local L4 and L5, 618105ae. Before the fix, an injected negative
  capacity result left both stopped and warm workers granted. The Mac
  now rechecks capacity on the state volume only for a new disposable
  grant, even with load limits off, and rechecks expiry after sampling.
  Tests cover shared access, refused and subsequent grants, active
  renewals and expiry while checking. Swift tests with warnings denied
  passed 384 Remote and 110 daemon tests, with five daemon cases skipped
  as in E98. Rebuilt both CLIs. No simulated host exhaustion in production.

- E107 · Local L4 and L5, 83996dc7 on 618105ae debug builds, Android 15
  API 35 arm64. Ran the [storage check](../docs/fleet-cli.md) with
  TETHER_TEST_FLEET_LOGIN=1. The private APFS image had 4262 MiB free
  before the test file and 3736 MiB after it. The Mac refused the
  stopped worker below the floor, granted the same revision after file
  removal and confirmed retirement. Both E97 cold jobs passed again.
  Total 109.04 s, zero skips. This checks one cold worker with isolated
  disk pressure. Test concurrent reservations, warm disk pressure and
  real critical memory recovery separately.

- E108 · Local L1, L3, L4 and P1-01, 16 December 2026.
  e77f7cbe on 618105ae debug builds. The first attempt to schedule
  the [two-worker test](WATCH-MEASUREMENTS.md#two-concurrent-android-workers-on-one-mac)
  waited 270 seconds under a host memory warning. No pair started.
  Repeated with TETHER_TEST_FLEET_WARM omitted and TETHER_TEST_FLEET_LOGIN=1.
  Two private Android 15 AVDs were held concurrently while stopped.
  A pinned request on the occupied target failed. A fresh request with
  an explicit alternative acquired the neighbor. Both revisions showed
  busy. The second survived retirement of the first. Both private homes
  disappeared and the two subsequent E97 jobs passed. Total 77.65 s.
  One physical Mac, two daemon tokens, two MCP clients. No simultaneous
  stream or boot claim for this trial. The Tapflow reference remains fixed.

- E109 · Local L1, L3, L4 and P1-01, fa96adc2. Seven worker and
  resource tests passed. First warm retry stopped before the pair at
  pressure 2. Next run passed in 156.73 s with no skips. Two tokens
  on one account, two private homes, one Mac. Pinned refusal, explicit
  alternative, simultaneous Watch, independent retirement and subsequent
  Admin/QA suites passed. [Counters and limits](WATCH-MEASUREMENTS.md#local-warm-pair-16-december-2026).
  Multi-Mac contention, browser latency and safe density remain open.

- E110 · Hosted 7dbb903a, through E104. [Core and Linux](https://github.com/ldakhoa/tether/actions/runs/49581073209),
  [dashboard](https://github.com/ldakhoa/tether/actions/runs/49581073248),
  [Docker](https://github.com/ldakhoa/tether/actions/runs/49581073251)
  and [iOS](https://github.com/ldakhoa/tether/actions/runs/49581073180/job/152672331775)
  passed. Frame and cold suite each ran one test with zero skips.
  Pinned contention, owner loss, retired Watch and successor release
  were logged. No hosted Android or later worker admission evidence.

- E111 · Local input timing, b28be1c1 on 618105ae binaries.
  [All 40 taps](WATCH-MEASUREMENTS.md#tap-to-watch-png-16-december-2026)
  returned the expected PNG color across iOS and Android WS and Caddy WSS.
  Android WS preceded a first-frame timestamp correction. Tap timing was
  unaffected. Both HTTPS runs rejected Admin inspection while QA held
  the device and allowed it after release. Five Node timing tests,
  four manual decoder cases (red, blue, mixed, corrupt) and all 22
  demo integrations with Chrome passed. No WAN, Web Remote display,
  hosted input timing or production latency target verified.

- E112 · L1, L6 and P1-02. Local 60645bc5 on debug 618105ae,
  Android 15 API 35. [Cold daemon loss](../docs/fleet-cli.md) passed
  in 52.83 s and again with old session and revision rejection in
  51.78 s. SIGKILL after a busy stopped claim removed inventory and
  ended Watch. Restart refused the intact AVD home. Harness quarantine
  allowed only a new identity. Idle retirement and both subsequent
  jobs passed. No skips. actionlint passed for fleet-devices.yml.
  No hosted Android result, active emulator death or auto-cleanup proof.

- E113 · Local L6 and P1-02, 1cd4b8cc. Emulator 37.3.10 on Android
  15 API 35 exited in 31.48 s with a 30 s idle limit and no client.
  DedicatedEmulatorLiveTests passed in 92.22 s on a second isolated
  AVD. The child survived 40 s with only worker heartbeats after closing
  its session, then exited after heartbeat cancellation. The shortened
  timeout tests the SDK independently of hub disconnect. Full Android
  Swift suite reported 231 including 10 skipped (221 passed). Both debug
  CLI builds passed. Other gRPC clients may keep a guest alive.
  The private directory remains fenced after an unconfirmed retirement.

- E114 · Local L6 and P1-02, 7e0750a6 on 1cd4b8cc debug binaries.
  [Warm daemon loss](../docs/fleet-cli.md) on Android 15 API 35
  and Emulator 37.3.10 passed in 314.93 s without skips. SIGKILL
  followed a valid Watch image. Restart refused the same home. The
  original headless child was gone within 226597 ms of the signal,
  longer than the configured 120 s idle interval. The harness waited
  for process disappearance, checked original directory and file
  identities and simulated operator quarantine. The replacement refused
  old claims. Idle expiry and the Admin and QA jobs passed. One sample.
  No active third-party gRPC client, reboot, crash during boot, deletion
  failure or automatic recovery from unconfirmed storage covered here.

- E115 · Local cfe89c43. Repeated E113 with
  `JOBS=4 bash Scripts/test-flow-live.sh android-idle`. One live test
  passed in 92.30 s, verified by JUnit count. actionlint passed for
  fleet-devices.yml. This dedicated workflow remains default-branch
  only and has no hosted result.

- E116 · Hosted d8c7046b. [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49586959098),
  [image](https://github.com/ldakhoa/tether/actions/runs/49586959196)
  and [Linux](https://github.com/ldakhoa/tether/actions/runs/49586959012/job/152693435750)
  passed. GitHub annotations for [Core](https://github.com/ldakhoa/tether/actions/runs/49586959012/job/152693436562)
  and [iOS](https://github.com/ldakhoa/tether/actions/runs/49586958995/job/152693438028)
  report hosted macOS arm64 capacity constraints. Both cancelled after
  15 minutes without acquiring a runner. Zero steps ran in either job.

- E117 · Local L4–6 and P0-03, 527dd576 and c9f0f8b4.
  First grant checks the private set marker and pasteboard policy for iOS,
  or the AVD directory and files plus warm child and listener ownership
  for Android. Swift daemon 112 passed, three skipped (browser driver,
  clipboard and live network), including a stopped iOS 26.3 lifecycle,
  simulated pasteboard changes and Android 15 slot tests.
  Remote 384 passed. Both debug CLI builds passed. Repeated E107 with
  TETHER_TEST_FLEET_LOGIN=1. A new file in the test AVD home blocked a
  claim without consuming the device. The 4262 MiB image dropped to
  3740 MiB, the next claim failed and the original revision succeeded
  after freeing space. Admin/QA login and Keystore isolation passed
  in the same 63.86 s cold run. No Mac preference changes, no live
  iOS grant and no guarantee against changes after the checks.

- E118 · Local L5–6 and P0-03. Warm repeat on 527dd576 debug
  binaries and c9f0f8b4 harness with TETHER_TEST_FLEET_WARM=1,
  TETHER_TEST_FLEET_WORKER=1 and TETHER_TEST_FLEET_LOGIN=1.
  Android 15 API 35 passed in 74.83 s without skips. Boot durations
  14290, 14385 and 14377 ms. Unused retirement, login survival after
  force-stop within the first job, denial of the previous token and
  absence of login and key in the next job passed. Single local Mac
  and synthetic accounts only. External services remain untested.

- E119 · Local P0-03 and L6, a9bf35eb, CLI and daemon 527dd576.
  [iOS cold suite](../docs/fleet-cli.md) with TETHER_TEST_IOS_LOGIN=1.
  The initial fixture lacked a Keychain entitlement (-34018). Signing
  that entitlement into the Mac signature led to a simulator launch
  refusal. Packaging it in the simulator executable fixed both issues.
  Two independent iPhone 17 iOS 26.3 runs passed (33.18 and 32.25 s,
  the second with per-launch status files and container checks).
  Each started with no app marker or Keychain entry and undecided
  camera permission. Markers and grant survived relaunch and reinstall.
  Both checked contention, Watch and JUnit. No camera opened or host
  preferences changed. Two target validation tests and all 22 demo
  integrations with Chrome passed. actionlint passed on 4508a370.
  New CI steps unverified. These are harness-created simulators on the
  shared backend. Still require private worker A-to-B evidence.

- E120 · L1, L6 and P1-02. Local c63e136a and c60795ba.
  [Per-Mac policy](../docs/fleet.md#restrict-device-control-by-pool)
  limits active agent circuits and inspections independently of idle
  renewal. No default lifetime added. Hub tests 174 passed, one benchmark
  ignored. Clippy and formatting passed. Loopback tests cover malformed
  caps, a stalled UI read after a successful command, successor ownership
  and inspection timeout. Debug builds and 23 demo integrations with
  Chrome passed. Two focused demo checks including a subsequent flow
  test confirmed stale MCP denial, ended Watch and environment exit 2
  during a 45 s expectation under a 3 s lease. Expiry closes the circuit.
  A dispatched action can still complete on the Mac. No proof of guest
  shutdown or a user-facing expiry reason from connection loss alone.

- E121 · Local L1 and L6, 1e4f214b on c63e136a debug binaries.
  [Ten-second lease test](../docs/fleet-cli.md) with two MCP processes
  using the same token. On iPhone 17 iOS 26.3 the hub reported the same
  revision free at 10078 ms from request. Pixel 5 Android 15 API 35
  took 10087 ms. Both checked first Watch, ended link, stale client
  refusal, successor Watch and disconnect. Times include admission
  and inventory polling. Single shared test Mac. All 24 demo tests
  including Chrome passed without skips. Dedicated worker expiry
  during a native command still needs independent validation.

- E122 · Local L1 and P1-01, 568a51aa with c63e136a debug binaries.
  Chrome, two member accounts, demo iPhone, MCP and CLI. A short CI
  wait expired under QA ownership. A second queued job acquired the
  device only after release, confirmed in fleet inventory. Browser
  takeover interrupted CI with environment exit 2. The new browser
  session retained ownership across reload and CI exit. Focused check
  and all 24 integrations passed with zero skips (50.12 s for suite).
  Real multi-Mac contention and crash recovery remain open.

- E123 · Local L6, P0-03 and P1-02, a792f953 on c63e136a binaries.
  [Worker expiry](../docs/fleet-cli.md) with signed login enabled,
  Android 15 API 35. One live suite passed in 103.69 s without skips.
  The second worker inherited neither token nor key. A fresh worker
  on the same QA policy with a ten-second limit ran a 120 s command
  once. Checked PID gone, CLI exit 2, aborted environment report,
  ended Watch, daemon retirement, inventory removal and private AVD
  deletion. The 24 local demo integrations passed again without skips.
  b9ff840b passed actionlint. Dedicated CI execution is outstanding.
  This exercises a healthy daemon and does not prove cleanup after
  a host crash or termination of detached descendants.

- E124 · Local AUTH, L1 and L3, bd350c0d on c63e136a debug binaries.
  One MCP owner and five waiting clients used the same device token
  on a demo Mac. One full-queue refusal confirmed four tickets.
  Revocation interrupted all four before timeout, released the hold
  and ended Watch. A sibling token obtained a new frame while the
  old client could no longer query. All 25 integrations including
  Chrome passed without skips in 51.68 s. Role changes, cross-Mac
  revocation latency and in-flight mutations need separate evidence.

- E125 · Hosted 6a9f151b only. [Core and Linux](https://github.com/ldakhoa/tether/actions/runs/49591089734),
  [dashboard](https://github.com/ldakhoa/tether/actions/runs/49591090096),
  [image](https://github.com/ldakhoa/tether/actions/runs/49591089799)
  and [iOS](https://github.com/ldakhoa/tether/actions/runs/49591089763) passed.
  The optional CoreDevice preview failed to link and fell back to
  devicectl. No physical-device claim. Pinned contention, owner loss,
  retired Watch and successor release passed. Frame and cold suite
  each passed once without skips. One loopback WS sample measured
  19.05 ms request to grant and 328.04 ms grant to 589 × 1280 PNG.
  Predates signed iOS login checks, lease caps and E122–124.

- E126 · Local AUTH and L1, 2388c8d2 on c63e136a debug binaries.
  An administrator demoted an active QA operator to viewer on a demo
  Mac. Inventory returned HTTP 403 for the device token both before
  and after restoring QA permissions. Watch ended, the hold cleared,
  and a newly issued token received a frame while the stale client
  could not query. Focused check and all 26 integrations passed
  (54.49 s, zero skips). No in-flight mutation or physical Mac test.

- E127 · Local L6, P0-04 and P1-02. [Cold boot interruption](../docs/fleet-cli.md)
  on one Mac with Android 15 API 35. An immediate restart passed, but
  killing the test hub three seconds into a busy boot reproduced three
  failed retirements. The daemon exited 1 and left each private AVD
  fenced. A diagnostic build observed a device-not-found shutdown
  error while the boot callback could still be active. No unsafe
  reassignment was observed. FleetEmulatorSlot now cancels and joins
  its boot task and checks storage and the child handle before success.
  Debug 79dc624c with 7391f66b passed twice (64.73 and 62.14 s per
  full suite). CLI exit 2, no command marker, retirement, no private
  AVD and two successful subsequent jobs with signed login checks.
  No run exists for this pre-command failure. Preserve CLI diagnostics.
  Daemon tests with warnings as errors passed 112 with three skipped.
  Dedicated workflow passed actionlint only. Mid-cleanup disruption,
  daemon death and private iOS recovery still need separate tests.

- E128 · Local L6, P0-04 and P1-02, 1363135c on 79dc624c debug
  binaries. Android 15 API 35 warm lease expiry passed again
  (101.87 s). A second suite (111.00 s) verified retirement offline
  after a Watch frame, then killed the hub during a different worker's
  retirement after inventory withdrawal. The daemon's identified child
  and private home still existed after hub death. On restart inventory
  was empty, stale claim refused, guest gone after retirement, home
  deleted and Watch ended. Two new jobs passed login and grant checks.
  No skipped cases. Does not cover daemon death during cleanup,
  stalled shared shutdown or a second physical Mac.

- E129 · Hosted 1841abdf only. [Linux CLI](https://github.com/ldakhoa/tether/actions/runs/49597642574/job/152731873794),
  [dashboard](https://github.com/ldakhoa/tether/actions/runs/49597642803)
  and [image](https://github.com/ldakhoa/tether/actions/runs/49597642559)
  passed. [Core](https://github.com/ldakhoa/tether/actions/runs/49597642574/job/152731873464)
  and [iOS](https://github.com/ldakhoa/tether/actions/runs/49597642815/job/152731875490)
  were cancelled with zero steps. Both annotations cite unavailable
  hosted macOS ARM64 capacity. No simulator or Core result at this SHA.

- E130 · Local AUTH, RUN, P1-02, 58f73235 with 70b9f956.
  External commands now create a report after local device proof
  and before boot or install. The command stays pending. This closes
  the E127 reporting gap for the verified path. Android 15 API 35,
  dedicated cold workers, one Mac. The combined interruption suite
  passed in 245.46 s. SIGINT closed the run as client cancellation
  with exit 130. After hub restart the persisted deadline closed the
  interrupted run as an environment failure. Both commands were
  marked not run with no start time or marker. Both workers retired.
  Separate 57.54 s suite rejected a read-only writer with exit 2
  and no command or report. Both suites passed the subsequent signed
  login checks without skips. Local client 90 passed, Clippy,
  rustfmt and actionlint clean. Dedicated CI not run. Before local
  proof or failed creation, use CLI diagnostics. No report alone
  proves cleanup. Older hubs can take 24 hours to close stale runs.

- E131 · Local RUN and L6. Client 58f73235, daemon 79dc624c.
  With the interrupted preparation changes the cold shared iPhone 17
  iOS 26.3 suite passed once in 36.03 s. Checked native identity,
  first frame, JUnit, initial sandbox, Keychain and camera state
  and retention on reinstall. Test simulator only. No private iOS
  worker test. All 26 demo integrations including Chrome passed in
  55.51 s with no skips.

- E132 · Hosted b99ae324 only. [Linux CLI](https://github.com/ldakhoa/tether/actions/runs/49601021488/job/152744041941),
  [dashboard](https://github.com/ldakhoa/tether/actions/runs/49601021463)
  and [image](https://github.com/ldakhoa/tether/actions/runs/49601021577)
  passed. [Core](https://github.com/ldakhoa/tether/actions/runs/49601021488/job/152744042402)
  and [iOS](https://github.com/ldakhoa/tether/actions/runs/49601021399/job/152744041063)
  cancelled before any steps after 15 minutes. Both annotations
  identify hosted ARM64 capacity. These checks predate 58f73235.

- E133 · Local P1-02, L6 and P0-04. fb506ce8, 79dc624c daemon
  and 58f73235 CLI. Android 15 API 35. SIGTERM three seconds into
  a claimed cold boot left no native command marker. CLI reported
  aborted environment exit 2, daemon confirmed retirement and
  replacement jobs passed (62.95 s suite). Separate 320.32 s suite
  killed the daemon after warm inventory withdrawal with the known
  guest still running. No retirement confirmation. Restart refused
  the private home. Observed original guest exit within 226755 ms
  after daemon loss. Only after PID disappearance and identity
  checks did the test simulate operator quarantine. Stale Watch,
  session and revision could not reach the replacement. Both suites
  included signed login checks, no skips. No unattended removal,
  multi-Mac, iOS or hosted claim.

- E134 · CI 7e4df054 adds a Linux hub and host protocol job alongside
  the unchanged macOS workspace and isolated Linux client jobs.
  Local macOS only. Actionlint and workspace formatting passed.
  Locked Clippy and tests on tether-hub and tether-hub-link passed
  174 hub and 73 protocol tests. One manual history benchmark
  ignored. Linux execution requires separate hosted evidence.

- E135 · Local RUN, P1-02, b8dce89b. [Hosted Core da3bc73e](https://github.com/ldakhoa/tether/actions/runs/49604428791/job/152756310274) failed four external command tests (22 passed). The fake server expected Run creation after check_flow. Updated the fixture to match reporting after local proof and before setup. Assert one report across retries and terminal status on interruption or denial. E136 includes the local rerun. E145 verifies all four on hosted macOS.

- E136 · Local L6, P1-02, cfb38011 and db6c145a. Fleet CLI 21 unit, 28 CLI and 2 setup tests passed, format and strict Clippy clean. Android 15 Pixel 5 cold host loss suite passed (54.14 s). After SIGKILL, doctor worker JSON returned exit 1 for retained private storage without disclosing the path or worker name. Restart refused and Watch ended. After manual isolation in the disposable fixture, exit 0 and replacement excluded the previous signed login and key. This snapshot cannot authorize deletion or prove guest exit.

- E137 · Local L6 and P1-02, 03f4b470 and be1b78f0. On the first run Swift Testing reported exit 0 instead of SIGKILL in the isolated crash fixture. The pending marker still existed and doctor detected it. After switching to process-directed termination with a bounded failure fallback, the test passed 25 consecutive times. The full daemon suite passed 112 with three skipped. The new fleet-frame step also passed locally on iPhone 17 iOS 26.3. The CLI detected an occupied private set and returned clear after retirement twice. The simulator stayed stopped. Actionlint clean. Hosted execution and booted iOS isolation remain open.

- E138 · Local L5–6 and P0-03, 6c456bc5. Provider-specific locks previously allowed an inferred cross-platform state collision. FleetWorkerRoot now locks the private state directory across generations and checks ownership, identity and the other provider's storage before each. Daemon suite 114 passed, three skipped. Android 15 signed worker suite with TETHER_TEST_WORKER_HOST_LOSS=1 passed in 57.82 s. A second process was refused before provisioning, the first retained its original files and SIGKILL left a restart fence. With TETHER_TEST_FLEET_WARM=1 and TETHER_TEST_FLEET_REPLENISH=1 two native jobs and a queued flow retired three fresh devices (120.81 s suite). No inherited signed login or key. Same Mac, Android processes only. Shared developer daemons do not take the dedicated lock. Mixed live providers and multi-Mac contention still need verification.

- E139 · Local L6 and P1-02, 71f7d3a9 and 8dd4d664. Daemon suite 115 passed, three skipped. Both provider entry points rejected held, linked and non-private state and the opposite provider's directory before provisioning. Repeated E138 on Android 15 with generation assertions. Cold host loss suite passed in 54.53 s including a separate stopped worker with an unexpected file. SIGTERM preserved that file, exited 1 and emitted cleanup_unconfirmed with the provisioning UUID. Warm suite passed in 117.39 s with three distinct generations and ordered matching retirements. Logs require external retention. Missing terminal events, process loss and provider failures before provisioning still require inspection. No hub-side reconciliation claim.

- E140 · Hosted da3bc73e only. [iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49604428836/job/152756309625) built with CoreDevice preview unavailable and devicectl fallback. Pinned contention, owner loss, Watch retirement and authenticated frame passed. One loopback sample 589×1280, request to grant 129.11 ms, grant to PNG 977.23 ms. Cold suite failed after the ios fresh install log marker, before the camera grant. The exact failing operation is unknown. [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49604428780), [image](https://github.com/ldakhoa/tether/actions/runs/49604428772) and [Linux CLI](https://github.com/ldakhoa/tether/actions/runs/49604428791/job/152756311072) passed. Mac Core failed per E135. Separately, local 8dd4d664 passed all 26 demo integrations including Chrome and role demotion in 56.00 s on disposable 2 GiB APFS storage.

- E141 · Local P0-03, 257d8df6. TETHER_TEST_IOS_LOGIN=1 bash Scripts/test-flow-live.sh ios-suite on iOS 26.3 passed in 32.13 s with sandbox, Keychain, camera, reinstall, Watch and native reporting. Three Node probe tests passed including simulated bootstatus, install and container failures. The probe waits on its pinned simulator without booting it again or retrying the installation. E140 remains unresolved until hosted verification. Shared cold simulator evidence does not establish clean dedicated iOS turnover.

- E142 · Local OPS and P1-04, 9888ed25. The offline snapshot test in Scripts/test-flow-fleet.mjs stopped the loopback hub, copied its full private state and revoked a test token after backup. The hub refused a copy marked schema 9999. Restoring the original snapshot recovered identical build bytes and reproduced reactivation of the revoked token. Reapplying revocation returned 403 across restart. All 27 demo integrations passed including Chrome in 56.96 s. Same binary on one Mac. Verify a real upgrade pair, external backup, webhook recovery and operator access reconciliation separately.

- E143 · Local OPS and P1-04, dae55ec4. Repeated E89 with Node 26.8.1, OpenSSL 4.1.0 and Caddy 2.10.0. Replaced the signed leaf and private key after QA login and verified the new fingerprint with unchanged test CA on a fresh TLS connection. Both platforms passed Watch authorization, inspection contention and WSS after reload. One request to grant and grant to PNG sample each, iOS 26.3 50.18 and 2842.39 ms, Android 15 6.34 and 667.03 ms. See docs/fleet-proxy.md. No ACME, live stream renewal, remote network or system trust installation.

- E144 · Local CI and L6, c14f6588 and 683130ff. Signed cold iOS 26.3 suite passed (34.98 s), followed by confirmed absence of its UUID in the same runtime. Deliberately invalid TETHER_TEST_FLEET_WARM=1 with ios-frame failed as expected and still verified removal. Three Python tests cover invalid targets, ambiguous identities, timeout without retry, disappearing runtime, delayed removal and persistent inventory. The combined Node fixture and demo command in make test-flow-fleet passed 41 with zero skips on disposable 2 GiB APFS storage. Bash syntax and actionlint clean. This checks harness cleanup after normal process exit, not SIGKILL or production worker recovery.

- E145 · Hosted db592813 only. [Core](https://github.com/ldakhoa/tether/actions/runs/49610309322) reported 2196 passed on macOS, 245 in the new Linux hub and host protocol job and 134 in the Linux client job. Counts are per job with overlap. The manual month benchmark was ignored on both hub platforms. Verified all four E135 external tests by name. [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49610309339) and [Docker](https://github.com/ldakhoa/tether/actions/runs/49610309522) passed. Separate iOS job pending. Predates E142–144 and shared daemon locking.

- E146 · Local L5, P0-03, 5b27338f. Reproduced shared daemon overlap with a dedicated directory lock in both launch orders before the change. Two demo daemons may still coexist but now hold shared locks until both exit. A dedicated owner excludes both direct and symlink aliases. Restart after release passed. Full daemon suite passed 116 with three skipped. Rebuilt binaries passed the Android 15 cold host-loss suite in 59.13 s and 27 demo and Chrome tests in 57.17 s. Existing daemon versions do not take shared locks. Keep worker accounts and state directories separate. No protection against unrelated programs that ignore advisory locks.

- E147 · Local SAFE, L6 and P1-02, 13f70c86. Reproduced stuck Ready and Watch output beyond idle in a paused-clock duplex with a one-byte buffer. Added five-second control and fifteen-second frame write deadlines, capped Watch output at idle and bounded the hub greeting. Verified six stalled response paths with exactly one provider release and rejected a buffered command at the exact idle boundary. Locked hub and link tests passed 250 with one manual benchmark ignored. Workspace format, strict scoped Clippy and both CLI builds passed. In-memory transport results do not measure actual network stalls.

- E148 · Local PERF, L1, L4 and L6, 947d1403 with 13f70c86 debug binaries. Eight fixture tests passed. [Two warm workers](WATCH-MEASUREMENTS.md#including-emulator-cpu-and-rss-16-december-2026) passed in 127.28 s including signed Android 15 login checks, pinned refusal, permitted alternative, two Watch connections and independent guest exit with both private homes removed. Both emulator processes averaged 9.5 logical CPUs combined during a single 10.569 s post-boot window on one M5 Pro. Eleven RSS samples per process with parent PID checks. No steady-state density or multi-Mac inference.

- E149 · Local PERF and SAFE, 58b417b0 on 13f70c86 debug binaries. Nine resource and worker fixture tests passed. [Six windows](WATCH-MEASUREMENTS.md#six-consecutive-windows-16-december-2026) on one fresh Android pair passed in 179.98 s including subsequent signed native checks. Measured intervals totaled 63135 ms with normal pressure at all 66 samples and confirmed independent guest exit. Emulator process CPU dropped from 966.8% to 22.5% across the trial, 100% per logical CPU. No sustained input, steady-state or multi-host capacity claim.

- E150 · Hosted db592813, P0-03. [iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49610309611/job/152777481157) built using devicectl fallback. Pinned contention, owner loss, retired Watch and successor release passed. One loopback 589×1280 frame took 58.73 ms request to grant and 801.09 ms grant to PNG. The cold suite failed at simctl launch after the 30 s command deadline. Phase and reason for the delay are unknown. No successful login or cold JUnit result inferred. The separate stopped private-set provisioning and retirement test passed in 5.767 s.

- E151 · Local P0-03, 287b3d79. All four probe tests passed including a simulated launch timeout with a single pinned dispatch and a sanitized phase. Only the test harness budgets changed. On iOS 26.3 the cold suite passed in 36.17 s including login markers, camera permission, reinstall, Watch and JUnit. CoreSimulator confirmed deletion. Hosted 26.5 still requires a new run.

- E152 · Local L3, eb18b11b. A fake Mac replaced the model under a reused ID while another queued device changed power state. At 2cb349cb the stale ticket still blocked a new reservation after the old lease dropped. Now inventory refresh wakes and removes mismatched revisions under the grant lock. The original active lease stays exclusive through teardown and the unchanged sibling keeps its turn. Hub and hub-link passed 251 tests, one manual benchmark ignored. Formatting and strict Clippy passed. No multi-Mac timing claim.

- E153 · Local L3, aed7263f. At 7d25d7ef an expired ticket still caused Busy after a lease dropped until its task resumed. Discovery, grants and notifications now skip expired entries and admission removes them before enforcing the per-Mac and per-account limits. A synthetic four-ticket burst recovered the expired slot, preserved the three remaining turns and admitted the replacement last. Late cleanup left a successor lease intact. Hub and hub-link passed 252 tests, one manual benchmark ignored. Formatting and strict Clippy passed. Hosted checks for 2cb349cb predate these queue fixes.

- E154 · Local P1-02, c6fc6501. At 64254f74 a fake hub dropped the final disconnect reply after a passing YAML flow and the CLI returned 0. Lost connections after grant and refused or missing release acknowledgements now produce exit 2 on otherwise successful runs. Product failures retain 1, signals keep their code and flow results stay intact. JSON flags the uncertainty, JUnit adds one release error and hub finish includes the warning. Covered late screenshot loss, parallel workers and cancellation. CLI integration passed 198 tests and Fleet client and standalone passed 141. Formatting and strict Clippy passed. Loopback evidence only. Confirmation is distinct from worker disposal and abandoned-grant reconciliation.

- E155 · Local P1-02. Rebuilt the standalone daemon and both debug CLIs after c6fc6501. Scripts/test-flow-fleet.mjs passed 27 loopback integrations in 60.14 s including Chrome and demo hardware. A three-second pool deadline ended a live YAML lease, freed the booted demo device and produced exit 2, a JSON warning, JUnit cleanup error and a client-finished aborted environment run on the hub. The expiry case passed again in 3.97 s with the added reporting credential output check at 07aa101b. This covers interrupted control, not proof of native shutdown.

- E156 · Local L5 and P0-03, cf3a745c. At 8dab7dd0 a synthetic private AVD was accessible through shared deviceFolder. Code also included foreign running AVDs in shared inventory. No prior live takeover established. Shared Android discovery now excludes worker IDs before boot probes and rejects direct session, shutdown and private AVD management. Synthetic tests include pointer and symlink aliases. Android passed 223 tests with 10 skipped, daemon passed 116 with three skipped, warnings as errors. Separately, android-idle passed in 92.727 s on a disposable Android 15 guest. The raw SDK saw it, shared filtering hid it, shared session and shutdown were refused, owner session and verified idle exit passed. This reserves exact UUID names in shared Tether. It does not isolate ADB, old binaries or other same-account programs.

- E157 · Local L5–6 and P0-03, cf3a745c debug rebuild. TETHER_TEST_FLEET_LOGIN=1 TETHER_TEST_FLEET_WORKER=1 bash Scripts/test-flow-live.sh android-suite passed in 60.36 s on Android 15. An unclaimed worker retired, synthetic signed login survived process restart and the next generation had no token or key. The prior account token was excluded after the policy restart. One local Mac, separate hub accounts and disposable workers. No hosted Android result.

- E158 · Local L5–6, b09d0872. At 158c7a67 a second SimulatorBackend explicitly pointed at an occupied private iOS 26.3 set could enumerate it. The same stopped-worker test now denies direct and symlink access, verifies normal owner inventory, retires the worker twice and reopens the set. Custom developer connections share a lock and refuse a live exclusive lock or leftover marker including a dangling symlink. Shared-first exclusion and release tested with a temporary directory. Simulator package passed 350 with 44 skipped. Daemon passed 116 with three skipped. No private simulator boot, pasteboard setting change or enforcement against unrelated native tools.

- E159 · Hosted 64254f74. [Core](https://github.com/ldakhoa/tether/actions/runs/49617599936) passed with 2,201 macOS tests, 250 Linux hub and protocol tests and 134 Linux standalone tests. Counts overlap. The manual history benchmark was ignored on both platforms. Logs confirm both queue regressions in E152–153 passed on macOS and Linux. [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49617599904) and [hub image](https://github.com/ldakhoa/tether/actions/runs/49617599947) passed. These runs predate E154–158. Hosted iOS tracked separately.

- E160 · Local P0-03, ed2983e7. Rebuilt both debug CLIs and the daemon and ran TETHER_TEST_IOS_LOGIN=1 bash Scripts/test-flow-live.sh ios-suite on a newly created iOS 26.3 test device. The shared daemon opened the test device set with the new shared lock. Cold native launch, signed markers, camera, reinstall, Watch, report and verified test device deletion passed. Suite 36.79 s. This does not exercise a dedicated simulator boot or hosted iOS 26.5.

- E161 · Hosted [iOS 26.5 at 64254f74](https://github.com/ldakhoa/tether/actions/runs/49617599942/job/152803767465). Four fixture tests passed, daemon built with devicectl fallback, contention and frame passed. One loopback sample 589×1280 took 57.97 ms request to grant and 686.72 ms grant to PNG. The cold suite failed after 260.80 s with simctl terminate exceeding its 30 s deadline. This command follows successful marker verification. The phase and root cause of slowness remain unknown. No cold suite pass. The separate stopped worker test passed in 9.155 s.

- E162 · Local 5c177a7b. All six probe tests passed including a simulated lost termination reply and exhausted overall budget. The signed iOS fixture now allows up to 120 s per command within one 480 s budget and reports only known phases and elapsed milliseconds. No command retries. iOS 26.3 suite passed in 36.93 s with verified deletion. Thirteen command timings included 6,564 ms for first install and 264, 247 and 149 ms for termination. These local values do not explain E161 on the hosted VM.

- E163 · Local macOS · 32729ae3, ba4fec81, 3c42484c. FleetWorkerPool.swift reserves private numbered slots before provisioning, shared across participating daemon processes. Of 64 concurrent requests only slots 1, 3 and 16 succeeded. Separate processes using one slot and stopped Android guests showed refusal before provisioning, reuse after SIGTERM retirement and quarantine after SIGKILL. Directory replacement, duplicate release and nonempty marker covered. Daemon 120 passed, 3 skipped (physical browser, network replay, clipboard), CLI library 351 passed, fmt, strict CLI Clippy and debug builds passed. Static opt-in local cap only. Early errors after reservation can require manual inspection.

- E164 · Local d607f534 harness with 3c42484c debug builds. Android 15 android-suite with LOGIN, WORKER, WARM and REPLENISH enabled passed in 125 s. One slot served two native jobs and one queued YAML flow across three fresh AVDs. Login survived app restart but neither token nor key reached the replacement. Checked reservation IDs, live markers, retirement and stop during warmup and active lease. Separately 7bdf791e checks pasteboard and capacity before reservation while retaining later checks. Injected refusal left the last slot free. Daemon 121 passed, same three skips as E163. No live private iOS boot or multi-Mac evidence.

- E165 · Local 37798c1e and f31dbf79. Optional doctor worker --pool-slot checks the specific occupancy marker even with an empty worker directory. Unrelated slot occupied, missing directory, dangling marker, symlink, permissions and invalid numbers covered. Rust Fleet CLI 52 passed, strict Clippy and fmt passed. Daemon 121 passed and three skipped as E163. With TETHER_TEST_FLEET_CLI set, the real CLI reported occupied for active and killed stopped Android workers and clear after SIGTERM cleanup. This read-only snapshot cannot establish generation ownership or process exit.

- E166 · Hosted cec6c761 · [Core](https://github.com/ldakhoa/tether/actions/runs/49623067499) passed with 2,202 macOS, 250 Linux hub and protocol and 134 Linux standalone tests. Counts overlap. Both platforms skipped the manual history benchmark. macOS passed the unconfirmed final release regression from E154. [Docker](https://github.com/ldakhoa/tether/actions/runs/49623067470) passed fresh-volume setup, Web Remote and authenticated Watch. Both runs predate the new worker pool.

- E167 · Local 9e0fe230 · actionlint passed. The expanded hosted configuration ran locally with 3 Python and 20 Node passes. Swift filter ran 4 pool tests and 1 stopped private iOS 26.3 provisioning and CLI test. The separate Android live test in the same file was skipped without its image environment variable. E165 covers that test locally. Hosted results pending.

- E168 · Local 6c2f267e harness with 0823f94b binaries. Two starts refused at warning pressure after idle retirement. Added a bounded pre-start wait for warning pressure with immediate critical and unknown refusal. All 22 Node fixture tests passed. Third run passed in 155.77 s with no wait. Two Android 15 guests held separate pool slots, pinned contention selected the allowed alternative, the second Watch survived first retirement and both private homes and markers cleared. Signed login and replacement checks passed. [Three windows](WATCH-MEASUREMENTS.md#two-local-pool-slots-16-december-2026) all showed warning pressure. One Mac only.

- E169 · Hosted [iOS 26.5 at cec6c761](https://github.com/ldakhoa/tether/actions/runs/49623067533/job/152823342627). Six fixture tests, build with devicectl fallback, pinned contention, owner loss and frame passed. One 589×1280 loopback PNG took 47.58 ms request to grant and 522.95 ms grant to PNG. The signed cold suite failed at 277.25 s. Launch completed in 115.685 s. CLI exited 2 during seed termination without reporting its result or a command timeout. Cause unknown. Stopped simulator provisioning and retirement passed in 6.75 s. Recheck on hosted macOS.

- E170 · Local 3c8c3bca and 39127439. Strict Clippy and 143 Rust CLI/client tests passed including proof timeout, transport loss and cancellation. All 24 Node fixture tests passed including redaction. Ownership deadline remains 5 s with no replay. CLI diagnostic categories now accompany the last probe phase. Rebuilt Fleet CLI passed the signed iOS 26.3 suite in 37.42 s with first launch 1.44 s, seed termination 257 ms and verified simulator deletion. This does not explain or resolve E169.

- E171 · Local b10ea4d0. At a49b56f5 a fake hub revoked the claim at child exit but acknowledged disconnect. The real CLI returned 0 and published passed. Now the CLI requests a fresh proof of the same booted device and ownership after child exit and before video retrieval. Refusal publishes an aborted environment failure without JUnit or video upload. Regression covers exit 0 becoming 2, exit 17 preserved, single execution and confirmed disconnect. All 144 Fleet CLI and client tests and strict Clippy passed. Verification has its own five-second limit after child exit. No claim of live takeover reproduction.

- E172 · Hosted a49b56f5 · [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49628918914) built and ran 144 tests on Node 24 with zero skips. GitHub warned that setup-node v4 still targets the deprecated Node 20 action runtime. [Image](https://github.com/ldakhoa/tether/actions/runs/49628918936) passed fresh-volume setup, Web Remote and authenticated Watch. These precede E171.

- E173 · dad82760, CI configuration following E172. Verified the pinned action declares node24, accepts the existing npm lockfile option and supports disabling automatic caching. Preserved Node 24 and 26 test matrices, with explicit npm caching only on dashboard. Local actionlint passed on all four workflows. Hosted migration pending, self-hosted devices still gated.

- E174 · Local 7f48f5e9. A synthetic reservation released before the first ticket deadline stranded a free device for over a second when that ticket never resumed. Followers for that device now wake on release and check expiry independently under the same grant mutex. Regression passed in 0.11 s. Full hub and protocol tests passed 253 with the manual history benchmark ignored. Includes 1,024 rotating grants and expired budget checks. Workspace fmt and strict hub and protocol Clippy passed. The per-device wakeup cost under sustained contention remains unmeasured.

- E175 · [Hosted Core](https://github.com/ldakhoa/tether/actions/runs/49628918921) at a49b56f5 passed 2,204 on macOS, 250 Linux hub and protocol and 136 Linux standalone tests with overlap. Both platforms ignored the manual history benchmark. Slot doctor and proof timeout classification passed on both. These precede E171 and E174. Separately the b10ea4d0 Fleet CLI passed the signed cold iOS 26.3 suite locally in 39.35 s, including fresh and retained state, final proof, JUnit, Watch and confirmed test simulator deletion. No dedicated iOS boot.

- E176 · Local debug build through 7f48f5e9 · android-suite with TETHER_TEST_FLEET_WORKER, TETHER_TEST_FLEET_WARM, TETHER_TEST_FLEET_LOGIN and TETHER_TEST_WORKER_LEASE_EXPIRY all set to 1 passed in 113.55 s. Boot samples 16,550, 15,480, 14,900 and 16,013 ms. Signed login survived restart, old token excluded after policy restart and replacement had no login token or key. A separate 10 s lease expired during one native command. CLI exited 2, child gone, report aborted with environment failure, Watch retired and private device removed. E171 remains a simulated exit race. First scheduled build stopped while waiting on memory pressure before Android provisioning, excluded from test counts.

- E177 · All 27 local demo integration tests passed in 57.53 s with zero skips. A real hub and CLI processes plus Chrome covered two browser accounts competing with MCP and queued CI, revoked and sibling credentials, cancellation, queue expiry, pinned selection and alternate and cold grants. Demo Macs on one machine. No physical multi-host evidence.

- E178 · [Hosted iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49628919219/job/152844296153) at a49b56f5 passed pinned contention, owner loss, retired Watch and successor release. One loopback MCP and WS sample took 16.40 ms to grant and 738.89 ms to the first 589×1280 PNG. Signed cold suite passed in 241.49 s including sandbox, Keychain, camera, reinstall, Watch and JUnit. First launch 29,612 ms and termination 67,098 ms. Both simulator removals confirmed. Four pool tests and one stopped private simulator test passed. Android daemon test skipped. No private iOS boot. E169 remains unexplained and this run predates E171, E173 and E174.

- E179 · Local pooled worker generation record. Verified the logged UUID while a real daemon held a stopped Android 15 guest and after SIGKILL of its successor. The original state no longer matched the reused slot. Missing and oversized attributes, directory swaps, copied records, malformed bytes and sensitive strings covered. Mac daemon 122 passed, 3 skipped (clipboard, network replay and physical browser). Fleet CLI 54 passed including macOS metadata checks, strict Clippy and fmt. Requires local xattrs. Identity assists diagnosis only. No proof of guest exit or automatic orphan deletion.

- E180 · Reproduced a stopped Android 15 daemon restart consuming a second slot after SIGKILL. Now a stale home fails before reservation, the original stays quarantined and an independent daemon can acquire and retire in slot 2. Fake iOS catalog and unlisted UUID checks also reject before reservation. Local daemon with warnings as errors passed 122, skipped 3 (physical browser, clipboard, network replay). Includes stopped private iOS lifecycle. No guest boot in this regression. A crash between reservation and writing guest state still needs separate recovery coverage.

- E181 · Before 6fd45229, dropping an unretired slot 16 reservation before provider setup and renaming the state directory allowed that same directory to take slot 1. The test failed both rejection and spare capacity checks. A full pool scan now rejects this restart and accepts a different state. dd4c8f8e publishes generation metadata by exclusive rename and leaves interrupted preparation untouched. Local daemon 124 passed with warnings as errors, including 64 contenders, a staged directory fixture, stopped iOS and Android lifecycle and real stopped Android SIGKILL. Clipboard, physical browser and network replay skipped. The pre-guest interruption is simulated by dropping descriptors. No power-loss guarantee or cross-pool tracking.

- E182 · Hosted 0d8e96e9 [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49635521252) built and ran 144 tests with zero skipped. [Image](https://github.com/ldakhoa/tether/actions/runs/49635521495) passed clean build, nonroot assets, fresh-volume setup, Web Remote and authenticated Watch. These workflows do not exercise the Mac allocator.

- E183 · Two local warm Android 15 runs on one M5 Pro. Replenishment (123.36 s) retired three generations for two native jobs and a queued flow in one slot. Pair (138.06 s) rejected a pinned busy claim, granted an alternate and served Watch on the surviving guest after independent retirement. Both slots ended empty. Signed session persisted through app restart and was absent on the replacement in each run. Only the second run changed accounts and excluded the earlier token. Warning pressure in 11 of 11 simultaneous Watch samples. No multi-Mac, hosted Android or safe density claim.

- E184 · Hosted 0d8e96e9 [Core](https://github.com/ldakhoa/tether/actions/runs/49635521315) passed format, Clippy and tests. Summed per-job Rust results were 2,207 macOS, 251 Linux hub and protocol, 136 Linux standalone. Coverage overlaps across jobs. Both hub runs ignored the manual monthly history benchmark. No simulator or emulator evidence from this workflow.

- E185 · Local default-set iPhone 17, FLOW_IOS=26-3 TETHER_TEST_FLEET_RACE=1 bash Scripts/test-flow-live.sh ios-frame. Pinned contention, killing the winning MCP client, retiring its Watch and releasing the successor passed. One 589×1280 loopback PNG took 3.60 ms request to grant and 257.17 ms grant to PNG. Node test 6.55 s excludes the memory pressure wait and simulator boot. Removal verified. Does not resolve the hosted failure at 0d8e96e9 or test a private CI simulator.

- E186 · Hosted [iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49635521303/job/152867975262) failed in initial loopback hub readiness before Watch. No evidence of a frame or claim in that step. The separate signed cold suite passed in 260.32 s including 91.21 s for first terminate. Both test simulators were removed. Five pool tests and one stopped simulator lifecycle passed, Android skipped. 2492f48f waits on complete stderr lines with explicit early exit and signal handling. Live hub startup gets 90 s instead of 120 polls at nominal 100 ms, other startup gets 12 s. Frame checks unchanged. Local 27 fixture tests and one real hub with demo queue passed. Underlying hosted delay unknown. Hosted verification required.

- E187 · Reproduced a loopback upgrade refusal when a listed candidate was missing but a second revision was still authorized. The automatic mode now admits only exact surviving pairs, preserves order and counts all submitted candidates toward the bound. The integration test verifies one Mac claim, rejection for an excluded token and strict rejection for explicit lists. Unit tests cover duplicates, malformed fields, stale revisions, no survivors and overflow. Local strict Clippy and fmt, 399 Rust tests across hub, hub link, Fleet CLI and client passed, manual monthly benchmark ignored. A stripped header or older server retains strict behavior. No admission of new inventory after submission. No live multi-Mac validation.

- E188 · Eleven selected Scripts/test-flow-fleet.mjs scenarios passed in 22.51 s without skips. Covered parallel selection, pinned contention, cancellation, empty inventory, cold admission, sibling removal, expiry, per-account limits, revocation, role demotion and hub or host loss. Real processes with demo devices on one Mac. The disappearing candidate before HTTP upgrade was exercised in E187 with the Rust dialer. These demo scenarios did not inject that timing window.

- E189 · At b2a729bf a queued CLI job exited 2 on sole demo host loss before dispatch. The hub now reports queue_invalidated only for automatic tickets lost before circuit opening. No ticket or identity is granted for a token outside the pool. The client refreshes under the original discovery budget and filters, excludes sibling groups and rejects each retired session/revision pair. Real CLI and hub with demo devices verified one cancellation, one expiry and a successful claim on the same session ID at a new revision. A stalled fake Mac lost its revision after entering claim, the stream closed without a rediscovery reply and a second Mac received zero claims. Strict Clippy, formatting and 400 local Rust tests passed with the manual benchmark ignored. Rebuilt debug binaries passed 12 selected integration cases with no skips in 24.53 s. Whole-second wire wait still rounds up. No multi-Mac hardware evidence.

- E190 · Reproduced a third Mac claim when the current owner released after 450 ms with 250 ms remaining and wait=1. The runner now deducts discovery and transport setup, the hub takes the smaller of the whole-second query and remaining milliseconds measured from HTTP handler entry. Two Mac claims after the fix, late request expired. Tested malformed, duplicate and overlong headers, legacy waits and TLS stalling. Local strict Clippy and fmt passed, 402 Rust tests passed, manual monthly benchmark ignored. 12 demo integrations passed in 24.02 s. A relative deadline excludes in-flight request latency and proxy buffering. Older hubs still use rounded seconds.

- E191 · Local TETHER_TEST_FLEET_HTTPS=1 and TETHER_TEST_FLEET_RACE=1. iPhone 17 iOS 26.3 and Pixel 5 Android 15 passed certificate replacement, QA sign-in, expired WSS queue while held (250 ms budget, 15 s query), owner loss, independent successor and WSS grant and release. HTTPS inspection refused during QA control and succeeded after release. Single loopback MCP grant and Caddy Watch PNG samples in ms were 10.21 and 262.41 on iOS, 2.31 and 240.32 on Android. Test simulator removal verified, emulator process exited. The repository runners API returned zero and repository TETHER_DEVICE_CI variable lookup returned 404. No hosted Android, ACME or two-Mac evidence.

- E192 · Local CI and L5–6 · 89a47e97. With runtime unset the old Swift filter exited successfully and reported nine tests including skipped iOS and Android live suites. The verifier rejected that XML. The exact updated workflow step on iOS 26.3 verified seven pool tests, thirteen ownership tests and one stopped private simulator create/retire test by name. Five verifier tests and actionlint passed. No private boot or clean-session inference. Hosted confirmation pending. Dashboard [49642513592](https://github.com/ldakhoa/tether/actions/runs/49642513592) at cae2af1e passed 144 with zero skips, before this change.

- E193 · L3 · 6d1130eb retains existing ticket futures while adding another authorized target. Local simulated hosts covered both release orders with a competing waiter, cancellation, stale index retention and expiry. No Mac open during queueing. Four-crate fmt, strict Clippy and 403 tests passed with one manual benchmark ignored, then hub Clippy and 22 circuit tests including the added cancellation and expiry test passed. Only the internal primitive supports additions so far. Separately, [hosted Core](https://github.com/ldakhoa/tether/actions/runs/49642513582) on cae2af1e passed 2,209 macOS, 253 Linux hub and 136 standalone Linux tests with overlapping coverage. Manual history benchmark ignored on both hub builds.

- E194 · L3–4 · Before 9dca04a9 and 485b4e24 a 10 s automatic request expired with an eligible new demo Mac while the original owner remained. Rebuilt debug CLI completed that same integration in 2.58 s total, with original owner still busy. All 14 selected demo integrations passed including standalone after an empty search, pin handling, revocation and reconnection. Local Rust fmt, strict Clippy and 404 tests passed, one manual benchmark ignored. Loopback pressure test covered empty, absent, duplicate and stalled responses without Mac claims. Only negotiated automatic groups with fewer than four submissions can grow. A lookup has 650 ms, the exchange has one second, and waiting starts another two-second interval only with over three seconds left. Slow WAN, full groups, recurrent replacements and sustained contention across independent Macs remain open.

- E195 · L3 and P1-04 · 72a30d54 local Caddy WSS. Disposable iPhone 17 Simulator 26.3 and Pixel 5 Android 15 each received a refresh prompt during a 4 s competing wait, sent null and expired while held. Separate 250 ms budget, owner loss, Watch retirement, handoff, release and admin checks passed. Simulator removal verified and test emulator exited. Loopback MCP grant and Caddy Watch PNG samples were 7.14/250.19 ms and 2.18/242.43 ms respectively. Single observations only. No cross-machine candidate addition or WAN estimate.

- E196 · P0-03 · fd702511. Local Pixel 5 API 35 emulator, signed probe on disposable workers. Both microphone and approximate location permissions denied on first install, granted on the seed worker and retained across a force-stop, denied with no token or key on the replacement. No audio capture or location read. Cold two-account run passed including previous-token exclusion after policy restart (54.66 s total). Warm same-account pair plus a queued third generation passed with all three retired (121.44 s). Other permissions, external accounts and hosted Android remain open.

- E197 · P0-02 · [Hosted iOS failure](https://github.com/ldakhoa/tether/actions/runs/49642513791/job/152892991290) on cae2af1e, Xcode 26.6 iOS 26.5. Frame and pinned contention passed (44.34 ms grant, 562.01 ms to PNG, one loopback sample). Cold suite failed on the first simctl launch at 120057 ms after successful install. Both test simulators were removed. Seven pool and one stopped private simulator test passed, Android case skipped. 7eabfa08 lets the first launch use up to 240 s of the unchanged 480 s probe budget without replay. All 28 local Node fixture tests passed, including simulated 180 s launch, budget clipping and no retry. Local iOS 26.3 signed cold suite passed in 33.98 s, first launch 1298 ms, simulator removal verified. The hosted delay remains unexplained and the change needs hosted verification.

- E198 · L6 and P1-02 · Local 3be27f10 and 6de9e260. Reproduced a second reservation on the same state after simulated process loss and renumbering slot 16 to 2. Recreating the old slot empty also made doctor incorrectly exit zero. The original state and marker now block startup in any numbered slot in that pool, even after moving just the marker. A different state can take the spare. Release and generation disclosure still require a complete match. Doctor CLI 54 passed with strict Clippy and formatting. Swift daemon with warnings as errors passed 125, skipped 3 (physical browser, live Android network and clipboard), including CLI cross-check, stopped iOS and stopped Android subprocess tests. Updated CI step verified 22 named tests locally. Five XML verifier tests passed. No automatic guest cleanup, no guarantee after metadata loss or removal from the pool.

- E199 · L6 · Local worker subprocess killed between a published reservation and provider mutation. Reacquired the state lock and checked both provider modes, the original generation via doctor, the empty spare slot refusal and preserved marker. Ten consecutive focused passes. Warnings-as-errors daemon run 126 passed and three skipped. The 23 named iOS CI cases verified in local XML, five verifier tests passed. Separate real Android 15 clipboard case passed in 32.17 s across two disposable workers. Network replay harness refused to start with another emulator present. That case and physical browser remain unverified here. Test subprocess exercised the production locks and pool, without a guest or a running hub.

- E200 · P0-04 and L6 · Local 8ccefd59 and cb174afd. SessionCleanupTests kills a child process during fake shutdown. A replacement manager using the same state denies the affected device while its sibling remains usable. Covered stale callbacks, expiry, failure, marker replacement and recovery after confirmed shutdown. swift test --package-path Packages/TetherRemote passed 390. make generate test-app DEBUG=1 JOBS=4 passed 809, skipped live emulator listing and fold. Daemon swift test with warnings as errors and stopped iOS and Android fixtures passed 126, skipped live network, physical browser and clipboard. docs/fleet.md details manual recovery. This cannot recover a crash before recording, changed state roots or storage failure. Live delayed shutdown remains open.
- Hosted 9dbeda96 · Core 49649174128, dashboard 49649174256 and hub image 49649174235 succeeded. [iOS job](https://github.com/ldakhoa/tether/actions/runs/49649174410/job/152916893050) cancelled before execution due to hosted arm64 capacity. No result for the new cold launch deadline.

- E201 · P0-04 · Local 4ede03dd with 0c68a5bf debug binaries. make test-flow-fleet DEBUG=1 JOBS=4 passed three simulator retirement fixture tests and 56 Node cases. Both silent video cases skipped for disk reserve. With the demo daemon stopped, seeded one empty shutdown marker in its temporary state. After restart the hub reported unavailable, a pinned CLI flow failed with exit 2, MCP denied the tablet and the neighboring phone served a UI tree. Stopped the daemon and removed only that marker. After another restart a stale revision failed, a fresh pinned flow ran and the marker directory for that device was absent after release. This exercises recovery with synthetic inventory and a staged marker. See E200 for process death during fake shutdown.

- E202 · P0-04 and P1-02 · 57b2a2fb on 0c68a5bf binaries. Local TETHER_TEST_SUITE_TIMEOUT=1 TETHER_TEST_IOS_LOGIN=1 FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-suite passed on a disposable iPhone 17. Hub idle shutdown, empty shared marker directory and native Shutdown for the same UDID confirmed 29.963 s after test start and again at 42.769 s following a hung command. These are cumulative checkpoints, not shutdown durations. Verified simulator removal. Login, Keychain and camera state survived reinstall as expected on shared devices. Android shared cold shutdown check pending. The two E201 video skips passed separately with TMPDIR on a disposable 2 GiB HFS+ sparse image using the unchanged reserve policy, then ejected and removed. Hosted 0c68a5bf dashboard 49652602378 and hub image 49652602604 passed. No hosted native result inferred.

- E203 · P0-04 · Local f8088012 with 0c68a5bf binaries. Two cold iOS 26.3 runs on separate disposable iPhone 17 simulators observed refusal during shutdown. The second used TETHER_TEST_SHUTDOWN_RACE=1 TETHER_TEST_SUITE_TIMEOUT=1 FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-suite. The hub showed no busy owner and state unavailable. An MCP client with a second token pinned the current revision and received already in use while the exact marker still existed. Verified native shutdown and empty journal after both the normal and timed out command. Verified simulator removal. Demo restart test passed again with the specific refusal asserted. This covers a naturally occurring shutdown window, not deliberate native process loss.

- E204 · P0-04 · Local 66b250c5 with 0c68a5bf binaries. TETHER_TEST_SHUTDOWN_RACE=1 TETHER_TEST_SUITE_TIMEOUT=1 FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite passed on a disposable Pixel 5 AVD. The second token received already in use during unowned shutdown. Confirmed the exact daemon child PID against the AVD discovery record before each release. Both processes exited and the shared shutdown directory was empty by the native checks at 21.314 s and 28.142 s from test start. An unrelated emulator remained running. Does not demonstrate Android daemon death during cleanup.

- E205 · P0-04 and P1-02 · Local 19422e70 with 0c68a5bf binaries. Ran each E203 and E204 suite with TETHER_TEST_SHUTDOWN_LOSS=1 replacing the race flag. Initial iOS drill stopped before manual recovery because CoreSimulator still reported Shutting Down. The revised drill waits for verified stop while retaining quarantine. Fresh iOS 26.3 (31.90 s) and Android 15 (26.10 s) runs passed. Killed only the test daemon during a pending native shutdown after the original CLI exited zero. A new daemon using the same temporary state rejected the current revision both at reconnect and after native shutdown. Stopped it, verified the guest was down again, removed that exact empty marker and started a third daemon. The second job reached its command, timed out, reported aborted and shut down. This is same-host manual recovery, not automatic reconciliation, storage loss, a pre-marker crash or a physical host reboot.

- E206 · P0-04 and CI · 2c88987d adds two separate recovery drills in fleet-devices.yml with the existing dedicated runner and default-branch restrictions. actionlint passed. Local Node 24.22.3 repeated E205 on iOS 26.3 with the login fixture (47.01 s) and Android 15 (29.14 s). Both passed, along with the two isolated demo restart cases. Dedicated CI has not run. Hosted 0c68a5bf dashboard and Docker passed (E202). Core Linux client 152929196056 and hub 152929195598 passed. [Core macOS](https://github.com/ldakhoa/tether/actions/runs/49652602629/job/152929196027) and [iOS](https://github.com/ldakhoa/tether/actions/runs/49652602510/job/152929195671) were never acquired due to hosted macOS ARM64 capacity. Both workflows concluded failure after 15 min 2 s without those jobs executing.

- E207 · P0-04 and P1-02 · Local d537f8e7 with new Swift tests reproduced a missing marker before dispatch. A child killed immediately after named boot admission left the next manager able to accept the same device. At bf3995c9 named shared starts now require exclusive marker creation before returning permission. Cold holds keep the marker through handoff, repeat starts and release, even when inventory lags. Warm restarts clear on the matching callback without powering off a developer device. Conflicting markers prevent dispatch. swift test --package-path Packages/TetherRemote -j 4 passed 395 tests, including SIGKILL, direct and queued grants, wrong owner, repeat start, collision, expiry and early release. The marker does not span different state directories or guard browser and anonymous local boot before shutdown. See docs/fleet.md.

- E208 · P0-04 and P1-02 · Local 030019e2 and bf3995c9 debug binaries. TETHER_TEST_SHARED_BOOT_LOSS=1 with bash Scripts/test-flow-live.sh ios-suite and android-suite passed sequentially on iOS 26.3 and Android 15 using Node 24.22.3. Initial Android attempt missed the boot window by waiting for a hub booting snapshot. The revised test verifies the marker, busy hold, pending command and native launch (CoreSimulator Booting for the exact UDID or the matching QEMU child and AVD identity). SIGKILL removed only the test daemon. Replacement inventory refused a second token and the CLI exited 2, reported an aborted environment failure with cleanup unconfirmed, and never dispatched the command. These tests leave disposal to the isolated harness. Browser boot and automated recovery remain open.

- E209 · P0-04 · Local c4d225e7 binds direct browser boot and start-capable tool admission to the original access grant. Verify the grant and connection again after queue waits. Persistent browser starts on joined Macs share cold and warm release handling. Swift TetherRemote passed 397 including revoked grant with unchanged session ID, early browser release, stale tab grant, warm and cold restart-manager checks. Daemon tests with warnings as errors passed 126 and skipped three live cases (clipboard, physical browser and Android network). No actual browser boot exercised here. Before the browser change the E205 shutdown loss regression on bf3995c9 with 030019e2 fixtures passed iOS 26.3 signed login (45.49 s) and Android 15 (27.02 s) on Node 24.22.3. 9bd23cf5 adds independent boot interruption checks to the existing gated self-hosted workflow. actionlint passed, dedicated execution pending.

- E210 · P0-04 and UX · Local 96e71e18 on c4d225e7 host code. With agent-browser on PATH and Google Chrome, TETHER_TEST_FLEET_BROWSER=1 node --test --test-name-pattern="browser cold boot|two browser accounts|shared shutdown|reconnecting a Mac" Scripts/test-flow-fleet.mjs passed 4 on Node 24.22.3. Temporary QA account opened Fake iPad, clicked Start, saw the owned canvas, retained its session ID, busy hold and marker through reload, then ended the session. Hub confirmed idle shutdown and the marker cleared. Real browser and loopback hub with synthetic inventory. Native-device browser crash recovery remains unverified. Hosted d537f8e7 dashboard 49655648945, Docker 49655648908 and both Linux Core jobs passed. GitHub could not acquire macOS ARM64 runners for Core 152940159604 and iOS 152940158597. Both workflows concluded failure after 15 min 2 s without those jobs running.

- E211 · P0-03 and P1-01 · Before 74ad7980 a local loopback Action test requesting single_use attempted a shared worker. The composite Action now checks worker-policy and queue-seconds before upload, passes restrictions to the CLI and retains any and zero wait by default. Local bash -n and shellcheck passed. Python action tests with the debug CLI passed 11 including ineligible shared workers, missing revision, a later eligible worker pinned to its generation and timeout without relaxing policy. Isolation applies per lease. Files and retries on the same lease can share state. See ececcfc7 for separate invocations and dedicated hub policy. No hosted device claim.

- E212 · Hosted PR checks for 82c268aa · [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49658889016) passed all 144 tests with no skips. [Hub image](https://github.com/ldakhoa/tether/actions/runs/49658889015) passed clean build, nonroot execution, packaged assets, setup on a new volume, Web Remote and authenticated watch. These checks predate the Action worker inputs.

- E213 · Local 8558dc0c · Android API 35 arm64 Google APIs, Node 24.22.3, Java 25. Run docs/fleet-cli.md three-generation command with TETHER_TEST_FLEET_ACTION=1. Passed in 120.63 s. Signed login survived process restart on the first guest. Replacement lacked its token and key. Third job used the Run flows script against loopback with a generated APK and single_use while offline between workers. Verified run and build IDs, Android platform, CI commit, JSON, JUnit, nonempty summary, no token or origin in step output and retirement of all three guests. actionlint passed. The same account ran both native jobs. No hosted Android, full composite Action installation, real application or iOS inference.

- E214 · P0-03 · At 5dec62f5 four fake-provider assertions reproduced admission, boot and session open despite extra unlisted UUID storage. c6627c89 requires exactly the expected directory owned by this user, checks without following symlinks, and keeps shutdown and retirement available. Extra storage blocks final release. Local iOS 26.3 checked stopped provisioning, storage validation and retirement. Workflow verifier required and found 14 ownership, 9 pool and 1 live simulator passes. Five verifier tests passed. Extra directory and symlink cases are fake tests. Same-UUID directory replacement and private boot remain unverified.

- E215 · Local 208823ab · After creation the daemon pins the simulator directory with an open descriptor. A fake same-UUID replacement was hidden, denied a warm claim and could not be rebound or deleted. The cleanup marker remained. Workflow XML confirmed 15 ownership, 9 pool and 1 stopped iOS 26.3 lifecycle pass including binding and deletion. Python verifier passed 5. Full local warnings-as-errors daemon run had 124 passes and 7 skipped tests of 131, including the separate stopped case. Boundary checks cannot prevent concurrent changes inside a provider operation. No private guest boot or developer settings change.

- E216 · [Hosted Core](https://github.com/ldakhoa/tether/actions/runs/49658888983) at 82c268aa succeeded. Rust test logs by job show 2213 passed and 1 ignored for Format, Clippy and tests, 257 passed and 1 ignored for Linux hub and protocol, 136 passed for Linux standalone client. Linux Action loopback passed 7 before the new policy inputs. No inference about subsequent local commits.

- E217 · Local b18891d2 · make standalone-cli fleet-cli DEBUG=1 JOBS=4 followed by TETHER_TEST_SHUTDOWN_LOSS=1 TETHER_TEST_SUITE_TIMEOUT=1 TETHER_TEST_IOS_LOGIN=1 FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-suite passed in 50.12 s on Node 24.22.3. Sandbox, Keychain and camera state retained on reinstall. Pinned claim refused during shutdown, replacement denied after SIGKILL. Verified native stop before manual recovery, timeout shutdown, cleared markers and removal of the disposable test simulator. Separate daemon run with warnings as errors, CLI doctor, iOS 26.3 and Android API 35 arm64 images had 128 passes, 3 skips (clipboard, physical browser and network replay). Includes stopped provisioning and contention, no private iOS boot.

- E218 · [Hosted iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49658888993/job/152951771566) passed on 82c268aa. Pinned contention, owner loss, retired Watch and successor release verified. One loopback MCP + WS sample reached grant in 100.73 ms and first 589×1280 PNG 891.26 ms later. Cold suite passed in 328.97 s including synthetic sandbox, Keychain, camera, reinstall, native identity, Watch and JUnit. First launch 72.906 s did not exercise the extended 120–240 s window. First terminate 105.303 s is close to the 120 s limit. Both test simulators removed. XML confirmed 13 ownership, 9 pool and 1 stopped private simulator pass. Does not establish consistent performance, private boot, or coverage of c6627c89 and 208823ab.

- E219 · P0-03 · New ios-private-suite requires two separate control accounts, distinct devices and sessions in one dedicated set, clean first launch, retained synthetic Keychain, file and camera state within each lease, authenticated Watch, contender refusal, JUnit and both retirements. GitHub-hosted disposable VM only sets pasteboard sync off. Local iOS 26.3 stopped custom set matched the private inventory and was removed. Node fixtures passed 31 including wrong paths, marker loss and command scoping. Shared ios-suite with login checks passed in 34.49 s. Private suite correctly refused local sync-on twice before boot. Bash syntax, ShellCheck at warning severity and actionlint passed. No positive private boot result yet, no clipboard content or network claims. Dashboard and image passed on 022094f8 before the new test.

- E220 · L3–4 / P1-01 · A 10 s job timed out at 6b0bc288 with four busy demo Macs and a fifth compatible Mac online. New automatic runners and hubs jointly allow up to four additional distinct immediate reservations. They join no extra queues. One grant wins, original tickets take priority and the dispatch deadline stays fixed. Full five-demo-host test on local debug builds passed in 2.94 s with the fifth idle on arrival and 5.05 s when initially busy then released. These are total test times. All four owners retained control. 15 focused Node tests passed without skips. Two unrelated video cases in an earlier broader run skipped for disk reserve. Rust four-crate fmt and strict Clippy passed, 406 tests passed with one history benchmark ignored. Includes earlier waiters, expiry, original priority, stale probes and header limits. No independent hardware, sustained stress, slow WAN or guarantee of new supply beyond eight submissions.

- E221 · L3 · Local deterministic scheduler stress on a7c0e74d with four simulated hosts, eight accounts and 32 four-device groups. Kept 128 positions occupied through 1,024 releases, 146 group cancellations and 1,024 overflow refusals, polling newest first. Observed 130, 128, 126, 131, 130, 127, 126 and 126 grants per account. Longest served ticket waited 32 releases. Per-account FIFO held, no residual tickets, all four devices reusable and no Mac calls. Strict Clippy passed. These are scheduling units in a controlled sequence, not network latency or a general fairness bound.

- E222 · [Hosted Core](https://github.com/ldakhoa/tether/actions/runs/49664953075) on 6b0bc288 passed. Format, Clippy and tests reported 2,213 Rust passes and 1 ignored, Linux standalone 136 passes, Linux hub and protocol 257 passes and 1 ignored. Overlapping suites. Linux loopback Action passed 11 including disposable policy and queue inputs. [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49664953033) passed 144 with zero skipped. [Docker image](https://github.com/ldakhoa/tether/actions/runs/49664953072) passed. These jobs predate E220–221 and do not exercise a hosted Android device.

- E223 · PERF · Local debug builds at 6cd8216a with the c3fb37cf harness, Node 26.8.1 and Caddy 2.10.0. Four 10-tap trials succeeded with 0 and 50 ms one-way delay between Mac daemon and hub. The first 100-tap Android 15 trial with variable gaps (bdf0a7f0) failed waiting for red. A separate new emulator with 8ad4c59d reproduced a missing red image after tap one with no matching click in the app log. Both failures preceded further taps and neither command was replayed. The first short gap was 251 ms. No proof of the exact loss point. Seven timing tests passed including missing diagnostic, no replay and variable cadence. Do not count failed trials as successful samples.

- E224 · PERF · Local M5 Pro, 24 GiB, Caddy WSS. After Android focus and animation readiness checks, 100 taps per configuration completed on Pixel 5 API 35 and iPhone 17 simulator 26.3. Tap to Watch PNG p50/p95/p99 ms direct daemon link vs 50 ms injected delay per direction. Android 208.33/301.35/308.79 vs 281.88/362.90/395.48. iOS 119.24/238.76/277.04 vs 313.29/412.46/429.40. Eight complete leases including short trials, two failed long trials reported separately at E223. 35 Node fixtures passed. This is one loopback host and one active user at a time. Browser paint, streaming H.264, density and physical WAN remain open.

- E225 · Hosted [iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49664953048/job/152973390658) at 6b0bc288 failed. 31 fixture tests, authenticated Watch with contention and successor, and 15 slot + 9 pool + 1 live stopped provisioning tests passed. One loopback sample measured 158.58 ms request to grant and 700.51 ms grant to 589×1280 PNG. Shared cold launch took 139.678 s. At terminate seed the CLI reported ownership proof timeout at 346.025 s and unconfirmed release. Private suite lost its connection at 205.926 s before checking the assigned device. No evidence yet of the specific layer responsible or of private cross-account isolation. Require both suites through teardown.

- E226 · df5da4ff addresses a deadline mismatch found investigating E225. CoreSimulator bootstatus alone permits 300 s. Only boot_device now allows 360 s total at the Mac, 375 s for the hub to receive a reply header and 400 s at Flow and MCP clients. Ownership checks, cancellation and no replay remain mandatory. Local fmt and strict Clippy passed, four Rust crates passed 408 with one ignored benchmark, then 79 hub-link tests passed including a new paused-clock test for completion after 301 s, revocation and stalled boot release. This does not establish the cause of either hosted failure. Recheck both suites, including native ownership proof and teardown.

- E227 · 3cfbfdfa extends P1-02. Dropping the channel after boot dispatch reproduced a generic connection error and an aborted preparation with cleanup unconfirmed. The CLI now identifies the unknown boot outcome explicitly, and the hosted harness recognizes the exact redacted label. A second test withholds a proof reply during a live child command. The driver PID disappears, one start is recorded, no video is collected, the run is aborted as an environment failure and release remains unconfirmed. Seven external CLI tests and 35 Node fixture tests passed locally, plus fmt and strict Clippy. Fake hub and ADB only. The hosted fault source and real device retirement still require separate proof.

- E228 · Rebuilt debug standalone and fleet-cli with JOBS=4 at fa7bb791. TETHER_TEST_IOS_LOGIN=1 FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-suite passed 1/1 in 37.262 s, no skips. Seed launch 1.296 s and terminate 0.268 s. App sandbox, Keychain and camera checked fresh and persisted across reinstall within the lease. Shutdown confirmed with no pending marker and simulator removal verified. This default-set test cannot prove two private users are isolated. Separately 23d288c3 hosted [dashboard](https://github.com/ldakhoa/tether/actions/runs/49670749518), [image](https://github.com/ldakhoa/tether/actions/runs/49670749636) and both [Linux jobs](https://github.com/ldakhoa/tether/actions/runs/49670749521) passed. macOS jobs still queued at observation.

- E229 · P0-03 · 9f4165cb requires an empty general pasteboard on first launch in each private iOS lease, then presence of a local-only synthetic type on resume and reinstall. Checks metadata only. Only the private path requests this receipt, after verifying sync off before each launch. Local strict simulator build and codesign verification passed. 44 fixture tests passed including stale markers, missing receipts, deadline and sync changes. Shared iOS 26.3 regression passed 1/1 in 34.503 s with simulator removal. Local private suite refused as expected before provisioning with Simulator sync on. Preference stayed on. No positive private pasteboard or network isolation evidence yet. Require both private leases on a dedicated Mac with sync off.

- E230 · [Hosted iOS](https://github.com/ldakhoa/tether/actions/runs/49671807177/job/152997648055) at f2c32664 failed the delayed echo assertion. No device step ran. Locally the original 1 MiB echo returned 0 bytes 8/8 on Node 26.15.0 while 60/60 passed on 26.8.1. 9edc7f1b keeps the opposite socket direction writable through EOF. Four transport tests including upstream FIN with 2 MiB reply and refused connection passed 50 iterations on each version. All 46 fixture tests passed on both. Node 26.15.0 local iOS 26.3 ios-frame with Caddy WSS, 50 ms per direction and ten taps passed, including admin denial during QA control and access after release. One sample 569.35 ms to grant and 2646.72 ms to first PNG. Simulator removal verified. Hosted rerun required.

- E231 · 14811b2e · BrowserSimulatorNetwork.prepareReplay returned success without a local lease even after a lost offline request. Reproduced with a fake filter reporting occupied. When network control is enabled, require a fresh online read before replay without a local lease. A concurrent change, revoked permission, unavailable channel or another owner stops preparation. Local Swift BrowserSimulatorNetworkTests and EmulatorNetworkRecoveryTests passed 27, Node 26.15.0 web replay, network and offline tests passed 77. TETHER_TEST_FILTER_ROOT=1 with Scripts/with-simulator.sh and a disposable iPhone 17 on iOS 26.3 passed all 10 TetherNetworkFilter tests including real launchd_sim identification. Device removed. No signed filter installed, packet blocking or established socket recovery verified.

- E232 · fa277116 · Local filesystem regression reproduced removal of .tether-pending with a renamed simulator directory still holding a synthetic file, despite deleting a replacement at the original path. Fleet now requires a macOS deletion event on the original open directory, an acknowledged provider delete, fresh empty inventory and storage checks. An initial immediate check failed with a real stopped iOS 26.3 simulator because the event had not arrived. The daemon waits up to ten seconds, without replaying deletion. Cancellation retains the marker and retry only confirms cleanup. Five consecutive local runs verified all 17 ownership, 9 pool and 1 live stopped-provisioning cases per XML report (live case 0.633–0.645 s). Five Python verifier tests passed. This proves directory removal, not secure erasure of backups or snapshots. A booted private lease and hosted rerun remain outstanding.

- E233 · 35cf5998 · Local slot test with an acknowledged delete, empty inventory and a moved directory kept the cleanup marker through the full ten-second timeout. Cancellation and timeout both permitted confirmation only after the original directory disappeared. The fake rejects a second delete. Both variants passed in 10.092 s. XML verifier required 17 ownership, 9 pool and 1 live stopped simulator test, all passed. Five verifier tests passed. Earlier warnings-as-errors daemon regression on d9a78479 passed with stopped Android API 35 and iOS 26.3 provisioning. Physical browser control, Android clipboard and Android network replay skipped in that run.

- E234 · bd6256e1 · Seven malformed string preferences reproduced unsafe write permission in fake SimulatorClipboardTests. Missing, unrecognized or unsynchronized preferences now block dedicated simulator use and clipboard writes. Explicit false, zero and NO remain supported. No Mac preference changed. d3c94aaf adds required Swift XML results to fleet-frame.yml. Local iOS 26.3 run passed 32 daemon tests (including stopped provisioning) and 10 simulator clipboard tests. Verifier matched all 35 required cases across the two reports, including five daemon shutdown cases and three clipboard cases. Six verifier tests and actionlint passed. The current hosted run at ede6938f predates this change. No proof yet for booted worker clipboard isolation or the race between preference polls.

- E235 · Hosted ede6938f · [iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49674429399/job/153006922861) passed concurrent pinned claims, owner loss, retired Watch and successor release. One loopback 589×1280 sample took 23.46 ms request to grant and 398.83 ms grant to PNG. Shared sandbox, Keychain and camera fresh launch and reinstall passed in a 260.175 s suite. Both shared test simulators were removed and all 25 worker tests passed. Private suite failed after 175.072 s with CLI exit 2 before device confirmation. Cause unknown. Cross-account isolation and clipboard checks remain open. [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49674429404), [Core](https://github.com/ldakhoa/tether/actions/runs/49674429376) and [Docker](https://github.com/ldakhoa/tether/actions/runs/49674429478) passed at that SHA. Local 6e9f6a68 and 879f3ee2 add fixed boot stages and redacted CLI/driver diagnostics. XML confirmed all 35 required Swift cases including stopped iOS 26.3 provisioning. All 48 fixture tests passed on Node 26.15.0 and 26.8.1. Private boot awaits hosted evidence.

- E236 · P1-02 · Local macOS a06004b1. At c2093f53 a same-group helper ignoring TERM wrote a late marker after its leader exited. The CLI now observes exit with waitid NOWAIT and signals remaining helpers before reaping the leader, final proof and release. Regression passed for leader exit 0 and 7 with neither delayed marker written. A signalled leader still returned 143. On Darwin an otherwise empty group with an unreaped leader returned EPERM, confirmed separately with a disposable shell. Cargo test and Clippy --all-targets for tether-fleet-client and tether-fleet passed (147 tests). No real device exercised here. Detached or privileged helpers and abrupt CLI death remain outside this guarantee. Hosted checks pending.

- E237 · P0-03 / L6 · Local macOS fa14c58d. At 4018cfd4 a fake provider accepted warm access to a redirected data directory, accepted cold access to a replacement and received a deletion request. The daemon now binds both directories with separate descriptors and requires two macOS deletion events. Tests cover missing storage, symlink, replacement and moving data outside a deleted UUID directory. All 37 required XML cases passed including stopped iOS 26.3 provisioning, CLI doctor and retirement. Six Python verifier tests passed. No private boot locally. Hosted first boot, release under load and cross-account isolation still require verification. These directory checks do not attest individual file contents.

- E238 · L5, L6, P1-02 · Local M5 Pro Android 15 API 35, debug d0e97595 with 37e19450 checks. Found a still-running orphan from the 15 Dec E38 SIGTRAP by matching the test interval, generated AVD, open private lock and JUnit timestamp. This process predated the 1cd4b8cc idle timeout. Sent TERM to the verified child only and confirmed exit. Retained private state, doctor worker failed emulator_cleanup as expected. This was manual intervention. Fresh bash Scripts/test-flow-live.sh android-suite with TETHER_TEST_FLEET_WORKER and TETHER_TEST_FLEET_LOGIN set to 1 plus TETHER_TEST_WORKER_READ_ONLY, TETHER_TEST_WORKER_STOP_BOOT and TETHER_TEST_WORKER_BOOT_LOSS passed in 252.442 s. Denied reporting before dispatch. Stopping the daemon, cancelling the CLI and restarting the hub during boot each produced no command marker and verified exit of the exact QEMU child. Client finalized the first two reports. Hub finalized the third by expiry. Two subsequent jobs confirmed guest exit, prior token denial and no inherited login or key. Separate warm test with TETHER_TEST_FLEET_WARM and TETHER_TEST_FLEET_REPLENISH instead of the three fault flags passed in 121.486 s. Matched exited PIDs for both native jobs and checked retirement events for all three generations including the queued flow. No hosted Android result or autonomous recovery claim.

- E239 · P0-02, P0-03 and L6 · Hosted c2093f53 [iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49679702369/job/153025389747) passed frame and contention (one 589×1280 watch sample, 66.68 ms request to grant, 920.25 ms grant to PNG). Shared suite failed with ownership check timeout during seed termination and unconfirmed release. Stopped provisioning lacked original directory deletion confirmation within 10 s. Private simulator reached UI ready at 164.428 s but post-boot inventory failed before driver dispatch. The old error cannot distinguish deadline from simctl failure. [Core](https://github.com/ldakhoa/tether/actions/runs/49679702407), [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49679702366) and [Docker](https://github.com/ldakhoa/tether/actions/runs/49679702306) passed. Local 0ee2a18b allows 45 s for deletion events, retains quarantine on timeout and passes simulated 12 s delayed removal. All 38 required Swift cases including stopped iOS 26.3 passed and six verifier tests passed. e6415bcd allows a single 60 s booted inventory read (shutdown remains 12 s), separates errors and leaves ownership proof at 5 s. 148 Rust tests, Clippy and 48 Node fixtures passed locally. Hosted fixes unproven. Shared proof latency and private isolation remain open.

- E240 · L1, L6 and P1-02 · At 41e0e9a1 a delayed timer allowed renewal at expiry and a boot or restart after expiry. Local 05adb70a synchronously expires the hold during admission and rejects the late request. A slow resource probe and an expiry during boot exercise refusal and exactly one stop after the matching callback. At 05adb70a a competing start at 181 s prematurely quarantined an active Fleet boot with a 360 s operation budget. The failing test waited on the second start during teardown and was stopped, then changed to require refusal before proceeding. 4c0f034c uses one deadline across admission and cleanup for named agents. Tests verify continued exclusion at 181 s, matching completion at 301 s and quarantine if the callback is missing at 360 s. Unnamed starts retain 180 s. All 405 TetherRemote tests passed locally with warnings as errors. Clock tests use controlled timing and do not establish a cause for the hosted ownership timeout.

- E241 · P0-04 / L6 · Local M5 Pro debug bf52bed9, Node 26.8.1. Ran bash Scripts/test-flow-live.sh ios-suite then android-suite with TETHER_TEST_SUITE_TIMEOUT=1 and TETHER_TEST_SHUTDOWN_RACE=1. Disposable iPhone 17 iOS 26.3 and Pixel 5 Android 15 passed (35.661 and 28.945 s). A pinned second MCP owner was refused during native shutdown after release. Each normal job and subsequent timeout ended with no pending marker and an independent CoreSimulator shutdown or Android process exit check. iOS inventory removal verified. d549ab1a adds a separate hosted step requiring 29 named SessionCleanupTests. Local XML from the filtered suite verified all 29, the earlier E239 worker reports still verify all 38, seven Python verifier tests and actionlint passed. No hosted result for this new step yet.

- E242 · L6 / P1-02 · Local Rust tests reproduced a buffered proof accepted after a 20 ms poll against a 5 ms deadline, and a native marker written after loss of ownership during video setup. 8e9f0c88 checks cancellation and deadline after polling. 9c09cca3 rechecks the Mac lease before starting the native child after capture setup. The loopback failure now exits 2 without the marker, upload or replay. All 150 tether-fleet and tether-fleet-client tests and Clippy passed locally. These controlled failures do not establish the cause of earlier hosted timeouts.

- E243 · MEDIA / #202 · Local M5 Pro debug 9c09cca3 with 42b1dbe6, TETHER_TEST_SUITE_VIDEO=1 on ios-suite then android-suite. Initial storage-full on the host volume. Used TETHER_TEST_VIDEO_TMPDIR on a temporary 4480 MiB APFS image without weakening the reserve. An initial screenshot probe failed to parse iOS stdout. Final checks compare the decoded midpoint against the assigned iPhone 17 model (iOS 26.3, 1206×2622, test 23.775 s) or Android wm size (Pixel 5 API 35, 1080×2340, 29.123 s). Both confirmed native shutdown, authenticated download size, one silent H.264 track and attachment to the first case only. Simulator removal verified. 48 fixture tests passed, Swift typecheck with warnings as errors passed and empty MP4 rejected without output. No browser, rotation, frame rate or hosted video claim.

- E244 · P0-02, P0-03, L6 · Hosted 41e0e9a1 [iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49684561220/job/153042392208) passed frame, shared cold suite and 35 daemon tests including stopped retirement in 39.221 s. Building tether-sim for clipboard tests failed at main.swift:434 on concurrent task capture. Two distinct private simulators reported fresh clipboard, sandbox, Keychain and camera state and retention through reinstall. Second active run had zero Watch IDs at Scripts/test-flow-fleet.mjs:1175. Second frame, contention and final retirement gate incomplete. [Core](https://github.com/ldakhoa/tether/actions/runs/49684561221), [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49684561217) and [Docker](https://github.com/ldakhoa/tether/actions/runs/49684561174) passed. Local 70b33c06 distinguishes linked root and data from confirmed deletion without logging paths or weakening quarantine. 43b691b3 drains frame count and intervals atomically through a Sendable collector. All 38 named local tests passed with both changes including stopped iOS 26.3 and clipboard checks. Hosted compiler fix and repeatability pending.

- E245 · P0-03 / Watch · The private iOS test previously restored the admin cookie after issuing QA control. The admin writer cannot link a QA device feed under H/src/http/watch.rs link_device. Local loopback demo reproduced the CLI owner mismatch before 47ad38bb. Both native suites now use the same QA switch, keeping separate writer and control scopes under one member. Regression requires a linked live frame and aborted report without a Watch after cancellation. Five local demo tests passed including expiry, token revocation and role demotion. No hub policy change. Hosted private isolation still pending. Push supersedes 873a9c6a while its simulator build still includes the mismatched fixture.

- E246 · L1 / L6 / L7 · Local 6e145760 scripts with 9c09cca3 debug binaries passed 79 of 81 demo and fixture tests. Two skipped for storage reserve passed separately with TMPDIR on temporary APFS. At 6e145760 paused-clock connector tests reproduced acceptance of a late claim, boot and release reply, and a buffered boot on renewal timeout. 58a13242 checks both sides of each provider poll and prioritizes failed renewal. Tests cover 10 s claim, 360 s boot, 5 s cleanup and 4 s renewal boundaries plus a single blocking poll. f26499c5 simulates independent provider expiry and replacement during a private read. Old work stops, no bytes escape, late cleanup preserves the replacement, then its owner disposes once. Local 85 connector tests, strict Clippy, fmt and eight hub device tests passed. Rebuilt 58a13242 debug binaries ran both E241 races locally (Node suite total 35.689 s iOS 26.3, 31.318 s Android 15). Pinned claim denied during shutdown, normal and timeout native exits confirmed, no pending markers and iOS inventory removal checked. No hosted verification of this change, external provider crash or independent Mac claim.

- E247 · L3 · On local M5 Pro run Scripts/heavy.sh node --test --test-name-pattern='two accounts keep making' Scripts/test-flow-fleet.mjs. Six MCP clients alternate admin and QA, use four outstanding requests with an eight-second wait budget across two loopback demo Mac processes and verify a private tree on each grant. Ten trials of 48 handoffs all drained. Each client won 7–9 times per trial and the longest wait was six handoffs including the winning grant. The test fails if a client gets no turns or a request waits half the trial. Full demo and fixture rerun on temporary APFS with these binaries passed 82/82 without skips in 69.561 s. No independent Mac hardware or sustained memory pressure inference.

- E248 · PERF / L5 · dbdfcb71 adds opt-in command timings for admission through final successful claim and final boot RPC. CLI tests cover no boot, retry, refusal, missing local target and lost boot reply. All 150 local Rust tests for Fleet CLI and client, fmt and Clippy passed. 77b5e1d7 validates numeric output and measures first authenticated PNG. 49 Node fixture tests passed. [16 local leases](WATCH-MEASUREMENTS.md#suite-admission-and-cold-starts-16-december-2026) all passed with one grant each. Five iOS 26.3 cold and five Android 15 cold jobs had median boot requests of 9853.740 and 16093.365 ms. Six Android prebooted jobs took a median 1400.210 ms from CLI launch to Watch PNG after a separate median 13861 ms worker warm-up. Three unclaimed workers also retired. Raw data, timing boundaries, unequal driver workload and small sample limitations in fe75c146. No hosted, multi-Mac or warm iOS extrapolation.

- E249 · P0-02 / P0-03 / P0-04 · Hosted 6e145760 [Core](https://github.com/ldakhoa/tether/actions/runs/49690301478), [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49690301338) and [Docker](https://github.com/ldakhoa/tether/actions/runs/49690301343) passed. [Xcode 26.6, iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49690301334) passed authenticated frame, owner loss and contention (10.41 ms grant and 367.5 ms to PNG, one sample) and 35 daemon tests. Shared seed launch timed out at 241.833 s. Private boot reached bootstatus but failed before display, CLI reported boot refused or failed at 371.025 s. Second account Watch remains unverified. Simulator CLI compilation failed on anonymous defer argument, Remote tests failed to compile on host assertion and task capture. 0d32e1e3 separates clipboard evidence from slot evidence, eight Python tests and actionlint passed. 276f5b3d uses named closure state, evaluates the host lookup before the macro and shares observations via a Sendable reference. Local Xcode 27.2 passed 405 Remote tests with warnings as errors, 35 daemon and ten simulator clipboard tests. All 38 required slot and clipboard cases verified. New CLI and harness also passed all 83 demo and fixture tests on temporary APFS. Hosted fixes pending, no boot or probe deadline changes.

- E250 · P0-03 / L6 · At 1812b4b9 cancelled and expired callbacks dispatched, timeout diagnostics exposed arguments and inherited output returned success after 1.09 s on a 200 ms budget. An intermediate fix still waited 3.09 s on inherited input. e0617691 checks cancellation and deadlines before dispatch and on completion, redacts timeout arguments and polls pipes with nonblocking input. Inherited cases completed in ~0.28 s each. A direct child ignoring termination can still delay cleanup. Local Xcode 27.2 simulator package with warnings as errors passed 358, skipped 44. Debug standalone and Fleet builds passed. Disposable shared iOS 26.3 login passed 1/1 in 37.546 s including fresh and reinstall checks, grant 3.556 ms, boot 9.787 s, 589×1280 Watch PNG, shutdown without pending markers and inventory removal. f2deea25 passed actionlint, nine Python tests and the exact Swift CI filter with 3 clipboard, 5 bridge and 9 subprocess cases verified locally. Hosted coverage pending. No causal link established to the E249 timeout.

- E251 · P0-03 / P0-04 / L6 · In an extracted polling loop, delayed true, cancellation before entry and cancellation during a successful read all failed their regressions before adding guards. 0a3c5526 checks cancellation and time on both sides of state, display and UI reads, caps UI waits to remaining time and preserves boot timeout errors during competing boots. A stuck XPC read can still delay return. 0232c254 requires all four regressions including successful retry. Local filter verified 21/21 required, nine Python tests and actionlint passed. Local Xcode 27.2 with warnings as errors passed 362 and skipped 44. Debug CLI builds and shared iOS 26.3 disposable login passed 1/1 in 37.226 s, one grant 3.741 ms, boot 9.871 s, 589×1280 Watch PNG, reinstall retention, independent shutdown and confirmed deletion. Hosted private isolation remains open.

- E252 · P0-02 / P0-03 / P0-04 · Hosted 1812b4b9 [Core](https://github.com/ldakhoa/tether/actions/runs/49697255282), [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49697255223) and [Docker](https://github.com/ldakhoa/tether/actions/runs/49697255199) passed. [iOS](https://github.com/ldakhoa/tether/actions/runs/49697255174) compiled both previously failing Swift targets. Authenticated frame with contention and successor release passed (25.44 ms grant, 437.41 ms grant to PNG, one loopback sample), 35 daemon, 10 clipboard and 29 cleanup tests passed. Shared suite last reported terminate seed, private suite reached ready at 159.168 s and last reported launch seed. Both stopped after ownership check timeout with unconfirmed release at 180.371 s and 310.338 s respectively. Shared simulator removal verified separately. Neither run verifies full login isolation or reliable release. E250–251 changes absent from this SHA.

- E253 · P1-02 / L6 · 78d7784d adds opt-in command proof counts, maximum completed tag duration and last local send, reply and elapsed times after release. 497d5681 accepts only a single numeric sample, rejects malformed or extra fields and requires a final response for successful suites. All 150 Rust Fleet tests and Clippy passed. A stalled loopback proof showed completed send, absent reply, ≥5 s elapsed, unconfirmed release, terminated child and no replay. All 84 demo and fixture cases passed on temporary APFS. Local iOS 26.3 shared login passed 1/1, 15 proofs, maximum 1.348 s, last decoded reply 1.380 ms, grant 5.644 ms, boot 9.916 s and independent shutdown and deletion. Timing data diagnoses progress only. Local send does not confirm Mac receipt. Hosted verification pending.

- E254 · L6 / P0-04 · Before 5bcb5ae6 a fake backend starting retirement during open returned a usable session and the synchronous claim check accepted a retired slot (four failed assertions). Retirement is now terminal for claim checks even when deletion must wait. After boot or session open, recheck cancellation, identity, pasteboard policy and retirement. Invalidate denied sessions while holding the deletion barrier. Three new tests passed including late boot and changed privacy settings. Local Xcode 27.2 daemon suite passed 132 with 7 skipped under warnings as errors. Separate exact slot filter verified 38/38 including stopped iOS 26.3 create and retire, plus nine Python evidence tests. No live race or private boot claimed.

- E255 · P0-03 / P0-04 / L6 · Reproduced synchronous cold claim validation succeeding on a stopped private AVD after failed retirement and removal of the unexpected file. b4aeb64a closes admission at retirement start, cancels pending boot and invalidates late sessions after cancellation or lost eligibility. Local Android 15 google_apis arm64, debug build and warm worker suite passed 1/1 in 108.442 s. Signed login survived app restart, replacement lacked the token and key, guest exits verified, and lease expiry interrupted one command and retired its device. Two grants 3.560 and 3.138 ms, longest completed proofs 48.772 and 0.938 ms. c9d4719b adds mandatory XML verification for two stopped AVD cases in the restricted device workflow. Exact step passed locally 2/2, ten Python checks and actionlint passed. Self-hosted Android CI and late Android session race remain unverified.

- E256 · P0-02 / P0-03 / P0-04 · 512242e0 passed [Core](https://github.com/ldakhoa/tether/actions/runs/49701651326), [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49701651336), [Docker](https://github.com/ldakhoa/tether/actions/runs/49701651409) and [hosted Xcode 26.6 iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49701651389). Authenticated loopback Watch 589×1280, 14.83 ms to grant and 395.74 ms grant to PNG. Shared cold suite passed in 287.833 s, 59.225 s boot. Two accounts ran on distinct private simulators in 492.717 s total, grants 15.895/15.734 ms, boots 171.024/142.595 s, Watch to PNG 2.060/1.696 s. Both verified fresh sandbox, Keychain, camera and clipboard, retention on reinstall and retirement. Also 35 daemon, 28 simulator (21 required) and 29 cleanup tests passed. One green sample cannot explain prior timeouts or certify later E253–255 changes, sustained reliability, guest network isolation or external identity providers.

- E257 · P0-04 / P1-02 · At 3da32c6b a Swift child killed after local boot admission left no marker. Early release allowed a new owner and an unrelated local completion could finish a browser restart. efda6cd0 persists local starts on joined Macs and matches browser completion by connection. At efda6cd0 a callback at deadline before the timer cleared both held and released warm restart markers. 835aeff4 checks the deadline in the callback. Local Remote tests passed 408 with warnings as errors, exact cleanup filter 32/32, ten Python gate tests and actionlint passed. 869bea3c live drill using efda6cd0 debug binaries first completed a shared cold suite and native shutdown. During a second local CLI boot, SIGKILL of the temporary daemon interrupted the CLI, retained the marker and blocked a competing token on replacement. iOS 26.3 passed 1/1 in 41.038 s after one attempt ended before reporting tests (removal verified both times). Android 15 passed 1/1 in 30.146 s. Later deadline change covered by Swift tests only. Local agents still share one holder. Operator verification still required. Self-hosted CI pending.

- E258 · P0-04 / L6 · Before 8c184c82 the running store accepted writes and removals on a renamed, linked or permissive journal, and a restart could reuse a replaced device marker. Recheck directory identity, owner and mode before admission and removal, and verify the original marker for repeat starts. Exact Swift cleanup filter passed 34/34, full local Remote suite 410 with warnings as errors and ten Python checks passed. Debug standalone rebuild at 8c184c82 passed the E257 SIGKILL and competing-token drills again on disposable iOS 26.3 (24.880 s) and Android 15 (24.769 s). The journal is local to a state directory. A new process cannot identify a journal already moved away. Concurrent filesystem manipulation between verification and removal, full storage and power loss remain outside this evidence.

- E259 · P0-03 / L6 · 3da32c6b passed [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49706502008), [Docker](https://github.com/ldakhoa/tether/actions/runs/49706502218) and [Core](https://github.com/ldakhoa/tether/actions/runs/49706502111/attempts/2). Both Linux jobs passed initially. GitHub could not allocate the macOS runner on attempt one and the individual retry passed. [iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49706502328) passed frame contention and shared cold suite (133 ownership checks, max 1.391 s), 38 daemon, 21 required simulator and 29 cleanup checks. First private guest reached ready at 122.180 s. During seed termination proof 60 sent locally in 721 µs but no decoded reply by 5.204 s. Prior completed maximum 1.002 s. CLI failed closed and release was unconfirmed. No proof of Mac receipt, no second lease or private retirement pass at this SHA. E256 is one successful sample. E257–258 absent here.

- E260 · P1-03 · 79dafc81 passed [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49711707488). [Docker notices](https://github.com/ldakhoa/tether/actions/runs/49711707489) and all three [Core jobs](https://github.com/ldakhoa/tether/actions/runs/49711707581) rejected the PR lockfile. Local locked metadata passed on fleet alone and failed after integrating a47d8c4c. The main release changed the workspace version, leaving six Fleet-specific workspace packages at 0.5.3 in the combined lock. 340d9688 updates only those six extra versions to 0.6.0. Local offline locked metadata, hub rust-notices.mjs and debug daemon plus CLI builds passed. Require fresh hosted results for the combined tree.

- E261 · P0-03 / L6 · 3aaec9ca debug fixture times proof receipt, Watch wait, authorization, relay and Mac provider using local monotonic clocks. No protocol, deadline or ownership changes. 270 hub and link tests passed locally, one ignored. Clippy and 25 JS fixture checks passed, including incomplete, interleaved and malformed diagnostics. Local iOS 26.3 cold shared ios-suite with TETHER_TEST_IOS_LOGIN=1 passed, including fresh sandbox, Keychain and camera, retention on reinstall, Watch, native shutdown and removal. 16 hub and host proofs include two startup checks outside the CLI supervision count of 14. Peak CLI reply 1,362,570 µs, hub wait after receipt up to 1,361,702 µs before leaving Watch, Mac receipt to reply at most 12,080 µs. Single local sample with an active viewer. This does not explain E259 before viewer connection. Need hosted evidence across both accounts.

- E262 · P0-04 / P1-02 · 6a217842 adds TETHER_TEST_BROWSER_BOOT_LOSS=1 to the disposable shared ios-suite and android-suite (docs/fleet-cli.md). On this Mac both cold suites passed in Chrome with a fresh QA invite, a verified native startup after the initial shutdown, SIGKILL of the temporary daemon, a new revision with unavailable state, retained marker and a rejected independent MCP claim. iOS 26.3 took 29.442 s and Android API 35 took 26.804 s end to end. Both demo browser tests passed, including QA reload and queued CI. A shell that retained both browser and local interruption flags failed the new exclusivity check. Retried with the local flag alone on iOS, passed in 27.646 s. No hosted browser drill, browser recovery after operator clearance or automatic native cleanup inferred.

- E263 · P0-04 / P1-01 · Reproduced before 8332a61e with one agent slot. When FleetShutdown changed to mode 0500, both a local and a Fleet agent lost the idle session and invoked its shutdown despite refusing the second boot. Capacity checks now plan evictions and apply them only after recording the boot. Queued starts recheck for resumed owners. Local Swift warnings-as-errors passed 412 Remote tests, 63 focused tests and exact 35 cleanup names. Separate [hosted 79dafc81](https://github.com/ldakhoa/tether/actions/runs/49711707563) passed frame and shared iOS suite with 162 checks and 3.823 s peak proof. Private boot reached bootstatus, lost connection at 92.033 s from fixture start and reported unknown boot and unconfirmed release. No command replay or private isolation pass credited. The 34 earlier cleanup names passed on that SHA.

- E264 · L6 / P1-02 · Reproduced on 8332a61e with the demo daemon state alone on a disposable 128 MiB APFS image. Real file writes and mkdir failed with ENOSPC. The cold device became unavailable, but the CLI incorrectly suggested checking approval. 2033071b passes only the exact public journal refusal through FFI and the runner. 274 Rust tests and Clippy passed across ffi, hub-link, fleet and fleet-client, including a private suffix rejection and no repeated boot. 5e7f52c3 TETHER_TEST_JOURNAL_FULL=1 passed locally on Node 24.22.3 and 26.8.1 with an environment failure, zero steps and no marker. It remained unavailable after freeing space and passed a fresh flow on a new revision after daemon restart. The restricted workflow passed actionlint only. Local Android 15 API 35 TETHER_TEST_WORKER_STORAGE=1 rejected a changed AVD home, verified storage refusal and recovery at 4262 and 3740 MiB and confirmed both guest exits in 59.119 s total. No hosted storage drill or evidence for disk exhaustion during retirement.

- E265 · P1-02 / L6 · d771de33 and e4dad21b record the claimed circuit's exit reason and completed periodic renewals in the debug fixture. An explicit disconnect alone does not prove cleanup. Local Rust 86 link tests and Clippy passed, including simulated peer exit at 0 s, explicit renewal denial at 3 s and stalled renewal timeout at 7 s while boot remained pending. 26 Node fixture tests passed, including malformed and truncated log cases. Local iOS 26.3 cold shared login suite passed with 9 periodic renewals (peak 830 µs), 17 supervised proofs (peak 1.183 s), explicit disconnect, verified shutdown, empty marker directory and test simulator removal. No hosted attribution yet. Earlier 06dbc036 passed [Docker](https://github.com/ldakhoa/tether/actions/runs/49715445310) and [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49715445069).

- E266 · AUTH / L1 / L3 · At dff27854 the local two-Mac fixture paused the first Mac during claim and revoked the device token before resuming. Both pinned Ready and automatic Selected reached the client between authorization polls. No unauthorized device action demonstrated. 0bb5447b checks current authorization again after the Mac reply. Both regression tests now see closure, first hold released and zero claims on the alternative. Local tether-hub passed 187 tests (one ignored), Clippy and formatting. Rebuilt debug CLI and hub passed 13 queue, pin and revocation demo tests in 35.35 s including cancellation, five-host supply, expiry and independent credentials. These are simulated hosts on one Mac. Independent Mac load and hosted verification remain open. [Core](https://github.com/ldakhoa/tether/actions/runs/49715445239) passed on the earlier 06dbc036.

- E267 · L1 / P1-02 · At efb3b3a3 code review found that agent lifetime started after circuit delivery, allowing an additional handshake window. 2531a507 uses one absolute deadline from the selected dispatch attempt through relay and release. No queue time charged. Inspections share the earlier operation or pool deadline. Three local paused-clock regressions cover an unresponsive Mac, delayed channel delivery and a fallback with five seconds elapsed before dispatch, one second of queue budget left and three seconds of selected lifetime. A late claim at equality was denied, with no third dispatch or pending slot. Local hub 190 passed, one ignored, formatting and Clippy passed. Rebuilt debug CLI passed 15 demo tests in 44.154 s including expired Watch, successor fencing, pinned contention and queue recovery. No independent hosts or hosted results for this change. Expiry alone cannot certify Mac cleanup.

- E268 · P0-03 / L6 · [Hosted 06dbc036](https://github.com/ldakhoa/tether/actions/runs/49715445139) on iOS 26.5 passed pinned contention, owner loss and Watch (one loopback sample, 27.38 ms request to grant and 499.03 ms grant to 589×1280 PNG), 38 daemon, 21 simulator and 35 cleanup tests. Shared and private suites both lost connection with boot unknown and release unconfirmed at 34.062 s and 134.357 s from fixture start. One initial ownership reply forwarded per suite (5.572 and 1.561 ms respectively). Private boot reached bootstatus. Neither verified the assigned device. No evidence of data transfer between accounts or successful isolation in this run. Cause of connection loss unresolved. Lease ending diagnostics from E265 first included in efb3b3a3 CI.

- E269 · L6 / P1-02 · At d0a2d727, deterministic local Swift tests cancelled a task before renewal and inside the resource callback for claim and start. Renewal at age 9 s incorrectly kept a 10 s lease alive past the original expiry. Both resource checks granted despite cancellation, one leaving an active start. The failing fixture was stopped after assertions and now ends an unexpected start before teardown. 15d13a5e rejects cancellation before extending or granting a hold and before recording a Fleet boot. Existing ownership remains until its original deadline or release. Local warnings-as-errors passed 414 TetherRemote tests, including the exact 37 required cleanup names. No real guest boot or eviction demonstrated by this fixture. This does not identify the cause of E268 or prove cancellation propagation across FFI.

- E270 · AUTH / L6 · At 766436ff permission was checked only before awaiting the session actor for renewal. b2b7f7b0 rechecks on the actor and before returning success. Local 38/38 cleanup and 14 HubLink tests passed with warnings as errors. The simulated stale link at age 9 s preserved the valid owner and prior deadline. No live permission toggle during renewal tested. Rebuilt debug CLI, hub and daemon on local iOS 26.3 shared cold ios-suite with TETHER_TEST_IOS_LOGIN=1 passed. One sample, grant 6.855 ms, boot request 12.895 s, Watch to 589×1280 PNG 3.055 s. 27 supervised proofs peaked at 1.396 s, 13 periodic renewals at 185.508 ms. Sandbox, Keychain and camera fresh on first launch and retained on reinstall. Explicit disconnect, native shutdown, no pending markers and simulator removal verified. No dedicated worker, second account or hosted claim from this test.

- E271 · L6 / P0-03 / P1-02 · Local M5 Pro Android 15 arm64 Google APIs Pixel 5, debug binaries at b2b7f7b0, Scripts/test-flow-live.sh android-suite with TETHER_TEST_FLEET_WORKER, TETHER_TEST_FLEET_WARM, TETHER_TEST_FLEET_LOGIN and TETHER_TEST_WORKER_LEASE_EXPIRY set to 1 passed in 111.332 s. Four boot samples 17434, 15477, 15851, 14393 ms. Warm grants 11.085 and 4.593 ms, Watch to first PNG 528.071 and 433.643 ms. Login persisted on process restart. The pool policy restart excluded the earlier token. The replacement had neither login token nor key. Expiry interrupted a single native command, process gone, environment abort, Watch ended, worker retired and inventory empty. One local run, no distribution, hosted Android or cross-Mac timing claim.

- E272 · L1 / L3 / L6 · 9c476ced extends pool_grants_bind_both_tokens_and_guard_known_session_routes through the hub and connector. The fake Mac kept its control socket but dropped one open after automatic dispatch. The caller saw a closed circuit after at least the 2 s pool lifetime and within the 5 s receive timeout, before the normal 10 s handshake timeout. No admission reply, extra claim or Mac hold. A new caller selected the same target. Three focused runs and the local full hub suite passed (190 passed, one ignored), Clippy and formatting clean. E267 separately checks the exact boundary, a distinct queue budget and no alternate dispatch. No WAN or Mac crash simulated here.

- E273 · AUTH / L1 · At 8af14ee4 the hub checked token authorization at request receipt and before sending the final digest. Library lookup and blocked file writes could outlast the check between periodic revocation polls. A local duplex test let the first 16 of 128 bytes through, then disabled the simulated permission. The unguarded transfer helper still sent 112 bytes. d54e5e5d checks current device permission, lease expiry and cancellation before writes and flushes for commands, build metadata, bytes and digest. Same fixture sent zero further bytes, failed with permission denied and local hub tests passed 191 with one ignored. Clippy and formatting passed. No end-to-end unauthorized install observed. Data already accepted by the transport cannot be recalled.

- E274 · AUTH / L1 · c3383c6c extends E273 to agent grants, Watch control replies, local answers and streamed device replies. The simulated blocked writer test now covers both directions. After reading the header and first 12 payload bytes then revoking permission, the receiver got no more data. Hub 191 passed, one ignored, Clippy and fmt clean. Local make test-flow-fleet DEBUG=1 JOBS=4 passed 3 retirement checks and 84 of 86 Node tests in 65.51 s with two storage reserve skips. Both silent video tests passed separately with TMPDIR on disposable 2 GiB APFS. Includes loopback demotion, revocation, owner loss and contention. No real WAN backpressure test or claim that previously queued bytes can be withdrawn. [Hosted Core](https://github.com/ldakhoa/tether/actions/runs/49718866411), [image](https://github.com/ldakhoa/tether/actions/runs/49718866414) and [dashboard](https://github.com/ldakhoa/tether/actions/runs/49718866408) passed at the earlier efb3b3a3.

- E275 · P0-03 / P1-02 · [Hosted iOS 26.5 efb3b3a3](https://github.com/ldakhoa/tether/actions/runs/49718866413) failed overall. Frame, pool, simulator and 35 cleanup cases passed. Both private accounts verified distinct devices, sandbox, Keychain, camera permission and clipboard isolation with retention on reinstall and successful retirement in 641.908 s. Boot requests 152.188 and 182.982 s, peak proof replies 4.225 and 1.864 s, 96 and 75 periodic renewals, both disconnected. Shared suite reached native install (46.721 s) and was checking the app container when CLI ownership verification expired. Last send 417 µs, no reply observed, 8.894 s elapsed for a 5 s check. 56 supervised attempts and 57 checks at hub and Mac including startup. Interrupted after 63 periodic renewals with peak 1.315 s. Release unconfirmed, harness verified simulator removal. No renewal denial proven. Separate runner delay from transport or actor delay before attributing cause. Timings are individual loopback runs, not percentiles.

- E276 · PERF / P1-02 · c6524c17 wraps each iOS login suite in a 1 s Node timer and records aggregate OS CPU counter deltas. All 54 Node fixture tests passed including delayed final tick, changed/missing counters, and CPU aggregation. actionlint passed. Local M5 Pro iOS 26.3 TETHER_TEST_IOS_LOGIN=1 ios-suite with e2f7c870 debug binaries passed and verified native shutdown and removal. Across the 34.514 s window, 18 logical cores averaged 85.6% busy across all workloads. 34 samples, largest gap 1003 ms, none over 5 s. Peak supervised proof 1.867 s. One observation, not Fleet process CPU or evidence of hosted stalls. Harness gaps can include synchronous fixture work and do not measure the Rust scheduler directly. Hosted run on e2f7c870 predates this probe.

- E277 · L1 / L2 / L7 · At 670d8e0f two fake Mac backends advertising the same ID let the first boot and returned the old session even after only the second remained. Rust exact lookup rejected duplicates but dispatch still booted the first. 4a726956 hides colliding IDs, blocks ambiguous lookup before name fallback and detaches sessions on disappearance, collision or stop before awaiting invalidation. aa6dd08b checks case-insensitive ID uniqueness at Rust lookup and dispatch. Swift warnings-as-errors passed 247 Core and 415 Remote tests. Rust core passed 1009 tests and Clippy. Includes case variants, a conflicting name, reuse following removal and an unrelated ID. No physical hotplug or evidence of a misrouted live Fleet command. A provider failing to report is distinct from a duplicate report.

- E278 · L1 / L2 / L7 · At 78718bab an offline provider and one reporting provider still gave a positive Rust exact lookup. 4c8946ba keeps best-effort discovery but requires all directly registered providers to answer on exact lookups and dispatch. Both orders of provider failure covered. The Swift adapter can retain previous snapshots after a failed refresh, documented in PROVIDERS.md. Rust core passed 1010 tests and strict Clippy. Rebuilt debug Mac CLI and daemon plus tether-fleet passed TETHER_TEST_FLEET_RACE=1 via Scripts/test-flow-live.sh ios-frame (iOS 26.3) and android-frame (API 35). Both verified concurrent pinned claims, owner loss, Watch retirement and successor release. One loopback sample each, request to grant and grant to PNG respectively 9.60 and 253.75 ms on iOS, 2.39 and 214.75 ms on Android. No physical hardware, live duplicate IDs or separate Mac outage tested.

- E279 · L1 / P0-04 · At 6ca38063, DeviceIdentityTests.shutdownCannotFollowAnIDToAnotherBackendDuringClose suspended a fake session open, initiated shutdown and moved the same ID to another backend before allowing close to finish. The stale open failed correctly but shutdown succeeded and stopped the replacement. In 11f2974b shutdown, erase, delete, wipe and unpair retain the original provider and check for conflicts, provider changes and reopened sessions after close. Regression now rejects shutdown and leaves the replacement booted. Local warnings-as-errors runs passed 248 TetherCore and 415 TetherRemote tests. Only shutdown exercised this exact race. Same-provider ID reuse, changes after dispatch and physical hotplug remain unverified.

- E280 · L1 / P0-04 · At ff7da715, delayed shutdown still stopped a fake target after its ID disappeared and returned on the same provider or a competing provider briefly advertised the same ID. In e8ab1970 the registry tracks uninterrupted visibility per ID and provider across close waits for maintenance and session acquisition. DeviceIdentityTests.shutdownRequiresContinuousOwnershipDuringClose passed all four cases. Provider replacement, reappearance and temporary collision leave the target running. Removing an unrelated row permits shutdown. Local warnings-as-errors runs passed 248 Core and 415 Remote tests. Only observed inventory changes invalidate the token. Unobserved replacements between samples, post-dispatch races and physical hotplug remain open.

- E281 · P0-04 / L1 · At 16ed49f1 a delayed fake shutdown let DeviceRegistry return a fresh session, boot and delete the same target before the backend replied. No remote authorization bypass demonstrated. In 515525ba shutdown, erase, delete, wipe and unpair exclude overlapping registry calls for that ID through backend completion and successful-path refresh. DeviceIdentityTests.shutdownExcludesOtherWorkUntilTheBackendReturns checks both success and thrown error, continued access to another device and release of the transient registry guard. Fleet shutdown failure quarantine remains a separate DeviceSessions responsibility. Local warnings-as-errors runs passed 249 Core, 415 Remote and 14 HubLink tests. Already-dispatched work, separate registries and live device failure recovery remain outside this regression.

- E282 · P0-04 / L1 · 958d33fb adds a separate DeviceIdentityTests step to fleet-frame.yml after the live checks, conditional on a successful build and no cancellation. The identity verifier requires exactly one passing xUnit record for each of five methods including E280 and E281. Local workflow command verified 5/5, actionlint and 10 verifier tests passed including rejection of substituted lease reports. Swift xUnit aggregates parameter variants by method. Hosted execution of this new step is pending.

- E283 · P0-04 / L1 · At a1b1c7fa fake delayed startup admitted shutdown and deletion before the Mac backend returned. 57a50268 excludes maintenance and another start on that ID until boot finishes, including refresh after success. Sessions remain available if the backend can already stream. The success and error variants verify another device can shut down and the original target can shut down after the callback. Local 250 Core, 415 Remote, 6/6 identity methods and 10 verifier tests passed. Rebuilt debug CLIs and daemon ran Scripts/test-flow-live.sh with TETHER_TEST_FLEET_RACE=1 for ios-frame and android-frame. Both verified pinned contention, owner loss, Watch retirement and successor release. Single loopback request-to-grant and grant-to-PNG samples were 17.10 and 243.58 ms on iOS 26.3, 3.72 and 242.54 ms on API 35. Live tests did not inject boot-time deletion. Cross-registry interference and hosted results remain open.

- E284 · P0-02 / P1-02 · Hosted 49723502275 on e2f7c870 spent over 12 minutes in the frame step. Its exact stall location is unknown. Scripts/with-simulator.sh previously waited indefinitely for simctl bootstatus outside the Node test timeout. 557608fd verifies the exact disposable simulator, measures this command separately from the build lock and memory wait, and fails after 360 s without replay so exit cleanup can run. Only isolated shared iOS Fleet tests use the new boot path. Five Python fixture tests passed including simulated timeout, wrong target and nonzero exit, plus actionlint and shell syntax checks. Local iOS 26.3 ios-frame passed with bootstatus 31.834 s, grant 7.45 ms and grant to PNG 234.36 ms over loopback. The harness verified simulator removal. No live timeout injected. Other shell stages and the hosted failure remain unverified.

- E285 · P0-04 / L1 · At 1e550418 a fake provider replacement before release or before a late boot callback shut down the replacement and allowed immediate reclaim. Renewal also succeeded after the replacement was visible. c5ba481f validates a process-local registration token before close, 352a8061 observes complete registry snapshots, ends stale holds and quarantines interrupted cold cleanup. Local 251 Core, 416 Remote, 7/7 identity and 39/39 cleanup methods passed. Rebuilt debug 352a8061 with TETHER_TEST_FLEET_RACE=1 passed concurrent claims, lost owner, retired Watch and successor release in ios-frame on iOS 26.3 and android-frame on API 35. Loopback grant and grant-to-PNG single samples were 4.40 and 254.34 ms, 2.62 and 213.70 ms respectively. Only fakes exercised replacement. Delayed delivery of registry changes is tracked separately.

- E286 · P0-04 / L1 · With the inventory relay frozen at 352a8061, a fake device disappearing and returning under the same ID left a viewer grant valid, allowed view admission and agent renewal, and allowed a fresh claim against the stale snapshot. 8601914d invalidates the registration synchronously before publishing changes. Browser control and observer grants check this in addition to existing membership checks. Admission and queued starts also check registration. SessionCleanupTests.registrationLossClosesAccessBeforeInventoryDelivery now denies the stale owner and observer, agent restart, renewal and new claim. Local warnings-as-errors suites passed 417 Remote and 251 Core tests, including 40/40 required cleanup and 7/7 identity methods. Ten Python evidence tests passed. The frozen relay was injected with fakes only. A registration cannot detect changes the registry never observes, and this does not undo already dispatched operations.

- E287 · L1 / P0-04 · Rebuilt make standalone-cli fleet-cli DEBUG=1 JOBS=4 at 60c7d771 including 8601914d. Ran Scripts/test-flow-live.sh ios-frame then android-frame with TETHER_TEST_FLEET_RACE=1. Both passed pinned contention, owner loss, Watch retirement and successor release. M5 Pro loopback Watch single request-to-grant and grant-to-PNG samples were 14.99 and 258.50 ms on iOS 26.3 (bootstatus 34.032 s, removal verified), 2.70 and 212.48 ms on Android API 35. These live checks did not deliberately replace hardware or pause inventory delivery. No hosted or latency distribution claim.

- E288 · P0-02 / P0-03 / PERF · Before ae8c0531 the login suite booted then stopped the simulator ahead of Fleet. The isolated login case now leaves the newly created simulator off under the same slot, memory and exit guards. The fixture checks name, UDID, runtime, directory and state across the inventory. Local M5 Pro debug 60c7d771 binaries, harness ae8c0531, FLOW_IOS=26-3. With TETHER_TEST_IOS_LOGIN=1 ios-suite verified a stopped device, first boot request 30.830 s, fresh sandbox, Keychain and camera state, persistence on reinstall and native shutdown without pending markers. The 21 supervised proof checks peaked at 1.274 s. Without that flag ios-suite passed with preboot 37.048 s then Fleet boot request 10.803 s. ios-frame passed with preboot 38.004 s and grant-to-PNG 3957.79 ms. Each invocation verified removal. Single samples, no causal performance claim. Node fixtures passed 56/56 and shell syntax passed. Hosted 49723502275 predates this change. Its two shared steps failed, detailed logs pending.

- E289 · P0-02 / P0-03 / P1-02 · Hosted [49723502275](https://github.com/ldakhoa/tether/actions/runs/49723502275) at e2f7c870 failed all three live steps. Frame setup failed on the Fleet account request after 61.831 s, before the Watch check. Both shared and private login suites ended during boot with RenewalTimeout (3 attempts, peak 5.374 s and 2 attempts, peak 4.007 s respectively). Boot outcome unknown, release unconfirmed. The harness verified removal for the two shared test devices only. Neither login probe completed. This does not establish why renewals timed out. Hosted daemon 38/38, simulator 21/21 and cleanup 38/38 named tests passed. Core 49723502274, dashboard 49723502259 and image 49723502302 succeeded. This run predates E276 timer sampling and E284–288 changes.

- E290 · L3 / L4 / P1-01 · At e3d849e6 the three-host loopback fixture timed out waiting for a second worker to discover a sibling’s unused alternative. 26b1c891 releases only losing candidates of the confirmed selection from the CLI assignment set. A lost or ambiguous reply returns none. The waiting worker retains its own tickets and deadline. The expanded fixture passed with an earlier MCP claim winning first, both workers then running, and cancellation releasing their devices while an independent holder remained. Local tests passed 16/16 queue and admission cases, 94 Fleet client and 191 hub tests, with one unrelated history benchmark ignored. Strict Clippy passed for both crates. In the separate 48-handoff two-account run grants were 8/7/9/8/8/8 and longest wait 5 grants. Demo hosts ran on one Mac. Independent host pressure and long-duration starvation remain unverified.

- E291 · P0-02 / P1-02 · After E289, d0f2ed19 prepares credentials while the disposable frame target is stopped. Before daemon startup require the same generated name, UDID and device set across bounded preboot, then Booted. The 180 s non-boot budget, locks, ownership and renewal gates remain. Locally 58 Node fixtures and five Python simulator tests passed including timeout, substitution, stale state and moved set. M5 Pro iOS 26.3 loopback with existing debug binaries, one sample each. Ordinary credentials at 414 ms, bootstatus 41.214 s, grant to PNG 2965.86 ms. Contested credentials at 418 ms, bootstatus 28.861 s, pinned conflict, owner loss, retired Watch and successor release passed, subsequent grant to PNG 232.55 ms. Both simulators confirmed removed. Different cache states, no percentile or hosted reliability inference. Hosted retest pending.

- E292 · P0-04 / P1-02 / L6 · On the E288 local debug binaries, killing the isolated hub during native iOS boot left the simulator Booted with a pending marker and no observed reuse within 120 s. The harness removed the simulator. A separate deterministic Rust test at 215e2732 acquired the device lock before a blocked native boot completed when the caller dropped. c762779f keeps both the device lock and Mac start admission in a task until native completion. Dropping a queued call before dispatch still starts nothing. Local tether-core 1012 passed, no skips, fmt and strict Clippy clean. e4f5f99b adds TETHER_TEST_SHARED_HUB_LOSS to the manual dedicated workflow, actionlint and 58 Node fixtures passed. Rebuilt debug binaries, M5 Pro iOS 26.3 loopback, one run. Second boot claimed at 21.433 s, new inventory revision with native Shutdown and no marker at 31.335 s. The CLI exited 2 without dispatch. Hub marked the abandoned report aborted by 211.577 s. Stale revision refused, same device passed a fresh suite and shutdown at 224.696 s, simulator removal confirmed. No hosted evidence for this change yet. A hung provider must still stay quarantined and host loss needs separate recovery.

- E293 · L6 / P1-02 · Local M5 Pro, API 35 Google APIs arm64 Pixel 5, debug binaries with c762779f. One TETHER_TEST_SHARED_HUB_LOSS=1 android-suite at e4f5f99b. Second job held its marker at 22.598 s. After hub SIGKILL and restart, Mac advertised a new revision, the exact Android guest PID had exited and marker was absent by 27.203 s. No driver dispatch. Original CLI exited 2, hub closed the report aborted by 213.107 s. Stale revision denied. Same device fresh grant 2.037 ms, boot request 3.408 s, Watch to PNG 142.838 ms. Fresh job and native exit confirmed by 219.229 s. Report expiry and device cleanup are independent. This single local sample does not establish hosted Android, multi-host partition recovery or performance percentiles.

- E294 · P0-04 / P1-02 / L6 · ba6eb959 adds TETHER_TEST_SHUTDOWN_HUB_LOSS=1 with TETHER_TEST_SUITE_TIMEOUT=1 to the dedicated manual workflow. Local M5 Pro, c762779f debug binaries, loopback. The second token lost a pinned claim after release while the shutdown marker remained. Hub SIGKILL occurred before marker removal. Both first inventories after reconnect showed unavailable, then shutdown with a new revision and no marker. In the final run each old revision failed with HTTP 409 and MCP refusal. iOS 26.3 native shutdown confirmed at 20.393 s and again at 32.307 s after successor timeout, simulator removal verified. Android 15 API 35 Google APIs arm64 Pixel 5 guest exits confirmed at 22.021 s and 30.013 s. Both kept the successful run and ended its Watch. Separate demo restart, 58 Node fixture tests and actionlint passed. No hosted run of this drill. These observations cover sampled inventory and claim points, not every possible interleaving. E292–293 boot interruption runs predate the added HTTP assertion.

- E295 · P0-02 / P0-03 / P0-04 / P1-02 · [Hosted 6ca38063](https://github.com/ldakhoa/tether/actions/runs/49730380227), 35 min 15 s, iOS 26.5, 3 cores. Frame grant 150.01 ms, grant to PNG 951.22 ms. Shared suite boot request 52.493 s. Two private accounts used distinct devices, first-launch sandbox, Keychain, camera and clipboard probes passed and both workers retired. Private boot requests 157.399 and 139.912 s. Shared test simulators confirmed removed. Named daemon 38, simulator 21, cleanup 38 passed. During those three suites aggregate host busy 99.1%, 97.5%, 99.7% with longest Node timer gaps 5.032, 14.259 and 3.509 s respectively. Peak ownership replies 2.103, 0.830 and 2.786 s. Prior failures cannot be attributed to CPU from those observations alone. Core 49730380149, dashboard 49730380176 and Docker 49730380167 also passed. All predate E279–294 implementation changes, including the native boot lifetime fix. No Android or repeatability claim.

- E296 · L3 / L4 / P1-01 · At 40a6503e a paused-clock test lost an idle candidate after four older same-account tickets were cancelled. A loopback reproduction on the prior debug build timed out after revoking the burst token while another Mac stayed busy. 062b6aa6 rechecks a full candidate once per second while a sibling has a live ticket. A retry uses the original identity and budget, joining at the tail only within account and Mac limits. All-full requests still fail immediately and idle probes never queue. 7d53ce97 exercises eight MCP clients on two demo Macs. Local rebuilt debug test passed in 1.647 s total. All 17 targeted loopback tests passed, including 48 grants split 8 each across six clients, longest wait five grants including the win. Hub 193 passed, one ignored benchmark, strict Clippy and formatting passed. Paused-clock checks include cancellation, replacement, expiry and older waiters. No sustained load measurement across independent Macs yet. A freed candidate can wait until the next retry or expire within that interval.

- E297 · AUTH / L1 / L3 · At f589f240 a real loopback viewer timed out awaiting ended more than three seconds after its idle publisher token expired. bf405c21 checks Watch sources on the hub maintenance tick, including linked writer tokens. Removing a feed cancels live writes and the publisher. A blocked socket is discarded to avoid flushing an old frame. Local replay WebSocket expiry, stalled duplex writes, per-viewer cancellation, feed termination and immediate cancellation passed. Hub 195 passed, one benchmark ignored. Formatting and strict Clippy passed. Local rebuilt debug hub with ba6a03cd passed ten loopback tests. Nine QA requests queued or refused across two demo Macs. Demotion to Viewer followed by immediate restoration invalidated the old token, no request succeeded or waited until expiry, the other account retained Watch and a fresh QA token acquired the released device. No hosted evidence for this change. Expiry detection depends on maintenance scheduling and cannot retract bytes already delivered.

- E298 · UX1–3 · 294a4b71 uses Web Remote blues for active navigation and focus (#007aff light, #0a84ff dark), links (#0066d6 and #4da3ff) and darker primary fills (#006ee6, hover #0066d6) for 4.80 and 5.42 to 1 contrast with white. No changes to Web Remote, canvas or status colors. Local make test-fleet-web passed 144/144. Chrome setup at 390 px verified link, focus and button hover. Builds at 320, 390 and 1280 CSS px in both schemes verified computed active icon and Upload Build colors with no horizontal document overflow. Desktop icon and setup hover overrides found and fixed during verification. Viewport emulation only. Physical mobile and hosted verification remain open.

- E299 · PERF / L1 · cef73537, 59414f2e. Local TETHER_HANDOFF_SAMPLES=100 over loopback MCP and Caddy WSS passed 100/100 on iOS 26.3 then 100/100 on Android 15. Each handoff required the pinned target, no grant before release started, a fresh Watch PNG and retirement of the previous URL. Final release returned the same revision to free. Release start to grant p95 17.21 / 4.50 ms and grant to PNG p95 306.12 / 246.51 ms respectively. See WATCH-MEASUREMENTS.md for setup, tails, CPU and RSS. Memory pressure reached warning during iOS. Single Mac, one warm device, no WAN or density inference. Hosted multi-Mac and sustained load remain open.

- E300 · L7 · 92bfbe3b checks every literal token issued via the test account helper against inventory, child stdout and stderr after close including MCP replies, and flow JUnit reads. A split-write case verifies detection without including the matched value in the error. Local node --test Scripts/test-flow-fleet.mjs passed 36 with two demo recordings skipped for disk reserve. Both passed separately using TMPDIR on a 4480 MiB temporary APFS sparse image with the same policy. No hosted or live provider proof. Encoded secrets, adapter-specific credentials, external logs and process loss still require checks.

- E301 · P0-02 / P1-02 · [Hosted 1e550418](https://github.com/ldakhoa/tether/actions/runs/49735546327) failed. The cold suite launched the probe in 44.353 s then lost ownership proof during seed termination. Last proof elapsed 5.468 s without a reply, release unconfirmed, test simulator removal verified. Three cores 99.7% busy, largest Node sampling gap 5.004 s. Relay had sent its last request without receiving a header, host last reply 192 ms. Counters lack per-request correlation. CPU contention is plausible, causality unproven. Frame grant 206.25 ms, first PNG 582.09 ms later. Two isolated users and retirement passed, as did 38 daemon, 28 simulator, 38 cleanup and 6 identity tests. Core 49735546368, dashboard 49735546294 and image 49735546313 passed independently. Local 11b5944c verifies inherited nice priority for opted-in hosted tests with the lock held, preserving normal +10 for local and self-hosted jobs. 59 Node fixtures, bash syntax and actionlint passed. No ownership, renewal or replay changes. Await repeat hosted evidence on this revision.

- E302 · UX1–3 · 0b94fab5 places Settings above the desktop account and preserves compact keyboard navigation and mobile account access. f50f6fad and 1bcbf67b add Profile → Theme, System by default, Light or Dark per browser. External bootstrap under the existing CSP. No changes to Web Remote or canvas. Local Chrome verified collapsed Tab and Enter, 320 px mobile menu, 390 px switcher, 1280 px sidebar, arrow selection, reload, Watch page, cross-tab changes and OS switching. make test-fleet-web 146 passed, including blocked storage and restored pages. Hub 195 passed, 1 ignored, fmt and strict Clippy passed. Preview assets matched dist. Physical phones and hosted packaging of this revision remain open.

- E303 · P1-02 / L6 · Before e99d77b8, SIGKILL of the temporary daemon during a running iOS 26.3 command stopped the driver but the published failure only mentioned connection loss. External suites now preserve both the interruption and unconfirmed release at case and run level. Local 150 Rust tests passed, including stalled proof versus acknowledged release, strict Clippy and fmt passed. 66a46b65 adds TETHER_TEST_SHARED_COMMAND_LOSS to the manual workflow. Local shared iOS 26.3 and Android 15 API 35 debug suites confirmed native identity, Watch frame, competing command denial, driver exit without JUnit, exit 2, aborted environment report, ended Watch, stale revision rejection and quarantine across daemon replacement. The Android test initially timed out waiting for automatic exit. On two subsequent runs the shared emulator still ran after 30 s while quarantined. The final drill confirmed process exit only after external test wrapper cleanup. No autonomous recovery claim. iOS wrapper verified removal. Actionlint passed. Hosted verification and unattended cleanup remain open. E302 follow-up local make standalone-web passed, theme.js, ui.js and ui.css in the package matched the live preview byte for byte.

- E304 · P0-02 / P1-02 · [Hosted e3d849e6](https://github.com/ldakhoa/tether/actions/runs/49741397768) failed the shared cold suite before driver readiness. RenewalTimeout after 46 attempts, peak 8.790 s. Node observed a 6.348 s sampling gap on three cores at 99.7% busy. This is correlation only. The test simulator was removed. Two separate private iOS devices passed login isolation and retirement in 485.313 s, 40 cleanup and 7 identity tests passed. Dashboard 49741397887, Docker 49741397911 and Core 49741397873 passed. Repeat shared boot through JUnit and verified cleanup under the scheduling change in 11b5944c. No change to proof deadlines or replay policy.

- E305 · P1-02 / L6 · 44f6f81a and 5762e2db add opt-in --fleet-avd-idle-exit for newly launched reusable AVDs on agents-only Android hosts. No adoption of existing processes. 1f5e06a8 requires actual exit before wrapper cleanup and continuous quarantine after daemon SIGKILL. Local API 35 debug run observed exit in 229.669 s with a 120 s SDK setting. The private worker test also passed in 93.014 s including 40 s alive with a 30 s timer and exit after refresh stopped. 13 HubOptions and 3 OwnedEmulator tests, 351 CLI unit and 198 integration tests passed, strict Clippy, fmt and actionlint passed. SDK polling and other gRPC users can delay exit. No time guarantee, data wipe or automatic clearance of the recovery marker. Default shared hosts still need manual cleanup. E308 adds one longer local check. Hosted Android remains unverified.

- E306 · L7 / P1-02 · Before cdf2c9f4 all three synthetic client values reached the reusable emulator process. The temporary host token was absent. After rebuilding the joining daemon with all four variables removed before child launch, the same local Android 15 command loss case passed. The test checks the known AVD home as a positive control, reports only a count on failure and observes quarantine and wrapper cleanup. It does not cover unrelated secrets, other providers, prior processes or hosted runners. Debug serve and hub serve help also verified for E305.

- E307 · P1-02 / L6 · The hosted simulator workflow now requests a separate private command loss drill after the two-account suite. Interrupt only an active driver on the pinned private simulator. Require it to exit without JUnit, Watch to end, a rejected old claim, an aborted environment report with release unconfirmed and both doctor and replacement daemon to refuse the root before and after scoped test deletion. 29e02be3 / e5507330. Local 33 iOS fixture tests passed including marker and data substitution, missing driver, unrelated startup refusal and unexpected inventory. Real debug doctor with synthetic guest and marker, then marker alone, reported simulator_cleanup fail and reported ok after both were removed. Node syntax and actionlint passed. The Mac has not run this new live private test. Hosted simulator proof pending. Test disposal models manual intervention only.

- E308 · L6 / P1-02 · Local Android 15 API 35, debug standalone daemon and CLIs, disposable Pixel 5, TETHER_TEST_SHARED_COMMAND_LOSS=1 TETHER_TEST_AVD_LONG_IDLE=1 FLOW_ANDROID_API=35 bash Scripts/test-flow-live.sh android-suite. At b8b73650 the native driver stayed alive with Watch disconnected for 250 s, the same emulator PID, busy revision and running report were observed and the next Watch connection received a PNG. Relay and host each recorded 247 ownership checks. After SIGKILL the replacement refused admission and the emulator exited in 219.997 s before wrapper cleanup, with quarantine retained. Driver stopped, Watch ended, no JUnit, aborted run with release unconfirmed. The credential check passed. Single local run only. No inference about other gRPC clients, sustained load or hosted Android.

- E309 · P1-02 / L6 · Reproduced a refused boot reduced to generic interruption in the shared report. 9f267802 uses fixed reasons for failed preparation, including unknown boot outcome, and retains a pending report until both device and start acknowledgements arrive. Missing acknowledgements trigger release before abort without command dispatch. Local 151 Rust tests including refusal, storage denial, lost reply, cancel, timeout and missing acknowledgements passed with strict Clippy and formatting. d57c11e2 requires the reporting client to identify unknown boot outcome, unconfirmed release and cleanup, and an unstarted command. Local debug iOS 26.3 and Android 15 passed after daemon SIGKILL during the second native boot, with quarantine and no replay. iOS harness confirmed simulator removal. Offline hub expiry alone cannot establish dispatch or cleanup. Hosted evidence pending.

- E310 · P1-02 / RUN · e55c77a4 records whether the OS started the native command after the run entered Running. A failed proof during video setup now reports no command start in both the case and final report. Local CLI integration checks no executable marker, no private response in output, and no false no-start message on lost ownership after dispatch. Unit tests cover a missing executable, cancellation and a terminated process group. Local 152 Rust tests passed, strict Clippy and formatting passed. No live video fault injection. This diagnostic depends on receiving the client report.

- E311 · P0-02 / P1-02 · [Hosted 40a6503e](https://github.com/ldakhoa/tether/actions/runs/49745804005) failed. Shared login interrupted during seed termination, 54 ownership checks, last elapsed 6.247 s without reply, release unconfirmed. Private boot reported ready at 164.793 s then ownership timed out during preparation before command start. Three-core samples 99.5% and 99.2% busy with largest Node gaps 11.665 s and 5.262 s respectively. These gaps do not establish causality. Frame, 40 cleanup and 7 identity tests passed. Core 49745803979, Docker 49745803978 and Dashboard 49745803980 passed. 228a88fa is the first hosted scheduling trial including 11b5944c. Require complete shared and private runs and the new interruption drill.

- E312 · P1-02 / P0-04 · 41011cb6 reproduced stale renewals when the lease expired, permission was revoked or cancellation arrived during scope lookup. All three cases extended the old deadline before the fix. Mac now checks authorization and cancellation after lookup and uses one timestamp for expiry and renewal. Local Swift session and cleanup suites passed 88 tests including all 41 required cleanup cases. Hosted verification pending. No causal link to E311 established.

- E313 · P1-02 / P0-04 · 3dd70a0c reproduced a granted start and active start record after cancellation or lease expiry inside the final registry check. Mac now refuses both before recording the boot or freeing idle devices. Local Swift DeviceSessionsTests and SessionCleanupTests passed 89 tests, including all 42 required cleanup tests. Simulated registry callback only. Hosted and real contention checks remain open.

- E314 · P1-02 / P0-04 · 96d815e4. Mac must refuse a revoked link before consuming a shared or single-use device, reserving a cold boot or restarting a running device. Reproduced all four stale grants with callbacks during capacity checks. The first fix also allowed unused-worker expiry during final permission lookup. Reproduced and corrected by sampling the deadline and grant at one time after the lookup. HubLink passes the live generation and permission check into DeviceSessions and keeps its post-call check. Local Swift passed 92 session tests including all 45 required cleanup cases, plus 14 HubLink tests. Eight demo hub tests passed for revocation, QA demotion, queued claims, account limits and automation-only admission. Exact revocation timing uses injected callbacks. A real link reconfiguration during the probe remains unverified.
- E315 · P1-02 / L6 · Local 96d815e4 debug standalone and fleet CLI, TETHER_TEST_SHARED_BOOT_LOSS=1 bash Scripts/test-flow-live.sh with ios-suite and android-suite. Both received a frame, then on a second boot killed the daemon, refused reuse after restart and reported unknown boot outcome with no command dispatch. iOS 26.3 simulator removal verified. First grant / boot request timings in milliseconds were 3.478 / 10986.817 on iOS and 1.598 / 16396.472 on Android 15. One sample each, no percentile or hosted inference.

- E316 · P1-02 / P0-04 · 6c43edae closes the local link reconfiguration check from E314. Switching agent permission off and back on during a capacity probe must leave the worker unused, reject the old generation, admit the replacement and preserve its renewal across a late release from the old owner. Passed 12 repeat runs and all 15 HubLink tests locally. Real HubLink reconfiguration with a fake backend, closed loopback endpoint and direct LinkHost calls. No authenticated hub transport in this test. 4a40a461 adds the hosted step. Local workflow command verified 1/1 XML case and all ten evidence checker tests passed. Hosted result pending.

- E317 · P0-03 · 13cebdca. The iOS probe now requires undecided camera, microphone and location authorization on first launch, then camera granted, microphone denied and location authorized only while in use after resume and reinstall. Rejects old receipts and stops on any ambiguous privacy operation. Local debug TETHER_TEST_IOS_LOGIN=1 FLOW_IOS=26-3 bash Scripts/test-flow-live.sh ios-suite passed in 46.84 s with confirmed device removal. All 45 iOS fixture and diagnostic tests passed. No sensor data collected. Private two-account proof with these extra checks is pending on hosted CI. Local clipboard sync was enabled and was left unchanged.

- E318 · P0-03 · 54b78ef2. Require an empty app cookie store for login.fleet.invalid on first launch. A synthetic persistent Secure cookie must yield the expected request header after termination and reinstall. The initial probe reported success before the write was durable and failed on resume. With URLSession flush completion before the seed receipt, two independent local debug runs of E317 passed in 44.42 and 42.71 s, both with confirmed simulator removal. All 81 Node fixture tests passed, including missing cookies, old receipts and redacted failure checks. No HTTP request, external sign-in or browser cookie store tested. Hosted two-account verification pending.

- E319 · L1 / L3 / P0-04 · Reproduced at 1c8c8672 in DeviceSessions. A delayed local start after release and replacement was admitted as the new Fleet owner. The Rust queued MCP path renewed a named lease then called the local adapter without that name. dfe2d475 passes the original owner through UniFFI, requires the matching hold at entry, checks link permission and session identity while waiting and rechecks expiry before admission. Local starts require a local hold. Local Swift passed 122 session tests with all 47 required cleanup cases, Rust passed 39 tether-ffi tests, formatting and strict Clippy. 15d2c7ae passed two consecutive named MCP boots with release through the debug daemon, one of 11 passing demo cases. TETHER_TEST_LOCAL_BOOT_LOSS=1 passed on iOS 26.3 and Android 15, including quarantine after daemon loss during the local CLI boot. The precise replacement race was reproduced at the actor boundary. Hosted proof pending.

- E320 · L1 / P0-04 / P1-02 · 9ae70497. Local debug daemon dfe2d475, TETHER_TEST_MCP_BOOT_LOSS=1 bash Scripts/test-flow-live.sh with ios-suite (iOS 26.3, 25.08 s) and android-suite (Android 15, 25.49 s) passed. Both completed an initial suite, reclaimed the cold device with its current revision over Fleet MCP and interrupted the daemon after native startup with a pending marker. Required MCP error, ended Watch, denial of the old owner's tree request and rejection of a second token by the replacement daemon. iOS simulator removal confirmed. Added to the opt-in default-branch self-hosted workflow, not executed there. Repeated recovery on independent Macs remains open.

- E321 · P0-02 / P1-02 · [Hosted 228a88fa](https://github.com/ldakhoa/tether/actions/runs/49750119508/job/153259197679) failed the XML check. Frame, shared cold suite, private pool, clipboard, two-account retirement (562.33 s), 40 cleanup and 7 identity tests passed. The private interruption test itself passed (255.21 s), including restart denial before and after explicit removal, driver exit, ended Watch and an unconfirmed release report. The shell verifier looked for the two-account title on this separate report. 1580a6a7 shares the exact drill name between producer and verifier and rejects duplicate, skipped, failed and mismatched cases. Local 83 Node fixture tests passed. The shell check accepted a generated Node interruption report and rejected it as two-account evidence. Hosted recheck pending. This hosted run predates E312–320. Core 49750119641 passed on retry after macOS runner capacity failure, Dashboard 49750119583 and Docker 49750119781 passed.
- E322 · L1 / MEDIA · Local 95699dfb. Full Scripts/test-flow-fleet.mjs demo suite passed 37 with two video skips due to the host volume reserve. Both skipped cases passed separately with TMPDIR on a temporary 2 GiB sparse APFS volume, ejected after the tests. This exercises silent video and timeline assertions on demo devices only.

- E323 · P0-04 / L6 · At e7760861 a shared shutdown marker still produced a successful worker diagnostic. 27a4d88a adds shared_cleanup to doctor worker. Absent and empty private directories pass. Any entry or unverifiable directory fails without following links, printing names or removing markers. Local tether-fleet 58 passed, formatting and strict Clippy passed. This is a snapshot of the selected state folder. It cannot prove guest exit or detect moved state.

- E324 · P0-04 / P1-02 · 832a270e local debug Scripts/test-flow-live.sh ios-suite (26.3) and android-suite (15) with TETHER_TEST_SHUTDOWN_LOSS=1 TETHER_TEST_SUITE_TIMEOUT=1 passed in 36.51 and 34.39 s. After SIGKILL doctor failed, retained the marker and replacement denied access. After native exit and manual recovery in disposable state doctor passed and inventory returned. TETHER_TEST_MCP_BOOT_LOSS=1 also passed on both (22.16 and 24.90 s), including denied access, marker retention and Watch closure. All 83 Node fixtures passed. Hosted runs and automatic recovery are separate gates.

- E325 · P1-02 / L6 · At 05c7fc69 a paused-clock Mac test received a Watch reply header when renewal became ready at the exact idle deadline. a3f8b52c guards both capture and writing before and after each poll. Local tether-hub-link 88 passed including renewal at expiry, resuming a partial header at expiry and single release. Formatting and strict Clippy passed. The fixture used a synthetic empty frame. It did not demonstrate real image disclosure or test a stalled Mac in CI.

- E326 · P1-02 / L1 · Inspection found Watch relied on the enclosing task to observe lease expiry or host replacement during capture. 36f484bf uses the same authorization, lease and disconnect checks as device input for Watch request writes, response acceptance and frame publication. Local tether-hub 196 passed, one manual history benchmark ignored, formatting and strict Clippy passed. Duplex test covers absent permission and revocation before the header. Integration tests cover release, EOF, takeover and token revocation. No live stale image disclosure reproduced. Bytes already sent cannot be recalled.

- E327 · L6 / P1-02 · Rebuilt debug standalone daemon, hub and Fleet CLI at af3453ba, then ran the E320 MCP interruption drill. iOS 26.3 passed in 27.82 s and Android 15 in 25.23 s with ended Watch, old-owner denial, replacement quarantine and shared_cleanup failure. This does not simulate the precise clock boundary from E325. The E326 ignored history measurement passed separately and recorded 4,571,136 bytes for 30 days of synthetic per-minute samples on one Mac. No hosted inference.

- E328 · P0-03 / L6 · af96b033 local Android 15 Google APIs arm64, Android SDK 35 and Build Tools 35.0.0. The signed probe flushes a Secure, HttpOnly cookie for login.fleet.invalid without a network request. Require it after force-stop and reinstall alongside the preferences token, Keystore signature and granted permissions. Require no cookie or login and denied permissions on the next disposable emulator. The docs/fleet-cli.md login command passed cold (61.70 s) and with TETHER_TEST_FLEET_WARM=1 (91.10 s). All 85 Node fixture tests passed, including missing, duplicated and contradictory instrumentation results. System accounts, external identity providers, other WebView versions and hosted Android remain unverified.

- E329 · P0-02 / P0-03 · Local Xcode 27.2, M5 Pro, iPhone 17. On 356b2e05 the iOS 27.0 authenticated ios-frame race passed with 6.68 ms grant and 231.40 ms to the first PNG on loopback (one sample). TETHER_TEST_IOS_LOGIN=1 ios-suite failed at seed status. The probe crashed in UIApplicationEvaluateRuntimeIssueForNoSceneLifecycleAdoption. 2a48cd28 activates the single-use check on a UIWindowScene and preserves the foreground requirement. Repeated the cold suite on iOS 27.0 (108.96 s) and 26.3 (64.44 s). Both passed sandbox, Keychain, cookie and three permission checks through reinstall and confirmed simulator removal. Shared simulator only. The hosted failures need separate log analysis.

- E330 · L1 / L2 · Before bfe715d2 an inconsistent simulator/Android inventory update cancelled the prior lease but issued a new agent revision. Require a recognized simulator or emulator platform before minting one. Local test verifies invalid pairs, cancellation, preservation of unrelated devices, no dispatch and refusal of the stale revision on return. No device misrouting reproduced outside the test host.

- E331 · L2 · e5f1fd7e checks platform as well as kind for library ID operations through agent circuits. Accept iOS/iPadOS simulators and Android emulators only. Watch and non-library actions remain independent of build platform. Local tether-hub 198 passed including malformed inventory and platform mapping, existing HTTP/WebSocket library tests and transfers. One manual history benchmark ignored. Strict Clippy passed. No native install verification on secondary Apple platforms. Hosted e7760861 [Core retry](https://github.com/ldakhoa/tether/actions/runs/49757011738/attempts/2) passed after runner acquisition failed on macOS. Linux jobs, [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49757011886) and [Docker](https://github.com/ldakhoa/tether/actions/runs/49757011746) passed initially. Those runs predate E323–331.

- E332 · L1–4 / MEDIA · Local dc5f6f85 make test-flow-fleet DEBUG=1 JOBS=4 passed the simulator fixture checks and 122 Node tests with two video cases skipped by the volume reserve. Both skipped demo cases passed separately with TMPDIR on a temporary 2 GiB APFS volume. Verified ejection. These cover the rebuilt hub, CLI and demo hosts, not native capture or hosted CI.

- E333 · P0-02 / P0-03 / P1-02 · [Hosted e7760861](https://github.com/ldakhoa/tether/actions/runs/49757011749/job/153282232153) failed on iOS 26.5. After 155.30 s bootstatus, post-boot simctl list timed out. Shared login checks passed before a first Watch frame timeout. Private interruption setup failed after reaching display, before driver execution, release unconfirmed. Both suites sampled 99.8% host CPU busy. This does not establish causation. Two private accounts passed native isolation and retirement in 556.27 s. Cleanup 47, identity 7 and admission replacement 1 verified. 93c7d17c repeats only the timed-out read once under the same non-boot budget, with all identity checks intact. Local 86 fixtures passed including lost inventory and replacement on retry. Local iOS 26.3 frame race passed in 40.75 s with confirmed removal. No hosted result yet for this change.

- E334 · MEDIA / P1-02 · The dc5f6f85 demo with --share-video and --share-live closed a static-device Watch before its first frame. The local recording captured geometry and the old token suppressed an identical image. 800c57fa only marks the token sent after a valid nonempty Watch write and flush. Local FFI 40 and hub-link 89 passed including malformed frames, timeout, static capture, idle expiry and a partial write. Strict Clippy passed. Rebuilt debug demo passed the same failing case and both timed video tests on the E322 volume. This demonstrates the video interaction, not the cause of the E333 hosted timeout without recording.

- E335 · MEDIA / L6 · Rebuilt debug daemon including 800c57fa. TETHER_TEST_SUITE_VIDEO=1 with TETHER_TEST_VIDEO_TMPDIR on the temporary APFS volume from E322, Scripts/test-flow-live.sh android-suite and ios-suite. Local Android 15 passed in 24.20 s and iOS 26.3 in 24.52 s. Each held session delivered a Watch PNG and the downloaded recording decoded as one H.264 video track at native size (1080×2340 and 1206×2622 respectively) without audio. Confirmed simulator removal and volume ejection. One sample each, no hosted video or multi-Mac conclusion.

- E336 · SES-EXP / L1 / L6 · 65cc3f4e. At 89364d1e the delayed-timer test reproduced missed cold shutdown on show, open and takeover at the 10 s grace deadline. Show and open allowed an old URL to resume. Mac admission and transfer now check the same deadlines as expiry. Roster changes cannot clear an expired confirmation. Local Swift session, cleanup and admission suites passed 125 tests, including all 50 required cleanup cases verified by check_fleet_slots.py --leases and 10 separate checker tests. Includes warm agent observation and denied takeover, administrative handoff and exactly one cold stop. Simulated clock, no real host sleep or guarantee about data already in flight.

- E337 · SES-PIN / UX1 · 9647b93e. Local Chrome and the previous demo build failed the missing-device assertion. Rebuilt with make standalone-web and make standalone-cli DEBUG=1 JOBS=4. In the opt-in Fleet browser tests both cold start and two-account MCP/CI contention passed. An absent device alongside a running phone with the canvas preference off, then with it on plus a build ID, stayed unavailable through reload. The phone stayed free. Local Node 26.8.1 passed 939 web tests before the URL refinements, then 181 dashboard and targeted tests including invalid IDs and retained pins. This does not verify the identity of a replacement holder on the same device.

- E338 · CONTRACT / U1–U5 · 16 Dec review of 89364d1e and E336–337. [Behavior checks](BEHAVIORS.md) match all 547 top-level changelog bullets by line and 83 roadmap records, including 20 status rows and 14 numbered links. Validated unique keys and a parent gate for each case. No new parity pass from this inventory. Dated issue metadata, API and CLI lists remain in SOURCES. Transitive work, compound subcases, flags, translations and real device tests remain open. [Dashboard](https://github.com/ldakhoa/tether/actions/runs/49771236399) and [image](https://github.com/ldakhoa/tether/actions/runs/49771236478) passed for 89364d1e. [Simulator](https://github.com/ldakhoa/tether/actions/runs/49771236525) and [Core](https://github.com/ldakhoa/tether/actions/runs/49771236558) need final results. All four precede the two fixes.

- E339 · SES / P0-04 · 9647b93e debug standalone with rebuilt browser assets. Local TETHER_TEST_BROWSER_BOOT_LOSS=1 bash Scripts/test-flow-live.sh android-suite passed in 29.84 s on Android 15. The first Watch PNG and cold shutdown succeeded. Interrupting the second boot from QA retained the marker, failed doctor and prevented replacement access. The matching ios-suite on iOS 26.3 failed in 57.77 s waiting for browser controls after a successful first Watch frame and shutdown. No iOS interruption observed in this run. Simulator removal confirmed. Investigate the target control and repeat. No hosted result.

- E340 · SES-END / AUTH · 47d7fd76, e7ed3e8c and aaf33876. Before the fixes a missing device reached the Mac and four stale requests were accepted by the Swift handler. The hub requires a unique current report. The Mac requires the exact session and a current connection. Local hub suite passed 199 tests with one manual benchmark ignored. Mac HubLinkTests passed 16 including missing ID, disconnection, replacement and cancellation. Verified both required XML tests, ten checker tests and workflow syntax. A loopback reconnect also reproduced a suspended exact End surviving its connection. After binding pending replies to that connection all 90 hub-link tests passed, including device-only End, targeted End, transfer and reused request numbers. Both Rust crates passed formatting and strict Clippy. Already dispatched actions cannot be recalled. Truly old idless hosts can still confuse successive sessions of one member. Upgrade both peers.

- E341 · L4-COUNT / L6 · 9b5ebe6e. A synthetic delayed inventory failed ten assertions before the fix. Local Swift passed 129 tests across sessions, cleanup and admission, all 54 required cleanup XML cases and ten checker tests. Count completed starts on the original agent hold until inventory sees the guest running or the hold ends. Includes named and local starts, double Android weight and replacement. A failed callback gives no success bit. It can temporarily reduce capacity until release, expiry or eligible idle eviction. Repeat under real memory pressure.

- E342 · L4-WAIT / L3 · 6571cd0a. Reproduced a late first grant on a warm pin and a cold boot dispatched after slow local setup. Four loopback admission cases cover positive and zero budgets and an issued boot. Local tether-fleet-client passed 99 tests, formatting and strict Clippy. A synchronous check may return after the deadline. Such a return cannot authorize a new boot. No physical Mac pair or hosted timing result.

- E343 · SES / UX1 / P0-04 · b724ae7b probe with E339 debug binaries. A second iOS attempt timed out in 57.11 s on the dashboard before navigating to the remote. The exact disposable simulator was visible. Filtering to that name and matching its Start button passed the local Chrome demo and iOS 26.3 run with 53 inventory entries in 25.75 s. First grant took 5.713 ms, boot request 10.826 s. First Watch PNG and shutdown succeeded. After daemon loss on the second browser boot, doctor detected the retained marker, the replacement denied access and CoreSimulator removal was verified. Single sample. The unfiltered click remains unexplained.

- E344 · L5-MCP / MCP · 49dc673a. Reproduced a dedicated MCP boot denial with a valid grant while a dedicated flow and shared MCP succeeded. Rebuilt standalone CLI and Fleet CLI in debug. Three local demo tests passed including two consecutive cold leases per host policy, pairing denied on the automation Mac and no local socket there. Mac HubLinkTests passed 17 tests, including no grant, wrong owner, replaced link, revoked permission, cap, in-flight and released lease. CI filter selected all three required XML tests locally. Ten checker tests and actionlint passed. Dedicated MCP now uses immediate flow admission. Real disposable worker and hosted proof pending.

- E345 · CI / U4 · 89364d1e. [Core](https://github.com/ldakhoa/tether/actions/runs/49771236558) passed. [Hosted simulator](https://github.com/ldakhoa/tether/actions/runs/49771236525/job/153330688063) received a Watch frame but failed the cold iOS suite. Keep this run separate from E340–344. Investigate the failed step and verify on the next revision.

- E346 · L1–4 / U1 · Detailed comparison of pinned changelog lines 276–277 and 283–285 with E220, E290, E296, E332, E337 and E341–344. Local tests in DeviceSessionsAdmissionTests covered automatic cap bounds, critical memory, a waiting person ahead of a flow and a queued agent giving up at 30 s. Web tests passed for both start wait reasons, build picker load exceptions and personal resume on overloaded hosts. The reference reclaims one idle guest on a critical-memory refusal. The Mac start blocker here refuses the new flow without that reclamation. Existing cold shared guests are shut down on release. Idle eviction at the cap depends on last activity. Keep the pressure difference and real two-host comparison open.

- E347 · SAFE-CONTROL / AUTH · f81ef696 and 8113661c. Full queues, a pairing wait followed by a new timeout, an abandoned reply and two stale success cases failed before the hub change. The 20 s limit now covers queuing and the reply. A full control queue refuses immediately. A dropped caller frees its slot. Eight paused-clock request tests and real loopback sign-out with fresh pairing passed. Local hub suite passed 210 tests, one manual history measurement ignored. Final socket tests cover nine stalled frame types and four cancellation paths, including pending pairing cleanup. A one-byte WebSocket blocked the original Mac sender past a heartbeat. Both ends now abandon failed writes after five seconds or earlier on cancellation. All 91 connector tests passed. Rust formatting and strict all-target Clippy passed on both crates. In-memory writer faults do not measure WAN behavior. Commands dispatched before cancellation can complete and cannot be replayed safely.

- E348 · SES-PROMPT / L1 · 270dd0f3. Seven assertions or unexpected acceptances with the old device-only decision on the new transport. Verified free device, identical replacement, legacy request, resume ID and a second waiting period on the same session. Mac now requires a unique takeover offer distinct from the private resume link. Loopback HostSessionsTests and sound tests passed 19 methods. Native protocol 82 tests and WebAssembly 30 passed with strict Clippy. Versions 10 through 13 retain old listings and cannot send exact confirmations. Device-only takeover is disabled on the current Mac and the old native client API now fails closed. Two outdated peers still lack protection. Check actual old binaries and mobile clients.

- E349 · L4-LIVE / L6 · db36f457. Five cases produced 17 issues before the guard. A second local or named boot could displace a named lease after 61 s without renewal, even with time left. Now only local agents are considered for idle eviction. A live named lease still consumes its full weight across inventory lag. The original owner can renew. A two-slot request does not evict a local phone if only one slot can be freed. Focused tests cover all five cases plus two failed journals with a local candidate. After updating capacity wording, 84 tests passed across the two admission and cleanup suites. Verify live missed renewals and isolation under pressure. An outside boot while a device is held and a local device being watched still need separate checks.

- E350 · SES / P0-04 · Pre-v14 local debug binaries with 49dc673a and b724ae7b. Repeated the QA browser interruption on iOS 26.3 (26.29 s) and Android 15 (29.20 s). The first cold flow delivered a Watch PNG and stopped. On the second boot the replacement host refused the marked guest after SIGKILL. One iOS sample took 5.418 ms to grant and 11.924 s for the boot request. Android took 3.643 ms and 17.231 s respectively. Both are local loopback measurements, excluding the build lock. These runs do not exercise the new takeover protocol.

- E351 · SAFE / CI · Local Swift Remote package with v14 and L4-LIVE. Two runs with normal parallelism failed among 435 tests with 18 and 20 issues. Observed address-in-use errors, empty HTTP responses, WebSocket and other timeouts. One serial run failed in replayRefusesUnsupportedOrAmbiguousResultsWithoutDisclosingErrors before pairing. Focused successes cannot establish full-suite reliability. Reproduce under controlled network load and verify the same coverage before closing.

- E352 · P0-02 / P0-03 / P1-02 · [Hosted 89364d1e](https://github.com/ldakhoa/tether/actions/runs/49771236525/job/153330688063) failed. The authenticated frame and subsequent pool, clipboard, cleanup, identity and link checks passed. Shared cold, private login and private interruption suites all lost the circuit before driver readiness. The initial local proofs completed in 11.557, 3.427 and 6.263 ms at the relay. Mac periodic renewal hit its 4 s deadline after 24, 43 and 10 attempts with observed peaks of 5.761, 9.486 and 4.331 s. The three-core VM sampled 99.8%, 99.6% and 99.2% busy. Node timer gaps reached 22.711 s, 22.067 s and 5.248 s respectively. These samples do not isolate a cause. Boot outcome and release were unconfirmed. No driver or private cleanup pass inferred.

- E353 · L4-EXTERNAL · 1e2c3f3b. Before the fix three methods reported 13 issues. On a Mac with a shutdown journal, a running transition without a boot marker now preserves a developer’s guest. Checked simulated iOS and Android weights, active and idle limits, restart, transfer and expiry with and without an admitted start. A second registry on the same fake backend started the held iPad independently. The joined Mac left it running on release. The final broader local run passed 135 tests. A race after Fleet records the start is still ambiguous. This change does not infer outside ownership without a journal.

- E354 · L4-OBSERVE / L4-BOOT-TOOL · 09c8711a and 79e3c701. Before the changes two and one remaining spectators lost their local agent guest (eight issues), and a browser boot during shutdown missed the journal check. All 31 admission tests passed, including eviction only after the last viewer left. Fake browser loopback dispatched exactly once per state. The marker preceded the tool on stopped and stopping devices and stayed absent for a booted guest. The journal cleared after cleanup. Real shutdown overlap, stuck viewers and pressure eviction remain separate checks.

- E355 · SES-PROMPT / SES · 0598aadf. Local Web Remote passed 798 tests, TypeScript and a production asset build. A chunk size warning remains. Two opt-in Chrome tests passed with a rebuilt debug demo. A separate QA profile used the actual waiting link to resume the same session. Both profiles lost access at End and neither revived it on reload. Replacing one MCP owner with another while the dialog was open dismissed the old offer. A new confirmation revoked the second agent. Queued CI waited for QA release, then lost control on explicit takeover. Also verified cold browser boot cleanup and missing pins. Check a waiting person’s notification on return, older peers, a real mobile browser and canvas confirmation.

- E356 · SAFE / P0-02 · c3fb601a. Debug timing for the slowest periodic renewal records elapsed and in-poll microseconds, poll count, first wake and readiness. A wake requests another poll and does not grant access. No identifiers are added. Paused time confirmed that a first wake at 1 s cannot authorize a response at the 4 s boundary. Both plain and traced connector runs passed 93 tests each. Formatting, strict Clippy and nine diagnostics tests passed. The parser rejected interleaved test output. The isolated connector timeout on stderr decoded one pending poll with a wake at 4 s. Swift callback queue and actor work remain combined. Verify on the hosted job.

- E357 · CI / L4-LIVE · 5fcdbda7 and d9abe31c. All four local and named renewal cases woke an unrelated confirmation waiter before the change. Renewing the same agent now reschedules expiry without republishing unrelated state. Checked earlier and later deadlines, spectator validity and the original confirmation deadline on a second device. A wider warnings-as-errors run passed 140 Swift tests. The final hosted filter passed locally with 93 tests and 65 required methods across four suites. Actionlint and 10 XML checker tests passed. This does not establish a hosted timing improvement.

- E358 · SAFE-LOOP · a6246e44. Reusing an accepted client’s source port as the next listener caused EADDRINUSE on the next outgoing loopback connection. A standalone probe failed 12 of 12 standard dials and passed 12 of 12 with an explicit local address and any available port. The repository regression failed with error 48 before the change and passed afterward. The whole Remote package passed 443 tests in 40 suites locally, parallel in 12.490 s and serial in 48.232 s. Only outgoing numeric loopback connections changed. No listener binding, external dial, pairing policy, retry or timeout change. Check repeated runs under load and other OS versions before attributing every E351 failure to this cause.

- E359 · SES / P0-04 / SAFE-RENEW · Rebuilt debug c3aaf2b3 after confirming the remote branch. TETHER_TEST_BROWSER_BOOT_LOSS=1 passed on local iOS 26.3 (32.19 s) and Android 15 (30.43 s). Each first cold flow received a Watch PNG and confirmed shutdown. The second QA boot lost the daemon. Doctor preserved the marker and a replacement denied access. Verified removal of the iOS simulator. For one sample per platform, request to grant was 3.880 and 3.958 ms, boot request 10.825 and 17.479 s, and Watch to PNG 1976.636 and 176.681 ms. Peak periodic renewals were 228 and 166 microseconds. These are local samples on one Mac with loopback networking. They do not verify the E352 failure or streaming percentiles.

- E360 · L1 / L4 · ce1d7498 and 9e21daae. Before the changes a suspended request could leave a cancelled open claimable after a model change. At a claim deadline the writer could still send the open. A stale inspection could also reserve a stopped guest. Pending requests now check the owner cancellation, Mac connection and cutoff before sending and claiming. Inspection rechecks booted state at reservation and dispatch. A shutdown also cancels an outstanding inspection, while cold automation remains eligible. Tested a new owner, lost identity, expired and dropped requests, fresh reacquisition, no second dispatch and stopped inspection. Full hub tests 212 then 213 passed locally, one manual benchmark ignored each time. Strict Clippy passed. Covers hub observations. A change unknown to the hub or a provider action already dispatched still needs independent Mac enforcement.

- E361 · L4 / L5 / L6 · 40e5f1c2, 913d125b and b0cf5ee3. Idle retirement and a first grant are mutually exclusive on the Mac. Only an armed, running, unclaimed single-use guest may leave under verified critical pressure. Owner, inventory, slot and provider checks precede admission closure. A nonblocking directory lock serializes pressure retirement in the same pool. Active, shared, starting, missing and cold devices stayed ineligible. In the first unit run, reusing a partial inventory fixture caused eight issues. Separate complete inventories fixed the test. All 61 cleanup methods and 19 daemon checks passed locally including first-claim races, pressure recovery, changed identity, two workers and generation replacement. Separate pools and standalone workers are independent. OS critical pressure differs from the pinned relay’s start blocker and idle victim ordering.

- E362 · L4 / CI · a0ccae36 and c9940c6e. JOBS=4 bash Scripts/test-flow-live.sh android-pressure passed in 18.216 s on one local Android 15 Google APIs arm64 emulator. A synthetic critical reading retired a real prewarmed private guest. Late admission was refused, the occupied pool stayed exclusive, provider inventory and state emptied before reuse and a new generation could reserve the slot. Invokes the reclaim decision directly. Real memory exhaustion, daemon polling and iOS warm retirement remain unverified. Added the run to the opt-in self-hosted Mac workflow. Exact hosted slot filter passed locally (42 required methods including stopped iOS 26.3 provisioning), lease filter 95 passed (67 required). Ten XML checker tests and actionlint passed. A wider 45-test run failed one orphan recovery case, despite passing the stopped iOS and separate Android daemon tests. Investigate that failure separately.

- E363 · L3 / L4 · 3a7ba38c. While four devices were occupied, the old planner concentrated alternatives on one worker. Releasing two on one host failed to start both within the two-second queue budget. Preserve primaries, distribute alternatives to shorter lists first and prefer less represented hosts on ties. Only automatic waiting work can move before execution. Two deterministic failures now pass. All 102 client tests, strict Clippy, formatting and ten local queue and browser checks passed. Two independent Watches ended on interrupt and prior holders stayed active. These are demo hosts on one Mac. Greedy grouping uses reported host names as hints, without a guarantee of optimal matching or cross-Mac latency.

- E364 · L5-SLOT · 2273a9f3. Duplicating a live slot descriptor to simulate inheritance kept the lock after owner teardown in 8 of 8 trials. With explicit unlock, all 8 reacquisitions succeeded after removal of the simulated orphan marker. The marker itself still blocked reuse. Root and marker descriptor controls passed before and after. Combined local stopped iOS 26.3, private Android 15 and pool suite passed 45/45, with all 42 required slot tests and two emulator checks. All 95 lease checks passed including 67 required. Workflow lint and ten checker tests passed. E362’s original intermittent failure has no proven cause. A persistent marker still requires verified recovery.

- E365 · AUTH-LINK · 3e25c4f6. Restored pending invitation and password reset links after restart. Concurrent requests against each link produced one winner and one refusal without a session cookie. Person identity survived reset. The old password, cookie and token failed. Neither link was reusable after a second restart. All 25 local accounts integration tests and strict Clippy passed. A legacy database migration with outstanding links remains open.

- E366 · AUTH-LINK / OPS · 20f16008, local offline snapshot test with the 9e21daae build. The stopped disposable state contained no literal control or host token, administrator cookie, invite or reset secret. Restoring an older copy made the test token and pending links usable again. After replaying revocations in isolation both links returned 403 without a cookie and the token stayed invalid through restart. Build bytes matched and a fake schema was refused. Operators still need a complete revocation history and must reconcile before reopening. No external storage or automated reconciliation verified.

- E367 · SAFE-WS · 1a94423c. Both control writers refused a valid padded 1 MiB JSON payload because their buffer excluded frame overhead. Allow exactly 10 header bytes on the hub or 14 with client masking. The payload limit is unchanged. Reject agent frames above 64 KiB before reading the body and enforce the same reassembled limit. Three new loopback checks passed, including one byte over and fragmented input. First combined Rust run had a Watch reset after 310 passes and one ignored benchmark. The isolated rerun and 311 combined tests passed with that benchmark still ignored. Strict Clippy and formatting passed. Resolve the intermittent Watch failure separately. Largest real payloads are still unknown.

- E368 · CI-FRAME / MCP · 7eaca1fd. Allow hide_keyboard and iOS simulator toggle_keyboard only on the held Fleet device. No device override or flow recording. Local Rust tests passed for pinned iPhone and iPad, Android refusal of toggle, Android dismissal, stale ownership, invalid arguments and loss after dispatch with no replay. All 644 scoped tests passed across the core, device_holds, small_tools, client and link, plus strict Clippy and formatting. A receipt does not establish the visual outcome. Test on guests and old clients.

- E369 · CONTRACT · Added ten dated issue checks from the pinned changesets. On 16 December, compared the issue and 17 comment update times with the cutoff, joined all ten to individual pinned changelog rows and recorded remaining platform checks. All updates were by 13 December. Independent review of transitive references and deleted or private history is outstanding. A closed upstream issue is not a Fleet pass.

- E370 · SAFE-WS / WATCH · d648911a. A cancelled Watch could drop an idle viewer between choosing an event and starting its write. Reproduced ResetWithoutClosingHandshake deterministically before the fix. Now only an idle viewer gets an end notification. Stalled writes stop without flushing more data and publishers never receive a viewer event. All three Watch unit checks and 32 library integration checks passed locally, including the earlier failing case. The original E367 failure had no trace tying it to this specific path. Two loopback feeds tested an intact fragmented 1 MiB PNG and a second valid image one byte over. The sibling delivered frames during each partial message and an event after the other was retired. Repeat under real multi-host pressure and different proxies.

- E371 · L4-WAIT · 1d357932. When a blocker disappeared during sleep, local and named Fleet agents could evict an idle guest at 30 s and at 31 s. A separate registration check crossing 30 s left a start marker and cleanup work. The pre-fix run had 21 test issues. Now recheck time before recording or eviction. The two 29 s controls still start. The personal start policy is unchanged. Local 97 Swift lease tests passed in four suites, including 69 required methods and all ten XML checker tests. Repeat with actual slow registration. This applies to the shared wait path and does not explain a failure on immediate admission.

- E372 · L4-BOOT / L4-WAIT · 39d48d4f and 0981617b. Before the fix a buffered reply and a blocked command resumed exactly at expiry in a paused clock test. A loopback MCP connect also returned success after its deadline. Reuse the Mac provider’s monotonic pre- and post-poll guard for grant, request, response and transfer on the relay and direct calls and flow completion in Fleet MCP. Drop a late connection before the next action. Checks at 15, 25, 375 and 400 seconds accepted replies a millisecond early and rejected them at or after expiry. The 5 s blocked write did not resume. Loopback refused late Ready and boot completion. The combined client, hub and link tests passed 421 with one existing manual benchmark ignored. Strict Clippy and formatting passed. Dispatched bytes cannot be recalled. Test blocked real drivers, discovery, streaming and abandoned recordings separately.

- E373 · CI / P0-02 / P0-03 · [Hosted iOS c3aaf2b3](https://github.com/ldakhoa/tether/actions/runs/49782590210/job/153369373973) failed the shared cold login. The owner race and frame, pool, clipboard, private login pair, private daemon-loss quarantine, cleanup, identity and Mac link checks passed. The separate interruption fixture step was skipped. Core, dashboard and image workflows passed for this revision only. The second local proof reached the relay send in 21.935 ms and Mac provider entry in 1.135 ms on separate clocks. No provider completion was recorded before the 5 s client timeout. The lease ended PeerDuringCall with 44 renewal attempts and 1.507 s peak. CPU sampled 99.8% busy on three cores and the largest Node gap was 6.208 s. No proof of the exact scheduling cause. The test simulator was removed.

- E374 · CI-FRAME / MCP · 522f920c harness series and 7eaca1fd input tools. Local iPhone 17 iOS 26.3 and Pixel 5 API 35 both delivered a Watch frame after a contested grant, owner loss and handoff without another boot. A subsequent hold completed ten color changes, software keyboard state checks, non-secret text readback and a PNG screenshot. The first iOS run used the original frame report and simple text containment. Android initially missed the blue frame and then failed plain tree readback. Isolated startup focus and a TextWatcher readout yielded a passing run. These passes cover the full-screen tap target only. Recheck smaller targets, exact field content, cold focus, remote latency and hosted behavior.

- E375 · CI-FRAME · 6ed93326. The Linux Android agent workflow targets a disposable GitHub-hosted x86_64 KVM emulator. Eight offline tests, Build Tools 35.0.0 DEX and APK builds and workflow lint passed locally. A first local API 35 arm64 trial decoded both colors but left the adb shell stream open and failed cleanup. The second closed control, video and process streams in production order, confirmed the agent PID disappeared and removed the forward, exiting successfully. Blue to red at 888 × 1920 over the production agent with one touch and peak H.264 packet 10,187 bytes. No Linux result yet. This path omits the Mac, authenticated hub and browser. It cannot close Android Fleet PR coverage.

- E376 · P0-02 / L4-BOOT / L1 · f3f3b309, cf1ada81. The Mac now checks the exact virtual registration and observed state, then renews the named hold in one callback. A changed report invalidates the pending proof even after state returns. No longer copy the whole inventory across FFI for each proof. Keep the nonce, generation, 5 s proof budget and 4 s periodic bound. Debug counters record elapsed times without device data. Local Rust FFI 40 tests and strict lint, ten diagnostic checks, five required Mac link cases and a debug rebuild passed. A fresh shared iOS 26.3 cold login completed with shutdown confirmed and simulator removed. All 17 checks had relay, provider and Swift callback samples. Max elapsed times to relay forward, host reply and Swift renewal were 1,481,147, 3,063 and 516 µs on separate clocks. This does not explain all hosted stalls or establish a hosted pass.

- E377 · L1-CACHE · b7d9b83b. Local fake backends reproduced stale reuse and a stale ID reaching the boot backend. Invalidate ready and opening sessions on replacement even if the new row is booted. Match the registered ID bytes for lookup, closure and maintenance. Preserve the shared session for a display rename. All 255 TetherCore tests passed including replacement during an open, backend, kind, normalization, disappearance and rename. XML gate required all 11 identity checks. Ten checker tests passed. Exercise real backend replacement during an active hold.

- E378 · CI-FRAME / SAFE-WS · 76fd6452. A local iOS trial reached the target ten times but a fixed delay misread software keyboard startup. With focus telemetry and stable initial observation, one iPhone 17 iOS 26.3 simulator and one Pixel 5 API 35 arm64 emulator each passed handoff, ten taps within 12 points of both coordinates, keyboard transitions, exact edited value and screenshot. No mutation retried. See [raw local trials](WATCH-MEASUREMENTS.md#targeted-touch-and-field-readback). The runs used the proof change through cf1ada81, before b7d9b83b. Verify hosted, slow first launch and other screen sizes.

- E379 · CI-FRAME / L1 · 9a7e2dd3. Require interactive checks in the hosted iOS PR job and on the trusted Mac device workflow. Retain dispatch restrictions. Run interruption fixtures after an earlier runtime failure when build succeeded. Include the new ownership filters. Local workflow lint and 92 JS fixture checks passed. Both hosted jobs and the separate Linux DEX path still require new evidence.

- E380 · AUTH / #1327 · a81feb26. Local H/tests/library.rs removed a QA contributor with an APK, image comment and recording. The admin retained exact bytes and references through restart and same-email rejoin. Old cookie, read, write and device credentials were denied. Rejoining did not recover deletion rights. Stale remove and role requests returned 400. Original display names remain visible in this revision. The pin clears build and recording attribution and labels comments Removed member. Address immutable ownership and legacy attribution without granting new privileges.

- E381 · AUTH / #1327 / UX · 2a146720. Before the fix four local Chrome trials left a revoked member editable after refusal. Two fixture administrators raced a removal or role change at 1440×900 and 390×844. Each now observed one HTTP 400 and one GET 200, the original error visibly announced, the dialog closed, the stale row gone and focus restored to a visible enabled control. A fifth synthetic browser test covered empty, HTML, blank-message and explicit failures and successful save with a failed refresh. Only readback repeats. Fleet uses its existing live status region instead of a toast. Check long lists, device browsers, VoiceOver and the fallback page.

- E382 · AUTH-LINK · f18b288b. Reconstructed issuerless invitation and password reset records from 0c9acf3a in two synthetic hub.json fixtures. This Tether format already stored URL-safe unpadded SHA-256 digests. The current writer preserved both across a workspace rename and restart. Admin listings exposed stable revocation IDs, no hashes or secrets. Anonymous and viewer listings omitted them. A viewer could not revoke. The control redeemed both, while admin revocation survived restart and returned 403 without cookies in the second trial. All 26 accounts tests passed. No historical binary run. Missing issuer identity precludes automatic revocation on demotion. Reconcile restores separately.

- E383 · P0-03 / L5 / L6 · c9145098. Five never-booted API 35 fixture variants reproduced 20 failed assertions. Unexpected userdata, edited, replaced, symlinked and hardlinked configurations were accepted and the directory cleared. Require generated bytes, held file identities, single links and no extra files through first launch. Never recursively delete a never-launched AVD. Each variant now blocks inventory, claims, retirement and replenishment while preserving fixture bytes. Restoration after failed retirement permits cleanup only. Nine Swift checks including all three required slot methods, 13 Android backend tests and ten checker tests passed. A fresh API 35 arm64 worker booted and retired under simulated pressure in a 17.495 s local trial. No altered guest was launched. Same-account concurrent changes during launch and crashes remain separate risks.

- E384 · L3-SPREAD · e661068e. For ranked A B C B, two waiting workers previously placed both B tickets on one worker. A second uneven three-worker case also failed. Reassign a surplus alternative when it can separate the repeated host, keep primaries fixed and emit each list in original rank order. No dispatch changes. Eight scheduling tests passed including a 16-worker, 64-ticket bound. Across tether-hub, tether-hub-link and tether-fleet-client, 426 tests passed, history::tests::measures_a_month ignored, strict Clippy and formatting passed. Rebuilt both CLIs and ran 15 local queue and browser cases including E381. No general optimality guarantee or independent Mac capacity test.

- E385 · CI-FRAME · [Hosted Android fbb42f47](https://github.com/ldakhoa/tether/actions/runs/49792695573/job/153404073761) failed during the video observation budget before a blue frame was confirmed. KVM, build, emulator boot and the agent connection worked. Agent exit verified. The log did not establish foreground state, a blue image, tap, red image or final AVD cleanup. Local arm64 with avdmanager Pixel 5 API 35 passed blue, one tap, red, exit and forwarding cleanup with largest packet 28,869 bytes. This is a different OS and ABI. Hosted dashboard and hub image passed on this revision. Core and iOS are pending at this checkpoint.

- E386 · SES / SES-RETURN / L1 / UX1 · 16 Dec continuation at 794f2411. Reviewed the original 149ea404 change and subsequent exact-hold guards. No uncommitted Sessions navigation changes. The checkout also contained pending review-attribution changes, debug-only wire counters and Android fixture diagnostics. Local Node 26.8.1 production builds and tests passed for Fleet (147) and Web Remote (798). The tests cover filtered neighbors, expired or replaced rows, safe sharing, exact link resume and refusal without fallback. Rebuilt standalone web assets. Both opt-in browser cases passed with the existing local debug binaries and isolated Chrome profiles on a demo Mac. QA resumed in another profile, an admin could not reuse that URL, End invalidated both profiles, replacement cancelled the old takeover prompt, a confirmed handoff displaced MCP, queued CI waited, and a cold guest released its marker. Swift test selection passed 151 methods, including a return notice at the protocol layer and the 69 required XML checks. The six hub sessions tests passed including ambiguous End and an older Mac. These are separate suites with overlapping cases. Check an actual browser notice on return, mobile Safari, canvas takeover, a mixed binary pair and app state after Wi-Fi loss. No hosted or native browser result from this run.

- E387 · CONTRACT / L1–6 / CI-FRAME / SAFE-WS · 16 Dec review at 19b35777. Read H/src/fleet.rs, fleet/queue.rs, http/devices.rs, tether-hub-link/src/{protocol,device_filter}.rs, the contributor schema, workflow boundaries and prior evidence. See the active release blockers above. The local extracted reference matches the registered pin and tag metadata. Checked all 547 changelog bullets, 83 roadmap rows, 52 English pages with 353 second-level sections, 75 API and 19 CLI headings and 93 issue and PR IDs including the supplement. The document digest includes Korean pages. This checks identity only. After E386, 610 comparison rows were open, 19 partial and one local. No parity percentage. The earlier local interactive Android rerun with wire diagnostics failed before a blue frame. Its iOS counterpart passed once. On fbb42f47 [Core](https://github.com/ldakhoa/tether/actions/runs/49792695534) passed. The [hosted iOS job](https://github.com/ldakhoa/tether/actions/runs/49792695424/job/153404074193) failed interactive frame and worker provisioning steps. Its private login step succeeded. Other steps were still running at this checkpoint. Android failure recorded in E385.

- E388 · SAFE-WS / CI-FRAME / PERF · Debug instrumentation and measurements in this commit on a5ecd43b. Local cargo test on tether-hub-link, tether-hub and tether-fleet-client passed 427 with one ignored. Fixture tests passed 93. Partial reads, half-close, both directions, invalid and duplicate reports covered. Fresh Android 15 and iOS 26.3 guests passed the owner race, targeted Watch taps, keyboard and cleanup. Both reached 65,536 B received by the hub from a Mac. See [measurements](WATCH-MEASUREMENTS.md#interactive-circuit-measurements-on-16-december-2026) for raw data, reproducible conditions and an earlier missing-blue failure. No inference of delivery, Internet, sustained throughput or exact rejection boundary.

- E389 · L5 / L6 / CI-FRAME · [Hosted iOS fbb42f47](https://github.com/ldakhoa/tether/actions/runs/49792695424/job/153404074193) failed on pressure-lock reacquisition and separately on stopped guest removal (both directories still linked after 45 s). This commit after 892ffc62 explicitly unlocks a pool's pressure descriptor on close or destruction. Locally, duplicating a locked directory descriptor and closing only the original left a separate opener blocked until explicit unlock. The regression keeps that duplicate open through both release paths and checks that repeated release cannot unlock the successor. macOS Swift XML counted 42 passes and three Android-only skips without live flags. With the iOS 26.3 runtime and Fleet doctor, all 43 required cases passed including stopped provisioning and retirement in 0.919 s. Ten verifier tests passed. Hosted cause remains an inference. Delayed storage removal and first install remain independent failures.

- E390 · CI-FRAME · Hosted fbb42f47 run [49792695424](https://github.com/ldakhoa/tether/actions/runs/49792695424/job/153404074193) verified the owner race, then timed out installing Pulse at 30 s. No hosted tap or keyboard result. The fixture in this commit after 152cd861 uses one 330 s budget for preparation with bounded list, install and launch stages, sanitized failures and a second exact booted-device check. Each mutation runs at most once. Watch retains its original 10 s response deadline. Ten timing tests and the 96-test JS fixture suite including them passed. Local iPhone 17 simulator, iOS 26.3, E388 flags passed ownership, ten targeted taps, keyboard, text and removal in a 77.124 s test. Boot verified at 30.054 s, preparation 15.625 s, grant 127.17 ms and first PNG after another 432.65 ms. Await comparable hosted iOS evidence.

- E391 · CI-FRAME · Android fixture on ea1c56ba. Reproduced no blue before deadline despite focus, then one request lost during activity recreation. A committed focused frame or completed entrance now enables readiness. Recheck stable app focus, screen, keyguard and synthetic event history before one tap. Require decoded blue, decoded red, one app click and teardown. Four fresh Pixel 5 API 35 arm64 AVDs passed, then two more passed with the final trace guards. Separate local Fleet contention, ten taps, keyboard and text passed. Fourteen Python tests, 96 JS tests and actionlint passed. See [measurements](WATCH-MEASUREMENTS.md#cold-android-activity-checks-on-16-december). Hosted Linux and the trusted Mac workflow remain separate open gates.

- E392 · L5 / L6 / CI-FRAME · After 7dc855ce, increase only the post-acknowledgement observation window for iOS cleanup from 45 to 120 s. Keep the device fenced, observe the original root and data, never repeat deletion and retain the marker on failure. The private harness waits up to 150 s for daemon exit. Local Swift XML passed 43 of 43 required cases including a simulated data directory surviving for 47 s, cancellation, refusal after substitution, and stopped iPhone 17 iOS 26.3 provisioning (0.654 s total, 0.191 s retirement). Ten verifier tests passed. E389's hosted linked directories were observed at the old cutoff. No evidence yet that a longer wait suffices there. Hosted Core [49792695534](https://github.com/ldakhoa/tether/actions/runs/49792695534), dashboard [49792695382](https://github.com/ldakhoa/tether/actions/runs/49792695382) and image [49792695535](https://github.com/ldakhoa/tether/actions/runs/49792695535) passed on fbb42f47 only.

- E393 · AUTH-MEMBER / #1327 · Commit the existing review client changes on ec6c1a61. A missing uploader previously left a leading separator and a recording without an author produced an incomplete download label. Render the available date and size and name the download by its date. Fleet Web (147 tests, including missing uploader and populated control) and Web Remote (798, including an empty-string author, rejected null and mismatched paths) passed during E386. No other build library changes since that run. Server-side attribution and a real account removal through the browser are still pending. Local results only.

- E394 · L1 / L4 / AUTH · Integrate published Tether main 153fe894 into fleet at 2b820541 to resolve PR #2 conflicts. A pinned tap resolves locally, rechecks the exact lease after targeting, records delivery before any post-tap observation and never retries input. A joined daemon neither enables the optional Jev chooser nor offers its credential tools. The standalone wrapper forwards approval checks. Local Core and FFI passed 1,062 tests, format and strict Clippy. Swift passed 8 daemon, 28 Remote, 18 simulator and 4 chooser cases. Both web builds and 147 Fleet and 802 Remote tests passed. The CLI builds, 5 Python tests and 135 flows passed. The 3 disk-gated video cases passed separately on a disposable volume. Both isolated Chrome journeys passed. Expanded Mac app run initially passed 35/37 with a registration race and an outdated disconnect assertion in simulated USB. Track separately. No hosted, real USB or third-party service result claimed.

- E395 · L1 / USB · Resolve both local failures from E394. Observe the alias in the asynchronous session inventory before showing it once alongside a raw ID and an invented ID. Require exactly the alias held. Unsharing revokes only the remote grant. Simulated unplug retires the original local session. Replug requires a different alias and a fresh local session with no inherited input. No change to device scope or production admission. On edf8e10b plus the assertions, Xcode passed all 37 selected Mac tests (FleetUSBTests, FleetModelTests, SettingsNavigationTests, JevSettingTests) and four consecutive test-without-building USB runs passed 8/8 each. No skips. Simulated hardware and a loopback paired browser only. Real hardware and hosted results remain separate.

- E396 · AUTH-MEMBER / #1327 · On e25d00fa the rename control in the expanded test returned the old uploader. Schema 11 adds nullable contributor IDs, leaves older labels private and keeps comment ownership separate from the displayed author. New reviews resolve names against the roster used at the last authorization check. Tether has no placeholder account. It keeps stable IDs internally. Old name-only rows are deliberately unattributed, even if a current member has that name. An interrupted second ALTER rolled back the first. Rerunning the migration worked. Checked two people named Alex, a rename, removal during an accepted multipart upload (401 after body delivery), count, list, detail, edit, preview, comments, both recording lists, exact file bytes, old credentials, two restarts and a same-email rejoin without deletion rights. Local locked hub suite passed 222 cases. Format and strict Clippy passed. The one manual synthetic month check passed separately (4,571,136 bytes for one Mac). The offline restore fixture passed. A restore of the old roster can undo revocation. No hosted upgrade or real mobile evidence.

- E397 · AUTH-MEMBER / #1327 / UX · 179ad81d, local Chrome and the real loopback hub with disposable accounts. An administrator removed a QA user via Team after verifying a simulator archive, a 64 px PNG comment and a silent WebM from a generated canvas. The former user's browser got HTTP 401. The review link still showed the comment text and loaded image under Removed member. The build and recording lost only their bylines. The recording link retained its path, accessible date and 476-byte download. Both 1440×900 and 390×844 passed twice without page overflow. The repeat run also passed all five Team refusal cases and the offline restore check (8/8). Media playback was outside this check. Web Remote uses the shared review component covered by E393. A live remote review during revocation, long rosters, physical mobile browsers and a deployed upgrade remain unverified.

- E398 · CI-FRAME / AUTH / L1 · Hosted e25d00fa. The [dashboard](https://github.com/ldakhoa/tether/actions/runs/49807193525), [image](https://github.com/ldakhoa/tether/actions/runs/49807193515) and [direct Android agent](https://github.com/ldakhoa/tether/actions/runs/49807193598) passed. See [Android measurements](WATCH-MEASUREMENTS.md#hosted-android-agent-on-16-december-2026). The [simulator workflow](https://github.com/ldakhoa/tether/actions/runs/49807193580) exhausted hosted macOS runner acquisition attempts without running a step. [Core](https://github.com/ldakhoa/tether/actions/runs/49807193487) passed both Linux jobs and Mac format and Clippy, then failed one of 198 CLI tests. Confirmed the bundled guide had 250 lines, one over its limit. Tighten the guidance to 246 lines and document the Fleet restriction on external choice. Keep the test unchanged. All 199 local CLI integration tests passed in the working tree, including the new capability case. Hosted Mac tests and real iOS CI are pending on the next revision. These runs predate E396.

- E399 · L2 / L1 / L3 / L4 / #1085 · On c1087e64 plus the wire field, three new hub checks failed before matching and revision invalidation were connected. The authenticated host provides six policy flags. Each virtual row contributes a canonical set drawn from 19 device features. Device filters require a revision. Unknown and duplicate requirements fail. Unknown announcements and attempted host flags are dropped. This differs from the pin's forward-compatible string pass-through. The vocabulary follows Tether's device model. Per-operation parity with all 16 Tapflow agent strings remains separate. A same-Mac pair with identical model, OS and platform selected only the device announcing logs. Withdrawing the feature invalidated only that row, fenced the stale inspection and pin, allowed an authorized sibling before dispatch and cancelled a stalled Mac claim without replay. Restoring a feature did not restore an old revision. Legacy wire decoding and CLI results with absent and unversioned rows passed. All 1,023 local tests passed across the hub, link, client, FFI and CLI. One manual history measurement was excluded (see E396). Format and strict Clippy passed. This revision defaults the native FFI field to an empty set until provider reporting lands. Native, MCP and hosted checks remain open.

- E400 · AUTH / L1 / CI-FRAME · Integrated Tether 0.6.1 (78f9f87b) into Fleet 16e4d2a4. Kept standalone Jev opt-in separate from a joined Mac. Paired browsers retain ordinary settings access on that Mac. The new scope, legacy bundle selection, generic setting and key commands were refused there. The approval wrapper still checks device, permission, log, replay and install authority. The first Remote package build caught a stale nil scope in that fixture. Changed it to the explicit off state and reran all 449 Remote Swift tests successfully. Local passes also include 11 Agent and 16 Daemon tests, 37 Mac app tests, 147 Fleet and 802 Remote web tests, the production web build, Rust format, strict Clippy and 2,317 Rust tests (one manual history measurement excluded). Web bundling still warns about large chunks. This is integration evidence only. Check hosted runners and real guest behavior separately.

- E401 · CI-FRAME / PERF · Local iOS 26.3 on 202de47e with the native inventory changes in progress. The test verified the target, racing owners, lost owner, Watch retirement and successor release. Boot status took 36.297 s and Pulse preparation 18.778 s. The first keyboard tree query missed its 10 s deadline. The diagnostic reported an undefined snapshot. The Mac reached 152 MiB free during this run. Causality is unproven. Simulator deletion was verified. The new regression reproduced the undefined diagnostic and now confirms a late first or second read fails with its ordinal and duration only. The deadline, success assertions and once-only input policy are unchanged. All 14 local input fixture tests passed. Full interactive result remains failed for this attempt. Repeat after recovering disk space.

- E402 · L2 / L4 / L7 / #1085 · On 202de47e with the E401 diagnostic. Swift providers publish a stable, optional subset of device features through the FFI mask. Tests cover legacy decoding, all 19 translations, unknown bits, physical exclusion, stopped and booted Apple reports, tvOS and identical Android models with different hinge, screen and region settings. The same advertised set drives the CLI and MCP. A mismatched iOS pin stayed untouched even when two emulators qualified. Only the connected emulator became busy and release freed it. Local Core and FFI tests passed 1,063 with format and strict Clippy. Swift passed 255 Core, 15 Simulator, 22 Android, 26 Agent and 31 Daemon tests with six opt-in Daemon cases skipped. Both CLIs built. Five mixed and cold demo cases and 37 Mac app tests passed. The new Android 15 emulator passed filtered discovery with its revision, competing owners, Watch, ten taps and exact keyboard text. The fresh iOS 26.3 retry passed the same checks and verified simulator removal after E401. See [native measurements](WATCH-MEASUREMENTS.md#native-feature-selection-on-16-december-2026). Verify on independent Macs, mixed versions, hosted guests and real foldable configurations. Do not equate native option bits with the pin's 16 operation names.

- E403 · L1 / L3 / AUTH / CI-FRAME · The [hosted Core run](https://github.com/ldakhoa/tether/actions/runs/49813581759) on 202de47e passed both Linux jobs and Mac format and Clippy. The Mac test for the first connection callback saw Disconnected first. A watch receiver retains only the latest value. Deliver the initial state and every transition in order through HostActions outside the watch lock. Preserve snapshots for status displays. The Swift regression on d7bc140f also reproduced pending checks becoming valid after the first welcome and after an identical reconnect. Rotate connection identity at welcome. Explicit stop before welcome reports Connecting and Stopped once. A reconnect to the same Mac name and ID drops all three pending operations. The hosted link gate now requires the new reconnect and inventory checks. Local Rust format, strict Clippy, 367 tests (one manual benchmark excluded), 27 Agent tests, 10 verifier cases and both builds passed. Repeated both Mac FFI status tests 100 times and both connector tests 20 times each with zero failures. Seven required Mac link cases passed under the exact CI filter. Local Chrome and demo run passed 49 of 52 including simultaneous human, MCP and CI claims, hub loss, permissions and per-Mac isolation. Six demo clients each received eight grants, waiting through five grants at most including their own. The three disk-reserve skips passed on a disposable 2 GiB APFS volume. A separate full 128 MiB journal image refused a cold boot before any step and recovered after restart. Another 97 JavaScript fixtures and five simulator guard tests passed. Hosted [hub image](https://github.com/ldakhoa/tether/actions/runs/49813581701), [Android agent](https://github.com/ldakhoa/tether/actions/runs/49813581910) and [dashboard](https://github.com/ldakhoa/tether/actions/runs/49813581532) passed on 202de47e. Its [iOS handoff step](https://github.com/ldakhoa/tether/actions/runs/49813581417/job/153476835006) failed. These hosted runs precede E401–403. Independent Macs and hosted verification of this fix remain open.

- E404 · CONTRACT / L2 / L7 · Added [operation-by-operation checks](AGENT-OPERATIONS.md) to 8dd54c3c. The pinned vocabulary and iOS provider list have 16 entries each. The Android provider declares 14, excluding launch environment and keyboard language reset. Thirteen rows have partial evidence and three are open. None is closed. Tether drops unknown device names and stages build bytes over an authorized circuit. The pin forwards unknown capability names and includes an installer ticket with a legacy path. Record differences separately from platform tests. The index checker also verifies the SHA-256 of four pinned source files and compares declarations without importing code. Require valid local evidence IDs. No additional guest, CI or compatibility result follows from this index.

- E405 · BETA / CI / SAFE · 16 Dec, assessment of the pushed build 202de47e and local fixes through b92a7481. The [dashboard](https://github.com/ldakhoa/tether/actions/runs/49813581532), [image](https://github.com/ldakhoa/tether/actions/runs/49813581701) and [Android agent](https://github.com/ldakhoa/tether/actions/runs/49813581910) completed successfully. Core failed on Mac status ordering. The [iOS job](https://github.com/ldakhoa/tether/actions/runs/49813581417/job/153476835006) failed the interactive step, passed cold boot, pool and clipboard steps and was still running at review. A local reader regression against b92a7481 drained all 24 MiB sent to an unconsumed Swift sequence and cancellation left the connection open on both TCP and WebSocket. Test-only guest demos remain possible. No beta approved.

- E406 · SAFE-WS / CI-FRAME · On b92a7481 the shared circuit reader accepted a fragmented 65,537-byte message and a custom socket handed its first byte to the application. Both regressions now pass. Mac and hub use the same 65,536-byte frame and message bounds for binary data circuits. Control and Watch retain independent limits. A header alone suffices to reject an oversize frame with and without masking. Local format, strict Clippy, both CLI builds and 434 Rust tests passed with one ignored. The slow-reader check then required 2 MiB of new data after another circuit had replied. It passed five times including one measured stall at 3.1 MiB. An abrupt client drop released the test Mac producer and a second neighbor request succeeded. The real Android 15 rerun passed owner contention and Watch retirement but failed typed-text verification at tree read 5 (1,924 ms for that read, 10,000 ms budget). Minimum host free space was 45.8 GiB. An iPhone 17 on iOS 26.3 passed contention, owner loss, Watch retirement, ten taps, keyboard checks and deletion. Grant took 119 ms and the first PNG another 342.36 ms. A 152,182-byte PNG and 61,988-byte screenshot passed. Peak from the Mac and to MCP was 65,536 bytes. The debug binaries predate the Swift reader change. No conclusions about real Web Remote keyframe sizes or hosted results.

- E407 · SAFE-WS / BETA · Both Mac TCP and WebSocket readers consumed the entire 24 MiB fixture when the application was idle. Cancelling a task waiting for more bytes left the real connection open on both transports. RemoteChannel now schedules a receive only when asked for a chunk. Cancellation closes the connection. The last TCP bytes are delivered before EOF. On the private WebSocket listener exactly 1 MiB passed, one byte over was refused and a separate connection exchanged messages before and after. Larger writes split correctly. Both slow readers held pending writes and then drained all 24 MiB in order. Local full TetherRemote with warnings as errors passed 455 tests, zero skipped. Ten further executions of the six RemoteChannel checks passed with all ten XML reports checked. No resident memory plateau, WAN latency or device density inferred from a socket test.

- E408 · CI-FRAME / SAFE-WS · [Hosted 202de47e](https://github.com/ldakhoa/tether/actions/runs/49813581417/job/153476835006) finished. Only the interactive step failed. Despite a late inventory read, pinned contention, owner loss, Watch retirement, successor release and Pulse preparation succeeded. The final disconnect_device reported an error. The old finally clause could replace an earlier failure, so neither the outcome of the input checks nor the reason for disconnect can be inferred. The guest was removed. Cold suite, stopped pool, clipboard, clean login between two leases, daemon loss, expiry and all subsequent checks passed, including 61 cleanup, 11 device identity and five link cases. The new harness checks once, disconnects once and preserves both failures. An optional screen check cannot replace a failed tap. It reports fixed MCP categories, redacted progress, lease endings and predicate flags on late keyboard replies. No deadline changed. All 100 Node and 15 Python fixture tests passed locally. Two new Android 15 guests with the keyboard diagnostic passed after the E406 failure. The first needed 3.39 ms to grant and another 219.11 ms to the first PNG. Repetition alone cannot resolve intermittent keyboard delivery. Recheck the complete path on hosted and local guests.

- E409 · L1 / L2 / L7 · Three local regression checks failed before the inventory fix. The hub offered a second reservation on A while a was held, retained a dispatched circuit when an alias appeared, and confirmed a browser hold despite a physical alias. These were synthetic reports, not an observed double dispatch on a real device. Validate the complete report at both ends before capping inventory. Never truncate keys into another lease. A fresh report can restore supply only with a new revision. Keep unrelated hosts and siblings available. Coverage includes a duplicate beyond 500 rows, Unicode, malformed holds, legacy reports and a single-use worker. Two old load and status fixtures failed because they used equal name lengths as device IDs. They now use distinct stable IDs with the original count assertions. Rust format, strict Clippy and 480 tests across four packages passed, one manual history benchmark ignored. A further E408 Android 15 run using the earlier E406 binaries reproduced the input failure. All ten taps and ten renewals completed. The keyboard was visible but the field still empty on reads four and five. Disconnect succeeded. The series stopped on this failure. Diagnose focus and input delivery separately.

- E410 · L1 / L6 · Local 40c17729 hub, authenticated loopback HTTP and WebSockets, two Rust connectors with identical credentials and device IDs. Replace the first during capture, tree read, buffered screenshot release or an accepted cold boot. The three old reads returned 502 with no capture. One dispatched boot lost its circuit. The second connector received zero automatic claims. The stale revision failed, an explicit fresh boot completed once and late teardown left its ownership intact. All four cases also passed ten repetitions each. The library integration suite passed 39 tests. Format and Clippy with warnings denied passed. Test providers acknowledge boot without a guest. Repeat across actual Macs. Changelog L481 names a rebound error and follows shutdown across replacement. Fleet reports lost transport and requires explicit reconciliation. Never replay an issued action.

- E411 · CI-FRAME / SAFE · Local standalone binaries at 40c17729, E410 test-only change. On a fresh Android 15 AVD an empty field persisted after six pre-IME key-downs, no dispatch or edits, ten verified taps, ten successful lease renewals and disconnect. Pulse records only fixed event names. Installing the fixture includes its nested editor. Suppress first-use stylus handwriting on the isolated keyboard guest with readback. Three consecutive fresh runs passed. A fourth also passed with adb pinned to a verified transport. All four emulator PIDs retired. One local iOS 26.3 run passed and the simulator was removed. See WATCH-MEASUREMENTS. Signed Pulse and login APKs built, 103 Node and 29 Python checks passed. No changes to production input, the text deadline or Mac preferences. Investigate other keyboards and devices. On the same PR head 40c17729 the six other checks passed but iOS job [153526444424](https://github.com/ldakhoa/tether/actions/runs/49827533855/job/153526444424) failed steps 9 and 10. Keep integration and invitations blocked.

- E412 · L2 / L3 / SES · Local hub, CLI and two Demo connectors from 40c17729, fixture on 13c8e5be. Chrome stayed open while the primary stopped and reconnected. CLI and MCP agreed on session IDs and revisions. Old pinned flows and connections refused. A queued model match used the live neighbor, cancellation freed it and a subsequent flow passed. A new connection with the returned revision succeeded. The four-test filter also checked mixed capabilities, Mac replacement and queue contention. The two browser journeys in Fleet/README.md passed together. No network partition, separate Macs or native guest exercised here.

- E413 · SAFE-WS / L1 / VID · Local 0da91dca with new opt-in probe. One fresh Pixel 5 Android 15 and one iPhone 17 iOS 26.3. Chrome recorded whole binary messages and first canvas draws on separate initial and resumed documents. The QA hold kept the same ID. A competing MCP request failed as busy. Release allowed ten Watch taps and exact text from MCP. The simulator was removed. See WATCH-MEASUREMENTS for times, sizes and limits. All 106 Node and 29 Python fixtures passed. The demo, emulator and simulator checks use loopback. Check high motion, a throttled viewer, long sessions, physical mobile browsers and hosted runners.

- E414 · CI-FRAME / P0-03 / L6 · [Hosted 40c17729](https://github.com/ldakhoa/tether/actions/runs/49827533855/job/153526444424) failed three steps on iOS 26.5. After ten verified taps the first query_ui_tree timed out at 12037 ms and disconnect was refused. Shared boot returned refusal or failure. The private interruption case timed out checking ownership before the intended loss. The latter two tests saw 12.45 and 14.84 s runner sampling gaps on three cores at 99.3% and 99.6% busy. These are correlations. Two different private accounts passed login isolation and retirement. The other six PR jobs passed. Keep PR #2 on hold. Local iOS 26.3 on dded0e20 with the new test required an additional first observation of an empty field and hidden keyboard within the native 60 s tool budget. It took 4965 ms. The original 10 s keyboard checks, 180 s frame budget, ten taps, ownership race, release and guest removal all passed. A separate shared cold run booted in 25859 ms, verified login, permissions, Watch, JUnit and removal. 108 Node and 29 Python tests passed. Check all three failed paths again in CI. No production deadline changed.

- E415 · U3 / U4 · Scope clarification, 16 December. Defer standalone native Fleet clients for iOS and Android. Desktop and mobile acceptance still covers the browser dashboard and Web Remote. Device provisioning, input, streaming and cleanup still require real simulator and emulator evidence. This is a scope decision only. No release gate changed to passed.

- E416 · CI-FRAME / P0-03 / L6 · After E414, 33 local TetherSimulator and 49 TetherDaemon tests, 108 Node and 29 Python fixtures passed. A missing device set reported only starting. A fresh shared iPhone 17 on iOS 26.3 with the rebuilt debug daemon reached all six named stages once in order. The harness observed starting at 3977 ms and ready at 30664 ms. The single grant took 3808 µs and the boot request took 26833156 µs. Verified login isolation at first launch, retained state through reinstall, JUnit, Watch, disconnect and simulator removal. A stage by itself cannot establish permission or cleanup. Repeat shared and private boots under hosted load. No change to lease timing, ownership checks or retry behavior.

- E417 · CI-FRAME / L4-PROOF / SAFE-RENEW · [Hosted 5690c0a0](https://github.com/ldakhoa/tether/actions/runs/49839060778/job/153567355014) failed on macOS 26.7.3, Xcode 26.6, iOS 26.5. Ten verified taps preceded a first tree timeout observed after 82410 ms. Disconnect was refused. The two-account test lost its lease during first boot. Attempt 27 took 6644747 µs against the 4 s renewal budget on a three-core runner at 99.2% busy. No login isolation result from that attempt. Cold shared login and private daemon loss both passed. The other six PR checks passed. Local iOS 26.3 targeting the same revision and input flags passed in 72.64 s with a 4364 ms first read. Separate Android 15 checks passed for idle warm retirement with synthetic pressure and empty clipboard on a replacement. The new CI setup waits for cache preparation on the disposable VM before creating any device. Actionlint passed. Actual cache state and impact were unknown on 5690c0a0. Recheck on a new VM. Keep the 4 s renewal and 5 s local proof deadlines.

- E418 · CI-FRAME / U4 · Two new Node cases failed on 5690c0a0. After launch the iOS keyboard fixture now requires two consecutive read-only preference queries under 2500 ms each within the existing 330 s setup budget. The first UI tree can require four guest commands. The threshold is a preparation heuristic. Every check revalidates the exact test guest. A stalled response resets the count. Deadlines, changed identity, empty and failed responses abort without replay. Record only durations. The first tree still has 60 s, transitions have 10 s each and the interactive section has 180 s. On local iOS 26.3 using the E417 checkout with the new fixture, preference reads took 1053 and 714 ms, Pulse preparation 16160 ms and the first tree 3739 ms. Pinning, handoff, ten taps, exact readback, screenshot and removal passed in the same run. All 110 Node and 29 Python checks passed. Hosted behavior remains unverified until a new run completes.

- E419 · CI-FRAME / L4-PROOF / SAFE-RENEW · [Hosted b949e61f](https://github.com/ldakhoa/tether/actions/runs/49849645972/job/153605085522) had a usable iOS 26.5 shared cache. Both 30 s inventory reads timed out after bootstatus (114.869 s). The guest was removed. No handoff, Pulse or keyboard result on that guest. The shared login and two private logins confirmed release with peak renewal times of 1.356, 2.810 and 1.831 s respectively. Both private devices retired. Quarantine after daemon loss and the six other PR checks passed. On this revision local iPhone 17 selection rejected iOS 27.1. The newest compatible runtime was 27.0. Handoff, ten taps, exact keyboard input, screenshot and verified removal passed there with a 4209 ms first tree read.

  The frame fixture now gives one read-only inventory call after boot up to 120 s inside the same 180 s non-boot budget. Preboot lists retain 30 s each. Reject late results and check elapsed time before daemon startup. A simulated 75 s read previously timed out and a late success escaped detection. All 111 Node and 29 Python fixtures passed after the change. A separate local sweep of 28 preboot and post-boot timing combinations confirmed both boundaries and boot counts. The new live simulator check is queued behind another local session at commit time. Repeat hosted input, release and isolation on the next head.

- E420 · CI-FRAME / L4-PROOF / SAFE-RENEW · On 77fc58cc local iOS 26.3 confirmed the E419 change. The two frame inventory checks took 1149 ms in total and the first tree 4055 ms. Handoff, ten taps, keyboard, screenshot and removal passed. On [GitHub iOS 26.5](https://github.com/ldakhoa/tether/actions/runs/49859804229/job/153641263261) inventory took 44827 ms. Two guest preference reads took 1238 and 723 ms, then ten taps passed. The first tree and disconnect timed out after 60506 and 12843 ms. The shared cold suite reached seed termination before an ownership reply arrived at 5573656 µs against 5 s. Release was unconfirmed. Both simulator removals were verified. The shared suite sampled 99.9% CPU busy across three cores with a 9937 ms gap. This does not prove the cause of either timeout. Private login isolation and daemon loss passed, as did all six other PR checks.

  On the hosted interactive path, verify the same generated guest before each read. Sample defaults domains and the accessibility notification state four times at least 10 s apart, allowing under 2500 ms per read and under 2500 ms wake delay. A late read or wake restarts the count within the original 330 s preparation budget. A failed command or changed target stops the test. No preference writes, notification posts or tree reads in this probe. The hold still requires the first real UI tree in 60 s and subsequent transitions in 10 s. Record host busy time separately during the hold. The 4 s renewal and 5 s proof checks are unchanged. Actionlint, 113 Node and 29 Python tests passed locally. On a fresh iPhone 17 simulator with iOS 26.3 before adding the hold measurement, four samples took 35967 ms. The slowest read took 980 ms and the first UI tree took 3526 ms. Handoff, ten taps, exact keyboard input, screenshot and removal passed. Separate local sampling exercises confirmed a single release on success and on a simulated frame failure. The second simulator run with CPU sampling is pending at commit time. Verify the hosted keyboard and cold shared login on the same revision before making any readiness claim.

- E421 · CI-FRAME / SAFE-RENEW · [Hosted eb90697c](https://github.com/ldakhoa/tether/actions/runs/49873345269/job/153689196485) verified owner handoff, ten Watch taps, a first tree in 12305 ms and disconnect. The four readiness samples took 46353 ms. During the hold three cores averaged 99.5% busy with no timer gap above 1247 ms. The focus sample and its successor both showed a focused empty field and visible keyboard. The third read took 2196 ms and crossed the single 10 s deadline. No hosted typing or screenshot pass. Guest removal was verified. Shared login, private login pair, daemon-loss quarantine and the six other PR checks passed. The shared ownership responses peaked at 1.377 s. Locally the same revision completed the iOS 26.3 shared suite with 17 checks peaking at 1.263 s. Interactive iOS 27.0 passed with first tree 2888 ms and 40.9% busy across 18 cores during the 20.723 s hold. Both local simulators were removed.

  A synthetic trace reproduced the late third read. Give initial focus and subsequent stability their own 10 s deadlines. Together these can take up to 20 s within the unchanged 180 s non-boot budget. Only a timely focused empty field starts the second clock. A separate focused tree must confirm the same visible state after at least 400 ms or hidden state after 2500 ms. An intervening change restarts only the stability interval. No repeat tap, toggle or typing. Android keeps its original checks. Local actionlint, 116 Node and 29 Python checks passed, including both exact deadline failures, keyboard changes, lost focus and both stability intervals one millisecond early. A separate sweep checked 40 combinations of deadlines and visibility, plus Watch loss at confirmation. A live iOS 26.3 run remains queued behind another local simulator session at commit time. Verify all hosted steps against the next head.

- E422 · CI-FRAME / SAFE-RENEW · On 7ddfefef the local iPhone 17 with iOS 26.3 confirmed the first tree in 3370 ms, focus in 662 ms and a stable keyboard in another 1166 ms. Both this simulator and a local Pixel 5 AVD running Android 15 API 35 passed handoff, ten Watch taps, exact text readback and screenshot checks. The simulator was removed and the emulator process exited.

  [GitHub 7ddfefef](https://github.com/ldakhoa/tether/actions/runs/49884212348/job/153727638158) spent 45.274 s on frame inventory, then passed handoff. The second Pulse inventory call hit its 30 s limit between installation and launch. Guest removal passed. No hosted tap or keyboard result. The separate shared cold login finished with 101 renewal attempts and a 2.897 s peak on three cores averaging 98.6% busy. The first private login completed. The second private boot lost its lease at attempt 37. One poll took 897 µs. The first wake request came at 162449 µs. The task missed its 4 s deadline without another poll. It reported the timeout at 15.545 s. The VM sampled 99.9% busy and the harness timer gap reached 9.343 s. The cause remains unconfirmed. No proof of second login isolation or a confirmed release from the CLI. The separate daemon-loss quarantine case and the six other PR checks passed.

  A synthetic 75 s inventory call reproduced the post-install timeout. Pulse now shares the 120 s post-boot listing cap from E419. Every name, UDID and boot state check still reads fresh data within the original 330 s preparation budget. An expired deadline or uncertain identity stops the test before the next dispatch. The test reports the check count, pre-install and pre-launch durations and the maximum read time. No change to boot, hold, input or renewal limits. Actionlint, 118 Node and 29 Python checks passed locally. A separate sweep of 120 cases across all twelve inventory positions included 119999 ms success, 120000 ms failure, command timeout, malformed, missing, duplicated, stopped, renamed and replaced devices. On a fresh local iPhone 17 with iOS 26.3 the twelve inventory checks peaked at 1075 ms before launch. Setup took 47722 ms. Handoff, ten taps, input, screenshot and simulator removal passed. The same Android 15 test passed with the updated fixture and the original emulator PID exited. Five local Rust deadline and interrupted boot tests passed 20 repetitions each with tracing. These confirm refusal on late work in simulated time. Verify hosted input and both private logins on the next revision.

- E423 · CI-FRAME / SAFE-RENEW · The first three attempts at [7c4aab6d](https://github.com/ldakhoa/tether/actions/runs/49893659059) received no GitHub macOS runner. [Attempt four](https://github.com/ldakhoa/tether/actions/runs/49893659059/job/153797495508) completed all 20 Pulse inventory checks with a maximum time of 16113 ms on iOS 26.5. Owner handoff, ten taps and the first tree in 12817 ms passed. Pulse reported the exact edited value and a hidden keyboard. The test required both the edit and visible keyboard in one tree. A sixth tree reached the 10 s deadline. The old focus flag matched only an empty label, so it could not establish whether the edited field kept focus. No keyboard or screenshot pass. Disconnect and simulator removal succeeded. Shared cold login passed with 67 renewal attempts and a peak of 3373521 µs. On the first private boot, renewal 30 timed out at 4419704 µs. Its first wake came at 4008184 µs, already past the 4 s deadline. The three cores averaged 99.4% busy. No confirmed release or two-account result. The independent daemon-loss quarantine case and the six other PR checks passed.

  Three new local tests failed before the change, including the hosted hidden keyboard pattern. For iOS, read focus from the complete expected value. If the software keyboard stays hidden after one hardware submission, require focused exact matches at least 2500 ms apart within the same 10 s. Only then issue a separate show request. Require the exact focused value with the keyboard visible and restore the initial keyboard state. Keep both toggle directions, the original 180 s non-boot limit, Watch, screenshot and no replay. Report only the additional hidden-state flag. A transient hide alone never authorizes another toggle. A stale or wrong value, missing focus, failed toggle or late reply cannot establish success. Actionlint, 121 Node and 29 Python tests passed locally. A separate 120-case sweep covered the stability and deadline boundaries, focus and Watch loss, wrong input and an ambiguous reply. On two fresh local iPhone 17 simulators with iOS 26.3, the normal run and a controlled dismissal immediately after one entry both passed. Only the latter reported keyboardHiddenAfterTyping. Each run checked handoff, ten taps, exact input, a screenshot and removal. The same checks passed locally with an iPhone 17 on iOS 27.0 and a Pixel 5 AVD on Android 15 API 35. Simulator removal and emulator process exit were verified. Recheck hosted iOS on the next candidate.

- E424 · CI-FRAME / L4-PROOF / SAFE-RENEW · [1b1d5778 attempt 1](https://github.com/ldakhoa/tether/actions/runs/49911499814/job/153825667591) completed the full iOS 26.5 interactive test. Pre-launch inventory took 34407 ms. The 26 checks and 11 samples fit into 296113 ms of preparation. Pulse verified ten taps. The first UI tree took 11546 ms. Pulse confirmed keyboardHiddenAfterTyping, the exact value after showing the keyboard and a 61146-byte screenshot. Simulator removal passed. The separate shared cold test confirmed login state through reinstall, then Watch closed before its first frame. The host reported PeerDuringFrame. The harness timer gap reached 38137 ms on three cores at 99.4% busy. The private login test lost renewal 28 at 6087952 µs. The daemon-loss case failed its 5 s local proof before the planned interruption.

  [Attempt 2](https://github.com/ldakhoa/tether/actions/runs/49911499814/job/153865197667) on the same revision verified ten taps. The first UI tree request returned an error after 21338 ms. The previous error label did not identify the cause. Disconnect and removal succeeded. The shared cold suite passed with a 1972015 µs Watch wait and verified removal. The first private account completed login, reinstall, Watch and disconnect. The second private boot exceeded the 4 s renewal limit at attempt 31. There was one 671 µs poll and the first wake was at 2841356 µs. The timeout was observed at 4521488 µs on a host at 99.5% busy. Boot outcome, release and isolation across both users remain unconfirmed on that run. The private interruption test reached bootstatus at 14928 ms and reported a boot failure at 319209 ms. The host recorded disconnect after 85 renewals, with a 3540583 µs peak. The planned daemon loss was never exercised. The other six PR checks passed. Neither attempt passed all four live suites. Locally the same cold suite took 44.70 s on iOS 26.3 and 49.33 s on iOS 27.0. Both simulators were removed. Seven Rust tests covering slow or cancelled captures and expired ownership passed 20 repetitions each.

  An inventory check took 57715 ms during guest preparation on attempt 2. Its position in the readiness sequence was unknown. Before the change, a synthetic stall between responsive guest reads counted as a healthy pair. Now both identity checks plus both guest commands must fit one 10 s sample interval. A stall resets the count. The test still requires four consecutive pairs, each guest read under 2500 ms, within the original 330 s budget. Five exact Mac errors now have fixed labels and all other content stays private. Record VM pressure and paging counters before and after hosted test runs. These machine-wide snapshots cannot attribute stalls to a process. No changes to permissions, lease deadlines, input dispatch or job requirements.

  Actionlint, Bash syntax, ShellCheck at warning level, 122 Node and 29 Python tests passed locally. A sweep of 156 cases checked identity and timing at all twelve initial inventory positions, including the 10 s boundary and 57715 ms stall. A separate 64-case shell check covered platform, runner flags, unavailable counters and preserving exit status. On a fresh iPhone 17 with iOS 26.3, the slowest pair took 2177 ms and the first UI tree 3310 ms. Handoff, ten taps, keyboard, screenshot and retirement passed. The same path passed and the guest was removed on iOS 27.0 with a 1150 ms maximum pair and a first tree in 2762 ms. A separate local Pixel 5 on Android 15 API 35 passed handoff, ten taps, exact keyboard readback and screenshot. Its process exited. No VM counters appeared on any local live run. Verify all scenarios together on a new hosted run.

- E425 · L4-BOOT / CI-FRAME / P0-03 / SAFE-RENEW · [2b8202df attempt 1](https://github.com/ldakhoa/tether/actions/runs/49932303815/job/153898789433) on GitHub iOS 26.5 verified handoff, ten Watch taps, the first tree in 10265 ms, exact keyboard readback, screenshot and removal. Shared cold login passed. Both private accounts used distinct devices and both retired. The private interruption test stopped before dispatch. The CLI hit its single 60 s post-boot inventory deadline after the simulator reported ready. The Mac recorded disconnect after 63 renewals. The runner timer gap reached 24437 ms. A local shared iOS 26.3 run on that revision passed in 45.18 s with removal, along with 24 Rust probe, external command and ownership tests.

  [Attempt 2](https://github.com/ldakhoa/tether/actions/runs/49932303815/job/153920895470) passed the interactive flow again, with a 10003 ms first tree. Shared login and the interruption test passed. The driver exited, Watch ended, release remained unconfirmed and restart was denied before and after explicit simulator removal. The first private login passed. The second boot reported display at 394211 ms and failed at 444548 ms without reporting interface. The Mac disconnected after 47 renewals with a 1379551 µs peak. The three-core 7 GiB VM reported 99.9% busy during the second boot and zero additional swapouts across the two private sessions. These measurements do not establish a cause or prove that the framebuffer was available at failure.

  Neither iOS attempt passed all live steps. The other six checks passed. [Android setup](https://github.com/ldakhoa/tether/actions/runs/49932304057/job/153898790418) failed while unpacking the API 35 image. A [clean rerun](https://github.com/ldakhoa/tether/actions/runs/49932304057/job/153906004446) on the same revision verified a blue frame, one tap, a red frame and both process exits.

  Two local regressions failed with the old independent deadlines. One simulated a first framebuffer after 50 s. The other checked refusal of a new interface probe after 150 s. A dedicated worker now shares the existing 150 s between framebuffer and SpringBoard checks after bootstatus. Each check has a 120 s cap. A display that takes 50 s leaves at most 100 s for SpringBoard. Shared devices retain 30 s and 120 s. The polling loop checks the absolute deadline and cancellation before and after each probe. A blocking XPC read may still return late. The 360 s Fleet boot, inventory, ownership and renewal bounds are unchanged.

  Locally, 371 TetherSimulator tests passed with warnings as errors, 45 skipped. The hosted filter ran 31 locally and verified all 24 required names, including seven readiness cases. The verifier rejected 35 reports with a missing or duplicated readiness case or one marked failed, skipped or in error. All 43 daemon cases passed, including stopped iOS 26.3 provisioning and retirement. Actionlint, 122 Node and 29 Python fixtures passed with loopback and process priority controls available. The rebuilt debug daemon and CLIs passed the shared cold login, Watch and removal test on fresh iPhone 17 simulators in 44.81 s on iOS 26.3 and 51.93 s on iOS 27.0. No local live private boot was attempted on the developer account. Repeat both private scenarios together on GitHub. Keep the post-boot inventory timeout and cold boot reliability open.

- E426 · CI-FRAME / L4-BOOT / SAFE-RENEW · GitHub could not allocate a Mac for [75574eed attempt 1](https://github.com/ldakhoa/tether/actions/runs/49946528635/job/153947562979). No steps ran. On [attempt 2](https://github.com/ldakhoa/tether/actions/runs/49946528635/job/153955810839) the interactive test verified handoff, ten taps, a first tree in 9767 ms, keyboard readback, a 61282-byte screenshot and removal. It failed the aggregate 180 s runtime check. Inventory around the boot helper consumed 97895 ms. A fresh local iPhone 17 on iOS 26.3 passed in 101.36 s total, with 1003 ms inventory, a 3054 ms first tree and verified removal. The other six PR checks passed.

  On the three-core 7 GiB GitHub VM, renewal four during shared boot took 4123023 µs. First private login passed. Renewal two during the second private boot took 4363343 µs at 100% CPU busy. Both timeouts stopped access with unknown boot and unconfirmed release. The shared simulator was removed. The separate daemon-loss test started at memory pressure level 2. It failed at bootstatus before the planned disruption. CPU averaged 100% busy. The runner timer gap reached 12241 ms. Swapouts increased by 18888 pages of 16384 bytes. These observations cannot establish causality.

  The private test wrapper entered the memory check at the general build threshold of 4. A local test reproduced immediate startup at warning level 2. The wrapper now uses the same wait settings as the shared simulator wrapper under both locks. Wait at warning or above before starting the suite, up to 300 s by default. The suite still runs if pressure persists. No extra wait during a lease, no deadline change during boot or operation and no retry. The wait runs once per suite, so the second private login still tests a consecutive boot.

  Six local shell scenarios with simulated pressure and waits verified normal startup, recovery, persistent warning, custom thresholds, critical pressure and a disabled wait. Exit code 23 propagated in every case. Actionlint, Bash syntax, ShellCheck at warning level, 123 Node and 29 Python fixtures passed. Verify a complete hosted run. Keep the frame deadline, renewal under CPU saturation and interrupted cleanup open.

- E427 · CI-FRAME / SAFE-RENEW · GitHub could not allocate a Mac for [103a84d3 attempt 1](https://github.com/ldakhoa/tether/actions/runs/49957536597/job/153984385566). No steps ran. On [attempt 2](https://github.com/ldakhoa/tether/actions/runs/49957536597/job/153991945600) iOS 26.5 verified ownership handoff, ten taps and the first tree in 11391 ms. The MCP test client stopped waiting for type_text after 12007 ms. Disconnect was refused. The edit and hold release were unconfirmed. The simulator was removed. Runner CPU was 99.6% busy over the 58734 ms sample. These observations do not identify which part of typing was slow.

  The shared cold login, permissions, Watch frame, disconnect and simulator removal passed. Two private accounts each received a fresh device. Both verified login isolation, clipboard state, reinstall and retirement. Peak renewal times were 791633 µs for the shared suite and 1987606 and 1498581 µs for the two private suites. In a separate run, killing the daemon stopped the driver and Watch. Release remained unconfirmed and the Mac refused restart before and after explicit simulator removal. The other six PR checks passed.

  First use of SimulatorSession.typeText can involve two guest preference commands, each limited to 30 s, and a password sheet check. The fixture now applies the same 60 s ceiling as the first tree to the single iOS typing reply. The 10 s focused value check starts on acknowledgement. Both count toward the same 180 s interactive limit. Production timeouts and other test calls are unchanged. Two cases failed on the old fixture. The new cases reject a reply at or after 60 s, loss of Watch, missing receipt and an echo at 10 s. Actionlint, 125 Node and 29 Python checks passed.

  Local debug loopback on fresh guests verified handoff, ten taps, keyboard transitions, exact text and screenshots. On an iPhone 17 with iOS 26.3 the first tree took 3504 ms and the typing reply took 3079 ms. The simulator was removed. A Pixel 5 Android 15 ARM64 emulator passed with its original deadlines and its process exited. In a separate iOS 27.0 trial, pausing the MCP stdout reader for 13 s produced a 13005 ms reply. One submission, full readback, Watch, release and deletion passed. This was an injected delay. Repeat the complete hosted flow before merging. Reliability across hosted VMs and full Android Fleet CI remain open.

## Measurement and release protocol

Record commit, date, hardware, OS, SDK/runtime, device profiles, power and thermal state,
browser/codec, resolution, FPS, video and audio settings, topology, RTT, loss and bandwidth.
Separate idle, warm and clean cold samples. Report sample count, raw timings, p50/p95/p99,
failures and cancellations. Time request → grant, grant → first usable frame and input →
visible response separately with a monotonic clock. Sample per-process and host CPU, RSS,
memory pressure, dropped frames and queue wait at steady load. Increase concurrent sessions
one at a time until an agreed budget or safety limit is reached. Include at least two Macs,
same-device races, unrelated parallel devices and loss during boot, dispatch and cleanup.
Stop before host exhaustion. Record tested density and teardown leaks, including failed trials.

At each milestone attach commit, environments, reproducible commands, actual results,
negative cases, limitations and next gate. Before release publish a report covering the
source register, reviewed differences, hosted and local results, measurements, documentation,
rollback, residual risks and unresolved blockers. No release while a required case lacks proof.

## Audit history

- 2026-12-15 · Source register and checklist first published with c34f399c.
  Reviewed H/src/http/devices.rs, H/src/fleet.rs and C/src/flow/{fleet,runner/fleet}.rs
  against L1–L4. The original race and cancellation checks are tracked in E4.
  Inventory and source checks below are documentation evidence only.
- Scope check against the pinned tree and dated issue inventory. Enumerated 75 API
  headings, 19 CLI commands, every changelog bullet from v0.34.0 through the pin,
  14 numbered ROADMAP references, 66 open issues and 10 contextual PRs. The seven
  additional numbered links were fetched individually. Pre-0.34 release regressions,
  transitive links and behavioral comparisons remain open under CONTRACT.
- 2026-12-16 · E386 and E387 rechecked Sessions and refreshed the audit before additional implementation.
- 2026-12-16 · E338 indexes the earlier 452 regression entries individually.
  Each remains open without a specific comparison. See the continuation priorities above.

## Later upstream changes

None assessed. Append separately with date, source SHA and scope decision.
