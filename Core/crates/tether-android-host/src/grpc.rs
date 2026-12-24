//! The emulator's gRPC control service (`android.emulation.control.EmulatorController`) over
//! plain HTTP/2 on loopback, with the token of the emulator's announcement as bearer. Only the
//! messages the session sends: touches, keys, text, location and status, and the stream of
//! screenshots, which has a connection of its own ([`Grpc::stream`]). The encodings follow the
//! Swift `EmulatorController`.

use std::time::Duration;

use bytes::{Buf, Bytes, BytesMut};
use h2::client::SendRequest;
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::timeout;

use crate::HostError;

const SERVICE: &str = "android.emulation.control.EmulatorController";
/// The largest reply the host reads; `getStatus` is a few kilobytes.
const MAX_REPLY: usize = 4 * 1024 * 1024;
/// The largest message of a stream: a screen of 2048 by 4096 pixels, four bytes each.
const MAX_STREAMED: usize = 33 * 1024 * 1024;

// MARK: Protobuf

/// Writes protobuf fields.
#[derive(Debug, Default, Clone)]
pub struct ProtoWriter {
    pub data: Vec<u8>,
}

impl ProtoWriter {
    fn key(&mut self, field: u32, wire: u8) {
        self.raw_varint(u64::from(field) << 3 | u64::from(wire));
    }

    fn raw_varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.data.push((value as u8 & 0x7F) | 0x80);
            value >>= 7;
        }
        self.data.push(value as u8);
    }

    pub fn varint(&mut self, field: u32, value: u64) {
        self.key(field, 0);
        self.raw_varint(value);
    }

    /// An `int32`/`int64` field; negative numbers take ten bytes, as protobuf says.
    pub fn int(&mut self, field: u32, value: i64) {
        self.varint(field, value as u64);
    }

    pub fn bool(&mut self, field: u32, value: bool) {
        self.varint(field, u64::from(value));
    }

    pub fn double(&mut self, field: u32, value: f64) {
        self.key(field, 1);
        self.data.extend_from_slice(&value.to_le_bytes());
    }

    pub fn bytes(&mut self, field: u32, value: &[u8]) {
        self.key(field, 2);
        self.raw_varint(value.len() as u64);
        self.data.extend_from_slice(value);
    }

    pub fn string(&mut self, field: u32, value: &str) {
        self.bytes(field, value.as_bytes());
    }

    pub fn message(&mut self, field: u32, build: impl FnOnce(&mut ProtoWriter)) {
        let mut inner = ProtoWriter::default();
        build(&mut inner);
        self.bytes(field, &inner.data);
    }
}

/// One field read from a message.
#[derive(Debug, Clone, PartialEq)]
pub enum ProtoValue<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
}

/// Every field of `data` in order, or `None` when it is not a well-formed message.
pub fn fields(mut data: &[u8]) -> Option<Vec<(u32, ProtoValue<'_>)>> {
    fn varint(data: &mut &[u8]) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = data.split_first()?;
            *data = rest;
            value |= u64::from(byte & 0x7F) << shift;
            if byte < 0x80 {
                return Some(value);
            }
        }
        None
    }
    let mut found = Vec::new();
    while !data.is_empty() {
        let key = varint(&mut data)?;
        let field = u32::try_from(key >> 3).ok()?;
        let value = match key & 7 {
            0 => ProtoValue::Varint(varint(&mut data)?),
            1 => {
                let (bytes, rest) = data.split_at_checked(8)?;
                data = rest;
                ProtoValue::Fixed64(u64::from_le_bytes(bytes.try_into().ok()?))
            }
            2 => {
                let length = usize::try_from(varint(&mut data)?).ok()?;
                let (bytes, rest) = data.split_at_checked(length)?;
                data = rest;
                ProtoValue::Bytes(bytes)
            }
            5 => {
                let (bytes, rest) = data.split_at_checked(4)?;
                data = rest;
                ProtoValue::Fixed32(u32::from_le_bytes(bytes.try_into().ok()?))
            }
            _ => return None,
        };
        found.push((field, value));
    }
    Some(found)
}

