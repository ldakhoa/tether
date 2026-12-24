//! A command in a held Android emulator, from the client's side.
//!
//! [`LeaseChannel::command`] starts one and gives a [`Running`]; the caller takes what it prints,
//! piece by piece, until it ends. Dropping the [`Running`] ends the command in the emulator, as
//! the end of the hold does. Nothing here starts a command twice: when the channel ends without
//! saying how the command did, its outcome is unknown.

use std::collections::VecDeque;
use std::time::Duration;

use tether_hub_link::lease::commands::{self, Frame, NO_COMMANDS};
use tether_hub_link::lease::data::{self, DataWriter};
use tether_hub_link::lease::{Answer, Code, Feature, Head, MAX_CHUNK, MAX_HEAD, mux};

use super::{ChannelError, LeaseChannel, refusal_after_write, within};

/// What a running command did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    /// It ended by itself with this exit status. Nothing follows.
    Exited(u8),
}

/// A command that runs in the emulator, until it ends or this is dropped.
pub struct Running {
    /// The Mac watches this side of the stream: closed means end the command.
    stream: mux::Stream,
    stall: Duration,
}

impl LeaseChannel {
    /// Run `words`, a program and its arguments, for at most `seconds`, with `input` to read.
    /// Returns once the command runs, which can wait for a person's approval on the Mac.
    pub async fn command(
        &self,
        words: Vec<String>,
        input: &[u8],
        seconds: u32,
    ) -> Result<Running, ChannelError> {
        commands::check(&words, input.len() as u64, seconds)
            .map_err(|code| ChannelError::answered(code.into()))?;
        if !self.allow().contains(&Feature::Commands) {
            return Err(ChannelError::Answered {
                code: Code::NotAllowed,
                message: NO_COMMANDS.into(),
            });
        }
        let head = Head::Run {
            words,
            input: input.len() as u64,
            seconds,
        };
        // Escaped as JSON, words of an allowed length can still pass the limit of a request.
        if serde_json::to_vec(&head).map_or(true, |head| head.len() > MAX_HEAD) {
            return Err(ChannelError::answered(Code::InvalidRequest.into()));
        }
        tokio::time::timeout(self.operation_limit, self.start(head, input))
            .await
            .map_err(|_| ChannelError::CommandUnknown)?
            .map_err(|error| match error {
                ChannelError::Unknown => ChannelError::CommandUnknown,
                error => error,
            })
    }

    async fn start(&self, head: Head, input: &[u8]) -> Result<Running, ChannelError> {
        let (mut stream, mut answer) = self.ask(&head).await?;
        if answer.code == Code::Ready {
            let mut writer = DataWriter::new(&mut stream);
            for chunk in input.chunks(MAX_CHUNK) {
                if within(self.line.stall, writer.write(chunk)).await.is_err() {
                    return Err(refusal_after_write(&mut stream).await);
                }
            }
            if within(self.line.stall, writer.finish()).await.is_err() {
                return Err(refusal_after_write(&mut stream).await);
            }
            answer = self.next_answer(&mut stream).await?;
        }
        while answer.code == Code::Working {
            answer = self.next_answer(&mut stream).await?;
        }
        if answer.code != Code::Ok {
            return Err(ChannelError::answered(answer));
        }
        Ok(Running {
            stream,
            stall: self.line.stall,
        })
    }

    async fn next_answer(&self, stream: &mut mux::Stream) -> Result<Answer, ChannelError> {
        data::receive_head(stream, self.line.stall)
            .await
            .map_err(|_| ChannelError::Unknown)
    }
}

impl Running {
    /// The next thing the command did. An error means that it did not end by itself: the Mac
    /// says why, or the channel ended and nobody knows. Not to be called again after either, or
    /// after [`Event::Exited`]. A call dropped halfway loses its place, so drop the command too.
    pub async fn next(&mut self) -> Result<Event, ChannelError> {
        loop {
            // The Mac says at least every ten seconds that a silent command still runs.
            let frame = tokio::time::timeout(self.stall, Frame::read(&mut self.stream)).await;
            match frame {
                Ok(Ok(Frame::Alive)) => {}
                Ok(Ok(Frame::Stdout(bytes))) => return Ok(Event::Stdout(bytes)),
                Ok(Ok(Frame::Stderr(bytes))) => return Ok(Event::Stderr(bytes)),
                Ok(Ok(Frame::Ended(ending))) => {
                    return match (ending.code, ending.status) {
                        (Code::Ok, Some(status)) => Ok(Event::Exited(status)),
                        (Code::Ok, None) => Err(ChannelError::CommandUnknown),
                        (code, _) => Err(ChannelError::Answered {
                            code,
                            message: ending.message,
                        }),
                    };
                }
                Ok(Err(_)) | Err(_) => return Err(ChannelError::CommandUnknown),
            }
        }
    }
}

/// The first and the last of what a stream printed, for a reader that takes a limited amount: a
/// command says what it does at the start and what went wrong at the end.
#[derive(Debug, Default)]
pub struct Kept {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    printed: u64,
}

impl Kept {
    /// The bytes kept of each end.
    pub const HALF: usize = 32 * 1024;

    pub fn add(&mut self, bytes: &[u8]) {
        self.printed += bytes.len() as u64;
        let room = (Self::HALF - self.head.len()).min(bytes.len());
        self.head.extend_from_slice(&bytes[..room]);
        let rest = &bytes[room..];
        self.tail
            .extend(&rest[rest.len().saturating_sub(Self::HALF)..]);
        let over = self.tail.len().saturating_sub(Self::HALF);
        self.tail.drain(..over);
    }

    pub fn is_cut(&self) -> bool {
        self.printed > (self.head.len() + self.tail.len()) as u64
    }

    pub fn printed(&self) -> u64 {
        self.printed
    }

    /// Both ends in order. Where bytes are missing between them, the two are apart.
    pub fn ends(mut self) -> (Vec<u8>, Vec<u8>) {
        let tail = Vec::from(std::mem::take(&mut self.tail));
        (self.head, tail)
    }
}
