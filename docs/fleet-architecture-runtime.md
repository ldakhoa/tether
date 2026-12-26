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

## Device Router

Fleet spreads device selection across the **client**, **hub** and **host**. The
client says which devices are interchangeable. The hub decides which eligible
request goes first. The host owns the device and checks permission to act.
Device Router is the name for this cooperation. There is no additional process
to start. A waiting ticket lasts only for the live request.

The [experimental iPhone worker](fleet-disposable-workers.md#experimental-single-use-iphone-worker)
joins as a `single_use` host. Its `x86sim` tag lets clients select it. Pool grants
control which agents see it. The adapter in `tether-fleet/src/workers/serve/x86sim`
binds one Fleet device ID to the directory it created. It cancels input when the
hold ends and verifies deletion before returning the slot. The next worker creates
a different simulator with a new ID.

### Who may choose a different device?

| Request | Who supplies the choices? | What can change while waiting? |
| --- | --- | --- |
| Flow pinned by `--session` or `--device` | The caller selects one target. Duplicate names require a session key. | Filters can reject that choice. They cannot redirect it. Pins exclude `--parallel` and `--queue-seconds`. |
| MCP `connect_device` with a single `sessionId` | The caller chooses one device from `list_devices`. Pass its revision when present. | Immediate by default. A revision and `waitSeconds` allow waiting for that exact offer, up to the hub's [longest wait](fleet-configuration.md#how-long-a-request-waits). |
| MCP with `alternatives` | The caller explicitly supplies a primary and up to three distinct alternatives from the same listing, each with a revision, plus `waitSeconds`. | The entire list must validate at submission. The hub tries the primary first, then list order. Use the **returned** `sessionId` for every action and disconnect. |
| Parallel flow | The runner filters and ranks candidates for each worker. Supply a build or a platform. | Without queueing it starts with free matches. With `--queue-seconds` it can wait on busy matches and negotiate automatic refresh. |

MCP alternatives describe **one** desired hold. Parallel execution can produce
several simultaneous holds. A worker can run several files on its selected
device. Other workers can pick up files that have not started. Selection alone
never authorizes running a started file again.

### Two Macs and four simulators

Suppose build 42 is an iOS simulator build and the directory contains two
independent runnable files. Use a configured Fleet origin and Device control
credential as described in [Run on a fleet](flows.md#run-on-a-fleet).

```sh
tether-fleet flow run ./flows --build 42 --parallel 2 --queue-seconds 60 --admission-timeout 90 --no-record
```

1. **Hub visibility.** The hub checks the credential and current pool grants
   against the Mac token IDs and host modes. Only opted-in, eligible virtual
   devices enter the automation listing. The caller cannot recover an excluded
   device by supplying a known key. Each offer has an opaque `sessionId` and
   a revision identifying the observed version of that offer.
2. **Client filtering.** `select_devices` validates identities, excludes targets
   already assigned elsewhere and applies platform, kind, model, OS and required
   capabilities. Parallel selection skips hidden rows and considers booted or
   shut-down guests. Queued selection requires revisions and can include busy
   devices. A capability describes support. It cannot grant approval.
3. **Client ranking.** Suppose the remaining rows in discovery order are A0,
   A1 on Mac A and B2, B3 on Mac B, all busy, booted and otherwise equal.
   `rank_parallel` picks A0 first. B2 comes next because A already has one
   assignment. The remaining order is A1, B3. The short labels identify rows
   in this example only.
4. **Client grouping.** `group_queued` fixes the first two primaries and
   distributes alternatives across workers, balancing list lengths and Mac
   coverage. Worker 1 submits **A0 then B3**. Worker 2 submits **B2 then A1**.
   Neither competes for the other's tickets. If only Mac B frees two devices,
   both workers still have a way forward.

The diagram follows worker 1. Mac A stays busy while B3 becomes free and stays booted.
Messages to a Mac use its existing outbound link. The second worker keeps
its independent group.

```mermaid
sequenceDiagram
    participant C as Flow client
    participant H as Hub
    participant A as Mac A
    participant B as Mac B
    A->>H: Report A0 and A1 busy
    B->>H: Report B2 and B3 busy
    C->>H: List devices with control token
    H->>H: Filter by host access and pool policy
    H-->>C: Authorized offers and revisions
    C->>C: Filter for build 42 and rank across Macs
    C->>H: Worker 1 accepts A0 or B3 with revisions
    H->>H: Check revisions and queue eligible tickets
    B->>H: B3 becomes free
    H->>H: Reserve B3 and cancel sibling A0 ticket
    H->>H: Recheck deadline and current offer
    H->>B: OpenAgentCircuit for B3
    B->>H: Dial circuit
    B->>B: Check admission and claim exact guest
    B-->>H: Ready
    H->>H: Recheck token and lease
    H-->>C: Selected B3 with revision and power state
    C->>C: Verify winner against submitted choices
    C->>H: Request install of build 42
    H->>B: Transfer compatible build
    alt Mac approves installation
        B-->>H: Install succeeded
        H-->>C: Ready for steps
        C->>H: Execute next flow on B3
        H->>B: Dispatch steps under the same owner
        B-->>C: Results via hub
    else Mac declines
        B-->>C: Refusal via hub and no install
    end
    C->>H: End worker connection
    H->>B: End circuit
    B->>B: Release owner and drain remaining work
```

The reservation cancels only worker 1's sibling tickets. It does not free
the device held by someone else on A. Only after the client confirms the
selection may another waiting worker discover an unused alternative. A lost
selection reply leaves those candidates unavailable for reuse within the run.
The Mac's `Ready` confirms a claim. Installation still needs local permission.
B3 was already running, so an ordinary release leaves it running.

### Ranking and deadlines

`rank_parallel` compares fields in order. Prefer a free row, then a Mac below
its limit, then a row that avoids a cold start behind another start, then avoid
overloaded pressure, then prefer a booted guest, fewer prior assignments on the
same host, and finally lower pressure (calm, unknown, busy, overloaded).
Discovery order breaks remaining ties. The assignment count changes after
each pick. A single sort by CPU would produce different groups.

* **Immediate parallel flows.** Before the first grant, an explicit admission
  wait or reservation conflict can lead to an unused match. Workers share up
  to one spare per worker, then each can refresh once within its deadline.
  Empty initial inventory fails immediately. A lost reply stops the attempt.
* **Queued parallel flows.** Opt in with whole seconds within the admission timeout, up to
  the hub's longest wait. The worker count is bounded by parallelism, runnable files and
  candidates. If discovery initially finds none, the runner polls once a
  second within the original queue budget. Each worker initially submits up
  to four distinct offers.
  `Tether-Automatic-Queue: 1` lets the hub discard stale offers at submission
  while retaining the order of survivors. Malformed or duplicate entries
  invalidate the request. Explicit MCP lists require every offer to be current.
* **Refresh.** An automatic worker can fill unused slots through
  `Tether-Queue-Refresh` while keeping existing tickets. With
  `Tether-Queue-Idle`, after four slots it can probe up to four additional
  idle candidates for immediate reservation. Probes never queue or jump
  earlier waiters. Explicit MCP alternatives and pins do not opt in.
* **Fairness.** Waiting tickets count toward 32 per Mac and four per account
  on that Mac across tokens. After a queued grant, that account's remaining
  requests for the device rotate behind other waiting accounts. An unrelated
  idle device can still proceed. If every applicable queue is full, admission
  fails immediately.

In the example, discovery and connection setup consume part of the 60 seconds.
The client passes the remainder in `Tether-Queue-Remaining-Ms`. The hub counts
from receipt through dispatch, including authorization and upgrade. Proxy transit
is outside that relative countdown. Dispatch at second 59 can still receive a
reply after second 60. The runner separately bounds waiting for the queued reply
by the earlier of the admission deadline and 25 seconds past queue expiry.
Here that is second 85. The 90-second admission budget includes local preboot
checks. It does not interrupt an already dispatched boot, install or step.

### The last safe point to switch

A **reservation** is a hub decision. **Dispatch** sends the circuit request
to the Mac. This distinction determines which recovery is safe.

| Observation | Allowed response |
| --- | --- |
| All automatic offers vanish before dispatch | Only an explicit `queue_invalidated` allows replacing the entire group. Rediscover within the original deadline, reapply filters, skip other workers' targets and require a fresh revision for a previously submitted ID. |
| A flexible reservation loses its host, encounters load pressure or cannot enter the transport queue before dispatch | `AgentLease::open_selected` can try an unused, immediately reservable original alternative. It rechecks the revision and deadline and respects earlier tickets. It never requeues the group here. |
| Hub has dispatched the circuit request | The hub cannot switch to another Mac. The first Mac might already hold the guest. A denial, lost reply or uncertain release cannot authorize replay. |
| After a grant the Mac explicitly says to wait before boot | Confirm release and retry the same target if the budget allows. A missing boot reply does not prove that boot never started. |

For example, if B3 disappears **before** dispatch and A0 is now free with
the same revision and no earlier waiter, the hub can reserve A0. If B3 disappears
**after** dispatch, inspect ownership and cleanup on B before deciding what to
do next. Repeating an install or tap could act twice or touch a second device.

### Debugging a routing decision

| Symptom | First check |
| --- | --- |
| A Mac appears in the dashboard but the job never considers it | Compare the device token's listing with host opt-in, pool mode and grants, then check build family, visibility and required capabilities. |
| A working primary is rejected together with a stale alternative | Check whether MCP submitted an explicit list. Rediscover and review every revision together. |
| A free simulator did not win | Check earlier tickets, assignment to another worker, fresh host pressure and the revision at dispatch. A dashboard poll can be older than the queue decision. |
| The queue expired while the Mac was still answering | Compare dispatch time with the queue and admission deadlines. Check local ownership before retrying. |

Paths below start at `Core/crates/`. Follow the client first, then the hub,
then the host.

| Decision | Implementation and regression coverage |
| --- | --- |
| Ranking and disjoint groups | `tether-fleet-client/src/flow/fleet.rs` contains `select_devices`, `rank_parallel`, `group_queued` and `queued_workers_can_both_use_supply_released_on_either_mac`. That test supplies the four rows above. |
| Worker lifetime | `tether-fleet-client/src/flow/runner/fleet.rs` and its `fleet/admission_tests.rs` cover first claim, preboot deadlines and a dispatched boot. |
| Explicit MCP choices | `tether-fleet-client/src/fleet_mcp/devices.rs` validates `alternatives` and handles `open_any`. See [Device control](fleet-device-control.md#hold-a-device-from-an-agent-discovery-queueing-and-release). |
| Selection and dispatch | `tether-hub/src/http/devices.rs` validates `choices` and relays the grant. `tether-hub/src/fleet/queue.rs` implements `WaitGroup` and `open_selected`. See `lost_revision_after_dispatch_never_authorizes_automatic_rediscovery` and `revoked_device_token_cannot_receive_a_late_automatic_grant` in `tether-hub/tests/library/devices.rs`. |
| Local ownership and approval | `tether-hub-link/src/agent.rs` and `tether-device-agent/src/agent.rs` handle claim, installation and release. Continue with the [single-circuit trace](#claim-execute-and-release). |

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
