mod support;

use bytes::Bytes;
use futures_util::StreamExt;
use http::StatusCode;
use serde_json::{Value, json};
use support::{Answer, Fleet, PageServer, StandIn, WAIT};
use tether_hub_link::LinkStatus;

const PASSWORD: &str = "correct horse passing";

#[derive(Default)]
struct GraceMac {
    administrators: std::sync::Mutex<Vec<String>>,
    defaults: std::sync::Mutex<Vec<u64>>,
    updates: std::sync::Mutex<Vec<u64>>,
}

#[async_trait::async_trait]
impl tether_hub_link::HostActions for GraceMac {
    async fn start_pairing(
        &self,
        _: &str,
        _: Option<tether_hub_link::MemberRef>,
    ) -> Result<String, String> {
        unreachable!()
    }

    async fn devices(&self) -> Vec<tether_hub_link::DeviceSummary> {
        vec![]
    }

    fn supports_disconnect_grace(&self) -> bool {
        true
    }

    fn manages_devices(&self) -> bool {
        true
    }

    async fn members(&self, members: Vec<String>, administrators: Vec<String>) {
        assert!(administrators.iter().all(|id| members.contains(id)));
        *self.administrators.lock().unwrap() = administrators;
    }

    async fn session_grace(&self, grace: std::time::Duration) {
        self.defaults.lock().unwrap().push(grace.as_secs());
    }

    async fn disconnect_grace(&self, grace: std::time::Duration) {
        self.updates.lock().unwrap().push(grace.as_secs());
    }
}

#[tokio::test]
async fn a_browser_without_a_sign_in_that_opens_a_device_link_gets_a_page_to_sign_in() {
    let fleet = Fleet::start("device-link-sign-in").await;
    cookie(action(&fleet, "", setup()).await);
    let answer = fleet
        .send(
            "GET",
            "/h/studio-mac/?device=A",
            &[("accept", "text/html")],
            Bytes::new(),
        )
        .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    let html = answer.text();
    assert!(
        html.contains("<h1>Sign In to See This Fleet</h1>"),
        "{html}"
    );
    assert!(
        html.contains("has ended, or you have not signed in here yet"),
        "{html}"
    );
    assert!(
        html.contains("class=\"primary\" href=\"/\">Sign In</a>"),
        "{html}"
    );
    assert!(html.contains("href=\"/fleet.css\""), "{html}");
    assert!(!html.contains("invite link"), "{html}");
}

#[tokio::test]
async fn management_uses_member_ids_and_tracks_role_changes_without_reconnecting() {
    let fleet = Fleet::start("management-roles").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let tester = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "qa").await)).await);
    let id = fleet.get("/api/account", &tester).await.json()["profile"]["id"].clone();
    let admin_id = fleet.get("/api/fleet", &admin).await.json()["member_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let tester_id = fleet.get("/api/fleet", &tester).await.json()["member_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let page = PageServer::start("studio").await;
    let mac = std::sync::Arc::new(GraceMac::default());
    let _connector = fleet
        .connect_actions(&fleet.add_mac("Studio Mac"), &page, mac.clone(), true)
        .await;
    support::eventually("admin roles arrive", async || {
        *mac.administrators.lock().unwrap() == [admin_id.clone()]
    })
    .await;
    assert_eq!(
        fleet.get("/api/fleet", &admin).await.json()["hosts"][0]["manages_devices"],
        true
    );
    for role in ["admin", "viewer"] {
        assert_eq!(
            action(&fleet, &admin, json!({"action":"role","role":role,"id":id}))
                .await
                .status,
            StatusCode::OK
        );
        support::eventually("Mac receives new role", async || {
            let ids = mac.administrators.lock().unwrap();
            ids.contains(&admin_id) && ids.contains(&tester_id) == (role == "admin")
        })
        .await;
    }
}

