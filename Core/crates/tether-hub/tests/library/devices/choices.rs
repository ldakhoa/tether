//! Bookings that say what the caller needs instead of which device, what a listener hears of
//! them, and the secret with which somebody else finishes one.
use super::admission::{Setup, booking, one, path};
use super::*;
use crate::support::{Answer, Listener};
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

/// What happens to every booking of a token.
const ALL: &str = "/api/v1/bookings/events";

pub(super) type Hold = WsByteStream<tether_hub_link::dial::HubStream>;

impl Setup {
    pub(super) async fn ask(&self, id: &str, mut body: Value) -> Answer {
        body["leaseSeconds"] = json!(60);
        self.call("POST", &path(id), body).await
    }

    /// The booking once `fits` says so of its receipt.
    pub(super) async fn seen(&self, id: &str, what: &str, fits: impl Fn(&Value) -> bool) -> Value {
        let mut receipt = Value::Null;
        for _ in 0..500 {
            receipt = ok(self.call("GET", &path(id), Value::Null).await);
            if fits(&receipt) {
                return receipt;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("{what}: {receipt}");
    }

    pub(super) async fn reserved(&self, id: &str) -> Value {
        self.seen(id, "reserved", |receipt| receipt["status"] == "reserved")
            .await
    }

    /// Holds `device` without a booking until the connection is dropped.
    async fn hold(&self, device: &Value) -> Hold {
        self.connect(&one(device), &self.key).await.unwrap()
    }

    /// Opens a device connection and waits for the Mac's go-ahead. The error is the refusal.
    pub(super) async fn connect(&self, route: &str, bearer: &str) -> Result<Hold, String> {
        let socket = (self.dialer().open(route, bearer).await).map_err(|e| e.to_string())?;
        let mut hold = WsByteStream::new(socket);
        match agent::receive(&mut hold, MAX_REPLY).await.unwrap() {
            Reply::Ready => Ok(hold),
            Reply::Failed { message } => Err(message),
            _ => panic!("the hub neither granted nor refused the device"),
        }
    }

    /// A request with the secret of a booking.
    pub(super) async fn guest(
        &self,
        secret: &str,
        method: &str,
        path: &str,
        body: Value,
    ) -> Answer {
        let bearer = format!("Bearer {secret}");
        let headers = [("authorization", bearer.as_str())];
        let body = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        self.fleet.send(method, path, &headers, body).await
    }

    pub(super) async fn hand_over(&self, id: &str) -> String {
        let made = ok(self
            .call("POST", &format!("{}/handover", path(id)), json!({}))
            .await);
        made["secret"].as_str().unwrap().to_owned()
    }

    /// Starts to follow a booking and reads no further than the status line.
    async fn listen(&self, id: &str, bearer: &str) -> (TcpStream, String) {
        let mut stream = TcpStream::connect(self.fleet.address).await.unwrap();
        let request = format!(
            "GET {}/events HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {bearer}\r\n\r\n",
            path(id),
            self.fleet.host()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") {
            line.push(stream.read_u8().await.unwrap());
        }
        (stream, String::from_utf8(line).unwrap())
    }
}

pub(super) fn attach(id: &str, receipt: &Value) -> String {
    format!(
        "{}/attach?sessionId={}&revision={}",
        path(id),
        receipt["sessionId"].as_str().unwrap(),
        receipt["revision"].as_str().unwrap()
    )
}

/// The devices by the number of their Mac.
async fn by_mac(setup: &Setup, count: usize) -> Vec<Value> {
    let mut devices = setup.devices(count).await;
    devices.sort_by_key(|row| row["host"].as_str().unwrap().to_owned());
    devices
}

pub(super) fn code(answer: &Answer) -> (u16, Value) {
    (answer.status.as_u16(), answer.json()["code"].clone())
}

#[tokio::test]
async fn two_requests_for_the_last_fitting_device_take_turns() {
    let setup = Setup::new("choice-last", vec![TestMac::default()]).await;
    let device = setup.devices(1).await.remove(0);
    let body = json!({
        "match": {"platform": "ios", "model": "Phone + Pro"}, "label": "Checkout",
        "waitSeconds": 120,
    });
    let ids = [booking(), booking()];
    let (one, two) = tokio::join!(
        setup.ask(&ids[0], body.clone()),
        setup.ask(&ids[1], body.clone())
    );
    ok(one);
    ok(two);
    let mut first = 0;
    eventually("one of them has the device", async || {
        for (index, id) in ids.iter().enumerate() {
            let receipt = ok(setup.call("GET", &path(id), Value::Null).await);
            if receipt["status"] == "reserved" {
                first = index;
                return true;
            }
        }
        false
    })
    .await;
    let got = setup.reserved(&ids[first]).await;
    assert_eq!(got["sessionId"], device["sessionId"]);
    assert_eq!(got["revision"], device["revision"]);
    assert_eq!(got["device"]["host"], "Studio 0");
    assert_eq!(got["label"], "Checkout");
    let other = &ids[1 - first];
    let waits = setup
        .seen(other, "in line", |receipt| receipt["queuePosition"] == 1)
        .await;
    assert_eq!(waits["status"], "pending");
    assert!(waits["code"].is_string(), "{waits}");
    assert_eq!(
        (&waits["sessionId"], &waits["device"]),
        (&json!(null), &json!(null))
    );

    // The ID covers the whole request, also while it waits and after it has a device.
    for id in &ids {
        assert_eq!(ok(setup.ask(id, body.clone()).await)["label"], "Checkout");
        for change in [
            json!({"match": {"platform": "ios"}, "label": "Checkout", "waitSeconds": 120}),
            json!({"match": body["match"], "label": "Other", "waitSeconds": 120}),
            json!({"sessionId": device["sessionId"], "revision": device["revision"], "waitSeconds": 120}),
        ] {
            assert_eq!(code(&setup.ask(id, change).await), (409, json!("changed")));
        }
    }
    setup.cancel(&ids[first]).await;
    assert_eq!(
        setup.reserved(other).await["sessionId"],
        device["sessionId"]
    );
    setup.stop().await;
}

#[tokio::test]
async fn closing_a_run_spares_a_job_with_the_same_ids_under_another_token() {
    let probes: [Arc<Inspection>; 2] = Default::default();
    let macs = probes.iter().map(|probe| TestMac {
        inspection: Some(probe.clone()),
        ..Default::default()
    });
    let setup = Setup::new("choice-two-jobs", macs.collect()).await;
    let other = super::sessions::device_token(&setup.fleet, &setup.cookie).await;
    let devices = by_mac(&setup, 2).await;
    let id = booking();
    let run = booking();
    let own = path(&id);
    let job = |row: &Value| {
        json!({
            "sessionId": row["sessionId"], "revision": row["revision"],
            "runId": run, "leaseSeconds": 60,
        })
    };
    ok(setup.call("POST", &own, job(&devices[0])).await);
    ok(setup.guest(&other, "POST", &own, job(&devices[1])).await);
    let first = setup.reserved(&id).await;
    let sibling = async || ok(setup.guest(&other, "GET", &own, Value::Null).await);
    eventually("second job reserved", async || {
        sibling().await["status"] == "reserved"
    })
    .await;
    let second = sibling().await;
    assert_eq!(first["sessionId"], devices[0]["sessionId"]);
    assert_eq!(second["sessionId"], devices[1]["sessionId"]);
    let _first = setup
        .connect(&attach(&id, &first), &setup.key)
        .await
        .unwrap();
    let mut hold = setup.connect(&attach(&id, &second), &other).await.unwrap();

    // Close the first run with a request still in flight on the second device.
    probes[1].stall.store(true, Ordering::SeqCst);
    let request = json!({"tool": "query_ui_tree", "arguments": {}});
    agent::send(&mut hold, &request, MAX_REQUEST).await.unwrap();
    eventually("second job dispatched", async || {
        probes[1].reading.load(Ordering::SeqCst)
    })
    .await;
    let close = format!("{}/close-run", path(&run));
    assert_eq!(
        ok(setup.call("POST", &close, json!({})).await)["matched"],
        1
    );
    setup
        .seen(&id, "cancelled", |r| r["status"] == "cancelled")
        .await;
    assert_eq!(sibling().await["status"], "attached");
    probes[1].resume_read.notify_one();
    assert!(matches!(
        agent::receive(&mut hold, MAX_REPLY).await.unwrap(),
        Reply::Done { text } if text.contains("Example")
    ));
    drop(hold);
    eventually("second job ended", async || {
        sibling().await["status"] == "ended"
    })
    .await;
    setup.devices(2).await;
    for probe in probes {
        assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    }
    setup.stop().await;
}

#[tokio::test]
async fn a_candidate_that_changes_while_it_is_waited_for_is_never_taken() {
    let changed: [Arc<AtomicBool>; 2] = Default::default();
    let macs = changed.iter().map(|replaced| TestMac {
        replaced: replaced.clone(),
        ..Default::default()
    });
    let setup = Setup::new("choice-stale", macs.collect()).await;
    let devices = by_mac(&setup, 2).await;
    let named =
        |device: &Value| json!({"sessionId": device["sessionId"], "revision": device["revision"]});
    let _first = setup.hold(&devices[0]).await;
    let second = setup.hold(&devices[1]).await;
    let both = booking();
    let body = json!({"candidates": [named(&devices[0]), named(&devices[1])], "waitSeconds": 120});
    ok(setup.ask(&both, body).await);
    setup
        .seen(&both, "in line", |receipt| receipt["queuePosition"] == 1)
        .await;

    // The first is another device now, and free. The booking did not ask for that one.
    changed[0].store(true, Ordering::SeqCst);
    eventually("the first device is another one", async || {
        let list = ok(setup
            .call("GET", "/api/v1/devices?platform=ios", Value::Null)
            .await);
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["host"] == "Studio 0" && row["revision"] != devices[0]["revision"])
    })
    .await;
    let stale = json!({"candidates": [named(&devices[0])], "waitSeconds": 60});
    assert_eq!(
        code(&setup.ask(&booking(), stale).await),
        (404, json!("stale_revision"))
    );
    let receipt = ok(setup.call("GET", &path(&both), Value::Null).await);
    assert_eq!(receipt["status"], "pending", "{receipt}");
    drop(second);
    let got = setup.reserved(&both).await;
    assert_eq!(got["sessionId"], devices[1]["sessionId"]);

    // When none of the named devices is left there is nothing to wait for.
    let last = booking();
    let body = json!({"candidates": [named(&devices[1])], "waitSeconds": 120});
    ok(setup.ask(&last, body).await);
    setup
        .seen(&last, "in line", |receipt| receipt["queuePosition"] == 1)
        .await;
    changed[1].store(true, Ordering::SeqCst);
    let ended = setup
        .seen(&last, "over", |receipt| receipt["status"] == "unavailable")
        .await;
    assert_eq!(ended["code"], "stale_revision");
    setup.stop().await;
}

#[tokio::test]
async fn a_request_waits_on_while_the_last_fitting_device_does_not_fit() {
    let untagged = Arc::new(AtomicBool::new(false));
    let mac = TestMac {
        tags: vec!["ci".into()],
        untagged: untagged.clone(),
        ..Default::default()
    };
    let setup = Setup::new("choice-returns", vec![mac]).await;
    let device = setup.devices(1).await.remove(0);
    let held = setup.hold(&device).await;
    let body = json!({"match": {"require": "tag=ci"}, "waitSeconds": 200});
    let id = booking();
    ok(setup.ask(&id, body.clone()).await);
    setup
        .seen(&id, "in line", |receipt| receipt["queuePosition"] == 1)
        .await;
    untagged.store(true, Ordering::SeqCst);
    let receipt = setup
        .seen(&id, "nothing fits", |receipt| {
            receipt["code"] == "requirements"
        })
        .await;
    assert_eq!(receipt["status"], "pending");
    assert_eq!(receipt["queuePosition"], json!(null));
    // A new request hears at once that there is nothing.
    let answer = setup.ask(&booking(), body).await;
    assert_eq!(code(&answer), (409, json!("requirements")));
    assert_eq!(
        answer.json()["error"],
        "No device this token may use is what the booking asks for."
    );
    // The device is free, and the booking still does not take it.
    drop(held);
    setup.devices(1).await;
    sleep(Duration::from_millis(1500)).await;
    let receipt = ok(setup.call("GET", &path(&id), Value::Null).await);
    assert_eq!(receipt["status"], "pending", "{receipt}");
    untagged.store(false, Ordering::SeqCst);
    assert_eq!(setup.reserved(&id).await["sessionId"], device["sessionId"]);
    setup.stop().await;
}

/// The first Mac says nothing of tags, baselines or images, as one from before them.
#[tokio::test]
async fn a_mac_that_does_not_report_something_never_gets_a_request_that_asks_for_it() {
    let disposable = TestMac {
        disposable_android: true,
        ..Default::default()
    };
    let setup = Setup::new("choice-older", vec![TestMac::default(), disposable]).await;
    let device = setup.devices(1).await.remove(0);
    for asked in [
        json!({"match": {"platform": "ios", "require": "tag=ci"}}),
        json!({"match": {"platform": "ios", "baseline": "shop"}}),
        json!({"match": {"platform": "ios", "image": "android-35.google_apis.arm64-v8a"}}),
        json!({"match": {"pool": "mobile"}}),
        json!({"match": {"kind": "emulator"}, "serviceTier": {"name": "lean"}}),
    ] {
        let answer = setup.ask(&booking(), asked.clone()).await;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{asked}");
        assert!(
            ["requirements", "unreported"].contains(&answer.json()["code"].as_str().unwrap()),
            "{asked}: {}",
            answer.json()
        );
    }
    // Without a pool file no request gets a real device.
    let real = json!({"match": {"kind": "device"}});
    assert_eq!(
        code(&setup.ask(&booking(), real).await),
        (403, json!("pool_refused"))
    );
    let id = booking();
    ok(setup.ask(&id, json!({"match": {"platform": "ios"}})).await);
    assert_eq!(setup.reserved(&id).await["sessionId"], device["sessionId"]);

    let mut id = String::new();
    eventually("the device made from the baseline", async || {
        id = booking();
        let asked = json!({"match": {"baseline": "shop"}});
        setup.ask(&id, asked).await.status == StatusCode::OK
    })
    .await;
    assert_eq!(setup.reserved(&id).await["device"]["host"], "Studio 1");
    let older = json!({"match": {"baseline": "shop@1"}});
    assert_eq!(
        code(&setup.ask(&booking(), older).await),
        (409, json!("requirements"))
    );
    setup.stop().await;
}

#[tokio::test]
async fn a_baselines_name_means_its_newest_version_wherever_it_is_asked() {
    let worker = |older_baseline| TestMac {
        disposable_android: true,
        older_baseline,
        ..Default::default()
    };
    let setup = Setup::new("choice-newest", vec![worker(true), worker(false)]).await;
    let list = async |path: &str| ok(setup.call("GET", path, Value::Null).await);
    eventually("both workers name what they start from", async || {
        let mut found = 0;
        for version in ["shop@1", "shop@2"] {
            let page = list(&format!("/api/v1/devices?baseline={version}")).await;
            found += page["items"].as_array().unwrap().len();
        }
        found == 2
    })
    .await;
    let listed = list("/api/v1/devices?baseline=shop").await;
    let rows = listed["items"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{listed}");
    assert_eq!(rows[0]["baseline"]["version"], 2);

    let explained = list("/api/v1/devices/explain?baseline=shop").await;
    for row in explained["items"].as_array().unwrap() {
        let missing = row["missing"].as_array().unwrap();
        let newest = row["host"] == rows[0]["host"];
        assert_eq!(missing.contains(&json!("baseline")), !newest, "{explained}");
    }
    let id = booking();
    ok(setup.ask(&id, json!({"match": {"baseline": "shop"}})).await);
    let got = setup.reserved(&id).await;
    assert_eq!(got["sessionId"], rows[0]["sessionId"]);
    assert_eq!(got["device"]["baselineId"], "shop@2");
    assert!(got.get("baseline").is_none());
    let active = list("/api/v1/bookings/active").await;
    assert_eq!(active["items"][0]["device"]["baselineId"], "shop@2");
    let other = super::sessions::device_token(&setup.fleet, &setup.cookie).await;
    let hidden = setup.guest(&other, "GET", &path(&id), Value::Null).await;
    assert_eq!(hidden.status, StatusCode::NOT_FOUND);
    assert!(!hidden.text().contains("shop@2"));
    let guest = setup.hand_over(&id).await;
    let shown = ok(setup.guest(&guest, "GET", &path(&id), Value::Null).await);
    assert_eq!(shown["sessionId"], got["sessionId"]);
    assert!(shown["device"].get("baselineId").is_none());
    let bearer = format!("Bearer {guest}");
    let mut events = setup
        .fleet
        .listen(
            &format!("{}/events", path(&id)),
            &[("authorization", bearer.as_str())],
        )
        .await;
    events.until("\"status\":\"reserved\"").await;
    assert!(!events.text.contains("baselineId"));
    assert!(!events.text.contains("shop@2"));
    drop(events);
    assert_eq!(list(&path(&id)).await["device"]["baselineId"], "shop@2");
    // The one that is left starts from an older version, which the name does not mean.
    let old = list("/api/v1/devices?baseline=shop@1").await["items"][0].clone();
    assert!(old.is_object());
    let mut named = json!({"sessionId":old["sessionId"],"revision":old["revision"],
                           "filters":{"baseline":"shop@2"}});
    let refused = setup.ask(&booking(), named.clone()).await;
    assert_eq!(code(&refused), (409, json!("requirements")));
    assert!(refused.json()["device"].get("baselineId").is_none());
    named.as_object_mut().unwrap().remove("filters");
    let plain = booking();
    ok(setup.ask(&plain, named).await);
    let receipt = setup.reserved(&plain).await;
    assert_eq!(receipt["sessionId"], old["sessionId"]);
    assert!(receipt["device"].get("baselineId").is_none());
    setup.stop().await;
}

/// Asked before the device is known, and again about the one the booking is about to get.
#[tokio::test]
async fn the_operators_program_decides_again_on_the_device_a_booking_gets() {
    let setup = Setup::new(
        "choice-program",
        vec![TestMac::default(), TestMac::default()],
    )
    .await;
    std::fs::write(
        setup.file("rule"),
        r#"
read -r line
printf '%s\n' "$line" >> "$1/inputs"
case "$line" in
*'"device":null'*) echo '{}' ;;
*'"mac":"Studio 0"'*) echo '{"deny": "Not this one."}' ;;
*) echo '{}' ;;
esac
"#,
    )
    .unwrap();
    setup.with_program().await;
    let devices = by_mac(&setup, 2).await;
    let id = booking();
    let body = json!({
        "match": {"platform": "ios"}, "label": "Private words", "waitSeconds": 120,
        "metadata": {"team": "payments"},
    });
    ok(setup.ask(&id, body).await);
    let got = setup.reserved(&id).await;
    assert_eq!(got["sessionId"], devices[1]["sessionId"]);
    let inputs = setup.inputs();
    assert!(inputs.len() >= 2);
    assert_eq!(inputs[0]["device"], json!(null));
    assert_eq!(inputs[0]["candidates"].as_array().unwrap().len(), 2);
    let last = inputs.last().unwrap();
    assert_eq!(last["device"], devices[1]["sessionId"]);
    assert_eq!(last["candidates"].as_array().unwrap().len(), 1);
    for input in &inputs {
        assert_eq!(input["request"], id.as_str());
        assert_eq!(input["requirements"]["match"], json!({"platform": "ios"}));
        assert_eq!(input["metadata"], json!({"team": "payments"}));
        assert!(!input.to_string().contains("Private words"));
    }

    // Only the device it may not have is left, and without a wait that is the end.
    let named = json!({"candidates": [
        {"sessionId": devices[0]["sessionId"], "revision": devices[0]["revision"]},
    ]});
    let id = booking();
    ok(setup.ask(&id, named).await);
    let ended = setup
        .seen(&id, "refused", |receipt| receipt["status"] == "unavailable")
        .await;
    assert_eq!(ended["code"], "admission_refused");
    setup.stop().await;
}

