//! The data inside a lease stream.
//!
//! A stream starts with one length-prefixed JSON head each way (the same framing as the agent
//! circuit, [`crate::agent::send`] and [`crate::agent::receive`], at most [`super::MAX_HEAD`]).
//! Data then travels as chunks, each a big-endian `u32` length and at most [`super::MAX_CHUNK`]
//! bytes, ended by a zero length and the 32-byte SHA-256 of all the bytes sent. A reader takes
//! nothing for complete until the digest matched, and gives up when no byte arrived for
//! [`super::STALL`].

use std::io;
use std::time::Duration;

use ring::digest::{Context, SHA256};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{Code, MAX_CHUNK, MAX_HEAD};

/// Why a transfer stopped.
#[derive(Debug, thiserror::Error)]
pub enum DataError {
    #[error("no data arrived in time")]
    Stalled,
    #[error("the data did not match its checksum")]
    Checksum,
    #[error("more data arrived than declared")]
    TooLong,
    #[error("less data arrived than declared")]
    TooShort,
    #[error("the stream broke the framing")]
    Framing,
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl DataError {
    /// The answer code for this failure.
    pub fn code(&self) -> Code {
        match self {
            Self::Stalled => Code::Stalled,
            Self::Checksum => Code::ChecksumMismatch,
            Self::TooLong | Self::TooShort | Self::Framing => Code::InvalidRequest,
            Self::Io(_) => Code::Ended,
        }
    }
}

/// Send a head.
pub async fn send_head(
    stream: &mut (impl AsyncWrite + Unpin),
    value: &impl Serialize,
) -> io::Result<()> {
    crate::agent::send(stream, value, MAX_HEAD).await
}

/// Read a head, waiting at most `wait`.
pub async fn receive_head<T: DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin),
    wait: Duration,
) -> Result<T, DataError> {
    match tokio::time::timeout(wait, crate::agent::receive(stream, MAX_HEAD)).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) if error.kind() == io::ErrorKind::InvalidData => Err(DataError::Framing),
        Ok(Err(error)) => Err(error.into()),
        Err(_) => Err(DataError::Stalled),
    }
}

/// Writes data in chunks and ends it with its digest.
pub struct DataWriter<'a, W> {
    stream: &'a mut W,
    digest: Context,
    sent: u64,
}

impl<'a, W: AsyncWrite + Unpin> DataWriter<'a, W> {
    pub fn new(stream: &'a mut W) -> Self {
        Self {
            stream,
            digest: Context::new(&SHA256),
            sent: 0,
        }
    }

    /// Send `bytes`, in as many chunks as they need.
    pub async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        for chunk in bytes.chunks(MAX_CHUNK) {
            self.stream.write_u32(chunk.len() as u32).await?;
            self.stream.write_all(chunk).await?;
            self.digest.update(chunk);
            self.sent += chunk.len() as u64;
        }
        Ok(())
    }

    /// The bytes sent so far.
    pub fn sent(&self) -> u64 {
        self.sent
    }

    /// End the data with its digest.
    pub async fn finish(self) -> io::Result<()> {
        self.stream.write_u32(0).await?;
        self.stream.write_all(self.digest.finish().as_ref()).await?;
        self.stream.flush().await
    }
}

/// Reads chunked data and checks its digest at the end.
pub struct DataReader<'a, R> {
    stream: &'a mut R,
    digest: Option<Context>,
    received: u64,
    /// The exact size the sender declared, or the most it may send.
    size: Size,
    stall: Duration,
}

/// What a reader expects.
#[derive(Debug, Clone, Copy)]
pub enum Size {
    Exactly(u64),
    AtMost(u64),
}

impl<'a, R: AsyncRead + Unpin> DataReader<'a, R> {
    pub fn new(stream: &'a mut R, size: Size, stall: Duration) -> Self {
        Self {
            stream,
            digest: Some(Context::new(&SHA256)),
            received: 0,
            size,
            stall,
        }
    }

    /// The bytes received so far.
    pub fn received(&self) -> u64 {
        self.received
    }

    /// The next chunk, or `None` once the data ended and its digest matched.
    pub async fn next(&mut self) -> Result<Option<Vec<u8>>, DataError> {
        let Some(digest) = self.digest.as_mut() else {
            return Ok(None);
        };
        let length = within(self.stall, self.stream.read_u32()).await? as usize;
        if length == 0 {
            let mut sent = [0u8; 32];
            within(self.stall, self.stream.read_exact(&mut sent)).await?;
            if let Size::Exactly(size) = self.size
                && self.received != size
            {
                return Err(DataError::TooShort);
            }
            let digest = self.digest.take().expect("digest present until the end");
            return if digest.finish().as_ref() == sent {
                Ok(None)
            } else {
                Err(DataError::Checksum)
            };
        }
        if length > MAX_CHUNK {
            return Err(DataError::Framing);
        }
        let limit = match self.size {
            Size::Exactly(size) | Size::AtMost(size) => size,
        };
        if self.received + length as u64 > limit {
            return Err(DataError::TooLong);
        }
        let mut chunk = vec![0; length];
        within(self.stall, self.stream.read_exact(&mut chunk)).await?;
        digest.update(&chunk);
        self.received += length as u64;
        Ok(Some(chunk))
    }
}

async fn within<T>(
    stall: Duration,
    read: impl Future<Output = io::Result<T>>,
) -> Result<T, DataError> {
    match tokio::time::timeout(stall, read).await {
        Ok(result) => Ok(result?),
        Err(_) => Err(DataError::Stalled),
    }
}
