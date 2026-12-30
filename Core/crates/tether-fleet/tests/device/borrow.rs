//! `borrow` and `return`: a device by its name, the wait in line, and the way back.

use super::*;

fn lending() -> (String, Shared) {
    let (origin, hub) = start_hub();
    {
        let mut hub = hub.lock().unwrap();
        hub.books = true;
        hub.lends = true;
    }
    (origin, hub)
}

fn making(stage: &str) -> Value {
    json!({"status":"preparing","creation":{"stage":stage,"ms":100,"limitMs":600_000,
        "device":{"platform":"iOS","kind":"simulator","model":"iPhone 17 Pro","osVersion":"27.1"}}})
}

fn cancelled(hub: &Shared, times: usize) {
    wait_until(Duration::from_secs(15), "the booking's end", || {
        hub.lock().unwrap().cancels == times
    });
}

#[test]
fn a_name_and_a_system_are_enough_and_return_gives_the_device_back() {
    let (origin, hub) = lending();
    let machine = Machine::new(&origin);
    let held = machine.expect(&["borrow", "iPhone 17 Pro", "--os", "27.1"], 0);
    assert!(
        held.contains("Holding Test iPhone (iOS 26.0) on Test Mac as iphone-17-pro."),
        "{held}"
    );
    // The Mac said nothing of its limit, so the usual five minutes count.
    assert!(held.contains("5 minutes after its last command"), "{held}");
    assert!(held.contains("tether-fleet return iphone-17-pro"), "{held}");
    // Every device command acts on it, without its name.
    machine.expect(&["device", "key", "return"], 0);
    let returned = machine.expect(&["return"], 0);
    assert!(returned.contains("Released"), "{returned}");
    cancelled(&hub, 1);
    {
        let hub = hub.lock().unwrap();
        assert_eq!(
            hub.creates[0],
            json!({"match":{"device":"iPhone 17 Pro","os":"27.1","create":true},
                "untilMyTurn":true,"leaseSeconds":1800,"maxLeaseSeconds":7200})
        );
        assert_eq!((hub.creates.len(), hub.attaches), (1, 1));
        assert!(hub.tools.contains(&"disconnect_device".to_owned()));
    }
    let nothing = machine.expect(&["return", "other"], 9);
    assert!(nothing.contains("No device is held here"), "{nothing}");
    machine.check_files_hold_no_token();
}

#[test]
fn one_terminal_borrows_installs_launches_looks_and_returns() {
    let (origin, hub) = lending();
    let machine = Machine::new(&origin);
    let allowed = ["--allow-installs", "--allow-screenshots"];
    machine.expect(&["borrow", "iPhone 17 Pro", allowed[0], allowed[1]], 0);
    machine.expect(&["device", "install", "7"], 0);
    machine.expect(&["device", "launch", "com.example.Lakeside"], 0);
    let shot = machine.root.path().join("screen.png");
    machine.expect(&["device", "screenshot", shot.to_str().unwrap()], 0);
    assert!(std::fs::read(&shot).unwrap().starts_with(b"\x89PNG"));
    machine.expect(&["return"], 0);
    cancelled(&hub, 1);
    let asked = |hub: &Shared| hub.lock().unwrap().tools.clone();
    let tools = asked(&hub);
    let mut left = tools.iter();
    for tool in [
        "install_app",
        "launch_app",
        "screenshot",
        "disconnect_device",
    ] {
        assert!(left.any(|seen| seen == tool), "{tool}: {tools:?}");
    }
    // The device has gone back, so nothing is left to act on.
    let (code, stdout, stderr) = machine.run(&["device", "launch", "com.example.Lakeside"]);
    assert_ne!(code, 0, "{stdout}{stderr}");
    assert_eq!(asked(&hub), tools);
}

#[test]
fn the_defaults_and_the_shared_options_reach_the_hub() {
    let (origin, hub) = lending();
    hub.lock().unwrap().row = json!({"idleTimeoutSeconds":90});
    let machine = Machine::new(&origin);
    let held = machine.expect(
        &[
            "borrow",
            "--platform",
            "android",
            "--name",
            "phone",
            "--keep-for",
            "10m",
            "--no-wait",
            "--pool",
            "ci",
            "--label",
            "Checkout, PR 42",
            "--allow-screenshots",
        ],
        0,
    );
    assert!(held.contains("as phone."), "{held}");
    assert!(held.contains("90 seconds after its last command"), "{held}");
    assert!(held.contains("allow-screenshots"), "{held}");
    let hub = hub.lock().unwrap();
    assert_eq!(
        hub.creates[0],
        json!({"match":{"platform":"android","form":"phone","os":"newest","create":true,
                "pool":"ci"},
            "label":"Checkout, PR 42","waitSeconds":0,"leaseSeconds":600,"maxLeaseSeconds":600})
    );
}

