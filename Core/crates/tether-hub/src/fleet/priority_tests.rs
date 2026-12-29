//! The order of a device's queue when the operator's admission program gives priorities.
use super::circuit_tests::{agent_host, agent_hub};
use super::*;
use crate::settings::Limits;
use std::future::Future;
use std::pin::Pin;
use tokio::sync::Notify;
use tokio::time::{Instant, advance, timeout};

type Waiting<'a> = Pin<Box<dyn Future<Output = Result<AgentLease<'a>, CircuitError>> + 'a>>;

/// Polls `future` once and fails when it is already done: it must be waiting.
async fn parked(future: &mut Waiting<'_>) {
    tokio::select! {
        biased;
        _ = future => panic!("expected to wait, but it finished"),
        () = std::future::ready(()) => {}
    }
}

/// One waiting request and its ticket.
struct Asked<'a> {
    waiting: Waiting<'a>,
    ticket: Arc<Notify>,
}

async fn ask<'a>(
    shared: &'a Shared,
    revision: &'a str,
    principal: &'a str,
    priority: i32,
) -> Asked<'a> {
    ask_as(shared, revision, principal, Rank::new(priority)).await
}

async fn ask_as<'a>(
    shared: &'a Shared,
    revision: &'a str,
    principal: &'a str,
    rank: Rank,
) -> Asked<'a> {
    let ticket = Arc::new(Notify::new());
    let mut waiting: Waiting<'a> = Box::pin(shared.wait_with_ticket(
        "one",
        "a",
        revision,
        principal,
        Instant::now() + Duration::from_secs(3600),
        ticket.clone(),
        rank,
    ));
    parked(&mut waiting).await;
    Asked { waiting, ticket }
}

