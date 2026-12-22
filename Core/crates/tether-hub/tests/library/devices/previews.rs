//! Stills of devices for the fleet page, over the routes a browser uses.
use super::*;
use tether_hub_link::preview::sample;

/// What a test Mac started with `--screen-previews` answers.
#[derive(Default)]
pub(super) struct Stills {
    asked: AtomicUsize,
    /// Set while the Mac keeps the hub waiting for a still.
    stall: AtomicBool,
    resume: tokio::sync::Notify,
}

impl Stills {
    pub(super) async fn take(&self) -> Option<Vec<u8>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.stall.load(Ordering::SeqCst) {
            self.resume.notified().await;
        }
        Some(sample(147, 320, 200))
    }
}

#[tokio::test]
async fn a_member_sees_a_free_device_and_nobody_a_held_one() {
    let mut fleet = Fleet::start("screen-previews").await;
    let admin = admin(&fleet).await;
    let viewer = colleague(&fleet, &admin, "viewer").await;
    let stills = Arc::new(Stills::default());
    let actions = Arc::new(TestMac {
        stills: Some(stills.clone()),
        ..Default::default()
    });
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(&fleet.add_mac("Desk"), &page, actions.clone(), true)
        .await;
    let old_page = PageServer::start("old").await;
    let old = fleet
        .connect_actions(
            &fleet.add_mac("Older"),
            &old_page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    let hosts = async || ok(fleet.get("/api/fleet", &viewer).await)["hosts"].clone();
    eventually("both Macs' devices", async || {
        let hosts = hosts().await;
        (0..2).all(|index| {
            hosts[index]["devices"]
                .as_array()
                .is_some_and(|d| d.len() == 3)
        })
    })
    .await;
    let listed = hosts().await;
    let offered = |host: &Value| -> Vec<bool> {
        let devices = host["devices"].as_array().unwrap();
        devices.iter().map(|d| d["preview"] == true).collect()
    };
    let (desk, older) = if listed[0]["name"] == "Desk" {
        (&listed[0], &listed[1])
    } else {
        (&listed[1], &listed[0])
    };
    // The real device is never offered, and the older Mac offers nothing.
    assert_eq!(offered(desk), [true, true, false]);
    assert_eq!(offered(older), [false, false, false]);
    let path = |host: &Value, device: &str| {
        format!(
            "/api/hosts/{}/devices/{device}/preview",
            host["id"].as_str().unwrap()
        )
    };
    let free = path(desk, desk["devices"][0]["id"].as_str().unwrap());

    assert_eq!(fleet.get(&free, "").await.status, StatusCode::UNAUTHORIZED);
    let answer = fleet.get(&free, &viewer).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.header("content-type").unwrap(), "image/jpeg");
    assert_eq!(answer.header("cache-control").unwrap(), "private, no-store");
    assert_eq!(answer.body, sample(147, 320, 200));
    let etag = answer.header("etag").unwrap().to_owned();
    let headers = [("cookie", admin.as_str()), ("if-none-match", etag.as_str())];
    let same = fleet.send("GET", &free, &headers, "").await;
    assert_eq!(same.status, StatusCode::NOT_MODIFIED);
    assert!(same.body.is_empty());
    assert_eq!(stills.asked.load(Ordering::SeqCst), 1);

    let refused = path(older, older["devices"][0]["id"].as_str().unwrap());
    assert_eq!(
        fleet.get(&refused, &admin).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        fleet.get(&path(desk, "none"), &admin).await.status,
        StatusCode::NOT_FOUND
    );

    // A person takes the other device while its still is under way: nobody gets it.
    stills.stall.store(true, Ordering::SeqCst);
    let taken = path(desk, "test-emulator");
    let view = Fleet::view(fleet.address);
    let (asked_path, asked_by) = (taken.clone(), viewer.clone());
    let waiting = tokio::spawn(async move { view.get(&asked_path, &asked_by).await });
    eventually("the Mac to be asked", async || {
        stills.asked.load(Ordering::SeqCst) == 2
    })
    .await;
    *actions.person.lock().unwrap() = Some("m_someone".into());
    eventually("the hub to know", async || {
        let hosts = hosts().await;
        hosts.as_array().unwrap().iter().any(|host| {
            host["name"] == "Desk"
                && host["devices"][1]["session"].is_object()
                && host["devices"][1]["preview"].is_null()
        })
    })
    .await;
    stills.stall.store(false, Ordering::SeqCst);
    stills.resume.notify_one();
    let answer = waiting.await.unwrap();
    assert_eq!(answer.status, StatusCode::CONFLICT);
    // The answer does not say that somebody has it.
    assert_eq!(
        answer.json(),
        json!({"code": "conflict", "error": "There is no preview of this device now.",
               "retryable": false})
    );
    assert_eq!(fleet.get(&taken, &admin).await.status, StatusCode::CONFLICT);
    assert_eq!(stills.asked.load(Ordering::SeqCst), 2);
    mac.stop().await;
    old.stop().await;
    fleet.stop().await;
}
