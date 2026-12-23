//! The hub's `launch-defaults.json` over the real routes: what the Mac is sent, what the caller
//! and the names route are told, and a file that changes while the hub runs.
use std::os::unix::fs::PermissionsExt;

use super::*;

/// The made-up value that must reach the Mac and nothing else.
const SERVER: &str = "https://staging.example.com/made-up";

#[tokio::test]
async fn a_launch_on_a_held_device_gets_the_hubs_defaults_and_no_answer_shows_a_value() {
    let mut fleet = Fleet::start("launch-defaults").await;
    let cookie = admin(&fleet).await;
    let control = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Control","host":false,"write":false,"devices":true}),
    )
    .await)["token"]
        .as_str()
        .unwrap()
        .to_owned();
    let bearer = format!("Bearer {control}");
    let headers = [("authorization", bearer.as_str())];
    let page = PageServer::start("mac").await;
    let actions = Arc::new(TestMac::default());
    let mac = fleet
        .connect_actions(&fleet.add_mac("Worker"), &page, actions.clone(), true)
        .await;
    let get = async |path: &str| ok(fleet.send("GET", path, &headers, "").await);
    let names = async || get("/api/v1/launch-defaults").await;
    assert_eq!(names().await, json!({"items": []}));

    // A file that appears while the hub runs applies.
    let file = fleet.state_dir.join("launch-defaults.json");
    let partial = fleet.state_dir.join("launch-defaults.json.new");
    std::fs::write(
        &partial,
        json!({"com.example.notes": {
            "arguments": {"mode": "demo"},
            "environment": {"APP_SERVER": SERVER},
        }})
        .to_string(),
    )
    .unwrap();
    std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::rename(&partial, &file).unwrap();
    let listed = json!({"items": [{
        "app": "com.example.notes",
        "arguments": ["mode"],
        "environment": ["APP_SERVER"],
    }]});
    eventually("the hub follows the file", async || names().await == listed).await;

    let row = async |platform: &str| {
        get(&format!("/api/v1/devices?platform={platform}")).await["items"][0].clone()
    };
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    for platform in ["ios", "android"] {
        eventually("inventory", async || row(platform).await["busy"] == false).await;
        let device = row(platform).await;
        let path = format!(
            "/api/v1/devices/{}?revision={}",
            device["sessionId"].as_str().unwrap(),
            device["revision"].as_str().unwrap()
        );
        let mut held = WsByteStream::new(dial.open(&path, &control).await.unwrap());
        assert!(matches!(
            agent::receive(&mut held, MAX_REPLY).await.unwrap(),
            Reply::Ready
        ));
        let launch = Request {
            tool: "launch_app".into(),
            arguments: json!({"bundle_id": "com.example.notes"})
                .as_object()
                .unwrap()
                .clone(),
        };
        agent::send(&mut held, &launch, MAX_REQUEST).await.unwrap();
        let reply: Reply = agent::receive(&mut held, MAX_REPLY).await.unwrap();
        let Reply::Done { text } = reply else {
            panic!("the launch was refused on {platform}");
        };
        assert!(!text.contains(SERVER), "{text}");
        let sent = actions.launches.lock().unwrap().pop().unwrap();
        if platform == "ios" {
            assert_eq!(
                text,
                "Launched com.example.notes.\nLaunch defaults from the hub: arguments mode; variables APP_SERVER."
            );
            assert_eq!(sent["environment"], json!({"APP_SERVER": SERVER}));
        } else {
            assert!(
                text.contains("com.example.notes started without APP_SERVER"),
                "{text}"
            );
            assert!(sent.get("environment").is_none(), "{sent}");
        }
        assert_eq!(sent["arguments"], json!({"mode": "demo"}));
        assert_eq!(sent["terminate_running"], true);
        drop(held);
        eventually("the hold ends", async || {
            !actions.held.load(Ordering::SeqCst)
        })
        .await;
    }
    mac.stop().await;
    fleet.stop().await;
}
