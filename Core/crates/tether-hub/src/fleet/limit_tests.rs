//! The limits a hub applies while it runs (`settings.json`): queue depth, devices per account,
//! the idle limit sent to a Mac, and the file being followed without losing a hold.
use super::circuit_tests::{agent_host, agent_hub};
use super::*;
use crate::settings::{Applied, Limits};
use std::future::Future;

/// Polls `future` once and fails when it is already done: it must be waiting.
async fn parked<F: Future + Unpin>(future: &mut F) {
    tokio::select! {
        biased;
        _ = future => panic!("expected to wait, but it finished"),
        () = std::future::ready(()) => {}
    }
}

fn deadline() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(30)
}

/// The Mac lists an iPad and an emulator alongside the other Macs' iPhones.
fn mixed(shared: &Shared, id: &str, android: &str) -> HashMap<String, String> {
    let (connection, mut devices) = {
        let hosts = lock(&shared.hosts);
        (hosts[id].connection, hosts[id].devices.clone())
    };
    for row in &mut devices {
        match row.id.as_str() {
            "a" => row.platform = "iPadOS".into(),
            "b" => {
                row.kind = "emulator".into();
                row.platform = android.into();
            }
            _ => {}
        }
    }
    shared.set_devices(id, connection, devices);
    lock(&shared.hosts)[id].agent_revisions.clone()
}

#[tokio::test(start_paused = true)]
async fn platform_limits_follow_the_hold_until_cleanup_even_without_a_listing() {
    let (_folder, shared) = agent_hub();
    let (_left, _) = agent_host(&shared, "left");
    let (_right, _) = agent_host(&shared, "right");
    let left = mixed(&shared, "left", "android");
    let right = mixed(&shared, "right", "Android");
    shared.set_limits(Limits {
        ios_devices_per_account: Some(1),
        android_devices_per_account: Some(1),
        ..Limits::default()
    });
    let ipad = shared
        .reserve_agent_for("left", "a", &left["a"], Some("alice"))
        .unwrap();
    let android = shared
        .reserve_agent_for("left", "b", &left["b"], Some("alice"))
        .unwrap();
    let blocked = |device: &'static str| {
        assert!(matches!(
            shared.reserve_agent_for("right", device, &right[device], Some("alice")),
            Err(CircuitError::AccountFull)
        ));
        assert!(
            shared
                .blockers("right", device, &right[device], Some("alice"), None)
                .contains(&Code::AccountFull)
        );
        assert!(
            shared
                .reserve_agent_for("right", device, &right[device], Some("bob"))
                .is_ok()
        );
    };
    blocked("a");
    blocked("b");
    assert!(ipad.begin_release() && android.begin_release());
    shared.set_devices("left", ipad.connection, vec![]);
    blocked("a");
    blocked("b");
    assert_eq!(shared.account_slots("alice"), (2, 0));
    drop(ipad);
    blocked("b");
    // The aggregate limit still applies even when this platform has room.
    let limits = shared.limits();
    shared.set_limits(Limits {
        devices_per_account: Some(1),
        ..limits
    });
    blocked("a");
    shared.set_limits(limits);
    assert!(
        shared
            .reserve_agent_for("right", "a", &right["a"], Some("alice"))
            .is_ok()
    );
    drop(android);
    assert_eq!(shared.account_slots("alice"), (0, 0));
    assert!(
        shared
            .reserve_agent_for("right", "b", &right["b"], Some("alice"))
            .is_ok()
    );
}

fn listed_agent(id: Option<&str>) -> tether_hub_link::protocol::SessionSummary {
    serde_json::from_value(serde_json::json!({
        "id": id, "state": "held", "holder": "agent", "since": 1
    }))
    .unwrap()
}

