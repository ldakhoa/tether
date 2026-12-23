//! The lab phones of a dedicated Mac through the real routes: which builds go to one, and why
//! each phone cannot be had.
use tether_hub_link::agent::build::Target;
use tether_hub_link::lab::LabSummary;

use super::super::support::SteadyLoad;
use super::super::{device_ipa, multipart, simulator_bundle, upload};
use super::*;

const IPHONE: &str = "lab-ios-0123abcd";
const ANDROID: &str = "lab-android-4567cdef";
const LOCKED: &str = "lab-ios-00000001";
const BLOCKED: &str = "lab-ios-00000002";
const CLEANING: &str = "lab-ios-00000003";
/// On the same Mac, in nobody's pool.
const FOREIGN: &str = "lab-ios-ffffffff";

#[derive(Clone, Default)]
struct PhoneMac {
    /// The builds and the uninstalls that reached the Mac.
    arrived: Arc<std::sync::Mutex<Vec<String>>>,
}

fn phone(id: &str, os: &str, state: &str, reason: Option<&str>) -> DeviceSummary {
    let mut row = StandIn::new("Lab phone").devices[0].clone();
    row.id = id.into();
    row.name = id.into();
    row.kind = "physical".into();
    row.platform = if id.contains("android") {
        "android"
    } else {
        "iOS"
    }
    .into();
    row.os_version = Some(os.into());
    if row.platform == "android" {
        row.traits.abi = vec!["arm64-v8a".into(), "armeabi-v7a".into()];
    }
    row.lab = Some(LabSummary {
        tags: vec![if id == FOREIGN { "private" } else { "ci" }.into()],
        state: state.into(),
        reason: reason.map(Into::into),
        form: Some("phone".into()),
    });
    row
}

#[async_trait]
impl HostActions for PhoneMac {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        panic!("Agent sessions never pair a browser")
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        vec![
            phone(IPHONE, "18.2", "ready", None),
            phone(ANDROID, "15", "ready", None),
            phone(LOCKED, "18.2", "absent", Some("locked")),
            phone(BLOCKED, "17.5", "blocked", None),
            phone(CLEANING, "18.2", "cleaning", None),
            phone(FOREIGN, "18.2", "ready", None),
        ]
    }

    fn reports_traits(&self) -> bool {
        true
    }

    fn allows_agents(&self) -> bool {
        true
    }

    fn agents_only(&self) -> bool {
        true
    }

    fn lab_devices(&self) -> bool {
        true
    }

    fn agent(
        &self,
        device: String,
        _: tether_hub_link::watch::FrameSize,
    ) -> Option<Arc<dyn DeviceAgent>> {
        assert!([IPHONE, ANDROID].contains(&device.as_str()), "{device}");
        Some(Arc::new(self.clone()))
    }
}

#[async_trait]
impl DeviceAgent for PhoneMac {
    async fn claim(&self) -> Result<(), agent::ClaimError> {
        Ok(())
    }

    async fn renew(&self) -> bool {
        true
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        None
    }

    async fn release(&self) {}

    async fn call(&self, request: Request, _: CancellationToken) -> Reply {
        let app = request.arguments["bundle_id"].as_str().unwrap();
        (self.arrived.lock().unwrap()).push(format!("{} {app}", request.tool));
        Reply::Done {
            text: "Done".into(),
        }
    }

    async fn install(&self, build: &agent::build::Staged, _: CancellationToken) -> Reply {
        assert_eq!(build.target(), Target::Device);
        let name = build.path().file_name().unwrap().to_str().unwrap();
        (self.arrived.lock().unwrap()).push(format!("install {name}"));
        Reply::Done {
            text: "Installed".into(),
        }
    }
}

struct Lab {
    fleet: Fleet,
    cookie: String,
    agent: String,
}

impl Lab {
    async fn get(&self, path: &str, real: bool) -> Value {
        let auth = format!("Bearer {}", self.agent);
        let mut headers = vec![("authorization", auth.as_str())];
        if real {
            headers.push(("x-tether-real-devices", "1"));
        }
        ok(self.fleet.send("GET", path, &headers, "").await)
    }

    /// The code that stands in the way of each phone, by its alias; `available` for none.
    async fn reasons(&self, query: &str) -> Vec<(String, String, String)> {
        let report = self
            .get(&format!("/api/v1/devices/explain{query}"), true)
            .await;
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        (report["items"].as_array().unwrap().iter())
            .map(|row| {
                (
                    text(&row["name"]),
                    text(&row["reason"]),
                    text(&row["status"]),
                )
            })
            .collect()
    }

