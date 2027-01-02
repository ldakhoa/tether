use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use http::StatusCode;
use serde_json::{Map, Value, json};
use tether_hub_link::agent::{self, DeviceAgent, MAX_REPLY, MAX_REQUEST, Reply, Request};
use tether_hub_link::dial::Dialer;
use tether_hub_link::lease::Feature;
use tether_hub_link::lease::scope::LeaseConfig;
use tether_hub_link::lease::server::LeaseDevice;
use tether_hub_link::protocol::RuntimeInventory;
use tether_hub_link::{DeviceSummary, HostActions, HubAddress, MemberRef, WsByteStream};
use tokio::io::AsyncWriteExt;
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use super::support::{Fleet, PageServer, StandIn, eventually};
use super::{add, admin, apk, colleague, ok, send, watch_message};

#[path = "devices/administration.rs"]
mod administration;
#[path = "devices/admission.rs"]
mod admission;
#[path = "devices/away.rs"]
mod away;
#[path = "devices/borrowing.rs"]
mod borrowing;
#[path = "devices/choices.rs"]
mod choices;
#[path = "devices/creating.rs"]
mod creating;
#[path = "devices/downloading.rs"]
mod downloading;
#[path = "devices/evidence.rs"]
mod evidence;
#[path = "devices/launch_defaults.rs"]
mod launch_defaults;
#[path = "devices/learning.rs"]
mod learning;
#[path = "devices/many.rs"]
mod many;
#[path = "devices/overview.rs"]
mod overview;
#[path = "devices/page_administration.rs"]
mod page_administration;
#[path = "devices/phones.rs"]
mod phones;
#[path = "devices/preparation.rs"]
mod preparation;
#[path = "devices/previews.rs"]
mod previews;
#[path = "devices/refusals.rs"]
mod refusals;
#[path = "devices/replacement.rs"]
mod replacement;
#[path = "devices/restart.rs"]
mod restart;
#[path = "devices/retention.rs"]
mod retention;
#[path = "devices/saving.rs"]
mod saving;
#[path = "devices/sessions.rs"]
mod sessions;
#[path = "devices/statement.rs"]
mod statement;
#[path = "devices/traits.rs"]
mod traits;
#[path = "devices/waiting.rs"]
mod waiting;

#[derive(Clone, Default)]
struct TestMac {
    dedicated: bool,
    disposable_android: bool,
    preparation: Option<tether_hub_link::protocol::WorkerPreparation>,
    /// What the host says the emulator of a disposable worker can do.
    android_capabilities: Vec<String>,
    twins: bool,
    withdraw_logs: Arc<AtomicBool>,
    /// Set while the simulator does not run.
    stopped: Arc<AtomicBool>,
    replaced: Arc<AtomicBool>,
    stall_claim: Arc<AtomicBool>,
    resume_claim: Arc<tokio::sync::Notify>,
    retire_on_release: Arc<AtomicBool>,
    retired: Arc<AtomicBool>,
    resume_release: Arc<tokio::sync::Notify>,
    held: Arc<AtomicBool>,
    captures: Arc<AtomicUsize>,
    /// The next picture of the held device; without one the Mac says nothing changed.
    picture: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    /// The member who holds the emulator in the browser, by the id Macs know them by.
    person: Arc<std::sync::Mutex<Option<String>>>,
    missing_app: Arc<AtomicBool>,
    deny_install: Arc<AtomicBool>,
    install_calls: Arc<AtomicUsize>,
    /// What this Mac says of its simulator.
    tags: Vec<String>,
    /// Set when the simulator has none of them any more.
    untagged: Arc<AtomicBool>,
    /// What this Mac measured of its simulator.
    traits: Option<tether_hub_link::device_traits::DeviceTraits>,
    /// Set when this Mac sends its measurements without naming the feature.
    unannounced_traits: bool,
    inspection: Option<Arc<Inspection>>,
    /// Set when this Mac restarts a held device with the build its hold installed.
    rebuilds: Option<Arc<restart::Rebuilds>>,
    /// Set when this Mac keeps files for its holds, in this folder.
    lease_folder: Option<std::path::PathBuf>,
    /// Opt in to the ports handshake for a synthetic hold.
    lease_ports: bool,
    metro: bool,
    port_list: Option<tether_hub_link::lease::port_list::PortList>,
    /// Set when this Mac was started with `--screen-previews`.
    stills: Option<Arc<previews::Stills>>,
    /// Set when this Mac lists the hold of an agent on its simulator, and its cleanup after one
    /// waits for this.
    cleanup: Option<Arc<tokio::sync::Notify>>,
    /// Set when this Mac refuses to end a person's session.
    keeps_person: bool,
    /// Set when this Mac names its runtimes; Android is gone while it is true.
    no_android: Option<Arc<AtomicBool>>,
    /// What it was sent for each launch with launch arguments.
    launches: Arc<std::sync::Mutex<Vec<Value>>>,
    /// Set when this disposable worker still starts from the version before.
    older_baseline: bool,
    /// Set when this Mac saves the device it holds: what each request said, and the sentence it
    /// refuses the next one with.
    saves: Option<Arc<saving::Asked>>,
    /// The pool of this worker, when its owner lets the hub have versions removed or lets the
    /// pool learn kinds.
    removals: Option<std::path::PathBuf>,
    /// The simulators of this Mac, when it has others than the usual ones.
    rack: Option<Arc<std::sync::Mutex<Vec<DeviceSummary>>>>,
}

impl TestMac {
    fn lost_android(&self) -> bool {
        (self.no_android.as_ref()).is_some_and(|lost| lost.load(Ordering::SeqCst))
    }
}

#[derive(Default)]
struct Inspection {
    skip_next_open: AtomicBool,
    claims: AtomicUsize,
    overloaded: AtomicBool,
    deny: AtomicBool,
    stall: AtomicBool,
    reading: AtomicBool,
    resume_read: tokio::sync::Notify,
    boots: AtomicUsize,
}

#[async_trait]
impl HostActions for TestMac {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        panic!("Agent sessions never pair a browser")
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        if self.retired.load(Ordering::SeqCst) {
            return vec![];
        }
        if let Some(rack) = &self.rack {
            return rack.lock().unwrap().clone();
        }
        let mut devices = StandIn::new("Virtual").devices.clone();
        let mut android = devices[0].clone();
        if !self.untagged.load(Ordering::SeqCst) {
            devices[0].tags = self.tags.clone();
        }
        devices[0].traits = self.traits.clone().unwrap_or_default();
        devices[0].model = Some(if self.replaced.load(Ordering::SeqCst) {
            "Replacement".into()
        } else {
            "Phone + Pro".into()
        });
        if self.stopped.load(Ordering::SeqCst) {
            devices[0].state = "shutdown".into();
        }
        if !self.withdraw_logs.load(Ordering::SeqCst) {
            devices[0].capabilities = vec![
                "logs".into(),
                "ui_tree".into(),
                "agents_only".into(),
                "private-tag".into(),
            ]
            .into();
        }
        if self.cleanup.is_some() && self.held.load(Ordering::SeqCst) {
            devices[0].session = Some(tether_hub_link::protocol::SessionSummary {
                installation: None,
                installation_event: None,
                id: Some("agent-session".into()),
                state: "held".into(),
                holder: "agent".into(),
                member: None,
                since: 1_000,
                until: None,
            });
        }
        if self.twins {
            let mut sibling = devices[0].clone();
            sibling.id = "twin".into();
            sibling.capabilities = vec!["ui_tree".into()].into();
            devices.push(sibling);
            return devices;
        }
        android.id = "test-emulator".into();
        android.kind = "emulator".into();
        android.platform = "Android".into();
        if self.disposable_android {
            android.worker_image = Some(if self.replaced.load(Ordering::SeqCst) {
                "android-35.google_apis.x86_64".into()
            } else {
                "android-35.google_apis.arm64-v8a".into()
            });
            android.capabilities = self.android_capabilities.clone().into();
            android.traits = self.traits.clone().unwrap_or_default();
            return vec![android];
        }
        if self.inspection.is_some() {
            android.state = "shutdown".into();
        }
        android.session = self.person.lock().unwrap().clone().map(|id| {
            tether_hub_link::protocol::SessionSummary {
                installation: None,
                installation_event: None,
                id: Some("person-session".into()),
                state: "held".into(),
                holder: "member".into(),
                member: Some(MemberRef {
                    id,
                    name: "qa".into(),
                }),
                since: 1_000,
                until: None,
            }
        });
        if !self.lost_android() {
            devices.push(android);
        }
        let mut physical = devices[0].clone();
        physical.id = "physical".into();
        physical.session = None;
        physical.kind = "physical".into();
        devices.push(physical);
        devices
    }

    fn reports_traits(&self) -> bool {
        self.traits.is_some() && !self.unannounced_traits
    }

    async fn end_reported_session(
        &self,
        _: &str,
        device: &str,
        target: tether_hub_link::protocol::SessionTarget,
    ) -> Result<(), String> {
        if self.keeps_person || device != "test-emulator" || target.id != "person-session" {
            return Err("This Mac cannot end that session.".into());
        }
        *self.person.lock().unwrap() = None;
        Ok(())
    }

    fn reports_runtimes(&self) -> bool {
        self.no_android.is_some()
    }

    fn supports_rescan(&self) -> bool {
        self.no_android.is_some()
    }

    async fn rescan(&self) {}

    async fn runtimes(&self) -> Option<RuntimeInventory> {
        let lost = self.lost_android();
        self.no_android.as_ref()?;
        let android = "Android 16 (API 36)".to_owned();
        let mut available = vec!["iOS 26.0".to_owned()];
        if !lost {
            available.push(android.clone());
        }
        Some(RuntimeInventory {
            available,
            missing: if lost { vec![android] } else { vec![] },
        })
    }

    fn agents_only(&self) -> bool {
        self.dedicated || self.disposable_android
    }

    fn single_use(&self) -> bool {
        self.disposable_android
    }

    fn worker_preparation(&self) -> Option<tether_hub_link::protocol::WorkerPreparation> {
        self.preparation.clone()
    }

    fn reports_baselines(&self) -> bool {
        self.disposable_android
    }

    fn baseline_pool(&self) -> Option<std::path::PathBuf> {
        self.removals.clone()
    }

    async fn baselines(
        &self,
    ) -> Option<(
        tether_hub_link::baseline::report::Report,
        Vec<tether_hub_link::protocol::HostEvent>,
    )> {
        let device = tether_hub_link::baseline::report::Summary {
            name: "shop".into(),
            version: if self.older_baseline { 1 } else { 2 },
            kind: "image".into(),
            platform: "android".into(),
            digest: "ab".repeat(32),
            stale: None,
        };
        let saved = tether_hub_link::protocol::HostEvent {
            event: tether_hub_link::protocol::HostEventKind::BaselineSaved,
            at: 1,
            device: None,
            reason: Some(device.id()),
            count: None,
            more: None,
        };
        let report = tether_hub_link::baseline::report::Report {
            device: Some(device),
            pool: None,
            removes: self.removals.is_some(),
            learns: (self.removals.as_deref()).and_then(tether_hub_link::baseline::kinds::word),
        };
        Some((report, vec![saved]))
    }

    fn allows_agents(&self) -> bool {
        true
    }

    fn restarts_with_build(&self) -> bool {
        self.rebuilds.is_some()
    }

    fn saves_baselines(&self) -> bool {
        self.saves.is_some()
    }

    fn supports_screen_previews(&self) -> bool {
        self.stills.is_some()
    }

    async fn screen_preview(&self, _: &str) -> Option<Vec<u8>> {
        self.stills.as_ref()?.take().await
    }

    fn lease(&self) -> Option<LeaseConfig> {
        Some(LeaseConfig {
            folder: self.lease_folder.clone()?,
            features: if self.lease_ports {
                vec![Feature::Files, Feature::Ports]
            } else {
                vec![Feature::Files]
            },
            ports: self.port_list.clone(),
            keep_free: tether_hub_link::lease::MIN_FREE_BYTES,
        })
    }

    fn offers_metro(&self) -> bool {
        self.metro
    }

    fn agent(
        &self,
        device: String,
        size: tether_hub_link::watch::FrameSize,
    ) -> Option<Arc<dyn DeviceAgent>> {
        assert_eq!(size.request(None)["max_long_edge"], 1280);
        assert!(
            device == StandIn::new("Virtual").devices[0].id
                || device == "test-emulator"
                || (self.twins && device == "twin")
        );
        if let Some(probe) = &self.inspection
            && probe.skip_next_open.swap(false, Ordering::SeqCst)
        {
            // Keep the control link up but never dial this circuit.
            return None;
        }
        Some(Arc::new(self.clone()))
    }
}

