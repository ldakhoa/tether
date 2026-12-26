//! The Tether remote-control protocol: how an iPhone or iPad (the *client*) sees and drives the
//! devices a Mac running Tether (the *host*) manages.
//!
//! This crate does no I/O. Each platform owns its sockets, Bonjour and Keychain, and feeds bytes
//! through [`ClientConnection`] or [`HostConnection`], which turn them into typed messages and
//! back. Everything else a future Android client would need too lives here as well: the message
//! schema, framing, version negotiation, the pairing and authentication state machine, touch
//! geometry, clock and latency estimation and the bitrate controller.
//!
//! # Security
//!
//! - **Pairing** proves that both sides saw the same short code on the Mac. A 6-digit code is far
//!   too weak to be a key, so it goes through SPAKE2 (a password-authenticated key exchange):
//!   an attacker gets one guess per attempt and learns nothing offline. The SPAKE2 key becomes the
//!   pre-shared key of a `Noise_XXpsk3_25519_ChaChaPoly_SHA256` handshake, which exchanges and
//!   authenticates each side's long-term X25519 key. Both sides keep the other's public key.
//! - **Every later connection** is `Noise_KK_25519_ChaChaPoly_SHA256`: mutual authentication with
//!   the stored keys and forward secrecy from fresh ephemeral keys. Revoking a client is deleting
//!   its public key on the host.
//! - **Rate limiting**: [`PairingGate`] allows one pairing attempt at a time, a few attempts per
//!   code with a growing delay, and codes that expire.
//! - The plaintext hellos (versions, identities) are bound into the Noise prologue, so a
//!   man-in-the-middle cannot downgrade or alter them without the handshake failing.

pub mod bitrate;
pub mod connection;
pub mod crypto;
pub mod error;
mod flight;
pub mod framing;
pub mod geometry;
pub mod latency;
pub mod messages;
pub mod network;
pub mod pairing;
pub mod version;

pub use bitrate::BitrateController;
pub use connection::{ClientConnection, ClientEvent, HostConnection, HostEvent};
pub use crypto::{KeyPair, fingerprint, generate_keypair};
pub use error::{ProtocolError, Rejection};
pub use messages::*;
pub use pairing::{PairingGate, PairingOffer, PairingStatus};
pub use version::{PROTOCOL_VERSION, VersionRange};
