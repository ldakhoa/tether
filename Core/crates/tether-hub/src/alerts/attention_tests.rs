//! The attention list: what is on it, in which order, and what takes it off again.

use super::attention::{Facts, LIMIT};
use super::*;
use crate::fleet::{Inventory, OutOfUse};

const START: i64 = 1_800_000_000;

fn facts() -> Facts {
    Facts {
        fleet: HashMap::from([("studio".to_owned(), "Studio Mac".to_owned())]),
        ..Facts::default()
    }
}

/// The hub started long ago, with `studio` enrolled and connected.
fn live() -> Live {
    Live {
        macs: vec![("studio".into(), "Studio Mac".into())],
        connected: HashSet::from(["studio".to_owned()]),
        last_seen: HashMap::from([("studio".to_owned(), START)]),
        started: START - 86_400,
        ..Live::default()
    }
}

fn tell(watch: &mut Watch, event: Event, at: i64, reason: Option<&str>, device: Option<&str>) {
    let mut detail = Detail::mac("studio", Some("Studio Mac"));
    detail.reason = reason.map(str::to_owned);
    detail.device = device.map(str::to_owned);
    assert!(uses(event, &detail), "the journal keeps it for the list");
    watch.event(event, at, &detail);
}

fn list(watch: &mut Watch, at: i64, live: &Live, facts: &Facts) -> Vec<Value> {
    let answer = watch.attention(at, live, facts);
    assert_eq!(answer["now"], at);
    answer["items"].as_array().unwrap().clone()
}

fn kinds(items: &[Value]) -> Vec<&str> {
    let kinds = items.iter().map(|item| item["kind"].as_str().unwrap());
    kinds.collect()
}

#[test]
fn nothing_is_listed_for_a_fleet_that_is_well() {
    let mut watch = Watch::default();
    assert_eq!(
        watch.attention(START, &live(), &facts()),
        json!({"total": 0, "items": [], "now": START})
    );
}

#[test]
fn problems_come_first_and_each_goes_with_its_cause() {
    let mut watch = Watch::default();
    tell(&mut watch, Event::Draining, START, None, None);
    tell(&mut watch, Event::DiskPressure, START + 1, None, None);
    tell(
        &mut watch,
        Event::DeviceQuarantined,
        START + 2,
        None,
        Some("one"),
    );
    let mut live = live();
    live.waiting = vec![
        ("studio".into(), None, WAITING_FOR),
        ("studio".into(), None, WAITING_FOR + 50),
        ("studio".into(), None, 3),
    ];
    live.certificate = Some(START + 3 * 86_400);
    let mut facts = facts();
    facts.paused.insert("studio".into());
    facts.inventory.out_of_use.push(OutOfUse {
        mac: "studio".into(),
        device: "two".into(),
        name: "Phone".into(),
        reason: Some("The runtime is not installed.".into()),
        since: START - 5,
    });
    let at = START + 10;
    let items = list(&mut watch, at, &live, &facts);
    let mut found = kinds(&items);
    assert_eq!(items[0]["severity"], "problem");
    let severities: Vec<_> = items
        .iter()
        .map(|item| item["severity"] == "warning")
        .collect();
    assert!(severities.is_sorted(), "{severities:?}");
    found.sort_unstable();
    assert_eq!(
        found,
        [
            "booking.waiting",
            "certificate.due",
            "cleanup.unconfirmed",
            "device.unavailable",
            "disk.low",
            "mac.drained"
        ]
    );
    let of = |kind: &str| items.iter().find(|item| item["kind"] == kind).unwrap();
    let waiting = of("booking.waiting");
    assert_eq!(waiting["count"], 2, "only those over the limit");
    assert_eq!(waiting["since"], at - WAITING_FOR - 50);
    assert_eq!(of("mac.drained")["count"], 3, "all that wait on it");
    assert_eq!(of("mac.drained")["since"], START);
    assert_eq!(of("mac.drained")["action"], json!({"kind": "resume"}));
    assert_eq!(of("cleanup.unconfirmed")["device_id"], "one");
    assert_eq!(of("device.unavailable")["device"], "Phone");
    assert_eq!(of("device.unavailable")["label"], "Studio Mac");

    // The causes end one by one.
    tell(&mut watch, Event::Resumed, at, None, None);
    facts.paused.clear();
    tell(&mut watch, Event::DeviceDeleted, at, None, Some("one"));
    facts.inventory = Inventory::default();
    live.waiting.clear();
    live.certificate = None;
    assert_eq!(kinds(&list(&mut watch, at, &live, &facts)), ["disk.low"]);
    let later = at + DISK_STALE + 1;
    assert!(list(&mut watch, later, &live, &facts).is_empty());
}

