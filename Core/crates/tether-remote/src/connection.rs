//! The connection state machines, one per side. They do no I/O: feed received bytes to
//! `receive`, write whatever `take_outgoing` returns, and act on the events.
//!
//! ```text
//! client                                   host
//!   ClientHello  (versions, id, intent)  →
//!                                        ←  ServerHello (version, host id) | Reject
//!   Noise handshake: XXpsk3 when pairing (psk from SPAKE2), KK when reconnecting
//!                                        ←  Welcome (first encrypted message)
//!   ClientMessage …                      ⇄  HostMessage …
//! ```
//!
//! Both hellos are hashed into the Noise prologue, so the handshake fails if anyone changed them.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use serde::{Serialize, de::DeserializeOwned};
use snow::{HandshakeState, TransportState};
use spake2::{Ed25519Group, Identity, Password, Spake2};

use crate::crypto::{self, KeyPair, NOISE_PAIRING, NOISE_SESSION, SPAKE_CLIENT_ID, SPAKE_HOST_ID};
use crate::error::{ProtocolError, Rejection};
use crate::framing::{self, Frame, FrameDecoder, FrameKind, NOISE_MAX_MESSAGE, Reassembler};
use crate::messages::*;
use crate::pairing::{PairingGate, PairingTicket, normalize_code};
use crate::version::VersionRange;

const MAGIC: &[u8; 4] = b"TTHR";
const PROLOGUE_LABEL: &[u8] = b"tether-remote";

// MARK: - Hello prefix

fn encode_hello(versions: VersionRange, body: &impl Serialize) -> Result<Vec<u8>, ProtocolError> {
    let mut bytes = Vec::with_capacity(64);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&versions.min.to_be_bytes());
    bytes.extend_from_slice(&versions.max.to_be_bytes());
    bytes.extend_from_slice(&postcard::to_allocvec(body)?);
    Ok(bytes)
}

/// The fixed prefix every version keeps, and the rest.
fn split_hello(bytes: &[u8]) -> Result<(VersionRange, &[u8]), ProtocolError> {
    if bytes.len() < 8 || &bytes[..4] != MAGIC {
        return Err(ProtocolError::NotTether);
    }
    let min = u16::from_be_bytes([bytes[4], bytes[5]]);
    let max = u16::from_be_bytes([bytes[6], bytes[7]]);
    Ok((VersionRange { min, max }, &bytes[8..]))
}

fn prologue(client_hello: &[u8], server_hello: &[u8]) -> [u8; 32] {
    crypto::sha256(&[PROLOGUE_LABEL, client_hello, server_hello])
}

fn noise_builder(pattern: &str) -> snow::Builder<'static> {
    snow::Builder::new(pattern.parse().expect("the Noise pattern name is valid"))
}

// MARK: - Encrypted session (shared by both sides)

struct Session {
    transport: TransportState,
    reassembler: Reassembler,
    scratch: Vec<u8>,
}

impl Session {
    fn new(transport: TransportState) -> Self {
        Session {
            transport,
            reassembler: Reassembler::default(),
            scratch: vec![0u8; NOISE_MAX_MESSAGE],
        }
    }

    fn seal(&mut self, message: &impl Serialize, out: &mut Vec<u8>) -> Result<(), ProtocolError> {
        let plaintext = postcard::to_allocvec(message)?;
        if plaintext.len() > framing::MAX_MESSAGE {
            return Err(ProtocolError::MessageTooLarge(plaintext.len()));
        }
        for chunk in framing::chunk_message(&plaintext) {
            let length = self.transport.write_message(&chunk, &mut self.scratch)?;
            framing::encode_frame(FrameKind::Transport, &self.scratch[..length], out);
        }
        Ok(())
    }

    /// Decrypts one transport frame; returns a message when it completes one.
    fn open<T: DeserializeOwned>(&mut self, body: &[u8]) -> Result<Option<T>, ProtocolError> {
        let length = self.transport.read_message(body, &mut self.scratch)?;
        match self.reassembler.push(&self.scratch[..length])? {
            Some(plaintext) => Ok(Some(postcard::from_bytes(&plaintext)?)),
            None => Ok(None),
        }
    }
}

fn handshake_write(state: &mut HandshakeState, out: &mut Vec<u8>) -> Result<(), ProtocolError> {
    let mut buffer = vec![0u8; NOISE_MAX_MESSAGE];
    let length = state.write_message(&[], &mut buffer)?;
    framing::encode_frame(FrameKind::Handshake, &buffer[..length], out);
    Ok(())
}

fn handshake_read(state: &mut HandshakeState, body: &[u8]) -> Result<(), ProtocolError> {
    let mut buffer = vec![0u8; NOISE_MAX_MESSAGE];
    state.read_message(body, &mut buffer)?;
    Ok(())
}

fn reject_frame(rejection: &Rejection, out: &mut Vec<u8>) {
    let body = postcard::to_allocvec(rejection).unwrap_or_default();
    framing::encode_frame(FrameKind::Reject, &body, out);
}

fn parse_rejection(body: &[u8]) -> Rejection {
    postcard::from_bytes(body).unwrap_or(Rejection::ProtocolViolation)
}

// MARK: - Client

/// What the client learns from a successful pairing. Store it (the Keychain on Apple platforms)
/// together with the client's own key pair; [`ClientConnection::connect`] needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedHost {
    pub host_id: String,
    pub host_name: String,
    pub host_public_key: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClientEvent {
    /// Pairing finished: persist this before anything else.
    Paired(PairedHost),
    /// The session is up; messages may be sent.
    Established {
        host_id: String,
        host_name: String,
        version: u16,
    },
    Message(HostMessage),
    /// The host refused. The connection is over.
    Rejected(Rejection),
}

#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub client_id: String,
    /// Shown on the Mac in the paired devices list, e.g. "iPad Pro".
    pub client_name: String,
    pub identity: KeyPair,
    /// Override only to test version negotiation.
    pub versions: VersionRange,
}

enum ClientMode {
    Pair { spake: Spake2<Ed25519Group> },
    Connect { host: PairedHost },
}

enum ClientPhase {
    AwaitServerHello {
        mode: ClientMode,
        hello: Vec<u8>,
    },
    Handshaking {
        state: Box<HandshakeState>,
        pairing: bool,
        host_id: String,
        host_name: String,
        version: u16,
    },
    AwaitWelcome {
        session: Box<Session>,
        paired: Option<PairedHost>,
        host_id: String,
        host_name: String,
        version: u16,
    },
    Established {
        session: Box<Session>,
        version: u16,
    },
    Closed,
}

pub struct ClientConnection {
    config: ClientConfig,
    phase: ClientPhase,
    decoder: FrameDecoder,
    outgoing: Vec<u8>,
}

impl ClientConnection {
    /// Starts pairing with the code the Mac shows.
    pub fn pair(config: ClientConfig, code: &str) -> Result<Self, ProtocolError> {
        config.identity.validate()?;
        let code = normalize_code(code);
        let (spake, message) = Spake2::<Ed25519Group>::start_a(
            &Password::new(code.as_bytes()),
            &Identity::new(SPAKE_CLIENT_ID),
            &Identity::new(SPAKE_HOST_ID),
        );
        Self::start(
            config,
            ClientMode::Pair { spake },
            ClientIntent::Pair { spake: message },
        )
    }

    /// Reconnects to a host paired earlier.
    pub fn connect(config: ClientConfig, host: PairedHost) -> Result<Self, ProtocolError> {
        config.identity.validate()?;
        if host.host_public_key.len() != crypto::KEY_LEN {
            return Err(ProtocolError::InvalidKey);
        }
        let intent = ClientIntent::Connect {
            host_id: host.host_id.clone(),
        };
        Self::start(config, ClientMode::Connect { host }, intent)
    }

    fn start(
        config: ClientConfig,
        mode: ClientMode,
        intent: ClientIntent,
    ) -> Result<Self, ProtocolError> {
        let body = ClientHelloBody {
            client_id: config.client_id.clone(),
            client_name: config.client_name.clone(),
            intent,
        };
        let hello = encode_hello(config.versions, &body)?;
        let mut outgoing = Vec::new();
        framing::encode_frame(FrameKind::ClientHello, &hello, &mut outgoing);
        Ok(ClientConnection {
            config,
            phase: ClientPhase::AwaitServerHello { mode, hello },
            decoder: FrameDecoder::default(),
            outgoing,
        })
    }

    pub fn is_established(&self) -> bool {
        matches!(self.phase, ClientPhase::Established { .. })
    }

    pub fn is_closed(&self) -> bool {
        matches!(self.phase, ClientPhase::Closed)
    }

