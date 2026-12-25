//! Bookings by description on a hub where more devices fit than one booking stands in line for.
use super::admission::{Setup, booking, path};
use super::choices::code;
use super::*;
use tether_hub_link::protocol::SessionSummary;

/// For how many devices one booking stands in line at most.
const PLACES: usize = 256;
const MACS: usize = 4;

/// The simulators of each Mac, which a test changes while the hub runs.
struct Racks(Vec<Arc<std::sync::Mutex<Vec<DeviceSummary>>>>);

/// One booted simulator with the tag `ci`. Its name tells it from the others of its Mac.
fn phone(number: usize) -> DeviceSummary {
    let mut row = StandIn::new(&format!("Phone {number}")).devices[0].clone();
    row.id = format!("00000000-0000-0000-0000-{number:012X}");
    row.tags = vec!["ci".into()];
    row
}

/// The same while a person has it.
fn taken(number: usize) -> DeviceSummary {
    let mut row = phone(number);
    row.session = Some(SessionSummary {
        installation: None,
        installation_event: None,
        id: Some(format!("session-{number}")),
        state: "held".into(),
        holder: "member".into(),
        member: None,
        since: 1_000,
        until: None,
    });
    row
}

impl Racks {
    async fn new(name: &str, macs: usize) -> (Self, Setup) {
        // A Mac with an empty rack would show its usual devices.
        let racks: Vec<_> = (0..macs)
            .map(|_| Arc::new(std::sync::Mutex::new(vec![phone(0)])))
            .collect();
        let actions = racks.iter().map(|rack| TestMac {
            rack: Some(rack.clone()),
            ..Default::default()
        });
        let setup = Setup::new(name, actions.collect()).await;
        (Self(racks), setup)
    }

    /// Shares `count` devices out among the Macs.
    fn fill(&self, count: usize, row: impl Fn(usize) -> DeviceSummary) {
        for (mac, rack) in self.0.iter().enumerate() {
            *rack.lock().unwrap() = (mac..count).step_by(self.0.len()).map(&row).collect();
        }
    }

    /// Changes one device of a Mac, or takes it away when `change` says so.
    fn change(&self, device: &Value, change: impl Fn(&mut DeviceSummary) -> bool) {
        let host = device["host"].as_str().unwrap();
        let mac: usize = host.strip_prefix("Studio ").unwrap().parse().unwrap();
        self.0[mac].lock().unwrap().retain_mut(|row| {
            // The others stay as they are.
            row.name != device["name"].as_str().unwrap() || change(row)
        });
    }
}

async fn listed(setup: &Setup) -> Vec<Value> {
    let route = "/api/v1/devices?platform=ios";
    let list = ok(setup.call("GET", route, Value::Null).await);
    list["items"].as_array().unwrap().clone()
}

/// Waits until the hub lists `free` devices that can be had and `busy` ones that cannot.
async fn shows(setup: &Setup, free: usize, busy: usize) {
    eventually("the hub lists every device", async || {
        let rows = listed(setup).await;
        let idle = rows.iter().filter(|row| row["busy"] == false).count();
        (idle, rows.len() - idle) == (free, busy)
    })
    .await;
}

fn any(wait: u64) -> Value {
    json!({"match": {"platform": "ios"}, "waitSeconds": wait})
}

#[tokio::test]
async fn a_free_device_is_had_however_many_fit() {
    let (racks, setup) = Racks::new("many-free", MACS).await;
    for count in [3 + MACS, PLACES - 1, PLACES, PLACES + 1, 1000] {
        println!("{count} devices fit");
        racks.fill(count, phone);
        shows(&setup, count, 0).await;
        // One that waits, and one that takes what is free at once.
        for wait in [60, 0] {
            let id = booking();
            ok(setup.ask(&id, any(wait)).await);
            let got = setup
                .seen(&id, &format!("reserved among {count}"), |receipt| {
                    receipt["status"] != "pending"
                })
                .await;
            assert_eq!(got["status"], "reserved", "among {count}: {got}");
            setup.cancel(&id).await;
            shows(&setup, count, 0).await;
        }
    }
    setup.stop().await;
}