#[tokio::test]
async fn a_listener_that_never_reads_holds_up_nobody_and_one_token_has_a_few() {
    let setup = Setup::new("choice-listeners", vec![TestMac::default()]).await;
    let device = setup.devices(1).await.remove(0);
    let held = setup.hold(&device).await;
    let id = booking();
    ok(setup
        .ask(
            &id,
            json!({"match": {"platform": "ios"}, "waitSeconds": 120}),
        )
        .await);
    let mut unread = Vec::new();
    for _ in 0..8 {
        let (stream, line) = setup.listen(&id, &setup.key).await;
        assert!(line.contains("200"), "{line}");
        unread.push(stream);
    }
    let events = format!("{}/events", path(&id));
    let answer = setup.call("GET", &events, Value::Null).await;
    assert_eq!(answer.status, StatusCode::TOO_MANY_REQUESTS);
    // One that leaves makes room.
    drop(unread.pop());
    eventually("there is room again", async || {
        setup.listen(&id, &setup.key).await.1.contains("200")
    })
    .await;
    // Nobody read a word, and the booking goes on.
    drop(held);
    setup.reserved(&id).await;
    setup.cancel(&id).await;
    // The end of the booking ends all of them, read or not.
    let mut told = String::new();
    eventually("the listeners are gone", async || {
        let answer = setup.call("GET", &events, Value::Null).await;
        told = answer.text();
        answer.status == StatusCode::OK
    })
    .await;
    assert!(
        told.contains("event: granted") && told.contains("\"status\":\"cancelled\""),
        "{told}"
    );
    let last = told
        .lines()
        .filter_map(|line| line.strip_prefix("id: "))
        .next_back()
        .unwrap();
    let bearer = format!("Bearer {}", setup.key);
    let after = async |id: &str| {
        let headers = [("authorization", bearer.as_str()), ("last-event-id", id)];
        setup.fleet.send("GET", &events, &headers, "").await
    };
    assert_eq!(after(last).await.status, StatusCode::NO_CONTENT);
    let before = (last.parse::<u64>().unwrap() - 1).to_string();
    let rest = after(&before).await.text();
    assert_eq!(rest.matches("event: ").count(), 1, "{rest}");
    setup.stop().await;
}

