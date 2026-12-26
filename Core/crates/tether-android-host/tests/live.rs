//! One real emulator, leased from the host and driven through Tether's own tools, as an agent
//! would: install, launch, tap by label, type, tree, screenshot, log, stop. Ignored by default;
//! run it inside `Scripts/with-emulator.sh --no-boot` with these variables:
//!
//! - `TETHER_LIVE_WORLD`: the worker folder (absolute); `ANDROID_AVD_HOME` is its `avd` folder.
//! - `TETHER_LIVE_APK`: the Lakeside APK (`Tools/LakesideDemo/build-android.sh`).
//! - `TETHER_LIVE_DEX`: the UI tree reader (`Scripts/build-android-agent.sh`), optional.
//! - `TETHER_EMULATOR_AVD`, `TETHER_EMULATOR_CONSOLE_PORT`, `TETHER_EMULATOR_GRPC_PORT`: from the
//!   slot script.
//! - `TETHER_LIVE_BLOCK_NETWORK=1`: lease with the network cut off.
//! - `TETHER_LIVE_ABANDON=1`: end this process by SIGKILL while the emulator runs, as a crash
//!   would. The next run in the same folder must stop that emulator and delete its device.
//! - `TETHER_LIVE_EVIDENCE`: a folder for the screenshot, and for the device's log when a step
//!   fails.
//! - `TETHER_LIVE_OUTSIDE`: `<IPv4 address>:<port>` outside this machine, for the check of the
//!   guest's network; skipped when not set.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use tether_android_host::{AndroidHost, HostOptions, LeaseRequest, isolation};
use tether_core::device::{DeviceBackend, DeviceRegistry};
use tether_core::host::{AgentClient, ApprovalDecision, FixedApprovals, NoObserver};
use tether_core::tools::{Content, HostPaths, ToolHost, ToolSession};

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

fn log(line: impl AsRef<str>) {
    eprintln!(
        "[live {:>6.1}s] {}",
        START.with(|start| start.elapsed().as_secs_f64()),
        line.as_ref()
    );
}

thread_local! {
    static START: Instant = Instant::now();
}

