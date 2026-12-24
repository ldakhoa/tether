//! Kinds of device that bookings ask for and nobody offers, through the real routes: a pool that
//! learns hears of a kind once it was asked for often enough, and only of what its own tokens
//! asked for.
use std::path::Path;

use tether_hub_link::Connector;
use tether_hub_link::baseline::kinds::{self, ENOUGH};

use super::admission::{Setup, booking, path};
use super::*;

async fn new_token(setup: &Setup, name: &str, host: bool) -> String {
    let body = json!({"action":"token","name":name,"host":host,"devices":!host,"write":false});
    let made = ok(send(&setup.fleet, &setup.cookie, "POST", "/api/account", body).await);
    made["token"].as_str().unwrap().to_owned()
}

async fn worker(setup: &Setup, page: &PageServer, token: &str, pool: &Path) -> Connector {
    let mac = TestMac {
        disposable_android: true,
        removals: Some(pool.to_owned()),
        ..TestMac::default()
    };
    (setup.fleet)
        .connect_configured(token, page, Arc::new(mac), |config| {
            config.sessions = true;
            config.reports_events = true;
        })
        .await
}

/// What the token `key` reads at `path`, as text.
async fn read(setup: &Setup, key: &str, path: &str) -> String {
    let bearer = format!("Bearer {key}");
    let headers = [("authorization", bearer.as_str())];
    ok(setup.fleet.send("GET", path, &headers, "").await).to_string()
}

#[tokio::test]
async fn a_pool_learns_only_what_its_own_tokens_asked_for_in_vain() {
    let mut setup = Setup::new("learned-kinds", vec![]).await;
    let page = PageServer::start("mac").await;
    let other = new_token(&setup, "Other", false).await;
    let hosts = [
        new_token(&setup, "One", true).await,
        new_token(&setup, "Two", true).await,
    ];
    let account = ok(setup.fleet.get("/api/account", &setup.cookie).await);
    let id = |name: &str| {
        let tokens = account["tokens"].as_array().unwrap();
        tokens.iter().find(|one| one["name"] == name).unwrap()["id"].clone()
    };
    std::fs::write(
        setup.fleet.state_dir.join("device-pools.json"),
        json!([
            {"mac": id("One"), "mode": "single_use", "tokens": [id("Device")]},
            {"mac": id("Two"), "mode": "single_use", "tokens": [id("Other")]},
        ])
        .to_string(),
    )
    .unwrap();
    setup.fleet.restart().await;
    let pools = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let mut macs = Vec::new();
    for (host, pool) in hosts.iter().zip(&pools) {
        kinds::open(pool.path()).unwrap();
        macs.push(worker(&setup, &page, host, pool.path()).await);
    }
    let [one, two] = [pools[0].path(), pools[1].path()];
    let offered = "/api/v1/devices?baseline=shop";
    for key in [&setup.key, &other] {
        eventually("the token's worker says what it starts from", async || {
            read(&setup, key, offered).await.contains("sessionId")
        })
        .await;
        // The word that tells the pools apart stays in the hub.
        for path in [offered, "/api/fleet", "/api/v1/baselines"] {
            let bearer = format!("Bearer {key}");
            let headers = [("authorization", bearer.as_str())];
            let said = setup.fleet.send("GET", path, &headers, "").await.text();
            for pool in [one, two] {
                assert!(!said.contains(&kinds::word(pool).unwrap()), "{path}");
            }
        }
    }

    let ask = async |key: &str, id: &str, model: &str| {
        let bearer = format!("Bearer {key}");
        let headers = [
            ("authorization", bearer.as_str()),
            ("content-type", "application/json"),
        ];
        let body = json!({
            "match": {"platform": "ios", "model": model, "osVersion": "26.4"},
            "leaseSeconds": 60, "waitSeconds": 0,
        });
        let answer = (setup.fleet)
            .send("POST", &path(id), &headers, body.to_string())
            .await;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.text());
    };
    let again = booking();
    for _ in 0..ENOUGH {
        ask(&setup.key, &again, "iPhone 17 Pro").await;
        ask(&other, &booking(), "iPhone 16").await;
    }
    eventually("the other token's kind reaches its pool", async || {
        !kinds::wanted(two).is_empty()
    })
    .await;
    let learned = kinds::wanted(two);
    assert_eq!(learned.len(), 1);
    assert_eq!(learned[0].kind.words(), "apple/iphone-16 26.4");
    assert_eq!(learned[0].times, ENOUGH);
    assert!(
        kinds::wanted(one).is_empty(),
        "one booking sent three times"
    );

    for _ in 1..ENOUGH {
        ask(&setup.key, &booking(), "iPhone 17 Pro").await;
    }
    eventually("the first token's kind reaches its pool", async || {
        !kinds::wanted(one).is_empty()
    })
    .await;
    let learned = kinds::wanted(one);
    assert_eq!(learned.len(), 1);
    assert_eq!(learned[0].kind.words(), "apple/iphone-17-pro 26.4");
    assert_eq!(kinds::wanted(two).len(), 1);

    // A worker that connects later brings its pool what the hub counted.
    macs.remove(0).stop().await;
    assert!(kinds::leave(one, Vec::new()));
    macs.push(worker(&setup, &page, &hosts[0], one).await);
    eventually("the kind comes again", async || {
        !kinds::wanted(one).is_empty()
    })
    .await;
    for mac in macs {
        mac.stop().await;
    }
    setup.stop().await;
}

