use super::numbers::REMOVED_EACH;
use super::*;
use serde_json::{Value, json};
use tether_hub_link::protocol::{HostEvent, HostEventKind};

fn hub() -> (tempfile::TempDir, Shared) {
    let folder = tempfile::tempdir().unwrap();
    let shared = Shared::new(
        StateDir::open(folder.path()).unwrap(),
        History::open(folder.path(), now()).unwrap(),
        OriginPolicy::new(None),
        HashSet::new(),
        None,
        FleetRules::default(),
    )
    .unwrap();
    (folder, shared)
}

fn connect(shared: &Shared, id: &str, features: HostFeatures) -> u64 {
    let record = HostRecord {
        device_tags: Default::default(),
        drain_agents: false,
        id: id.into(),
        name: id.to_uppercase(),
        token_hash: id.into(),
        created_at: now(),
    };
    let mut registry = lock(&shared.registry);
    if registry.fleet.hosts.iter().all(|known| known.id != id) {
        registry.fleet.hosts.push(record.clone());
    }
    drop(registry);
    shared.attach_host(
        &record,
        mpsc::channel(16).0,
        "test".into(),
        features,
        CancellationToken::new(),
        Default::default(),
    )
}

fn sessions() -> HostFeatures {
    HostFeatures {
        sessions: true,
        admission: true,
        ..Default::default()
    }
}

/// A disposable worker that says it reports events, or an older one.
fn worker(events: bool) -> HostFeatures {
    HostFeatures {
        device_agent: true,
        agents_only: true,
        single_use: true,
        events,
        ..sessions()
    }
}

fn phone(id: &str, changes: Value) -> DeviceSummary {
    let mut row = json!({
        "id": id, "name": "Phone", "model": "Phone", "platform": "iOS", "kind": "simulator",
        "state": "booted"
    });
    for (name, value) in changes.as_object().unwrap() {
        row[name] = value.clone();
    }
    serde_json::from_value(row).unwrap()
}

fn held(holder: &str, member: &str) -> Value {
    let mut session = json!({"id": "s", "holder": holder, "state": "held", "since": 1});
    if holder == "member" {
        session["member"] = json!({"id": member, "name": "Someone"});
    }
    json!({ "session": session })
}

fn removed(shared: &Shared, id: &str, own: Option<&str>) -> Vec<Value> {
    let mut rows = [json!({ "id": id })];
    shared.attach_removed(&mut rows, own);
    let list = rows[0]["recently_removed"].as_array().cloned();
    list.unwrap_or_default()
}

#[test]
fn every_device_counts_once_by_what_it_is_doing() {
    let (_folder, shared) = hub();
    let mac = connect(&shared, "new", sessions());
    let start = json!({"start": {"reason": "another_starting", "until": 1_900_000_000}});
    let broken = json!({"state": "unavailable", "unavailable_reason": "No runtime."});
    shared.set_devices(
        "new",
        mac,
        vec![
            phone("free", json!({})),
            phone("member", held("member", "qa")),
            phone("local", held("local", "")),
            phone("agent", held("agent", "")),
            phone("start", start),
            phone("broken", broken),
        ],
    );
    // A Mac too old to say who holds a device: only one that is off is known to be free.
    let old = connect(&shared, "old", HostFeatures::default());
    shared.set_devices(
        "old",
        old,
        vec![
            phone("on", json!({})),
            phone("off", json!({"state": "shutdown"})),
        ],
    );
    let load = LoadReport {
        cpu_percent: 90.0,
        memory_percent: 40.0,
        memory_total_bytes: 1,
        starting_device: false,
    };
    shared.set_load("new", mac, load);
    shared.set_load(
        "old",
        old,
        LoadReport {
            cpu_percent: 10.0,
            ..load
        },
    );
    let tally = shared.tally();
    assert_eq!(
        tally["devices"],
        json!({
            "total": 8, "free": 2, "person": 2, "agent": 1, "reserved": 0, "starting": 1,
            "unavailable": 1, "offline": 0, "unknown": 1
        })
    );
    assert_eq!(tally["macs"], json!({"connected": 2, "total": 2}));
    assert_eq!(
        tally["load"],
        json!({"cpu": 50.0, "memory": 40.0, "level": "overloaded", "macs": 2})
    );

    // What a Mac listed when it went away counts as offline, until it leaves the fleet.
    shared.disconnect_host("new", mac);
    let tally = shared.tally();
    assert_eq!(tally["devices"]["offline"], 6);
    assert_eq!(tally["devices"]["total"], 8);
    assert_eq!(tally["macs"], json!({"connected": 1, "total": 2}));
    assert_eq!(tally["load"]["level"], "calm");
    lock(&shared.registry)
        .fleet
        .hosts
        .retain(|mac| mac.id != "new");
    assert_eq!(shared.tally()["devices"]["offline"], 0);
}

