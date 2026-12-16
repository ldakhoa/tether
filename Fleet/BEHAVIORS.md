# Fleet behavior checks

[Production checklist](READINESS.md) · [Source register](SOURCES.md)

The path abbreviations and gate IDs follow READINESS.
The 15 December 2026 reference contains 547 top-level changelog entries from
0.4.0 through the pinned tree, including 95 from v0.34.0 onward. “After tag”
means work already in the pin. We also track 83 roadmap checks, including the
status table, foundations and unfinished work through Phase 5+. Some overlap.
Counts measure inventory coverage only.

Each row inherits its section's implementation starting point and priority.
The source link is the full requirement, including exceptions and platform
details. The short check describes what to observe. **Open** means the comparison
still needs a case-specific result. There is no accepted test evidence for that
row yet. Use the matching gate in READINESS for related tests, known differences
and outstanding platform work. A suite pass cannot substitute for the comparison.

When recording a result, replace Open with a scoped status, evidence ID and
remaining gap. Identify the implementation revision, commands, negative cases
and environments in the evidence ledger. For historical changes superseded
by a later entry, link both decisions. For tooling and dependency changes,
verify the applicable Tether equivalent or document why the change does not
apply. Keep developer data, consent and no-replay protections intact.

## P0 · L1

Review H/src/fleet.rs AgentLease, H/src/http/devices.rs and devices/inspect.rs, Mac holds.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L24](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L24) | Confirm browser, agent and CI clients agree on target, owner, build and capacity. | Open |
| [0.29.0 L276](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L276) | Race automatic platform and build requests and grant each available target only once. | Partial · E220, E290, E296. The hub arbitrates candidate tickets before Mac approval. Exercise platform and build races across independent hosts, feature discovery and the combined lease and boot contract. |
| [0.27.0 L481](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L481) | Fail interrupted boot and inspection requests on host replacement while preserving successor operations. | Partial · E410. Replacement closes the old boot stream and rejects pending tree and image reads. Verify native providers. Clients get connection loss, without a distinct rebound cause. Do not follow a replacement for shutdown. |
| [0.19.0 L934](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L934) | Confirm sibling tabs can release their shared hold while another member cannot power it down. | Partial · E386. Same-member End invalidated both demo profiles. Hub rejected End by another member. Check native power state and retained developer data. |
| [0.18.0 L1026](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1026) | Run two simulators and verify installation and launch reach only the pinned device. | Open |
| [0.11.0 L1151](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1151) | Display two simultaneous Android guests and confirm each stream uses its own emulator endpoint. | Open |
| [0.9.2 L1181](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1181) | Replace a host during screenshot capture and reject the old connection’s pending response. | Local · E410. HTTP 502 during capture and after buffering. Only an explicit fresh request returns image bytes. Repeat with live Macs and a delayed provider. |

## P0 · L2

Review H/src/http/devices.rs, tether-hub-link/src/device_filter.rs and C/src/library.rs.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [0.27.0 L429](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L429) | Validate announced capabilities against a common vocabulary and reject unknown required capabilities. | Partial · E5–7, E399, E402, E404. Six host flags and 19 device names. CLI and MCP discovery tested. Check all [16 operations](AGENT-OPERATIONS.md) and the difference in unknown-name forwarding. |
| [0.20.0 L813](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L813) | Refuse unscoped screenshots or network actions with multiple emulators and report the candidate count. | Open |
| [0.20.0 L829](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L829) | Reconnect after hub restart and verify commands resolve the owned simulator alongside unrelated running devices. | Open |
| [0.18.0 L1033](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1033) | Disconnect a host and verify dashboard, CLI, MCP and automatic selection stop offering its devices. | Local · E412. Two demo Macs with identical phone names. The open tab, CLI and MCP drop only the offline host’s devices. An automatic job runs on its neighbor. Repeat with network loss and independent Macs. |
| [0.17.0 L1050](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1050) | Advertise host capabilities to viewers and disable absent features without waiting for failed probes. | Open |

## P0 · L3

Review H/src/fleet/queue.rs and MCP waitSeconds.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [0.29.0 L277](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L277) | Distribute parallel flows across eligible workers, preferring warm capacity and respecting human holds. | Partial · E290, E332, E342, E363 and E384. Balanced and uneven queued plans tested locally. Verify reset/install, worker loss, remaining jobs and per-device JUnit on separate Macs. |
| [0.29.0 L284](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L284) | Serialize host boots, prioritize waiting people, bound automation waits and respect memory pressure. | Partial · E341–342, E344 and E346. Check compatibility with older hosts, true pressure and missed heartbeat. Dedicated MCP refuses busy starts immediately, shared MCP waits up to 30 s. |

## P0 · L4

Review H/src/fleet.rs load, C/src/flow/runner/fleet.rs.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [0.29.0 L285](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L285) | Display distinct boot queue and memory pressure explanations consistent with current admission decisions. | Partial · E337 and E346. Fleet/Tests/web-fleet-hub checks both reasons and the picker. Check changing pressure on live desktop and mobile and differences in card wording. |
| [0.19.0 L923](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L923) | Run slow cold starts on both platforms and verify MCP and flows outwait host diagnostics. | Open |

## P0 · L5

Review DaemonOptions, DeviceSessions and HubLink.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L143](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L143) | Disable automation and verify manual QA remains fully usable with existing permission boundaries. | Open |
| [0.29.0 L271](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L271) | Boot reduced-service iOS workers, verify retained services and measure impact on neighbors. | Open |
| [0.29.0 L283](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L283) | Enforce weighted automation limits and reclaim only idle automation-owned devices under pressure. | Partial · E341, E346, E349, E353–354 and E361–362. Mac caps protect named, watched and outside boots. Critical OS pressure can retire unused warm workers one per pool at a time. Compare trigger, ordering and host-wide scope, and verify real pressure. |
| [0.29.0 L290](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L290) | Launch Wallet reliably with reduced services and verify required dependencies remain available. | Open |
| [0.29.0 L291](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L291) | Recover normal simulator services after a corrupted override record without overwriting original preferences. | Open |

## P0 · L6

Review R host disconnect grace, explicit flow reset and E18 dedicated worker marker.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [After tag L33](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L33) | Handle delayed iOS 27 pasteboard readiness during reset with bounded waiting. | Open |
| [After tag L40](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L40) | Refuse destructive reset of a running Android guest regardless of launch syntax. | Open |
| [0.33.0 L190](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L190) | Restore the intended iOS keyboard language before handing a clean session to another tester. | Open |
| [0.33.0 L191](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L191) | Preserve prior simulator clipboard contents and leave no pasted flow secret behind. | Open |
| [0.29.0 L282](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L282) | Verify clean-worker reset scope and report retained state without erasing shared developer data. | Open |
| [0.28.1 L314](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L314) | Verify explicit departure retires session-owned devices while preserving previously running developer devices. | Open |
| [0.27.0 L473](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L473) | Replace an in-flight Android boot and confirm only the current stream survives. | Open |
| [0.27.0 L477](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L477) | Return explicit shutdown failures on both platforms and retain uncertain ownership until verified. | Open |
| [0.20.0 L804](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L804) | Verify authorized Android reset wipes data on restart and refuses unconfirmed shutdown or wipe. | Open |
| [0.19.0 L915](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L915) | Supersede or interrupt a boot and verify only its original waiter receives a terminal result. | Open |
| [0.19.0 L930](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L930) | Disconnect Android during startup and verify no orphan stream or late readiness announcement. | Open |
| [0.19.0 L974](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L974) | Drop one connection holding multiple devices and confirm independent release deadlines for every device. | Open |
| [0.18.0 L1024](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1024) | Reset an approved running test device once, then reconnect and confirm no second wipe. | Open |
| [0.14.0 L1095](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1095) | Clear one approved test app on each platform and preserve other applications and data. | Open |
| [0.10.0 L1161](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1161) | Interrupt host, viewer and streaming connections and measure stale-session removal against heartbeat deadlines. | Open |
| [0.8.1 L1241](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1241) | Recover or quarantine a disposable simulator missing its data directory without erasing developer devices. | Open |

## P0 · L7

Review [Provider contract](PROVIDERS.md), HostActions and DeviceAgent.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L96](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L96) | Register a new test platform without changing shared scheduling, CLI or dashboard code. | Open |
| [0.20.0 L783](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L783) | Verify provider audio frame types remain available without requiring an unused capability interface. | Open |

## P0 · AUTH