    async fn hold(&self, name: &str) -> WsByteStream<tether_hub_link::dial::HubStream> {
        let list = self.get("/api/v1/devices", true).await;
        let row = (list["items"].as_array().unwrap().iter())
            .find(|row| row["name"] == name)
            .unwrap();
        let path = format!(
            "/api/v1/devices/{}?revision={}",
            row["sessionId"].as_str().unwrap(),
            row["revision"].as_str().unwrap()
        );
        let dial = Dialer::new(HubAddress::parse(&self.fleet.origin()).unwrap())
            .unwrap()
            .with_real_devices(true);
        let mut hold = WsByteStream::new(dial.open(&path, &self.agent).await.unwrap());
        assert!(matches!(
            agent::receive(&mut hold, MAX_REPLY).await.unwrap(),
            Reply::Ready
        ));
        hold
    }
}

async fn start(name: &str, mac: PhoneMac) -> (Lab, tether_hub_link::Connector, PageServer) {
    let mut fleet = Fleet::start(name).await;
    let cookie = admin(&fleet).await;
    let mut keys = Vec::new();
    for (name, host) in [("Lab Mac", true), ("Agent", false)] {
        let body = json!({"action":"token","name":name,"host":host,"devices":!host,"write":false});
        let issued = ok(send(&fleet, &cookie, "POST", "/api/account", body).await);
        keys.push(issued["token"].as_str().unwrap().to_owned());
    }
    let account = ok(fleet.get("/api/account", &cookie).await);
    let id = |name: &str| {
        let tokens = account["tokens"].as_array().unwrap();
        tokens.iter().find(|t| t["name"] == name).unwrap()["id"].clone()
    };
    let pools = json!([{"mac": id("Lab Mac"), "mode": "agents_only", "tokens": [id("Agent")],
        "lab_phones": ["tag:ci"]}]);
    std::fs::write(fleet.state_dir.join("device-pools.json"), pools.to_string()).unwrap();
    fleet.restart().await;
    let page = PageServer::start("mac").await;
    let load = SteadyLoad::new(20, 20);
    let link = fleet
        .connect_actions_with_load(&keys[0], &page, Arc::new(mac), true, Some(load))
        .await;
    let lab = Lab {
        fleet,
        cookie,
        agent: keys.remove(1),
    };
    eventually("the lab phones and the Mac's load", async || {
        let list = lab.get("/api/v1/devices", true).await;
        let rows = list["items"].as_array().unwrap();
        rows.len() == 5 && rows[0]["hostLoad"] == "calm"
    })
    .await;
    (lab, link, page)
}

async fn ask(hold: &mut WsByteStream<tether_hub_link::dial::HubStream>, request: Value) -> Reply {
    let request: Request = serde_json::from_value(request).unwrap();
    agent::send(hold, &request, MAX_REQUEST).await.unwrap();
    agent::receive(hold, MAX_REPLY).await.unwrap()
}

