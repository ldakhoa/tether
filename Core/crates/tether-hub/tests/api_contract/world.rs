//! The hub under test and the way calls reach it.

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use futures_util::StreamExt;
use serde_json::{Value, json};
use tether_hub_link::agent::{self, MAX_REPLY, MAX_REQUEST, Reply, Request};
use tether_hub_link::agent_label;
use tether_hub_link::dial::Dialer;
use tether_hub_link::lease::{self, Grant};
use tether_hub_link::mac::Tiers;
use tether_hub_link::watch::socket_config;
use tether_hub_link::{Connector, HostActions, HubAddress, LinkStatus, WsByteStream};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use super::archives::{FORM, multipart};
use super::mac::{LinuxWorker, ScriptedMac};
use super::proxy::Signer;
use super::routes::{Body, Call, Route, UPGRADE, Who};
use super::support::{Answer, Fleet, PageServer, SteadyLoad, eventually, wait_for};

/// What one call did.
pub struct Seen {
    pub route: String,
    pub who: Who,
    pub path: String,
    pub status: u16,
    pub content_type: Option<String>,
    pub text: String,
    pub reply: Option<Value>,
    pub request: Option<Value>,
    pub query: Vec<(String, String)>,
    pub parts: Vec<(String, String)>,
    pub retry_after: bool,
}

/// The metadata `job` or one of two waits on a member booking chooses the answer.
const RULE: &str = r#"read -r line
case "$line" in
*'"job":"nightly"'*|*'"waitSeconds":141'*) echo '{"deny": "Nightly jobs start at 20:00."}' ;;
*'"job":"broken"'*|*'"waitSeconds":142'*) exit 1 ;;
*) echo '{}' ;;
esac
"#;

async fn first_message<S>(socket: &mut S) -> Value
where
    S: futures_util::Stream<Item = Result<Message, WsError>> + Unpin,
{
    let message = tokio::time::timeout(std::time::Duration::from_secs(10), socket.next())
        .await
        .expect("the hub sends a first message")
        .expect("the socket stays open")
        .expect("a message");
    serde_json::from_str(message.to_text().expect("text")).expect("JSON")
}

/// Writes a file in the state folder as the hub wants it: private to its owner, all at once.
fn write_private(folder: &Path, name: &str, contents: &Value) {
    let partial = folder.join(format!("{name}.new"));
    std::fs::write(&partial, contents.to_string()).unwrap();
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::rename(&partial, folder.join(name)).unwrap();
}

pub struct World {
    pub fleet: Fleet,
    cookies: HashMap<Who, String>,
    tokens: HashMap<Who, String>,
    ids: HashMap<String, String>,
    macs: Vec<(Connector, PageServer)>,
    sockets: Vec<Box<dyn std::any::Any>>,
}