Review H/src/accounts.rs, secrets.rs, origin.rs, W/Members.tsx and Tokens.tsx.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L48](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L48) | Invite teammates, change roles and verify token scopes and revocation across clients. | Partial · E365, E380–382. Local one-time invitations, reset, refusal refresh, revocation and rejoin tested. Exercise the full role and transport matrix and real mobile journeys. |
| [Roadmap L97](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L97) | Check each API operation rejects insufficient token permissions without mutating state. | Open |
| [After tag L45](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L45) | Remove an author while preserving valid references to shared builds, recordings and comments. | Local · E380, E393, E396–397. Removal, media, migration failure and identity reuse tested. Tether resolves IDs without a placeholder user. Old name-only rows lose visible bylines. Hosted upgrade and real mobile remain open. |
| [0.34.0 L96](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L96) | Surface the hub’s reason for refusing initial administrator creation. | Open |
| [0.34.0 L125](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L125) | Persist only non-reusable invite and reset token digests. | Partial · E365–366, E382. Prior Tether account links already hashed in hub.json. Synthetic format upgrade and revocation verified. Rehearse binary upgrades and reconciled restores. |
| [0.34.0 L127](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L127) | Recheck administrator privileges immediately before committing a delayed role or invite change. | Open |
| [0.33.0 L171](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L171) | Show a prominent, accessible warning before creating a token without expiry. | Open |
| [0.33.0 L197](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L197) | Reject oversized invitation avatars without storing a truncated image or accepting partial state. | Open |
| [0.28.1 L313](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L313) | Trim profile and team names and preserve meaningful labels for whitespace-only submissions. | Open |
| [0.28.0 L340](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L340) | Rotate per-hub credentials without reconfiguring MCP and require fresh ownership after revocation. | Open |
| [0.27.1 L415](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L415) | Diagnose missing forwarded client addresses without granting unintended local access behind trusted proxies. | Open |
| [0.27.0 L437](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L437) | Show password requirements before submitting setup, invitation, reset and account change forms. | Open |
| [0.27.0 L485](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L485) | Verify static asset routing serves only authorized files within the dashboard root. | Open |
| [0.27.0 L492](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L492) | Enforce webhook destination policy after address resolution and exclude local and infrastructure services. | Open |
| [0.27.0 L498](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L498) | Verify independent mail transports retain separate TLS identities and credentials or document their absence. | Open |
| [0.26.1 L504](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L504) | Simulate account storage failure during revocation and disconnect only connections whose authorization changed. | Open |
| [0.26.0 L512](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L512) | Reject case-insensitive duplicate invitations at creation and acceptance with conflict responses preserving member records. | Open |
| [0.26.0 L516](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L516) | Deliver administrator reset links without SMTP, test optional email delivery and invalidate older links. | Open |
| [0.26.0 L520](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L520) | Let developers and QA manage only personal tokens while reserving agent credentials for administrators. | Open |
| [0.26.0 L522](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L522) | Normalize addresses on setup, login and migration while preserving and flagging existing case collisions. | Open |
| [0.26.0 L530](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L530) | Invalidate prior browser sessions on password changes, preserving only the initiating self-service browser. | Open |
| [0.26.0 L532](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L532) | Confirm administrator resets revoke personal tokens and agent connections while voluntary password changes retain tokens. | Open |
| [0.26.0 L534](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L534) | Open an outdated invitation after account creation and confirm refusal preserves credentials, identity and role. | Open |
| [0.25.0 L544](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L544) | Enforce viewer restrictions for cookies and tokens while retaining allowed testing and commenting actions. | Open |
| [0.25.0 L548](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L548) | Reject browser WebSockets lacking view permission with a policy close and actionable scope explanation. | Open |
| [0.25.0 L550](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L550) | Demote an administrator and verify agent connections terminate while separately authorized viewing remains available. | Open |
| [0.25.0 L554](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L554) | Check token lifetime defaults, bounded custom days and clearly labeled nonexpiring credentials with risk warnings. | Open |
| [0.25.0 L558](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L558) | Verify QA can create, edit and remove apps through both Settings and authenticated requests. | Open |
| [0.25.0 L560](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L560) | Change roles during active sessions and verify every privileged endpoint immediately reflects current membership. | Open |
| [0.25.0 L562](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L562) | Reject blank, negative and unrepresentable token lifetimes while documenting valid numeric and unlimited expiry forms. | Open |
| [0.25.0 L576](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L576) | Verify denied token uses leave the recorded last successful access time unchanged. | Open |
| [0.25.0 L580](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L580) | Exercise token, invite and reset expiry immediately before and at the recorded deadline. | Open |
| [0.25.0 L582](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L582) | Deny remote, tunnel and proxy access to host diagnostics containing connection addresses. | Open |
| [0.25.0 L584](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L584) | Check agent-only tokens cannot browse before or after registration and lose registration rights on demotion. | Open |
| [0.25.0 L586](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L586) | Remove a member and verify immediate file, recording, HTTP and live session revocation. | Open |
| [0.24.0 L638](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L638) | Run version, client and agent commands from a project and verify no hub secrets appear. | Open |
| [0.23.0 L654](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L654) | Require appropriate credentials for agent, flow and MCP connections forwarded through local tunnels. | Open |
| [0.23.0 L682](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L682) | Verify reset emails use configured public origins independent of incoming host and forwarding headers. | Open |
| [0.9.0 L1207](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1207) | Check allowed origins, cookie mutation restrictions, token access and invitation URLs derived from trusted configuration. | Open |
| [0.8.2 L1222](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1222) | Initialize two hubs and verify independent persistent authentication secrets survive restarts without shared defaults. | Open |
| [0.8.2 L1223](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1223) | Repeat failed logins across accounts and addresses and measure increasing delays with independent recovery. | Open |
| [0.8.2 L1224](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1224) | Reject remote first-admin creation and verify local headless bootstrap succeeds once. | Open |
| [0.8.2 L1228](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1228) | Verify client address resolution honors forwarded addresses exclusively through configured trusted proxies. | Open |
| [0.8.1 L1234](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1234) | Register a remote host using scoped credentials, reject unrelated tokens and document local authentication policy. | Open |
| [0.8.1 L1239](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1239) | Connect an authenticated remote agent and verify malformed or refused handshakes terminate promptly with diagnostics. | Open |
| [0.4.1 L1323](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1323) | Reject upload file requests resolving outside managed storage and return no file bytes. | Open |
| [0.4.1 L1324](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1324) | Confirm unauthenticated upload downloads fail before serving content and authorized viewers succeed. | Open |
| [0.4.1 L1325](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1325) | Refuse remote WebSocket connections lacking valid session or token authorization. | Open |
| [0.4.1 L1326](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1326) | Reject host registration and resource reports on browser connections without changing inventory. | Open |
| [0.4.0 L1342](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1342) | Create the initial administrator through a headless CLI and reject repeated initialization. | Open |
| [0.4.0 L1344](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1344) | Check anonymous bootstrap status before and after setup and verify only initialization state is disclosed. | Open |

## P0 · SAFE

Review H/src/fleet.rs, H/src/runs, R transport.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L73](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L73) | Interrupt and terminate the host and verify all owned input and display helpers exit. | Open |
| [Roadmap L74](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L74) | Request orderly capture shutdown and force termination of an unresponsive helper after bounded grace. | Open |
| [Roadmap L75](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L75) | Fail Android streaming startup midway and verify the owned server process exits. | Open |
| [Roadmap L76](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L76) | Stop the hub and confirm recording cleanup and periodic resource tasks cease. | Open |
| [Roadmap L95](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L95) | Throttle a WebSocket viewer and verify bounded buffering and timely frame recovery. | Partial · E147 bounds stalled writes. Verify real decoder recovery. |
| [0.34.0 L102](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L102) | Keep the hub responsive while serving large static and uploaded resources. | Open |
| [0.34.0 L128](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L128) | Bound control message buffering and preserve service for other peers under load. | Open |
| [0.33.0 L201](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L201) | Bound public account request bodies and stop reading rejected WebSocket connections promptly. | Open |
| [0.33.0 L202](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L202) | Enforce recording and disk limits, cleaning rejected uploads and extra multipart files. | Open |
| [0.28.0 L365](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L365) | Reopen a running simulator repeatedly and verify no audio helper outlives its session. | Open |
| [0.27.1 L399](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L399) | Interrupt uploads and verify partial files disappear, handles close and existing images survive. | Open |
| [0.27.1 L405](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L405) | Confirm simulator frame preparation leaves other sessions responsive during a cold boot. | Open |
| [0.27.1 L407](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L407) | Verify bounded recovery after repeated stream startup failures, stalled inventory and Android audio shutdown. | Open |
| [0.27.1 L413](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L413) | Isolate socket and upload failures so unrelated requests and active streams continue. | Open |
| [0.19.0 L1012](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1012) | Simulate a failed Android capture subprocess and verify logging and uninterrupted sibling sessions. | Open |
| [0.19.0 L1013](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1013) | Stop unresponsive touch and keyboard helpers and verify bounded escalation leaves no processes. | Open |
| [0.9.0 L1201](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1201) | Configure independent build and comment upload limits and test exact boundaries. | Open |
| [0.6.1 L1276](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1276) | Cancel Android capture concurrently with socket closure and verify teardown succeeds without terminating the agent. | Open |
| [0.6.0 L1292](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1292) | Close an Android video socket and verify capture tasks and timers stop. | Open |

## P0 · CI

Review .github/workflows/fleet-{devices,frame,web}.yml, .github/actions/fleet-flow.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L28](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L28) | Replay a saved flow unattended in CI and inspect the resulting evidence. | Open |
| [Roadmap L129](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L129) | Require first-frame smoke tests against real iOS and Android virtual devices in CI. | Partial · E333 earlier hosted iOS, E385 and E387 failures, E403 hosted Android DEX. E411 verifies local first frames and exact input. Hosted iOS failed at 40c17729. Verify the full Android hub path on a trusted runner. |

## P1 · SET

Review F/src/{setup,doctor}.rs, docs/fleet-cli.md, Mac Remote settings.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L50](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L50) | Use the CLI to configure, start, diagnose and enumerate connected devices. | Open |
| [Roadmap L122](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L122) | Follow guided installation and verify machine-readable diagnostics check the configured port. | Open |
| [Roadmap L124](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L124) | Check installation explains system changes and required permissions before making them. | Open |
| [0.34.0 L60](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L60) | Install Android tooling on Windows with a suitable JDK and no Android Studio. | Open |
| [0.34.0 L84](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L84) | Migrate equivalent relative data paths without losing the configured location. | Open |
| [0.34.0 L89](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L89) | Honor file-configured inactivity limits when shell overrides are absent. | Open |
| [0.34.0 L90](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L90) | Reject invalid timeout values before they can prematurely expire sessions. | Open |
| [0.34.0 L110](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L110) | Discover an Android SDK on Windows and verify worker startup. | Open |
| [0.33.0 L161](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L161) | Distinguish missing browser and agent addresses in containerized invitation and enrollment guidance. | Open |
| [0.30.0 L260](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L260) | Apply app-specific launch defaults consistently, honor overrides and reject missing secret references. | Open |
| [0.28.0 L381](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L381) | Detect the active Xcode installation even when renamed or installed outside the default path. | Open |
| [0.28.0 L385](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L385) | Check setup guidance offers both Apple developer downloads and App Store installation. | Open |
| [0.27.0 L467](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L467) | Discover emulators from a standard Android Studio SDK when ANDROID_HOME is unset. | Open |
| [0.25.0 L574](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L574) | Distinguish revoked administrator authority from incorrect token scope in agent connection guidance. | Open |
| [0.24.0 L592](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L592) | Initialize from an empty directory and verify consistent install discovery without relocating existing installations. | Open |
| [0.24.0 L596](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L596) | Repeat initialization without overwriting configuration and reject conflicting setup flags unless explicitly authorized. | Open |
| [0.24.0 L603](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L603) | Refresh managed agent instructions without replacing project guidance or exposing secret values. | Open |
| [0.24.0 L607](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L607) | Select an alternate installation root across CLI commands and reject missing roots outside initialization. | Open |
| [0.24.0 L619](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L619) | Open first-run setup remotely and show host or container initialization instructions before requesting credentials. | Open |
| [0.24.0 L640](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L640) | Resolve relative certificate and storage paths against their configuration file across different working directories. | Open |
| [0.23.0 L652](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L652) | Check incomplete setup exits nonzero and distinguishes optional refusals from unfulfilled required steps. | Open |
| [0.23.0 L674](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L674) | Close stdin during setup and administrator creation and reject incomplete provisioning without hanging or reporting success. | Open |
| [0.20.1 L756](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L756) | Bootstrap a container administrator once, reject invalid initial credentials and warn about readable secrets. | Open |
| [0.19.0 L854](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L854) | Check supported Node versions during setup and flag obsolete runtimes before starting dependent tools. | Open |
| [0.15.0 L1072](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1072) | Migrate legacy state atomically, update configuration and ignore rules, then test repeats, conflicts and cross-volume refusal. | Open |
| [0.15.0 L1073](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1073) | Install Android build tools and verify diagnostics locate the APK metadata reader. | Open |
| [0.11.0 L1152](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1152) | Remove an emulator binary or system image from a test SDK and verify setup repairs each omission. | Open |
| [0.11.0 L1153](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1153) | Occupy the default hub port and verify diagnostics explain the conflict and safe recovery. | Open |
| [0.11.0 L1154](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1154) | Detect stale Android shell configuration and recommend refreshing the shell before repeating setup. | Open |
| [0.10.0 L1166](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1166) | Compare first and repeated setup output for existing, newly provisioned and repaired prerequisites. | Open |
| [0.9.2 L1178](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1178) | Check remote connection hints include credential setup without displaying reusable secrets. | Open |
| [0.8.0 L1247](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1247) | Run guided setup with platform detection, provision Xcode runtimes and Android SDK guests, and leave devices stopped. | Open |
| [0.8.0 L1248](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1248) | Compare per-platform and combined diagnostics in JSON and accept installed but stopped virtual devices. | Open |
| [0.8.0 L1252](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1252) | Verify missing prerequisites fail consistently on both platforms without launching macOS installation prompts. | Open |
| [0.4.0 L1332](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1332) | Initialize project configuration and verify administrator creation remains a separate explicit step. | Open |
| [0.4.0 L1336](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1336) | Run combined and standalone startup without configuration and verify documented defaults apply. | Open |
| [0.4.0 L1340](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1340) | Create configuration interactively and unattended with tunnel selection, requiring explicit authorization before replacement. | Open |
| [0.4.0 L1341](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1341) | Initialize twice and verify runtime directories appear once in ignore rules without disturbing existing entries. | Open |
| [0.4.0 L1349](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1349) | Compare the project directory before and after startup and confirm no configuration file appears. | Open |

