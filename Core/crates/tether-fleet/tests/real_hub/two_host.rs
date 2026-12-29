//! Two independent, synthetic providers. The hub, connectors, dashboard routes, Node client and
//! MCP program are real. Gates on the providers let the driver stop at a particular operation.

use super::*;
use tether_core::accessibility::pixels::Pixels;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, oneshot};

#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Counts {
    attempts: u32,
    claims: u32,
    held: bool,
    taps: u32,
    edited: bool,
    frames: u32,
    releases: u32,
    cleaning: bool,
    quarantined: bool,
    cleanups: u32,
    late_discarded: bool,
}

impl Counts {
    fn replace(&mut self) {
        assert!(!self.held);
        self.edited = false;
        self.cleanups += 1;
        self.quarantined = false;
        self.cleaning = false;
    }
}

#[derive(Clone, Default)]
struct Host {
    disposable: bool,
    counts: Arc<Mutex<Counts>>,
    grant: Arc<Notify>,
    cleanup: Arc<Notify>,
    late: Arc<Notify>,
}

impl Host {
    fn snapshot(&self) -> Counts {
        self.counts.lock().unwrap().clone()
    }

    fn connect(&self, fleet: &Fleet, token: &str, page: SocketAddr) -> Connector {
        let mut config = ConnectorConfig::new(fleet.origin(), token, page);
        config.sessions = true;
        config.load_source = None;
        config.device_poll_interval = Some(Duration::from_millis(50));
        Connector::start(config, Arc::new(self.clone())).unwrap()
    }

    fn device_id(&self, state: &Counts) -> String {
        format!(
            "00000000-0000-0000-0000-00000000{}{:03}",
            if self.disposable { 'A' } else { 'B' },
            state.cleanups
        )
    }
}

#[async_trait]
impl HostActions for Host {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err("Pairing is disabled on the synthetic hosts.".into())
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        let state = self.snapshot();
        if state.cleaning || state.quarantined {
            return Vec::new();
        }
        let mut device = StandInMac::default().devices().await.pop().unwrap();
        device.id = self.device_id(&state);
        device.name = if self.disposable { "Guest" } else { "Studio" }.into();
        device.model = Some(device.name.clone());
        device.capabilities = vec!["ui_tree".into(), "touch".into()].into();
        vec![device]
    }

    fn allows_agents(&self) -> bool {
        true
    }

    fn agents_only(&self) -> bool {
        self.disposable
    }

    fn single_use(&self) -> bool {
        self.disposable
    }

    fn agent(
        &self,
        id: String,
        _: tether_hub_link::watch::FrameSize,
    ) -> Option<Arc<dyn DeviceAgent>> {
        Some(Arc::new(Lease {
            host: self.clone(),
            id,
            mine: AtomicBool::new(false),
        }))
    }
}

struct Lease {
    host: Host,
    id: String,
    mine: AtomicBool,
}

#[async_trait]
impl DeviceAgent for Lease {
    async fn claim(&self) -> Result<(), agent::ClaimError> {
        let first = {
            let mut state = self.host.counts.lock().unwrap();
            state.attempts += 1;
            if state.held
                || state.cleaning
                || state.quarantined
                || self.id != self.host.device_id(&state)
            {
                return Err("This guest is not available.".into());
            }
            state.claims += 1;
            state.held = true;
            self.mine.store(true, Ordering::SeqCst);
            state.claims == 1
        };
        if self.host.disposable && first {
            self.host.grant.notified().await;
        }
        Ok(())
    }

    async fn renew(&self) -> bool {
        self.mine.load(Ordering::SeqCst)
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        self.host.counts.lock().unwrap().frames += 1;
        Some(
            Pixels {
                width: 1,
                height: 1,
                rgb: vec![32, 96, 255],
            }
            .to_png(),
        )
    }

    async fn call(&self, request: Request, _: CancellationToken) -> Reply {
        if request.tool == "query_ui_tree" {
            let state = self.host.snapshot();
            return Reply::Done {
                text: json!({"edited": state.edited, "generation": state.cleanups}).to_string(),
            };
        }
        assert_eq!(request.tool, "tap");
        let second = {
            let mut state = self.host.counts.lock().unwrap();
            state.taps += 1;
            state.edited = true;
            state.taps == 2
        };
        if self.host.disposable && second {
            // The synthetic device can finish even after its circuit disappears. Release its
            // reply only once its replacement has a new holder, and count the discarded reply.
            let (send, receive) = oneshot::channel();
            let host = self.host.clone();
            tokio::spawn(async move {
                host.late.notified().await;
                let old = Reply::Done {
                    text: "Previous guest".into(),
                };
                host.counts.lock().unwrap().late_discarded = send.send(old).is_err();
            });
            return receive.await.unwrap();
        }
        Reply::Done {
            text: "Tapped.".into(),
        }
    }

