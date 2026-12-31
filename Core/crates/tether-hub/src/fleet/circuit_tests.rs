use super::*;

#[tokio::test]
async fn cancelled_waits_free_slots_and_never_decrement_a_replacement_host() {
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
    let host = HostRecord {
        device_tags: Default::default(),
        drain_agents: false,
        id: "test".into(),
        name: "Test".into(),
        token_hash: "test".into(),
        created_at: now(),
    };
    let connect = || {
        let (sender, receiver) = mpsc::channel(1);
        shared.attach_host(
            &host,
            sender,
            "test".into(),
            HostFeatures::default(),
            CancellationToken::new(),
            Default::default(),
        );
        receiver
    };
    let pending = || lock(&shared.hosts)[&host.id].pending_circuits;
    let mut receiver = connect();
    for _ in 0..=MAX_PENDING_CIRCUITS {
        let mut wait = Box::pin(shared.open_circuit(&host.id));
        let message = tokio::select! {
            _ = &mut wait => panic!("request should be waiting for the host"),
            message = receiver.recv() => message.unwrap(),
        };
        let HubMessage::OpenCircuit { circuit } = message else {
            panic!("wrong request")
        };
        assert_eq!(pending(), 1);
        drop(wait);
        assert_eq!(pending(), 0);
        assert!(matches!(
            shared.claim_circuit(&circuit, &host.id),
            Err(CircuitError::Unknown)
        ));
    }
    let mut old = Box::pin(shared.open_circuit(&host.id));
    tokio::select! {
        _ = &mut old => panic!("unexpected reply"),
        _ = receiver.recv() => {}
    }
    let mut replacement = connect();
    let mut new = Box::pin(shared.open_circuit(&host.id));
    tokio::select! {
        _ = &mut new => panic!("unexpected reply"),
        _ = replacement.recv() => {}
    }
    drop(old);
    assert_eq!(pending(), 1);
    drop(new);
    assert_eq!(pending(), 0);
    assert!(lock(&shared.circuits).is_empty());
}