## P1 · OPS

Review Tools/tether-distribution/hub/Dockerfile, docs/fleet.md, docs/fleet-proxy.md.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L51](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L51) | Access the hub and stream over trusted HTTPS and WSS on an operator-controlled domain. | Partial · E61 and E143 locally. Verify external WSS and certificate renewal. |
| [Roadmap L52](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L52) | Start a clean hub image and confirm data survives container replacement. | Open |
| [Roadmap L123](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L123) | Restore a documented backup and verify dashboard code splitting through fetched assets. | Open |
| [After tag L42](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L42) | Keep generated credentials and databases out of accidental version control. | Open |
| [0.34.0 L86](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L86) | Exercise local log and administrator commands against an HTTPS hub. | Open |
| [0.34.0 L91](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L91) | On operator interruption, stop both ends of the managed remote tunnel. | Open |
| [0.34.0 L95](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L95) | Verify status discovery against a trusted HTTPS endpoint. | Open |
| [0.34.0 L97](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L97) | Verify an authorized remote endpoint accepts connections on configured interfaces. | Open |
| [0.34.0 L129](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L129) | Review the shipped image’s dependencies for the listed certificate library advisory. | Open |
| [0.27.1 L391](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L391) | Reconstruct host connection, replacement, heartbeat expiry and disconnect reasons from retained diagnostics. | Open |
| [0.27.1 L395](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L395) | Correlate timestamped local host and hub events with UTC log entries. | Open |
| [0.25.0 L546](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L546) | Verify log commands default to the local hub and guide remote users toward host diagnostics. | Open |
| [0.24.0 L594](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L594) | Attempt data migration with a running hub and verify refusal leaves all directories unchanged. | Open |
| [0.24.0 L605](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L605) | Preview pending migrations, skip conflicting data directories and stop unattended upgrades on the first failure. | Open |
| [0.24.0 L636](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L636) | Force configuration and directory migration failures and verify rollback or actionable manual recovery. | Open |
| [0.23.0 L662](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L662) | Configure a dedicated loopback tunnel port and verify collision handling, defaults and container opt-in. | Open |
| [0.23.0 L686](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L686) | Test tunneled sign-in, first-admin refusal, port conflicts, stale tunnel cleanup and unsafe forwarding warnings. | Open |
| [0.22.0 L700](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L700) | Verify invite, comment and agent addresses across LAN, tunnel and container setups including clipboard failures. | Open |
| [0.21.0 L708](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L708) | Deploy documented container images on both architectures and verify dashboard, authentication, WebSockets and persistence after recreation. | Open |
| [0.20.1 L774](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L774) | Check remote agent instructions use certificate hostnames under TLS and avoid loopback-only remote addresses. | Open |
| [0.20.0 L831](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L831) | Test advertised TLS names with concrete, wildcard, absent, IP-only and malformed certificate identities. | Open |
| [0.15.0 L1078](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1078) | Verify fresh state paths, legacy defaults, explicit overrides and container volume migration without losing records. | Open |
| [0.11.1 L1122](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1122) | Build the release container in CI and start a self-hosted hub from the distributed image. | Open |
| [0.11.0 L1143](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1143) | Restore a replicated database and associated files in the documented order and reopen a build. | Open |
| [0.9.2 L1177](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1177) | Start combined and standalone HTTPS hubs and verify local WSS operation plus remote certificate validation. | Open |
| [0.9.1 L1193](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1193) | Confirm secret precedence across shell, local environment file and configuration, including state-directory selection. | Open |
| [0.9.0 L1199](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1199) | Provision LAN HTTPS with managed or supplied certificates, verify renewal and recover DNS after IP changes. | Open |
| [0.9.0 L1211](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1211) | Trigger a handler failure and confirm useful redacted server diagnostics and a generic client error. | Open |
| [0.9.0 L1212](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1212) | Request static assets with mixed encoding preferences and verify acceptable compression or identity fallback. | Open |
| [0.8.1 L1240](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1240) | Reach the same hub from a second machine over both IPv4 and IPv6. | Open |
| [0.5.0 L1307](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1307) | Verify startup prints the detected tunnel address and safely retains local service when tunnel credentials are absent. | Open |
| [0.4.0 L1345](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1345) | Reach the hub over encrypted Tailscale access without provisioning an external relay server. | Open |

## P1 · DEV

Review W/DeviceSelection.tsx, DeviceViews.tsx, H/web/fleet.js.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [After tag L38](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L38) | Avoid repeated discovery refresh for non-phone Apple runtimes. | Open |
| [After tag L50](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L50) | Reflect externally started and stopped guests without manual inventory refresh. | Open |
| [0.34.0 L94](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L94) | Show busy devices accurately in command-line status. | Open |
| [0.33.0 L184](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L184) | Bound Android launch completion and distinguish readiness from a timed-out start. | Open |
| [0.32.0 L217](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L217) | Reflect externally changed devices promptly and preserve visibility, favorites and names across refresh. | Open |
| [0.29.0 L273](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L273) | Identify reduced-service guests in inventory and diagnostics and explain restoring normal services. | Open |
| [0.28.0 L373](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L373) | Confirm Android launch readiness follows the first rendered app frame. | Open |
| [0.27.0 L443](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L443) | Launch Android apps through the dashboard and flows on emulator profiles without hardware keys. | Open |
| [0.20.0 L832](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L832) | Show full reset only for agents advertising support, including mixed-version and cross-platform fleets. | Open |
| [0.19.0 L998](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L998) | Install, launch and interact immediately after readiness on a previously stopped simulator. | Open |
| [0.18.0 L1028](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1028) | Boot iOS while Simulator is visible and verify its windows remain undisturbed. | Open |
| [0.9.2 L1180](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1180) | Reconnect an existing host and verify exactly one current machine appears in inventory. | Open |
| [0.8.1 L1235](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1235) | Limit visible iOS simulators at registration and confirm exposure alone triggers no boot. | Open |

## P1 · SES

Review W/Sessions.tsx, H/web/fleet.js, H/src/fleet.rs.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L45](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L45) | Restart the held device and regain control without leaving the current session. | Open |
| [0.32.0 L214](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L214) | Resume an interrupted session by URL across browsers and notify prior owners of takeover. | Partial · E336–337, E348, E355, E386. Exact cross-profile resume and invalidation in Chrome on a demo. Return notice verified only at the Mac protocol layer. Check a returning browser and a mixed-version pair. |
| [0.32.0 L230](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L230) | Reconnect without reinstalling the build, losing application state or resetting the tester’s login. | Partial · E386. Dashboard resume preserves the build link without installation. Verify logged-in app data and installation count through a native reconnect. |
| [0.29.0 L292](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L292) | Resume an existing running device under memory pressure without admitting another boot. | Open |
| [0.26.0 L538](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L538) | Check restart confirmation describes build reinstallation and accurately distinguishes affected app data from unrelated data. | Open |
| [0.20.0 L796](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L796) | Confirm in-session restart, retain ownership, explain data effects and handle delayed or missing replies. | Open |
| [0.19.0 L907](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L907) | Open competing tabs and confirm each refusal identifies its intended session and specific cause. | Partial · E386. Wrong-member and ended URL refusals checked in Chrome. Check refusal attribution with two simultaneous device tabs and a displaced person. |
| [0.19.0 L939](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L939) | Reconnect before heartbeat expiry, compare availability with badges, and measure abandoned holds against 45 seconds. | Open |
| [0.19.0 L969](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L969) | Rejoin from the same tab after brief Wi-Fi loss and restore its existing picture and hold. | Partial · E386. Reload retained the exact hold and picture in Chrome on a demo. Exercise actual network loss within and beyond grace. |
| [0.18.0 L1019](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1019) | Restart a host inside and beyond configurable grace, checking app state, stream recovery and disabled grace. | Open |
| [0.18.0 L1032](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1032) | Distinguish reconnecting from ended sessions in the viewer and verify older clients tolerate both notifications. | Open |

## P1 · VID