    /// Bytes to write to the socket.
    pub fn take_outgoing(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.outgoing)
    }

    /// The version the session settled on, once it is established.
    pub fn version(&self) -> Option<u16> {
        match self.phase {
            ClientPhase::Established { version, .. } => Some(version),
            _ => None,
        }
    }

    /// Seals a message. One the session's version does not have is refused, not sent: the
    /// host could not decode it and would end the session.
    pub fn send(&mut self, message: &ClientMessage) -> Result<(), ProtocolError> {
        match &mut self.phase {
            ClientPhase::Established { session, version } => {
                let needed = message.min_version();
                if needed > *version {
                    return Err(ProtocolError::NeedsVersion {
                        needed,
                        session: *version,
                    });
                }
                session.seal(message, &mut self.outgoing)
            }
            ClientPhase::Closed => Err(ProtocolError::Closed),
            _ => Err(ProtocolError::NotEstablished),
        }
    }

    /// Feeds received bytes. On error the connection is closed and should be dropped.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<Vec<ClientEvent>, ProtocolError> {
        if self.is_closed() {
            return Err(ProtocolError::Closed);
        }
        self.decoder.push(bytes);
        let mut events = Vec::new();
        loop {
            let frame = match self.decoder.next_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(error) => return self.fail(error),
            };
            if let Err(error) = self.handle(frame, &mut events) {
                return self.fail(error);
            }
            if self.is_closed() {
                break;
            }
        }
        if let Err(error) = self.acknowledge_frames(&events) {
            return self.fail(error);
        }
        Ok(events)
    }

    /// Tells a host that wants to know (version 18) which video frames are here, with the last of
    /// each stream. The bytes are there to take after `receive`, like any reply's.
    fn acknowledge_frames(&mut self, events: &[ClientEvent]) -> Result<(), ProtocolError> {
        if self.version().is_none_or(|version| version < 18) {
            return Ok(());
        }
        let mut newest = BTreeMap::new();
        for event in events {
            if let ClientEvent::Message(HostMessage::VideoFrame(frame)) = event {
                newest.insert(frame.stream_id, frame.sequence);
            }
        }
        for (stream_id, sequence) in newest {
            self.send(&ClientMessage::VideoAck {
                stream_id,
                sequence,
            })?;
        }
        Ok(())
    }

    fn fail<T>(&mut self, error: ProtocolError) -> Result<T, ProtocolError> {
        self.phase = ClientPhase::Closed;
        Err(error)
    }

    fn handle(&mut self, frame: Frame, events: &mut Vec<ClientEvent>) -> Result<(), ProtocolError> {
        if frame.kind == FrameKind::Reject {
            if matches!(self.phase, ClientPhase::Established { .. }) {
                return Err(ProtocolError::UnexpectedFrame("reject"));
            }
            self.phase = ClientPhase::Closed;
            events.push(ClientEvent::Rejected(parse_rejection(&frame.body)));
            return Ok(());
        }
        let phase = std::mem::replace(&mut self.phase, ClientPhase::Closed);
        self.phase = match (phase, frame.kind) {
            (ClientPhase::AwaitServerHello { mode, hello }, FrameKind::ServerHello) => {
                self.on_server_hello(mode, &hello, &frame.body, events)?
            }
            (
                ClientPhase::Handshaking {
                    mut state,
                    pairing,
                    host_id,
                    host_name,
                    version,
                },
                FrameKind::Handshake,
            ) => {
                if handshake_read(&mut state, &frame.body).is_err() {
                    // The host proved nothing: a different Mac, or someone in between.
                    events.push(ClientEvent::Rejected(Rejection::AuthenticationFailed));
                    return Ok(());
                }
                if pairing {
                    // XXpsk3: the third message carries our key and the code-derived psk.
                    handshake_write(&mut state, &mut self.outgoing)?;
                }
                if !state.is_handshake_finished() {
                    return Err(ProtocolError::Malformed("handshake"));
                }
                let host_public_key = state
                    .get_remote_static()
                    .map(<[u8]>::to_vec)
                    .ok_or(ProtocolError::InvalidKey)?;
                let transport = state.into_transport_mode()?;
                let paired = pairing.then(|| PairedHost {
                    host_id: host_id.clone(),
                    host_name: host_name.clone(),
                    host_public_key,
                });
                ClientPhase::AwaitWelcome {
                    session: Box::new(Session::new(transport)),
                    paired,
                    host_id,
                    host_name,
                    version,
                }
            }
            (
                ClientPhase::AwaitWelcome {
                    mut session,
                    paired,
                    host_id,
                    host_name,
                    version,
                },
                FrameKind::Transport,
            ) => match session.open::<HostEnvelope>(&frame.body) {
                Ok(Some(HostEnvelope::Welcome)) => {
                    if let Some(paired) = paired {
                        events.push(ClientEvent::Paired(paired));
                    }
                    events.push(ClientEvent::Established {
                        host_id,
                        host_name,
                        version,
                    });
                    ClientPhase::Established { session, version }
                }
                Ok(None) => ClientPhase::AwaitWelcome {
                    session,
                    paired,
                    host_id,
                    host_name,
                    version,
                },
                Ok(Some(HostEnvelope::Message(_))) => {
                    return Err(ProtocolError::UnexpectedFrame("transport"));
                }
                Err(ProtocolError::Crypto(_)) if paired.is_some() => {
                    events.push(ClientEvent::Rejected(Rejection::WrongCode));
                    ClientPhase::Closed
                }
                Err(error) => return Err(error),
            },
            (
                ClientPhase::Established {
                    mut session,
                    version,
                },
                FrameKind::Transport,
            ) => {
                match session.open::<HostEnvelope>(&frame.body)? {
                    Some(HostEnvelope::Message(message)) => {
                        let needed = message.min_version();
                        if needed > version {
                            return Err(ProtocolError::NeedsVersion {
                                needed,
                                session: version,
                            });
                        }
                        events.push(ClientEvent::Message(message))
                    }
                    Some(HostEnvelope::Welcome) => {
                        return Err(ProtocolError::UnexpectedFrame("welcome"));
                    }
                    None => {}
                }
                ClientPhase::Established { session, version }
            }
            (_, kind) => return Err(ProtocolError::UnexpectedFrame(kind.name())),
        };
        Ok(())
    }

    fn on_server_hello(
        &mut self,
        mode: ClientMode,
        client_hello: &[u8],
        server_hello: &[u8],
        events: &mut Vec<ClientEvent>,
    ) -> Result<ClientPhase, ProtocolError> {
        let (_, rest) = split_hello(server_hello)?;
        let body: ServerHelloBody = postcard::from_bytes(rest)?;
        if self
            .config
            .versions
            .negotiate(VersionRange {
                min: body.version,
                max: body.version,
            })
            .is_none()
        {
            return Err(ProtocolError::Malformed("server version"));
        }
        let prologue = prologue(client_hello, server_hello);
        let state = match (mode, body.reply) {
            (ClientMode::Pair { spake }, ServerReply::Pair { spake: message }) => {
                let key = spake
                    .finish(&message)
                    .map_err(|_| ProtocolError::Malformed("SPAKE2 message"))?;
                let psk = crypto::pairing_psk(&key, &prologue);
                let mut state = noise_builder(NOISE_PAIRING)
                    .local_private_key(&self.config.identity.private_key)?
                    .psk(3, &psk)?
                    .prologue(&prologue)?
                    .build_initiator()?;
                handshake_write(&mut state, &mut self.outgoing)?;
                ClientPhase::Handshaking {
                    state: Box::new(state),
                    pairing: true,
                    host_id: body.host_id,
                    host_name: body.host_name,
                    version: body.version,
                }
            }
            (ClientMode::Connect { host }, ServerReply::Connect) => {
                if host.host_id != body.host_id {
                    events.push(ClientEvent::Rejected(Rejection::HostMismatch));
                    return Ok(ClientPhase::Closed);
                }
                let mut state = noise_builder(NOISE_SESSION)
                    .local_private_key(&self.config.identity.private_key)?
                    .remote_public_key(&host.host_public_key)?
                    .prologue(&prologue)?
                    .build_initiator()?;
                handshake_write(&mut state, &mut self.outgoing)?;
                ClientPhase::Handshaking {
                    state: Box::new(state),
                    pairing: false,
                    host_id: body.host_id,
                    host_name: body.host_name,
                    version: body.version,
                }
            }
            _ => return Err(ProtocolError::Malformed("server reply")),
        };
        Ok(state)
    }
}

// MARK: - Host

/// Builds the responder's handshake once the prologue (both hellos) is known.
type HandshakeBuilder = Box<dyn FnOnce(&[u8]) -> Result<HandshakeState, ProtocolError>>;

/// A client the host trusts. The host stores these (the Keychain on the Mac).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedClient {
    pub client_id: String,
    pub client_name: String,
    pub public_key: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum HostEvent {
    /// A new client paired: persist it before anything else.
    ClientPaired(TrustedClient),
    Established {
        client_id: String,
        client_name: String,
        version: u16,
    },
    Message(ClientMessage),
    /// The host refused the client; write the outgoing bytes, then close.
    Rejected(Rejection),
}

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub host_id: String,
    /// Shown on the client, e.g. the Mac's name.
    pub host_name: String,
    pub identity: KeyPair,
    pub versions: VersionRange,
}

