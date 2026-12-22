//! What the shared agent asks the machine that has the device.

use async_trait::async_trait;

/// What a hold needs from the machine's device sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldRequest {
    Claim,
    Renew,
    BeginFlowStart,
    BeginFlowRestart,
    VerifyBooted,
    VerifyShutdown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HoldAnswer {
    Granted,
    Refused {
        message: String,
    },
    Load,
    AnotherStarting,
    LowMemory,
    Capacity,
    /// One of the machine's limits on what runs, by its reason, such as `ios_limit`.
    Limit {
        reason: String,
    },
}

/// The answer to an agent's start of a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartAnswer {
    /// It may start now; `note` says how long it waited, if it did.
    Go { note: Option<String> },
    /// It may not, for the reason in `sentence`.
    Refused { sentence: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoRequest {
    Start,
    Stop,
    Read { offset: u64, limit: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VideoAnswer {
    Unavailable,
    Started,
    Finished { bytes: u64, limited: bool },
    Chunk { data: Vec<u8> },
}

/// The machine's device sessions: they decide who holds a device and when it may start. The
/// methods may be called several at once, from any thread. `owner` names one hold.
#[async_trait]
pub trait AgentHost: Send + Sync {
    async fn access(&self, device: String, owner: String, request: HoldRequest) -> HoldAnswer;

    /// A queued start must keep the owner of the renewal before it.
    async fn begin_start(&self, device: String, owner: String) -> StartAnswer;

    /// The sentence a start (or, with `restart`, a restart) of `device` by `owner` would be
    /// refused with now, or none. Takes no turn: it is checked before a person is asked.
    async fn start_refusal(&self, device: String, owner: String, restart: bool) -> Option<String>;

    async fn end_start(&self, device: String, owner: String);

    async fn release(&self, device: String, owner: String);

    async fn flow_video(&self, device: String, owner: String, request: VideoRequest)
    -> VideoAnswer;
}
