//! A lab phone through the real path of a fleet hold, with fakes at both ends: the enrollment
//! file, the lab check and its marker, the device sessions' claim (a fake Swift host), the pinned
//! tool session with an operation on the phone, the release, and the cleanup once the device
//! sessions are done with the phone.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Map;
use tether_core::device::DeviceRegistry;
use tether_core::host::{ApprovalDecision, ApprovalProvider, ApprovalRequest, NoObserver};
use tether_core::lab::hold::fake::{FakeProbe, iphone};
use tether_core::lab::hold::{LabOptions, PhoneState};
use tether_core::lab::store::Phase;
use tether_core::lab::{Condition, LabHost, LabStore, enroll};
use tether_core::model::DeviceState;
use tether_core::testing::FakeBackend;
use tether_core::tools::ToolHost;
use tether_hub_link::agent::{
    Admission, ClaimError, DeviceAgent, PREPARE_CAPTURE, PREPARE_NETWORK, Reply, Request, local,
};
use tether_hub_link::lease::markers::HoldMarkers;
use tether_hub_link::watch::FrameSize;

use super::*;

const PHONE: &str = "FAKE-PHONE";
/// Where the test's Mac keeps track of its holds.
const LEASE_FOLDER: &str = "Lease Files";

struct Deny;

#[async_trait]
impl ApprovalProvider for Deny {
    async fn decide(&self, _: ApprovalRequest) -> ApprovalDecision {
        ApprovalDecision::Deny
    }
}

/// The Swift host's device sessions, as far as a lab hold sees them.
#[derive(Default)]
struct Sessions {
    store: Mutex<Option<LabStore>>,
    /// Every request, in order, with whether the lab marker was in the file at that moment.
    log: Mutex<Vec<(String, bool)>>,
    refuse_claims: AtomicBool,
    /// The phone went away while it was held.
    stopped: AtomicBool,
    /// Refuse claims with this sentence.
    refusal: Mutex<Option<String>>,
    held: AtomicBool,
    /// A call under way when the hold ended: the device sessions are not done until it returns.
    late_call: AtomicBool,
}

impl Sessions {
    fn marked(&self) -> bool {
        self.store
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|store| !store.read().unwrap().holds.is_empty())
    }

    fn log(&self, entry: &str) {
        let marked = self.marked();
        self.log.lock().unwrap().push((entry.into(), marked));
    }

    fn entries(&self) -> Vec<(String, bool)> {
        self.log.lock().unwrap().clone()
    }
}

