//! Scripted Macs for the routes that need a device. One connects like a real one, lists a
//! simulator and an emulator, lets an agent hold the simulator, offers files and its screen to a
//! hold and answers reads. The other is a lab Mac that only lends enrolled phones.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use tether_hub_link::agent::{self, DeviceAgent, Reply, Request};
use tether_hub_link::baseline::report::{Report, Summary};
use tether_hub_link::capacity::{
    AgentCapacity, MacCapacity, MemoryCapacity, PlatformCapacity, Weights,
};
use tether_hub_link::device_traits::DeviceTraits;
use tether_hub_link::lab::LabSummary;
use tether_hub_link::lease::scope::LeaseConfig;
use tether_hub_link::lease::screen::{
    Code as ScreenCode, Codec, Feed, Format, Inputs, Options, Pictures, ScreenDevice, Touch,
    Touched,
};
use tether_hub_link::lease::server::{LeaseDevice, Outcome};
use tether_hub_link::lease::{Code, DeviceOperation, Feature};
use tether_hub_link::protocol::{HostEvent, RuntimeInventory, SessionSummary, StartSummary};
use tether_hub_link::{DeviceSummary, HostActions, MemberRef};
use tokio_util::sync::CancellationToken;

use super::fixtures::png;
use super::support::StandIn;

/// A Linux host reports an Android emulator. Keep this separate from the Mac
/// that lends phones, so the guide observes both the system and the lab fields.
pub struct LinuxWorker;

#[async_trait]
impl HostActions for LinuxWorker {
    fn allows_agents(&self) -> bool {
        true
    }

    fn agents_only(&self) -> bool {
        true
    }

    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err("No browser on this worker.".into())
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        let mut row = StandIn::new("Worker emulator").devices[0].clone();
        row.id = "worker-emulator".into();
        row.platform = "Android".into();
        row.kind = "emulator".into();
        row.os_version = Some("35".into());
        row.state = "unavailable".into();
        row.unavailable_reason = Some("The image is not installed.".into());
        vec![row]
    }
}

#[derive(Clone)]
pub struct ScriptedMac {
    base: Arc<StandIn>,
    held: Arc<AtomicBool>,
    /// Where a hold's files go. None makes this the lab Mac, which offers none.
    files: Option<PathBuf>,
    /// The member who holds the Mac's iPad.
    holder: String,
}

impl ScriptedMac {
    pub fn new(files: PathBuf, holder: String) -> Self {
        Self {
            base: StandIn::new("Test iPhone"),
            held: Arc::default(),
            files: Some(files),
            holder,
        }
    }

    pub fn lab() -> Self {
        Self {
            base: StandIn::new("Lab phone"),
            held: Arc::default(),
            files: None,
            holder: String::new(),
        }
    }

    /// An enrolled phone that is ready and one that is unplugged, as a lab Mac lists them.
    fn lab_rows(&self) -> Vec<DeviceSummary> {
        let row = |id: &str, platform: &str, state: &str, reason: Option<&str>| {
            let mut device = self.base.devices[0].clone();
            device.id = id.into();
            device.name = id.into();
            device.kind = "physical".into();
            device.platform = platform.into();
            device.lab = Some(LabSummary {
                tags: vec!["demo".into()],
                state: state.into(),
                reason: reason.map(Into::into),
                form: Some("phone".into()),
            });
            device
        };
        vec![
            row("lab-ios-0123abcd", "iOS", "ready", None),
            row(
                "lab-android-4567cdef",
                "android",
                "absent",
                Some("unplugged"),
            ),
        ]
    }
}

