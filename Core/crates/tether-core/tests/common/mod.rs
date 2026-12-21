//! Shared fakes for the integration tests.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value};
use tether_core::device::DeviceRegistry;
use tether_core::host::*;
use tether_core::model::Recording;
use tether_core::testing::{FakeBackend, FakeSession};
use tether_core::tools::{HostPaths, ToolHost, ToolSession};

/// The takeover fixtures script each answer for one phone. They never reserve
/// background work. Real device hosts bind renewals to their original grant.
pub struct ScriptedHold(
    pub Arc<dyn tether_core::device_holds::DeviceHolds>,
    pub String,
);

#[async_trait]
impl tether_core::device_holds::WorkPermit for ScriptedHold {
    async fn renew(&self) -> Result<(), String> {
        self.0.agent_call(&self.1).await
    }

    async fn begin(&self) -> Option<Box<dyn tether_core::device_holds::AgentWork>> {
        panic!("this fixture has no background work")
    }
}

/// Answers from a script; `None` in the script means "never answer". Counts withdrawn questions.
#[derive(Default)]
pub struct ScriptedApprovals {
    script: Mutex<VecDeque<Option<ApprovalDecision>>>,
    pub asked: Mutex<Vec<ApprovalRequest>>,
    pub withdrawn: Arc<AtomicUsize>,
}

impl ScriptedApprovals {
    pub fn new(script: Vec<Option<ApprovalDecision>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            ..Default::default()
        })
    }

    pub fn asked_titles(&self) -> Vec<String> {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.title.clone())
            .collect()
    }
}

struct Withdrawn(Arc<AtomicUsize>, bool);

impl Drop for Withdrawn {
    fn drop(&mut self) {
        if !self.1 {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[async_trait]
impl ApprovalProvider for ScriptedApprovals {
    async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
        self.asked.lock().unwrap().push(request);
        let next = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Some(ApprovalDecision::Deny));
        let mut guard = Withdrawn(self.withdrawn.clone(), false);
        match next {
            Some(decision) => {
                guard.1 = true;
                decision
            }
            None => std::future::pending().await,
        }
    }
}

#[derive(Default)]
pub struct Feed {
    pub activities: Mutex<Vec<AgentActivity>>,
    pub statuses: Mutex<Vec<ServerStatus>>,
}

impl Feed {
    /// The last published state of each activity, in the order they started.
    pub fn finished(&self) -> Vec<AgentActivity> {
        let all = self.activities.lock().unwrap();
        let mut order: Vec<String> = Vec::new();
        for activity in all.iter() {
            if !order.contains(&activity.id) {
                order.push(activity.id.clone());
            }
        }
        order
            .iter()
            .map(|id| all.iter().rev().find(|a| &a.id == id).unwrap().clone())
            .collect()
    }
}

impl ServerObserver for Feed {
    fn status_changed(&self, status: ServerStatus) {
        self.statuses.lock().unwrap().push(status);
    }
    fn activity(&self, activity: AgentActivity) {
        self.activities.lock().unwrap().push(activity);
    }
}

#[derive(Default)]
pub struct FakeRecorder {
    pub recording: Mutex<Option<Recording>>,
}

#[async_trait]
impl RecordingService for FakeRecorder {
    async fn start_recording(
        &self,
        device_id: &str,
        path: Option<PathBuf>,
    ) -> Result<Recording, String> {
        let mut slot = self.recording.lock().unwrap();
        if slot.is_some() {
            return Err("A recording is already running.".into());
        }
        let path = path.unwrap_or_else(|| PathBuf::from("/tmp/Fake Recording.mov"));
        let recording = Recording {
            device_id: device_id.into(),
            path: path.to_string_lossy().into_owned(),
            started_at: std::time::SystemTime::now(),
        };
        *slot = Some(recording.clone());
        Ok(recording)
    }

    async fn stop_recording(&self, _device_id: &str) -> Result<PathBuf, String> {
        match self.recording.lock().unwrap().take() {
            Some(recording) => Ok(PathBuf::from(recording.path)),
            None => Err("Nothing is recording.".into()),
        }
    }
}

pub fn scratch_dir(tag: &str) -> PathBuf {
    let folder =
        std::env::temp_dir().join(format!("tether-{tag}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

pub struct Harness {
    pub backend: Arc<FakeBackend>,
    pub approvals: Arc<ScriptedApprovals>,
    pub feed: Arc<Feed>,
    pub host: Arc<ToolHost>,
    pub session: ToolSession,
    pub home: PathBuf,
}

pub fn host(
    approvals: Arc<ScriptedApprovals>,
    feed: Arc<Feed>,
    backend: Arc<FakeBackend>,
) -> (ToolHost, PathBuf) {
    let registry = DeviceRegistry::new(vec![backend]);
    let mut host = ToolHost::new(registry, approvals, feed);
    let home = scratch_dir("home");
    host.paths = HostPaths::for_home(home.clone());
    host.reviews = Arc::new(tether_core::review::ReviewStore::new(home.join("reviews")));
    host.recording = Some(Arc::new(FakeRecorder::default()));
    host.handoff = Some(Arc::new(FixedHandoff(HandoffOutcome::Done)));
    (host, home)
}

impl Harness {
    pub fn new(script: Vec<Option<ApprovalDecision>>) -> Self {
        Self::with(script, |_| {})
    }

    pub fn with(
        script: Vec<Option<ApprovalDecision>>,
        configure: impl FnOnce(&mut ToolHost),
    ) -> Self {
        let backend = Arc::new(FakeBackend::new());
        let approvals = ScriptedApprovals::new(script);
        let feed = Arc::new(Feed::default());
        let (mut host, home) = host(approvals.clone(), feed.clone(), backend.clone());
        configure(&mut host);
        let host = Arc::new(host);
        let session = ToolSession::new(host.clone(), AgentClient::new("Test Agent"));
        Self {
            backend,
            approvals,
            feed,
            host,
            session,
            home,
        }
    }

    pub fn phone(&self) -> Arc<FakeSession> {
        self.backend.fake_session("FAKE-IPHONE").unwrap()
    }

    pub async fn call(
        &self,
        tool: &str,
        arguments: Value,
    ) -> Result<tether_core::tools::ToolOutput, tether_core::tools::ToolFailure> {
        let map: Map<String, Value> = match arguments {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        self.session.call(tool, &map).await
    }

    pub async fn text(&self, tool: &str, arguments: Value) -> String {
        match self.call(tool, arguments).await {
            Ok(output) => {
                assert!(
                    !output.is_error,
                    "{tool} returned an error: {}",
                    output.joined_text()
                );
                output.joined_text()
            }
            Err(failure) => panic!("{tool} failed: {failure}"),
        }
    }
}

pub async fn eventually(mut check: impl FnMut() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("condition never became true");
}