impl World {
    pub async fn start(name: &str) -> Self {
        let mut fleet = Fleet::start(name).await;
        // Review hooks are approved in a file the hub reads when it starts.
        std::fs::write(
            fleet.state_dir.join("review-hooks.json"),
            serde_json::json!([
                "https://hooks.example.com/reviews",
                "https://hooks.example.com/another"
            ])
            .to_string(),
        )
        .unwrap();
        // The hub takes signed tokens from a sign-in proxy whose keys are on loopback.
        let signer = Signer::new();
        write_private(
            &fleet.state_dir,
            "sign-in-proxy.json",
            &signer.settings().await,
        );
        // What a launch of one app gets on a held device, whose names device tokens may read.
        write_private(
            &fleet.state_dir,
            "launch-defaults.json",
            &serde_json::json!({"com.example.defaults": {
                "arguments": {"mode": "demo"},
                "environment": {"APP_SERVER": "https://staging.example.com"},
            }}),
        );
        // One alert destination, on a private address as only the operator allows it. What it
        // gets never happens here, so the hub never looks for it.
        write_private(
            &fleet.state_dir,
            "alerts.json",
            &serde_json::json!({"destinations": [{
                "name": "ops", "type": "webhook", "private": true,
                "url": "https://alerts.example.com/ops", "events": ["device.foreign"],
            }]}),
        );
        fleet.restart().await;
        // The operator's admission program, for what a booking is told about it.
        let rule = fleet.state_dir.join("admission-rule");
        std::fs::write(&rule, RULE).unwrap();
        std::fs::set_permissions(&rule, PermissionsExt::from_mode(0o600)).unwrap();
        tether_hub::settings::update(&fleet.state, |file| {
            file.insert(
                "admission-command".to_owned(),
                serde_json::json!(["/bin/sh", rule]).to_string(),
            );
            file.insert("admin-tokens".to_owned(), "on".to_owned());
            Ok(())
        })
        .unwrap();
        // The running hub looks at its settings file once a second.
        tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
        let ids = HashMap::from([
            ("invite".to_owned(), fleet.invite.clone()),
            (
                "proxy_token".to_owned(),
                signer.token("admin@example.com", 3600),
            ),
            (
                "proxy_expired".to_owned(),
                signer.token("admin@example.com", -3600),
            ),
        ]);
        Self {
            fleet,
            cookies: HashMap::new(),
            tokens: HashMap::new(),
            ids,
            macs: Vec::new(),
            sockets: Vec::new(),
        }
    }

    /// Connects the scripted Macs, once. Device pools then name them and the device tokens, and
    /// the hub is restarted, which also writes the load it has heard to the history. Limits
    /// other than the usual ones follow, so that device rows show them.
    pub async fn connect_mac(&mut self) {
        if !self.macs.is_empty() {
            return;
        }
        let files = super::support::scratch("api-contract-files");
        let holder = self.ids.get("member_qa").cloned();
        let holder = holder.unwrap_or_else(|| "someone".into());
        let tokens = [
            (
                self.tokens[&Who::HostToken].clone(),
                ScriptedMac::new(files, holder),
            ),
            (self.ids["lab_token"].clone(), ScriptedMac::lab()),
        ];
        let mut macs = Vec::new();
        for (token, actions) in tokens {
            let page = PageServer::start("mac").await;
            // Each Mac refuses something, which its rows then say.
            let lab = actions.lab_devices();
            let connector = self
                .fleet
                .connect_configured(&token, &page, Arc::new(actions), |config| {
                    config.load_source = Some(SteadyLoad::new(40, 50));
                    config.sessions = true;
                    if lab {
                        config.watching = false;
                    } else {
                        config.tiers = Tiers::parse("stock,lean", "--service-tiers").unwrap();
                        config.android_tiers = true;
                    }
                })
                .await;
            macs.push((connector, page));
        }
        let page = PageServer::start("linux").await;
        let worker = self
            .fleet
            .connect_configured(
                &self.ids["worker_token"],
                &page,
                Arc::new(LinuxWorker),
                |config| {
                    config.system = tether_hub_link::system::HostSystem::LinuxArm;
                    config.sessions = true;
                    config.watching = false;
                },
            )
            .await;
        macs.push((worker, page));
        self.wait_for_macs().await;
        self.write_pools().await;
        self.fleet.restart().await;
        for (connector, _) in &macs {
            wait_for(connector, |status| {
                matches!(status, LinkStatus::Connected { .. })
            })
            .await;
        }
        self.wait_for_macs().await;
        self.wait_for_runtimes().await;
        self.macs = macs;
        self.change_limits().await;
    }

    /// Ends the shared Mac's connection. The lab Mac and Linux worker stay.
    pub async fn mac_leaves(&mut self) {
        let (connector, _page) = self.macs.remove(0);
        connector.stop().await;
    }

    /// The id of the token `name` as its owner `who` sees it.
    async fn token_id(&self, who: Who, name: &str) -> Value {
        let account = self.fleet.get("/api/account", &self.cookies[&who]).await;
        account.json()["tokens"]
            .as_array()
            .and_then(|tokens| tokens.iter().find(|token| token["name"] == name))
            .map(|token| token["id"].clone())
            .unwrap_or_else(|| panic!("{} has no token {name}", who.name()))
    }