#[test]
fn a_mac_that_is_away_is_listed_with_when_it_was_last_seen_and_a_finished_worker_is_not() {
    let mut watch = Watch::default();
    let gone = Live {
        connected: HashSet::new(),
        ..live()
    };
    assert!(list(&mut watch, START + OFFLINE_AFTER - 1, &gone, &facts()).is_empty());
    let items = list(&mut watch, START + OFFLINE_AFTER, &gone, &facts());
    assert_eq!(kinds(&items), ["mac.offline"]);
    assert_eq!(items[0]["since"], START);
    assert_eq!(items[0]["host_id"], "studio");
    assert_eq!(items[0]["severity"], "problem");
    assert_eq!(items[0]["action"]["kind"], "guide");
    assert!(list(&mut watch, START + OFFLINE_AFTER, &live(), &facts()).is_empty());

    // A disposable worker that closed its link normally has finished.
    tell(
        &mut watch,
        Event::Connected,
        START,
        Some("single-use"),
        None,
    );
    tell(&mut watch, Event::Disconnected, START, Some("closed"), None);
    assert!(list(&mut watch, START + 1000, &gone, &facts()).is_empty());
    // One that went away without a word is missed.
    tell(
        &mut watch,
        Event::Connected,
        START,
        Some("single-use"),
        None,
    );
    tell(
        &mut watch,
        Event::Disconnected,
        START,
        Some("went-away"),
        None,
    );
    assert_eq!(list(&mut watch, START + 1000, &gone, &facts()).len(), 1);
}

#[test]
fn single_events_stay_until_they_are_over_or_a_day_has_passed() {
    let day = 24 * 60 * 60;
    let mut watch = Watch::default();
    tell(
        &mut watch,
        Event::Refused,
        START,
        Some("token-expired"),
        None,
    );
    tell(
        &mut watch,
        Event::Refused,
        START + 60,
        Some("token-expired"),
        None,
    );
    tell(&mut watch, Event::DeviceAbsent, START, None, Some("one"));
    let items = list(&mut watch, START + 61, &live(), &facts());
    assert_eq!(kinds(&items), ["mac.refused", "device.lost"]);
    assert_eq!(items[0]["since"], START, "the first refusal");
    // The device is back.
    let mut back = facts();
    let listed = ("studio".to_owned(), "one".to_owned());
    back.inventory.listed.insert(listed);
    assert_eq!(
        kinds(&list(&mut watch, START + 62, &live(), &back)),
        ["mac.refused"]
    );
    // The Mac connects with a new token.
    tell(&mut watch, Event::Connected, START + 70, None, None);
    assert!(list(&mut watch, START + 71, &live(), &facts()).is_empty());

    tell(
        &mut watch,
        Event::DeviceQuarantined,
        START,
        None,
        Some("one"),
    );
    assert_eq!(
        list(&mut watch, START + day - 1, &live(), &facts()).len(),
        1
    );
    assert!(list(&mut watch, START + day, &live(), &facts()).is_empty());

    // Nothing is left of a Mac that was removed.
    tell(
        &mut watch,
        Event::DeviceQuarantined,
        START,
        None,
        Some("one"),
    );
    let nobody = Facts::default();
    let nothing = Live::default();
    assert!(list(&mut watch, START + 1, &nothing, &nobody).is_empty());
}

