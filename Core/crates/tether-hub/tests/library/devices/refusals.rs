//! The code of each refusal, asked for through the route a client uses. The sentence and the
//! status beside it are the ones clients knew before there were codes.
use super::*;
use crate::support::{Answer, SteadyLoad};
use tether_hub_link::refusal::Code;

const DEVICES: &str = "/api/v1/devices";

pub(super) fn id(ago: i64, number: u32) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    format!("{}-00000000-0000-4000-8000-{number:012}", now - ago)
}

pub(super) fn booking(id: &str) -> String {
    format!("/api/v1/bookings/{id}")
}

#[track_caller]
pub(super) fn refused(answer: &Answer, status: u16, code: Code, sentence: &str) {
    let said = answer.json();
    assert_eq!(answer.status.as_u16(), status, "{said}");
    assert_eq!(said["error"], sentence);
    assert_eq!(said["code"], code.word(), "{said}");
    assert_eq!(said["retryable"], code.retryable(), "{said}");
    assert!(code.statuses().contains(&status), "{}", code.word());
}

pub(super) struct Client<'a> {
    pub fleet: &'a Fleet,
    pub bearer: String,
}

impl Client<'_> {
    pub async fn get(&self, path: &str) -> Answer {
        self.fleet
            .send("GET", path, &[("authorization", &self.bearer)], "")
            .await
    }

    pub async fn post(&self, path: &str, body: Value) -> Answer {
        let headers = [
            ("authorization", self.bearer.as_str()),
            ("content-type", "application/json"),
        ];
        self.fleet
            .send("POST", path, &headers, body.to_string())
            .await
    }

    pub async fn row(&self, kind: &str) -> Value {
        let mut found = Value::Null;
        eventually("the device is listed", async || {
            let rows = ok(self.get(DEVICES).await);
            found = rows["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["kind"] == kind)
                .cloned()
                .unwrap_or_default();
            found.is_object()
        })
        .await;
        found
    }

    pub async fn until(&self, id: &str, status: &str) -> Value {
        let mut receipt = Value::Null;
        for _ in 0..500 {
            receipt = ok(self.get(&booking(id)).await);
            if receipt["status"] == status {
                return receipt;
            }
            sleep(Duration::from_millis(50)).await;
        }
        panic!("the booking never became {status}: {receipt}");
    }

    pub async fn reason(&self, kind: &str) -> Value {
        let row = self.row(kind).await;
        let path = format!(
            "{DEVICES}/explain?sessionId={}",
            row["sessionId"].as_str().unwrap()
        );
        ok(self.get(&path).await)["items"][0]["reason"].clone()
    }
}

pub(super) async fn token(fleet: &Fleet, cookie: &str, devices: bool) -> String {
    let name = if devices { "Devices" } else { "Reports" };
    let fields = json!({"action":"token","name":name,"host":false,"write":false,"devices":devices});
    let made = ok(send(fleet, cookie, "POST", "/api/account", fields).await);
    made["token"].as_str().unwrap().to_owned()
}

