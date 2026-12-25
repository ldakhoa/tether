use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::*;

fn uuid_like() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    format!(
        "{}-{nanos:x}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    )
}

fn listen(path: &Path) -> std::os::unix::net::UnixListener {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let _ = std::fs::remove_file(path);
    std::os::unix::net::UnixListener::bind(path).unwrap()
}

struct Fixture {
    context: Context,
    launches: Rc<RefCell<Vec<PathBuf>>>,
    state: Rc<Cell<HostState>>,
}

fn fixture(state: HostState, on_launch: impl Fn(&Path) + 'static) -> Fixture {
    let socket_path = tether_scratch::socket_path("mcp");
    let launches = Rc::new(RefCell::new(Vec::new()));
    let state = Rc::new(Cell::new(state));
    let (recorded, current, socket) = (launches.clone(), state.clone(), socket_path.clone());
    let context = Context {
        socket_path,
        executable: PathBuf::from("/Applications/Tether.app/Contents/MacOS/tether-mcp"),
        launch_disabled: false,
        headless: false,
        host_state: Box::new(move || current.get()),
        local_use_off: Box::new(|| None),
        launch: Box::new(move |executable, _| {
            recorded.borrow_mut().push(executable.to_path_buf());
            on_launch(&socket);
            Ok(())
        }),
        grace: Duration::from_millis(300),
        startup: Duration::from_millis(1500),
        preparing: Duration::from_millis(1500),
        poll_interval: Duration::from_millis(10),
    };
    Fixture {
        context,
        launches,
        state,
    }
}

#[test]
fn connects_straight_away_when_the_server_listens() {
    let f = fixture(HostState::NotRunning, |_| panic!("no launch"));
    let _listener = listen(&f.context.socket_path);
    assert!(connect(&f.context).is_ok());
    assert!(f.launches.borrow().is_empty());
}

#[test]
fn launches_tether_and_waits_for_the_socket() {
    let f = fixture(HostState::NotRunning, |socket| {
        // The "app" comes up a moment later.
        let socket = socket.to_path_buf();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            let listener = listen(&socket);
            std::thread::sleep(Duration::from_secs(2));
            drop(listener);
        });
    });
    assert!(connect(&f.context).is_ok());
    assert_eq!(f.launches.borrow().len(), 1);
}

#[test]
fn a_host_that_takes_no_local_commands_is_named_and_nothing_is_started() {
    let mut f = fixture(HostState::NotRunning, |_| panic!("no launch"));
    f.context.local_use_off = Box::new(|| Some("https://hub.example.com".into()));
    let message = connect(&f.context).unwrap_err();
    assert_eq!(
        message,
        "This Mac lends its devices to a fleet and takes no local commands. Ask for a device through https://hub.example.com."
    );
    assert!(f.launches.borrow().is_empty());
    let request = br#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#;
    let reply: Value = serde_json::from_slice(&error_reply(request, &message).unwrap()).unwrap();
    assert_eq!(reply["error"]["data"]["code"], "local_use_off");
    assert_eq!(reply["error"]["message"], message);
}

/// An automation-only host records its server as off; the note still says why. A socket that
/// answers is used whatever a note says.
#[test]
fn the_note_explains_a_server_that_is_off_and_never_replaces_one_that_answers() {
    let note = || Some("https://hub.example.com".to_owned());
    let mut f = fixture(HostState::ServerOff, |_| panic!("no launch"));
    f.context.local_use_off = Box::new(note);
    assert!(failure::is_local_use_off(&connect(&f.context).unwrap_err()));

    let mut f = fixture(HostState::NotRunning, |_| panic!("no launch"));
    f.context.local_use_off = Box::new(note);
    let _listener = listen(&f.context.socket_path);
    assert!(connect(&f.context).is_ok());
}

#[test]
fn a_running_app_with_its_server_off_fails_fast() {
    let f = fixture(HostState::ServerOff, |_| panic!("no launch"));
    let started = Instant::now();
    assert_eq!(connect(&f.context).unwrap_err(), failure::SERVER_OFF);
    assert!(started.elapsed() < Duration::from_millis(800));
    assert!(f.launches.borrow().is_empty());
}

