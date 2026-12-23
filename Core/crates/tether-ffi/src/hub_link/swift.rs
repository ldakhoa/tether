//! What Swift implements for the hub's agents, as `tether-device-agent` asks for it: the Mac's
//! device sessions ([`FfiHubLinkHost`]) and its devices' ports ([`FfiDevicePorts`]).

use std::sync::Arc;

use async_trait::async_trait;
use tether_device_agent::{
    AgentHost, DevicePorts, HoldAnswer, HoldRequest, StartAnswer, VideoAnswer, VideoRequest,
};
use tether_hub_link::lease::ports::broker::{Family, Socket};

use super::{
    FfiAgentAccess, FfiAgentRequest, FfiFlowVideoRequest, FfiFlowVideoResult, FfiHubLinkHost,
};
use crate::device_holds::FfiStartAnswer;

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

    /// `token` signed with this Mac's adb key.
    async fn adb_sign(&self, token: Vec<u8>) -> Option<Vec<u8>>;
}

/// The Mac's device sessions.
pub(super) struct Sessions(pub Arc<dyn FfiHubLinkHost>);

/// What the Mac knows of its devices' ports.
pub(super) struct Ports(pub Arc<dyn FfiDevicePorts>);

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

    async fn adb_sign(&self, token: Vec<u8>) -> Option<Vec<u8>> {
        self.0.adb_sign(token).await
    }
}