    /// Device pools: the shared Mac and the lab Mac both serve the device tokens, and the lab
    /// Mac lends them its phones tagged `demo`.
    async fn write_pools(&self) {
        let devices = [
            self.token_id(Who::Admin, "Devices").await,
            self.token_id(Who::Developer, "My devices").await,
            self.token_id(Who::Qa, "My devices").await,
        ];
        let mac = self.token_id(Who::Admin, "Mac").await;
        let lab = self.token_id(Who::Admin, "Lab Mac").await;
        let worker = self.token_id(Who::Admin, "Linux worker").await;
        let pools = json!({
            "pools": [
                {"mac": mac, "mode": "shared", "tokens": devices},
                {"mac": lab, "mode": "agents_only", "tokens": devices, "lab_phones": ["tag:demo"]},
                {"mac": worker, "mode": "agents_only", "tokens": devices},
            ],
            "names": {"mobile": [mac]},
        });
        write_private(&self.fleet.state_dir, "device-pools.json", &pools);
    }

    /// Writes limits to `settings.json` and waits until the hub applies them.
    async fn change_limits(&self) {
        tether_hub::settings::update(&self.fleet.state, |file| {
            for (key, value) in [
                ("lease-max", "2h"),
                ("lease-idle", "4m"),
                ("lease-default", "10m"),
                ("queue-wait", "30s"),
            ] {
                file.insert(key.to_owned(), value.to_owned());
            }
            Ok(())
        })
        .unwrap();
        let token = format!("Bearer {}", self.tokens[&Who::DeviceToken]);
        eventually("the hub to apply its new limits", async || {
            let answer = self
                .fleet
                .send("GET", "/api/v1/devices", &[("authorization", &token)], "")
                .await;
            answer.json()["items"].as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item["idleTimeoutSeconds"] == 240
                        && item["maxLeaseSeconds"] == 7200
                        && item["queueWaitSeconds"] == 30
                })
            })
        })
        .await;
    }

    /// Takes a hold on the simulator, asks for its lease channel and opens it.
    async fn open_lease_channel(&mut self) {
        let route = self.fill("/api/v1/devices/{sim}?revision={sim_rev}");
        let address = HubAddress::parse(&self.fleet.origin()).unwrap();
        let dialer = Dialer::new(address).unwrap();
        let token = self.tokens[&Who::DeviceToken].clone();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        // The circuits of the calls before may still hold the simulator for a moment.
        let mut hold = loop {
            if let Ok(socket) = dialer.open(&route, &token).await {
                let mut hold = WsByteStream::new(socket);
                if matches!(agent::receive(&mut hold, MAX_REPLY).await, Ok(Reply::Ready)) {
                    break hold;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the simulator stays held"
            );
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        };
        let request = Request {
            tool: lease::TOOL.into(),
            arguments: Default::default(),
        };
        agent::send(&mut hold, &request, MAX_REQUEST).await.unwrap();
        let grant: Grant = match agent::receive(&mut hold, MAX_REPLY).await.unwrap() {
            Reply::Done { text } => serde_json::from_str(&text).unwrap(),
            Reply::Failed { message } => panic!("no channel: {message}"),
            _ => panic!("no channel"),
        };
        let channel = dialer
            .open_lease_channel(&token, &grant.key)
            .await
            .unwrap_or_else(|e| panic!("the lease channel: {e}"));
        // Both close here, which gives the simulator back.
        drop(channel);
        drop(hold);
    }

    /// Waits for devices and load from both Macs and the separate Linux worker.
    async fn wait_for_macs(&self) {
        let token = format!("Bearer {}", self.tokens[&Who::ViewToken]);
        eventually("the hosts to report their devices and load", async || {
            let answer = self
                .fleet
                .send("GET", "/api/v1/fleet", &[("authorization", &token)], "")
                .await;
            let hosts = answer.json()["hosts"].clone();
            hosts.as_array().is_some_and(|hosts| {
                let reporting = hosts.iter().filter(|host| {
                    host["load"].is_object() && host["total"].as_u64().is_some_and(|n| n > 1)
                });
                reporting.count() == 2
                    && hosts.iter().any(|host| {
                        host["name"] == "Linux worker"
                            && host["system"] == "linux-arm64"
                            && host["load"].is_object()
                            && host["total"] == 1
                    })
            })
        })
        .await;
    }

    /// The runtime list follows the devices and only an administrator is shown it.
    async fn wait_for_runtimes(&self) {
        let cookie = &self.cookies[&Who::Admin];
        eventually("the Mac to report its runtimes", async || {
            let answer = self.fleet.get("/api/fleet", cookie).await;
            answer.json()["hosts"]
                .as_array()
                .is_some_and(|hosts| hosts.iter().any(|host| host["runtimes"].is_object()))
        })
        .await;
    }

    pub async fn stop(&mut self) {
        self.sockets.clear();
        self.macs.clear();
        self.fleet.stop().await;
    }

    fn fill(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for (name, value) in &self.ids {
            text = text.replace(&format!("\"#{{{name}}}\""), value);
            text = text.replace(&format!("{{{name}}}"), value);
        }
        let open = text.match_indices('{').any(|(i, _)| {
            let rest = &text[i + 1..];
            rest.split_once('}').is_some_and(|(name, _)| {
                !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit())
            })
        });
        assert!(!open, "an id was not saved before it was used: {text}");
        text
    }

    /// What `who` is told by a route that is asked with unknown ids and an empty body.
    pub async fn probe(&mut self, route: &Route, who: Who) -> u16 {
        let method = route.method();
        let (path, body) = match &route.probe {
            Some((path, body)) => (path.clone(), body.clone()),
            None => {
                let path = route.id.split(' ').nth(1).unwrap();
                assert!(
                    path.split('/')
                        .all(|part| !part.starts_with(':') || part == ":id"),
                    "{}: give this route its own probe in tests/api_contract/routes.rs with `.probe(path, body)`",
                    route.id
                );
                (path.replace(":id", "999999"), serde_json::json!({}))
            }
        };
        let call = Call {
            who,
            path,
            body: if method == "GET" || method == "DELETE" {
                Body::None
            } else {
                Body::Json(body)
            },
            status: 0,
            headers: Vec::new(),
            save: Vec::new(),
            keep_cookie: None,
            keep_token: None,
            loose: true,
            full: None,
            save_cookie: None,
            hold: None,
            channel: false,
            until: None,
            stream: false,
        };
        let mut call = call;
        if route.probe_upgrade {
            call.headers
                .extend(UPGRADE.map(|(name, value)| (name, value.to_owned())));
        }
        let devtoken = self
            .ids
            .get(&format!("devtoken_{}", who.name()))
            .cloned()
            .unwrap_or_else(|| "none".into());
        self.ids.insert("devtoken".into(), devtoken);
        // `{me}` in a probe is the caller's own member id.
        let me = self
            .ids
            .get(&format!("member_{}", who.name()))
            .cloned()
            .unwrap_or_else(|| "none".into());
        self.ids.insert("me".into(), me);
        self.run(route, &call).await.status
    }

    /// Opens a WebSocket as `who` and keeps it, returning the hub's first message if asked.
    async fn open(
        &mut self,
        who: Who,
        path: &str,
        agent: Option<&str>,
        read_first: bool,
    ) -> Option<Value> {
        if who.is_cookie() {
            let cookie = self.cookies[&who].clone();
            let mut socket = self
                .fleet
                .socket(path, Some(&cookie), None)
                .await
                .unwrap_or_else(|e| panic!("{path}: {e}"));
            let first = if read_first {
                Some(first_message(&mut socket).await)
            } else {
                None
            };
            self.sockets.push(Box::new(socket));
            first
        } else {
            let address = HubAddress::parse(&self.fleet.origin()).unwrap();
            let mut dialer = Dialer::new(address).unwrap();
            if let Some(agent) = agent {
                dialer = dialer.with_agent_label(agent_label::fixed(agent).unwrap());
            }
            let mut socket = dialer
                .open_with_config(path, &self.tokens[&who], socket_config())
                .await
                .unwrap_or_else(|e| panic!("{path}: {e}"));
            let first = if read_first {
                Some(first_message(&mut socket).await)
            } else {
                None
            };
            self.sockets.push(Box::new(socket));
            first
        }
    }

    pub async fn run(&mut self, route: &Route, call: &Call) -> Seen {
        let path = self.fill(&call.path);
        let mut headers: Vec<(String, String)> = Vec::new();
        let method = route.method().to_owned();
        match call.who {
            who if who.is_cookie() => {
                headers.push(("origin".into(), self.fleet.origin()));
                headers.push((
                    "cookie".into(),
                    self.cookies
                        .get(&who)
                        .unwrap_or_else(|| panic!("{} has not signed in yet", who.name()))
                        .clone(),
                ));
            }
            Who::Nobody => headers.push(("origin".into(), self.fleet.origin())),
            Who::UnknownToken => headers.push((
                "authorization".into(),
                format!("Bearer thub_api_{}", "A".repeat(43)),
            )),
            who => headers.push((
                "authorization".into(),
                format!(
                    "Bearer {}",
                    self.tokens
                        .get(&who)
                        .unwrap_or_else(|| panic!("{} has no token yet", who.name()))
                ),
            )),
        }
        for (name, value) in &call.headers {
            headers.push(((*name).into(), self.fill(value)));
        }
        let mut parts = Vec::new();
        let mut request = None;
        let body: Vec<u8> = match &call.body {
            Body::None => Vec::new(),
            Body::Json(value) => {
                headers.push(("content-type".into(), "application/json".into()));
                let text = self.fill(&value.to_string());
                request = Some(serde_json::from_str::<Value>(&text).unwrap());
                text.into_bytes()
            }
            Body::Form(name, bytes, fields) => {
                headers.push(("content-type".into(), FORM.into()));
                let fields: Vec<(&str, String)> =
                    fields.iter().map(|(k, v)| (*k, self.fill(v))).collect();
                let borrowed: Vec<_> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
                let data = multipart(name, bytes, &borrowed);
                parts.push(("file".to_owned(), "file".to_owned()));
                parts.extend(fields.into_iter().map(|(k, v)| (k.to_owned(), v)));
                data
            }
            Body::Raw(kind, bytes) => {
                headers.push(("content-type".into(), (*kind).into()));
                bytes.clone()
            }
        };
        let query: Vec<(String, String)> = path
            .split_once('?')
            .map(|(_, q)| {
                form_urlencoded::parse(q.as_bytes())
                    .map(|(k, v)| (k.into_owned(), v.into_owned()))
                    .collect()
            })
            .unwrap_or_default();
        if call.channel {
            self.open_lease_channel().await;
            return Seen {
                route: route.id.clone(),
                who: call.who,
                path,
                status: 101,
                content_type: None,
                text: String::new(),
                reply: None,
                request: None,
                query: Vec::new(),
                parts: Vec::new(),
                retry_after: false,
            };
        }
        if let Some(read_first) = call.hold {
            // Beside those that open a WebSocket, the only header a call that holds a device names.
            let agent = (call.headers.iter())
                .find(|(name, _)| *name == agent_label::HEADER)
                .and_then(|(_, value)| agent_label::from_header(value.as_bytes()));
            let others = (call.headers.iter())
                .filter(|(name, _)| !UPGRADE.iter().any(|(upgrade, _)| upgrade == name));
            assert_eq!(others.count(), usize::from(agent.is_some()), "{path}");
            let first = self
                .open(call.who, &path, agent.as_deref(), read_first)
                .await;
            if let Some(Value::Object(fields)) = &first {
                for (name, pointer) in &call.save {
                    let value = fields[pointer.trim_start_matches('/')].as_str().unwrap();
                    self.ids.insert((*name).to_owned(), value.to_owned());
                }
            }
            return Seen {
                route: route.id.clone(),
                who: call.who,
                path,
                status: 101,
                content_type: first.as_ref().map(|_| "application/json".to_owned()),
                text: first.as_ref().map(Value::to_string).unwrap_or_default(),
                reply: first,
                request: None,
                query: if call.loose { Vec::new() } else { query },
                parts: Vec::new(),
                retry_after: false,
            };
        }
        let borrowed: Vec<(&str, &str)> = headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
        let (answer, reply) = loop {
            if call.stream {
                let mut listener = self.fleet.listen(&path, &borrowed).await;
                // The listeners before this one may not have been noticed to be gone.
                if listener.status == http::StatusCode::TOO_MANY_REQUESTS
                    && tokio::time::Instant::now() < deadline
                {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    continue;
                }
                listener.until("\n\n").await;
                let answer = Answer {
                    status: listener.status,
                    headers: listener.headers.clone(),
                    body: listener.text.clone().into(),
                };
                break (answer, None);
            }
            let answer = self
                .fleet
                .send(&method, &path, &borrowed, body.clone())
                .await;
            let reply = answer
                .header("content-type")
                .is_some_and(|c| c.starts_with("application/json"))
                .then(|| serde_json::from_slice::<Value>(&answer.body).ok())
                .flatten();
            let waiting = call.until.is_some_and(|(pointer, value)| {
                reply
                    .as_ref()
                    .and_then(|r| r.pointer(pointer))
                    .and_then(Value::as_str)
                    != Some(value)
            });
            if !waiting || tokio::time::Instant::now() >= deadline {
                break (answer, reply);
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        };
        let content_type = answer.header("content-type");
        // `{last_event}`: where a listener goes on that saw all of this stream.
        if (content_type.as_deref()).is_some_and(|kind| kind.starts_with("text/event-stream"))
            && let Some(id) =
                (answer.text().lines().rev()).find_map(|line| line.strip_prefix("id: "))
        {
            self.ids.insert("last_event".to_owned(), id.to_owned());
        }
        let status = answer.status.as_u16();
        if status == call.status {
            if let Some(who) = call.keep_cookie {
                let cookie = answer.header("set-cookie").expect("a session cookie");
                self.cookies
                    .insert(who, cookie.split(';').next().unwrap().to_owned());
            }
            if let (Some((who, pointer)), Some(reply)) = (call.keep_token, &reply) {
                let token = reply.pointer(pointer).and_then(Value::as_str).unwrap();
                self.tokens.insert(who, token.to_owned());
            }
            if let Some(name) = call.save_cookie {
                let cookie = answer.header("set-cookie").expect("a session cookie");
                self.ids.insert(
                    name.to_owned(),
                    cookie.split(';').next().unwrap().to_owned(),
                );
            }
            for (name, pointer) in &call.save {
                let (pointer, after) = match pointer.strip_suffix('#') {
                    Some(p) => (p, true),
                    None => (*pointer, false),
                };
                let value = reply
                    .as_ref()
                    .and_then(|r| r.pointer(pointer))
                    .unwrap_or_else(|| panic!("{} has no {pointer} to save", route.id));
                let mut value = match value {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                if after {
                    value = value.split_once('#').unwrap().1.to_owned();
                }
                self.ids.insert((*name).to_owned(), value);
            }
        }
        Seen {
            route: route.id.clone(),
            who: call.who,
            path,
            status,
            content_type,
            text: if reply.is_some() {
                answer.text()
            } else {
                String::from_utf8_lossy(&answer.body[..answer.body.len().min(200)]).into_owned()
            },
            reply,
            request: request.filter(|_| !call.loose),
            query: if call.loose { Vec::new() } else { query },
            parts: if call.loose { Vec::new() } else { parts },
            retry_after: answer.headers.contains_key("retry-after"),
        }
    }
}