#[tokio::test]
async fn following_a_booking_does_not_keep_it() {
    let setup = Setup::new("choice-follow", vec![TestMac::default()]).await;
    setup.devices(1).await;
    let id = booking();
    ok(setup.ask(&id, json!({"match": {"platform": "ios"}})).await);
    setup.reserved(&id).await;
    // Nobody attaches. The answer is whole once the booking is over.
    let told = setup
        .call("GET", &format!("{}/events", path(&id)), Value::Null)
        .await
        .text();
    assert!(told.contains("event: granted"), "{told}");
    assert!(told.contains("\"code\":\"attach_expired\""), "{told}");
    setup.stop().await;
}

#[tokio::test]
async fn a_held_device_that_runs_again_is_told_on_both_streams() {
    let mac = TestMac::default();
    let stopped = mac.stopped.clone();
    let setup = Setup::new("choice-recovers", vec![mac]).await;
    setup.devices(1).await;
    let id = booking();
    let wants = json!({"match": {"platform": "ios"}, "leaseSeconds": 900});
    ok(setup.call("POST", &path(&id), wants).await);
    let receipt = setup.reserved(&id).await;
    let hold = setup.connect(&attach(&id, &receipt), &setup.key).await;
    let hold = hold.unwrap();
    let bearer = format!("Bearer {}", setup.key);
    let headers = [("authorization", bearer.as_str())];
    let events = format!("{}/events", path(&id));
    let mut one = setup.fleet.listen(&events, &headers).await;
    let mut all = follow_all(&setup, &setup.key, None).await;
    for listener in [&mut one, &mut all] {
        listener.until("\"status\":\"attached\"").await;
        assert!(!listener.text.contains("device_"), "{}", listener.text);
    }

    // Only a device that is stopped for 15 seconds is told, which is most of what `until` waits.
    stopped.store(true, Ordering::SeqCst);
    sleep(Duration::from_secs(12)).await;
    for listener in [&mut one, &mut all] {
        listener.until("event: device_unhealthy").await;
        assert!(!listener.text.contains("device_recovered"));
    }
    stopped.store(false, Ordering::SeqCst);
    for listener in [&mut one, &mut all] {
        listener.until("event: device_recovered").await;
        assert_eq!(listener.text.matches("event: device_unhealthy").count(), 1);
    }
    // One that comes later hears of both, in this order, and one that heard of both of neither.
    let mut late = setup.fleet.listen(&events, &headers).await;
    late.until("event: device_recovered").await;
    let at = |event: &str| late.text.find(event);
    assert!(at("event: device_unhealthy") < at("event: device_recovered"));
    let last = late.last_event();
    drop(hold);
    let after = [headers[0], ("last-event-id", last.as_str())];
    let mut again = setup.fleet.listen(&events, &after).await;
    again.until("\"status\":\"ended\"").await;
    assert!(!again.text.contains("event: device_"), "{}", again.text);
    setup.stop().await;
}