#[test]
fn a_launched_app_that_comes_up_with_its_server_off_fails_after_the_grace() {
    let f = fixture(HostState::NotRunning, |_| {});
    let state = f.state.clone();
    // The app writes "off" as soon as it launches.
    let context = Context {
        launch: Box::new(move |_, _| {
            state.set(HostState::ServerOff);
            Ok(())
        }),
        ..f.context
    };
    let started = Instant::now();
    assert_eq!(connect(&context).unwrap_err(), failure::SERVER_OFF);
    assert!(
        started.elapsed() < Duration::from_millis(1000),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_starting_app_gets_the_full_startup_wait() {
    let f = fixture(HostState::Starting, |_| panic!("no launch"));
    let started = Instant::now();
    assert_eq!(
        connect(&f.context).unwrap_err(),
        failure::startup_timeout(1)
    );
    assert!(started.elapsed() >= Duration::from_millis(1400));
}

#[test]
fn launching_can_be_disabled_or_fail() {
    let mut f = fixture(HostState::NotRunning, |_| panic!("no launch"));
    f.context.launch_disabled = true;
    assert_eq!(connect(&f.context).unwrap_err(), failure::launch_disabled());

    let f = fixture(HostState::NotRunning, |_| {});
    let context = Context {
        launch: Box::new(|_, _| Err("open exited with exit status: 1".into())),
        ..f.context
    };
    assert_eq!(
        connect(&context).unwrap_err(),
        "Tether is not running and could not be started (open exited with exit status: 1). Open Tether, then reconnect."
    );
}

#[test]
fn plans_the_launch() {
    let folder = std::env::temp_dir().join(format!("tether-mcp-bundle-{}", uuid_like()));
    let executable = folder.join("Tether.app/Contents/MacOS/tether-mcp");
    std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
    std::fs::write(&executable, b"").unwrap();
    let bundle = std::fs::canonicalize(folder.join("Tether.app")).unwrap();
    assert_eq!(
        open_arguments(&executable, &AppIdentity::release()),
        vec![
            "-g",
            "-j",
            bundle.to_str().unwrap(),
            "--args",
            "--launched-by-agent"
        ]
    );
    assert_eq!(
        open_arguments(
            Path::new("/usr/local/bin/tether-mcp"),
            &AppIdentity::release()
        ),
        vec![
            "-g",
            "-j",
            "-b",
            "dev.tether.Tether",
            "--args",
            "--launched-by-agent"
        ]
    );
    // Outside any bundle, TETHER_BUNDLE_ID's build starts by its own bundle id.
    assert_eq!(
        open_arguments(
            Path::new("/usr/local/bin/tether-mcp"),
            &AppIdentity::resolving(Some("dev.tether.Tether.debug"))
        )[..4],
        ["-g", "-j", "-b", "dev.tether.Tether.debug"]
    );
    assert_eq!(
        open_arguments_for(&executable, &AppIdentity::release(), true),
        vec![
            "-g",
            "-j",
            bundle.to_str().unwrap(),
            "--args",
            "--launched-by-agent",
            "--headless",
            "--detached"
        ]
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn reads_its_own_arguments() {
    assert_eq!(parse_arguments(&[]), Ok(false));
    assert_eq!(parse_arguments(&["--headless".to_owned()]), Ok(true));
    let error = parse_arguments(&["--port".to_owned(), "8080".to_owned()]).unwrap_err();
    assert!(error.contains("unknown argument \"--port\""), "{error}");
    assert!(error.contains("--headless"), "{error}");
}

#[test]
fn picks_the_socket_path() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.to_string())
        }
    };
    assert_eq!(
        socket_path(
            &AppIdentity::release(),
            env(&[("TETHER_MCP_SOCKET", "/tmp/x.sock"), ("HOME", "/Users/a")])
        ),
        PathBuf::from("/tmp/x.sock")
    );
    assert_eq!(
        socket_path(
            &AppIdentity::release(),
            env(&[("TETHER_MCP_SOCKET", ""), ("HOME", "/Users/a")])
        ),
        PathBuf::from("/Users/a/Library/Application Support/Tether/mcp.sock")
    );
    // A Debug build's helper reaches the Debug app's own socket.
    assert_eq!(
        socket_path(
            &AppIdentity::resolving(Some("dev.tether.Tether.debug")),
            env(&[("HOME", "/Users/a")])
        ),
        PathBuf::from("/Users/a/Library/Application Support/Tether Debug/mcp.sock")
    );
}

#[test]
fn answers_requests_with_errors_when_not_connected() {
    let input = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
        "not json\n",
        "\n",
        "[{\"jsonrpc\":\"2.0\",\"id\":\"a\",\"method\":\"tools/list\"},{\"jsonrpc\":\"2.0\",\"method\":\"n\"}]\n",
        "{\"jsonrpc\":\"2.0\",\"id\":null,\"method\":\"x\"}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\"}"
    );
    let mut output = Vec::new();
    let connected = answer_until_connected(input.as_bytes(), &mut output, |_| {
        Err::<(), _>(failure::SERVER_OFF.to_owned())
    });
    assert!(connected.unwrap().is_none());
    let lines: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(
        lines[0],
        json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32000, "message": failure::SERVER_OFF}})
    );
    assert_eq!(
        lines[1],
        json!([{"jsonrpc": "2.0", "id": "a", "error": {"code": -32000, "message": failure::SERVER_OFF}}])
    );
    // The last line has no newline yet: no answer until it is complete.
}