Review R/Web, docs/remote.md, docs/fleet-proxy.md.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L38](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L38) | Receive and continuously decode changing iOS Simulator frames in the browser. | Open |
| [Roadmap L39](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L39) | Receive and continuously decode changing Android Emulator frames in the browser. | Open |
| [Roadmap L40](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L40) | Measure H.264 latency with WebCodecs and WASM and verify JPEG fallback. | Open |
| [Roadmap L113](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L113) | Verify keyframe recovery after delayed or dropped frames using both browser decoding paths. | Open |
| [Roadmap L118](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L118) | Compare WebTransport with current streaming transport and document latency, compatibility and deployment tradeoffs. | Open |
| [After tag L18](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L18) | Measure changed-frame dispatch delay after input while holding the frame cap constant. | Open |
| [After tag L19](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L19) | Compare native-size HTTPS latency, bandwidth, CPU and quality against downscaled delivery. | Open |
| [After tag L27](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L27) | Honor a native-size iOS override even with a global resolution limit. | Open |
| [0.27.1 L401](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L401) | Display a usable simulator stream when decorative frame rendering fails or times out. | Open |
| [0.27.1 L403](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L403) | Keep the waiting indicator legible over a stale picture during restart or stream interruption. | Open |
| [0.27.0 L453](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L453) | Check rounded simulator corners stay aligned during live Firefox playback on macOS. | Open |
| [0.27.0 L461](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L461) | Match boot placeholders to tablet and foldable dimensions before the first frame. | Open |
| [0.21.0 L734](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L734) | Disable supported decoders and verify both platforms announce the same actionable streaming limitation. | Open |
| [0.19.0 L1009](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1009) | Inspect iOS fallback frame signatures and match each declared image format to its bytes. | Open |
| [0.18.0 L1027](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1027) | Open an already booted simulator and verify the dashboard waits for live frames before indicating readiness. | Open |
| [0.9.2 L1173](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1173) | Verify CLI and dashboard use a consistent name for the high-performance streaming tier. | Open |
| [0.9.2 L1179](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1179) | Leave the Mac unattended during streaming and verify default display-sleep prevention and subsequent release. | Open |
| [0.9.2 L1182](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1182) | Decode iOS video in software at native and scaled sizes and inspect frame edges for padding. | Open |
| [0.9.0 L1200](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1200) | Inspect active decoder status and confirm software users receive actionable upgrade guidance. | Open |
| [0.7.0 L1258](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1258) | Check emulator gRPC capture and hardware H.264 encoding at 30 fps, fallback and physical Android streaming. | Open |
| [0.7.0 L1259](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1259) | Compare secure, LAN HTTP and external stream dimensions against defaults and platform-specific overrides. | Open |
| [0.7.0 L1260](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1260) | Join and rejoin a running device and measure first paint after a fresh keyframe request. | Partial · E413. Chrome drew after receiving a keyframe on each join and reload. Check an explicit request on a running producer and delayed delivery on mobile. |
| [0.7.0 L1264](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1264) | Compare hardware and software decoder selection and performance counters on iOS and Android streams. | Open |
| [0.7.0 L1265](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1265) | Hold an iOS scene still and verify duplicate suppression preserves the initial frame and subsequent changes. | Open |
| [0.7.0 L1269](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1269) | Stress iOS capture during motion and congestion and verify consistent snapshots and keyframe recovery. | Open |
| [0.7.0 L1270](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1270) | Throttle Android streaming and verify clean keyframe recovery and correctly aligned software decoding. | Open |
| [0.6.0 L1287](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1287) | Inspect Android frame metadata and verify congestion discards dependent frames until the next keyframe. | Open |
| [0.6.0 L1288](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1288) | Request Android resynchronization midstream and verify a keyframe arrives before the next periodic refresh. | Open |
| [0.5.0 L1305](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1305) | Negotiate H.264 only with capable viewers and verify automatic and explicitly selected JPEG fallback. | Open |
| [0.5.0 L1306](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1306) | Render secure WebCodecs and plain LAN software video paths through browser graphics acceleration. | Open |

## P1 · INPUT

Review R/Web, Packages/TetherSimulator, TetherAndroid.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L41](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L41) | Confirm taps, swipes, pinches, hardware controls and rotation affect the selected device. | Open |
| [Roadmap L42](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L42) | Type with modifiers and exchange clipboard text both ways within approved boundaries. | Open |
| [Roadmap L88](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L88) | Verify normalized touch coordinates across landscape rotations, display scaling and frame offsets. | Open |
| [After tag L20](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L20) | Deliver Android modified keys exactly or report the unsupported combination. | Open |
| [After tag L23](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L23) | Flag unfamiliar input outcomes as uncertain and never replay the action automatically. | Open |
| [After tag L28](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L28) | Report failure or uncertainty when an iOS field rejects pasted input. | Open |
| [After tag L47](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L47) | Verify initial iOS 27 text entry actually reaches its field. | Open |
| [0.34.0 L100](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L100) | Preserve an entire Android deep link including multiple query parameters. | Open |
| [0.34.0 L105](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L105) | Restore focus after closing a deep link launched via toolbar or keyboard. | Open |
| [0.33.0 L160](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L160) | Verify Caps Lock changes the active input language on Android 13 and newer. | Open |
| [0.33.0 L169](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L169) | Insert Unicode at the Android cursor or selection independently of language, reporting unchanged fields. | Open |
| [0.33.0 L181](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L181) | Repeat field reads, typing and touch checks successfully on Android 16. | Open |
| [0.33.0 L182](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L182) | Confirm swipes and scrolls reach their requested endpoints through flows and MCP. | Open |
| [0.33.0 L192](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L192) | Cancel a partial swipe or hold without synthesizing an unintended tap. | Open |
| [0.33.0 L194](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L194) | Preserve long-press duration when Android falls back to ADB input. | Open |
| [0.33.0 L196](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L196) | Cancel an active swipe and verify subsequent touches start with no held pointer. | Open |
| [0.31.0 L237](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L237) | Show Duo posture transitions and preserve panel scale and orientation after external changes. | Open |
| [0.31.0 L241](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L241) | Rotate through all four iOS orientations and verify frame and touch alignment. | Open |
| [0.31.0 L243](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L243) | Rotate Android gRPC displays, including externally, and verify immediate taps land correctly. | Open |
| [0.29.0 L293](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L293) | Keep Android touch events ordered under load and verify the next tap responds. | Open |
| [0.29.0 L296](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L296) | Repeatedly operate an iOS switch through both agent taps and flow playback. | Open |
| [0.27.0 L435](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L435) | Press the iOS bezel beside each side button without triggering hardware input. | Open |
| [0.27.0 L457](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L457) | Keep displayed orientation and subsequent rotation commands synchronized after host restart or reload. | Open |
| [0.27.0 L459](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L459) | Hold successive iOS frame buttons rapidly and verify visual feedback lasts until release. | Open |
| [0.27.0 L463](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L463) | Verify landscape iPad volume button labels match their actual effects. | Open |
| [0.27.0 L465](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L465) | Select Android text with Shift plus arrows, line boundaries and page navigation. | Open |
| [0.27.0 L471](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L471) | Keep each Android gesture bound to its original transport through a stream restart. | Open |
| [0.23.0 L678](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L678) | Tap reference points on rotated Android phones and foldables and verify correct coordinates per frame. | Open |
| [0.21.0 L728](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L728) | Press adjacent iPhone frame buttons near boundaries and confirm tooltips and actions agree. | Open |
| [0.19.0 L867](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L867) | Require typed rejection reasons for all eight input failures even when descriptions are absent. | Open |
| [0.19.0 L979](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L979) | Distinguish refused and unconfirmed gestures across browser, MCP and CI without automatically repeating input. | Open |
| [0.17.0 L1039](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1039) | Verify bidirectional clipboard shortcuts, fresh copy confirmation and explicit HTTP restrictions on both platforms. | Open |
| [0.17.0 L1044](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1044) | Exercise Android copy, paste and cut shortcuts and verify no literal shortcut letters appear. | Open |
| [0.17.0 L1046](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1046) | Reconnect an iOS host and verify taps, swipes and text work without a fresh boot. | Open |
| [0.14.0 L1100](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1100) | Type text followed by Return and verify acknowledgement ordering and explicit failure on legacy hosts. | Open |
| [0.11.1 L1131](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1131) | Tap near an iPhone screen edge and verify bezel presses, holds and releases stay distinct. | Open |
| [0.5.1 L1298](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1298) | Rotate Android 15 and adjacent API versions and confirm guest orientation, video and input remain aligned. | Open |

## P1 · AUDIO

Review R, docs/remote.md.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L43](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L43) | Play the selected device’s sound in the browser without hearing neighboring sessions. | Open |
| [Roadmap L203](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L203) | Inject consented browser microphone audio into one virtual device without degrading video performance. | Open · AUDIO-IN requires matched live trials. |
| [0.31.0 L252](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L252) | Check continuous playback across sample-rate conversion with no clicks or lost samples. | Open |
| [0.17.0 L1045](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1045) | Install on a clean Mac and hear emulator audio remotely while the host remains silent. | Open |
| [0.11.0 L1142](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1142) | Check browser audio, guest volume, host silence and opt-out for both platforms, including WebKit and system sounds. | Open |

## P1 · NET

