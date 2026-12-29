//! While Tether on a Mac is updated, the hub gives out none of its devices. An administrator's
//! pause of the same Mac is another matter.

use tether_update::{Noted, Report};

use super::circuit_tests::{agent_host, agent_hub};
use super::*;

/// A Mac that reports updates, its connection, what the hub sends it and its devices' revisions.
fn mac(shared: &Shared) -> (u64, mpsc::Receiver<HubMessage>, HashMap<String, String>) {
    named_mac(shared, "one")
}

fn named_mac(
    shared: &Shared,
    name: &str,
) -> (u64, mpsc::Receiver<HubMessage>, HashMap<String, String>) {
    let (receiver, revisions) = agent_host(shared, name);
    let mut hosts = lock(&shared.hosts);
    let host = hosts.get_mut(name).unwrap();
    host.supports_updates = true;
    (host.connection, receiver, revisions)
}

fn report(change: serde_json::Value) -> Report {
    let mut update = serde_json::json!({"id": "a1", "from": "0.7.0", "to": "0.8.0",
                                        "stage": "waiting", "started_at": 5});
    for (key, value) in change.as_object().unwrap() {
        update[key] = value.clone();
    }
    serde_json::from_value(serde_json::json!({"allowed": true, "update": update})).unwrap()
}

fn drain(shared: &Shared, drain: bool) {
    let mut hosts = lock(&shared.hosts);
    let host = hosts.get_mut("one").unwrap();
    host.drain_agents = drain;
    host.queue.refresh();
}

fn answer(receiver: &mut mpsc::Receiver<HubMessage>) -> Option<Noted> {
    match receiver.try_recv() {
        Ok(HubMessage::UpdateNoted(noted)) => Some(noted),
        Ok(_) => panic!("another message"),
        Err(_) => None,
    }
}

#[tokio::test]
async fn an_update_waits_for_the_holds_and_keeps_new_ones_away() {
    let (_folder, shared) = agent_hub();
    let (connection, mut receiver, revisions) = mac(&shared);
    let blockers = |device: &str| shared.blockers("one", device, &revisions[device], None, None);
    let held = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();

    // Nothing is held back while the update only looks and copies.
    shared.set_updates(
        "one",
        connection,
        report(serde_json::json!({"stage": "copying"})),
    );
    assert_eq!(answer(&mut receiver), None);
    drop(shared.reserve_agent("one", "b", &revisions["b"]).unwrap());

    shared.set_updates("one", connection, report(serde_json::json!({})));
    let holds = |holds| Noted {
        id: "a1".into(),
        holds,
    };
    assert_eq!(answer(&mut receiver), Some(holds(Some(1))));
    assert!(blockers("b").contains(&Code::Updating));
    for refused in [
        shared.reserve_agent("one", "b", &revisions["b"]).err(),
        shared.reserve_inspection("one", "b", &revisions["b"]).err(),
    ] {
        assert!(matches!(refused, Some(CircuitError::Busy)));
    }
    // A booking waits for the Mac and gets the device when the update is over.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut waiting = Box::pin(shared.wait_agent("one", "b", &revisions["b"], "ci", deadline));
    assert!(
        tokio::time::timeout(Duration::from_millis(15), &mut waiting)
            .await
            .is_err()
    );
    drop(held);
    shared.set_updates("one", connection, report(serde_json::json!({})));
    assert_eq!(answer(&mut receiver), Some(holds(Some(0))));
    assert!(
        tokio::time::timeout(Duration::from_millis(15), &mut waiting)
            .await
            .is_err()
    );

    let ended = serde_json::json!({"stage": "restarting", "outcome": "updated"});
    shared.set_updates("one", connection, report(ended.clone()));
    assert_eq!(answer(&mut receiver), Some(holds(None)));
    drop(waiting.await.unwrap());
    // What the hub noted is not answered again.
    let mut noted = report(ended);
    noted.update.as_mut().unwrap().noted = true;
    shared.set_updates("one", connection, noted);
    assert_eq!(answer(&mut receiver), None);
}

