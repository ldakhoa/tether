use serde::{Deserialize, Serialize};

/// Why one side refused the other before a session was established.
///
/// Sent in plaintext `Reject` frames, so it is a hint for the user interface, not proof of
/// anything. The variant order is part of the wire format: append, never reorder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
pub enum Rejection {
    #[error("the Mac speaks protocol versions {min}–{max}")]
    VersionMismatch { min: u16, max: u16 },
    #[error("the pairing code is wrong")]
    WrongCode,
    #[error("pairing is not open on the Mac")]
    PairingNotOpen,
    #[error("another device is pairing right now")]
    PairingBusy,
    #[error("too many wrong codes; try again in {retry_after_ms} ms")]
    RateLimited { retry_after_ms: u64 },
    #[error("this device is not paired with the Mac")]
    NotPaired,
    #[error("the other side could not prove its identity")]
    AuthenticationFailed,
    #[error("the Mac is a different one than the one this device paired with")]
    HostMismatch,
    #[error("the other side broke the protocol")]
    ProtocolViolation,
    #[error("the Mac is not accepting connections")]
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    #[error("the peer sent something that is not the Tether remote protocol")]
    NotTether,
    #[error("malformed {0}")]
    Malformed(&'static str),
    #[error("a {kind} frame of {length} bytes is larger than allowed")]
    FrameTooLarge { kind: &'static str, length: usize },
    #[error("a message of {0} bytes is larger than allowed")]
    MessageTooLarge(usize),
    #[error("unexpected {0} frame at this point")]
    UnexpectedFrame(&'static str),
    #[error("encryption failed: {0}")]
    Crypto(String),
    #[error("the connection is not established yet")]
    NotEstablished,
    #[error("the connection is closed")]
    Closed,
    #[error("refused: {0}")]
    Rejected(Rejection),
    #[error("invalid key")]
    InvalidKey,
    #[error("the message needs protocol version {needed}; this session speaks {session}")]
    NeedsVersion { needed: u16, session: u16 },
}

impl From<snow::Error> for ProtocolError {
    fn from(error: snow::Error) -> Self {
        ProtocolError::Crypto(error.to_string())
    }
}

impl From<postcard::Error> for ProtocolError {
    fn from(_: postcard::Error) -> Self {
        ProtocolError::Malformed("message")
    }
}
