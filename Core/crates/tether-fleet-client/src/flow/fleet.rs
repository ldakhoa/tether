use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tether_core::tools::{Tool, call::exact_app_id};
use tether_hub_link::agent::services::ServiceTier;
use tether_hub_link::device_filter::DeviceFilter;
use tether_hub_link::{HubAddress, agent::build, dial::Dialer};
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;

use super::{Bindings, Flow, format::Action, replay};
use crate::{
    devices::Row, fleet_mcp::devices::valid_session, http_client::HttpClient, spec::Parsed,
};

pub(super) struct Build {
    pub id: i64,
    pub bundle: String,
    pub install: bool,
    platform: String,
}

impl Build {
    fn fetch(client: &HttpClient, id: i64, install: bool) -> Result<Self, String> {
        let bytes = client
            .get_hub(
                &format!("/api/v1/builds/{id}"),
                "application/json",
                1024 * 1024,
            )
            .map_err(|error| format!("cannot verify build {id}: {error}"))?;
        let entry: Value = serde_json::from_slice(&bytes).map_err(|_| "invalid build metadata")?;
        let bundle = entry["bundle_id"]
            .as_str()
            .filter(|value| exact_app_id(value))
            .ok_or("cannot verify the build's app ID")?;
        let platform = entry["platform"]
            .as_str()
            .filter(|value| matches!(*value, "ios" | "android"))
            .ok_or("unknown build platform")?;
        if entry["id"] != id
            || !entry["bytes"]
                .as_u64()
                .is_some_and(|size| (1..=build::LIMIT).contains(&size))
        {
            return Err("expected the selected build, no larger than 500 MiB".into());
        }
        match entry.get("status_label") {
            Some(Value::Null) => {}
            Some(Value::String(label))
                if matches!(label.as_str(), "Backlog" | "In Progress" | "Rejected") => {}
            _ => return Err("choose an available build whose review is not Done".into()),
        }
        Ok(Self {
            id,
            bundle: bundle.into(),
            platform: platform.into(),
            install,
        })
    }
}

pub(super) struct Selection {
    pub host: String,
    pub alternatives: Vec<Selection>,
    pub row: Row,
    pub revision: Option<String>,
}

pub(super) struct Fleet {
    pub stop: CancellationToken,
    pub dialer: Dialer,
    pub token: String,
    pub build: Option<Build>,
    pub parallel: Option<usize>,
    pub admission_timeout: Duration,
    pub queue_seconds: Option<u64>,
    pub service_tier: Option<ServiceTier>,
    pub live: bool,
    client: HttpClient,
    platform: Option<String>,
    constraints: DeviceFilter,
    name: Option<String>,
    local: bool,
    mac: Option<String>,
    session: Option<String>,
    allow_clear: bool,
}

pub(super) struct Signals {
    _listener: tokio::runtime::Runtime,
    exit: Arc<AtomicI32>,
}

impl Signals {
    pub fn listen(fleet: &Fleet) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        let (mut interrupt, mut terminate) = {
            let _guard = runtime.enter();
            (
                signal(SignalKind::interrupt())?,
                signal(SignalKind::terminate())?,
            )
        };
        let stop = fleet.stop.clone();
        let exit = Arc::new(AtomicI32::new(0));
        let code = exit.clone();
        runtime.spawn(async move {
            loop {
                let received = tokio::select! {
                    Some(()) = interrupt.recv() => 130,
                    Some(()) = terminate.recv() => 143,
                    else => return,
                };
                if code.swap(received, Ordering::SeqCst) != 0 {
                    std::process::exit(received);
                }
                stop.cancel();
                diagnostic!("cancelling fleet run; signal again to exit immediately");
            }
        });
        Ok(Self {
            _listener: runtime,
            exit,
        })
    }

    pub fn code(&self) -> Option<i32> {
        let code = self.exit.load(Ordering::SeqCst);
        (code != 0).then_some(code)
    }
}

fn safe_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 256 && !name.chars().any(char::is_control)
}

