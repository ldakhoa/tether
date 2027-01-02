//! What a Mac measured of its devices, through the real routes: it chooses a device in the list,
//! in `explain` and in a booking, an operator's profile never replaces it, and a Mac that
//! measures nothing is refused where a measurement is asked for.
use tether_hub_link::Connector;
use tether_hub_link::device_traits::DeviceTraits;

use super::super::support::{Answer, SteadyLoad};
use super::admission::{Setup, booking, one, path};
use super::choices::{attach, code};
use super::*;

const KEY: &str = "apple/iphone-17-pro";

fn measured() -> DeviceTraits {
    DeviceTraits {
        abi: vec!["arm64".into()],
        gpu: Some("hardware".into()),
        form: Some("phone".into()),
        model_key: Some(KEY.into()),
        retention: Some("kept".into()),
    }
}

/// A hub with a token for a Mac and one for an agent, and the ids of both.
struct Lab {
    fleet: Fleet,
    host: String,
    agent: String,
    mac_id: Value,
    agent_id: Value,
}

impl Lab {
    async fn start(name: &str) -> Self {
        let fleet = Fleet::start(name).await;
        let cookie = admin(&fleet).await;
        let mut keys = Vec::new();
        for (name, host) in [("Studio", true), ("Agent", false)] {
            let body =
                json!({"action":"token","name":name,"host":host,"devices":!host,"write":false});
            let issued = ok(send(&fleet, &cookie, "POST", "/api/account", body).await);
            keys.push(issued["token"].as_str().unwrap().to_owned());
        }
        let account = ok(fleet.get("/api/account", &cookie).await);
        let id = |name: &str| {
            let tokens = account["tokens"].as_array().unwrap();
            tokens.iter().find(|t| t["name"] == name).unwrap()["id"].clone()
        };
        Self {
            host: keys.remove(0),
            agent: keys.remove(0),
            mac_id: id("Studio"),
            agent_id: id("Agent"),
            fleet,
        }
    }

    async fn call(&self, method: &str, path: &str, body: String) -> Answer {
        let auth = format!("Bearer {}", self.agent);
        self.fleet
            .send(method, path, &[("authorization", auth.as_str())], body)
            .await
    }

    async fn list(&self, query: &str) -> Vec<Value> {
        let path = format!("/api/v1/devices?platform=ios{query}");
        ok(self.call("GET", &path, String::new()).await)["items"]
            .as_array()
            .unwrap()
            .clone()
    }

    async fn explain(&self, session: &str, require: &str) -> Value {
        let path = format!("/api/v1/devices/explain?sessionId={session}&require={require}");
        ok(self.call("GET", &path, String::new()).await)
    }

    async fn book(&self, row: &Value, require: &str) -> Answer {
        let path = format!(
            "/api/v1/bookings/{}-{}",
            chrono::Utc::now().timestamp(),
            uuid::Uuid::new_v4()
        );
        let body = json!({"sessionId":row["sessionId"],"revision":row["revision"],
            "leaseSeconds":60,"require":require});
        self.call("POST", &path, body.to_string()).await
    }

    /// The simulator, once the hub knows it and its Mac's load.
    async fn ready(&self) -> Value {
        eventually("a ready simulator", async || {
            self.list("")
                .await
                .first()
                .is_some_and(|row| row["hostLoad"] == "calm")
        })
        .await;
        self.list("").await.remove(0)
    }
}

async fn connect(lab: &Lab, page: &PageServer, actions: TestMac) -> Connector {
    let load = SteadyLoad::new(20, 20);
    lab.fleet
        .connect_actions_with_load(&lab.host, page, Arc::new(actions), true, Some(load))
        .await
}

