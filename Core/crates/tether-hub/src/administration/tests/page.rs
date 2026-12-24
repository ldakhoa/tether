//! What an administrator changes on the fleet page: first who is refused, and that a refusal
//! leaves every file as it was.

use std::collections::BTreeMap;
use std::io;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::alerts::delivery::{Network, Pending, Stream};

mod files;

/// Each file the page changes.
const FILES: [&str; 5] = [
    "hub.json",
    "settings.json",
    "alerts.json",
    "launch-defaults.json",
    "device-pools.json",
];
const ISSUER: &str = "https://sso.example.com";
const MAC: &str = "0123456789012345678901";
const CI: &str = "ci-0000000000000000001";

/// Finds one public address for every name, or one of the hub's own network.
#[derive(Default)]
struct Names {
    inside: AtomicBool,
}

impl Network for Names {
    fn resolve<'a>(&'a self, _host: &'a str) -> Pending<'a, Vec<SocketAddr>> {
        let address = if self.inside.load(Ordering::SeqCst) {
            "10.0.0.7:443"
        } else {
            "8.8.8.8:443"
        };
        Box::pin(async move { Ok(vec![address.parse().unwrap()]) })
    }

    fn connect<'a>(
        &'a self,
        _host: &'a str,
        addresses: Vec<SocketAddr>,
    ) -> Pending<'a, Box<dyn Stream>> {
        assert!(!addresses[0].ip().to_string().starts_with("10."));
        Box::pin(async move { Err(io::Error::other("nobody answers here")) })
    }
}

/// A hub with an administrator who is signed in, a second one, and a Mac with a device token.
struct Page {
    folder: tempfile::TempDir,
    shared: Arc<Shared>,
    by: By,
    names: Arc<Names>,
}

impl Page {
    fn open() -> Self {
        let folder = tempfile::tempdir().unwrap();
        // The tests change the settings through the file, as the hub's operator does.
        let settings = json!({"version": 1, "settings": {"admin-tokens": "on"}});
        write(folder.path(), "settings.json", &settings.to_string());
        let (shared, key) = hub(folder.path());
        shared.follow_settings();
        edit(&shared, |team| {
            let mut second = team["people"][0].clone();
            for (field, value) in [
                ("id", "second"),
                ("key", "second-key"),
                ("name", "Bea"),
                ("email", "bea@example.com"),
            ] {
                second[field] = value.into();
            }
            second["tokens"] = json!([]);
            team["people"].as_array_mut().unwrap().push(second);
        });
        add_token(&shared, CI, None, 0);
        add_token(&shared, MAC, Some("studio-mac"), 0);
        crate::admin::add_host(&shared.state, "Studio Mac").unwrap();
        (shared.state)
            .update(|fleet| {
                fleet.hosts[0].token_hash = format!("hash-{MAC}");
                Ok::<_, Error>(())
            })
            .unwrap();
        shared.refresh();
        let names = Arc::new(Names::default());
        shared.alerts.reach(names.clone());
        let cookie = shared.open_session(key, accounts::LIFETIME, 20);
        let by = By::Person(shared.member(&cookie).unwrap());
        Self {
            folder,
            shared,
            by,
            names,
        }
    }

    /// The second administrator, signed in.
    fn second(&self) -> By {
        let cookie = (self.shared).open_session("second-key".into(), accounts::LIFETIME, 20);
        By::Person(self.shared.member(&cookie).unwrap())
    }

    fn write(&self, file: &str, text: &str) {
        write(self.folder.path(), file, text);
    }

    fn with_proxy(&self) {
        let settings = json!({"version": 1, "header": "x-signed-token", "issuer": ISSUER,
            "keys_url": "https://sso.example.com/keys", "audience": "fleet"});
        self.write("sign-in-proxy.json", &settings.to_string());
    }

