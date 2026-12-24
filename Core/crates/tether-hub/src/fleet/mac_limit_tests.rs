//! The limits a Mac reports for what runs on it: who waits in the hub's queue, why, and when the
//! wait ends.
use super::circuit_tests::{agent_host, agent_hub};
use super::*;
use std::future::Future;
use tether_hub_link::capacity::PlatformCapacity;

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

fn simulators(running: u32, limit: u32) -> MacCapacity {
    MacCapacity {
        ios: PlatformCapacity {
            running,
            limit: Some(limit),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A report of the Mac, as its connection brings it: the capacity, then the devices.
fn report(
    shared: &Shared,
    id: &str,
    capacity: Option<MacCapacity>,
    change: impl Fn(&mut DeviceSummary),
) {
    let (connection, mut devices) = {
        let hosts = lock(&shared.hosts);
        (hosts[id].connection, hosts[id].devices.clone())
    };
    devices.iter_mut().for_each(change);
    shared.set_capacity(id, connection, capacity);
    shared.set_devices(id, connection, devices);
}

fn shut_down(device: &mut DeviceSummary) {
    if device.kind == "simulator" {
        device.state = "shutdown".into();
    }
}

fn revision(shared: &Shared, device: &str) -> String {
    lock(&shared.hosts)["one"].agent_revisions[device].clone()
}

/// What stands in the way of a claim of `device`, except that these Macs never say how busy they
/// are.
fn blockers(shared: &Shared, device: &str) -> Vec<Code> {
    let mut found = shared.blockers("one", device, &revision(shared, device), None, None);
    found.retain(|code| *code != Code::LoadUnknown);
    found
}

#[tokio::test]
async fn a_request_waits_for_a_place_on_the_mac_and_says_which_limit() {
    let (_folder, shared) = agent_hub();
    let (_link, _) = agent_host(&shared, "one");
    report(&shared, "one", Some(simulators(2, 2)), shut_down);
    let a = revision(&shared, "a");
    assert_eq!(blockers(&shared, "a"), [Code::IosLimit]);
    assert!(matches!(
        shared.reserve_agent("one", "a", &a),
        Err(CircuitError::Limit(StartLimit::Ios))
    ));
    let mut waiting = Box::pin(shared.wait_agent("one", "a", &a, "p", deadline()));
    parked(&mut waiting).await;
    // The report that a device has stopped ends the wait; nothing polls for it.
    report(&shared, "one", Some(simulators(1, 2)), |_| {});
    let lease = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("the free place wakes the request")
        .unwrap();
    assert_eq!(lease.device, "a");
}

#[tokio::test]
async fn a_request_waits_while_the_mac_is_short_of_memory() {
    let (_folder, shared) = agent_hub();
    let (_link, _) = agent_host(&shared, "one");
    let mut short = simulators(1, 4);
    short.ios.next = Some("low_memory".into());
    report(&shared, "one", Some(short), shut_down);
    let a = revision(&shared, "a");
    assert_eq!(blockers(&shared, "a"), [Code::LowMemory]);
    let mut waiting = Box::pin(shared.wait_agent("one", "a", &a, "p", deadline()));
    parked(&mut waiting).await;
    report(&shared, "one", Some(simulators(1, 4)), |_| {});
    let lease = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("free memory wakes the request")
        .unwrap();
    assert_eq!(lease.device, "a");
}

#[tokio::test]
async fn a_device_given_away_takes_the_last_place_before_it_starts() {
    let (_folder, shared) = agent_hub();
    let (_link, _) = agent_host(&shared, "one");
    report(&shared, "one", Some(simulators(1, 2)), shut_down);
    let (a, b) = (revision(&shared, "a"), revision(&shared, "b"));
    let first = shared.reserve_agent("one", "a", &a).unwrap();
    assert!(matches!(
        shared.reserve_agent("one", "b", &b),
        Err(CircuitError::Limit(StartLimit::Ios))
    ));
    let mut second = Box::pin(shared.wait_agent("one", "b", &b, "q", deadline()));
    parked(&mut second).await;
    // Letting the first go frees the place at once, though it was another device.
    drop(first);
    let lease = tokio::time::timeout(Duration::from_secs(5), second)
        .await
        .expect("the returned device wakes the request")
        .unwrap();
    assert_eq!(lease.device, "b");
}

#[tokio::test]
async fn a_running_device_and_a_mac_without_a_report_are_not_held_back() {
    let (_folder, shared) = agent_hub();
    let (_link, _) = agent_host(&shared, "one");
    // Over the limit, and "a" is one of those that run.
    report(&shared, "one", Some(simulators(3, 2)), |device| {
        if device.id == "b" {
            device.state = "shutdown".into();
        }
    });
    let (a, b) = (revision(&shared, "a"), revision(&shared, "b"));
    assert!(shared.reserve_agent("one", "a", &a).is_ok());
    assert!(matches!(
        shared.reserve_agent("one", "b", &b),
        Err(CircuitError::Limit(StartLimit::Ios))
    ));
    // The Mac now runs a Tether from before the limits.
    report(&shared, "one", None, |_| {});
    assert_eq!(blockers(&shared, "b"), []);
    assert!(shared.reserve_agent("one", "b", &b).is_ok());
}

#[tokio::test]
async fn a_lease_knows_the_longest_start_of_its_mac() {
    let (_folder, shared) = agent_hub();
    let (_link, one) = agent_host(&shared, "one");
    let lease = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    assert_eq!(lease.longest_start(), None);
    let mut slow = simulators(0, 4);
    slow.start_seconds = Some(660);
    report(&shared, "one", Some(slow), |_| {});
    assert_eq!(lease.longest_start(), Some(660));
}