pub(super) fn agent_hub() -> (tempfile::TempDir, Shared) {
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

pub(super) fn agent_host(
    shared: &Shared,
    id: &str,
) -> (mpsc::Receiver<HubMessage>, HashMap<String, String>) {
    let (sender, receiver) = mpsc::channel(4);
    let record = HostRecord {
        device_tags: Default::default(),
        drain_agents: false,
        id: id.into(),
        name: id.into(),
        token_hash: id.into(),
        created_at: now(),
    };
    // The sweep disconnects a Mac whose record is not in the fleet.
    lock(&shared.registry).fleet.hosts.push(record.clone());
    let connection = shared.attach_host(
        &record,
        sender,
        "test".into(),
        HostFeatures {
            sessions: true,
            admission: true,
            device_agent: true,
            ..Default::default()
        },
        CancellationToken::new(),
        Default::default(),
    );
    let devices = ["a", "b", "physical"].map(|id| DeviceSummary {
        id: id.into(),
        name: id.into(),
        kind: if id == "physical" {
            "physical"
        } else {
            "simulator"
        }
        .into(),
        platform: "iOS".into(),
        os_version: None,
        worker_image: None,
        service_tier: None,
        capabilities: Default::default(),
        state: "booted".into(),
        session: None,
        start: None,
        model: None,
        unavailable_reason: None,
        lab: None,
        tags: Vec::new(),
        traits: Default::default(),
    });
    shared.set_devices(id, connection, devices.into());
    (receiver, lock(&shared.hosts)[id].agent_revisions.clone())
}

#[tokio::test]
async fn delayed_first_poll_cannot_restart_the_candidate_wait_budget() {
    let (_folder, shared) = agent_hub();
    let (mut receiver, one) = agent_host(&shared, "one");
    let candidates = [
        ("one", "a", one["a"].as_str()),
        ("one", "b", one["b"].as_str()),
    ];
    let ticket = shared.wait_any(
        candidates.into_iter(),
        "qa",
        tokio::time::Instant::now() + Duration::from_millis(5),
    );
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(matches!(ticket.await, Err(CircuitError::QueueExpired)));
    assert!(receiver.try_recv().is_err());
    for (_, device, revision) in candidates {
        drop(shared.reserve_agent("one", device, revision).unwrap());
    }
}

#[tokio::test]
async fn saturated_waiting_list_still_allows_idle_siblings() {
    let (_folder, shared) = agent_hub();
    let (_receiver, one) = agent_host(&shared, "one");
    // Fill every waiting slot for A. The account and Mac queue limits
    // should bound waiting, without making idle B inaccessible.
    {
        let held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
        let wait = tokio::time::Instant::now() + Duration::from_secs(5);
        let owners: Vec<_> = (0..8).map(|i| format!("owner-{i}")).collect();
        let mut tickets = Vec::new();
        for owner in &owners {
            for _ in 0..4 {
                let mut ticket = Box::pin(shared.wait_agent("one", "a", &one["a"], owner, wait));
                tokio::select! {
                    biased;
                    _ = &mut ticket => panic!("expected to wait for A"),
                    _ = std::future::ready(()) => {}
                }
                tickets.push(ticket);
            }
        }
        assert!(matches!(
            shared
                .wait_agent("one", "a", &one["a"], "extra", wait)
                .await,
            Err(CircuitError::Busy)
        ));
        let idle = shared
            .wait_agent("one", "b", &one["b"], &owners[0], wait)
            .await
            .expect("saturation on A must not block idle B");
        assert!(matches!(
            shared
                .wait_agent("one", "b", &one["b"], "extra", wait)
                .await,
            Err(CircuitError::Busy)
        ));
        drop(idle);
        drop(held);
        assert!(matches!(
            shared
                .wait_agent("one", "a", &one["a"], "extra", wait)
                .await,
            Err(CircuitError::Busy)
        ));
        drop(tickets);
        assert!(shared.reserve_agent("one", "a", &one["a"]).is_ok());
    }
}

#[tokio::test]
async fn continuous_arrivals_preserve_account_rotation_and_ticket_order() {
    let (_folder, shared) = agent_hub();
    let (mut receiver, revisions) = agent_host(&shared, "one");
    let revision = &revisions["a"];
    let mut held = shared.reserve_agent("one", "a", revision).unwrap();
    let owners: Vec<_> = (0..8).map(|i| format!("qa-{i}")).collect();
    let mut tickets = std::collections::VecDeque::new();
    // Always keep four requests per account queued. New work arrives
    // before the previous owner releases, even when others still wait.
    for owner in &owners {
        for _ in 0..4 {
            let mut ticket = Box::pin(shared.wait_agent(
                "one",
                "a",
                revision,
                owner,
                tokio::time::Instant::now() + Duration::from_secs(30),
            ));
            tokio::select! {
                biased;
                _ = &mut ticket => panic!("expected initial contention"),
                _ = std::future::ready(()) => {}
            }
            tickets.push_back((owner, ticket));
        }
    }
    for round in 0..128 {
        for owner in &owners {
            drop(held);
            let index = tickets
                .iter()
                .position(|(principal, _)| principal == &owner)
                .unwrap();
            let (_, mut next) = tickets.remove(index).unwrap();
            // The next rightful ticket must be ready even if none of the
            // other tasks is polled. Avoid wall-clock sleeps in this test.
            held = tokio::select! {
                biased;
                result = &mut next => result.unwrap(),
                _ = std::future::ready(()) => panic!("lost turn for {owner} in round {round}"),
            };
            let mut refill = Box::pin(shared.wait_agent(
                "one",
                "a",
                revision,
                owner,
                tokio::time::Instant::now() + Duration::from_secs(30),
            ));
            tokio::select! {
                biased;
                _ = &mut refill => panic!("refill bypassed a lease"),
                _ = std::future::ready(()) => {}
            }
            tickets.push_back((owner, refill));
        }
    }
    drop(tickets);
    drop(held);
    assert!(shared.reserve_agent("one", "a", revision).is_ok());
    assert!(receiver.try_recv().is_err());
}

#[tokio::test]
async fn only_unsent_flexible_opens_can_change_macs() {
    let (_folder, shared) = agent_hub();
    let (mut left, one) = agent_host(&shared, "one");
    let (mut right, two) = agent_host(&shared, "two");
    let (mut last, three) = agent_host(&shared, "three");
    let choices = || {
        [
            ("one", "a", one["a"].as_str()),
            ("two", "a", two["a"].as_str()),
            ("three", "a", three["a"].as_str()),
        ]
        .into_iter()
    };
    let connection = lock(&shared.hosts)["one"].connection;
    for flexible in [None, Some(0), Some(3)] {
        let load = |cpu| {
            shared.set_load(
                "one",
                connection,
                LoadReport {
                    cpu_percent: cpu,
                    memory_percent: 10.0,
                    memory_total_bytes: 1024,
                    starting_device: false,
                },
            )
        };
        load(10.0);
        let lease = shared.reserve_agent("one", "a", &one["a"]).unwrap();
        load(99.0);
        let deadline = flexible.map(|s| tokio::time::Instant::now() + Duration::from_secs(s));
        let mut opened = Box::pin(lease.open_selected(
            0,
            choices(),
            flexible.is_some(),
            deadline,
            |_| Ok(DirectGrant::default()),
            |_, _| {},
        ));
        if flexible == Some(3) {
            let message = tokio::select! {
                _ = &mut opened => panic!("second Mac should receive the open"),
                message = right.recv() => message.unwrap(),
            };
            let HubMessage::OpenAgentCircuit { circuit, .. } = message else {
                panic!("unexpected message");
            };
            assert!(shared.reserve_agent("one", "b", &one["b"]).is_err());
            assert!(!lock(&shared.hosts)["one"].agent_leases.contains_key("a"));
            assert!(lock(&shared.hosts)["two"].agent_leases.contains_key("a"));
            // The second Mac received the request but lost its reply.
            drop(shared.claim_circuit(&circuit, "two").unwrap());
            assert!(matches!(opened.await, Err(CircuitError::NotConnected)));
        } else if flexible == Some(0) {
            assert!(matches!(opened.await, Err(CircuitError::QueueExpired)));
        } else {
            assert!(matches!(opened.await, Err(CircuitError::Overloaded)));
        }
        assert!(left.try_recv().is_err() && right.try_recv().is_err() && last.try_recv().is_err());
        assert!(
            lock(&shared.hosts)
                .values()
                .all(|h| h.agent_leases.is_empty())
        );
        assert!(lock(&shared.circuits).is_empty());
    }
}

#[tokio::test]
async fn saturated_transport_redirects_flexible_requests_and_wakes_pins() {
    let (_folder, shared) = agent_hub();
    let (mut receiver, one) = agent_host(&shared, "one");
    let (_other, two) = agent_host(&shared, "two");
    // One request can wait across two Macs but never dispatches both.
    let choices = || {
        [
            ("one", "a", one["a"].as_str()),
            ("two", "a", two["a"].as_str()),
        ]
        .into_iter()
    };
    // A Mac can have free devices but no more circuit slots. Keep a pin
    // queued there and let a flexible request make progress on another Mac.
    {
        let mut circuits = Vec::new();
        for _ in 0..MAX_PENDING_CIRCUITS {
            let mut pending = Box::pin(shared.open_circuit("one"));
            tokio::select! {
                _ = &mut pending => panic!("circuit must wait for Mac"),
                message = receiver.recv() => assert!(matches!(message, Some(HubMessage::OpenCircuit { .. }))),
            }
            circuits.push(pending);
        }
        let wait = tokio::time::Instant::now() + Duration::from_secs(2);
        let (index, lease) = shared.wait_any(choices(), "flexible", wait).await.unwrap();
        assert_eq!(index, 1, "first Mac has no circuit slots");
        drop(lease);
        assert!(matches!(
            shared.reserve_agent("one", "a", &one["a"]),
            Err(CircuitError::Busy)
        ));
        let mut pinned = Box::pin(shared.wait_agent("one", "a", &one["a"], "pinned", wait));
        tokio::select! {
            biased;
            _ = &mut pinned => panic!("granted before circuit capacity returned"),
            _ = std::future::ready(()) => {}
        }
        let release = async {
            tokio::task::yield_now().await;
            drop(circuits.pop().unwrap());
        };
        let (lease, ()) = tokio::join!(pinned, release);
        assert_eq!(lease.unwrap().host, "one");
        assert!(receiver.try_recv().is_err());
    }
}

#[tokio::test]
async fn a_sandboxed_lease_survives_startup_but_ends_on_actual_capability_loss() {
    let (_folder, shared) = agent_hub();
    let (_receiver, _) = agent_host(&shared, "one");
    let (connection, mut rows) = {
        let hosts = lock(&shared.hosts);
        (hosts["one"].connection, hosts["one"].devices.clone())
    };
    rows[0].state = "shutdown".into();
    rows[0].capabilities = vec!["sandboxed".into(), "ui_tree".into()].into();
    shared.set_devices("one", connection, rows.clone());
    let revision = lock(&shared.hosts)["one"].agent_revisions["a"].clone();
    let lease = shared.reserve_agent("one", "a", &revision).unwrap();
    for state in [
        "booting",
        "booted",
        "shuttingDown",
        "shutdown",
        "booting",
        "booted",
    ] {
        rows[0].state = state.into();
        shared.set_devices("one", connection, rows.clone());
        assert!(!lease.disconnected.is_cancelled(), "{state}");
    }
    rows[0].capabilities = vec!["ui_tree".into()].into();
    shared.set_devices("one", connection, rows);
    assert!(lease.disconnected.is_cancelled());
}

#[tokio::test]
async fn capability_withdrawal_invalidates_pre_dispatch_pins_and_leaves_siblings_available() {
    let (_folder, shared) = agent_hub();
    let (mut receiver, _) = agent_host(&shared, "one");
    let (connection, mut rows) = {
        let hosts = lock(&shared.hosts);
        (hosts["one"].connection, hosts["one"].devices.clone())
    };
    let report = |rows: &[DeviceSummary]| {
        shared.set_devices("one", connection, rows.to_owned());
        lock(&shared.hosts)["one"].agent_revisions.clone()
    };
    rows[0].capabilities = vec!["logs".into(), "ui_tree".into()].into();
    let original = report(&rows);
    let lease = shared.reserve_agent("one", "a", &original["a"]).unwrap();
    rows[0].capabilities = vec![
        "ui_tree".into(),
        "logs".into(),
        "logs".into(),
        "unknown".into(),
    ]
    .into();
    assert_eq!(report(&rows), original);
    assert!(!lease.disconnected.is_cancelled());

    rows[0].capabilities = vec!["ui_tree".into()].into();
    let withdrawn = report(&rows);
    assert_ne!(withdrawn["a"], original["a"]);
    assert_eq!(withdrawn["b"], original["b"]);
    assert!(lease.disconnected.is_cancelled());
    assert!(matches!(
        lease.open().await,
        Err(CircuitError::NotConnected)
    ));
    assert!(receiver.try_recv().is_err());
    assert!(matches!(
        shared.reserve_agent("one", "a", &withdrawn["a"]),
        Err(CircuitError::Busy)
    ));
    drop(lease);
    assert!(shared.reserve_agent("one", "a", &original["a"]).is_err());
    assert!(
        shared
            .reserve_inspection("one", "a", &original["a"])
            .is_err()
    );
    let (index, alternative) = shared
        .wait_any(
            [
                ("one", "a", original["a"].as_str()),
                ("one", "b", original["b"].as_str()),
            ]
            .into_iter(),
            "qa",
            tokio::time::Instant::now() + Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(index, 1);
    assert_eq!(alternative.device, "b");
    assert!(receiver.try_recv().is_err());
    drop(alternative);
    rows[0].capabilities = vec!["logs".into(), "ui_tree".into()].into();
    let restored = report(&rows);
    assert_ne!(restored["a"], original["a"]);
    assert_ne!(restored["a"], withdrawn["a"]);
    assert!(shared.reserve_agent("one", "a", &restored["a"]).is_ok());
}

#[tokio::test]
async fn agent_leases_are_exclusive_and_scoped_to_the_mac_connection() {
    let (_folder, shared) = agent_hub();
    let connect = |id: &str| agent_host(&shared, id);
    let (_private, _) = connect("private");
    {
        let mut hosts = lock(&shared.hosts);
        let worker = hosts.get_mut("private").unwrap();
        worker.single_use = true;
        let one = worker.devices[..1].to_vec();
        let many = worker.devices.clone();
        worker.refresh_agent_revisions(&one);
        let previous = worker.agent_revisions["a"].clone();
        worker.refresh_agent_revisions(&many);
        assert!(worker.agent_revisions.is_empty());
        worker.refresh_agent_revisions(&one);
        assert_ne!(worker.agent_revisions["a"], previous);
    }
    let (mut receiver, one) = connect("one");
    let (_other, two) = connect("two");
    // One request can wait across two Macs but never dispatches both.
    let choices = || {
        [
            ("one", "a", one["a"].as_str()),
            ("two", "a", two["a"].as_str()),
        ]
        .into_iter()
    };
    // Discovery was idle. A fresh report before allocation must change the
    // choice without opening a circuit or moving an explicitly pinned request.
    let left_connection = lock(&shared.hosts)["one"].connection;
    let report = |cpu, memory, starting| LoadReport {
        cpu_percent: cpu,
        memory_percent: memory,
        memory_total_bytes: 1024,
        starting_device: starting,
    };
    let before = shared.reserve_agent("one", "b", &one["b"]).unwrap();
    shared.set_load("one", left_connection, report(95.0, 20.0, false));
    let (winner, lease) = shared
        .wait_any(
            choices(),
            "qa",
            tokio::time::Instant::now() + Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert_eq!(winner, 1);
    drop(lease);
    assert!(matches!(before.open().await, Err(CircuitError::Overloaded)));
    drop(before);
    assert!(receiver.try_recv().is_err());
    assert!(matches!(
        shared.reserve_agent("one", "a", &one["a"]),
        Err(CircuitError::Overloaded)
    ));
    shared.set_load("one", left_connection, report(95.0, 95.0, true));
    let mut pinned = Box::pin(shared.wait_agent(
        "one",
        "a",
        &one["a"],
        "qa",
        tokio::time::Instant::now() + Duration::from_secs(2),
    ));
    tokio::select! {
        biased;
        _ = &mut pinned => panic!("boot must not hide memory pressure"),
        _ = std::future::ready(()) => {}
    }
    let recovery = async {
        tokio::time::sleep(Duration::from_millis(10)).await;
        shared.set_load("one", left_connection, report(95.0, 80.0, true));
    };
    let (result, ()) = tokio::join!(pinned, recovery);
    let granted = result.unwrap();
    assert_eq!(granted.host, "one");
    drop(granted);
    shared.set_load("one", left_connection, report(95.0, 20.0, false));
    {
        let mut hosts = lock(&shared.hosts);
        let load = hosts.get_mut("one").unwrap().load.as_mut().unwrap();
        load.received =
            Instant::now() - tether_hub_link::load::LOAD_FRESH_FOR + Duration::from_millis(20);
    }
    let granted = shared
        .wait_agent(
            "one",
            "a",
            &one["a"],
            "qa",
            tokio::time::Instant::now() + Duration::from_secs(2),
        )
        .await
        .unwrap();
    assert!(
        lock(&shared.hosts)["one"]
            .load
            .unwrap()
            .admission_report(Instant::now())
            .is_none()
    );
    drop(granted);
    for cancel in [true, false] {
        let left = shared.reserve_agent("one", "a", &one["a"]).unwrap();
        let right = shared.reserve_agent("two", "a", &two["a"]).unwrap();
        let mut waiting = Box::pin(shared.wait_any(
            choices(),
            "qa",
            tokio::time::Instant::now() + Duration::from_secs(5),
        ));
        tokio::select! {
            biased;
            _ = &mut waiting => panic!("both Macs are busy"),
            _ = std::future::ready(()) => {}
        }
        assert!(lock(&shared.hosts)["one"].queue.pending("a"));
        assert!(lock(&shared.hosts)["two"].queue.pending("a"));
        if cancel {
            drop(waiting);
            drop(right);
        } else {
            drop(right);
            let (index, selected) = waiting.await.unwrap();
            assert_eq!(index, 1);
            assert_eq!(selected.host, "two");
            assert!(matches!(
                shared.reserve_agent("two", "a", &two["a"]),
                Err(CircuitError::Busy)
            ));
        }
        assert!(!lock(&shared.hosts)["one"].queue.pending("a"));
        assert!(!lock(&shared.hosts)["two"].queue.pending("a"));
        drop(left);
    }
    let (index, first) = shared
        .wait_any(
            choices(),
            "qa",
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert_eq!(index, 0);
    assert!(shared.reserve_agent("two", "a", &two["a"]).is_ok());
    drop(first);
    for id in ["missing", "physical"] {
        assert!(matches!(
            shared.reserve_agent("one", id, &one["a"]),
            Err(CircuitError::NotConnected)
        ));
    }
    // A Mac update can arrive after discovery without changing the revision.
    let connection = lock(&shared.hosts)["one"].connection;
    let original = lock(&shared.hosts)["one"].devices.clone();
    for (holder, state) in [("member", "held"), ("local", "waiting"), ("agent", "held")] {
        shared.set_devices("one", connection, original.clone());
        let provisional = shared.reserve_agent("one", "a", &one["a"]).unwrap();
        let mut rows = original.clone();
        rows[0].session = Some(tether_hub_link::protocol::SessionSummary {
            installation: None,
            installation_event: None,
            id: None,
            holder: holder.into(),
            state: state.into(),
            member: None,
            since: now(),
            until: None,
        });
        shared.set_devices("one", connection, rows);
        assert!(matches!(provisional.open().await, Err(CircuitError::Busy)));
        assert!(receiver.try_recv().is_err());
        drop(provisional);
        assert!(matches!(
            shared.reserve_agent("one", "a", &one["a"]),
            Err(CircuitError::Busy)
        ));
        drop(shared.reserve_agent("one", "b", &one["b"]).unwrap());
    }
    for state in ["booting", "shuttingDown", "unavailable", "unknown"] {
        let mut rows = original.clone();
        rows[0].state = state.into();
        shared.set_devices("one", connection, rows);
        assert!(matches!(
            shared.reserve_agent("one", "a", &one["a"]),
            Err(CircuitError::Busy)
        ));
    }
    let mut starting = original.clone();
    starting[0].state = "shutdown".into();
    starting[0].start = Some(tether_hub_link::protocol::StartSummary {
        reason: "another_starting".into(),
        until: now() + 60,
    });
    shared.set_devices("one", connection, starting);
    assert!(matches!(
        shared.reserve_agent("one", "a", &one["a"]),
        Err(CircuitError::Busy)
    ));
    shared.set_devices("one", connection, original);
    // Poll the waiter again only after BOTH release and expiry. The order
    // in which the executor notices these events must not revive the ticket.
    let held = shared.reserve_agent("one", "b", &one["b"]).unwrap();
    let mut late = Box::pin(shared.wait_agent(
        "one",
        "b",
        &one["b"],
        "late",
        tokio::time::Instant::now() + Duration::from_millis(50),
    ));
    tokio::select! {
        biased;
        _ = &mut late => panic!("device is held"),
        _ = std::future::ready(()) => {}
    }
    tokio::time::sleep(Duration::from_millis(60)).await;
    drop(held);
    // An expired task may not run immediately. New arrivals must already
    // see the device as free and late cleanup must preserve its new lease.
    let successor = shared.reserve_agent("one", "b", &one["b"]).unwrap();
    assert!(matches!(late.await, Err(CircuitError::QueueExpired)));
    assert!(matches!(
        shared.reserve_agent("one", "b", &one["b"]),
        Err(CircuitError::Busy)
    ));
    drop(successor);
    drop(shared.reserve_agent("one", "b", &one["b"]).unwrap());

    let barrier = std::sync::Barrier::new(8);
    let old = std::thread::scope(|scope| {
        let attempts: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    shared.reserve_agent("one", "a", &one["a"])
                })
            })
            .collect();
        let mut winners = Vec::new();
        for attempt in attempts {
            match attempt.join().unwrap() {
                Ok(lease) => winners.push(lease),
                Err(CircuitError::Busy) => {}
                Err(error) => panic!("unexpected error {error:?}"),
            }
        }
        assert_eq!(winners.len(), 1);
        winners.pop().unwrap()
    });
    // Enqueue in a deterministic order while the first grant is still live.
    let wait = tokio::time::Instant::now() + Duration::from_secs(5);
    let enqueue = |owner| shared.wait_agent("one", "a", &one["a"], owner, wait);
    let mut cancelled = Box::pin(enqueue("p"));
    let mut first = Box::pin(enqueue("p"));
    let mut second = Box::pin(enqueue("p"));
    let mut fourth = Box::pin(enqueue("p"));
    for queued in [&mut cancelled, &mut first, &mut second, &mut fourth] {
        tokio::select! {
            biased;
            _ = queued => panic!("granted while held"),
            _ = std::future::ready(()) => {}
        }
    }
    assert!(matches!(enqueue("p").await, Err(CircuitError::Busy)));
    drop(fourth);
    drop(cancelled);
    assert!(matches!(
        shared
            .wait_agent(
                "one",
                "a",
                &one["a"],
                "other",
                tokio::time::Instant::now() + Duration::from_millis(1)
            )
            .await,
        Err(CircuitError::QueueExpired)
    ));
    // Three principals arrive in bursts. Each gets a turn before the
    // oldest principal's second ticket, with FIFO inside each principal.
    let mut third = Box::pin(enqueue("q"));
    let mut fourth = Box::pin(enqueue("q"));
    let mut fifth = Box::pin(enqueue("r"));
    for queued in [&mut third, &mut fourth, &mut fifth] {
        tokio::select! {
            biased;
            _ = queued => panic!("granted while held"),
            _ = std::future::ready(()) => {}
        }
    }
    let _neighbor = shared.reserve_agent("one", "b", &one["b"]).unwrap();
    let _other_mac = shared.reserve_agent("two", "a", &two["a"]).unwrap();
    {
        let mut pending = Box::pin(old.open());
        tokio::select! {
            _ = &mut pending => panic!("should wait for the Mac"),
            message = receiver.recv() => assert!(matches!(message,Some(HubMessage::OpenAgentCircuit { .. }))),
        }
        assert!(matches!(
            shared.reserve_agent("one", "a", &one["a"]),
            Err(CircuitError::Busy)
        ));
    }
    assert!(lock(&shared.circuits).is_empty());
    drop(old);
    // Immediate inspections cannot jump ahead, even before the waiter wakes.
    assert!(matches!(
        shared.reserve_agent("one", "a", &one["a"]),
        Err(CircuitError::Busy)
    ));
    tokio::select! {
        biased;
        _ = &mut second => panic!("younger ticket won"),
        _ = std::future::ready(()) => {}
    }
    drop(first.await.unwrap());
    macro_rules! expect_turn {
        ($next:ident, $later:ident) => {{
            tokio::select! {
                biased;
                _ = &mut $later => panic!("a burst of tickets skipped another account"),
                result = &mut $next => drop(result.unwrap()),
            }
        }};
    }
    expect_turn!(third, second);
    expect_turn!(fifth, fourth);
    expect_turn!(second, fourth);
    let old = fourth.await.unwrap();
    let mut stale = Box::pin(enqueue("other"));
    tokio::select! {
        biased;
        _ = &mut stale => panic!("the second lease still owns the device"),
        _ = std::future::ready(()) => {}
    }
    let (mut replacement, new) = connect("one");
    assert!(matches!(
        shared.reserve_agent("one", "a", &one["a"]),
        Err(CircuitError::NotConnected)
    ));
    assert!(old.disconnected.is_cancelled());
    let current = shared.reserve_agent("one", "a", &new["a"]).unwrap();
    assert!(matches!(stale.await, Err(CircuitError::NotConnected)));
    assert!(matches!(old.open().await, Err(CircuitError::NotConnected)));
    assert!(replacement.try_recv().is_err());
    drop(old);
    assert!(matches!(
        shared.reserve_agent("one", "a", &new["a"]),
        Err(CircuitError::Busy)
    ));
    drop(current);
    assert!(shared.reserve_agent("one", "a", &new["a"]).is_ok());
    let (connection, mut rows) = {
        let hosts = lock(&shared.hosts);
        (hosts["one"].connection, hosts["one"].devices.clone())
    };
    rows[0].state = "shutdown".into();
    shared.set_devices("one", connection, rows.clone());
    let lease = shared.reserve_agent("one", "a", &new["a"]).unwrap();
    rows[0].model = Some("A different phone".into());
    shared.set_devices("one", connection, rows.clone());
    assert!(matches!(
        lease.open().await,
        Err(CircuitError::NotConnected)
    ));
    assert!(replacement.try_recv().is_err());
    drop(lease);
    assert!(matches!(
        shared.reserve_agent("one", "a", &new["a"]),
        Err(CircuitError::NotConnected)
    ));
    shared.set_devices("one", connection, vec![]);
    shared.set_devices("one", connection, rows.clone());
    assert!(matches!(
        shared.reserve_agent("one", "b", &new["b"]),
        Err(CircuitError::NotConnected)
    ));
    rows.push(rows[0].clone());
    shared.set_devices("one", connection, rows);
    assert!(!lock(&shared.hosts)["one"].agent_revisions.contains_key("a"));
}