enum HostPhase {
    AwaitClientHello,
    Handshaking {
        state: Box<HandshakeState>,
        pairing: bool,
        client_id: String,
        client_name: String,
        version: u16,
    },
    Established {
        session: Box<Session>,
        version: u16,
    },
    Closed,
}

pub struct HostConnection {
    config: HostConfig,
    trusted: Vec<TrustedClient>,
    gate: Arc<PairingGate>,
    /// Holds the gate's attempt slot from the client hello to the end of the handshake.
    attempt: Option<PairingTicket>,
    /// The gate's generation of the code the client paired with, once it has.
    paired_generation: Option<u64>,
    phase: HostPhase,
    decoder: FrameDecoder,
    outgoing: Vec<u8>,
    client_id: Option<String>,
}

impl HostConnection {
    /// `trusted` is the paired-clients list as it is when the connection arrives.
    pub fn new(
        config: HostConfig,
        trusted: Vec<TrustedClient>,
        gate: Arc<PairingGate>,
    ) -> Result<Self, ProtocolError> {
        config.identity.validate()?;
        Ok(HostConnection {
            config,
            trusted,
            gate,
            attempt: None,
            paired_generation: None,
            phase: HostPhase::AwaitClientHello,
            decoder: FrameDecoder::default(),
            outgoing: Vec::new(),
            client_id: None,
        })
    }

    pub fn is_established(&self) -> bool {
        matches!(self.phase, HostPhase::Established { .. })
    }

    pub fn is_closed(&self) -> bool {
        matches!(self.phase, HostPhase::Closed)
    }

    /// The client's identifier once its hello arrived.
    pub fn client_id(&self) -> Option<&str> {
        self.client_id.as_deref()
    }

    /// Which opening of the pairing gate the client paired through, once
    /// [`HostEvent::ClientPaired`] has been reported: the gate's [`PairingGate::generation`] when
    /// the code it used was opened. None for a client that reconnected with its stored keys.
    pub fn paired_generation(&self) -> Option<u64> {
        self.paired_generation
    }