#[test]
fn two_connections_of_one_computer_are_shown_as_one_and_their_load_counts_once() {
    let (_folder, shared) = hub();
    let mark = |letter: &str| Some(letter.repeat(22));
    let report = |cpu_percent| LoadReport {
        cpu_percent,
        memory_percent: 40.0,
        memory_total_bytes: 1,
        starting_device: false,
    };
    for (id, machine, cpu) in [
        ("other", mark("b"), 10.0),
        ("people", mark("a"), 90.0),
        ("worker", mark("a"), 90.0),
        ("older", None, 10.0),
        ("wrong", Some("no mark".into()), 10.0),
    ] {
        let connection = connect(&shared, id, sessions());
        // An earlier connection's word is not this one's.
        shared.set_machine(id, connection - 1, mark("a"));
        shared.set_machine(id, connection, machine);
        shared.set_load(id, connection, report(cpu));
    }
    let load = &shared.tally()["load"];
    assert_eq!((&load["cpu"], &load["macs"]), (&json!(30.0), &json!(4)));

    let mut rows = shared.listing();
    // Only what administrators get says which entries are one computer.
    assert!(rows.iter().all(|row| row["computer"].is_null()));
    shared.attach_operations(&mut rows);
    let computers: Vec<_> = rows.iter().map(|row| row["computer"].as_str()).collect();
    assert_eq!(
        computers,
        [None, Some("people"), Some("people"), None, None]
    );
    assert!(!json!(rows).to_string().contains(&"a".repeat(22)));

    // A connection that ends keeps its place, and one that comes back elsewhere leaves it.
    let computer = |id: &str| {
        let mut rows = shared.listing();
        shared.attach_operations(&mut rows);
        let row = rows.iter().find(|row| row["id"] == id).unwrap();
        row["computer"].as_str().map(str::to_owned)
    };
    let connection = lock(&shared.hosts)["people"].connection;
    shared.disconnect_host("people", connection);
    assert_eq!(computer("people").as_deref(), Some("people"));
    assert_eq!(computer("worker").as_deref(), Some("people"));
    let connection = connect(&shared, "people", sessions());
    shared.set_machine("people", connection, mark("c"));
    assert_eq!(computer("people"), None);
    assert_eq!(computer("worker"), None);
}

#[test]
fn a_retired_worker_is_not_counted_as_offline() {
    let (_folder, shared) = hub();
    let mac = connect(&shared, "worker", worker(true));
    shared.set_devices("worker", mac, vec![phone("one", json!({}))]);
    shared.disconnect_host("worker", mac);
    assert_eq!(shared.tally()["devices"]["total"], 0);
}

#[test]
fn a_device_that_left_is_named_to_its_last_holder_until_it_is_back() {
    let (_folder, shared) = hub();
    let mac = connect(&shared, "mac", sessions());
    shared.set_devices(
        "mac",
        mac,
        vec![
            phone("mine", held("member", "qa")),
            phone("idle", json!({})),
            phone("agents", held("agent", "")),
        ],
    );
    // The first list after connecting removes nothing.
    assert!(removed(&shared, "mac", None).is_empty());
    // The person gives the device back, then it goes.
    shared.set_devices(
        "mac",
        mac,
        vec![phone("mine", json!({})), phone("agents", held("agent", ""))],
    );
    shared.set_devices("mac", mac, vec![]);
    let all = removed(&shared, "mac", None);
    assert_eq!(all.len(), 3);
    assert!(all.iter().all(|gone| gone["reason"] == "gone"));
    assert!(all[0]["removed_at"].is_i64());
    let own = removed(&shared, "mac", Some("qa"));
    assert_eq!(own.len(), 1);
    assert_eq!(own[0]["id"], "mine");
    assert_eq!(own[0]["name"], "Phone");
    assert!(removed(&shared, "mac", Some("other")).is_empty());
    // It is not told who held it, not even to an administrator.
    assert!(!json!(all).to_string().contains("qa"));

    shared.set_devices("mac", mac, vec![phone("mine", json!({}))]);
    assert_eq!(removed(&shared, "mac", None).len(), 2);
    assert!(removed(&shared, "mac", Some("qa")).is_empty());
}

#[test]
fn removed_devices_are_bounded_and_forgotten_after_an_hour() {
    let (_folder, shared) = hub();
    let mac = connect(&shared, "mac", sessions());
    let many: Vec<_> = (0..REMOVED_EACH + 6)
        .map(|index| phone(&format!("d{index}"), json!({})))
        .collect();
    shared.set_devices("mac", mac, many);
    shared.set_devices("mac", mac, vec![]);
    assert_eq!(removed(&shared, "mac", None).len(), REMOVED_EACH);

    // An hour later the next list of any Mac drops them.
    let hosts = lock(&shared.hosts);
    let later = now() + 3600;
    shared
        .remembered
        .changed("mac", &hosts["mac"], &[], later, Some(3600));
    drop(hosts);
    assert!(removed(&shared, "mac", None).is_empty());
}