Review docs/simulator-network.md, R.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L44](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L44) | Take one virtual device offline and restore connectivity without changing sibling devices. | Open |
| [Roadmap L128](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L128) | Verify visible approval, existing connection interruption and recovery for simulator network control. | Open |
| [0.34.0 L98](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L98) | Diagnose orphan network filters without requesting an irrelevant version update. | Open |
| [0.27.0 L425](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L425) | Handle absent Android connectivity readings explicitly in old and new protocol clients. | Open |
| [0.27.0 L445](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L445) | Display unknown connectivity until Android supplies a confirmed reading after boot or failure. | Open |
| [0.27.0 L449](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L449) | Retain iOS network control when relaunching an already running application. | Open |
| [0.27.0 L451](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L451) | Restore the iOS status display after reconnecting, including transient failures clearing overrides. | Open |
| [0.23.0 L666](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L666) | Check network extension setup reports progress, approval prompts, verification and already-installed outcomes. | Open |
| [0.23.0 L668](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L668) | Complete delayed network approval in one interactive run and give safe recovery instructions when unattended. | Open |
| [0.23.0 L680](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L680) | Follow removal guidance with standard macOS protections enabled and verify complete extension removal after reboot. | Open |
| [0.22.0 L696](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L696) | Allow delayed confirmation of the first offline toggle while rejecting persistently outdated filter reports. | Open |
| [0.21.0 L736](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L736) | Reject untrusted fallback filter status files for both enforcement and liveness checks. | Open |
| [0.21.0 L738](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L738) | Test legacy iOS reachability polling and callbacks on their assigned queues and run loops during toggles. | Open |
| [0.21.0 L740](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L740) | Measure offline failures for fresh and cached DNS queries and document actual DNS exceptions. | Open |
| [0.20.1 L758](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L758) | Confirm offline control still works after extension replacement when the old control channel remains unavailable. | Open |
| [0.20.1 L760](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L760) | Verify filter deactivation precedes copying updates, status publishes promptly and failed control connections are logged. | Open |
| [0.20.1 L762](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L762) | Require fresh post-install filter health and provide recovery guidance with nonzero exit on failure. | Open |
| [0.20.1 L764](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L764) | Check signing profile and Xcode changes trigger filter updates while unrelated macOS patches do not. | Open |
| [0.20.1 L766](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L766) | Avoid replacing unchanged extensions, diagnose outdated helper apps and refuse ambiguous orphaned installations. | Open |
| [0.20.1 L768](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L768) | Block unsafe in-use filter upgrades, preserve host connectivity and recover cleanly after interrupted replacement. | Open |
| [0.20.0 L798](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L798) | Install the bundled signed extension with consent and distinguish installed, approved and running versions in diagnostics. | Open |
| [0.20.0 L800](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L800) | Toggle one simulator offline, verify active connections, app indicators, localhost, sibling isolation and restoration. | Open |
| [0.20.0 L801](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L801) | Toggle Android airplane mode, verify request failures and restore connectivity before the next session. | Open |
| [0.20.0 L802](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L802) | Show capability-aware network controls distinguishing pending, unknown, online and offline using confirmed device reports. | Open |
| [0.20.0 L803](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L803) | Change device connectivity externally and verify reconnecting and secondary browsers read current state. | Open |
| [0.20.0 L808](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L808) | Diagnose unavailable iOS app instrumentation after launch and detect incompatible Xcode dependencies before use. | Open |
| [0.20.0 L811](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L811) | Record per-device dropped connections and avoid interpreting zero traffic as evidence of enforcement. | Open |
| [0.20.0 L815](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L815) | Restart under the same lease and clear old network indicators until fresh state arrives. | Open |
| [0.20.0 L818](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L818) | Start another agent and confirm existing offline rules survive while duplicate platform ownership is prevented. | Open |
| [0.20.0 L820](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L820) | Read app network status during concurrent updates and confirm only complete reports are consumed. | Open |
| [0.20.0 L821](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L821) | Remove required app instrumentation in a fixture and verify diagnostics recommend repair without repeated reboots. | Open |
| [0.20.0 L823](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L823) | Preserve successful offline enforcement after cosmetic errors and treat incomplete app reports as retryable. | Open |
| [0.20.0 L824](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L824) | Refuse partial offline activation without enforcement and alert testers if filtering stops mid-session. | Open |
| [0.20.0 L825](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L825) | Distinguish network failures by recovery action and expose retry availability to assistive technology. | Open |
| [0.20.0 L826](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L826) | Upgrade the extension without unexplained timeouts and verify status returns after switching it back on. | Open |
| [0.20.0 L827](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L827) | Detect stale filter heartbeats and apply rule changes without repeated extension installation. | Open |
| [0.20.0 L828](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L828) | Verify correct callback queues and leave unidentified or reused connection descriptors untouched during offline transitions. | Open |

## P1 · LOG

Review R/Web, docs/remote.md.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L117](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L117) | Inspect app logs during manual testing with filtering, copying and reliable keyboard focus. | Open |
| [After tag L34](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L34) | Restore focus to the log trigger after dismissal. | Open |
| [0.34.0 L59](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L59) | Display native app logs during QA on both platforms. | Open |
| [0.21.0 L732](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L732) | Distinguish unexpected Android streaming process exits with signal and code from intentional shutdown diagnostics. | Open |

## P1 · MEDIA

Review R/Web, C/src/flow/video.rs, H/src/runs, docs/run-videos.md.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L47](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L47) | Record a session and replay its video with correct dimensions and orientation. | Open |
| [Roadmap L116](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L116) | Decode iOS recordings and compare native pixel fidelity with Android under matched conditions. | Partial · E335 native dimensions locally. Compare fidelity, landscape and hosted results. |
| [Roadmap L181](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L181) | Create and play a CI recording without opening a browser during execution. | Open |
| [0.34.0 L80](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L80) | Reject recording uploads for unknown builds without leaving files. | Open |
| [0.34.0 L81](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L81) | Interrupt a recording download during removal and verify sibling requests continue. | Open |
| [0.34.0 L85](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L85) | Enforce recording expiry at the same instant across host time zones. | Open |
| [0.31.0 L251](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L251) | Play a landscape iOS recording and confirm its orientation matches the viewer. | Open |
| [0.31.0 L253](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L253) | Compare recording dimensions against the source stream while changing browser display size. | Open |
| [0.28.0 L338](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L338) | Play each flow video with step and gap markers, enforcing retention and storage limits. | Open |
| [0.20.1 L770](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L770) | Stop recording by keyboard and verify focus and processing and save announcements survive completion. | Open |
| [0.5.0 L1317](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1317) | Rotate Android into landscape and verify both the live display and recording orientation. | Open |

## P1 · BUILD

Review H/src/archive.rs, library.rs, W/Builds.tsx and TestBuild.tsx.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L46](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L46) | Upload, organize, inspect and install approved builds for both mobile platforms. | Open |
| [Roadmap L98](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L98) | Follow the documented CI upload for both archive formats and inspect resulting dashboard builds. | Open |
| [0.34.0 L82](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L82) | Detect device-only Apple binaries on every simulator upload host. | Open |
| [0.34.0 L88](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L88) | Surface readable build extraction errors in the dashboard’s selected language. | Open |
| [0.34.0 L121](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L121) | Read binary Apple property lists on Linux and in containers. | Open |
| [0.32.0 L215](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L215) | Group distinct iOS and Android application identifiers under the same product. | Open |
| [0.32.0 L216](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L216) | Edit a build’s label, version and number and verify persistence and grouping. | Open |
| [0.32.0 L222](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L222) | Enforce metadata length and type limits consistently during upload and editing. | Open |
| [0.32.0 L223](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L223) | Use the archive name when app metadata lacks a name, keeping labels separate. | Open |
| [0.32.0 L224](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L224) | Infer platform from the archive and reconcile legacy mismatches without trusting submitted hints. | Open |
| [0.32.0 L225](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L225) | Check stale app references against bundle identity and prevent ambiguous upload assignment. | Open |
| [0.32.0 L229](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L229) | Filter mixed-platform builds and send status webhooks using each build’s actual platform. | Open |
| [0.28.1 L317](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L317) | Search versions containing percent signs and underscores literally without unintended matches. | Open |
| [0.28.0 L356](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L356) | Reject multipart uploads lacking a filename with a clear client error. | Open |
| [0.28.0 L357](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L357) | Prevent duplicate application identifiers across platforms and explain the conflict to the uploader. | Open |
| [0.28.0 L383](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L383) | Delete an app with recorded builds and verify all related files are reclaimed. | Open |
| [0.27.1 L409](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L409) | Install a large simulator archive while confirming sibling sessions remain responsive through cleanup. | Open |
| [0.27.0 L433](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L433) | Verify safe low-storage recovery on owned emulators without removing unrelated applications or developer state. | Open |
| [0.27.0 L455](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L455) | Identify exhausted Android storage clearly and offer safe recovery guidance. | Open |
| [0.24.0 L634](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L634) | Move storage and verify earlier builds remain installable and expired files are actually removed. | Open |
| [0.21.0 L722](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L722) | Install across separate hub and Mac filesystems using scoped downloads and distinguish connectivity, truncation and archive failures. | Open |
| [0.18.0 L1025](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1025) | Report missing builds, stale sessions and offline hosts directly to the requesting install or launch client. | Open |
| [0.15.0 L1077](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1077) | Reject explicit application assignment when Android package metadata is unreadable and preserve existing builds. | Open |
| [0.15.0 L1086](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1086) | Isolate unidentified APKs from existing apps and confirm diagnostics and uploads resolve the same metadata tool. | Open |
| [0.12.0 L1116](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1116) | Install native EAS tarballs with executable permissions intact and reject malformed, unsafe or oversized archives. | Open |
| [0.10.0 L1160](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1160) | Complete a review without scheduling deletion, then schedule, cancel and verify migration of existing deadlines. | Open |
| [0.10.0 L1167](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1167) | Verify readable English errors for invalid iOS archive format, missing app and incompatible slices. | Open |

## P1 · REVIEW

Review H/src/webhooks.rs, W/Webhooks.tsx, R review.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [0.34.0 L78](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L78) | Remove image attachments with their parent comment or build. | Open |
| [0.34.0 L101](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L101) | Post and retrieve an image-only comment. | Open |
| [0.28.1 L315](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L315) | Retain drafts after failed comments, enable retry and clear rejected attachments. | Open |
| [0.25.0 L568](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L568) | Post a build comment using the upload credential and reject credentials lacking build write access. | Open |
| [0.25.0 L570](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L570) | Submit comments against missing builds, removed authors and storage failures while keeping the hub responsive. | Open |
| [0.24.0 L623](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L623) | Simulate comment retrieval failure and distinguish the error from a genuinely empty discussion. | Open |
| [0.13.0 L1110](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1110) | Verify scoped webhook registration, destination restrictions and signed metadata-only notifications for completed and rejected reviews. | Open |

## P1 · MCP