async fn call(session: &ToolSession, tool: &str, arguments: Value) -> Result<String, String> {
    let map: Map<String, Value> = arguments.as_object().cloned().unwrap_or_default();
    let started = Instant::now();
    let result = session.call(tool, &map).await;
    let text = match &result {
        Ok(output) => output
            .content
            .iter()
            .map(|content| match content {
                Content::Text(text) => text.clone(),
                Content::Image { data, mime_type } => {
                    format!("<{mime_type}, {} bytes>", data.len())
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Err(failure) => format!("{failure:?}"),
    };
    let shown: String = text.chars().take(600).collect();
    log(format!(
        "{tool} {arguments} ({} ms) -> {}",
        started.elapsed().as_millis(),
        shown
    ));
    result.map(|_| text.clone()).map_err(|_| text)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a real emulator: run inside Scripts/with-emulator.sh"]
async fn a_leased_emulator_runs_lakeside() {
    let world = PathBuf::from(env("TETHER_LIVE_WORLD"));
    let name = env("TETHER_EMULATOR_AVD");
    // The slot script wants the device's file before it starts; the host makes its own.
    let placeholder = world.join("avd").join(format!("{name}.ini"));
    if std::fs::read_to_string(&placeholder).is_ok_and(|text| text.starts_with("# placeholder")) {
        std::fs::remove_file(&placeholder).unwrap();
    }
    let mut options = HostOptions::new(&world);
    options.test_names = true;
    options.agent_dex = std::env::var_os("TETHER_LIVE_DEX").map(PathBuf::from);
    let console: u16 = env("TETHER_EMULATOR_CONSOLE_PORT").parse().unwrap();
    options.consoles = console..=console;
    options.grpc = Some(env("TETHER_EMULATOR_GRPC_PORT").parse().unwrap());
    // Ports are reserved among this run's files, not the machine's shared folder.
    options.ports_folder = world.join("ports");
    let host = Arc::new(AndroidHost::open(options).await.expect("open the host"));
    log(format!("host open, recovery: {:?}", host.recovery()));
    processes("with the host open and no emulator");

    let started = Instant::now();
    let block_network = std::env::var("TETHER_LIVE_BLOCK_NETWORK").as_deref() == Ok("1");
    let lease = host
        .lease(&LeaseRequest {
            image: Some("android-35".into()),
            name: Some(name.clone()),
            block_network,
            ..LeaseRequest::default()
        })
        .await;
    let lease = match lease {
        Ok(lease) => lease,
        Err(error) => {
            let _ = host.shut_down().await;
            panic!("lease failed: {error}");
        }
    };
    log(format!(
        "leased in {:.1}s: {lease:?}",
        started.elapsed().as_secs_f64()
    ));

    log(format!("state while running: {:?}", host.state()));
    processes("with the emulator running");
    for announcement in tether_android_host::world::read_announcements(&world_folders(&world)) {
        log(format!(
            "announced inside the worker folder: pid {}, console {:?}, gRPC {:?}, token: {}",
            announcement.pid,
            announcement.console_port,
            announcement.grpc_port,
            announcement.grpc_token.is_some()
        ));
    }
    if std::env::var("TETHER_LIVE_ABANDON").as_deref() == Ok("1") {
        log("ending this process as a crash would");
        let pid = std::process::id().to_string();
        let _ = std::process::Command::new("/bin/kill")
            .args(["-KILL", &pid])
            .status();
        unreachable!("killed");
    }
    let mut outcome = drive(host.clone(), &lease.id, block_network).await;
    // Android's own apps crash when they miss something of the machine, with a dialog that takes
    // the keys of the app under test for a moment.
    let crashes = shell(&host, "logcat -d -b events | grep am_crash").await;
    if outcome.is_ok() && !crashes.trim().is_empty() {
        outcome = Err(format!("an app crashed: {crashes}"));
    }
    if outcome.is_err() {
        shown(&host).await;
    }

    let stopping = Instant::now();
    let released = host.release(&lease.id).await;
    log(format!(
        "released in {:.1}s: {released:?}",
        stopping.elapsed().as_secs_f64()
    ));
    host.shut_down().await.unwrap();
    // The log below reads better once the world's processes have exited.
    let in_world = env("TETHER_LIVE_WORLD");
    let ending = Instant::now();
    while ending.elapsed() < Duration::from_secs(3) && process_list().contains(&in_world) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    processes("after the lease and the host ended");
    assert!(host.devices(true).await.unwrap().is_empty());
    assert!(
        !world.join("avd").join(format!("{name}.avd")).exists(),
        "the device was deleted"
    );
    outcome.unwrap();
    released.unwrap();
}

/// What the device showed when a step failed. Its whole log goes to the evidence folder.
async fn shown(host: &AndroidHost) {
    if let Ok(folder) = std::env::var("TETHER_LIVE_EVIDENCE") {
        let text = shell(host, "logcat -d -b all -v threadtime").await;
        let _ = std::fs::write(PathBuf::from(folder).join("logcat.txt"), text);
    }
    for question in [
        "dumpsys window | grep -E 'mCurrentFocus|mFocusedApp|mDreamingLockscreen|isKeyguardShowing'",
        "dumpsys power | grep -E 'mWakefulness=|mScreenOffTimeoutSetting'",
        "logcat -d -t 4000 | grep -E 'ANR in|FATAL|lakeside|ActivityTaskManager' | tail -40",
        "uiautomator dump /data/local/tmp/shown.xml; grep -oE ' (text|package)=\"[^\"]+\"' \
         /data/local/tmp/shown.xml | sort -u",
    ] {
        log(format!("shown: {}", shell(host, question).await));
    }
}

/// Where an emulator of this world can announce itself.
fn world_folders(world: &std::path::Path) -> Vec<PathBuf> {
    [
        "tmp/avd/running",
        "run/avd/running",
        "home/Library/Caches/TemporaryItems/avd/running",
        "home/.android/avd/running",
    ]
    .iter()
    .map(|folder| world.join(folder))
    .collect()
}

async fn drive(host: Arc<AndroidHost>, id: &str, block_network: bool) -> Result<(), String> {
    let apk = env("TETHER_LIVE_APK");
    let backend: Arc<dyn DeviceBackend> = host.clone();
    let mut tools = ToolHost::new(
        DeviceRegistry::new(vec![backend]),
        Arc::new(FixedApprovals(ApprovalDecision::AllowOnce)),
        Arc::new(NoObserver),
    );
    let home = PathBuf::from(env("TETHER_LIVE_WORLD")).join("tools");
    std::fs::create_dir_all(&home).unwrap();
    tools.paths = HostPaths::for_home(home);
    let session = ToolSession::new(Arc::new(tools), AgentClient::new("Live check"));
    let device = json!(id);

    let devices = call(&session, "list_devices", json!({})).await?;
    if devices.contains("/Users/") || devices.contains("/home/") {
        return Err("the device list names a host path".into());
    }
    call(
        &session,
        "install_app",
        json!({"device": device, "path": apk}),
    )
    .await?;
    call(
        &session,
        "launch_app",
        json!({"device": device, "bundle_id": "com.example.lakeside"}),
    )
    .await?;
    let tree = call(
        &session,
        "wait_for",
        json!({"device": device, "label": "Sign in", "timeout_ms": 20000}),
    )
    .await?;
    let _ = tree;
    let ui = call(&session, "describe_ui", json!({"device": device})).await?;
    if !ui.contains("Email") {
        return Err("the tree has no Email field".into());
    }
    call(&session, "tap", json!({"device": device, "label": "Email"})).await?;
    call(
        &session,
        "type_text",
        json!({"device": device, "text": "someone@example.com"}),
    )
    .await?;
    tree_with(&session, &device, "the typed text", |ui| {
        ui.contains("someone@example.com")
    })
    .await?;
    call(&session, "hide_keyboard", json!({"device": device}))
        .await
        .ok();
    call(
        &session,
        "tap",
        json!({"device": device, "label": "Sign in"}),
    )
    .await?;
    let mut logged = String::new();
    for _ in 0..10 {
        logged = call(
            &session,
            "read_logs",
            json!({"device": device, "text": "sign_in failed", "last_seconds": 60, "limit": 5}),
        )
        .await?;
        if logged.contains("sign_in failed") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    if !logged.contains("sign_in failed") {
        return Err("Lakeside's log line did not arrive".into());
    }
    let picture = call(
        &session,
        "screenshot",
        json!({"device": device, "format": "png"}),
    )
    .await?;
    if !picture.contains("image/png") {
        return Err("no picture".into());
    }
    if let Ok(folder) = std::env::var("TETHER_LIVE_EVIDENCE") {
        call(
            &session,
            "save_screenshot",
            json!({"device": device, "path": format!("{folder}/live-screenshot.png")}),
        )
        .await?;
    }
    call(
        &session,
        "rotate",
        json!({"device": device, "orientation": "landscape_left"}),
    )
    .await
    .ok();
    call(
        &session,
        "rotate",
        json!({"device": device, "orientation": "portrait"}),
    )
    .await
    .ok();
    call(&session, "get_foreground_app", json!({"device": device})).await?;
    call(
        &session,
        "terminate_app",
        json!({"device": device, "bundle_id": "com.example.lakeside"}),
    )
    .await?;
    let foreground = call(&session, "get_foreground_app", json!({"device": device})).await?;
    if foreground.contains("com.example.lakeside") {
        return Err("Lakeside still runs after terminate_app".into());
    }
    more_tools(&session, &device).await?;
    network(&host, block_network).await?;
    ports(&host).await
}

/// Reads the screen until it shows `what`, for at most five seconds: the emulator plays keys one
/// after the other, so the last ones may still be on their way when typing has returned.
async fn tree_with(
    session: &ToolSession,
    device: &Value,
    what: &str,
    shows: impl Fn(&str) -> bool,
) -> Result<(), String> {
    let mut ui = String::new();
    for _ in 0..10 {
        ui = call(session, "describe_ui", json!({"device": device})).await?;
        if shows(&ui) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Err(format!("the screen does not show {what}:\n{ui}"))
}

/// The other operations a hub sends, once each.
async fn more_tools(session: &ToolSession, device: &Value) -> Result<(), String> {
    let with = |mut arguments: Value| {
        arguments["device"] = device.clone();
        arguments
    };
    call(
        session,
        "launch_app",
        with(json!({"bundle_id": "com.example.lakeside"})),
    )
    .await?;
    call(
        session,
        "wait_for",
        with(json!({"label": "Sign in", "timeout_ms": 20000})),
    )
    .await?;
    call(session, "tap", with(json!({"label": "Email"}))).await?;
    call(session, "type_text", with(json!({"text": "first"}))).await?;
    // This kind of worker does not replace text, and says so before it touches the field.
    let replaced = with(json!({"text": "second", "clear": true}));
    match call(session, "type_text", replaced).await {
        Err(refusal) if refusal.contains("does not support replacing") => {}
        other => return Err(format!("replacing text: {other:?}")),
    }
    call(session, "press_key", with(json!({"key": "a"}))).await?;
    tree_with(session, device, "the key that was pressed", |ui| {
        ui.contains("firsta")
    })
    .await?;
    call(session, "toggle_keyboard", with(json!({}))).await.ok();
    call(session, "hide_keyboard", with(json!({}))).await.ok();
    call(session, "settle", with(json!({"timeout_ms": 5000}))).await?;
    let mut failed = Vec::new();
    for (tool, arguments) in [
        ("double_tap", json!({"x": 200, "y": 300})),
        (
            "long_press",
            json!({"x": 200, "y": 300, "duration_ms": 600}),
        ),
        (
            "swipe",
            json!({"from_x": 200, "from_y": 600, "to_x": 200, "to_y": 300, "duration_ms": 300}),
        ),
        ("scroll", json!({"direction": "down"})),
        ("pinch", json!({"x": 200, "y": 400, "scale": 1.5})),
        ("press_button", json!({"button": "home"})),
        ("open_url", json!({"url": "lakeside-demo://cabins"})),
        ("go_back", json!({})),
        ("list_apps", json!({})),
        (
            "clear_app_data",
            json!({"bundle_id": "com.example.lakeside"}),
        ),
        ("get_device_settings", json!({})),
        (
            "set_device_setting",
            json!({"setting": "appearance", "value": "dark"}),
        ),
        (
            "set_device_setting",
            json!({"setting": "battery_level", "value": 40}),
        ),
        (
            "set_location",
            json!({"latitude": 59.33, "longitude": 18.06}),
        ),
        (
            "uninstall_app",
            json!({"bundle_id": "com.example.lakeside"}),
        ),
    ] {
        if let Err(error) = call(session, tool, with(arguments)).await {
            failed.push(format!("{tool}: {error}"));
        }
    }
    // What a stock device refuses is worth reading, and does not end the run.
    log(format!("refused: {failed:?}"));
    Ok(())
}

async fn shell(host: &AndroidHost, command: &str) -> String {
    let serial = format!("emulator-{}", env("TETHER_EMULATOR_CONSOLE_PORT"));
    host.adb()
        .shell(&serial, command, Duration::from_secs(30))
        .await
        .map(|output| format!("{}{}", output.output(), output.error_text()))
        .map(|text| text.trim().to_owned())
        .unwrap_or_else(|error| error.to_string())
}

/// Whether something that listens on `port` of this machine's loopback hears the guest's
/// connection to `alias`. `None` when the port is taken.
async fn arrives(host: &AndroidHost, loopback: &str, alias: &str, port: u16) -> Option<bool> {
    let listener = tokio::net::TcpListener::bind((loopback, port)).await.ok()?;
    let port = listener.local_addr().unwrap().port();
    let accepted = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .is_ok_and(|result| result.is_ok())
    });
    let _ = shell(host, &format!("echo hello | nc -w 3 {alias} {port}")).await;
    Some(accepted.await.unwrap_or(false))
}

/// What the guest reaches, over Wi-Fi and over the emulated cellular link. `10.0.2.2` and
/// `fec0::2` stand for this machine's loopback: Metro's port has to answer there and no other,
/// and the guest's own adb daemon must not answer an app.
async fn network(host: &AndroidHost, blocked: bool) -> Result<(), String> {
    let mut wrong = Vec::new();
    for (state, change) in [
        ("as booted", "true"),
        ("Wi-Fi off", "svc wifi disable"),
        ("Wi-Fi on", "svc wifi enable"),
        ("mobile data off", "svc data disable"),
    ] {
        shell(host, change).await;
        // The next network takes a while; a blocked guest has none to wait for.
        let mut metro = None;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(if blocked { 1 } else { 40 }) {
            metro = arrives(host, "127.0.0.1", "10.0.2.2", isolation::METRO_PORT).await;
            if metro != Some(false) {
                break;
            }
        }
        let addresses = shell(host, "ip -o addr | awk '{print $2, $4}' | tr '\\n' ';'").await;
        log(format!(
            "network, {state}: Metro's port after {:.0}s: {metro:?}; addresses {addresses}",
            started.elapsed().as_secs_f64()
        ));
        // The emulated cellular link may take longer than this to come up.
        if metro == Some(blocked) && (blocked || state == "as booted") {
            wrong.push(format!(
                "{state}: Metro's port, blocked {blocked}: {metro:?}"
            ));
        }
        for (loopback, alias) in [("127.0.0.1", "10.0.2.2"), ("::1", "fec0::2")] {
            let arrived = arrives(host, loopback, alias, 0).await;
            log(format!(
                "network, {state}: another port, {alias} -> {loopback}: {arrived:?}"
            ));
            if arrived == Some(true) {
                wrong.push(format!("{state}: the guest reached a port of {loopback}"));
            }
        }
        for own in ["127.0.0.1", "::1"] {
            let reply = shell(
                host,
                &format!("nc -w 2 {own} 5555 </dev/null; echo status $?"),
            )
            .await;
            log(format!(
                "network, {state}: its own adb daemon, {own}: {reply:?}"
            ));
            if reply.ends_with("status 0") {
                wrong.push(format!("{state}: adbd answers on {own}"));
            }
        }
        if let Ok(outside) = std::env::var("TETHER_LIVE_OUTSIDE") {
            let (address, port) = outside.rsplit_once(':').expect("address:port");
            let reply = shell(
                host,
                &format!("nc -w 4 {address} {port} </dev/null; echo status $?"),
            )
            .await;
            log(format!("network, {state}: outside address: {reply:?}"));
            let lookup = shell(host, "ping -c 1 -W 4 example.com 2>&1 | head -n 1").await;
            log(format!("network, {state}: name lookup: {lookup:?}"));
            if blocked && (reply.ends_with("status 0") || lookup.starts_with("PING")) {
                wrong.push(format!("{state}: a blocked guest reached the outside"));
            }
        }
    }
    shell(host, "svc data enable").await;
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(wrong.join("; "))
    }
}

/// What the emulator's own ports give to a stranger on this machine: no token, no key.
async fn ports(host: &AndroidHost) -> Result<(), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let console: u16 = env("TETHER_EMULATOR_CONSOLE_PORT").parse().unwrap();
    let grpc: u16 = env("TETHER_EMULATOR_GRPC_PORT").parse().unwrap();
    let ask = |port: u16, send: Vec<u8>| async move {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .map_err(|error| error.to_string())?;
        stream
            .write_all(&send)
            .await
            .map_err(|error| error.to_string())?;
        let mut reply = vec![0; 1024];
        let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut reply)).await;
        let count = read.ok().and_then(Result::ok).unwrap_or(0);
        Ok::<String, String>(String::from_utf8_lossy(&reply[..count]).into_owned())
    };
    let reply = ask(console, b"avd name\r\n".to_vec()).await?;
    log(format!("console without a token: {reply:?}"));
    let stranger = tether_android_host::grpc::Grpc::new(grpc, None);
    let answer = stranger.status().await;
    log(format!("gRPC without a token: {answer:?}"));
    if answer.is_ok() {
        return Err("gRPC answers without a token".into());
    }
    // adb's CNXN: version 0x01000001, 256 KiB, "host::".
    let payload = b"host::\0";
    let mut packet = Vec::new();
    for word in [
        u32::from_le_bytes(*b"CNXN"),
        0x0100_0001,
        256 * 1024,
        payload.len() as u32,
        payload.iter().map(|byte| u32::from(*byte)).sum(),
        !u32::from_le_bytes(*b"CNXN"),
    ] {
        packet.extend(word.to_le_bytes());
    }
    packet.extend(payload);
    let reply = ask(console + 1, packet).await;
    log(format!(
        "adb port without a key (AUTH asks for one, CNXN lets anyone in): {reply:?}"
    ));
    log(format!(
        "adb still works for the host: {:?}",
        shell(host, "echo yes").await
    ));
    reversed(host).await
}