    async fn install(&self, _: &agent::build::Staged, _: CancellationToken) -> Reply {
        Reply::Failed {
            message: "The synthetic hosts do not install builds.".into(),
        }
    }

    async fn release(&self) {
        if !self.mine.swap(false, Ordering::SeqCst) {
            return;
        }
        let first = {
            let mut state = self.host.counts.lock().unwrap();
            state.held = false;
            state.releases += 1;
            if !self.host.disposable {
                return;
            }
            if state.releases == 2 {
                // Simulate deletion failing after the host went away.
                state.quarantined = true;
                return;
            }
            state.cleaning = true;
            state.releases == 1
        };
        if first {
            self.host.cleanup.notified().await;
        }
        self.host.counts.lock().unwrap().replace();
    }
}

#[test]
fn two_hosts_contend_and_recover() {
    let node = std::env::var_os("TETHER_TEST_NODE").unwrap_or_else(|| "node".into());
    // Resolve the executable before isolating the driver from HOME and PATH.
    let executable = Command::new(node)
        .args([
            "--input-type=module",
            "-e",
            "if (process.features.typescript && typeof import.meta.main === 'boolean') process.stdout.write(process.execPath)",
        ])
        .output()
        .ok()
        .filter(|result| result.status.success())
        .and_then(|result| String::from_utf8(result.stdout).ok())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let Some(node) = executable else {
        assert!(
            std::env::var_os("TETHER_TEST_NODE").is_none(),
            "TETHER_TEST_NODE needs TypeScript and import.meta.main support"
        );
        println!("Two-host simulation skipped. Set TETHER_TEST_NODE to Node 22.18 or newer.");
        return;
    };
    let fleet = Fleet::start();
    let studio = fleet.token("Developer", true);
    let home = tempfile::tempdir().unwrap();
    // Only synthetic credentials created here go over the private pipe. Never consult a user's
    // environment, profile, device selection or existing hub.
    let start = json!({
        "mode": "simulation",
        "origin": fleet.origin(),
        "mcp": env!("CARGO_BIN_EXE_tether-fleet"),
        "cookie": fleet.cookie,
        "interactive": fleet.token("Interactive", false),
        "ci": fleet.token("CI", false),
        "human": fleet.token("Member", false),
        "tokenId": fleet.token_id("Member"),
    });
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../Scripts/fixtures/fleet-two-host.mjs");
    let test = async {
        let guest = Host {
            disposable: true,
            ..Host::default()
        };
        let shared = Host::default();
        let guest_page = fleet._page.local_addr().unwrap();
        let other_page = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut primary = Some(guest.connect(&fleet, &fleet.host_token, guest_page));
        let neighbor = shared.connect(&fleet, &studio, other_page.local_addr().unwrap());
        let mut driver = tokio::process::Command::new(node)
            .arg(script)
            .arg("--simulation")
            .env_clear()
            .current_dir(home.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut pipe = driver.stdin.take().unwrap();
        let mut lines = BufReader::new(driver.stdout.take().unwrap()).lines();
        pipe.write_all(format!("{start}\n").as_bytes())
            .await
            .unwrap();
        let mut report = None;
        while let Some(command) = lines.next_line().await.unwrap() {
            match command.as_str() {
                "snapshot" => {}
                "grant" => guest.grant.notify_one(),
                "cleanup" => guest.cleanup.notify_one(),
                "lose" => primary.take().unwrap().stop().await,
                "reconnect" => {
                    assert!(primary.is_none());
                    primary = Some(guest.connect(&fleet, &fleet.host_token, guest_page));
                }
                "repair" => {
                    let mut state = guest.counts.lock().unwrap();
                    assert!(state.quarantined);
                    state.replace();
                    primary.as_ref().unwrap().devices_changed();
                }
                "late" => guest.late.notify_one(),
                _ => {
                    report =
                        Some(serde_json::from_str::<Value>(&command).expect("unexpected command"));
                    break;
                }
            }
            let snapshot = json!({
                "guest":guest.snapshot(), "shared":shared.snapshot(),
                "connected":primary.as_ref().is_some_and(|link| matches!(link.status(), LinkStatus::Connected { .. })),
            });
            pipe.write_all(format!("{snapshot}\n").as_bytes())
                .await
                .unwrap();
        }
        drop(pipe);
        assert!(
            driver.wait().await.unwrap().success(),
            "two-host driver failed"
        );
        primary.unwrap().stop().await;
        neighbor.stop().await;
        let report = report.unwrap();
        assert_eq!(report["simulation"], true);
        assert_eq!(report["clientsExited"], true);
        println!("Two-host simulation {report}");
    };
    fleet.runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(120), test)
            .await
            .expect("two-host simulation timeout");
    });
}
