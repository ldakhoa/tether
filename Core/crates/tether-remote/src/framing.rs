//! Byte framing on a reliable stream (TCP).
//!
//! Every frame is `kind: u8`, `length: u32` (big-endian), then `length` bytes. Each kind has its
//! own size limit, checked before anything is buffered, so an unauthenticated peer cannot make
//! the other side allocate much.
//!
//! Inside the encrypted session an application message can be larger than one Noise message
//! (65535 bytes), so it is split into chunks: each chunk's plaintext starts with a flag byte whose
//! low bit marks the last chunk.

use crate::error::ProtocolError;

pub const HEADER_LEN: usize = 5;
/// Noise's limit on one message, ciphertext included.
pub const NOISE_MAX_MESSAGE: usize = 65535;
pub const NOISE_TAG_LEN: usize = 16;
/// Plaintext bytes of one chunk after its flag byte.
pub const MAX_CHUNK: usize = NOISE_MAX_MESSAGE - NOISE_TAG_LEN - 1;
/// The largest application message (a lossless screenshot of a large iPad fits easily).
pub const MAX_MESSAGE: usize = 64 * 1024 * 1024;

const FINAL_CHUNK: u8 = 0x01;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameKind {
    ClientHello = 1,
    ServerHello = 2,
    Handshake = 3,
    Transport = 4,
    Reject = 5,
}

impl FrameKind {
    fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            1 => Self::ClientHello,
            2 => Self::ServerHello,
            3 => Self::Handshake,
            4 => Self::Transport,
            5 => Self::Reject,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::ClientHello => "client hello",
            Self::ServerHello => "server hello",
            Self::Handshake => "handshake",
            Self::Transport => "transport",
            Self::Reject => "reject",
        }
    }

    fn max_len(self) -> usize {
        match self {
            Self::ClientHello | Self::ServerHello => 4096,
            Self::Handshake | Self::Transport => NOISE_MAX_MESSAGE,
            Self::Reject => 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: FrameKind,
    pub body: Vec<u8>,
}

pub fn encode_frame(kind: FrameKind, body: &[u8], out: &mut Vec<u8>) {
    debug_assert!(body.len() <= kind.max_len());
    out.reserve(HEADER_LEN + body.len());
    out.push(kind as u8);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
}

/// Collects stream bytes and hands out whole frames.
#[derive(Debug, Default)]
pub struct FrameDecoder {
    buffer: Vec<u8>,
    start: usize,
}

impl FrameDecoder {
    pub fn push(&mut self, bytes: &[u8]) {
        // Drop what was consumed before growing, so the buffer stays about one frame long.
        if self.start > 0 && (self.start == self.buffer.len() || self.start > 64 * 1024) {
            self.buffer.drain(..self.start);
            self.start = 0;
        }
        self.buffer.extend_from_slice(bytes);
    }

    /// The next complete frame, `None` when more bytes are needed.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, ProtocolError> {
        let available = &self.buffer[self.start..];
        if available.len() < HEADER_LEN {
            return Ok(None);
        }
        let kind = FrameKind::from_byte(available[0]).ok_or(ProtocolError::NotTether)?;
        let length =
            u32::from_be_bytes([available[1], available[2], available[3], available[4]]) as usize;
        if length > kind.max_len() {
            return Err(ProtocolError::FrameTooLarge {
                kind: kind.name(),
                length,
            });
        }
        if available.len() < HEADER_LEN + length {
            return Ok(None);
        }
        let body = available[HEADER_LEN..HEADER_LEN + length].to_vec();
        self.start += HEADER_LEN + length;
        Ok(Some(Frame { kind, body }))
    }

    /// Bytes received but not yet returned as frames.
    pub fn pending(&self) -> usize {
        self.buffer.len() - self.start
    }
}

/// Splits a message into chunk plaintexts, each at most [`MAX_CHUNK`] + 1 bytes.
pub fn chunk_message(message: &[u8]) -> impl Iterator<Item = Vec<u8>> + '_ {
    let count = message.len().div_ceil(MAX_CHUNK).max(1);
    (0..count).map(move |index| {
        let start = index * MAX_CHUNK;
        let end = (start + MAX_CHUNK).min(message.len());
        let mut chunk = Vec::with_capacity(1 + end - start);
        chunk.push(if index + 1 == count { FINAL_CHUNK } else { 0 });
        chunk.extend_from_slice(&message[start..end]);
        chunk
    })
}

