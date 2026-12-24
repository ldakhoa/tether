//! Commands inside a held Android emulator.
//!
//! An emulator is a virtual machine, so its shell acts in the guest and has none of the Mac
//! user's files. A simulator has no such boundary: a program started in one is a process of the
//! Mac, which is why a simulator takes typed steps only ([`crate::agent::guest`]).
//!
//! What a command changes in the guest cannot be listed, so it cannot be put back either. Only the
//! emulator of a disposable worker takes commands: it serves one hold and is deleted with it.
//!
//! One stream carries one command. After its [`super::Head::Run`] the Mac takes the input it
//! declared, asks the person there the first time in a hold, and answers [`Code::Ok`] once the
//! command runs. [`Frame`]s follow: what the command prints, byte for byte, and at the end how
//! it ended. The client keeps its side of the stream open; closing it ends the command, as the
//! end of the hold does. The Mac speaks to the emulator's adb daemon itself
//! ([`super::ports::emulator::shell`]): no program of the Mac runs, and the connection to the
//! daemon never leaves it.

use std::io;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::data::{self, DataReader, Size};
use super::server::{Channel, DEVICE_BUSY};
use super::{Answer, Code, MAX_CHUNK};

/// The most words of one command.
pub const MAX_WORDS: usize = 512;
/// The most bytes all its words take together.
pub const MAX_COMMAND_BYTES: usize = 32 * 1024;
/// The most a command reads as its input.
pub const MAX_INPUT_BYTES: u64 = 8 * 1024 * 1024;
/// How long a command may run unless its caller says otherwise, in seconds.
pub const DEFAULT_SECONDS: u32 = 60;
/// The longest a command may run, in seconds.
pub const MAX_SECONDS: u32 = 600;

/// What a client hears when it may use the channel, but not for commands.
pub const NO_COMMANDS: &str = "This hold does not allow commands. They run only in an Android emulator that is deleted when its hold ends, on a current Tether version. Get one with: tether-fleet device connect NAME --platform android --capabilities single_use --boot --allow-guest-commands. The hub's operator can allow them for the pool with \"commands\".";
/// What a command hears on an emulator that stays on its Mac after the hold.
pub const ONLY_DISPOSABLE: &str = "This emulator stays on its Mac after the hold, so it takes no commands: nothing could undo what they change. Use one that is deleted with its hold: tether-fleet device connect NAME --platform android --capabilities single_use --boot --allow-guest-commands. The typed steps, such as `settings` and `permissions`, work here and go back.";
/// What a command hears on a device that is no emulator.
pub const ONLY_EMULATORS: &str = "Commands run only in an Android emulator that is deleted when its hold ends. A simulator takes the typed steps, such as `apps`, `settings` and `logs`.";
/// What a request for a terminal hears.
pub const NO_TERMINAL: &str = "Interactive terminals are not offered. Name one command with its arguments, and give what it reads as its input.";

/// One command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub words: Vec<String>,
    pub input: Vec<u8>,
    pub limit: Duration,
}

/// Whether the Mac takes this command at all. The error is a code for the client.
pub fn check(words: &[String], input: u64, seconds: u32) -> Result<(), Code> {
    // Without a command a shell would wait for a person's typing.
    let Some(program) = words.first() else {
        return Err(Code::NoTerminal);
    };
    if program.is_empty()
        || words.len() > MAX_WORDS
        || words.iter().map(String::len).sum::<usize>() > MAX_COMMAND_BYTES
        || words.iter().any(|word| word.contains('\0'))
        || !(1..=MAX_SECONDS).contains(&seconds)
    {
        return Err(Code::InvalidRequest);
    }
    if input > MAX_INPUT_BYTES {
        return Err(Code::InputTooLarge);
    }
    Ok(())
}

/// What a running command tells the one who serves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// It runs now.
    Started,
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
}

/// The shell of one held emulator, for one hold.
#[async_trait::async_trait]
pub trait CommandDevice: Send + Sync + 'static {
    /// Run `command` under the hold and the Mac's approval rules, and give its exit status.
    /// `output` hears [`Output::Started`] first; a command that hears of `cancel`, or whose
    /// output nobody takes, is ended in the guest before this returns.
    async fn run(
        &self,
        command: Command,
        output: mpsc::Sender<Output>,
        cancel: CancellationToken,
    ) -> Result<u8, Code>;
}

const ALIVE: u8 = 0;
const STDOUT: u8 = 1;
const STDERR: u8 = 2;
const ENDED: u8 = 3;

/// What follows the answer to a command that runs: a kind, a big-endian `u32` length and that
/// many bytes, at most [`MAX_CHUNK`]. A stream that ends without [`Frame::Ended`] was cut off,
/// and how the command ended is unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// The command still runs and says nothing.
    Alive,
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Ended(Ending),
}

/// How a command ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ending {
    /// [`Code::Ok`] for a command that ended by itself, whatever its exit status.
    pub code: Code,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u8>,
}

impl From<Result<u8, Code>> for Ending {
    fn from(result: Result<u8, Code>) -> Self {
        let code = result.err().unwrap_or(Code::Ok);
        Self {
            code,
            message: sentence(code).into(),
            status: result.ok(),
        }
    }
}

/// The sentence for `code` as the answer to a command.
fn sentence(code: Code) -> &'static str {
    match code {
        Code::Unsupported => ONLY_EMULATORS,
        Code::Busy => DEVICE_BUSY,
        Code::DeviceFailed => {
            "The emulator's shell did not answer. Check that the emulator is on and try again."
        }
        code => code.sentence(),
    }
}