#[test]
fn each_change_of_the_wait_is_one_line_and_the_result_stays_apart() {
    let (origin, hub) = lending();
    hub.lock().unwrap().line = [
        json!({"status":"pending","queuePosition":2,"code":"running_limit"}),
        json!({"status":"pending","queuePosition":2,"code":"running_limit"}),
        json!({"status":"pending","queuePosition":1,"code":"running_limit"}),
        making("creating"),
        making("creating"),
        making("booting"),
    ]
    .into();
    let machine = Machine::new(&origin);
    let (code, stdout, stderr) = machine.run(&["borrow", "iPhone 17 Pro"]);
    assert_eq!(code, 0, "{stderr}");
    let lines = stderr.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 5, "{stderr}");
    assert!(lines[0].starts_with("In line, place 2. "), "{stderr}");
    assert!(lines[1].starts_with("In line, place 1. "), "{stderr}");
    assert_eq!(lines[2], "Making iPhone 17 Pro, iOS 27.1.");
    assert_eq!(lines[3], "Starting iPhone 17 Pro, iOS 27.1.");
    assert!(
        lines[4].starts_with("Got Test iPhone, iOS 26.0."),
        "{stderr}"
    );
    assert!(stdout.starts_with("Holding "), "{stdout}");

    // For a program both are JSON: a line for each step, and one object for the result.
    hub.lock().unwrap().line = [json!({"status":"pending","queuePosition":1})].into();
    let (code, stdout, stderr) = machine.run(&["borrow", "iPhone 17 Pro", "--json"]);
    assert_eq!(code, 0, "{stderr}");
    let steps = stderr
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(steps[0]["progress"]["stage"], "waiting");
    assert_eq!(steps[0]["progress"]["place"], 1);
    let result: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(result["state"], "held");
    // The first one has the plain name still.
    assert_eq!(result["name"], "iphone-17-pro-2");
    assert_eq!(
        result["returnCommand"],
        "tether-fleet return iphone-17-pro-2"
    );
    let start = result["connectedAt"].as_i64().unwrap();
    assert_eq!(result["endsAtLatest"], start + 7200);

    let which = machine.expect(&["return"], 2);
    assert!(which.contains("iphone-17-pro, iphone-17-pro-2"), "{which}");
    machine.expect(&["return", "--all"], 0);
    cancelled(&hub, 2);
}

#[test]
fn a_system_is_installed_only_when_asked_and_the_wait_for_it_is_one_line() {
    let (origin, hub) = lending();
    let machine = Machine::new(&origin);
    let words = [
        "borrow",
        "iPhone 17 Pro",
        "--os",
        "27.1",
        "--allow-download",
    ];
    let refused = machine.expect(&words, 10);
    assert!(refused.contains("--allow-download"), "{refused}");
    assert!(hub.lock().unwrap().creates.is_empty());

    let installs = |place: u64, state: &str| {
        json!({"status":"pending","queuePosition":place,"code":"component_installing",
            "download":{"platform":"ios","version":"27.1","state":state}})
    };
    {
        let mut hub = hub.lock().unwrap();
        hub.downloads = true;
        hub.line = [
            installs(2, "installing"),
            installs(1, "installing"),
            installs(1, "installed"),
            making("creating"),
        ]
        .into();
    }
    let (code, _, stderr) = machine.run(&words);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stderr.matches("A Mac installs iOS 27.1").count(), 1);
    assert!(!stderr.contains("In line"), "{stderr}");
    assert!(stderr.contains("Making iPhone 17 Pro"), "{stderr}");
    assert_eq!(
        hub.lock().unwrap().creates[0]["match"],
        json!({"device":"iPhone 17 Pro","os":"27.1","create":true,"allowDownload":true})
    );
    machine.expect(&["return"], 0);

    // One that failed says whose turn it is.
    let mut failed = installs(1, "failed");
    failed["status"] = json!("unavailable");
    failed["code"] = json!("insufficient_disk");
    hub.lock().unwrap().line = [installs(1, "installing"), failed].into();
    let said = machine.expect(&words, 10);
    assert!(said.contains("Its owner has to make room"), "{said}");
}

