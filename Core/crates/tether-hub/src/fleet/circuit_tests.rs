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
        id: "test".into(),
        name: "Test".into(),
        token_hash: "test".into(),
        created_at: now(),
    };
    let connect = || {
        let (sender, receiver) = mpsc::channel(1);
        shared.connect_host(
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
