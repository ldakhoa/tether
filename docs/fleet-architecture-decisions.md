# 5. Fleet architecture decision records

[Handbook](fleet-architecture.md) · [Previous — deployment](fleet-architecture-operations.md)

**Status for ADR-001 through ADR-009: implemented, documented retrospectively.**
Each record describes observable behavior in the handbook's source revision.
The reasoning and alternatives are engineering analysis reconstructed from that
behavior. They do not assert that a particular proposal was discussed or rejected.
The revisit conditions are suggestions for future design reviews.

| Record | Decision | Review when changing |
| --- | --- | --- |
| [001](#adr-001-one-active-hub-per-fleet) | One active hub | Availability, replicas, routing |
| [002](#adr-002-macs-open-the-connections) | Outbound Mac links | Transport, proxies, reconnects |
| [003](#adr-003-the-mac-enforces-device-ownership) | Local ownership | Takeover, cancellation, cleanup |
| [004](#adr-004-separate-identity-from-freshness) | Stable key plus revision | Scheduling, filtering, rediscovery |
| [005](#adr-005-the-hub-owns-the-browser-origin) | Hub-owned web assets | Browser features, downloads, pairing |
| [006](#adr-006-negotiate-optional-behavior) | Explicit feature negotiation | Mixed versions and protocol extensions |
| [007](#adr-007-separate-durable-state-by-lifetime) | JSON, SQLite, files and memory | Migrations, backup, retention |
| [008](#adr-008-separate-control-reporting-and-viewing) | Separate grants and lifetimes | MCP, CI, Watch, recording |
| [009](#adr-009-reserve-disposable-capacity-on-the-mac) | Generation-specific worker slots | Provisioning, crash recovery |

## ADR-001 One active hub per fleet

**Context.** A device reservation, a host connection and a waiting client must
refer to the same current state. A host can disconnect during any of them.

**Decision.** One running hub locks the private state directory. It keeps active
hosts, circuit waiters, queues and Watch feeds in process. It persists the roster,
history and library separately. Device work runs on the Macs.

**Trade-off.** A single coordinator can match a circuit to a live socket without
distributed consensus. Its outage interrupts fleet-wide coordination. Adding
stateless HTTP replicas would require a way to find the socket owner and serialize
competing grants across processes. A shared database alone cannot provide that.

**Revisit when** measured hub limits or recovery objectives require failover.
Before changing topology, demonstrate how a partitioned former coordinator loses
authority and how clients reject stale offers.

**Evidence.** Hub `lib.rs::Hub`, `fleet.rs::Shared`, `store.rs::StateDir` and
[deployment constraints](fleet-architecture-operations.md#choose-a-topology).

## ADR-002 Macs open the connections

**Context.** A developer Mac may sit behind a firewall or change networks. Long
streams and large transfers must coexist with small control messages.

**Decision.** The Mac opens an authenticated control WebSocket and separate
authenticated circuits on demand. The hub requests a circuit by ID. A pending
circuit has a limited lifetime and belongs to the live registration.

**Trade-off.** The operator can expose one service origin and keep hosts private.
Each data connection adds a handshake, a socket and a timeout to diagnose.
Multiplexing all data on one socket could reduce connections but would require
fair scheduling, per-stream backpressure, cancellation and independent shutdown.

**Revisit when** circuit setup dominates first-frame latency or connection limits
bind before bandwidth or guest capacity. Compare identical loads and deliberately
stall one consumer while measuring control responsiveness.

**Evidence.** Link `protocol.rs`, `connector.rs::open_circuit`, `byte_stream.rs`
and hub `fleet.rs::claim_circuit`.

## ADR-003 The Mac enforces device ownership

**Context.** A browser, local agent and Fleet agent can touch the same backend.
The hub cannot observe exactly when a boot or recording has finished locally.

**Decision.** Use one Mac session manager across entry points. The hub checks
the caller and reserves a target. The Mac checks the actual owner, admission,
approvals and cleanup. Modern member holds require control-link confirmation.

**Trade-off.** A hub-only lock would miss local callers. Local enforcement can
delay reuse after an apparent disconnect. An unresolved operation or failed
shutdown may quarantine a guest. That delay protects the next holder from
work or media left by the previous session.

**Revisit when** introducing a host that delegates work to another machine.
Identify the process that can enforce cancellation at the device and prove
that delayed release from owner A cannot affect owner B.

**Evidence.** `HostSessions.swift`, `DeviceSessions+Work.swift`,
`DeviceSessions+Confirmation.swift` and the [handoff race](fleet-architecture-runtime.md#race-to-reproduce-in-a-test).

## ADR-004 Separate identity from freshness

**Context.** Several Macs may report the same guest name or local ID. A Mac can
rejoin with the same registration after its guest inventory changes.

**Decision.** Derive a stable device API key from host and local device identity.
Bind claims to an offer revision and bind live work to a distinct session owner.
Preserve exact provider IDs. Reject ambiguous inventory.

**Trade-off.** Stable keys support reconciliation. Revision checks require clients
to handle stale discovery explicitly. Matching by display name or automatically
substituting another guest would make a pinned action unpredictable. Treating
every power transition as replacement would also invalidate normal boots.

**Revisit when** introducing migratable guests or a provider whose IDs are reused.
Define the provider's generation boundary and test withdrawal, collision,
reappearance and delayed work on the old revision.

**Evidence.** Hub `http/devices.rs::targets`, `fleet.rs::refresh_agent_revisions`,
`fleet/queue.rs` and [provider requirements](https://github.com/ldakhoa/tether/blob/main/Fleet/PROVIDERS.md).

## ADR-005 The hub owns the browser origin

**Context.** All Mac pages share the same web origin. A joined Mac supplies data
that a browser will use alongside credentials and state for other hosts.

**Decision.** Serve scripts and styles from the hub's web root. Restrict proxying
to the permitted endpoints. Re-emit configuration as JSON and downloads as
attachments. Scope browser storage to the host address and identity.

**Trade-off.** The hub operator must deploy compatible assets, and an updated
Mac cannot independently ship new scripts to that origin. Letting each Mac
serve arbitrary pages would give its code the team's shared origin. The paired
transport protects stream contents in transit, while the operator still controls
the page and pairing path.

**Revisit when** supporting a new forwarded resource type. Specify content type,
headers, size, browser interpretation and authorization before enabling it.
Test with a synthetic host attempting to supply active content.

**Evidence.** Hub `http.rs`, `webpage.rs`, `tests/proxy.rs` and
[security boundaries](https://github.com/ldakhoa/tether/blob/main/docs/fleet-security.md).

## ADR-006 Negotiate optional behavior

**Context.** Operators upgrade the hub, Mac app, daemon, browser bundle and CLI
at different times. A peer can support one optional feature without another.

**Decision.** Check the base link protocol and exchange named features through
Hello and Welcome. Send optional messages only when supported. Use the separate
Web Remote protocol and report negotiation for their respective features.

**Trade-off.** Mixed releases can continue operating. Each new feature needs
explicit semantics for an absent capability, an omitted field and an obsolete
peer. A single global release comparison could incorrectly infer support for
behavior implemented in a different component.

**Revisit when** a safe fallback is impossible. Document the minimum peer
contract, refuse the unsupported operation and test both directions of a mixed
upgrade before changing the base protocol.

**Evidence.** Link `protocol.rs::HostMessage` and `HubMessage`, hub
`fleet.rs::HostFeatures` and [Mac compatibility](https://github.com/ldakhoa/tether/blob/main/docs/fleet-macs.md#macs-and-hubs-of-different-versions).

## ADR-007 Separate durable state by lifetime

**Context.** Registration commands can run beside the service. Reports need
relational queries, and large binaries have different storage and deletion costs.

**Decision.** Store registration and sign-ins in private JSON files, relational
history and metadata in SQLite, and large assets in the library directory.
Persist pending file discards through SQL triggers. Reconstruct live coordination
from fresh connections.

**Trade-off.** A self-hosted installation can back up one directory without a
separate database service. A transaction cannot atomically commit an external
file operation and the entire roster. Restore the full snapshot and verify
access, downloads and pending deliveries together. An external object store
would require explicit consistency and lifecycle rules of its own.

**Revisit when** measured write contention, backup time or artifact volume makes
the current layout inadequate. Preserve the distinction between durable records
and live authority in any migration.

**Evidence.** Hub `history.rs::MIGRATIONS`, `library.rs::discard` and
[the deletion sequence](fleet-architecture-data.md#independent-tables-and-file-cleanup).

## ADR-008 Separate control, reporting and viewing

**Context.** A CI job may drive a guest, upload a result and share progress with
people who should never send input. Each connection can fail independently.

**Decision.** Separate Device control and Build write credentials. Use opt-in MCP
features, separate publication and viewer routes, and independent report and lease
deadlines. Keep Watch transient. Explicitly shared images and videos are durable.

**Trade-off.** Jobs must configure multiple grants and diagnose multiple liveness
signals. A failed reporting service can leave work running. A viewer cannot infer
control from possession of a feed link. Treating a report heartbeat as a lease
would allow an active reporter to retain a guest after control had disappeared.

**Revisit when** adding collaborative control or a new artifact. Model publisher,
viewer, controller, retention and revocation separately. Test that closing a
viewer affects neither ownership nor report completion.

**Evidence.** Hub `runs.rs::expire_reports`, `http/watch.rs`,
`http/devices.rs::relay` and [the timeout table](fleet-architecture-runtime.md#which-timeout-fired).

## ADR-009 Reserve disposable capacity on the Mac

**Context.** Several daemon processes can provision guests on one Mac. A process
can die between slot reservation, guest creation and inventory publication.

**Decision.** Participating workers reserve numbered slots locally. Bind each
reservation to a generation and filesystem identities. Keep the marker until
retirement is confirmed. Advertise a fresh ID for a replacement.

**Trade-off.** A hub count of visible guests would miss provisioning work and
disconnected workers. Local reservations cover those gaps but can leave a slot
unavailable after a crash. Recovery requires evidence that the original guest
has retired. Hub pool permissions remain a separate control.

**Revisit when** workers span accounts, filesystems or physical hosts. Define who
can prove retirement when a process disappears before enabling automatic reuse.

**Evidence.** Daemon `FleetWorkerPool.swift`, `FleetWorkerRoot.swift`,
`FleetWorkerCapacity.swift` and [worker recovery](https://github.com/ldakhoa/tether/blob/main/docs/fleet-disposable-workers.md).

## Recording the next decision

Give a proposed change a new number and a descriptive title. State its status,
the observed problem, measurable constraints, options considered, chosen behavior
and consequences. Name the compatibility and rollback strategy. Link the owning
code, a test that would fail if the invariant broke, and any superseded record.
Update the corresponding diagrams when the change ships. Preserve the earlier
record so future maintainers can see which assumption changed.

[Return to the handbook](fleet-architecture.md)