#[async_trait]
impl HostActions for ScriptedMac {
    async fn start_pairing(
        &self,
        requester: &str,
        member: Option<MemberRef>,
    ) -> Result<String, String> {
        self.base.start_pairing(requester, member).await
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        if self.files.is_none() {
            return self.lab_rows();
        }
        let mut devices = self.base.devices.clone();
        let mut android = devices[0].clone();
        devices[0].model = Some("Phone".into());
        devices[0].capabilities = vec!["ui_tree".into(), "logs".into()].into();
        devices[0].tags = vec!["ci".into()];
        devices[0].traits = DeviceTraits {
            abi: vec!["arm64".into()],
            gpu: Some("hardware".into()),
            form: Some("phone".into()),
            model_key: Some("apple/iphone-17-pro".into()),
            retention: Some("kept".into()),
        };
        android.id = "test-emulator".into();
        android.name = "Test Pixel".into();
        android.kind = "emulator".into();
        android.platform = "Android".into();
        android.state = "shutdown".into();
        android.model = Some("Pixel".into());
        // Waiting for its turn to start.
        android.start = Some(StartSummary {
            reason: "another_starting".into(),
            until: 1_900_000_000,
        });
        // Held by a member who lost the connection.
        let mut held = devices[0].clone();
        held.id = "test-held".into();
        held.model = Some("Tablet".into());
        held.name = "Test iPad".into();
        held.service_tier = Some("lean".into());
        held.session = Some(SessionSummary {
            installation: None,
            installation_event: None,
            id: Some("session-1".into()),
            state: "waiting".into(),
            holder: "member".into(),
            member: Some(MemberRef {
                id: self.holder.clone(),
                name: "Someone".into(),
            }),
            since: 1,
            until: Some(1_900_000_000),
        });
        let mut broken = devices[0].clone();
        broken.id = "test-broken".into();
        broken.model = Some("Watch".into());
        broken.name = "Test Watch".into();
        broken.state = "unavailable".into();
        broken.unavailable_reason = Some("The runtime is not installed.".into());
        devices.extend([android, held, broken]);
        devices
    }

    /// A Mac whose owner lowered its limits while three simulators ran.
    async fn capacity(&self) -> Option<MacCapacity> {
        self.files.as_ref()?;
        Some(MacCapacity {
            ios: PlatformCapacity {
                running: 3,
                limit: Some(2),
                over_limit: true,
                agents: 1,
                next: Some("ios_limit".into()),
                ..PlatformCapacity::default()
            },
            android: PlatformCapacity {
                starting: 1,
                ..PlatformCapacity::default()
            },
            limit: Some(2),
            over_limit: true,
            agents: Some(AgentCapacity {
                held: 1.0,
                limit: 4.0,
            }),
            weights: Weights {
                ios: 1.0,
                slim: 0.5,
                android: 2.0,
            },
            memory: Some(MemoryCapacity {
                estimated_gb: 4.5,
                budget_gb: 24.0,
            }),
            start_seconds: Some(660),
        })
    }

    fn reports_traits(&self) -> bool {
        self.files.is_some()
    }

    fn reports_runtimes(&self) -> bool {
        true
    }

    async fn runtimes(&self) -> Option<RuntimeInventory> {
        Some(RuntimeInventory {
            available: vec!["iOS 27.0".into()],
            missing: vec!["watchOS".into()],
        })
    }

    fn reports_baselines(&self) -> bool {
        self.files.is_some()
    }

    async fn baselines(&self) -> Option<(Report, Vec<HostEvent>)> {
        let row = |name: &str, kind: &str, stale: Option<&str>| Summary {
            name: name.into(),
            version: 1,
            kind: kind.into(),
            platform: "ios".into(),
            digest: "ab".repeat(32),
            stale: stale.map(Into::into),
        };
        let pool = vec![
            row("phone", "recipe", None),
            row("shop", "image", Some("runtime_changed")),
        ];
        let report = Report {
            device: None,
            pool: Some(pool),
            removes: false,
            learns: None,
        };
        Some((report, Vec::new()))
    }

    fn supports_rescan(&self) -> bool {
        true
    }

    async fn rescan(&self) {}

    fn allows_agents(&self) -> bool {
        true
    }

    fn agents_only(&self) -> bool {
        self.files.is_none()
    }

    fn lab_devices(&self) -> bool {
        self.files.is_none()
    }

    fn restarts_with_build(&self) -> bool {
        self.files.is_some()
    }

    fn supports_screen_previews(&self) -> bool {
        self.files.is_some()
    }

    async fn screen_preview(&self, _device: &str) -> Option<Vec<u8>> {
        Some(tether_hub_link::preview::sample(147, 320, 100))
    }

    fn lease(&self) -> Option<LeaseConfig> {
        Some(LeaseConfig {
            folder: self.files.clone()?,
            features: vec![Feature::Files, Feature::Screen],
            ports: None,
            keep_free: tether_hub_link::lease::MIN_FREE_BYTES,
        })
    }