#[async_trait]
impl FfiHubLinkHost for Sessions {
    async fn rescan(&self) {}
    async fn runtimes(&self) -> Option<FfiRuntimeInventory> {
        None
    }
    async fn start_pairing(
        &self,
        _: String,
        _: Option<FfiFleetMember>,
    ) -> Result<String, FfiHubLinkError> {
        Err(FfiHubLinkError::Refused {
            message: "No pairing.".into(),
        })
    }
    async fn capacity(&self) -> Option<crate::capacity::FfiMacCapacity> {
        None
    }
    async fn devices(&self) -> Vec<FfiHubDevice> {
        Vec::new()
    }
    async fn agent_access(
        &self,
        device: String,
        _: String,
        request: FfiAgentRequest,
    ) -> FfiAgentAccess {
        assert_eq!(device, PHONE, "the device sessions hear the tools' ID");
        self.log(&format!("{request:?}"));
        let refusal = self.refusal.lock().unwrap().clone();
        match request {
            FfiAgentRequest::Claim if refusal.is_some() => FfiAgentAccess::Refused {
                message: refusal.unwrap_or_default(),
            },
            FfiAgentRequest::Claim if self.refuse_claims.load(Ordering::SeqCst) => {
                FfiAgentAccess::Capacity
            }
            FfiAgentRequest::Claim => {
                self.held.store(true, Ordering::SeqCst);
                FfiAgentAccess::Granted
            }
            FfiAgentRequest::Renew if self.stopped.load(Ordering::SeqCst) => {
                FfiAgentAccess::Refused {
                    message: tether_hub_link::agent::DEVICE_STOPPED.into(),
                }
            }
            FfiAgentRequest::Renew if self.held.load(Ordering::SeqCst) => FfiAgentAccess::Granted,
            _ => FfiAgentAccess::Refused {
                message: "Not held.".into(),
            },
        }
    }
    async fn begin_agent_start(&self, _: String, _: String) -> crate::device_holds::FfiStartAnswer {
        crate::device_holds::FfiStartAnswer::Refused {
            sentence: "No starts.".into(),
        }
    }
    async fn agent_start_refusal(&self, _: String, _: String, _: bool) -> Option<String> {
        None
    }
    async fn end_agent_start(&self, _: String, _: String) {}
    async fn release_agent(&self, _: String, _: String) {
        self.log("Release");
        self.held.store(false, Ordering::SeqCst);
    }
    async fn restore_after_hold(&self, _: String, _: String, _: Arc<FfiHoldRestore>) -> bool {
        false
    }
    async fn restore_leftover(&self, _: String, _: Arc<FfiHoldRestore>) {}
    async fn device_settled(&self, _: String) -> bool {
        !self.held.load(Ordering::SeqCst) && !self.late_call.load(Ordering::SeqCst)
    }
    async fn flow_video(&self, _: String, _: String, _: FfiFlowVideoRequest) -> FfiFlowVideoResult {
        FfiFlowVideoResult::Unavailable
    }
    async fn flow_network(
        &self,
        _: String,
        _: String,
        _: FfiFlowNetworkRequest,
    ) -> Option<FfiFlowNetworkState> {
        None
    }
    async fn session_grace(&self, _: u64) {}
    async fn disconnect_grace(&self, _: u64) {}
    async fn members(&self, _: Vec<String>, _: Vec<String>, _: bool) {}
    async fn confirmed_sessions(&self, _: Vec<FfiConfirmedSession>) {}
    fn asks_about_unwanted_devices(&self) -> bool {
        false
    }
    async fn unwanted_devices(&self, _: Vec<String>) {}
    fn manages_devices(&self) -> bool {
        false
    }
    fn agents_only(&self) -> bool {
        true
    }
    fn single_use(&self) -> bool {
        false
    }
    async fn admission(&self, _: Option<u32>, _: Option<u32>) {}
    async fn end_session(
        &self,
        _: String,
        _: String,
        _: Option<String>,
        _: bool,
    ) -> Option<String> {
        None
    }
    async fn transfer_session(
        &self,
        _: String,
        _: String,
        _: String,
        _: String,
        _: String,
    ) -> Option<String> {
        None
    }
    fn screen_previews(&self) -> bool {
        false
    }
    async fn screen_preview(&self, _: String) -> Option<Vec<u8>> {
        None
    }
    fn status_changed(&self, _: FfiHubLinkStatus) {}
}

struct Path {
    dir: tempfile::TempDir,
    sessions: Arc<Sessions>,
    probe: Arc<FakeProbe>,
    lab: Arc<LabHost>,
    tools: Arc<ToolHost>,
    alias: String,
}

async fn path() -> Path {
    let dir = tempfile::tempdir().unwrap();
    let store = LabStore::new(dir.path());
    let probe = FakeProbe::with(vec![iphone(PHONE, "HW-A")]);
    probe
        .state()
        .apps
        .insert(PHONE.into(), vec!["com.example.kept".into()]);
    let request = enroll::Request {
        id: PHONE,
        tags: None,
        allow_network: false,
        automatic: false,
        keep_new_apps: None,
    };
    let checked = enroll::check(&store, None, &*probe, &request)
        .await
        .unwrap();
    let alias = enroll::enroll(&store, None, &*probe, &request, &checked, 1)
        .await
        .unwrap()
        .phone
        .alias;
    let sessions = Arc::new(Sessions::default());
    *sessions.store.lock().unwrap() = Some(LabStore::new(dir.path()));
    let lab = Arc::new(
        LabHost::new(
            LabStore::new(dir.path()),
            probe.clone(),
            LabOptions::default(),
        )
        .with_gate(Arc::new(lab::SwiftSessions {
            sessions: sessions.clone(),
            lease_folder: Some(dir.path().join(LEASE_FOLDER)),
        })),
    );
    lab.tick().await;
    // The registry lists the enrolled phone, as the daemon's filtered backends do.
    let backend = Arc::new(FakeBackend::new());
    let mut devices = tether_core::testing::sample_devices("fake");
    devices[2].state = DeviceState::Booted;
    devices[2].unavailability_reason = None;
    assert_eq!(devices[2].id.as_str(), PHONE);
    backend.set_devices(devices);
    let mut tools = ToolHost::new(
        DeviceRegistry::new(vec![backend]),
        Arc::new(Deny),
        Arc::new(NoObserver),
    );
    tools.holds = Some(Arc::new(
        tether_core::device_holds::fake::FakeDeviceHolds::default(),
    ));
    Path {
        dir,
        sessions,
        probe,
        lab,
        tools: Arc::new(tools),
        alias,
    }
}