#[test]
fn a_shell_gets_only_the_variables() {
    let (origin, _hub) = lending();
    let machine = Machine::new(&origin);
    let (code, stdout, stderr) = machine.run(&["borrow", "iPhone", "--shell", "sh"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("export TETHER_FLEET_DEVICE='iphone'\n"));
    assert!(stdout.lines().all(|line| line.starts_with("export ")));
    assert!(stderr.contains("Holding "), "{stderr}");
    // The name in the variable is taken, so another device gets one of its own.
    let output = machine
        .fleet(&["borrow", "iPhone", "--json"])
        .env("TETHER_FLEET_DEVICE", "iphone")
        .output()
        .unwrap();
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["name"], "iphone-2");
}

#[test]
fn a_name_whose_hold_shows_as_ended_is_borrowed_again_while_its_holder_exits() {
    let (origin, _hub) = lending();
    let machine = Machine::new(&origin);
    machine.expect(&["borrow", "iPhone", "--name", "phone"], 0);
    for named in [true, false] {
        machine.expect(&["return", "phone"], 0);
        assert_eq!(machine.status("phone")["state"], "ended");
        // An exiting holder keeps its lock for a moment after it wrote down the end.
        let exiting = std::fs::File::open(machine.state().join("phone.lock")).unwrap();
        exiting.lock().unwrap();
        let exit = thread::spawn(move || {
            thread::sleep(Duration::from_millis(1500));
            drop(exiting);
        });
        let mut borrow = machine.fleet(&["borrow", "iPhone", "--json"]);
        if named {
            borrow.args(["--name", "phone"]);
        } else {
            borrow.env("TETHER_FLEET_DEVICE", "phone");
        }
        let (code, stdout, stderr) = output(borrow.output().unwrap());
        exit.join().unwrap();
        assert_eq!(code, 0, "{stderr}");
        let held: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(held["name"], "phone");
    }
}

