//! A device by its name, for a client that waits until it is its turn: which one it gets, what is
//! refused at once, who is first in line, and what a Mac without room, a client that is gone and
//! a hub that starts again change about it.
use tether_hub_link::creation::Failure;

use super::admission::{Setup, booking};
use super::choices::code;
use super::creating::*;
use super::*;

/// What `tether-fleet borrow` asks for.
fn wanted(device: &str, os: &str) -> Value {
    json!({
        "match": {"platform": "ios", "device": device, "os": os, "create": true},
        "untilMyTurn": true,
    })
}

fn a_pro() -> Value {
    wanted("iPhone 17 Pro", "newest")
}

async fn line(setup: &Setup, id: &str, place: u64) -> Value {
    let receipt = setup
        .seen(id, "in line", |receipt| receipt["queuePosition"] == place)
        .await;
    assert_eq!(receipt["status"], "pending", "{receipt}");
    receipt
}

async fn ended(setup: &Setup, id: &str, status: &str) -> Value {
    setup
        .seen(id, status, |receipt| receipt["status"] == status)
        .await
}

async fn listed(setup: &Setup, count: usize) -> Vec<Value> {
    let list = async || {
        let list = ok(setup.call("GET", "/api/v1/devices", Value::Null).await);
        list["items"].as_array().unwrap().clone()
    };
    eventually("the devices are listed", async || {
        list().await.len() == count
    })
    .await;
    list().await
}

#[tokio::test]
async fn a_booted_device_goes_first_then_one_that_is_off_then_a_new_one_and_then_the_line() {
    let (setup, page, token) = hub("borrow-order").await;
    let shelf = Worker::keeps(vec![
        device(
            &pro()[0],
            "00000000-0000-0000-0000-00000000A0D1",
            "shutdown",
        ),
        device(&pro()[0], "00000000-0000-0000-0000-00000000A0D2", "booted"),
    ]);
    let shelf = connect(
        &setup.fleet,
        &host_token(&setup, "Shelf").await,
        &page,
        shelf,
        None,
    )
    .await;
    let worker = Arc::new(Worker::new(pro()));
    let mac = open(&setup, &page, &token, &worker).await;
    let there = listed(&setup, 2).await;
    let state = |receipt: &Value| {
        let row = (there.iter()).find(|row| row["sessionId"] == receipt["sessionId"]);
        row.map(|row| row["state"].clone())
    };

    let ids: Vec<String> = (0..5).map(|_| booking()).collect();
    ok(setup.ask(&ids[0], a_pro()).await);
    let first = setup.reserved(&ids[0]).await;
    assert_eq!(state(&first), Some(json!("booted")), "{first}");
    ok(setup.ask(&ids[1], a_pro()).await);
    let second = setup.reserved(&ids[1]).await;
    assert_eq!(state(&second), Some(json!("shutdown")), "{second}");
    assert_eq!(worker.asked(), 0);
    ok(setup.ask(&ids[2], a_pro()).await);
    let third = setup.reserved(&ids[2]).await;
    assert_eq!((state(&third), worker.asked()), (None, 1), "{third}");
    assert_eq!(third["creation"]["stage"], "ready");
    for (index, place) in [(3, 1), (4, 2)] {
        let asked = ok(setup.ask(&ids[index], a_pro()).await);
        assert_eq!(asked["untilMyTurn"], true, "{asked}");
        assert_eq!(asked["waitSeconds"], Value::Null, "{asked}");
        line(&setup, &ids[index], place).await;
    }

    // The next in line gets what is given back.
    setup.cancel(&ids[0]).await;
    let fourth = setup.reserved(&ids[3]).await;
    assert_eq!(fourth["sessionId"], first["sessionId"]);
    line(&setup, &ids[4], 1).await;
    // Whoever leaves the line leaves nothing behind.
    setup.cancel(&ids[4]).await;
    ended(&setup, &ids[4], "cancelled").await;
    assert_eq!(worker.asked(), 1);
    mac.stop().await;
    shelf.stop().await;
    setup.stop().await;
}