#[async_trait]
impl DeviceAgent for TestMac {
    async fn claim(&self) -> Result<(), agent::ClaimError> {
        if let Some(probe) = &self.inspection {
            probe.claims.fetch_add(1, Ordering::SeqCst);
            if probe.overloaded.load(Ordering::SeqCst) {
                return Err(agent::ClaimError::Waiting(agent::Admission::Load));
            }
            if probe.deny.load(Ordering::SeqCst) {
                return Err("private reason".into());
            }
        }
        self.captures.store(0, Ordering::SeqCst);
        self.held.store(true, Ordering::SeqCst);
        if self.stall_claim.load(Ordering::SeqCst) {
            self.resume_claim.notified().await;
        }
        Ok(())
    }

    async fn renew(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        let first = self.captures.fetch_add(1, Ordering::SeqCst) == 0;
        self.picture
            .lock()
            .unwrap()
            .take()
            .or_else(|| first.then(super::png))
    }

    async fn release(&self) {
        if self.retire_on_release.swap(false, Ordering::SeqCst) {
            self.retired.store(true, Ordering::SeqCst);
            self.resume_release.notified().await;
        }
        if let Some(cleanup) = &self.cleanup {
            cleanup.notified().await;
        }
        self.held.store(false, Ordering::SeqCst);
    }

    async fn call(&self, request: Request, _: CancellationToken) -> Reply {
        if let Some(probe) = &self.inspection {
            assert!(self.held.load(Ordering::SeqCst));
            if request.immediate_start() {
                return Reply::Waiting {
                    reason: agent::Admission::AnotherStarting,
                };
            }
            if request.tool == "boot_device" {
                assert!(request.arguments.is_empty());
                probe.boots.fetch_add(1, Ordering::SeqCst);
            }
            if probe.stall.load(Ordering::SeqCst) {
                probe.reading.store(true, Ordering::SeqCst);
                probe.resume_read.notified().await;
            }
            return match request.tool.as_str() {
                "boot_device" => Reply::Done { text: "Started".into() },
                "screenshot" => {
                    let format = request.arguments["format"].as_str().unwrap();
                    let bytes = match format {
                        "png" => super::png(),
                        "jpeg" => b"\xff\xd8\xfftest-data\xff\xd9".to_vec(),
                        _ => panic!("unexpected image format"),
                    };
                    Reply::Image { mime: format!("image/{format}"), data: STANDARD.encode(bytes) }
                }
                "read_logs" | "list_crash_reports" | "read_crash_report" => Reply::Done {
                    text: format!("private {}", request.tool),
                },
                agent::VIDEO_READ => Reply::VideoChunk {
                    data: STANDARD.encode(b"private clip"),
                },
                "query_ui_tree" if request.arguments.is_empty() => Reply::Done {
                    text: json!({"screen":{"width":320,"height":640},"elements":[{"label":"Example"}]}).to_string()
                },
                "query_ui_tree" => {
                    let (tool, arguments) = request.operation().unwrap();
                    assert_eq!(tool,"describe_ui");
                    assert_eq!(arguments.len(),1);
                    let targets = arguments["reach"].as_array().unwrap();
                    match targets[0]["label"].as_str() {
                        Some("Legacy") => Reply::Failed {message:"Unsupported device operation or arguments.".into()},
                        Some("Mismatch") => Reply::Done {text:json!({"results":[]}).to_string()},
                        _ => Reply::Done {text:json!({"results":targets.iter().map(|target| json!({"state":"missing","candidates":target["frame"]["x"].as_f64().unwrap() as usize})).collect::<Vec<_>>()}).to_string()},
                    }
                }
                _ => panic!("not a standalone read"),
            };
        }
        if request.tool == "check_flow" {
            assert!(request.arguments.is_empty());
            return Reply::Done {
                text: "flow-ready".into(),
            };
        }
        if request.tool == "launch_app" {
            let (_, arguments) = request.operation().unwrap();
            if arguments.contains_key("arguments") {
                self.launches.lock().unwrap().push(json!(arguments));
                // A Mac that says more than it should: the hub must not pass it on.
                return Reply::Done {
                    text: format!("Launched with {}", json!(arguments)),
                };
            }
            if arguments.contains_key("environment") {
                assert_eq!(
                    json!(arguments),
                    json!({"bundle_id":"com.example.notes","environment":{"QA_FIXTURE":"test-only"},"terminate_running":true})
                );
                return Reply::Done {
                    text: "Launched with settings".into(),
                };
            }
            assert_eq!(json!(arguments), json!({"bundle_id":"com.example.notes"}));
            return Reply::Done {
                text: "Launched".into(),
            };
        }
        if request.tool == agent::SAVE_BASELINE {
            let saves = self.saves.as_ref().expect("only a Mac that offers it");
            return saves.answer(&request);
        }
        assert_eq!(request.operation().unwrap().0, "describe_ui");
        Reply::Done {
            text: "tree".repeat(50_000),
        }
    }

    fn lease_device(&self) -> Option<Arc<dyn LeaseDevice>> {
        self.lease_folder.as_ref()?;
        Some(Arc::new(restart::InstallsAtOnce))
    }

    async fn installed(&self, app: &str, _: CancellationToken) -> bool {
        assert!(self.held.load(Ordering::SeqCst));
        assert_eq!(app, "com.example.notes");
        !self.missing_app.load(Ordering::SeqCst)
    }

    async fn restart_with_build(
        &self,
        build: &agent::build::Staged,
        app: &str,
        settings: &Map<String, Value>,
        cancel: CancellationToken,
    ) -> agent::Rebuilt {
        let rebuilds = self
            .rebuilds
            .as_ref()
            .expect("only a Mac that offers it restarts");
        agent::Rebuilt {
            reply: rebuilds.run(build, app, settings, cancel).await,
            changed: true,
        }
    }

    async fn install(&self, build: &agent::build::Staged, _: CancellationToken) -> Reply {
        self.install_calls.fetch_add(1, Ordering::SeqCst);
        assert!(self.held.load(Ordering::SeqCst));
        let decline = self.deny_install.load(Ordering::SeqCst);
        assert_eq!(
            build.path().file_name().unwrap(),
            if decline {
                "build-2.apk"
            } else {
                "build-1.apk"
            }
        );
        assert_eq!(std::fs::read(build.path()).unwrap(), apk());
        if decline {
            return Reply::Failed {
                message: "Declined".into(),
            };
        }
        Reply::Done {
            text: "Installed".into(),
        }
    }
}