#[test]
fn scheduling_discards_pressure_and_boot_flags_before_dashboard_staleness() {
    use tether_hub_link::load::LOAD_FRESH_FOR;
    let load = LiveLoad {
        report: LoadReport {
            cpu_percent: 98.0,
            memory_percent: 80.0,
            memory_total_bytes: 1024,
            starting_device: true,
        },
        received: Instant::now(),
        at: now(),
    };
    let boundary = load.received + LOAD_FRESH_FOR;
    let current = load.admission_report(boundary);
    assert_eq!(level(current), "overloaded");
    assert!(current.unwrap().starting_device);
    let later = boundary + Duration::from_nanos(1);
    assert!(later < load.received + LOAD_STALE_AFTER);
    assert!(load.admission_report(later).is_none());
    assert_eq!(level(load.admission_report(later)), "unknown");
}

#[tokio::test]
async fn automation_hosts_fail_closed_and_queued_pairing_cannot_cross_reconnect() {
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
    let connect = |features| {
        let (sender, receiver) = mpsc::channel(1);
        shared.attach_host(
            &HostRecord {
                device_tags: Default::default(),
                drain_agents: false,
                id: "lab".into(),
                name: "Lab".into(),
                token_hash: "test".into(),
                created_at: now(),
            },
            sender,
            "test".into(),
            features,
            CancellationToken::new(),
            Default::default(),
        );
        receiver
    };
    let member = Member {
        key: "key".into(),
        id: "member".into(),
        name: "Person".into(),
        cancel: CancellationToken::new(),
    };
    let pair = || shared.request_pairing("lab", "Web".into(), &member);
    let _first = connect(HostFeatures::default());
    let gate = lock(&shared.hosts)["lab"].pairing.clone();
    let turn = gate.lock().await;
    let mut pairing = Box::pin(pair());
    tokio::select! {
        biased;
        _ = &mut pairing => panic!("pairing did not wait"),
        _ = tokio::task::yield_now() => {}
    }
    let mut replacement = connect(HostFeatures::default());
    drop(turn);
    assert!(pairing.await.unwrap_err().contains("reconnected"));
    assert!(replacement.try_recv().is_err());

    let dedicated = HostFeatures {
        agents_only: true,
        sessions: true,
        admission: true,
        device_agent: true,
        transfer_session: true,
        end_session: true,
        ..Default::default()
    };
    for (features, agent) in [
        (dedicated, true),
        (
            HostFeatures {
                single_use: true,
                ..dedicated
            },
            true,
        ),
        (
            HostFeatures {
                single_use: true,
                agents_only: false,
                ..dedicated
            },
            false,
        ),
        (
            HostFeatures {
                manage_devices: true,
                ..dedicated
            },
            false,
        ),
        (
            HostFeatures {
                admission: false,
                ..dedicated
            },
            false,
        ),
    ] {
        let mut inbox = connect(features);
        assert!(shared.browser_disabled("lab"));
        assert!(matches!(
            shared.open_circuit("lab").await,
            Err(CircuitError::AutomationOnly)
        ));
        assert!(pair().await.unwrap_err().contains("automation"));
        assert!(inbox.try_recv().is_err());
        let hosts = lock(&shared.hosts);
        let host = &hosts["lab"];
        assert_eq!(host.device_agent, agent);
        assert!(!host.manage_devices && !host.transfer_session && !host.end_session);
        assert!(host.pairings.is_empty());
        assert_eq!(host.pending_circuits, 0);
    }
}

#[test]
fn queued_rosters_cannot_restore_a_removed_administrator() {
    let (_folder, shared) = agent_hub();
    let obsolete = HubMessage::Members {
        members: vec!["removed".into()],
        administrators: vec!["removed".into()],
    };
    let HubMessage::Members {
        members,
        administrators,
    } = shared.outgoing_control(obsolete)
    else {
        panic!("expected membership update");
    };
    assert!(members.is_empty() && administrators.is_empty());
    assert!(matches!(
        shared.outgoing_control(HubMessage::Rescan),
        HubMessage::Rescan
    ));
}

#[tokio::test]
async fn replaced_device_cancels_only_its_lease_and_stays_busy_until_release() {
    let (_folder, shared) = agent_hub();
    let (_receiver, revisions) = agent_host(&shared, "one");
    let first = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
    let queued = shared
        .wait_agent(
            "one",
            "b",
            &revisions["b"],
            "qa",
            tokio::time::Instant::now() + Duration::from_secs(2),
        )
        .await
        .unwrap();
    let mut devices = lock(&shared.hosts)["one"].devices.clone();
    devices[0].state = "shutdown".into();
    shared.set_devices("one", first.connection, devices.clone());
    assert!(!first.disconnected.is_cancelled());
    devices[0].model = Some("replacement".into());
    shared.set_devices("one", first.connection, devices.clone());
    assert!(first.disconnected.is_cancelled());
    assert!(!queued.disconnected.is_cancelled());
    let new = lock(&shared.hosts)["one"].agent_revisions["a"].clone();
    assert!(matches!(
        shared.reserve_agent("one", "a", &new),
        Err(CircuitError::Busy)
    ));
    drop(first);
    let replacement = shared.reserve_agent("one", "a", &new).unwrap();
    devices.remove(1);
    shared.set_devices("one", replacement.connection, devices);
    assert!(queued.disconnected.is_cancelled());
    assert!(!replacement.disconnected.is_cancelled());
}

#[tokio::test]
async fn full_control_channel_does_not_consume_a_circuit_slot() {
    let (_folder, shared) = agent_hub();
    let (mut receiver, revisions) = agent_host(&shared, "one");
    let sender = lock(&shared.hosts)["one"].sender.clone();
    for _ in 0..sender.capacity() {
        sender.try_send(HubMessage::Rescan).unwrap();
    }
    let lease = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
    assert!(matches!(lease.open().await, Err(CircuitError::Busy)));
    assert!(lock(&shared.circuits).is_empty());
    assert_eq!(lock(&shared.hosts)["one"].pending_circuits, 0);
    while let Ok(message) = receiver.try_recv() {
        assert!(matches!(message, HubMessage::Rescan));
    }
}

#[tokio::test]
async fn identity_loss_before_dispatch_redirects_only_flexible_requests() {
    for flexible in [false, true] {
        let (_folder, shared) = agent_hub();
        let (mut first, one) = agent_host(&shared, "one");
        let (mut second, two) = agent_host(&shared, "two");
        let choices = [
            ("one", "a", one["a"].as_str()),
            ("two", "a", two["a"].as_str()),
        ];
        let lease = shared.reserve_agent("one", "a", &one["a"]).unwrap();
        shared.set_devices("one", lease.connection, vec![]);
        let deadline = flexible.then(|| tokio::time::Instant::now() + Duration::from_secs(2));
        let mut open = Box::pin(lease.open_selected(
            0,
            choices.into_iter(),
            flexible,
            deadline,
            |_| Ok(DirectGrant::default()),
            |_, _| {},
        ));
        if flexible {
            tokio::select! {
                _ = &mut open => panic!("available sibling should receive the request"),
                message = second.recv() => assert!(matches!(message, Some(HubMessage::OpenAgentCircuit { .. }))),
            }
        } else {
            assert!(matches!(open.await, Err(CircuitError::NotConnected)));
            assert!(second.try_recv().is_err());
        }
        assert!(first.try_recv().is_err());
    }
}