Review H/src/http/devices/inspect.rs, C/src/fleet_mcp, Packages/TetherAgent.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L27](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L27) | Drive an authorized device through MCP while another team member watches the same session. | Open |
| [Roadmap L54](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L54) | Use authenticated MCP tools and REST screenshots against the same authorized target. | Open |
| [Roadmap L55](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L55) | Query the current app’s accessibility tree and verify displayed controls match returned elements. | Open |
| [Roadmap L155](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L155) | Request a session screenshot programmatically and reject stale or unauthorized session identifiers. | Open |
| [Roadmap L156](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L156) | Perform a complete simulator interaction through MCP with explicit device authorization. | Open |
| [Roadmap L157](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L157) | Compare normalized accessibility frames across platforms and tap by element on the selected screen. | Open |
| [Roadmap L188](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L188) | Read a failed run, repair its flow and replay the revision deterministically. | Open |
| [After tag L12](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L12) | Match MCP text taps using the same selectors as a flow. | Open |
| [After tag L35](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L35) | Allow a slow first launch within the same budget for MCP and flows. | Open |
| [After tag L36](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L36) | Read the iOS 27 tree after capture followed by reinstall or reset. | Open |
| [After tag L37](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L37) | Tap an iOS WebView link despite an overlapping text node. | Open |
| [After tag L51](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L51) | Distinguish a retryable tree timeout from an unsupported host version. | Open |
| [0.34.0 L99](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L99) | Resolve the first iOS coordinate tap to the element it reached. | Open |
| [0.34.0 L103](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L103) | Reject missing or malformed screenshot data without saving a broken image. | Open |
| [0.34.0 L106](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L106) | Record actionable Android tree failures without exposing app contents. | Open |
| [0.34.0 L109](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L109) | Explain MCP screenshot transport failures and suggest session recovery. | Open |
| [0.34.0 L120](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L120) | Recover transport on the next MCP call while requiring a fresh lost lease. | Open |
| [0.33.0 L141](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L141) | Tap a uniquely identified control at a reachable location and report obstruction. | Open |
| [0.33.0 L144](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L144) | Classify reach for 64 elements, distinguishing stale, covered, offscreen and uncertain targets. | Open |
| [0.33.0 L185](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L185) | Locate and activate Android dialog buttons using screen-relative coordinates. | Open |
| [0.29.0 L270](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L270) | Retrieve testing guidance covering limitations, case selection, confirmation and reporting. | Open |
| [0.29.0 L294](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L294) | Expose identifier-only Android sliders and selected navigation items in tree results. | Open |
| [0.29.0 L295](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L295) | Preserve valid Android trees when rounding puts edge coordinates slightly outside normalized bounds. | Open |
| [0.29.0 L297](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L297) | Keep iOS field identifiers separate from placeholders and preserve selected tab labels. | Open |
| [0.28.0 L342](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L342) | Read failed steps and bounded screenshots through MCP, then replay a repaired copy independently. | Open |
| [0.28.0 L369](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L369) | Alternate concurrent tree reads across two simulators without restarting either device’s reader. | Open |
| [0.28.0 L371](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L371) | Read Android accessibility content during continuous animation within the inspection deadline. | Open |
| [0.28.0 L377](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L377) | Keep visible iOS elements queryable when other nodes animate beyond screen bounds. | Open |
| [0.27.0 L447](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L447) | Authenticate remote agent discovery and device commands over both HTTP and WebSocket transports. | Open |
| [0.27.0 L479](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L479) | Deliver the authorized shutdown result to its requester even without an attached viewer. | Open |
| [0.24.0 L621](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L621) | Capture photo-heavy Android screenshots and large accessibility trees exceeding one MiB within documented limits. | Open |
| [0.19.0 L945](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L945) | Distinguish three connection refusals programmatically and identify lost sessions during screenshot and tree reads. | Open |
| [0.19.0 L952](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L952) | Disconnect mid-boot and verify prompt uncertainty reporting, with no stale success after reconnection. | Open |
| [0.19.0 L963](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L963) | Reject stale or offline shutdown requests promptly and restore the dashboard controls. | Open |
| [0.19.0 L1002](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1002) | Request Android JPEG, then verify returned bytes, MIME type, decoded dimensions and tap coordinates agree. | Open |
| [0.17.0 L1040](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1040) | Send taps, swipes, keys and buttons to stopped devices and verify truthful failure responses. | Open |
| [0.16.0 L1058](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1058) | Power down an owned virtual device via MCP and compare the outcome with ordinary disconnection. | Open |
| [0.14.0 L1092](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1092) | Compare headless iOS and timed Android trees across HTTP and MCP, then tap normalized element centers. | Open |
| [0.14.0 L1104](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1104) | Verify text and hardware button payloads produce the intended actions on both platforms. | Open |

## P1 · WATCH

Review W/WatchActivity.tsx, H/web/watch.js, H/src/http/watch.rs.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L173](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L173) | Open the supplied live viewer link and confirm viewer interactions cannot affect the device. | Open |
| [Roadmap L176](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L176) | Observe actions in order and verify the live timeline leaves no durable history. | Open |
| [After tag L14](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L14) | Distinguish Verify from exploration and offer the agent’s verified download. | Open |
| [After tag L22](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L22) | Show the executing Verify step on the agent’s live Watch page. | Open |
| [After tag L49](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L49) | Show a Watch frame when the device was running before the agent joined. | Partial · #1402 E374. Both virtual platforms received local Watch frames before boot commands. Verify stale inventory, browser presentation and every holder type. |
| [0.34.0 L64](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L64) | Identify an automation holder consistently without exposing credentials or account details. | Open |
| [0.34.0 L67](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L67) | End or refuse Watch without offering a misleading return destination. | Open |
| [0.34.0 L68](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L68) | Use consistent touch markers during live control, observation, capture and playback. | Open |
| [0.34.0 L69](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L69) | Draw both pinch contacts during observation and capture. | Open |
| [0.34.0 L71](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L71) | Preserve a visible pointer while watching live or recorded sessions. | Open |
| [0.28.0 L328](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L328) | Show live agent actions and tap positions while excluding typed values, links and pre-join history. | Open |
| [0.28.0 L332](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L332) | Open agent and runner viewing links read-only, enforcing audience limits and suppressing private CI URLs. | Open |

## P1 · FLOW

Review C/src/flow, docs/flows.md.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L56](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L56) | Run identical YAML through CLI and MCP and compare actions, checks and outcomes. | Open |
| [Roadmap L146](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L146) | Replay generated flows with model access disabled and verify no inference requests occur. | Open |
| [Roadmap L158](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L158) | Exercise headless YAML replay with reset, conditional waits, JUnit output and failure screenshots. | Open |
| [Roadmap L159](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L159) | Replay a verified flow through MCP using the same deterministic engine as the CLI. | Open |
| [0.33.0 L137](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L137) | Validate touch expectations, viewport and exact labels, and reject unsupported syntax on older runners. | Open |
| [0.33.0 L142](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L142) | Assert appeared and vanished elements after taps and holds, including checked and selected states. | Open |
| [0.33.0 L143](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L143) | Reject mismatched viewport dimensions before any coordinate gesture or state change. | Open |
| [0.33.0 L148](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L148) | Replay coordinate taps and timed holds, and resolve secret inputs without disclosing values. | Open |
| [0.33.0 L149](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L149) | Exercise supported buttons, element holds and pinch gestures, reporting unsupported controls explicitly. | Open |
| [0.33.0 L150](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L150) | Confirm rotation and folding through observed state, skipping commands when already positioned. | Open |
| [0.33.0 L151](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L151) | Scroll until the requested item settles fully onscreen, and validate modified key combinations. | Open |
| [0.33.0 L152](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L152) | Replace existing field contents completely and report unsupported Android versions without appending. | Open |
| [0.33.0 L158](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L158) | Trigger the focused field’s actual editor action and confirm the app receives it. | Open |
| [0.33.0 L165](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L165) | Wait for stable element positions before coordinate gestures, with a bounded delay. | Open |
| [0.33.0 L189](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L189) | Prevent taps, holds and pinches from accepting a different control covering the target. | Open |
| [0.33.0 L193](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L193) | Send a first gesture or hardware key immediately after iOS reports readiness. | Open |
| [0.33.0 L195](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L195) | Hit intended iOS targets in both landscapes using transformed element coordinates. | Open |
| [0.30.0 L259](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L259) | Pass launch arguments and environment settings through MCP and flow execution. | Open |
| [0.29.0 L274](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L274) | Apply tag exclusions before inclusions and report each skipped flow without failing it. | Open |
| [0.29.0 L275](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L275) | Find otherwise unnamed iOS fields by placeholder without changing higher-priority selector matches. | Open |
| [0.29.0 L286](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L286) | Skip mismatched app identifiers before running steps through CLI and MCP. | Open |
| [0.28.0 L367](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L367) | Resolve the first selector promptly after a cold iOS boot. | Open |
| [0.28.0 L375](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L375) | Deliver immediate key, text and gesture steps to the launched app after startup. | Open |
| [0.25.0 L566](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L566) | Follow command help and ambiguous device diagnostics to an inventory reporting usable session IDs. | Open |
| [0.25.0 L572](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L572) | Surface WebSocket close codes and reasons in failed command-line flow reports. | Open |
| [0.24.0 L613](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L613) | Verify successful, product, environment and mixed failures yield exit codes 0, 1, 2 and 1. | Open |
| [0.19.0 L957](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L957) | Retry queries through brief disconnects and stop immediately when the device binding is permanently lost. | Open |
| [0.19.0 L993](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L993) | Interrupt installation by disconnecting the host and verify MCP and flows report lost control promptly. | Open |
| [0.16.0 L1056](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1056) | Resolve duplicate labels by role and zero-based index while retaining legacy selectors and rejecting index alone. | Open |
| [0.16.0 L1057](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1057) | Replay via MCP with a build on a clean device, then verify explicit installation opt-out. | Open |
| [0.16.0 L1062](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1062) | Bound selector polling, retry transient tree failures and immediately report permanent authorization or session failures. | Open |
| [0.15.0 L1082](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1082) | Trigger a failure and verify its screenshot appears in the documented default artifact directory. | Open |
| [0.14.0 L1093](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1093) | Replay all ten YAML steps offline and verify selectors, waits, screenshots, JUnit and exit codes 0–2. | Open |
| [0.14.0 L1094](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1094) | Repeat an authored flow through MCP on the same held session with deterministic outcomes. | Open |

## P1 · IMPORT

Review C/src/flow/import, F/src/external.rs.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [0.34.0 L57](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L57) | Import Maestro directories with accurate diagnostics and no silent step loss. | Open |

## P1 · CAP