#[tokio::test]
async fn the_one_free_device_goes_to_one_booking_and_then_to_the_next() {
    let (racks, setup) = Racks::new("many-taken", MACS).await;
    let count = PLACES + 50;
    racks.fill(count, taken);
    shows(&setup, 0, count).await;
    let ids = [booking(), booking()];
    for (ahead, id) in ids.iter().enumerate() {
        ok(setup.ask(id, any(120)).await);
        let waits = setup
            .seen(id, "in line", |receipt| {
                receipt["queuePosition"].is_number()
            })
            .await;
        assert_eq!(waits["status"], "pending");
        assert_eq!(waits["queuePosition"], ahead + 1, "{waits}");
    }
    // One that does not wait hears that all of them are taken.
    let id = booking();
    ok(setup.ask(&id, any(0)).await);
    let ended = setup
        .seen(&id, "over", |receipt| receipt["status"] != "pending")
        .await;
    assert_eq!(ended["status"], "busy", "{ended}");

    // Each stands in line for as many as it may, and for the last in the list not yet.
    let mut rows = listed(&setup).await;
    let lines = rows.iter().filter(|row| row["queue"]["waiting"] == 2);
    assert_eq!(lines.count(), PLACES);
    let last = rows.pop().unwrap();
    assert!(last["queue"].is_null(), "{last}");
    racks.change(&last, |row| {
        row.session = None;
        true
    });
    let mut first = 0;
    eventually("one of them has the device", async || {
        for (index, id) in ids.iter().enumerate() {
            let receipt = ok(setup.call("GET", &path(id), Value::Null).await);
            if receipt["status"] == "reserved" {
                assert_eq!(receipt["sessionId"], last["sessionId"]);
                first = index;
                return true;
            }
        }
        false
    })
    .await;
    // Longer than it takes to look again.
    sleep(Duration::from_millis(1500)).await;
    let other = ok(setup.call("GET", &path(&ids[1 - first]), Value::Null).await);
    assert_eq!(other["status"], "pending", "{other}");
    assert!(other["queuePosition"].is_number(), "{other}");
    setup.cancel(&ids[first]).await;
    let got = setup.reserved(&ids[1 - first]).await;
    assert_eq!(got["sessionId"], last["sessionId"]);
    setup.stop().await;
}

/// The operator's program holds the moment open between the grant and the last look at the device.
#[tokio::test]
async fn a_device_that_goes_after_it_was_granted_is_left_for_another() {
    let (racks, mut setup) = Racks::new("many-leaving", MACS).await;
    std::fs::write(
        setup.file("rule"),
        r#"
read -r line
printf '%s\n' "$line" >> "$1/inputs"
case "$line" in
*'"device":null'*) ;;
*) while [ ! -e "$1/go" ]; do sleep 0.1; done ;;
esac
echo '{}'
"#,
    )
    .unwrap();
    setup.with_program().await;
    let count = PLACES + 50;
    let wants = json!({"match": {"platform": "ios", "require": "tag=ci"}, "waitSeconds": 120});
    for what in ["is gone", "does not fit", "lost its Mac"] {
        racks.fill(count, phone);
        shows(&setup, count, 0).await;
        let _ = std::fs::remove_file(setup.file("go"));
        let asked = setup.inputs().len();
        let id = booking();
        ok(setup.ask(&id, wants.clone()).await);
        let mut session = Value::Null;
        eventually("the program is asked about a device", async || {
            session = (setup.inputs()[asked..].iter())
                .map(|input| input["device"].clone())
                .find(Value::is_string)
                .unwrap_or_default();
            session.is_string()
        })
        .await;
        let rows = listed(&setup).await;
        let device = rows.iter().find(|row| row["sessionId"] == session).unwrap();
        match what {
            "is gone" => racks.change(device, |_| false),
            "does not fit" => racks.change(device, |row| {
                row.tags.clear();
                true
            }),
            _ => {
                let host = device["host"].as_str().unwrap();
                let mac = host.strip_prefix("Studio ").unwrap().parse().unwrap();
                setup.unplug(mac).await;
            }
        }
        eventually(what, async || {
            let rows = listed(&setup).await;
            let fits = |row: &&Value| row["tags"] == json!(["ci"]);
            rows.iter()
                .filter(fits)
                .all(|row| row["sessionId"] != session)
        })
        .await;
        std::fs::write(setup.file("go"), "").unwrap();
        let got = setup.reserved(&id).await;
        assert_ne!(got["sessionId"], session, "the device {what}: {got}");
        setup.cancel(&id).await;
    }
    setup.stop().await;
}

#[tokio::test]
async fn a_booking_among_many_that_do_not_fit_hears_why() {
    let (racks, setup) = Racks::new("many-unfit", MACS).await;
    let count = PLACES + 50;
    racks.fill(count, phone);
    shows(&setup, count, 0).await;
    let unfit = json!({"match": {"platform": "ios", "require": "tag=other"}, "waitSeconds": 60});
    let answer = setup.ask(&booking(), unfit).await;
    assert_eq!(code(&answer), (409, json!("requirements")));
    setup.stop().await;
}
