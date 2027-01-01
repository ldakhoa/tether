//! Taking a local emulator offline for a flow, against a session that keeps its airplane mode.

use std::os::unix::net::UnixStream;
use std::sync::Arc;

use serde_json::Map;

use super::*;
use crate::session::{Failure, LocalSession, exit};

const EMULATOR: &str = "emulator-5554";

/// The machine's Tether with one device, through however many sessions.
struct Machine {
    kind: &'static str,
    airplane: Option<bool>,
    /// Someone ends airplane mode on the emulator at this step.
    returns_with: Option<&'static str>,
    /// Sessions opened so far. Those before `alive` answer nothing any more.
    opened: usize,
    alive: usize,
    calls: Vec<String>,
}

struct Open {
    machine: Arc<Mutex<Machine>>,
    number: usize,
    socket: UnixStream,
}

fn machine(kind: &'static str, airplane: Option<bool>) -> Arc<Mutex<Machine>> {
    Arc::new(Mutex::new(Machine {
        kind,
        airplane,
        returns_with: None,
        opened: 0,
        alive: 0,
        calls: Vec::new(),
    }))
}

fn connector(machine: &Arc<Mutex<Machine>>) -> Connector {
    let machine = machine.clone();
    Arc::new(move |_: Mode| -> Result<Session, Failure> {
        let mut state = machine.lock().unwrap();
        state.opened += 1;
        Ok(Box::new(Open {
            number: state.opened,
            machine: machine.clone(),
            socket: UnixStream::pair().unwrap().0,
        }))
    })
}

impl LocalSession for Open {
    fn require(&self, _: &str) -> Result<(), Failure> {
        Ok(())
    }

    fn call(&mut self, name: &str, arguments: Map<String, Value>) -> Result<Value, Failure> {
        let mut state = self.machine.lock().unwrap();
        if self.number < state.alive {
            return Err(Failure::new(exit::UNREACHABLE, "The connection ended."));
        }
        if state.returns_with == Some(name) {
            state.airplane = Some(false);
        }
        let text = match name {
            "list_devices" => format!(
                "id | name | kind | platform | os | state\n{EMULATOR} | Test Pixel | {} | android | 16 | booted",
                state.kind
            ),
            "get_device_settings" => {
                let value = state.airplane.map(|on| if on { "on" } else { "off" });
                json!({
                    "settings":{"airplane_mode":{"supported":value.is_some(),"value":value}},
                    "wifiOnInAirplaneMode":false
                })
                .to_string()
            }
            "set_device_setting" => {
                assert_eq!(arguments["setting"], "airplane_mode");
                assert_eq!(arguments["device"], EMULATOR);
                let on = arguments["value"].as_bool().unwrap();
                state.airplane = Some(on);
                state.calls.push(format!("offline {on}"));
                "Done.".into()
            }
            "describe_ui" => json!({"screen":{"width":300,"height":500},"elements":[]}).to_string(),
            other => {
                state.calls.push(other.into());
                "Done.".into()
            }
        };
        Ok(json!({"content":[{"type":"text","text":text}]}))
    }

    fn hang_up_handle(&self) -> Option<UnixStream> {
        self.socket.try_clone().ok()
    }
}

fn flow(steps: &str) -> Flow {
    Flow::parse(
        "offline.yaml",
        &format!("steps: [{steps}]"),
        &Bindings::new(),
    )
    .unwrap()
}

/// `flow run` for these flows on the machine's device.
fn run(machine: &Arc<Mutex<Machine>>, flows: &[Flow], stop: Option<&CancellationToken>) -> Value {
    let artifacts = tempfile::tempdir().unwrap();
    let globals = Globals {
        local: Some(connector(machine)),
        ..Globals::default()
    };
    let mut cases: Vec<_> = flows.iter().map(Case::new).collect();
    let options = Options {
        retries: 0,
        within: Duration::from_millis(50),
        private: true,
        typing: None,
        secrets: &Bindings::new(),
        artifacts: artifacts.path(),
        devices: &[],
        each_device: false,
        exact_devices: false,
        stop,
    };
    execute(
        flows,
        &mut cases,
        &globals,
        options,
        &mut Recording::default(),
    );
    json!(cases)
}