fn field<'a>(data: &'a [u8], number: u32) -> Option<ProtoValue<'a>> {
    fields(data)?
        .into_iter()
        .find(|(field, _)| *field == number)
        .map(|(_, value)| value)
}

fn string_field(data: &[u8], number: u32) -> Option<String> {
    match field(data, number)? {
        ProtoValue::Bytes(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        _ => None,
    }
}

// MARK: Requests

/// One finger of a touch event, in framebuffer pixels of the native orientation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Touch {
    pub x: i64,
    pub y: i64,
    /// Stays the same for one finger while it is down.
    pub identifier: i64,
    /// Zero lifts the finger.
    pub pressure: i64,
}

pub fn touch_request(touches: &[Touch], display: i64) -> Vec<u8> {
    let mut writer = ProtoWriter::default();
    for touch in touches {
        writer.message(1, |message| {
            message.int(1, touch.x);
            message.int(2, touch.y);
            message.int(3, touch.identifier);
            message.int(4, touch.pressure);
            if touch.pressure > 0 {
                message.int(5, 10);
            }
            // NEVER_EXPIRE: every finger is lifted explicitly.
            message.varint(7, 1);
        });
    }
    if display > 0 {
        writer.int(2, display);
    }
    writer.data
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEventType {
    Down = 0,
    Up = 1,
    Press = 2,
}

/// A key by its USB HID usage (page 7).
pub fn key_usage_request(usage: u16, kind: KeyEventType) -> Vec<u8> {
    let mut writer = ProtoWriter::default();
    writer.varint(1, 0);
    writer.varint(2, kind as u64);
    writer.int(3, 0x07_0000 | i64::from(usage));
    writer.data
}

/// A key by its W3C name ("GoHome", "GoBack", "AudioVolumeUp"…).
pub fn key_name_request(name: &str, kind: KeyEventType) -> Vec<u8> {
    let mut writer = ProtoWriter::default();
    writer.varint(2, kind as u64);
    writer.string(4, name);
    writer.data
}

/// The GPS receiver's position. `passiveUpdate` is false so the emulator does not put back a fix
/// of its own.
pub fn gps_request(latitude: f64, longitude: f64, altitude: f64) -> Vec<u8> {
    let mut writer = ProtoWriter::default();
    writer.bool(1, false);
    writer.double(2, latitude);
    writer.double(3, longitude);
    writer.double(4, 0.0);
    writer.double(5, 0.0);
    writer.double(6, altitude);
    writer.int(7, 4);
    writer.data
}

/// What `getStatus` says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    pub version: String,
    pub booted: bool,
}

pub fn status(reply: &[u8]) -> Status {
    Status {
        version: string_field(reply, 1).unwrap_or_default(),
        booted: matches!(field(reply, 3), Some(ProtoValue::Varint(value)) if value != 0),
    }
}

// MARK: Client

/// A connection to one emulator's gRPC port, opened again when it breaks.
pub struct Grpc {
    port: u16,
    token: Option<String>,
    sender: Mutex<Option<SendRequest<Bytes>>>,
    gate: Option<std::sync::Arc<crate::gate::Gate>>,
}

impl std::fmt::Debug for Grpc {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Grpc")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl Grpc {
    pub fn new(port: u16, token: Option<String>) -> Self {
        Self {
            port,
            token,
            sender: Mutex::new(None),
            gate: None,
        }
    }

    /// The same client, whose calls stop passing once `gate` ends.
    pub fn gated(mut self, gate: std::sync::Arc<crate::gate::Gate>) -> Self {
        self.gate = Some(gate);
        self
    }

    /// Closes the connection. A gated client opens no other once its gate has ended.
    pub async fn close(&self) {
        self.sender.lock().await.take();
    }

    async fn sender(&self) -> Result<SendRequest<Bytes>, HostError> {
        let mut slot = self.sender.lock().await;
        if let Some(sender) = slot.as_ref() {
            return Ok(sender.clone());
        }
        let sender = self.connect(None).await?;
        *slot = Some(sender.clone());
        Ok(sender)
    }