#[tokio::test(start_paused = true)]
async fn interrupted_cleanup_counts_only_the_original_hold_and_wakes_other_macs() {
    for end in [
        "free",
        "late",
        "successor",
        "changed",
        "absent",
        "offline",
        "replaced",
    ] {
        let (_folder, shared) = agent_hub();
        let (_left, one) = agent_host(&shared, "one");
        let (_right, _) = agent_host(&shared, "two");
        let two = mixed(&shared, "two", "android");
        shared.set_limits(Limits {
            ios_devices_per_account: Some(1),
            ..Limits::default()
        });
        let mut held = shared
            .reserve_agent_for("one", "a", &one["a"], Some("alice"))
            .unwrap();
        held.release = Some(Arc::default());
        held.opening();
        let circuit = held.dispatch(None).unwrap();
        let connection = held.connection;
        if end == "late" {
            // The Mac sends inventory independently of replies on the circuit.
            assert!(held.begin_release());
        }
        let mut rows = lock(&shared.hosts)["one"].devices.clone();
        rows[0].session = Some(listed_agent(Some("first")));
        shared.set_devices("one", connection, rows.clone());
        if end == "free" {
            // The client asked to release but never received a reply.
            assert!(held.begin_release());
        }
        drop(circuit);
        drop(held);
        shared.set_devices("one", connection, rows.clone());
        assert_eq!(shared.account_slots("alice"), (1, 0), "{end}");
        assert!(matches!(
            shared.reserve_agent_for("two", "a", &two["a"], Some("alice")),
            Err(CircuitError::AccountFull)
        ));
        for (device, account) in [("a", "bob"), ("b", "alice")] {
            assert!(
                shared
                    .reserve_agent_for("two", device, &two[device], Some(account))
                    .is_ok()
            );
        }
        let mut next = Box::pin(shared.wait_agent("two", "a", &two["a"], "alice", deadline()));
        parked(&mut next).await;
        assert_eq!(shared.account_slots("alice"), (1, 1));
        match end {
            "offline" => shared.disconnect_host("one", connection),
            "replaced" => {
                let _replacement = agent_host(&shared, "one");
            }
            _ => {
                match end {
                    "free" | "late" => rows[0].session = None,
                    "successor" => rows[0].session = Some(listed_agent(Some("second"))),
                    "changed" => rows[0].name = "Replacement".into(),
                    "absent" => rows.clear(),
                    _ => unreachable!(),
                }
                shared.set_devices("one", connection, rows.clone());
            }
        }
        let granted = tokio::time::timeout(Duration::from_secs(1), next)
            .await
            .expect("the other Mac should wake when the original hold is gone")
            .unwrap();
        shared.set_devices("one", connection, rows);
        assert_eq!(shared.account_slots("alice"), (1, 0), "{end}");
        drop(granted);
        assert_eq!(shared.account_slots("alice"), (0, 0), "{end}");
    }
}

