//! The files of the hub's operator that the fleet page changes: alerts, launch defaults, device
//! pools and the sign-ins linked to accounts. And the address, which it only shows.

use super::*;

/// What the hub recorded so far, as text.
fn recorded(page: &Page) -> String {
    format!("{:?}", page.changes())
}

// MARK: Alerts

#[tokio::test]
async fn an_address_and_a_secret_go_in_and_never_come_out() {
    let page = Page::open();
    page.furnish();
    let kept = page.stored("alerts.json")["destinations"][0].clone();
    let set = async |body: Value| {
        let action = Action::SetAlert("ops".into());
        page.change(Action::Alerts, action, body).await
    };
    let (status, view) = set(json!({"type": "webhook", "events": ["mac.offline"],
        "url": "https://alerts.example.com/private-path", "secret": "a-secret-of-its-own"}))
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let ops = |view: &Value| view["destinations"][1].clone();
    assert_eq!(
        ops(&view),
        json!({"name": "ops", "type": "webhook", "events": ["mac.offline"], "private": false,
            "url": "set", "secret": "set", "state": "unused", "last_error": null,
            "last_delivered": null})
    );
    for private in ["alerts.example.com", "private-path", "a-secret-of-its-own"] {
        assert!(!view.to_string().contains(private), "{private}");
        assert!(!recorded(&page).contains(private), "{private}");
    }
    // The hub signs with it, and what was there is as it was.
    let config = crate::alerts::load(page.folder.path()).unwrap();
    assert!(config.named("ops").unwrap().signed());
    assert_eq!(page.stored("alerts.json")["destinations"][0], kept);

    // What is left out stays.
    let (status, view) = set(json!({"type": "webhook", "events": ["disk.low"]})).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(ops(&view)["events"], json!(["disk.low"]));
    let stored = page.stored("alerts.json")["destinations"][1].clone();
    assert_eq!(stored["url"], "https://alerts.example.com/private-path");
    assert_eq!(stored["secret"], "a-secret-of-its-own");
    // Null takes the secret away.
    let (_, view) = set(json!({"type": "webhook", "events": ["disk.low"], "secret": null})).await;
    assert_eq!(ops(&view)["secret"], "not set");

    let remove = |name: &str| Action::RemoveAlert(name.into());
    let (status, _) = page
        .change(Action::Alerts, remove("others"), json!({}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, view) = page.change(Action::Alerts, remove("ops"), json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["destinations"].as_array().unwrap().len(), 1);
    let words: Vec<_> = (page.changes().into_iter())
        .map(|(word, keys, _)| format!("{word} {}", keys.join(" ")))
        .collect();
    assert_eq!(
        words,
        [
            "alert-set ops",
            "alert-set ops",
            "alert-set ops",
            "alert-remove ops"
        ]
    );
}

/// The page must not become a way into the network behind the hub.
#[tokio::test]
async fn alerts_into_the_hubs_own_network_are_for_its_operator() {
    let page = Page::open();
    page.write("own-secret", "from-a-file");
    page.write(
        "alerts.json",
        &json!({"destinations": [
            {"name": "inner", "type": "webhook", "events": ["*"], "private": true,
                "url": "https://inner.example.com/in"},
            {"name": "signed", "type": "webhook", "events": ["*"],
                "url": "https://signed.example.com/in", "secret_file": "own-secret"},
        ]})
        .to_string(),
    );
    let set = async |name: &str, body: Value| {
        let mut whole = json!({"type": "webhook", "events": ["mac.offline"]});
        for (field, value) in body.as_object().unwrap() {
            whole[field] = value.clone();
        }
        page.change(Action::Alerts, Action::SetAlert(name.into()), whole)
            .await
    };
    let before = page.files();
    let elsewhere = "https://elsewhere.example.com/in";
    for (name, body) in [
        ("ops", json!({"url": elsewhere, "private": true})),
        ("ops", json!({"url": elsewhere, "private": false})),
        (
            "ops",
            json!({"url": elsewhere, "secret_file": "/etc/passwd"}),
        ),
        ("inner", json!({"url": elsewhere})),
        ("inner", json!({"type": "slack"})),
        ("signed", json!({"secret": "another"})),
        ("signed", json!({"secret": null})),
        ("signed", json!({"type": "slack", "url": elsewhere})),
    ] {
        let (status, answer) = set(name, body.clone()).await;
        assert_eq!(
            (status, code(&answer)),
            (StatusCode::CONFLICT, "local_only"),
            "{name} {body}: {answer}"
        );
    }
    // A name that leads inside, and one that leads nowhere, get the same sentence.
    page.names.inside.store(true, Ordering::SeqCst);
    let (status, answer) = set("ops", json!({"url": elsewhere})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    let sentence = answer["error"].as_str().unwrap();
    assert!(sentence.contains("no public address"), "{sentence}");
    assert!(!sentence.contains("10.0.0.7"), "{sentence}");
    page.names.inside.store(false, Ordering::SeqCst);
    for wrong in [
        "http://elsewhere.example.com/in",
        "https://somebody:password@elsewhere.example.com/in",
        "file:///etc/passwd",
        "https:///in",
        "elsewhere",
    ] {
        let (status, answer) = set("ops", json!({"url": wrong})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}: {answer}");
        assert!(!answer.to_string().contains("password"), "{answer}");
    }
    assert_eq!(page.files(), before);

    // What they are told can be changed, and the rest of the entry stays.
    for (name, field) in [("inner", "private"), ("signed", "secret_file")] {
        let (status, answer) = set(name, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let entries = page.stored("alerts.json")["destinations"].clone();
        let entry = (entries.as_array().unwrap().iter())
            .find(|entry| entry["name"] == name)
            .unwrap();
        assert!(!entry[field].is_null(), "{entry}");
        assert_eq!(entry["events"], json!(["mac.offline"]));
    }
    let view = page.read(Action::Alerts).await;
    assert_eq!(view["destinations"][0]["private"], true);
    assert_eq!(view["destinations"][1]["secret"], "local_only");
    assert!(!view.to_string().contains("own-secret"), "{view}");

    // A name that was public when it was given and leads inside later gets nothing.
    let (status, _) = set("ops", json!({"url": elsewhere})).await;
    assert_eq!(status, StatusCode::OK);
    page.names.inside.store(true, Ordering::SeqCst);
    let test = Action::TestAlert("ops".into());
    let (status, answer) = page.ask(&page.by, test, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["delivered"], false);
    assert_eq!(answer["result"], "private-address");
}

#[tokio::test]
async fn a_destination_the_hub_would_not_take_is_not_saved() {
    let page = Page::open();
    page.furnish();
    let before = page.files();
    let url = "https://alerts.example.com/in";
    let long = "s".repeat(513);
    for (name, body) in [
        ("ops", json!({"type": "webhook", "events": ["mac.offline"]})),
        ("ops", json!({"type": "webhook", "events": [], "url": url})),
        (
            "ops",
            json!({"type": "webhook", "events": ["mac.eaten"], "url": url}),
        ),
        ("ops", json!({"type": "webhook", "events": "*", "url": url})),
        ("ops", json!({"type": "webhook", "events": [1], "url": url})),
        ("ops", json!({"type": "mail", "events": ["*"], "url": url})),
        ("ops", json!({"events": ["*"], "url": url})),
        (
            "ops",
            json!({"type": "slack", "events": ["*"], "url": url, "secret": "one"}),
        ),
        (
            "ops",
            json!({"type": "webhook", "events": ["*"], "url": url, "secret": long}),
        ),
        (
            "ops",
            json!({"type": "webhook", "events": ["*"], "url": url, "secret": "a\nb"}),
        ),
        (
            "ops",
            json!({"type": "webhook", "events": ["*"], "url": url, "secret": 5}),
        ),
        (
            "ops",
            json!({"type": "webhook", "events": ["*"], "url": url, "headers": {}}),
        ),
        (
            "o p s",
            json!({"type": "webhook", "events": ["*"], "url": url}),
        ),
        (
            "../ops",
            json!({"type": "webhook", "events": ["*"], "url": url}),
        ),
        (
            "o".repeat(65).as_str(),
            json!({"type": "webhook", "events": ["*"], "url": url}),
        ),
    ] {
        let action = Action::SetAlert(name.into());
        let said = body.to_string().chars().take(120).collect::<String>();
        let (status, answer) = page.change(Action::Alerts, action, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{said}: {answer}");
        assert!(!answer.to_string().contains(url), "{answer}");
    }
    assert_eq!(page.files(), before);
    assert!(page.changes().is_empty());

    for n in 1..crate::alerts::MAX_DESTINATIONS {
        let action = Action::SetAlert(format!("ops-{n}"));
        let body = json!({"type": "slack", "events": ["*"], "url": url});
        let (status, answer) = page.change(Action::Alerts, action, body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }
    let action = Action::SetAlert("one-more".into());
    let body = json!({"type": "slack", "events": ["*"], "url": url});
    let (status, _) = page.change(Action::Alerts, action, body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // On top of a file the hub refuses nothing is saved.
    page.write("alerts.json", "{\"destinations\": [{\"name\": \"kept\"}]}");
    let before = page.files();
    let view = page.read(Action::Alerts).await;
    assert!(view["refused"].is_string(), "{view}");
    let action = Action::RemoveAlert("kept".into());
    let (status, answer) = page.change(Action::Alerts, action, json!({})).await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::CONFLICT, "local_only"),
        "{answer}"
    );
    assert_eq!(page.files(), before);
}

#[tokio::test]
async fn one_administrator_sends_ten_tests_in_ten_minutes() {
    let page = Page::open();
    page.furnish();
    let test = async |by: &By, name: &str| {
        page.ask(by, Action::TestAlert(name.into()), Value::Null)
            .await
    };
    assert_eq!(test(&page.by, "others").await.0, StatusCode::NOT_FOUND);
    for _ in 0..10 {
        let (status, answer) = test(&page.by, "kept").await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            (&answer["delivered"], &answer["result"]),
            (&json!(false), &json!("no-answer"))
        );
    }
    let (status, _) = test(&page.by, "kept").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(test(&page.second(), "kept").await.0, StatusCode::OK);
}

// MARK: Launch defaults

const APP: &str = "com.example.notes";

#[tokio::test]
async fn the_values_of_a_launch_go_in_and_never_come_out() {
    let page = Page::open();
    // Every shell has a home folder, so the hub finds this variable wherever the test runs.
    page.write(
        "launch-defaults.json",
        &json!({APP: {"arguments": {"mode": "hidden-mode"},
            "environment_from": {"APP_HOME": "HOME"}}})
        .to_string(),
    );
    page.shared.follow_launch_defaults();
    let set = async |app: &str, body: Value| {
        let action = Action::SetLaunchDefaults(app.into());
        page.change(Action::LaunchDefaults, action, body).await
    };
    let given = json!({"arguments": {"retries": 2},
        "variables": {"APP_SERVER": "https://hidden.example.com"}});
    let (status, view) = set(APP, given).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(
        view["apps"],
        json!([{"app": APP, "arguments": ["mode", "retries"], "variables": ["APP_SERVER"],
            "from_hub": ["APP_HOME"]}])
    );
    let home = std::env::var("HOME").unwrap();
    for hidden in ["hidden", home.as_str()] {
        assert!(!view.to_string().contains(hidden), "{view}");
        assert!(!recorded(&page).contains(hidden), "{}", recorded(&page));
    }
    // The next launch gets them, and what the operator wrote is as it was.
    let running = page.shared.launch_defaults().page();
    assert_eq!(json!(running), view["apps"]);
    let stored = page.stored("launch-defaults.json")[APP].clone();
    assert_eq!(
        stored["environment"]["APP_SERVER"],
        "https://hidden.example.com"
    );
    assert_eq!(stored["environment_from"], json!({"APP_HOME": "HOME"}));

    // Which of the hub's own variables an app gets is not chosen here, only that it gets none.
    let (status, answer) = set(APP, json!({"variables": {"APP_HOME": "/Users/someone"}})).await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::CONFLICT, "local_only"),
        "{answer}"
    );
    let (status, _) = set(APP, json!({"environment_from": {"APP_OTHER": "PATH"}})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let taken = json!({"arguments": {"mode": null, "never-there\nat all": null},
        "variables": {"APP_HOME": null}});
    let (status, view) = set(APP, taken).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(
        view["apps"],
        json!([{"app": APP, "arguments": ["retries"], "variables": ["APP_SERVER"],
            "from_hub": []}])
    );
    // The history names what was there, and not whatever somebody sent.
    let (word, keys, _) = page.changes().pop().unwrap();
    assert_eq!(
        (&word[..], keys.join(" ")),
        ("launch-defaults-set", "mode APP_HOME".into())
    );

    let remove = |app: &str| Action::RemoveLaunchDefaults(app.into());
    let read = Action::LaunchDefaults;
    let (status, _) = page
        .change(read.clone(), remove("com.example.other"), json!({}))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, view) = page.change(read, remove(APP), json!({})).await;
    assert_eq!((status, &view["apps"]), (StatusCode::OK, &json!([])));
    assert!(page.shared.launch_defaults().page().is_empty());
}

#[tokio::test]
async fn launch_defaults_a_launch_would_refuse_are_not_saved() {
    let page = Page::open();
    page.furnish();
    let before = page.files();
    let set = async |app: &str, body: Value| {
        let action = Action::SetLaunchDefaults(app.into());
        page.change(Action::LaunchDefaults, action, body).await
    };
    let hidden = "hidden-value";
    for (app, body) in [
        (APP, json!({})),
        (APP, json!({"variables": {}})),
        (APP, json!({"variables": [hidden]})),
        (APP, json!({"variables": {"HOME": hidden}})),
        (APP, json!({"variables": {"DYLD_INSERT_LIBRARIES": hidden}})),
        (APP, json!({"variables": {"TETHER_HUB_TOKEN": hidden}})),
        (APP, json!({"variables": {"SERVER": hidden}})),
        (APP, json!({"variables": {"APP A": hidden}})),
        (APP, json!({"variables": {"APP_A": [hidden]}})),
        (APP, json!({"variables": {"APP_A": "hidden\u{0}value"}})),
        (APP, json!({"variables": {"APP_A": hidden.repeat(500)}})),
        (APP, json!({"arguments": {"-mode": hidden}})),
        (APP, json!({"arguments": {"mode": []}})),
        (APP, json!({"arguments": {"mode": {"hidden-value": 1}}})),
        (APP, json!({"arguments": {"mode": hidden.repeat(10_000)}})),
        ("not an app", json!({"arguments": {"mode": hidden}})),
        ("com.example.*", json!({"arguments": {"mode": hidden}})),
    ] {
        let said = body.to_string().chars().take(80).collect::<String>();
        let (status, answer) = set(app, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{app} {said}: {answer}");
        assert!(!answer.to_string().contains(hidden), "{answer}");
    }
    let many: serde_json::Map<String, Value> =
        (0..40).map(|n| (format!("APP_{n}"), json!("1"))).collect();
    let (status, _) = set(APP, json!({"variables": many})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(page.files(), before);
    assert!(page.changes().is_empty());

    // On top of a file the hub refuses nothing is saved, and the last good one stays in force.
    page.write(
        "launch-defaults.json",
        &json!({APP: {"environment": {"HOME": hidden}}}).to_string(),
    );
    let before = page.files();
    let view = page.read(Action::LaunchDefaults).await;
    assert!(view["refused"].is_string(), "{view}");
    assert!(!view.to_string().contains(hidden), "{view}");
    let (status, answer) = set(APP, json!({"arguments": {"mode": "demo"}})).await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::CONFLICT, "local_only"),
        "{answer}"
    );
    assert_eq!(page.files(), before);
    assert_eq!(page.shared.launch_defaults().page().len(), 1);
}

// MARK: Device pools

fn row(tokens: &[&str]) -> Value {
    json!({"mac": MAC, "mode": "shared", "tokens": tokens})
}

#[tokio::test]
async fn a_row_names_a_mac_that_nobody_owns_by_its_id_in_the_fleet() {
    let page = Page::open();
    page.furnish();
    crate::admin::add_host(&page.shared.state, "Attic Mac").unwrap();
    page.shared.refresh();
    let attic = json!({"id": "attic-mac", "host": "attic-mac", "name": "Attic Mac", "mode": null});
    let view = page.read(Action::DevicePools).await;
    assert!(view["macs"].as_array().unwrap().contains(&attic), "{view}");
    let rows = json!([row(&[CI]), {"mac": "attic-mac", "mode": "shared", "tokens": [CI]}]);
    let (status, view) = page
        .change(
            Action::DevicePools,
            Action::SetDevicePools,
            json!({"pools": rows}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["pools"].as_array().unwrap().len(), 2, "{view}");
    assert!(!view.to_string().contains("names no Mac"), "{view}");

    let named = || {
        page.shared.refresh();
        let fleet = page.shared.fleet();
        Vec::from_iter(fleet.pool_macs().map(|(_, id)| id.to_owned()))
    };
    assert_eq!(named(), [MAC, "attic-mac"]);
    // The Mac of an account goes by its token alone, also when that has ended.
    edit(&page.shared, |team| {
        for token in team["people"][0]["tokens"].as_array_mut().unwrap() {
            if token["id"] == MAC {
                token["expires"] = json!(1);
            }
        }
    });
    assert_eq!(named(), ["attic-mac"]);
}

#[tokio::test]
async fn pools_are_shown_in_names_and_tried_before_they_take_something_away() {
    let page = Page::open();
    page.furnish();
    let view = page.read(Action::DevicePools).await;
    assert_eq!(view["configured"], true);
    assert_eq!(view["pools"], json!([row(&[CI])]));
    assert_eq!(
        view["macs"],
        json!([{"id": MAC, "host": "studio-mac", "name": "Studio Mac", "mode": null}])
    );
    assert_eq!(
        view["tokens"],
        json!([{"id": CI, "name": CI, "person": "Admin"}])
    );
    assert!(!view.to_string().contains("hash-"), "{view}");

    let set = async |body: Value| {
        page.change(Action::DevicePools, Action::SetDevicePools, body)
            .await
    };
    let before = page.files();
    let rules = page.shared.pool_rules();
    let loss = format!("{CI} of Admin loses Studio Mac");
    let (status, tried) = set(json!({"pools": [row(&[])], "dry_run": true})).await;
    assert_eq!(status, StatusCode::OK, "{tried}");
    assert_eq!(tried["losses"], json!([loss]));
    assert_eq!(tried["needs_yes"], true);
    assert_eq!(tried["changes"][0]["name"], "Studio Mac");
    assert_eq!(tried["changes"][0]["lost"][0]["id"], CI);
    let (status, answer) = set(json!({"pools": [row(&[])]})).await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::CONFLICT, "confirmation_needed"),
        "{answer}"
    );
    assert_eq!(answer["matches"], json!([loss]));
    assert_eq!(page.files(), before);
    assert_eq!(page.shared.pool_rules(), rules);
    assert!(page.changes().is_empty());

    let (status, view) = set(json!({"pools": [row(&[])], "yes": true})).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["pools"], json!([row(&[])]));
    // The running hub goes by them without a new start.
    assert_eq!(page.shared.pool_rules(), rules + 1);
    assert_eq!(page.stored("device-pools.json"), json!([row(&[])]));
    // What only gives needs no second word.
    let (status, view) = set(json!({"pools": [row(&[CI])]})).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    let words: Vec<_> = (page.changes().into_iter())
        .map(|(word, keys, _)| (word, keys))
        .collect();
    let change = ("device-pools-set".to_owned(), vec!["studio-mac".to_owned()]);
    assert_eq!(words, [change.clone(), change]);
}