    pub fn take_outgoing(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.outgoing)
    }

    /// The version the session settled on, once it is established.
    pub fn version(&self) -> Option<u16> {
        match self.phase {
            HostPhase::Established { version, .. } => Some(version),
            _ => None,
        }
    }

    /// Seals a message. One the session's version does not have is refused, not sent: the
    /// client could not decode it and would end the session.
    pub fn send(&mut self, message: HostMessage) -> Result<(), ProtocolError> {
        match &mut self.phase {
            HostPhase::Established { session, version } => {
                let needed = message.min_version();
                if needed > *version {
                    return Err(ProtocolError::NeedsVersion {
                        needed,
                        session: *version,
                    });
                }
                session.seal(&HostEnvelope::Message(message), &mut self.outgoing)
            }
            HostPhase::Closed => Err(ProtocolError::Closed),
            _ => Err(ProtocolError::NotEstablished),
        }
    }

    pub fn receive(&mut self, bytes: &[u8]) -> Result<Vec<HostEvent>, ProtocolError> {
        if self.is_closed() {
            return Err(ProtocolError::Closed);
        }
        self.decoder.push(bytes);
        let mut events = Vec::new();
        loop {
            let frame = match self.decoder.next_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(error) => return self.fail(error),
            };
            if let Err(error) = self.handle(frame, &mut events) {
                return self.fail(error);
            }
            if self.is_closed() {
                break;
            }
        }
        Ok(events)
    }

    fn fail<T>(&mut self, error: ProtocolError) -> Result<T, ProtocolError> {
        self.phase = HostPhase::Closed;
        self.attempt = None;
        Err(error)
    }

    fn reject(&mut self, rejection: Rejection, events: &mut Vec<HostEvent>) {
        reject_frame(&rejection, &mut self.outgoing);
        events.push(HostEvent::Rejected(rejection));
        self.phase = HostPhase::Closed;
    }

    fn handle(&mut self, frame: Frame, events: &mut Vec<HostEvent>) -> Result<(), ProtocolError> {
        let phase = std::mem::replace(&mut self.phase, HostPhase::Closed);
        match (phase, frame.kind) {
            (HostPhase::AwaitClientHello, FrameKind::ClientHello) => {
                self.on_client_hello(&frame.body, events)
            }
            (
                HostPhase::Handshaking {
                    mut state,
                    pairing,
                    client_id,
                    client_name,
                    version,
                },
                FrameKind::Handshake,
            ) => {
                if handshake_read(&mut state, &frame.body).is_err() {
                    if let Some(attempt) = self.attempt.take() {
                        attempt.failed(Instant::now());
                    }
                    let rejection = if pairing {
                        Rejection::WrongCode
                    } else {
                        Rejection::AuthenticationFailed
                    };
                    self.reject(rejection, events);
                    return Ok(());
                }
                if !pairing {
                    // KK: answer with our half, then the session is up.
                    handshake_write(&mut state, &mut self.outgoing)?;
                } else if !state.is_handshake_finished() {
                    // XX message 1 → reply with message 2 and wait for message 3.
                    handshake_write(&mut state, &mut self.outgoing)?;
                    self.phase = HostPhase::Handshaking {
                        state,
                        pairing,
                        client_id,
                        client_name,
                        version,
                    };
                    return Ok(());
                }
                if !state.is_handshake_finished() {
                    return Err(ProtocolError::Malformed("handshake"));
                }
                if pairing {
                    let public_key = state
                        .get_remote_static()
                        .map(<[u8]>::to_vec)
                        .ok_or(ProtocolError::InvalidKey)?;
                    let generation = self.attempt.as_ref().map(PairingTicket::generation);
                    if !self.attempt.take().is_some_and(PairingTicket::succeeded) {
                        self.reject(Rejection::PairingNotOpen, events);
                        return Ok(());
                    }
                    self.paired_generation = generation;
                    events.push(HostEvent::ClientPaired(TrustedClient {
                        client_id: client_id.clone(),
                        client_name: client_name.clone(),
                        public_key,
                    }));
                }
                let mut session = Box::new(Session::new(state.into_transport_mode()?));
                session.seal(&HostEnvelope::Welcome, &mut self.outgoing)?;
                events.push(HostEvent::Established {
                    client_id,
                    client_name,
                    version,
                });
                self.phase = HostPhase::Established { session, version };
                Ok(())
            }
            (
                HostPhase::Established {
                    mut session,
                    version,
                },
                FrameKind::Transport,
            ) => {
                if let Some(message) = session.open::<ClientMessage>(&frame.body)? {
                    let needed = message.min_version();
                    if needed > version {
                        return Err(ProtocolError::NeedsVersion {
                            needed,
                            session: version,
                        });
                    }
                    events.push(HostEvent::Message(message));
                }
                self.phase = HostPhase::Established { session, version };
                Ok(())
            }
            (_, FrameKind::Reject) => Err(ProtocolError::UnexpectedFrame("reject")),
            (_, kind) => Err(ProtocolError::UnexpectedFrame(kind.name())),
        }
    }

    fn on_client_hello(
        &mut self,
        hello: &[u8],
        events: &mut Vec<HostEvent>,
    ) -> Result<(), ProtocolError> {
        let (theirs, rest) = split_hello(hello)?;
        let ours = self.config.versions;
        let Some(version) = ours.negotiate(theirs) else {
            self.reject(
                Rejection::VersionMismatch {
                    min: ours.min,
                    max: ours.max,
                },
                events,
            );
            return Ok(());
        };
        let body: ClientHelloBody = postcard::from_bytes(rest)?;
        if body.client_id.is_empty() || body.client_id.len() > 128 || body.client_name.len() > 256 {
            return Err(ProtocolError::Malformed("client hello"));
        }
        self.client_id = Some(body.client_id.clone());

        let (reply, builder_state): (ServerReply, HandshakeBuilder) = match body.intent {
            ClientIntent::Pair { spake: message } => {
                let attempt = match self.gate.begin(Instant::now()) {
                    Ok(attempt) => attempt,
                    Err(rejection) => {
                        self.reject(rejection, events);
                        return Ok(());
                    }
                };
                let code = attempt.code().to_owned();
                self.attempt = Some(attempt);
                let (spake, ours_message) = Spake2::<Ed25519Group>::start_b(
                    &Password::new(code.as_bytes()),
                    &Identity::new(SPAKE_CLIENT_ID),
                    &Identity::new(SPAKE_HOST_ID),
                );
                let key = spake
                    .finish(&message)
                    .map_err(|_| ProtocolError::Malformed("SPAKE2 message"))?;
                let private_key = self.config.identity.private_key.clone();
                (
                    ServerReply::Pair {
                        spake: ours_message,
                    },
                    Box::new(move |prologue: &[u8]| {
                        let psk = crypto::pairing_psk(&key, prologue);
                        Ok(noise_builder(NOISE_PAIRING)
                            .local_private_key(&private_key)?
                            .psk(3, &psk)?
                            .prologue(prologue)?
                            .build_responder()?)
                    }),
                )
            }
            ClientIntent::Connect { host_id } => {
                if host_id != self.config.host_id {
                    self.reject(Rejection::HostMismatch, events);
                    return Ok(());
                }
                let Some(client) = self
                    .trusted
                    .iter()
                    .find(|client| client.client_id == body.client_id)
                else {
                    self.reject(Rejection::NotPaired, events);
                    return Ok(());
                };
                let client_key = client.public_key.clone();
                let private_key = self.config.identity.private_key.clone();
                (
                    ServerReply::Connect,
                    Box::new(move |prologue: &[u8]| {
                        Ok(noise_builder(NOISE_SESSION)
                            .local_private_key(&private_key)?
                            .remote_public_key(&client_key)?
                            .prologue(prologue)?
                            .build_responder()?)
                    }),
                )
            }
        };
        let pairing = matches!(reply, ServerReply::Pair { .. });
        let server_hello = encode_hello(
            VersionRange {
                min: version,
                max: version,
            },
            &ServerHelloBody {
                version,
                host_id: self.config.host_id.clone(),
                host_name: self.config.host_name.clone(),
                reply,
            },
        )?;
        framing::encode_frame(FrameKind::ServerHello, &server_hello, &mut self.outgoing);
        let state = builder_state(&prologue(hello, &server_hello))?;
        self.phase = HostPhase::Handshaking {
            state: Box::new(state),
            pairing,
            client_id: body.client_id,
            client_name: body.client_name,
            version,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::generate_keypair;

    struct Pair {
        client: ClientConnection,
        host: HostConnection,
        client_events: Vec<ClientEvent>,
        host_events: Vec<HostEvent>,
    }

    impl Pair {
        /// Moves bytes both ways until neither side has anything to say.
        fn pump(&mut self) -> Result<(), ProtocolError> {
            loop {
                let to_host = self.client.take_outgoing();
                let to_client = self.host.take_outgoing();
                if to_host.is_empty() && to_client.is_empty() {
                    return Ok(());
                }
                if !to_host.is_empty() && !self.host.is_closed() {
                    self.host_events.extend(self.host.receive(&to_host)?);
                }
                if !to_client.is_empty() && !self.client.is_closed() {
                    self.client_events.extend(self.client.receive(&to_client)?);
                }
            }
        }
    }

    fn host_config(identity: &KeyPair) -> HostConfig {
        HostConfig {
            host_id: "host-1".into(),
            host_name: "Studio Mac".into(),
            identity: identity.clone(),
            versions: VersionRange::CURRENT,
        }
    }

    fn client_config(identity: &KeyPair) -> ClientConfig {
        ClientConfig {
            client_id: "client-1".into(),
            client_name: "iPad".into(),
            identity: identity.clone(),
            versions: VersionRange::CURRENT,
        }
    }

    fn pair(code: &str, gate: &Arc<PairingGate>, host_key: &KeyPair, client_key: &KeyPair) -> Pair {
        let client = ClientConnection::pair(client_config(client_key), code).unwrap();
        let host = HostConnection::new(host_config(host_key), vec![], Arc::clone(gate)).unwrap();
        let mut pair = Pair {
            client,
            host,
            client_events: vec![],
            host_events: vec![],
        };
        pair.pump().unwrap();
        pair
    }

    fn paired_once() -> (KeyPair, KeyPair, PairedHost, TrustedClient) {
        let host_key = generate_keypair();
        let client_key = generate_keypair();
        let gate = Arc::new(PairingGate::new());
        let offer = gate.open();
        let pair = pair(&offer.code, &gate, &host_key, &client_key);
        let paired = pair.client_events.iter().find_map(|event| match event {
            ClientEvent::Paired(host) => Some(host.clone()),
            _ => None,
        });
        let trusted = pair.host_events.iter().find_map(|event| match event {
            HostEvent::ClientPaired(client) => Some(client.clone()),
            _ => None,
        });
        (host_key, client_key, paired.unwrap(), trusted.unwrap())
    }

    #[test]
    fn pairing_exchanges_long_term_keys() {
        let (host_key, client_key, paired, trusted) = paired_once();
        assert_eq!(paired.host_public_key, host_key.public_key);
        assert_eq!(paired.host_id, "host-1");
        assert_eq!(paired.host_name, "Studio Mac");
        assert_eq!(trusted.public_key, client_key.public_key);
        assert_eq!(trusted.client_id, "client-1");
        assert_eq!(trusted.client_name, "iPad");
    }

    #[test]
    fn pairing_establishes_a_session_right_away() {
        let host_key = generate_keypair();
        let client_key = generate_keypair();
        let gate = Arc::new(PairingGate::new());
        let code = gate.open().code;
        let mut pair = pair(
            &format!("{} {}", &code[..3], &code[3..]),
            &gate,
            &host_key,
            &client_key,
        );
        assert!(pair.client.is_established());
        assert!(pair.host.is_established());
        assert!(matches!(
            pair.client_events.last(),
            Some(ClientEvent::Established {
                version: crate::PROTOCOL_VERSION,
                ..
            })
        ));
        pair.client.send(&ClientMessage::SubscribeDevices).unwrap();
        pair.pump().unwrap();
        assert_eq!(
            pair.host_events.last(),
            Some(&HostEvent::Message(ClientMessage::SubscribeDevices))
        );
        // The code is spent.
        assert_eq!(gate.status(), crate::pairing::PairingStatus::Closed);
    }

    #[test]
    fn the_host_says_which_opening_of_the_gate_a_client_paired_through() {
        let host_key = generate_keypair();
        let gate = Arc::new(PairingGate::new());
        let code = gate.open().code;
        let opened = gate.generation();
        // Closing after the code was spent does not change which opening it was.
        let pair = pair(&code, &gate, &host_key, &generate_keypair());
        gate.close();
        assert!(pair.host.is_established());
        assert_eq!(pair.host.paired_generation(), Some(opened));
        // A later opening is another generation, and so is the client paired through it.
        let code = gate.open().code;
        let later = pair_generation(&code, &gate, &host_key);
        assert_eq!(later, Some(gate.generation()));
        assert_ne!(later, Some(opened));
    }

    fn pair_generation(code: &str, gate: &Arc<PairingGate>, host_key: &KeyPair) -> Option<u64> {
        pair(code, gate, host_key, &generate_keypair())
            .host
            .paired_generation()
    }

    #[test]
    fn reconnecting_uses_the_stored_keys() {
        let (host_key, client_key, paired, trusted) = paired_once();
        let client = ClientConnection::connect(client_config(&client_key), paired).unwrap();
        let host = HostConnection::new(
            host_config(&host_key),
            vec![trusted],
            Arc::new(PairingGate::new()),
        )
        .unwrap();
        let mut pair = Pair {
            client,
            host,
            client_events: vec![],
            host_events: vec![],
        };
        pair.pump().unwrap();
        assert!(pair.client.is_established() && pair.host.is_established());
        assert_eq!(pair.host.paired_generation(), None);
        assert!(
            !pair
                .client_events
                .iter()
                .any(|event| matches!(event, ClientEvent::Paired(_)))
        );
        assert_eq!(
            pair.host_events,
            vec![HostEvent::Established {
                client_id: "client-1".into(),
                client_name: "iPad".into(),
                version: crate::PROTOCOL_VERSION
            }]
        );

        // Large messages are split and joined.
        let frame = HostMessage::VideoFrame(VideoFrame {
            stream_id: 3,
            sequence: 1,
            capture_time_us: 42,
            keyframe: true,
            parameter_sets: vec![vec![0x67, 1, 2], vec![0x68, 3]],
            data: (0..400_000u32).map(|i| (i % 253) as u8).collect(),
        });
        pair.host.send(frame.clone()).unwrap();
        let touches = ClientMessage::Touches {
            device_id: "D".into(),
            touches: vec![TouchPoint {
                finger: 1,
                phase: TouchPhase::Began,
                x: 0.3,
                y: 0.7,
            }],
        };
        pair.client.send(&touches).unwrap();
        pair.pump().unwrap();
        assert_eq!(
            pair.client_events.last(),
            Some(&ClientEvent::Message(frame))
        );
        // The client acknowledges the frame by itself.
        let ack = ClientMessage::VideoAck {
            stream_id: 3,
            sequence: 1,
        };
        assert!(
            pair.host_events
                .ends_with(&[HostEvent::Message(touches), HostEvent::Message(ack)])
        );
    }

    #[test]
    fn a_wrong_code_is_rejected_and_rate_limited() {
        let host_key = generate_keypair();
        let client_key = generate_keypair();
        let gate = Arc::new(PairingGate::new());
        let code = gate.open().code;
        let wrong = if code == "000000" { "000001" } else { "000000" };
        let pair = pair(wrong, &gate, &host_key, &client_key);
        assert_eq!(
            pair.client_events,
            vec![ClientEvent::Rejected(Rejection::WrongCode)]
        );
        assert_eq!(
            pair.host_events,
            vec![HostEvent::Rejected(Rejection::WrongCode)]
        );
        assert!(pair.client.is_closed() && pair.host.is_closed());
        // Even the right code has to wait now.
        let again = super::tests::pair(&code, &gate, &host_key, &client_key);
        assert!(matches!(
            again.client_events[..],
            [ClientEvent::Rejected(Rejection::RateLimited { .. })]
        ));
    }

    #[test]
    fn pairing_needs_the_window_open() {
        let gate = Arc::new(PairingGate::new());
        let pair = pair("123456", &gate, &generate_keypair(), &generate_keypair());
        assert_eq!(
            pair.client_events,
            vec![ClientEvent::Rejected(Rejection::PairingNotOpen)]
        );
    }

    #[test]
    fn one_pairing_at_a_time() {
        let gate = Arc::new(PairingGate::new());
        let code = gate.open().code;
        let host_key = generate_keypair();
        // The first client sends its hello and stalls.
        let mut first_client =
            ClientConnection::pair(client_config(&generate_keypair()), &code).unwrap();
        let mut first_host =
            HostConnection::new(host_config(&host_key), vec![], Arc::clone(&gate)).unwrap();
        first_host.receive(&first_client.take_outgoing()).unwrap();
        let second = pair(&code, &gate, &host_key, &generate_keypair());
        assert_eq!(
            second.client_events,
            vec![ClientEvent::Rejected(Rejection::PairingBusy)]
        );
        // Dropping the stalled attempt frees the slot (and counts as a failure).
        drop(first_host);
        assert!(matches!(
            gate.status(),
            crate::pairing::PairingStatus::CoolingDown {
                attempts_left: 4,
                ..
            }
        ));
    }

    #[test]
    fn a_revoked_client_is_not_let_back_in() {
        let (host_key, client_key, paired, _) = paired_once();
        let client = ClientConnection::connect(client_config(&client_key), paired).unwrap();
        let host =
            HostConnection::new(host_config(&host_key), vec![], Arc::new(PairingGate::new()))
                .unwrap();
        let mut pair = Pair {
            client,
            host,
            client_events: vec![],
            host_events: vec![],
        };
        pair.pump().unwrap();
        assert_eq!(
            pair.client_events,
            vec![ClientEvent::Rejected(Rejection::NotPaired)]
        );
    }

    #[test]
    fn a_client_without_the_paired_key_fails_authentication() {
        let (host_key, _, paired, trusted) = paired_once();
        let impostor = generate_keypair();
        let client = ClientConnection::connect(client_config(&impostor), paired).unwrap();
        let host = HostConnection::new(
            host_config(&host_key),
            vec![trusted],
            Arc::new(PairingGate::new()),
        )
        .unwrap();
        let mut pair = Pair {
            client,
            host,
            client_events: vec![],
            host_events: vec![],
        };
        pair.pump().unwrap();
        assert_eq!(
            pair.host_events,
            vec![HostEvent::Rejected(Rejection::AuthenticationFailed)]
        );
        assert_eq!(
            pair.client_events,
            vec![ClientEvent::Rejected(Rejection::AuthenticationFailed)]
        );
    }

    #[test]
    fn a_host_without_the_paired_key_cannot_answer() {
        let (_, client_key, paired, trusted) = paired_once();
        let impostor = generate_keypair();
        let client = ClientConnection::connect(client_config(&client_key), paired).unwrap();
        let host = HostConnection::new(
            host_config(&impostor),
            vec![trusted],
            Arc::new(PairingGate::new()),
        )
        .unwrap();
        let mut pair = Pair {
            client,
            host,
            client_events: vec![],
            host_events: vec![],
        };
        pair.pump().unwrap();
        assert!(!pair.client.is_established());
        assert_eq!(
            pair.client_events,
            vec![ClientEvent::Rejected(Rejection::AuthenticationFailed)]
        );
    }

    #[test]
    fn a_different_mac_is_noticed() {
        let (host_key, client_key, mut paired, trusted) = paired_once();
        paired.host_id = "another-mac".into();
        let client = ClientConnection::connect(client_config(&client_key), paired).unwrap();
        let host = HostConnection::new(
            host_config(&host_key),
            vec![trusted],
            Arc::new(PairingGate::new()),
        )
        .unwrap();
        let mut pair = Pair {
            client,
            host,
            client_events: vec![],
            host_events: vec![],
        };
        pair.pump().unwrap();
        assert_eq!(
            pair.client_events,
            vec![ClientEvent::Rejected(Rejection::HostMismatch)]
        );
    }

    /// A version 1 client (the iOS app before tools) and a current host settle on 1, and
    /// neither side lets a version 2 message onto that session.
    #[test]
    fn a_version_one_session_carries_no_version_two_messages() {
        let (host_key, client_key, paired, trusted) = paired_once();
        let mut config = client_config(&client_key);
        config.versions = VersionRange { min: 1, max: 1 };
        let client = ClientConnection::connect(config, paired).unwrap();
        let host = HostConnection::new(
            host_config(&host_key),
            vec![trusted],
            Arc::new(PairingGate::new()),
        )
        .unwrap();
        let mut pair = Pair {
            client,
            host,
            client_events: vec![],
            host_events: vec![],
        };
        pair.pump().unwrap();
        assert_eq!(pair.client.version(), Some(1));
        assert_eq!(pair.host.version(), Some(1));
        assert_eq!(
            pair.client
                .send(&ClientMessage::ListTools { request_id: 1 }),
            Err(ProtocolError::NeedsVersion {
                needed: 2,
                session: 1
            })
        );
        assert_eq!(
            pair.host.send(HostMessage::Reply {
                request_id: 1,
                result: ReplyResult::Tools { tools: vec![] },
            }),
            Err(ProtocolError::NeedsVersion {
                needed: 2,
                session: 1
            })
        );
        // Refusing sent nothing and broke nothing: version 1 messages still flow.
        assert!(pair.client.take_outgoing().is_empty());
        assert!(pair.host.take_outgoing().is_empty());
        pair.host
            .send(HostMessage::Reply {
                request_id: 1,
                result: ReplyResult::Failed(RemoteError {
                    code: ErrorCode::Unsupported,
                    message: "Tools need a newer app.".into(),
                }),
            })
            .unwrap();
        pair.client.send(&ClientMessage::SubscribeDevices).unwrap();
        pair.pump().unwrap();
        assert!(matches!(
            pair.client_events.last(),
            Some(ClientEvent::Message(HostMessage::Reply {
                result: ReplyResult::Failed(_),
                ..
            }))
        ));
        assert_eq!(
            pair.host_events.last(),
            Some(&HostEvent::Message(ClientMessage::SubscribeDevices))
        );
    }

    #[test]
    fn a_current_session_carries_tool_messages() {
        let (host_key, client_key, paired, trusted) = paired_once();
        let client = ClientConnection::connect(client_config(&client_key), paired).unwrap();
        let host = HostConnection::new(
            host_config(&host_key),
            vec![trusted],
            Arc::new(PairingGate::new()),
        )
        .unwrap();
        let mut pair = Pair {
            client,
            host,
            client_events: vec![],
            host_events: vec![],
        };
        pair.pump().unwrap();
        assert_eq!(pair.client.version(), Some(crate::PROTOCOL_VERSION));
        let call = ClientMessage::CallTool {
            request_id: 9,
            device_id: "00000000-0000-0000-0000-00000000A001".into(),
            tool: "list_apps".into(),
            arguments_json: "{}".into(),
        };
        pair.client.send(&call).unwrap();
        let reply = HostMessage::Reply {
            request_id: 9,
            result: ReplyResult::Tool(ToolResult {
                text: "[]".into(),
                images: vec![],
                is_error: false,
                truncated: false,
            }),
        };
        pair.host.send(reply.clone()).unwrap();
        pair.pump().unwrap();
        assert_eq!(pair.host_events.last(), Some(&HostEvent::Message(call)));
        assert_eq!(
            pair.client_events.last(),
            Some(&ClientEvent::Message(reply))
        );
    }

    #[test]
    fn foldable_messages_are_only_sent_on_version_three() {
        for version in 1..=3 {
            let (host_key, client_key, paired, trusted) = paired_once();
            let mut config = client_config(&client_key);
            config.versions.max = version;
            let client = ClientConnection::connect(config, paired).unwrap();
            let host = HostConnection::new(
                host_config(&host_key),
                vec![trusted],
                Arc::new(PairingGate::new()),
            )
            .unwrap();
            let mut pair = Pair {
                client,
                host,
                client_events: vec![],
                host_events: vec![],
            };
            pair.pump().unwrap();
            assert_eq!(pair.client.version(), Some(version));
            assert_eq!(pair.host.version(), Some(version));
            let request = ClientMessage::SetPosture {
                request_id: 8,
                device_id: "test-duo".into(),
                target: FoldTarget::HingeAngle(130.5),
            };
            let touches = ClientMessage::FoldableTouches {
                stream_id: 1,
                display_revision: 2,
                touches: vec![TouchPoint {
                    finger: 0,
                    phase: TouchPhase::Began,
                    x: 0.25,
                    y: 0.75,
                }],
            };
            let update = HostMessage::PostureChanged {
                stream_id: 1,
                state: FoldableState {
                    posture: Posture::HalfOpen,
                    hinge_angle: Some(130.5),
                    settable: vec![Posture::Closed, Posture::HalfOpen, Posture::Open],
                    angle_settable: true,
                    unsupported_reason: None,
                    display_revision: 2,
                },
            };
            let refused = Err(ProtocolError::NeedsVersion {
                needed: 3,
                session: version,
            });
            if version < 3 {
                assert_eq!(pair.client.send(&request), refused);
                assert_eq!(pair.client.send(&touches), refused);
                assert_eq!(pair.host.send(update), refused);
                assert!(pair.client.take_outgoing().is_empty());
                assert!(pair.host.take_outgoing().is_empty());
                continue;
            }
            pair.client.send(&request).unwrap();
            pair.client.send(&touches).unwrap();
            pair.host.send(update.clone()).unwrap();
            pair.pump().unwrap();
            assert!(
                pair.host_events
                    .ends_with(&[HostEvent::Message(request), HostEvent::Message(touches),])
            );
            assert_eq!(
                pair.client_events.last(),
                Some(&ClientEvent::Message(update))
            );
        }
    }

    #[test]
    fn foldable_model_messages_are_only_sent_on_version_four() {
        for version in 1..=4 {
            let (host_key, client_key, paired, trusted) = paired_once();
            let mut config = client_config(&client_key);
            config.versions.max = version;
            let client = ClientConnection::connect(config, paired).unwrap();
            let host = HostConnection::new(
                host_config(&host_key),
                vec![trusted],
                Arc::new(PairingGate::new()),
            )
            .unwrap();
            let mut pair = Pair {
                client,
                host,
                client_events: vec![],
                host_events: vec![],
            };
            pair.pump().unwrap();
            assert_eq!(pair.client.version(), Some(version));
            assert_eq!(pair.host.version(), Some(version));
            let configure = ClientMessage::ConfigureFoldableModel {
                stream_id: 1,
                enabled: true,
                view_width: 900.0,
                view_height: 700.0,
                pixels_per_point: 2.0,
                appearance: Appearance::Dark,
            };
            let ack = ClientMessage::FoldableModelAck {
                stream_id: 1,
                sequence: 3,
            };
            let unavailable = HostMessage::FoldableModelUnavailable { stream_id: 1 };
            let refused = Err(ProtocolError::NeedsVersion {
                needed: 4,
                session: version,
            });
            if version < 4 {
                assert_eq!(pair.client.send(&configure), refused);
                assert_eq!(pair.client.send(&ack), refused);
                assert_eq!(pair.host.send(unavailable), refused);
                continue;
            }
            pair.client.send(&configure).unwrap();
            pair.client.send(&ack).unwrap();
            pair.host.send(unavailable.clone()).unwrap();
            pair.pump().unwrap();
            assert!(
                pair.host_events
                    .ends_with(&[HostEvent::Message(configure), HostEvent::Message(ack)])
            );
            assert_eq!(
                pair.client_events.last(),
                Some(&ClientEvent::Message(unavailable))
            );
        }
    }

    #[test]
    fn mjpeg_streams_require_version_five() {
        let (host_key, client_key, paired, trusted) = paired_once();
        for version in 1..=5 {
            let mut config = client_config(&client_key);
            config.versions.max = version;
            let client = ClientConnection::connect(config, paired.clone()).unwrap();
            let host = HostConnection::new(
                host_config(&host_key),
                vec![trusted.clone()],
                Arc::new(PairingGate::new()),
            )
            .unwrap();
            let mut pair = Pair {
                client,
                host,
                client_events: vec![],
                host_events: vec![],
            };
            pair.pump().unwrap();
            assert_eq!(pair.client.version(), Some(version));
            assert_eq!(pair.host.version(), Some(version));

            let request = ClientMessage::StartStream {
                request_id: 1,
                request: StreamRequest {
                    device_id: "A".into(),
                    max_fps: 60,
                    max_long_side: 720,
                    codecs: vec![VideoCodec::H264, VideoCodec::Mjpeg],
                },
            };
            let info = StreamInfo {
                stream_id: 1,
                device_id: "A".into(),
                codec: VideoCodec::Mjpeg,
                width: 360,
                height: 720,
                point_width: 360.0,
                point_height: 720.0,
                orientation: Orientation::Portrait,
                capabilities: DeviceCapabilities::default(),
            };
            let reply = HostMessage::Reply {
                request_id: 1,
                result: ReplyResult::StreamStarted(info.clone()),
            };
            let format = HostMessage::StreamFormat(info);
            if version < 5 {
                let refused = Err(ProtocolError::NeedsVersion {
                    needed: 5,
                    session: version,
                });
                assert_eq!(pair.client.send(&request), refused);
                assert_eq!(pair.host.send(reply), refused);
                assert_eq!(pair.host.send(format), refused);
                assert!(pair.client.take_outgoing().is_empty());
                assert!(pair.host.take_outgoing().is_empty());
            } else {
                pair.client.send(&request).unwrap();
                pair.host.send(reply.clone()).unwrap();
                pair.host.send(format.clone()).unwrap();
                pair.pump().unwrap();
                assert_eq!(pair.host_events.last(), Some(&HostEvent::Message(request)));
                assert!(
                    pair.client_events
                        .ends_with(&[ClientEvent::Message(reply), ClientEvent::Message(format),])
                );
            }
        }
    }

    /// A browser on version 6 asks a host for its agents' activity; a version 5 host (an older
    /// Mac app) settles on 5, so the page never sends the request and the host never pushes it.
    #[test]
    fn agent_activity_is_only_sent_on_version_six() {
        let (host_key, client_key, paired, trusted) = paired_once();
        for version in 4..=6 {
            let mut config = client_config(&client_key);
            config.versions.max = version;
            let client = ClientConnection::connect(config, paired.clone()).unwrap();
            let host = HostConnection::new(
                host_config(&host_key),
                vec![trusted.clone()],
                Arc::new(PairingGate::new()),
            )
            .unwrap();
            let mut pair = Pair {
                client,
                host,
                client_events: vec![],
                host_events: vec![],
            };
            pair.pump().unwrap();
            assert_eq!(pair.client.version(), Some(version));
            assert_eq!(pair.host.version(), Some(version));

            let subscribe = ClientMessage::SubscribeAgents;
            let agents = HostMessage::Agents(RemoteAgents {
                server: RemoteAgentServer {
                    status: RemoteAgentServerStatus::Running { agents: 1 },
                    address: Some("~/Library/Application Support/Tether/mcp.sock".into()),
                },
                driving: vec!["A".into()],
                replaces: true,
                activity: vec![RemoteActivity {
                    id: "1".into(),
                    tool: "tap".into(),
                    summary: "Tap at (10, 20)".into(),
                    device_id: Some("A".into()),
                    started_at_ms: 1_765_000_000_000,
                    finished_at_ms: None,
                    outcome: RemoteActivityOutcome::Running,
                    by_this_client: false,
                }],
                setup: vec![],
            });
            if version < 6 {
                let refused = Err(ProtocolError::NeedsVersion {
                    needed: 6,
                    session: version,
                });
                assert_eq!(pair.client.send(&subscribe), refused);
                assert_eq!(pair.host.send(agents), refused);
                assert!(pair.client.take_outgoing().is_empty());
                assert!(pair.host.take_outgoing().is_empty());
            } else {
                pair.client.send(&subscribe).unwrap();
                pair.host.send(agents.clone()).unwrap();
                pair.pump().unwrap();
                assert_eq!(
                    pair.host_events.last(),
                    Some(&HostEvent::Message(subscribe))
                );
                assert_eq!(
                    pair.client_events.last(),
                    Some(&ClientEvent::Message(agents))
                );
            }
        }
    }

    /// A page on version 9 sends an app to a version 8 host (an older Mac app): the session
    /// settles on 8, so the page never sends the upload the host could not decode.
    #[test]
    fn app_uploads_are_only_sent_on_version_nine() {
        let (host_key, client_key, paired, trusted) = paired_once();
        for version in 8..=9 {
            let mut host_config = host_config(&host_key);
            host_config.versions.max = version;
            let client =
                ClientConnection::connect(client_config(&client_key), paired.clone()).unwrap();
            let host = HostConnection::new(
                host_config,
                vec![trusted.clone()],
                Arc::new(PairingGate::new()),
            )
            .unwrap();
            let mut pair = Pair {
                client,
                host,
                client_events: vec![],
                host_events: vec![],
            };
            pair.pump().unwrap();
            assert_eq!(pair.client.version(), Some(version));

            let chunk = ClientMessage::AppUploadChunk {
                request_id: 1,
                device_id: "A".into(),
                file_name: "Sample.apk".into(),
                offset: 0,
                total_bytes: 4,
                data: vec![0x50, 0x4b, 0x03, 0x04],
            };
            let cancel = ClientMessage::CancelAppUpload {
                device_id: "A".into(),
            };
            for message in [chunk, cancel] {
                if version < 9 {
                    let refused = Err(ProtocolError::NeedsVersion {
                        needed: 9,
                        session: version,
                    });
                    assert_eq!(pair.client.send(&message), refused);
                    assert!(pair.client.take_outgoing().is_empty());
                } else {
                    pair.client.send(&message).unwrap();
                    pair.pump().unwrap();
                    assert_eq!(pair.host_events.last(), Some(&HostEvent::Message(message)));
                }
            }
        }
    }

    #[test]
    fn session_messages_respect_the_negotiated_version() {
        let (host_key, client_key, paired, trusted) = paired_once();
        for (host_max, client_max) in [(9, 10), (10, 9), (10, 10)]
            .into_iter()
            .chain((10..14).flat_map(|old| [(old, 14), (14, old)]))
            .chain((14..=18).flat_map(|host| (14..=18).map(move |client| (host, client))))
        {
            let mut host_config = host_config(&host_key);
            host_config.versions.max = host_max;
            let mut client_config = client_config(&client_key);
            client_config.versions.max = client_max;
            let client = ClientConnection::connect(client_config, paired.clone()).unwrap();
            let host = HostConnection::new(
                host_config,
                vec![trusted.clone()],
                Arc::new(PairingGate::new()),
            )
            .unwrap();
            let mut pair = Pair {
                client,
                host,
                client_events: vec![],
                host_events: vec![],
            };
            pair.pump().unwrap();
            let version = host_max.min(client_max);
            assert_eq!(pair.client.version(), Some(version));

            let views = ClientMessage::ShowDeviceViews {
                device_ids: vec!["A".into(), "B".into()],
                preview_ids: vec!["B".into()],
            };
            let preview = ClientMessage::PreviewStream {
                request_id: 3,
                request: crate::StreamRequest {
                    device_id: "B".into(),
                    max_fps: 20,
                    max_long_side: 576,
                    codecs: vec![crate::VideoCodec::Mjpeg],
                },
            };
            for (message, index) in [(views, 33), (preview, 34)] {
                if version < 15 {
                    assert_eq!(
                        pair.client.send(&message),
                        Err(ProtocolError::NeedsVersion {
                            needed: 15,
                            session: version,
                        })
                    );
                    assert!(pair.client.take_outgoing().is_empty());
                } else {
                    assert_eq!(postcard::to_allocvec(&message).unwrap()[0], index);
                    pair.client.send(&message).unwrap();
                    pair.pump().unwrap();
                    assert_eq!(pair.host_events.last(), Some(&HostEvent::Message(message)));
                }
            }

            let inventory = HostMessage::RegisteredDevices {
                devices: vec![crate::RegisteredRemoteDevice {
                    device: crate::RemoteDevice {
                        id: "A".into(),
                        name: "Test device".into(),
                        kind: crate::DeviceKind::Simulator,
                        platform: crate::DevicePlatform::Ios,
                        os_version: "26".into(),
                        model_name: "Test model".into(),
                        state: crate::DeviceState::Booted,
                        unavailability_reason: None,
                        can_boot: true,
                    },
                    registration_id: "registration-a".into(),
                }],
            };
            if version < 16 {
                assert_eq!(
                    pair.host.send(inventory),
                    Err(ProtocolError::NeedsVersion {
                        needed: 16,
                        session: version,
                    })
                );
                assert!(pair.host.take_outgoing().is_empty());
            } else {
                assert_eq!(postcard::to_allocvec(&inventory).unwrap()[0], 21);
                pair.host.send(inventory.clone()).unwrap();
                pair.pump().unwrap();
                assert_eq!(
                    pair.client_events.last(),
                    Some(&ClientEvent::Message(inventory))
                );
            }

            let appearances = HostMessage::DeviceAppearances {
                devices: vec![crate::RemoteDeviceAppearance {
                    device_id: "A".into(),
                    model_identifier: Some("iPhone18,1".into()),
                    enclosure_color: Some("8".into()),
                }],
            };
            if version < 17 {
                assert_eq!(
                    pair.host.send(appearances),
                    Err(ProtocolError::NeedsVersion {
                        needed: 17,
                        session: version,
                    })
                );
                assert!(pair.host.take_outgoing().is_empty());
            } else {
                assert_eq!(postcard::to_allocvec(&appearances).unwrap()[0], 22);
                pair.host.send(appearances.clone()).unwrap();
                pair.pump().unwrap();
                assert_eq!(
                    pair.client_events.last(),
                    Some(&ClientEvent::Message(appearances))
                );
            }

            // Frames of two streams that come together are acknowledged with the last of each, and
            // only to a host that knows the message.
            let frame = |stream_id, sequence| {
                HostMessage::VideoFrame(crate::VideoFrame {
                    stream_id,
                    sequence,
                    capture_time_us: 1,
                    keyframe: false,
                    parameter_sets: vec![],
                    data: vec![0; 8],
                })
            };
            for (stream_id, sequence) in [(1, 7), (2, 300), (1, 8)] {
                pair.host.send(frame(stream_id, sequence)).unwrap();
            }
            let frames = pair.host.take_outgoing();
            assert_eq!(pair.client.receive(&frames).unwrap().len(), 3);
            let answer = pair.client.take_outgoing();
            if version < 18 {
                assert!(answer.is_empty());
            } else {
                let acks =
                    [(1, 8), (2, 300)].map(|(stream_id, sequence)| ClientMessage::VideoAck {
                        stream_id,
                        sequence,
                    });
                assert_eq!(postcard::to_allocvec(&acks[0]).unwrap(), [35, 1, 8]);
                assert_eq!(
                    pair.host.receive(&answer).unwrap(),
                    acks.map(HostEvent::Message)
                );
            }
            let show = ClientMessage::TakeOver {
                request_id: 1,
                device_id: "A".into(),
            };
            let rows = vec![crate::RemoteDeviceSession {
                device_id: "A".into(),
                holder: crate::RemoteSessionHolder::Agent { name: None },
                since_ms: 1,
                waiting_ms_left: None,
            }];
            let exact = HostMessage::DeviceSessionsExact {
                sessions: rows.clone(),
                takeover_ids: [("A".into(), "marker".into())].into(),
            };
            let confirm = ClientMessage::TakeOverExact {
                request_id: 2,
                device_id: "A".into(),
                takeover_id: "marker".into(),
            };
            if version < 14 {
                let refused = Err(ProtocolError::NeedsVersion {
                    needed: 14,
                    session: version,
                });
                assert_eq!(pair.client.send(&confirm), refused);
                assert_eq!(pair.host.send(exact), refused);
                assert!(pair.client.take_outgoing().is_empty());
                assert!(pair.host.take_outgoing().is_empty());
            } else {
                assert_eq!(postcard::to_allocvec(&confirm).unwrap()[0], 32);
                assert_eq!(postcard::to_allocvec(&exact).unwrap()[0], 20);
                pair.host.send(exact.clone()).unwrap();
                pair.pump().unwrap();
                assert_eq!(
                    pair.client_events.last(),
                    Some(&ClientEvent::Message(exact))
                );
                pair.client.send(&confirm).unwrap();
                pair.pump().unwrap();
                assert_eq!(pair.host_events.last(), Some(&HostEvent::Message(confirm)));
            }
            let sessions = HostMessage::DeviceSessions { sessions: rows };
            if version < 10 {
                let refused = Err(ProtocolError::NeedsVersion {
                    needed: 10,
                    session: version,
                });
                assert_eq!(pair.client.send(&show), refused);
                assert_eq!(pair.host.send(sessions), refused);
                assert!(pair.client.take_outgoing().is_empty());
            } else {
                pair.client.send(&show).unwrap();
                pair.host.send(sessions.clone()).unwrap();
                pair.pump().unwrap();
                assert_eq!(pair.host_events.last(), Some(&HostEvent::Message(show)));
                assert_eq!(
                    pair.client_events.last(),
                    Some(&ClientEvent::Message(sessions))
                );
            }
        }
    }

    /// A page on version 11 and a host on 10, and the other way round: no sound message crosses a
    /// session below 11. On 11 a listen, the sound states and a packet arrive as they were sent.
    #[test]
    fn sound_messages_are_only_sent_on_version_eleven() {
        let (host_key, client_key, paired, trusted) = paired_once();
        for (host_max, client_max) in [(10, 11), (11, 10), (11, 11)] {
            let mut host_config = host_config(&host_key);
            host_config.versions.max = host_max;
            let mut client_config = client_config(&client_key);
            client_config.versions.max = client_max;
            let client = ClientConnection::connect(client_config, paired.clone()).unwrap();
            let host = HostConnection::new(
                host_config,
                vec![trusted.clone()],
                Arc::new(PairingGate::new()),
            )
            .unwrap();
            let mut pair = Pair {
                client,
                host,
                client_events: vec![],
                host_events: vec![],
            };
            pair.pump().unwrap();
            let version = host_max.min(client_max);
            assert_eq!(pair.client.version(), Some(version));

            let listen = ClientMessage::Listen {
                device_id: Some("A".into()),
            };
            let sound = [
                HostMessage::DeviceSound {
                    enabled: true,
                    devices: vec![
                        RemoteDeviceSound {
                            device_id: "A".into(),
                            status: SoundStatus::Playing {
                                codec: AudioCodec::Opus,
                                sample_rate: 48_000,
                                channels: 2,
                            },
                        },
                        RemoteDeviceSound {
                            device_id: "B".into(),
                            status: SoundStatus::Unavailable {
                                reason: "No sound here.".into(),
                            },
                        },
                        RemoteDeviceSound {
                            device_id: "C".into(),
                            status: SoundStatus::HeldByOther,
                        },
                        RemoteDeviceSound {
                            device_id: "D".into(),
                            status: SoundStatus::PermissionMissing {
                                reason: "Allow it.".into(),
                            },
                        },
                    ],
                },
                HostMessage::SoundPacket(SoundPacket {
                    device_id: "A".into(),
                    sequence: 7,
                    capture_time_us: 1_234_567,
                    frames: 960,
                    data: vec![0xFC, 1, 2, 3],
                }),
            ];
            if version < 11 {
                let refused = Err(ProtocolError::NeedsVersion {
                    needed: 11,
                    session: version,
                });
                assert_eq!(pair.client.send(&listen), refused);
                for message in sound {
                    assert_eq!(pair.host.send(message), refused);
                }
                assert!(pair.client.take_outgoing().is_empty());
                assert!(pair.host.take_outgoing().is_empty());
            } else {
                pair.client.send(&listen).unwrap();
                for message in sound.clone() {
                    pair.host.send(message).unwrap();
                }
                pair.pump().unwrap();
                assert_eq!(pair.host_events.last(), Some(&HostEvent::Message(listen)));
                let received: Vec<_> = pair.client_events[pair.client_events.len() - 2..].to_vec();
                assert_eq!(received, sound.map(ClientEvent::Message).to_vec());
            }
        }
    }

    #[test]
    fn microphone_needs_version_twelve_in_both_directions() {
        let (host_key, client_key, paired, trusted) = paired_once();
        for (host_max, client_max) in [(11, 12), (12, 11), (12, 12)] {
            let mut host_config = host_config(&host_key);
            host_config.versions.max = host_max;
            let mut client_config = client_config(&client_key);
            client_config.versions.max = client_max;
            let mut pair = Pair {
                client: ClientConnection::connect(client_config, paired.clone()).unwrap(),
                host: HostConnection::new(
                    host_config,
                    vec![trusted.clone()],
                    Arc::new(PairingGate::new()),
                )
                .unwrap(),
                client_events: vec![],
                host_events: vec![],
            };
            pair.pump().unwrap();
            let incoming = [
                ClientMessage::Microphone {
                    stream_id: 7,
                    microphone_id: 3,
                    active: true,
                },
                ClientMessage::MicrophonePacket {
                    microphone_id: 3,
                    data: vec![123; 1920],
                },
            ];
            let outgoing = [
                HostMessage::MicrophoneAvailable {
                    stream_id: 7,
                    available: true,
                },
                HostMessage::MicrophoneState {
                    microphone_id: 3,
                    active: true,
                    reason: String::new(),
                },
            ];
            if host_max.min(client_max) == 11 {
                let refused = Err(ProtocolError::NeedsVersion {
                    needed: 12,
                    session: 11,
                });
                for message in incoming {
                    assert_eq!(pair.client.send(&message), refused);
                }
                for message in outgoing {
                    assert_eq!(pair.host.send(message), refused);
                }
                assert!(pair.client.take_outgoing().is_empty());
                assert!(pair.host.take_outgoing().is_empty());
            } else {
                for message in &incoming {
                    pair.client.send(message).unwrap();
                }
                for message in outgoing.clone() {
                    pair.host.send(message).unwrap();
                }
                pair.pump().unwrap();
                assert!(
                    pair.host_events
                        .ends_with(&incoming.map(HostEvent::Message))
                );
                assert!(
                    pair.client_events
                        .ends_with(&outgoing.map(ClientEvent::Message))
                );
            }
        }
    }

    #[test]
    fn versions_that_do_not_overlap_are_refused_with_the_hosts_range() {
        let mut config = client_config(&generate_keypair());
        // A range wholly above what the host speaks.
        config.versions = VersionRange {
            min: crate::PROTOCOL_VERSION + 1,
            max: crate::PROTOCOL_VERSION + 3,
        };
        let client = ClientConnection::pair(config, "123456").unwrap();
        let gate = Arc::new(PairingGate::new());
        gate.open();
        let host = HostConnection::new(host_config(&generate_keypair()), vec![], Arc::clone(&gate))
            .unwrap();
        let mut pair = Pair {
            client,
            host,
            client_events: vec![],
            host_events: vec![],
        };
        pair.pump().unwrap();
        assert_eq!(
            pair.client_events,
            vec![ClientEvent::Rejected(Rejection::VersionMismatch {
                min: crate::version::MIN_PROTOCOL_VERSION,
                max: crate::PROTOCOL_VERSION
            })]
        );
        // A version mismatch spends no pairing attempt.
        assert!(matches!(
            gate.status(),
            crate::pairing::PairingStatus::Open {
                attempts_left: 5,
                ..
            }
        ));
    }

    #[test]
    fn encrypted_video_requires_ordered_reliable_delivery() {
        for disruption in ["none", "missing", "duplicate", "reordered"] {
            let gate = Arc::new(PairingGate::new());
            let mut session = pair(
                &gate.open().code,
                &gate,
                &generate_keypair(),
                &generate_keypair(),
            );
            let frame = HostMessage::VideoFrame(VideoFrame {
                stream_id: 1,
                sequence: 1,
                capture_time_us: 42,
                keyframe: true,
                parameter_sets: vec![],
                data: vec![42; framing::MAX_CHUNK * 3],
            });
            session.host.send(frame.clone()).unwrap();
            let wire = session.host.take_outgoing();
            let chunk = framing::HEADER_LEN + framing::NOISE_MAX_MESSAGE;
            let mut parts = wire.chunks(chunk).collect::<Vec<_>>();
            assert_eq!(parts.len(), 4);
            match disruption {
                "missing" => {
                    parts.remove(1);
                }
                "duplicate" => parts.insert(2, parts[1]),
                "reordered" => parts.swap(1, 2),
                _ => {}
            }
            let mut events = Vec::new();
            let result = parts.concat().chunks(1200).try_for_each(|packet| {
                session
                    .client
                    .receive(packet)
                    .map(|received| events.extend(received))
            });
            if disruption == "none" {
                result.unwrap();
                assert_eq!(events, vec![ClientEvent::Message(frame)]);
            } else {
                assert!(matches!(result, Err(ProtocolError::Crypto(_))));
                assert!(events.is_empty());
                assert!(session.client.is_closed());
            }
        }
    }

    #[test]
    fn tampered_session_data_is_refused() {
        let (host_key, client_key, paired, trusted) = paired_once();
        let mut client = ClientConnection::connect(client_config(&client_key), paired).unwrap();
        let mut host = HostConnection::new(
            host_config(&host_key),
            vec![trusted],
            Arc::new(PairingGate::new()),
        )
        .unwrap();
        host.receive(&client.take_outgoing()).unwrap(); // hello
        client.receive(&host.take_outgoing()).unwrap();
        host.receive(&client.take_outgoing()).unwrap(); // KK message 1
        client.receive(&host.take_outgoing()).unwrap(); // KK message 2 and the welcome
        assert!(client.is_established() && host.is_established());
        client.send(&ClientMessage::SubscribeDevices).unwrap();
        let mut bytes = client.take_outgoing();
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        assert!(matches!(
            host.receive(&bytes),
            Err(ProtocolError::Crypto(_))
        ));
        assert!(host.is_closed());
    }

    #[test]
    fn garbage_is_not_tether() {
        let mut host = HostConnection::new(
            host_config(&generate_keypair()),
            vec![],
            Arc::new(PairingGate::new()),
        )
        .unwrap();
        assert_eq!(
            host.receive(b"GET / HTTP/1.1\r\n\r\n"),
            Err(ProtocolError::NotTether)
        );
        let mut host = HostConnection::new(
            host_config(&generate_keypair()),
            vec![],
            Arc::new(PairingGate::new()),
        )
        .unwrap();
        let mut frame = Vec::new();
        framing::encode_frame(FrameKind::ClientHello, b"NOPE....", &mut frame);
        assert_eq!(host.receive(&frame), Err(ProtocolError::NotTether));
    }

    #[test]
    fn sending_before_the_session_is_up_fails() {
        let mut client =
            ClientConnection::pair(client_config(&generate_keypair()), "123456").unwrap();
        assert_eq!(
            client.send(&ClientMessage::SubscribeDevices),
            Err(ProtocolError::NotEstablished)
        );
    }
}
