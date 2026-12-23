use super::*;

fn hub() -> (tempfile::TempDir, Shared, Member) {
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
    let member = Member {
        key: "key".into(),
        id: "admin".into(),
        name: "Admin".into(),
        cancel: CancellationToken::new(),
    };
    (folder, shared, member)
}

fn connect(shared: &Shared) -> (u64, mpsc::Receiver<HubMessage>) {
    let (sender, receiver) = mpsc::channel(1);
    let connection = shared.attach_host(
        &HostRecord {
            device_tags: Default::default(),
            drain_agents: false,
            id: "mac".into(),
            name: "Mac".into(),
            token_hash: "key".into(),
            created_at: now(),
        },
        sender,
        "test".into(),
        HostFeatures {
            sessions: true,
            end_session: true,
            transfer_session: true,
            ..Default::default()
        },
        CancellationToken::new(),
        Default::default(),
    );
    let device = serde_json::from_value(serde_json::json!({
        "id": "phone", "name": "Phone", "platform": "iOS",
        "kind": "simulator", "state": "booted",
        "session": {
            "id": "original", "holder": "member", "state": "held",
            "member": {"id": "other", "name": "Other"}, "since": now()
        }
    }))
    .unwrap();
    shared.set_devices("mac", connection, vec![device]);
    (connection, receiver)
}

#[derive(Clone, Copy, Debug)]
enum Action {
    Pair,
    End,
    Transfer,
}

const ACTIONS: [Action; 3] = [Action::Pair, Action::End, Action::Transfer];

impl Action {
    async fn ask(self, shared: &Shared, member: &Member) -> Result<(), String> {
        match self {
            Self::Pair => shared
                .request_pairing("mac", "Web".into(), member)
                .await
                .map(drop),
            Self::End | Self::Transfer => {
                shared
                    .change_session(
                        "mac",
                        member,
                        "phone",
                        Some("original"),
                        true,
                        matches!(self, Self::Transfer).then_some("replacement"),
                    )
                    .await
            }
        }
    }
}

fn answer(shared: &Shared, connection: u64, message: &HubMessage) {
    match message {
        HubMessage::StartPairing { request, .. } => {
            shared.answer_pairing("mac", connection, *request, Ok("123456".into()));
        }
        HubMessage::EndSession { request, .. } | HubMessage::TransferSession { request, .. } => {
            shared.answer_end("mac", connection, *request, Ok(()));
        }
        _ => panic!("unexpected command"),
    }
}

fn pending(shared: &Shared) -> usize {
    let hosts = lock(&shared.hosts);
    hosts["mac"].pairings.len() + hosts["mac"].ends.len()
}

async fn poll_waiting<T>(mut request: std::pin::Pin<&mut impl Future<Output = T>>) {
    tokio::select! {
        biased;
        _ = &mut request => panic!("expected the request to wait"),
        () = std::future::ready(()) => {}
    }
}

#[tokio::test(start_paused = true)]
async fn full_queue_consumes_no_reply_slots_or_late_commands() {
    let (_folder, shared, member) = hub();
    let (_connection, mut inbox) = connect(&shared);
    for action in ACTIONS {
        lock(&shared.hosts)["mac"]
            .sender
            .try_send(HubMessage::Rescan)
            .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(21), action.ask(&shared, &member))
            .await
            .expect("request exceeded the entire budget");
        assert!(result.is_err());
        assert_eq!(pending(&shared), 0);
        assert_eq!(inbox.try_recv().unwrap(), HubMessage::Rescan);
        assert!(inbox.try_recv().is_err());
    }
}

#[tokio::test(start_paused = true)]
async fn waiting_for_a_pairing_turn_does_not_restart_the_budget() {
    let (_folder, shared, member) = hub();
    let (_connection, mut inbox) = connect(&shared);
    let gate = lock(&shared.hosts)["mac"].pairing.clone();
    let turn = gate.lock().await;
    let mut request = Box::pin(Action::Pair.ask(&shared, &member));
    poll_waiting(request.as_mut()).await;
    tokio::time::advance(PAIRING_TIMEOUT - Duration::from_secs(1)).await;
    drop(turn);
    poll_waiting(request.as_mut()).await;
    assert!(matches!(
        inbox.try_recv(),
        Ok(HubMessage::StartPairing { .. })
    ));
    tokio::time::timeout(Duration::from_secs(2), request)
        .await
        .expect("second pairing budget started")
        .unwrap_err();
    assert_eq!(pending(&shared), 0);
}