#[test]
fn how_long_a_removed_device_stays_listed_is_a_setting_that_can_be_off() {
    let (_folder, shared) = hub();
    let mac = connect(&shared, "mac", sessions());
    let kept = |removed_devices| {
        shared.set_limits(crate::settings::Limits {
            removed_devices,
            ..Default::default()
        });
    };
    let gone = |mac| {
        shared.set_devices("mac", mac, vec![phone("one", json!({}))]);
        shared.set_devices("mac", mac, vec![]);
    };
    kept(Some(60));
    gone(mac);
    assert_eq!(removed(&shared, "mac", None).len(), 1);
    // A minute later it is no longer listed.
    let hosts = lock(&shared.hosts);
    shared
        .remembered
        .changed("mac", &hosts["mac"], &[], now() + 60, Some(60));
    drop(hosts);
    assert!(removed(&shared, "mac", None).is_empty());

    // Turned off, what was listed is not shown, and nothing new is remembered.
    gone(mac);
    kept(None);
    assert!(removed(&shared, "mac", None).is_empty());
    gone(mac);
    kept(Some(3600));
    assert!(removed(&shared, "mac", None).is_empty());
}

#[test]
fn worker_observation_needs_the_same_connection_backend_device_and_dispatch_state() {
    let (_folder, shared) = hub();
    let ios = || phone("one", json!({}));
    let android = || {
        phone(
            "one",
            json!({"platform":"android","kind":"emulator","state":"shutdown"}),
        )
    };
    let prepared = WorkerPreparation {
        device: "one".into(),
        generation: uuid::Uuid::new_v4().to_string(),
        backend: WorkerBackend::X86sim,
        prestarted: true,
    };
    for features in [sessions(), worker(false)] {
        let mac = connect(&shared, "test", features);
        shared.set_worker_devices("test", mac, vec![ios()], Some(prepared.clone()));
        assert!(shared.worker_of("test", mac).is_none());
    }
    let mac = connect(&shared, "test", worker(true));
    let report =
        |row, observation| shared.set_worker_devices("test", mac, vec![row], Some(observation));
    report(android(), prepared.clone());
    report(
        ios(),
        WorkerPreparation {
            device: "other".into(),
            ..prepared.clone()
        },
    );
    report(
        ios(),
        WorkerPreparation {
            generation: "invalid".into(),
            ..prepared.clone()
        },
    );
    assert!(shared.worker_of("test", mac).is_none());
    report(ios(), prepared.clone());
    let dispatched = |cold| {
        lock(&shared.hosts)["test"]
            .worker_at_dispatch("one", cold)
            .cloned()
    };
    assert_eq!(dispatched(false), Some(prepared.clone()));
    assert!(dispatched(true).is_none());
    let replacement = WorkerPreparation {
        generation: uuid::Uuid::new_v4().to_string(),
        backend: WorkerBackend::Avd,
        prestarted: false,
        ..prepared.clone()
    };
    report(android(), replacement.clone());
    report(ios(), prepared.clone());
    assert!(
        shared.worker_of("test", mac).is_none(),
        "conflicting lifetime"
    );
    let new = connect(&shared, "test", worker(true));
    shared.set_worker_devices("test", new, vec![android()], Some(replacement.clone()));
    report(ios(), prepared);
    assert!(shared.worker_of("test", mac).is_none(), "old connection");
    assert_eq!(dispatched(true), Some(replacement.clone()));
    assert!(dispatched(false).is_none());
    shared.set_worker_devices("test", new, vec![], None);
    assert_eq!(
        shared.worker_of("test", new),
        Some(replacement),
        "retirement can follow the empty list"
    );
}

