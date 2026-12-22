# 3. Data model and persistence

[Handbook](fleet-architecture.md) · [Previous — runtime](fleet-architecture-runtime.md) · [Next — deployment](fleet-architecture-operations.md)

This chapter describes schema version 11 in the handbook's source revision.
The migration order in [history.rs](https://github.com/ldakhoa/tether/blob/main/Core/crates/tether-hub/src/history.rs)
is authoritative. The ER diagrams show selected columns. Together they cover all
application tables. They repeat `builds` and `flow_runs` where the views intersect.

## Choose the right source of truth

| Question | Read | Why a nearby record can mislead |
| --- | --- | --- |
| Is a host enrolled? | `hub.json` host registration | `hosts_seen` can outlive removal. |
| Is it connected now? | Current `LiveHost` in the running hub | Last-seen time is historical. |
| Who may take the guest? | Current credential, host mode, policy and reservation, then Mac admission | A free row describes the last snapshot. |
| Who actually holds it? | Mac `DeviceSessions` and the applicable confirmation | `sessions.json` records browser authentication. |
| Which device was used by a run? | `flow_devices` and case device snapshots | A historical device key does not grant live access. |
| Does the user still exist? | Current team in `hub.json` | Stored author strings can survive removal. |
| Can a clip be played? | Case, video metadata, file and available chunks | Metadata can survive file eviction. |

## Library and review relationships

```mermaid
erDiagram
    apps ||--o{ builds : groups
    builds ||--o{ comments : receives
    builds ||--o{ recordings : includes
    builds |o--o{ flow_runs : associates
    builds ||--o{ review_deliveries : triggers
    webhooks ||--o{ review_deliveries : receives
    apps {
        INTEGER id PK
        TEXT ios UK
        TEXT android UK
        INTEGER unassigned
    }
    builds {
        INTEGER id PK
        INTEGER app_id FK
        TEXT platform
        TEXT status
        TEXT uploader_id
        TEXT file UK
        INTEGER delete_after
    }
    comments {
        INTEGER id PK
        INTEGER build_id FK
        TEXT author_id
        TEXT file UK
    }
    recordings {
        INTEGER id PK
        INTEGER build_id FK
        TEXT author_id
        TEXT session_id
        INTEGER expires_at
        TEXT file UK
    }
    flow_runs {
        INTEGER seq PK
        TEXT id UK
        INTEGER build_id FK
    }
    webhooks {
        INTEGER id PK
        TEXT url UK
        INTEGER enabled
    }
    review_deliveries {
        INTEGER id PK
        TEXT delivery UK
        INTEGER webhook_id FK
        INTEGER build_id FK
        INTEGER app_id
        INTEGER next_at
        INTEGER attempts
    }
```

A build belongs to one app. An app can group distinct platform identifiers.
Only one unassigned app row can exist. A run may have no build, so a report can
exist independently of a library upload. Every declared foreign key here cascades
on deletion. `review_deliveries.app_id` is copied event data. The database links a
delivery to a build and a webhook, with no direct foreign key to the app.

**Review transitions.** The `queue_reviews` trigger runs when a changed build
status becomes Done or Rejected. It inserts one row per enabled webhook and bounds
the backlog at 4,096 rows. Saving the existing status or initially inserting a
build with that status does not enqueue a transition. The `cancel_reviews`
trigger removes pending work when a registration is disabled or its URL or
secret changes. Delivery retries use the same delivery identity. A consumer
should deduplicate before performing side effects.

**Bylines.** Membership is outside SQLite. Version 11 added nullable uploader and
recording author IDs. A legacy name cannot establish account ownership. Preserve
unknown identity during migrations and avoid joining by a display name or email.

## Reports and media relationships

```mermaid
erDiagram
    flow_runs ||--o{ flow_cases : contains
    flow_runs ||--o{ flow_devices : records
    flow_cases ||--o| flow_videos : may_have
    flow_videos ||--o{ video_chunks : indexes
    flow_runs {
        INTEGER seq PK
        TEXT id UK
        TEXT owner
        TEXT status
        INTEGER report_deadline
        TEXT finished_by
    }
    flow_cases {
        TEXT run_id PK,FK
        INTEGER idx PK
        TEXT status
        TEXT result
        TEXT screenshot UK
    }
    flow_devices {
        TEXT run_id PK,FK
        TEXT session PK
        TEXT device
    }
    flow_videos {
        TEXT run_id PK,FK
        INTEGER idx PK,FK
        TEXT meta
        TEXT file UK
        INTEGER next_seq
        INTEGER last_seq
    }
    video_chunks {
        TEXT run_id PK,FK
        INTEGER idx PK,FK
        INTEGER seq PK
        INTEGER offset
        INTEGER length
        INTEGER start_ms
        INTEGER keyframe
    }
```

The run's externally visible `id` is unique. Its integer `seq` orders rows.
References from cases and device records use `id`. For a case, the composite
key is `(run_id, idx)`. The video uses that same key, which permits at most one
video per case. Chunks add a sequence number and locate byte ranges in the file.
The run device key is `(run_id, session)`. Cases store a device snapshot separately.

**Example.** Build 42 has one run R with cases 0 and 1. Case 1 has three chunks
and a screenshot. Deleting build 42 cascades through R to both cases, its device
records, the video and its chunks. File triggers queue the build, screenshot and
video for removal. A separate run with a null build ID survives. Deleting an
account has different semantics because these rows have no foreign key to the
team roster.

## Independent tables and file cleanup

```mermaid
erDiagram
    hosts_seen {
        TEXT host_id PK
        INTEGER last_seen
    }
    load_samples {
        TEXT host_id PK
        INTEGER minute PK
        INTEGER reports
        REAL cpu
        REAL cpu_max
        REAL memory
        REAL memory_max
        INTEGER devices
        INTEGER free
    }
    video_policy {
        INTEGER id PK
        INTEGER pass_days
        INTEGER cap_mb
    }
    discarded_files {
        TEXT file PK
    }
```

These tables have no declared foreign keys. The host tables share the registration
ID by convention. A load row combines one host's reports in a minute. A partial
minute flushed on shutdown can merge with another sample after restart. Weight
averages by report count. The video policy is a singleton with ID 1. The initial
values are three days for passing clips and a 20,480 MiB cap. See the
[video policy guide](https://github.com/ldakhoa/tether/blob/main/docs/run-videos.md)
for eviction behavior.

```mermaid
sequenceDiagram
    participant P as Retention task
    participant D as SQLite
    participant F as Library directory
    P->>D: Begin transaction and delete expired records
    D->>D: Cascade child deletes and enqueue discarded_files
    P->>D: Commit
    P->>D: Read pending file names
    loop Each valid name
        P->>F: Remove file
        alt Removed or already absent
            P->>D: Delete pending name
        else Filesystem error
            P->>P: Log failure and retain name for retry
        end
    end
```

`library.rs::prune` commits database work before `discard`. A crash after commit
leaves a durable removal request. A crash after unlink and before acknowledgment
leaves a request that can succeed on a missing file. Invalid names are skipped.
Replacing a case screenshot and clearing an evicted video file also enqueue old
files. This mechanism covers tracked deletions. It cannot find an arbitrary file
created before a failed insert. Test upload rollback independently.

## Migration map

SQLite opens in WAL mode with foreign keys enabled and synchronous mode NORMAL.
The hub applies each missing migration and advances `user_version` in the same
transaction. A database from a newer release is refused.

| Version | Change | Compatibility issue |
| --- | --- | --- |
| 1 | Load samples and last-seen hosts | Host identity is external. |
| 2 | Library, comments, recordings and discard triggers | Metadata and files have separate lifetimes. |
| 3 | Runs, cases and devices | A run may be independent of a build. |
| 4 | Webhooks and delivery triggers | A status edit can generate outbound work. |
| 5 | Screenshots and replacement triggers | Replacing an image must retire the old file. |
| 6 | Run service tier | Historical reports may lack it. |
| 7 | Video policy, clips and chunks | Composite case keys extend into playback. |
| 8–9 | Build process name and package digest | Existing builds may lack either value. |
| 10 | Report deadline and partial index | Older reports may have no negotiated deadline. |
| 11 | Build uploader and recording author IDs | Preserve unknown legacy authorship. |
| 12 | Interrupted booking requests | Only enough to recognize a request again. |
| 13 | Digest of the repacked archive | Distinct from the digest of what was downloaded. |
| 14 | Operational history, usage and alerts | Has its own retention. |
| 15 | The device session of a recording | Older recordings name none. |

For a new column, append a migration, define the meaning of missing values and
exercise an old populated database. Reopening at the current version must preserve
data. For a new file type, cover deletion, replacement, failed writes, eviction,
downloads during revocation and a retry after an interrupted discard.

## Read-only checks on an isolated backup

Use a stopped, private rehearsal copy. The following queries return schema information,
integrity status and aggregate counts. Keep diagnostic output private.

```sql
PRAGMA user_version;
PRAGMA quick_check;
PRAGMA foreign_key_check;
SELECT status, count(*) FROM flow_runs GROUP BY status;
SELECT count(*) AS pending_removals FROM discarded_files;
SELECT count(*) AS pending_deliveries FROM review_deliveries;
```

Expect `quick_check` to return `ok` and `foreign_key_check` to return no rows.
These checks cannot prove that files exist, recipients are still approved or
restored credentials are current. Compare a synthetic download with the original
and verify revocation separately. Never start a restored copy with unrestricted
outbound delivery while inspecting old webhook state.

Continue with [deployment and capacity](fleet-architecture-operations.md).
