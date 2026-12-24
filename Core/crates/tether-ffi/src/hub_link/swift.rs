//! What Swift implements for the hub's agents, as `tether-device-agent` asks for it: the Mac's
//! device sessions ([`FfiHubLinkHost`]) and its devices' ports ([`FfiDevicePorts`]).

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use tether_device_agent::{
    AgentHost, DevicePorts, HoldAnswer, HoldRequest, HoldRestore, StartAnswer, VideoAnswer,
    VideoRequest,
};
use tether_hub_link::lease::ports::broker::{Family, Socket};

use super::{
    FfiAgentAccess, FfiAgentRequest, FfiFlowVideoRequest, FfiFlowVideoResult, FfiHubLinkHost,
};
use crate::device_holds::FfiStartAnswer;
use crate::{on_runtime, runtime};

/// A TCP socket on this Mac's loopback interface, as the process that owns it sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiLoopbackSocket {
    /// Whether it is on `::1` rather than `127.0.0.1`.
    pub ipv6: bool,
    pub local_port: u16,
    /// The port at the other end, or none for a socket that listens.
    pub remote_port: Option<u16>,
}

/// What this Mac knows about the ports of its virtual devices. Implemented in Swift
/// (`DevicePorts` in `Packages/TetherHost`).
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiDevicePorts: Send + Sync {
    /// Whether a process of simulator `device` has `socket` now. False when that is unknown.
    async fn simulator_owns(&self, device: String, socket: FfiLoopbackSocket) -> bool;

    /// Whether Tether or another tool of this Mac needs loopback port `port`, also while nothing
    /// listens on it. Answers at once.
    fn reserves_port(&self, port: u16) -> bool;

    /// The loopback port the adb daemon of emulator `device` answers on, while it runs.
    async fn adb_port(&self, device: String) -> Option<u16>;

    /// `token` signed with the adb key that emulator `device` trusts.
    async fn adb_sign(&self, device: String, token: Vec<u8>) -> Option<Vec<u8>>;
}

/// What a hold changed on its device and has to be put back before the next owner gets it.
#[derive(uniffi::Object)]
pub struct FfiHoldRestore(HoldRestore);

#[uniffi::export]
impl FfiHoldRestore {
    /// Waits for a step that is still on its way, puts everything back and says whether all of it
    /// is. After false it can be called again and goes on with what is left. The work goes on
    /// when the caller stops waiting.
    pub async fn run(&self) -> bool {
        let restore = self.0.clone();
        on_runtime(async move { restore.run().await }).await
    }
}

/// Hands `host` what an ended run of this Mac did not put back. The device's agents wait for it
/// from before this returns.
pub(super) fn hand_over_leftovers(
    lease: &Path,
    tools: &Arc<tether_core::tools::ToolHost>,
    host: &Arc<dyn FfiHubLinkHost>,
) {
    let sessions: Arc<dyn AgentHost> = Arc::new(Sessions(host.clone()));
    for (device, restore) in tether_device_agent::take_leftovers(lease, tools, &sessions) {
        let host = host.clone();
        runtime().spawn(async move {
            host.restore_leftover(device, Arc::new(FfiHoldRestore(restore)))
                .await;
        });
    }
}

/// The Mac's device sessions.
pub(super) struct Sessions(pub Arc<dyn FfiHubLinkHost>);

/// What the Mac knows of its devices' ports.
struct Ports(Arc<dyn FfiDevicePorts>);

pub(super) fn ports(ports: Arc<dyn FfiDevicePorts>) -> Arc<dyn DevicePorts> {
    Arc::new(Ports(ports))
}

#[async_trait]
impl AgentHost for Sessions {
    async fn access(&self, device: String, owner: String, request: HoldRequest) -> HoldAnswer {
        let request = match request {
            HoldRequest::Claim => FfiAgentRequest::Claim,
            HoldRequest::Renew => FfiAgentRequest::Renew,
            HoldRequest::BeginFlowStart => FfiAgentRequest::BeginFlowStart,
            HoldRequest::BeginFlowRestart => FfiAgentRequest::BeginFlowRestart,
            HoldRequest::VerifyBooted => FfiAgentRequest::VerifyBooted,
            HoldRequest::VerifyShutdown => FfiAgentRequest::VerifyShutdown,
        };
        match self.0.agent_access(device, owner, request).await {
            FfiAgentAccess::Granted => HoldAnswer::Granted,
            FfiAgentAccess::Refused { message } => HoldAnswer::Refused { message },
            FfiAgentAccess::Load => HoldAnswer::Load,
            FfiAgentAccess::AnotherStarting => HoldAnswer::AnotherStarting,
            FfiAgentAccess::LowMemory => HoldAnswer::LowMemory,
            FfiAgentAccess::Capacity => HoldAnswer::Capacity,
            FfiAgentAccess::Limit { reason } => HoldAnswer::Limit { reason },
        }
    }

    async fn begin_start(&self, device: String, owner: String) -> StartAnswer {
        match self.0.begin_agent_start(device, owner).await {
            FfiStartAnswer::Go { note } => StartAnswer::Go { note },
            FfiStartAnswer::Refused { sentence } => StartAnswer::Refused { sentence },
        }
    }

    async fn start_refusal(&self, device: String, owner: String, restart: bool) -> Option<String> {
        self.0.agent_start_refusal(device, owner, restart).await
    }

    async fn end_start(&self, device: String, owner: String) {
        self.0.end_agent_start(device, owner).await;
    }

    async fn release(&self, device: String, owner: String) {
        self.0.release_agent(device, owner).await;
    }

    fn single_use(&self) -> bool {
        self.0.single_use()
    }

    async fn restore_after_hold(
        &self,
        device: String,
        owner: String,
        restore: HoldRestore,
    ) -> bool {
        let restore = Arc::new(FfiHoldRestore(restore));
        self.0.restore_after_hold(device, owner, restore).await
    }

    async fn flow_video(
        &self,
        device: String,
        owner: String,
        request: VideoRequest,
    ) -> VideoAnswer {
        let request = match request {
            VideoRequest::Start => FfiFlowVideoRequest::Start,
            VideoRequest::Stop => FfiFlowVideoRequest::Stop,
            VideoRequest::Read { offset, limit } => FfiFlowVideoRequest::Read { offset, limit },
        };
        match self.0.flow_video(device, owner, request).await {
            FfiFlowVideoResult::Unavailable => VideoAnswer::Unavailable,
            FfiFlowVideoResult::Started => VideoAnswer::Started,
            FfiFlowVideoResult::Finished { bytes, limited } => {
                VideoAnswer::Finished { bytes, limited }
            }
            FfiFlowVideoResult::Chunk { data } => VideoAnswer::Chunk { data },
        }
    }
}

#[async_trait]
impl DevicePorts for Ports {
    async fn simulator_owns(&self, device: String, socket: Socket) -> bool {
        let socket = FfiLoopbackSocket {
            ipv6: socket.family == Family::V6,
            local_port: socket.local,
            remote_port: socket.remote,
        };
        self.0.simulator_owns(device, socket).await
    }

    fn reserves_port(&self, port: u16) -> bool {
        self.0.reserves_port(port)
    }

    async fn adb_port(&self, device: String) -> Option<u16> {
        self.0.adb_port(device).await
    }

    async fn adb_sign(&self, device: String, token: Vec<u8>) -> Option<Vec<u8>> {
        self.0.adb_sign(device, token).await
    }
}