#[tokio::test]
async fn deciding_on_a_free_device_leaves_another_macs_slot_free() {
    let (setup, page, token) = hub("borrow-deciding").await;
    let shelf = Worker::keeps(vec![device(
        &pro()[0],
        "00000000-0000-0000-0000-00000000A0D1",
        "booted",
    )]);
    let shelf = connect(
        &setup.fleet,
        &host_token(&setup, "Shelf").await,
        &page,
        shelf,
        None,
    )
    .await;
    let worker = Arc::new(Worker::new(pro()));
    let mac = open(&setup, &page, &token, &worker).await;
    let devices = setup.devices(1).await;
    // Pause only the decision on a specific device. Admission and creation have device null.
    std::fs::write(
        setup.file("rule"),
        r#"
read -r line
case "$line" in
*'"device":"'*)
    : > "$1/deciding"
    while [ ! -e "$1/go" ]; do sleep 0.1; done ;;
esac
echo '{}'
"#,
    )
    .unwrap();
    setup.with_program().await;
    let (first, next) = (booking(), booking());
    let mut ask = json!({"match": {"platform": "ios", "create": true}, "untilMyTurn": true});
    ok(setup.ask(&first, ask.clone()).await);
    eventually("deciding on the listed device", async || {
        setup.file("deciding").exists()
    })
    .await;
    ask["untilMyTurn"] = false.into();
    ask["waitSeconds"] = 0.into();
    ok(setup.ask(&next, ask).await);
    let made = setup
        .seen(&next, "reserved or refused", |r| {
            !matches!(r["status"].as_str(), Some("pending" | "preparing"))
        })
        .await;
    std::fs::write(setup.file("go"), "").unwrap();
    assert_eq!(made["status"], "reserved", "{made}");
    assert_eq!(made["creation"]["stage"], "ready");
    assert_eq!(
        setup.reserved(&first).await["sessionId"],
        devices[0]["sessionId"]
    );
    setup.cancel(&first).await;
    setup.cancel(&next).await;
    mac.stop().await;
    shelf.stop().await;
    setup.stop().await;
}

#[tokio::test]
async fn a_name_that_nothing_has_or_that_several_have_is_refused_at_once_with_what_there_is() {
    let (setup, page, token) = hub("borrow-names").await;
    let worker = Arc::new(Worker::new(vec![
        phone("iphone-17-pro", "26.4"),
        phone("iphone-17-pro-max", "26.0"),
        phone("iphone-17-pro", "26.0"),
    ]));
    let mac = connect(
        &setup.fleet,
        &token,
        &page,
        worker.clone(),
        Some(ALL_PHONES),
    )
    .await;
    eventually("the catalog arrived", async || {
        let seen = ok(setup.call("GET", "/api/v1/catalog", Value::Null).await);
        seen["items"].as_array().unwrap().len() == 3
    })
    .await;
    for (device, os, expected, says) in [
        (
            "iPhone 99",
            "newest",
            "unknown_model",
            &["Test iphone-17-pro", "devices catalog"][..],
        ),
        (
            "17",
            "newest",
            "ambiguous_model",
            &["Test iphone-17-pro", "Test iphone-17-pro-max"],
        ),
        (
            "iPhone 17 Pro",
            "18.6",
            "system_not_installed",
            &["iOS 26.4, iOS 26.0"],
        ),
        (
            "iPhone 17 Pro Max",
            "26.4",
            "system_not_installed",
            &["Installed for it: iOS 26.0."],
        ),
    ] {
        let id = booking();
        let answer = setup.ask(&id, wanted(device, os)).await;
        assert_eq!(code(&answer), (409, json!(expected)), "{device} {os}");
        let sentence = answer.json()["error"].as_str().unwrap().to_owned();
        for word in says {
            assert!(sentence.contains(word), "{sentence}");
        }
        // Nothing waits for it.
        let path = format!("/api/v1/bookings/{id}");
        assert_eq!(setup.call("GET", &path, Value::Null).await.status, 404);
    }
    for bad in [
        wanted("iPhone 17 Pro", "soon"),
        wanted(" ", "26"),
        json!({"match": {"device": "iPhone 17 Pro", "model": "iPhone 17 Pro"}}),
        json!({"match": {"os": "26", "osVersion": "26.4"}}),
    ] {
        assert_eq!(
            setup.ask(&booking(), bad.clone()).await.status,
            400,
            "{bad}"
        );
    }
    assert_eq!(worker.asked(), 0);

    // The whole name of one model is that model, though another one begins with it.
    let id = booking();
    ok(setup.ask(&id, wanted("iphone 17 pro", "26.0")).await);
    let receipt = setup.reserved(&id).await;
    let made = &receipt["creation"]["device"];
    assert_eq!(made["model"], "Test iphone-17-pro", "{receipt}");
    assert_eq!(made["osVersion"], "26.0", "{receipt}");
    mac.stop().await;
    setup.stop().await;
}