#[tokio::test]
async fn a_filtered_open_checks_every_fallback_and_never_redirects_a_pin() {
    use super::lab_tests::{connect_with_id, lab_features, lab_hub, row};
    use futures_util::FutureExt;
    use serde_json::json;
    use tether_hub_link::device_filter::DeviceFilter;

    let hub = lab_hub(None);
    let shared = &hub.shared;
    let owner = shared.device_principal(&hub.hash).unwrap();
    let ids = ["first", "second", "third"];
    let rows = ids.map(|id| {
        let mut device = row(id, "simulator", None);
        device.tags.push("ci".into());
        device.traits.form = Some("phone".into());
        device
    });
    let features = HostFeatures {
        traits: true,
        ..lab_features()
    };
    let (mut mac, connection) = connect_with_id(&hub, features, rows.to_vec());
    let revisions = lock(&shared.hosts)[&hub.mac].agent_revisions.clone();
    let choices = ids.map(|id| (hub.mac.as_str(), id, revisions[id].as_str()));
    let fields = json!({"tag":"ci", "form":"phone"});
    let filter = DeviceFilter::parse_grant(fields.as_object().unwrap()).unwrap();

    for flexible in [false, true] {
        shared.set_devices(&hub.mac, connection, rows.to_vec());
        let lease = shared
            .reserve_agent_for(&hub.mac, ids[0], &revisions[ids[0]], Some(&owner))
            .unwrap();
        let mut open = Box::pin(lease.open_selected(
            0,
            choices.into_iter(),
            flexible,
            Some(tokio::time::Instant::now() + Duration::from_secs(30)),
            |i| {
                assert!(flexible || i == 0);
                let limit = shared.pool_limit(&hub.mac);
                // Between the last look and the send, two devices lose a requirement. The
                // third changes only its power state. None of the revisions change.
                if i == 0 {
                    let listing = shared.agent_listing(&hub.hash);
                    assert!(
                        listing[0]["devices"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .all(|row| filter.matches_statement(row))
                    );
                    let mut changed = rows.to_vec();
                    changed[0].tags.clear();
                    changed[1].traits.form = None;
                    changed[2].state = "shutdown".into();
                    shared.set_devices(&hub.mac, connection, changed);
                    assert_eq!(lock(&shared.hosts)[&hub.mac].agent_revisions, revisions);
                }
                Ok(DirectGrant {
                    limit,
                    filter: Some((&hub.hash, &filter)),
                })
            },
            |i, _| assert_eq!(i, 2),
        ));
        if flexible {
            assert!(open.as_mut().now_or_never().is_none());
            let HubMessage::OpenAgentCircuit {
                circuit, device, ..
            } = mac.try_recv().unwrap()
            else {
                panic!("only the third device should receive the claim");
            };
            assert_eq!(device, ids[2]);
            drop(shared.claim_circuit(&circuit, &hub.mac).unwrap());
        }
        assert!(matches!(open.await, Err(CircuitError::NotConnected)));
        assert!(mac.try_recv().is_err());
        assert!(lock(&shared.hosts)[&hub.mac].agent_leases.is_empty());
        assert!(lock(&shared.circuits).is_empty());
    }
}

#[tokio::test]
async fn a_filtered_dispatch_rechecks_hub_tags_and_pool_rules_before_sending() {
    use super::lab_tests::{connect, lab_features, lab_hub, row};
    use crate::device_tags::HubTags;
    use serde_json::{Value, json};
    use tether_hub_link::device_filter::DeviceFilter;

    let hub = lab_hub(Some(&|mac, token| {
        json!({
            "pools": [{"mac":mac, "mode":"agents_only", "tokens":[token]}],
            "names":{"mobile":[mac]}
        })
    }));
    let shared = &hub.shared;
    let owner = shared.device_principal(&hub.hash).unwrap();
    let device = row("one", "simulator", None);
    let mut mac = connect(&hub, lab_features(), vec![device.clone()]);
    let revision = lock(&shared.hosts)[&hub.mac].agent_revisions[&device.id].clone();
    let fields = json!({"tag":"ci","pool":"mobile"});
    let filter = DeviceFilter::parse_grant(fields.as_object().unwrap()).unwrap();
    let tag = |enabled, mac: &mut mpsc::Receiver<HubMessage>| {
        shared
            .state
            .update(|fleet| {
                let tags = &mut fleet.hosts[0].device_tags;
                if enabled {
                    tags.insert(
                        device.id.clone(),
                        HubTags::new(vec!["ci".into()], Some(&device)),
                    );
                } else {
                    tags.remove(&device.id);
                }
                Ok::<_, std::io::Error>(())
            })
            .unwrap();
        shared.refresh();
        // This host keeps sessions. Each roster update sends a membership notice.
        assert!(matches!(mac.try_recv(), Ok(HubMessage::Members { .. })));
    };
    let path = shared.state.path().join("device-pools.json");
    let original: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let apply = |policy: &Value| {
        let before = shared.pool_rules();
        std::fs::write(&path, policy.to_string()).unwrap();
        shared.follow_pools();
        assert_ne!(shared.pool_rules(), before);
    };
    let reserve = || {
        let listing = shared.agent_listing(&hub.hash);
        let mut shown = listing[0]["devices"][0].clone();
        shown["pools"] = listing[0]["pools"].clone();
        assert!(filter.matches_statement(&shown));
        shared
            .reserve_agent_for(&hub.mac, &device.id, &revision, Some(&owner))
            .unwrap()
    };
    let dispatch = |lease: &AgentLease<'_>| {
        let grant = DirectGrant {
            limit: None,
            filter: Some((&hub.hash, &filter)),
        };
        shared.dispatch_grant(&hub.mac, Some(lease), None, grant)
    };

    tag(true, &mut mac);
    let lease = reserve();
    tag(false, &mut mac);
    assert!(matches!(dispatch(&lease), Err(CircuitError::NotConnected)));
    drop(lease);
    tag(true, &mut mac);

    for change in ["name", "access", "limit"] {
        let lease = reserve();
        let mut policy = original.clone();
        match change {
            "name" => policy["names"] = json!({}),
            "access" => policy["pools"][0]["tokens"] = json!([]),
            _ => policy["pools"][0]["max_lease_seconds"] = json!(300),
        }
        apply(&policy);
        assert!(
            matches!(dispatch(&lease), Err(CircuitError::NotConnected)),
            "{change}"
        );
        drop(lease);
        apply(&original);
    }
    assert!(mac.try_recv().is_err());
    assert!(lock(&shared.circuits).is_empty());

    // The name and the tag still fit after a change to channel permissions. This new hold
    // keeps the rules in force at dispatch, even if the operator changes them again.
    let lease = reserve();
    let mut narrowed = original.clone();
    narrowed["pools"][0]["allow"] = json!([]);
    apply(&narrowed);
    let rules = shared.pools();
    let wait = dispatch(&lease).unwrap();
    assert!(matches!(
        mac.try_recv(),
        Ok(HubMessage::OpenAgentCircuit { .. })
    ));
    apply(&original);
    tag(false, &mut mac);
    assert!(!lease.disconnected.is_cancelled());
    let held = shared.rules_of(&lock(&shared.hosts)[&hub.mac], &device.id);
    assert!(Arc::ptr_eq(&rules, &held));
    drop(wait);
}

#[tokio::test]
async fn a_filtered_dispatch_rechecks_capabilities_after_pool_changes() {
    use super::lab_tests::{connect, lab_features, lab_hub, row};
    use serde_json::{Value, json};
    use tether_hub_link::system::HostSystem;

    let hub = lab_hub(Some(&|mac, token| {
        json!([{
            "mac":mac, "mode":"single_use", "tokens":[token]
        }])
    }));
    let shared = &hub.shared;
    let owner = shared.device_principal(&hub.hash).unwrap();
    let mut device = row("one", "emulator", None);
    device.platform = "android".into();
    device.capabilities.insert("touch");
    device.capabilities.insert("screen_h264");
    let features = HostFeatures {
        system: HostSystem::LinuxX86,
        single_use: true,
        disconnect_grace: true,
        lease_ports: true,
        lease_port_list: true,
        lease_screen: true,
        lease_egress: true,
        ..lab_features()
    };
    let mut mac = connect(&hub, features, vec![device]);
    let revision = lock(&shared.hosts)[&hub.mac].agent_revisions["one"].clone();
    let reserve = || {
        shared
            .reserve_agent_for(&hub.mac, "one", &revision, Some(&owner))
            .unwrap()
    };
    let dispatch = |lease: &AgentLease<'_>, required: &str| {
        let fields = json!({"capabilities":required});
        let filter = DeviceFilter::parse(fields.as_object().unwrap()).unwrap();
        shared.dispatch_grant(
            &hub.mac,
            Some(lease),
            None,
            DirectGrant {
                limit: None,
                filter: Some((&hub.hash, &filter)),
            },
        )
    };
    let path = shared.state.path().join("device-pools.json");
    let mut policy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for (required, channel, field, change) in [
        ("egress", "egress", "limits", json!({"ports":[8081]})),
        ("screen_h264", "screen", "allow", json!(["ports"])),
    ] {
        // Egress needs more than a list of ports. H.264 needs an allowed screen socket
        // even on a device which explicitly advertised its encoder.
        let listed = shared.agent_listing(&hub.hash);
        assert!(
            listed[0]["lease_allow"]
                .as_array()
                .unwrap()
                .contains(&json!(channel))
        );
        let lease = reserve();
        policy[0][field] = change;
        std::fs::write(&path, policy.to_string()).unwrap();
        shared.follow_pools();
        assert_eq!(
            lock(&shared.hosts)[&hub.mac].agent_revisions["one"],
            revision
        );
        assert!(
            matches!(dispatch(&lease, required), Err(CircuitError::NotConnected)),
            "{required}"
        );
        assert!(mac.try_recv().is_err());
        assert!(lock(&shared.circuits).is_empty());
    }

    let lease = reserve();
    let _wait = dispatch(
        &lease,
        "agents_only,single_use,disconnect_grace,touch,ports",
    )
    .unwrap();
    assert!(matches!(
        mac.try_recv(),
        Ok(HubMessage::OpenAgentCircuit { .. })
    ));
}

#[tokio::test]
async fn a_grant_uses_the_devices_platform_and_the_hosts_encoder_evidence() {
    use super::lab_tests::{connect, lab_features, lab_hub, row};
    use serde_json::json;
    use tether_hub_link::system::HostSystem;

    for (system, kind, platform, expected) in [
        (
            HostSystem::Mac,
            "simulator",
            "iOS",
            json!([
                "agents_only",
                "single_use",
                "ports",
                "screen",
                "screen_h264"
            ]),
        ),
        (
            HostSystem::LinuxX86,
            "emulator",
            "android",
            json!([
                "agents_only",
                "single_use",
                "ports",
                "adb",
                "commands",
                "screen",
                "egress"
            ]),
        ),
    ] {
        let hub = lab_hub(None);
        let shared = &hub.shared;
        let owner = shared.device_principal(&hub.hash).unwrap();
        let mut device = row("one", kind, None);
        device.platform = platform.into();
        let features = HostFeatures {
            system,
            single_use: true,
            lease_ports: true,
            lease_adb: true,
            lease_commands: true,
            lease_egress: true,
            lease_screen: true,
            ..lab_features()
        };
        let mut mac = connect(&hub, features, vec![device]);
        let revision = lock(&shared.hosts)[&hub.mac].agent_revisions["one"].clone();
        let lease = shared
            .reserve_agent_for(&hub.mac, "one", &revision, Some(&owner))
            .unwrap();
        let statement = lease
            .commit_grant(&hub.hash, |row, _| Ok(row.clone()))
            .unwrap();
        assert_eq!(statement["revision"], revision);
        assert_eq!(statement["capabilities"], expected);
        assert!(mac.try_recv().is_err());
    }
}

#[tokio::test]
async fn only_the_original_booking_can_commit_and_keep_the_current_rules() {
    use super::lab_tests::{connect, lab_features, lab_hub, row};
    use serde_json::{Value, json};

    let hub = lab_hub(Some(
        &|mac, token| json!({"pools": [{"mac":mac, "mode":"agents_only", "tokens":[token]}]}),
    ));
    let shared = &hub.shared;
    let owner = shared.device_principal(&hub.hash).unwrap();
    let mut device = row("one", "simulator", None);
    device.traits.model_key = Some("apple/iphone-18".into());
    let features = HostFeatures {
        traits: true,
        ..lab_features()
    };
    let mut mac = connect(&hub, features, vec![device]);
    let revision = lock(&shared.hosts)[&hub.mac].agent_revisions["one"].clone();
    let reserve = |owner: &str| {
        shared
            .reserve_agent_for(&hub.mac, "one", &revision, Some(owner))
            .unwrap()
    };
    let held_rules = || shared.rules_of(&lock(&shared.hosts)[&hub.mac], "one");
    let refused = |lease: &AgentLease<'_>| {
        assert_eq!(
            lease.commit_grant::<()>(&hub.hash, |_, _| panic!("stale reservation")),
            Err(Code::PoolRefused)
        );
    };

    refused(&reserve("another"));
    let stale = reserve(&owner);
    drop(stale.keep(shared.clone()));
    let lease = reserve(&owner);
    refused(&stale);
    drop(stale);

    let initial = held_rules();
    let path = shared.state.path().join("device-pools.json");
    let mut policy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    policy["pools"][0]["max_lease_seconds"] = json!(30);
    std::fs::write(&path, policy.to_string()).unwrap();
    shared.follow_pools();
    let current = shared.pools();
    assert!(!Arc::ptr_eq(&initial, &current));
    assert_eq!(
        lease.commit_grant::<()>(&hub.hash, |_, _| Err(Code::Requirements)),
        Err(Code::Requirements)
    );
    assert!(Arc::ptr_eq(&held_rules(), &initial));
    let limit = lease.commit_grant(&hub.hash, |row, limit| {
        assert_eq!(row["traits"], json!({"modelKey":"apple/iphone-18"}));
        assert_eq!(row["lab"], Value::Null);
        assert_eq!(row["declared"], Value::Null);
        Ok(limit)
    });
    assert_eq!(limit, Ok(Some(Duration::from_secs(30))));
    assert!(Arc::ptr_eq(&held_rules(), &current));
    assert!(mac.try_recv().is_err());
    drop(lease);
    assert!(lock(&shared.hosts)[&hub.mac].agent_leases.is_empty());
}

