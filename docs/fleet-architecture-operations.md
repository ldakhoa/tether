# 4. Deploying and sizing Fleet

[Handbook](fleet-architecture.md) · [Previous — data](fleet-architecture-data.md) · [Next — decisions](fleet-architecture-decisions.md)

The deployment unit is one running hub with its private state directory, plus
one or more independently enrolled Mac hosts. Compute capacity can grow by adding
Macs. The hub still handles authentication, connection relay, shared artifacts and
live coordination for that fleet.

## Choose a topology

| Topology | Placement | Failure domain |
| --- | --- | --- |
| Local demo | `tether hub serve --join --demo` on loopback with private state | One command manages both processes. Stopping it removes the whole demo. |
| One team Mac | HTTPS proxy, hub and daemon on one Mac, with separate state directories | A reboot or resource spike can affect hosting and every guest together. |
| Dedicated hub | Linux or macOS hub behind HTTPS, with Macs dialing outward | A failed Mac removes its own capacity. Hub or proxy loss affects every client. |
| Dedicated automation | Shared hub plus agents-only Macs or single-use workers in a restricted pool | A job consumes dedicated capacity. Hub, network and storage remain shared. |

### One Mac

```mermaid
flowchart LR
    subgraph Laptop["One development Mac"]
        Browser["Browser"] -->|Loopback| Hub["tether hub serve --join"]
        Hub -->|Starts and stops| Daemon["tether-daemon"]
        Daemon -->|Control and circuits| Hub
        Hub --> HubDir[("Hub state")]
        Daemon --> MacDir[("Mac state")]
        Daemon --> Demo["Demo devices"]
        Tool["Local CLI"] -->|Private socket| Daemon
    end
```

