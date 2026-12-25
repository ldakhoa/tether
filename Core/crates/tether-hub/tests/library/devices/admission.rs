//! The operator's admission program through a real hub: real shell scripts decide on bookings and
//! direct claims of real clients, and the Macs are stand-ins.
use super::*;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use tether_hub_link::dial::DialError;
use tokio::io::AsyncReadExt;

/// What each request told the program goes to `inputs`. The metadata `mode` says what it does.
const RULE: &str = r#"
read -r line
printf '%s\n' "$line" >> "$1/inputs"
case "$line" in
*'"mode":"deny"'*) echo '{"deny": "Nightly devices are for the nightly run."}' ;;
*'"mode":"first"'*) echo '{"priority": 500}' ;;
*'"mode":"last"'*) echo '{"priority": -500}' ;;
*'"mode":"fail"'*) echo 'the rule broke' >&2; exit 3 ;;
*'"mode":"slow"'*)
    while [ ! -e "$1/go" ]; do echo . >> "$1/beat"; sleep 0.1; done
    echo '{"priority": 1}' ;;
*) echo '{}' ;;
esac
"#;

const DENIED: &str = "Nightly devices are for the nightly run.";

/// Metadata no other text of a test holds.
const PRIVATE: &str = "customer-7731-zebra";

pub(super) struct Setup {
    pub fleet: Fleet,
    pub cookie: String,
    pub key: String,
    /// The program's folder.
    rule: tempfile::TempDir,
    macs: Vec<(PageServer, tether_hub_link::Connector)>,
}

fn chmod(path: &std::path::Path, mode: u32) {
    std::fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
}

pub(super) fn booking() -> String {
    format!(
        "{}-{}",
        chrono::Utc::now().timestamp(),
        uuid::Uuid::new_v4()
    )
}

pub(super) fn path(id: &str) -> String {
    format!("/api/v1/bookings/{id}")
}

impl Setup {
    /// A hub with a device token called "Device", the program and the Macs `Studio 0` and so on.
    pub async fn new(name: &str, actions: Vec<TestMac>) -> Self {
        let mut setup = Self {
            fleet: Fleet::start(name).await,
            cookie: String::new(),
            key: String::new(),
            rule: tempfile::tempdir().unwrap(),
            macs: Vec::new(),
        };
        let folder = setup.rule.path().to_path_buf();
        chmod(&folder, 0o700);
        std::fs::write(folder.join("rule"), RULE).unwrap();
        chmod(&folder.join("rule"), 0o600);
        let cookie = admin(&setup.fleet).await;
        setup.cookie = cookie.clone();
        let token = send(
            &setup.fleet,
            &cookie,
            "POST",
            "/api/account",
            json!({"action":"token","name":"Device","host":false,"write":false,"devices":true}),
        );
        setup.key = ok(token.await)["token"].as_str().unwrap().to_owned();
        for (index, actions) in actions.into_iter().enumerate() {
            let page = PageServer::start("mac").await;
            let token = send(
                &setup.fleet,
                &cookie,
                "POST",
                "/api/account",
                json!({"action":"token","name":format!("Studio {index}"),"host":true,"devices":false,"write":false}),
            );
            let token = ok(token.await)["token"].as_str().unwrap().to_owned();
            let mac = setup
                .fleet
                .connect_actions(&token, &page, Arc::new(actions), true)
                .await;
            setup.macs.push((page, mac));
        }
        setup
    }

    fn command(&self) -> String {
        json!(["/bin/sh", self.rule.path().join("rule"), self.rule.path()]).to_string()
    }

    /// Changes the settings file and waits until the running hub follows it.
    pub(super) async fn set(&self, values: &[(&str, &str)]) {
        tether_hub::settings::update(&self.fleet.state, |file| {
            for (key, value) in values {
                file.insert((*key).to_owned(), (*value).to_owned());
            }
            Ok(())
        })
        .unwrap();
        // The hub looks once a second.
        sleep(Duration::from_millis(2500)).await;
    }

    pub async fn with_program(&self) {
        let command = self.command();
        self.set(&[
            ("admission-command", &command),
            ("admission-timeout", "60s"),
        ])
        .await;
    }