#[tokio::test]
async fn neither_pause_ends_the_other() {
    let (_folder, shared) = agent_hub();
    let (connection, _receiver, revisions) = mac(&shared);
    let blockers = || {
        let found = shared.blockers("one", "a", &revisions["a"], None, None);
        let pauses = [Code::AgentDrain, Code::Updating];
        found
            .into_iter()
            .filter(|code| pauses.contains(code))
            .collect::<Vec<_>>()
    };
    let running = || report(serde_json::json!({"stage": "installing"}));
    let ended = || {
        report(
            serde_json::json!({"stage": "returning", "outcome": "failed",
                                  "reason": "not_started", "failed_at": "restarting"}),
        )
    };

    // Paused by the administrator before the update, and still afterwards.
    drain(&shared, true);
    shared.set_updates("one", connection, running());
    assert_eq!(blockers(), [Code::AgentDrain, Code::Updating]);
    shared.set_updates("one", connection, ended());
    assert_eq!(blockers(), [Code::AgentDrain]);
    assert!(shared.reserve_agent("one", "a", &revisions["a"]).is_err());

    // Resumed during the update: the update goes on holding the devices back.
    shared.set_updates("one", connection, running());
    drain(&shared, false);
    assert_eq!(blockers(), [Code::Updating]);
    assert!(shared.reserve_agent("one", "a", &revisions["a"]).is_err());
    shared.set_updates("one", connection, ended());
    assert_eq!(blockers(), []);
    assert!(shared.reserve_agent("one", "a", &revisions["a"]).is_ok());
}

#[tokio::test]
async fn a_mac_that_connects_during_its_update_gives_out_nothing_before_its_first_report() {
    let (_folder, shared) = agent_hub();
    let record = HostRecord {
        device_tags: Default::default(),
        drain_agents: false,
        id: "one".into(),
        name: "one".into(),
        token_hash: "one".into(),
        created_at: now(),
    };
    let (sender, _receiver) = mpsc::channel(4);
    let features = HostFeatures {
        updates: true,
        updating: true,
        ..HostFeatures::default()
    };
    let connection = shared.attach_host(
        &record,
        sender,
        "0.7.0".into(),
        features,
        CancellationToken::new(),
        Default::default(),
    );
    let paused = || lock(&shared.hosts)["one"].takes_no_grants();
    assert!(paused());
    // The word of a connection that is gone counts for nothing.
    shared.set_updates("one", connection + 1, Report::default());
    assert!(paused());
    shared.set_updates("one", connection, Report::default());
    assert!(!paused());
}

/// What the event history keeps of what happened since the last call, as if every minute were
/// over.
fn rows(shared: &Shared) -> Vec<crate::journal::Record> {
    let journal = &shared.notices.events;
    shared.operations.reports.close(journal, None);
    journal.take(None)
}