#[test]
fn splits_lines() {
    let mut buffer = LineBuffer::default();
    assert_eq!(buffer.append(b"ab"), Vec::<Vec<u8>>::new());
    assert_eq!(
        buffer.append(b"c\n\nde\nf"),
        vec![b"abc".to_vec(), b"de".to_vec()]
    );
    assert_eq!(buffer.append(b"\n"), vec![b"f".to_vec()]);
}

#[test]
fn standalone_daemon_searches_env_sibling_and_path() {
    let root = std::env::temp_dir().join(format!("tether-mcp-daemon-{}", uuid_like()));
    let bin = root.join("bin");
    let path_dir = root.join("path");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&path_dir).unwrap();

    let helper = bin.join("tether-mcp");
    let sibling = bin.join(DAEMON_NAME);
    let from_path = path_dir.join(DAEMON_NAME);
    let explicit = root.join("custom-daemon");
    std::fs::write(&helper, "").unwrap();
    std::fs::write(&from_path, "").unwrap();
    std::fs::write(&explicit, "").unwrap();

    // Explicit env var wins over sibling and PATH.
    std::fs::write(&sibling, "").unwrap();
    let found = standalone_daemon(&helper, |key| match key {
        DAEMON_ENVIRONMENT_KEY => Some(explicit.to_string_lossy().into_owned()),
        "PATH" => Some(path_dir.to_string_lossy().into_owned()),
        _ => None,
    });
    assert_eq!(found, Some(explicit));

    // Sibling beside helper wins over PATH when outside an app bundle.
    let found = standalone_daemon(&helper, |key| match key {
        "PATH" => Some(path_dir.to_string_lossy().into_owned()),
        _ => None,
    });
    assert_eq!(found, Some(sibling.clone()));

    // Without sibling, PATH is used.
    std::fs::remove_file(&sibling).unwrap();
    let found = standalone_daemon(&helper, |key| match key {
        "PATH" => Some(path_dir.to_string_lossy().into_owned()),
        _ => None,
    });
    assert_eq!(found, Some(from_path));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn spawn_standalone_daemon_passes_detached_and_socket() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("tether-mcp-spawn-{}", uuid_like()));
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join(DAEMON_NAME);
    let marker = root.join("args.txt");
    let socket = root.join("mcp.sock");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\n",
            marker.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    spawn_standalone_daemon(&script, &socket).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    // The script creates the file before it writes to it, so wait for the whole text.
    let expected = format!("{DETACHED_ARGUMENT}\n--socket\n{}\n", socket.display());
    let mut recorded = String::new();
    while recorded != expected && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        recorded = std::fs::read_to_string(&marker).unwrap_or_default();
    }
    assert_eq!(recorded, expected);
    let _ = std::fs::remove_dir_all(&root);
}

