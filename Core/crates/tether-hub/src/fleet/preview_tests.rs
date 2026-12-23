use super::previews::{EVERY, KEPT, KEPT_FOR, NoPreview, Picture};
use super::*;
use serde_json::{Value, json};
use tether_hub_link::preview;

fn hub() -> (tempfile::TempDir, Arc<Shared>, Member) {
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
    let record = mac();
    lock(&shared.registry).fleet.hosts.push(record);
    let member = Member {
        key: "key".into(),
        id: "viewer".into(),
        name: "Viewer".into(),
        cancel: CancellationToken::new(),
    };
    (folder, Arc::new(shared), member)
}

fn mac() -> HostRecord {
    HostRecord {
        device_tags: Default::default(),
        drain_agents: false,
        id: "mac".into(),
        name: "Mac".into(),
        token_hash: "key".into(),
        created_at: now(),
    }
}

fn offers() -> HostFeatures {
    HostFeatures {
        sessions: true,
        admission: true,
        screen_previews: true,
        ..Default::default()
    }
}

fn connect(shared: &Shared, features: HostFeatures) -> (u64, mpsc::Receiver<HubMessage>) {
    let (sender, receiver) = mpsc::channel(16);
    let connection = shared.attach_host(
        &mac(),
        sender,
        "test".into(),
        features,
        CancellationToken::new(),
        Default::default(),
    );
    (connection, receiver)
}

fn phone(id: &str, changes: Value) -> Value {
    let mut row = json!({
        "id": id, "name": "Phone", "platform": "iOS", "kind": "simulator", "state": "booted"
    });
    for (name, value) in changes.as_object().unwrap() {
        row[name] = value.clone();
    }
    row
}

fn person() -> Value {
    json!({"session": {
        "id": "s", "holder": "member", "state": "held",
        "member": {"id": "other", "name": "Other"}, "since": 1
    }})
}

fn agent(id: &str) -> Value {
    json!({"session": {"id": id, "holder": "agent", "state": "held", "since": 1}})
}

fn report(shared: &Shared, connection: u64, rows: Vec<Value>) {
    let rows = rows
        .into_iter()
        .map(|row| serde_json::from_value(row).unwrap())
        .collect();
    shared.set_devices("mac", connection, rows);
}

type Asking = tokio::task::JoinHandle<Result<Arc<Picture>, NoPreview>>;

/// Someone looks at `device`, and the hub has had time to ask the Mac when it wants to.
async fn look(shared: &Arc<Shared>, device: &str, member: &Member) -> Asking {
    let (shared, device, member) = (shared.clone(), device.to_owned(), member.clone());
    let asking = tokio::spawn(async move { shared.screen_preview("mac", &device, &member).await });
    settle().await;
    asking
}

async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

fn asked(inbox: &mut mpsc::Receiver<HubMessage>) -> u64 {
    match inbox.try_recv().expect("the Mac is asked") {
        HubMessage::ScreenPreview { request, .. } => request,
        _ => panic!("unexpected command"),
    }
}

fn still(padding: usize) -> String {
    preview::encode(&preview::sample(147, 320, padding)).unwrap()
}