/// Joins chunk plaintexts back into messages.
#[derive(Debug, Default)]
pub struct Reassembler {
    partial: Vec<u8>,
}

impl Reassembler {
    /// Adds one chunk; returns the message when this chunk completes it.
    pub fn push(&mut self, chunk: &[u8]) -> Result<Option<Vec<u8>>, ProtocolError> {
        let (&flags, data) = chunk
            .split_first()
            .ok_or(ProtocolError::Malformed("chunk"))?;
        if flags & !FINAL_CHUNK != 0 {
            return Err(ProtocolError::Malformed("chunk flags"));
        }
        if self.partial.len() + data.len() > MAX_MESSAGE {
            return Err(ProtocolError::MessageTooLarge(
                self.partial.len() + data.len(),
            ));
        }
        self.partial.extend_from_slice(data);
        if flags & FINAL_CHUNK != 0 {
            Ok(Some(std::mem::take(&mut self.partial)))
        } else {
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_frames_split_at_any_byte() {
        let mut wire = Vec::new();
        encode_frame(FrameKind::Handshake, b"hello", &mut wire);
        encode_frame(FrameKind::Transport, &[7u8; 300], &mut wire);
        encode_frame(FrameKind::Reject, b"", &mut wire);

        for split in 0..wire.len() {
            let mut decoder = FrameDecoder::default();
            let mut frames = Vec::new();
            for part in [&wire[..split], &wire[split..]] {
                decoder.push(part);
                while let Some(frame) = decoder.next_frame().unwrap() {
                    frames.push(frame);
                }
            }
            assert_eq!(frames.len(), 3, "split at {split}");
            assert_eq!(
                frames[0],
                Frame {
                    kind: FrameKind::Handshake,
                    body: b"hello".to_vec()
                }
            );
            assert_eq!(frames[1].body.len(), 300);
            assert_eq!(frames[2].kind, FrameKind::Reject);
            assert_eq!(decoder.pending(), 0);
        }
    }

    #[test]
    fn rejects_oversized_frames_before_buffering_them() {
        let mut decoder = FrameDecoder::default();
        decoder.push(&[FrameKind::ClientHello as u8, 0, 0, 0x10, 0x01]);
        assert!(matches!(
            decoder.next_frame(),
            Err(ProtocolError::FrameTooLarge { .. })
        ));
    }

    #[test]
    fn rejects_unknown_frame_kinds() {
        let mut decoder = FrameDecoder::default();
        decoder.push(b"GET / HTTP/1.1\r\n");
        assert_eq!(decoder.next_frame(), Err(ProtocolError::NotTether));
    }

    #[test]
    fn chunks_round_trip() {
        for size in [
            0,
            1,
            MAX_CHUNK - 1,
            MAX_CHUNK,
            MAX_CHUNK + 1,
            3 * MAX_CHUNK + 17,
        ] {
            let message: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            let chunks: Vec<_> = chunk_message(&message).collect();
            assert!(chunks.iter().all(|c| c.len() <= MAX_CHUNK + 1));
            let mut reassembler = Reassembler::default();
            let mut result = None;
            for (index, chunk) in chunks.iter().enumerate() {
                let out = reassembler.push(chunk).unwrap();
                assert_eq!(out.is_some(), index + 1 == chunks.len());
                result = out.or(result);
            }
            assert_eq!(result.unwrap(), message, "size {size}");
        }
    }

    #[test]
    fn caps_reassembled_size() {
        let mut reassembler = Reassembler::default();
        let mut chunk = vec![0u8; MAX_CHUNK + 1];
        let mut outcome = Ok(None);
        for _ in 0..(MAX_MESSAGE / MAX_CHUNK + 2) {
            outcome = reassembler.push(&chunk);
            if outcome.is_err() {
                break;
            }
        }
        assert!(matches!(outcome, Err(ProtocolError::MessageTooLarge(_))));
        chunk[0] = 0x80;
        assert!(Reassembler::default().push(&chunk).is_err());
    }
}