    pub async fn call(
        &self,
        method: &str,
        path: &str,
        body: Value,
    ) -> super::super::support::Answer {
        let bearer = format!("Bearer {}", self.key);
        let headers = [("authorization", bearer.as_str())];
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        self.fleet.send(method, path, &headers, body).await
    }

    /// The free simulators, one for each Mac.
    pub async fn devices(&self, count: usize) -> Vec<Value> {
        let list = async || {
            ok(self
                .call("GET", "/api/v1/devices?platform=ios", Value::Null)
                .await)["items"]
                .as_array()
                .unwrap()
                .clone()
        };
        eventually("the devices are free", async || {
            let items = list().await;
            items.len() == count && items.iter().all(|row| row["busy"] == false)
        })
        .await;
        list().await
    }

    async fn book(&self, id: &str, device: &Value, mode: &str, wait: u64) -> (StatusCode, Value) {
        let body = json!({
            "sessionId": device["sessionId"], "revision": device["revision"],
            "leaseSeconds": 60, "waitSeconds": wait,
            "metadata": {"mode": mode, "customer": PRIVATE},
        });
        let answer = self.call("POST", &path(id), body).await;
        (answer.status, answer.json())
    }

    async fn becomes(&self, id: &str, status: &str) {
        eventually(status, async || {
            ok(self.call("GET", &path(id), Value::Null).await)["status"] == status
        })
        .await;
    }

    pub async fn cancel(&self, id: &str) {
        ok(self
            .call("POST", &format!("{}/cancel", path(id)), json!({}))
            .await);
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.rule.path().join(name)
    }

    pub fn inputs(&self) -> Vec<Value> {
        std::fs::read_to_string(self.file("inputs"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn beats(&self) -> usize {
        std::fs::read(self.file("beat")).map_or(0, |beats| beats.len())
    }

    async fn program_ends(&self) {
        sleep(Duration::from_millis(1000)).await;
        let before = self.beats();
        sleep(Duration::from_millis(500)).await;
        assert_eq!(self.beats(), before, "the program still runs");
    }

    pub fn dialer(&self) -> Dialer {
        Dialer::new(HubAddress::parse(&self.fleet.origin()).unwrap()).unwrap()
    }

    /// Ends the connection of the Mac `Studio {index}`, after which the later ones count one less.
    pub(super) async fn unplug(&mut self, index: usize) {
        let (_, mac) = self.macs.remove(index);
        mac.stop().await;
    }

    pub async fn stop(mut self) {
        for (_, mac) in self.macs {
            mac.stop().await;
        }
        self.fleet.stop().await;
    }
}

pub(super) fn one(device: &Value) -> String {
    format!(
        "/api/v1/devices/{}?revision={}",
        device["sessionId"].as_str().unwrap(),
        device["revision"].as_str().unwrap()
    )
}

fn mode(mode: &str) -> serde_json::Map<String, Value> {
    json!({"mode": mode, "customer": PRIVATE})
        .as_object()
        .unwrap()
        .clone()
}

/// Every file of the hub's state folder, as it is on disk.
fn stored(folder: &std::path::Path) -> Vec<u8> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.extend(stored(&path));
        } else if let Ok(bytes) = std::fs::read(&path) {
            all.extend(bytes);
        }
    }
    all
}

fn holds(all: &[u8], text: &str) -> bool {
    all.windows(text.len()).any(|part| part == text.as_bytes())
}