impl Fleet {
    pub fn prepare(
        parsed: &Parsed,
        token: Option<&str>,
        run_token: Option<&str>,
    ) -> Result<Option<Self>, String> {
        let mut fields = serde_json::Map::new();
        for (option, field) in [
            (super::KIND, "kind"),
            (super::MODEL, "model"),
            (super::MIN_OS, "minOs"),
            (super::MAX_OS, "maxOs"),
            (super::CAPABILITIES, "capabilities"),
        ] {
            if let Some(text) = parsed.value(option.long) {
                if parsed.values(option.long).len() != 1 || parsed.value("hub").is_none() {
                    return Err(format!("pass --{} once with --hub", option.long));
                }
                fields.insert(field.to_owned(), Value::String(text.into()));
            }
        }
        let constraints = DeviceFilter::parse(&fields)?;
        let Some(raw) = parsed.value("hub") else {
            for option in [
                "session",
                "build",
                "no-install",
                "parallel",
                "queue-seconds",
                "admission-timeout",
                "service-tier",
                "keep",
                "platform",
                "no-record",
                "share-video",
                "allow-clear-state",
            ] {
                if parsed.has(option) || parsed.value(option).is_some() {
                    return Err(format!("--{option} requires --hub"));
                }
            }
            return Ok(None);
        };
        if parsed.positionals[0] != "run" {
            return Err("--hub requires flow run".into());
        }
        for option in [
            "hub",
            "device",
            "session",
            "build",
            "parallel",
            "platform",
            "within",
            "timeout",
            "queue-seconds",
            "admission-timeout",
            "service-tier",
            "keep",
        ] {
            if parsed.values(option).len() > 1 {
                return Err(format!("pass --{option} only once with --hub"));
            }
        }
        if parsed.connection_url.is_some()
            || parsed.has("no-launch")
            || ["auth-token", "socket", "record-hub", "build-id"]
                .iter()
                .any(|name| parsed.value(name).is_some())
        {
            return Err(
                "do not combine --hub with MCP connection options, --record-hub or --build-id"
                    .into(),
            );
        }
        let name = parsed.value("device");
        let session = parsed.value("session");
        let parallel = parsed
            .value("parallel")
            .map(|value| {
                value
                    .parse::<usize>()
                    .ok()
                    .filter(|count| (1..=16).contains(count))
                    .ok_or("--parallel needs an integer from 1 to 16")
            })
            .transpose()?;
        if name.is_some() as usize + session.is_some() as usize + parallel.is_some() as usize > 1 {
            return Err("choose only one of --session, --device and --parallel".into());
        }
        if name.is_some_and(|value| !safe_name(value))
            || session.is_some_and(|value| !valid_session(value))
        {
            return Err("use an exact device name or a valid fleet session ID".into());
        }
        let build_id = parsed
            .value("build")
            .map(|value| {
                value
                    .parse::<i64>()
                    .ok()
                    .filter(|id| *id > 0)
                    .ok_or("--build needs a positive integer")
            })
            .transpose()?;
        if parsed.has("no-install") && build_id.is_none() {
            return Err("--no-install requires --build".into());
        }
        let local = !parsed.rest.is_empty();
        let platform = parsed.value("platform");
        if platform.is_some()
            && ((!local && (parallel.is_none() || build_id.is_some()))
                || !matches!(platform, Some("ios" | "android")))
        {
            return Err(if local {
                "use --platform ios or android"
            } else {
                "use --platform ios or android with --parallel and no --build"
            }
            .into());
        }
        if local && parallel.is_some() {
            return Err("--parallel is only available for flow files".into());
        }
        if parallel.is_some() && platform.is_none() && build_id.is_none() {
            return Err("--parallel requires --build or --platform".into());
        }
        if parsed.has("share-video") && (parsed.has("no-record") || run_token.is_none()) {
            return Err("--share-video requires fleet reporting with TETHER_HUB_RUN_TOKEN".into());
        }
        if !parsed.has("no-record") && run_token.is_some() && token == run_token {
            return Err("use separate device control and run reporting tokens".into());
        }
        let admission_timeout = parsed
            .value("admission-timeout")
            .unwrap_or("600")
            .parse::<f64>()
            .ok()
            .filter(|seconds| *seconds == 0.0 || (0.001..=86_400.0).contains(seconds))
            .map(Duration::from_secs_f64)
            .ok_or("--admission-timeout needs 0 or 0.001 to 86400 seconds")?;
        let service_tier = match (parsed.value("service-tier"), parsed.value("keep")) {
            (None, Some(_)) => return Err("--keep requires --service-tier lean or slim".into()),
            (None, None) => None,
            (Some(name), keep) => {
                let features = keep
                    .into_iter()
                    .flat_map(|value| value.split(','))
                    .map(|feature| feature.trim().to_owned())
                    .collect();
                Some(ServiceTier::new(name, features)?)
            }
        };
        let queue_seconds = parsed.value("queue-seconds").map(|text| {
            text.parse::<u64>().ok().filter(|n| parallel.is_some() && (1..=300).contains(n) && *n <= admission_timeout.as_secs())
                .ok_or("--queue-seconds requires --parallel and 1 to 300 seconds within --admission-timeout")
        }).transpose()?;
        let client = HttpClient::hub(raw, "--hub", token)?;
        let dialer = Dialer::new(HubAddress::parse(raw).map_err(|error| error.to_string())?)
            .map_err(|_| "cannot initialize fleet transport")?;
        let build = build_id
            .map(|id| Build::fetch(&client, id, !parsed.has("no-install")))
            .transpose()?;
        if local
            && platform
                .is_some_and(|requested| build.as_ref().is_some_and(|b| b.platform != requested))
        {
            return Err("--platform does not match the build".into());
        }
        Ok(Some(Self {
            constraints,
            local,
            mac: parsed.value("mac").map(str::to_owned),
            stop: CancellationToken::new(),
            dialer,
            token: token.ok_or("missing device token")?.into(),
            client,
            build,
            parallel,
            admission_timeout,
            queue_seconds,
            service_tier,
            platform: platform.map(str::to_owned),
            name: name.map(str::to_owned),
            session: session.map(str::to_owned),
            allow_clear: session.is_some() || parsed.has("allow-clear-state"),
            live: parsed.has("share-live"),
        }))
    }