/// Events about updates and the count of what was turned away, of Mac `one`.
fn of_updates(rows: &[crate::journal::Record]) -> Vec<(Event, Option<&str>, Option<i64>)> {
    rows.iter()
        .filter(|row| row.detail.mac.as_deref() == Some("one"))
        .map(|row| (row.event, row.detail.device.as_deref(), row.detail.number))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn invented_updates_fill_neither_the_history_nor_the_place_of_one_that_was_asked_for() {
    let (_folder, shared) = agent_hub();
    let shared = Arc::new(shared);
    let (connection, mut receiver, _) = mac(&shared);
    agent_host(&shared, "two");
    rows(&shared);
    let invent = |from: u32| {
        for n in from..from + 2000 {
            let update = serde_json::json!({"id": format!("x{n}"), "to": format!("9.{n}.0")});
            shared.set_updates("one", connection, report(update));
        }
    };
    invent(0);
    let kept = rows(&shared);
    let found = of_updates(&kept);
    assert_eq!(found.len(), 121);
    assert_eq!(found[120], (Event::WorkerLimited, None, Some(1880)));

    // In the next minute the Mac is as noisy, and then gets a request from an administrator.
    invent(2000);
    shared.set_updates("one", connection, Report::default());
    while receiver.try_recv().is_ok() {}
    let taken = Report {
        allowed: true,
        ..Report::default()
    };
    shared.set_updates("one", connection, taken);
    let ask = crate::updates::Ask {
        hosts: vec!["one".into()],
        ..Default::default()
    };
    assert!(crate::updates::begin(&shared, &ask, &crate::administration::By::Local).is_ok());
    let Some(HubMessage::Update(request)) = receiver.recv().await else {
        panic!("the request")
    };
    let real = |change: serde_json::Value| {
        let mut said = report(change);
        let update = said.update.as_mut().unwrap();
        (update.id, update.to) = (request.id.clone(), Some(request.version));
        said
    };
    let ended = serde_json::json!({"stage": "restarting", "outcome": "updated"});
    for _ in 0..3 {
        shared.set_updates("one", connection, real(serde_json::json!({})));
    }
    shared.set_updates("one", connection, real(ended.clone()));
    // Its places are used up: going back and forth between two ids gets it no more of them.
    for n in 0..50 {
        let other = serde_json::json!({"id": format!("y{n}"), "to": "9.0.1"});
        shared.set_updates("one", connection, report(other));
        shared.set_updates("one", connection, real(ended.clone()));
    }
    // Repeats of another Mac's event are still joined.
    for _ in 0..3 {
        let detail = crate::journal::Detail::mac("two", None).reason("critical");
        (shared.notices.events).record_detail(Event::MemoryPressure, None, detail);
    }
    let kept = rows(&shared);
    let version = format!("tether-{}", request.version);
    let of_real: Vec<Event> = of_updates(&kept)
        .into_iter()
        .filter(|(_, device, _)| *device == Some(version.as_str()))
        .map(|(event, ..)| event)
        .collect();
    assert_eq!(of_real, [Event::UpdateStarted, Event::UpdateFinished]);
    // The minute's 120, the start and the end asked for, and the count of the rest.
    assert!(of_updates(&kept).len() <= 123, "{}", kept.len());
    let of_two = kept.iter().filter(|row| row.event == Event::MemoryPressure);
    assert_eq!(of_two.map(|row| row.repeated).collect::<Vec<_>>(), [0, 2]);
}

#[tokio::test(start_paused = true)]
async fn a_noisy_minute_keeps_the_place_of_an_update_and_what_did_not_fit_is_told_later() {
    use tether_hub_link::protocol::{HostEvent, HostEventKind};
    let (_folder, shared) = agent_hub();
    let (connection, mut receiver, _) = mac(&shared);
    rows(&shared);
    let noise = vec![
        HostEvent {
            event: HostEventKind::WorkerPressure,
            at: now(),
            device: None,
            reason: Some("critical".into()),
            count: None,
            more: None,
        };
        500
    ];
    let from = crate::operations::host_events::Sender {
        mac: "one",
        label: "one",
        connection,
        previous_end: None,
        worker: None,
    };
    let at = tokio::time::Instant::now();
    (shared.operations.reports).receive(&shared.notices.events, &from, noise, 0, at);
    // Started by the person at the Mac, so the hub cannot tell it from an invented one.
    let said = |id: &str, change: serde_json::Value| {
        let mut said = report(change);
        said.update.as_mut().unwrap().id = id.into();
        shared.set_updates("one", connection, said);
    };
    let failed = serde_json::json!({"stage": "installing", "outcome": "failed",
                                    "failed_at": "installing", "reason": "install_failed"});
    let events = || {
        let kept = shared.notices.events.kept();
        let names = kept.iter().map(|(event, ..)| *event);
        names
            .filter(|event| matches!(event, Event::UpdateStarted | Event::UpdateFailed))
            .collect::<Vec<_>>()
    };
    said("a1", serde_json::json!({}));
    said("a1", failed.clone());
    assert_eq!(events(), [Event::UpdateStarted, Event::UpdateFailed]);
    while receiver.try_recv().is_ok() {}
    // Another one in the same minute has no place, and its Mac is not told that it has.
    for _ in 0..3 {
        said("a2", serde_json::json!({"stage": "copying"}));
    }
    said("a2", failed.clone());
    assert_eq!(events().len(), 2);
    assert_eq!(answer(&mut receiver), None);
    tokio::time::advance(Duration::from_secs(61)).await;
    said("a2", failed);
    assert_eq!(events()[2..], [Event::UpdateFailed]);
    let noted = Noted {
        id: "a2".into(),
        holds: None,
    };
    assert_eq!(answer(&mut receiver), Some(noted));
    // 380 of the noise, the start and the end, each counted once.
    let kept = rows(&shared);
    let limited = kept.iter().find(|row| row.event == Event::WorkerLimited);
    assert_eq!(limited.unwrap().detail.number, Some(382));
}

#[tokio::test(start_paused = true)]
async fn a_mac_that_never_stops_installing_gives_way_to_the_next_after_two_hours() {
    let (_folder, shared) = agent_hub();
    let shared = Arc::new(shared);
    let (one, mut to_one, _) = named_mac(&shared, "one");
    let (two, mut to_two, _) = named_mac(&shared, "two");
    for (name, connection) in [("one", one), ("two", two)] {
        let takes = Report {
            allowed: true,
            ..Report::default()
        };
        shared.set_updates(name, connection, takes);
    }
    let ask = crate::updates::Ask {
        hosts: vec!["one".into(), "two".into()],
        ..Default::default()
    };
    let view = crate::updates::begin(&shared, &ask, &crate::administration::By::Local)
        .ok()
        .unwrap();
    let job = view["id"].as_str().unwrap();
    let asked = tokio::time::Instant::now();
    let Some(HubMessage::Update(first)) = to_one.recv().await else {
        panic!("the first request")
    };
    let said = |id: &str, change: serde_json::Value| {
        let mut said = report(change);
        said.update.as_mut().unwrap().id = id.into();
        said
    };
    let working = || said(&first.id, serde_json::json!({"stage": "installing"}));
    let second = loop {
        shared.set_updates("one", one, working());
        tokio::time::sleep(Duration::from_secs(5)).await;
        match to_two.try_recv() {
            Ok(HubMessage::Update(second)) => break second,
            Ok(_) => panic!("another message"),
            Err(_) => assert!(asked.elapsed() < Duration::from_secs(3 * 3600), "no turn"),
        }
    };
    let limit = Duration::from_secs(2 * 3600);
    let took = asked.elapsed();
    assert!(took >= limit && took < limit + Duration::from_secs(60));
    let row = |index: usize| shared.updates.view(job).unwrap()["hosts"][index].clone();
    assert_eq!(row(0)["result"], "unknown");
    assert_eq!(row(0)["reason"], "outcome_unknown");
    // What it says afterwards is no news until it ended, and holds nobody up.
    shared.set_updates("one", one, working());
    assert_eq!(row(0)["result"], "unknown");
    let updated = serde_json::json!({"stage": "restarting", "outcome": "updated"});
    shared.set_updates("two", two, said(&second.id, updated.clone()));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(shared.updates.view(job).unwrap()["settled"], true);
    assert_eq!(row(1)["result"], "updated");
    shared.set_updates("one", one, said(&first.id, updated));
    assert_eq!(row(0)["result"], "updated");
}

/// Why the count is 0 at once for a Mac whose connection broke while its update waited: the holds
/// ended with that connection, and whoever waits for the Mac has no device yet.
#[tokio::test]
async fn holds_end_with_the_connection_and_a_mac_that_is_back_in_its_update_gets_none() {
    let (_folder, shared) = agent_hub();
    let (connection, mut receiver, revisions) = mac(&shared);
    let held = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
    shared.set_updates("one", connection, report(serde_json::json!({})));
    let holds = |holds| Noted {
        id: "a1".into(),
        holds: Some(holds),
    };
    assert_eq!(answer(&mut receiver), Some(holds(1)));

    // The Mac connects again. Its hello says that it is being updated.
    let (connection, mut receiver, revisions) = mac(&shared);
    lock(&shared.hosts).get_mut("one").unwrap().updating = true;
    // This ends the booking, and the Mac ends its side with the old connection too.
    assert!(held.disconnected.is_cancelled() && held.host_gone());
    // A booking that waited for the Mac to return joins its queue, and holds nothing.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut waiting = Box::pin(shared.wait_agent("one", "a", &revisions["a"], "ci", deadline));
    assert!(
        tokio::time::timeout(Duration::from_millis(15), &mut waiting)
            .await
            .is_err()
    );
    shared.set_updates("one", connection, report(serde_json::json!({})));
    assert_eq!(answer(&mut receiver), Some(holds(0)));
    // It still waits, and has the device once the update is over.
    let ended = serde_json::json!({"stage": "restarting", "outcome": "updated"});
    shared.set_updates("one", connection, report(ended));
    let got = waiting.await.unwrap();
    // The end of the old hold does not touch the new one.
    drop(held);
    assert!(!got.disconnected.is_cancelled());
}