Review R/Web, C/src/fleet_mcp, docs/flows.md.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L32](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L32) | Turn human and agent exploration into flows, then inspect failures through either interface. | Open |
| [Roadmap L57](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L57) | Capture manual actions and save a replayable YAML flow from the selected range. | Open |
| [Roadmap L160](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L160) | Match named controls, flag fragile coordinates and verify manual captures without model assistance. | Open |
| [Roadmap L161](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L161) | Report actual reset scope and return agent-captured YAML only after successful replay. | Open |
| [After tag L13](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L13) | Delete an inferred expectation and require Verify to reflect the edit. | Open |
| [After tag L21](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L21) | Distinguish disappearance assertions, assertion targets and touch points in Edit. | Open |
| [After tag L29](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L29) | Scroll past substring-only rows to reach an exact text match. | Open |
| [After tag L30](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L30) | Replay a landscape capture on its original side without inverting coordinates. | Open |
| [After tag L31](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L31) | Convert diagonal scrolling into a directional search across both orientations. | Open |
| [After tag L32](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L32) | Compare selectors generated by manual and MCP capture for identical taps. | Open |
| [After tag L43](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L43) | On uncertain iOS typing delivery, stop capture replay before duplicating text. | Open |
| [After tag L48](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L48) | Restore touch attribution after MCP reconnect and stop observing the previous target. | Open |
| [0.34.0 L58](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L58) | Select an MCP capture range, omit steps, name secrets and export only verified YAML. | Open |
| [0.34.0 L65](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L65) | Document explicit capture consent, reset scope and verified flow creation for unattended agents. | Open |
| [0.34.0 L72](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L72) | Identify steps skipped during screen comparisons in Edit. | Open |
| [0.34.0 L73](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L73) | Restore omitted taps from Range or Match and verify optional re-exclusion. | Open |
| [0.34.0 L74](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L74) | Browse capture steps and read truncated names using only the keyboard. | Open |
| [0.34.0 L104](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L104) | Attribute Android coordinate taps to hit targets in captured flows. | Open |
| [0.34.0 L111](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L111) | Retain answered permission prompts across a trip through the home screen. | Open |
| [0.34.0 L112](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L112) | Display available step previews and explain each missing thumbnail. | Open |
| [0.34.0 L113](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L113) | Keep typed and manually designated secrets out of step titles. | Open |
| [0.34.0 L114](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L114) | Omit launcher taps when the app opens immediately after installation. | Open |
| [0.34.0 L115](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L115) | Exclude gestures on the Android launcher’s news feed from replay. | Open |
| [0.34.0 L116](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L116) | Align Android touches in Match, Edit and Verify with device framing enabled. | Open |
| [0.34.0 L117](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L117) | Avoid private-use icon glyphs as durable text selectors. | Open |
| [0.34.0 L118](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L118) | Infer list scroll direction on landscape phones and tablets. | Open |
| [0.34.0 L119](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L119) | Record the final orientation after each rotation in sequence. | Open |
| [0.33.0 L146](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L146) | Restrict volatile steps to their owner, suppress sensitive thumbnails and discard capture on handoff. | Open |
| [0.33.0 L147](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L147) | Select recorded steps, match selectors, edit, verify and inspect the exported YAML. | Open |
| [0.33.0 L153](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L153) | Replay a named iOS target after scrolling in the recorded direction. | Open |
| [0.33.0 L154](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L154) | Ask before omitting unresponsive iOS taps and show which steps would disappear. | Open |
| [0.33.0 L155](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L155) | Match Android taps against the accessibility elements present when each touch occurred. | Open |
| [0.33.0 L156](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L156) | Verify a no-effect Match discrepancy never silently repeats a dispatched action in Tether. | Open |
| [0.33.0 L159](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L159) | Group virtual keyboard taps into field input and exclude key positions from output. | Open |
| [0.33.0 L175](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L175) | Load Safari and embedded web content normally while recording iOS interactions. | Open |
| [0.33.0 L177](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L177) | Preserve a drag that changes screens without scrolling as a positional gesture. | Open |
| [0.33.0 L178](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L178) | Exclude rapid home-screen swipes from the default range preceding app interaction. | Open |
| [0.33.0 L179](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L179) | Exclude invisible characters and icon glyphs from readable labels and generated checks. | Open |
| [0.33.0 L188](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L188) | Start the suggested range inside the app even when launched from its icon. | Open |

## P1 · RUN

Review H/src/runs.rs, C/src/flow/patch.rs, W/Runs.tsx.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L165](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L165) | Compare human and agent views of the same failure for consistent evidence. | Open |
| [Roadmap L178](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L178) | Inspect individual step outcomes, failure images and failure classification on a recorded flow. | Open |
| [Roadmap L179](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L179) | Delete a build and verify its linked runs and associated media disappear. | Open |
| [Roadmap L180](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L180) | Filter live and completed CI runs by build, status and flow. | Open |
| [Roadmap L185](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L185) | Show application or infrastructure failure classification before raw details when opening a run. | Open |
| [Roadmap L186](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L186) | Generate a validated YAML correction from the failure-time tree without invoking a model. | Open |
| [0.34.0 L66](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L66) | Retain large failure images as JPEG and explain missing media in Runs. | Open |
| [0.34.0 L70](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L70) | Synchronize tap, hold, swipe and pinch overlays to recorded playback. | Open |
| [0.29.0 L272](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L272) | Show requested service tier and retained services on the resulting run record. | Open |
| [0.29.0 L278](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L278) | Show the actual device for each live flow and preserve all workers in history. | Open |
| [0.28.0 L330](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L330) | Offer uniquely validated selector suggestions for failed taps without exposing input or weakening assertions. | Open |
| [0.28.0 L334](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L334) | Record CI context and step outcomes, preserving cancellation cleanup and reporting upload failures separately. | Open |
| [0.28.0 L336](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L336) | Filter live and historical runs, distinguishing application failures, environment faults and disconnected runners. | Open |
| [0.19.0 L1006](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1006) | Classify refused input as infrastructure failure at the originating step and return the corresponding CI exit code. | Open |

## P1 · HW

Review Packages/TetherPhysical, TetherAndroid, docs/fleet.md.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L53](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L53) | Verify device discovery, streaming and input on supported macOS and Xcode 26 and 27 combinations. | Open |
| [Roadmap L127](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L127) | Test folding and unfolding iPhone Duo and Android alongside macOS and Xcode 27 support. | Open |
| [Roadmap L131](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L131) | Run discovery, capture and input on a Mac with only the new toolchain installed. | Open |
| [Roadmap L197](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L197) | Stream and control consented USB devices alongside virtual devices without crossing input streams. | Open · HW-IOS and HW-ANDROID lack live hardware evidence. |
| [Roadmap L198](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L198) | Choose a build and host, list opted-in hardware and display connection progress. | Open |
| [Roadmap L199](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L199) | Approve a compatible iPhone session and verify access ends immediately upon unplugging. | Open |
| [Roadmap L200](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L200) | Approve an Android USB session and verify device identity and revocation across reconnection. | Open |
| [Roadmap L201](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L201) | Check host and hardware capabilities before offering controls that depend on them. | Open |
| [Roadmap L202](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L202) | Run packaged capture, input, rotation and audio helpers on an Intel Mac. | Open |
| [0.31.0 L236](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L236) | Stream and control the active iPhone Duo panel through both postures on Xcode 27.1. | Open |
| [0.23.0 L660](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L660) | Exercise foldable postures, touch alignment, orientation, frame updates, fresh session defaults and recording proportions. | Open |
| [0.22.0 L692](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L692) | Run iOS 27, 26.5 and Android controls on clean macOS and Xcode 27, retaining Xcode 26 compatibility. | Open |
| [0.22.0 L698](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L698) | Verify selected Xcode 27 supplies capture and touch frameworks and renders older iPhone and iPad bezels. | Open |

## P1 · UX1

Review W/main.tsx, DeviceViews.tsx, Sessions.tsx, ShortcutGuide.tsx.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L26](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L26) | Complete manual testing through a browser on both a simulator and an emulator. | Open |
| [0.34.0 L79](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L79) | Return focus after cancelling or dismissing a device restart. | Open |
| [0.32.0 L221](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L221) | Verify consistent responsive dialog sizing and unobstructed streaming notices across viewport widths. | Open |
| [0.28.1 L303](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L303) | Check link previews use self-hosted branding and reveal no private dashboard information. | Open |
| [0.28.1 L307](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L307) | Verify notifications inherit the dashboard typeface across operating systems. | Open |
| [0.28.1 L308](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L308) | Check toast icons and theme colors distinguish progress, success, warning and failure states. | Open |
| [0.28.1 L312](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L312) | Expose the account holder’s name and email to accessibility tools with the sidebar collapsed. | Open |
| [0.28.1 L318](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L318) | Dismiss mobile navigation after choosing a destination or returning through browser history. | Open |
| [0.28.0 L346](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L346) | Check overlay transitions and mobile navigation honor the operating system’s reduced-motion setting. | Open |
| [0.28.0 L352](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L352) | Verify slow dashboard views show stable placeholders and fast loads avoid flicker. | Open |
| [0.28.0 L361](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L361) | Scroll long forms without displacing the header or creating a second page scrollbar. | Open |
| [0.28.0 L363](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L363) | Check initial paint respects saved and system dark themes before JavaScript hydration. | Open |
| [0.27.0 L469](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L469) | Indicate keyboard routing in text when device focus changes. | Open |
| [0.20.1 L777](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L777) | Verify device typing avoids a viewer-wide focus ring and restart restores button focus. | Open |
| [0.20.0 L816](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L816) | Compare toolbar group ordering and placement of shared actions across iOS and Android. | Open |
| [0.20.0 L830](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L830) | Check network status survives hover and distinguishes prelaunch guidance from genuinely unavailable controls. | Open |
| [0.5.0 L1308](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1308) | Open an unknown route and verify recovery navigation and a recognizable sign-in submit control. | Open |

## P1 · UX2

Review W/Builds.tsx, Runs.tsx and PreviewDialog.tsx.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [0.33.0 L157](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L157) | Check disclosure transitions for builds, verification, Watch, capture details and version overrides. | Open |
| [0.33.0 L186](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L186) | Choose an upload by keyboard and verify accessible file and status labels. | Open |
| [0.28.1 L316](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L316) | Measure row positions before and after run loading to detect unexpected layout changes. | Open |
| [0.28.0 L359](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L359) | Check platform names retain correct capitalization across build rows, settings and empty states. | Open |
| [0.27.0 L441](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L441) | Surface a failed app launch reason and restore the usable launch control. | Open |
| [0.24.0 L611](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L611) | Preserve manually expanded and collapsed releases per app and browser while opening new releases by default. | Open |
| [0.24.0 L627](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L627) | Change filtered build status and announce removal while moving focus to the nearest remaining control. | Open |
| [0.24.0 L628](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L628) | Check release headings, expansion announcements, accessible deletion updates and build-specific labels with keyboard tooltips. | Open |
| [0.24.0 L642](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L642) | Preserve and announce focus through build list failure, retry, empty results and deletion dialog closure. | Open |
| [0.24.0 L644](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L644) | Switch apps during delayed and failed queries without stale results or false empty messages. | Open |
| [0.11.1 L1132](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1132) | Identify the deletion cancellation control by icon and accessible name before cancelling a scheduled purge. | Open |

## P1 · UX3

Review W/Members.tsx, Overview.tsx, WatchActivity.tsx.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [After tag L44](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L44) | Give resource history time controls a meaningful accessible group name. | Open |
| [After tag L46](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L46) | Display actionable removal and role-change failures in Team. | Local · E381. Two widths, two real refusals per width and synthetic proxy failures. Inline status, focus and roster reload verified. Check long lists, fallback and real mobile. |
| [0.34.0 L92](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L92) | Give the account menu trigger an accessible name. | Open |
| [0.34.0 L93](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L93) | Restore keyboard focus after closing token and member dialogs. | Open |
| [0.34.0 L107](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L107) | Distinguish member role controls by accessible name even for blank display names. | Open |
| [0.28.0 L350](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L350) | Check copyable links, tokens and commands match readable form text sizes on phones. | Open |
| [0.27.0 L475](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L475) | Announce each rejected form field once with focus restored to the relevant control. | Open |
| [0.24.0 L625](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L625) | Verify list loading, retry, branding refresh, immediate invalid-link feedback and cache clearing on sign-out. | Open |
| [0.24.0 L646](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L646) | Verify untouched fields stay quiet, first clicks work and submitted errors are announced and corrected inline. | Open |
| [0.22.0 L702](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L702) | Check time-range refresh cadence, hidden-tab pauses, retained samples after failure and localized chart labels. | Open |
| [0.20.1 L772](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L772) | Check resource headings, selected Mac and connection announcements plus attachment errors associated with their control. | Open |
| [0.20.1 L776](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L776) | Verify resource charts fill their bounds and end at the latest reading without future time. | Open |
| [0.4.0 L1343](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1343) | Visit login on a fresh hub and complete authorized first-admin setup through the browser. | Open |