    /// Opens a connection. `window` is how many bytes the emulator may send ahead of the reader.
    async fn connect(&self, window: Option<u32>) -> Result<SendRequest<Bytes>, HostError> {
        let stream = timeout(
            Duration::from_secs(5),
            TcpStream::connect(("127.0.0.1", self.port)),
        )
        .await
        .map_err(|_| HostError::Grpc("it did not answer.".into()))?
        .map_err(|error| HostError::Grpc(error.to_string()))?;
        stream.set_nodelay(true).ok();
        let mut builder = h2::client::Builder::new();
        builder.max_frame_size(16 * 1024);
        if let Some(window) = window {
            builder
                .initial_window_size(window)
                .initial_connection_window_size(window);
        }
        let (sender, connection) = builder
            .handshake::<_, Bytes>(stream)
            .await
            .map_err(|error| HostError::Grpc(error.to_string()))?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(sender)
    }

    /// Calls `method` with `request` on `sender` and returns the head of the answer.
    async fn begin(
        &self,
        sender: SendRequest<Bytes>,
        method: &str,
        request: &[u8],
    ) -> Result<http::Response<h2::RecvStream>, HostError> {
        let failed = |error: h2::Error| HostError::Grpc(error.to_string());
        let mut sender = sender.ready().await.map_err(failed)?;
        let mut builder = http::Request::builder()
            .method("POST")
            .uri(format!("http://127.0.0.1:{}/{SERVICE}/{method}", self.port))
            .header("content-type", "application/grpc")
            .header("te", "trailers");
        if let Some(token) = &self.token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        let head = builder
            .body(())
            .map_err(|error| HostError::Grpc(error.to_string()))?;
        let (response, mut body) = sender.send_request(head, false).map_err(failed)?;
        let mut message = Vec::with_capacity(5 + request.len());
        message.push(0);
        message.extend_from_slice(&(request.len() as u32).to_be_bytes());
        message.extend_from_slice(request);
        body.send_data(Bytes::from(message), true).map_err(failed)?;
        let response = response.await.map_err(failed)?;
        if response.status() != http::StatusCode::OK {
            return Err(HostError::Grpc(format!(
                "HTTP status {}",
                response.status()
            )));
        }
        Ok(response)
    }

    /// Calls a method that answers with one message after the other, over a connection of its
    /// own, so that what a slow reader leaves there never holds up a touch. The caller runs this,
    /// and reads the messages, under its gate.
    pub(crate) async fn stream(
        &self,
        method: &str,
        request: &[u8],
        window: u32,
    ) -> Result<Messages, HostError> {
        let begin = async {
            let sender = self.connect(Some(window)).await?;
            self.begin(sender, method, request).await
        };
        let response = timeout(Duration::from_secs(10), begin)
            .await
            .map_err(|_| HostError::TimedOut(format!("the emulator to answer {method}")))??;
        Ok(Messages {
            body: response.into_body(),
            read: BytesMut::new(),
        })
    }

    /// Calls `method` with `request` and returns the reply message.
    pub async fn unary(&self, method: &str, request: &[u8]) -> Result<Vec<u8>, HostError> {
        match &self.gate {
            Some(gate) => gate.run(self.unary_ungated(method, request)).await,
            None => self.unary_ungated(method, request).await,
        }
    }

    async fn unary_ungated(&self, method: &str, request: &[u8]) -> Result<Vec<u8>, HostError> {
        let result = timeout(Duration::from_secs(10), self.call(method, request)).await;
        let result = match result {
            Ok(result) => result,
            Err(_) => Err(HostError::TimedOut(format!(
                "the emulator to answer {method}"
            ))),
        };
        if result.is_err() {
            // The next call connects again.
            *self.sender.lock().await = None;
        }
        result
    }