/// Follows all bookings of token `key`.
async fn follow_all(setup: &Setup, key: &str, last: Option<&str>) -> Listener {
    let bearer = format!("Bearer {key}");
    let mut headers = vec![("authorization", bearer.as_str())];
    headers.extend(last.map(|id| ("last-event-id", id)));
    setup.fleet.listen(ALL, &headers).await
}

#[tokio::test]
async fn one_stream_tells_of_every_booking_of_a_token_and_of_no_other() {
    let mut setup = Setup::new("choice-all", vec![TestMac::default()]).await;
    setup.devices(1).await;
    let wants = || json!({"match": {"platform": "ios"}, "waitSeconds": 120});
    let (first, second) = (booking(), booking());
    ok(setup.ask(&first, wants()).await);
    setup.reserved(&first).await;
    let mut all = follow_all(&setup, &setup.key, None).await;
    assert_eq!(all.status, StatusCode::OK);
    assert_eq!(all.headers["content-type"], "text/event-stream");
    let fields = json!({"action":"token","name":"Other","host":false,"write":false,"devices":true});
    let other = send(&setup.fleet, &setup.cookie, "POST", "/api/account", fields);
    let other = ok(other.await)["token"].as_str().unwrap().to_owned();
    let mut others = follow_all(&setup, &other, None).await;
    assert_eq!(others.status, StatusCode::OK);

    // What had happened to the first, and then all that happens, also to one made later.
    let of = |id: &str| format!("\"requestId\":\"{id}\"");
    all.until("event: granted").await;
    ok(setup.ask(&second, wants()).await);
    all.until(&of(&second)).await;
    let last = all.last_event();
    setup.cancel(&first).await;
    all.until("\"status\":\"cancelled\"").await;
    setup.reserved(&second).await;
    let told = |text: &str, id: &str, event: &str| {
        text.split("\n\n")
            .any(|part| part.contains(&format!("event: {event}")) && part.contains(&of(id)))
    };
    all.until_so("the second is granted", |text| {
        told(text, &second, "granted")
    })
    .await;

    // One that comes back hears only what it missed.
    let mut again = follow_all(&setup, &setup.key, Some(&last)).await;
    again
        .until_so("the second is granted", |text| {
            told(text, &second, "granted")
        })
        .await;
    assert!(
        !told(&again.text, &first, "granted"),
        "told twice: {}",
        again.text
    );
    assert!(!others.text.contains("requestId"), "{}", others.text);

    // It ends with its token, and the ID means nothing to the hub that starts next.
    let listed = ok(setup.fleet.get("/api/account", &setup.cookie).await);
    let id = (listed["tokens"].as_array().unwrap().iter())
        .find(|token| token["name"] == "Other")
        .unwrap()["id"]
        .clone();
    let revoke = json!({"action":"revoke","id":id});
    ok(send(&setup.fleet, &setup.cookie, "POST", "/api/account", revoke).await);
    others.ended().await;
    assert!(!others.text.contains("requestId"), "{}", others.text);
    setup.cancel(&second).await;
    let last = again.last_event();
    setup.fleet.restart().await;
    all.ended().await;
    let gone = follow_all(&setup, &setup.key, Some(&last)).await;
    assert_eq!(gone.status, StatusCode::GONE);
    let bad = follow_all(&setup, &setup.key, Some("7")).await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    setup.stop().await;
}