#[tokio::test]
async fn releasing_slot_survives_inventory_withdrawal_but_not_host_replacement() {
    let (_folder, shared) = agent_hub();
    let (_receiver, revisions) = agent_host(&shared, "one");
    let lease = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
    let rows = lock(&shared.hosts)["one"].devices.clone();
    assert!(lease.begin_release());
    assert!(!lease.begin_release());
    shared.set_devices("one", lease.connection, vec![]);
    shared.set_devices("one", lease.connection, rows);
    assert!(!lease.disconnected.is_cancelled());
    let revision = lock(&shared.hosts)["one"].agent_revisions["a"].clone();
    assert!(matches!(
        shared.reserve_agent("one", "a", &revision),
        Err(CircuitError::Busy)
    ));
    let (_next, current) = agent_host(&shared, "one");
    assert!(lease.disconnected.is_cancelled());
    let successor = shared.reserve_agent("one", "a", &current["a"]).unwrap();
    drop(lease);
    assert!(successor.begin_release());
}

#[tokio::test]
async fn clean_capture_needs_a_current_booted_disposable_agent_grant() {
    let (_folder, shared) = agent_hub();
    let (mut receiver, _) = agent_host(&shared, "mac");
    let (connection, mut devices) = {
        let mut hosts = lock(&shared.hosts);
        let worker = hosts.get_mut("mac").unwrap();
        worker.single_use = true;
        (worker.connection, worker.devices[..1].to_vec())
    };
    shared.set_devices("mac", connection, devices.clone());
    let revision = lock(&shared.hosts)["mac"].agent_revisions["a"].clone();
    let lease = shared.reserve_agent("mac", "a", &revision).unwrap();
    assert!(!lease.disposable_qa());
    let mut open = Box::pin(lease.open());
    tokio::select! {
        _ = &mut open => panic!("waiting for circuit"),
        message = receiver.recv() => assert!(matches!(message, Some(HubMessage::OpenAgentCircuit { .. }))),
    }
    assert!(!lease.disposable_qa());
    devices[0].session = Some(tether_hub_link::protocol::SessionSummary {
        id: Some("original".into()),
        installation: None,
        installation_event: None,
        holder: HOLDER_AGENT.into(),
        state: "held".into(),
        member: None,
        since: now(),
        until: None,
    });
    for (power, expected) in [("shutdown", false), ("booted", true)] {
        devices[0].state = power.into();
        shared.set_devices("mac", connection, devices.clone());
        assert_eq!(lease.disposable_qa(), expected);
    }
    lock(&shared.hosts).get_mut("mac").unwrap().single_use = false;
    assert!(!lease.disposable_qa());
    lock(&shared.hosts).get_mut("mac").unwrap().single_use = true;
    devices[0].session.as_mut().unwrap().id = Some("replacement".into());
    shared.set_devices("mac", connection, devices);
    assert!(!lease.disposable_qa());
}

#[tokio::test]
async fn dispatched_agent_stops_when_the_mac_reports_another_owner() {
    for (observed, successor) in [
        (false, Some("member")),
        (true, Some("member")),
        (true, Some("local")),
        (true, Some("agent")),
        (true, None),
    ] {
        let (_folder, shared) = agent_hub();
        let (mut receiver, revisions) = agent_host(&shared, "one");
        let lease = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
        let mut open = Box::pin(lease.open());
        tokio::select! {
            _ = &mut open => panic!("waiting for circuit"),
            message = receiver.recv() => assert!(matches!(message, Some(HubMessage::OpenAgentCircuit { .. }))),
        }
        let mut rows = lock(&shared.hosts)["one"].devices.clone();
        let session = |holder: &str, id: &str| tether_hub_link::protocol::SessionSummary {
            installation: None,
            installation_event: None,
            id: Some(id.into()),
            holder: holder.into(),
            state: "held".into(),
            member: None,
            since: now(),
            until: None,
        };
        assert!(matches!(
            lease.open().await,
            Err(CircuitError::NotConnected)
        ));
        assert!(receiver.try_recv().is_err());
        if observed {
            rows[0].session = Some(session("agent", "first"));
            shared.set_devices("one", lease.connection, rows.clone());
            shared.set_devices("one", lease.connection, rows.clone());
            assert!(!lease.disconnected.is_cancelled());
        }
        rows[0].session = successor.map(|holder| session(holder, "second"));
        shared.set_devices("one", lease.connection, rows);
        assert!(lease.disconnected.is_cancelled(), "{successor:?}");
        assert!(!lease.begin_release());
    }
}

/// Before a Mac deletes an idle device it reports it as unavailable, and only the hub knows whether
/// somebody in the fleet holds it or waits for it.
#[tokio::test]
async fn a_mac_is_told_which_closed_devices_nobody_wants() {
    let (_folder, shared) = agent_hub();
    let (_receiver, revisions) = agent_host(&shared, "mac");
    let connection = lock(&shared.hosts)["mac"].connection;
    let rows = lock(&shared.hosts)["mac"].devices.clone();
    let unwanted = |rows: Vec<DeviceSummary>| {
        shared.set_devices("mac", connection, rows);
        match shared.unwanted_devices("mac", connection) {
            Some(HubMessage::UnwantedDevices { devices }) => Some(devices),
            None => None,
            other => panic!("{other:?}"),
        }
    };
    let names = |ids: &[&str]| Some(ids.iter().map(|id| id.to_string()).collect::<Vec<_>>());
    let closed = |rows: &[DeviceSummary]| {
        let mut rows = rows.to_vec();
        for row in &mut rows {
            row.state = "unavailable".into();
        }
        rows
    };
    // A Mac that did not ask, one from before this for example, is told nothing.
    assert_eq!(unwanted(closed(&rows)), None);
    lock(&shared.hosts).get_mut("mac").unwrap().asks_unwanted = true;
    // What can be taken needs no answer, and a real device is never named.
    assert_eq!(unwanted(rows.clone()), None);
    assert_eq!(unwanted(closed(&rows)), names(&["a", "b"]));
    assert!(shared.unwanted_devices("mac", connection + 1).is_none());

    // Held by an agent, then waited for by another one.
    unwanted(rows.clone());
    let held = shared.reserve_agent("mac", "a", &revisions["a"]).unwrap();
    assert_eq!(unwanted(closed(&rows)), names(&["b"]));
    unwanted(rows.clone());
    let wait = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut queued = Box::pin(shared.wait_agent("mac", "a", &revisions["a"], "p", wait));
    tokio::select! {
        biased;
        _ = &mut queued => panic!("granted while held"),
        _ = std::future::ready(()) => {}
    }
    drop(held);
    assert_eq!(unwanted(closed(&rows)), names(&["b"]));
    drop(queued);

    // An inventory with one id twice names neither.
    let mut twice = closed(&rows);
    twice.push(twice[1].clone());
    assert_eq!(unwanted(twice), names(&["a"]));
}

#[tokio::test]
async fn member_confirmation_requires_current_mac_unique_device_and_live_roster() {
    use tether_hub_link::protocol::{
        ConfirmedSession, SESSION_HELD, SESSION_WAITING, SessionSummary,
    };
    let (_folder, shared) = agent_hub();
    let (mut receiver, revisions) = agent_host(&shared, "mac");
    {
        let mut registry = lock(&shared.registry);
        registry.fleet.hosts.push(HostRecord {
            device_tags: Default::default(),
            drain_agents: false,
            id: "mac".into(),
            name: "mac".into(),
            token_hash: "mac".into(),
            created_at: now(),
        });
        registry.fleet.invites.push(crate::store::InviteRecord {
            id: "qa".into(),
            name: "QA".into(),
            secret_hash: "key".into(),
            created_at: now(),
        });
    }
    let member = secrets::member_id("key");
    let connection = lock(&shared.hosts)["mac"].connection;
    let mut rows = lock(&shared.hosts)["mac"].devices.clone();
    let lease = shared.reserve_agent("mac", "a", &revisions["a"]).unwrap();
    rows[0].session = Some(SessionSummary {
        id: Some("owner".into()),
        installation: None,
        installation_event: None,
        state: SESSION_HELD.into(),
        holder: HOLDER_MEMBER.into(),
        member: Some(MemberRef {
            id: member.clone(),
            name: "QA".into(),
        }),
        since: now(),
        until: None,
    });
    let check = |devices| {
        shared.set_devices("mac", connection, devices);
        let Some(HubMessage::ConfirmedSessions { sessions }) =
            shared.confirmed_sessions("mac", connection)
        else {
            panic!("missing snapshot")
        };
        sessions
    };
    assert_eq!(
        check(rows.clone()),
        vec![ConfirmedSession {
            device: "a".into(),
            session: "owner".into(),
            member
        }]
    );
    assert!(matches!(lease.open().await, Err(CircuitError::Busy)));
    assert!(receiver.try_recv().is_err());
    drop(lease);
    assert!(matches!(
        shared.reserve_agent("mac", "a", &revisions["a"]),
        Err(CircuitError::Busy)
    ));
    assert!(shared.reserve_agent("mac", "b", &revisions["b"]).is_ok());
    let mut duplicate = rows.clone();
    duplicate.push(rows[0].clone());
    assert!(check(duplicate).is_empty());
    let mut mixed = rows.clone();
    let mut alias = mixed[0].clone();
    alias.id = alias.id.to_uppercase();
    alias.kind = "physical".into();
    alias.session = None;
    mixed.push(alias);
    assert!(check(mixed).is_empty());
    let mut waiting = rows.clone();
    waiting[0].session.as_mut().unwrap().state = SESSION_WAITING.into();
    assert!(check(waiting).is_empty());
    lock(&shared.registry).fleet.invites.clear();
    assert!(check(rows).is_empty());
    let records = std::mem::take(&mut lock(&shared.registry).fleet.hosts);
    assert!(shared.confirmed_sessions("mac", connection).is_none());
    lock(&shared.registry).fleet.hosts = records;
    assert!(shared.confirmed_sessions("mac", connection).is_some());
    agent_host(&shared, "mac");
    assert!(shared.confirmed_sessions("mac", connection).is_none());
}

#[tokio::test]
async fn dispatch_checks_deadline_and_captures_the_last_power_state() {
    for (before, after) in [("booted", "shutdown"), ("shutdown", "booted")] {
        let (_folder, shared) = agent_hub();
        let (mut receiver, revisions) = agent_host(&shared, "mac");
        let (connection, mut rows) = {
            let hosts = lock(&shared.hosts);
            (hosts["mac"].connection, hosts["mac"].devices.clone())
        };
        rows[0].state = before.into();
        shared.set_devices("mac", connection, rows.clone());
        let lease = shared.reserve_agent("mac", "a", &revisions["a"]).unwrap();
        assert!(matches!(
            lease.dispatch(Some(tokio::time::Instant::now())),
            Err(CircuitError::QueueExpired)
        ));
        assert!(receiver.try_recv().is_err());
        assert!(lock(&shared.circuits).is_empty());
        drop(lease);

        let lease = shared.reserve_agent("mac", "a", &revisions["a"]).unwrap();
        rows[0].state = after.into();
        shared.set_devices("mac", connection, rows.clone());
        let wait = lease.dispatch(None).unwrap();
        rows[0].state = before.into();
        shared.set_devices("mac", connection, rows);
        assert_eq!(wait.cold, after == "shutdown");
        assert!(matches!(
            receiver.try_recv(),
            Ok(HubMessage::OpenAgentCircuit { .. })
        ));
        drop(wait);
        assert!(lock(&shared.circuits).is_empty());
        assert_eq!(lock(&shared.hosts)["mac"].pending_circuits, 0);
    }
}

