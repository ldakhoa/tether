# 1. Fleet architecture in four views

[Handbook](fleet-architecture.md) · [Next — runtime](fleet-architecture-runtime.md)

Read these C4 views from the outside in. Each view changes the unit of detail.
A container here means a separately running application or data store. The Rust
connector and Swift session manager run inside a Mac host process. Only the hub
has an optional deployment as a Linux container image.

## Level 1 — System context

```mermaid
flowchart LR
    Member["Person · developer or QA"] -->|Open, control, review| Fleet["System · Tether Fleet"]
    Viewer["Person · viewer"] -->|Read results and Watch| Fleet
    Operator["Person · operator"] -->|Enroll Macs and maintain state| Fleet
    CI["External system · CI or agent"] -->|Run flows and report results| Fleet
    Fleet -->|Operate selected devices| Platform["Platform · Apple and Android device services"]
    Fleet -->|Deliver review events| Receiver["External system · approved HTTPS receiver"]
```

The team trusts the operator with the code the browser runs, enrollment, credentials
and shared artifacts. A joined host supplies inventory and performs actions within
its own registration. Its access to the hub does not confer a team account. A person
viewing a Watch feed cannot send input. CI needs explicit grants for device control
and reporting. The host account is a separate trust boundary because a simulator
build can run with that user's privileges.

## Level 2 — Containers and connections

```mermaid
flowchart TB
    subgraph Clients["User and automation environments"]
        Browser["Browser · dashboard and Web Remote"]
        Driver["CI or coding agent"]
        Runner["tether-fleet or tether · CLI, MCP, flows"]
        Driver -->|Arguments or stdio| Runner
    end
    subgraph Service["Operator environment"]
        Edge["HTTPS reverse proxy"]
        Hub["tether-hub or tether hub · Rust"]
        State[("Private JSON and policy files")]
        DB[("SQLite · hub.sqlite3")]
        Files[("Library files")]
        Edge -->|HTTP and upgraded sockets| Hub
        Hub --> State
        Hub --> DB
        Hub --> Files
    end
    subgraph Host["Each joined Mac"]
        Mac["Tether.app or tether-daemon · Swift and Rust"]
        Local["Local tether or MCP client"]
        Devices["Platform backends and guests"]
        Private[("Mac state and worker directories")]
        Local -->|Local socket when enabled| Mac
        Mac --> Devices
        Mac --> Private
    end
    Browser -->|HTTPS and WSS| Edge
    Runner -->|HTTPS and WSS| Edge
    Mac -->|Opens control and circuit sockets| Edge
    Hub -->|Outbound HTTPS| Hook["Approved review receiver"]
```

The arrows into the proxy show connection initiation. A request can travel back
over a Mac-initiated connection. In a loopback demo the clients connect straight
to the hub. The hub never needs to dial an office Mac's private address.

| Connection | What crosses it | Where to inspect it |
| --- | --- | --- |
| Dashboard → hub | Member requests, inventory, builds, reports | Hub `web/`, `src/http.rs` and `src/http/library.rs` |
| Web Remote → Mac via hub | Hub-served assets, sanitized configuration, then paired encrypted input and media | Hub `http.rs`, link `connector.rs::splice`, Mac page server |
| Runner → hub → Mac | Authorized device requests, results and optional live frames | Hub `http/devices.rs`, link `agent.rs`, Mac `hub_link/agent.rs` |
| Mac → hub control | Hello, inventory, load, pairing replies, session changes and circuit requests in the reverse direction | Link `protocol.rs` and hub `control.rs` |
| Runner → hub → Watch viewer | Published frames and activity, separate from the paired Web Remote stream | Client `flow/live.rs` and hub `http/watch.rs` |
| Hub → receiver | Review transition delivery with bounded retries | Hub `webhooks/delivery.rs` |

## Level 3 — Hub components