#[tokio::test]
async fn pools_the_hub_would_not_take_are_not_saved_and_the_rules_stay() {
    let page = Page::open();
    page.furnish();
    let set = async |body: Value| {
        page.change(Action::DevicePools, Action::SetDevicePools, body)
            .await
    };
    let (before, rules) = (page.files(), page.shared.pool_rules());
    for body in [
        json!({}),
        json!({"pools": null}),
        json!({"pools": {}}),
        json!({"pools": ["all"]}),
        json!({"pools": [{"mac": MAC, "mode": "anything", "tokens": []}]}),
        json!({"pools": [{"mac": "Studio Mac", "mode": "shared", "tokens": []}]}),
        json!({"pools": [row(&["everybody"])]}),
        json!({"pools": [row(&[CI]), row(&[CI])]}),
        json!({"pools": [row(&[CI])], "names": 5}),
        json!({"pools": [row(&[CI])], "everybody": true}),
        json!({"pools": [row(&[CI])], "dry_run": "yes"}),
    ] {
        let mut sure = body.clone();
        sure["yes"] = true.into();
        let (status, answer) = set(sure).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {answer}");
    }
    let many: Vec<Value> = (0..20_000).map(|_| row(&[CI])).collect();
    let (status, _) = set(json!({"pools": many, "yes": true})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(page.files(), before);

    // Neither a file the hub refuses nor one that is gone is written over from afar.
    for broken in [Some("[{\"mac\": 5}]"), None] {
        match broken {
            Some(text) => page.write("device-pools.json", text),
            None => std::fs::remove_file(page.folder.path().join("device-pools.json")).unwrap(),
        }
        let before = page.files();
        let view = page.read(Action::DevicePools).await;
        assert!(view["refused"].is_string(), "{view}");
        assert!(view["pools"].is_null(), "{view}");
        let settings = page.read(Action::Settings).await;
        let shown = (settings["settings"].as_array().unwrap().iter())
            .find(|row| row["key"] == "device-pools.json")
            .unwrap();
        assert!(shown["refused"].is_string(), "{shown}");
        let (status, answer) = set(json!({"pools": [row(&[CI])], "yes": true})).await;
        assert_eq!(
            (status, code(&answer)),
            (StatusCode::CONFLICT, "local_only"),
            "{answer}"
        );
        assert_eq!(page.files(), before);
        assert_eq!(page.shared.pool_rules(), rules, "the last good ones");
    }
    assert!(page.changes().is_empty());
}

// MARK: Linked sign-ins

#[tokio::test]
async fn a_sign_in_is_linked_for_others_only_and_never_locks_everybody_out() {
    let page = Page::open();
    let link = async |by: &By, email: &str, subject: &str| {
        let version = page.version(Action::SignInLinks).await;
        let body = json!({"version": version, "email": email, "subject": subject});
        page.ask(by, Action::LinkSignIn, body).await
    };
    let (status, answer) = link(&page.by, "bea@example.com", "bea-1").await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::CONFLICT, "local_only"),
        "without a proxy: {answer}"
    );
    page.with_proxy();
    for (email, subject, wanted) in [
        ("admin@example.com", "me", StatusCode::CONFLICT),
        ("nobody@example.com", "x", StatusCode::BAD_REQUEST),
        ("bea@example.com", "", StatusCode::BAD_REQUEST),
        ("bea@example.com", "a\u{7}b", StatusCode::BAD_REQUEST),
        (
            "bea@example.com",
            "x".repeat(121).as_str(),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (status, answer) = link(&page.by, email, subject).await;
        assert_eq!(status, wanted, "{email} {subject:?}: {answer}");
    }
    assert!(page.changes().is_empty());

    let (status, view) = link(&page.by, "bea@example.com", "bea-1").await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["issuer"], ISSUER);
    let linked = &view["links"][0];
    assert_eq!(linked["email"], "bea@example.com");
    assert_eq!(
        (&linked["role"], &linked["subject"]),
        (&json!("admin"), &json!("bea-1"))
    );
    // The terminal lists the same.
    let team = page.shared.state.load().unwrap().team;
    let mut out = Vec::new();
    crate::sign_in_proxy::command::write_list(&team, &mut out).unwrap();
    assert!(String::from_utf8(out).unwrap().contains("bea-1"));

    // The other one is the last who gets in without the proxy now.
    let (status, answer) = link(&page.second(), "admin@example.com", "admin-1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("last administrator")
    );

    let unlink = async |email: &str| {
        let ask = json!({"email": email});
        page.change(Action::SignInLinks, Action::UnlinkSignIn, ask)
            .await
    };
    assert_eq!(unlink("admin@example.com").await.0, StatusCode::CONFLICT);
    let (status, view) = unlink("bea@example.com").await;
    assert_eq!((status, &view["links"]), (StatusCode::OK, &json!([])));
    // The history says whose, by the person's id.
    let changes: Vec<_> = (page.changes().into_iter())
        .map(|(word, keys, _)| format!("{word} {}", keys.join(" ")))
        .collect();
    assert_eq!(changes, ["sign-in-link second", "sign-in-unlink second"]);
    // Taking away what is not there changes nothing.
    assert_eq!(unlink("bea@example.com").await.0, StatusCode::OK);
    assert_eq!(page.changes().len(), 2);
}

// MARK: The address

#[tokio::test]
async fn the_address_is_shown_without_what_only_the_operator_knows() {
    let page = Page::open();
    let (status, _) = page.ask(&page.by, Action::Access, Value::Null).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (_https, https) = tokio::sync::watch::channel(
        json!({"expires": 5, "reload_error": null, "certificate": "/Users/someone/chain.pem"}),
    );
    let (_tunnel, tunnel) = tokio::sync::watch::channel(
        json!({"state": "up", "since": 7, "server": "someone@192.0.2.4", "problem": "no route"}),
    );
    let info = crate::status::HubInfo {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_origin: Some("https://fleet.example.com".into()),
        https: Some(https),
        tunnel: Some(tunnel),
        started_at: 1,
    };
    assert!(page.shared.hub_info.set(info).is_ok());
    assert_eq!(
        page.read(Action::Access).await,
        json!({"origin": "https://fleet.example.com", "https": true, "certificate": null,
            "served": {"expires": 5, "problem": null},
            "tunnel": {"state": "up", "since": 7, "connected": true}})
    );
}