/// The answer to a command that does not run.
pub fn refused(code: Code) -> Answer {
    Answer {
        message: sentence(code).into(),
        ..code.into()
    }
}

impl Frame {
    pub async fn write(&self, stream: &mut (impl AsyncWrite + Unpin)) -> io::Result<()> {
        let ending;
        let (kind, bytes): (u8, &[u8]) = match self {
            Self::Alive => (ALIVE, &[]),
            Self::Stdout(bytes) => (STDOUT, bytes),
            Self::Stderr(bytes) => (STDERR, bytes),
            Self::Ended(how) => {
                ending = serde_json::to_vec(how)?;
                (ENDED, &ending)
            }
        };
        // An empty chunk still goes out, so that its kind arrives.
        let mut chunks = bytes.chunks(MAX_CHUNK);
        let mut next = Some(chunks.next().unwrap_or_default());
        while let Some(chunk) = next {
            stream.write_u8(kind).await?;
            stream.write_u32(chunk.len() as u32).await?;
            stream.write_all(chunk).await?;
            next = chunks.next();
        }
        stream.flush().await
    }

    pub async fn read(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Self> {
        let kind = stream.read_u8().await?;
        let length = stream.read_u32().await? as usize;
        if length > MAX_CHUNK {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = vec![0; length];
        stream.read_exact(&mut bytes).await?;
        Ok(match kind {
            ALIVE => Self::Alive,
            STDOUT => Self::Stdout(bytes),
            STDERR => Self::Stderr(bytes),
            ENDED => Self::Ended(serde_json::from_slice(&bytes)?),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        })
    }
}

/// Serve one command on `stream`, whose head was read. The command runs in a task of its own
/// that the hold waits for, and ends when the client goes away.
pub(super) async fn serve<S>(
    stream: S,
    channel: &Channel,
    words: Vec<String>,
    input: u64,
    seconds: u32,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let (mut read, mut write) = tokio::io::split(stream);
    if let Some(refusal) = run(&mut read, &mut write, channel, words, input, seconds).await {
        let _ = within(
            channel.stall,
            data::send_head(&mut write, &refused(refusal)),
        )
        .await;
    }
    let _ = tokio::time::timeout(channel.stall, write.shutdown()).await;
}

/// The code is the answer to a command that did not start.
async fn run(
    read: &mut (impl AsyncRead + Unpin + Send),
    write: &mut (impl AsyncWrite + Unpin + Send),
    channel: &Channel,
    words: Vec<String>,
    input: u64,
    seconds: u32,
) -> Option<Code> {
    if let Err(code) = check(&words, input, seconds) {
        return Some(code);
    }
    let Some(device) = channel.device.as_ref().and_then(|device| device.commands()) else {
        return Some(Code::Unsupported);
    };
    // Before the input, which one hold keeps in memory once at most.
    let Ok(one) = channel.on_device.clone().try_lock_owned() else {
        return Some(Code::Busy);
    };
    let input = if input > 0 {
        if !within(
            channel.stall,
            data::send_head(write, &Answer::code(Code::Ready)),
        )
        .await
        {
            return None;
        }
        let mut reader = DataReader::new(read, Size::Exactly(input), channel.stall);
        let mut bytes = Vec::with_capacity(input as usize);
        loop {
            match reader.next().await {
                Ok(Some(chunk)) => bytes.extend(chunk),
                Ok(None) => break bytes,
                Err(error) => return Some(error.code()),
            }
        }
    } else {
        Vec::new()
    };
    let command = Command {
        words,
        input,
        limit: Duration::from_secs(seconds.into()),
    };
    let cancel = channel.cancel.child_token();
    // Whatever ends this stream's task ends the command.
    let _ends = cancel.clone().drop_guard();
    let (output, mut printed) = mpsc::channel(4);
    let ending = cancel.clone();
    let running = channel.operations.spawn(async move {
        let result = device.run(command, output, ending).await;
        drop(one);
        result
    });
    let mut pulse = tokio::time::interval_at(
        tokio::time::Instant::now() + channel.working,
        channel.working,
    );
    let mut started = false;
    loop {
        let mut byte = [0];
        let sent = tokio::select! {
            biased;
            next = printed.recv() => match next {
                Some(Output::Started) => {
                    started = true;
                    within(channel.stall, data::send_head(write, &Answer::code(Code::Ok))).await
                }
                Some(Output::Stdout(bytes)) => {
                    within(channel.stall, Frame::Stdout(bytes).write(write)).await
                }
                Some(Output::Stderr(bytes)) => {
                    within(channel.stall, Frame::Stderr(bytes).write(write)).await
                }
                None => break,
            },
            // Nothing follows the input, so this is the client going away.
            _ = read.read(&mut byte) => return None,
            _ = pulse.tick() => if started {
                within(channel.stall, Frame::Alive.write(write)).await
            } else {
                let working = Answer::code(Code::Working);
                within(channel.stall, data::send_head(write, &working)).await
            },
        };
        if !sent {
            return None;
        }
    }
    match running.await.unwrap_or(Err(Code::Internal)) {
        Err(code) if !started => Some(code),
        result => {
            let last = Frame::Ended(result.into());
            let _ = within(channel.stall, last.write(write)).await;
            None
        }
    }
}

async fn within(stall: Duration, write: impl Future<Output = io::Result<()>>) -> bool {
    matches!(tokio::time::timeout(stall, write).await, Ok(Ok(())))
}