/// Lets `held` go and then each lease in turn, and returns the order in which `asked` were
/// served. Before each turn the places the hub shows must be the places that follow.
async fn served(shared: &Shared, held: AgentLease<'_>, mut asked: Vec<Asked<'_>>) -> Vec<usize> {
    let names: Vec<Arc<Notify>> = asked.iter().map(|one| one.ticket.clone()).collect();
    let mut order = Vec::new();
    let mut lease = Some(held);
    while !asked.is_empty() {
        let shown: Vec<_> = asked
            .iter()
            .map(|one| shared.queue_position("one", "a", &one.ticket))
            .collect();
        drop(lease.take());
        // Whoever looks first, the others must not take the device: poll them from the back.
        let next = timeout(Duration::from_secs(5), async {
            loop {
                for index in (0..asked.len()).rev() {
                    let polled = std::future::poll_fn(|cx| {
                        std::task::Poll::Ready(asked[index].waiting.as_mut().poll(cx))
                    })
                    .await;
                    if let std::task::Poll::Ready(result) = polled {
                        return (index, result.unwrap());
                    }
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("someone is served");
        assert_eq!(shown[next.0], Some(1), "the one served was shown as next");
        let one = asked.remove(next.0);
        order.push(
            names
                .iter()
                .position(|t| Arc::ptr_eq(t, &one.ticket))
                .unwrap(),
        );
        lease = Some(next.1);
    }
    order
}

#[tokio::test]
async fn a_higher_priority_goes_first_and_equal_ones_keep_todays_order() {
    let (_folder, shared) = agent_hub();
    let (_link, one) = agent_host(&shared, "one");
    let held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let mut asked = Vec::new();
    // Alice asks twice before Bob: with equal priorities Bob's turn comes in between.
    for (principal, priority) in [
        ("alice", 0),
        ("alice", 0),
        ("bob", 0),
        ("carol", 50),
        ("dave", -50),
        ("erin", 50),
    ] {
        asked.push(ask(&shared, &one["a"], principal, priority).await);
    }
    let waiting = lock(&shared.hosts)["one"].queue.waiting("a");
    assert_eq!(waiting, Some((6, 50)));
    assert_eq!(served(&shared, held, asked).await, [3, 5, 0, 2, 1, 4]);
}

#[tokio::test]
async fn a_booking_that_comes_back_stands_before_those_made_later() {
    let (_folder, shared) = agent_hub();
    let (_link, one) = agent_host(&shared, "one");
    let held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let booking = |turn| Rank::of_booking(0, turn, Duration::ZERO);
    let mut asked = Vec::new();
    // The last was made before the others, and a claim without a booking keeps its place.
    for (principal, rank) in [
        ("alice", Rank::new(0)),
        ("bob", booking(20)),
        ("carol", booking(30)),
        ("dave", booking(10)),
    ] {
        asked.push(ask_as(&shared, &one["a"], principal, rank).await);
    }
    assert_eq!(served(&shared, held, asked).await, [0, 3, 1, 2]);
}

#[tokio::test(start_paused = true)]
async fn a_request_gains_a_hundred_for_each_full_minute_it_waits() {
    for (seconds, order) in [(179, [1, 0]), (180, [0, 1])] {
        let (_folder, shared) = agent_hub();
        let (_link, one) = agent_host(&shared, "one");
        let held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
        let low = ask(&shared, &one["a"], "alice", -100).await;
        advance(Duration::from_secs(seconds)).await;
        // -100 has become 100 after two minutes and 200 after three.
        let high = ask(&shared, &one["a"], "bob", 150).await;
        assert_eq!(
            served(&shared, held, vec![low, high]).await,
            order,
            "{seconds}"
        );
    }
}

/// The order can change between the moment a device is let go and the moment a waiting request
/// looks at it. The one that is first by then must still learn that the device is free.
#[tokio::test(start_paused = true)]
async fn a_change_of_order_while_the_requests_wake_up_loses_nobody() {
    let (_folder, shared) = agent_hub();
    let (_link, one) = agent_host(&shared, "one");
    let held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let mut low = ask(&shared, &one["a"], "alice", 0).await;
    advance(Duration::from_secs(30)).await;
    let mut high = ask(&shared, &one["a"], "bob", 50).await;
    advance(Duration::from_millis(29_999)).await;
    drop(held);
    // Alice looks while Bob is still first, and Bob looks a moment after Alice's full minute.
    parked(&mut low.waiting).await;
    advance(Duration::from_millis(2)).await;
    parked(&mut high.waiting).await;
    let lease = timeout(Duration::from_secs(1), &mut low.waiting)
        .await
        .expect("alice is told again")
        .unwrap();
    drop(lease);
    assert!(timeout(Duration::from_secs(1), high.waiting).await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn an_old_request_wins_after_repeated_releases_under_a_platform_limit() {
    let (_folder, shared) = agent_hub();
    let (_link, one) = agent_host(&shared, "one");
    shared.set_limits(Limits {
        ios_devices_per_account: Some(1),
        ..Limits::default()
    });
    let capped = shared
        .reserve_agent_for("one", "b", &one["b"], Some("alice"))
        .unwrap();
    let mut held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let mut blocked = ask(&shared, &one["a"], "alice", 1000).await;
    let mut old = ask(&shared, &one["a"], "bob", -100).await;
    for newcomer in ["carol", "dave"] {
        advance(Duration::from_secs(60)).await;
        let high = ask(&shared, &one["a"], newcomer, 150).await;
        assert_eq!(shared.queue_position("one", "a", &high.ticket), Some(1));
        assert_eq!(shared.queue_position("one", "a", &old.ticket), Some(2));
        drop(held);
        parked(&mut blocked.waiting).await;
        parked(&mut old.waiting).await;
        held = timeout(Duration::from_secs(1), high.waiting)
            .await
            .unwrap()
            .unwrap();
    }
    advance(Duration::from_secs(60)).await;
    let later = ask(&shared, &one["a"], "erin", 150).await;
    let cancelled = ask(&shared, &one["a"], "frank", 500).await;
    assert_eq!(
        shared.queue_position("one", "a", &cancelled.ticket),
        Some(1)
    );
    drop(cancelled);
    assert_eq!(shared.account_slots("frank"), (0, 0));
    assert_eq!(served(&shared, held, vec![old, later]).await, [0, 1]);
    parked(&mut blocked.waiting).await;
    assert_eq!(shared.account_slots("alice"), (1, 1));
    drop(capped);
    let next = timeout(Duration::from_secs(1), blocked.waiting)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(shared.account_slots("alice"), (1, 0));
    drop(next);
    assert_eq!(shared.account_slots("alice"), (0, 0));
}

#[tokio::test]
async fn a_priority_never_passes_the_limit_of_an_account() {
    let (_folder, shared) = agent_hub();
    let (_link, one) = agent_host(&shared, "one");
    let limit = |devices| {
        shared.set_limits(Limits {
            devices_per_account: devices,
            ..Limits::default()
        });
        for host in lock(&shared.hosts).values() {
            host.queue.refresh();
        }
    };
    limit(Some(1));
    let hers = shared
        .reserve_agent_for("one", "b", &one["b"], Some("alice"))
        .unwrap();
    let held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let mut alice = ask(&shared, &one["a"], "alice", 1000).await;
    let mut bob = ask(&shared, &one["a"], "bob", -1000).await;
    let place = |one: &Asked| shared.queue_position("one", "a", &one.ticket);
    assert_eq!(place(&bob), Some(1), "alice is held back by her limit");
    // A raised limit puts her in front, a lowered one behind again, and nobody loses a hold.
    limit(Some(2));
    parked(&mut alice.waiting).await;
    assert_eq!((place(&alice), place(&bob)), (Some(1), Some(2)));
    limit(Some(1));
    parked(&mut alice.waiting).await;
    assert_eq!(place(&bob), Some(1));
    drop(held);
    parked(&mut alice.waiting).await;
    let lease = timeout(Duration::from_secs(2), &mut bob.waiting)
        .await
        .expect("bob does not wait for alice")
        .unwrap();
    drop(hers);
    parked(&mut alice.waiting).await;
    assert_eq!(place(&alice), Some(1));
    drop(lease);
    assert!(timeout(Duration::from_secs(2), alice.waiting).await.is_ok());
}

/// A flexible request that found a free device while its account was at its limit looks at it
/// again later. A priority neither stops that nor lets it past those who wait for that device.
#[tokio::test(start_paused = true)]
async fn a_repeated_look_at_a_free_device_works_with_a_priority() {
    let (_folder, shared) = agent_hub();
    let (_one, one) = agent_host(&shared, "one");
    let (_two, two) = agent_host(&shared, "two");
    shared.set_limits(Limits {
        devices_per_account: Some(1),
        ..Limits::default()
    });
    let hers = shared
        .reserve_agent_for("one", "b", &one["b"], Some("alice"))
        .unwrap();
    let _held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let mut group = shared
        .wait_any(
            [("one", "a", one["a"].as_str())].into_iter(),
            "alice",
            Instant::now() + Duration::from_secs(600),
        )
        .with_priority(1000);
    group.probe_idle(("two", "a", two["a"].as_str()));
    let mut group = Box::pin(group);
    assert!(
        timeout(Duration::from_secs(5), &mut group).await.is_err(),
        "alice has no room"
    );
    let waiting = lock(&shared.hosts)["one"].queue.waiting("a");
    assert_eq!(waiting, Some((1, 1000)));
    drop(hers);
    let (index, _lease) = timeout(Duration::from_secs(5), group)
        .await
        .expect("the free device is looked at again")
        .unwrap();
    assert_eq!(index, 1);
}

#[tokio::test]
async fn a_priority_never_passes_the_queue_limits_of_a_mac() {
    let (_folder, shared) = agent_hub();
    let (_link, one) = agent_host(&shared, "one");
    shared.set_limits(Limits {
        queue_per_mac: 1,
        ..Limits::default()
    });
    let _held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let _first = ask(&shared, &one["a"], "alice", -1000).await;
    let late = shared.wait_with_ticket(
        "one",
        "a",
        &one["a"],
        "bob",
        Instant::now() + Duration::from_secs(5),
        Arc::new(Notify::new()),
        Rank::new(1000),
    );
    assert!(matches!(late.await, Err(CircuitError::QueueFull)));
}

/// With `agents-only-macs` a Mac that also serves people gets no claim, and a request that waits
/// for it when the setting is turned on ends.
#[tokio::test]
async fn agents_only_macs_leaves_out_a_mac_that_serves_people() {
    let (_folder, shared) = agent_hub();
    let (_link, one) = agent_host(&shared, "one");
    let held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let asked = ask(&shared, &one["a"], "alice", 0).await;
    shared.set_limits(Limits {
        agents_only_macs: true,
        ..Limits::default()
    });
    assert!(!held.disconnected.is_cancelled(), "a hold goes on");
    assert!(matches!(
        shared.reserve_agent("one", "b", &one["b"]),
        Err(CircuitError::NotConnected)
    ));
    drop(held);
    let ended = timeout(Duration::from_secs(2), asked.waiting)
        .await
        .unwrap();
    assert!(matches!(ended, Err(CircuitError::NotConnected)));
    lock(&shared.hosts).get_mut("one").unwrap().agents_only = true;
    assert!(shared.reserve_agent("one", "b", &one["b"]).is_ok());
}

/// The counts of each event of this kind, oldest first.
fn counted(shared: &Shared, wanted: crate::journal::Event) -> Vec<Vec<(String, u32)>> {
    (shared.notices.events.kept().into_iter())
        .filter(|(event, ..)| *event == wanted)
        .map(|(_, _, detail)| detail.more.counts.into_iter().collect())
        .collect()
}

#[tokio::test]
async fn what_waits_for_a_mac_and_what_it_has_left_are_said_at_most_once_in_ten_seconds() {
    use crate::journal::Event;

    let (_folder, shared) = agent_hub();
    let (_link, one) = agent_host(&shared, "one");
    let start = Instant::now();
    let after = |seconds| start + Duration::from_secs(seconds);
    let capacity = || counted(&shared, Event::CapacityChanged);
    let queue = || counted(&shared, Event::QueueChanged);
    let waiting = |said: &[(String, u32)]| {
        let found = said.iter().find(|(name, _)| name == "waiting");
        found.map(|(_, value)| *value)
    };
    // What a Mac first says is no change, and nothing waits.
    shared.tell_changes(start);
    shared.tell_changes(after(20));
    assert!(capacity().is_empty() && queue().is_empty());

    let _held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    shared.tell_changes(after(30));
    let now = [("reserved".to_owned(), 1), ("warm".to_owned(), 2)];
    assert_eq!(capacity(), [now.to_vec()]);
    assert!(queue().is_empty());

    let _alice = ask(&shared, &one["a"], "alice", 0).await;
    shared.tell_changes(after(31));
    assert_eq!(queue().len(), 1);
    assert_eq!(waiting(&queue()[0]), Some(1));
    assert!(queue()[0].iter().any(|(name, _)| name == "oldest_seconds"));
    // A second request within ten seconds waits for its turn to be said.
    let _bob = ask(&shared, &one["a"], "bob", 0).await;
    shared.tell_changes(after(40));
    assert_eq!(queue().len(), 1);
    shared.tell_changes(after(41));
    assert_eq!(queue().len(), 2);
    assert_eq!(waiting(&queue()[1]), Some(2));
    // Nothing more happened to the devices.
    assert_eq!(capacity().len(), 1);
}
