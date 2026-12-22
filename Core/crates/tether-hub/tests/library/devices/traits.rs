//! What a Mac measured of its devices, through the real routes: it chooses a device in the list,
//! in `explain` and in a booking, an operator's profile never replaces it, and a Mac that
//! measures nothing is refused where a measurement is asked for.
use tether_hub_link::Connector;
use tether_hub_link::device_traits::DeviceTraits;

use super::super::support::{Answer, SteadyLoad};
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
        let policy = json!([{"mac":lab.mac_id,"mode":"shared","tokens":[lab.agent_id],
            "profiles":[{"session_id":session,"model":"Phone + Pro","os_version":"26.0",
            "traits":traits}]}]);
        std::fs::write(
            lab.fleet.state_dir.join("device-pools.json"),
            policy.to_string(),
        )
        .unwrap();
    };
    declare("gpu=software,form=phone,metro=yes");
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
    let rest = lab.explain(&session, "form=phone,metro=yes").await;
    assert_eq!(rest["status"], "ready", "{rest}");
    let found = &rest["items"][0]["requirements"];
    assert_eq!(found["form"]["source"], "connector");
    assert_eq!(found["metro"]["source"], "operator");
    mac.stop().await;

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