#[tokio::test]
async fn a_booking_is_decided_once_and_its_metadata_goes_to_the_program_alone() {
    let setup = Setup::new("admission-booking", vec![TestMac::default()]).await;
    let device = setup.devices(1).await.remove(0);
    // Without a program the metadata is accepted, ignored, and the answer says so.
    let id = booking();
    let (status, receipt) = setup.book(&id, &device, "deny", 0).await;
    assert_eq!(
        (status, &receipt["metadata"]),
        (StatusCode::OK, &json!("ignored"))
    );
    assert_eq!(receipt["priority"], 0);
    setup.becomes(&id, "reserved").await;
    setup.cancel(&id).await;
    setup.devices(1).await;
    setup.with_program().await;

    // A refusal is the operator's sentence, and asking again does not ask the program again.
    let id = booking();
    for _ in 0..2 {
        let (status, refusal) = setup.book(&id, &device, "deny", 0).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            refusal,
            json!({"error": DENIED, "code": "admission_refused", "retryable": false})
        );
    }
    assert_eq!(setup.inputs().len(), 1);
    let (status, _) = setup.book(&id, &device, "deny", 5).await;
    assert_eq!(status, StatusCode::CONFLICT, "one ID, another request");
    assert_eq!(setup.call("GET", &path(&id), Value::Null).await.status, 404);

    // A failure tells the caller nothing, stores nothing, and leaves the ID usable.
    let id = booking();
    let (status, refusal) = setup.book(&id, &device, "fail", 0).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refusal["code"], "admission_unavailable");
    assert_eq!(refusal["retryable"], true);
    let text = refusal.to_string();
    assert!(
        !text.contains("status") && !text.contains("broke"),
        "{text}"
    );
    let (status, receipt) = setup.book(&id, &device, "first", 0).await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
    assert_eq!(receipt["metadata"], "used");
    assert_eq!(receipt["priority"], 500);
    // Sent again after the run: the same booking, no other run.
    let runs = setup.inputs().len();
    assert_eq!(setup.book(&id, &device, "first", 0).await.0, StatusCode::OK);
    assert_eq!(setup.inputs().len(), runs);
    setup.becomes(&id, "reserved").await;

    let inputs = setup.inputs();
    let last = inputs.last().unwrap();
    assert_eq!(last["version"], 1);
    assert_eq!(last["request"], id.as_str());
    assert_eq!(last["kind"], "booking");
    assert_eq!(last["token"]["label"], "Device");
    assert!(last["token"]["id"].is_string());
    assert!(last["member"].is_string() || last.get("member").is_none());
    assert_eq!(last["requirements"]["leaseSeconds"], 60);
    assert_eq!(last["candidates"][0]["session"], device["sessionId"]);
    assert_eq!(last["candidates"][0]["mac"], "Studio 0");
    assert_eq!(last["candidates"][0]["platform"], "iOS");
    assert_eq!(last["waiting"], 0);
    assert_eq!(last["holding"], json!({"token": 0, "member": 0}));
    assert_eq!(
        last["metadata"],
        json!({"mode": "first", "customer": PRIVATE})
    );
    // Nothing the operator did not name: no token, no hash of it, no address, no email.
    let told = std::fs::read(setup.file("inputs")).unwrap();
    let hash = tether_hub::secrets::hash(&setup.key);
    let port = format!(":{}", setup.fleet.address.port());
    for secret in [
        setup.key.as_str(),
        &hash,
        "admin@example.com",
        "127.0.0.1",
        &port,
    ] {
        assert!(!holds(&told, secret), "{secret} was given to the program");
    }
    let listed = setup
        .call("GET", "/api/v1/bookings/active", Value::Null)
        .await
        .text();
    assert!(listed.contains(&id) && !listed.contains(PRIVATE));

    let (folder, macs) = (setup.fleet.state_dir.clone(), setup.macs);
    let mut fleet = setup.fleet;
    for (_, mac) in macs {
        mac.stop().await;
    }
    fleet.stop().await;
    let all = stored(&folder);
    // The search finds what is there, such as the reason of the failure.
    assert!(holds(&all, "admission.failed") && holds(&all, "exit-status"));
    assert!(holds(&all, "admission-denied"));
    assert!(!holds(&all, PRIVATE), "metadata was stored");
    assert!(!holds(&all, "the rule broke") && !holds(&all, DENIED));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_program_delays_only_the_requests_that_wait_for_it() {
    let setup = Setup::new(
        "admission-slow",
        vec![TestMac::default(), TestMac::default()],
    )
    .await;
    setup.with_program().await;
    let devices = setup.devices(2).await;
    let running = booking();
    assert_eq!(
        setup.book(&running, &devices[0], "none", 0).await.0,
        StatusCode::OK
    );
    setup.becomes(&running, "reserved").await;
    let attach = format!(
        "{}/attach?sessionId={}&revision={}",
        path(&running),
        devices[0]["sessionId"].as_str().unwrap(),
        devices[0]["revision"].as_str().unwrap()
    );
    let mut held = WsByteStream::new(setup.dialer().open(&attach, &setup.key).await.unwrap());
    assert!(matches!(
        agent::receive(&mut held, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));

    // The same request twice while its program sleeps: one run and one booking.
    let slow = booking();
    let before = setup.inputs().len();
    let twice = async {
        tokio::join!(
            setup.book(&slow, &devices[1], "slow", 0),
            setup.book(&slow, &devices[1], "slow", 0)
        )
    };
    let meanwhile = async {
        eventually("the program runs", async || setup.beats() > 0).await;
        let started = Instant::now();
        for _ in 0..3 {
            let renewal = format!("{}/renew", path(&running));
            ok(setup
                .call("POST", &renewal, json!({"leaseSeconds": 60}))
                .await);
        }
        ok(setup.call("GET", "/api/v1/devices", Value::Null).await);
        // Another request for the same device is decided and granted.
        let other = booking();
        let (status, _) = setup.book(&other, &devices[1], "none", 0).await;
        assert_eq!(status, StatusCode::OK);
        setup.becomes(&other, "reserved").await;
        setup.cancel(&other).await;
        setup.cancel(&running).await;
        assert!(started.elapsed() < Duration::from_secs(5));
        // A setting that changes now is for the next request, not for this run.
        setup.set(&[("admission-command", "off")]).await;
        std::fs::write(setup.file("go"), "").unwrap();
    };
    let ((first, second), ()) = tokio::join!(twice, meanwhile);
    assert_eq!((first.0, second.0), (StatusCode::OK, StatusCode::OK));
    assert_eq!(
        (&first.1["priority"], &second.1["priority"]),
        (&json!(1), &json!(1))
    );
    let runs = setup.inputs();
    let of_slow = runs[before..]
        .iter()
        .filter(|run| run["request"] == slow.as_str());
    assert_eq!(of_slow.count(), 1);
    setup.becomes(&slow, "reserved").await;
    setup.cancel(&slow).await;
    drop(held);
    let (_, receipt) = setup.book(&booking(), &devices[0], "deny", 0).await;
    assert_eq!(receipt["metadata"], "ignored", "{receipt}");
    setup.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_goes_away_and_a_hub_that_stops_end_the_program() {
    let mut setup = Setup::new("admission-gone", vec![TestMac::default()]).await;
    setup.with_program().await;
    let device = setup.devices(1).await.remove(0);
    let id = booking();
    let body = json!({
        "sessionId": device["sessionId"], "revision": device["revision"],
        "leaseSeconds": 60, "metadata": {"mode": "slow"},
    })
    .to_string();
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        path(&id),
        setup.fleet.address.port(),
        setup.key,
        body.len()
    );
    let mut client = tokio::net::TcpStream::connect(setup.fleet.address)
        .await
        .unwrap();
    client.write_all(request.as_bytes()).await.unwrap();
    eventually("the program runs", async || setup.beats() > 0).await;
    drop(client);
    setup.program_ends().await;
    assert_eq!(setup.call("GET", &path(&id), Value::Null).await.status, 404);
    // The ID was not used up.
    let (status, _) = setup.book(&id, &device, "none", 0).await;
    assert_eq!(status, StatusCode::OK);
    setup.becomes(&id, "reserved").await;
    setup.cancel(&id).await;

    let before = setup.beats();
    let mut client = tokio::net::TcpStream::connect(setup.fleet.address)
        .await
        .unwrap();
    client
        .write_all(request.replace(&id, &booking()).as_bytes())
        .await
        .unwrap();
    eventually("the program runs again", async || setup.beats() > before).await;
    timeout(Duration::from_secs(15), setup.fleet.stop())
        .await
        .expect("a sleeping program does not hold the hub's stop back");
    setup.program_ends().await;
    let mut answer = String::new();
    let _ = client.read_to_string(&mut answer).await;
    assert!(
        answer.is_empty() || (answer.contains(" 503 ") && answer.contains("hub_stopping")),
        "{answer}"
    );
    for (_, mac) in setup.macs {
        mac.stop().await;
    }
}

#[tokio::test]
async fn direct_claims_are_decided_before_they_connect() {
    let setup = Setup::new("admission-connect", vec![TestMac::default()]).await;
    setup.with_program().await;
    let device = setup.devices(1).await.remove(0);
    let any = format!(
        "/api/v1/devices/any?wait=5&candidate={}.{}",
        device["sessionId"].as_str().unwrap(),
        device["revision"].as_str().unwrap()
    );
    let refused = async |dialer: Dialer, path: &str| match dialer.open(path, &setup.key).await {
        Err(DialError::Refused(sentence, _)) => sentence,
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("the claim went through"),
    };
    for (dialer, path, kind) in [
        (setup.dialer(), one(&device), "connect"),
        (setup.dialer(), any.clone(), "any"),
        (setup.dialer().for_flow(), any.clone(), "flow"),
        (setup.dialer().for_flow(), one(&device), "flow"),
    ] {
        let sentence = refused(dialer.with_metadata(&mode("deny")), &path).await;
        assert_eq!(sentence, DENIED);
        let inputs = setup.inputs();
        let last = inputs.last().unwrap();
        assert_eq!(last["kind"], kind);
        assert_eq!(last["metadata"]["customer"], PRIVATE);
        assert_eq!(last["candidates"].as_array().unwrap().len(), 1);
    }
    let sentence = refused(setup.dialer().with_metadata(&mode("fail")), &any).await;
    assert!(!sentence.contains("status"), "{sentence}");

    // An admitted claim connects, knows its metadata was read, and reading is never decided on.
    let runs = setup.inputs().len();
    let dialer = setup.dialer().with_metadata(&mode("first"));
    let mut held = WsByteStream::new(dialer.open(&any, &setup.key).await.unwrap());
    assert!(!dialer.metadata_ignored());
    let reply = agent::receive::<Reply>(&mut held, MAX_REPLY).await.unwrap();
    assert!(!matches!(reply, Reply::Failed { .. }));
    ok(setup.call("GET", "/api/v1/devices", Value::Null).await);
    assert_eq!(setup.inputs().len(), runs + 1);
    drop(held);
    setup.devices(1).await;

    // A program someone else could have changed does not run, until it is put right.
    chmod(&setup.file("rule"), 0o666);
    let runs = setup.inputs().len();
    refused(setup.dialer(), &one(&device)).await;
    assert_eq!(setup.inputs().len(), runs);
    chmod(&setup.file("rule"), 0o600);
    assert!(setup.dialer().open(&one(&device), &setup.key).await.is_ok());
    setup.stop().await;
}

#[tokio::test]
async fn a_priority_decides_who_is_next_and_every_list_shows_it() {
    let setup = Setup::new("admission-order", vec![TestMac::default()]).await;
    setup.with_program().await;
    let device = setup.devices(1).await.remove(0);
    let (holder, low, plain, high) = (booking(), booking(), booking(), booking());
    setup.book(&holder, &device, "none", 0).await;
    setup.becomes(&holder, "reserved").await;
    for (id, mode) in [(&low, "last"), (&plain, "none"), (&high, "first")] {
        assert_eq!(setup.book(id, &device, mode, 120).await.0, StatusCode::OK);
        // It stands in the queue before the next one asks.
        eventually("queued", async || {
            ok(setup.call("GET", &path(id), Value::Null).await)["queuePosition"].is_u64()
        })
        .await;
    }
    assert_eq!(setup.inputs().last().unwrap()["waiting"], 2);
    let holding = setup.inputs().last().unwrap()["holding"]["token"].clone();
    assert_eq!(holding, 1, "what waits is not held");
    for (id, place, priority) in [(&high, 1, 500), (&plain, 2, 0), (&low, 3, -500)] {
        let receipt = ok(setup.call("GET", &path(id), Value::Null).await);
        assert_eq!(receipt["queuePosition"], place, "{receipt}");
        assert_eq!(receipt["priority"], priority, "{receipt}");
    }
    let row = ok(setup
        .call("GET", "/api/v1/devices?platform=ios", Value::Null)
        .await);
    assert_eq!(
        row["items"][0]["queue"],
        json!({"waiting": 3, "priority": 500})
    );
    setup.cancel(&holder).await;
    setup.becomes(&high, "reserved").await;
    for id in [&low, &plain] {
        let receipt = ok(setup.call("GET", &path(id), Value::Null).await);
        assert_eq!(receipt["status"], "pending");
    }
    // The event of a booking that had to wait names its priority.
    let folder = setup.fleet.state_dir.clone();
    eventually("the queue events", async || {
        let all = stored(&folder);
        holds(&all, "priority=500") && holds(&all, "priority=-500")
    })
    .await;
    setup.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_token_holds_and_waits_for_no_more_devices_than_its_pools_allow() {
    let mut setup = Setup::new(
        "admission-max-held",
        vec![TestMac::default(), TestMac::default()],
    )
    .await;
    let tokens = ok(setup.fleet.get("/api/account", &setup.cookie).await)["tokens"].clone();
    let id = |name: &str| {
        let mut tokens = tokens.as_array().unwrap().iter();
        tokens.find(|t| t["name"] == name).unwrap()["id"].clone()
    };
    // The limit is written on one Mac and counts over all of them.
    std::fs::write(
        setup.fleet.state_dir.join("device-pools.json"),
        json!([
            {"mac": id("Studio 0"), "mode": "shared", "tokens": [{"id": id("Device"), "max_held": 1}]},
            {"mac": id("Studio 1"), "mode": "shared", "tokens": [id("Device")]},
        ])
        .to_string(),
    )
    .unwrap();
    setup.fleet.restart().await;
    let devices = setup.devices(2).await;
    let (one_id, two_id) = (booking(), booking());
    let (first, second) = tokio::join!(
        setup.book(&one_id, &devices[0], "none", 0),
        setup.book(&two_id, &devices[1], "none", 0)
    );
    let (taken, refusal, held) = match (first.0, second.0) {
        (StatusCode::OK, StatusCode::TOO_MANY_REQUESTS) => (&one_id, second.1, 0),
        (StatusCode::TOO_MANY_REQUESTS, StatusCode::OK) => (&two_id, first.1, 1),
        other => panic!("{other:?}"),
    };
    assert_eq!(refusal["code"], "holder_limit");
    assert_eq!(refusal["limit"], 1);
    assert_eq!(refusal["held"][0]["id"], taken.as_str());
    assert_eq!(refusal["held"][0]["label"], devices[held]["name"]);
    // A direct claim counts the same way, and room is there again once the device is let go.
    setup.becomes(taken, "reserved").await;
    let free = one(&devices[1 - held]);
    assert!(matches!(
        setup.dialer().open(&free, &setup.key).await,
        Err(DialError::Refused(sentence, _)) if sentence.contains("one device")
    ));
    setup.cancel(taken).await;
    setup.devices(2).await;
    let connected = setup.dialer().open(&free, &setup.key).await.unwrap();
    let (status, refusal) = setup.book(&booking(), &devices[held], "none", 0).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(refusal["held"][0]["kind"], "connect");
    drop(connected);
    eventually("the direct claim is no longer counted", async || {
        setup.book(&booking(), &devices[held], "none", 0).await.0 == StatusCode::OK
    })
    .await;
    setup.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_booking_requires_is_checked_before_and_after_the_program() {
    let untagged = Arc::new(AtomicBool::new(false));
    let mac = TestMac {
        tags: vec!["ci".into()],
        untagged: untagged.clone(),
        ..Default::default()
    };
    let setup = Setup::new("admission-require", vec![mac]).await;
    setup.with_program().await;
    let device = setup.devices(1).await.remove(0);
    let ask = async |require: &str, mode: &str| {
        let body = json!({
            "sessionId": device["sessionId"], "revision": device["revision"],
            "leaseSeconds": 60, "require": require, "metadata": {"mode": mode},
        });
        let answer = setup.call("POST", &path(&booking()), body).await;
        (answer.status, answer.json())
    };

    // The program does not hear of a booking the device cannot meet.
    assert_eq!(ask("tag=nightly", "none").await.0, StatusCode::CONFLICT);
    assert!(setup.inputs().is_empty());

    // The device loses its tag while the program runs. Its revision stays, so only the second
    // check can tell.
    let meanwhile = async {
        eventually("the program runs", async || setup.beats() > 0).await;
        untagged.store(true, Ordering::SeqCst);
        eventually("the tag is gone", async || {
            let row = setup.devices(1).await.remove(0);
            assert_eq!(row["revision"], device["revision"]);
            row.get("tags").is_none()
        })
        .await;
        std::fs::write(setup.file("go"), "").unwrap();
    };
    let ((status, refusal), ()) = tokio::join!(ask("tag=ci", "slow"), meanwhile);
    assert_eq!(status, StatusCode::CONFLICT, "{refusal}");
    assert_eq!(
        refusal["error"],
        "The device does not meet the booking's requirements."
    );
    let inputs = setup.inputs();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0]["requirements"]["require"], "tag=ci");
    setup.devices(1).await;
    setup.stop().await;
}

#[tokio::test]
async fn with_agents_only_macs_the_others_are_listed_with_a_reason_and_never_claimed() {
    let dedicated = TestMac {
        dedicated: true,
        ..Default::default()
    };
    let setup = Setup::new("admission-agents-only", vec![TestMac::default(), dedicated]).await;
    let devices = setup.devices(2).await;
    let shared = devices
        .iter()
        .find(|row| row["host"] == "Studio 0")
        .unwrap();
    setup.set(&[("agents-only-macs", "on")]).await;
    let list = ok(setup
        .call("GET", "/api/v1/devices?platform=ios", Value::Null)
        .await);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["host"], "Studio 1");
    assert_eq!(list["excluded"][0]["sessionId"], shared["sessionId"]);
    assert_eq!(list["excluded"][0]["reason"], "mac_not_for_agents");
    let (status, refusal) = setup.book(&booking(), shared, "none", 0).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refusal["code"], "mac_not_for_agents");
    assert!(matches!(
        setup.dialer().open(&one(shared), &setup.key).await,
        Err(DialError::Refused(..))
    ));
    let (status, _) = setup.book(&booking(), &list["items"][0], "none", 0).await;
    assert_eq!(status, StatusCode::OK);
    setup.stop().await;
}

