use super::*;

const CAPTURE: &str = "/api/hosts/studio-mac/capture";

async fn check(fleet: &Fleet, login: &str, body: Value) -> Answer {
    fleet
        .send(
            "POST",
            CAPTURE,
            &[
                ("cookie", login),
                ("origin", &fleet.origin()),
                ("content-type", "application/json"),
            ],
            body.to_string(),
        )
        .await
}

#[tokio::test]
async fn manual_capture_is_private_to_one_sign_in_hold_and_opt_in_period() {
    let mut fleet = Fleet::start("capture-context").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let tester = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let browser = cookie(
        action(
            &fleet,
            "",
            json!({"action":"sign_in","email":"tester@example.com","password":"new password"}),
        )
        .await,
    );
    let profile = fleet.get("/api/account", &tester).await.json();
    let member = fleet.get("/api/fleet", &tester).await.json()["member_id"].clone();
    assert_eq!(profile["manual_capture"], false);
    assert_eq!(profile["member_id"], member);
    let token = fleet.add_mac("Studio Mac");
    let page = PageServer::start("studio").await;
    let mut mac = StandIn::new("Phone");
    let devices = &mut std::sync::Arc::get_mut(&mut mac).unwrap().devices;
    let mut test = devices[0].clone();
    for (device, holder, owner, state) in [
        ("mine", "member", member.as_str().unwrap(), "held"),
        ("second", "member", member.as_str().unwrap(), "held"),
        ("waiting", "member", member.as_str().unwrap(), "waiting"),
        ("other", "member", "other", "held"),
        ("agent", "agent", "", "held"),
    ] {
        test.id = device.to_owned();
        test.session = Some(tether_hub_link::SessionSummary {
            member: (holder == "member").then(|| tether_hub_link::MemberRef {
                id: owner.to_owned(),
                name: "Tester".to_owned(),
            }),
            holder: holder.to_owned(),
            state: state.to_owned(),
            since: 1,
            until: (state == "waiting").then_some(9999999999),
            id: Some(format!("hold-{device}")),
            installation: None,
            installation_event: None,
        });
        devices.push(test.clone());
    }
    let connection = fleet
        .connect_actions(&token, &page, mac.clone(), true)
        .await;
    let held =
        |device: &str| json!({"member":member,"device":device,"session":format!("hold-{device}")});
    let request = held("mine");
    support::eventually("the host reports the exact member session", async || {
        fleet.get("/api/fleet", &tester).await.json()["hosts"][0]["devices"][1]["session"]["id"]
            == "hold-mine"
    })
    .await;
    assert_eq!(
        check(&fleet, &tester, request.clone()).await.json(),
        json!({"enabled":false})
    );
    let preference =
        |enabled: bool| json!({"action":"manual_capture","enabled":enabled,"member":member});
    assert_eq!(
        action(&fleet, &admin, preference(true)).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        action(&fleet, &tester, preference(true)).await.status,
        StatusCode::OK
    );
    assert_eq!(
        fleet.get("/api/fleet", &tester).await.json()["manual_capture"],
        true
    );
    assert_eq!(
        fleet.get("/api/account", &admin).await.json()["manual_capture"],
        false
    );
    let first = check(&fleet, &tester, request.clone()).await.json();
    assert_eq!(first["enabled"], true);
    assert!(first["context"].as_str().is_some_and(|v| v.len() >= 32));
    assert_eq!(first.as_object().unwrap().len(), 2);
    assert_eq!(first, check(&fleet, &tester, request.clone()).await.json());
    for (cookie, body) in [(&browser, request.clone()), (&tester, held("second"))] {
        let different = check(&fleet, cookie, body).await.json();
        assert_eq!(different["enabled"], true);
        assert_ne!(first, different);
    }
    for device in ["agent", "other", "waiting", "missing"] {
        assert_eq!(
            check(&fleet, &tester, held(device)).await.status,
            StatusCode::CONFLICT
        );
    }
    let mut bad = request.clone();
    bad["session"] = json!("older-hold");
    assert_eq!(
        check(&fleet, &tester, bad).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        check(&fleet, &admin, request.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    let mut private = request.clone();
    private["steps"] = json!(["private demo"]);
    assert_eq!(
        check(&fleet, &tester, private).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fleet
            .send(
                "POST",
                CAPTURE,
                &[("origin", "https://elsewhere.example"), ("cookie", &tester)],
                request.to_string()
            )
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        action(&fleet, &tester, preference(false)).await.status,
        StatusCode::OK
    );
    assert_eq!(
        check(&fleet, &browser, request.clone()).await.json(),
        json!({"enabled":false})
    );
    assert_eq!(
        action(&fleet, &tester, preference(true)).await.status,
        StatusCode::OK
    );
    let renewed = check(&fleet, &tester, request.clone()).await.json();
    assert_ne!(first, renewed);
    let _ = fleet
        .send(
            "POST",
            "/api/leave",
            &[("origin", &fleet.origin()), ("cookie", &browser)],
            String::new(),
        )
        .await;
    assert_eq!(
        check(&fleet, &browser, request.clone()).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert!(mac.requesters.lock().unwrap().is_empty());
    connection.stop().await;
    fleet.restart().await;
    let _again = fleet
        .connect_actions(&token, &page, mac.clone(), true)
        .await;
    support::eventually("fresh connection", async || {
        check(&fleet, &tester, request.clone()).await.status == StatusCode::OK
    })
    .await;
    let after_restart = check(&fleet, &tester, request).await.json();
    assert_eq!(after_restart["enabled"], true);
    assert_ne!(after_restart, renewed);
}