#[tokio::test]
async fn replaced_device_drops_stale_tickets_before_their_tasks_resume() {
    let (_folder, shared) = agent_hub();
    let (mut receiver, revisions) = agent_host(&shared, "one");
    let first = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
    let sibling = shared.reserve_agent("one", "b", &revisions["b"]).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let enqueue = |device| shared.wait_agent("one", device, &revisions[device], "qa", deadline);
    let mut stale = Box::pin(enqueue("a"));
    let mut valid = Box::pin(enqueue("b"));
    for ticket in [&mut stale, &mut valid] {
        tokio::select! {
            biased;
            _ = ticket => panic!("granted while held"),
            _ = std::future::ready(()) => {}
        }
    }
    let (connection, mut rows) = {
        let hosts = lock(&shared.hosts);
        (hosts["one"].connection, hosts["one"].devices.clone())
    };
    rows[0].model = Some("new model".into());
    rows[1].state = "shutdown".into();
    shared.set_devices("one", connection, rows);
    let new = lock(&shared.hosts)["one"].agent_revisions["a"].clone();
    assert_ne!(new, revisions["a"]);
    assert!(first.disconnected.is_cancelled());
    assert!(matches!(
        shared.reserve_agent("one", "a", &new),
        Err(CircuitError::Busy)
    ));
    drop(first);
    drop(sibling);
    // Neither waiter has been polled since the inventory change.
    let next = shared.reserve_agent("one", "a", &new).unwrap();
    assert!(matches!(
        shared.reserve_agent("one", "b", &revisions["b"]),
        Err(CircuitError::Busy)
    ));
    assert!(matches!(stale.await, Err(CircuitError::NotConnected)));
    assert!(valid.await.is_ok());
    assert!(matches!(
        shared.reserve_agent("one", "a", &new),
        Err(CircuitError::Busy)
    ));
    drop(next);
    assert!(receiver.try_recv().is_err());
}

#[tokio::test]
async fn expired_waiters_free_account_budget_and_do_not_absorb_release() {
    let (_folder, shared) = agent_hub();
    let (_receiver, revisions) = agent_host(&shared, "one");
    let revision = &revisions["a"];
    let held = shared.reserve_agent("one", "a", revision).unwrap();
    let early = tokio::time::Instant::now() + Duration::from_millis(100);
    let later = early + Duration::from_secs(5);
    let enqueue = |deadline| Box::pin(shared.wait_agent("one", "a", revision, "qa", deadline));
    let mut tickets = [
        enqueue(early),
        enqueue(later),
        enqueue(later),
        enqueue(later),
    ];
    for ticket in &mut tickets {
        tokio::select! {
            biased;
            _ = ticket => panic!("unexpected ticket result"),
            _ = std::future::ready(()) => {}
        }
    }
    assert!(matches!(enqueue(later).await, Err(CircuitError::Busy)));
    tokio::time::sleep_until(early).await;
    let mut replacement = enqueue(later);
    tokio::select! {
        biased;
        _ = &mut replacement => panic!("expired ticket counted against account"),
        _ = std::future::ready(()) => {}
    }
    drop(held);
    let [stale, first, second, third] = tickets;
    for mut next in [first, second, third, replacement] {
        tokio::select! {
            biased;
            result = &mut next => drop(result.unwrap()),
            _ = std::future::ready(()) => panic!("expired ticket blocked a valid waiter"),
        }
    }
    assert!(matches!(stale.await, Err(CircuitError::QueueExpired)));
}

#[tokio::test]
async fn release_before_head_expiry_does_not_require_polling_the_stalled_owner() {
    let (_folder, shared) = agent_hub();
    let (_receiver, revisions) = agent_host(&shared, "one");
    let revision = &revisions["a"];
    let held = shared.reserve_agent("one", "a", revision).unwrap();
    let early = tokio::time::Instant::now() + Duration::from_millis(100);
    let enqueue = |deadline| Box::pin(shared.wait_agent("one", "a", revision, "qa", deadline));
    let mut stalled = enqueue(early);
    let mut next = enqueue(early + Duration::from_secs(5));
    for ticket in [&mut stalled, &mut next] {
        tokio::select! {
            biased;
            _ = ticket => panic!("unexpected grant during contention"),
            _ = std::future::ready(()) => {}
        }
    }
    drop(held);
    // The owner of the oldest ticket received its wakeup but its task is
    // stalled. The next ticket must respect FIFO, then advance on its own.
    tokio::select! {
        biased;
        _ = &mut next => panic!("bypassed the first ticket"),
        _ = std::future::ready(()) => {}
    }
    let lease = tokio::time::timeout_at(early + Duration::from_secs(1), next)
        .await
        .expect("unused device stranded behind expired queue head")
        .unwrap();
    assert!(tokio::time::Instant::now() >= early);
    assert!(matches!(stalled.await, Err(CircuitError::QueueExpired)));
    assert!(matches!(
        shared.reserve_agent("one", "a", revision),
        Err(CircuitError::Busy)
    ));
    drop(lease);
    assert!(shared.reserve_agent("one", "a", revision).is_ok());
}

#[tokio::test]
async fn adding_supply_preserves_fifo_and_clears_losing_tickets_before_dispatch() {
    use futures_util::FutureExt;
    let (_folder, shared) = agent_hub();
    let (mut first, one) = agent_host(&shared, "one");
    let (mut second, two) = agent_host(&shared, "two");
    for free_first in [true, false] {
        let mut left = Some(shared.reserve_agent("one", "a", &one["a"]).unwrap());
        let mut right = Some(shared.reserve_agent("two", "a", &two["a"]).unwrap());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let mut earlier = shared.wait_any(
            [("one", "a", one["a"].as_str())].into_iter(),
            "earlier",
            deadline,
        );
        assert!((&mut earlier).now_or_never().is_none());
        let mut later = Box::pin(shared.wait_agent("one", "a", &one["a"], "later", deadline));
        assert!((&mut later).now_or_never().is_none());
        earlier.append(("two", "a", &two["a"]));
        assert!((&mut earlier).now_or_never().is_none());
        if free_first {
            drop(left.take());
        } else {
            drop(right.take());
        }
        assert!((&mut later).now_or_never().is_none());
        let (index, lease) = (&mut earlier).await.unwrap();
        assert_eq!(index, usize::from(!free_first));
        assert!(!lock(&shared.hosts)["two"].queue.pending("a"));
        drop(lease);
        drop(left);
        drop(right);
        drop(later.await.unwrap());
        assert!(!lock(&shared.hosts)["one"].queue.pending("a"));
        assert!(first.try_recv().is_err() && second.try_recv().is_err());
    }
}

#[tokio::test]
async fn added_supply_keeps_indices_cancellation_and_the_original_deadline() {
    use futures_util::FutureExt;
    let (_folder, shared) = agent_hub();
    let (mut first, one) = agent_host(&shared, "one");
    let (mut second, two) = agent_host(&shared, "two");
    let left = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let choices = [("missing", "a", "stale"), ("one", "a", one["a"].as_str())];
    let extra = ("two", "a", two["a"].as_str());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    {
        let right = shared.reserve_agent("two", "a", &two["a"]).unwrap();
        let mut group = shared.wait_any(choices.into_iter(), "qa", deadline);
        assert!((&mut group).now_or_never().is_none());
        group.append(extra);
        assert!((&mut group).now_or_never().is_none());
        assert!(lock(&shared.hosts)["two"].queue.pending("a"));
        drop(group);
        assert!(!lock(&shared.hosts)["one"].queue.pending("a"));
        assert!(!lock(&shared.hosts)["two"].queue.pending("a"));
        drop(right);
    }
    let mut group = shared.wait_any(choices.into_iter(), "qa", deadline);
    assert!((&mut group).now_or_never().is_none());
    group.append(extra);
    let (index, lease) = group.await.unwrap();
    assert_eq!(index, 2);
    drop(lease);

    let brief = tokio::time::Instant::now() + Duration::from_millis(50);
    let mut group = shared.wait_any(choices.into_iter(), "qa", brief);
    assert!((&mut group).now_or_never().is_none());
    tokio::time::sleep_until(brief).await;
    group.append(extra);
    assert!(matches!(group.await, Err(CircuitError::QueueExpired)));
    assert!(shared.reserve_agent("two", "a", &two["a"]).is_ok());
    drop(left);
    assert!(first.try_recv().is_err() && second.try_recv().is_err());
}

#[tokio::test]
async fn idle_probes_never_queue_or_pass_a_waiter_and_preserve_selection_order() {
    use futures_util::FutureExt;
    let (_folder, shared) = agent_hub();
    let (mut first, one) = agent_host(&shared, "one");
    let (mut second, two) = agent_host(&shared, "two");
    let (mut third, three) = agent_host(&shared, "three");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let choices = [("one", "a", one["a"].as_str())];
    let left = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let right = shared.reserve_agent("two", "a", &two["a"]).unwrap();
    let mut group = shared.wait_any(choices.into_iter(), "auto", deadline);
    assert!((&mut group).now_or_never().is_none());
    group.probe_idle(("two", "a", &two["a"]));
    assert!((&mut group).now_or_never().is_none());
    assert!(!lock(&shared.hosts)["two"].queue.pending("a"));
    let mut earlier = Box::pin(shared.wait_agent("two", "a", &two["a"], "qa", deadline));
    assert!((&mut earlier).now_or_never().is_none());
    drop(right);
    group.probe_idle(("two", "a", &two["a"]));
    assert!((&mut group).now_or_never().is_none());
    let granted = earlier.await.unwrap();
    group.probe_idle(("three", "a", "stale"));
    assert!((&mut group).now_or_never().is_none());
    group.probe_idle(("three", "a", &three["a"]));
    let (index, lease) = group.await.unwrap();
    assert_eq!(index, 4);
    assert!(!lock(&shared.hosts)["one"].queue.pending("a"));
    drop(lease);
    drop(granted);

    // Release of an original target during discovery takes priority.
    let mut group = shared.wait_any(choices.into_iter(), "auto", deadline);
    assert!((&mut group).now_or_never().is_none());
    drop(left);
    group.probe_idle(("three", "a", &three["a"]));
    let (index, lease) = group.await.unwrap();
    assert_eq!(index, 0);
    drop(lease);
    let mut expired = shared.wait_any(std::iter::empty(), "auto", tokio::time::Instant::now());
    expired.probe_idle(("three", "a", &three["a"]));
    assert!(matches!(expired.await, Err(CircuitError::QueueExpired)));
    assert!(shared.reserve_agent("three", "a", &three["a"]).is_ok());
    assert!(first.try_recv().is_err() && second.try_recv().is_err() && third.try_recv().is_err());
}

#[tokio::test]
async fn rotating_supply_under_continuous_group_load_preserves_fifo_and_reclaims_all_slots() {
    use futures_util::FutureExt;
    let (_folder, shared) = agent_hub();
    let hosts = ["one", "two", "three", "four"];
    let mut live = hosts.map(|id| agent_host(&shared, id));
    let revisions = live.each_ref().map(|(_, rows)| rows["a"].clone());
    let choices = || {
        hosts
            .iter()
            .zip(&revisions)
            .map(|(&id, rev)| (id, "a", rev.as_str()))
    };
    let mut held: Vec<_> = choices()
        .map(|(host, device, revision)| Some(shared.reserve_agent(host, device, revision).unwrap()))
        .collect();
    let owners = ["a", "b", "c", "d", "e", "f", "g", "h"];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let enqueue = |owner: usize| {
        let mut group = shared.wait_any(choices(), owners[owner], deadline);
        assert!((&mut group).now_or_never().is_none());
        group
    };
    // 32 groups occupy all 128 queue positions. New requests always join
    // before the next release, even when a whole group is cancelled.
    let mut pending: Vec<_> = (0..32).map(|i| (i / 4, 0, enqueue(i / 4))).collect();
    let mut wins = [0; 8];
    let mut last_grant = [0; 8];
    let mut longest_wait = 0;
    for turn in 1..=1024 {
        if turn % 7 == 0 {
            let (owner, _, cancelled) = pending.remove(turn % pending.len());
            drop(cancelled);
            pending.push((owner, turn, enqueue(owner)));
        }
        let supply = turn % hosts.len();
        drop(held[supply].take());
        // Poll newest first. No caller should win by polling faster.
        let (index, (chosen, lease)) = pending
            .iter_mut()
            .enumerate()
            .rev()
            .find_map(|(index, (_, _, group))| {
                group.now_or_never().map(|result| (index, result.unwrap()))
            })
            .expect("a release must make exactly one group runnable");
        assert_eq!(chosen, supply);
        let (owner, joined, group) = pending.remove(index);
        longest_wait = longest_wait.max(turn - joined);
        drop(group);
        assert!(pending[..index].iter().all(|(other, _, _)| *other != owner));
        wins[owner] += 1;
        last_grant[owner] = turn;
        assert!(last_grant.iter().all(|last| turn - last < 4 * 4 * 8));
        held[supply] = Some(lease);
        pending.push((owner, turn, enqueue(owner)));
        // Four devices rotate, with at most four tickets per account
        // and eight principals competing for any individual device.
        assert!(
            pending
                .iter()
                .all(|(_, joined, _)| turn - joined < 4 * 4 * 8)
        );
        assert!(matches!(
            shared
                .wait_any(choices(), "overflow", deadline)
                .now_or_never(),
            Some(Err(CircuitError::Busy))
        ));
    }
    eprintln!("grants per account: {wins:?}, longest wait: {longest_wait} releases");
    assert!(wins.iter().all(|&count| count > 0));
    drop(pending);
    drop(held);
    for (id, device, revision) in choices() {
        assert!(!lock(&shared.hosts)[id].queue.pending(device));
        assert!(shared.reserve_agent(id, device, revision).is_ok());
    }
    assert!(live.iter_mut().all(|(rx, _)| rx.try_recv().is_err()));
}