/// Writes the hub's settings and waits until a listing shows that it follows them.
pub(super) async fn limits(fleet: &Fleet, client: &Client<'_>, idle: u64, settings: Value) {
    let mut settings = settings;
    settings["lease-idle"] = format!("{idle}s").into();
    let path = fleet.state_dir.join("settings.json");
    let partial = fleet.state_dir.join("settings.json.new");
    std::fs::write(
        &partial,
        json!({"version": 1, "settings": settings}).to_string(),
    )
    .unwrap();
    std::fs::set_permissions(
        &partial,
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    std::fs::rename(&partial, &path).unwrap();
    eventually("the hub follows its settings", async || {
        client.row("simulator").await["idleTimeoutSeconds"] == idle
    })
    .await;
}

/// A client that gives up while the Mac is letting the device go leaves the hub to wait for the
/// Mac, for as long as `inspection-release-wait` says and no longer.
#[tokio::test]
async fn an_abandoned_inspection_holds_its_device_only_as_long_as_the_release_wait() {
    let mut fleet = Fleet::start("inspection-release-wait").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    // Its cleanup is never signalled, so the Mac does not confirm that it let the device go.
    let actions = Arc::new(TestMac {
        inspection: Some(probe.clone()),
        cleanup: Some(Default::default()),
        ..TestMac::default()
    });
    let mac = fleet
        .connect_actions(&fleet.add_mac("Inspector"), &page, actions, true)
        .await;
    let settings = json!({"inspection-release-wait": "1s"});
    limits(&fleet, &client, 60, settings).await;
    let row = client.row("simulator").await;
    let screen = format!(
        "/api/v1/sessions/{}/screenshot",
        row["sessionId"].as_str().unwrap()
    );
    let code = async || client.get(&screen).await.json()["code"].clone();
    // Asking earlier could start the inspection here instead of in the request that gives up.
    let under_way = eventually("the hub asks the Mac to let go", async || {
        probe.claims.load(Ordering::SeqCst) > 0 && code().await == Code::DeviceReleasing.word()
    });
    tokio::select! {
        answer = client.get(&screen) => {
            panic!("answered before the Mac let the device go: {}", answer.text())
        }
        () = under_way => {}
    }
    // The next request is refused by the Mac at once instead of starting another inspection.
    probe.deny.store(true, Ordering::SeqCst);
    // The Mac itself gives up after five seconds, so only a shorter wait of the hub's can show.
    let given_up = Instant::now();
    eventually("the hub stops waiting", async || {
        code().await != Code::DeviceReleasing.word()
    })
    .await;
    assert!(
        given_up.elapsed() < Duration::from_secs(3),
        "{:?}",
        given_up.elapsed()
    );
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_refused_device_request_says_why_in_a_word() {
    let mut fleet = Fleet::start("refusal-devices").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let denied = "Device control is not allowed.";
    let reports = Client {
        fleet: &fleet,
        bearer: format!("Bearer {}", token(&fleet, &admin, false).await),
    };
    let nobody = Client {
        fleet: &fleet,
        bearer: format!("Bearer thub_api_{}", "A".repeat(43)),
    };
    for path in [DEVICES.to_owned(), booking(&id(0, 1))] {
        refused(&reports.get(&path).await, 403, Code::WrongScope, denied);
        refused(&nobody.get(&path).await, 403, Code::TokenRevoked, denied);
    }
    refused(
        &fleet.get(DEVICES, &admin).await,
        401,
        Code::NotSignedIn,
        "Use a device control token.",
    );
    let real = [
        ("authorization", client.bearer.as_str()),
        ("x-tether-real-devices", "1"),
    ];
    refused(
        &fleet.send("GET", DEVICES, &real, "").await,
        403,
        Code::PoolRefused,
        "Real devices go only to tokens a device pool names. Ask the hub's operator to add the phone to your token's pool.",
    );

    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Agents"),
            &page,
            Arc::new(TestMac {
                inspection: Some(probe.clone()),
                ..Default::default()
            }),
            true,
        )
        .await;
    let row = client.row("simulator").await;
    let session = row["sessionId"].as_str().unwrap();
    let other = "A".repeat(43);
    refused(
        &client.get(&format!("{DEVICES}/{other}")).await,
        404,
        Code::NoSuchDevice,
        "No such virtual device.",
    );
    let again = "Check the revision and queue wait. List devices again.";
    let path = format!("{DEVICES}/{session}?revision={other}");
    refused(&client.get(&path).await, 409, Code::StaleRevision, again);
    let revision = row["revision"].as_str().unwrap();
    let path = format!("{DEVICES}/{session}?revision={revision}&wait=0");
    refused(&client.get(&path).await, 409, Code::Conflict, again);
    let again = "Check candidates and wait. List devices again.";
    let path = format!("{DEVICES}/any?wait=1&candidate={session}.{other}");
    refused(&client.get(&path).await, 409, Code::StaleRevision, again);
    let path = format!("{DEVICES}/any?wait=0&candidate={session}.{revision}");
    refused(&client.get(&path).await, 409, Code::Conflict, again);

    // Reading a device: one that is off, and one someone holds.
    let choose = "Choose a free, booted virtual device.";
    let off = client.row("emulator").await;
    let read = |row: &Value| {
        format!(
            "/api/v1/sessions/{}/screenshot",
            row["sessionId"].as_str().unwrap()
        )
    };
    refused(&client.get(&read(&off)).await, 409, Code::NotBooted, choose);
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut held = WsByteStream::new(
        dial.open(&format!("{DEVICES}/{session}"), &key)
            .await
            .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut held, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    refused(
        &client.get(&read(&row)).await,
        409,
        Code::DeviceBusy,
        choose,
    );
    assert_eq!(client.reason("simulator").await, "held");
    drop(held);
    let reach = format!("/api/v1/sessions/{session}/reach");
    let form = [
        ("authorization", client.bearer.as_str()),
        ("content-type", "application/x-www-form-urlencoded"),
    ];
    refused(
        &fleet.send("POST", &reach, &form, "{}").await,
        415,
        Code::UnsupportedMediaType,
        "Send the body as JSON, with the content type application/json.",
    );
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn a_refused_booking_says_why_in_a_word() {
    let mut fleet = Fleet::start("refusal-bookings").await;
    let admin = admin(&fleet).await;
    let key = token(&fleet, &admin, true).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Agents"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    let row = client.row("simulator").await;
    let (session, revision) = (
        row["sessionId"].as_str().unwrap(),
        row["revision"].as_str().unwrap(),
    );
    let select = |more: Value| {
        let mut body = json!({"sessionId": session, "revision": revision, "leaseSeconds": 60});
        for (name, value) in more.as_object().unwrap() {
            body[name] = value.clone();
        }
        body
    };
    let bad = "Check the booking ID and parameters.";
    let long = "This hub books a device for 1h at most. Ask for a shorter lease.";
    let run = id(0, 90);
    let closed = id(0, 91);
    ok(client
        .post(&format!("{}/close-run", booking(&closed)), json!({}))
        .await);
    for (number, (ago, body, status, code, sentence)) in [
        (
            0,
            json!({"sessionId": session, "revision": revision}),
            400,
            Code::NoDefaultLength,
            "This hub has no default lease length. Ask for one with leaseSeconds.",
        ),
        (
            0,
            select(json!({"leaseSeconds": 3601})),
            400,
            Code::LeaseTooLong,
            long,
        ),
        (
            0,
            select(json!({"leaseSeconds": 0})),
            400,
            Code::InvalidLength,
            bad,
        ),
        (
            0,
            select(json!({"maxLeaseSeconds": 59})),
            400,
            Code::InvalidLength,
            bad,
        ),
        (400, select(json!({})), 400, Code::StaleId, bad),
        (
            0,
            select(json!({"runId": id(4000, 92)})),
            400,
            Code::StaleRun,
            "Use a fresh run ID.",
        ),
        (
            0,
            select(json!({"runId": closed})),
            409,
            Code::RunClosed,
            "Run closed.",
        ),
        (
            0,
            select(json!({"revision": "A".repeat(43)})),
            404,
            Code::StaleRevision,
            "No such device revision.",
        ),
        (0, select(json!({"other": 1})), 400, Code::BadRequest, bad),
    ]
    .into_iter()
    .enumerate()
    {
        let path = booking(&id(ago, number as u32 + 10));
        refused(&client.post(&path, body).await, status, code, sentence);
    }
    let none = booking(&id(0, 99));
    let missing = "No such booking.";
    refused(&client.get(&none).await, 404, Code::NoSuchBooking, missing);
    for (action, body) in [
        ("cancel", json!({})),
        ("renew", json!({"leaseSeconds": 60})),
    ] {
        let answer = client.post(&format!("{none}/{action}"), body).await;
        refused(&answer, 404, Code::NoSuchBooking, missing);
    }

    // JSON is the only type, and a request that names none is taken as JSON.
    let first = id(0, 1);
    let form = [
        ("authorization", client.bearer.as_str()),
        ("content-type", "application/x-www-form-urlencoded"),
    ];
    let body = select(json!({"maxLeaseSeconds": 600})).to_string();
    let not_json = "Send the body as JSON, with the content type application/json.";
    for path in [booking(&first), format!("{}/renew", booking(&first))] {
        refused(
            &fleet.send("POST", &path, &form, body.clone()).await,
            415,
            Code::UnsupportedMediaType,
            not_json,
        );
    }
    ok(fleet.send("POST", &booking(&first), &form[..1], body).await);
    let changed = select(json!({"leaseSeconds": 61}));
    refused(
        &client.post(&booking(&first), changed).await,
        409,
        Code::Changed,
        "Booking parameters changed.",
    );

    // Reserved: nobody attached yet.
    assert_eq!(client.until(&first, "reserved").await["code"], Value::Null);
    let renew = format!("{}/renew", booking(&first));
    let no_renewal = "Booking cannot be renewed.";
    let length = |seconds: u64| json!({"leaseSeconds": seconds});
    refused(
        &client.post(&renew, length(90)).await,
        409,
        Code::NotReady,
        no_renewal,
    );
    refused(
        &client.post(&renew, length(0)).await,
        400,
        Code::InvalidLength,
        bad,
    );
    let upgrade = [
        ("authorization", client.bearer.as_str()),
        ("connection", "Upgrade"),
        ("upgrade", "websocket"),
        ("sec-websocket-version", "13"),
        ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
    ];
    let attach = |id: &str, revision: &str| {
        format!(
            "{}/attach?sessionId={session}&revision={revision}",
            booking(id)
        )
    };
    let try_attach = async |id: &str, revision: &str| {
        fleet.send("GET", &attach(id, revision), &upgrade, "").await
    };
    let no_attach = "Booking cannot be attached.";
    refused(
        &try_attach(&first, &"A".repeat(43)).await,
        409,
        Code::Changed,
        no_attach,
    );
    // Attached: once, and renewed only within what it was made for.
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut hold = WsByteStream::new(dial.open(&attach(&first, revision), &key).await.unwrap());
    assert!(matches!(
        agent::receive(&mut hold, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    client.until(&first, "attached").await;
    refused(
        &try_attach(&first, revision).await,
        409,
        Code::AlreadyAttached,
        no_attach,
    );
    for (seconds, code) in [(601, Code::LeaseTooLong), (59, Code::InvalidLength)] {
        let answer = client.post(&renew, length(seconds)).await;
        refused(&answer, 409, code, no_renewal);
    }

    // Others hear what stands in their way.
    let waiting = id(0, 2);
    let body = select(json!({"waitSeconds": 300, "runId": run}));
    ok(client.post(&booking(&waiting), body).await);
    let receipt = ok(client.get(&booking(&waiting)).await);
    assert_eq!(
        (&receipt["status"], &receipt["code"]),
        (&json!("pending"), &json!("held"))
    );
    refused(
        &try_attach(&waiting, revision).await,
        409,
        Code::NotReady,
        no_attach,
    );
    let overview = ok(fleet.get("/api/operations/bookings", &admin).await);
    assert_eq!(overview["waiting"]["items"][0]["code"], "held");
    let busy = id(0, 3);
    ok(client.post(&booking(&busy), select(json!({}))).await);
    assert_eq!(client.until(&busy, "busy").await["code"], "queued");
    refused(
        &try_attach(&busy, revision).await,
        409,
        Code::HoldEnded,
        no_attach,
    );
    limits(&fleet, &client, 200, json!({"queue-per-account": "1"})).await;
    let full = id(0, 4);
    let body = select(json!({"waitSeconds": 30}));
    ok(client.post(&booking(&full), body.clone()).await);
    assert_eq!(
        client.until(&full, "busy").await["code"],
        "account_queue_full"
    );
    limits(&fleet, &client, 201, json!({"queue-per-mac": "1"})).await;
    let full = id(0, 5);
    ok(client.post(&booking(&full), body).await);
    assert_eq!(client.until(&full, "busy").await["code"], "queue_full");
    limits(&fleet, &client, 202, json!({"devices-per-account": "1"})).await;
    let android = client.row("emulator").await;
    let full = id(0, 6);
    let body = json!({"sessionId": android["sessionId"], "revision": android["revision"], "leaseSeconds": 60});
    ok(client.post(&booking(&full), body).await);
    assert_eq!(client.until(&full, "busy").await["code"], "account_full");
    assert_eq!(client.reason("emulator").await, "account_full");
    limits(&fleet, &client, 203, json!({})).await;

    drop(hold);
    assert_eq!(client.until(&first, "ended").await["code"], "hold_ended");
    refused(
        &client.post(&renew, length(90)).await,
        409,
        Code::HoldEnded,
        no_renewal,
    );

    // The one that waited gets the device. Nobody attaches, so the hub lets it go.
    client.until(&waiting, "reserved").await;
    assert_eq!(
        client.until(&waiting, "expired").await["code"],
        "attach_expired"
    );
    refused(
        &try_attach(&waiting, revision).await,
        409,
        Code::AttachExpired,
        no_attach,
    );
    let cancelled = id(0, 7);
    ok(client.post(&booking(&cancelled), select(json!({}))).await);
    client.until(&cancelled, "reserved").await;
    // A wait that ends before the device is free.
    let short = id(0, 8);
    let body = select(json!({"waitSeconds": 1}));
    ok(client.post(&booking(&short), body).await);
    assert_eq!(
        client.until(&short, "expired").await["code"],
        "queue_expired"
    );
    ok(client
        .post(&format!("{}/cancel", booking(&cancelled)), json!({}))
        .await);
    refused(
        &try_attach(&cancelled, revision).await,
        409,
        Code::Cancelled,
        no_attach,
    );
    assert_eq!(
        client.until(&cancelled, "cancelled").await["code"],
        "cancelled"
    );

    // Paused by the operator.
    tether_hub::admin::drain_agents(&fleet.state, "Agents", true).unwrap();
    eventually("the Mac is paused", async || {
        client.reason("simulator").await == "agent_drain"
    })
    .await;
    let paused = id(0, 9);
    ok(client.post(&booking(&paused), select(json!({}))).await);
    assert_eq!(client.until(&paused, "busy").await["code"], "agent_drain");

    // The most bookings an account may make in an hour.
    let mut answer = None;
    for number in 1000..1600 {
        let made = client
            .post(&booking(&id(0, number)), select(json!({})))
            .await;
        if !made.status.is_success() {
            answer = Some(made);
            break;
        }
    }
    refused(
        &answer.expect("a limit"),
        429,
        Code::LimitReached,
        "Booking limit reached.",
    );
    mac.stop().await;

    // A restart forgets what a booking was, and says so.
    fleet.restart().await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {key}"),
    };
    assert_eq!(
        ok(client.get(&booking(&first)).await),
        json!({"status": "interrupted", "code": "interrupted"})
    );
    let answer = client
        .post(&format!("{}/renew", booking(&first)), length(90))
        .await;
    refused(&answer, 409, Code::Interrupted, "Booking interrupted.");
    fleet.stop().await;
}

#[tokio::test]
async fn a_mac_over_its_load_limit_is_named_as_the_reason() {
    let mut fleet = Fleet::start("refusal-load").await;
    let admin = admin(&fleet).await;
    let client = Client {
        fleet: &fleet,
        bearer: format!("Bearer {}", token(&fleet, &admin, true).await),
    };
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions_with_load(
            &fleet.add_mac("Busy"),
            &page,
            Arc::new(TestMac::default()),
            true,
            Some(SteadyLoad::new(20, 99)),
        )
        .await;
    eventually("the load is reported", async || {
        client.row("simulator").await["hostOverLimit"] == true
    })
    .await;
    let row = client.row("simulator").await;
    refused(
        &client
            .get(&format!(
                "/api/v1/sessions/{}/screenshot",
                row["sessionId"].as_str().unwrap()
            ))
            .await,
        409,
        Code::HostPressure,
        "The Mac is over its CPU or memory limit.",
    );
    let made = id(0, 1);
    let body =
        json!({"sessionId": row["sessionId"], "revision": row["revision"], "leaseSeconds": 60});
    ok(client.post(&booking(&made), body).await);
    assert_eq!(client.until(&made, "busy").await["code"], "host_pressure");
    mac.stop().await;
    fleet.stop().await;
}