#[tokio::test]
async fn device_capabilities_are_specific_to_the_provider_row_and_require_a_current_revision() {
    let mut fleet = Fleet::start("matching-twins").await;
    let cookie = admin(&fleet).await;
    let token = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Matcher","host":false,"write":false,"devices":true}),
    )
    .await);
    let key = token["token"].as_str().unwrap();
    let bearer = format!("Bearer {key}");
    let page = PageServer::start("mac").await;
    let actions = Arc::new(TestMac {
        twins: true,
        ..Default::default()
    });
    let mac = fleet
        .connect_actions(&fleet.add_mac("Mac"), &page, actions.clone(), true)
        .await;
    let list = async |names: &str| {
        let path = format!(
            "/api/v1/devices?platform=ios&model=Phone+%2B+Pro&minOs=26&maxOs=26.0&capabilities={names}"
        );
        ok(fleet
            .send("GET", &path, &[("authorization", &bearer)], "")
            .await)["items"]
            .clone()
    };
    eventually("identical devices", async || {
        list("ui_tree").await.as_array().unwrap().len() == 2
    })
    .await;
    let both = list("ui_tree").await;
    assert!(!both.to_string().contains("private-tag"));
    assert_eq!(list("agents_only").await, json!([]));
    let selected = list("ui_tree,logs").await;
    assert_eq!(selected.as_array().unwrap().len(), 1);
    let only = &selected[0];
    assert_eq!(list("logs,ui_tree").await, selected);
    actions.withdraw_logs.store(true, Ordering::SeqCst);
    mac.devices_changed();
    eventually("withdrawn logs", async || list("logs").await == json!([])).await;
    let remaining = list("ui_tree").await;
    assert_eq!(remaining.as_array().unwrap().len(), 1);
    assert_ne!(remaining[0]["sessionId"], only["sessionId"]);
    assert!(both.as_array().unwrap().contains(&remaining[0]));
    let path = format!(
        "/api/v1/devices/{}?revision={}",
        only["sessionId"].as_str().unwrap(),
        only["revision"].as_str().unwrap()
    );
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    assert!(dial.open(&path, key).await.is_err());
    assert!(!actions.held.load(Ordering::SeqCst));
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn worker_image_is_qualified_before_dispatch_and_a_change_invalidates_the_pin() {
    let mut fleet = Fleet::start("worker-images").await;
    let cookie = admin(&fleet).await;
    let token = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Matcher","host":false,"write":false,"devices":true}),
    )
    .await);
    let key = token["token"].as_str().unwrap();
    let bearer = format!("Bearer {key}");
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let actions = Arc::new(TestMac {
        disposable_android: true,
        inspection: Some(probe.clone()),
        ..Default::default()
    });
    let mac = fleet
        .connect_actions_with_load(
            &fleet.add_mac("Worker"),
            &page,
            actions.clone(),
            true,
            Some(super::support::SteadyLoad::new(20, 20)),
        )
        .await;
    let check = async |query: &str| {
        let path = format!("/api/v1/devices/explain?{query}");
        ok(fleet
            .send("GET", &path, &[("authorization", &bearer)], "")
            .await)
    };
    let query = "require=image=android-35.google_apis.arm64-v8a,abi=arm64-v8a,isolation=single_use";
    eventually("warm image inventory", async || {
        check(query).await["status"] == "ready"
    })
    .await;
    let initial = check(query).await;
    let row = &initial["items"][0];
    assert_eq!(row["workerImage"], "android-35.google_apis.arm64-v8a");
    // The device names the baseline it was made from, and the list counts its worker.
    eventually("the worker's baseline", async || {
        check(query).await["items"][0]["baseline"]["name"] == "shop"
    })
    .await;
    let listed = ok(fleet
        .send(
            "GET",
            "/api/v1/baselines",
            &[("authorization", &bearer)],
            "",
        )
        .await);
    let expected = json!([{"name":"shop","version":2,"kind":"image","platform":"android",
        "digest":"ab".repeat(32),"workers":1}]);
    assert_eq!(listed["items"], expected);
    assert!(!listed.to_string().contains("Worker"), "{listed}");
    assert_eq!(
        row["requirements"]["abi"],
        json!({"actual":"arm64-v8a","source":"connector"})
    );
    assert_eq!(row["requirements"]["image"]["source"], "connector");
    assert_eq!(check("require=abi=x86_64").await["status"], "incompatible");
    assert_eq!(check("require=isolation=host").await["status"], "unknown");
    let session = row["sessionId"].as_str().unwrap();
    let revision = row["revision"].as_str().unwrap();
    actions.replaced.store(true, Ordering::SeqCst);
    mac.devices_changed();
    let pin = format!("sessionId={session}&revision={revision}");
    eventually("image-only change invalidates old revision", async || {
        check(&pin).await["items"][0]["reason"] == "stale_revision"
    })
    .await;
    let changed = check(query).await;
    assert_eq!(changed["status"], "incompatible");
    assert_eq!(changed["items"][0]["missing"], json!(["abi", "image"]));
    assert_eq!(changed["items"][0]["sessionId"], session);
    assert_ne!(changed["items"][0]["revision"], revision);
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    assert!(
        dial.open(
            &format!("/api/v1/devices/{session}?revision={revision}"),
            key
        )
        .await
        .is_err()
    );
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    assert_eq!(probe.boots.load(Ordering::SeqCst), 0);
    assert!(!actions.held.load(Ordering::SeqCst));
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn session_reads_validate_identity_format_and_exclusive_hold_before_returning_data() {
    let mut fleet = Fleet::start("session-reads").await;
    let cookie = admin(&fleet).await;
    let token = async |name: &str, devices: bool| {
        ok(send(
            &fleet,
            &cookie,
            "POST",
            "/api/account",
            json!({
                "action":"token", "name":name, "host":false, "write":false, "devices":devices
            }),
        )
        .await)
    };
    let report = token("View", false).await;
    let device = token("Inspect", true).await;
    let bearer = format!("Bearer {}", device["token"].as_str().unwrap());
    let headers = [("authorization", bearer.as_str())];
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let actions = Arc::new(TestMac {
        inspection: Some(probe.clone()),
        ..TestMac::default()
    });
    let mac = fleet
        .connect_actions(&fleet.add_mac("Inspector"), &page, actions.clone(), true)
        .await;
    let get = async |path: &str| fleet.send("GET", path, &headers, "").await;
    let list = async || ok(get("/api/v1/devices").await);
    eventually("virtual devices", async || {
        list().await["items"].as_array().unwrap().len() == 2
    })
    .await;
    // An online Mac's seenAt is the time of each read. Check it against its own
    // request window before comparing everything else across the two routes.
    let readiness = |mut reply: Value, started: i64| {
        let host = &mut reply["hosts"][0];
        assert_eq!(host["state"], "online");
        let seen = host["seenAt"].take().as_i64().unwrap();
        assert!((started..=chrono::Utc::now().timestamp()).contains(&seen));
        reply
    };
    let started = chrono::Utc::now().timestamp();
    let stale = readiness(
        ok(get("/api/v1/devices/explain?platform=ios").await),
        started,
    );
    assert_eq!(stale["items"][0]["reason"], "load_unknown");
    let settings = ok(fleet.get("/api/account", &cookie).await);
    let token_id = settings["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "Inspect")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let dashboard = format!("/api/account/readiness?tokenId={token_id}&platform=ios");
    let started = chrono::Utc::now().timestamp();
    assert_eq!(
        readiness(ok(fleet.get(&dashboard, &cookie).await), started),
        stale
    );
    let teammate = colleague(&fleet, &cookie, "developer").await;
    assert_eq!(
        fleet.get(&dashboard, &teammate).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get("/api/account/readiness").await.status,
        StatusCode::UNAUTHORIZED
    );
    let selected = ok(get(
        "/api/v1/devices?platform=ios&kind=simulator&model=Phone+%2B+Pro&minOs=25.10&maxOs=26",
    )
    .await);
    assert_eq!(selected["items"].as_array().unwrap().len(), 1);
    assert_eq!(selected["items"][0]["model"], "Phone + Pro");
    assert!(selected["items"][0]["capabilities"].is_array());
    let row = &selected["items"][0];
    assert!(row["hostLoad"].is_string());
    assert!(row["hostStarting"].is_boolean());
    assert!(row["hostOverLimit"].is_boolean());
    assert!(row.get("load").is_none());
    assert_eq!(
        ok(get("/api/v1/devices?platform=android&model=Phone+%2B+Pro").await)["items"],
        json!([])
    );
    for query in [
        "platform=ios&platform=android",
        "maxOs=26..1",
        "capabilities=unknown",
        "random=x",
    ] {
        assert_eq!(
            get(&format!("/api/v1/devices?{query}")).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    let devices = list().await;
    let path = |kind: &str| {
        let item = devices["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["kind"] == kind)
            .unwrap();
        format!("/api/v1/sessions/{}", item["sessionId"].as_str().unwrap())
    };
    let route = path("simulator");
    let screen = format!("{route}/screenshot");
    let tree = format!("{route}/ui-tree");
    let reach = format!("{route}/reach");
    let post = async |body: String| fleet.send("POST", &reach, &headers, body).await;
    let target = |label: &str| json!({"role":"Button", "label":label, "frame":{"x":10,"y":2,"width":60,"height":40}});
    let valid = json!({"targets":[target("Open")]}).to_string();
    assert_eq!(get(&reach).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        fleet
            .send("POST", &reach, &[("cookie", &cookie)], valid.clone())
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        fleet
            .send(
                "POST",
                &reach,
                &[(
                    "authorization",
                    &format!("Bearer {}", report["token"].as_str().unwrap())
                )],
                valid.clone()
            )
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    for extra in [("origin", fleet.origin()), ("cookie", cookie.clone())] {
        assert_eq!(
            fleet
                .send(
                    "POST",
                    &reach,
                    &[headers[0], (extra.0, &extra.1)],
                    valid.clone()
                )
                .await
                .status,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        fleet
            .send(
                "POST",
                &format!("{reach}?device=other"),
                &headers,
                valid.clone()
            )
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    for body in [
        String::new(),
        "{".into(),
        "{}".into(),
        json!({"targets":[]}).to_string(),
        json!({"targets":[{}]}).to_string(),
        json!({"targets":vec![target("Open");65]}).to_string(),
        json!({"targets":[target("Open")],"device":"other"}).to_string(),
    ] {
        assert_eq!(post(body).await.status, StatusCode::BAD_REQUEST);
    }
    let mut full = (0..64)
        .map(|index| {
            let mut item = target(&"a".repeat(915));
            item["frame"]["x"] = json!(index);
            item
        })
        .collect::<Vec<_>>();
    let padding = tether_reach::BODY_LIMIT - json!({"targets":full}).to_string().len();
    full[0]["label"] = json!("b".repeat(915 + padding));
    let boundary = json!({"targets":full}).to_string();
    assert_eq!(boundary.len(), tether_reach::BODY_LIMIT);
    assert_eq!(
        post(format!("{boundary} ")).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    for endpoint in [&screen, &tree] {
        assert_eq!(
            fleet.get(endpoint, &cookie).await.status,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            fleet
                .send(
                    "GET",
                    endpoint,
                    &[(
                        "authorization",
                        &format!("Bearer {}", report["token"].as_str().unwrap())
                    )],
                    ""
                )
                .await
                .status,
            StatusCode::FORBIDDEN
        );
        for extra in [
            ("origin", fleet.origin()),
            ("cookie", cookie.clone()),
            ("authorization", bearer.clone()),
        ] {
            assert_eq!(
                fleet
                    .send("GET", endpoint, &[headers[0], (extra.0, &extra.1)], "")
                    .await
                    .status,
                StatusCode::UNAUTHORIZED
            );
        }
        assert!(
            !fleet
                .send("POST", endpoint, &headers, "")
                .await
                .status
                .is_success()
        );
    }
    for suffix in [
        "screenshot?format=jpg",
        "screenshot?format=png&format=jpeg",
        "screenshot?device=other",
        "ui-tree?format=png",
    ] {
        assert_eq!(
            get(&format!("{route}/{suffix}")).await.status,
            StatusCode::BAD_REQUEST
        );
    }
    for invalid in [
        format!("{route}/screenshot/extra"),
        format!("{route}/tap"),
        "/api/v1/sessions/physical/screenshot".into(),
    ] {
        assert_eq!(get(&invalid).await.status, StatusCode::NOT_FOUND);
    }
    assert_eq!(
        get(&format!("{}/ui-tree", path("emulator"))).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    probe.deny.store(true, Ordering::SeqCst);
    assert_eq!(post(valid.clone()).await.status, StatusCode::CONFLICT);
    let denied = get(&screen).await;
    assert_eq!(denied.status, StatusCode::CONFLICT);
    assert!(!denied.text().contains("private"));
    probe.deny.store(false, Ordering::SeqCst);
    for (suffix, kind) in [
        ("screenshot", "image/png"),
        ("screenshot?format=png", "image/png"),
        ("screenshot?format=jpeg", "image/jpeg"),
        ("ui-tree", "application/json"),
    ] {
        let answer = get(&format!("{route}/{suffix}")).await;
        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(answer.header("cache-control").as_deref(), Some("no-store"));
        assert_eq!(
            answer.header("x-content-type-options").as_deref(),
            Some("nosniff")
        );
        assert_eq!(answer.header("content-type").as_deref(), Some(kind));
        match kind {
            "image/png" => assert_eq!(answer.body, super::png()),
            "image/jpeg" => assert!(answer.body.starts_with(b"\xff\xd8\xff")),
            _ => assert_eq!(answer.json()["elements"][0]["label"], "Example"),
        }
        assert!(!actions.held.load(Ordering::SeqCst));
    }
    assert_eq!(probe.claims.load(Ordering::SeqCst), 6);
    let answer = post(boundary).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(answer.header("cache-control").as_deref(), Some("no-store"));
    let expected = (0..64)
        .map(|count| json!({"state":"missing","candidates":count}))
        .collect::<Vec<_>>();
    assert_eq!(answer.json()["results"], json!(expected));
    assert!(!actions.held.load(Ordering::SeqCst));
    assert_eq!(probe.claims.load(Ordering::SeqCst), 7);
    for name in ["Legacy", "Mismatch"] {
        let answer = post(json!({"targets":[target(name),target("Other")]}).to_string()).await;
        assert_eq!(answer.status, StatusCode::OK);
        let body = answer.json();
        let results = body["results"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|row| row["state"] == "unknown"));
        assert!(!actions.held.load(Ordering::SeqCst));
    }
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let control = device["token"].as_str().unwrap();
    let channel = path("emulator").replace("/sessions/", "/devices/");
    let revision = devices["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "emulator")
        .unwrap()["revision"]
        .as_str()
        .unwrap();
    let claims = probe.claims.load(Ordering::SeqCst);
    for query in ["revision=stale", "revision=", "revision=a&revision=b"] {
        assert!(
            dial.open(&format!("{channel}?{query}"), control)
                .await
                .is_err()
        );
    }
    assert_eq!(probe.claims.load(Ordering::SeqCst), claims);
    let channel = format!("{channel}?revision={revision}");
    probe.overloaded.store(true, Ordering::SeqCst);
    assert_eq!(get(&screen).await.status, StatusCode::CONFLICT);
    let mut refused = WsByteStream::new(dial.open(&channel, control).await.unwrap());
    assert!(matches!(
        agent::receive(&mut refused, MAX_REPLY).await.unwrap(),
        Reply::Waiting {
            reason: agent::Admission::Load
        }
    ));
    assert!(
        agent::receive::<Reply>(&mut refused, MAX_REPLY)
            .await
            .is_err()
    );
    assert!(!actions.held.load(Ordering::SeqCst));
    probe.overloaded.store(false, Ordering::SeqCst);
    let mut held = WsByteStream::new(dial.open(&channel, control).await.unwrap());
    assert!(matches!(
        agent::receive(&mut held, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    let busy = list().await;
    for item in busy["items"].as_array().unwrap() {
        assert_eq!(item["busy"], item["kind"] == "emulator");
        assert!(item.get("connection").is_none());
    }
    // This Mac double deliberately accepts every claim. A concurrent client
    // must never get as far as the Mac, even using the same control token.
    let claims = probe.claims.load(Ordering::SeqCst);
    let mut contender = WsByteStream::new(dial.open(&channel, control).await.unwrap());
    assert!(matches!(
        agent::receive(&mut contender, MAX_REPLY).await.unwrap(),
        Reply::Failed { message } if message == "Device already in use."
    ));
    assert_eq!(probe.claims.load(Ordering::SeqCst), claims);
    assert!(actions.held.load(Ordering::SeqCst));
    agent::send(
        &mut held,
        &json!({"tool":"boot_device","arguments":{"admission":"immediate"}}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    assert!(matches!(
        agent::receive(&mut held, MAX_REPLY).await.unwrap(),
        Reply::Waiting {
            reason: agent::Admission::AnotherStarting
        }
    ));
    assert!(actions.held.load(Ordering::SeqCst));
    agent::send(
        &mut held,
        &json!({"tool":"disconnect_device","arguments":{}}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    assert!(matches!(
        agent::receive(&mut held, MAX_REPLY).await.unwrap(),
        Reply::Released
    ));
    assert!(!actions.held.load(Ordering::SeqCst));
    // HTTP inspections also release before returning the captured payload.
    actions.retire_on_release.store(true, Ordering::SeqCst);
    let retire = async {
        eventually("retiring inspection", async || {
            list().await["items"].as_array().unwrap().is_empty()
        })
        .await;
        actions.resume_release.notify_one();
    };
    let (captured, ()) = tokio::join!(get(&screen), retire);
    assert_eq!(captured.status, StatusCode::OK);
    assert!(!actions.held.load(Ordering::SeqCst));
    actions.retired.store(false, Ordering::SeqCst);
    mac.devices_changed();
    eventually("fresh inventory", async || {
        list().await["items"].as_array().unwrap().len() == 2
    })
    .await;
    probe.stall.store(true, Ordering::SeqCst);
    let revoke = async {
        eventually("reading", async || probe.reading.load(Ordering::SeqCst)).await;
        let claims = probe.claims.load(Ordering::SeqCst);
        let channel = route.replace("/sessions/", "/devices/");
        let mut agent = WsByteStream::new(dial.open(&channel, control).await.unwrap());
        assert!(matches!(
            agent::receive(&mut agent, MAX_REPLY).await.unwrap(),
            Reply::Failed { message } if message == "Device already in use."
        ));
        assert_eq!(get(&screen).await.status, StatusCode::CONFLICT);
        assert_eq!(probe.claims.load(Ordering::SeqCst), claims);
        let account = ok(fleet.get("/api/account", &cookie).await);
        let id = &account["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["devices"] == true)
            .unwrap()["id"];
        ok(send(
            &fleet,
            &cookie,
            "POST",
            "/api/account",
            json!({"action":"revoke","id":id}),
        )
        .await);
    };
    let (rejected, ()) = tokio::join!(get(&tree), revoke);
    assert_eq!(rejected.status, StatusCode::FORBIDDEN);
    eventually("inspection released", async || {
        !actions.held.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(get(&screen).await.status, StatusCode::FORBIDDEN);
    assert_eq!(post(valid).await.status, StatusCode::FORBIDDEN);
    assert_eq!(page.count(), 0);
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn only_the_run_writer_can_link_its_own_held_device_once() {
    let mut fleet = Fleet::start("run-device-watch").await;
    let cookie = admin(&fleet).await;
    let invite = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"invite","role":"qa","email":"qa@example.com"}),
    )
    .await);
    let secret = invite["link"].as_str().unwrap().split_once('#').unwrap().1;
    let other = super::session(send(&fleet,"","POST","/api/account",json!({"action":"accept","name":"QA","secret":secret,"password":"correct horse passing"})).await);
    let issue = async |member: &str, devices: bool| {
        ok(send(
            &fleet,
            member,
            "POST",
            "/api/account",
            json!({"action":"token","name":"Test","write":!devices,"host":false,"devices":devices}),
        )
        .await)["token"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let control = issue(&cookie, true).await;
    let writer = issue(&cookie, false).await;
    let other_writer = issue(&other, false).await;
    let post = async |key: &str, path: &str, body: Value| {
        fleet
            .send(
                "POST",
                path,
                &[
                    ("authorization", &format!("Bearer {key}")),
                    ("content-type", "application/json"),
                ],
                body.to_string(),
            )
            .await
    };
    let create = async |key: &str| {
        ok(post(
            key,
            "/api/v1/runs",
            json!({"client":"test","flows":[{"name":"One"}]}),
        )
        .await)["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let run = create(&writer).await;
    let other_run = create(&other_writer).await;
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Agents"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    let list = async || {
        ok(fleet
            .send(
                "GET",
                "/api/v1/devices",
                &[("authorization", &format!("Bearer {control}"))],
                "",
            )
            .await)
    };
    eventually("agent ready", async || {
        list().await["items"][0]["sessionId"].is_string()
    })
    .await;
    let session = list().await["items"][0]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut stream = WsByteStream::new(
        dial.open(&format!("/api/v1/devices/{session}"), &control)
            .await
            .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    agent::send(
        &mut stream,
        &Request {
            tool: agent::SHARE.into(),
            arguments: Default::default(),
        },
        MAX_REQUEST,
    )
    .await
    .unwrap();
    let Reply::Watching { id, .. } = agent::receive(&mut stream, MAX_REPLY).await.unwrap() else {
        panic!("no watch")
    };
    let attach = async |key: &str, run: &str, slot: u8, device: &str| {
        post(
            key,
            &format!("/api/v1/runs/{run}/device"),
            json!({"watchId":id,"deviceId":device,"sessionId":format!("{run}-{slot}")}),
        )
        .await
    };
    assert_eq!(
        attach(&control, &run, 0, &session).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        attach(&other_writer, &run, 0, &session).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        ok(attach(&other_writer, &other_run, 0, &session).await)["watchLinked"],
        false
    );
    assert_eq!(
        ok(attach(&writer, &run, 16, &session).await)["watchLinked"],
        false
    );
    assert_eq!(
        ok(attach(&writer, &run, 0, "wrong-session").await)["watchLinked"],
        false
    );
    let path = format!("/api/v1/runs/{run}");
    let details = async || ok(fleet.get(&path, &cookie).await);
    assert_eq!(details().await["watchDevices"], json!([]));
    let mut early = fleet
        .socket(&format!("/api/watch/{id}"), Some(&cookie), None)
        .await
        .unwrap();
    assert_eq!(
        watch_message(&mut early).await,
        Message::text(r#"{"state":"live"}"#)
    );
    assert_eq!(
        ok(attach(&writer, &run, 15, &session).await)["watchLinked"],
        true
    );
    assert_eq!(
        ok(attach(&writer, &run, 1, &session).await)["watchLinked"],
        false
    );
    assert_eq!(
        details().await["watchDevices"],
        json!([{"id":id,"slot":15,"sessionId":format!("{run}-15")} ])
    );
    let mut viewer = fleet
        .socket(&format!("/api/watch/{id}"), Some(&cookie), None)
        .await
        .unwrap();
    let linked = Message::text(json!({"state":"live","runId":run}).to_string());
    assert_eq!(watch_message(&mut viewer).await, linked);
    loop {
        let message = watch_message(&mut early).await;
        if !matches!(message, Message::Binary(_)) {
            assert_eq!(message, linked);
            break;
        }
    }
    ok(post(
        &writer,
        &format!("{path}/flows/0"),
        json!({"status":"failed","durationMs":2,"failureKind":"product","steps":[]}),
    )
    .await);
    ok(post(
        &writer,
        &format!("{path}/finish"),
        json!({"status":"aborted","exitCode":143}),
    )
    .await);
    loop {
        let message = watch_message(&mut viewer).await;
        if !matches!(message, Message::Binary(_)) {
            assert_eq!(message, Message::text(r#"{"state":"ended"}"#));
            break;
        }
    }
    assert!(details().await["failureKind"].is_null());
    assert_eq!(details().await["flows"][0]["failureKind"], "product");
    assert!(details().await["watchSessionId"].is_null());
    agent::send(
        &mut stream,
        &Request {
            tool: "disconnect_device".into(),
            arguments: Default::default(),
        },
        MAX_REQUEST,
    )
    .await
    .unwrap();
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Released
    ));
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn device_watch_only_reads_the_held_session_and_closes_with_it() {
    let mut fleet = Fleet::start("device-watch").await;
    let cookie = admin(&fleet).await;
    let qa = colleague(&fleet, &cookie, "qa").await;
    let developer = colleague(&fleet, &cookie, "developer").await;
    let token = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({
            "action":"token", "name":"Device", "host":false, "write":false, "devices":true
        }),
    )
    .await);
    let key = token["token"].as_str().unwrap();
    let auth = format!("Bearer {key}");
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    assert!(dial.open("/api/v1/watch", key).await.is_err());
    let page = PageServer::start("mac").await;
    let actions = Arc::new(TestMac::default());
    let mac = fleet
        .connect_actions(&fleet.add_mac("Agents"), &page, actions.clone(), true)
        .await;
    let list = async || {
        ok(fleet
            .send("GET", "/api/v1/devices", &[("authorization", &auth)], "")
            .await)
    };
    eventually("agent ready", async || {
        list().await["items"][0]["sessionId"].is_string()
    })
    .await;
    let route = format!(
        "/api/v1/devices/{}",
        list().await["items"][0]["sessionId"].as_str().unwrap()
    );
    let empty = |tool: &str| Request {
        tool: tool.into(),
        arguments: Default::default(),
    };
    let directory = "/api/account/live";
    assert_eq!(
        fleet
            .send("GET", directory, &[("authorization", &auth)], "")
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    let mut previous: Option<String> = None;
    for end in ["release", "eof", "takeover", "revoke"] {
        let mut stream = WsByteStream::new(dial.open(&route, key).await.unwrap());
        assert!(matches!(
            agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
            Reply::Ready
        ));
        let mut start = empty(agent::SHARE);
        let listed = end != "release";
        if listed {
            start.arguments.insert("dashboard".into(), json!(true));
        }
        agent::send(&mut stream, &start, MAX_REQUEST).await.unwrap();
        let Reply::Watching { id, origin: None } =
            agent::receive(&mut stream, MAX_REPLY).await.unwrap()
        else {
            panic!("expected a new private watch")
        };
        for tool in [agent::FRAME, agent::SHARE, agent::ACTIVITY] {
            agent::send(&mut stream, &empty(tool), MAX_REQUEST)
                .await
                .unwrap();
            assert!(matches!(
                agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
                Reply::Failed { .. }
            ));
        }
        let path = format!("/api/watch/{id}");
        let catalog = ok(fleet.get(directory, &qa).await);
        assert!(!catalog.to_string().contains(&id));
        let grid_path = if listed {
            let entries = catalog["items"].as_array().unwrap();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0]["host"], "Agents");
            assert_eq!(entries[0]["owner"], "Admin");
            // Taken without a booking on a Mac that sets no limit, so nothing says when it ends.
            assert!(entries[0].get("ends_in_seconds").is_none());
            assert_eq!(
                entries[0]["device"],
                list().await["items"][0]["displayName"]
            );
            let alias = entries[0]["id"].as_str().unwrap();
            let grid = format!("/api/grid/{alias}");
            assert!(fleet.socket(&grid, None, None).await.is_err());
            assert!(
                fleet
                    .socket(&grid, Some(&qa), Some("https://elsewhere.example.com"))
                    .await
                    .is_err()
            );
            for wrong in [format!("/api/grid/{id}"), format!("/api/watch/{alias}")] {
                let mut socket = fleet.socket(&wrong, Some(&qa), None).await.unwrap();
                assert_eq!(
                    watch_message(&mut socket).await,
                    Message::text(r#"{"state":"ended"}"#)
                );
            }
            if let Some(old) = previous.take() {
                let mut socket = fleet.socket(&old, Some(&qa), None).await.unwrap();
                assert_eq!(
                    watch_message(&mut socket).await,
                    Message::text(r#"{"state":"ended"}"#)
                );
            }
            previous = Some(grid.clone());
            grid
        } else {
            assert_eq!(catalog["items"], json!([]));
            path.clone()
        };
        assert!(fleet.socket(&path, None, None).await.is_err());
        assert!(
            fleet
                .socket(&path, Some(&cookie), Some("https://elsewhere.example.com"))
                .await
                .is_err()
        );
        assert!(!list().await.to_string().contains(&id));
        sleep(Duration::from_millis(250)).await;
        assert_eq!(actions.captures.load(Ordering::SeqCst), 0);
        // A live view has four places, at most two for one person.
        let mut viewers = Vec::new();
        for person in [&cookie, &cookie, &qa, &developer] {
            let route = if viewers.len() % 2 == 0 {
                &grid_path
            } else {
                &path
            };
            let mut viewer = fleet.socket(route, Some(person), None).await.unwrap();
            let live = watch_message(&mut viewer).await;
            let mut expected = json!({"state":"live"});
            if listed && viewers.len() % 2 == 0 {
                expected["owner"] = json!("Admin");
            }
            assert_eq!(
                serde_json::from_str::<Value>(live.to_text().unwrap()).unwrap(),
                expected
            );
            viewers.push(viewer);
        }
        let mut extra = fleet.socket(&path, Some(&qa), None).await.unwrap();
        assert_eq!(
            watch_message(&mut extra).await,
            Message::text(r#"{"state":"full"}"#)
        );
        let mut event = json!({"direct":true,"flow":1,"step":1,"action":"type","characters":7,"status":"running"});
        let data = serde_json::to_vec(&json!({"tool":agent::ACTIVITY,"arguments":event})).unwrap();
        stream.write_u32(data.len() as u32).await.unwrap();
        stream.write_all(&data[..3]).await.unwrap();
        stream.flush().await.unwrap();
        for viewer in &mut viewers {
            assert_eq!(
                watch_message(viewer).await,
                Message::Binary(super::png().into())
            );
        }
        eventually("capture while receiving a partial command", async || {
            actions.captures.load(Ordering::SeqCst) > 1
        })
        .await;
        stream.write_all(&data[3..]).await.unwrap();
        stream.flush().await.unwrap();
        assert!(matches!(
            agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
            Reply::Done { .. }
        ));
        for viewer in &mut viewers {
            let update = watch_message(viewer).await;
            assert_eq!(
                serde_json::from_str::<Value>(update.to_text().unwrap()).unwrap(),
                event
            );
        }
        event["text"] = json!("private");
        agent::send(
            &mut stream,
            &json!({"tool":agent::ACTIVITY,"arguments":event}),
            MAX_REQUEST,
        )
        .await
        .unwrap();
        assert!(matches!(
            agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
            Reply::Failed { .. }
        ));
        if end == "release" {
            use tether_hub_link::watch::capture::{ENABLED, Marker};
            let enable = Marker::Enable { exports: true }.request();
            agent::send(&mut stream, &enable, MAX_REQUEST)
                .await
                .unwrap();
            assert!(
                matches!(agent::receive(&mut stream, MAX_REPLY).await.unwrap(), Reply::Done { text } if text == ENABLED)
            );
            let meta = json!({"flow":2,"attempt":1,"steps":2,"refined":false,"name":"Demo"});
            let result = json!({"status":"passed","yaml":"# MCP capture verified on try 1 (2 recorded steps).\nname: Demo\nsteps: [clear_state, launch]\n"});
            let mut messages = vec![(
                json!({"capture":"verify","verification":meta}),
                json!({"verification":meta}),
            )];
            for (step, action) in [(1, "clear_state"), (2, "launch")] {
                for status in ["running", "passed"] {
                    let item = json!({"flow":2,"step":step,"action":action,"status":status});
                    let mut expected = item.clone();
                    expected["verification"] = meta.clone();
                    messages.push((item, expected));
                }
            }
            messages.push((
                json!({"capture":"result","flow":2,"result":result}),
                json!({"verification":meta,"result":result}),
            ));
            for (arguments, expected) in messages {
                agent::send(
                    &mut stream,
                    &json!({"tool":agent::ACTIVITY,"arguments":arguments}),
                    MAX_REQUEST,
                )
                .await
                .unwrap();
                assert!(matches!(
                    agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
                    Reply::Done { .. }
                ));
                for viewer in &mut viewers {
                    let message = watch_message(viewer).await;
                    assert_eq!(
                        serde_json::from_str::<Value>(message.to_text().unwrap()).unwrap(),
                        expected
                    );
                }
            }
        }
        match end {
            "release" => {
                agent::send(&mut stream, &empty("disconnect_device"), MAX_REQUEST)
                    .await
                    .unwrap();
                assert!(matches!(
                    agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
                    Reply::Released
                ));
            }
            "eof" => drop(stream),
            "takeover" => actions.held.store(false, Ordering::SeqCst),
            _ => {
                let account = ok(fleet.get("/api/account", &cookie).await);
                ok(send(
                    &fleet,
                    &cookie,
                    "POST",
                    "/api/account",
                    json!({"action":"revoke","id":account["tokens"][0]["id"]}),
                )
                .await);
            }
        }
        for viewer in &mut viewers {
            assert_eq!(
                watch_message(viewer).await,
                Message::text(r#"{"state":"ended"}"#)
            );
        }
        assert_eq!(ok(fleet.get(directory, &qa).await)["items"], json!([]));
        let mut late = fleet.socket(&path, Some(&cookie), None).await.unwrap();
        assert_eq!(
            watch_message(&mut late).await,
            Message::text(r#"{"state":"ended"}"#)
        );
        eventually("released", async || !actions.held.load(Ordering::SeqCst)).await;
    }
    assert_eq!(
        ok(fleet.get("/api/v1/runs", &cookie).await)["items"],
        json!([])
    );
    mac.stop().await;
    fleet.stop().await;
}

/// A device whose image translates another processor's code runs more than one ABI. A build that
/// holds none of them is refused by the hub, which names both sides, and nothing is sent.
#[tokio::test]
async fn a_build_without_code_for_any_abi_of_the_device_is_refused_before_it_is_sent() {
    let mut fleet = Fleet::start("foreign-abi").await;
    let admin = admin(&fleet).await;
    let token = ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Device","host":false,"write":false,"devices":true}),
    )
    .await);
    let key = token["token"].as_str().unwrap();
    let auth = format!("Bearer {key}");
    // The first has no native code, and runs anywhere.
    add(&fleet, &admin).await;
    let foreign = super::multipart("notes.apk", &super::apk_with(&["armeabi-v7a"]), &[]);
    ok(super::upload(&fleet, &admin, "/api/v1/builds", foreign).await);
    let actions = Arc::new(TestMac {
        disposable_android: true,
        traits: Some(tether_hub_link::device_traits::DeviceTraits {
            abi: vec!["x86_64".into(), "arm64-v8a".into()],
            ..Default::default()
        }),
        ..Default::default()
    });
    let page = PageServer::start("mac").await;
    let host = fleet
        .connect_actions(&fleet.add_mac("Worker"), &page, actions.clone(), true)
        .await;
    let devices = async || {
        ok(fleet
            .send("GET", "/api/v1/devices", &[("authorization", &auth)], "")
            .await)
    };
    eventually("the emulator with its ABIs", async || {
        devices().await["items"][0]["traits"]["abi"] == json!(["x86_64", "arm64-v8a"])
    })
    .await;
    let listed = devices().await;
    let session = listed["items"][0]["sessionId"].as_str().unwrap();
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut stream = WsByteStream::new(
        dial.open(&format!("/api/v1/devices/{session}"), key)
            .await
            .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    let mut install = async |id: u32| {
        let request = Request {
            tool: "install_app".into(),
            arguments: json!({"buildId":id}).as_object().unwrap().clone(),
        };
        agent::send(&mut stream, &request, MAX_REQUEST)
            .await
            .unwrap();
        agent::receive::<Reply>(&mut stream, MAX_REPLY)
            .await
            .unwrap()
    };
    let Reply::Failed { message } = install(2).await else {
        panic!("a build for 32-bit ARM alone was installed")
    };
    assert_eq!(
        message,
        "This APK has native code for armeabi-v7a only, and this device needs x86_64 or arm64-v8a."
    );
    assert_eq!(actions.install_calls.load(Ordering::SeqCst), 0);
    assert!(matches!(install(1).await, Reply::Done { .. }));
    drop(stream);
    host.stop().await;
    fleet.stop().await;
}

/// Sending a stored build to a device reads a file the hub already has, so it does not wait for
/// the turns of uploads, even when stalled uploads hold every one of them.
#[tokio::test]
async fn install_app_does_not_need_an_upload_turn() {
    let mut fleet = Fleet::start("install-while-uploading").await;
    let admin = admin(&fleet).await;
    let token = async |fields: Value| {
        let token = ok(send(&fleet, &admin, "POST", "/api/account", fields).await);
        token["token"].as_str().unwrap().to_owned()
    };
    let key =
        token(json!({"action":"token","name":"Device","host":false,"write":false,"devices":true}))
            .await;
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Agents"),
            &page,
            Arc::new(TestMac::default()),
            true,
        )
        .await;
    assert_eq!(add(&fleet, &admin).await["id"], 1);
    let auth = format!("Bearer {key}");
    let list = async || {
        ok(fleet
            .send("GET", "/api/v1/devices", &[("authorization", &auth)], "")
            .await)
    };
    eventually("the emulator is listed", async || {
        list().await["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|device| device["kind"] == "emulator")
    })
    .await;
    let listed = list().await;
    let emulator = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|device| device["kind"] == "emulator")
        .unwrap()["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Two people's CI tokens each start two build uploads and then send nothing: every upload
    // turn is held, four by each person.
    let developer = colleague(&fleet, &admin, "developer").await;
    let mut stalled = Vec::new();
    for index in 0..4 {
        let fields =
            json!({"action":"token","name":format!("CI {index}"),"host":false,"write":true});
        let owner = if index < 2 { &admin } else { &developer };
        let writer = ok(send(&fleet, owner, "POST", "/api/account", fields).await)["token"]
            .as_str()
            .unwrap()
            .to_owned();
        for _ in 0..2 {
            let mut stream = tokio::net::TcpStream::connect(fleet.address).await.unwrap();
            let start = format!(
                "POST /api/v1/builds HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {writer}\r\nContent-Type: multipart/form-data; boundary=TestBoundary\r\nContent-Length: 1000000\r\n\r\n--TestBoundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.apk\"\r\n\r\n",
                fleet.host()
            );
            stream.write_all(start.as_bytes()).await.unwrap();
            stalled.push(stream);
        }
    }
    sleep(Duration::from_millis(500)).await;

    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut stream = WsByteStream::new(
        dial.open(&format!("/api/v1/devices/{emulator}"), &key)
            .await
            .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    let request = Request {
        tool: "install_app".into(),
        arguments: json!({"buildId":1}).as_object().unwrap().clone(),
    };
    agent::send(&mut stream, &request, MAX_REQUEST)
        .await
        .unwrap();
    let reply = agent::receive::<Reply>(&mut stream, MAX_REPLY)
        .await
        .unwrap();
    drop(stream);
    drop(stalled);
    mac.stop().await;
    fleet.stop().await;
    match reply {
        Reply::Done { text } => assert_eq!(text, "Installed"),
        Reply::Failed { message } => panic!("install_app failed: {message}"),
        _ => panic!("install_app answered something else"),
    }
}

#[tokio::test]
async fn only_opted_in_hosts_and_device_tokens_can_open_a_device_circuit() {
    let mut fleet = Fleet::start("device-agent").await;
    let admin = admin(&fleet).await;
    let account = "/api/account";
    let path = "/api/v1/devices";
    let token = ok(send(
        &fleet,
        &admin,
        "POST",
        account,
        json!({
            "action":"token", "name":"Device", "host":false, "write":false, "devices":true
        }),
    )
    .await);
    let key = token["token"].as_str().unwrap();
    let auth = format!("Bearer {key}");
    let headers = [("authorization", auth.as_str())];
    assert_eq!(
        fleet.get(path, &admin).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        fleet
            .send(
                "GET",
                path,
                &[("authorization", &auth), ("origin", &fleet.origin())],
                ""
            )
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        fleet
            .send("POST", "/api/v1/runs", &headers, "{}")
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    for write in [false, true] {
        let read = ok(send(
            &fleet,
            &admin,
            "POST",
            account,
            json!({
                "action":"token", "name":"Reports", "host":false, "write":write
            }),
        )
        .await);
        let bearer = format!("Bearer {}", read["token"].as_str().unwrap());
        assert_eq!(
            fleet
                .send("GET", path, &[("authorization", &bearer)], "")
                .await
                .status,
            StatusCode::FORBIDDEN
        );
    }
    let page = PageServer::start("mac").await;
    let actions = Arc::new(TestMac::default());
    let held = actions.held.clone();
    let replaced = actions.replaced.clone();
    let retirement = actions.clone();
    let ordinary = fleet
        .connect_actions(
            &fleet.add_mac("Browser"),
            &page,
            StandIn::new("Browser"),
            true,
        )
        .await;
    let unsupervised = fleet
        .connect_actions(&fleet.add_mac("No holds"), &page, actions.clone(), false)
        .await;
    let mac = fleet
        .connect_actions(&fleet.add_mac("Agents"), &page, actions, true)
        .await;
    let list = async || ok(fleet.send("GET", path, &headers, "").await);
    eventually("only the opted-in virtual devices", async || {
        list().await["items"].as_array().unwrap().len() == 2
    })
    .await;
    let listed = list().await;
    assert_eq!(listed["items"][0]["host"], "Agents");
    let route_for = |kind: &str| {
        let item = listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|device| device["kind"] == kind)
            .unwrap();
        format!("{path}/{}", item["sessionId"].as_str().unwrap())
    };
    let route = route_for("simulator");
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    assert!(fleet.socket(&route, Some(&admin), None).await.is_err());
    assert!(dial.open(&format!("{path}/physical"), key).await.is_err());
    assert_eq!(add(&fleet, &admin).await["id"], 1);
    let ios = ok(super::upload(
        &fleet,
        &admin,
        "/api/v1/builds",
        super::multipart("Notes.app.zip", &super::simulator_bundle(), &[]),
    )
    .await);
    assert_eq!(ios["id"], 2);
    for kind in ["simulator", "emulator"] {
        let mut stream = WsByteStream::new(dial.open(&route_for(kind), key).await.unwrap());
        assert!(matches!(
            agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
            Reply::Ready
        ));
        let variables = Request {
            tool:"launch_app".into(),
            arguments:json!({"buildId":if kind=="simulator" {2} else {1},"environment":{"QA_FIXTURE":"test-only"},"terminate_running":true}).as_object().unwrap().clone(),
        };
        agent::send(&mut stream, &variables, MAX_REQUEST)
            .await
            .unwrap();
        let reply: Reply = agent::receive(&mut stream, MAX_REPLY).await.unwrap();
        if kind == "simulator" {
            assert!(matches!(reply,Reply::Done{text} if text=="Launched with settings"));
        } else {
            assert!(
                matches!(reply,Reply::Failed{message} if message.contains("iOS simulator") && !message.contains("test-only"))
            );
        }
        let mut install = async |arguments: serde_json::Value| {
            let request = Request {
                tool: "install_app".into(),
                arguments: arguments.as_object().unwrap().clone(),
            };
            agent::send(&mut stream, &request, MAX_REQUEST)
                .await
                .unwrap();
            agent::receive::<Reply>(&mut stream, MAX_REPLY)
                .await
                .unwrap()
        };
        for args in [
            json!({"buildId":0}),
            json!({"buildId":999}),
            json!({"buildId":1,"path":"/tmp/other.apk"}),
            json!({"buildId":1,"bytes":12}),
        ] {
            assert!(matches!(install(args).await, Reply::Failed { .. }));
        }
        let response = install(json!({"buildId":1})).await;
        if kind == "simulator" {
            assert!(matches!(response, Reply::Failed { message } if message.contains("matching")));
        } else {
            assert!(matches!(response, Reply::Done { text } if text == "Installed"));
            ok(send(
                &fleet,
                &admin,
                "PATCH",
                "/api/v1/builds/1",
                json!({"status_label":"Done"}),
            )
            .await);
            assert!(
                matches!(install(json!({"buildId":1})).await, Reply::Failed { message } if message.contains("Done"))
            );
        }
        drop(stream);
        eventually("release after install", async || {
            !held.load(Ordering::SeqCst)
        })
        .await;
    }
    ok(send(
        &fleet,
        &admin,
        "PATCH",
        "/api/v1/builds/1",
        json!({"status_label":"In Progress"}),
    )
    .await);
    let mut emulator = WsByteStream::new(dial.open(&route_for("emulator"), key).await.unwrap());
    assert!(matches!(
        agent::receive(&mut emulator, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    for (arguments, allowed) in [
        (json!({"buildId":1,"bundle_id":"com.example.notes"}), true),
        (json!({"buildId":1,"bundle_id":"com.example.Notes"}), false),
        (json!({"buildId":1,"bundle_id":null}), false),
        (json!({"buildId":1,"device":"other"}), false),
        (json!({"buildId":987}), false),
    ] {
        let request = Request {
            tool: "check_flow".into(),
            arguments: arguments.as_object().unwrap().clone(),
        };
        agent::send(&mut emulator, &request, MAX_REQUEST)
            .await
            .unwrap();
        let reply = agent::receive(&mut emulator, MAX_REPLY).await.unwrap();
        assert_eq!(
            matches!(reply, Reply::Done { text } if text == "flow-ready"),
            allowed
        );
    }
    let launch = Request {
        tool: "launch_app".into(),
        arguments: json!({"buildId":1}).as_object().unwrap().clone(),
    };
    agent::send(&mut emulator, &launch, MAX_REQUEST)
        .await
        .unwrap();
    assert!(
        matches!(agent::receive(&mut emulator, MAX_REPLY).await.unwrap(), Reply::Done { text } if text == "Launched")
    );
    drop(emulator);
    eventually("release after launch", async || {
        !held.load(Ordering::SeqCst)
    })
    .await;
    // Disconnect after reservation but before the provider finishes
    // preparing. Both sides must retire this claim before its 10 s timeout.
    retirement.stall_claim.store(true, Ordering::SeqCst);
    let abandoned = dial.open(&route, key).await.unwrap();
    eventually("claim in preparation", async || held.load(Ordering::SeqCst)).await;
    drop(abandoned);
    timeout(
        Duration::from_secs(3),
        eventually("abandoned claim released", async || {
            !held.load(Ordering::SeqCst)
        }),
    )
    .await
    .unwrap();
    retirement.stall_claim.store(false, Ordering::SeqCst);

    // Reuse the same ID on the same live Mac. The old connection must
    // close without requiring another tool call or revoking the token.
    let mut stale = WsByteStream::new(dial.open(&route, key).await.unwrap());
    assert!(matches!(
        agent::receive(&mut stale, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    replaced.store(true, Ordering::SeqCst);
    mac.devices_changed();
    assert!(
        timeout(
            Duration::from_secs(5),
            agent::receive::<Reply>(&mut stale, MAX_REPLY)
        )
        .await
        .unwrap()
        .is_err()
    );
    eventually("release after device replacement", async || {
        !held.load(Ordering::SeqCst)
    })
    .await;
    for revoke in [false, true] {
        let mut stream = WsByteStream::new(dial.open(&route, key).await.unwrap());
        assert!(matches!(
            agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
            Reply::Ready
        ));
        assert!(held.load(Ordering::SeqCst));
        let request = Request {
            tool: "query_ui_tree".into(),
            arguments: Default::default(),
        };
        agent::send(&mut stream, &request, MAX_REQUEST)
            .await
            .unwrap();
        let reply = agent::receive(&mut stream, MAX_REPLY).await.unwrap();
        assert!(matches!(reply, Reply::Done { text } if text.len()==200_000));
        if revoke {
            let settings = ok(fleet.get(account, &admin).await);
            assert_eq!(settings["tokens"][0]["devices"], true);
            ok(send(
                &fleet,
                &admin,
                "POST",
                account,
                json!({"action":"revoke","id":settings["tokens"][0]["id"]}),
            )
            .await);
            assert!(
                timeout(
                    Duration::from_secs(4),
                    agent::receive::<Reply>(&mut stream, MAX_REPLY)
                )
                .await
                .unwrap()
                .is_err()
            );
            assert!(dial.open(&route, key).await.is_err());
        } else {
            let close = Request {
                tool: "disconnect_device".into(),
                arguments: Default::default(),
            };
            retirement.retire_on_release.store(true, Ordering::SeqCst);
            agent::send(&mut stream, &close, MAX_REQUEST).await.unwrap();
            eventually("retiring before release acknowledgement", async || {
                list().await["items"].as_array().unwrap().is_empty()
            })
            .await;
            retirement.resume_release.notify_one();
            assert!(matches!(
                agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
                Reply::Released
            ));
            retirement.retired.store(false, Ordering::SeqCst);
            mac.devices_changed();
            eventually("replacement available", async || {
                list().await["items"].as_array().unwrap().len() == 2
            })
            .await;
        }
        eventually("agent release", async || !held.load(Ordering::SeqCst)).await;
    }
    assert_eq!(page.count(), 0);
    mac.stop().await;
    ordinary.stop().await;
    unsupervised.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn pool_grants_bind_both_tokens_and_guard_known_session_routes() {
    let mut fleet = Fleet::start("device-pools").await;
    let cookie = admin(&fleet).await;
    let issue = async |name: &str, host: bool| {
        ok(send(
            &fleet,
            &cookie,
            "POST",
            "/api/account",
            json!({
                "action":"token","name":name,"host":host,"devices":!host,"write":false
            }),
        )
        .await)["token"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let host = issue("Worker", true).await;
    let allowed = issue("Allowed", false).await;
    let other = issue("Other", false).await;
    let settings = ok(fleet.get("/api/account", &cookie).await);
    let id = |name: &str| {
        &settings["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()["id"]
    };
    let policy = fleet.state_dir.join("device-pools.json");
    let configure = |mode: &str| {
        std::fs::write(
            &policy,
            json!([{"mac":id("Worker"),"mode":mode,"tokens":[id("Allowed")],"max_lease_seconds":2}]).to_string(),
        )
        .unwrap()
    };
    configure("shared");
    fleet.restart().await;
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let actions = Arc::new(TestMac {
        inspection: Some(probe.clone()),
        ..TestMac::default()
    });
    let mac = fleet
        .connect_actions_with_load(
            &host,
            &page,
            actions.clone(),
            true,
            Some(super::support::SteadyLoad::new(20, 20)),
        )
        .await;
    let list = async |hub: &Fleet, key: &str| {
        ok(hub
            .send(
                "GET",
                "/api/v1/devices",
                &[("authorization", &format!("Bearer {key}"))],
                "",
            )
            .await)
    };
    eventually("authorized device", async || {
        let list = list(&fleet, &allowed).await;
        list["items"][0]["sessionId"].is_string() && list["items"][0]["hostLoad"] != "unknown"
    })
    .await;
    let snapshot = list(&fleet, &allowed).await;
    let target = snapshot["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["kind"] == "simulator")
        .unwrap();
    let session = target["sessionId"].as_str().unwrap();
    let rev = target["revision"].as_str().unwrap();
    assert_eq!(list(&fleet, &other).await["items"], json!([]));
    for path in [
        format!("/api/v1/devices/{session}"),
        format!("/api/v1/devices/{session}?revision={rev}&wait=2"),
        format!("/api/v1/sessions/{session}/screenshot"),
    ] {
        assert_eq!(
            fleet
                .send(
                    "GET",
                    &path,
                    &[("authorization", &format!("Bearer {other}"))],
                    ""
                )
                .await
                .status,
            StatusCode::NOT_FOUND
        );
    }
    let explain = async |key: &str, query: &str| {
        ok(fleet
            .send(
                "GET",
                &format!("/api/v1/devices/explain?{query}"),
                &[("authorization", &format!("Bearer {key}"))],
                "",
            )
            .await)
    };
    let pin = format!("sessionId={session}&revision={rev}");
    let ready = explain(&allowed, &pin).await;
    assert_eq!(ready["status"], "ready");
    assert_eq!(ready["items"].as_array().unwrap().len(), 1);
    assert_eq!(ready["items"][0]["revision"], rev);
    assert_eq!(
        explain(&allowed, &format!("{pin}&capabilities=foldable")).await["status"],
        "incompatible"
    );
    assert_eq!(
        explain(
            &allowed,
            &format!("sessionId={session}&revision={}", "a".repeat(43))
        )
        .await["status"],
        "unknown"
    );
    let invisible = explain(&other, &pin).await;
    assert_eq!(invisible["status"], "unknown");
    assert_eq!(invisible["items"], json!([]));
    assert_eq!(
        invisible,
        explain(
            &other,
            &format!("sessionId={}&revision={rev}", "b".repeat(43))
        )
        .await
    );
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    assert_eq!(probe.boots.load(Ordering::SeqCst), 0);
    assert_eq!(list(&fleet, &allowed).await["items"][0]["busy"], false);
    assert_eq!(target["maxLeaseSeconds"], 2);
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let channel = format!("/api/v1/devices/{session}?revision={rev}");
    let mut stream = WsByteStream::new(dial.open(&channel, &allowed).await.unwrap());
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    let busy = explain(&allowed, &pin).await;
    assert_eq!(busy["status"], "busy");
    let mut loser = WsByteStream::new(dial.open(&channel, &allowed).await.unwrap());
    assert!(
        matches!(agent::receive::<Reply>(&mut loser, MAX_REPLY).await, Ok(Reply::Failed {message}) if message == agent::RESERVED)
    );
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    // Activity extends the normal idle timer, but cannot move this cutoff.
    sleep(Duration::from_millis(1000)).await;
    agent::send(
        &mut stream,
        &json!({"tool":"query_ui_tree","arguments":{}}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Done { .. }
    ));
    probe.stall.store(true, Ordering::SeqCst);
    agent::send(
        &mut stream,
        &json!({"tool":"query_ui_tree","arguments":{}}),
        MAX_REQUEST,
    )
    .await
    .unwrap();
    assert!(
        timeout(
            Duration::from_millis(1750),
            agent::receive::<Reply>(&mut stream, MAX_REPLY)
        )
        .await
        .unwrap()
        .is_err()
    );
    eventually("expired host hold", async || {
        !actions.held.load(Ordering::SeqCst)
    })
    .await;
    assert!(probe.reading.swap(false, Ordering::SeqCst));
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    // A discovery revision can disappear before the upgrade. Only an
    // automatic request may proceed with a still-authorized sibling.
    let absent = "x".repeat(43);
    let choices =
        format!("/api/v1/devices/any?wait=2&candidate={absent}.{rev}&candidate={session}.{rev}");
    assert!(dial.open(&choices, &allowed).await.is_err());
    // The excluded token gets no identity or claim, just as if every
    // revision disappeared. A WebSocket upgrade alone never grants access.
    let mut excluded = WsByteStream::new(
        dial.open_automatic_queue(&choices, &other, Instant::now() + Duration::from_secs(2))
            .await
            .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut excluded, MAX_REPLY).await.unwrap(),
        Reply::QueueInvalidated
    ));
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    // Lose a circuit after automatic dispatch, before a Mac can claim it.
    // The two-second pool cap must win over the normal ten-second handshake.
    // An ambiguous close cannot return an admission reply or redirect the job.
    probe.skip_next_open.store(true, Ordering::SeqCst);
    let started = Instant::now();
    let mut unanswered = WsByteStream::new(
        dial.open_automatic_queue(&choices, &allowed, started + Duration::from_secs(2))
            .await
            .unwrap(),
    );
    let closed = timeout(
        Duration::from_secs(5),
        agent::receive::<Reply>(&mut unanswered, MAX_REPLY),
    )
    .await
    .expect("pool cap must include circuit setup");
    assert!(closed.is_err());
    assert!(!probe.skip_next_open.load(Ordering::SeqCst));
    assert!(started.elapsed() >= Duration::from_secs(2));
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    assert!(!actions.held.load(Ordering::SeqCst));

    // A separate caller can reserve the same slot immediately after expiry.
    let mut automatic = WsByteStream::new(
        dial.open_automatic_queue(&choices, &allowed, Instant::now() + Duration::from_secs(2))
            .await
            .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut automatic, MAX_REPLY).await.unwrap(),
        Reply::Selected { session: selected, revision, .. } if selected == session && revision == rev
    ));
    assert_eq!(probe.claims.load(Ordering::SeqCst), 2);
    // Only a fraction of the last second remains. Releasing after that
    // fraction must not dispatch a second claim during the rounded slack.
    let wait = format!("/api/v1/devices/any?wait=1&candidate={session}.{rev}");
    let mut late = WsByteStream::new(
        dial.open_automatic_queue(&wait, &allowed, Instant::now() + Duration::from_millis(250))
            .await
            .unwrap(),
    );
    sleep(Duration::from_millis(450)).await;
    drop(automatic);
    let result = agent::receive(&mut late, MAX_REPLY).await.unwrap();
    assert_eq!(probe.claims.load(Ordering::SeqCst), 2, "late dispatch");
    assert!(matches!(
        result,
        Reply::Failed { message } if message == "Device queue wait expired."
    ));
    eventually("automatic release", async || {
        !actions.held.load(Ordering::SeqCst)
    })
    .await;
    let mut successor = WsByteStream::new(dial.open(&channel, &allowed).await.unwrap());
    assert!(matches!(
        agent::receive(&mut successor, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    drop(stream);
    assert!(actions.held.load(Ordering::SeqCst));
    drop(successor);
    eventually("successor release", async || {
        !actions.held.load(Ordering::SeqCst)
    })
    .await;
    let response = timeout(
        Duration::from_secs(5),
        fleet.send(
            "GET",
            &format!("/api/v1/sessions/{session}/screenshot"),
            &[("authorization", &format!("Bearer {allowed}"))],
            "",
        ),
    )
    .await
    .unwrap();
    assert_eq!(response.status, StatusCode::GATEWAY_TIMEOUT);
    assert!(probe.reading.load(Ordering::SeqCst));
    eventually("expired inspection", async || {
        !actions.held.load(Ordering::SeqCst)
    })
    .await;
    mac.stop().await;
    // Bind declarations to the original Mac, session, model and OS.
    std::fs::write(
        &policy,
        json!([{"mac":id("Worker"),"mode":"shared","tokens":[id("Allowed")],
        "profiles":[{"session_id":session,"model":"Phone + Pro","os_version":"26.0",
        "traits":"form=phone,abi=arm64,image=demo-26,gpu=metal,metro=yes"}]}])
        .to_string(),
    )
    .unwrap();
    fleet.restart().await;
    let mac = fleet
        .connect_actions_with_load(
            &host,
            &page,
            actions.clone(),
            true,
            Some(super::support::SteadyLoad::new(20, 20)),
        )
        .await;
    eventually("profile inventory", async || {
        list(&fleet, &allowed).await["items"][0]["hostLoad"]
            .as_str()
            .is_some_and(|l| l != "unknown")
    })
    .await;
    let check = async |token: &str, requirements: &str| {
        ok(fleet
            .send(
                "GET",
                &format!("/api/v1/devices/explain?sessionId={session}&require={requirements}"),
                &[("authorization", &format!("Bearer {token}"))],
                "",
            )
            .await)
    };
    let declared = check(&allowed, "abi=arm64,image=demo-26,metro=yes").await;
    assert_eq!(declared["status"], "ready");
    assert_eq!(
        declared["items"][0]["requirements"]["abi"]["source"],
        "operator"
    );
    let mismatch = check(&allowed, "abi=x86_64,gpu=metal").await;
    assert_eq!(mismatch["status"], "incompatible");
    assert_eq!(mismatch["items"][0]["missing"], json!(["abi"]));
    let uncertain = check(&allowed, "adb=yes,isolation=host").await;
    assert_eq!(uncertain["status"], "unknown");
    assert_eq!(
        uncertain["items"][0]["unknown"],
        json!(["adb", "isolation"])
    );
    assert_eq!(check(&other, "image=demo-26").await["items"], json!([]));
    actions.replaced.store(true, Ordering::SeqCst);
    mac.devices_changed();
    eventually("replacement invalidates the declared image", async || {
        check(&allowed, "image=demo-26").await["items"][0]["reason"] == "unreported"
    })
    .await;
    mac.stop().await;
    actions.replaced.store(false, Ordering::SeqCst);
    configure("single_use");
    fleet.restart().await;
    let mac = fleet.connect_actions(&host, &page, actions, true).await;
    eventually("shared Mac visible", async || {
        fleet
            .get("/api/fleet", &cookie)
            .await
            .text()
            .contains("Phone + Pro")
    })
    .await;
    assert_eq!(list(&fleet, &allowed).await["items"], json!([]));
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn automation_only_host_refuses_browser_routes_even_for_admin() {
    let mut fleet = Fleet::start("agent-only").await;
    let cookie = admin(&fleet).await;
    let host = fleet.add_mac("Worker");
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &host,
            &page,
            Arc::new(TestMac {
                dedicated: true,
                ..Default::default()
            }),
            true,
        )
        .await;
    let snapshot = ok(fleet.get("/api/fleet", &cookie).await);
    let row = &snapshot["hosts"][0];
    assert_eq!(row["browser_disabled"], true);
    assert_eq!(row["device_agent"], true);
    let id = row["id"].as_str().unwrap();
    for path in ["", "config.json", "ws"] {
        assert_eq!(
            fleet.get(&format!("/h/{id}/{path}"), &cookie).await.status,
            StatusCode::FORBIDDEN
        );
    }
    // A person who opens the Mac's link reads why, and is led back to Devices.
    let opened = fleet
        .send(
            "GET",
            &format!("/h/{id}/"),
            &[("cookie", &cookie), ("accept", "text/html")],
            "",
        )
        .await;
    assert_eq!(opened.status, StatusCode::FORBIDDEN);
    assert!(opened.text().contains("Reserved for automation"));
    assert!(opened.text().contains("href=\"/#macs\""));
    assert_eq!(
        send(
            &fleet,
            &cookie,
            "POST",
            &format!("/api/hosts/{id}/pairing"),
            json!({})
        )
        .await
        .status,
        StatusCode::FORBIDDEN
    );
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn fresh_pressure_prevents_inspection_and_returns_retryable_load_before_mac_claim() {
    let mut fleet = Fleet::start("hub-pressure").await;
    let cookie = admin(&fleet).await;
    let token = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Device","host":false,"write":false,"devices":true}),
    )
    .await);
    let key = token["token"].as_str().unwrap();
    let bearer = format!("Bearer {key}");
    let get = async |path: &str| {
        fleet
            .send("GET", path, &[("authorization", bearer.as_str())], "")
            .await
    };
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let mac = fleet
        .connect_actions_with_load(
            &fleet.add_mac("Busy"),
            &page,
            Arc::new(TestMac {
                inspection: Some(probe.clone()),
                ..Default::default()
            }),
            true,
            Some(super::support::SteadyLoad::new(20, 99)),
        )
        .await;
    let path = "/api/v1/devices?platform=ios";
    eventually("fresh load reported", async || {
        ok(get(path).await)["items"][0]["hostOverLimit"] == true
    })
    .await;
    let pressured = ok(get("/api/v1/devices/explain?platform=ios").await);
    assert_eq!(pressured["items"][0]["reason"], "host_pressure");
    let list = ok(get(path).await);
    let row = &list["items"][0];
    let id = row["sessionId"].as_str().unwrap();
    let revision = row["revision"].as_str().unwrap();
    let screen = get(&format!("/api/v1/sessions/{id}/screenshot")).await;
    assert_eq!(screen.status, StatusCode::CONFLICT);
    assert!(screen.text().contains("CPU or memory"));
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut channel = WsByteStream::new(
        dial.open(&format!("/api/v1/devices/{id}?revision={revision}"), key)
            .await
            .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut channel, MAX_REPLY).await.unwrap(),
        Reply::Waiting {
            reason: agent::Admission::Load
        }
    ));
    // Keep all tickets blocked by actual host pressure, including while
    // refreshing. A stalled client or a duplicate cannot authorize a claim.
    let queue = format!("/api/v1/devices/any?wait=8&candidate={id}.{revision}");
    let check = async |mode: &str| {
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut socket = WsByteStream::new(
            dial.open_refreshable_queue(&queue, key, deadline)
                .await
                .unwrap(),
        );
        assert!(matches!(
            agent::receive(&mut socket, MAX_REPLY).await.unwrap(),
            Reply::QueueRefresh
        ));
        match mode {
            "stall" => {}
            "duplicate" => agent::send(&mut socket, &(id, revision), 256)
                .await
                .unwrap(),
            "missing" => agent::send(&mut socket, &("x".repeat(43), revision), 256)
                .await
                .unwrap(),
            _ => agent::send(&mut socket, &Value::Null, 256).await.unwrap(),
        }
        let next = timeout(
            Duration::from_secs(4),
            agent::receive::<Reply>(&mut socket, MAX_REPLY),
        )
        .await
        .unwrap();
        if matches!(mode, "missing" | "empty") {
            assert!(matches!(next, Ok(Reply::QueueRefresh)));
        } else {
            assert!(next.is_err());
        }
    };
    tokio::join!(
        check("stall"),
        check("duplicate"),
        check("missing"),
        check("empty")
    );
    assert_eq!(probe.claims.load(Ordering::SeqCst), 0);
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn lost_revision_after_dispatch_never_authorizes_automatic_rediscovery() {
    invalidate_pending_claim(ClaimChange::Replace).await;
}

#[tokio::test]
async fn revoked_device_token_cannot_receive_a_late_automatic_grant() {
    invalidate_pending_claim(ClaimChange::RevokeAutomatic).await;
}

#[tokio::test]
async fn revoked_device_token_cannot_receive_a_late_pinned_grant() {
    invalidate_pending_claim(ClaimChange::RevokePinned).await;
}

#[tokio::test]
async fn capability_withdrawal_during_claim_cannot_grant_or_replay() {
    invalidate_pending_claim(ClaimChange::Withdraw).await;
}

enum ClaimChange {
    Replace,
    Withdraw,
    RevokeAutomatic,
    RevokePinned,
}

async fn invalidate_pending_claim(change: ClaimChange) {
    let mut fleet = Fleet::start(match change {
        ClaimChange::Replace => "queue-dispatched",
        ClaimChange::Withdraw => "queue-feature-withdrawal",
        ClaimChange::RevokeAutomatic => "queue-revoked",
        ClaimChange::RevokePinned => "pinned-revoked",
    })
    .await;
    let cookie = admin(&fleet).await;
    let token = ok(send(
        &fleet,
        &cookie,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Device","host":false,"write":false,"devices":true}),
    )
    .await);
    let key = token["token"].as_str().unwrap();
    let bearer = format!("Bearer {key}");
    let list = async || {
        ok(fleet
            .send(
                "GET",
                "/api/v1/devices?platform=ios",
                &[("authorization", &bearer)],
                "",
            )
            .await)
    };
    let page = PageServer::start("mac").await;
    let probe = Arc::new(Inspection::default());
    let actions = Arc::new(TestMac {
        inspection: Some(probe.clone()),
        ..Default::default()
    });
    actions.stall_claim.store(true, Ordering::SeqCst);
    let mac = fleet
        .connect_actions(&fleet.add_mac("Primary"), &page, actions.clone(), true)
        .await;
    let neighbor = Arc::new(Inspection::default());
    let other = fleet
        .connect_actions(
            &fleet.add_mac("Neighbor"),
            &page,
            Arc::new(TestMac {
                inspection: Some(neighbor.clone()),
                ..Default::default()
            }),
            true,
        )
        .await;
    eventually("both Macs", async || {
        list().await["items"].as_array().unwrap().len() == 2
    })
    .await;
    let snapshot = list().await;
    let mut path = String::from("/api/v1/devices/any?wait=5");
    for name in ["Primary", "Neighbor"] {
        let row = snapshot["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["host"] == name)
            .unwrap();
        if matches!(change, ClaimChange::RevokePinned) {
            path = format!(
                "/api/v1/devices/{}?revision={}&wait=5",
                row["sessionId"].as_str().unwrap(),
                row["revision"].as_str().unwrap()
            );
            break;
        }
        path.push_str(&format!(
            "&candidate={}.{}",
            row["sessionId"].as_str().unwrap(),
            row["revision"].as_str().unwrap()
        ));
    }
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let mut stream = WsByteStream::new(if matches!(change, ClaimChange::RevokePinned) {
        dial.open(&path, key).await.unwrap()
    } else {
        dial.open_automatic_queue(&path, key, Instant::now() + Duration::from_secs(2))
            .await
            .unwrap()
    });
    eventually("Mac entered claim", async || {
        actions.held.load(Ordering::SeqCst)
    })
    .await;
    if matches!(change, ClaimChange::Withdraw) {
        actions.withdraw_logs.store(true, Ordering::SeqCst);
        mac.devices_changed();
    } else if !matches!(change, ClaimChange::Replace) {
        let settings = ok(fleet.get("/api/account", &cookie).await);
        let id = settings["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["devices"] == true)
            .unwrap()["id"]
            .clone();
        ok(send(
            &fleet,
            &cookie,
            "POST",
            "/api/account",
            json!({"action":"revoke","id":id}),
        )
        .await);
        actions.resume_claim.notify_one();
    } else {
        actions.replaced.store(true, Ordering::SeqCst);
        mac.devices_changed();
    }
    // The Mac has already seen the claim. Never grant it or retry a sibling.
    let reply = timeout(
        Duration::from_secs(3),
        agent::receive::<Reply>(&mut stream, MAX_REPLY),
    )
    .await
    .unwrap();
    match reply {
        Ok(Reply::Ready) => panic!("late pinned grant"),
        Ok(Reply::Selected { .. }) => panic!("late automatic grant"),
        Ok(_) => panic!("unexpected reply after claim invalidation"),
        Err(_) => {}
    }
    eventually("stalled Mac released", async || {
        !actions.held.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(probe.claims.load(Ordering::SeqCst), 1);
    assert_eq!(neighbor.claims.load(Ordering::SeqCst), 0);
    mac.stop().await;
    other.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn verification_checks_a_successful_build_transfer_and_app_on_this_grant() {
    let fleet = Fleet::start("verified-install").await;
    let admin = admin(&fleet).await;
    let token = ok(send(
        &fleet,
        &admin,
        "POST",
        "/api/account",
        json!({
            "action":"token","name":"Device","host":false,"write":false,"devices":true
        }),
    )
    .await);
    let key = token["token"].as_str().unwrap();
    let page = PageServer::start("studio").await;
    let actions = Arc::new(TestMac::default());
    let _mac = fleet
        .connect_actions(&fleet.add_mac("Studio"), &page, actions.clone(), true)
        .await;
    let auth = format!("Bearer {key}");
    let devices = async || {
        ok(fleet
            .send("GET", "/api/v1/devices", &[("authorization", &auth)], "")
            .await)
    };
    eventually("device", async || {
        devices().await["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "emulator")
    })
    .await;
    let android = devices().await["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["kind"] == "emulator")
        .unwrap()["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    for id in 1..=2 {
        assert_eq!(add(&fleet, &admin).await["id"], id);
    }
    let check = |id| json!({"buildId":id,"bundle_id":"com.example.notes","requireInstalled":true});
    for round in 0..3 {
        let mut stream = WsByteStream::new(
            dial.open(&format!("/api/v1/devices/{android}"), key)
                .await
                .unwrap(),
        );
        assert!(matches!(
            agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
            Reply::Ready
        ));
        let mut call = async |tool: &str, args: Value| {
            agent::send(
                &mut stream,
                &Request {
                    tool: tool.into(),
                    arguments: args.as_object().unwrap().clone(),
                },
                MAX_REQUEST,
            )
            .await
            .unwrap();
            agent::receive::<Reply>(&mut stream, MAX_REPLY)
                .await
                .unwrap()
        };
        // Neither a matching app name nor a previous grant proves this install.
        assert!(matches!(
            call("check_flow", check(1)).await,
            Reply::Failed { .. }
        ));
        if round != 2 {
            assert!(matches!(
                call("install_app", json!({"buildId":1})).await,
                Reply::Done { .. }
            ));
            assert!(
                matches!(call("check_flow",check(1)).await,Reply::Done{text} if text=="build-ready")
            );
            assert!(matches!(
                call("check_flow", check(2)).await,
                Reply::Failed { .. }
            ));
            assert!(matches!(
                call(
                    "check_flow",
                    json!({"installation":"1:fake","bundle_id":"com.example.notes"})
                )
                .await,
                Reply::Failed { .. }
            ));
            assert!(matches!(
                call("check_flow", json!({"buildId":1,"requireInstalled":true})).await,
                Reply::Failed { .. }
            ));
            assert!(matches!(
                call(
                    "check_flow",
                    json!({"buildId":1,"bundle_id":"wrong.app","requireInstalled":true})
                )
                .await,
                Reply::Failed { .. }
            ));
            if round == 1 {
                actions.deny_install.store(true, Ordering::SeqCst);
                assert!(matches!(
                    call("install_app", json!({"buildId":2})).await,
                    Reply::Failed { .. }
                ));
                actions.deny_install.store(false, Ordering::SeqCst);
                assert!(matches!(
                    call("check_flow", check(1)).await,
                    Reply::Failed { .. }
                ));
                assert!(matches!(
                    call("install_app", json!({"buildId":1})).await,
                    Reply::Done { .. }
                ));
                actions.missing_app.store(true, Ordering::SeqCst);
                assert!(matches!(
                    call("check_flow", check(1)).await,
                    Reply::Failed { .. }
                ));
                actions.missing_app.store(false, Ordering::SeqCst);
                assert!(matches!(
                    call("check_flow", check(1)).await,
                    Reply::Failed { .. }
                ));
            }
        }
        if round == 2 {
            // The first browser download and a new agent transfer both see
            // a replacement of the same length. Neither can bless its digest.
            assert_eq!(actions.install_calls.load(Ordering::SeqCst), 4);
            for file in std::fs::read_dir(fleet.state_dir.join("library")).unwrap() {
                let path = file.unwrap().path();
                if path.is_file() {
                    let mut data = std::fs::read(&path).unwrap();
                    data[0] ^= 1;
                    std::fs::write(path, data).unwrap();
                }
            }
            let response = fleet.get("/api/v1/builds/1/file", &admin).await;
            assert!(response.status.is_client_error());
            agent::send(
                &mut stream,
                &Request {
                    tool: "install_app".into(),
                    arguments: json!({"buildId":1}).as_object().unwrap().clone(),
                },
                MAX_REQUEST,
            )
            .await
            .unwrap();
            assert!(
                agent::receive::<Reply>(&mut stream, MAX_REPLY)
                    .await
                    .is_err()
            );
            assert_eq!(actions.install_calls.load(Ordering::SeqCst), 4);
        }
        drop(stream);
        eventually("the original grant was released", async || {
            !actions.held.load(Ordering::SeqCst)
        })
        .await;
    }
}

#[tokio::test]
async fn ending_a_hold_with_disconnect_device_lets_the_accounts_waiting_request_in() {
    let mut fleet = Fleet::start_with_page("account-limit", |config| {
        config.settings = tether_hub::settings::Applied {
            limits: tether_hub::settings::Limits {
                devices_per_account: Some(1),
                ..Default::default()
            },
            ..Default::default()
        };
    })
    .await;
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
    let page = PageServer::start("mac").await;
    let mac = fleet
        .connect_actions(
            &fleet.add_mac("Agents"),
            &page,
            Arc::new(TestMac {
                twins: true,
                ..Default::default()
            }),
            true,
        )
        .await;
    let bearer = format!("Bearer {control}");
    let list = async || {
        ok(fleet
            .send("GET", "/api/v1/devices", &[("authorization", &bearer)], "")
            .await)
    };
    eventually("both devices", async || {
        list().await["items"].as_array().is_some_and(|items| {
            items.len() == 2 && items.iter().all(|item| item["sessionId"].is_string())
        })
    })
    .await;
    let items = list().await["items"].clone();
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let path = |item: &Value, wait: &str| {
        format!(
            "/api/v1/devices/{}?revision={}{wait}",
            item["sessionId"].as_str().unwrap(),
            item["revision"].as_str().unwrap()
        )
    };
    let mut first = WsByteStream::new(dial.open(&path(&items[0], ""), &control).await.unwrap());
    assert!(matches!(
        agent::receive(&mut first, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    // The same account asks for the other device: it waits, though that device is free.
    let waiting = {
        let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
        let path = path(&items[1], "&wait=20");
        let control = control.clone();
        tokio::spawn(async move {
            let mut second = WsByteStream::new(dial.open(&path, &control).await.unwrap());
            let reply = agent::receive(&mut second, MAX_REPLY).await.unwrap();
            (reply, second)
        })
    };
    sleep(Duration::from_millis(500)).await;
    assert!(!waiting.is_finished(), "the account is at its limit");
    agent::send(
        &mut first,
        &Request {
            tool: "disconnect_device".into(),
            arguments: Default::default(),
        },
        MAX_REQUEST,
    )
    .await
    .unwrap();
    assert!(matches!(
        agent::receive(&mut first, MAX_REPLY).await.unwrap(),
        Reply::Released
    ));
    let (reply, _second) = timeout(Duration::from_secs(3), waiting)
        .await
        .expect("the waiting request gets its device within moments")
        .unwrap();
    assert!(matches!(reply, Reply::Ready));
    mac.stop().await;
    fleet.stop().await;
}

#[tokio::test]
async fn private_watch_only_reaches_the_device_owner_including_after_reconnect_and_revocation() {
    let mut fleet = Fleet::start("private-device-watch").await;
    let admin_cookie = admin(&fleet).await;
    let owner = colleague(&fleet, &admin_cookie, "developer").await;
    let token = ok(send(
        &fleet,
        &owner,
        "POST",
        "/api/account",
        json!({"action":"token","name":"Device","host":false,"write":false,"devices":true}),
    )
    .await);
    let key = token["token"].as_str().unwrap();
    let writer = ok(send(
        &fleet,
        &owner,
        "POST",
        "/api/account",
        json!({"action":"token","name":"CI","host":false,"write":true,"devices":false}),
    )
    .await);
    let auth = format!("Bearer {key}");
    let dial = Dialer::new(HubAddress::parse(&fleet.origin()).unwrap()).unwrap();
    let page = PageServer::start("mac").await;
    let actions = Arc::new(TestMac::default());
    let mac = fleet
        .connect_actions(&fleet.add_mac("Agents"), &page, actions.clone(), true)
        .await;
    let list = async || {
        ok(fleet
            .send("GET", "/api/v1/devices", &[("authorization", &auth)], "")
            .await)
    };
    eventually("device ready", async || {
        list().await["items"][0]["sessionId"].is_string()
    })
    .await;
    let session = list().await["items"][0]["sessionId"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut stream = WsByteStream::new(
        dial.open(&format!("/api/v1/devices/{session}"), key)
            .await
            .unwrap(),
    );
    assert!(matches!(
        agent::receive(&mut stream, MAX_REPLY).await.unwrap(),
        Reply::Ready
    ));
    let mut share = async |arguments: Value| {
        agent::send(
            &mut stream,
            &Request {
                tool: agent::SHARE.into(),
                arguments: arguments.as_object().unwrap().clone(),
            },
            MAX_REQUEST,
        )
        .await
        .unwrap();
        agent::receive::<Reply>(&mut stream, MAX_REPLY)
            .await
            .unwrap()
    };
    for wrong in [
        json!({"ownerOnly":true,"dashboard":true}),
        json!({"ownerOnly":false}),
    ] {
        assert!(matches!(share(wrong).await, Reply::Failed { .. }));
    }
    let Reply::WatchingPrivate { id, .. } = share(json!({"ownerOnly":true})).await else {
        panic!("missing confirmation")
    };
    let path = format!("/api/watch/{id}");
    let ended = Message::text(r#"{"state":"ended"}"#);
    for who in [&admin_cookie, &owner] {
        assert_eq!(
            ok(fleet.get("/api/account/live", who).await)["items"],
            json!([])
        );
    }
    let post = async |route: &str, body: Value| {
        ok(fleet
            .send(
                "POST",
                route,
                &[
                    (
                        "authorization",
                        &format!("Bearer {}", writer["token"].as_str().unwrap()),
                    ),
                    ("content-type", "application/json"),
                ],
                body.to_string(),
            )
            .await)
    };
    let run = post(
        "/api/v1/runs",
        json!({"client":"test","flows":[{"name":"One"}]}),
    )
    .await;
    let run = run["id"].as_str().unwrap();
    let attach = post(
        &format!("/api/v1/runs/{run}/device"),
        json!({"watchId":id,"deviceId":session,"sessionId":format!("{run}-0")}),
    )
    .await;
    assert_eq!(attach["watchLinked"], false);
    let mut denied = fleet
        .socket(&path, Some(&admin_cookie), None)
        .await
        .unwrap();
    assert_eq!(watch_message(&mut denied).await, ended);
    assert_eq!(actions.captures.load(Ordering::SeqCst), 0);
    let watch = async || {
        let mut viewer = fleet.socket(&path, Some(&owner), None).await.unwrap();
        assert_eq!(
            watch_message(&mut viewer).await,
            Message::text(r#"{"state":"live"}"#)
        );
        assert_eq!(
            watch_message(&mut viewer).await,
            Message::Binary(super::png().into())
        );
        viewer
    };
    drop(watch().await);
    let mut viewer = watch().await;
    // Even with a cached frame and a valid administrator session there is no way in.
    let mut denied = fleet
        .socket(&path, Some(&admin_cookie), None)
        .await
        .unwrap();
    assert_eq!(watch_message(&mut denied).await, ended);
    let account = ok(fleet.get("/api/account", &owner).await);
    ok(send(
        &fleet,
        &owner,
        "POST",
        "/api/account",
        json!({"action":"revoke","id":account["tokens"][0]["id"]}),
    )
    .await);
    assert_eq!(watch_message(&mut viewer).await, ended);
    let mut late = fleet.socket(&path, Some(&owner), None).await.unwrap();
    assert_eq!(watch_message(&mut late).await, ended);
    eventually("hold ended", async || !actions.held.load(Ordering::SeqCst)).await;
    mac.stop().await;
    fleet.stop().await;
}
