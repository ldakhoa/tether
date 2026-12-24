//! What the shared agent asks the machine that has the device.

use async_trait::async_trait;

use crate::restore::HoldRestore;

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

/// What a flow asks of the network of a held simulator ([`tether_hub_link::agent::FLOW_NETWORK`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkRequest {
    /// Whether it can be cut with proof, and is online now.
    Check,
    Offline,
    Online,
}

/// A simulator's network, as the machine's filter read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkState {
    /// Whether it was offline when the request came.
    pub was_offline: bool,
    pub offline: bool,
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

    /// Whether every device of this machine is deleted when its hold ends, so that nothing has to
    /// be put back.
    fn single_use(&self) -> bool;

    /// Asks to run `restore` when the hold of `owner` ends, before anyone else gets `device`, and
    /// again until it says that everything is back. False when that cannot be promised, such as
    /// when the hold is over: the device must not be changed then.
    async fn restore_after_hold(&self, device: String, owner: String, restore: HoldRestore)
    -> bool;

    async fn flow_video(&self, device: String, owner: String, request: VideoRequest)
    -> VideoAnswer;

    /// Cuts or restores the network of the simulator `owner` holds, and reads it back. The machine
    /// restores it by itself when the hold ends. Nothing where it cannot be cut or read: a machine
    /// without a filter for simulators keeps this answer.
    async fn simulator_network(
        &self,
        _device: String,
        _owner: String,
        _request: NetworkRequest,
    ) -> Option<NetworkState> {
        None
    }

    /// Asks to save `device`, which `owner` holds, as the version `name` once the hold is over.
    /// `save` is the hub's id of the save. None when that began: from then on the device serves
    /// nobody else, whatever happens to the save. Otherwise the sentence to refuse with
    /// ([`tether_hub_link::agent::SAVE_REFUSED`]), and nothing changed.
    async fn save_baseline(
        &self,
        _device: String,
        _owner: String,
        _name: String,
        _save: String,
    ) -> Option<String> {
        Some(tether_hub_link::agent::SAVE_NOT_OFFERED.into())
    }
}