#[tokio::test(start_paused = true)]
async fn slow_claim_uses_reselected_host_limit_and_never_replays() {
    use tokio::time::{Instant, advance};
    let (_folder, shared) = agent_hub();
    let (mut first, one) = agent_host(&shared, "one");
    let (mut second, two) = agent_host(&shared, "two");
    let (mut third, three) = agent_host(&shared, "three");
    let choices = [
        ("one", "a", one["a"].as_str()),
        ("two", "a", two["a"].as_str()),
        ("three", "a", three["a"].as_str()),
    ];
    let lease = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    shared.set_devices("one", lease.connection, vec![]);
    let deadline = Instant::now() + Duration::from_secs(6);
    advance(Duration::from_secs(5)).await;
    let asked = std::sync::Mutex::new(Vec::new());
    let mut open = Box::pin(lease.open_selected(
        0,
        choices.into_iter(),
        true,
        Some(deadline),
        |i| {
            Ok(DirectGrant {
                limit: Some(Duration::from_secs([1, 3, 9][i])),
                filter: None,
            })
        },
        |i, lease| {
            assert_eq!(
                lease.expires_at,
                Some(Instant::now() + Duration::from_secs(3))
            );
            asked.lock().unwrap().push(i);
        },
    ));
    let message = tokio::select! {
        _ = &mut open => panic!("expected fallback before dispatch"),
        message = second.recv() => message.unwrap(),
    };
    // Not the first Mac, which was never asked.
    assert_eq!(*asked.lock().unwrap(), [1]);
    let HubMessage::OpenAgentCircuit { circuit, .. } = message else {
        panic!()
    };
    assert_eq!(
        lock(&shared.circuits)[&circuit].claim_by,
        Instant::now() + Duration::from_secs(3)
    );
    advance(Duration::from_secs(2)).await;
    shared.sweep();
    assert!(lock(&shared.circuits).contains_key(&circuit));
    advance(Duration::from_secs(1)).await;
    // The Mac can race the unpolled timeout task at the exact deadline.
    assert!(matches!(
        shared.claim_circuit(&circuit, "two"),
        Err(CircuitError::Unknown)
    ));
    assert!(matches!(open.await, Err(CircuitError::TimedOut)));
    assert!(first.try_recv().is_err() && second.try_recv().is_err() && third.try_recv().is_err());
    assert!(lock(&shared.circuits).is_empty());
    for host in lock(&shared.hosts).values() {
        assert!(host.agent_leases.is_empty());
        assert_eq!(host.pending_circuits, 0);
    }
}

#[tokio::test(start_paused = true)]
async fn circuit_delivery_cannot_extend_the_original_handshake_window() {
    let (_folder, shared) = agent_hub();
    let (_receiver, revisions) = agent_host(&shared, "one");
    let lease = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
    let wait = lease.dispatch(None).unwrap();
    let sender = shared.claim_circuit(&wait.circuit, "one").unwrap();
    tokio::time::advance(CIRCUIT_CLAIM_TIMEOUT).await;
    drop(sender);
    assert!(matches!(wait.receive().await, Err(CircuitError::TimedOut)));
    assert_eq!(lock(&shared.hosts)["one"].pending_circuits, 0);
}

#[tokio::test(start_paused = true)]
async fn silent_host_cannot_keep_an_inspection_open_past_its_cap() {
    use tokio::time::Instant;
    let (_folder, shared) = agent_hub();
    let (_receiver, revisions) = agent_host(&shared, "one");
    let mut lease = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
    let expiry = Instant::now() + Duration::from_secs(1);
    lease.expires_at = Some(expiry);
    assert!(!lease.expired());
    assert!(matches!(lease.open().await, Err(CircuitError::TimedOut)));
    assert!(lease.expired());
    assert!(Instant::now() < expiry + Duration::from_millis(10));
    assert!(lock(&shared.circuits).is_empty());
    assert_eq!(lock(&shared.hosts)["one"].pending_circuits, 0);
}

#[tokio::test(start_paused = true)]
async fn saturated_alternative_recovers_after_cancellation_without_passing_older_tickets() {
    use futures_util::FutureExt;
    let (_folder, shared) = agent_hub();
    let (_one, a) = agent_host(&shared, "one");
    let (_two, b) = agent_host(&shared, "two");
    let held = shared.reserve_agent("one", "a", &a["a"]).unwrap();
    let _blocked = shared.reserve_agent("two", "b", &b["b"]).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut earlier = (0..4)
        .map(|_| {
            let mut ticket = Box::pin(shared.wait_agent("one", "a", &a["a"], "team", deadline));
            assert!(ticket.as_mut().now_or_never().is_none());
            ticket
        })
        .collect::<Vec<_>>();
    let mut group = shared.wait_any(
        [("one", "a", a["a"].as_str()), ("two", "b", b["b"].as_str())].into_iter(),
        "team",
        deadline,
    );
    assert!((&mut group).now_or_never().is_none());
    earlier.truncate(1);
    drop(held);
    tokio::time::advance(Duration::from_secs(2)).await;
    assert!(
        (&mut group).now_or_never().is_none(),
        "cannot skip the oldest waiter"
    );
    drop(earlier);
    let (selected, lease) = tokio::time::timeout(Duration::from_secs(2), &mut group)
        .await
        .expect("idle candidate was forgotten")
        .unwrap();
    assert_eq!(selected, 0);
    assert!(!lock(&shared.hosts)["two"].queue.pending("b"));
    drop(lease);
    assert!(shared.reserve_agent("one", "a", &a["a"]).is_ok());
}

#[tokio::test(start_paused = true)]
async fn saturated_alternative_obeys_budget_connection_and_group_cancellation() {
    use futures_util::FutureExt;
    let (_folder, shared) = agent_hub();
    let (mut first, a) = agent_host(&shared, "one");
    let (mut second, b) = agent_host(&shared, "two");
    let held = shared.reserve_agent("one", "a", &a["a"]).unwrap();
    let blocked = shared.reserve_agent("two", "b", &b["b"]).unwrap();
    let choices = [("one", "a", a["a"].as_str()), ("two", "b", b["b"].as_str())];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut earlier = (0..4)
        .map(|_| {
            let mut ticket = Box::pin(shared.wait_agent("one", "a", &a["a"], "team", deadline));
            assert!(ticket.as_mut().now_or_never().is_none());
            ticket
        })
        .collect::<Vec<_>>();
    // A full pin cannot turn itself into an uncounted wait.
    assert!(matches!(
        shared
            .wait_any(choices[..1].iter().copied(), "team", deadline)
            .now_or_never(),
        Some(Err(CircuitError::Busy))
    ));
    let brief = tokio::time::Instant::now() + Duration::from_millis(500);
    let mut expired = shared.wait_any(choices.into_iter(), "team", brief);
    assert!((&mut expired).now_or_never().is_none());
    tokio::time::advance(Duration::from_secs(2)).await;
    assert!(matches!(expired.await, Err(CircuitError::QueueExpired)));
    assert!(!lock(&shared.hosts)["two"].queue.pending("b"));

    let mut cancelled = shared.wait_any(choices.into_iter(), "team", deadline);
    assert!((&mut cancelled).now_or_never().is_none());
    earlier.clear();
    tokio::time::advance(Duration::from_secs(2)).await;
    assert!((&mut cancelled).now_or_never().is_none());
    assert!(lock(&shared.hosts)["one"].queue.pending("a"));
    drop(cancelled);
    assert!(!lock(&shared.hosts)["one"].queue.pending("a"));
    assert!(!lock(&shared.hosts)["two"].queue.pending("b"));

    // Refill and replace the saturated Mac before its retry. Only the
    // original, still-connected sibling can win, at its original index.
    for _ in 0..4 {
        let mut ticket = Box::pin(shared.wait_agent("one", "a", &a["a"], "team", deadline));
        assert!(ticket.as_mut().now_or_never().is_none());
        earlier.push(ticket);
    }
    let mut group = shared.wait_any(choices.into_iter(), "team", deadline);
    assert!((&mut group).now_or_never().is_none());
    let (mut replacement, revision) = agent_host(&shared, "one");
    drop(held);
    tokio::time::advance(Duration::from_secs(2)).await;
    assert!((&mut group).now_or_never().is_none());
    assert!(shared.reserve_agent("one", "a", &revision["a"]).is_ok());
    drop(blocked);
    assert_eq!(group.await.unwrap().0, 1);
    assert!(
        first.try_recv().is_err() && second.try_recv().is_err() && replacement.try_recv().is_err()
    );
}

#[tokio::test]
async fn inventory_collision_cannot_mint_two_leases_for_the_same_local_id() {
    let (_folder, shared) = agent_hub();
    let (mut receiver, revisions) = agent_host(&shared, "one");
    let (_other, second) = agent_host(&shared, "two");
    let held = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
    let connection = held.connection;
    let devices = lock(&shared.hosts)["one"].devices.clone();
    let mut conflict = devices.clone();
    let mut alias = devices[0].clone();
    alias.id = "A".into();
    conflict.push(alias);
    shared.set_devices("one", connection, conflict);
    let offered = lock(&shared.hosts)["one"].agent_revisions.clone();
    if let Some(revision) = offered.get("A") {
        assert!(
            shared.reserve_agent("one", "A", revision).is_err(),
            "the hub offered a second lease while the first was still live"
        );
    }
    assert!(held.disconnected.is_cancelled());
    assert!(held.open().await.is_err());
    assert!(receiver.try_recv().is_err());
    assert_eq!(offered.len(), 1);
    assert_eq!(offered["b"], revisions["b"]);
    assert!(shared.reserve_agent("one", "b", &revisions["b"]).is_ok());
    assert!(shared.reserve_agent("two", "a", &second["a"]).is_ok());
    drop(held);
    shared.set_devices("one", connection, devices);
    assert!(shared.reserve_agent("one", "a", &revisions["a"]).is_err());
    let fresh = lock(&shared.hosts)["one"].agent_revisions["a"].clone();
    assert_ne!(fresh, revisions["a"]);
    assert!(shared.reserve_agent("one", "a", &fresh).is_ok());
}

#[tokio::test]
async fn inventory_collision_stops_an_open_without_retargeting_or_replaying() {
    for kind in ["simulator", "physical"] {
        let (_folder, shared) = agent_hub();
        let (mut receiver, revisions) = agent_host(&shared, "one");
        let held = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
        let mut open = Box::pin(held.open());
        tokio::select! {
            _ = &mut open => panic!("waiting for circuit"),
            message = receiver.recv() => assert!(matches!(message, Some(HubMessage::OpenAgentCircuit { .. }))),
        }
        let mut inventory = lock(&shared.hosts)["one"].devices.clone();
        let mut alias = inventory[0].clone();
        alias.kind = kind.into();
        alias.id = "A".into();
        inventory.push(alias);
        shared.set_devices("one", held.connection, inventory);
        assert!(held.disconnected.is_cancelled());
        assert!(!held.begin_release());
        assert!(receiver.try_recv().is_err());
    }
}

#[tokio::test]
async fn contradictory_virtual_platform_revokes_the_lease_and_cannot_be_reselected() {
    let (_folder, shared) = agent_hub();
    let (mut receiver, revisions) = agent_host(&shared, "one");
    let lease = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
    let connection = lease.connection;
    let devices = lock(&shared.hosts)["one"].devices.clone();
    for (kind, platform) in [
        ("simulator", "Android"),
        ("emulator", "iOS"),
        ("emulator", "unknown"),
    ] {
        let mut changed = devices.clone();
        changed[0].kind = kind.into();
        changed[0].platform = platform.into();
        shared.set_devices("one", connection, changed);
        assert!(lease.disconnected.is_cancelled());
        let hosts = lock(&shared.hosts);
        assert!(!hosts["one"].agent_revisions.contains_key("a"));
        assert_eq!(hosts["one"].agent_revisions["b"], revisions["b"]);
    }
    drop(lease);
    shared.set_devices("one", connection, devices);
    assert!(matches!(
        shared.reserve_agent("one", "a", &revisions["a"]),
        Err(CircuitError::NotConnected)
    ));
    assert!(receiver.try_recv().is_err());
}