#[test]
fn a_worker_tells_how_its_prepared_device_stands_and_an_older_one_does_not() {
    let (_folder, shared) = hub();
    let pool = |id: &str| {
        let mut rows = [json!({ "id": id })];
        shared.attach_operations(&mut rows);
        assert_eq!(
            rows[0]["events_url"],
            format!("/api/operations/events?host={id}")
        );
        rows[0].get("pool").cloned()
    };
    let old = connect(&shared, "old", worker(false));
    shared.set_devices("old", old, vec![phone("one", json!({}))]);
    assert_eq!(pool("old"), None);
    let plain = connect(
        &shared,
        "plain",
        HostFeatures {
            events: true,
            ..sessions()
        },
    );
    shared.set_devices("plain", plain, vec![phone("one", json!({}))]);
    assert_eq!(pool("plain"), None);

    let mac = connect(&shared, "new", worker(true));
    let kind = |ready: u8, preparing: u8, target: u8| {
        Some(json!([{
            "platform": "iOS", "model": "Phone",
            "ready": ready, "preparing": preparing, "target": target
        }]))
    };
    let off = json!({"state": "shutdown"});
    shared.set_devices("new", mac, vec![phone("one", off.clone())]);
    assert_eq!(pool("new"), kind(0, 0, 0));
    let warmed = HostEvent {
        event: HostEventKind::Warmed,
        at: now(),
        device: Some("one".into()),
        reason: None,
        count: None,
        more: None,
    };
    // Events of a connection that is over say nothing about this one.
    shared.note_warmed("new", mac + 1, std::slice::from_ref(&warmed));
    assert_eq!(pool("new"), kind(0, 0, 0));
    shared.note_warmed("new", mac, &[warmed]);
    assert_eq!(pool("new"), kind(0, 1, 1));
    shared.set_devices("new", mac, vec![phone("one", json!({}))]);
    assert_eq!(pool("new"), kind(1, 0, 1));
    shared.set_devices("new", mac, vec![phone("one", held("agent", ""))]);
    assert_eq!(pool("new"), kind(0, 0, 1));
}

#[test]
fn a_device_is_out_of_use_since_the_first_list_that_says_so() {
    let (_folder, shared) = hub();
    let mac = connect(&shared, "mac", sessions());
    let broken = || phone("one", json!({"unavailable_reason": "No runtime."}));
    shared.set_devices("mac", mac, vec![broken()]);
    let first = 1_000;
    lock(&shared.hosts)
        .get_mut("mac")
        .unwrap()
        .unavailable
        .insert("one".into(), first);
    shared.set_devices("mac", mac, vec![broken()]);
    let inventory = shared.inventory();
    assert_eq!(inventory.out_of_use.len(), 1);
    assert_eq!(inventory.out_of_use[0].since, first);
    let reason = inventory.out_of_use[0].reason.as_deref();
    assert_eq!(reason, Some("No runtime."));
    // Listed as well when the Mac does not say why.
    shared.set_devices(
        "mac",
        mac,
        vec![phone("one", json!({"state": "unavailable"}))],
    );
    let inventory = shared.inventory();
    assert_eq!(inventory.out_of_use.len(), 1);
    assert_eq!(inventory.out_of_use[0].reason, None);
    shared.set_devices("mac", mac, vec![phone("one", json!({}))]);
    assert!(shared.inventory().out_of_use.is_empty());
}

#[test]
fn a_mac_without_a_free_device_is_told_once_and_again_when_one_is_back() {
    let (_folder, shared) = hub();
    let told = || {
        let kept = shared.notices.events.kept();
        let of_capacity = kept
            .into_iter()
            .filter(|(event, ..)| matches!(event, Event::CapacityEmpty | Event::CapacityBack));
        of_capacity
            .map(|(event, _, detail)| (event.name(), detail.mac.unwrap(), detail.number.unwrap()))
            .collect::<Vec<_>>()
    };
    let taken = |id: &str| phone(id, held("agent", ""));
    let free = |id: &str| phone(id, json!({}));
    let mac = connect(&shared, "mac", sessions());
    // A Mac with nothing to give is not one that ran out.
    shared.set_devices("mac", mac, Vec::new());
    shared.set_devices("mac", mac, vec![free("one"), free("two")]);
    shared.set_devices("mac", mac, vec![taken("one"), free("two")]);
    assert!(told().is_empty());
    shared.set_devices("mac", mac, vec![taken("one"), taken("two")]);
    shared.set_devices("mac", mac, vec![taken("two"), taken("one")]);
    let empty = ("capacity.empty".to_owned(), "mac".to_owned(), 2);
    assert_eq!(told(), std::slice::from_ref(&empty));
    // Connecting again while still empty is no news.
    let mac = connect(&shared, "mac", sessions());
    shared.set_devices("mac", mac, vec![taken("one"), taken("two")]);
    assert_eq!(told().len(), 1);
    // An unavailable device does not count as free.
    let broken = phone("two", json!({"state": "unavailable"}));
    shared.set_devices("mac", mac, vec![taken("one"), broken]);
    assert_eq!(told().len(), 1);
    shared.set_devices("mac", mac, vec![free("one"), taken("two")]);
    let back = ("capacity.back".to_owned(), "mac".to_owned(), 1);
    assert_eq!(told(), [empty, back]);

    // A disposable worker's only device is taken as a rule, and an older Mac cannot say.
    let once = connect(&shared, "once", worker(true));
    shared.set_devices("once", once, vec![taken("one")]);
    let old = connect(&shared, "old", HostFeatures::default());
    shared.set_devices("old", old, vec![taken("one")]);
    assert_eq!(told().len(), 2);
}