#[tokio::test]
async fn the_streams_of_one_booking_and_of_all_share_the_places_of_a_token() {
    let setup = Setup::new("choice-all-places", vec![TestMac::default()]).await;
    setup.devices(1).await;
    let id = booking();
    ok(setup.ask(&id, json!({"match": {"platform": "ios"}})).await);
    let mut unread = Vec::new();
    for _ in 0..4 {
        unread.push(setup.listen(&id, &setup.key).await.0);
    }
    let mut all = Vec::new();
    for _ in 0..4 {
        all.push(follow_all(&setup, &setup.key, None).await);
    }
    assert!(all.iter().all(|one| one.status == StatusCode::OK));
    let refused = follow_all(&setup, &setup.key, None).await;
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    // None of them read a word, and the booking goes on.
    setup.reserved(&id).await;
    setup.cancel(&id).await;
    drop(all);
    eventually("there is room again", async || {
        follow_all(&setup, &setup.key, None).await.status == StatusCode::OK
    })
    .await;
    setup.stop().await;
}

#[tokio::test]
async fn the_secret_of_a_booking_opens_that_booking_and_nothing_else() {
    let setup = Setup::new("choice-guest", vec![TestMac::default()]).await;
    let device = setup.devices(1).await.remove(0);
    let id = booking();
    ok(setup
        .ask(
            &id,
            json!({"match": {"platform": "ios"}, "maxLeaseSeconds": 120}),
        )
        .await);
    let receipt = setup.reserved(&id).await;
    let earlier = setup.hand_over(&id).await;
    let secret = setup.hand_over(&id).await;
    assert!(secret.starts_with("thub_hold_"));
    // Asking again replaces the secret.
    let own = path(&id);
    let answer = setup.guest(&earlier, "GET", &own, Value::Null).await;
    assert_eq!(code(&answer), (403, json!("token_revoked")));
    let seen = ok(setup.guest(&secret, "GET", &own, Value::Null).await);
    assert_eq!(seen["handover"], "open");
    assert!(!seen.to_string().contains(&secret));

    let session = device["sessionId"].as_str().unwrap();
    for (method, route) in [
        ("GET", "/api/v1/devices".to_owned()),
        ("GET", format!("/api/v1/devices/{session}")),
        ("GET", "/api/v1/devices/explain".into()),
        ("GET", "/api/v1/bookings/active".into()),
        ("GET", "/api/v1/bookings/stats".into()),
        ("GET", ALL.into()),
        ("POST", format!("{own}/handover")),
        ("POST", format!("{own}/handover/revoke")),
        ("POST", format!("{own}/close-run")),
        ("POST", own.clone()),
    ] {
        let body = if method == "POST" {
            json!({})
        } else {
            Value::Null
        };
        let answer = setup.guest(&secret, method, &route, body).await;
        assert_eq!(
            code(&answer),
            (403, json!("wrong_scope")),
            "{method} {route}"
        );
    }
    // Another booking is not even said to exist, and none can be made.
    let other = path(&booking());
    for (method, body) in [
        ("GET", Value::Null),
        ("POST", json!({"match": {}, "leaseSeconds": 60})),
    ] {
        let answer = setup.guest(&secret, method, &other, body).await;
        assert_eq!(code(&answer), (404, json!("no_such_booking")));
    }
    for route in [
        "/api/v1/status",
        "/api/v1/token",
        "/api/v1/runs",
        "/api/v1/builds",
        "/api/operations/bookings",
    ] {
        let answer = setup.guest(&secret, "GET", route, Value::Null).await;
        assert!(
            answer.status.is_client_error(),
            "{route}: {}",
            answer.status
        );
    }
    // The page that signs people in tells a guest what it tells a stranger.
    let account = ok(setup
        .guest(&secret, "GET", "/api/account", Value::Null)
        .await);
    let stranger = ok(setup
        .guest("none", "GET", "/api/account", Value::Null)
        .await);
    assert_eq!(account, stranger);

    // It attaches, uses the device, and renews no further than the owner could.
    let route = attach(&id, &receipt);
    let mut hold = setup.connect(&route, &secret).await.unwrap();
    let request = Request {
        tool: "query_ui_tree".into(),
        arguments: Default::default(),
    };
    agent::send(&mut hold, &request, MAX_REQUEST).await.unwrap();
    assert!(matches!(
        agent::receive(&mut hold, MAX_REPLY).await.unwrap(),
        Reply::Done { .. }
    ));
    let renew = format!("{own}/renew");
    let renewed = setup
        .guest(&secret, "POST", &renew, json!({"leaseSeconds": 90}))
        .await;
    assert_eq!(ok(renewed)["leaseSeconds"], 90);
    let answer = setup
        .guest(&secret, "POST", &renew, json!({"leaseSeconds": 121}))
        .await;
    assert_eq!(code(&answer), (409, json!("lease_too_long")));

    // One connection, so one order of actions: the owner reads along and cannot join.
    assert!(setup.connect(&route, &setup.key).await.is_err());
    assert_eq!(
        ok(setup.call("GET", &own, Value::Null).await)["handover"],
        "attached"
    );
    let answer = setup
        .call("POST", &format!("{own}/handover"), json!({}))
        .await;
    assert_eq!(code(&answer), (409, json!("already_attached")));
    // The owner takes the device back, which ends the booking and the secret with it.
    ok(setup
        .call("POST", &format!("{own}/handover/revoke"), json!({}))
        .await);
    setup
        .seen(&id, "cancelled", |receipt| receipt["status"] == "cancelled")
        .await;
    let answer = setup.guest(&secret, "GET", &own, Value::Null).await;
    assert_eq!(code(&answer), (403, json!("token_revoked")));
    setup.stop().await;
}