#[tokio::test]
async fn explain_says_why_each_phone_cannot_be_had() {
    let (mut lab, link, _page) = start("lab-explain", PhoneMac::default()).await;
    let row = |name: &str, reason: &str, status: &str| {
        (name.to_owned(), reason.to_owned(), status.to_owned())
    };
    let states = [
        row(IPHONE, "available", "ready"),
        row(ANDROID, "available", "ready"),
        row(LOCKED, "device_locked", "busy"),
        row(BLOCKED, "device_blocked", "busy"),
        row(CLEANING, "device_cleaning", "busy"),
        row(FOREIGN, "pool_refused", "incompatible"),
    ];
    let mut found = lab.reasons("").await;
    found.sort();
    let mut expected = states.to_vec();
    expected.sort();
    assert_eq!(found, expected);

    // Of a phone outside its pool the token learns the alias, the platform and that reason. It is
    // in no list, and without the header no answer holds any phone.
    let report = lab.get("/api/v1/devices/explain", true).await;
    let foreign = (report["items"].as_array().unwrap().iter())
        .find(|row| row["name"] == FOREIGN)
        .unwrap();
    assert_eq!(foreign["revision"], Value::Null);
    assert_eq!(foreign["osVersion"], Value::Null);
    assert!(foreign.get("lab").is_none() && !foreign.to_string().contains("private"));
    let listed = lab.get("/api/v1/devices", true).await;
    assert!(!listed.to_string().contains(FOREIGN));
    for path in ["/api/v1/devices", "/api/v1/devices/explain"] {
        assert!(!lab.get(path, false).await.to_string().contains("lab-"));
    }
    let only = format!("?sessionId={}", foreign["sessionId"].as_str().unwrap());
    assert_eq!(
        lab.reasons(&only).await,
        [row(FOREIGN, "pool_refused", "incompatible")]
    );

    // What each phone is comes before what holds it up now.
    add(&lab.fleet, &lab.cookie).await;
    let send = async |name: &str, bytes: &[u8]| {
        let body = multipart(name, bytes, &[]);
        ok(upload(&lab.fleet, &lab.cookie, "/api/v1/builds", body).await)["id"].clone()
    };
    let simulator = send("Notes.app.zip", &simulator_bundle()).await;
    let device = send("Notes.ipa", &device_ipa()).await;
    let reason = async |build: &Value, name: &str| {
        let rows = lab.reasons(&format!("?buildId={build}")).await;
        rows.into_iter().find(|row| row.0 == name).unwrap().1
    };
    assert_eq!(reason(&device, IPHONE).await, "available");
    assert_eq!(reason(&device, LOCKED).await, "device_locked");
    // It needs iOS 18, and this phone has 17.5.
    assert_eq!(reason(&device, BLOCKED).await, "os_too_old");
    assert_eq!(reason(&device, ANDROID).await, "wrong_target");
    assert_eq!(reason(&simulator, IPHONE).await, "wrong_target");
    assert_eq!(reason(&json!(1), ANDROID).await, "available");
    assert_eq!(reason(&json!(1), IPHONE).await, "wrong_target");
    let auth = format!("Bearer {}", lab.agent);
    for (id, status) in [
        ("999", StatusCode::NOT_FOUND),
        ("0", StatusCode::BAD_REQUEST),
        ("x", StatusCode::BAD_REQUEST),
        ("-1", StatusCode::BAD_REQUEST),
    ] {
        let path = format!("/api/v1/devices/explain?buildId={id}");
        let answer = lab
            .fleet
            .send("GET", &path, &[("authorization", auth.as_str())], "")
            .await;
        assert_eq!(answer.status, status, "{id}");
    }
    link.stop().await;
    lab.fleet.stop().await;
}

#[tokio::test]
async fn only_a_build_for_real_devices_reaches_a_lab_phone() {
    let mac = PhoneMac::default();
    let (mut lab, link, _page) = start("lab-installs", mac.clone()).await;
    add(&lab.fleet, &lab.cookie).await;
    let send = async |name: &str, bytes: &[u8]| {
        let body = multipart(name, bytes, &[]);
        ok(upload(&lab.fleet, &lab.cookie, "/api/v1/builds", body).await)["id"].clone()
    };
    let simulator = send("Notes.app.zip", &simulator_bundle()).await;
    let device = send("Notes.ipa", &device_ipa()).await;
    let install = |id: &Value| json!({"tool": "install_app", "arguments": {"buildId": id}});
    let arrived = || mac.arrived.lock().unwrap().clone();

    let mut iphone = lab.hold(IPHONE).await;
    for (build, sentence) in [
        (&simulator, agent::BUILD_FOR_SIMULATORS),
        (&json!(1), agent::BUILD_FOR_OTHER_PLATFORM),
    ] {
        let reply = ask(&mut iphone, install(build)).await;
        assert!(
            matches!(&reply, Reply::Failed { message } if message == sentence),
            "{sentence}"
        );
    }
    // The hub said so itself: nothing was sent.
    assert_eq!(arrived(), [""; 0]);
    let reply = ask(&mut iphone, install(&device)).await;
    assert!(matches!(reply, Reply::Done { .. }));
    let uninstall =
        json!({"tool": "uninstall_app", "arguments": {"bundle_id": "com.example.notes"}});
    assert!(matches!(
        ask(&mut iphone, uninstall).await,
        Reply::Done { .. }
    ));
    // Launch variables stay with simulators.
    let launch = json!({"tool": "launch_app",
        "arguments": {"bundle_id": "com.example.notes", "environment": {"MODE": "test"}}});
    assert!(matches!(
        ask(&mut iphone, launch).await,
        Reply::Failed { .. }
    ));
    assert_eq!(
        arrived(),
        [
            format!("install build-{device}.ipa"),
            "uninstall_app com.example.notes".into(),
        ]
    );
    drop(iphone);

    let mut android = lab.hold(ANDROID).await;
    let reply = ask(&mut android, install(&device)).await;
    assert!(
        matches!(&reply, Reply::Failed { message } if message == agent::BUILD_FOR_OTHER_PLATFORM)
    );
    let reply = ask(&mut android, install(&json!(1))).await;
    assert!(matches!(reply, Reply::Done { .. }));
    assert_eq!(arrived().last().unwrap(), "install build-1.apk");
    link.stop().await;
    lab.fleet.stop().await;
}