#[tokio::test(start_paused = true)]
async fn pending_circuit_rejects_changed_device_or_new_owner_before_the_waiter_resumes() {
    use futures_util::FutureExt;
    for replaced in [true, false] {
        let (_folder, shared) = agent_hub();
        let (mut first, one) = agent_host(&shared, "one");
        let (mut second, two) = agent_host(&shared, "two");
        let choices = [
            ("one", "a", one["a"].as_str()),
            ("two", "a", two["a"].as_str()),
        ];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let (index, lease) = shared
            .wait_any(choices.into_iter(), "qa", deadline)
            .await
            .unwrap();
        let connection = lease.connection;
        let mut open = Box::pin(lease.open_selected(
            index,
            choices.into_iter(),
            true,
            Some(deadline),
            |_| Ok(DirectGrant::default()),
            |_, _| {},
        ));
        assert!(open.as_mut().now_or_never().is_none());
        let message = first.try_recv().unwrap();
        let HubMessage::OpenAgentCircuit { circuit, .. } = &message else {
            panic!("missing agent circuit");
        };
        assert!(shared.control_current("one", connection, &message));
        let mut rows = lock(&shared.hosts)["one"].devices.clone();
        if replaced {
            rows[0].model = Some("replacement".into());
        } else {
            rows[0].session = Some(tether_hub_link::protocol::SessionSummary {
                id: Some("new".into()),
                holder: HOLDER_MEMBER.into(),
                state: "held".into(),
                member: None,
                since: now(),
                until: None,
                installation: None,
                installation_event: None,
            });
        }
        shared.set_devices("one", connection, rows.clone());
        // Neither the writer nor a Mac that already saw the open should
        // depend on the suspended request polling its cancellation.
        let current = shared.control_current("one", connection, &message);
        let claim = shared.claim_circuit(circuit, "one");
        assert_eq!((current, claim.err()), (false, Some(CircuitError::Unknown)));
        assert!(matches!(open.await, Err(CircuitError::NotConnected)));
        assert!(first.try_recv().is_err() && second.try_recv().is_err());
        assert_eq!(lock(&shared.hosts)["one"].pending_circuits, 0);

        rows[0].session = None;
        shared.set_devices("one", connection, rows);
        let revision = lock(&shared.hosts)["one"].agent_revisions["a"].clone();
        let next = shared.reserve_agent("one", "a", &revision).unwrap();
        let fresh = next.dispatch(None).unwrap();
        assert!(!shared.control_current("one", connection, &message));
        assert!(shared.control_current("one", connection, &first.try_recv().unwrap()));
        assert!(shared.claim_circuit(&fresh.circuit, "one").is_ok());
    }
}

#[tokio::test(start_paused = true)]
async fn booking_circuit_claim_must_beat_the_initial_lease_even_when_renewable() {
    use tokio::time::{Instant, advance};

    for timely in [true, false] {
        let (_folder, shared) = agent_hub();
        let (mut receiver, revisions) = agent_host(&shared, "one");
        let mut lease = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
        let start = Instant::now();
        lease.expires_at = Some(start + Duration::from_secs(30));
        let (renew, initial) = tokio::sync::watch::channel(start + Duration::from_secs(1));
        lease.booking_deadline = Some(initial);
        let wait = lease.dispatch(None).unwrap();
        let open = receiver.try_recv().unwrap();
        let current = || shared.control_current("one", lease.connection, &open);
        advance(Duration::from_millis(999)).await;
        assert!(current());
        if timely {
            assert!(shared.claim_circuit(&wait.circuit, "one").is_ok());
            assert!(!current());
            drop(wait);
            // Model a renewal after attachment. A running lease follows the new end.
            renew.send(start + Duration::from_secs(2)).unwrap();
            advance(Duration::from_millis(1)).await;
            assert!(!lease.expired());
            advance(Duration::from_secs(1)).await;
            assert!(lease.expired());
        } else {
            // The Mac races the expiry task and the unpolled circuit wait.
            advance(Duration::from_millis(1)).await;
            assert!(lease.expired());
            assert!(!current());
            assert!(matches!(
                shared.claim_circuit(&wait.circuit, "one"),
                Err(CircuitError::Unknown)
            ));
            assert!(matches!(wait.receive().await, Err(CircuitError::TimedOut)));
        }
        assert!(receiver.try_recv().is_err());
        assert!(lock(&shared.circuits).is_empty());
        assert_eq!(lock(&shared.hosts)["one"].pending_circuits, 0);
    }
}

#[tokio::test(start_paused = true)]
async fn a_booking_needs_release_evidence_only_after_the_open_is_sent() {
    use tokio::time::{Instant, advance};

    let (_folder, shared) = agent_hub();
    let (mut receiver, revisions) = agent_host(&shared, "one");
    for (expired, closed) in [(true, false), (false, false), (false, true)] {
        let mut lease = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
        let release = Arc::new(Release::default());
        lease.release = Some(release.clone());
        let (_renew, initial) =
            tokio::sync::watch::channel(Instant::now() + Duration::from_secs(1));
        lease.booking_deadline = Some(initial);
        if expired {
            advance(Duration::from_secs(1)).await;
        }
        if closed {
            receiver.close();
        }
        let sent = lease.dispatch(None);
        if expired || closed {
            let reason = if expired {
                CircuitError::TimedOut
            } else {
                CircuitError::Busy
            };
            assert_eq!(sent.err(), Some(reason));
            assert!(release.connection.get().is_none());
            assert!(receiver.try_recv().is_err());
        } else {
            // An unclaimed open can still have reached the Mac.
            let wait = sent.unwrap();
            assert_eq!(release.connection.get(), Some(&lease.connection));
            assert!(matches!(
                receiver.try_recv(),
                Ok(HubMessage::OpenAgentCircuit { .. })
            ));
            drop(wait);
        }
        assert!(lock(&shared.circuits).is_empty());
        assert_eq!(lock(&shared.hosts)["one"].pending_circuits, 0);
    }
}

#[tokio::test(start_paused = true)]
async fn booking_circuit_never_dispatches_after_the_initial_lease_expires() {
    use tokio::time::{Instant, advance};

    let (_folder, shared) = agent_hub();
    let (mut receiver, revisions) = agent_host(&shared, "one");
    let mut lease = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
    let start = Instant::now();
    lease.expires_at = Some(start + Duration::from_secs(30));
    let (_renew, initial) = tokio::sync::watch::channel(start + Duration::from_secs(1));
    lease.booking_deadline = Some(initial);
    advance(Duration::from_secs(1)).await;
    assert!(matches!(lease.dispatch(None), Err(CircuitError::TimedOut)));
    assert!(receiver.try_recv().is_err());
    assert!(lock(&shared.circuits).is_empty());
    assert_eq!(lock(&shared.hosts)["one"].pending_circuits, 0);
}

#[tokio::test(start_paused = true)]
async fn pending_circuit_skips_abandoned_opens_and_stops_at_each_deadline() {
    let (_folder, shared) = agent_hub();
    let (mut receiver, revisions) = agent_host(&shared, "one");
    let mut lease = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
    let current = |message: &HubMessage| shared.control_current("one", lease.connection, message);
    let expired = shared.dispatch_circuit("one", None, None).unwrap();
    let browser = receiver.try_recv().unwrap();
    assert!(matches!(browser, HubMessage::OpenCircuit { .. }));
    assert!(current(&browser));
    assert!(matches!(
        shared.claim_circuit(&expired.circuit, "other"),
        Err(CircuitError::WrongHost)
    ));
    assert!(current(&browser));

    lease.expires_at = Some(tokio::time::Instant::now() + Duration::from_secs(1));
    let capped = lease.dispatch(None).unwrap();
    let agent = receiver.try_recv().unwrap();
    assert!(current(&agent));
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(!current(&agent));
    assert!(current(&browser));
    tokio::time::advance(CIRCUIT_CLAIM_TIMEOUT - Duration::from_secs(1)).await;
    assert!(!current(&browser));
    for wait in [capped, expired] {
        assert!(matches!(
            shared.claim_circuit(&wait.circuit, "one"),
            Err(CircuitError::Unknown)
        ));
        assert!(matches!(wait.receive().await, Err(CircuitError::TimedOut)));
    }
    let abandoned = shared.dispatch_circuit("one", None, None).unwrap();
    drop(abandoned);
    assert!(!current(&receiver.try_recv().unwrap()));
    let active = shared.dispatch_circuit("one", None, None).unwrap();
    let message = receiver.try_recv().unwrap();
    assert!(current(&message));
    assert!(shared.claim_circuit(&active.circuit, "one").is_ok());
    assert!(!current(&message));
    let stopped = shared.dispatch_circuit("one", None, None).unwrap();
    lock(&shared.hosts)["one"].cancel.cancel();
    assert!(!current(&receiver.try_recv().unwrap()));
    assert!(matches!(
        shared.claim_circuit(&stopped.circuit, "one"),
        Err(CircuitError::Unknown)
    ));
}

#[tokio::test(start_paused = true)]
async fn inspection_requires_a_booted_guest_before_dispatch_and_pending_claim() {
    use futures_util::FutureExt;
    let (_folder, shared) = agent_hub();
    let (mut client, revisions) = agent_host(&shared, "one");
    let connection = lock(&shared.hosts)["one"].connection;
    let state = |value: &str| {
        let mut inventory = lock(&shared.hosts)["one"].devices.clone();
        inventory[0].state = value.into();
        shared.set_devices("one", connection, inventory);
    };
    let inspect = || shared.reserve_inspection("one", "a", &revisions["a"]);

    // A request can be parsing its body when the device shuts down.
    state("shutdown");
    assert!(matches!(inspect(), Err(CircuitError::Busy)));
    state("booted");
    let lease = inspect().unwrap();
    state("shutdown");
    assert!(matches!(lease.open().await, Err(CircuitError::Unavailable)));
    assert!(client.try_recv().is_err());
    drop(lease);

    // A queued open can also outlive the inventory that authorized it.
    state("booted");
    let inspection = inspect().unwrap();
    let mut open = Box::pin(inspection.open());
    assert!(open.as_mut().now_or_never().is_none());
    let message = client.try_recv().unwrap();
    let HubMessage::OpenAgentCircuit { circuit, .. } = &message else {
        panic!("missing inspection");
    };
    assert!(shared.control_current("one", connection, &message));
    state("shutdown");
    assert!(inspection.disconnected.is_cancelled());
    assert!(!shared.control_current("one", connection, &message));
    assert!(matches!(
        shared.claim_circuit(circuit, "one"),
        Err(CircuitError::Unknown)
    ));
    drop(open);
    drop(inspection);
    assert_eq!(lock(&shared.hosts)["one"].pending_circuits, 0);

    // The same revision is still a valid cold automation candidate.
    let automation = shared.reserve_agent("one", "a", &revisions["a"]).unwrap();
    let wait = automation.dispatch(None).unwrap();
    assert!(wait.cold);
    assert!(shared.control_current("one", connection, &client.try_recv().unwrap()));
    assert!(shared.claim_circuit(&wait.circuit, "one").is_ok());
}

#[tokio::test]
async fn drain_stops_queued_and_reserved_work_without_extending_the_wait() {
    let (_folder, shared) = agent_hub();
    let (mut receiver, one) = agent_host(&shared, "one");
    let (_other, two) = agent_host(&shared, "two");
    let held = shared.reserve_agent("one", "a", &one["a"]).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut waiting = Box::pin(shared.wait_agent("one", "a", &one["a"], "ci", deadline));
    tokio::select! {
        biased;
        _ = &mut waiting => panic!("granted while held"),
        _ = std::future::ready(()) => {}
    }
    let pause = |drain| {
        let mut hosts = lock(&shared.hosts);
        let host = hosts.get_mut("one").unwrap();
        host.drain_agents = drain;
        host.queue.refresh();
    };
    pause(true);
    assert!(matches!(held.open().await, Err(CircuitError::Busy)));
    drop(held);
    assert!(matches!(
        shared.reserve_inspection("one", "b", &one["b"]),
        Err(CircuitError::Busy)
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(15), &mut waiting)
            .await
            .is_err()
    );
    assert!(receiver.try_recv().is_err());
    let choices = [
        ("one", "b", one["b"].as_str()),
        ("two", "a", two["a"].as_str()),
    ];
    let (_, alternate) = shared
        .wait_any(choices.into_iter(), "qa", deadline)
        .await
        .unwrap();
    assert_eq!(alternate.host, "two");
    assert!(matches!(
        shared
            .wait_agent(
                "one",
                "b",
                &one["b"],
                "qa",
                tokio::time::Instant::now() + Duration::from_millis(10)
            )
            .await,
        Err(CircuitError::QueueExpired)
    ));
    pause(false);
    let lease = waiting.await.unwrap();
    assert_eq!(lease.host, "one");
    assert!(receiver.try_recv().is_err());
}
