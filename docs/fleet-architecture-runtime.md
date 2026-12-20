# 2. Runtime sequences and state machines

[Handbook](fleet-architecture.md) · [Previous — C4](fleet-architecture-c4.md) · [Next — data](fleet-architecture-data.md)

Read each sequence from top to bottom. Arrows show logical messages. The Mac dials
every host socket even when the hub initiates a logical request. State diagrams
summarize externally observable behavior. Only the connector and report diagrams
use the corresponding implementation's status names throughout.

## Join, publish and reconnect

```mermaid
sequenceDiagram
    participant M as Mac connector
    participant H as Hub control
    participant R as Live registry
    participant B as Browser
    M->>H: Open control socket with host credential
    M->>H: Hello(protocol, features)
    H->>R: Attach registered host to connection C1
    H-->>M: Welcome(host ID, features, policy)
    H-->>M: Members when negotiated
    M->>H: Devices(full snapshot)
    H->>R: set_devices(host, C1, snapshot)
    opt Load negotiated
        M->>H: Load every five seconds
    end
    B->>H: GET /api/fleet
    H-->>B: Member projection of current inventory
    Note over M,H: Socket closes or heartbeat expires
    H->>R: Disconnect C1 and withdraw live inventory
    M->>H: Reconnect and repeat handshake
    H->>R: Attach same registration to C2
    M->>H: Fresh snapshot
    H->>R: Publish new revisions
    Note over H,R: Late C1 cleanup cannot detach C2
```

The connection number belongs to the hub. The Mac's ID remains stable across
ordinary reconnects. In `tether-hub/src/control.rs`, `handle` passes both values
to the live registry. The membership roster and the inventory travel in opposite
directions. Treat each full snapshot as a replacement, including an empty one.

```mermaid
stateDiagram-v2
    [*] --> Connecting
    Connecting --> Connected: Welcome accepted
    Connecting --> Rejected: Explicit refusal
    Connecting --> Disconnected: Attempt lost
    Connected --> Disconnected: Socket or heartbeat lost
    Connected --> Rejected: Refusal
    Disconnected --> Connecting: Backoff elapsed
    Rejected --> Connecting: Rejection retry elapsed
    Connecting --> Stopped: Stop
    Connected --> Stopped: Stop
    Disconnected --> Stopped: Stop
    Rejected --> Stopped: Stop
    Stopped --> [*]
```

`Link::run` in `tether-hub-link/src/connector.rs` uses a jittered delay after a
rejection and backoff after a dropped connection. A welcome resets the failure
history used on the next drop. Stopping shuts down circuit tasks. Test transition
callbacks directly when an intermediate disconnect must invalidate authority.

## Pair, confirm and display

This is the first visit of a member on peers supporting session confirmation.
A previously paired browser can skip the code request. The page can use multiple
circuits, one for each forwarded connection.

```mermaid
sequenceDiagram
    actor U as Member
    participant B as Browser
    participant H as Hub
    participant M as Mac link and page server
    participant S as DeviceSessions
    U->>B: Open device
    B->>H: POST /api/hosts/{host}/pairing
    H->>M: StartPairing(request, member)
    M-->>H: PairingCode(request, code)
    H-->>B: Code for this member
    B->>H: Load host page and assets
    H-->>B: Hub-owned Web Remote
    loop Configuration and socket connections
        B->>H: Request host endpoint
        H->>M: OpenCircuit(id)
        M->>H: Dial authenticated circuit
        H->>M: Forward allowed request
    end
    B->>M: Pair and select device via relay
    M->>S: Reserve local hold
    M->>H: Devices including member, device and session
    alt Current member and matching hold
        H-->>M: ConfirmedSessions snapshot
        M->>S: Confirm on current connection
        S-->>M: Access grant
        M-->>B: Paired stream via hub
    else Missing or stale confirmation
        S-->>M: Withhold access and expire unconfirmed hold
        M-->>B: No controlled view
    end
```

The fragment containing the code stays in the browser during page navigation.
The hub has already seen the code through pairing. Configuration passes through
the hub's JSON handling. The encrypted media path starts after pairing.

Look at `DeviceSessions+Confirmation.swift`. The key is the triple of device,
member and Mac session. A previously accepted triple missing from a current
confirmation snapshot loses its grant. A stale snapshot from an old link cannot
confirm a replacement. A waiting browser must still show this device when access
becomes available.

## Hold, resume and transfer

```mermaid
stateDiagram-v2
    [*] --> Free
    Free --> Pending: Eligible member requests hold
    Pending --> Held: Current confirmation
    Pending --> Draining: Timeout or withdrawal
    Free --> Held: Authorized direct or agent claim
    Held --> Waiting: Last member view closes
    Waiting --> Held: Same member resumes in grace
    Waiting --> Draining: Grace expires
    Waiting --> Handoff: Valid takeover of absence
    Held --> Handoff: Confirmed agent takeover or authorized transfer
    Held --> Draining: End, expiry or revocation
    Handoff --> Draining: Withdraw old access and reserve successor
    Draining --> Free: Cleaned up with no successor
    Draining --> Pending: Successor needs confirmation
    Draining --> Held: Cleared and authorized successor
    Draining --> Blocked: Unresolved work or cleanup failure
    Blocked --> Draining: Outstanding call returns or recovery succeeds
```

These are logical gates. A successor may already have a reservation while work
drains. The transition into a usable session requires both current authority
and completed cleanup. Some failures keep a device blocked for the manager's
lifetime. A persisted shutdown marker can require recovery across restarts.

### Race to reproduce in a test