impl Path {
    fn open(&self) -> Arc<dyn DeviceAgent> {
        self.open_as(&self.alias).expect("the alias opens an agent")
    }

    fn open_as(&self, device: &str) -> Option<Arc<dyn DeviceAgent>> {
        tether_device_agent::open(tether_device_agent::Opening {
            host: Arc::new(swift::Sessions(self.sessions.clone(), None)),
            tools: self.tools.clone(),
            device: device.into(),
            watch_size: FrameSize::negotiated(None),
            lab: Some(self.lab.clone()),
            watching: true,
            unattended: false,
            ports: None,
            adb: None,
            start_seconds: 360,
            folder: self.dir.path().join(LEASE_FOLDER),
            shell: None,
            screens: None,
        })
    }

    fn phase(&self) -> Option<Phase> {
        self.lab
            .store()
            .read()
            .unwrap()
            .holds
            .get(&self.alias)
            .map(|hold| hold.phase)
    }

    fn state(&self) -> PhoneState {
        self.lab.snapshot()[0].state
    }

    async fn until_ready(&self) {
        for _ in 0..200 {
            if self.state() == PhoneState::Ready && self.phase().is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the phone never became ready: {:?}", self.state());
    }
}

fn screenshot() -> Request {
    Request {
        tool: "screenshot".into(),
        arguments: Map::new(),
    }
}

#[tokio::test]
async fn a_hold_goes_through_the_lab_check_the_device_sessions_and_the_cleanup() {
    let path = path().await;
    let agent = path.open();
    agent.claim().await.expect("the phone is granted");
    // The marker was written before the device sessions were asked.
    assert_eq!(path.sessions.entries()[0], ("Claim".into(), true));
    assert_eq!(path.phase(), Some(Phase::Held));
    assert!(agent.renew().await);
    let reply = agent
        .call(screenshot(), tokio_util::sync::CancellationToken::new())
        .await;
    assert!(
        !matches!(reply, Reply::Failed { .. }),
        "the held phone answers"
    );
    // A flow may run on the phone as it is; local access belongs to virtual devices.
    for tool in [PREPARE_NETWORK, PREPARE_CAPTURE, "check_flow"] {
        let request = Request {
            tool: tool.into(),
            arguments: Map::new(),
        };
        let reply = agent
            .call(request, tokio_util::sync::CancellationToken::new())
            .await;
        assert!(matches!(reply, Reply::Done { .. }), "{tool}");
    }
    for tool in [local::CHECK, local::CHECK_SHUTDOWN] {
        let request = Request {
            tool: tool.into(),
            arguments: Map::new(),
        };
        match agent
            .call(request, tokio_util::sync::CancellationToken::new())
            .await
        {
            Reply::Failed { message, .. } => {
                assert!(
                    message.contains("virtual devices only"),
                    "{tool}: {message}"
                );
            }
            _ => panic!("{tool} ran on a lab phone"),
        }
    }
    // The hold installed an app; the cleanup must remove it.
    path.probe
        .state()
        .apps
        .get_mut(PHONE)
        .unwrap()
        .push("com.example.installed".into());
    // A late call is still under way when the hold ends.
    path.sessions.late_call.store(true, Ordering::SeqCst);
    agent.release().await;
    assert!(
        path.sessions
            .entries()
            .iter()
            .any(|(entry, _)| entry == "Release")
    );
    assert_eq!(path.phase(), Some(Phase::Cleaning));
    assert_eq!(path.state(), PhoneState::Cleaning);
    // The release's own cleanup and the periodic check both meet the unsettled device sessions.
    tokio::task::yield_now().await;
    path.lab.tick().await;
    assert!(
        path.probe.state().uninstalled.is_empty(),
        "no cleanup while the device sessions still run a call"
    );
    path.sessions.late_call.store(false, Ordering::SeqCst);
    path.until_ready().await;
    assert_eq!(
        path.probe.state().uninstalled,
        [(PHONE.to_owned(), "com.example.installed".to_owned())]
    );
    // After the hold, the tools no longer reach the phone through this agent.
    let reply = agent
        .call(screenshot(), tokio_util::sync::CancellationToken::new())
        .await;
    assert!(matches!(reply, Reply::Failed { .. }));
}

#[tokio::test]
async fn the_cleanup_waits_for_an_install_the_hold_left_behind() {
    let path = path().await;
    let agent = path.open();
    agent.claim().await.unwrap();
    // What a hold's cut-off install leaves in the lease folder.
    let session = path.dir.path().join(LEASE_FOLDER).join("session");
    std::fs::create_dir_all(&session).unwrap();
    let hold = session.join("0123456789abcdef0123456789abcdef");
    let _markers = HoldMarkers::begin(&hold, &path.alias).unwrap();
    let marker = std::fs::read_dir(&session).unwrap().next().unwrap();
    let running = marker.unwrap().path().with_extension("running");
    std::fs::write(&running, "shutdown").unwrap();

    agent.release().await;
    tokio::task::yield_now().await;
    path.lab.tick().await;
    assert_eq!(path.phase(), Some(Phase::Cleaning));
    assert_eq!(path.state(), PhoneState::Cleaning);
    // The app lands after the hold, and is removed before the phone is offered again.
    path.probe
        .state()
        .apps
        .get_mut(PHONE)
        .unwrap()
        .push("com.example.late".into());
    assert!(path.probe.state().uninstalled.is_empty());
    std::fs::remove_file(&running).unwrap();
    path.until_ready().await;
    assert_eq!(
        path.probe.state().uninstalled,
        [(PHONE.to_owned(), "com.example.late".to_owned())]
    );
}

#[tokio::test]
async fn a_claim_the_device_sessions_refuse_takes_the_marker_back() {
    let path = path().await;
    path.sessions.refuse_claims.store(true, Ordering::SeqCst);
    let agent = path.open();
    assert!(agent.claim().await.is_err());
    assert_eq!(
        path.phase(),
        None,
        "no marker, so no cleanup of an untouched phone"
    );
    assert_eq!(path.state(), PhoneState::Ready);
    assert!(path.probe.state().uninstalled.is_empty());
    // The next agent gets the phone.
    path.sessions.refuse_claims.store(false, Ordering::SeqCst);
    let next = path.open();
    next.claim().await.expect("granted after the refusal");
    next.release().await;
    path.until_ready().await;
}

#[tokio::test]
async fn a_refusal_of_the_device_sessions_never_tells_the_phones_name() {
    let path = path().await;
    *path.sessions.refusal.lock().unwrap() = Some("You have no session on Test iPhone.".into());
    let refused = path.open().claim().await.unwrap_err();
    assert_eq!(
        refused.to_string(),
        "The lab phone is not available. Try again shortly."
    );
    assert_eq!(path.phase(), None);
    // Why a claim has to wait is still said.
    *path.sessions.refusal.lock().unwrap() = None;
    path.sessions.refuse_claims.store(true, Ordering::SeqCst);
    assert!(matches!(
        path.open().claim().await,
        Err(ClaimError::Waiting(Admission::Capacity))
    ));
}

#[tokio::test]
async fn a_phone_that_is_not_ready_never_reaches_the_device_sessions() {
    let path = path().await;
    // Locked a moment ago: the last check still found it ready, the look at the claim does not.
    path.probe.state().attached[0].condition = Condition::Locked;
    assert!(path.open().claim().await.is_err());
    assert!(path.sessions.entries().is_empty());
    assert_eq!(path.phase(), None);
    // Gone for two checks: it waits for the cleanup of its return.
    path.probe.state().attached.clear();
    path.lab.tick().await;
    path.lab.tick().await;
    assert!(path.open().claim().await.is_err());
    assert!(path.sessions.entries().is_empty());
    assert_eq!(path.phase(), Some(Phase::Cleaning));
}

#[tokio::test]
async fn a_phone_that_goes_during_a_hold_keeps_it_until_the_holder_has_heard() {
    let path = path().await;
    let agent = path.open();
    agent.claim().await.unwrap();
    assert!(agent.renew().await && !agent.stopped());
    path.sessions.stopped.store(true, Ordering::SeqCst);
    // Only the device sessions know it, so it is learnt by asking them.
    assert!(!agent.stopped());
    assert!(agent.renew().await && agent.stopped());
    // The phone is back, and it is still another one than this hold worked on.
    path.sessions.stopped.store(false, Ordering::SeqCst);
    assert!(agent.renew().await && agent.stopped());
    // Whoever else ends the hold ends it at once.
    path.sessions.held.store(false, Ordering::SeqCst);
    assert!(!agent.renew().await);
}

#[test]
fn a_real_device_id_or_a_name_opens_no_agent() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let path = path().await;
        for guess in [PHONE, "HW-A", "Test iPhone", "lab-ios-ffffffff"] {
            if let Some(agent) = path.open_as(guess) {
                assert!(agent.claim().await.is_err(), "{guess} was granted");
            }
        }
        assert!(path.sessions.entries().is_empty());
    });
}