/// A daemon that ends while the helper waits for it must not pass for a live one.
#[test]
fn a_daemon_that_ends_is_seen_to_be_gone() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("tether-mcp-ended-{}", uuid_like()));
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join(DAEMON_NAME);
    let socket = root.join("mcp.sock");
    let state = tether_core::statefile::state_path(&socket);
    // It says that it is starting, as a host does, and ends.
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '{{\"pid\":%s,\"server\":\"on\",\"starting\":true}}' $$ > \"{}\"\n",
            state.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    spawn_standalone_daemon(&script, &socket).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while tether_core::statefile::read_state(&socket).is_none()
        || host_state(&socket) != HostState::NotRunning
    {
        assert!(Instant::now() < deadline, "{:?}", host_state(&socket));
        // real-time: only polling shows that another process has ended
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_socket_named_elsewhere_never_starts_the_app() {
    let own = Path::new("/Users/someone/Library/Application Support/Tether/mcp.sock");
    let named = Path::new("/tmp/tth-example/s.sock");
    let daemon = Path::new("/usr/local/bin/tether-daemon");
    // The app's own socket: `open` starts the app that listens there.
    assert_eq!(
        launch_route(own, own, None, false, false),
        LaunchRoute::Open
    );
    // Another socket: the app would listen at its own, so nothing is started...
    assert_eq!(
        launch_route(named, own, None, false, false),
        LaunchRoute::Refused
    );
    // ...unless a standalone daemon can be told to listen there,
    assert_eq!(
        launch_route(named, own, Some(daemon), false, false),
        LaunchRoute::Daemon(daemon.to_path_buf())
    );
    // or the caller named the `open` command itself.
    assert_eq!(
        launch_route(named, own, None, false, true),
        LaunchRoute::Open
    );
    assert_eq!(
        launch_route(own, own, Some(daemon), true, false),
        LaunchRoute::Daemon(daemon.to_path_buf())
    );
}

#[test]
fn a_refused_start_is_said_as_it_is() {
    let f = fixture(HostState::NotRunning, |_| {});
    let named = f.context.socket_path.clone();
    let context = Context {
        launch: Box::new(|_, socket| Err(failure::elsewhere(socket))),
        ..f.context
    };
    let error = connect(&context).unwrap_err();
    assert_eq!(error, failure::elsewhere(&named));
    assert!(error.contains("was not started"), "{error}");
}

/// Something listens at `socket` after `delay`.
fn listen_after(delay: Duration, socket: &Path) {
    let socket = socket.to_path_buf();
    std::thread::spawn(move || {
        // real-time: the helper has to be waiting already
        std::thread::sleep(delay);
        let listener = listen(&socket);
        // real-time: the listener has to outlive the test's connection
        std::thread::sleep(Duration::from_secs(5));
        drop(listener);
    });
}

#[test]
fn a_host_that_is_getting_ready_is_waited_for_past_the_startup_limit() {
    let mut f = fixture(HostState::Preparing, |_| panic!("no launch"));
    f.context.startup = Duration::from_millis(200);
    f.context.preparing = Duration::from_secs(10);
    listen_after(Duration::from_millis(700), &f.context.socket_path);
    assert!(connect(&f.context).is_ok());

    // Its last word before the socket opens may already be plain "on".
    let mut f = fixture(HostState::Preparing, |_| panic!("no launch"));
    f.context.startup = Duration::from_millis(200);
    f.context.preparing = Duration::from_secs(10);
    let looks = Cell::new(0);
    f.context.host_state = Box::new(move || {
        looks.set(looks.get() + 1);
        if looks.get() < 5 {
            HostState::Preparing
        } else {
            HostState::Starting
        }
    });
    listen_after(Duration::from_millis(700), &f.context.socket_path);
    assert!(connect(&f.context).is_ok());

    // One that never gets ready is given up on, with the time that was waited.
    let mut f = fixture(HostState::Preparing, |_| panic!("no launch"));
    f.context.startup = Duration::from_millis(100);
    f.context.preparing = Duration::from_millis(1100);
    assert_eq!(
        connect(&f.context).unwrap_err(),
        failure::startup_timeout(1)
    );
}

#[test]
fn a_host_that_stops_or_is_switched_off_while_getting_ready_is_not_waited_for() {
    for (then, message) in [
        (
            HostState::NotRunning,
            failure::could_not_start(failure::STOPPED),
        ),
        (HostState::ServerOff, failure::SERVER_OFF.to_owned()),
    ] {
        let mut f = fixture(HostState::Preparing, |_| panic!("no launch"));
        f.context.startup = Duration::from_secs(60);
        f.context.preparing = Duration::from_secs(60);
        let looks = Cell::new(0);
        f.context.host_state = Box::new(move || {
            looks.set(looks.get() + 1);
            if looks.get() < 5 {
                HostState::Preparing
            } else {
                then
            }
        });
        assert_eq!(connect(&f.context).unwrap_err(), message);
    }
}

/// Requests sent all at once share one look. The next request looks again.
fn until_the_next_look(context: &Context) {
    // real-time: the look is shared for this long
    std::thread::sleep(context.poll_interval);
}

const LIST: &[u8] = br#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
const INITIALIZE: &[u8] = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"n":7}}"#;

#[test]
fn a_later_request_finds_tether_and_never_starts_it() {
    let f = fixture(HostState::NotRunning, |_| panic!("no launch"));
    let mut later = Reconnection::new(&f.context, "first message".into());
    assert_eq!(later.connect_for(LIST).err().unwrap(), "first message");
    until_the_next_look(&f.context);
    assert_eq!(later.connect_for(LIST).err().unwrap(), "first message");
    assert!(f.launches.borrow().is_empty());

    // A client that sent no `initialize` gets the connection as it is.
    let _listener = listen(&f.context.socket_path);
    until_the_next_look(&f.context);
    assert!(later.connect_for(LIST).unwrap().received.is_empty());
}