#[tokio::test]
async fn disconnect_grace_updates_connected_macs_survives_restart_and_resets_to_operator_default() {
    let mut fleet =
        Fleet::start_with_grace("account-grace", std::time::Duration::from_secs(90)).await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let change = |seconds| json!({"action":"disconnect_grace","seconds":seconds});
    let reset = json!({"action":"reset_disconnect_grace"});
    assert_eq!(
        fleet.get("/api/account", &admin).await.json()["disconnect_grace"],
        json!({"default":90,"seconds":null})
    );
    assert!(
        fleet
            .get("/api/account", &viewer)
            .await
            .json()
            .get("disconnect_grace")
            .is_none()
    );
    for body in [change(10), reset.clone()] {
        assert_eq!(
            action(&fleet, &viewer, body).await.status,
            StatusCode::FORBIDDEN
        );
    }
    for body in [
        change(9),
        change(86401),
        change(-1),
        json!({"action":"disconnect_grace"}),
        json!({"action":"disconnect_grace","seconds":1.5}),
    ] {
        assert_eq!(
            action(&fleet, &admin, body).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    let page = PageServer::start("grace").await;
    let token = fleet.add_mac("Studio Mac");
    let mac = std::sync::Arc::new(GraceMac::default());
    let connector = fleet
        .connect_actions(&token, &page, mac.clone(), true)
        .await;
    let wait = async |seconds| {
        support::eventually("disconnect grace reaches Mac", async || {
            mac.updates.lock().unwrap().last() == Some(&seconds)
        })
        .await
    };
    wait(90).await;
    for seconds in [10, 86400] {
        assert_eq!(
            action(&fleet, &admin, change(seconds)).await.status,
            StatusCode::OK
        );
        wait(seconds as u64).await;
        assert_eq!(
            fleet.get("/api/fleet", &viewer).await.json()["session_grace_seconds"],
            seconds
        );
    }
    assert_eq!(*mac.defaults.lock().unwrap(), [90]);
    drop(connector);
    fleet.restart().await;
    mac.updates.lock().unwrap().clear();
    let _connector = fleet
        .connect_actions(&token, &page, mac.clone(), true)
        .await;
    wait(86400).await;
    assert_eq!(action(&fleet, &admin, reset).await.status, StatusCode::OK);
    wait(300).await;
    assert_eq!(
        fleet.get("/api/account", &admin).await.json()["disconnect_grace"],
        json!({"default":300,"seconds":null})
    );
}

#[tokio::test]
async fn only_admins_can_end_or_transfer_another_members_exact_session() {
    let fleet = Fleet::start("account-session-end").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let admin_id = fleet.get("/api/fleet", &admin).await.json()["member_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let page = PageServer::start("studio").await;
    let token = fleet.add_mac("Studio Mac");
    let mut mac = StandIn::new("Phone");
    let devices = &mut std::sync::Arc::get_mut(&mut mac).unwrap().devices;
    for (index, holder, owner) in [
        (0, "member", "other"),
        (1, "local", ""),
        (2, "agent", ""),
        (3, "member", admin_id.as_str()),
        (4, "member", "other"),
    ] {
        let mut device = devices[0].clone();
        device.id = format!("device-{index}");
        device.session = Some(tether_hub_link::SessionSummary {
            installation: None,
            installation_event: None,
            id: Some(format!("hold-{index}")),
            state: if index == 4 { "waiting" } else { "held" }.into(),
            holder: holder.into(),
            since: 1,
            until: (index == 4).then_some(9999999999),
            member: (holder == "member").then(|| tether_hub_link::MemberRef {
                id: owner.into(),
                name: "Member".into(),
            }),
        });
        devices.push(device);
    }
    let _connector = fleet
        .connect_actions(&token, &page, mac.clone(), true)
        .await;
    support::eventually("session reports arrive", async || {
        fleet.get("/api/fleet", &admin).await.json()["hosts"][0]["devices"][1]["session"]["id"]
            == "hold-0"
    })
    .await;
    let transfer = async |cookie: &str, device: &str, session: Option<&str>| {
        let mut body =
            json!({"device":device,"administrator":true,"member":"spoof","replacement":"fake"});
        if let Some(session) = session {
            body["session"] = json!(session);
        }
        fleet
            .send(
                "POST",
                "/api/hosts/studio-mac/take-over",
                &[("cookie", cookie), ("origin", &fleet.origin())],
                body.to_string(),
            )
            .await
    };
    assert_eq!(
        transfer(&viewer, "device-0", Some("hold-0")).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        transfer(&admin, "device-0", None).await.status,
        StatusCode::BAD_REQUEST
    );
    for (device, session) in [
        ("device-0", "stale"),
        ("device-1", "hold-1"),
        ("device-2", "hold-2"),
        ("device-3", "hold-3"),
        ("device-4", "hold-4"),
    ] {
        assert_eq!(
            transfer(&admin, device, Some(session)).await.status,
            StatusCode::CONFLICT
        );
    }
    assert!(mac.requesters.lock().unwrap().is_empty());
    let answer = transfer(&admin, "device-0", Some("hold-0")).await;
    assert_eq!(answer.status, StatusCode::OK);
    let body = answer.json();
    let replacement = body["session"].as_str().unwrap();
    assert!(uuid::Uuid::parse_str(replacement).is_ok());
    assert_eq!(
        mac.requesters.lock().unwrap().pop(),
        Some(format!("{admin_id}:Admin:device-0:hold-0:{replacement}"))
    );
    let end = async |cookie: &str, device: &str, session: Value| {
        fleet
            .send(
                "POST",
                "/api/hosts/studio-mac/end-session",
                &[("cookie", cookie), ("origin", &fleet.origin())],
                json!({"device":device,"session":session,"administrator":true}).to_string(),
            )
            .await
            .status
    };
    assert_eq!(
        end(&viewer, "device-0", json!("hold-0")).await,
        StatusCode::CONFLICT
    );
    assert_eq!(
        end(&admin, "device-0", Value::Null).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        end(&admin, "device-0", json!("old")).await,
        StatusCode::CONFLICT
    );
    assert_eq!(
        end(&admin, "device-1", json!("hold-1")).await,
        StatusCode::CONFLICT
    );
    assert_eq!(
        end(&admin, "device-2", json!("hold-2")).await,
        StatusCode::CONFLICT
    );
    assert!(mac.requesters.lock().unwrap().is_empty());
    assert_eq!(
        end(&admin, "device-0", json!("hold-0")).await,
        StatusCode::OK
    );
    assert_eq!(
        end(&admin, "device-3", json!("hold-3")).await,
        StatusCode::OK
    );
    assert_eq!(
        *mac.requesters.lock().unwrap(),
        [admin_id.clone(), admin_id]
    );
}

async fn action(fleet: &Fleet, cookie: &str, body: Value) -> Answer {
    fleet
        .send(
            "POST",
            "/api/account",
            &[
                ("origin", &fleet.origin()),
                ("cookie", cookie),
                ("content-type", "application/json"),
            ],
            body.to_string(),
        )
        .await
}

fn cookie(answer: Answer) -> String {
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
    let header = answer.header("set-cookie").unwrap();
    assert!(
        header.contains("Max-Age=604800")
            && header.contains("HttpOnly")
            && header.contains("SameSite=Strict")
    );
    header.split(';').next().unwrap().to_string()
}

fn setup() -> Value {
    json!({"action":"setup", "name":"Admin", "email":"admin@example.com", "password":PASSWORD})
}

fn accept(link: &Value) -> Value {
    let secret = link["link"].as_str().unwrap().split_once('#').unwrap().1;
    json!({"action":"accept", "name":"Tester", "secret":secret, "password":"new password"})
}

async fn invite(fleet: &Fleet, admin: &str, role: &str) -> Value {
    action(
        fleet,
        admin,
        json!({"action":"invite", "role":role, "email":"Tester@example.com"}),
    )
    .await
    .json()
}

async fn pending(fleet: &Fleet, admin: &str) -> Vec<Value> {
    fleet.get("/api/account", admin).await.json()["invitations"]
        .as_array()
        .unwrap()
        .clone()
}

// Exercise both links over separate HTTP connections, using distinct names
// and passwords so a second write cannot hide behind a single successful reply.
async fn redeem_once_across_restarts(
    fleet: &mut Fleet,
    admin: &str,
    link: &Value,
    list: &str,
) -> (Value, &'static str) {
    let before = fleet.get("/api/account", admin).await.json();
    assert_eq!(before[list].as_array().unwrap().len(), 1);
    fleet.restart().await;
    let restored = fleet.get("/api/account", admin).await.json();
    assert!(restored[list] == before[list]);

    let attempts = [
        ("Alex", "first test password"),
        ("Blair", "second test password"),
    ];
    let request = |(name, password): (&str, &str)| {
        let mut body = accept(link);
        body["name"] = json!(name);
        body["password"] = json!(password);
        body
    };
    let (left, right) = tokio::join!(
        action(fleet, "", request(attempts[0])),
        action(fleet, "", request(attempts[1]))
    );
    let (winner, loser, index) = if left.status == StatusCode::OK {
        (left, right, 0)
    } else {
        (right, left, 1)
    };
    assert_eq!(winner.status, StatusCode::OK);
    assert_eq!(loser.status, StatusCode::FORBIDDEN);
    assert!(loser.header("set-cookie").is_none());
    let session = cookie(winner);
    let settings = fleet.get("/api/account", &session).await.json();
    assert_eq!(settings["other_sessions"], 0);
    let profile = &settings["profile"];
    assert_eq!(profile["email"], "tester@example.com");
    assert!(profile["id"].is_string());

    fleet.restart().await;
    let replay = action(fleet, "", accept(link)).await;
    assert_eq!(replay.status, StatusCode::FORBIDDEN);
    assert!(replay.header("set-cookie").is_none());
    let team = fleet.get("/api/account", admin).await.json();
    assert!(team[list].as_array().unwrap().is_empty());
    let members = team["members"].as_array().unwrap();
    assert_eq!(members.len(), 2);
    assert!(members.contains(profile) && members.contains(&before["profile"]));
    let restored = fleet.get("/api/account", &session).await.json();
    assert!(restored["profile"] == *profile);
    assert_eq!(restored["other_sessions"], 0);

    let login = |password: &str| json!({"action":"sign_in","email":"tester@example.com","password":password});
    let denied = action(fleet, "", login(attempts[1 - index].1)).await;
    assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
    assert!(denied.header("set-cookie").is_none());
    let signed_in = cookie(action(fleet, "", login(attempts[index].1)).await);
    assert!(fleet.get("/api/account", &signed_in).await.json()["profile"] == *profile);
    (profile.clone(), attempts[index].0)
}

#[tokio::test]
async fn account_link_invitation_creates_only_the_winning_member_across_restarts() {
    let mut fleet = Fleet::start("invitation-race").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let link = invite(&fleet, &admin, "qa").await;
    let (profile, winner) =
        redeem_once_across_restarts(&mut fleet, &admin, &link, "invitations").await;
    assert_eq!(profile["role"], "qa");
    assert_eq!(profile["name"], winner);
}

#[tokio::test]
async fn account_link_reset_keeps_the_same_member_and_only_the_winning_password_across_restarts() {
    let mut fleet = Fleet::start("reset-race").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let tester = cookie(
        action(
            &fleet,
            "",
            accept(&invite(&fleet, &admin, "developer").await),
        )
        .await,
    );
    let original = fleet.get("/api/account", &tester).await.json()["profile"].clone();
    let create = json!({"action":"token","name":"Runner","days":7,"host":false,"write":true});
    let issued = action(&fleet, &tester, create).await.json();
    let token = issued["token"].as_str().unwrap();
    let reset = json!({"action":"reset","id":original["id"]});
    let link = action(&fleet, &admin, reset).await.json();
    assert_eq!(api(&fleet, token).await, StatusCode::OK);
    let (profile, _) =
        redeem_once_across_restarts(&mut fleet, &admin, &link, "password_resets").await;
    assert!(profile == original);
    assert_eq!(
        fleet.get("/api/fleet", &tester).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(api(&fleet, token).await, StatusCode::UNAUTHORIZED);
    let old = json!({"action":"sign_in","email":"tester@example.com","password":"new password"});
    assert_eq!(
        action(&fleet, "", old).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn pending_invitations_are_private_and_replacements_have_distinct_ids() {
    let mut fleet = Fleet::start("pending-links").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let owner = fleet.get("/api/account", &admin).await.json()["profile"]["id"].clone();
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let issue = json!({"action":"invite","role":"qa","email":"New@example.com"});
    let first = action(&fleet, &admin, issue.clone()).await.json();
    let initial = pending(&fleet, &admin).await;
    assert_eq!(initial.len(), 1);
    let stale = json!({"action":"revoke_invitation","id":initial[0]["id"]});
    let second = action(&fleet, &admin, issue).await.json();
    let reset = action(&fleet, &admin, json!({"action":"reset","id":owner}))
        .await
        .json();
    fleet.restart().await;
    let links = pending(&fleet, &admin).await;
    assert_eq!(links.len(), 1);
    let id = links[0]["id"].as_str().unwrap();
    assert_ne!(id, initial[0]["id"]);
    assert_eq!(
        links[0],
        json!({"id":id,"email":"new@example.com","role":"qa","issuer":owner,"expires":second["expires"]})
    );
    let stored = std::fs::read_to_string(fleet.state_dir.join("hub.json")).unwrap();
    assert!(!stored.contains(id));
    assert!(!stored.contains(accept(&second)["secret"].as_str().unwrap()));
    assert!(
        fleet
            .get("/api/account", &viewer)
            .await
            .json()
            .get("invitations")
            .is_none()
    );
    let revoke = json!({"action":"revoke_invitation","id":id});
    assert_eq!(
        action(&fleet, &viewer, revoke.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        action(&fleet, &admin, stale).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(pending(&fleet, &admin).await, links);
    assert_eq!(
        action(&fleet, &admin, revoke.clone()).await.status,
        StatusCode::OK
    );
    assert_eq!(
        action(&fleet, &admin, revoke).await.status,
        StatusCode::BAD_REQUEST
    );
    assert!(pending(&fleet, &admin).await.is_empty());
    for link in [first, second] {
        assert_eq!(
            action(&fleet, "", accept(&link)).await.status,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        action(&fleet, "", accept(&reset)).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn pending_password_resets_are_private_and_revocable_without_ending_sessions() {
    let mut fleet = Fleet::start("pending-resets").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let tester = cookie(
        action(
            &fleet,
            "",
            accept(&invite(&fleet, &admin, "developer").await),
        )
        .await,
    );
    let target = fleet.get("/api/account", &tester).await.json()["profile"]["id"].clone();
    let token = action(
        &fleet,
        &tester,
        json!({"action":"token","name":"CI","days":7,"host":false,"write":true}),
    )
    .await
    .json();
    let request = json!({"action":"reset","id":target});
    let first = action(&fleet, &admin, request.clone()).await.json();
    let initial = fleet.get("/api/account", &admin).await.json();
    let stale = json!({"action":"revoke_reset","id":initial["password_resets"][0]["id"]});
    let replacement = action(&fleet, &admin, request).await.json();
    let invitation = action(
        &fleet,
        &admin,
        json!({"action":"invite","email":"next@example.com","role":"viewer"}),
    )
    .await
    .json();
    fleet.restart().await;
    let settings = fleet.get("/api/account", &admin).await.json();
    let id = settings["password_resets"][0]["id"].as_str().unwrap();
    assert_ne!(id, stale["id"]);
    assert_eq!(
        settings["password_resets"],
        json!([{"id":id,"email":"tester@example.com","role":"developer","issuer":settings["profile"]["id"],"expires":replacement["expires"]}])
    );
    let stored = std::fs::read_to_string(fleet.state_dir.join("hub.json")).unwrap();
    let secret = accept(&replacement)["secret"].as_str().unwrap().to_owned();
    assert!(!stored.contains(id) && !stored.contains(&secret));
    assert!(!settings.to_string().contains(&secret));
    assert!(
        fleet
            .get("/api/account", &tester)
            .await
            .json()
            .get("password_resets")
            .is_none()
    );
    let revoke = json!({"action":"revoke_reset","id":id});
    assert_eq!(
        action(&fleet, &tester, revoke.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    for invalid in [
        stale,
        json!({"action":"revoke_invitation","id":id}),
        json!({"action":"revoke_reset","id":settings["invitations"][0]["id"]}),
    ] {
        assert_eq!(
            action(&fleet, &admin, invalid).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        action(&fleet, &admin, revoke.clone()).await.status,
        StatusCode::OK
    );
    assert_eq!(
        action(&fleet, &admin, revoke).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fleet.get("/api/account", &admin).await.json()["password_resets"],
        json!([])
    );
    for link in [first, replacement] {
        assert_eq!(
            action(&fleet, "", accept(&link)).await.status,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        action(&fleet, "", accept(&invitation)).await.status,
        StatusCode::OK
    );
    assert_eq!(
        fleet.get("/api/fleet", &tester).await.status,
        StatusCode::OK
    );
    assert_eq!(
        api(&fleet, token["token"].as_str().unwrap()).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn changing_the_recipient_role_invalidates_resets_even_if_the_role_is_restored() {
    let fleet = Fleet::start("reset-recipient").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let id = fleet.get("/api/account", &viewer).await.json()["profile"]["id"].clone();
    let reset = action(&fleet, &admin, json!({"action":"reset","id":id}))
        .await
        .json();
    for (role, count) in [("viewer", 1), ("admin", 0), ("viewer", 0)] {
        assert_eq!(
            action(&fleet, &admin, json!({"action":"role","id":id,"role":role}))
                .await
                .status,
            StatusCode::OK
        );
        let settings = fleet.get("/api/account", &admin).await.json();
        assert_eq!(settings["password_resets"].as_array().unwrap().len(), count);
    }
    assert_eq!(
        action(&fleet, "", accept(&reset)).await.status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn losing_admin_rights_permanently_revokes_issued_links_only() {
    for remove in [false, true] {
        let fleet = Fleet::start(if remove {
            "remove-issuer"
        } else {
            "demote-issuer"
        })
        .await;
        let admin = cookie(action(&fleet, "", setup()).await);
        let other =
            cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "admin").await)).await);
        let id = fleet.get("/api/account", &other).await.json()["profile"]["id"].clone();
        let own = action(
            &fleet,
            &admin,
            json!({"action":"invite","email":"own@example.com","role":"qa"}),
        )
        .await
        .json();
        let issued = action(
            &fleet,
            &other,
            json!({"action":"invite","email":"other@example.com","role":"admin"}),
        )
        .await
        .json();
        let reset = action(&fleet, &other, json!({"action":"reset","id":id}))
            .await
            .json();
        assert_eq!(pending(&fleet, &admin).await.len(), 2);
        let change = if remove {
            json!({"action":"remove","id":id})
        } else {
            json!({"action":"role","role":"qa","id":id})
        };
        assert_eq!(action(&fleet, &admin, change).await.status, StatusCode::OK);
        if !remove {
            assert_eq!(
                action(
                    &fleet,
                    &admin,
                    json!({"action":"role","role":"admin","id":id})
                )
                .await
                .status,
                StatusCode::OK
            );
        }
        assert_eq!(pending(&fleet, &admin).await.len(), 1);
        for link in [issued, reset] {
            assert_eq!(
                action(&fleet, "", accept(&link)).await.status,
                StatusCode::FORBIDDEN
            );
        }
        assert_eq!(
            action(&fleet, "", accept(&own)).await.status,
            StatusCode::OK
        );
        assert!(pending(&fleet, &admin).await.is_empty());
    }
}

#[tokio::test]
async fn expired_links_are_refused_and_not_listed() {
    let mut fleet = Fleet::start("expired-links").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let expired = action(
        &fleet,
        &admin,
        json!({"action":"invite","email":"old@example.com","role":"qa"}),
    )
    .await
    .json();
    let owner = fleet.get("/api/account", &admin).await.json()["profile"]["id"].clone();
    let reset = action(&fleet, &admin, json!({"action":"reset","id":owner}))
        .await
        .json();
    fleet.stop().await;
    let file = fleet.state_dir.join("hub.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let links = state["team"]["links"].as_array_mut().unwrap();
    links[0]["expires"] = json!(1);
    links[1]["expires"] = json!(1);
    std::fs::write(file, state.to_string()).unwrap();
    fleet.restart().await;
    let pending = pending(&fleet, &admin).await;
    assert_eq!(
        fleet.get("/api/account", &admin).await.json()["password_resets"],
        json!([])
    );
    assert!(pending.is_empty());
    for link in [expired, reset] {
        assert_eq!(
            action(&fleet, "", accept(&link)).await.status,
            StatusCode::FORBIDDEN
        );
    }
}

#[tokio::test]
async fn account_links_survive_the_pre_issuer_upgrade_and_explicit_revocation_is_durable() {
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    // Exercise two independent upgrades. Redeeming the same synthetic inputs in
    // the control proves a later 403 isn't just a malformed historical fixture.
    for revoke in [false, true] {
        let mut fleet = Fleet::start("upgrade-links").await;
        let admin = cookie(action(&fleet, "", setup()).await);
        let viewer =
            cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
        let target = fleet.get("/api/account", &viewer).await.json()["profile"]["id"].clone();
        fleet.stop().await;

        // 0c9acf3a stored these records in hub.json's team.links, separately
        // from shared invites and sessions.json. Pin its encoding independently
        // of the current writer. Neither kind of link recorded an issuer.
        let file = fleet.state_dir.join("hub.json");
        let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let invite = URL_SAFE_NO_PAD.encode([0xa5; 32]);
        let reset = URL_SAFE_NO_PAD.encode([0x5a; 32]);
        let hash = |secret: &str| {
            URL_SAFE_NO_PAD.encode(ring::digest::digest(
                &ring::digest::SHA256,
                secret.as_bytes(),
            ))
        };
        let now = chrono::Utc::now().timestamp();
        state["team"]["links"] = json!([
            {"hash":hash(&invite),"email":"new@example.com","role":"qa",
                "reset":null,"expires":now+7*86400},
            {"hash":hash(&reset),"email":"tester@example.com","role":"viewer",
                "reset":target,"expires":now+7200}
        ]);
        std::fs::write(&file, state.to_string()).unwrap();
        fleet.restart().await;

        let before = fleet.get("/api/account", &admin).await.json();
        // Force the current writer to round-trip both still-pending records.
        let rename = json!({"action":"workspace","name":"Upgrade"});
        assert_eq!(action(&fleet, &admin, rename).await.status, StatusCode::OK);
        fleet.restart().await;
        let settings = fleet.get("/api/account", &admin).await.json();
        assert_eq!(settings["workspace"], "Upgrade");
        let viewer_settings = fleet.get("/api/account", &viewer).await.json();
        assert_eq!(viewer_settings["profile"]["id"], target);
        let public = fleet.get("/api/account", "").await.json();
        let stored = std::fs::read_to_string(&file).unwrap();
        for (index, key, secret, kind) in [
            (0, "invitations", &invite, "revoke_invitation"),
            (1, "password_resets", &reset, "revoke_reset"),
        ] {
            let original = &state["team"]["links"][index];
            let id = settings[key][0]["id"].as_str().unwrap();
            assert_eq!(settings[key], before[key]);
            assert_eq!(
                settings[key],
                json!([{"id":id, "email":original["email"], "role":original["role"],
                    "issuer":null, "expires":original["expires"]}])
            );
            for view in [&viewer_settings, &public] {
                assert!(view.get(key).is_none() && !view.to_string().contains(id));
            }
            assert!(!stored.contains(secret) && !stored.contains(id));
            let digest = original["hash"].as_str().unwrap();
            assert!(stored.contains(digest));
            for view in [&before, &settings, &viewer_settings, &public] {
                let body = view.to_string();
                assert!(!body.contains(secret) && !body.contains(digest));
            }
            let request = json!({"action":kind,"id":id});
            assert_eq!(
                action(&fleet, &viewer, request.clone()).await.status,
                StatusCode::FORBIDDEN
            );
            if revoke {
                assert_eq!(action(&fleet, &admin, request).await.status, StatusCode::OK);
            }
        }

        fleet.restart().await;
        for secret in [&invite, &reset] {
            let request = json!({
                "action":"accept","secret":secret,"name":"New","password":"changed password"
            });
            let answer = action(&fleet, "", request).await;
            if revoke {
                assert_eq!(answer.status, StatusCode::FORBIDDEN);
                assert!(answer.header("set-cookie").is_none());
            } else {
                let issued = cookie(answer);
                let member = fleet.get("/api/account", &issued).await.json();
                if secret == &reset {
                    assert_eq!(member["profile"]["id"], target);
                } else {
                    assert_eq!(member["profile"]["email"], "new@example.com");
                    assert_eq!(member["profile"]["role"], "qa");
                }
            }
        }
        let empty = fleet.get("/api/account", &admin).await.json();
        assert_eq!(empty["invitations"], json!([]));
        assert_eq!(empty["password_resets"], json!([]));
    }
}

async fn api(fleet: &Fleet, token: &str) -> StatusCode {
    fleet
        .send(
            "GET",
            "/api/v1/fleet",
            &[("authorization", &format!("Bearer {token}"))],
            "",
        )
        .await
        .status
}

#[tokio::test]
async fn setup_is_local_once_and_turns_off_shared_links() {
    let mut fleet = Fleet::start("account-setup").await;
    let old = fleet.join().await;
    for headers in [
        vec![],
        vec![
            ("origin", fleet.origin()),
            ("forwarded", "for=192.0.2.1".to_string()),
        ],
        vec![
            ("origin", fleet.origin()),
            ("x-forwarded-for", "192.0.2.1".to_string()),
        ],
    ] {
        let headers: Vec<_> = headers
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        let answer = fleet
            .send("POST", "/api/account", &headers, setup().to_string())
            .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN);
    }
    let admin = cookie(action(&fleet, "", setup()).await);
    assert_eq!(
        action(&fleet, "", setup()).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        fleet.get("/api/fleet", &old).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert!(tether_hub::admin::add_invite(&fleet.state, "Legacy").is_err());
    let join = fleet
        .send(
            "POST",
            "/api/join",
            &[("origin", &fleet.origin())],
            json!({"secret":fleet.invite}).to_string(),
        )
        .await;
    assert_eq!(join.status, StatusCode::FORBIDDEN);
    let session = fleet.get("/api/account", &admin).await.json();
    assert_eq!(session["profile"]["role"], "admin");
    assert!(!session.to_string().contains("digest"));
    let stored = std::fs::read_to_string(fleet.state_dir.join("hub.json")).unwrap();
    assert!(!stored.contains(PASSWORD));
    fleet.restart().await;
    assert_eq!(fleet.get("/api/account", &admin).await.json(), session);
    let login = json!({"action":"sign_in", "email":" ADMIN@EXAMPLE.COM ", "password":PASSWORD});
    let second = cookie(action(&fleet, "", login).await);
    assert_ne!(admin, second);
    let owner = &session["profile"]["id"];
    assert_eq!(
        action(&fleet, &admin, json!({"action":"remove", "id":owner}))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    let settings = fleet.get("/account", "").await;
    assert_eq!(settings.status, StatusCode::OK);
    assert!(
        settings
            .header("content-security-policy")
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
}

/// The passwords that are tried first against any sign-in cannot be chosen: not for the first
/// account, not with an invitation and not as a new password.
#[tokio::test]
async fn a_password_anyone_would_try_first_is_refused_wherever_one_is_chosen() {
    let fleet = Fleet::start("account-guessable").await;
    let refused = |answer: Answer| {
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text());
        let error = answer.json()["error"].as_str().unwrap().to_owned();
        assert!(error.contains("first anyone would try"), "{error}");
    };
    let mut first = setup();
    first["password"] = json!("Welcome@2026");
    refused(action(&fleet, "", first).await);
    // Nothing was set up, and the invitation below stays good after a refusal too.
    let admin = cookie(action(&fleet, "", setup()).await);
    let link = invite(&fleet, &admin, "qa").await;
    let mut join = accept(&link);
    join["password"] = json!("qwerty123");
    refused(action(&fleet, "", join).await);
    let member = cookie(action(&fleet, "", accept(&link)).await);

    let change = |new: &str| json!({"action":"password", "current":"new password", "password":new});
    for tried_first in ["tether12345", "P@ssw0rd!", "abcabcabc", "1qaz2wsx"] {
        refused(action(&fleet, &member, change(tried_first)).await);
    }
    let changed = action(&fleet, &member, change("a longer walk home")).await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.text());
}

#[tokio::test]
async fn invitations_are_single_use_and_changes_interrupt_live_connections() {
    let fleet = Fleet::start("account-invites").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let first = invite(&fleet, &admin, "developer").await;
    let next = invite(&fleet, &admin, "qa").await;
    assert_eq!(
        action(&fleet, "", accept(&first)).await.status,
        StatusCode::FORBIDDEN
    );
    let tester = cookie(action(&fleet, "", accept(&next)).await);
    let settings = fleet.get("/api/account", &tester).await.json();
    assert!(settings.get("members").is_none());
    assert_eq!(settings["profile"]["role"], "qa");
    assert_eq!(
        action(
            &fleet,
            &tester,
            json!({"action":"invite","email":"member@example.com","role":"admin"})
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    let page = PageServer::start("test").await;
    let token = fleet.add_mac("Studio Mac");
    let _connection = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let config = "/h/studio-mac/config.json";
    let told = fleet.get(config, &tester).await.json();
    assert_ne!(
        fleet.get(config, &admin).await.json()["fleetMember"],
        told["fleetMember"]
    );
    // This hub answers both, so the page may offer them.
    assert_eq!(told["fleetQA"], true);
    assert_eq!(told["fleetCapture"], true);
    let mut socket = fleet
        .socket("/h/studio-mac/ws", Some(&tester), None)
        .await
        .unwrap();
    let id = &settings["profile"]["id"];
    assert_eq!(
        action(
            &fleet,
            &admin,
            json!({"action":"role", "id":id, "role":"viewer"})
        )
        .await
        .status,
        StatusCode::OK
    );
    let ended = tokio::time::timeout(WAIT, socket.next()).await.unwrap();
    assert!(!matches!(ended, Some(Ok(message)) if !message.is_close()));
    assert_eq!(
        fleet.get("/api/account", &tester).await.json()["profile"]["role"],
        "viewer"
    );
    assert_eq!(
        action(
            &fleet,
            &tester,
            json!({"action":"token", "name":"Builds", "host":false, "write":true, "days":30})
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        action(&fleet, &admin, json!({"action":"remove", "id":id}))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        fleet.get("/api/fleet", &tester).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn the_account_says_when_each_of_your_own_tokens_was_used_and_names_no_one_elses() {
    let fleet = Fleet::start("token-use").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let create = json!({"action":"token","name":"Reader","days":30,"host":false,"write":false});
    let made = action(&fleet, &viewer, create).await.json();
    let tokens = async |session: &str| {
        fleet.get("/api/account", session).await.json()["tokens"]
            .as_array()
            .unwrap()
            .clone()
    };
    let before = tokens(&viewer).await;
    assert_eq!(before.len(), 1);
    assert!(before[0]["last_used"].is_null(), "{before:?}");
    assert!(tokens(&admin).await.is_empty());

    let header = format!("Bearer {}", made["token"].as_str().unwrap());
    let answer = fleet
        .send("GET", "/api/v1/fleet", &[("authorization", &header)], "")
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    let after = tokens(&viewer).await;
    assert!(after[0]["last_used"].as_i64() >= after[0]["created"].as_i64());
    assert!(tokens(&admin).await.is_empty());
}

#[tokio::test]
async fn viewers_manage_only_their_own_read_tokens_and_legacy_tokens_have_no_creation_date() {
    let mut fleet = Fleet::start("viewer-tokens").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let request = json!({"action":"token","name":"Read reports","days":365,"host":false,"write":false,"devices":false});
    for (scope, kind) in [
        (
            "devices",
            "Administrators, developers and QA can create tokens that control virtual devices.",
        ),
        (
            "host",
            "Only administrators can create tokens that connect a Mac.",
        ),
        (
            "write",
            "Administrators, developers and QA can create tokens that write builds.",
        ),
    ] {
        let mut denied = request.clone();
        denied[scope] = json!(true);
        let answer = action(&fleet, &viewer, denied).await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN);
        assert_eq!(
            answer.json()["error"],
            format!("Viewers can create only tokens that view the fleet. {kind}")
        );
    }
    let link = action(
        &fleet,
        &admin,
        json!({"action":"invite", "role":"developer", "email":"developer@example.com"}),
    )
    .await
    .json();
    let developer = cookie(action(&fleet, "", accept(&link)).await);
    let mut mac = request.clone();
    mac["host"] = json!(true);
    let answer = action(&fleet, &developer, mac).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert!(
        answer.text().contains(
            "Developers and QA can create tokens that view the fleet, write builds or control virtual devices. Only administrators can create tokens that connect a Mac."
        ),
        "{}",
        answer.text()
    );
    let mut both = request.clone();
    both["devices"] = json!(true);
    both["write"] = json!(true);
    let answer = action(&fleet, &admin, both).await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert!(answer.text().contains("Create a separate token for each."));
    for days in [0, 366] {
        let mut invalid = request.clone();
        invalid["days"] = json!(days);
        assert_eq!(
            action(&fleet, &viewer, invalid).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    let issued = action(&fleet, &viewer, request).await.json();
    let bearer = issued["token"].as_str().unwrap();
    let settings = fleet.get("/api/account", &viewer).await.json();
    assert!(!settings.to_string().contains(bearer));
    let token = &settings["tokens"][0];
    assert_eq!(
        token["expires"].as_i64().unwrap() - token["created"].as_i64().unwrap(),
        365 * 86400
    );
    assert_eq!(api(&fleet, bearer).await, StatusCode::OK);
    let revoke = json!({"action":"revoke","id":token["id"]});
    assert_eq!(
        action(&fleet, &admin, revoke.clone()).await.status,
        StatusCode::BAD_REQUEST
    );
    fleet.stop().await;
    let file = fleet.state_dir.join("hub.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let people = state["team"]["people"].as_array_mut().unwrap();
    let owner = people
        .iter_mut()
        .find(|person| person["id"] == settings["profile"]["id"])
        .unwrap();
    owner["tokens"][0]
        .as_object_mut()
        .unwrap()
        .remove("created");
    std::fs::write(file, state.to_string()).unwrap();
    fleet.restart().await;
    let legacy = fleet.get("/api/account", &viewer).await.json();
    assert_eq!(legacy["tokens"][0]["id"], token["id"]);
    assert!(legacy["tokens"][0]["created"].is_null());
    assert_eq!(api(&fleet, bearer).await, StatusCode::OK);
    assert_eq!(action(&fleet, &viewer, revoke).await.status, StatusCode::OK);
    assert_eq!(api(&fleet, bearer).await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_viewers_expired_read_token_stops_working_without_expiring_their_other_token() {
    let mut fleet = Fleet::start("viewer-expiry").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let issue = async |name: &str| {
        let request = json!({"action":"token","name":name,"days":1,"host":false,"write":false});
        let issued = action(&fleet, &viewer, request).await.json();
        issued["token"].as_str().unwrap().to_owned()
    };
    let first = issue("First view").await;
    let second = issue("Second view").await;
    assert_eq!(api(&fleet, &first).await, StatusCode::OK);
    assert_eq!(api(&fleet, &second).await, StatusCode::OK);

    // As with the invitation clock, age one record in the stopped fixture only.
    fleet.stop().await;
    let file = fleet.state_dir.join("hub.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let token = state["team"]["people"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .flat_map(|person| person["tokens"].as_array_mut().unwrap())
        .find(|token| token["name"] == "First view")
        .unwrap();
    token["created"] = json!(1);
    token["expires"] = json!(86_401);
    std::fs::write(file, state.to_string()).unwrap();
    fleet.restart().await;

    assert_eq!(api(&fleet, &first).await, StatusCode::UNAUTHORIZED);
    assert_eq!(api(&fleet, &second).await, StatusCode::OK);
    let account = fleet.get("/api/account", &viewer).await.json();
    let tokens = account["tokens"].as_array().unwrap();
    for (name, expired) in [("First view", true), ("Second view", false)] {
        let token = tokens.iter().find(|token| token["name"] == name).unwrap();
        assert_eq!(token["expired"], expired);
    }
}

#[tokio::test]
async fn signing_out_other_browsers_requires_the_current_password_and_preserves_tokens() {
    let mut fleet = Fleet::start("other-browsers").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let first = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let login =
        json!({"action":"sign_in", "email":"tester@example.com", "password":"new password"});
    let current = cookie(action(&fleet, "", login.clone()).await);
    let last = cookie(action(&fleet, "", login.clone()).await);
    let create = json!({"action":"token", "name":"Reader", "days":30, "host":false, "write":false});
    let token = action(&fleet, &first, create).await.json()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let end = json!({"action":"sign_out_others", "current":"new password"});
    assert_eq!(
        action(&fleet, "", end.clone()).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        action(
            &fleet,
            &current,
            json!({"action":"sign_out_others", "current":"incorrect"})
        )
        .await
        .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        action(
            &fleet,
            &current,
            json!({"action":"sign_out_others", "current":"new password", "id":"someone"})
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fleet.get("/api/account", &admin).await.json()["other_sessions"],
        0
    );
    assert_eq!(
        fleet.get("/api/account", &current).await.json()["other_sessions"],
        2
    );
    assert_eq!(
        action(&fleet, &current, end.clone()).await.json(),
        json!({"ended":2})
    );
    assert_eq!(
        action(&fleet, &current, end.clone()).await.json(),
        json!({"ended":0})
    );
    assert_eq!(
        action(&fleet, &first, end).await.status,
        StatusCode::UNAUTHORIZED
    );
    fleet.restart().await;
    for stale in [&first, &last] {
        assert_eq!(
            fleet.get("/api/fleet", stale).await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        fleet.get("/api/account", &current).await.json()["other_sessions"],
        0
    );
    assert_eq!(fleet.get("/api/fleet", &admin).await.status, StatusCode::OK);
    assert_eq!(api(&fleet, &token).await, StatusCode::OK);
    assert_ne!(cookie(action(&fleet, "", login).await), current);
}

#[tokio::test]
async fn failed_session_save_keeps_other_browsers_signed_in_until_retry() {
    let fleet = Fleet::start("session-save-error").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let login = json!({"action":"sign_in", "email":"admin@example.com", "password":PASSWORD});
    let other = cookie(action(&fleet, "", login).await);
    let end = json!({"action":"sign_out_others", "current":PASSWORD});
    let file = fleet.state_dir.join("sessions.json");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert_eq!(
        action(&fleet, &admin, end.clone()).await.status,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    assert_eq!(fleet.get("/api/fleet", &other).await.status, StatusCode::OK);
    std::fs::remove_dir(&file).unwrap();
    assert_eq!(action(&fleet, &admin, end).await.json(), json!({"ended":1}));
    assert_eq!(
        fleet.get("/api/fleet", &other).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn resetting_an_account_revokes_tokens_only_when_the_link_is_used() {
    let fleet = Fleet::start("account-reset").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let tester = cookie(
        action(
            &fleet,
            "",
            accept(&invite(&fleet, &admin, "developer").await),
        )
        .await,
    );
    let create = json!({"action":"token", "name":"Runner", "days":30, "host":false, "write":true});
    let token = action(&fleet, &tester, create).await.json()["token"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(api(&fleet, &token).await, StatusCode::OK);
    let settings = fleet.get("/api/account", &tester).await.json();
    assert!(!settings.to_string().contains(&token));
    assert!(
        !std::fs::read_to_string(fleet.state_dir.join("hub.json"))
            .unwrap()
            .contains(&token)
    );
    let token_id = &settings["tokens"][0]["id"];
    assert_eq!(
        action(&fleet, &admin, json!({"action":"revoke","id":token_id}))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    let changed = cookie(
        action(
            &fleet,
            &tester,
            json!({"action":"password","current":"new password","password":"another password"}),
        )
        .await,
    );
    assert_eq!(
        fleet.get("/api/fleet", &tester).await.status,
        StatusCode::UNAUTHORIZED
    );
    let reset = json!({"action":"reset", "id":settings["profile"]["id"]});
    let stale = action(&fleet, &admin, reset.clone()).await.json();
    let link = action(&fleet, &admin, reset).await.json();
    assert_eq!(
        action(&fleet, "", accept(&stale)).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(api(&fleet, &token).await, StatusCode::OK);
    let reset_cookie = cookie(action(&fleet, "", accept(&link)).await);
    assert_eq!(
        fleet.get("/api/fleet", &changed).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        fleet.get("/api/fleet", &reset_cookie).await.status,
        StatusCode::OK
    );
    assert_eq!(api(&fleet, &token).await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        action(&fleet, "", accept(&link)).await.status,
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn only_admins_can_rescan_and_the_mac_rechecks_both_lists_without_polling() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tether_hub_link::protocol::RuntimeInventory;
    use tether_hub_link::{Connector, ConnectorConfig, DeviceSummary, HostActions, MemberRef};

    #[derive(Default)]
    struct Mac(AtomicUsize);

    #[async_trait::async_trait]
    impl HostActions for Mac {
        fn supports_rescan(&self) -> bool {
            true
        }
        async fn rescan(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn reports_runtimes(&self) -> bool {
            true
        }
        async fn runtimes(&self) -> Option<RuntimeInventory> {
            Some(RuntimeInventory {
                available: vec![format!("Runtime {}", self.0.load(Ordering::SeqCst))],
                missing: vec![],
            })
        }
        async fn devices(&self) -> Vec<DeviceSummary> {
            let name = format!("Phone {}", self.0.load(Ordering::SeqCst));
            StandIn::new(&name).devices.clone()
        }
        async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
            unreachable!()
        }
    }

    let fleet = Fleet::start("admin-rescan").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let page = PageServer::start("studio").await;
    let token = fleet.add_mac("Studio Mac");
    let mut config = ConnectorConfig::new(fleet.origin(), &token, page.address);
    config.device_poll_interval = None;
    config.load_source = None;
    let mac = Arc::new(Mac::default());
    let connector = Connector::start(config, mac.clone()).unwrap();
    let host =
        async |cookie: &str| fleet.get("/api/fleet", cookie).await.json()["hosts"][0].clone();
    let origin = fleet.origin();
    let request = async |cookie: &str, source: &str| {
        fleet
            .send(
                "POST",
                "/api/hosts/studio-mac/rescan",
                &[("cookie", cookie), ("origin", source)],
                "{}",
            )
            .await
            .status
    };
    support::eventually("initial inventory", async || {
        let row = host(&admin).await;
        row["devices"][0]["name"] == "Phone 0" && row["runtimes"]["available"][0] == "Runtime 0"
    })
    .await;
    assert_eq!(host(&admin).await["rescan_after"], 0);
    assert!(host(&viewer).await.get("rescan_after").is_none());
    assert_eq!(request("", &origin).await, StatusCode::UNAUTHORIZED);
    assert_eq!(request(&viewer, &origin).await, StatusCode::FORBIDDEN);
    assert_eq!(
        request(&admin, "https://other.test").await,
        StatusCode::FORBIDDEN
    );
    let (first, second) = tokio::join!(request(&admin, &origin), request(&admin, &origin));
    assert!([first, second].contains(&StatusCode::ACCEPTED));
    assert!([first, second].contains(&StatusCode::TOO_MANY_REQUESTS));
    support::eventually("fresh inventory", async || {
        let row = host(&admin).await;
        row["devices"][0]["name"] == "Phone 1" && row["runtimes"]["available"][0] == "Runtime 1"
    })
    .await;
    assert_eq!(mac.0.load(Ordering::SeqCst), 1);
    assert!(host(&admin).await["rescan_after"].as_u64().unwrap() > 0);
    connector.stop().await;
    support::eventually("Mac disconnected", async || {
        host(&admin).await["connected"] == false
    })
    .await;
    assert_eq!(request(&admin, &origin).await, StatusCode::CONFLICT);
    let _old = fleet.connect(&token, &page, StandIn::new("Old Mac")).await;
    assert!(host(&admin).await.get("rescan_after").is_none());
    assert_eq!(request(&admin, &origin).await, StatusCode::CONFLICT);
}

#[tokio::test]
async fn runtime_inventory_is_bounded_admin_only_and_lives_with_its_connection() {
    let fleet = Fleet::start("account-runtimes").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let page = PageServer::start("studio").await;
    let token = fleet.add_mac("Studio Mac");
    let mut mac = StandIn::new("Test iPhone");
    std::sync::Arc::get_mut(&mut mac).unwrap().runtimes =
        Some(tether_hub_link::protocol::RuntimeInventory {
            available: vec!["🍏".repeat(400); 150],
            missing: vec!["\nAndroid".into(), "   ".into()],
        });
    let connector = fleet.connect(&token, &page, mac).await;
    let host =
        async |cookie: &str| fleet.get("/api/fleet", cookie).await.json()["hosts"][0].clone();
    support::eventually("runtime report arrives", async || {
        host(&admin).await["runtimes"].is_object()
    })
    .await;
    let report = &host(&admin).await["runtimes"];
    assert_eq!(report["available"].as_array().unwrap().len(), 128);
    assert_eq!(report["available"][0], "🍏".repeat(200));
    assert_eq!(report["missing"], json!(["Android"]));
    assert!(host(&viewer).await.get("runtimes").is_none());
    connector.stop().await;
    support::eventually("Mac disconnected", async || {
        host(&admin).await["connected"] == false
    })
    .await;
    assert!(host(&admin).await.get("runtimes").is_none());
    let _old = fleet.connect(&token, &page, StandIn::new("Old Mac")).await;
    assert!(host(&admin).await.get("runtimes").is_none());
}

#[tokio::test]
async fn device_views_survive_restart_and_reject_foreign_or_outdated_edits() {
    let mut fleet = Fleet::start("account-views").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let tester = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let member = fleet.get("/api/fleet", &tester).await.json()["member_id"].clone();
    let filters = json!({"words":"Pixel","version":"Android 16","availability":"free","group":"mac","factor":"phone","favorites":true});
    let mut save = json!({"action":"save_device_view","member":member,"name":"  QA devices  ","filters":filters});
    assert_eq!(
        action(&fleet, &admin, save.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        action(&fleet, &tester, save.clone()).await.status,
        StatusCode::OK
    );
    save["name"] = json!("qa DEVICES");
    assert_eq!(
        action(&fleet, &tester, save.clone()).await.status,
        StatusCode::BAD_REQUEST
    );
    fleet.restart().await;
    let views =
        async |cookie: &str| fleet.get("/api/fleet", cookie).await.json()["device_views"].clone();
    assert_eq!(views(&admin).await, json!([]));
    let first = views(&tester).await;
    assert_eq!(first[0]["name"], "QA devices");
    assert_eq!(first[0]["filters"], filters);
    let mut delete = json!({"action":"delete_device_view","member":member,"id":first[0]["id"]});
    let mut foreign = delete.clone();
    foreign["member"] = fleet.get("/api/fleet", &admin).await.json()["member_id"].clone();
    assert_eq!(
        action(&fleet, &admin, foreign).await.status,
        StatusCode::BAD_REQUEST
    );
    save["replace"] = first[0]["id"].clone();
    save["filters"]["words"] = json!("iPhone");
    assert_eq!(
        action(&fleet, &tester, save.clone()).await.status,
        StatusCode::OK
    );
    assert_eq!(
        action(&fleet, &tester, save).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        action(&fleet, &tester, delete.clone()).await.status,
        StatusCode::BAD_REQUEST
    );
    let current = views(&tester).await;
    assert_eq!(current[0]["filters"]["words"], "iPhone");
    delete["id"] = current[0]["id"].clone();
    assert_eq!(action(&fleet, &tester, delete).await.status, StatusCode::OK);
    assert_eq!(views(&tester).await, json!([]));
}

#[tokio::test]
async fn device_views_bound_names_filters_and_count() {
    let fleet = Fleet::start("account-view-limits").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let member = fleet.get("/api/fleet", &admin).await.json()["member_id"].clone();
    let mut save = json!({"action":"save_device_view","member":member,"name":"Test","filters":{"words":"","version":""}});
    for (key, value) in [
        ("group", json!("unknown")),
        ("availability", json!("all")),
        ("factor", json!("auto")),
        ("factor", json!("constructor")),
        ("favorites", json!("true")),
        ("words", json!("a".repeat(161))),
        ("version", json!("a\nb")),
        ("hidden", json!(true)),
    ] {
        let mut invalid = save.clone();
        invalid["filters"][key] = value;
        assert_eq!(
            action(&fleet, &admin, invalid).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    for index in 0..=20 {
        save["name"] = json!(format!("View {index}"));
        save["filters"]["words"] = json!(format!("Phone {index}"));
        let expected = if index < 20 {
            StatusCode::OK
        } else {
            StatusCode::BAD_REQUEST
        };
        assert_eq!(action(&fleet, &admin, save.clone()).await.status, expected);
        if index == 0 {
            save["name"] = json!("Duplicate filters");
            save["filters"]["favorites"] = json!(false);
            assert_eq!(
                action(&fleet, &admin, save.clone()).await.status,
                StatusCode::BAD_REQUEST
            );
        }
    }
}

#[tokio::test]
async fn bulk_visibility_is_admin_only_and_preserves_device_details() {
    let fleet = Fleet::start("account-set-visibility").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let member = fleet.get("/api/fleet", &admin).await.json()["member_id"].clone();
    let page = PageServer::start("studio").await;
    let first = fleet.add_mac("Lab");
    let second = fleet.add_mac("Studio");
    let _lab = fleet.connect(&first, &page, StandIn::new("Phone")).await;
    let _studio = fleet.connect(&second, &page, StandIn::new("Phone")).await;
    let hosts = async |cookie: &str| fleet.get("/api/fleet", cookie).await.json()["hosts"].clone();
    support::eventually("two connected Macs", async || {
        hosts(&viewer)
            .await
            .as_array()
            .unwrap()
            .iter()
            .all(|host| host["devices"][0]["id"].is_string())
    })
    .await;
    let list = hosts(&viewer).await;
    let devices: serde_json::Map<String, Value> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|host| {
            let id = &host["devices"][0]["id"];
            (host["id"].as_str().unwrap().to_owned(), json!([id, id]))
        })
        .collect();
    assert_eq!(devices.len(), 2);
    let viewer_id = fleet.get("/api/fleet", &viewer).await.json()["member_id"].clone();
    let change = |actor: &Value, devices: Value, hidden: bool| json!({"action":"set_visibility","member":actor,"devices":devices,"hidden":hidden});
    let device = &devices["lab"][0];
    let edit = json!({"action":"device","host":"lab","device":device,"name":"Shared","form_factor":"tablet"});
    assert_eq!(action(&fleet, &admin, edit).await.status, StatusCode::OK);
    let star = json!({"action":"favorite","host":"lab","device":device,"enabled":true});
    assert_eq!(action(&fleet, &viewer, star).await.status, StatusCode::OK);
    for cookie in [&viewer, &admin] {
        assert_eq!(
            action(&fleet, cookie, change(&viewer_id, json!(devices), true))
                .await
                .status,
            StatusCode::FORBIDDEN
        );
    }
    for bad in [
        json!({}),
        json!({"lab":[]}),
        json!({"lab":[device,"bad\nid"]}),
        json!({"lab":[device],"zzz":["none"]}),
    ] {
        assert_eq!(
            action(&fleet, &admin, change(&member, bad, true))
                .await
                .status,
            StatusCode::BAD_REQUEST
        );
    }
    for (index, expected) in [false, true, true, false, false].into_iter().enumerate() {
        if index != 0 {
            assert_eq!(
                action(&fleet, &admin, change(&member, json!(devices), expected))
                    .await
                    .status,
                StatusCode::OK
            );
        }
        let view = hosts(&viewer).await;
        for host in view.as_array().unwrap() {
            let row = &host["devices"][0];
            assert_eq!(row["hidden"].as_bool().unwrap_or_default(), expected);
            if host["id"] == "lab" {
                assert_eq!(row["name"], "Shared");
                assert_eq!(row["form_factor"], "tablet");
                assert_eq!(row["favorite"], true);
            }
        }
    }
}

#[tokio::test]
async fn bulk_favorites_commit_together_only_for_the_signed_in_member() {
    let fleet = Fleet::start("account-set-favorites").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let member = fleet.get("/api/fleet", &viewer).await.json()["member_id"].clone();
    let page = PageServer::start("studio").await;
    let first = fleet.add_mac("Lab");
    let second = fleet.add_mac("Studio");
    let _lab = fleet.connect(&first, &page, StandIn::new("Phone")).await;
    let _studio = fleet.connect(&second, &page, StandIn::new("Phone")).await;
    let hosts = async |cookie: &str| fleet.get("/api/fleet", cookie).await.json()["hosts"].clone();
    support::eventually("two connected Macs", async || {
        hosts(&viewer)
            .await
            .as_array()
            .unwrap()
            .iter()
            .all(|host| host["devices"][0]["id"].is_string())
    })
    .await;
    let list = hosts(&viewer).await;
    let devices: serde_json::Map<String, Value> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|host| {
            let id = &host["devices"][0]["id"];
            (host["id"].as_str().unwrap().to_owned(), json!([id, id]))
        })
        .collect();
    assert_eq!(devices.len(), 2);
    let change = |devices: Value, enabled: bool| json!({"action":"set_favorites","member":member,"devices":devices,"enabled":enabled});
    let add = change(json!(devices), true);
    assert_eq!(
        action(&fleet, &admin, add.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    for invalid in [
        json!({}),
        json!({"lab":[]}),
        json!({"lab":[""]}),
        json!({"lab":["a\nb"]}),
    ] {
        assert_eq!(
            action(&fleet, &viewer, change(invalid, true)).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    for _ in 0..2 {
        assert_eq!(
            action(&fleet, &viewer, add.clone()).await.status,
            StatusCode::OK
        );
    }
    let mut invalid = json!(devices);
    invalid["zzz"] = json!(["unknown"]);
    assert_eq!(
        action(&fleet, &viewer, change(invalid, false)).await.status,
        StatusCode::BAD_REQUEST
    );
    let flags = async |cookie: &str| {
        hosts(cookie)
            .await
            .as_array()
            .unwrap()
            .iter()
            .map(|host| host["devices"][0]["favorite"].as_bool().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(flags(&viewer).await, [true, true]);
    assert_eq!(flags(&admin).await, [false, false]);
    assert_eq!(
        action(&fleet, &viewer, change(json!(devices), false))
            .await
            .status,
        StatusCode::OK
    );
    let ids: Vec<_> = (0..512).map(|index| index.to_string()).collect();
    assert_eq!(
        action(&fleet, &viewer, change(json!({"lab":ids}), true))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        action(&fleet, &viewer, add).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(flags(&viewer).await, [false, false]);
}

#[tokio::test]
async fn favorites_are_personal_and_admin_labels_leave_automation_names_alone() {
    let fleet = Fleet::start("account-favorites").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let tester = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let page = PageServer::start("studio").await;
    let token = fleet.add_mac("Studio Mac");
    let _connection = fleet
        .connect(&token, &page, StandIn::new("Test iPhone"))
        .await;
    let devices = async |cookie: &str| {
        fleet.get("/api/fleet", cookie).await.json()["hosts"][0]["devices"].clone()
    };
    support::eventually("a device is listed", async || {
        !devices(&tester).await[0].is_null()
    })
    .await;
    let device = &devices(&tester).await[0]["id"];
    let favorite =
        json!({"action":"favorite", "host":"studio-mac", "device":device, "enabled":true});
    let edit = json!({"action":"device", "host":"studio-mac", "device":device, "name":"Review phone", "hidden":true});
    assert_eq!(
        action(&fleet, &tester, favorite).await.status,
        StatusCode::OK
    );
    assert_eq!(
        action(&fleet, &tester, edit.clone()).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(action(&fleet, &admin, edit).await.status, StatusCode::OK);
    let listed = devices(&tester).await;
    assert_eq!(listed[0]["name"], "Review phone");
    assert_eq!(listed[0]["originalName"], "Test iPhone");
    assert_eq!(listed[0]["favorite"], true);
    assert_eq!(listed[0]["hidden"], true);
    assert_eq!(devices(&admin).await[0]["favorite"], false);
    let classify = |factor: &str| json!({"action":"device", "host":"studio-mac", "device":device, "form_factor":factor});
    assert_eq!(
        action(&fleet, &tester, classify("tablet")).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        action(&fleet, &admin, classify("unrecognized"))
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    for factor in [
        "phone", "tablet", "watch", "tv", "other", "headset", "foldable",
    ] {
        assert_eq!(
            action(&fleet, &admin, classify(factor)).await.status,
            StatusCode::OK
        );
        let listed = devices(&tester).await;
        assert_eq!(listed[0]["form_factor"], factor);
        assert_eq!(listed[0]["hidden"], true);
        assert_eq!(listed[0]["name"], "Review phone");
    }
    let create = json!({"action":"token", "name":"Checks", "days":7, "host":false, "write":false});
    let secret = action(&fleet, &tester, create).await.json();
    let header = format!("Bearer {}", secret["token"].as_str().unwrap());
    let view = fleet
        .send("GET", "/api/v1/fleet", &[("authorization", &header)], "")
        .await
        .json();
    assert_eq!(view["hosts"][0]["devices"][0]["name"], "Test iPhone");
    assert!(view["hosts"][0]["devices"][0].get("form_factor").is_none());
    let undo =
        json!({"action":"device", "host":"studio-mac", "device":device, "name":"", "hidden":false});
    assert_eq!(action(&fleet, &admin, undo).await.status, StatusCode::OK);
    assert_eq!(devices(&tester).await[0]["name"], "Test iPhone");
    assert_eq!(devices(&tester).await[0]["form_factor"], "foldable");
    assert_eq!(
        action(&fleet, &admin, classify("auto")).await.status,
        StatusCode::OK
    );
    assert!(devices(&tester).await[0].get("form_factor").is_none());
}

#[tokio::test]
async fn failed_sign_ins_for_unknown_addresses_also_back_off() {
    let fleet = Fleet::start("account-throttle").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let login =
        json!({"action":"sign_in","email":"unknown@example.com","password":"incorrect password"});
    for _ in 0..5 {
        assert_eq!(
            action(&fleet, "", login.clone()).await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    let blocked = action(&fleet, "", login).await;
    assert_eq!(blocked.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(
        (1..=30).contains(
            &blocked
                .header("retry-after")
                .unwrap()
                .parse::<u32>()
                .unwrap()
        )
    );
    let token =
        json!({"action":"token", "name":"Office Mac", "days":null, "host":true, "write":false});
    assert_eq!(action(&fleet, &admin, token).await.status, StatusCode::OK);
    tether_hub::admin::remove_host(&fleet.state, "Office Mac").unwrap();
    support::eventually("the token is removed", async || {
        fleet.get("/api/account", &admin).await.json()["tokens"] == json!([])
    })
    .await;
}

#[tokio::test]
async fn demoting_an_admin_revokes_their_connected_mac() {
    let fleet = Fleet::start("account-mac").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let other = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "admin").await)).await);
    let create =
        json!({"action":"token", "name":"Office Mac", "days":null, "host":true, "write":false});
    let secret = action(&fleet, &other, create).await.json();
    let token = secret["token"].as_str().unwrap();
    assert_eq!(api(&fleet, token).await, StatusCode::UNAUTHORIZED);
    let page = PageServer::start("office").await;
    let connection = fleet
        .connect(token, &page, StandIn::new("Test Phone"))
        .await;
    let profile = fleet.get("/api/account", &other).await.json();
    let demote = json!({"action":"role", "role":"qa", "id":profile["profile"]["id"]});
    assert_eq!(action(&fleet, &admin, demote).await.status, StatusCode::OK);
    support::wait_for(&connection, |status| {
        matches!(status, LinkStatus::Rejected { .. })
    })
    .await;
    assert!(
        fleet.get("/api/account", &other).await.json()["tokens"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

// The join page asks, before showing its form, whether a link still works, by sending it with an
// empty password (`checkLink` in web/account.js). That probe must change nothing: no account, no
// link used up, no wait added to anyone's sign-in, however often the page is opened.
#[tokio::test]
async fn the_join_pages_link_check_uses_nothing_up() {
    let fleet = Fleet::start("account-link-check").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let link = invite(&fleet, &admin, "developer").await;
    let secret = link["link"].as_str().unwrap().split_once('#').unwrap().1;
    let probe = json!({"action":"accept", "secret":secret, "name":"", "password":""});
    for _ in 0..12 {
        let answer = action(&fleet, "", probe.clone()).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text());
        assert!(answer.header("set-cookie").is_none());
    }
    assert_eq!(
        pending(&fleet, &admin).await.len(),
        1,
        "the invitation is still pending"
    );
    let members = fleet.get("/api/account", &admin).await.json()["members"].clone();
    assert_eq!(members.as_array().unwrap().len(), 1, "no account was made");
    // The real join still works, and its first sign-in is not held up by the probes.
    let tester = cookie(action(&fleet, "", accept(&link)).await);
    assert!(!tester.is_empty());
    let login = json!({"action":"sign_in","email":"tester@example.com","password":"new password"});
    assert_eq!(action(&fleet, "", login).await.status, StatusCode::OK);
    // A dead link answers 403, which is what the page reads as "used, revoked or expired".
    assert_eq!(
        action(&fleet, "", probe).await.status,
        StatusCode::FORBIDDEN
    );
}

async fn upload_logo(fleet: &Fleet, cookie: &str, mime: &str, body: Vec<u8>) -> Answer {
    fleet
        .send(
            "POST",
            "/api/account/logo",
            &[
                ("origin", &fleet.origin()),
                ("cookie", cookie),
                ("content-type", mime),
            ],
            body,
        )
        .await
}

#[tokio::test]
async fn only_an_admin_can_change_the_workspace_logo_and_a_rejection_preserves_it() {
    let mut fleet = Fleet::start("logo").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let png = include_bytes!("../web/fleet-icon.png").to_vec();
    let settings = fleet.get("/api/account", &admin).await.json();
    assert!(settings["logo"].is_null());
    let name = json!({"action":"workspace","name":"Example team"});
    assert_eq!(action(&fleet, &admin, name).await.status, StatusCode::OK);
    // A valid PNG at the exact limit. Its text chunk belongs to the upload only.
    const LIMIT: usize = 2 * 1024 * 1024;
    let end = png.len() - 12;
    let mut upload = png[..end].to_vec();
    upload.extend_from_slice(&((LIMIT - png.len() - 12) as u32).to_be_bytes());
    upload.extend_from_slice(b"tEXtNote\0");
    upload.resize(LIMIT - 16, b'x');
    let mut checksum = flate2::Crc::new();
    checksum.update(&upload[end + 4..]);
    upload.extend_from_slice(&checksum.sum().to_be_bytes());
    upload.extend_from_slice(&png[end..]);
    assert_eq!(upload.len(), LIMIT);
    let changed = upload_logo(&fleet, &admin, "image/png", upload).await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.text());
    let path = changed.json()["logo"].as_str().unwrap().to_owned();
    assert!(path.starts_with("/api/account/logo/"));
    let shown = fleet.get(&path, &viewer).await;
    assert_eq!(shown.status, StatusCode::OK);
    assert_eq!(shown.header("content-type"), Some("image/png".into()));
    assert_eq!(shown.header("cache-control"), Some("no-store".into()));
    assert!(shown.body.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(shown.body.len() < LIMIT);
    assert_eq!(fleet.get(&path, "").await.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        upload_logo(&fleet, "", "image/png", png.clone())
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        upload_logo(&fleet, &viewer, "image/png", png.clone())
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        action(&fleet, &viewer, json!({"action":"remove_logo"}))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    let other = Fleet::start("another-logo").await;
    let other_admin = cookie(action(&other, "", setup()).await);
    assert_eq!(
        fleet.get(&path, &other_admin).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        other.get(&path, &other_admin).await.status,
        StatusCode::NOT_FOUND
    );
    assert!(other.get("/api/account", &other_admin).await.json()["logo"].is_null());
    let raw = json!({"action":"set_logo", "png":"unverified", "version":"custom"});
    assert_eq!(
        action(&fleet, &admin, raw).await.status,
        StatusCode::BAD_REQUEST
    );
    let different_origin = fleet
        .send(
            "POST",
            "/api/account/logo",
            &[
                ("origin", "https://another.example"),
                ("cookie", &admin),
                ("content-type", "image/png"),
            ],
            png.clone(),
        )
        .await;
    assert_eq!(different_origin.status, StatusCode::FORBIDDEN);
    for (mime, body) in [
        ("image/png", Vec::new()),
        ("image/png", png[..30].to_vec()),
        ("image/jpeg", png.clone()),
        ("image/svg+xml", b"<svg/>".to_vec()),
        ("image/jpeg", vec![0xff, 0xd8, 0xff, 0xd9]),
    ] {
        assert_eq!(
            upload_logo(&fleet, &admin, mime, body).await.status,
            StatusCode::BAD_REQUEST,
            "{mime}"
        );
    }
    for mime in ["image/png", "image/jpeg"] {
        assert_eq!(
            upload_logo(&fleet, &admin, mime, vec![0u8; LIMIT + 1])
                .await
                .status,
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }
    fleet.restart().await;
    for person in [&admin, &viewer] {
        let account = fleet.get("/api/account", person).await.json();
        assert_eq!(account["logo"], path);
        assert_eq!(account["workspace"], "Example team");
        let devices = fleet.get("/api/fleet", person).await.json();
        assert_eq!(devices["logo"], path);
        assert_eq!(fleet.get(&path, person).await.body, shown.body);
    }
    // A JPEG at the exact upload limit is accepted. Fill the image with
    // legal comment segments and make sure none survive conversion.
    let photo = image::RgbImage::from_pixel(240, 120, image::Rgb([40, 120, 220]));
    let mut file = std::io::Cursor::new(Vec::new());
    photo.write_to(&mut file, image::ImageFormat::Jpeg).unwrap();
    let jpeg = file.into_inner();
    let mut upload = jpeg[..2].to_vec();
    let mut remaining = LIMIT - jpeg.len();
    while remaining > 0 {
        let bytes = if remaining > 65004 { 65000 } else { remaining };
        upload.extend_from_slice(&[0xff, 0xfe]);
        upload.extend_from_slice(&((bytes - 2) as u16).to_be_bytes());
        upload.resize(upload.len() + bytes - 4, b'x');
        remaining -= bytes;
    }
    upload.extend_from_slice(&jpeg[2..]);
    assert_eq!(upload.len(), LIMIT);
    let changed = upload_logo(&fleet, &admin, "image/jpeg", upload).await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.text());
    let replacement = changed.json()["logo"].as_str().unwrap().to_owned();
    assert_ne!(replacement, path);
    assert_eq!(
        fleet.get(&path, &viewer).await.status,
        StatusCode::NOT_FOUND
    );
    let icon = fleet.get(&replacement, &viewer).await;
    assert_eq!(icon.status, StatusCode::OK);
    let bitmap = image::load_from_memory_with_format(&icon.body, image::ImageFormat::Png).unwrap();
    assert_eq!((bitmap.width(), bitmap.height()), (96, 48));
    assert!(icon.body.len() < 4096);
    assert_eq!(
        other.get(&replacement, &other_admin).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        action(&fleet, &admin, json!({"action":"remove_logo"}))
            .await
            .status,
        StatusCode::OK
    );
    assert!(fleet.get("/api/account", &admin).await.json()["logo"].is_null());
    assert_eq!(
        fleet.get(&replacement, &admin).await.status,
        StatusCode::NOT_FOUND
    );
}

#[path = "accounts/capture.rs"]
mod capture;
#[path = "accounts/cli_logins.rs"]
mod cli_logins;
#[path = "accounts/email_change.rs"]
mod email_change;
#[path = "accounts/mail.rs"]
mod mail;
#[path = "accounts/picture.rs"]
mod picture;
#[path = "accounts/refusals.rs"]
mod refusals;

#[tokio::test]
async fn a_token_changes_its_owners_favorites_and_views_and_nothing_else_of_the_account() {
    let fleet = Fleet::start("account-token-personal").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let viewer = cookie(action(&fleet, "", accept(&invite(&fleet, &admin, "viewer").await)).await);
    let page = PageServer::start("studio").await;
    let mac = fleet.add_mac("Studio Mac");
    let _connection = fleet
        .connect(&mac, &page, StandIn::new("Test iPhone"))
        .await;
    let listed = async |cookie: &str| fleet.get("/api/fleet", cookie).await.json();
    support::eventually("a device is listed", async || {
        !listed(&viewer).await["hosts"][0]["devices"][0].is_null()
    })
    .await;
    let device = listed(&viewer).await["hosts"][0]["devices"][0]["id"].clone();
    let other = listed(&admin).await["member_id"].clone();
    let create = async |cookie: &str, name: &str, devices: bool, host: bool| {
        let body = json!({"action":"token", "name":name, "days":7, "host":host,
            "write":false, "devices":devices});
        action(&fleet, cookie, body).await.json()
    };
    let view = create(&viewer, "Script", false, false).await;
    let token = view["token"].as_str().unwrap();
    // A script names no origin and holds no cookie.
    let scripted = async |token: &str, body: Value| {
        fleet
            .send(
                "POST",
                "/api/account",
                &[
                    ("authorization", &format!("Bearer {token}")),
                    ("content-type", "application/json"),
                ],
                body.to_string(),
            )
            .await
    };

    let favorite = |enabled: bool| json!({"action":"favorite", "host":"studio-mac", "device":device, "enabled":enabled});
    assert_eq!(scripted(token, favorite(true)).await.status, StatusCode::OK);
    assert_eq!(
        listed(&viewer).await["hosts"][0]["devices"][0]["favorite"],
        true
    );
    assert_eq!(
        listed(&admin).await["hosts"][0]["devices"][0]["favorite"],
        false
    );
    let mut devices = serde_json::Map::new();
    devices.insert("studio-mac".into(), json!([device]));
    let many = json!({"action":"set_favorites", "devices":devices, "enabled":false});
    assert_eq!(scripted(token, many.clone()).await.status, StatusCode::OK);
    assert_eq!(
        listed(&viewer).await["hosts"][0]["devices"][0]["favorite"],
        false
    );

    let filters = json!({"words":"Phone", "version":""});
    let save = json!({"action":"save_device_view", "name":"Phones", "filters":filters});
    let saved = scripted(token, save.clone()).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.text());
    let id = saved.json()["id"].clone();
    assert_eq!(listed(&viewer).await["device_views"][0]["id"], id);

    // Naming somebody else reaches nothing of theirs.
    for mut body in [
        save.clone(),
        many.clone(),
        json!({"action":"delete_device_view", "id":id}),
    ] {
        body["member"] = other.clone();
        assert_eq!(scripted(token, body).await.status, StatusCode::FORBIDDEN);
    }
    assert_eq!(listed(&admin).await["device_views"], json!([]));
    let delete = json!({"action":"delete_device_view", "id":id});
    assert_eq!(scripted(token, delete).await.status, StatusCode::OK);
    assert_eq!(listed(&viewer).await["device_views"], json!([]));

    // Every other action of the account address, from an administrator's token too.
    let admins = create(&admin, "Admin script", false, false).await;
    let admins = admins["token"].as_str().unwrap();
    let password = "new password";
    let others = [
        json!({"action":"setup", "name":"A", "email":"a@example.com", "password":password}),
        json!({"action":"sign_in", "email":"a@example.com", "password":password}),
        json!({"action":"accept", "name":"A", "secret":"none", "password":password}),
        json!({"action":"password", "current":PASSWORD, "password":password}),
        json!({"action":"sign_out_others", "current":PASSWORD}),
        json!({"action":"change_email", "current":password, "email":"c@example.com"}),
        json!({"action":"cancel_email_change"}),
        json!({"action":"confirm_email", "secret":"none"}),
        json!({"action":"approve_email_change", "id":"none"}),
        json!({"action":"refuse_email_change", "id":"none"}),
        json!({"action":"profile", "name":"Changed"}),
        json!({"action":"manual_capture", "member":other, "enabled":true}),
        json!({"action":"set_visibility", "member":other, "devices":devices, "hidden":true}),
        json!({"action":"device", "host":"studio-mac", "device":device, "name":"X", "hidden":true}),
        json!({"action":"workspace", "name":"Changed"}),
        json!({"action":"remove_logo"}),
        json!({"action":"disconnect_grace", "seconds":60}),
        json!({"action":"reset_disconnect_grace"}),
        json!({"action":"invite", "role":"admin", "email":"b@example.com"}),
        json!({"action":"revoke_invitation", "id":"none"}),
        json!({"action":"revoke_reset", "id":"none"}),
        json!({"action":"reset", "id":other}),
        json!({"action":"role", "id":other, "role":"viewer"}),
        json!({"action":"remove", "id":other}),
        json!({"action":"token", "name":"More", "days":7, "host":true, "write":true}),
        json!({"action":"revoke", "id":"none"}),
    ];
    for body in others {
        for token in [token, admins] {
            let answer = scripted(token, body.clone()).await;
            assert_eq!(
                answer.status,
                StatusCode::FORBIDDEN,
                "{body}: {}",
                answer.text()
            );
        }
    }

    // Only a token that can read, and only while it works.
    let host = create(&admin, "Office Mac", false, true).await;
    let host = host["token"].as_str().unwrap();
    assert_eq!(
        scripted(host, favorite(true)).await.status,
        StatusCode::FORBIDDEN
    );
    let tokens = fleet.get("/api/account", &viewer).await.json()["tokens"].clone();
    let revoke = json!({"action":"revoke", "id":tokens[0]["id"]});
    assert_eq!(action(&fleet, &viewer, revoke).await.status, StatusCode::OK);
    assert_eq!(
        scripted(token, favorite(true)).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        listed(&viewer).await["hosts"][0]["devices"][0]["favorite"],
        false
    );
}

#[tokio::test]
async fn an_invitations_role_is_told_before_joining_and_a_dead_one_says_nothing() {
    let fleet = Fleet::start("account-invitation-role").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let link = invite(&fleet, &admin, "qa").await;
    let secret = link["link"].as_str().unwrap().split_once('#').unwrap().1;
    let path = format!("/api/v1/invitations/verify?token={secret}");
    // Asking again changes nothing.
    for _ in 0..2 {
        let answer = fleet.get(&path, "").await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
        assert_eq!(answer.json()["valid"], true);
        assert_eq!(answer.json()["role"], "qa");
        assert!(!answer.text().contains("tester@") && !answer.text().contains("Tester@"));
    }
    assert_eq!(pending(&fleet, &admin).await.len(), 1);
    let unknown = fleet
        .get("/api/v1/invitations/verify?token=never-made", "")
        .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    cookie(action(&fleet, "", accept(&link)).await);
    let used = fleet.get(&path, "").await;
    assert_eq!(used.status, StatusCode::NOT_FOUND);
    assert_eq!(used.text(), unknown.text());
}

#[tokio::test]
async fn previewing_a_personal_link_checks_its_purpose_and_does_not_use_it() {
    let fleet = Fleet::start("account-link-preview").await;
    let admin = cookie(action(&fleet, "", setup()).await);
    let link = invite(&fleet, &admin, "qa").await;
    let check = async |link: &Value, reset: bool| {
        let body = json!({"secret":accept(link)["secret"],"reset":reset});
        let answer = fleet
            .send(
                "POST",
                "/api/account/check-link",
                &[
                    ("origin", &fleet.origin()),
                    ("content-type", "application/json"),
                ],
                body.to_string(),
            )
            .await;
        assert!(answer.header("set-cookie").is_none());
        assert!(!answer.text().to_lowercase().contains("tester@"));
        assert!(!answer.text().contains(body["secret"].as_str().unwrap()));
        answer
    };
    let wrong = check(&link, true).await;
    assert_eq!(wrong.status, StatusCode::FORBIDDEN);
    let preview = check(&link, false).await;
    assert_eq!(preview.status, StatusCode::OK);
    assert_eq!(preview.json()["role"], "qa");
    assert_eq!(check(&link, false).await.json(), preview.json());
    let tester = cookie(action(&fleet, "", accept(&link)).await);
    assert_eq!(check(&link, false).await.text(), wrong.text());
    let id = fleet.get("/api/account", &tester).await.json()["profile"]["id"].clone();
    let reset = action(&fleet, &admin, json!({"action":"reset","id":id}))
        .await
        .json();
    assert_eq!(check(&reset, false).await.text(), wrong.text());
    assert_eq!(
        check(&reset, true).await.json(),
        json!({"valid":true,"role":null,"workspace":null})
    );
    cookie(action(&fleet, "", accept(&reset)).await);
    assert_eq!(check(&reset, true).await.text(), wrong.text());
}