#[test]
fn alerts_given_up_and_a_refused_file_are_about_the_hub() {
    let mut watch = Watch::default();
    let failed = Detail {
        label: Some("ops-slack".into()),
        reason: Some("timeout".into()),
        ..Detail::default()
    };
    assert!(uses(Event::AlertFailed, &failed));
    watch.event(Event::AlertFailed, START, &failed);
    let refused = Detail::default().reason("settings-json");
    watch.event(Event::ReloadFailed, START + 5, &refused);
    watch.event(Event::ReloadFailed, START + 9, &refused);
    let items = list(&mut watch, START + 10, &live(), &facts());
    assert_eq!(kinds(&items), ["settings.refused", "alert.failed"]);
    assert_eq!(items[0]["since"], START + 5);
    assert_eq!(items[0]["host_id"], Value::Null);
    assert!(items[0]["file"].is_string());
    assert_eq!(items[0]["device_id"], Value::Null);
    assert_eq!(items[1]["label"], "ops-slack");
    assert_eq!(items[1]["reason"], "timeout");
    watch.delivered("ops-slack");
    watch.event(Event::Reloaded, START + 11, &refused);
    assert!(list(&mut watch, START + 12, &live(), &facts()).is_empty());
}

#[test]
fn the_list_is_bounded_and_says_how_many_there_are() {
    let mut watch = Watch::default();
    let mut facts = facts();
    for index in 0..LIMIT + 5 {
        facts.inventory.out_of_use.push(OutOfUse {
            mac: "studio".into(),
            device: format!("d{index}"),
            name: "Phone".into(),
            reason: Some("No runtime.".into()),
            since: START,
        });
    }
    let answer = watch.attention(START, &live(), &facts);
    assert_eq!(answer["total"], LIMIT + 5);
    assert_eq!(answer["items"].as_array().unwrap().len(), LIMIT);
}

#[test]
fn every_guide_an_item_points_to_has_that_heading() {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs");
    let anchor = |heading: &str| -> String {
        let kept = heading.trim_start_matches('#').trim().to_lowercase();
        let kept = kept
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-');
        kept.map(|c| if c == ' ' { '-' } else { c }).collect()
    };
    for guide in attention::guides() {
        let (file, wanted) = guide.split_once('#').unwrap();
        let text = std::fs::read_to_string(docs.join(file)).unwrap();
        let headings = text.lines().filter(|line| line.starts_with('#'));
        assert!(
            headings.map(anchor).any(|found| found == wanted),
            "{guide} is not in the guides"
        );
    }
}

#[test]
fn a_cleanup_only_a_person_can_finish_is_listed_until_it_recovers() {
    let mut watch = Watch::default();
    tell(
        &mut watch,
        Event::CleanupAbandoned,
        START,
        Some("waiting-0m"),
        Some("one"),
    );
    let items = list(&mut watch, START + 1, &live(), &facts());
    assert_eq!(kinds(&items), ["cleanup.unconfirmed"]);
    assert_eq!(items[0]["device_id"], "one");
    // Another attempt changes nothing for the person: the journal does not even keep it here.
    let detail = Detail::mac("studio", Some("Studio Mac")).device("one");
    assert!(!uses(Event::CleanupRetried, &detail));
    tell(
        &mut watch,
        Event::CleanupRecovered,
        START + 2,
        Some("waiting-1m"),
        Some("one"),
    );
    assert!(list(&mut watch, START + 3, &live(), &facts()).is_empty());
}