/// Has the Mac answer the still that is asked for next.
async fn shown(
    shared: &Arc<Shared>,
    connection: u64,
    inbox: &mut mpsc::Receiver<HubMessage>,
    device: &str,
    member: &Member,
) -> Arc<Picture> {
    let asking = look(shared, device, member).await;
    shared.answer_preview("mac", connection, asked(inbox), Some(&still(10)));
    asking.await.unwrap().unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_mac_is_asked_once_in_ten_seconds_however_many_look() {
    let (_folder, shared, member) = hub();
    let (connection, mut inbox) = connect(&shared, offers());
    report(&shared, connection, vec![phone("a", json!({}))]);
    let first = look(&shared, "a", &member).await;
    let second = look(&shared, "a", &member).await;
    let request = asked(&mut inbox);
    // Whoever asked first may leave without costing the others their picture.
    first.abort();
    shared.answer_preview("mac", connection, request, Some(&still(10)));
    let picture = second.await.unwrap().unwrap();
    assert_eq!(picture.jpeg, preview::sample(147, 320, 10));
    let again = look(&shared, "a", &member).await.await.unwrap().unwrap();
    assert_eq!(again.etag, picture.etag);
    assert!(inbox.try_recv().is_err());

    // Later the Mac is asked again. Without an answer the last picture stays until it is old.
    tokio::time::advance(EVERY).await;
    let asking = look(&shared, "a", &member).await;
    asked(&mut inbox);
    tokio::time::advance(Duration::from_secs(21)).await;
    assert!(asking.await.unwrap().is_ok());
    tokio::time::advance(KEPT_FOR).await;
    shared.previews.sweep();
    assert_eq!(shared.previews.kept(), (0, 0));
}

#[tokio::test(start_paused = true)]
async fn a_picture_is_forgotten_when_the_hold_changes_or_the_mac_goes() {
    for change in [
        person(),
        agent("next"),
        json!({"state": "shutdown"}),
        json!({"start": {"reason": "low_memory", "until": 1}}),
        json!({"unavailable_reason": "Gone"}),
    ] {
        let (_folder, shared, member) = hub();
        let (connection, mut inbox) = connect(&shared, offers());
        report(&shared, connection, vec![phone("a", json!({}))]);
        shown(&shared, connection, &mut inbox, "a", &member).await;
        assert!(shared.previews.kept().1 > 0);
        report(&shared, connection, vec![phone("a", change.clone())]);
        assert_eq!(shared.previews.kept().1, 0, "{change}");
        // Back to what it was: the picture from before does not return.
        report(&shared, connection, vec![phone("a", json!({}))]);
        let refused = look(&shared, "a", &member).await.await.unwrap();
        assert_eq!(refused.unwrap_err(), NoPreview::NotNow);
        assert!(inbox.try_recv().is_err());
    }
    let (_folder, shared, member) = hub();
    let (connection, mut inbox) = connect(&shared, offers());
    report(&shared, connection, vec![phone("a", agent("one"))]);
    shown(&shared, connection, &mut inbox, "a", &member).await;
    shared.disconnect_host("mac", connection);
    assert_eq!(shared.previews.kept().1, 0);
    let refused = look(&shared, "a", &member).await.await.unwrap();
    assert_eq!(refused.unwrap_err(), NoPreview::NotNow);
}

#[tokio::test(start_paused = true)]
async fn a_picture_under_way_is_thrown_away_when_a_person_takes_the_device() {
    for they_left in [false, true] {
        let (_folder, shared, member) = hub();
        let (connection, mut inbox) = connect(&shared, offers());
        report(&shared, connection, vec![phone("a", json!({}))]);
        let asking = look(&shared, "a", &member).await;
        let request = asked(&mut inbox);
        report(&shared, connection, vec![phone("a", person())]);
        if they_left {
            report(&shared, connection, vec![phone("a", json!({}))]);
        }
        shared.answer_preview("mac", connection, request, Some(&still(10)));
        assert_eq!(asking.await.unwrap().unwrap_err(), NoPreview::NotNow);
        assert_eq!(shared.previews.kept().1, 0);
    }
    // Between the picture's arrival and the answer to the browser.
    let (_folder, shared, member) = hub();
    let (connection, mut inbox) = connect(&shared, offers());
    report(&shared, connection, vec![phone("a", json!({}))]);
    shown(&shared, connection, &mut inbox, "a", &member).await;
    tokio::time::advance(EVERY).await;
    let asking = look(&shared, "a", &member).await;
    shared.answer_preview("mac", connection, asked(&mut inbox), Some(&still(20)));
    report(&shared, connection, vec![phone("a", person())]);
    assert_eq!(asking.await.unwrap().unwrap_err(), NoPreview::NotNow);
}

#[tokio::test(start_paused = true)]
async fn a_refusal_or_a_bad_picture_shows_nothing() {
    let (_folder, shared, member) = hub();
    let (connection, mut inbox) = connect(&shared, offers());
    let rows = ["a", "b", "c"].map(|id| phone(id, json!({})));
    report(&shared, connection, rows.to_vec());
    shown(&shared, connection, &mut inbox, "a", &member).await;
    tokio::time::advance(EVERY).await;
    let wide = {
        use base64::{Engine, engine::general_purpose::STANDARD};
        STANDARD.encode(preview::sample(147, 321, 10))
    };
    for (device, answer) in [
        ("a", None),
        ("b", Some(wide.as_str())),
        ("c", Some("<svg>")),
    ] {
        let asking = look(&shared, device, &member).await;
        shared.answer_preview("mac", connection, asked(&mut inbox), answer);
        assert_eq!(asking.await.unwrap().unwrap_err(), NoPreview::NotNow);
    }
    assert_eq!(shared.previews.kept().1, 0);
}

#[tokio::test(start_paused = true)]
async fn requests_and_pictures_are_bounded() {
    let (_folder, shared, member) = hub();
    let (connection, mut inbox) = connect(&shared, offers());
    let ids: Vec<String> = (0..KEPT + 4).map(|n| format!("d{n}")).collect();
    let rows = ids.iter().map(|id| phone(id, json!({}))).collect();
    report(&shared, connection, rows);
    let mut asking = Vec::new();
    for id in &ids[..preview::AT_ONCE] {
        asking.push(look(&shared, id, &member).await);
    }
    let fifth = look(&shared, &ids[4], &member).await;
    assert_eq!(fifth.await.unwrap().unwrap_err(), NoPreview::Busy);
    for one in asking {
        shared.answer_preview("mac", connection, asked(&mut inbox), Some(&still(10)));
        one.await.unwrap().unwrap();
    }
    assert!(inbox.try_recv().is_err());
    for id in &ids[4..] {
        shown(&shared, connection, &mut inbox, id, &member).await;
    }
    assert_eq!(shared.previews.kept().0, KEPT);
}

#[tokio::test(start_paused = true)]
async fn only_devices_a_mac_offers_are_asked_for() {
    let (_folder, shared, member) = hub();
    let look_at = async |device: &str| {
        let asking = look(&shared, device, &member).await;
        asking.await.unwrap().unwrap_err()
    };
    // Not connected, then from before previews, then one that takes agents alone.
    assert_eq!(look_at("a").await, NoPreview::NotNow);
    let older = HostFeatures {
        screen_previews: false,
        ..offers()
    };
    let (connection, mut inbox) = connect(&shared, older);
    report(&shared, connection, vec![phone("a", json!({}))]);
    assert_eq!(look_at("a").await, NoPreview::NotNow);
    assert_eq!(look_at("b").await, NoPreview::Unknown);
    assert!(inbox.try_recv().is_err());
    let elsewhere = shared.screen_preview("other", "a", &member).await;
    assert_eq!(elsewhere.unwrap_err(), NoPreview::Unknown);

    let (connection, mut inbox) = connect(&shared, offers());
    let physical = json!({"kind": "physical"});
    report(
        &shared,
        connection,
        vec![
            phone("real", physical),
            phone("held", person()),
            phone("open", agent("one")),
        ],
    );
    assert_eq!(look_at("real").await, NoPreview::NotNow);
    assert_eq!(look_at("held").await, NoPreview::NotNow);
    assert!(inbox.try_recv().is_err());
    let listed = shared.build_listing(false, None, false);
    let offered: Vec<_> = listed[0]["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|device| device["preview"] == true)
        .collect();
    assert_eq!(offered, [false, false, true]);
}

#[tokio::test(start_paused = true)]
async fn a_sign_in_that_ends_gets_no_picture() {
    let (_folder, shared, member) = hub();
    let (connection, mut inbox) = connect(&shared, offers());
    report(&shared, connection, vec![phone("a", json!({}))]);
    let asking = look(&shared, "a", &member).await;
    asked(&mut inbox);
    member.cancel.cancel();
    assert_eq!(asking.await.unwrap().unwrap_err(), NoPreview::SignedOut);
}