#[tokio::test(start_paused = true)]
async fn dropping_a_request_reclaims_its_slot_before_the_next_one() {
    let (_folder, shared, member) = hub();
    let (connection, mut inbox) = connect(&shared);
    for action in ACTIONS {
        let mut old = Box::pin(action.ask(&shared, &member));
        poll_waiting(old.as_mut()).await;
        assert_eq!(pending(&shared), 1);
        drop(old);
        assert_eq!(pending(&shared), 0, "{action:?}");
        let stale = inbox.try_recv().unwrap();
        assert!(!shared.control_current("mac", connection, &stale));
        let mut next = Box::pin(action.ask(&shared, &member));
        poll_waiting(next.as_mut()).await;
        let fresh = inbox.try_recv().unwrap();
        answer(&shared, connection, &stale);
        poll_waiting(next.as_mut()).await;
        answer(&shared, connection, &fresh);
        next.await.unwrap();
        assert_eq!(pending(&shared), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn an_answer_buffered_at_the_deadline_cannot_win_a_delayed_poll() {
    let (_folder, shared, member) = hub();
    let (connection, mut inbox) = connect(&shared);
    for action in ACTIONS {
        let mut request = Box::pin(action.ask(&shared, &member));
        poll_waiting(request.as_mut()).await;
        let message = inbox.try_recv().unwrap();
        tokio::time::advance(Duration::from_secs(20)).await;
        answer(&shared, connection, &message);
        request.await.unwrap_err();
        assert_eq!(pending(&shared), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn reconnect_rejects_an_already_buffered_answer_and_preserves_the_successor() {
    let (_folder, shared, member) = hub();
    for action in ACTIONS {
        let (previous, mut old_inbox) = connect(&shared);
        let mut old = Box::pin(action.ask(&shared, &member));
        poll_waiting(old.as_mut()).await;
        let stale = old_inbox.try_recv().unwrap();
        answer(&shared, previous, &stale);
        let (current, mut new_inbox) = connect(&shared);
        let mut next = Box::pin(action.ask(&shared, &member));
        poll_waiting(next.as_mut()).await;
        let fresh = new_inbox.try_recv().unwrap();
        old.await.unwrap_err();
        assert!(!shared.control_current("mac", previous, &stale));
        assert!(!shared.control_current("mac", current, &stale));
        assert!(shared.control_current("mac", current, &fresh));
        answer(&shared, previous, &fresh);
        answer(&shared, current, &stale);
        poll_waiting(next.as_mut()).await;
        assert_eq!(pending(&shared), 1);
        answer(&shared, current, &fresh);
        next.await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn queued_controls_expire_even_before_the_request_is_polled_again() {
    let (_folder, shared, member) = hub();
    let (connection, mut inbox) = connect(&shared);
    for action in ACTIONS {
        let mut wait = Box::pin(action.ask(&shared, &member));
        poll_waiting(wait.as_mut()).await;
        let message = inbox.try_recv().unwrap();
        assert!(shared.control_current("mac", connection, &message));
        tokio::time::advance(Duration::from_secs(20)).await;
        assert!(!shared.control_current("mac", connection, &message));
        wait.await.unwrap_err();
        assert_eq!(pending(&shared), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn sign_out_or_disconnect_invalidates_a_queued_control_before_write() {
    let (_folder, shared, admin) = hub();
    for action in ACTIONS {
        for disconnect in [false, true] {
            let member = Member {
                cancel: CancellationToken::new(),
                ..admin.clone()
            };
            let (connection, mut inbox) = connect(&shared);
            let mut wait = Box::pin(action.ask(&shared, &member));
            poll_waiting(wait.as_mut()).await;
            let message = inbox.try_recv().unwrap();
            assert!(shared.control_current("mac", connection, &message));
            if disconnect {
                lock(&shared.hosts)["mac"].cancel.cancel();
            } else {
                member.cancel.cancel();
            }
            assert!(!shared.control_current("mac", connection, &message));
            tokio::time::timeout(Duration::from_secs(1), wait)
                .await
                .unwrap()
                .unwrap_err();
            assert_eq!(pending(&shared), 0);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_or_expired_pairing_turn_never_enqueues() {
    for sign_out in [false, true] {
        let (_folder, shared, member) = hub();
        let (_connection, mut inbox) = connect(&shared);
        let gate = lock(&shared.hosts)["mac"].pairing.clone();
        let turn = gate.lock().await;
        let mut request = Box::pin(Action::Pair.ask(&shared, &member));
        poll_waiting(request.as_mut()).await;
        if sign_out {
            member.cancel.cancel();
        } else {
            tokio::time::advance(PAIRING_TIMEOUT).await;
        }
        drop(turn);
        tokio::time::timeout(Duration::from_secs(1), request)
            .await
            .unwrap()
            .unwrap_err();
        assert!(inbox.try_recv().is_err());
        assert_eq!(pending(&shared), 0);
    }
}