#[test]
fn what_a_pool_reports_stays_until_the_pool_says_it_is_over() {
    let mut watch = Watch::default();
    let day = 24 * 60 * 60;
    let pool = |slot: Option<u8>, baseline: Option<&str>, device: Option<&str>| {
        let mut detail = Detail::mac("studio", Some("Studio Mac"));
        detail.more.pool = Some("pool-1".into());
        detail.more.slot = slot;
        detail.more.baseline = baseline.map(str::to_owned);
        detail.device = device.map(str::to_owned);
        detail
    };
    let target = pool(None, Some("shop@1"), None);
    let parked = pool(Some(2), None, Some("one"));
    let foreign = pool(Some(3), None, Some("two"));
    let mut tell = |event, at, detail: &Detail| {
        assert!(uses(event, detail), "the journal keeps it for the list");
        watch.event(event, at, detail);
    };
    tell(
        Event::TargetMissed,
        START,
        &target.clone().number(2).reason("limit_memory"),
    );
    tell(Event::PurgeFailed, START + 1, &parked);
    tell(
        Event::DeviceForeignState,
        START + 2,
        &foreign.clone().reason("stopped"),
    );
    let items = list(&mut watch, START + 3, &live(), &facts());
    assert_eq!(
        kinds(&items),
        ["cleanup.unconfirmed", "pool.below-target", "device.foreign"]
    );
    assert_eq!(
        (&items[0]["slot"], &items[0]["device_id"]),
        (&json!(2), &json!("one"))
    );
    assert_eq!(items[1]["baseline"], "shop@1");
    assert_eq!(items[1]["count"], 2);
    assert_eq!(items[1]["reason"], "limit_memory");
    assert_eq!(items[1]["device_id"], Value::Null);
    assert_eq!(
        (&items[2]["slot"], &items[2]["reason"]),
        (&json!(3), &json!("stopped"))
    );

    // A target and a device last as long as they do; a parked slot is listed for a day.
    let items = list(&mut watch, START + 2 * day, &live(), &facts());
    assert_eq!(kinds(&items), ["pool.below-target", "device.foreign"]);

    // The end of something earlier, brought late, ends nothing that began since.
    watch.event(Event::TargetMet, START - 60, &target);
    watch.event(Event::DeviceForeignEnded, START + 60, &foreign);
    let items = list(&mut watch, START + day, &live(), &facts());
    assert_eq!(kinds(&items), ["pool.below-target"]);
    // Another worker of the pool may bring the end.
    let mut other = target.clone();
    other.mac = Some("another".into());
    watch.event(Event::TargetMet, START + 60, &other);
    assert!(list(&mut watch, START + day, &live(), &facts()).is_empty());

    watch.event(Event::PurgeFailed, START + 70, &parked);
    watch.event(Event::DevicePurged, START + 80, &parked);
    assert!(list(&mut watch, START + 90, &live(), &facts()).is_empty());

    // The worker that parked the slot said so under its own name. Clearing the slot ends both.
    let own = Detail::mac("studio", Some("Studio Mac")).device("one");
    let mut cleared = parked.clone();
    cleared.mac = Some("another".into());
    watch.event(Event::DeviceQuarantined, START + 100, &own);
    watch.event(Event::DevicePurged, START + 99, &cleared);
    let items = list(&mut watch, START + 101, &live(), &facts());
    assert_eq!(kinds(&items), ["cleanup.unconfirmed"], "that was earlier");
    let mut stranger = cleared.clone();
    stranger.mac = Some("stranger".into());
    stranger.more.pool = Some("pool-2".into());
    watch.event(Event::DevicePurged, START + 105, &stranger);
    let items = list(&mut watch, START + 106, &live(), &facts());
    assert_eq!(
        kinds(&items),
        ["cleanup.unconfirmed"],
        "another pool's word"
    );
    watch.event(Event::DevicePurged, START + 110, &cleared);
    assert!(list(&mut watch, START + 111, &live(), &facts()).is_empty());

    // Nothing is left of a pool whose workers were removed.
    watch.event(Event::TargetMissed, START, &target);
    let nobody = Facts::default();
    assert!(list(&mut watch, START + 1, &Live::default(), &nobody).is_empty());
}

