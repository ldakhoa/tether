//! The gateway in front of a real hub, with a stand-in for the Mac.

mod support;

use std::time::Duration;

use serde_json::{Value, json};
use support::{Fleet, body, png, send};
use tether_gateway::{Gateway, Hub, StartError};
use tokio::io::AsyncWriteExt;

const IDLE: Duration = Duration::from_secs(60);

#[tokio::test(flavor = "multi_thread")]
async fn a_device_token_lists_devices_and_reads_the_screen_of_one() {
    let fleet = Fleet::start(IDLE).await;

    let reply = fleet.run(&fleet.token, "devices", json!({}), "a").await;
    let devices = reply["result"]["data"]["devices"].as_array().unwrap();
    let mut names: Vec<_> = devices
        .iter()
        .map(|device| (device["name"].as_str().unwrap(), &device["booted"]))
        .collect();
    names.sort_by_key(|(name, _)| *name);
    assert_eq!(
        names,
        [
            ("Test Pixel", &json!(true)),
            ("Test iPad", &json!(false)),
            ("Test iPhone", &json!(true)),
        ]
    );

    let android = json!({"platform": "android"});
    let reply = fleet.run(&fleet.token, "snapshot", android, "a").await;
    let data = &reply["result"]["data"];
    assert_eq!(data["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(data["nodes"][2]["ref"], "e3");
    assert_eq!(data["nodes"][2]["rect"]["y"], 200);

    // The same session goes on with the same device, and does not move to another.
    let reply = fleet.run(&fleet.token, "screenshot", json!({}), "a").await;
    let file = &reply["result"]["data"]["artifacts"][0]["artifactId"];
    let path = format!("/artifacts/{}", file.as_str().unwrap());
    assert_eq!(
        fleet.asked.all(),
        ["pixel query_ui_tree", "pixel screenshot"]
    );
    let other = json!({"platform": "ios"});
    let reply = fleet.run(&fleet.token, "snapshot", other, "a").await;
    assert_eq!(reply["error"]["data"]["code"], "INVALID_ARGS");

    // Only its owner gets a screenshot, and only once.
    let stranger = fleet.request("GET", &path, &fleet.second, "").await;
    assert_eq!(stranger.status, 404);
    let anonymous = send(fleet.gateway.address(), "GET", &path, &[], "").await;
    assert_eq!(anonymous.status, 404);
    let own = fleet.request("GET", &path, &fleet.token, "").await;
    assert_eq!((own.status, own.body), (200, png()));
    assert!(own.head.contains("cache-control: no-store"));
    let again = fleet.request("GET", &path, &fleet.token, "").await;
    assert_eq!(again.status, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_token_that_may_use_devices_gets_an_answer() {
    let fleet = Fleet::start(IDLE).await;
    for token in ["made-up", fleet.reports.as_str()] {
        for command in ["devices", "snapshot", "screenshot", "open"] {
            let answer = fleet.post(token, command, json!({}), "a").await;
            assert_eq!(answer.status, 401, "{command}");
            assert_eq!(answer.json()["error"]["data"]["code"], "UNAUTHORIZED");
            assert!(!String::from_utf8_lossy(&answer.body).contains(token));
        }
    }
    let address = fleet.gateway.address();
    let answer = send(address, "POST", "/rpc", &[], "{}").await;
    assert_eq!(answer.status, 401);
    assert_eq!(fleet.asked.all(), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_gateway_does_not_know_never_reaches_the_mac() {
    let fleet = Fleet::start(IDLE).await;
    let commands = [
        "longpress",
        "type",
        "swipe",
        "scroll",
        "boot",
        "reinstall",
        "push",
        "clipboard",
        "record",
        "batch",
        "replay",
        "test",
        "anything",
    ];
    for command in commands {
        let reply = fleet.run(&fleet.token, command, json!({}), "a").await;
        assert_eq!(
            reply["error"]["data"]["code"], "UNSUPPORTED_OPERATION",
            "{command}"
        );
        assert_eq!(reply["error"]["data"]["details"]["dispatched"], "no");
    }
    // An option that would be ignored is refused too, instead of answering something else.
    let scoped = json!({"snapshotScope": "Reserve"});
    let reply = fleet.run(&fleet.token, "snapshot", scoped, "a").await;
    assert_eq!(reply["error"]["data"]["code"], "UNSUPPORTED_OPERATION");
    let stopped = json!({"device": "Test iPad"});
    let reply = fleet.run(&fleet.token, "snapshot", stopped, "a").await;
    assert_eq!(reply["error"]["data"]["code"], "DEVICE_IN_USE");
    let missing = json!({"device": "Test Watch"});
    let reply = fleet.run(&fleet.token, "snapshot", missing, "a").await;
    assert_eq!(reply["error"]["data"]["code"], "DEVICE_NOT_FOUND");
    let large = " ".repeat(300 * 1024);
    let answer = fleet.request("POST", "/rpc", &fleet.token, &large).await;
    assert_eq!(answer.status, 413);
    assert_eq!(fleet.asked.all(), [""; 0]);
}

fn code(reply: &Value) -> &str {
    reply["error"]["data"]["code"].as_str().unwrap_or("none")
}

#[tokio::test(flavor = "multi_thread")]
async fn install_only_sends_a_library_build_to_the_simulator_this_caller_holds() {
    let fleet = Fleet::start(IDLE).await;
    let token = &fleet.token;
    let id = fleet.add_build().await.to_string();
    let install = ["install", id.as_str()];
    let ios = json!({"device": "Test iPhone"});

    // Reading a screen takes a device only for the duration of the read.
    let photo = fleet.act(token, &["snapshot"], ios.clone()).await;
    assert_eq!(photo["result"]["ok"], true);
    let read = fleet.asked.with_holds();
    assert_eq!(fleet.asked.all(), ["iphone query_ui_tree"]);
    let early = fleet.act(token, &install, ios.clone()).await;
    assert_eq!(code(&early), "SESSION_NOT_FOUND");
    assert_eq!(fleet.asked.with_holds(), read);
    let opened = fleet.act(token, &["open"], ios.clone()).await;
    assert_eq!(opened["result"]["data"]["device"], "Test iPhone");
    let other = fleet.act(&fleet.second, &install, ios.clone()).await;
    assert_eq!(code(&other), "SESSION_NOT_FOUND");
    let other_session = body(token, "install", &[&id], ios.clone(), "another");
    let missed = fleet
        .request("POST", "/rpc", token, &other_session.to_string())
        .await
        .json();
    assert_eq!(code(&missed), "SESSION_NOT_FOUND");
    let wrong = fleet
        .act(token, &install, json!({"device": "Test iPad"}))
        .await;
    assert_eq!(code(&wrong), "INVALID_ARGS");

    let absent = fleet.act(token, &["install", "999"], json!({})).await;
    assert_eq!(code(&absent), "COMMAND_FAILED");
    assert_eq!(absent["error"]["data"]["details"]["dispatched"], "no");
    assert_eq!(&fleet.asked.with_holds()[read.len()..], ["iphone take"]);
    let installed = fleet
        .act(
            token,
            &install,
            json!({"device": "Test iPhone", "session": "default"}),
        )
        .await;
    assert_eq!(installed["result"]["ok"], true);
    assert_eq!(
        installed["result"]["data"]["buildId"],
        id.parse::<i64>().unwrap()
    );
    assert_eq!(installed["result"]["data"]["device"], "Test iPhone");
    fleet.act(token, &["close"], json!({})).await;
    assert_eq!(
        &fleet.asked.with_holds()[read.len()..],
        ["iphone take", "iphone install_app", "iphone free"]
    );
    let late = fleet.act(token, &install, json!({})).await;
    assert_eq!(code(&late), "SESSION_NOT_FOUND");
    assert_eq!(
        fleet.asked.all(),
        ["iphone query_ui_tree", "iphone install_app"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn install_refuses_other_sources_options_and_emulators_before_dispatch() {
    let fleet = Fleet::start(IDLE).await;
    let token = &fleet.token;
    let ios = json!({"device": "Test iPhone"});
    fleet.act(token, &["open"], ios).await;
    for words in [
        &["install"][..],
        &["install", "123", "456"],
        &["install", "0"],
        &["install", "-4"],
        &["install", "1.5"],
        &["install", "9223372036854775808"],
        &["install", "/tmp/Notes.app.zip"],
        &["install", "https://example.com/Notes.app.zip"],
    ] {
        let bad = fleet.act(token, words, json!({})).await;
        assert_eq!(code(&bad), "INVALID_ARGS");
        assert_eq!(bad["error"]["data"]["details"]["dispatched"], "no");
    }
    let install = ["install", "1"];
    for (key, value) in [
        ("session", json!(1)),
        ("flags", json!(["--device", "Test iPad"])),
        ("flags", json!({"session": "another"})),
        ("positionals", json!([{"path": "Notes.app.zip"}])),
        ("positionals", json!([true])),
        ("positionals", json!([1.25])),
    ] {
        let mut message = body(token, "install", &["1"], json!({}), "default");
        message["params"][key] = value;
        let refused = fleet
            .request("POST", "/rpc", token, &message.to_string())
            .await
            .json();
        assert_eq!(code(&refused), "INVALID_ARGS");
        assert_eq!(refused["error"]["data"]["details"]["dispatched"], "no");
    }
    let flag = fleet.act(token, &install, json!({"reinstall": true})).await;
    assert_eq!(code(&flag), "UNSUPPORTED_OPERATION");
    let bad_target = fleet.act(token, &install, json!({"udid": 23})).await;
    assert_eq!(code(&bad_target), "INVALID_ARGS");
    assert_eq!(fleet.asked.with_holds(), ["iphone take"]);
    fleet.act(token, &["close"], json!({})).await;

    let android = json!({"platform": "android"});
    let opened = fleet.act(token, &["open"], android).await;
    assert_eq!(opened["result"]["data"]["kind"], "emulator");
    let refused = fleet.act(token, &install, json!({})).await;
    assert_eq!(code(&refused), "UNSUPPORTED_OPERATION");
    assert_eq!(refused["error"]["data"]["details"]["dispatched"], "no");
    assert!(fleet.asked.all().is_empty());
    fleet.act(token, &["close"], json!({})).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declined_install_is_not_retried_and_the_session_keeps_its_device() {
    let fleet = Fleet::start(IDLE).await;
    let token = &fleet.token;
    let build = fleet.add_build().await;
    let ipad = json!({"device": "Test iPad"});
    fleet.act(token, &["open"], ipad).await;
    let mut message = body(token, "install", &[], json!({}), "default");
    message["params"]["positionals"] = json!([build]);
    let reply = fleet
        .request("POST", "/rpc", token, &message.to_string())
        .await
        .json();
    assert_eq!(code(&reply), "COMMAND_FAILED");
    assert_eq!(
        reply["error"]["data"]["message"],
        tether_hub_link::agent::INSTALL_DECLINED
    );
    assert_eq!(reply["error"]["data"]["details"]["dispatched"], "unknown");
    let snapshot = fleet.act(token, &["snapshot"], json!({})).await;
    assert_eq!(snapshot["result"]["ok"], true);
    fleet.act(token, &["close"], json!({})).await;
    assert_eq!(
        fleet.asked.with_holds(),
        [
            "ipad take",
            "ipad boot_device",
            "ipad install_app",
            "ipad query_ui_tree",
            "ipad free",
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_holds_one_device_from_open_to_close() {
    let fleet = Fleet::start(IDLE).await;
    let token = &fleet.token;
    // Nothing can be touched before a device is held.
    let early = fleet.act(token, &["press", "@e3"], json!({})).await;
    assert_eq!(code(&early), "SESSION_NOT_FOUND");
    let ios = json!({"platform": "ios"});
    let missing = fleet
        .act(token, &["open", "com.example.other"], ios.clone())
        .await;
    assert_eq!(code(&missing), "COMMAND_FAILED");
    let name = fleet.act(token, &["open", "Lakeside"], json!({})).await;
    assert_eq!(code(&name), "INVALID_ARGS");

    let opened = fleet
        .act(token, &["open", "com.example.lakeside"], ios)
        .await;
    let data = &opened["result"]["data"];
    assert_eq!(data["device"], "Test iPhone");
    assert_eq!(data["snapshot"]["nodes"].as_array().unwrap().len(), 2);

    let settled = json!({"settle": true});
    let pressed = fleet.act(token, &["press", "@e3"], settled.clone()).await;
    let settle = &pressed["result"]["data"]["settle"];
    assert_eq!(settle["settled"], true);
    assert_eq!(
        settle["diff"]["lines"][1]["text"],
        "@e3 [button] \"Reserved\""
    );
    let filled = fleet
        .act(token, &["fill", "id=\"name\"", "Kim Le"], settled)
        .await;
    let lines = &filled["result"]["data"]["settle"]["diff"]["lines"];
    assert_eq!(
        lines[1]["text"],
        "@e2 [textfield] \"Name\" [value:\"Kim Le\"]"
    );

    // Text for a button is refused before anything is touched.
    let before = fleet.asked.all().len();
    let button = fleet.act(token, &["fill", "@e3", "Kim"], json!({})).await;
    assert_eq!(code(&button), "INVALID_ARGS");
    assert_eq!(button["error"]["data"]["details"]["dispatched"], "no");
    assert_eq!(fleet.asked.all().len(), before);

    // The Mac may have done something before it refused.
    let stale = fleet.act(token, &["press", "@e99"], json!({})).await;
    assert_eq!(stale["error"]["data"]["details"]["dispatched"], "unknown");
    let absent = fleet
        .act(token, &["press", "label=\"Reserve\""], json!({}))
        .await;
    assert_eq!(code(&absent), "COMMAND_FAILED");
    assert_eq!(absent["error"]["data"]["details"]["dispatched"], "no");

    let shot = fleet.act(token, &["screenshot"], json!({})).await;
    assert_eq!(shot["result"]["ok"], true);
    fleet.act(token, &["close"], json!({})).await;
    let after = fleet.act(token, &["press", "@e3"], json!({})).await;
    assert_eq!(code(&after), "SESSION_NOT_FOUND");
    let holds: Vec<_> = (fleet.asked.with_holds().into_iter())
        .filter(|step| step.ends_with(" take") || step.ends_with(" free"))
        .collect();
    // The app that is not installed gave its device back too.
    assert_eq!(
        holds,
        ["iphone take", "iphone free", "iphone take", "iphone free"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_people_at_once_never_touch_the_same_device() {
    let fleet = Fleet::start(IDLE).await;
    // The same session name, `default`, and the same moment.
    let app = ["open", "com.example.lakeside"];
    let (one, two) = tokio::join!(
        fleet.act(&fleet.token, &app, json!({})),
        fleet.act(&fleet.second, &app, json!({})),
    );
    let device = |reply: &Value| reply["result"]["data"]["id"].as_str().unwrap().to_owned();
    assert_ne!(device(&one), device(&two));
    let own = one["result"]["data"]["device"].as_str().unwrap();

    // Neither can take or read the other's device.
    fleet.act(&fleet.second, &["close"], json!({})).await;
    for command in ["open", "snapshot", "screenshot"] {
        let named = json!({"device": own});
        let reply = fleet.act(&fleet.second, &[command], named).await;
        assert_eq!(code(&reply), "DEVICE_IN_USE", "{command}");
    }
    let press = ["press", "@e3"];
    let reply = fleet.act(&fleet.second, &press, json!({})).await;
    assert_eq!(code(&reply), "SESSION_NOT_FOUND");
    let reply = fleet.act(&fleet.token, &press, json!({})).await;
    assert_eq!(reply["result"]["ok"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_is_off_is_started_when_no_other_fits() {
    let fleet = Fleet::start(IDLE).await;
    let tablet = json!({"device": "Test iPad"});
    let reply = fleet
        .act(&fleet.token, &["open", "com.example.lakeside"], tablet)
        .await;
    assert_eq!(reply["result"]["ok"], true, "{reply}");
    assert_eq!(
        fleet.asked.all()[..2],
        ["ipad boot_device", "ipad launch_app"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn whoever_gave_a_device_back_waits_while_it_shuts_down() {
    let fleet = Fleet::start(IDLE).await;
    let open = ["open", "com.example.lakeside"];
    let tablet = json!({"device": "Test iPad"});
    fleet.act(&fleet.token, &open, tablet.clone()).await;
    fleet.act(&fleet.token, &["close"], json!({})).await;
    // Someone else hears at once that it is taken. Whoever had it gets it again.
    let other = fleet.act(&fleet.second, &open, tablet.clone()).await;
    assert_eq!(code(&other), "DEVICE_IN_USE");
    let again = fleet.act(&fleet.token, &open, tablet).await;
    assert_eq!(again["result"]["ok"], true, "{again}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_that_goes_away_gives_its_device_back() {
    let fleet = Fleet::start(Duration::from_secs(3)).await;
    let token = &fleet.token;
    let ios = json!({"platform": "ios"});
    fleet
        .act(token, &["open", "com.example.lakeside"], ios.clone())
        .await;

    // It hangs up in the middle of a tap. The tap ends properly and the hold goes on.
    let press = body(token, "press", &["@e3"], json!({}), "default").to_string();
    let mut stream = tokio::net::TcpStream::connect(fleet.gateway.address())
        .await
        .unwrap();
    let request = format!(
        "POST /rpc HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {token}\r\ncontent-length: {}\r\n\r\n{press}",
        press.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    // real-time: the tap is on its way. A late hang-up only makes the test easier to pass.
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(stream);
    let reply = fleet.act(token, &["snapshot"], json!({})).await;
    assert_eq!(reply["result"]["data"]["nodes"][2]["label"], "Reserved");

    // Then it says nothing more.
    let free = async {
        while fleet.asked.with_holds().last().unwrap() != "iphone free" {
            // real-time: the gateway gives the device back by the clock, and says so to nobody.
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    (tokio::time::timeout(Duration::from_secs(30), free).await).expect("the device is free");
    // If it comes back it is told, instead of going on with a device that may be someone else's.
    let late = fleet.act(token, &["press", "@e3"], json!({})).await;
    assert_eq!(code(&late), "SESSION_NOT_FOUND");
    let late = fleet.act(token, &["snapshot"], json!({})).await;
    assert_eq!(code(&late), "SESSION_NOT_FOUND");
    let other = fleet
        .act(&fleet.second, &["open", "com.example.lakeside"], ios)
        .await;
    assert_eq!(other["result"]["data"]["device"], "Test iPhone");
}

#[tokio::test]
async fn it_listens_only_where_a_token_cannot_be_read_on_the_way() {
    let hub = Hub::new("http://127.0.0.1:9").unwrap();
    let refused = Gateway::start("0.0.0.0:0".parse().unwrap(), hub, IDLE).await;
    assert!(matches!(refused, Err(StartError::NotLoopback)));
    assert!(Hub::new("http://fleet.example.com").is_err());
}

/// Keeps the hub and the gateway up, for trying a real client by hand:
/// `GATEWAY_TOKENS=<file> cargo test -p tether-gateway -- --ignored serve`. The file gets the
/// address and the tokens, which are worth nothing outside this test.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs until it is stopped"]
async fn serve() {
    let fleet = Fleet::start(IDLE).await;
    let facts = json!({
        "address": format!("http://{}", fleet.gateway.address()),
        "token": fleet.token, "second": fleet.second, "reports": fleet.reports,
    });
    std::fs::write(std::env::var("GATEWAY_TOKENS").unwrap(), facts.to_string()).unwrap();
    loop {
        // real-time: started by hand only.
        tokio::time::sleep(Duration::from_secs(2)).await;
        println!("{:?}", fleet.asked.with_holds());
    }
}