#[tokio::test(start_paused = true)]
async fn interrupted_cleanup_needs_a_dispatched_named_hold_without_confirmation() {
    for case in [
        "reserved",
        "unseen",
        "legacy",
        "confirmed",
        "taken",
        "reused",
        "changed during release",
        "cleared during release",
    ] {
        let (_folder, shared) = agent_hub();
        let (_link, one) = agent_host(&shared, "one");
        let mut held = shared
            .reserve_agent_for("one", "a", &one["a"], Some("alice"))
            .unwrap();
        held.release = Some(Arc::default());
        if case != "reserved" {
            held.opening();
            drop(held.dispatch(None).unwrap());
        }
        let mut rows = lock(&shared.hosts)["one"].devices.clone();
        if case != "unseen" {
            rows[0].session = Some(listed_agent((case != "legacy").then_some("first")));
            shared.set_devices("one", held.connection, rows.clone());
        }
        if case == "confirmed" {
            assert!(held.begin_release());
            held.confirm_release();
        }
        if case.ends_with("during release") {
            assert!(held.begin_release());
            rows[0].session =
                (case == "changed during release").then(|| listed_agent(Some("second")));
            shared.set_devices("one", held.connection, rows.clone());
            rows[0].session = Some(listed_agent(Some("first")));
            shared.set_devices("one", held.connection, rows.clone());
        }
        if case == "taken" || case == "reused" {
            rows[0].session = Some(listed_agent(Some("second")));
            shared.set_devices("one", held.connection, rows.clone());
            if case == "reused" {
                rows[0].session = Some(listed_agent(Some("first")));
                shared.set_devices("one", held.connection, rows);
            }
        }
        drop(held);
        assert_eq!(shared.account_slots("alice"), (0, 0), "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_late_hold_still_identifies_the_session_that_ended_during_release() {
    for next in [None, Some("second")] {
        let (_folder, shared) = agent_hub();
        let (_link, one) = agent_host(&shared, "one");
        let mut held = shared
            .reserve_agent_for("one", "a", &one["a"], Some("alice"))
            .unwrap();
        let release = Arc::new(Release::default());
        held.release = Some(release.clone());
        held.opening();
        drop(held.dispatch(None).unwrap());
        assert!(held.begin_release());

        let mut rows = lock(&shared.hosts)["one"].devices.clone();
        rows[0].session = Some(listed_agent(Some("first")));
        shared.set_devices("one", held.connection, rows.clone());
        rows[0].session = next.map(|id| listed_agent(Some(id)));
        shared.set_devices("one", held.connection, rows);
        assert!(!held.disconnected.is_cancelled());
        drop(held);

        // A receipt must follow the original session, not wait on the next agent.
        assert_eq!(
            release.hold.get().and_then(|id| id.as_deref()),
            Some("first")
        );
        assert_eq!(shared.account_slots("alice"), (0, 0));
    }
}

#[tokio::test(start_paused = true)]
async fn only_a_listed_alternative_can_pass_a_platform_limit() {
    let (_folder, shared) = agent_hub();
    let (_first, first) = agent_host(&shared, "one");
    let (_second, second) = agent_host(&shared, "two");
    let (_third, _) = agent_host(&shared, "three");
    let third = mixed(&shared, "three", "android");
    shared.set_limits(Limits {
        ios_devices_per_account: Some(1),
        queue_per_account: 1,
        ..Limits::default()
    });
    let held = shared
        .reserve_agent_for("one", "a", &first["a"], Some("alice"))
        .unwrap();
    let choices = [
        ("one", "b", first["b"].as_str()),
        ("two", "a", second["a"].as_str()),
        ("two", "b", second["b"].as_str()),
        ("three", "a", third["a"].as_str()),
        ("three", "b", third["b"].as_str()),
    ];
    // A pin waits on its own platform even with an idle emulator. Cancelling the request
    // frees its one place, leaving the held device untouched.
    let mut pin = shared.wait_any(choices[..1].iter().copied(), "alice", deadline());
    parked(&mut pin).await;
    assert_eq!(shared.account_slots("alice"), (1, 1));
    drop(pin);
    assert_eq!(shared.account_slots("alice"), (1, 0));
    let (index, lease) = shared
        .wait_any(choices.into_iter(), "alice", deadline())
        .await
        .unwrap();
    assert_eq!((index, lease.host, lease.device), (4, "three", "b"));
    assert_eq!(shared.account_slots("alice"), (2, 0));
    assert!(matches!(
        shared.reserve_agent_for("three", "a", &third["a"], Some("alice")),
        Err(CircuitError::AccountFull)
    ));
    drop(held);
    assert!(
        shared
            .reserve_agent_for("three", "a", &third["a"], Some("alice"))
            .is_ok()
    );
    drop(lease);
    assert_eq!(shared.account_slots("alice"), (0, 0));
}

#[tokio::test]
async fn the_waiting_lists_follow_the_limits_as_they_change() {
    let (_folder, shared) = agent_hub();
    let (_receiver, one) = agent_host(&shared, "one");
    shared.set_limits(Limits {
        queue_per_mac: 2,
        queue_per_account: 1,
        ..Limits::default()
    });
    let _held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let mut first = Box::pin(shared.wait_agent("one", "a", &one["a"], "p", deadline()));
    parked(&mut first).await;
    // One account may have one request waiting.
    assert!(matches!(
        shared
            .wait_agent("one", "a", &one["a"], "p", deadline())
            .await,
        Err(CircuitError::Busy)
    ));
    let mut second = Box::pin(shared.wait_agent("one", "a", &one["a"], "q", deadline()));
    parked(&mut second).await;
    // The Mac's list is full at two.
    assert!(matches!(
        shared
            .wait_agent("one", "a", &one["a"], "r", deadline())
            .await,
        Err(CircuitError::Busy)
    ));
    // A change of the limit applies to the next request and removes nobody who waits.
    shared.set_limits(Limits {
        queue_per_mac: 3,
        queue_per_account: 2,
        ..Limits::default()
    });
    let mut third = Box::pin(shared.wait_agent("one", "a", &one["a"], "p", deadline()));
    parked(&mut third).await;
    shared.set_limits(Limits {
        queue_per_mac: 1,
        queue_per_account: 1,
        ..Limits::default()
    });
    assert!(matches!(
        shared
            .wait_agent("one", "a", &one["a"], "s", deadline())
            .await,
        Err(CircuitError::Busy)
    ));
    parked(&mut first).await;
    parked(&mut second).await;
}

#[tokio::test]
async fn an_account_holds_no_more_devices_than_its_limit_over_all_macs() {
    let (_folder, shared) = agent_hub();
    let (_one_link, one) = agent_host(&shared, "one");
    let (_two_link, two) = agent_host(&shared, "two");
    shared.set_limits(Limits {
        devices_per_account: Some(2),
        ..Limits::default()
    });
    let first = shared
        .reserve_agent_for("one", "a", &one["a"], Some("alice"))
        .unwrap();
    let _second = shared
        .reserve_agent_for("two", "a", &two["a"], Some("alice"))
        .unwrap();
    assert!(matches!(
        shared.reserve_agent_for("one", "b", &one["b"], Some("alice")),
        Err(CircuitError::AccountFull)
    ));
    // Another account is not held back, and neither is a request that names no account.
    let _bob = shared
        .reserve_agent_for("one", "b", &one["b"], Some("bob"))
        .unwrap();
    assert!(shared.reserve_agent("two", "b", &two["b"]).is_ok());
    // Letting one go makes room at once.
    drop(first);
    assert!(
        shared
            .reserve_agent_for("one", "a", &one["a"], Some("alice"))
            .is_ok()
    );
}

#[tokio::test]
async fn lowering_the_device_limit_never_ends_a_hold() {
    let (_folder, shared) = agent_hub();
    let (_link, one) = agent_host(&shared, "one");
    shared.set_limits(Limits {
        devices_per_account: Some(2),
        ..Limits::default()
    });
    let first = shared
        .reserve_agent_for("one", "a", &one["a"], Some("alice"))
        .unwrap();
    let second = shared
        .reserve_agent_for("one", "b", &one["b"], Some("alice"))
        .unwrap();
    shared.set_limits(Limits {
        devices_per_account: Some(1),
        ..Limits::default()
    });
    assert!(!first.disconnected.is_cancelled());
    assert!(!second.disconnected.is_cancelled());
    drop(first);
    // Still over the new limit with one device, so no third.
    assert!(matches!(
        shared.reserve_agent_for("one", "a", &one["a"], Some("alice")),
        Err(CircuitError::AccountFull)
    ));
    drop(second);
    assert!(
        shared
            .reserve_agent_for("one", "a", &one["a"], Some("alice"))
            .is_ok()
    );
}

#[tokio::test]
async fn a_request_over_the_device_limit_stays_queued_and_blocks_no_other_account() {
    let (_folder, shared) = agent_hub();
    let (_link, one) = agent_host(&shared, "one");
    shared.set_limits(Limits {
        devices_per_account: Some(1),
        ..Limits::default()
    });
    let held = shared
        .reserve_agent_for("one", "a", &one["a"], Some("alice"))
        .unwrap();
    // Device b is free, but alice holds her one: she waits, with a place in the queue.
    let mut waiting = Box::pin(shared.wait_agent("one", "b", &one["b"], "alice", deadline()));
    parked(&mut waiting).await;
    // Another account takes b although alice's request is queued for it, and one behind her too.
    let mut behind = Box::pin(shared.wait_agent("one", "b", &one["b"], "bob", deadline()));
    let bob = tokio::time::timeout(Duration::from_secs(2), &mut behind)
        .await
        .expect("bob waits for nobody")
        .unwrap();
    parked(&mut waiting).await;
    drop(bob);
    parked(&mut waiting).await;
    // Alice's request goes through once she has room.
    drop(held);
    let lease = tokio::time::timeout(Duration::from_secs(2), &mut waiting)
        .await
        .expect("alice's request is granted when her device is let go")
        .unwrap();
    drop(lease);
}

#[tokio::test]
async fn a_raised_device_limit_lets_waiting_requests_in_without_a_release() {
    let (_folder, shared) = agent_hub();
    let (_link, one) = agent_host(&shared, "one");
    shared.set_limits(Limits {
        devices_per_account: Some(1),
        ..Limits::default()
    });
    let _held = shared
        .reserve_agent_for("one", "a", &one["a"], Some("alice"))
        .unwrap();
    let mut waiting = Box::pin(shared.wait_agent("one", "b", &one["b"], "alice", deadline()));
    parked(&mut waiting).await;
    shared.set_limits(Limits {
        devices_per_account: Some(2),
        ..Limits::default()
    });
    // The settings file's follower wakes the queues; the test does what it does.
    for host in lock(&shared.hosts).values() {
        host.queue.refresh();
    }
    tokio::time::timeout(Duration::from_secs(2), &mut waiting)
        .await
        .expect("the raised limit lets the request in")
        .unwrap();
}

#[tokio::test]
async fn the_ordinary_end_of_a_hold_wakes_the_waiting_requests_of_its_account() {
    let (_folder, shared) = agent_hub();
    let (_one_link, one) = agent_host(&shared, "one");
    let (_two_link, two) = agent_host(&shared, "two");
    shared.set_limits(Limits {
        devices_per_account: Some(1),
        ..Limits::default()
    });
    let held = shared
        .reserve_agent_for("one", "a", &one["a"], Some("alice"))
        .unwrap();
    let mut waiting = Box::pin(shared.wait_agent("two", "a", &two["a"], "alice", deadline()));
    parked(&mut waiting).await;
    // `disconnect_device` replaces the slot first; the device still counts until the Mac has
    // let it go, so the account has no room yet.
    assert!(held.begin_release());
    parked(&mut waiting).await;
    drop(held);
    tokio::time::timeout(Duration::from_secs(2), &mut waiting)
        .await
        .expect("letting the device go lets the account's next request in")
        .unwrap();
}

#[tokio::test]
async fn a_mac_that_goes_away_wakes_the_waiting_requests_of_the_accounts_it_held() {
    let (_folder, shared) = agent_hub();
    let (_one_link, one) = agent_host(&shared, "one");
    let (_two_link, two) = agent_host(&shared, "two");
    shared.set_limits(Limits {
        devices_per_account: Some(1),
        ..Limits::default()
    });
    let held = shared
        .reserve_agent_for("one", "a", &one["a"], Some("alice"))
        .unwrap();
    let connection = held.connection;
    let mut waiting = Box::pin(shared.wait_agent("two", "a", &two["a"], "alice", deadline()));
    parked(&mut waiting).await;
    shared.disconnect_host("one", connection);
    tokio::time::timeout(Duration::from_secs(2), &mut waiting)
        .await
        .expect("a Mac that is gone holds nothing for its account")
        .unwrap();
}

#[tokio::test]
async fn a_mac_that_connects_again_wakes_the_waiting_requests_of_the_accounts_it_held() {
    let (_folder, shared) = agent_hub();
    let (_one_link, one) = agent_host(&shared, "one");
    let (_two_link, two) = agent_host(&shared, "two");
    shared.set_limits(Limits {
        devices_per_account: Some(1),
        ..Limits::default()
    });
    let held = shared
        .reserve_agent_for("one", "a", &one["a"], Some("alice"))
        .unwrap();
    let mut waiting = Box::pin(shared.wait_agent("two", "a", &two["a"], "alice", deadline()));
    parked(&mut waiting).await;
    // The new connection takes the place of the old one, which is never disconnected by itself.
    let (_again, _) = agent_host(&shared, "one");
    assert!(held.disconnected.is_cancelled());
    tokio::time::timeout(Duration::from_secs(2), &mut waiting)
        .await
        .expect("the holds of the connection it replaced are over")
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn an_idle_device_offered_while_the_account_is_full_is_taken_once_it_has_room() {
    let (_folder, shared) = agent_hub();
    let (_one_link, one) = agent_host(&shared, "one");
    let (_two_link, two) = agent_host(&shared, "two");
    shared.set_limits(Limits {
        devices_per_account: Some(1),
        ..Limits::default()
    });
    let own = shared
        .reserve_agent_for("one", "a", &one["a"], Some("alice"))
        .unwrap();
    // Another account holds the only device the request waits for.
    let _other = shared
        .reserve_agent_for("one", "b", &one["b"], Some("bob"))
        .unwrap();
    let choices = [("one", "b", one["b"].as_str())];
    let mut group = shared.wait_any(choices.into_iter(), "alice", deadline());
    parked(&mut group).await;
    group.probe_idle(("two", "a", &two["a"]));
    parked(&mut group).await;
    assert!(
        !lock(&shared.hosts)["two"].queue.pending("a"),
        "a probe takes no place in the queue"
    );
    drop(own);
    let (index, _lease) = tokio::time::timeout(Duration::from_secs(5), group)
        .await
        .expect("the idle device is tried again")
        .unwrap();
    assert_eq!(index, 1);
}

#[tokio::test]
async fn a_request_held_back_by_its_accounts_limit_is_not_counted_ahead_of_others() {
    let (_folder, shared) = agent_hub();
    let (_one_link, one) = agent_host(&shared, "one");
    shared.set_limits(Limits {
        devices_per_account: Some(1),
        ..Limits::default()
    });
    let _alice = shared
        .reserve_agent_for("one", "b", &one["b"], Some("alice"))
        .unwrap();
    let _bob = shared
        .reserve_agent_for("one", "a", &one["a"], Some("bob"))
        .unwrap();
    let tickets = [(); 2].map(|()| Arc::new(tokio::sync::Notify::new()));
    let wait = |who: &'static str, ticket: usize| {
        Box::pin(shared.wait_with_ticket(
            "one",
            "a",
            &one["a"],
            who,
            deadline(),
            tickets[ticket].clone(),
            Rank::new(0),
        ))
    };
    let mut held_back = wait("alice", 0);
    parked(&mut held_back).await;
    let mut next = wait("carol", 1);
    parked(&mut next).await;
    assert_eq!(shared.queue_position("one", "a", &tickets[0]), Some(1));
    assert_eq!(shared.queue_position("one", "a", &tickets[1]), Some(1));
}

#[test]
fn the_last_free_place_goes_to_one_of_two_requests_made_at_once() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    let (_folder, shared) = agent_hub();
    let (_one_link, one) = agent_host(&shared, "one");
    let (_two_link, two) = agent_host(&shared, "two");
    for round in 0..100 {
        shared.set_limits(Limits {
            devices_per_account: (round % 2 == 0).then_some(1),
            ios_devices_per_account: (round % 2 == 1).then_some(1),
            ..Limits::default()
        });
        let barrier = std::sync::Barrier::new(2);
        let granted = std::thread::scope(|scope| {
            let left = scope.spawn(|| {
                barrier.wait();
                shared
                    .reserve_agent_for("one", "a", &one["a"], Some("alice"))
                    .ok()
            });
            let right = scope.spawn(|| {
                barrier.wait();
                shared
                    .reserve_agent_for("two", "a", &two["a"], Some("alice"))
                    .ok()
            });
            [left.join().unwrap(), right.join().unwrap()]
        });
        assert_eq!(
            granted.iter().flatten().count(),
            1,
            "exactly one of two simultaneous requests gets the last place"
        );
        drop(granted);
        assert_eq!(shared.account_slots("alice"), (0, 0));
    }
}

fn events(shared: &Shared, name: &str) -> usize {
    shared.notices.events.snapshot()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["event"] == name)
        .count()
}