    fn files(&self) -> BTreeMap<&'static str, Option<Vec<u8>>> {
        (FILES.into_iter())
            .map(|file| (file, std::fs::read(self.folder.path().join(file)).ok()))
            .collect()
    }

    fn stored(&self, file: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.folder.path().join(file)).unwrap()).unwrap()
    }

    async fn ask(&self, by: &By, action: Action, body: Value) -> Answer {
        if let Err(refused) = admit(&self.shared, by, &action) {
            return refused;
        }
        run(&self.shared, by, action, false, Some(body)).await
    }

    async fn read(&self, action: Action) -> Value {
        let (status, view) = self.ask(&self.by, action, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        view
    }

    async fn version(&self, action: Action) -> Value {
        self.read(action).await["version"].clone()
    }

    /// `body` with the version the page read just now.
    async fn change(&self, read: Action, action: Action, mut body: Value) -> Answer {
        body["version"] = self.version(read).await;
        self.ask(&self.by, action, body).await
    }

    /// What was recorded of changes: the word, the names and who.
    fn changes(&self) -> Vec<(String, Vec<String>, Option<String>)> {
        (self.shared.notices.events.kept().into_iter())
            .filter(|(event, ..)| *event == Event::AdminChanged)
            .map(|(_, _, detail)| {
                let reason = detail.reason.unwrap_or_default();
                (reason, detail.more.keys, detail.actor)
            })
            .collect()
    }

    /// Every change of the page with a body that would be taken, except for [`Action::AddInvite`],
    /// which a hub with accounts takes from nobody.
    async fn all_changes(&self) -> Vec<(Action, Value)> {
        let settings = self.version(Action::Settings).await;
        let alerts = self.version(Action::Alerts).await;
        let defaults = self.version(Action::LaunchDefaults).await;
        let pools = self.version(Action::DevicePools).await;
        let links = self.version(Action::SignInLinks).await;
        let app = || "com.example.notes".to_owned();
        vec![
            (
                Action::Set,
                json!({"version": settings, "set": {"lease-max": "2h"}}),
            ),
            (
                Action::AddHost,
                json!({"name": "Attic Mac", "confirm": "Attic Mac"}),
            ),
            (Action::UpdateHosts, json!({"all": true})),
            (Action::AddInvite, json!({"name": "Guests"})),
            (Action::RemoveInvite("guests".into()), Value::Null),
            (
                Action::SetAlert("ops".into()),
                json!({"version": alerts, "type": "webhook", "events": ["mac.offline"],
                    "url": "https://alerts.example.com/in", "secret": "a-secret-of-its-own"}),
            ),
            (
                Action::RemoveAlert("kept".into()),
                json!({"version": alerts}),
            ),
            (Action::TestAlert("kept".into()), Value::Null),
            (
                Action::SetLaunchDefaults(app()),
                json!({"version": defaults, "variables": {"APP_SERVER": "https://example.com"}}),
            ),
            (
                Action::RemoveLaunchDefaults(app()),
                json!({"version": defaults}),
            ),
            (
                Action::SetDevicePools,
                json!({"version": pools, "yes": true,
                    "pools": [{"mac": MAC, "mode": "shared", "tokens": []}]}),
            ),
            (
                Action::LinkSignIn,
                json!({"version": links, "email": "bea@example.com", "subject": "bea-1"}),
            ),
            (
                Action::UnlinkSignIn,
                json!({"version": links, "email": "bea@example.com"}),
            ),
        ]
    }

    /// Something of everything that can be changed.
    fn furnish(&self) {
        self.write(
            "alerts.json",
            &json!({"destinations": [{"name": "kept", "type": "webhook", "events": ["*"],
                "url": "https://kept.example.com/in"}]})
            .to_string(),
        );
        self.write(
            "launch-defaults.json",
            &json!({"com.example.notes": {"arguments": {"mode": "demo"}}}).to_string(),
        );
        self.write(
            "device-pools.json",
            &json!([{"mac": MAC, "mode": "shared", "tokens": [CI]}]).to_string(),
        );
        self.with_proxy();
        self.shared.follow_launch_defaults();
        self.shared.follow_pools();
    }
}