    fn agent(
        &self,
        _device: String,
        _size: tether_hub_link::watch::FrameSize,
    ) -> Option<Arc<dyn DeviceAgent>> {
        Some(Arc::new(self.clone()))
    }
}

#[async_trait]
impl DeviceAgent for ScriptedMac {
    async fn claim(&self) -> Result<(), agent::ClaimError> {
        self.held.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn renew(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        Some(png())
    }

    async fn release(&self) {
        self.held.store(false, Ordering::SeqCst);
    }

    async fn call(&self, request: Request, _: CancellationToken) -> Reply {
        match request.tool.as_str() {
            "screenshot" => {
                let format = request.arguments["format"].as_str().unwrap_or("png");
                let bytes = if format == "jpeg" {
                    b"\xff\xd8\xfftest-data\xff\xd9".to_vec()
                } else {
                    png()
                };
                Reply::Image {
                    mime: format!("image/{format}"),
                    data: STANDARD.encode(bytes),
                }
            }
            "query_ui_tree" if request.arguments.is_empty() => Reply::Done {
                text: json!({"screen": {"width": 320, "height": 640}, "elements": [{"label": "Example"}]})
                    .to_string(),
            },
            "query_ui_tree" => {
                let targets = request.arguments["reach"].as_array().unwrap();
                if targets.iter().any(|target| target["role"] == "broken") {
                    return Reply::Failed {
                        message: "The device stopped answering.".into(),
                    };
                }
                // One answer of every kind, in turn.
                let results: Vec<_> = targets
                    .iter()
                    .enumerate()
                    .map(|(i, target)| {
                        let frame = &target["frame"];
                        match i % 5 {
                            0 => json!({"state": "reachable", "atCentre": true, "frame": frame,
                                "point": [frame["x"].as_f64().unwrap() + 1.0, frame["y"].as_f64().unwrap() + 1.0]}),
                            1 => json!({"state": "occluded", "by": "Alert"}),
                            2 => json!({"state": "offscreen"}),
                            3 => json!({"state": "missing", "candidates": 0}),
                            _ => json!({"state": "unknown", "reason": "Not checked."}),
                        }
                    })
                    .collect();
                Reply::Done {
                    text: json!({"results": results}).to_string(),
                }
            }
            "boot_device" => Reply::Done { text: "Started".into() },
            _ => Reply::Failed { message: "Unsupported device operation or arguments.".into() },
        }
    }

    async fn installed(&self, _: &str, _: CancellationToken) -> bool {
        false
    }

    async fn install(&self, _: &agent::build::Staged, _: CancellationToken) -> Reply {
        Reply::Failed {
            message: "Unsupported".into(),
        }
    }

    fn lease_device(&self) -> Option<Arc<dyn LeaseDevice>> {
        Some(Arc::new(StillScreen))
    }
}

/// A device whose screen shows no picture and takes no input.
struct StillScreen;

impl Feed for StillScreen {
    fn keyframe(&self) {}
}

#[async_trait]
impl LeaseDevice for StillScreen {
    async fn run(&self, _: DeviceOperation, _: CancellationToken) -> Outcome {
        Code::Unsupported.into()
    }

    fn screen(&self) -> Option<Arc<dyn ScreenDevice>> {
        Some(Arc::new(StillScreen))
    }
}

#[async_trait]
impl ScreenDevice for StillScreen {
    async fn inputs(&self) -> Inputs {
        Inputs {
            features: Vec::new(),
            fingers: 0,
        }
    }

    async fn open(
        &self,
        options: Options,
        pictures: Arc<Pictures>,
    ) -> Result<Box<dyn Feed>, ScreenCode> {
        let codec = match options.jpeg_fps {
            Some(_) => Codec::Jpeg,
            None => Codec::H264,
        };
        pictures.format(Format {
            codec,
            width: 320,
            height: 640,
            point_width: 320.0,
            point_height: 640.0,
            scale: 1.0,
            orientation: "portrait".into(),
        });
        Ok(Box::new(StillScreen))
    }

    async fn touch(&self, _: &[Touch]) -> Touched {
        Touched {
            result: Err(ScreenCode::Unsupported),
            down: false,
        }
    }

    async fn lift(&self) -> bool {
        true
    }
}
