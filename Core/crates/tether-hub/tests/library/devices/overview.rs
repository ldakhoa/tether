//! The fleet in numbers, the attention list, the devices that left, and pausing or removing a Mac
//! from the page.
use super::sessions::device_token;
use super::*;

const OVERVIEW: &str = "/api/account/overview";
const ATTENTION: &str = "/api/operations/attention";

async fn kinds(fleet: &Fleet, admin: &str) -> Vec<String> {
    let list = ok(fleet.get(ATTENTION, admin).await);
    let items = list["items"].as_array().unwrap().iter();
    items
        .map(|item| item["kind"].as_str().unwrap().to_owned())
        .collect()
}

async fn host(fleet: &Fleet, cookie: &str, id: &str) -> Value {
    let hosts = ok(fleet.get("/api/fleet", cookie).await)["hosts"].clone();
    let hosts = hosts.as_array().unwrap().iter();
    hosts
        .clone()
        .find(|host| host["id"] == id)
        .cloned()
        .unwrap()
}

#[tokio::test]
async fn the_overview_counts_devices_and_lists_only_a_members_own_waiting_bookings() {
    let mut fleet = Fleet::start("overview").await;
    let admin = admin(&fleet).await;
    let developer = colleague(&fleet, &admin, "developer").await;
    let qa = colleague(&fleet, &admin, "qa").await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    assert_eq!(
        fleet.get(OVERVIEW, "").await.status,
        StatusCode::UNAUTHORIZED
    );
    let empty = ok(fleet.get(OVERVIEW, &viewer).await);
    assert_eq!(empty["devices"]["total"], 0);
    assert_eq!(empty["macs"], json!({"connected": 0, "total": 0}));

    let actions = Arc::new(TestMac::default());
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(&fleet.add_mac("Desk"), &page, actions.clone(), true)
        .await;
    let overview = async |who: &str| ok(fleet.get(OVERVIEW, who).await);
    eventually("three free devices", async || {
        overview(&viewer).await["devices"]["free"] == 3
    })
    .await;
    let person = ok(fleet.get("/api/account", &qa).await)["member_id"]
        .as_str()
        .unwrap()
        .to_owned();
    *actions.person.lock().unwrap() = Some(person);
    eventually("a person's device", async || {
        overview(&viewer).await["devices"]["person"] == 1
    })
    .await;

    // One booking gets the simulator, the next waits for it.
    let key = device_token(&fleet, &developer).await;
    let bearer = format!("Bearer {key}");
    let headers = [("authorization", bearer.as_str())];
    let device = async || {
        ok(fleet
            .send("GET", "/api/v1/devices?platform=ios", &headers, "")
            .await)["items"][0]
            .clone()
    };
    eventually("a free simulator", async || device().await["busy"] == false).await;
    let device = device().await;
    let mut bookings = Vec::new();
    for _ in 0..2 {
        let id = format!(
            "{}-{}",
            chrono::Utc::now().timestamp(),
            uuid::Uuid::new_v4()
        );
        let path = format!("/api/v1/bookings/{id}");
        let body = json!({
            "sessionId": device["sessionId"], "revision": device["revision"],
            "leaseSeconds": 60, "waitSeconds": 120
        });
        ok(fleet.send("POST", &path, &headers, body.to_string()).await);
        if bookings.is_empty() {
            eventually("reserved", async || {
                ok(fleet.send("GET", &path, &headers, "").await)["status"] == "reserved"
            })
            .await;
        }
        bookings.push(id);
    }
    eventually("one waits", async || {
        overview(&developer).await["waiting"]["total"] == 1
    })
    .await;
    let mine = overview(&developer).await;
    assert_eq!(mine["devices"]["reserved"], 1);
    assert_eq!(mine["devices"]["free"], 1);
    let waiting = &mine["waiting"]["mine"];
    assert_eq!(waiting.as_array().unwrap().len(), 1);
    assert_eq!(waiting[0]["booking"], bookings[1]);
    assert_eq!(waiting[0]["host"], "Desk");
    assert_eq!(waiting[0]["position"], 1);
    // Everyone else gets the count, and nothing that says whose it is.
    for who in [&admin, &qa, &viewer] {
        let other = overview(who).await;
        assert_eq!(other["waiting"], json!({"total": 1, "mine": []}));
        let text = other.to_string();
        assert!(!text.contains("developer") && !text.contains("Private agent name"));
    }
    // The device reserved for the developer's booking counts beside the person's session.
    assert_eq!(
        overview(&qa).await["sessions"],
        json!({"live": 2, "mine": 1})
    );

    mac.stop().await;
    eventually("offline", async || {
        overview(&viewer).await["devices"]["offline"] == 3
    })
    .await;
    assert_eq!(
        overview(&viewer).await["macs"],
        json!({"connected": 0, "total": 1})
    );
    fleet.stop().await;
}

