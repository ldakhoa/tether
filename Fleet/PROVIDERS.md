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

Keep provider credentials, filesystem paths and raw errors inside the
adapter. Publish only client-safe names, identifiers, capability flags,
operation results and refusal messages. The protocol carries arbitrary
strings and cannot sanitize secrets on behalf of an adapter. Test a
synthetic secret against inventory, replies, reports and logs before
enabling another provider.

## One owner per circuit

Implement [DeviceAgent](../Core/crates/tether-hub-link/src/agent.rs) with a
fresh owner per circuit. The [Mac adapter](../Core/crates/tether-ffi/src/hub_link/agent.rs)
checks local device identity and ownership independently of hub admission.

1. Reserve the exact provider device in `claim`. Complete any preparation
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

## Verification

Run from Core with the repository build lock.

```sh
../Scripts/heavy.sh cargo test -p tether-hub-link agent::tests
../Scripts/heavy.sh cargo test -p tether-hub --test library devices::
```

The in-memory agent tests use a paused clock. Hub integration tests use
real loopback sockets and a fake host. See [the release gates](READINESS.md)
for actual device runs. Additional providers still need independent proof
of owner expiry, cancellation of work that outlives a request, secret
isolation, restart recovery and successful disposal.
