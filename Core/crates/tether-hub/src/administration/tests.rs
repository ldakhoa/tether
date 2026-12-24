//! Who may ask for what, and what happens to a request whose asker loses the right to it.

use std::collections::HashSet;
use std::path::Path;

use super::*;
use crate::accounts::{self, Error, administrator};
use crate::fleet::lab_tests;
use crate::history::History;
use crate::origin::OriginPolicy;
use crate::settings::Limits;
use crate::store::StateDir;

mod page;

/// A hub with one administrator, whose tokens work.
fn hub(folder: &Path) -> (Arc<Shared>, String) {
    let state = StateDir::open(folder).unwrap();
    let key = accounts::initialize(
        &state,
        "Admin",
        "admin@example.com",
        "correct horse passing",
    )
    .unwrap();
    let shared = Shared::new(
        state,
        History::open(folder, crate::fleet::now()).unwrap(),
        OriginPolicy::new(None),
        HashSet::new(),
        None,
        crate::fleet::FleetRules::default(),
    )
    .unwrap();
    allow_tokens(&shared, true);
    (Arc::new(shared), key)
}

fn allow_tokens(shared: &Shared, admin_tokens: bool) {
    shared.set_limits(Limits {
        admin_tokens,
        ..Limits::default()
    });
}

/// Makes an administrator token and returns who asks with it.
fn with_token(shared: &Shared) -> By {
    let made = shared
        .state
        .update(|fleet| {
            let owner = fleet.team.administrator_named(Some("admin@example.com"))?;
            fleet
                .team
                .add_administrator_token(&owner, "Night shift", &json!(30))
        })
        .unwrap();
    By::Token {
        hash: administrator::hash_of(&made.secret).unwrap(),
        id: made.id,
    }
}

/// Changes the accounts as they are stored.
fn edit(shared: &Shared, change: impl Fn(&mut Value)) {
    shared
        .state
        .update(|fleet| {
            let mut team = serde_json::to_value(&fleet.team).unwrap();
            change(&mut team);
            fleet.team = serde_json::from_value(team).unwrap();
            Ok::<_, Error>(())
        })
        .unwrap();
}

fn demote(shared: &Shared) {
    edit(shared, |team| {
        team["people"][0]["role"] = json!("developer")
    });
}

fn token_ids(shared: &Shared) -> Vec<String> {
    shared.refresh();
    let tokens = shared.fleet().team.listed_tokens();
    tokens.into_iter().map(|token| token.id).collect()
}

/// Adds a token as the page makes it, `days` ago.
fn add_token(shared: &Shared, id: &str, host: Option<&str>, days: i64) {
    let created = crate::fleet::now() - days * 86_400;
    edit(shared, |team| {
        let token = json!({"id": id, "name": id, "created": created, "hash": format!("hash-{id}"),
            "host": host, "write": false, "devices": true, "expires": null});
        team["people"][0]["tokens"]
            .as_array_mut()
            .unwrap()
            .push(token);
    });
}