#[tokio::test]
async fn an_administrator_pauses_resumes_and_removes_a_mac_from_the_page() {
    let mut fleet = Fleet::start("host-changes").await;
    let admin = admin(&fleet).await;
    let qa = colleague(&fleet, &admin, "qa").await;
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Desk Mac"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    let post = async |who: &str, id: &str, action: &str, body: Value| {
        send(
            &fleet,
            who,
            "POST",
            &format!("/api/hosts/{id}/{action}"),
            body,
        )
        .await
    };
    let confirm = json!({"confirm": "Desk Mac"});
    for action in ["drain", "resume", "remove"] {
        let signed_out = post("", "desk-mac", action, confirm.clone()).await;
        assert_eq!(signed_out.status, StatusCode::UNAUTHORIZED, "{action}");
        let member = post(&qa, "desk-mac", action, confirm.clone()).await;
        assert_eq!(member.status, StatusCode::FORBIDDEN, "{action}");
        let unknown = post(&admin, "none", action, confirm.clone()).await;
        assert_eq!(unknown.status, StatusCode::NOT_FOUND, "{action}");
        // Another site cannot press the button, whoever is signed in.
        let elsewhere = [
            ("origin", "https://elsewhere.example.com"),
            ("cookie", admin.as_str()),
        ];
        let path = format!("/api/hosts/desk-mac/{action}");
        let refused = fleet.send("POST", &path, &elsewhere, "{}").await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{action}");
    }
    assert!(kinds(&fleet, &admin).await.is_empty());

    let drained = ok(post(&admin, "desk-mac", "drain", json!({})).await);
    assert_eq!(drained, json!({"ok": true, "draining": true}));
    let list = ok(fleet.get(ATTENTION, &admin).await);
    assert_eq!(list["total"], 1);
    let item = &list["items"][0];
    assert_eq!(item["kind"], "mac.drained");
    assert_eq!(item["host_id"], "desk-mac");
    assert_eq!(item["label"], "Desk Mac");
    assert_eq!(item["severity"], "warning");
    assert!(item["since"].is_i64());
    assert_eq!(item["action"], json!({"kind": "resume"}));
    let resumed = ok(post(&admin, "desk-mac", "resume", json!({})).await);
    assert_eq!(resumed, json!({"ok": true, "draining": false}));
    assert!(kinds(&fleet, &admin).await.is_empty());

    for wrong in [
        json!({}),
        json!({"confirm": "desk-mac"}),
        json!({"confirm": 1}),
    ] {
        let refused = post(&admin, "desk-mac", "remove", wrong).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(host(&fleet, &admin, "desk-mac").await["connected"], true);
    let removed = ok(post(&admin, "desk-mac", "remove", confirm.clone()).await);
    assert_eq!(removed, json!({"ok": true, "removed": "desk-mac"}));
    let left = ok(fleet.get("/api/fleet", &admin).await);
    assert_eq!(left["hosts"], json!([]));
    let again = post(&admin, "desk-mac", "remove", confirm).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);

    // The journal has what the command line would have left.
    for event in [
        "worker.drain-started",
        "worker.drain-ended",
        "worker.removed",
    ] {
        eventually(event, async || {
            let path = format!("/api/operations/events?event={event}&host=desk-mac");
            let page = ok(fleet.get(&path, &admin).await);
            page["entries"].as_array().unwrap().len() == 1
        })
        .await;
    }
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn attention_is_for_administrators_and_operations_tokens_only() {
    let mut fleet = Fleet::start("attention-access").await;
    let admin = admin(&fleet).await;
    let mut members = Vec::new();
    for role in ["developer", "qa", "viewer"] {
        members.push(colleague(&fleet, &admin, role).await);
    }
    assert_eq!(
        fleet.get(ATTENTION, "").await.status,
        StatusCode::UNAUTHORIZED
    );
    for member in &members {
        let refused = fleet.get(ATTENTION, member).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN);
    }
    let with = async |key: &str| {
        let bearer = format!("Bearer {key}");
        let headers = [("authorization", bearer.as_str())];
        fleet.send("GET", ATTENTION, &headers, "").await.status
    };
    let devices = device_token(&fleet, &admin).await;
    assert_eq!(with(&devices).await, StatusCode::FORBIDDEN);
    let token = json!({
        "action":"token","name":"History","host":false,"write":false,"devices":false,
        "operations":true
    });
    let token = ok(send(&fleet, &admin, "POST", "/api/account", token).await);
    assert_eq!(with(token["token"].as_str().unwrap()).await, StatusCode::OK);
    fleet.stop().await;
}