    async fn call(&self, method: &str, request: &[u8]) -> Result<Vec<u8>, HostError> {
        let failed = |error: h2::Error| HostError::Grpc(error.to_string());
        let sender = self.sender().await?;
        let response = self.begin(sender, method, request).await?;
        let (parts, mut stream) = response.into_parts();
        let mut data = Vec::new();
        while let Some(chunk) = stream.data().await {
            let chunk = chunk.map_err(failed)?;
            let _ = stream.flow_control().release_capacity(chunk.len());
            if data.len() + chunk.len() > MAX_REPLY {
                return Err(HostError::OutputTooLarge(MAX_REPLY));
            }
            data.extend_from_slice(chunk.chunk());
        }
        let trailers = stream.trailers().await.map_err(failed)?;
        // A refusal may come in the headers alone (a "trailers-only" reply).
        let grpc_status = |map: &http::HeaderMap| {
            map.get("grpc-status")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let status = trailers
            .as_ref()
            .and_then(grpc_status)
            .or_else(|| grpc_status(&parts.headers));
        if status.as_deref().is_some_and(|status| status != "0") {
            let reason = trailers
                .as_ref()
                .and_then(|map| map.get("grpc-message"))
                .or_else(|| parts.headers.get("grpc-message"))
                .and_then(|value| value.to_str().ok())
                .unwrap_or("refused");
            return Err(HostError::Grpc(format!("{method}: {reason}")));
        }
        if data.len() < 5 {
            return Err(HostError::Grpc(format!("{method} gave no reply.")));
        }
        let length = u32::from_be_bytes([data[1], data[2], data[3], data[4]]) as usize;
        let reply = data
            .get(5..5 + length)
            .ok_or_else(|| HostError::Grpc(format!("{method} gave a cut-off reply.")))?;
        Ok(reply.to_vec())
    }

    pub async fn send_touches(&self, touches: &[Touch]) -> Result<(), HostError> {
        self.unary("sendTouch", &touch_request(touches, 0))
            .await
            .map(drop)
    }

    pub async fn send_key_usage(&self, usage: u16, kind: KeyEventType) -> Result<(), HostError> {
        self.unary("sendKey", &key_usage_request(usage, kind))
            .await
            .map(drop)
    }

    pub async fn send_key_name(&self, name: &str) -> Result<(), HostError> {
        self.unary("sendKey", &key_name_request(name, KeyEventType::Press))
            .await
            .map(drop)
    }

    pub async fn set_gps(
        &self,
        latitude: f64,
        longitude: f64,
        altitude: f64,
    ) -> Result<(), HostError> {
        self.unary("setGps", &gps_request(latitude, longitude, altitude))
            .await
            .map(drop)
    }

    pub async fn status(&self) -> Result<Status, HostError> {
        Ok(status(&self.unary("getStatus", &[]).await?))
    }
}

/// The messages of an answer that goes on. Dropping it closes its connection.
pub(crate) struct Messages {
    body: h2::RecvStream,
    read: BytesMut,
}

impl Messages {
    /// The next message; `None` when the emulator ended the answer. Nothing is lost when the
    /// future is dropped halfway: what was read stays here.
    pub(crate) async fn next(&mut self) -> Result<Option<Bytes>, HostError> {
        loop {
            if let Some(length) = self.read.get(1..5) {
                let length = u32::from_be_bytes(length.try_into().unwrap_or_default()) as usize;
                if length > MAX_STREAMED {
                    return Err(HostError::OutputTooLarge(MAX_STREAMED));
                }
                if self.read.len() >= 5 + length {
                    self.read.advance(5);
                    return Ok(Some(self.read.split_to(length).freeze()));
                }
            }
            let Some(chunk) = self.body.data().await else {
                return Ok(None);
            };
            let chunk = chunk.map_err(|error| HostError::Grpc(error.to_string()))?;
            let _ = self.body.flow_control().release_capacity(chunk.len());
            self.read.extend_from_slice(&chunk);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::net::TcpListener;

    /// A gRPC server that records each call (method, request) and answers `getStatus` with a
    /// booted status; it refuses calls without the right bearer token.
    pub async fn fake_grpc(token: &'static str) -> (u16, Arc<StdMutex<Vec<(String, Vec<u8>)>>>) {
        fake_grpc_on(0, token).await
    }

    /// [`fake_grpc`] on a port of the caller's choice (0 for any).
    pub async fn fake_grpc_on(
        port: u16,
        token: &'static str,
    ) -> (u16, Arc<StdMutex<Vec<(String, Vec<u8>)>>>) {
        let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let calls = Arc::new(StdMutex::new(Vec::new()));
        let record = calls.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let record = record.clone();
                tokio::spawn(async move {
                    let mut connection = h2::server::handshake(socket).await.unwrap();
                    while let Some(Ok((request, mut respond))) = connection.accept().await {
                        let (parts, mut body) = request.into_parts();
                        let mut data = Vec::new();
                        while let Some(Ok(chunk)) = body.data().await {
                            let _ = body.flow_control().release_capacity(chunk.len());
                            data.extend_from_slice(&chunk);
                        }
                        let method = parts.uri.path().rsplit('/').next().unwrap().to_owned();
                        let authorized = parts
                            .headers
                            .get("authorization")
                            .is_some_and(|value| value == format!("Bearer {token}").as_str());
                        let head = http::Response::builder()
                            .status(200)
                            .header("content-type", "application/grpc")
                            .body(())
                            .unwrap();
                        let mut send = respond.send_response(head, false).unwrap();
                        let mut trailers = http::HeaderMap::new();
                        if authorized {
                            record
                                .lock()
                                .unwrap()
                                .push((method.clone(), data[5..].to_vec()));
                            let mut reply = ProtoWriter::default();
                            if method == "getStatus" {
                                reply.string(1, "37.3.10");
                                reply.bool(3, true);
                            }
                            let mut framed = vec![0];
                            framed.extend_from_slice(&(reply.data.len() as u32).to_be_bytes());
                            framed.extend_from_slice(&reply.data);
                            send.send_data(Bytes::from(framed), false).unwrap();
                            trailers.insert("grpc-status", "0".parse().unwrap());
                        } else {
                            trailers.insert("grpc-status", "16".parse().unwrap());
                            trailers.insert("grpc-message", "bad token".parse().unwrap());
                        }
                        send.send_trailers(trailers).unwrap();
                    }
                });
            }
        });
        (port, calls)
    }