The following names refer to [tether-hub/src](https://github.com/ldakhoa/tether/tree/main/Core/crates/tether-hub/src).
`Hub::start` builds the service. `Shared` connects its handlers to current state.

```mermaid
flowchart TB
    Listener["lib.rs · listener and connection permits"] --> HTTP["http.rs · route and validate"]
    HTTP --> Auth["origin, proxy, accounts · caller identity"]
    HTTP --> Control["control.rs · host WebSocket"]
    HTTP --> Agent["http/devices · selection, inspection, relay"]
    HTTP --> Page["page and webpage · browser assets"]
    HTTP --> Library["http/library · builds, reviews and runs"]
    HTTP --> Watch["http/watch · publishers and viewers"]
    Control --> Shared["fleet.rs · Shared and LiveHost"]
    Agent --> Shared
    Agent --> Queue["fleet/queue and fleet/pools · admission"]
    Queue --> Shared
    Shared --> Store["store.rs · roster and sign-ins"]
    Shared --> History["history.rs · SQLite access"]
    Library --> History
    Library --> Disk["library directory"]
    Maintenance["lib.rs · maintenance task"] --> Shared
    Maintenance --> History
    Maintenance --> Watch
    Delivery["webhooks/delivery · delivery task"] --> History
```

Lines indicate primary dependencies. Authorization also applies inside handlers.
For example, the relay checks permissions again after a delayed claim. The queue
and pool modules extend the hub's selection logic. They share live host state.

* **Startup** loads the web root, opens private state, binds status and network
  listeners and initializes services. An unusable explicit web root fails startup.
* **Request lifetime** includes any upgraded socket. The connection permit moves
  with that connection. Dropping it after HTTP headers would undercount streams.
* **Background work** refreshes the roster and sweeps live state on a nominal
  one-second tick. Every ten ticks the hub expires reports and reconciles Watch.
  History writes run in blocking work. An overloaded disk can delay progress.
* **Shutdown** cancels tasks. Live circuit and queue state cannot be recovered
  from the database. A durable report may need to expire after restart.

## Level 3 — Mac components

```mermaid
flowchart TB
    Composition["FleetHost or daemon composition"] --> HS["HostSessions · shared sessions and load"]
    Composition --> Link["HubLink · Swift callbacks"]
    Link <--> FFI["tether-ffi · UniFFI adapters"]
    FFI <--> Connector["tether-hub-link · outbound connector"]
    Connector -->|Page circuit| Server["RemoteControlServer and HostClientSession"]
    Connector -->|Agent circuit| Agent["RemoteAgent and pinned ToolSession"]
    Server --> Sessions["DeviceSessions · holder, admission, work and cleanup"]
    Agent -->|Lease callbacks| Sessions
    HS --> Sessions
    Local["Local tools"] --> HS
    Sessions --> Registry["DeviceRegistry · exact device and backend"]
    Registry --> Backend["Simulator, emulator or eligible browser device"]
```

The session manager coordinates access. Individual media and tool implementations
use their device backend directly once authorized. The app and daemon supply
different enrollment, UI and approval mechanisms. Only the daemon provisions
disposable workers. A separate browser session manager for the same registry would
break mutual exclusion with agents.

## Level 4 — Code behind a device claim

Zoom into [the Mac agent adapter](https://github.com/ldakhoa/tether/blob/main/Core/crates/tether-ffi/src/hub_link/agent.rs).
This view shows responsibilities and object relationships, including trait
implementations. It omits unrelated methods and Rust ownership wrappers.

```mermaid
classDiagram
    class DeviceAgent {
        <<interface>>
        claim()
        renew()
        call()
        install()
        release()
    }
    class RemoteAgent {
        lease
        tools
        session
        claim()
        renew()
        release()
    }
    class Lease {
        device
        owner
        access()
        begin_start()
        end_start()
    }
    class ToolSession {
        pin_virtual_device()
    }
    class ToolHost {
        registry
        holds
    }
    class FfiHubLinkHost {
        <<interface>>
    }
    DeviceAgent <|.. RemoteAgent
    RemoteAgent --> Lease : exact owner
    RemoteAgent --> ToolSession : pinned calls
    RemoteAgent --> ToolHost : registry checks
    ToolSession --> Lease : holds adapter
    Lease --> FfiHubLinkHost : Swift callback
```

1. `open` requires host hold support, makes a fresh `AgentClient` and uses its ID as
   the owner. The device is already chosen. The client cannot redirect later calls
   by changing an argument.
2. `ToolSession::pin_virtual_device` binds the device and lease to the tool session.
   `RemoteAgent::claim` asks the registry for an exact virtual match before
   requesting `FfiAgentRequest::Claim` through `Lease::access`.
3. Renewal uses the same lease. A successful lookup alone cannot renew a different
   owner's session. When reviewing a change, trace every early return after claim
   to the connector's release path in `tether-hub-link/src/agent.rs`.
4. To investigate a mismatch between a selected row and a local action, compare
   discovery revision, the circuit's device, the lease owner and the Mac's session
   identity in a synthetic test. Display names cannot establish equality.

## Extending a boundary

| Intended change | First component | Other contracts to check |
| --- | --- | --- |
| Adjust sorting or display wording | Dashboard view model and React view | Fallback controller, keyboard focus and filters |
| Add an inventory field | Provider and link summary | Optional decoding, duplicate handling, revision rules, both projections |
| Add a privileged action | Mac backend and session policy | Tool schema, hub relay, both clients, cleanup and audit visibility |
| Store a new artifact | Library and history | Quotas, ownership, migration, deletion triggers, backup and restore |
| Add another host implementation | `HostActions` and `DeviceAgent` | [Provider contract](https://github.com/ldakhoa/tether/blob/main/Fleet/PROVIDERS.md), deadlines, exact IDs and transition callbacks |

Continue with [runtime sequences and state machines](fleet-architecture-runtime.md).
