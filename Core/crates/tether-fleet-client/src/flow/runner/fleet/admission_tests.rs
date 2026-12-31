use super::*;
use crate::{flow, spec};
use std::net::TcpListener;
use tether_hub_link::{WsByteStream, agent};

#[derive(Clone, Copy)]
enum Scenario {
    LateReady,
    SlowCheck,
    SlowBoot,
    NoWait,
}

// Exercise a real first claim over loopback, including acknowledgement
// of disconnect when the client has already received a grant.
fn pinned(scenario: Scenario) -> (Result<(), &'static str>, Vec<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let id = "a".repeat(43);
    let args = [
        "run".into(),
        "--hub".into(),
        format!("http://{}", listener.local_addr().unwrap()),
        "--session".into(),
        id.clone(),
        "--admission-timeout".into(),
        if matches!(scenario, Scenario::NoWait) {
            "0"
        } else {
            "1"
        }
        .into(),
    ];
    let options = flow::OPTIONS.iter().collect::<Vec<_>>();
    let parsed = spec::parse(&args, &options).unwrap();
    let fleet = Fleet::prepare(&parsed, Some("test-device"), None)
        .unwrap()
        .unwrap();
    let mut selection = Selection {
        chooses_tier: false,
        host: "local".into(),
        alternatives: vec![],
        revision: None,
        baseline: None,
        start_seconds: 360,
        row: Row {
            id,
            name: "Phone".into(),
            platform: "android".into(),
            kind: "emulator".into(),
            os: "15".into(),
            state: if matches!(scenario, Scenario::LateReady) {
                "booted"
            } else {
                "shutdown"
            }
            .into(),
            reason: None,
        },
    };
    const DELAY: Duration = Duration::from_millis(1250);
    let server = std::thread::spawn(move || {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            timeout(Duration::from_secs(6), async {
                let (socket, _) = listener.accept().await.unwrap();
                let ws = tokio_tungstenite::accept_async(socket).await.unwrap();
                let mut stream = WsByteStream::new(ws);
                if matches!(scenario, Scenario::LateReady) {
                    tokio::time::sleep(DELAY).await;
                    // The client should already have stopped waiting.
                    let _ = agent::send(&mut stream, &Reply::Ready, agent::MAX_REPLY).await;
                } else {
                    agent::send(&mut stream, &Reply::Ready, agent::MAX_REPLY)
                        .await
                        .unwrap();
                }
                let mut actions = Vec::new();
                while let Ok(cmd) = agent::receive::<Request>(&mut stream, agent::MAX_REQUEST).await
                {
                    actions.push(cmd.tool.clone());
                    let reply = match cmd.tool.as_str() {
                        "boot_device" if matches!(scenario, Scenario::SlowBoot) => {
                            tokio::time::sleep(DELAY).await;
                            Reply::Done {
                                text: "booted".into(),
                            }
                        }
                        "boot_device" => Reply::Waiting {
                            reason: agent::Admission::Capacity,
                        },
                        "disconnect_device" => Reply::Released,
                        other => panic!("unexpected request {other}"),
                    };
                    agent::send(&mut stream, &reply, agent::MAX_REPLY)
                        .await
                        .unwrap();
                    if matches!(reply, Reply::Released) {
                        break;
                    }
                }
                actions
            })
            .await
            .unwrap()
        })
    });
    let result = Device::hold(
        &fleet,
        &mut selection,
        None,
        "Pinned",
        &CancellationToken::new(),
        |_| {
            if matches!(scenario, Scenario::SlowCheck) {
                std::thread::sleep(DELAY);
            }
            Ok(())
        },
        || panic!("issued boot lost its reply"),
    )
    .map(|grant| drop(grant.expect("worker did not drain")));
    (result, server.join().unwrap())
}

#[test]
fn first_claim_stops_waiting_before_late_ready() {
    let (result, actions) = pinned(Scenario::LateReady);
    assert_eq!(result, Err(EXPIRED));
    assert!(actions.is_empty());
}

#[test]
fn first_preboot_check_cannot_authorize_a_late_boot() {
    let (result, actions) = pinned(Scenario::SlowCheck);
    assert_eq!(result, Err(EXPIRED));
    assert_eq!(actions, ["disconnect_device"]);
}

#[test]
fn admission_does_not_interrupt_a_dispatched_boot() {
    let (result, actions) = pinned(Scenario::SlowBoot);
    assert_eq!(result, Ok(()));
    assert_eq!(actions, ["boot_device", "disconnect_device"]);
}

#[test]
fn zero_budget_permits_one_attempt_without_replay() {
    let (result, actions) = pinned(Scenario::NoWait);
    assert_eq!(result, Err(EXPIRED));
    assert_eq!(actions, ["boot_device", "disconnect_device"]);
}

#[test]
fn a_refused_install_names_the_option_or_setting_that_allows_it() {
    let failed = |message: &str| Reply::Failed {
        message: message.into(),
    };
    assert_eq!(
        install_problem(&Reply::Done {
            text: "Build installed.".into()
        }),
        None
    );
    let approval = install_problem(&failed(agent::INSTALL_NEEDS_APPROVAL)).unwrap();
    assert!(approval.contains("--allow install_app") && approval.contains("--detached"));
    assert!(approval.contains("approve the install in Tether"));
    let worker = install_problem(&failed(agent::INSTALL_NOT_ALLOWED)).unwrap();
    assert!(worker.contains("`install_app` in `limits.approve`"));
    let declined = install_problem(&failed(agent::INSTALL_DECLINED)).unwrap();
    assert!(declined.contains("declined"));
    let full = install_problem(&failed(agent::INSUFFICIENT_DISK)).unwrap();
    assert!(full.contains("disk space") && full.contains("did not install"));
    // An older Mac's general answer, or anything else, still says where installs are allowed.
    for other in [
        "Install failed. Check the build, device and approval on the Mac.",
        "private-response",
    ] {
        let problem = install_problem(&failed(other)).unwrap();
        assert!(problem.contains("--allow install_app") && !problem.contains("private"));
    }
}