    #[test]
    fn encodes_a_touch_as_the_emulator_expects() {
        let request = touch_request(
            &[Touch {
                x: 540,
                y: 1170,
                identifier: 0,
                pressure: 1,
            }],
            0,
        );
        let outer = fields(&request).unwrap();
        assert_eq!(outer.len(), 1);
        let ProtoValue::Bytes(inner) = outer[0].1 else {
            panic!("a touch message");
        };
        let inner = fields(inner).unwrap();
        assert_eq!(
            inner,
            vec![
                (1, ProtoValue::Varint(540)),
                (2, ProtoValue::Varint(1170)),
                (3, ProtoValue::Varint(0)),
                (4, ProtoValue::Varint(1)),
                (5, ProtoValue::Varint(10)),
                (7, ProtoValue::Varint(1)),
            ]
        );
        let request = key_usage_request(0x28, KeyEventType::Down);
        let usage = fields(&request).unwrap();
        assert_eq!(usage[2], (3, ProtoValue::Varint(0x07_0028)));
    }

    #[test]
    fn refuses_a_broken_message() {
        assert!(fields(&[0x0A, 0x05, 1, 2]).is_none());
        assert!(fields(&[0xFF]).is_none());
    }

    #[tokio::test]
    async fn calls_with_the_token_and_reads_the_reply() {
        let (port, calls) = fake_grpc("token").await;
        let grpc = Grpc::new(port, Some("token".into()));
        let status = grpc.status().await.unwrap();
        assert!(status.booted);
        assert_eq!(status.version, "37.3.10");
        grpc.send_key_name("GoHome").await.unwrap();
        let calls = calls.lock().unwrap();
        assert_eq!(calls[1].0, "sendKey");
        assert_eq!(calls[1].1, key_name_request("GoHome", KeyEventType::Press));
    }

    #[tokio::test]
    async fn a_wrong_token_is_an_error() {
        let (port, calls) = fake_grpc("token").await;
        let grpc = Grpc::new(port, Some("guess".into()));
        let error = grpc.send_key_name("GoHome").await.unwrap_err();
        assert!(error.to_string().contains("bad token"), "{error}");
        assert!(calls.lock().unwrap().is_empty());
    }
}