/// A rule the holder opens for the guest's own `localhost` leads to this machine all the same: it
/// goes through adb and not over the guest's network.
async fn reversed(host: &AndroidHost) -> Result<(), String> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let adb = PathBuf::from(env("ANDROID_HOME")).join("platform-tools/adb");
    let socket = PathBuf::from(env("TETHER_LIVE_WORLD")).join("adb.sock");
    let output = tokio::process::Command::new(adb)
        .arg("-L")
        .arg(format!("localfilesystem:{}", socket.display()))
        .args([
            "-s",
            &format!("emulator-{}", env("TETHER_EMULATOR_CONSOLE_PORT")),
        ])
        .args(["reverse", "tcp:9000", &format!("tcp:{port}")])
        .output()
        .await
        .map_err(|error| error.to_string())?;
    let accepted = tokio::spawn(async move {
        tokio::time::timeout(Duration::from_secs(10), listener.accept())
            .await
            .is_ok_and(|result| result.is_ok())
    });
    let _ = shell(host, "echo hello | nc -w 3 127.0.0.1 9000").await;
    let arrived = accepted.await.unwrap_or(false);
    log(format!(
        "a reverse rule: {:?}, arrived {arrived}",
        output.status
    ));
    if arrived {
        Ok(())
    } else {
        Err("a reverse rule does not reach this machine".into())
    }
}

fn process_list() -> String {
    let output = std::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,command="])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The processes that belong to this run or are of the kinds an emulator starts.
fn processes(when: &str) {
    let world = env("TETHER_LIVE_WORLD");
    let text = process_list();
    log(format!("processes {when}:"));
    for line in text.lines().filter(|line| {
        line.contains(&world)
            || ["netsim", "crashpad", "qemu-system", "emulator -avd"]
                .iter()
                .any(|word| line.contains(word))
            || (line.contains("adb") && line.contains("server"))
    }) {
        let line = line.replace(&world, "<world>");
        log(format!("  {}", line.chars().take(400).collect::<String>()));
    }
}