    pub fn bundle(&self) -> Option<&str> {
        self.build.as_ref().map(|build| build.bundle.as_str())
    }

    pub fn skip(&self, index: usize, flow: &Flow) -> bool {
        let Some(build) = &self.build else {
            return false;
        };
        let other_launch = flow.steps.iter().any(|step| {
            matches!(&step.action,
            Action::Call { tool:Tool::LaunchApp, args, .. } if args["bundle_id"] != build.bundle)
        });
        if !flow.matches_app(&build.bundle) || other_launch {
            diagnostic!(
                "skipped flow {}: app does not match build {}",
                index + 1,
                build.id
            );
            return true;
        }
        false
    }

    pub fn validate(&self, flow: &Flow, secrets: &Bindings) -> Result<(), String> {
        if !self.allow_clear && flow.clear_targets().next().is_some() {
            return Err("fleet clear_state requires --session or --allow-clear-state".into());
        }
        replay::validate_fleet(flow, secrets)
    }

    pub fn devices(&self, count: usize) -> Result<Vec<Selection>, String> {
        if self.stop.is_cancelled() {
            return Err("Fleet run cancelled.".into());
        }
        let bytes = self
            .client
            .get_hub("/api/v1/devices", "application/json", 4 * 1024 * 1024)
            .map_err(|error| format!("cannot list fleet devices: {error}"))?;
        self.select_devices(&bytes, count, &HashSet::new(), false)
    }

    pub async fn refresh(
        &self,
        count: usize,
        excluded: &HashSet<String>,
    ) -> Result<Vec<Selection>, String> {
        self.refresh_candidates(count, excluded, false).await
    }

    pub async fn refresh_candidates(
        &self,
        count: usize,
        excluded: &HashSet<String>,
        idle_only: bool,
    ) -> Result<Vec<Selection>, String> {
        let bytes = self
            .client
            .get_hub_async("/api/v1/devices", "application/json", 4 * 1024 * 1024)
            .await?;
        self.select_devices(&bytes, count, excluded, idle_only)
    }

