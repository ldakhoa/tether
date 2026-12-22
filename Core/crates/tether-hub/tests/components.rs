//! iOS runtimes and Android images across the fleet, with a real hub, the real link and the real
//! `tether-hub` program. Only the vendors' tools on each Mac are stand-ins.

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use http::StatusCode;
use serde_json::{Value, json};
use support::{Answer, Fleet, PageServer, StandIn, eventually, scratch, wait_for};
use tether_components::Policy;
use tether_components::testing::StandIns;
use tether_hub_link::{ComponentOptions, Connector, ConnectorConfig, LinkStatus};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

const PASSWORD: &str = "correct horse passing";
const OTHERS_RUNTIME: &str = "00000000-0000-4000-9000-0000000000ff";

/// A hub with an administrator who is signed in.
struct Hub {
    fleet: Fleet,
    cookie: String,
}

impl Hub {
    async fn start(name: &str) -> Self {
        let fleet = Fleet::start(name).await;
        let setup = json!({"action": "setup", "name": "Admin", "email": "admin@example.com",
                           "password": PASSWORD});
        let answer = post(&fleet, "", "/api/account", &setup).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
        let cookie = answer.header("set-cookie").unwrap();
        let cookie = cookie.split(';').next().unwrap().to_owned();
        Self { fleet, cookie }
    }

    async fn settings(&self, settings: Value) {
        write_private(
            &self.fleet.state_dir.join("settings.json"),
            &json!({"version": 1, "settings": settings}).to_string(),
        );
        let wanted = |key: &str, plain: &str| {
            let given = settings.get(format!("component-{key}"));
            given.cloned().unwrap_or_else(|| json!(plain))
        };
        let wanted = json!({"installs": wanted("installs", "off"), "ios": wanted("ios", "any"),
                            "android": wanted("android", "any")});
        eventually("the hub applies its settings", async || {
            self.overview().await["settings"] == wanted
        })
        .await;
    }

    async fn allowing(name: &str) -> Self {
        let hub = Self::start(name).await;
        hub.allow().await;
        hub
    }

    async fn allow(&self) {
        self.settings(json!({"component-installs": "administrators"}))
            .await;
    }

    async fn overview(&self) -> Value {
        let answer = self.fleet.get("/api/components", &self.cookie).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text());
        answer.json()
    }

    async fn ask(&self, body: Value) -> Answer {
        post(&self.fleet, &self.cookie, "/api/components", &body).await
    }

    async fn install(&self, version: &str) -> String {
        let body = json!({"action": "install", "platform": "ios", "version": version,
                          "all_hosts": true});
        let answer = self.ask(body).await;
        assert_eq!(answer.status, StatusCode::ACCEPTED, "{}", answer.text());
        answer.json()["id"].as_str().unwrap().to_owned()
    }

    /// The first Mac's row of a request once `check` holds for it.
    async fn row(&self, id: &str, what: &str, check: impl Fn(&Value) -> bool) -> Value {
        let path = format!("/api/components/{id}");
        let mut row = Value::Null;
        eventually(what, async || {
            row = self.fleet.get(&path, &self.cookie).await.json()["hosts"][0].clone();
            check(&row)
        })
        .await;
        row
    }

    async fn ended(&self, id: &str) -> Value {
        self.row(id, "the Mac ends", |row| row["result"] != "working")
            .await
    }

    /// Runs the real program next to the hub.
    async fn program(&self, args: &[&str]) -> std::process::Output {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_tether-hub"));
        child.env_clear().args(args);
        child.arg("--state-dir").arg(&self.fleet.state_dir);
        tokio::task::spawn_blocking(move || child.output().unwrap())
            .await
            .unwrap()
    }

    async fn journal(&self) -> Vec<Value> {
        let answer = self.program(&["logs", "--json", "--lines", "512"]).await;
        let page: Value = serde_json::from_slice(&answer.stdout).unwrap();
        page["entries"].as_array().unwrap().clone()
    }
}