#[test]
fn a_local_emulator_goes_offline_and_is_online_again_after_every_flow() {
    let machine = machine("emulator", Some(false));
    let flows = [
        flow("{network: offline}, back, {network: online}, back"),
        flow("{network: offline}, back"),
        flow("{network: offline}, {visible: {id: missing, within: 0.05}}"),
        flow("back"),
    ];
    let cases = run(&machine, &flows, None);
    let state = machine.lock().unwrap();
    assert_eq!(
        [0, 1, 2, 3].map(|index| cases[index]["status"].as_str().unwrap()),
        ["passed", "passed", "failed", "passed"],
        "{cases}"
    );
    // The flow's own failure stays the reason.
    assert_eq!(cases[2]["problem"]["kind"], "product");
    assert_eq!(state.airplane, Some(false));
    assert_eq!(
        state.calls,
        [
            "offline true",
            "go_back",
            "offline false",
            "go_back",
            "offline true",
            "go_back",
            "offline false",
            "offline true",
            "offline false",
            "go_back",
        ]
    );
}

#[test]
fn a_local_device_that_cannot_go_offline_runs_no_step() {
    for (kind, airplane) in [
        ("simulator", Some(false)),
        ("physical", Some(false)),
        ("emulator", None),
        // A person's own airplane mode is not ended.
        ("emulator", Some(true)),
    ] {
        let machine = machine(kind, airplane);
        let flows = [flow("back"), flow("back, {network: offline}")];
        let cases = run(&machine, &flows, None);
        for index in 0..2 {
            assert_eq!(cases[index]["problem"]["message"], LOCAL_NETWORK, "{kind}");
        }
        let state = machine.lock().unwrap();
        assert!(state.calls.is_empty(), "{:?}", state.calls);
        assert_eq!(state.airplane, airplane);
    }
}

#[test]
fn an_emulator_that_came_back_during_the_flow_fails_it() {
    for end in ["back", "back, {network: online}"] {
        let machine = machine("emulator", Some(false));
        machine.lock().unwrap().returns_with = Some("go_back");
        let flows = [flow(&format!("{{network: offline}}, {end}")), flow("back")];
        let cases = run(&machine, &flows, None);
        let problem = &cases[0]["problem"];
        assert_eq!(problem["kind"], "environment");
        let message = problem["message"].as_str().unwrap();
        assert!(message.ends_with(LOCAL_INTERRUPTED), "{message}");
        // It is online, so the next flow runs.
        assert_eq!(cases[1]["status"], "passed", "{cases}");
    }
}

#[test]
fn an_interrupted_run_brings_the_emulator_back_before_it_ends() {
    let machine = machine("emulator", Some(false));
    let stop = CancellationToken::new();
    let flows = [flow(
        "{network: offline}, {visible: {id: missing, within: 60}}",
    )];
    let cancel = stop.clone();
    let watched = machine.clone();
    let person = std::thread::spawn(move || {
        while watched.lock().unwrap().airplane != Some(true) {
            std::thread::sleep(Duration::from_millis(5));
        }
        cancel.cancel();
    });
    let cases = run(&machine, &flows, Some(&stop));
    person.join().unwrap();
    assert_eq!(cases[0]["status"], "failed");
    let state = machine.lock().unwrap();
    assert_eq!(state.airplane, Some(false));
    assert_eq!(state.calls, ["offline true", "offline false"]);
}

/// Cancelling an agent's replay closes its session, so another one brings the device back.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_replay_brings_the_emulator_back_over_a_new_session() {
    let machine = machine("emulator", Some(false));
    let connect = connector(&machine);
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let work = tokio::task::spawn_blocking(move || {
        let flow = flow("{network: offline}, {visible: {id: missing, within: 60}}");
        replay(&flow, EMULATOR, &connect, &stop, None).unwrap()
    });
    while machine.lock().unwrap().airplane != Some(true) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    machine.lock().unwrap().alive = 2;
    cancel.cancel();
    let case = work.await.unwrap();
    assert!(case.problem.is_some());
    let state = machine.lock().unwrap();
    assert_eq!((state.opened, state.airplane), (2, Some(false)));
}