#[test]
fn a_later_request_says_how_things_are_now() {
    let f = fixture(HostState::ServerOff, |_| panic!("no launch"));
    let mut later = Reconnection::new(&f.context, failure::SERVER_OFF.into());
    let mut ask = || {
        until_the_next_look(&f.context);
        later.connect_for(LIST).err().unwrap()
    };
    assert_eq!(ask(), failure::SERVER_OFF);
    // The person quit it: it is not off, and not opened again.
    f.state.set(HostState::NotRunning);
    assert_eq!(ask(), failure::NOT_RUNNING);
    f.state.set(HostState::ServerOff);
    assert_eq!(ask(), failure::SERVER_OFF);
}

#[test]
fn requests_sent_at_once_share_one_look() {
    let mut f = fixture(HostState::ServerOff, |_| panic!("no launch"));
    f.context.poll_interval = Duration::from_secs(60);
    let looks = Rc::new(Cell::new(0));
    let counted = looks.clone();
    f.context.host_state = Box::new(move || {
        counted.set(counted.get() + 1);
        HostState::ServerOff
    });
    let mut later = Reconnection::new(&f.context, failure::SERVER_OFF.into());
    let before = looks.get();
    for _ in 0..100 {
        assert_eq!(later.connect_for(LIST).err().unwrap(), failure::SERVER_OFF);
    }
    assert_eq!(looks.get(), before + 1);
}

#[test]
fn a_starting_host_is_waited_for_once_and_then_only_looked_at() {
    let mut f = fixture(HostState::ServerOff, |_| panic!("no launch"));
    f.context.startup = Duration::from_millis(300);
    f.context.preparing = Duration::from_millis(300);
    let looks = Rc::new(Cell::new(0));
    let (counted, current) = (looks.clone(), f.state.clone());
    f.context.host_state = Box::new(move || {
        counted.set(counted.get() + 1);
        current.get()
    });
    let mut later = Reconnection::new(&f.context, failure::SERVER_OFF.into());
    let mut looks_for_a_request = || {
        until_the_next_look(&f.context);
        let before = looks.get();
        let message = later.connect_for(LIST).err().unwrap();
        (looks.get() - before, message)
    };
    f.state.set(HostState::Preparing);
    let (count, message) = looks_for_a_request();
    assert!(count > 2, "{count}");
    assert_eq!(message, failure::startup_timeout(0));
    assert_eq!(looks_for_a_request(), (1, failure::startup_timeout(0)));
    // Another start is another wait.
    f.state.set(HostState::NotRunning);
    looks_for_a_request();
    f.state.set(HostState::Preparing);
    assert!(looks_for_a_request().0 > 2);
}

/// A client whose `initialize` was answered with an error does not send it again. The helper
/// sends it for the client, and the client sees only the answer to its own request.
#[test]
fn makes_the_handshake_a_client_was_refused() {
    let f = fixture(HostState::NotRunning, |_| panic!("no launch"));
    let mut later = Reconnection::new(&f.context, "none".into());
    assert!(later.connect_for(INITIALIZE).is_err());
    until_the_next_look(&f.context);

    let listener = listen(&f.context.socket_path);
    let host = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut lines = io::BufRead::lines(io::BufReader::new(stream.try_clone().unwrap()));
        let first: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(first["method"], "initialize");
        assert_eq!(first["params"], json!({"n": 7}));
        let reply = json!({"jsonrpc": "2.0", "id": first["id"], "result": {}});
        write!(stream, "{{\"method\":\"early\"}}\n{reply}\n{{\"meth").unwrap();
        let second: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(second["method"], "notifications/initialized");
    });
    let connected = later.connect_for(LIST).unwrap();
    assert_eq!(connected.received, b"{\"method\":\"early\"}\n{\"meth");
    host.join().unwrap();
}

#[test]
fn what_follows_the_request_that_connects_goes_to_the_host() {
    let input = b"{\"id\":1,\"method\":\"a\"}\n{\"method\":\"n\"}\n{\"id\":2,\"method\":\"b\"}\n{\"id\":3,\"method\":\"c\"}\n{\"id\":4";
    let mut output = Vec::new();
    let mut asked = 0;
    let (_, unsent) = answer_until_connected(&input[..], &mut output, |_| {
        asked += 1;
        if asked == 2 { Ok(()) } else { Err("no".into()) }
    })
    .unwrap()
    .unwrap();
    assert_eq!(
        String::from_utf8(unsent).unwrap(),
        "{\"id\":2,\"method\":\"b\"}\n{\"id\":3,\"method\":\"c\"}\n{\"id\":4"
    );
    // Each request has one answer: the first from here, the others from the host.
    assert_eq!(output.iter().filter(|b| **b == b'\n').count(), 1);
}