Start with the [isolated example](fleet-architecture.md#local-development).
The host token in `this-mac.token` belongs to the hub directory. An invitation
grants access to the team. Keep first-start output private. Before using unattended
service logs for a team deployment, initialize an administrator as described in
[Operations](https://github.com/ldakhoa/tether/blob/main/docs/fleet-operations.md).

### Dedicated hub with multiple Macs

```mermaid
flowchart TB
    Browser["Team browsers"] -->|HTTPS and WSS| Proxy
    CI["CI runners"] -->|HTTPS and WSS| Proxy
    subgraph Service["Service network"]
        Proxy["TLS proxy · public origin"] -->|Private listener| Hub["One active Fleet hub"]
        Hub --> Volume[("Persistent hub state")]
        Hub --> Assets["Matching dashboard and Web Remote assets"]
    end
    subgraph A["Developer Mac"]
        App["Tether.app"] -->|Outbound WSS| Proxy
        App --> Dev["Shared guests"]
    end
    subgraph B["Dedicated automation Mac"]
        Worker1["Daemon 1"] -->|Outbound WSS| Proxy
        Worker2["Daemon 2"] -->|Outbound WSS| Proxy
        Worker1 --> Pool["Local numbered worker slots"]
        Worker2 --> Pool
        Worker1 --> Guest1["Private guest 1"]
        Worker2 --> Guest2["Private guest 2"]
    end
    Hub -->|Optional HTTPS| Hooks["Approved webhook destinations"]
```

Each concurrent worker needs its own host credential and private state. The
numbered local pool coordinates participating daemons under a dedicated account.
The hub's device pool policy separately restricts which token IDs can select them.
If the deployment requires that policy, set `TETHER_HUB_REQUIRE_DEVICE_POOLS` so
an incomplete restore cannot silently broaden selection.

### Network and storage contracts

| Boundary | Deployment requirement | Validation |
| --- | --- | --- |
| Public address | Match `--public-origin` exactly, including any nonstandard port. Bind the hub privately behind the proxy. | `tether-fleet doctor hub --hub https://fleet.example.com` checks HTTPS reachability without credentials. |
| Reverse proxy | Preserve Host, Origin and socket upgrades. Trust forwarded addresses only from configured proxies. Allow long quiet streams and the chosen upload size. | Verify login, a Mac connection, a device frame, an upload and Watch independently. |
| Mac link | Permit outbound TLS to the hub. Support both `/hub/v1/control` and `/hub/v1/circuits/`. | An online Mac proves control works. Opening a device tests a separate circuit. |
| Client streams | Pass upgrades for Web Remote, device control, Watch publishers and viewers. | Test both publishing and receiving. A successful dashboard poll exercises neither. |
| Container | Persist `/var/lib/tether-hub`, writable by UID 65532. Set `TETHER_HUB_PUBLIC_ORIGIN`. The image listens on port 48640 internally. | Restart with the same volume and check registration and a synthetic build download. |
| Native hub | Keep state private, on a path short enough for the status socket. Build the combined web root. | Restart after asset changes. Confirm a paired page loads assets from the hub. |

Use the [container recipe](https://github.com/ldakhoa/tether/blob/main/docs/fleet-hub.md#in-a-container)
and [HTTPS configurations](https://github.com/ldakhoa/tether/blob/main/docs/fleet-operations.md#https)
for concrete launch files. A separate network or tunnel enabled on a Mac may
provide a direct path outside the hub. Include that path in access reviews.

## Capacity model

These are implementation limits at the handbook revision. They are ceilings,
not measured sustainable throughput. The [configuration reference](https://github.com/ldakhoa/tether/blob/main/docs/fleet-configuration.md)
covers changeable settings and fixed bounds.

| Resource | Scope and limit | Saturation signal |
| --- | --- | --- |
| Connections | 4,096 active hub connections, including upgraded sockets | New connections dropped even when devices are idle |
| Inventory | Up to 500 reported devices per Mac after identity checks | Missing rows near report limits or conflicting IDs |
| Pending circuits | 32 per Mac awaiting claim | Control is online while new operations cannot get a circuit |
| Agent queue | 32 entries per Mac, 4 per account on that Mac | Requests refused or admission deadline exhausted |
| Inspections | 8 active global turns, normally 4 per Mac, reduced after stalls | Slow or refused screenshots while other operations work |
| Uploads and build reads | Separate limits of 8 total and 4 per person for each activity | A busy response or delayed transfer |
| Watch | 32 feeds total, 12 per publisher account, 4 viewers per feed, 2 per viewer account per feed | A new feed or tab cannot join |
| Runner | Up to 16 parallel devices per flow invocation | Extra runner concurrency cannot create eligible guests |
| Disposable pool | Numbered slots 1–16 per configured local pool | Worker refuses startup before provisioning when full |

### Estimate guest capacity first

For cold devices started and still held by agents, the default Mac budget is
half the memory in GB, bounded from 1 to 8. Each Apple simulator costs one unit
and each Android emulator costs two. A Mac-specific cap can override the hub's.
Already running guests and guests started by people follow different accounting.
Load, memory pressure, boot sequencing, eligibility and ownership still apply.

For example, suppose two 16 GB Macs each have an eight-unit cap and only cold
guests. Each can fit two Android emulators and four Apple simulators by that rule
alone. Together that is twelve guests. If the job can use only one of the two
Macs, its ceiling for this mix is six. If the eligible Mac has just three
participating disposable slots and all work needs single-use guests, the ceiling
falls to three. None of these numbers predicts boot latency.

### Estimate shared load separately

Use measured values from your own test environment. The values below illustrate
the arithmetic and are not benchmark results.

* **Guest throughput.** With six interchangeable guests and a mean hold plus
  cleanup time of 120 seconds, the ideal steady-state ceiling is three jobs per
  minute. Include setup, install and teardown. If four jobs arrive each minute,
  waiting grows even when every flow passes.
* **Dashboard traffic.** Fifty active tabs polling every five seconds produce about
  ten fleet requests per second before other API calls. Measure response size
  against inventory size and concurrent users.
* **Relay bandwidth.** Six independent streams at 2 Mbit/s each require about
  12 Mbit/s into the hub and 12 Mbit/s out, before overhead. One 2 Mbit/s Watch
  feed with four viewers needs about 2 Mbit/s in and 8 Mbit/s out. Measure the
  proxy and hub separately if they share a network interface.
* **Disk.** Add retained build bytes, recordings, case images, clips, database
  and WAL growth, in-progress transfers and backup headroom. A hundred retained
  200 MiB builds alone occupy about 19.5 GiB. A video cap does not bound builds.
* **Connections.** Count one control socket per connected Mac, pending and active
  circuits, client sockets, Watch connections and HTTP requests. An upgraded
  client relayed over a Mac circuit consumes capacity on both sides of the hub.
  Never equate the connection ceiling with a number of devices.

## Measure before expanding

Start with the [Fleet CLI fixture guidance](https://github.com/ldakhoa/tether/blob/main/docs/fleet-cli.md)
and isolated test accounts. The following are suggested measurements. They do
not imply that Fleet exports a metrics endpoint.

| Experiment | Hold constant | Record |
| --- | --- | --- |
| Warm versus cold claim | Platform, build, flow and host | Queue wait, dispatch to Ready, boot, install, first usable frame, release to reusable |
| More runners | Same eligible inventory and test mix | Arrivals, completions, refusal reason, median and p95 wait, cleanup backlog |
| Watch fan-out | One publisher and the same screen activity | First frame, bytes in and out, disconnects and refused viewers |
| Storage pressure | Same synthetic build and report sizes | Upload duration, free space, database write errors, delayed maintenance and discard backlog |
| Host loss | Two demo hosts with identically named devices | Time to withdrawal, stale revision refusal, unaffected neighbor, rejoin and cleanup |

Use a monotonic clock for elapsed times within a process. Correlate synthetic run,
slot and worker generation IDs across processes. Record sample count and failures
alongside percentiles. Keep boot time separate from queue time. Increasing a timeout
can hide a bottleneck while increasing the number of occupied slots.

**Choosing the next change.** Add eligible Macs when the guest pool stays full
and hub resources are healthy. Investigate transfer volume or proxy capacity if
frames slow while guests remain idle. Inspect SQLite and disk latency when unrelated
catalog writes and maintenance lag together. A second hub pointing at the same
directory cannot provide horizontal scaling. Independent hubs create independent
rosters, queues and histories.

## Failure domains and recovery

| Event | What remains true | Recovery test |
| --- | --- | --- |
| Mac disappears | Other hosts retain their own registrations and devices. Old offers on the lost Mac expire. | Rediscover the returned host. Require a new revision and reject the old pinned claim. |
| Proxy or hub restarts | Durable records survive on intact storage. Live sockets, waiters and feeds need new connections. | Check fresh inventory and actual ownership before resubmitting any action. |
| Runner disappears | Its report may remain running until expiration. Guest shutdown has independent evidence. | Inspect report deadline, Mac owner and shutdown or retirement logs separately. |
| Disk fills | A readable dashboard can coexist with failed writes. | Restore space, confirm successful persistence, then verify a fresh upload and sign-in across restart. |
| Worker crashes | A slot marker can outlive its process. | Correlate generation and guest identity. Follow worker recovery before returning capacity. |
| Snapshot restored | Credentials and pending deliveries reflect the backup time. | Withhold public and outbound traffic while reconciling access and deliveries. |

### Upgrade and rollback

1. Drain jobs and coordinate with device users. Record the running binary and web
   bundle versions. Stop the hub and copy the whole private state directory.
2. Rehearse on a separate copy on loopback with outbound hooks isolated. Validate
   schema, sample downloads, account access, token revocation and policy loading.
3. Start the upgraded hub with matching web assets. Upgrade hosts incrementally.
   Check a current host and an older peer for negotiated feature behavior.
4. Confirm an allowed action, a refused action, cleanup and fresh reporting before
   increasing concurrency. Reconcile pending webhooks before resuming delivery.
5. If rollback is necessary after migration, restore the previous binary, matching
   web root and compatible snapshot together. Changes since that snapshot need
   reconciliation. An older binary refuses newer schema versions.

Recovery time includes restoring files, reconciling credentials, reconnecting
hosts and verifying cleanup. Data loss depends on the last usable backup and
later writes. Set recovery objectives only after a timed rehearsal. Fleet's
single active hub does not provide automatic failover.

Continue with [architecture decision records](fleet-architecture-decisions.md).