#[tokio::test]
async fn an_interrupted_guest_cannot_pass_on_or_repeat_a_claim() {
    let probe = Arc::new(Inspection::default());
    let mac = TestMac {
        inspection: Some(probe.clone()),
        ..Default::default()
    };
    mac.stall_claim.store(true, Ordering::SeqCst);
    let setup = Setup::new("choice-lost-claim", vec![mac.clone()]).await;
    setup.devices(1).await;
    let id = booking();
    let body = json!({"match": {"platform": "ios"}});
    ok(setup.ask(&id, body.clone()).await);
    let receipt = setup.reserved(&id).await;
    let route = attach(&id, &receipt);
    let handover = format!("{}/handover", path(&id));

    // Taking the unused secret back leaves the original reservation in place.
    let revoked = setup.hand_over(&id).await;
    let kept = ok(setup
        .call("POST", &format!("{handover}/revoke"), json!({}))
        .await);
    assert_eq!(kept["status"], "reserved");
    assert_eq!(kept["attachBy"], receipt["attachBy"]);
    let dial = setup.dialer();
    assert!(dial.open(&route, &revoked).await.is_err());
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);

    // Even before the Mac answers, the right to attach has been spent.
    let guest = setup.hand_over(&id).await;
    let socket = dial.open(&route, &guest).await.unwrap();
    eventually("claim reached the Mac", async || {
        probe.claims.load(Ordering::SeqCst) == 1
    })
    .await;
    let refused = setup.call("POST", &handover, json!({})).await;
    assert_eq!(code(&refused), (409, json!("already_attached")));
    assert!(dial.open(&route, &guest).await.is_err());
    assert!(dial.open(&route, &setup.key).await.is_err());
    drop(socket);
    mac.resume_claim.notify_one();
    setup.seen(&id, "ended", |r| r["status"] == "ended").await;
    assert_eq!(ok(setup.ask(&id, body).await)["status"], "ended");
    assert!(dial.open(&route, &guest).await.is_err());
    assert!(dial.open(&route, &setup.key).await.is_err());
    setup.devices(1).await;
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    setup.stop().await;
}

