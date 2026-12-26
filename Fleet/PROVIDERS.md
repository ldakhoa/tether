# Fleet device provider contract

Fleet currently ships local Apple simulator and Android emulator providers.
Future integrations can join as an authenticated host using the same
[connector](../Core/crates/tether-hub-link/src/connector.rs). There is no
commercial provider adapter or billing service.

## Inventory and policy

Implement `HostActions` on the provider side. Advertise only the capabilities
the host implements. Keep automation-only and disposable workers isolated
from developer devices. A single-use worker reports exactly one virtual
device while available and withdraws it on retirement. Advertise a new ID
for a replacement, even if the display name and OS remain unchanged.
The hub can only detect changes it receives.

Within one Mac, use IDs that remain unique across backends even when
compared without regard to case. Two different Macs can use the same
local ID. The Swift registry hides conflicting IDs from its merged
inventory, retires any cached session for them and refuses an explicit
lookup while the conflict persists. Give each backend a distinct ID too.

The connector and hub independently check the full report for duplicate
IDs before keeping up to 500 rows. Both spellings of an ambiguous ID are
withdrawn even when the other row is a USB device or beyond row 500.
A clean report can restore the device with a new claim revision. A worker
advertised as single-use withdraws its entire offering if multiple rows
arrive, even when only one would pass validation.

Device IDs, session IDs and member IDs must be nonempty, with no control
characters or surrounding whitespace, and at most 200 Unicode scalar
values. The agent path additionally requires device IDs of at most 256
UTF-8 bytes. Supply the exact IDs. A long identifier cannot be shortened
to a prefix and a malformed hold cannot turn into a free device. A legacy
hold without a session ID remains a hold. Display labels can be shortened.

When multiple backends register directly with Rust, inventory listing can
still show devices from backends that answered. Exact virtual-device
checks and actions routed by ID require all registered backends to answer
and a single matching device with the exact ID spelling. An adapter that
merges multiple inventories before reporting to Rust must enforce its own
identity checks. The Mac adapter reports its latest Swift snapshots,
which can include the last known inventory after a failed refresh.

Keep provider credentials, filesystem paths and raw errors inside the
adapter. Publish only client-safe names, identifiers, capability flags,
operation results and refusal messages. The protocol carries arbitrary
strings and cannot sanitize secrets on behalf of an adapter. Test a
synthetic secret against inventory, replies, reports and logs before
enabling another provider.

Run `make test-flow-fleet` to check the local demo adapter. The harness
checks literal tokens issued through its account helper against device
inventory, captured hub, daemon and client output (including MCP replies)
and the JUnit reports read by the flow tests. It checks complete streams
after process exit so split writes cannot hide a token. These checks cover
only the paths exercised. Add separate probes for adapter-specific secrets,
encoded values, external logs and provider failures. Keep real credentials
out of the test environment.

## Device features

The optional `DeviceSummary.capabilities` field is an array of device features.
Use `DeviceCapabilities::from(Vec<String>)` from
[device_filter.rs](../Core/crates/tether-hub-link/src/device_filter.rs).
The same module exports `DEVICE_CAPABILITIES` and `HOST_CAPABILITIES` for
validation, documentation and client-side filtering.

| Device feature | Property the provider can report |
|---|---|
| `display`, `touch`, `keyboard`, `hardware_buttons` | Screen, touch, text or hardware button input |
| `ui_tree`, `apps`, `open_url` | UI inspection, app operations or URL opening |
| `multi_touch`, `system_actions` | Multiple touch points or system gestures |
| `app_data`, `diagnostic_reports`, `logs` | App containers, diagnostic reports or device logs |
| `rotation`, `settings`, `location` | Orientation control, appearance or simulated location |
| `foldable` | Foldable device with multiple display states. Query the current posture before changing it. |
| `digital_crown`, `action_button`, `emulator_events` | Watch crown, Watch Action button or Android emulator events |
| `screen_h264` | The live screen of a held device comes as H.264 and not only as JPEG. The hub shows it only where that screen is offered, and adds it for every device of a Mac |
| `abi_arm64` | Runs `arm64-v8a` native code and no other. The hub refuses to install an APK without it. Report it exactly when `DeviceTraits::arm64_only` says so |
| `abi_x86_64` | Runs native code for `x86_64` (and perhaps `x86`) and none for ARM. The hub refuses to install an APK that has neither. Report it exactly when `DeviceTraits::intel_only` says so |
| `sandboxed` | For a running simulator, the macOS sandbox check passed on this boot. For a powered-off simulator or a blueprint, the provider requires that check before use |

Announce only properties you can establish without opening a session. Report
changes in the next complete snapshot. Missing features stay unknown. Repeated
and reordered names describe the same set. The hub discards unknown names and
rejects unknown or repeated requirements. A device cannot claim Mac flags such
as `single_use`. Only the authenticated host handshake establishes those flags.

A changed device feature set invalidates its revision and outstanding claims.
A change of power state alone has no such effect. Keep the same feature set
through a normal boot. Do not send speculative values or temporary transport
readiness as features. Use the Mac's access, admission and session checks before
any operation, even when the device advertises support.

### Measured traits

`DeviceSummary.traits` holds what the host measured, as `DeviceTraits` from
[device_traits.rs](../Core/crates/tether-hub-link/src/device_traits.rs): `abi`, `gpu`, `form`,
`model_key` and `retention`. Name the feature `device_traits_v1` in the hello
(`HostActions::reports_traits`), or the hub drops them. Fill in only what you read from the device,
its image or the host's hardware, and leave out the rest. Make `model_key` with the function of
that name, so that one model has one key on every host, and `gpu` of an Android guest with
`gpu_of_renderer`. A trait that appears once the device runs keeps the revision. One that changes to
another value makes it another device.