## P1 · PERF

Review Scripts/bench-web.sh, H/src/history.rs.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L49](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L49) | Compare live and historical Mac resource readings with independently sampled CPU and memory. | Open |
| [Roadmap L111](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L111) | Compare browser and local input-to-picture latency under matching device and workload conditions. | Open |
| [0.33.0 L167](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L167) | Benchmark Android tree retrieval latency for capture, replay and agent inspection. | Open |
| [0.31.0 L245](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L245) | Count browser capture redraws against incoming iOS frames on high-refresh displays. | Open |
| [0.31.0 L247](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L247) | Measure host CPU while capturing moving simulator content at a fixed frame rate. | Open |
| [0.30.0 L264](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L264) | Check drag latency during repeated host resource sampling and audio process discovery. | Open |
| [0.28.0 L348](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L348) | Verify nonrecording automation avoids unused video downloads while authorized viewers still receive frames. | Open |
| [0.24.0 L601](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L601) | Measure optional low-memory modes on both platforms and verify service restoration and diagnostics after disabling. | Open |
| [0.21.0 L730](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L730) | Verify precompressed gzip and Brotli negotiation, immutable hashed assets and shell refresh after upgrades. | Open |
| [0.20.0 L810](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L810) | Measure idle filter overhead and confirm traffic attribution stops when no simulator is offline. | Open |
| [0.19.0 L906](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L906) | Compare maximum dashboard chunk size and cached vendor reuse across two builds. | Open |
| [0.10.0 L1162](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1162) | Enable iOS diagnostics and measure surface-change waiting time across 150 samples without altering capture. | Open |
| [0.9.0 L1205](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1205) | Verify versioned dashboard assets use Brotli and immutable caching without serving stale entry pages. | Open |
| [0.9.0 L1206](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1206) | Measure initial dashboard JavaScript and font bytes, then verify deferred routes and charts still load. | Open |
| [0.6.0 L1282](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1282) | Enable Android metrics and verify five-second frame rate, throughput and drop counts against observed traffic. | Open |
| [0.6.0 L1283](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1283) | Verify Mac sleep prevention spans the connected session and leaves other platforms unaffected. | Open |
| [0.5.0 L1304](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1304) | Benchmark default iOS H.264 against JPEG bandwidth and latency and verify Android runtime decoding. | Open |
| [0.5.0 L1313](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1313) | Compare default and configured iOS JPEG quality for idle bandwidth and dropped frames. | Open |

## P1 · BASE

Review H/src/store.rs, F, Packages/TetherSimulator, .github/workflows/core.yml.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L82](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L82) | Confirm staged lint and type errors fail the corresponding contributor checks. | Open |
| [Roadmap L83](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L83) | Check configurable logging levels consistently control diagnostic output across components. | Open |
| [Roadmap L84](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L84) | Distinguish configuration, platform and authorization failures through stable typed errors. | Open |
| [Roadmap L85](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L85) | Run installed CLI help and version commands as subprocesses and verify successful output. | Open |
| [Roadmap L86](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L86) | Reject invalid and nonfinite configuration values before starting any services. | Open |
| [Roadmap L87](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L87) | Interrupt a schema migration and confirm the previous database remains usable and consistent. | Partial · E142 checks restore. Verify atomic migration under interruption. |
| [Roadmap L89](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L89) | Compare encoded touch events against fixed protocol fixtures to detect layout changes. | Open |
| [0.33.0 L187](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L187) | Verify the shipped dashboard includes required attribution for its fallback decoder. | Open |
| [0.33.0 L203](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L203) | Verify the container dependency inventory resolves or excludes referenced ACME and redirect advisories. | Open |
| [0.33.0 L204](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L204) | Confirm packaged MCP and certificate dependencies address the listed HTTP and cryptography advisories. | Open |
| [0.28.1 L322](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L322) | Check build and runtime Node versions against the referenced October 2026 security fixes. | Open |
| [0.28.0 L379](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L379) | Inspect distributed packages for licenses and attribution covering bundled platform helpers and protocols. | Open |
| [0.27.1 L417](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L417) | Verify the packaged MCP client excludes or addresses the referenced OAuth credential-forwarding advisory. | Open |
| [0.27.0 L494](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L494) | Check certificate provisioning dependencies for the listed HTTP client advisories or document absence. | Open |
| [0.27.0 L496](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L496) | Verify mail transport dependencies resolve the cited parsing issues or document alternate delivery. | Open |
| [0.24.0 L615](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L615) | Test optimized dashboard output for behavioral parity and record compiler choice and compressed bundle cost. | Open |
| [0.23.0 L670](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L670) | Record equivalent runtime dependency versions and regression-test dashboard, validation, prompts and YAML parsing after updates. | Open |
| [0.21.0 L744](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L744) | Check resolved YAML and Hono versions against all four cited advisories or document dependency absence. | Open |
| [0.21.0 L745](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L745) | Trace YAML merge processing dependencies and verify affected development tools stay outside shipped artifacts. | Open |
| [0.21.0 L746](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L746) | Verify which HTTP dependencies actually load during MCP stdio operation and document runtime exposure. | Open |
| [0.20.1 L752](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L752) | Compare resolved dependencies with and without overrides and document stale pins and advisory coverage. | Open |
| [0.20.0 L836](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L836) | Verify dashboard icon compatibility after dependency updates and record bundle size and visible changes. | Open |
| [0.20.0 L840](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L840) | Check YAML tooling for the cited ordered-map advisory and document patched resolution or absence. | Open |
| [0.20.0 L841](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L841) | Confirm shell quoting and HTML sanitization dependencies meet cited minimums without obsolete overrides. | Open |
| [0.20.0 L842](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L842) | Compare published MCP dependency resolution with development overrides and record supported HTTP adapter versions. | Open |
| [0.20.0 L843](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L843) | Inventory bundler versions across documentation and dashboard tools and identify any residual affected dependency paths. | Open |
| [0.19.0 L902](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L902) | Verify type-only consumers exclude runtime validators and separately exercise the inbound parser. | Open |
| [0.16.0 L1066](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1066) | Check resolved axios, protobufjs, body-parser and js-yaml versions against pinned advisories or document absence. | Open |
| [0.14.0 L1096](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1096) | Install synchronized stable MCP and flow releases through the documented distribution channel. | Open |
| [0.11.1 L1123](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1123) | Follow documentation navigation to the release history and confirm links resolve. | Open |
| [0.11.1 L1127](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1127) | Review the 22 upstream package updates for applicability and test corresponding Fleet dependency changes. | Open |
| [0.11.1 L1136](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1136) | Verify the resolved YAML parser addresses CVE-2026-53550 or record why the advisory is inapplicable. | Open |
| [0.11.0 L1147](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1147) | Typecheck a clean package consumer against published declarations and verify shared audio helper packaging. | Open |
| [0.9.2 L1186](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1186) | Check SMTP dependency exposure to the referenced nodemailer advisory and document mitigation or absence. | Open |
| [0.9.2 L1187](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1187) | Verify build dependencies address undici and DOMPurify advisories and remove obsolete manifests from dependency reporting. | Open |
| [0.9.0 L1216](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1216) | Review esbuild and hono advisories and verify recurring dependency checks separate major upgrades for review. | Open |

## P1 · CONTRACT

Review H/src/http, F/src/main.rs, C/src/spec.rs, docs/fleet-cli.md.

| Source | Observable check | Status, evidence and gap |
|---|---|---|
| [Roadmap L11](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L11) | Reconcile dated issue and project records, identifying missing or mutable fields before closing scope. | Open |
| [Roadmap L30](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L30) | Document experimental changes and verify #1119 coordinate alignment and #1211 end-to-end CI integration. | Open |
| [Roadmap L106](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L106) | Reconcile every dated phase-4 issue with an acceptance check and remaining gaps. | Open |
| [Roadmap L153](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/ROADMAP.md#L153) | Reconcile every dated phase-5 issue against agent and automation acceptance evidence. | Open |
| [0.34.0 L83](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L83) | Return a structured client error for malformed and non-object request bodies. | Open |
| [0.34.0 L87](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L87) | Return an API error for unknown routes without serving dashboard HTML. | Open |
| [0.34.0 L108](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L108) | Return a correlated error for a malformed shutdown payload. | Open |
| [0.33.0 L170](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L170) | Round-trip binary screenshots through runner and driver interfaces without requiring Node-specific buffers. | Open |
| [0.26.0 L524](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L524) | Follow legacy documentation URLs into reorganized guides and verify HTTPS and keyboard references. | Open |
| [0.26.0 L526](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L526) | Check dashboard links and simulator errors lead directly to relevant onboarding and troubleshooting pages. | Open |
| [0.23.0 L658](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L658) | Resolve every published guide from the agent index, localized Markdown and canonical documentation links. | Open |
| [0.23.0 L676](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L676) | Inspect public documentation and sitemap for accidentally published internal contributor instructions. | Open |
| [0.19.0 L858](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L858) | Pair mismatched versions and verify uncorrelated replies fail safely with clear upgrade guidance. | Open |
| [0.19.0 L879](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L879) | Compile consumers against shared directional message types and document migration from obsolete relay exports. | Open |
| [0.19.0 L891](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L891) | Validate inbound type, target, request ID and payload, then report malformed fields without dispatch. | Open |
| [0.19.0 L899](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L899) | Strip unknown browser fields before dispatch and preserve compatible additions in host replies. | Open |
| [0.19.0 L988](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L988) | Overlap lifecycle, install, launch, link and gesture requests and pair late replies with their original callers. | Open |
| [0.18.0 L1020](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1020) | Introduce a mismatched message in a fixture and verify shared protocol checks fail across clients. | Open |
| [0.5.0 L1312](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/CHANGELOG.md#L1312) | Verify codec and keyframe markers survive transport and older clients receive a compatible JPEG stream. | Open |