fn write_private(file: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    // Written aside and renamed: the hub reads the file whenever it changes.
    let new = file.with_extension("new");
    std::fs::write(&new, text).unwrap();
    std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::rename(new, file).unwrap();
}

async fn post(fleet: &Fleet, cookie: &str, path: &str, body: &Value) -> Answer {
    let origin = fleet.origin();
    let headers = [
        ("origin", origin.as_str()),
        ("cookie", cookie),
        ("content-type", "application/json"),
    ];
    fleet.send("POST", path, &headers, body.to_string()).await
}

/// A Mac with stand-in tools, joined to the hub.
struct Mac {
    tools: StandIns,
    link: Connector,
    folder: PathBuf,
    _page: PageServer,
}

impl Mac {
    async fn join(hub: &Hub, name: &str, policy: Policy) -> Self {
        Self::join_at(hub, name, policy, &hub.fleet.origin()).await
    }

    async fn join_at(hub: &Hub, name: &str, policy: Policy, address: &str) -> Self {
        let folder = scratch("components");
        std::fs::create_dir_all(&folder).unwrap();
        let tools = StandIns::new(&folder);
        let page = PageServer::start("mac").await;
        let token = hub.fleet.add_mac(name);
        let mut config = ConnectorConfig::new(address, token, page.address);
        config.load_source = None;
        config.reports_events = true;
        config.components = Some(ComponentOptions {
            policy,
            accept_android_licences: false,
            tools: tools.tools(),
            folder: folder.join("state"),
        });
        let link = Connector::start(config, StandIn::new("Test iPhone")).unwrap();
        wait_for(&link, |status| {
            matches!(status, LinkStatus::Connected { .. })
        })
        .await;
        let mac = Self {
            tools,
            link,
            folder,
            _page: page,
        };
        eventually("the Mac says what it allows", async || {
            hub.overview().await["hosts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|host| host["name"] == name && host["installs"] == policy.as_str())
        })
        .await;
        mac
    }

    async fn called(&self, words: &'static str) {
        let tools = self.tools.clone();
        tokio::task::spawn_blocking(move || tools.wait_for_call(words))
            .await
            .unwrap();
    }

    async fn leave(self) {
        self.link.stop().await;
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[tokio::test]
async fn an_administrator_installs_lists_and_removes_and_the_journal_says_so() {
    let hub = Hub::allowing("components-all").await;
    let mac = Mac::join(&hub, "Studio Mac", Policy::Administrators).await;
    // A pause for agents is about bookings, not about maintenance.
    tether_hub::admin::drain_agents(&hub.fleet.state, "Studio Mac", true).unwrap();

    let id = hub.install("26.0").await;
    let row = hub.ended(&id).await;
    assert_eq!(row["result"], "installed", "{row}");
    assert_eq!(row["size_bytes"], 7_000_000_000_u64);
    let again = hub.ended(&hub.install("26.0").await).await;
    assert_eq!(again["result"], "already_installed");

    let answer = hub.program(&["component", "list"]).await;
    let text = String::from_utf8(answer.stdout).unwrap();
    assert!(answer.status.success(), "{text}");
    assert!(
        text.contains("Studio Mac (installs: administrators)") && text.contains("26.0"),
        "{text}"
    );

    let remove = |dry_run: bool| {
        json!({"action": "remove", "platform": "ios", "version": "26.0",
               "hosts": ["Studio Mac"], "dry_run": dry_run})
    };
    let dry = hub.ask(remove(true)).await.json()["id"].clone();
    let row = hub.ended(dry.as_str().unwrap()).await;
    assert_eq!(row["result"], "would_remove", "{row}");
    let real = hub.ask(remove(false)).await.json()["id"].clone();
    let row = hub.ended(real.as_str().unwrap()).await;
    assert_eq!(row["result"], "removed", "{row}");

    let changes = mac.tools.changes();
    assert_eq!(
        changes.len(),
        2,
        "one installation, one removal: {changes:?}"
    );
    eventually("the journal has the whole story", async || {
        let entries = hub.journal().await;
        [
            ("component.requested", "ios-26.0"),
            ("component.install-started", "ios-26.0"),
            ("component.installed", "ios-26.0"),
            ("component.removed", "ios-26.0"),
        ]
        .iter()
        .all(|(event, key)| {
            entries
                .iter()
                .any(|entry| entry["event"] == *event && entry["device"] == *key)
        })
    })
    .await;
    mac.leave().await;
}

#[tokio::test]
async fn both_the_hub_and_the_mac_must_allow_it() {
    let hub = Hub::start("components-policy").await;
    let willing = Mac::join(&hub, "Willing Mac", Policy::Administrators).await;
    // The hub's switch is off until someone turns it on.
    let row = hub.ended(&hub.install("26.0").await).await;
    assert_eq!(
        (&row["result"], &row["by"]),
        (&json!("refused"), &json!("hub"))
    );
    assert_eq!(row["code"], "installs_off");
    // The hub's list of versions.
    hub.settings(json!({"component-installs": "administrators", "component-ios": "18"}))
        .await;
    let row = hub.ended(&hub.install("26.0").await).await;
    assert_eq!(
        (&row["code"], &row["by"]),
        (&json!("installs_off"), &json!("hub"))
    );
    let row = hub.ended(&hub.install("18.6").await).await;
    assert_eq!(row["result"], "installed", "{row}");
    willing.leave().await;

    // The Mac's own choice holds whatever the hub allows.
    let hub = Hub::allowing("components-mac-off").await;
    let unwilling = Mac::join(&hub, "Unwilling Mac", Policy::Off).await;
    let row = hub.ended(&hub.install("26.0").await).await;
    assert_eq!(
        (&row["code"], &row["by"]),
        (&json!("installs_off"), &json!("mac"))
    );
    assert!(unwilling.tools.calls().is_empty());
    unwilling.leave().await;
}

#[tokio::test]
async fn hostile_values_reach_no_mac() {
    let hub = Hub::allowing("components-hostile").await;
    let mac = Mac::join(&hub, "Studio Mac", Policy::Administrators).await;
    for version in [
        "26.0; rm -rf /",
        "26 0",
        "../26.0",
        "-buildVersion",
        "--help",
        "",
        "26.0\n",
    ] {
        for platform in ["ios", "android"] {
            let answer = hub
                .ask(
                    json!({"action": "install", "platform": platform, "version": version,
                            "all_hosts": true}),
                )
                .await;
            assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{version:?}");
            assert_eq!(answer.json()["code"], "component_unknown", "{version:?}");
        }
    }
    let mut ask = json!({"action": "install", "platform": "android", "version": "35",
                         "all_hosts": true});
    for tag in [
        "default;platform-tools",
        "../default",
        "--channel=3",
        "",
        "tag",
    ] {
        ask["tag"] = json!(tag);
        assert_eq!(
            hub.ask(ask.clone()).await.status,
            StatusCode::BAD_REQUEST,
            "{tag}"
        );
    }
    // Nothing beside the known fields, which name no command, address or path.
    ask["tag"] = json!("default");
    for field in [
        "url",
        "path",
        "package",
        "options",
        "origin",
        "accept_licences",
    ] {
        let mut more = ask.clone();
        more[field] = json!("https://example.com");
        assert_eq!(
            hub.ask(more).await.status,
            StatusCode::BAD_REQUEST,
            "{field}"
        );
    }
    ask["seconds"] = json!(1);
    assert_eq!(hub.ask(ask).await.status, StatusCode::BAD_REQUEST);
    assert!(mac.tools.calls().is_empty());
    mac.leave().await;
}

#[tokio::test]
async fn only_an_administrator_may_ask() {
    let fleet = Fleet::start("components-callers").await;
    // Joined by an invitation of a hub without accounts: a member, not an administrator.
    let member = fleet.join().await;
    let ask = json!({"action": "list", "all_hosts": true});
    for (cookie, expected) in [
        (member.as_str(), StatusCode::FORBIDDEN),
        ("", StatusCode::UNAUTHORIZED),
    ] {
        for path in ["/api/components", "/api/components/some-request"] {
            assert_eq!(fleet.get(path, cookie).await.status, expected, "{path}");
        }
        let answer = post(&fleet, cookie, "/api/components", &ask).await;
        assert_eq!(answer.status, expected);
    }

    // An administrator's cookie sent by another site's page.
    let hub = Hub::allowing("components-origin").await;
    let headers = [
        ("origin", "https://other.example.com"),
        ("cookie", hub.cookie.as_str()),
        ("content-type", "application/json"),
    ];
    let answer = hub
        .fleet
        .send("POST", "/api/components", &headers, ask.to_string())
        .await;
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
}

/// A way to the hub that can be cut.
struct Wire {
    address: String,
    lines: Arc<tokio::sync::Mutex<JoinSet<()>>>,
}

impl Wire {
    async fn to(hub: &Hub) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let lines: Arc<tokio::sync::Mutex<JoinSet<()>>> = Arc::default();
        let (kept, target) = (Arc::clone(&lines), hub.fleet.address);
        tokio::spawn(async move {
            while let Ok((mut near, _)) = listener.accept().await {
                kept.lock().await.spawn(async move {
                    if let Ok(mut far) = TcpStream::connect(target).await {
                        let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
                    }
                });
            }
        });
        Self { address, lines }
    }

    async fn cut(&self) {
        self.lines.lock().await.shutdown().await;
    }
}

#[tokio::test]
async fn a_lost_link_leaves_the_end_unknown_until_the_mac_is_back() {
    let hub = Hub::allowing("components-lost").await;
    let wire = Wire::to(&hub).await;
    let mac = Mac::join_at(&hub, "Studio Mac", Policy::Administrators, &wire.address).await;
    mac.tools.mode("slow");
    let id = hub.install("26.0").await;
    mac.called("xcodebuild").await;
    let row = hub
        .row(&id, "the download is reported", |row| {
            row["phase"] == "downloading" && row["percent"].is_u64()
        })
        .await;
    assert_eq!(row["result"], "working");

    wire.cut().await;
    // The Mac may be back within a second and then says that it still works on it.
    let row = hub
        .row(&id, "the hub notices or hears again", |row| {
            row["code"] == "outcome_unknown" || row["result"] == "working"
        })
        .await;
    if row["result"] != "working" {
        assert_eq!(row["result"], "unknown", "{row}");
    }
    mac.tools.go();
    let row = hub
        .row(&id, "the Mac reports the end", |row| {
            row["result"] == "installed"
        })
        .await;
    assert!(row["code"].is_null(), "{row}");
    let changes = mac.tools.changes();
    assert_eq!(changes.len(), 1, "never started again: {changes:?}");
    mac.leave().await;
}

#[tokio::test]
async fn a_restarted_hub_starts_nothing_again_and_still_sees_the_macs_work() {
    let mut hub = Hub::allowing("components-restart").await;
    let mac = Mac::join(&hub, "Studio Mac", Policy::Administrators).await;
    mac.tools.mode("slow");
    let id = hub.install("26.0").await;
    mac.called("xcodebuild").await;
    hub.fleet.restart().await;
    // Started from a test, the hub reads its settings file only a moment later.
    hub.allow().await;
    eventually("the Mac tells the new hub what runs", async || {
        hub.overview().await["hosts"][0]["running"][0]["component"] == "ios-26.0"
    })
    .await;
    let forgotten = hub
        .fleet
        .get(&format!("/api/components/{id}"), &hub.cookie)
        .await;
    assert_eq!(forgotten.status, StatusCode::NOT_FOUND);
    // Asking again joins what runs.
    let second = hub.install("26.0").await;
    mac.tools.go();
    let row = hub.ended(&second).await;
    assert!(
        row["result"] == "installed" || row["result"] == "already_installed",
        "{row}"
    );
    let changes = mac.tools.changes();
    assert_eq!(changes.len(), 1, "{changes:?}");
    mac.leave().await;
}

/// Ten Macs at once, each under its own policy, disk and tools.
#[tokio::test]
async fn ten_macs_each_answer_for_themselves_and_the_command_succeeds_only_for_all() {
    let hub = Hub::allowing("components-ten").await;
    let mut macs = Vec::new();
    for (name, mode) in [
        ("Mac 1", ""),
        ("Mac 2", ""),
        ("Mac 3", ""),
        ("Mac 4", "fail"),
        ("Mac 5", "full"),
        ("Mac 6", "unknown"),
        ("Mac 7", ""),
    ] {
        let mac = Mac::join(&hub, name, Policy::Administrators).await;
        mac.tools.mode(mode);
        macs.push(mac);
    }
    macs[1].tools.add_runtime(OTHERS_RUNTIME, "26.0", "Ready");
    macs[6].tools.set_free(1_000_000_000);
    macs.push(Mac::join(&hub, "Mac 8", Policy::Off).await);
    // A Mac from before this feature, and one that is away.
    let page = PageServer::start("mac").await;
    let older = hub
        .fleet
        .connect(
            &hub.fleet.add_mac("Mac 9"),
            &page,
            StandIn::new("Test iPhone"),
        )
        .await;
    hub.fleet.add_mac("Mac 10");

    let all = [
        "component",
        "install",
        "ios",
        "26.0",
        "--all-hosts",
        "--json",
    ];
    let answer = hub.program(&all).await;
    assert_eq!(answer.status.code(), Some(1));
    let said = String::from_utf8(answer.stderr).unwrap();
    assert!(
        said.contains("7 of 10 Macs do not have it installed."),
        "{said}"
    );
    let view: Value = serde_json::from_slice(&answer.stdout).unwrap();
    let rows = view["hosts"].as_array().unwrap();
    let row = |name: &str| rows.iter().find(|row| row["name"] == name).unwrap();
    for (name, result, code) in [
        ("Mac 1", "installed", None),
        ("Mac 2", "already_installed", None),
        ("Mac 3", "installed", None),
        ("Mac 4", "failed", Some("install_failed")),
        ("Mac 5", "failed", Some("insufficient_disk")),
        ("Mac 6", "failed", Some("component_unknown")),
        ("Mac 7", "refused", Some("insufficient_disk")),
        ("Mac 8", "refused", Some("installs_off")),
        ("Mac 9", "skipped", Some("mac_too_old")),
        ("Mac 10", "skipped", Some("host_offline")),
    ] {
        assert_eq!(row(name)["result"], result, "{}", row(name));
        assert_eq!(row(name)["code"].as_str(), code, "{}", row(name));
    }
    assert!(row("Mac 7")["missing_bytes"].as_u64().unwrap() > 7_000_000_000);
    // What the tools printed stays on the Mac.
    for output in [&answer.stdout, said.as_bytes()] {
        assert!(!String::from_utf8_lossy(output).contains("secret tool output"));
    }

    let good = [
        "component",
        "install",
        "ios",
        "26.0",
        "--host",
        "Mac 1",
        "--host",
        "Mac 3",
    ];
    let answer = hub.program(&good).await;
    assert!(answer.status.success(), "{answer:?}");
    let text = String::from_utf8(answer.stdout).unwrap();
    assert!(text.contains("Mac 3: already installed"), "{text}");
    let nobody = [
        "component",
        "install",
        "ios",
        "26.0",
        "--host",
        "Mac 1",
        "--host",
        "Nobody",
    ];
    let answer = hub.program(&nobody).await;
    assert_eq!(answer.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&answer.stderr).contains("Nothing was started"));
    older.stop().await;
    for mac in macs {
        mac.leave().await;
    }
}