#[tokio::test]
async fn what_a_mac_measured_chooses_a_device_everywhere() {
    let mut lab = Lab::start("mac-traits").await;
    let page = PageServer::start("mac").await;
    let actions = TestMac {
        traits: Some(measured()),
        ..Default::default()
    };
    let mac = connect(&lab, &page, actions).await;
    let row = lab.ready().await;
    assert_eq!(
        row["traits"],
        json!({"abi":["arm64"],"gpu":"hardware","form":"phone","modelKey":KEY,"retention":"kept"})
    );
    assert!(row.get("conflicts").is_none());

    // The model by its label, exactly, or by its key.
    assert_eq!(lab.list("&model=Phone%20%2B%20Pro").await.len(), 1);
    assert_eq!(lab.list(&format!("&model={KEY}")).await.len(), 1);
    for other in ["phone%20%2B%20pro", "iphone-17-pro", "apple/iphone-17"] {
        assert!(lab.list(&format!("&model={other}")).await.is_empty());
    }

    let session = row["sessionId"].as_str().unwrap();
    let all = format!("abi=arm64,gpu=hardware,form=phone,modelKey={KEY},retention=kept");
    let met = lab.explain(session, &all).await;
    assert_eq!(met["status"], "ready", "{met}");
    for (key, value) in [
        ("abi", "arm64"),
        ("gpu", "hardware"),
        ("form", "phone"),
        ("modelKey", KEY),
        ("retention", "kept"),
    ] {
        assert_eq!(
            met["items"][0]["requirements"][key],
            json!({"actual":value,"source":"connector"})
        );
    }
    let unmet = lab
        .explain(session, "gpu=software,form=phone,retention=discarded")
        .await;
    assert_eq!(unmet["status"], "incompatible");
    assert_eq!(unmet["items"][0]["missing"], json!(["gpu", "retention"]));
    // A device is never a virtual machine of its own.
    let machine = lab.explain(session, "isolation=vm").await;
    assert_eq!(machine["status"], "incompatible");
    assert_eq!(machine["items"][0]["missing"], json!(["isolation"]));

    let refused = lab.book(&row, "gpu=software").await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(refused.json()["code"], "requirements");
    ok(lab.book(&row, &all).await);
    mac.stop().await;
    lab.fleet.stop().await;
}