| Moment | Action | Required observation |
| --- | --- | --- |
| A | Agent A holds the guest. A member opens the takeover dialog. | The agent remains the owner while the dialog is open. |
| B | A releases and B claims before the member confirms. | The old confirmation cannot take B's device. |
| C | The member observes B and confirms a fresh takeover. | Withdraw B's queued work and drain dispatched work. |
| D | B's socket finally closes. | Release targets B only. The member keeps the new session. |
| E | The member ends the session. | A guest started by the session chain shuts down. A previously running guest stays on. |

For a browser absence, repeat with the same member returning before confirmation.
The observation of absence has expired even if the device ID is unchanged.

## Claim, execute and release

```mermaid
sequenceDiagram
    participant C as Fleet client
    participant H as Hub device API
    participant Q as Hub reservation and queue
    participant M as Mac connector
    participant S as Mac device agent
    C->>H: GET /api/v1/devices
    H-->>C: Authorized keys and revisions
    C->>H: Upgrade for pinned key or candidate set
    H->>Q: Validate offers and reserve or wait
    alt Expired, withdrawn or stale offer
        Q-->>H: No eligible reservation
        H-->>C: Refuse or request fresh discovery
    else Eligible offer
        Q-->>H: Reservation on current host
        H->>M: OpenAgentCircuit(circuit, device)
        M->>H: Dial circuit
        M->>S: Claim exact virtual device for fresh owner
        alt Mac refuses admission
            S-->>M: Refusal or typed wait reason
            M-->>H: Claim result
            H-->>C: Refusal if still authorized
        else Claim succeeds
            M-->>H: Ready
            H->>H: Recheck credential, lease and connection
            H-->>C: Ready or Selected if still authorized
            C->>H: Tool request
            H->>M: Validated operation
            M->>S: Check owner and dispatch
            S-->>C: Result through connector and hub
        end
        M->>S: Release circuit owner on exit
    end
```

The client must wait for application readiness after upgrade. In
`http/devices.rs::relay`, the hub can convert a Mac's `Ready` into `Selected`
for automatic selection. Only the hub can authorize a candidate refresh. A client
that disconnects during claim can leave cleanup work on the Mac. The connector
arranges release even for an interrupted claim.

| Failure boundary | Safe client interpretation |
| --- | --- |
| Rejected before dispatch with explicit evidence | Refresh discovery or retry admission within the original budget. Respect a pinned target. |
| Dispatch possible, reply missing | Outcome unknown. Observe the selected device and current owner before deciding what to do. |
| Input delivered | The transport or backend accepted the action. Verify the expected UI effect independently. |
| Release timed out | Cleanup remains unconfirmed. A new claim must pass admission again. |

## Run, publish and expire

```mermaid
sequenceDiagram
    participant R as Runner
    participant H as Hub report API
    participant W as Watch relay
    participant V as Viewer
    R->>H: Create run with heartbeat requested
    H-->>R: Run ID and negotiated heartbeat
    opt Live sharing enabled
        R->>W: Publish run and slot
        V->>W: Join as signed-in viewer
        W-->>V: Transient frames and activity
    end
    loop While reporting
        R->>H: Heartbeat
        R->>H: Case result when available
        opt Shared image
            R->>H: Screenshot after case result
        end
    end
    alt Runner finishes
        R->>H: Terminal status and exit code
    else Heartbeat deadline passes
        H->>H: Mark report aborted
        R->>H: Late heartbeat or result
        H-->>R: Conflict
    end
    H->>W: Retire ended run feeds
    Note over R,H: Mac cleanup has its own lifecycle
```

```mermaid
stateDiagram-v2
    [*] --> running: Report created
    running --> running: Heartbeat or progress
    running --> passed: Exit zero and all cases passed or skipped
    running --> failed: Client reports failure
    running --> aborted: Client abort or hub expiry
    passed --> [*]
    failed --> [*]
    aborted --> [*]
```

`tether-hub/src/runs.rs::finish` checks a passing result. A failed product assertion
and a failed environment setup need different remediation. Inspect `failure_kind`,
`finished_by` and the exit code together. Terminal reports reject ordinary updates.
Run video has a separate bounded finalization window.

## Which timeout fired?

| Timer | Starts or resets on | Consequence |
| --- | --- | --- |
| Control silence, 45 s | Last traffic on control, with pings every 15 s | Host link lost and live availability withdrawn |
| Circuit claim, 10 s | Hub requests circuit | Pending circuit expires |
| Provider claim, 10 s | Connector starts provider claim | New control cannot be granted on a late claim |
| Member confirmation, 10 s | Unconfirmed hold begins | No access without current confirmation |
| Renewal, 3 s between checks, 20 s to answer | Active agent renewal loop | Failed renewal stops further work, including buffered requests |
| Member grace, default 5 min | Last member view closes | Resume window ends |
| Optional pool lifetime | Circuit dispatch | Hub closes agent connection regardless of renewal |
| Negotiated report deadline, 180 s | Creation or successful heartbeat | Hub aborts report and retires Watch |

The periodic renewal and a final ownership check on a read have different deadlines.
For a screenshot, UI tree or flow video operation, the reply waits for an additional
check bounded by the earlier of 20 seconds from that check and four seconds past
the operation's own deadline. A live Watch frame uses a separate three-second
budget including capture and confirmation. See `run_claimed` in the agent service.

The timers can overlap. Adding their durations does not give a useful end-to-end
timeout. For changes, use the [protocol](https://github.com/ldakhoa/tether/blob/main/Core/crates/tether-hub-link/src/protocol.rs),
[agent service](https://github.com/ldakhoa/tether/blob/main/Core/crates/tether-hub-link/src/agent.rs)
and [session guide](https://github.com/ldakhoa/tether/blob/main/docs/fleet-sessions.md).

Continue with [data model and persistence](fleet-architecture-data.md).