    fn select_devices(
        &self,
        bytes: &[u8],
        count: usize,
        excluded: &HashSet<String>,
        idle_only: bool,
    ) -> Result<Vec<Selection>, String> {
        let listing: Listing =
            serde_json::from_slice(bytes).map_err(|_| "invalid fleet device list")?;
        let platform = self
            .build
            .as_ref()
            .map(|build| build.platform.as_str())
            .or(self.platform.as_deref());
        let mut ids = HashSet::new();
        let mut candidates = Vec::new();
        let mut named = false;
        for entry in listing.items {
            if !valid_session(&entry.session_id)
                || entry
                    .revision
                    .as_deref()
                    .is_some_and(|value| !valid_session(value))
                || !ids.insert(entry.session_id.clone())
                || !safe_name(&entry.name)
                || !safe_name(&entry.display_name)
            {
                return Err("invalid or duplicate fleet device identity".into());
            }
            if excluded.contains(&entry.session_id) {
                continue;
            }
            if self.local && self.mac.as_ref().is_some_and(|mac| entry.host != *mac) {
                continue;
            }
            if let Some(name) = &self.name {
                if name != &entry.name && name != &entry.display_name {
                    continue;
                }
                if named {
                    return Err("ambiguous fleet device name; use --session".into());
                }
                named = true;
            } else if let Some(session) = &self.session {
                if session != &entry.session_id {
                    continue;
                }
            } else if entry.hidden
                || (self.parallel.is_none()
                    && !(self.local && platform.is_some())
                    && entry.state != "booted")
            {
                continue;
            }
            // Resolve pins and duplicate names against the full inventory first.
            // A filter may reject a pin but must never redirect it to another target.
            if (self.queue_seconds.is_some() || self.constraints.requires_worker_revision())
                && entry.revision.is_none()
            {
                continue;
            }
            if !self.constraints.matches_metadata(
                Some(&entry.platform),
                Some(&entry.kind),
                entry.model.as_deref(),
                entry.os_version.as_deref(),
                &entry.capabilities,
            ) {
                continue;
            }
            let family = match (entry.kind.as_str(), entry.platform.as_str()) {
                ("simulator", "iOS" | "iPadOS") => "ios",
                ("emulator", "android" | "Android") => "android",
                _ => continue,
            };
            if (idle_only && (entry.busy || entry.host_over_limit))
                || platform.is_some_and(|expected| expected != family)
                || !matches!(entry.state.as_str(), "booted" | "shutdown")
                || (self.queue_seconds.is_none()
                    && (self.parallel.is_some() || self.local)
                    && entry.busy)
            {
                continue;
            }
            candidates.push(entry);
        }
        if candidates.is_empty() {
            if self.queue_seconds.is_some() {
                return Ok(Vec::new());
            }
            return Err(
                "no matching fleet device available; check the platform, state and selection"
                    .into(),
            );
        }
        if self.local && self.session.is_none() && self.name.is_none() && platform.is_some() {
            if candidates
                .iter()
                .any(|entry| entry.host != candidates[0].host)
            {
                return Err("choose the local Mac with --mac or use --session".into());
            }
            candidates.sort_by_key(|entry| entry.state != "booted");
            candidates.truncate(1);
        }
        if let Some(limit) = self.parallel {
            // Queued workers receive disjoint candidate sets. Immediate
            // workers share the remaining candidates after contention.
            let width = if self.queue_seconds.is_some() { 4 } else { 2 };
            rank_parallel(&mut candidates, width * limit.min(count));
        } else if candidates.len() != 1 {
            return Err("multiple matching fleet devices; use --session or --device".into());
        } else if candidates[0].busy {
            return Err("the fleet device is busy; wait for it to be released".into());
        }
        Ok(candidates
            .into_iter()
            .map(|entry| Selection {
                host: entry.host,
                alternatives: Vec::new(),
                revision: entry.revision,
                row: Row {
                    id: entry.session_id,
                    name: entry.display_name,
                    kind: entry.kind,
                    platform: if entry.platform == "Android" {
                        "android".into()
                    } else {
                        entry.platform
                    },
                    os: entry.os_version.unwrap_or_default(),
                    state: entry.state,
                    reason: None,
                },
            })
            .collect())
    }
}

#[derive(Deserialize)]
struct Listing {
    items: Vec<Device>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    #[serde(default)]
    host: String,
    #[serde(default)]
    host_load: Option<String>,
    #[serde(default)]
    host_starting: bool,
    #[serde(default)]
    host_over_limit: bool,
    session_id: String,
    revision: Option<String>,
    name: String,
    display_name: String,
    kind: String,
    platform: String,
    os_version: Option<String>,
    model: Option<String>,
    #[serde(default)]
    capabilities: Vec<Value>,
    state: String,
    busy: bool,
    hidden: bool,
}

// Only for unpinned parallel flows. Keep discovery order on ties. A Mac
// still has final authority when a snapshot goes stale during connection.
fn rank_parallel(devices: &mut Vec<Device>, limit: usize) {
    let mut assigned = std::collections::HashMap::<String, usize>::new();
    let count = limit.min(devices.len());
    for i in 0..count {
        let Some((offset, chosen)) = devices[i..].iter().enumerate().min_by_key(|(_, row)| {
            let cold = row.state != "booted";
            let pressure = match row.host_load.as_deref() {
                Some("calm") => 0,
                Some("busy") => 2,
                Some("overloaded") => 3,
                _ => 1,
            };
            (
                row.busy,
                row.host_over_limit,
                cold && row.host_starting,
                pressure == 3,
                cold,
                assigned.get(&row.host).copied().unwrap_or_default(),
                pressure,
            )
        }) else {
            break;
        };
        *assigned.entry(chosen.host.clone()).or_default() += 1;
        devices[i..=i + offset].rotate_right(1);
    }
    devices.truncate(count);
}