#[tokio::test]
async fn a_cleanup_that_hangs_holds_up_no_other_phone() {
    let dir = tempfile::tempdir().unwrap();
    let store = LabStore::new(dir.path());
    let probe = FakeProbe::with(vec![iphone("PHONE-A", "HW-A"), iphone("PHONE-B", "HW-B")]);
    let mut aliases = Vec::new();
    for id in ["PHONE-A", "PHONE-B"] {
        let request = enroll::Request {
            id,
            tags: None,
            allow_network: false,
            automatic: false,
            keep_new_apps: None,
        };
        let checked = enroll::check(&store, None, &*probe, &request)
            .await
            .unwrap();
        let enrolled = enroll::enroll(&store, None, &*probe, &request, &checked, 1)
            .await
            .unwrap();
        aliases.push(enrolled.phone.alias);
    }
    // Both phones were held when the last host stopped, each with an app to remove.
    let stopped = LabHost::new(
        LabStore::new(dir.path()),
        probe.clone(),
        LabOptions::default(),
    );
    for alias in &aliases {
        stopped.begin_hold(alias, "client-1").await.unwrap();
    }
    drop(stopped);
    {
        let mut state = probe.state();
        for id in ["PHONE-A", "PHONE-B"] {
            state
                .apps
                .insert(id.into(), vec![format!("com.example.{id}")]);
        }
    }
    // Whichever is first in the file hangs.
    let mut order = [("PHONE-A", &aliases[0]), ("PHONE-B", &aliases[1])];
    order.sort_by_key(|(_, alias)| (*alias).clone());
    let [(slow, _), (_, quick)] = order;
    probe.state().slow.insert(
        format!("com.example.{slow}"),
        Arc::new(tokio::sync::Notify::new()),
    );
    let host = Arc::new(LabHost::new(
        LabStore::new(dir.path()),
        probe.clone(),
        LabOptions::default(),
    ));
    let _lab = lab::Lab::run(host.clone(), Duration::from_millis(20));
    for _ in 0..200 {
        let ready = host
            .snapshot()
            .iter()
            .any(|phone| phone.alias == *quick && phone.state == PhoneState::Ready);
        if ready {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the other phone was never cleaned");
}