#[tokio::test]
async fn explain_names_the_code_a_booking_with_the_same_requirement_gets() {
    let mac = TestMac {
        tags: vec!["ci".into()],
        ..Default::default()
    };
    let setup = Setup::new("explain-as-booked", vec![mac]).await;
    let device = setup.devices(1).await.remove(0);
    let compare = async |require: &str, code: &str| {
        let session = device["sessionId"].as_str().unwrap();
        let explained = ok(setup
            .call(
                "GET",
                &format!("/api/v1/devices/explain?sessionId={session}&require={require}"),
                Value::Null,
            )
            .await);
        let row = &explained["items"][0];
        assert_eq!(row["blockers"][0]["code"], code, "{require}: {row}");
        assert_eq!(row["reason"], code, "{require}");
        let body = json!({
            "sessionId": session, "revision": device["revision"],
            "leaseSeconds": 60, "require": require,
        });
        let answer = setup.call("POST", &path(&booking()), body).await;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{require}");
        let refusal = answer.json();
        assert_eq!(refusal["code"], code, "{require}: {refusal}");
        assert_eq!(refusal["retryable"], false);
    };
    compare("tag=nightly", "requirements").await;
    // Nobody declared an ABI.
    compare("abi=arm64", "unreported").await;
    // Something refuted counts before something unknown.
    compare("abi=arm64,tag=nightly", "requirements").await;
    // The Mac also serves people, and that counts before what the device is.
    setup.set(&[("agents-only-macs", "on")]).await;
    compare("tag=nightly", "mac_not_for_agents").await;
    setup.stop().await;
}