pub(super) fn group_queued(devices: &mut Vec<Selection>, workers: usize) {
    // Fix the ranked primaries. Plan only the alternatives (at most three
    // per worker) so each list can still be emitted in discovery rank order.
    let remaining = devices.split_off(workers);
    let mut slots = Vec::with_capacity(remaining.len());
    for (index, candidate) in remaining.iter().enumerate() {
        let start = index % workers;
        let order = || (start..workers).chain(0..start);
        let count = |slot: usize, host: &str| {
            usize::from(devices[slot].host == host)
                + (0..index)
                    .filter(|&k| slots[k] == slot && remaining[k].host == host)
                    .count()
        };
        let shortest = order()
            .min_by_key(|&i| {
                let size = slots.iter().filter(|&&slot| slot == i).count();
                (size, count(i, &candidate.host))
            })
            .expect("an alternative requires a primary");

        // A B C B would put both B tickets on the second worker. If a longer
        // list has fewer B tickets, move its lowest-ranked surplus alternative
        // to the shorter list and give it B instead. Never move a primary.
        let copies = count(shortest, &candidate.host);
        let slot = if copies > 0
            && let Some(other) = order().find(|&i| count(i, &candidate.host) < copies)
            && let Some(k) = (0..index).rev().find(|&k| {
                let host = &remaining[k].host;
                slots[k] == other && count(other, host) > count(shortest, host)
            }) {
            slots[k] = shortest;
            other
        } else {
            shortest
        };
        slots.push(slot);
    }
    for (slot, candidate) in slots.into_iter().zip(remaining) {
        devices[slot].alternatives.push(candidate);
    }
}

#[cfg(test)]
mod scheduling_tests {
    use super::*;
    use serde_json::json;

    fn candidate(host: &str, state: &str) -> Device {
        serde_json::from_value(json!({
            "host": host, "name":"phone", "displayName":"phone", "sessionId":"opaque",
            "kind":"simulator", "platform":"iOS", "state":state, "busy":false, "hidden":false
        }))
        .unwrap()
    }

    #[test]
    fn respects_load_and_spreads_warm_jobs_without_reordering_ties() {
        let mut a = candidate("a", "booted");
        a.host_load = Some("calm".into());
        let mut b = candidate("b", "booted");
        b.host_load = Some("busy".into());
        let mut blocked = candidate("c", "booted");
        blocked.host_over_limit = true;
        let mut rows = vec![
            blocked,
            b,
            a,
            candidate("a", "booted"),
            candidate("d", "shutdown"),
        ];
        rank_parallel(&mut rows, 3);
        assert_eq!(
            rows.iter().map(|r| r.host.as_str()).collect::<Vec<_>>(),
            ["a", "b", "a"]
        );
    }

    #[test]
    fn prefers_available_cold_host_to_overload_and_another_start() {
        let mut busy = candidate("a", "booted");
        busy.host_load = Some("overloaded".into());
        let mut starting = candidate("b", "shutdown");
        starting.host_starting = true;
        let mut rows = vec![
            busy,
            starting,
            candidate("c", "shutdown"),
            candidate("d", "shutdown"),
        ];
        rank_parallel(&mut rows, 1);
        assert_eq!(rows[0].host, "c");
        rank_parallel(&mut rows, 0);
        assert!(rows.is_empty());
    }