#[tokio::test]
async fn two_connections_of_one_computer_are_named_as_one_to_administrators_alone() {
    let fleet = Fleet::start("one-computer").await;
    let admin = admin(&fleet).await;
    let qa = colleague(&fleet, &admin, "qa").await;
    let page = PageServer::start("mac").await;
    let mut macs = Vec::new();
    for name in ["Desk", "Personal"] {
        let token = fleet.add_mac(name);
        let actions = Arc::new(TestMac::default());
        macs.push(fleet.connect_actions(&token, &page, actions, true).await);
    }
    for id in ["desk", "personal"] {
        assert_eq!(host(&fleet, &admin, id).await["computer"], "desk");
        assert!(host(&fleet, &qa, id).await["computer"].is_null());
    }
}

#[tokio::test]
async fn a_device_that_left_is_shown_to_administrators_and_who_held_it_last() {
    let mut fleet = Fleet::start("recently-removed").await;
    let admin = admin(&fleet).await;
    let qa = colleague(&fleet, &admin, "qa").await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    let person = ok(fleet.get("/api/account", &qa).await)["member_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let actions = Arc::new(TestMac::default());
    *actions.person.lock().unwrap() = Some(person);
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(&fleet.add_mac("Desk"), &page, actions.clone(), true)
        .await;
    eventually("the devices", async || {
        host(&fleet, &qa, "desk").await["devices"]
            .as_array()
            .is_some_and(|devices| devices.len() == 3)
    })
    .await;
    let seen = host(&fleet, &admin, "desk").await;
    assert!(seen["recently_removed"].is_null());
    assert_eq!(seen["events_url"], "/api/operations/events?host=desk");
    assert!(host(&fleet, &qa, "desk").await["events_url"].is_null());

    actions.retired.store(true, Ordering::SeqCst);
    let removed = async |who: &str| host(&fleet, who, "desk").await["recently_removed"].clone();
    eventually("the list to be empty", async || {
        removed(&admin)
            .await
            .as_array()
            .is_some_and(|all| all.len() == 3)
    })
    .await;
    let own = removed(&qa).await;
    assert_eq!(own.as_array().unwrap().len(), 1);
    assert_eq!(own[0]["id"], "test-emulator");
    assert_eq!(own[0]["reason"], "gone");
    assert!(removed(&viewer).await.is_null());
    // The person lost it while they held it, which an administrator is told too.
    assert_eq!(kinds(&fleet, &admin).await, ["device.lost"]);

    actions.retired.store(false, Ordering::SeqCst);
    eventually("the devices again", async || {
        removed(&admin).await.is_null() && removed(&qa).await.is_null()
    })
    .await;
    assert!(kinds(&fleet, &admin).await.is_empty());
    mac.stop().await;
    fleet.stop().await;
}