#[tokio::test]
async fn a_kind_that_is_offered_or_a_pool_that_does_not_learn_counts_nothing() {
    let setup = Setup::new("offered-kinds", vec![]).await;
    let page = PageServer::start("mac").await;
    let hosts = [
        new_token(&setup, "One", true).await,
        new_token(&setup, "Two", true).await,
    ];
    let pools = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    kinds::open(pools[0].path()).unwrap();
    let mut macs = Vec::new();
    for (host, pool) in hosts.iter().zip(&pools) {
        macs.push(worker(&setup, &page, host, pool.path()).await);
    }
    // A Mac of a person offers the kind that is asked for.
    let host = new_token(&setup, "Studio", true).await;
    let traits = tether_hub_link::device_traits::DeviceTraits {
        model_key: Some("apple/iphone-17-pro".into()),
        ..Default::default()
    };
    let person = TestMac {
        traits: Some(traits),
        ..TestMac::default()
    };
    let link = (setup.fleet)
        .connect_actions(&host, &page, Arc::new(person), true)
        .await;
    setup.devices(1).await;
    eventually("both workers say what they start from", async || {
        let said = read(&setup, &setup.key, "/api/v1/devices?baseline=shop").await;
        said.matches("sessionId").count() == 2
    })
    .await;
    for n in 0..=ENOUGH {
        // The first gets the device and the next ones wait for it.
        let body = json!({"match": {"model": "apple/iphone-17-pro"},
            "leaseSeconds": 60, "waitSeconds": 60});
        let answer = setup.call("POST", &path(&booking()), body).await;
        assert_eq!(answer.status, StatusCode::OK, "{n}: {}", answer.text());
        let body = json!({"match": {"model": "iPhone 16"}, "leaseSeconds": 60, "waitSeconds": 0});
        let answer = setup.call("POST", &path(&booking()), body).await;
        assert_eq!(
            answer.status,
            StatusCode::CONFLICT,
            "{n}: {}",
            answer.text()
        );
    }
    eventually("the kind nobody offers is learned", async || {
        !kinds::wanted(pools[0].path()).is_empty()
    })
    .await;
    let learned = kinds::wanted(pools[0].path());
    assert_eq!(learned.len(), 1);
    assert_eq!(learned[0].kind.words(), "apple/iphone-16");
    assert_eq!(std::fs::read_dir(pools[1].path()).unwrap().count(), 0);
    link.stop().await;
    for mac in macs {
        mac.stop().await;
    }
    setup.stop().await;
}
