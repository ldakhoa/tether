# Agent operations at the Fleet reference point

This is part of the [release checklist](READINESS.md), under L2 and CONTRACT.
The pinned [vocabulary](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/packages/agent-core/src/types.ts#L94) is distinct
from each agent's declaration. Read the [iOS list](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/packages/ios-agent/src/IOSAgent.ts#L107)
and [Android list](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/packages/android-agent/src/AndroidAgent.ts#L92) at
the same revision. Yes and No describe those declarations on 15 December 2026.
They do not indicate Tether results. An absent declaration is also a test
case. Unsupported operations must be refused or handled explicitly.

Tether [device features](PROVIDERS.md#device-features) describe what can
be established during discovery. Six additional host flags describe policy
and protocol support. For example, `keyboard` alone cannot establish support
for changing keyboard language. The hub drops unrecognized inventory names
and rejects unknown requirements. The pin allows a relay to forward an
unknown operation name. This compatibility difference stays open. No flag
can override a Mac approval, member scope or device owner check.

Use [evidence IDs](READINESS.md) for test conditions and limitations. The
implementation paths below use R = Packages/TetherRemote, W = R/Web/src/lib,
H = Core/crates/tether-hub, C = Core/crates/tether-fleet-client and
T = Core/crates/tether-core. Open rows name the closest available code,
with no matching runtime proof. Partial rows cover only the cited subcases.
For each applicable platform exercise an entitled owner, a stale holder
and a client or provider without the feature. Do not substitute a demo or
another operation for this check.

| Operation | iOS | Android | Observable requirement | Fleet implementation and status | Evidence and remaining checks |
|---|---|---|---|---|---|
| `clipboard` | Yes | Yes | Copy and paste across the browser and guest. Deny late replies, private clipboard reads and excess input. | Partial · INPUT, W/clipboard.ts, SimulatorPasteboard.swift | E400 tested fallback and stale replies in web-clipboard. E275 checked separate worker clipboards. Verify both live bridges, the UTF-8 limit, restore on timeout and isolation during concurrent transfer. |
| `full-reset` | Yes | Yes | A deliberately confirmed full reset erases the exact stopped virtual guest before boot. Retained developer state and a different ID survive. | Partial · L6, FleetDeviceSet and FleetAVDHome | E52, E275 and E317 cover clean replacements or app retention. Dedicated replacement differs from explicit reset in place. Exercise full erasure, unsupported and running-target refusals on both backends. |
| `network-control` | Yes | Yes | Report runtime availability, change the requested guest's connectivity and restore it. An unknown state stays unknown. | Partial · NET, R/Sources/TetherRemoteHost/BrowserSimulatorNetwork.swift and EmulatorNetworkRecovery.swift | E29 covers Android state after replacement. E400 ran the browser networking suites. Verify existing and new connections, unsupported images, interrupted restore and unaffected neighbors live. |
| `build-download` | Yes | Yes | An approved remote Mac obtains only the selected build without a shared filesystem. Interrupt, corrupt and revoke mid-transfer. | Partial · BUILD, H/src/http/devices.rs, tether-hub-link/src/agent/build.rs | E403 staged an exact ID, length and digest and checked removal. Fleet streams over the claimed circuit. The pin issues a download ticket and supports old shared paths. Prove both remote installations, cancellation and old-peer behavior. |
| `launch-options` | Yes | Yes | Deliver named arguments to the selected installed app. Preserve types or refuse unsupported input before launch. | Partial · BUILD, T/src/tools/call.rs launch_arguments | E402 passed typed arguments and redacted malformed input. Verify the actual app received values after an approved remote launch on both platforms and cannot inherit another app's options. |
| `launch-env` | Yes | No | Deliver explicit iOS variables. Keep defaults scoped. Android rejects unsupported explicit values. | Open · BUILD, T/src/tools/call.rs parse_environment | E404 source inspection only. Verify browser and client entry points, guest process values, per-app defaults and refusal without leaking environment data. |
| `touch-cancel` | Yes | Yes | A cancelled gesture and a trailing end cause no extra tap, watcher marker or captured action. | Partial · INPUT, W/flowCapture.ts and W/flowKeyboard.ts | E400 covered cancelled touches and mixed contacts in the client. Verify app callbacks, separate fingers, disconnect mid-gesture and no false Watch tap on both platforms. |
| `field-value` | Yes | Yes | Read the settled focused value for capture. Never adopt a stale, secure or ambiguous field. | Partial · CAP, W/flowFields.ts | E400 checked stable reads, focus change, secure fields and explicit export. E402 verified a synthetic app echo. Verify live composed and corrected text before and after handoff. |
| `keyboard-reset` | Yes | No | Restore the first configured iOS language on handoff. Report unavailable support safely. | Open · INPUT, SimulatorSession.swift, R/Sources/TetherRemoteHost/HostClientSession.swift | E404 source inspection only. Verify the complete language order across two real simulator owners and refusal after a failed reset. |
| `keyboard-state` | Yes | Yes | Read the soft keyboard bounds and distinguish keyboard taps from app taps on the active display. | Partial · CAP, W/flowKeyboard.ts | E400 tested complete proportional reports. E374 and E402 checked live visibility and text. Verify live bounds in landscape, multiple displays and a hardware-keyboard transition. |
| `keyboard-set` | Yes | Yes | Select the language required by a replay or report why the agent cannot select it. | Open · FLOW, W/flowKeyboard.ts and C/src/flow/replay/capture/verify.rs | E404 source inspection only. Visibility and reset do not prove explicit language choice. Check requested, unavailable and changed layouts during replay. |
| `run-reset` | Yes | Yes | Match, Verify and CLI replay start from the same declared state and describe what was reset. | Partial · CAP, C/src/flow/replay/capture/verify.rs | E10 verified marker removal on real guests. Verify unchanged state outside scope, explicit reset receipts, interrupted reset and a second run on a held device. |
| `reach` | Yes | Yes | Identify the platform's actual touch landing. Warn on unverified fallback and reject a different app. | Partial · MCP, C/src/flow/replay/capture, tether-reach | E402 checked receipt handling without returning UI content. E10 used real guests. Check obscured targets, transforms, stale observations, unsupported agents and split windows. |
| `app-logs` | Yes | Yes | After launch show only the chosen application's output. Do not mix a later run or previously held guest. | Partial · LOG, W/logReader.ts and R/Sources/TetherRemoteHost/BrowserLogWatch.swift | E400 tested process filtering and replacement in BrowserLogWatchTests. Verify first output before the UI subscribes, noisy processes and private data in real app launches. |
| `app-log-watch` | Yes | Yes | A watch follows exit and relaunch, even through silent periods, and stops on revocation. | Partial · LOG, R/Sources/TetherRemoteHost/BrowserLogWatch.swift | E400 checked revocation, expiration, bounded bursts and silent reopen. Verify live reconnect between runs, competing watchers and stale watch IDs. |
| `capture-observe` | Yes | Yes | Arm observation only for the current capture owner and disarm on disconnect, stop or takeover. | Partial · CAP, C/src/fleet_mcp/devices.rs and W/flowCapture.ts | E403 checked successful-action capture and revocation separately. Verify that platform observation actually stops, no post-release tree is retained and another holder cannot inherit the prior recording. |

The [installer](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/packages/relay/src/RelayServer.ts#L4073) and
[observation shutdown](https://github.com/jo-duchan/tapflow/blob/6995cc7a31d84f8fe309b9af5795ea4504fed495/packages/relay/src/RelayServer.ts#L4484)
illustrate the transport and lifetime differences. Keep later changes out
of this table. Run `python3 -I Fleet/Tests/check_reference.py` with the
local pinned tree to check the declaration sources and their assignments.