#[tokio::test]
async fn the_newest_system_is_made_rather_than_an_older_one_taken() {
    let (setup, page, token) = hub("borrow-newest").await;
    let older = device(
        &phone("iphone-17-pro", "26.0"),
        "00000000-0000-0000-0000-00000000A0D1",
        "booted",
    );
    let shelf = connect(
        &setup.fleet,
        &host_token(&setup, "Shelf").await,
        &page,
        Worker::keeps(vec![older]),
        None,
    )
    .await;
    let worker = Arc::new(Worker::new(pro()));
    let mac = open(&setup, &page, &token, &worker).await;
    let there = listed(&setup, 1).await.remove(0);

    // Any 26 will do for this one, so it takes the device that is there.
    let any = booking();
    ok(setup.ask(&any, wanted("iPhone 17 Pro", "26")).await);
    let receipt = setup.reserved(&any).await;
    assert_eq!(receipt["sessionId"], there["sessionId"], "{receipt}");
    setup.cancel(&any).await;
    ended(&setup, &any, "cancelled").await;

    let newest = booking();
    ok(setup.ask(&newest, a_pro()).await);
    let receipt = setup.reserved(&newest).await;
    assert_eq!(receipt["creation"]["device"]["osVersion"], "26.4");
    assert_eq!(worker.asked(), 1);
    mac.stop().await;
    shelf.stop().await;
    setup.stop().await;
}

#[tokio::test]
async fn a_mac_without_room_puts_the_booking_back_in_line_and_another_mac_makes_the_device() {
    let (setup, page, token) = hub("borrow-room").await;
    let full = Worker::full(pro(), Failure::LowDisk);
    let first = open(&setup, &page, &token, &full).await;

    // One that does not wait has asked every Mac, and hears why there is none.
    let impatient = booking();
    let mut asked = a_pro();
    asked["untilMyTurn"] = false.into();
    asked["waitSeconds"] = 0.into();
    ok(setup.ask(&impatient, asked).await);
    let receipt = ended(&setup, &impatient, "unavailable").await;
    assert_eq!(receipt["code"], "create_failed", "{receipt}");
    assert_eq!(receipt["creation"]["reason"], "low_disk", "{receipt}");

    let id = booking();
    ok(setup.ask(&id, a_pro()).await);
    let receipt = setup
        .seen(&id, "waits for room", |receipt| {
            receipt["code"] == "insufficient_disk"
        })
        .await;
    assert_eq!(receipt["status"], "pending", "{receipt}");
    assert_eq!(receipt["queuePosition"], 1, "{receipt}");
    assert_eq!(receipt["creation"], Value::Null, "{receipt}");

    // Two full Macs do not pass it back and forth. Each is asked once per pause.
    let also_full = Worker::full(pro(), Failure::LowMemory);
    // Keep asking for the receipt while the next Mac joins. A borrower that stops
    // asking for fifteen seconds is passed over, even with an open slot.
    let join = async {
        let token = host_token(&setup, "Second").await;
        connect(&setup.fleet, &token, &page, also_full.clone(), Some(PHONES)).await
    };
    let asked = setup.seen(&id, "the second was asked", |_| {
        !also_full.declined.lock().unwrap().is_empty()
    });
    let (second, _) = tokio::join!(join, asked);
    for _ in 0..3 {
        line(&setup, &id, 1).await;
        sleep(Duration::from_secs(1)).await;
    }
    // Joining a Mac and reading the queue can outlast the first ten-second pause.
    // Measure every pair of refusals, including any while the third Mac joins.
    let check_pauses = |worker: &Worker| {
        let times = worker.declined.lock().unwrap();
        assert!(!times.is_empty());
        let mut pause = Duration::from_secs(10);
        for pair in times.windows(2) {
            assert!(pair[1] - pair[0] >= pause, "{times:?}");
            pause = (pause * 2).min(Duration::from_secs(300));
        }
        *times.last().unwrap() + pause
    };

    // One with room makes it, and the others never began anything.
    let third = Arc::new(Worker::new(pro()));
    let token = host_token(&setup, "Third").await;
    let mac = connect(&setup.fleet, &token, &page, third.clone(), Some(PHONES)).await;
    let receipt = setup.reserved(&id).await;
    assert_eq!(receipt["creation"]["stage"], "ready", "{receipt}");
    assert_eq!((full.asked(), also_full.asked(), third.asked()), (0, 0, 1));
    let retry = check_pauses(&full);
    check_pauses(&also_full);

    // A Mac that has room again is asked again, after its pause.
    *full.no_room.lock().unwrap() = None;
    tokio::time::sleep_until(retry).await;
    let id = booking();
    ok(setup.ask(&id, a_pro()).await);
    setup.reserved(&id).await;
    assert_eq!((full.asked(), also_full.asked()), (1, 0));
    for mac in [first, second, mac] {
        mac.stop().await;
    }
    setup.stop().await;
}