#[test]
fn a_hub_that_restarts_gives_the_place_back_and_a_lost_place_is_a_new_one() {
    let (origin, hub) = lending();
    hub.lock().unwrap().line = [
        json!({"status":"pending","queuePosition":1}),
        json!({"http":404,"error":"No such booking."}),
        json!({"status":"pending","queuePosition":1}),
        json!({"status":"interrupted"}),
        json!({"status":"pending","queuePosition":1}),
        json!({"status":"expired","code":"client_gone"}),
    ]
    .into();
    let machine = Machine::new(&origin);
    let (code, _, stderr) = machine.run(&["borrow", "iPhone 17 Pro", "--name", "phone"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stderr.matches("with the place in line it had").count(), 2);
    assert_eq!(stderr.matches("Standing in line again").count(), 1);
    let hub = hub.lock().unwrap();
    assert_eq!(hub.creates.len(), 4);
    assert_eq!(hub.creates[0].get("follows"), None);
    assert_eq!(hub.creates[1]["follows"], hub.made[0]);
    assert_eq!(hub.creates[2]["follows"], hub.made[1]);
    assert_eq!(hub.creates[3].get("follows"), None);
    // The record names the booking that got the device.
    assert_eq!(machine.status("phone")["bookingId"], hub.made[3]);
}

#[test]
fn a_borrower_that_is_killed_while_it_waits_leaves_the_line() {
    for signal in ["-KILL", "-INT"] {
        let (origin, hub) = lending();
        hub.lock().unwrap().status = Some("pending".into());
        let machine = Machine::new(&origin);
        let mut waiting = machine
            .fleet(&["borrow", "iPhone 17 Pro"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        wait_until(Duration::from_secs(15), "the booking", || {
            hub.lock().unwrap().creates.len() == 1
        });
        Command::new("/bin/kill")
            .args([signal, &waiting.id().to_string()])
            .status()
            .unwrap();
        waiting.wait().unwrap();
        cancelled(&hub, 1);
        machine.wait_for("iphone-17-pro", "ended", Duration::from_secs(10));
        assert_eq!(hub.lock().unwrap().attaches, 0);
    }
}

#[test]
fn a_wait_ends_when_the_caller_set_an_end() {
    let (origin, hub) = lending();
    hub.lock().unwrap().status = Some("pending".into());
    let machine = Machine::new(&origin);
    let late = machine.expect(&["borrow", "iPhone 17 Pro", "--wait", "1s"], 11);
    assert!(late.contains("No device was free in time"), "{late}");
    cancelled(&hub, 1);
    assert_eq!(hub.lock().unwrap().creates[0]["untilMyTurn"], true);
}

#[test]
fn a_command_has_the_device_while_it_runs_and_answers_with_its_own_status() {
    let (origin, hub) = lending();
    let machine = Machine::new(&origin);
    let script =
        "echo \"$TETHER_FLEET_DEVICE $TETHER_PLATFORM ${TETHER_HUB_API_TOKEN:-none}\"; exit 7";
    let (code, stdout, stderr) = machine.run(&[
        "borrow",
        "Pixel 9",
        "--platform",
        "android",
        "--",
        "/bin/sh",
        "-c",
        script,
    ]);
    assert_eq!(code, 7, "{stderr}");
    assert_eq!(stdout, "pixel-9 android none\n");
    assert!(stderr.contains("yours while the command runs"), "{stderr}");
    assert_eq!(machine.status("pixel-9")["state"], "ended");
    let hub = hub.lock().unwrap();
    assert_eq!(hub.cancels, 1);
    assert!(hub.tools.contains(&"disconnect_device".to_owned()));
}

#[test]
fn a_command_is_stopped_when_the_hold_ends_first() {
    let (origin, hub) = lending();
    let machine = Machine::new(&origin);
    let running = machine
        .fleet(&["borrow", "iPhone", "--", "/bin/sh", "-c", "sleep 60"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    machine_holds(&machine, "iphone");
    {
        let mut hub = hub.lock().unwrap();
        hub.status = Some("expired".into());
        hub.hang_up = true;
    }
    let start = Instant::now();
    let (code, _, stderr) = output(running.wait_with_output().unwrap());
    assert_eq!(code, 12, "{stderr}");
    assert!(stderr.contains("The hold ended while"), "{stderr}");
    assert!(start.elapsed() < Duration::from_secs(40));
}

/// Waits until the holder of `name` has its device.
fn machine_holds(machine: &Machine, name: &str) {
    wait_until(Duration::from_secs(15), "the hold", || {
        let (code, stdout, _) = machine.run(&["device", "status", name, "--json"]);
        code == 0 && serde_json::from_str::<Value>(&stdout).unwrap()["state"] == "held"
    });
}

#[test]
fn what_cannot_be_borrowed_is_refused_at_once_with_the_hubs_reason() {
    let (origin, hub) = lending();
    let sentence = "No Mac here knows that model. The nearest are iPhone 17 and iPhone 17 Pro.";
    let refusal = json!({"http":400,"error":sentence,"code":"unknown_model","retryable":false});
    let none = json!({"http":404,"error":"No such booking."});
    hub.lock().unwrap().line = [refusal, none].into();
    let machine = Machine::new(&origin);
    let refused = machine.expect(&["borrow", "iPhone 71"], 10);
    assert!(refused.contains("nearest"), "{refused}");

    // A device that is not free without waiting.
    hub.lock().unwrap().line = [json!({"status":"expired","code":"queue_expired"})].into();
    machine.expect(&["borrow", "iPhone 17 Pro", "--no-wait"], 11);

    for wrong in [
        &["borrow"][..],
        &["borrow", "iPhone", "--wait", "soon"],
        &["borrow", "iPhone", "--wait", "5m", "--no-wait"],
        &["borrow", "iPhone", "--keep-for", "13h"],
        &["borrow", "iPhone", "--os", "new"],
        &["borrow", "iPhone", "--allow-download"],
        &["borrow", "iPhone", "--shell", "sh", "--", "true"],
        &["borrow", "iPhone", "--"],
        &["return", "a", "b"],
    ] {
        machine.expect(wrong, 2);
    }
    assert_eq!(hub.lock().unwrap().creates.len(), 1);
}

#[test]
fn a_hub_from_before_is_not_asked_for_what_it_would_misread() {
    let (origin, hub) = start_hub();
    let machine = Machine::new(&origin);
    for books in [false, true] {
        hub.lock().unwrap().books = books;
        let refused = machine.expect(&["borrow", "iPhone 17 Pro"], 10);
        assert!(refused.contains("Update the hub"), "{refused}");
    }
    assert!(hub.lock().unwrap().creates.is_empty());
}

/// An agent's connection to `tether-fleet mcp`, which ends with it.
struct Agent {
    server: std::process::Child,
    lines: std::io::BufReader<std::process::ChildStdout>,
    asked: u64,
    /// What the server said about its progress, in order.
    progress: Vec<String>,
}

impl Agent {
    fn start(machine: &Machine) -> Self {
        Self::with_options(machine, &[])
    }

    fn with_options(machine: &Machine, extra: &[&str]) -> Self {
        let mut server = machine
            .fleet(&["mcp", "--allow-devices"])
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let lines = std::io::BufReader::new(server.stdout.take().unwrap());
        let mut agent = Self {
            server,
            lines,
            asked: 0,
            progress: Vec::new(),
        };
        agent.ask(
            "initialize",
            json!({"protocolVersion":"2025-06-18","capabilities":{},
                "clientInfo":{"name":"test","version":"1"}}),
        );
        agent.send(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        agent
    }

    fn send(&mut self, message: &Value) {
        use std::io::Write;
        let input = self.server.stdin.as_mut().unwrap();
        writeln!(input, "{message}").unwrap();
    }

    fn ask(&mut self, method: &str, mut params: Value) -> Value {
        use std::io::BufRead;
        self.asked += 1;
        params["_meta"] = json!({"progressToken": self.asked});
        self.send(&json!({"jsonrpc":"2.0","id":self.asked,"method":method,"params":params}));
        loop {
            let mut line = String::new();
            assert!(self.lines.read_line(&mut line).unwrap() > 0, "it ended");
            let answer: Value = serde_json::from_str(&line).unwrap();
            if answer["method"] == "notifications/progress" {
                let message = answer["params"]["message"].as_str().unwrap_or_default();
                self.progress.push(message.to_owned());
            } else if answer["id"] == self.asked {
                return answer;
            }
        }
    }

    /// Calls `connect_device`. The first is whether it answered with an error.
    fn connect(&mut self, arguments: Value) -> (bool, Value) {
        let answer = self.ask(
            "tools/call",
            json!({"name":"connect_device","arguments":arguments}),
        );
        let result = &answer["result"];
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        (
            result["isError"] == true || !answer["error"].is_null(),
            serde_json::from_str(text).unwrap_or_else(|_| json!(text)),
        )
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

#[test]
fn an_agent_gets_a_started_device_by_its_name() {
    let (origin, hub) = lending();
    let machine = Machine::new(&origin);
    let mut agent = Agent::start(&machine);
    let (failed, device) = agent.connect(json!({"device":"iPhone 17 Pro","os":"27.1"}));
    assert!(!failed, "{device}");
    assert_eq!(
        (&device["held"], &device["booted"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(device["sessionId"], session('A'));
    let hub = hub.lock().unwrap();
    assert_eq!(
        hub.creates[0]["match"],
        json!({"device":"iPhone 17 Pro","os":"27.1","create":true})
    );
    assert_eq!(hub.creates[0]["untilMyTurn"], true);
    assert!(hub.tools.contains(&"boot_device".to_owned()));
}

#[test]
fn an_agent_waits_in_line_over_several_calls_with_one_booking() {
    let (origin, hub) = lending();
    hub.lock().unwrap().status = Some("pending".into());
    let machine = Machine::new(&origin);
    let mut agent = Agent::start(&machine);
    let wanted = json!({"device":"iPhone 17 Pro","waitSeconds":2});
    let (failed, waiting) = agent.connect(wanted.clone());
    assert!(!failed, "{waiting}");
    assert_eq!(waiting["held"], false);
    assert_eq!(waiting["stage"], "waiting");
    let booking = waiting["bookingId"].as_str().unwrap().to_owned();
    assert_eq!(hub.lock().unwrap().made, std::slice::from_ref(&booking));
    assert_eq!(agent.progress, ["Waiting for a device."]);

    // The same call and its booking both go on. A slip costs nothing.
    let (_, again) = agent.connect(wanted);
    assert_eq!(again["bookingId"], booking);
    let (failed, _) = agent.connect(json!({"bookingId":booking,"os":"26"}));
    assert!(failed);
    let (failed, _) = agent.connect(json!({"device":"iPhone 17 Pro","waitSeconds":600}));
    assert!(failed);
    let (_, again) = agent.connect(json!({"bookingId":booking,"waitSeconds":1}));
    assert_eq!(again["bookingId"], booking);
    {
        let hub = hub.lock().unwrap();
        assert_eq!((hub.creates.len(), hub.cancels), (1, 0));
    }

    // The device comes between two calls, and is held until the next.
    hub.lock().unwrap().status = None;
    wait_until(Duration::from_secs(15), "the device", || {
        hub.lock().unwrap().tools.contains(&"boot_device".into())
    });
    let (failed, device) = agent.connect(json!({"bookingId":booking}));
    assert!(!failed, "{device}");
    assert_eq!(device["held"], true);
    assert_eq!(device["bookingId"], booking);
    assert_eq!(hub.lock().unwrap().attaches, 1);
}

/// A malformed replacement must not consume the existing booking or attach another.
fn keep_the_place(wrong: &[Value]) {
    let (origin, hub) = lending();
    hub.lock().unwrap().status = Some("pending".into());
    let machine = Machine::new(&origin);
    let mut agent = Agent::with_options(&machine, &["--allow-installs"]);
    let (failed, waiting) = agent.connect(json!({"device":"iPhone 17 Pro","waitSeconds":1}));
    assert!(!failed && waiting["held"] == false, "{waiting}");
    let booking = waiting["bookingId"].as_str().unwrap();
    for args in wrong {
        let (failed, answer) = agent.connect(args.clone());
        assert!(failed, "{args}: {answer}");
        let hub = hub.lock().unwrap();
        assert_eq!(
            (hub.creates.len(), hub.cancels, hub.attaches),
            (1, 0, 0),
            "{args}"
        );
    }
    let (failed, again) = agent.connect(json!({"bookingId":booking,"waitSeconds":1}));
    assert!(!failed && again["bookingId"] == booking, "{again}");

    // A valid direct claim still gives up the queued request exactly once.
    let (failed, held) =
        agent.connect(json!({"sessionId":session('A'),"revision":revision(),"typing":"keys"}));
    assert!(!failed && held["sessionId"] == session('A'), "{held}");
    let hub = hub.lock().unwrap();
    assert_eq!((hub.creates.len(), hub.cancels, hub.attaches), (1, 1, 1));
}

#[test]
fn a_bad_pin_does_not_cost_an_agent_its_place_in_line() {
    keep_the_place(&[
        json!({"sessionId":session('A'),"revision":"typo"}),
        json!({"sessionId":session('A'),"revision":revision(),"bookingId":"typo"}),
        json!({"sessionId":session('A'),"revision":revision(),"waitSeconds":1,
            "alternatives":[{"sessionId":session('A'),"revision":revision()}]}),
        json!({"sessionId":session('A'),"revision":revision(),"typing":"typo"}),
        json!({"sessionId":session('A'),"revision":revision(),"capture":"yes"}),
        json!({"sessionId":session('A'),"revision":revision(),"metadata":[]}),
        json!({"sessionId":session('A'),"reset":true,"capture":true,"buildId":7}),
    ]);
}

#[test]
fn a_bad_apk_request_does_not_cost_an_agent_its_place_in_line() {
    keep_the_place(&[
        json!({"match":{"platform":"android"},"installUrl":"https://127.0.0.1/app.apk","installSha256":"typo"}),
        json!({"sessionId":session('A'),"revision":revision(),"installUrl":"file:///app.apk"}),
        json!({"sessionId":session('A'),"revision":revision(),"installUrl":7}),
        json!({"sessionId":session('A'),"revision":revision(),"installUrl":"https://127.0.0.1/app.apk","installSha256":false}),
    ]);
}

#[test]
fn an_agent_that_asks_for_something_else_leaves_the_line() {
    let (origin, hub) = lending();
    hub.lock().unwrap().status = Some("pending".into());
    let machine = Machine::new(&origin);
    let mut agent = Agent::start(&machine);
    let (_, first) = agent.connect(json!({"device":"iPhone 17 Pro","waitSeconds":1}));
    let (_, second) = agent.connect(json!({"device":"Pixel 9","waitSeconds":1}));
    assert_eq!(second["held"], false, "{second}");
    assert_ne!(first["bookingId"], second["bookingId"]);
    let hub = hub.lock().unwrap();
    assert_eq!((hub.creates.len(), hub.cancels), (2, 1));
}

#[test]
fn an_agent_on_a_hub_from_before_is_told_to_update_it() {
    let (origin, hub) = start_hub();
    hub.lock().unwrap().books = true;
    let machine = Machine::new(&origin);
    let mut agent = Agent::start(&machine);
    let (failed, refused) = agent.connect(json!({"device":"iPhone 17 Pro"}));
    assert!(failed);
    assert!(refused.to_string().contains("Update the hub"), "{refused}");
    assert!(hub.lock().unwrap().creates.is_empty());
}