/// The `keys` of the last event of a kind.
fn last_keys(shared: &Shared, name: &str) -> Vec<String> {
    let entries = shared.notices.events.snapshot()["entries"].clone();
    let mut found = entries.as_array().unwrap().clone();
    found.retain(|entry| entry["event"] == name);
    found.sort_by_key(|entry| entry["sequence"].as_u64());
    serde_json::from_value(found.last().unwrap()["keys"].clone()).unwrap_or_default()
}

fn write_settings(shared: &Shared, pairs: &[(&str, &str)]) {
    crate::settings::update(&shared.state, |values| {
        values.clear();
        for (key, value) in pairs {
            values.insert((*key).to_owned(), (*value).to_owned());
        }
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn the_settings_file_is_followed_while_a_hold_runs_and_a_bad_file_keeps_the_limits() {
    let (folder, shared) = agent_hub();
    let (_receiver, one) = agent_host(&shared, "one");
    let held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    shared.follow_settings();
    assert_eq!(shared.limits(), Limits::default());

    write_settings(&shared, &[("queue-per-mac", "1"), ("lease-max", "2h")]);
    shared.follow_settings();
    assert_eq!(shared.limits().queue_per_mac, 1);
    assert_eq!(shared.limits().lease_max, 7200);
    assert_eq!(events(&shared, "config.reloaded"), 1);
    assert_eq!(
        last_keys(&shared, "config.reloaded"),
        ["lease-max", "queue-per-mac"]
    );
    // The hold goes on, and nobody else gets the device.
    assert!(!held.disconnected.is_cancelled());
    assert!(matches!(
        shared.reserve_agent("one", "a", &one["a"]),
        Err(CircuitError::Busy)
    ));

    // A file that is refused changes nothing, and is told once however often it is looked at.
    let path = crate::settings::path(folder.path());
    std::fs::write(&path, "{").unwrap();
    shared.follow_settings();
    shared.follow_settings();
    assert_eq!(shared.limits().queue_per_mac, 1);
    assert_eq!(events(&shared, "config.failed"), 1);

    // Putting back what was there is told too, so the last event is not the failure.
    std::fs::remove_file(&path).unwrap();
    write_settings(&shared, &[("queue-per-mac", "1"), ("lease-max", "2h")]);
    shared.follow_settings();
    shared.follow_settings();
    assert_eq!(shared.limits().queue_per_mac, 1);
    assert_eq!(events(&shared, "config.reloaded"), 2);
    assert!(last_keys(&shared, "config.reloaded").is_empty());

    // A good file again takes over, and a change that lowers a limit leaves the hold alone.
    write_settings(&shared, &[("queue-per-mac", "8")]);
    shared.follow_settings();
    assert_eq!(shared.limits().queue_per_mac, 8);
    assert_eq!(
        shared.limits().lease_max,
        3600,
        "a key removed from the file is its default"
    );
    assert!(!held.disconnected.is_cancelled());
    drop(held);
}

#[tokio::test]
async fn a_limit_given_by_an_option_or_a_variable_is_not_moved_by_the_file() {
    let (_folder, shared) = agent_hub();
    let pinned = Limits {
        queue_per_mac: 5,
        ..Limits::default()
    };
    shared.apply_settings(Applied {
        limits: pinned,
        pinned: [("queue-per-mac", "5".to_owned())].into(),
        ..Default::default()
    });
    write_settings(
        &shared,
        &[("queue-per-mac", "2"), ("queue-per-account", "3")],
    );
    shared.follow_settings();
    assert_eq!(shared.limits().queue_per_mac, 5, "the option stays");
    assert_eq!(
        shared.limits().queue_per_account,
        3,
        "the file moves the others"
    );
}

#[tokio::test]
async fn a_mac_is_told_the_idle_limit_only_when_it_says_it_understands_it() {
    let (_folder, shared) = agent_hub();
    let (mut receiver, one) = agent_host(&shared, "one");
    shared.set_limits(Limits {
        lease_idle: 90,
        ..Limits::default()
    });
    let idle_in = |message: HubMessage| match message {
        HubMessage::OpenAgentCircuit { idle_seconds, .. } => idle_seconds,
        other => panic!("unexpected {other:?}"),
    };
    // An older Mac does not list the feature: it gets the message it always got.
    {
        let lease = shared.reserve_agent("one", "a", &one["a"]).unwrap();
        let _wait = lease.dispatch(None).unwrap();
        assert_eq!(idle_in(receiver.try_recv().unwrap()), None);
    }
    lock(&shared.hosts).get_mut("one").unwrap().lease_idle = true;
    {
        let lease = shared.reserve_agent("one", "a", &one["a"]).unwrap();
        let _wait = lease.dispatch(None).unwrap();
        assert_eq!(idle_in(receiver.try_recv().unwrap()), Some(90));
    }
}

/// A booking that takes any of several devices is one request, however many it stands in line for.
#[tokio::test]
async fn a_request_for_several_devices_of_a_mac_takes_one_place_of_its_limits() {
    let (_folder, shared) = agent_hub();
    let (_receiver, one) = agent_host(&shared, "one");
    shared.set_limits(Limits {
        queue_per_mac: 2,
        queue_per_account: 1,
        ..Limits::default()
    });
    let _a = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let b = shared.reserve_agent("one", "b", &one["b"]).unwrap();
    let ticket = Arc::new(tokio::sync::Notify::new());
    let mut any = shared.wait_group("p", deadline(), Rank::new(0));
    let at_a = any.append_ticket(
        ("one", "a", &one["a"]),
        Arc::new(tokio::sync::Notify::new()),
    );
    let at_b = any.append_ticket(("one", "b", &one["b"]), ticket.clone());
    parked(&mut any).await;
    assert_eq!(shared.queue_position("one", "b", &ticket), Some(1));
    // The account's one place is taken; the Mac has a second one, for somebody else.
    assert!(matches!(
        shared
            .wait_agent("one", "a", &one["a"], "p", deadline())
            .await,
        Err(CircuitError::Busy)
    ));
    let mut other = Box::pin(shared.wait_agent("one", "a", &one["a"], "q", deadline()));
    parked(&mut other).await;
    assert!(matches!(
        shared
            .wait_agent("one", "b", &one["b"], "r", deadline())
            .await,
        Err(CircuitError::Busy)
    ));
    // It gives up one device and keeps its turn at the other.
    any.withdraw(at_a);
    assert!(!any.waits_for(at_a) && any.waits_for(at_b) && !any.is_empty());
    parked(&mut any).await;
    assert_eq!(shared.queue_position("one", "b", &ticket), Some(1));
    drop(b);
    let Ok((got, _lease)) = any.await else {
        panic!("the device it waits for is free");
    };
    assert_eq!(got, at_b);
}

#[tokio::test]
async fn a_request_for_several_devices_takes_one_and_leaves_the_other_queues() {
    let (_folder, shared) = agent_hub();
    let (_one_link, one) = agent_host(&shared, "one");
    let (_two_link, two) = agent_host(&shared, "two");
    let a = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let b = shared.reserve_agent("two", "b", &two["b"]).unwrap();
    let mut any = shared.wait_group("p", deadline(), Rank::new(0));
    for target in [
        ("one", "a", one["a"].as_str()),
        ("two", "b", two["b"].as_str()),
    ] {
        any.append_ticket(target, Arc::new(tokio::sync::Notify::new()));
    }
    parked(&mut any).await;
    // Both are free at once, and it still gets one of them.
    drop(a);
    drop(b);
    let Ok((got, _lease)) = (&mut any).await else {
        panic!("a device it waits for is free");
    };
    assert!(any.is_empty());
    let left = if got == 0 {
        shared.reserve_agent("two", "b", &two["b"])
    } else {
        shared.reserve_agent("one", "a", &one["a"])
    };
    assert!(left.is_ok(), "nobody waits for the other device");
}

#[test]
fn a_changed_fleet_file_names_its_parts_and_nothing_in_them() {
    let (_folder, shared) = agent_hub();
    shared
        .state
        .update(|fleet| {
            fleet.public_origin = Some("https://secret-name.example.com".into());
            Ok::<_, std::io::Error>(())
        })
        .unwrap();
    shared.refresh();
    let keys = last_keys(&shared, "config.reloaded");
    assert!(keys.contains(&"public_origin".to_owned()), "{keys:?}");
    assert!(!keys.contains(&"invites".to_owned()), "{keys:?}");
    let journal = shared.notices.events.snapshot().to_string();
    assert!(!journal.contains("secret-name"), "{journal}");
}

#[test]
fn an_event_names_at_most_as_many_settings_as_it_carries() {
    let limit = tether_hub_link::protocol::KEYS_LIMIT;
    let more = crate::journal::More::keys((0..limit + 5).map(|at| format!("key-{at:03}")));
    assert_eq!(more.keys.len(), limit);
    assert_eq!(more.keys[0], "key-000");
    assert_eq!(crate::journal::More::keys(["b", "a", "b"]).keys, ["a", "b"]);
}