fn a_pixel() -> Value {
    let mut asked = wanted("Pixel 9", "newest");
    asked["match"]["platform"] = "android".into();
    asked
}

/// Slots for either kind of device on one Mac, which are replaced once they were used.
struct Mixed {
    setup: Setup,
    page: PageServer,
    pool: Arc<Pool>,
    slots: Vec<(Arc<Worker>, tether_hub_link::Connector)>,
}

impl Mixed {
    /// `phones_only` of its two places are kept from emulators.
    async fn new(name: &str, phones_only: usize) -> Self {
        let (setup, page, _) = hub(name).await;
        // One account asks for more devices here than may usually wait.
        setup.set(&[("queue-per-account", "8")]).await;
        Self {
            setup,
            page,
            pool: Pool::new(phones_only, 2),
            slots: Vec::new(),
        }
    }

    /// Connects the next slot.
    async fn slot(&mut self) {
        let worker = Worker::either(vec![pro().remove(0), pixel()], &self.pool);
        let name = format!("Slot {}", self.slots.len());
        let token = host_token(&self.setup, &name).await;
        let link = connect(
            &self.setup.fleet,
            &token,
            &self.page,
            worker.clone(),
            Some(ANYTHING),
        );
        let link = link.await;
        self.slots.push((worker, link));
    }

    async fn asks(&self, wanted: Value) -> String {
        let id = booking();
        ok(self.setup.ask(&id, wanted).await);
        id
    }

    /// Which device was made for a booking.
    async fn made(&self, id: &str) -> String {
        let receipt = self.setup.reserved(id).await;
        let model = &receipt["creation"]["device"]["model"];
        model.as_str().unwrap().to_owned()
    }

    /// Gives back what `id` has, which the slot with this number made.
    async fn gives_back(&self, id: &str, slot: usize) {
        self.setup.cancel(id).await;
        self.slots[slot].0.takes_it_away().await;
    }

    async fn waits(&self, id: &str) {
        let path = format!("/api/v1/bookings/{id}");
        let receipt = ok(self.setup.call("GET", &path, Value::Null).await);
        assert_eq!(receipt["status"], "pending", "{receipt}");
    }

    async fn stop(self) {
        for (_, link) in self.slots {
            link.stop().await;
        }
        self.setup.stop().await;
    }
}