/// Puts a file of the operator there, private and all at once.
fn write(folder: &Path, file: &str, text: &str) {
    let partial = folder.join("partial");
    std::fs::write(&partial, text).unwrap();
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::rename(partial, folder.join(file)).unwrap();
}

fn code(answer: &Value) -> &str {
    answer["code"].as_str().unwrap_or_default()
}

/// Every action that changes something, so that the list above stays whole.
#[tokio::test]
async fn the_changes_of_the_page_are_all_here() {
    let page = Page::open();
    page.furnish();
    let listed: HashSet<&str> = (page.all_changes().await.iter())
        .map(|(action, _)| action.word())
        .collect();
    for (method, path) in PAGE {
        let action = Action::parse(&method, path).unwrap();
        assert_eq!(action.widens(), method != Method::GET, "{path}");
        assert!(!action.for_token(), "{path}");
        if action.widens() {
            assert!(listed.contains(action.word()), "{path}");
        }
    }
}

/// The routes only a person on the page and the hub's own computer reach.
const PAGE: [(Method, &str); 20] = [
    (Method::PATCH, "settings"),
    (Method::POST, "hosts"),
    (Method::POST, "hosts/update"),
    (Method::GET, "hosts/updates/latest"),
    (Method::GET, "invites"),
    (Method::POST, "invites"),
    (Method::DELETE, "invites/guests"),
    (Method::GET, "alerts"),
    (Method::PUT, "alerts/ops"),
    (Method::DELETE, "alerts/ops"),
    (Method::POST, "alerts/ops/test"),
    (Method::GET, "launch-defaults"),
    (Method::PUT, "launch-defaults/com.example.notes"),
    (Method::DELETE, "launch-defaults/com.example.notes"),
    (Method::GET, "device-pools"),
    (Method::PUT, "device-pools"),
    (Method::GET, "sign-in-links"),
    (Method::POST, "sign-in-links"),
    (Method::DELETE, "sign-in-links"),
    (Method::GET, "access"),
];