#[test]
fn a_simulator_that_was_not_in_its_sandbox_is_listed_until_one_is() {
    let mut watch = Watch::default();
    let outside = Some("sandbox_process_outside");
    tell(&mut watch, Event::SimulatorProblem, START, outside, None);
    // Other problems of simulators are in the journal alone.
    let service = Some("service_not_answering");
    let mut other = Detail::mac("studio", Some("Studio Mac"));
    other.more.pool = Some("pool-1".into());
    other.more.baseline = Some("shop@1".into());
    watch.event(
        Event::SimulatorProblem,
        START,
        &other.clone().reason(service.unwrap()),
    );
    let items = list(&mut watch, START + 1, &live(), &facts());
    assert_eq!(kinds(&items), ["simulator.sandbox-failed"]);
    assert_eq!(items[0]["severity"], "problem");
    assert_eq!(items[0]["host_id"], "studio");
    assert_eq!(items[0]["reason"], "sandbox_process_outside");
    assert_eq!(items[0]["baseline"], Value::Null);
    assert_eq!(
        items[0]["action"]["anchor"],
        "fleet-disposable-workers.md#simulators-in-a-sandbox"
    );
    // A cold worker joining and service recovery say nothing about the sandbox.
    let single = Some("single-use");
    tell(&mut watch, Event::Connected, START + 2, single, None);
    tell(
        &mut watch,
        Event::SimulatorRecovered,
        START + 3,
        service,
        None,
    );
    tell(
        &mut watch,
        Event::SimulatorRecovered,
        START - 1,
        Some("sandbox"),
        None,
    );
    assert_eq!(list(&mut watch, START + 4, &live(), &facts()).len(), 1);
    tell(
        &mut watch,
        Event::SimulatorRecovered,
        START + 5,
        Some("sandbox"),
        None,
    );
    assert!(list(&mut watch, START + 6, &live(), &facts()).is_empty());

    // A worker without a link tells it by way of its supervisor, about the baseline.
    let missing = other.clone().reason("sandbox_library_missing");
    watch.event(Event::SimulatorProblem, START + 10, &missing);
    let items = list(&mut watch, START + 11, &live(), &facts());
    assert_eq!(kinds(&items), ["simulator.sandbox-failed"]);
    assert_eq!(items[0]["baseline"], "shop@1");
    assert_eq!(items[0]["device_id"], Value::Null);
    let passed = other.clone().reason("sandbox");
    watch.event(Event::SimulatorRecovered, START + 9, &passed);
    watch.event(Event::SimulatorRecovered, START + 11, &other);
    assert_eq!(list(&mut watch, START + 12, &live(), &facts()).len(), 1);
    let mut another = passed.clone();
    another.more.slot = Some(2);
    another.more.baseline = Some("shop@2".into());
    watch.event(Event::SimulatorRecovered, START + 13, &another);
    assert_eq!(list(&mut watch, START + 14, &live(), &facts()).len(), 1);
    another.more.baseline = Some("shop@1".into());
    watch.event(Event::SimulatorRecovered, START + 20, &another);
    assert!(list(&mut watch, START + 21, &live(), &facts()).is_empty());

    // Without word of its end it is listed for a day.
    watch.event(Event::SimulatorProblem, START + 30, &missing);
    let day = 24 * 60 * 60;
    assert!(list(&mut watch, START + 30 + day, &live(), &facts()).is_empty());
}

#[test]
fn what_a_mac_refuses_to_use_is_listed_until_it_is_over() {
    let mut watch = Watch::default();
    let mut tell = |event, at, reason: &str, slot: Option<u8>| {
        let mut detail = Detail::mac("studio", Some("Studio Mac")).reason(reason);
        detail.more.pool = slot.map(|_| "pool-1".into());
        detail.more.slot = slot;
        assert!(uses(event, &detail), "the journal keeps it for the list");
        watch.event(event, at, &detail);
    };
    tell(Event::HostRefused, START, "adb-server", None);
    tell(Event::HostRefused, START + 1, "folder-open", Some(2));
    tell(Event::HostRefused, START + 2, "folder-open", Some(3));
    // The end of one slot's is not that of another, nor of another reason.
    tell(Event::HostRefusalEnded, START + 3, "folder-open", Some(3));
    tell(Event::HostRefusalEnded, START + 3, "device-set", Some(2));
    let items = list(&mut watch, START + 4, &live(), &facts());
    assert_eq!(kinds(&items), ["host.refused", "host.refused"]);
    assert_eq!(items[0]["severity"], "problem");
    assert_eq!(items[0]["reason"], "adb-server");
    assert_eq!(items[0]["label"], "Studio Mac");
    assert_eq!(items[0]["since"], START);
    let anchor = "fleet-troubleshooting.md#what-a-host-refuses-to-trust";
    assert_eq!(
        items[0]["action"],
        json!({"kind": "guide", "anchor": anchor})
    );
    assert_eq!(items[1]["reason"], "folder-open");
    assert_eq!(
        (&items[1]["pool"], &items[1]["slot"]),
        (&json!("pool-1"), &json!(2))
    );

    // A Mac that ended before it was put right never says so: the item goes after a day.
    let items = list(&mut watch, START + 24 * 60 * 60, &live(), &facts());
    assert_eq!(items.len(), 1);
    assert!(list(&mut watch, START + 24 * 60 * 60 + 1, &live(), &facts()).is_empty());
}