#[tokio::test]
async fn a_mixed_slot_keeps_the_matching_platform_open_for_an_account() {
    let mut mac = Mixed::new("borrow-platform-limits", 0).await;
    mac.setup
        .set(&[
            ("ios-devices-per-account", "1"),
            ("android-devices-per-account", "1"),
            ("devices-per-account", "1"),
        ])
        .await;
    mac.slot().await;
    let phone = mac.asks(a_pro()).await;
    assert_eq!(mac.made(&phone).await, "Test iphone-17-pro");
    mac.slot().await;

    // The overall limit applies even when there is room for the other platform.
    let android = mac.asks(a_pixel()).await;
    mac.setup
        .seen(&android, "the account limit", |r| {
            r["code"] == "account_full"
        })
        .await;
    assert_eq!(mac.slots[1].0.asked(), 0);
    mac.setup.cancel(&android).await;
    mac.setup.set(&[("devices-per-account", "2")]).await;

    // The first waiter needs iOS. The same slot can make a Pixel for the next request,
    // which explicitly accepts either kind, without making the first waiter change kind.
    let waiting = mac.asks(a_pro()).await;
    mac.setup
        .seen(&waiting, "the iOS limit", |r| r["code"] == "account_full")
        .await;
    let either = mac
        .asks(json!({"match":{"create":true}, "waitSeconds":60}))
        .await;
    assert_eq!(mac.made(&either).await, "Pixel 9");
    mac.waits(&waiting).await;
    assert_eq!(mac.slots[1].0.asked(), 1);
    mac.gives_back(&phone, 0).await;
    mac.slot().await;
    assert_eq!(mac.made(&waiting).await, "Test iphone-17-pro");
    assert_eq!(mac.slots[2].0.asked(), 1);
    mac.gives_back(&either, 1).await;
    mac.gives_back(&waiting, 2).await;
    mac.stop().await;
}

#[tokio::test]
async fn six_iphones_do_not_keep_an_emulator_from_its_place_nor_wait_for_it() {
    let mut mac = Mixed::new("borrow-mixed-phones", 1).await;
    mac.slot().await;
    mac.slot().await;
    let mut phones = Vec::new();
    for _ in 0..2 {
        let id = mac.asks(a_pro()).await;
        assert_eq!(mac.made(&id).await, "Test iphone-17-pro");
        phones.push(id);
    }
    let pixel = mac.asks(a_pixel()).await;
    for _ in 0..4 {
        phones.push(mac.asks(a_pro()).await);
    }

    // The place that no emulator may have goes to the next iPhone, though the emulator was first.
    mac.gives_back(&phones[0], 0).await;
    mac.slot().await;
    assert_eq!(mac.made(&phones[2]).await, "Test iphone-17-pro");
    mac.waits(&pixel).await;
    // The other place goes to the emulator, which was before the fourth iPhone.
    mac.gives_back(&phones[1], 1).await;
    mac.slot().await;
    assert_eq!(mac.made(&pixel).await, "Pixel 9");
    for id in &phones[3..] {
        mac.waits(id).await;
    }
    mac.stop().await;
}

#[tokio::test]
async fn six_emulators_do_not_keep_an_iphone_from_the_place_that_is_left() {
    let mut mac = Mixed::new("borrow-mixed-emulators", 1).await;
    mac.slot().await;
    mac.slot().await;
    let mut pixels = Vec::new();
    for _ in 0..6 {
        pixels.push(mac.asks(a_pixel()).await);
    }
    assert_eq!(mac.made(&pixels[0]).await, "Pixel 9");
    let phone = mac.asks(a_pro()).await;
    assert_eq!(mac.made(&phone).await, "Test iphone-17-pro");
    for id in &pixels[1..] {
        mac.waits(id).await;
    }
    let used: usize = mac.slots.iter().map(|(worker, _)| worker.asked()).sum();
    assert_eq!(used, 2);
    mac.stop().await;
}

#[tokio::test]
async fn the_new_slot_goes_to_the_next_in_line_whoever_sees_it_first() {
    let mut mac = Mixed::new("borrow-new-slot", 0).await;
    mac.slot().await;
    let mut line = Vec::new();
    for _ in 0..5 {
        line.push(mac.asks(a_pixel()).await);
    }
    assert_eq!(mac.made(&line[0]).await, "Pixel 9");
    // Each looks at the fleet once a second, at a moment of its own.
    for (slot, pair) in line.windows(2).enumerate() {
        mac.gives_back(&pair[0], slot).await;
        mac.slot().await;
        assert_eq!(mac.made(&pair[1]).await, "Pixel 9");
    }
    mac.stop().await;
}