#[tokio::test]
async fn the_owner_and_the_guest_never_both_attach() {
    let setup = Setup::new("choice-one-owner", vec![TestMac::default()]).await;
    for _ in 0..5 {
        setup.devices(1).await;
        let id = booking();
        ok(setup.ask(&id, json!({"match": {"platform": "ios"}})).await);
        let receipt = setup.reserved(&id).await;
        let secret = setup.hand_over(&id).await;
        let route = attach(&id, &receipt);
        let (owner, guest) = tokio::join!(
            setup.connect(&route, &setup.key),
            setup.connect(&route, &secret)
        );
        assert_ne!(owner.is_ok(), guest.is_ok());
        let read = setup.guest(&secret, "GET", &path(&id), Value::Null).await;
        // The owner that attached has no use for a guest.
        assert_eq!(read.status.is_success(), guest.is_ok());
        setup.cancel(&id).await;
    }
    setup.stop().await;
}

#[tokio::test]
async fn the_secret_ends_with_the_booking_and_with_the_owners_token() {
    let setup = Setup::new("choice-guest-ends", vec![TestMac::default()]).await;
    let ended = async |id: &str, secret: &str| {
        for (method, route) in [
            ("GET", path(id)),
            ("GET", format!("{}/events", path(id))),
            ("POST", format!("{}/renew", path(id))),
            ("POST", format!("{}/cancel", path(id))),
        ] {
            let body = if method == "POST" {
                json!({"leaseSeconds": 60})
            } else {
                Value::Null
            };
            let answer = setup.guest(secret, method, &route, body).await;
            assert_eq!(code(&answer), (403, json!("token_revoked")), "{route}");
        }
    };
    setup.devices(1).await;
    let id = booking();
    ok(setup.ask(&id, json!({"match": {"platform": "ios"}})).await);
    setup.reserved(&id).await;
    let secret = setup.hand_over(&id).await;
    ok(setup
        .guest(&secret, "POST", &format!("{}/cancel", path(&id)), json!({}))
        .await);
    setup
        .seen(&id, "cancelled", |receipt| receipt["status"] == "cancelled")
        .await;
    ended(&id, &secret).await;
    let answer = setup
        .call("POST", &format!("{}/handover", path(&id)), json!({}))
        .await;
    assert_eq!(answer.status, StatusCode::CONFLICT);

    setup.devices(1).await;
    let id = booking();
    ok(setup.ask(&id, json!({"match": {"platform": "ios"}})).await);
    let receipt = setup.reserved(&id).await;
    let secret = setup.hand_over(&id).await;
    let mut hold = setup
        .connect(&attach(&id, &receipt), &secret)
        .await
        .unwrap();
    let account = ok(setup.fleet.get("/api/account", &setup.cookie).await);
    let token = (account["tokens"].as_array().unwrap().iter())
        .find(|token| token["name"] == "Device")
        .unwrap();
    let revoke = json!({"action": "revoke", "id": token["id"]});
    ok(send(&setup.fleet, &setup.cookie, "POST", "/api/account", revoke).await);
    ended(&id, &secret).await;
    // The device goes too, though the guest did nothing wrong.
    let gone = timeout(
        Duration::from_secs(60),
        agent::receive(&mut hold, MAX_REPLY),
    );
    assert!(!matches!(
        gone.await.unwrap(),
        Ok(Reply::Ready | Reply::Done { .. })
    ));
    setup.stop().await;
}