#[tokio::test]
async fn an_administrator_token_reaches_none_of_it() {
    let page = Page::open();
    page.furnish();
    let changes = page.all_changes().await;
    let before = page.files();
    let token = with_token(&page.shared);
    // Making the token changed the accounts.
    let before = BTreeMap::from([("hub.json", page.files()["hub.json"].clone())])
        .into_iter()
        .chain(before.into_iter().filter(|(file, _)| *file != "hub.json"))
        .collect::<BTreeMap<_, _>>();
    for (action, body) in changes {
        let said = format!("{action:?}");
        let (status, answer) = admit(&page.shared, &token, &action).unwrap_err();
        assert_eq!(status, StatusCode::FORBIDDEN, "{said}");
        assert_eq!(answer["error"], NOT_WITH_A_TOKEN, "{said}");
        // Not even where the first check was left out.
        let (status, _) = run(&page.shared, &token, action, false, Some(body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{said}");
    }
    for action in [
        Action::Alerts,
        Action::LaunchDefaults,
        Action::DevicePools,
        Action::SignInLinks,
        Action::Invites,
        Action::Access,
        Action::HostUpdate("latest".into()),
    ] {
        let (status, _) = page.ask(&token, action.clone(), Value::Null).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{action:?}");
    }
    assert_eq!(page.files(), before);
    assert!(page.changes().is_empty());
}

#[tokio::test]
async fn whoever_is_no_administrator_any_more_changes_nothing() {
    for role in ["developer", "qa", "viewer"] {
        let page = Page::open();
        page.furnish();
        let changes = page.all_changes().await;
        for (action, _) in &changes {
            admit(&page.shared, &page.by, action).unwrap();
        }
        // The role goes while the bodies still arrive.
        edit(&page.shared, |team| team["people"][0]["role"] = role.into());
        let before = page.files();
        for (action, body) in changes {
            let said = format!("{role} {action:?}");
            let (status, _) = run(&page.shared, &page.by, action, false, Some(body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{said}");
        }
        assert_eq!(page.files(), before, "{role}");
        assert!(page.changes().is_empty());
    }
}

/// The last question is asked with the file's lock held, about the accounts as the file has them:
/// somebody else's command may have taken the role since the hub looked.
#[tokio::test]
async fn the_role_is_asked_for_once_more_right_before_the_change() {
    let page = Page::open();
    page.furnish();
    let sent = editing::version(&page.shared, "settings.json");
    demote(&page.shared);
    let refused = editing::lock(&page.shared, &page.by, "settings.json", &sent, || {
        Value::Null
    });
    let Err((status, _)) = refused else {
        panic!("the lock is given to somebody who is no administrator");
    };
    assert_eq!(status, StatusCode::FORBIDDEN);
    // The lock was given back.
    drop(page.shared.state.lock().unwrap());
}

#[tokio::test]
async fn the_setting_turns_every_change_off_and_leaves_what_is_read() {
    let page = Page::open();
    page.furnish();
    let changes = page.all_changes().await;
    let version = page.version(Action::Settings).await;
    let off = json!({"version": version, "set": {"web-administration": "off"}});
    let (status, answer) = page.ask(&page.by, Action::Set, off.clone()).await;
    assert_eq!(
        (status, code(&answer)),
        (StatusCode::CONFLICT, "confirmation_needed"),
        "{answer}"
    );
    let mut sure = off;
    sure["yes"] = true.into();
    let (status, answer) = page.ask(&page.by, Action::Set, sure).await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let before = page.files();
    for (action, body) in changes {
        let said = format!("{action:?}");
        let (status, answer) = admit(&page.shared, &page.by, &action).unwrap_err();
        assert_eq!(
            (status, code(&answer)),
            (StatusCode::FORBIDDEN, "web_administration_off"),
            "{said}"
        );
        let (status, _) = run(&page.shared, &page.by, action, false, Some(body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{said}");
    }
    // It cannot be turned on again from here, by nobody and in no words.
    for on in [json!("on"), json!("ON"), Value::Null] {
        let body = json!({"version": page.version(Action::Settings).await,
            "set": {"web-administration": on}, "yes": true});
        let (status, _) = page.ask(&page.by, Action::Set, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    assert_eq!(page.files(), before);
    for action in [Action::Alerts, Action::DevicePools, Action::LaunchDefaults] {
        page.read(action).await;
    }
    // What the page could do before this setting stays with it.
    admit(&page.shared, &page.by, &Action::Revoke).unwrap();
    // The hub's own computer is not concerned.
    let body = json!({"name": "Attic Mac", "confirm": "Attic Mac"});
    let (status, answer) = page.ask(&By::Local, Action::AddHost, body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test]
async fn a_change_to_what_is_another_by_now_saves_nothing_and_shows_it() {
    let page = Page::open();
    page.furnish();
    let changes = page.all_changes().await;
    // Everything is changed at the terminal.
    crate::settings::update(&page.shared.state, |values| {
        values.insert("lease-max".into(), "3h".into());
        Ok(())
    })
    .unwrap();
    page.write(
        "alerts.json",
        &json!({"destinations": [{"name": "kept", "type": "webhook", "events": ["disk.low"],
            "url": "https://kept.example.com/in"}]})
        .to_string(),
    );
    page.write("launch-defaults.json", "{}");
    page.write("device-pools.json", "[]");
    crate::accounts::sign_in_proxy::link(&page.shared.state, "bea@example.com", ISSUER, "somebody")
        .unwrap();
    page.shared.refresh();
    let before = page.files();
    let mut asked = 0;
    for (action, body) in changes {
        if body["version"].is_null() {
            continue;
        }
        asked += 1;
        let said = format!("{action:?}");
        let (status, answer) = page.ask(&page.by, action, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{said}: {answer}");
        assert_eq!(code(&answer), "changed_meanwhile", "{said}: {answer}");
        // What is there now can be shown at once, and changed with its version.
        assert!(answer["current"]["version"].is_string(), "{said}");
    }
    assert_eq!(asked, 8);
    assert_eq!(page.files(), before);
    assert!(page.changes().is_empty());
}

#[tokio::test]
async fn two_changes_at_once_leave_one_of_them() {
    let page = Page::open();
    let version = page.version(Action::Settings).await;
    let body = |length: &str| json!({"version": version, "set": {"lease-max": length}});
    let second = page.second();
    let (one, other) = tokio::join!(
        page.ask(&page.by, Action::Set, body("2h")),
        page.ask(&second, Action::Set, body("4h")),
    );
    let mut statuses = [one.0, other.0];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    let (kept, late) = if one.0 == StatusCode::OK {
        ("2h", other.1)
    } else {
        ("4h", one.1)
    };
    assert_eq!(page.stored("settings.json")["settings"]["lease-max"], kept);
    assert_eq!(code(&late), "changed_meanwhile");
    assert_eq!(page.changes().len(), 1);
}

#[tokio::test]
async fn a_link_in_place_of_a_file_is_left_alone() {
    let page = Page::open();
    page.furnish();
    let changes = page.all_changes().await;
    let elsewhere = tempfile::tempdir().unwrap();
    for file in [
        "settings.json",
        "alerts.json",
        "launch-defaults.json",
        "device-pools.json",
    ] {
        let (here, there) = (page.folder.path().join(file), elsewhere.path().join(file));
        std::fs::rename(&here, &there).unwrap();
        std::os::unix::fs::symlink(&there, &here).unwrap();
    }
    let read = || -> Vec<Vec<u8>> {
        let mut files: Vec<_> = (std::fs::read_dir(elsewhere.path()).unwrap())
            .map(|entry| entry.unwrap().path())
            .collect();
        files.sort();
        files
            .iter()
            .map(|file| std::fs::read(file).unwrap())
            .collect()
    };
    let before = read();
    for (action, body) in changes {
        let of_a_file = matches!(
            action,
            Action::Set
                | Action::SetAlert(_)
                | Action::RemoveAlert(_)
                | Action::SetLaunchDefaults(_)
                | Action::RemoveLaunchDefaults(_)
                | Action::SetDevicePools
        );
        if of_a_file {
            let said = format!("{action:?}");
            let (status, answer) = page.ask(&page.by, action, body).await;
            assert_eq!(status, StatusCode::CONFLICT, "{said}: {answer}");
            assert_eq!(code(&answer), "local_only", "{said}: {answer}");
        }
    }
    assert_eq!(read(), before);
    for file in [
        "settings.json",
        "alerts.json",
        "launch-defaults.json",
        "device-pools.json",
    ] {
        let found = page.folder.path().join(file).symlink_metadata().unwrap();
        assert!(found.is_symlink(), "{file}");
    }
}

// MARK: Settings

#[tokio::test]
async fn settings_change_together_or_not_at_all() {
    let page = Page::open();
    let set = async |set: Value| {
        page.change(Action::Settings, Action::Set, json!({"set": set}))
            .await
    };
    let before = page.files();
    let long = "9".repeat(2000);
    for (values, status, word) in [
        (json!({}), 400, ""),
        (json!({"no-such-setting": "1"}), 400, ""),
        (json!({"lease-max": "2h", "lease-idle": "1s"}), 400, ""),
        (
            json!({"lease-max": "2h", "public-origin": "https://x.example.com"}),
            403,
            "local_only",
        ),
        (json!({"listen": null}), 403, "local_only"),
        (json!({"trusted-proxies": "192.0.2.4"}), 403, "local_only"),
        (json!({"admission-command": "/bin/sh"}), 403, "local_only"),
        (json!({"web-root": "/Users/someone"}), 403, "local_only"),
        (json!({"state-dir": "/Users/someone"}), 403, "local_only"),
        (
            json!({"tunnel": "/Users/someone/tunnel.json"}),
            403,
            "local_only",
        ),
        (json!({"https": "192.0.2.4"}), 403, "local_only"),
        (json!({"session-grace": "10m"}), 409, "local_only"),
        (json!({"lease-max": true}), 400, ""),
        (json!({"lease-max": ["2h"]}), 400, ""),
        (json!({"lease-max": long}), 400, ""),
        (json!({"component-ios": "18\n26"}), 400, ""),
        // Each is fine and both are not.
        (json!({"lease-max": "1m", "lease-default": "30m"}), 400, ""),
    ] {
        let said = values.to_string().chars().take(80).collect::<String>();
        let (answered, answer) = set(values).await;
        assert_eq!(answered.as_u16(), status, "{said}: {answer}");
        assert_eq!(code(&answer), word, "{said}: {answer}");
        let error = answer["error"].as_str().unwrap();
        let folder = page.folder.path().to_str().unwrap();
        assert!(!error.contains(folder), "{said}: {error}");
    }
    let many: serde_json::Map<String, Value> = (0..2000)
        .map(|n| (format!("key-{n}"), json!("1")))
        .collect();
    assert_eq!(set(Value::Object(many)).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(page.files(), before);
    assert!(page.changes().is_empty());

    let (status, view) = set(json!({"lease-max": "2h", "queue-per-mac": 9})).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    // The running hub goes by them, and the terminal reads the same file.
    assert_eq!(page.shared.limits().lease_max, 7200);
    let file = crate::settings::read(page.folder.path()).unwrap();
    assert_eq!(
        (&file["lease-max"][..], &file["queue-per-mac"][..]),
        ("2h", "9")
    );
    let row = |key: &str| {
        (view["settings"].as_array().unwrap().iter())
            .find(|row| row["key"] == key)
            .unwrap()
            .clone()
    };
    assert_eq!(row("lease-max")["value"], "2h");
    assert_eq!(row("lease-max")["kind"], "span");
    assert_eq!(row("lease-max")["editable"], true);
    assert_eq!(row("lease-max")["most"], 12 * 3600);
    assert_eq!(row("listen")["editable"], "local_only");
    assert_eq!(row("session-grace")["editable"], "restart");
    let actor = page.by.actor().map(str::to_owned);
    assert_eq!(
        page.changes(),
        [(
            "settings".to_owned(),
            vec!["lease-max".to_owned(), "queue-per-mac".to_owned()],
            actor
        )]
    );
    // Null gives the default back, and a change that changes nothing is no event.
    let (status, _) = set(json!({"lease-max": null, "queue-per-mac": "9"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page.shared.limits().lease_max, 3600);
    assert_eq!(page.changes().len(), 2);
    assert_eq!(set(json!({"queue-per-mac": "9"})).await.0, StatusCode::OK);
    assert_eq!(page.changes().len(), 2);
}

#[tokio::test]
async fn a_dry_run_of_settings_says_what_would_change() {
    let page = Page::open();
    let before = page.files();
    let ask = json!({"set": {"admin-tokens": "off", "lease-max": "2h"}, "dry_run": true});
    let (status, answer) = page.change(Action::Settings, Action::Set, ask).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["changes"],
        json!([{"key": "admin-tokens", "from": "on", "to": "off"},
            {"key": "lease-max", "from": null, "to": "2h"}])
    );
    assert_eq!(page.files(), before);
    assert!(page.changes().is_empty());
}

#[tokio::test]
async fn a_value_the_hub_refuses_in_its_file_is_said_and_can_be_repaired_here() {
    let page = Page::open();
    let wrong = json!({"version": 1, "settings": {"admin-tokens": "on", "lease-max": "never"}});
    page.write("settings.json", &wrong.to_string());
    let view = page.read(Action::Settings).await;
    assert_eq!(view["file_refused"], true);
    let fault = view["fault"].as_str().unwrap();
    assert!(fault.contains("lease-max"), "{fault}");
    let folder = page.folder.path().to_str().unwrap();
    assert!(!fault.contains(folder), "{fault}");
    let ask = json!({"set": {"lease-max": "2h"}});
    let (status, view) = page.change(Action::Settings, Action::Set, ask).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["file_refused"], false);
    assert_eq!(page.shared.limits().lease_max, 7200);

    // A file that is no settings file at all is left as it is.
    page.write("settings.json", "{\"version\": 1, ");
    let before = page.files();
    let ask = json!({"set": {"lease-max": "3h"}});
    let (status, answer) = page.change(Action::Settings, Action::Set, ask).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert!(
        !answer["error"].as_str().unwrap().contains(folder),
        "{answer}"
    );
    assert_eq!(page.files(), before);
    assert_eq!(page.shared.limits().lease_max, 7200);
}

// MARK: Macs and invitations

#[tokio::test]
async fn a_mac_is_added_with_its_name_said_twice_and_its_token_shown_once() {
    let page = Page::open();
    let before = page.files();
    let ask = async |body: Value| page.ask(&page.by, Action::AddHost, body).await;
    for (body, status) in [
        (json!({"name": "Attic Mac"}), StatusCode::CONFLICT),
        (
            json!({"name": "Attic Mac", "confirm": "Attic"}),
            StatusCode::CONFLICT,
        ),
        (json!({"confirm": "Attic Mac"}), StatusCode::BAD_REQUEST),
        (json!({"name": "", "confirm": ""}), StatusCode::BAD_REQUEST),
        (
            json!({"name": "---", "confirm": "---"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"name": "Attic\u{1b}[2J", "confirm": "Attic\u{1b}[2J"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"name": "a".repeat(101), "confirm": "a".repeat(101)}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"name": "studio mac", "confirm": "studio mac"}),
            StatusCode::CONFLICT,
        ),
        (
            json!({"name": "Attic", "confirm": "Attic", "token": "mine"}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (answered, answer) = ask(body.clone()).await;
        assert_eq!(answered, status, "{body}: {answer}");
        assert!(answer["token"].is_null());
    }
    assert_eq!(page.files(), before);

    let (status, added) = ask(json!({"name": "Attic Mac", "confirm": "Attic Mac"})).await;
    assert_eq!(status, StatusCode::OK, "{added}");
    assert_eq!(
        added["host"],
        json!({"id": "attic-mac", "name": "Attic Mac"})
    );
    let token = added["token"].as_str().unwrap();
    assert!(
        added["command"]
            .as_str()
            .unwrap()
            .starts_with("tether serve --hub ")
    );
    assert!(!added["command"].as_str().unwrap().contains(token));
    // The hub knows the Mac at once, and nothing of the token is kept or told again.
    let record = page.shared.fleet().hosts.last().unwrap().clone();
    assert_eq!(record.id, "attic-mac");
    assert_eq!(record.token_hash, crate::secrets::hash(token));
    let kept = String::from_utf8(page.files()["hub.json"].clone().unwrap()).unwrap();
    assert!(!kept.contains(token));
    assert_eq!(page.changes().len(), 1);
}

#[tokio::test]
async fn one_administrator_adds_ten_macs_in_an_hour() {
    let page = Page::open();
    let ask = async |by: &By, n: usize| {
        let name = format!("Mac {n}");
        let body = json!({"name": name, "confirm": name});
        page.ask(by, Action::AddHost, body).await
    };
    for n in 0..10 {
        assert_eq!(ask(&page.by, n).await.0, StatusCode::OK);
    }
    let (status, answer) = ask(&page.by, 10).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
    assert_eq!(page.shared.fleet().hosts.len(), 11);
    assert_eq!(ask(&page.second(), 10).await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_hub_with_accounts_makes_no_join_links_and_takes_old_ones_away() {
    let page = Page::open();
    let (status, answer) = page
        .ask(&page.by, Action::AddInvite, json!({"name": "Guests"}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert!(answer["link"].is_null());
    // One from before the accounts.
    (page.shared.state)
        .update(|fleet| {
            fleet.invites.push(crate::store::InviteRecord {
                id: "guests".into(),
                name: "Guests".into(),
                secret_hash: "hash".into(),
                created_at: 1,
            });
            Ok::<_, Error>(())
        })
        .unwrap();
    page.shared.refresh();
    let list = page.read(Action::Invites).await;
    assert_eq!(
        list,
        json!({"invites": [{"id": "guests", "name": "Guests", "created": 1}], "accounts": true})
    );
    let remove = |name: &str| Action::RemoveInvite(name.into());
    assert_eq!(
        page.ask(&page.by, remove("others"), Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    let (status, answer) = page.ask(&page.by, remove("Guests"), Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(page.shared.fleet().invites.is_empty());
}

// MARK: Updates

#[tokio::test]
async fn an_update_is_to_a_release_and_a_dry_run_asks_no_mac() {
    let page = Page::open();
    let ask = async |body: Value| page.ask(&page.by, Action::UpdateHosts, body).await;
    for body in [
        json!({}),
        json!({"hosts": []}),
        json!({"all": true, "hosts": ["studio-mac"]}),
        json!({"all": true, "version": "main"}),
        json!({"all": true, "version": "https://example.com/tether.zip"}),
        json!({"all": true, "version": "1.2.3-local"}),
        json!({"all": true, "url": "https://example.com/tether.zip"}),
        json!({"hosts": ["no-such-mac"]}),
    ] {
        let (status, answer) = ask(body.clone()).await;
        assert!(status.is_client_error(), "{body}: {answer}");
    }
    assert!(page.shared.updates.latest().is_none());
    let (status, _) = page
        .ask(&page.by, Action::HostUpdate("latest".into()), Value::Null)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, plan) = ask(json!({"all": true, "dry_run": true})).await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["hosts"][0]["id"], "studio-mac");
    assert!(page.shared.updates.latest().is_none(), "nothing began");

    // A Mac that is away is skipped, and the page can ask what became of it.
    let (status, begun) = ask(json!({"all": true})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{begun}");
    let id = begun["id"].as_str().unwrap().to_owned();
    let view = page.read(Action::HostUpdate(id.clone())).await;
    assert_eq!(view["id"], id);
}

#[tokio::test]
async fn one_update_of_the_macs_runs_at_a_time() {
    let hub = lab_tests::lab_hub(None);
    let features = crate::fleet::HostFeatures {
        updates: true,
        ..lab_tests::lab_features()
    };
    let _mac = lab_tests::connect(&hub, features, vec![]);
    let ask = async || {
        let body = json!({"all": true, "now": true});
        run(
            &hub.shared,
            &By::Local,
            Action::UpdateHosts,
            false,
            Some(body),
        )
        .await
    };
    // The Mac did not say yet whether it may be updated, so the first request waits for it.
    let (status, begun) = ask().await;
    assert_eq!(status, StatusCode::ACCEPTED, "{begun}");
    let (status, second) = ask().await;
    assert_eq!(status, StatusCode::CONFLICT, "{second}");
    assert_eq!(second["id"], begun["id"], "{second}");
    // Who asks now sees the first one, also after leaving the page.
    let latest = Action::HostUpdate("latest".into());
    let (status, view) = run(&hub.shared, &By::Local, latest, false, None).await;
    assert_eq!((status, &view["id"]), (StatusCode::OK, &begun["id"]));
}