### Native discovery

Swift publishes the optional `DeviceDescriptor.inventoryCapabilities` subset.
The Mac translates its option set to the wire names above. No connection,
boot, permission prompt or clipboard read is needed. Missing data from an old
snapshot yields no device features. Fleet never advertises physical devices
to automation clients.

Both native virtual providers report `ui_tree`, `apps`, `open_url`,
`system_actions`, `settings`, `diagnostic_reports` and `logs`.

- Apple simulators also report `app_data` and, except on tvOS, `location`.
  Screen, input, rotation and additional displays need a live session.
- Android emulators also report `display`, `touch`, `keyboard`,
  `hardware_buttons` and `rotation`. Fleet requires an enabled hinge, a
  positive hinge count and a valid second display or display region before
  reporting `foldable`. The model name alone is insufficient. Location,
  multi-touch and emulator events depend on a controller, agent or console.
- Demo devices use a synthetic inventory. Do not infer production coverage
  from their reports.

A feature such as `logs` describes device support. Access to live logs,
capture and other operations is checked separately. The feature names do
not describe a complete list of what a connected session can do.

## Connection identity

The hub may welcome the same Mac with exactly the same ID and name after
a disconnect. Treat that welcome as a fresh connection. Check any captured
session or membership authority against the live connection before acting.
Checks created while offline must remain invalid.

Use `HostActions::link_status_changed` to receive the first `Connecting`
and every subsequent transition in order. It runs on the connector task
and must return promptly. `Connector::subscribe` uses a watch channel for
current status. Slow subscribers can miss intervening changes. Do not use
that snapshot to authorize delayed work.

## One owner per circuit

Implement [DeviceAgent](../Core/crates/tether-hub-link/src/agent.rs) with a
fresh owner per circuit. The [Mac adapter](../Core/crates/tether-device-agent/src/agent.rs)
checks local device identity and ownership independently of hub admission.

1. Reserve the exact provider device in `claim`. A configured pool lease
   starts at circuit dispatch and can end before the provider deadline.
   Complete any preparation
   necessary for the reservation within ten seconds. A stopped virtual
   device can remain stopped until a separately authorized boot. Advertise
   slow provisioning through the worker lifecycle before offering capacity.
2. Before granting control, verify the current owner and generation. Use
   typed waiting reasons for temporary admission pressure. An absent or
   incompatible device must never silently move a pinned target.
3. Renew only the same live owner. The connector checks every three
   seconds with a four-second renewal deadline. A provider needs its own
   expiry and cleanup mechanism for host or process loss. A failed or
   expired renewal takes precedence over buffered commands. Provider
   deadlines are exclusive. The connector checks before and after polling
   work and discards late results, including claim and release replies.
   A provider call that already dispatched may still have side effects.
4. Enforce the provider's operation allowlist and local approvals at
   execution. Check cancellation before dispatch. Stop pending work on
   cancellation. Do not replay a dispatched operation after losing its
   reply. Withhold private reads when ownership changes.
5. Release only resources belonging to the original owner. Cleanup must
   tolerate a refused, interrupted or partially prepared claim. The
   connector dispatches release once per circuit and waits up to five
   seconds for an explicit release before sending confirmation. A timeout
   ends the wait. The cleanup task can continue while the runtime lives.
   If the peer stops reading, control replies time out after five seconds
   and device replies and Watch frame writes after fifteen seconds. Watch
   traffic cannot extend the five-minute idle window. Partial writes close
   the circuit without replay or a successful release acknowledgement.
   Device shutdown and disposal may finish later. Keep uncertain resources
   quarantined and never delete a developer device.

## Transport bounds

Send at most 65,536 bytes per binary WebSocket message on a data
circuit in either direction. Split larger writes in order, without
inserting an empty message. Empty binary messages end the writing side.
Each peer checks both frame size and total message size after fragmentation.
A reader that pauses must eventually block its own sender, while unrelated
circuits on that connection continue to make progress.

These bounds apply to the outer transport. An inner Web Remote message
or an agent response may span many chunks. Control JSON can use 1 MiB
per message. On Watch, send a single PNG of at most 1 MiB per frame
within the negotiated dimensions. The viewer input limit is 128 bytes.
Keep the encoded WebSocket header separate from the payload budget.

## Verification

Run from Core with the repository build lock.

```sh
../Scripts/heavy.sh cargo test -p tether-core --lib conflicting_device_ids
../Scripts/heavy.sh cargo test -p tether-core --lib missing_provider
../Scripts/heavy.sh swift test --package-path ../Packages/TetherCore --filter DeviceIdentityTests
../Scripts/heavy.sh cargo test -p tether-hub-link agent::tests
../Scripts/heavy.sh cargo test -p tether-hub-link wire_size
../Scripts/heavy.sh cargo test -p tether-hub-link --lib -- inventory_limit report_limits
../Scripts/heavy.sh cargo test -p tether-hub --lib -- inventory_collision member_confirmation
../Scripts/heavy.sh cargo test -p tether-hub --test hub holds_back_a_mac
../Scripts/heavy.sh cargo test -p tether-hub --test library devices::
```

The in-memory agent tests use a paused clock. Hub integration tests use
real loopback sockets and a fake host. For live checks on a disposable guest, follow the
[device test instructions](../CONTRIBUTING.md#building). Additional providers still need independent proof
of owner expiry, cancellation of work that outlives a request, secret
isolation, restart recovery and successful disposal.