#[tokio::test]
async fn a_restarted_hub_keeps_the_order_for_those_who_come_back() {
    let (mut setup, page, token) = hub("borrow-restart").await;
    let busy = Worker::held(pro());
    let mac = open(&setup, &page, &token, &busy).await;
    let (tokens, mut macs) = (
        [
            host_token(&setup, "Second").await,
            host_token(&setup, "Third").await,
            host_token(&setup, "Fourth").await,
        ],
        Vec::new(),
    );
    let before: Vec<String> = (0..3).map(|_| booking()).collect();
    ok(setup.ask(&before[0], a_pro()).await);
    at(&setup, &before[0], "creating").await;
    for (index, place) in [(1, 1), (2, 2)] {
        ok(setup.ask(&before[index], a_pro()).await);
        line(&setup, &before[index], place).await;
    }
    mac.stop().await;
    setup.fleet.restart().await;
    ended(&setup, &before[1], "interrupted").await;

    // The second comes back first. No Mac is there yet, and that is no reason to refuse it.
    let follows = |earlier: &str| {
        let mut asked = a_pro();
        asked["follows"] = earlier.into();
        asked
    };
    let (first, second, new) = (booking(), booking(), booking());
    let receipt = ok(setup.ask(&second, follows(&before[2])).await);
    assert_eq!(receipt["status"], "pending", "{receipt}");
    let workers = [(); 3].map(|()| Arc::new(Worker::new(pro())));
    macs.push(open(&setup, &page, &tokens[0], &workers[0]).await);
    ok(setup.ask(&new, a_pro()).await);
    sleep(Duration::from_secs(2)).await;
    // Somebody who was before both may still come back.
    assert_eq!(workers[0].asked(), 0);
    ok(setup.ask(&first, follows(&before[1])).await);
    setup.reserved(&first).await;
    for (index, next) in [(1, &second), (2, &new)] {
        let mac = connect(
            &setup.fleet,
            &tokens[index],
            &page,
            workers[index].clone(),
            Some(PHONES),
        );
        macs.push(mac.await);
        setup.reserved(next).await;
    }
    for mac in macs {
        mac.stop().await;
    }
    setup.stop().await;
}

/// Takes a minute, which is what it is about.
#[tokio::test]
async fn a_client_that_is_gone_is_passed_over_and_leaves_the_line_with_nothing_made() {
    let (setup, page, token) = hub("borrow-gone").await;
    let busy = Worker::held(pro());
    let mac = open(&setup, &page, &token, &busy).await;
    let served = booking();
    ok(setup.ask(&served, a_pro()).await);
    at(&setup, &served, "creating").await;
    busy.goes_on();
    setup.reserved(&served).await;

    // Nobody asks about the first any more.
    let (gone, stays) = (booking(), booking());
    ok(setup.ask(&gone, a_pro()).await);
    let since = Instant::now();
    ok(setup.ask(&stays, a_pro()).await);
    while since.elapsed() < Duration::from_secs(17) {
        line(&setup, &stays, 2).await;
        sleep(Duration::from_secs(1)).await;
    }
    let workers = [(); 2].map(|()| Arc::new(Worker::new(pro())));
    let second = host_token(&setup, "Second").await;
    let second = connect(
        &setup.fleet,
        &second,
        &page,
        workers[0].clone(),
        Some(PHONES),
    )
    .await;
    setup.reserved(&stays).await;
    let third = host_token(&setup, "Third").await;
    let third = open(&setup, &page, &third, &workers[1]).await;

    // The list says who still waits, and is no sign of the client.
    let waits = async || {
        let list = ok(setup
            .call("GET", "/api/v1/bookings/active", Value::Null)
            .await);
        list.to_string().contains(&gone)
    };
    assert!(waits().await);
    while waits().await {
        assert!(since.elapsed() < Duration::from_secs(90));
        sleep(Duration::from_secs(1)).await;
    }
    assert!(since.elapsed() >= Duration::from_secs(60));
    let receipt = ended(&setup, &gone, "expired").await;
    assert_eq!(receipt["code"], "client_gone", "{receipt}");
    assert_eq!(receipt["creation"], Value::Null, "{receipt}");
    assert_eq!((workers[0].asked(), workers[1].asked()), (1, 0));
    for mac in [mac, second, third] {
        mac.stop().await;
    }
    setup.stop().await;
}