    // Use the actual two-second queue configuration: no refresh round is
    // available to recover a stranded candidate before this wait expires.
    fn queued(workers: usize, hosts: &[&str], over_limit: &str) -> Vec<Vec<String>> {
        use crate::{flow, spec};
        let args = [
            "run".into(),
            "--hub".into(),
            "http://127.0.0.1:9000".into(),
            "--parallel".into(),
            workers.to_string(),
            "--platform".into(),
            "ios".into(),
            "--queue-seconds".into(),
            "2".into(),
        ];
        let options = flow::OPTIONS.iter().collect::<Vec<_>>();
        let parsed = spec::parse(&args, &options).unwrap();
        let fleet = Fleet::prepare(&parsed, Some("test-device"), None)
            .unwrap()
            .unwrap();
        let rows: Vec<_> = hosts
            .iter()
            .enumerate()
            .map(|(i, &host)| {
                json!({
                    "sessionId":format!("{i:043}"), "revision":format!("{i:043}"),
                    "host":host, "hostOverLimit":host == over_limit, "busy":true, "hidden":false,
                    "name":"phone", "displayName":format!("{host}{i}"),
                    "platform":"iOS", "kind":"simulator", "state":"booted"
                })
            })
            .collect();
        let bytes = serde_json::to_vec(&json!({"items":rows})).unwrap();
        let mut ranked = fleet
            .select_devices(&bytes, workers, &HashSet::new(), false)
            .unwrap();
        let active = workers.min(ranked.len());
        group_queued(&mut ranked, active);
        ranked
            .iter()
            .map(|primary| {
                std::iter::once(primary)
                    .chain(&primary.alternatives)
                    .map(|selection| selection.row.name.clone())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn queued_workers_can_both_use_supply_released_on_either_mac() {
        // When only B releases two slots, each worker needs a different
        // B ticket. Likewise if only A releases. Keep the ranked primaries.
        let groups = queued(2, &["a", "a", "b", "b"], "");
        assert_eq!(groups, [["a0", "b3"], ["b2", "a1"]]);
        let three = queued(3, &["a", "b", "c", "a", "b", "c", "a", "b", "c"], "");
        assert_eq!(
            three,
            [["a0", "c5", "b7"], ["b1", "a3", "c8"], ["c2", "b4", "a6"]]
        );
    }

    #[test]
    fn queued_workers_share_the_only_mac_with_two_devices() {
        // Ranking yields A B C B. Giving C to the first worker by default
        // strands both B tickets on the second worker if only B releases.
        assert_eq!(
            queued(2, &["a", "b", "b", "c"], ""),
            [["a0", "b2"], ["b1", "c3"]]
        );
    }

    #[test]
    fn queued_workers_spread_supply_even_across_a_partial_last_round() {
        // Moving the last B would duplicate B on the second worker.
        // Move the earlier D instead, keeping each worker's alternatives ranked.
        let groups = queued(3, &["a", "b", "b", "b", "c", "c", "c", "d"], "");
        assert_eq!(
            groups,
            [
                vec!["a0", "b3", "c6"],
                vec!["b1", "d7", "c5"],
                vec!["c4", "b2"]
            ]
        );
    }

    #[test]
    fn queued_workers_spread_a_partial_round_without_duplicating_tickets() {
        let groups = queued(2, &["a", "b", "a"], "");
        assert_eq!(groups, [vec!["a0"], vec!["b1", "a2"]]);
        let full = queued(2, &["a", "b", "a", "b", "a", "b", "a", "b", "a"], "");
        assert_eq!(full, [["a0", "b3", "a4", "b7"], ["b1", "a2", "b5", "a6"]]);
    }

    #[test]
    fn full_width_plan_keeps_four_distinct_targets_per_worker() {
        let mut hosts = vec!["a"];
        hosts.extend(["b"; 16]);
        hosts.extend(["c"; 16]);
        hosts.extend(["d"; 32]);
        let groups = queued(16, &hosts, "d");
        assert_eq!(groups.len(), 16);
        assert_eq!(groups.iter().flatten().collect::<HashSet<_>>().len(), 64);
        for group in groups {
            assert_eq!(group.len(), 4);
            for host in ['b', 'c'] {
                assert_eq!(group.iter().filter(|row| row.starts_with(host)).count(), 1);
            }
        }
    }

    #[test]
    fn queued_workers_retain_distinct_host_order_and_rank_over_limit_hosts_last() {
        assert_eq!(
            queued(2, &["a", "b", "c", "d"], ""),
            [["a0", "c2"], ["b1", "d3"]]
        );
        assert_eq!(
            queued(2, &["a", "a", "a", "a"], ""),
            [["a0", "a2"], ["a1", "a3"]]
        );
        assert_eq!(
            queued(2, &["a", "b", "a", "b"], "a"),
            [["b1", "a0"], ["b3", "a2"]]
        );
        assert_eq!(
            queued(1, &["a", "a", "b", "b", "c"], ""),
            [["a0", "b2", "c4", "a1"]]
        );
        assert_eq!(queued(3, &["a", "b"], ""), [["a0"], ["b1"]]);
    }
}