#[test]
fn a_request_that_is_not_named_is_refused() {
    let named = [
        (Method::GET, "status", Action::Status),
        (Method::GET, "settings", Action::Settings),
        (Method::GET, "holds", Action::Holds),
        (Method::POST, "holds/release", Action::Release),
        (
            Method::GET,
            "releases/a%2Fb+c",
            Action::Released("a/b+c".into()),
        ),
        (Method::GET, "hosts", Action::Hosts),
        (Method::GET, "pools", Action::Pools),
        (
            Method::POST,
            "hosts/studio-mac/drain",
            Action::Drain {
                host: "studio-mac".into(),
                drain: true,
            },
        ),
        (
            Method::POST,
            "hosts/Studio%20%26%20Mac/resume",
            Action::Drain {
                host: "Studio & Mac".into(),
                drain: false,
            },
        ),
        (Method::GET, "devices", Action::Devices),
        (
            Method::GET,
            "devices/studio-mac%2FTest%20iPhone/tags",
            Action::Tags("studio-mac/Test iPhone".into()),
        ),
        (Method::PUT, "devices/d1/tags", Action::Tag("d1".into())),
        (Method::GET, "tokens", Action::Tokens),
        (Method::POST, "tokens/revoke", Action::Revoke),
        (Method::POST, "tokens", Action::Create),
        (Method::GET, "events/stream", Action::Follow),
        (Method::GET, "logs", Action::Logs),
        (Method::POST, "accounts/email", Action::ChangeEmail),
        (Method::GET, "baselines", Action::Baselines),
        (
            Method::POST,
            "hosts/Studio%20Mac/baselines/remove",
            Action::RemoveBaseline("Studio Mac".into()),
        ),
        (Method::PATCH, "settings", Action::Set),
        (Method::POST, "hosts", Action::AddHost),
        (Method::POST, "hosts/update", Action::UpdateHosts),
        (
            Method::GET,
            "hosts/updates/latest",
            Action::HostUpdate("latest".into()),
        ),
        (Method::GET, "invites", Action::Invites),
        (Method::POST, "invites", Action::AddInvite),
        (
            Method::DELETE,
            "invites/Test%20guests",
            Action::RemoveInvite("Test guests".into()),
        ),
        (Method::GET, "alerts", Action::Alerts),
        (Method::PUT, "alerts/ops", Action::SetAlert("ops".into())),
        (
            Method::DELETE,
            "alerts/ops",
            Action::RemoveAlert("ops".into()),
        ),
        (
            Method::POST,
            "alerts/ops/test",
            Action::TestAlert("ops".into()),
        ),
        (Method::GET, "launch-defaults", Action::LaunchDefaults),
        (
            Method::PUT,
            "launch-defaults/com.example.notes",
            Action::SetLaunchDefaults("com.example.notes".into()),
        ),
        (
            Method::DELETE,
            "launch-defaults/com.example.notes",
            Action::RemoveLaunchDefaults("com.example.notes".into()),
        ),
        (Method::GET, "device-pools", Action::DevicePools),
        (Method::PUT, "device-pools", Action::SetDevicePools),
        (Method::GET, "sign-in-links", Action::SignInLinks),
        (Method::POST, "sign-in-links", Action::LinkSignIn),
        (Method::DELETE, "sign-in-links", Action::UnlinkSignIn),
        (Method::GET, "access", Action::Access),
    ];
    for (method, path, action) in named {
        // The event history joins the uses that only read, and no other.
        assert_eq!(only_reads(action.word()), method == Method::GET, "{path}");
        assert_eq!(
            Action::parse(&method, path),
            Some(action),
            "{method} {path}"
        );
    }
    for (method, path) in [
        (Method::POST, "status"),
        (Method::POST, "settings"),
        (Method::PUT, "settings"),
        (Method::GET, "hosts/update"),
        (Method::GET, "hosts/updates"),
        (Method::POST, "alerts"),
        (Method::GET, "alerts/ops"),
        (Method::GET, "alerts/ops/test"),
        (Method::PATCH, "launch-defaults"),
        (Method::DELETE, "device-pools"),
        (Method::PATCH, "device-pools"),
        (Method::PUT, "sign-in-links"),
        (Method::PUT, "access"),
        (Method::GET, "holds/release"),
        (Method::PUT, "holds/release"),
        (Method::DELETE, "tokens"),
        (Method::PUT, "devices"),
        (Method::POST, "devices/d1/tags"),
        (Method::DELETE, "devices/d1/tags"),
        (Method::PUT, "devices/studio-mac/d1/tags"),
        (Method::GET, "devices/d1"),
        (Method::GET, "hosts/studio-mac/drain"),
        (Method::POST, "hosts/studio-mac/remove"),
        (Method::POST, "hosts/studio-mac"),
        (Method::GET, "status/"),
        (Method::GET, "people"),
        (Method::GET, "events"),
        (Method::POST, "events/stream"),
        (Method::POST, "logs"),
        (Method::GET, "accounts/email"),
        (Method::POST, "accounts"),
        (Method::POST, "baselines"),
        (Method::GET, "hosts/studio-mac/baselines"),
        (Method::GET, "hosts/studio-mac/baselines/remove"),
        (Method::POST, "baselines/shop@1/remove"),
        (Method::GET, ""),
    ] {
        assert_eq!(Action::parse(&method, path), None, "{method} {path}");
    }
}