#[tokio::test]
async fn explain_and_booking_choose_the_newest_baseline_with_a_measured_model_key() {
    let key = "google/pixel-9";
    let measured = TestMac {
        disposable_android: true,
        older_baseline: true,
        traits: Some(DeviceTraits {
            model_key: Some(key.into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut labelled = TestMac {
        disposable_android: true,
        ..Default::default()
    };
    let mut rack = labelled.devices().await;
    rack[0].model = Some(key.into());
    labelled.rack = Some(Arc::new(std::sync::Mutex::new(rack)));
    let setup = Setup::new("model-baselines", vec![measured, labelled]).await;
    let get = async |path: &str| ok(setup.call("GET", path, Value::Null).await);
    eventually("both workers report their baselines", async || {
        let list = get("/api/v1/devices").await;
        let rows = list["items"].as_array().unwrap();
        rows.len() == 2 && rows.iter().all(|row| row["baseline"]["version"].is_u64())
    })
    .await;

    // Discovery accepts the exact label. Only the older worker measured this key.
    let list = get(&format!("/api/v1/devices?model={key}")).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 2, "{list}");
    for filter in ["model", "require=modelKey"] {
        let report = get(&format!(
            "/api/v1/devices/explain?baseline=shop&{filter}={key}"
        ))
        .await;
        let worker = |version: u64| {
            report["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["baseline"]["version"] == version)
                .unwrap()
        };
        assert_eq!(worker(1)["missing"], json!([]), "{report}");
        assert_eq!(worker(1)["unknown"], json!([]), "{report}");
        if filter == "model" {
            assert_eq!(worker(2)["missing"], json!(["model"]), "{report}");
            assert_eq!(worker(2)["status"], "incompatible", "{report}");
        } else {
            assert_eq!(worker(2)["missing"], json!([]), "{report}");
            assert_eq!(worker(2)["unknown"], json!(["modelKey"]), "{report}");
            assert_eq!(worker(2)["reason"], "unreported", "{report}");
        }
    }
    let id = booking();
    let terms = json!({"match":{"baseline":"shop","model":key}});
    ok(setup.ask(&id, terms).await);
    assert_eq!(setup.reserved(&id).await["device"]["baselineId"], "shop@1");
    setup.stop().await;
}

#[tokio::test]
async fn an_operators_word_never_replaces_a_measurement() {
    let mut lab = Lab::start("mac-traits-conflict").await;
    let page = PageServer::start("mac").await;
    let actions = TestMac {
        traits: Some(measured()),
        ..Default::default()
    };
    let mac = connect(&lab, &page, actions.clone()).await;
    let session = lab.ready().await["sessionId"].as_str().unwrap().to_owned();
    mac.stop().await;
    let declare = |traits: &str| {
        let policy = json!([{"mac":lab.mac_id,"mode":"shared","tokens":[lab.agent_id],"device_location":"eu",
            "profiles":[{"session_id":session,"model":"Phone + Pro","os_version":"26.0",
            "traits":traits}]}]);
        std::fs::write(
            lab.fleet.state_dir.join("device-pools.json"),
            policy.to_string(),
        )
        .unwrap();
    };
    declare("gpu=software,form=phone,metro=yes,network=private,play_services=no");
    lab.fleet.restart().await;
    let mac = connect(&lab, &page, actions.clone()).await;
    let row = lab.ready().await;
    assert_eq!(row["conflicts"], json!(["gpu"]));
    assert_eq!(row["traits"]["gpu"], "hardware");
    // Neither the declared nor the measured value is met until the profile is corrected.
    for value in ["software", "hardware"] {
        let report = lab.explain(&session, &format!("gpu={value}")).await;
        assert_eq!(report["status"], "incompatible", "{value}");
        assert_eq!(report["items"][0]["missing"], json!(["gpu"]));
        assert_eq!(
            report["items"][0]["requirements"]["gpu"],
            json!({"actual":"hardware","source":"connector","declared":"software","conflict":true})
        );
        let refused = lab.book(&row, &format!("gpu={value}")).await;
        assert_eq!(refused.status, StatusCode::CONFLICT);
    }
    // What agrees, and what only the operator can say, still counts.
    let rest = lab
        .explain(
            &session,
            "device_location=eu,form=phone,metro=yes,network=private,play_services=no",
        )
        .await;
    assert_eq!(rest["status"], "ready", "{rest}");
    let found = &rest["items"][0]["requirements"];
    assert_eq!(found["form"]["source"], "connector");
    assert_eq!(found["metro"]["source"], "operator");
    // A declared label cannot substitute for a granted private port.
    assert_eq!(rest["items"][0]["metro"]["preparation"], "unavailable");
    assert_eq!(rest["items"][0]["metro"]["mechanism"], Value::Null);
    assert_eq!(found["device_location"]["source"], "operator");
    for requirement in ["play_services=yes", "network=other", "egress=system_proxy"] {
        let report = lab.explain(&session, requirement).await;
        assert_eq!(report["status"], "incompatible", "{report}");
    }
    mac.stop().await;
    eventually("the last GPU reading is no longer current", async || {
        let gone = lab.explain(&session, "gpu=hardware").await;
        gone["items"][0]["requirements"]["gpu"]
            == json!({
                "source": "unknown", "actual": null, "stale": true, "lastKnown": "hardware"
            })
    })
    .await;

    // An older Mac measures nothing, so the operator's word is all there is.
    let mac = connect(&lab, &page, TestMac::default()).await;
    eventually("the older Mac's own report", async || {
        lab.list("")
            .await
            .first()
            .is_some_and(|row| row["hostLoad"] == "calm" && row.get("traits").is_none())
    })
    .await;
    assert!(lab.ready().await.get("conflicts").is_none());
    let declared = lab.explain(&session, "gpu=software").await;
    assert_eq!(declared["status"], "ready", "{declared}");
    assert_eq!(
        declared["items"][0]["requirements"]["gpu"],
        json!({"actual":"software","source":"operator"})
    );
    mac.stop().await;
    lab.fleet.stop().await;
}

#[tokio::test]
async fn location_follows_the_operator_through_explain_booking_and_a_wait() {
    let probes: [Arc<Inspection>; 3] = Default::default();
    let actions = probes.iter().map(|probe| TestMac {
        tags: vec!["eu".into(), "ci".into()],
        inspection: Some(probe.clone()),
        ..Default::default()
    });
    let setup = Setup::new("location", actions.collect()).await;
    setup.devices(3).await;
    let account = ok(setup.fleet.get("/api/account", &setup.cookie).await);
    let token = |name: &str| {
        account["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap()["id"]
            .clone()
    };
    let policy = setup.fleet.state_dir.join("device-pools.json");
    let configure = |location: &str| {
        let grants = json!([
            {"mac":token("Studio 0"),"mode":"shared","tokens":[token("Device")],"device_location":location},
            {"mac":token("Studio 1"),"mode":"shared","tokens":[token("Device")],"device_location":"us"},
            {"mac":token("Studio 2"),"mode":"shared","tokens":[token("Device")]},
        ]);
        std::fs::write(&policy, grants.to_string()).unwrap();
    };
    configure("eu");
    let route = "/api/v1/devices/explain?platform=ios&capabilities=ui_tree&require=tag=ci,device_location=eu";
    let report = async || ok(setup.call("GET", route, Value::Null).await);
    eventually("the pool declarations arrived", async || {
        report().await["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["declared"]["device_location"] == "eu")
    })
    .await;
    let answer = report().await;
    let selected = token("Device");
    let dashboard = format!(
        "{}&tokenId={}",
        route.replace("/v1/", "/account/"),
        selected.as_str().unwrap()
    );
    let shown = ok(setup.fleet.get(&dashboard, &setup.cookie).await);
    assert_eq!(shown["status"], answer["status"]);
    assert_eq!(shown["items"], answer["items"]);
    let row = |name: &str| {
        answer["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["host"] == name && row["kind"] == "simulator")
            .unwrap()
    };
    let eu = row("Studio 0");
    assert_eq!(
        eu["requirements"]["device_location"],
        json!({"source":"operator","actual":"eu"})
    );
    assert_eq!(row("Studio 1")["missing"], json!(["device_location"]));
    // A tag of the same name on all three is no declaration.
    assert_eq!(row("Studio 2")["unknown"], json!(["device_location"]));
    assert_eq!(row("Studio 2")["reason"], "unreported");
    let incompatible = format!(
        "/api/v1/devices/explain?sessionId={}&capabilities=ui_tree,screen,apps&require=device_location=eu",
        eu["sessionId"].as_str().unwrap()
    );
    let unavailable = ok(setup.call("GET", &incompatible, Value::Null).await);
    assert_eq!(
        unavailable["items"][0]["missing"],
        json!(["screen", "apps"])
    );
    let old = format!(
        "{route}&sessionId={}&revision={}",
        eu["sessionId"].as_str().unwrap(),
        "A".repeat(43)
    );
    let stale = ok(setup.call("GET", &old, Value::Null).await);
    assert_eq!(stale["items"][0]["reason"], "stale_revision");
    assert_eq!(
        stale["items"][0]["requirements"]["device_location"]["stale"],
        true
    );
    let active = ok(setup
        .call("GET", "/api/v1/bookings/active", Value::Null)
        .await);
    assert_eq!(active["items"], json!([]));
    for probe in &probes {
        assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
        assert_eq!(probe.boots.load(Ordering::SeqCst), 0);
    }

    let id = booking();
    let ask = json!({"match":{"platform":"ios","require":"tag=ci,device_location=eu"}});
    ok(setup.ask(&id, ask).await);
    let got = setup.reserved(&id).await;
    assert_eq!(got["sessionId"], eu["sessionId"]);
    let hold = setup.connect(&attach(&id, &got), &setup.key).await.unwrap();
    assert_eq!(report().await["status"], "busy");

    // Pool changes need no new device revision. A pinned waiter must still lose its place.
    let waiting = booking();
    ok(setup
        .ask(
            &waiting,
            json!({
                "sessionId":eu["sessionId"],"revision":eu["revision"],
                "waitSeconds":60,"require":"device_location=eu",
            }),
        )
        .await);
    setup
        .seen(&waiting, "queued", |r| r["queuePosition"] == 1)
        .await;
    configure("us");
    let ended = setup
        .seen(&waiting, "location changed", |r| {
            r["status"] == "unavailable"
        })
        .await;
    assert_eq!(ended["code"], "requirements");
    drop(hold);
    setup.devices(3).await;
    assert!(
        setup
            .dialer()
            .open(&attach(&waiting, eu), &setup.key)
            .await
            .is_err()
    );
    assert_eq!(probes.map(|p| p.claims.load(Ordering::SeqCst)), [1, 0, 0]);
    setup.stop().await;
}

#[tokio::test]
async fn a_mac_that_reports_no_traits_is_refused_where_one_is_asked_for() {
    let mut lab = Lab::start("mac-traits-older").await;
    let page = PageServer::start("mac").await;
    for actions in [
        TestMac::default(),
        // Measurements from a Mac that does not name the feature are not taken.
        TestMac {
            traits: Some(measured()),
            unannounced_traits: true,
            ..Default::default()
        },
    ] {
        let mac = connect(&lab, &page, actions).await;
        let row = lab.ready().await;
        assert!(row.get("traits").is_none());
        assert!(lab.list(&format!("&model={KEY}")).await.is_empty());
        let session = row["sessionId"].as_str().unwrap();
        for require in [
            "abi=arm64".to_owned(),
            "gpu=hardware".to_owned(),
            "form=phone".to_owned(),
            format!("modelKey={KEY}"),
            "retention=kept".to_owned(),
        ] {
            let report = lab.explain(session, &require).await;
            assert_eq!(report["status"], "unknown", "{require}");
            assert_eq!(report["items"][0]["reason"], "unreported", "{require}");
            let refused = lab.book(&row, &require).await;
            assert_eq!(refused.status, StatusCode::CONFLICT, "{require}");
            assert_eq!(refused.json()["code"], "unreported", "{require}");
        }
        mac.stop().await;
    }
    lab.fleet.stop().await;
}

fn named(row: &Value) -> Value {
    json!({"sessionId":row["sessionId"],"revision":row["revision"]})
}

#[tokio::test]
async fn a_named_booking_checks_its_filters_and_keeps_them_with_the_id() {
    let mac = TestMac {
        tags: vec!["ci".into(), "fast".into()],
        ..Default::default()
    };
    let setup = Setup::new("named-filters", vec![mac]).await;
    let row = setup.devices(1).await.remove(0);
    let request = |filters: Value| {
        let mut body = named(&row);
        body["filters"] = filters;
        body
    };
    for bad in [
        Value::Null,
        json!([]),
        json!({"tag":["ci"]}),
        json!({"tag":"ci,ci"}),
        json!({"form":""}),
        json!({"platform":"ios"}),
        json!({"tag":"ci","unexpected":"other"}),
    ] {
        let answer = setup.ask(&booking(), request(bad.clone())).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    // The last value alone would match. Both keys decode to "tag".
    let duplicate = format!(
        r#"{{"sessionId":{},"revision":{},"leaseSeconds":60,"filters":{{"tag":"missing","\u0074ag":"ci"}}}}"#,
        row["sessionId"], row["revision"]
    );
    let bearer = format!("Bearer {}", setup.key);
    let answer = setup
        .fleet
        .send(
            "POST",
            &path(&booking()),
            &[("authorization", &bearer)],
            duplicate,
        )
        .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    let mixed = json!({"match":{"platform":"ios"},"filters":{"tag":"ci"}});
    assert_eq!(
        setup.ask(&booking(), mixed).await.status,
        StatusCode::BAD_REQUEST
    );
    for filters in [json!({"form":"phone"}), json!({"tag":"ci,missing"})] {
        let id = booking();
        let answer = setup.ask(&id, request(filters)).await;
        assert_eq!(code(&answer), (409, json!("requirements")));
        assert_eq!(
            setup.call("GET", &path(&id), Value::Null).await.status,
            StatusCode::NOT_FOUND
        );
    }

    let id = booking();
    let asked = request(json!({"tag":"ci,fast"}));
    ok(setup.ask(&id, asked.clone()).await);
    assert_eq!(setup.reserved(&id).await["sessionId"], row["sessionId"]);
    ok(setup.ask(&id, asked).await);
    // Even a different filter that the same device satisfies is a different request.
    for other in [request(json!({"tag":"ci"})), named(&row)] {
        assert_eq!(code(&setup.ask(&id, other).await), (409, json!("changed")));
    }
    setup.cancel(&id).await;
    setup.stop().await;
}

#[tokio::test]
async fn a_candidate_booking_takes_only_a_named_device_with_the_requested_image() {
    let worker = TestMac {
        disposable_android: true,
        ..Default::default()
    };
    let setup = Setup::new("candidate-filters", vec![TestMac::default(), worker]).await;
    let mut rows = Vec::new();
    eventually("both emulators", async || {
        let list = ok(setup
            .call("GET", "/api/v1/devices?platform=android", Value::Null)
            .await);
        rows = list["items"].as_array().unwrap().clone();
        rows.len() == 2
    })
    .await;
    rows.sort_by_key(|row| row["workerImage"].is_string());
    assert!(rows[0]["workerImage"].is_null());
    assert_eq!(rows[1]["workerImage"], "android-35.google_apis.arm64-v8a");
    let mut body = json!({"candidates":[named(&rows[0])],"filters":{"imageTag":"google_apis"}});
    let refused = setup.ask(&booking(), body.clone()).await;
    assert_eq!(code(&refused), (409, json!("requirements")));
    body["candidates"] = json!([named(&rows[0]), named(&rows[1])]);
    let id = booking();
    ok(setup.ask(&id, body).await);
    let granted = setup.reserved(&id).await;
    assert_eq!(granted["sessionId"], rows[1]["sessionId"]);
    assert_eq!(granted["revision"], rows[1]["revision"]);
    setup.cancel(&id).await;
    setup.stop().await;
}

#[tokio::test]
async fn losing_a_pool_name_ends_the_wait_without_changing_the_revision() {
    const POOLS: &str = "/api/v1/admin/device-pools";
    let mac = TestMac {
        traits: Some(measured()),
        ..Default::default()
    };
    let setup = Setup::new("pool-filters", vec![mac]).await;
    let row = setup.devices(1).await.remove(0);
    let account = ok(setup.fleet.get("/api/account", &setup.cookie).await);
    let tokens = account["tokens"].as_array().unwrap();
    let token =
        |name: &str| tokens.iter().find(|entry| entry["name"] == name).unwrap()["id"].clone();
    let host = token("Studio 0");
    let update = async |names: Value, traits: &str| {
        let current = ok(setup.fleet.get(POOLS, &setup.cookie).await);
        let body = json!({"version":current["version"],"yes":true,"names":names,
            "pools":[{"mac":host,"mode":"shared","tokens":[token("Device")],
            "profiles":[{"session_id":row["sessionId"],"model":row["model"],
                "os_version":row["osVersion"],"traits":traits}]}]});
        ok(send(&setup.fleet, &setup.cookie, "PUT", POOLS, body).await);
    };
    let names = json!({"mobile":[host]});
    update(names.clone(), "form=phone").await;
    let held = setup.connect(&one(&row), &setup.key).await.unwrap();
    let mut body = named(&row);
    body["filters"] = json!({"pool":"mobile","form":"phone"});
    body["waitSeconds"] = json!(120);
    let id = booking();
    ok(setup.ask(&id, body.clone()).await);
    setup
        .seen(&id, "in line", |receipt| receipt["queuePosition"] == 1)
        .await;

    // This token still has access to the very same simulator, just outside the named group.
    update(json!({}), "form=phone").await;
    let stopped = setup
        .seen(&id, "no longer eligible", |receipt| {
            receipt["status"] == "unavailable"
        })
        .await;
    assert_eq!(stopped["code"], "requirements");
    drop(held);
    assert_eq!(setup.devices(1).await[0]["revision"], row["revision"]);

    // Restoring the group cannot make contradictory form metadata match either word.
    update(names, "form=tablet").await;
    let current = setup.devices(1).await.remove(0);
    assert_eq!(current["revision"], row["revision"]);
    assert_eq!(current["conflicts"], json!(["form"]));
    for form in ["phone", "tablet"] {
        body["filters"]["form"] = json!(form);
        assert_eq!(
            code(&setup.ask(&booking(), body.clone()).await),
            (409, json!("requirements"))
        );
    }
    setup.stop().await;
}