#[tokio::test]
async fn an_administrator_token_makes_no_token() {
    let folder = tempfile::tempdir().unwrap();
    let (shared, _) = hub(folder.path());
    let by = with_token(&shared);
    assert!(admit(&shared, &by, &Action::Tokens).is_ok());
    let body = json!({"name": "Another", "days": 1});
    let (status, _) = admit(&shared, &by, &Action::Create).unwrap_err();
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Not even where the first check was left out.
    let (status, answer) = run(&shared, &by, Action::Create, false, Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(token_ids(&shared).len(), 1);

    let (status, made) = run(&shared, &By::Local, Action::Create, false, Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(token_ids(&shared).len(), 2);
}

#[tokio::test]
async fn an_address_changes_on_the_hubs_computer_and_from_nowhere_else() {
    let folder = tempfile::tempdir().unwrap();
    let (shared, key) = hub(folder.path());
    let cookie = shared.open_session(key, accounts::LIFETIME, 20);
    let body = json!({"old": "Admin@example.com", "new": "owner@example.com"});
    let person = By::Person(shared.member(&cookie).unwrap());
    let token = with_token(&shared);
    for by in [&person, &token] {
        let change = Action::ChangeEmail;
        let (status, answer) = run(&shared, by, change, false, Some(body.clone())).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
    }
    assert!(admit(&shared, &token, &Action::ChangeEmail).is_err());
    for wrong in [
        json!({}),
        json!({"old": "admin@example.com"}),
        json!({"old": "nobody@example.com", "new": "owner@example.com"}),
        json!({"old": "admin@example.com", "new": "not an address"}),
        json!({"old": "admin@example.com", "new": "ADMIN@example.com"}),
        json!({"old": "admin@example.com", "new": "owner@example.com", "force": true}),
    ] {
        let local = By::Local;
        let (status, answer) = run(&shared, &local, Action::ChangeEmail, false, Some(wrong)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    }
    assert!(shared.member(&cookie).is_some());

    let local = By::Local;
    let (status, answer) = run(&shared, &local, Action::ChangeEmail, true, Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["ended"], 1);
    assert!(answer["text"].as_str().unwrap().contains("Admin"));
    assert!(shared.member(&cookie).is_none(), "the old session is over");
    assert_eq!(token_ids(&shared).len(), 1, "tokens stay");
    let named = |email| shared.fleet().team.administrator_named(Some(email));
    assert!(named("owner@example.com").is_ok());
    assert!(named("admin@example.com").is_err());
}

#[tokio::test]
async fn the_hubs_computer_makes_a_token_of_each_kind_with_the_pages_checks() {
    let folder = tempfile::tempdir().unwrap();
    let mac = "0123456789012345678901";
    let pools = json!({"pools": [{"mac": mac, "mode": "shared", "tokens": []}],
        "names": {"ci": [mac]}});
    std::fs::write(folder.path().join("device-pools.json"), pools.to_string()).unwrap();
    let (shared, _) = hub(folder.path());
    let ask = |kind: &str, more: Value| {
        let mut body = json!({"kind": kind, "name": kind, "person": "admin@example.com"});
        for (field, value) in more.as_object().unwrap() {
            body[field.as_str()] = value.clone();
        }
        body
    };
    let create =
        async |by: &By, body: Value| run(&shared, by, Action::Create, false, Some(body)).await;

    // The kinds, whether administrator tokens are on or not.
    allow_tokens(&shared, false);
    for kind in ["view", "build", "device"] {
        let (status, made) = create(&By::Local, ask(kind, json!({"days": 30}))).await;
        assert_eq!(status, StatusCode::OK, "{made}");
        assert!(made["token"].as_str().unwrap().starts_with("thub_api_"));
        assert_eq!(made["kind"], kind);
    }
    let listed = shared.fleet().team.listed_tokens();
    let of = |name: &str| {
        listed
            .iter()
            .find(|token| token.label == name)
            .unwrap()
            .kind
    };
    assert_eq!(
        [of("view"), of("build"), of("device")],
        ["read", "builds", "devices"]
    );

    // A device token with a pool is told the rows that take it.
    let (status, made) = create(&By::Local, ask("device", json!({"pool": "ci"}))).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["pool"], json!({"name": "ci", "macs": [mac]}));

    let count = token_ids(&shared).len();
    for (body, status) in [
        (ask("view", json!({"pool": "ci"})), StatusCode::BAD_REQUEST),
        (
            ask("device", json!({"pool": "other"})),
            StatusCode::NOT_FOUND,
        ),
        (ask("view", json!({"days": 366})), StatusCode::BAD_REQUEST),
        (
            ask("view", json!({"person": "nobody@example.com"})),
            StatusCode::BAD_REQUEST,
        ),
        (ask("host", json!({})), StatusCode::BAD_REQUEST),
    ] {
        let (answered, answer) = create(&By::Local, body.clone()).await;
        assert_eq!(answered, status, "{body} {answer}");
    }
    // Nobody but the hub's own computer, an administrator token and the page included.
    allow_tokens(&shared, true);
    let token = with_token(&shared);
    let (status, answer) = create(&token, ask("view", json!({}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    // The person's role decides, as on the page.
    edit(&shared, |team| team["people"][0]["role"] = json!("viewer"));
    let (status, answer) = create(&By::Local, ask("device", json!({}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(token_ids(&shared).len(), count + 1);
}

#[tokio::test]
async fn whoever_loses_the_right_while_a_request_runs_changes_nothing_more() {
    let folder = tempfile::tempdir().unwrap();
    let (shared, key) = hub(folder.path());
    let cookie = shared.open_session(key, accounts::LIFETIME, 4);
    let person = By::Person(shared.member(&cookie).unwrap());
    let token = with_token(&shared);
    add_token(&shared, "reports", None, 0);
    let before = token_ids(&shared);
    let body = json!({"tokens": ["reports"]});
    assert!(admit(&shared, &person, &Action::Revoke).is_ok());
    assert!(admit(&shared, &token, &Action::Revoke).is_ok());
    // The role goes while the body still arrives.
    demote(&shared);
    for by in [&person, &token] {
        let (status, answer) = run(&shared, by, Action::Revoke, false, Some(body.clone())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        // Or after that, when the change waits for the file.
        let (status, answer) = tokens::revoke(&shared, by, &body, false).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(
            run(&shared, by, Action::Status, false, None).await.0,
            StatusCode::FORBIDDEN
        );
    }
    let create = json!({"name": "Another", "days": 1});
    let (status, _) = tokens::create(&shared, &person, &create, false).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(token_ids(&shared), before);
}

#[tokio::test]
async fn turning_the_setting_off_stops_a_token_at_once_and_makes_no_more() {
    let folder = tempfile::tempdir().unwrap();
    let (shared, _) = hub(folder.path());
    let by = with_token(&shared);
    assert!(by.allowed(&shared));
    allow_tokens(&shared, false);
    assert!(!by.allowed(&shared));
    assert_eq!(
        admit(&shared, &by, &Action::Status).unwrap_err().0,
        StatusCode::FORBIDDEN
    );
    let body = json!({"name": "Another", "days": 1});
    let (status, answer) = run(&shared, &By::Local, Action::Create, false, Some(body)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    // The token is still listed, so that it can be revoked, and works again with the setting.
    assert_eq!(token_ids(&shared).len(), 1);
    allow_tokens(&shared, true);
    assert!(by.allowed(&shared));
}

#[tokio::test]
async fn unused_tokens_go_together_and_a_macs_token_only_by_its_id() {
    let folder = tempfile::tempdir().unwrap();
    let (shared, _) = hub(folder.path());
    add_token(&shared, "old", None, 100);
    add_token(&shared, "older", None, 200);
    add_token(&shared, "new", None, 1);
    add_token(&shared, "mac", Some("studio-mac"), 100);
    // The hub counts only since it keeps uses, so an old token's last use has to be known.
    for (id, days) in [("old", 100), ("older", 200)] {
        (shared.token_uses).note(id, crate::fleet::now() - days * 86_400);
    }
    shared.refresh();
    let revoke =
        async |body: Value| run(&shared, &By::Local, Action::Revoke, true, Some(body)).await;

    let (status, answer) = revoke(json!({"unused_for": "90d"})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["code"], "confirmation_needed");
    assert_eq!(answer["matches"].as_array().unwrap().len(), 2);
    assert_eq!(token_ids(&shared).len(), 4);
    let (status, answer) = revoke(json!({"unused_for": "90d", "yes": true})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(
        answer["text"].as_str().unwrap().contains("Revoked old, "),
        "{answer}"
    );
    assert_eq!(token_ids(&shared), ["new", "mac"]);

    // One alone needs no question, and an unknown one revokes nothing.
    let (status, _) = revoke(json!({"tokens": ["new", "none"], "yes": true})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // An administrator token cannot take a Mac out of the fleet.
    let by = with_token(&shared);
    let mac = json!({"tokens": ["mac"]});
    let (status, _) = run(&shared, &by, Action::Revoke, false, Some(mac.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(token_ids(&shared).len(), 3);
    assert_eq!(revoke(mac).await.0, StatusCode::OK);
    assert_eq!(revoke(json!({"tokens": ["new"]})).await.0, StatusCode::OK);
    assert_eq!(token_ids(&shared).len(), 1);
}

#[tokio::test]
async fn a_body_that_is_misread_changes_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let (shared, _) = hub(folder.path());
    add_token(&shared, "a", None, 0);
    for (action, body) in [
        (Action::Revoke, None),
        (Action::Revoke, Some(json!([]))),
        (Action::Revoke, Some(json!({}))),
        (Action::Revoke, Some(json!({"tokens": []}))),
        (
            Action::Revoke,
            Some(json!({"tokens": ["a"], "person": "b"})),
        ),
        (Action::Revoke, Some(json!({"tokens": ["a"], "yes": "no"}))),
        (
            Action::Revoke,
            Some(json!({"tokens": ["a"], "unused": "90d"})),
        ),
        (Action::Revoke, Some(json!({"unused_for": "soon"}))),
        (Action::Release, None),
        (
            Action::Release,
            Some(json!({"all": true, "reason": "x".repeat(201)})),
        ),
        (Action::Create, Some(json!({"name": "Long", "days": 91}))),
        (Action::Create, Some(json!({"name": "Endless"}))),
    ] {
        let said = format!("{action:?} {body:?}");
        let (status, answer) = run(&shared, &By::Local, action, false, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{said}: {answer}");
    }
    assert_eq!(token_ids(&shared), ["a"]);
    assert!(in_words(Some("format=xml")).is_err());
    assert!(in_words(Some("format=text&x=1")).is_err());
}

/// The id of the test Mac's simulator.
const SIMULATOR: &str = "00000000-0000-0000-0000-00000000A001";

fn simulator(id: &str, name: &str) -> tether_hub_link::DeviceSummary {
    tether_hub_link::DeviceSummary {
        name: name.into(),
        ..lab_tests::row(id, "simulator", None)
    }
}

async fn tag(shared: &Arc<Shared>, by: &By, device: &str, tags: Value) -> Answer {
    let body = Some(json!({"tags": tags}));
    run(shared, by, Action::Tag(device.into()), true, body).await
}

#[tokio::test]
async fn a_device_is_named_by_its_session_its_mac_or_alone_while_that_is_enough() {
    let mut hub = lab_tests::lab_hub(None);
    let shared = hub.shared.clone();
    shared
        .state
        .update(|fleet| {
            let mut other = fleet.hosts[0].clone();
            (other.id, other.name) = ("attic".into(), "Attic Mac".into());
            other.token_hash = "another".into();
            fleet.hosts.push(other);
            Ok::<_, std::io::Error>(())
        })
        .unwrap();
    shared.refresh();
    let features = lab_tests::lab_features;
    let first = vec![
        simulator("Pixel_9", "Twin"),
        simulator(SIMULATOR, "Test iPhone"),
        // It cannot stand in for the other Mac's device.
        simulator("odd", "attic/Pixel_9"),
    ];
    let _lab = lab_tests::connect(&hub, features(), first);
    hub.mac = "attic".into();
    let _attic = lab_tests::connect(&hub, features(), vec![simulator("Pixel_9", "Twin")]);

    let session = crate::secrets::hash(&format!("fleet-device:lab/{SIMULATOR}"));
    for name in [
        session.as_str(),
        SIMULATOR,
        "Test iPhone",
        &format!("lab/{SIMULATOR}"),
        "lab/Test iPhone",
    ] {
        let (status, answer) = tag(&shared, &By::Local, name, json!(["gpu"])).await;
        assert_eq!(status, StatusCode::OK, "{name}: {answer}");
        assert_eq!(
            (&answer["host"], &answer["device"], &answer["session"]),
            (&json!("lab"), &json!(SIMULATOR), &json!(session))
        );
        assert_eq!(answer["hub_tags"], json!(["gpu"]));
        let (status, answer) = tag(&shared, &By::Local, name, json!([])).await;
        assert_eq!(status, StatusCode::OK, "{name}: {answer}");
        assert_eq!(answer["hub_tags"], json!([]));
    }
    for name in ["Pixel_9", "Twin"] {
        let (status, answer) = tag(&shared, &By::Local, name, json!(["gpu"])).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(
            answer["matches"],
            json!(["lab/Pixel_9  Twin", "attic/Pixel_9  Twin"])
        );
        assert_eq!(answer["code"], Value::Null, "yes does not help");
    }
    for name in ["attic/Pixel_9", "Attic Mac/Twin"] {
        let (status, answer) = tag(&shared, &By::Local, name, json!(["gpu"])).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["host"], "attic", "{answer}");
    }
    for name in ["none", "none/Pixel_9", "lab/No such name", "lab/", ""] {
        let (status, answer) = tag(&shared, &By::Local, name, json!(["gpu"])).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{name}: {answer}");
    }
}

#[tokio::test]
async fn a_device_the_hub_has_not_seen_takes_tags_and_the_answer_says_so() {
    let hub = lab_tests::lab_hub(None);
    let shared = &hub.shared;
    let later = format!("lab/{SIMULATOR}");
    let read = async || run(shared, &By::Local, Action::Tags(later.clone()), true, None).await;
    assert_eq!(read().await.0, StatusCode::NOT_FOUND);
    // There is nothing to take off either.
    let (status, _) = tag(shared, &By::Local, &later, json!([])).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, answer) = tag(shared, &By::Local, &later, json!(["gpu"])).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["state"], "unseen");
    let text = answer["text"].as_str().unwrap();
    assert!(text.contains("has not seen this device"), "{text}");
    let _mac = lab_tests::connect(
        &hub,
        lab_tests::lab_features(),
        vec![simulator(SIMULATOR, "Test iPhone")],
    );
    let (_, answer) = read().await;
    assert_eq!(
        (&answer["state"], &answer["hub_tags"], &answer["applies"]),
        (&json!("listed"), &json!(["gpu"]), &json!(true))
    );
    let (_, list) = run(shared, &By::Local, Action::Devices, true, None).await;
    assert_eq!(list["devices"].as_array().unwrap().len(), 1);
    let text = list["text"].as_str().unwrap();
    assert!(
        text.contains("Test iPhone") && text.contains("gpu"),
        "{text}"
    );
}

#[tokio::test]
async fn tags_have_limits_and_a_refused_change_changes_nothing() {
    use crate::device_tags::MAX_TAGGED;
    use tether_hub_link::mac::MAX_TAGS;
    let hub = lab_tests::lab_hub(None);
    let shared = &hub.shared;
    let many = |count: usize| -> Vec<String> { (0..count).map(|n| format!("t{n}")).collect() };
    let device = format!("lab/{SIMULATOR}");
    let (status, answer) = tag(shared, &By::Local, &device, json!(many(MAX_TAGS))).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let stored = shared.state.load().unwrap();
    for body in [
        None,
        Some(json!([])),
        Some(json!({})),
        Some(json!({"tags": null})),
        Some(json!({"tags": "ci"})),
        Some(json!({"tags": [1]})),
        Some(json!({"tags": ["ci"], "yes": true})),
        Some(json!({"tags": ["Not a tag"]})),
        Some(json!({"tags": ["none"]})),
        Some(json!({"tags": ["ci", "ci"]})),
        Some(json!({"tags": many(MAX_TAGS + 1)})),
    ] {
        let said = format!("{body:?}");
        let action = Action::Tag(device.clone());
        let (status, answer) = run(shared, &By::Local, action, false, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{said}: {answer}");
    }
    assert_eq!(shared.state.load().unwrap(), stored);

    shared
        .state
        .update(|fleet| {
            let tags = &mut fleet.hosts[0].device_tags;
            let one = tags[SIMULATOR].clone();
            tags.extend((1..MAX_TAGGED).map(|n| (format!("device-{n}"), one.clone())));
            Ok::<_, std::io::Error>(())
        })
        .unwrap();
    let (status, answer) = tag(shared, &By::Local, "lab/one-more", json!(["ci"])).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    // One that has some can still be changed, and one that is cleared makes room.
    let (status, _) = tag(shared, &By::Local, &device, json!(["ci"])).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = tag(shared, &By::Local, "lab/device-1", json!([])).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = tag(shared, &By::Local, "lab/one-more", json!(["ci"])).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn whoever_loses_the_right_gives_no_tags_any_more() {
    let folder = tempfile::tempdir().unwrap();
    let (shared, _) = hub(folder.path());
    crate::admin::add_host(&shared.state, "Studio Mac").unwrap();
    let by = with_token(&shared);
    assert!(admit(&shared, &by, &Action::Tag("d1".into())).is_ok());
    let (status, answer) = tag(&shared, &by, "studio-mac/d1", json!(["ci"])).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    demote(&shared);
    let (status, _) = tag(&shared, &by, "studio-mac/d1", json!(["other"])).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Or after that, when the change waits for the file.
    let body = json!({"tags": ["other"]});
    let (status, _) = devices::tag(&shared, &by, "studio-mac/d1", &body, false).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, now) = tag_list(&shared).await;
    assert_eq!(now["devices"][0]["hub_tags"], json!(["ci"]));
    // The history has who, which device, how many and which tags.
    let kept: Vec<_> = (shared.notices.events.kept().into_iter())
        .filter(|(event, ..)| *event == Event::AdminDeviceTagged)
        .map(|(_, _, detail)| detail)
        .collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].actor.as_deref(), by.actor());
    assert_eq!(kept[0].device.as_deref(), Some("d1"));
    assert_eq!((kept[0].number, &kept[0].reason), (Some(1), &None));
    assert_eq!(kept[0].more.added, ["ci"]);
    assert!(kept[0].more.removed.is_empty());
}

async fn tag_list(shared: &Arc<Shared>) -> Answer {
    run(shared, &By::Local, Action::Devices, false, None).await
}

#[tokio::test]
async fn a_device_made_for_one_use_takes_its_tags_from_its_mac() {
    let hub = lab_tests::lab_hub(None);
    let features = crate::fleet::HostFeatures {
        single_use: true,
        ..lab_tests::lab_features()
    };
    let _mac = lab_tests::connect(&hub, features, vec![simulator(SIMULATOR, "Test iPhone")]);
    let (status, answer) = tag(&hub.shared, &By::Local, SIMULATOR, json!(["ci"])).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert!(answer["error"].as_str().unwrap().contains("its Mac"));
}
