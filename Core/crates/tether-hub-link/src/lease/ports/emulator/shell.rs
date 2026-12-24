//! The commands of one hold in its emulator's shell, through the emulator's adb daemon.
//!
//! Each command has a connection of its own. Its words are quoted for the guest's shell, so an
//! argument stays one argument, and no shell of the Mac ever reads them. The daemon frames what
//! the command prints (its shell protocol, in Android 7 and later), which keeps the two outputs
//! apart and brings the exit status.
//!
//! When its connection closes, the daemon hangs up on the command's first process only. Every
//! process of a command therefore carries a mark in its environment, and ending the command
//! kills whatever has it. A process that hides from this lasts until the emulator is deleted,
//! which follows every hold that could run a command.

use tokio::time::Instant;

use super::super::super::commands::{Command, Output};
use super::super::super::scope::random_name;
use super::*;

/// The variable that marks the processes of a command.
const MARK: &str = "TETHER_RUN";
/// How long ending a command may take. The end of a hold waits for it, and has to fit
/// [`super::super::super::CLEANUP_LIMIT`].
const KILL_LIMIT: Duration = Duration::from_secs(2);
/// The same when only the command's own time is up.
const TIME_UP_LIMIT: Duration = Duration::from_secs(10);
/// The most of a command's output that is passed on in one piece.
const PIECE: usize = 32 * 1024;

// The packets of the daemon's shell protocol: a kind, a little-endian `u32` length, the bytes.
const STDIN: u8 = 0;
const STDOUT: u8 = 1;
const STDERR: u8 = 2;
const EXIT: u8 = 3;
const CLOSE_STDIN: u8 = 4;

/// The way to the shell of one held emulator.
pub struct Shell {
    dial: Arc<dyn AdbDial>,
}

/// A command that runs in the guest. It has to be waited for with [`Running::finish`], which is
/// also what ends it.
pub struct Running {
    dial: Arc<dyn AdbDial>,
    _link: Link,
    stream: DuplexStream,
    mark: String,
    input: Vec<u8>,
    deadline: Instant,
}

/// `word` as one word of the guest's shell.
fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// The daemon's service that runs `words` with their processes marked.
fn service(mark: &str, words: &[String]) -> String {
    let words: Vec<String> = words.iter().map(|word| quoted(word)).collect();
    format!("shell,v2,raw:export {MARK}={mark}; {}", words.join(" "))
}

/// The service that kills every process with `mark` and prints [`GONE`] twice once none is left:
/// for the shell's own processes, and for those a command started as root on an emulator that
/// lets it.
fn ending(mark: &str) -> String {
    // The variables in `environ` end with a zero. Some versions of grep need `-z` to look behind
    // the first one, and others do not know it.
    let kill = format!(
        "m={MARK}={mark}; e=/environ; n=0; while [ $n -lt 20 ]; do n=$((n+1)); \
         l=$(grep -lzF $m /proc/[0-9]*$e 2>/dev/null; grep -lF $m /proc/[0-9]*$e 2>/dev/null); \
         [ -z \"$l\" ] && echo {GONE} && break; \
         for f in $l; do f=${{f#/proc/}}; kill -9 ${{f%$e}} 2>/dev/null; done; done; true"
    );
    // A guest that gives nobody root has no such process.
    format!(
        "exec:{kill}; su 0 sh -c {} 2>/dev/null || echo {GONE}",
        quoted(&kill)
    )
}

const GONE: &str = "gone";

fn is_gone(reply: &[u8]) -> bool {
    let reply = String::from_utf8_lossy(reply);
    reply.lines().filter(|line| line.trim() == GONE).count() == 2
}

impl Shell {
    pub fn new(login: Arc<dyn AdbLogin>) -> Self {
        Self {
            dial: Arc::new(Loopback(login)),
        }
    }

    /// Start `command`, whose time runs from here, unless `cancel` comes first.
    pub async fn start(
        &self,
        command: Command,
        cancel: &CancellationToken,
    ) -> Result<Running, Code> {
        let mark = random_name();
        let service = service(&mark, &command.words);
        let deadline = Instant::now() + command.limit;
        let link = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(Code::Ended),
            socket = tokio::time::timeout(REPLY_LIMIT, self.dial.dial()) => {
                let socket = socket.ok().flatten().ok_or(Code::DeviceFailed)?;
                Link::start(socket)
            }
        };
        // The daemon takes the whole command in one packet, with a zero at its end.
        if service.len() >= link.shared.max_payload {
            return Err(Code::InvalidRequest);
        }
        let opened = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(Code::Ended),
            opened = tokio::time::timeout(REPLY_LIMIT, link.open(&service)) => {
                opened.ok().flatten().ok_or(Code::DeviceFailed)
            }
        };
        match opened {
            Ok(stream) => Ok(Running {
                dial: self.dial.clone(),
                _link: link,
                stream,
                mark,
                input: command.input,
                deadline,
            }),
            // The daemon may have started it all the same.
            Err(code) => {
                end(&*self.dial, &mark, KILL_LIMIT).await;
                Err(code)
            }
        }
    }
}

/// Whether every process with `mark` is gone from the guest. Asked on a new connection: the
/// command's own may be the one that failed.
async fn end(dial: &dyn AdbDial, mark: &str, limit: Duration) -> bool {
    let asked = tokio::time::timeout(limit, async {
        let link = Link::start(dial.dial().await?);
        link.ask(&ending(mark), limit).await
    });
    matches!(asked.await, Ok(Some(reply)) if is_gone(&reply))
}

impl Running {
    /// Pass on what the command prints until it ends, and give its exit status. `cancel`, an
    /// `output` nobody reads and the time limit end it in the guest first.
    pub async fn finish(
        self,
        output: &mpsc::Sender<Output>,
        cancel: &CancellationToken,
    ) -> Result<u8, Code> {
        let (mut read, mut write) = tokio::io::split(self.stream);
        let feed = async {
            // A command that ends without reading all of it is no failure.
            let _ = feed(&mut write, &self.input).await;
            std::future::pending::<()>().await;
        };
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(Code::Ended),
            result = pass_on(&mut read, output) => result,
            () = feed => Err(Code::Internal),
            () = tokio::time::sleep_until(self.deadline) => Err(Code::CommandTimedOut),
        };
        let Err(code) = result else {
            return result;
        };
        let limit = if code == Code::Ended {
            KILL_LIMIT
        } else {
            TIME_UP_LIMIT
        };
        let ended = end(&*self.dial, &self.mark, limit).await;
        Err(match code {
            // An emulator that restarts answers nothing, and has no process left.
            Code::CommandTimedOut if !ended => Code::CommandUnsure,
            code => code,
        })
    }
}

async fn feed(write: &mut (impl AsyncWrite + Unpin), input: &[u8]) -> io::Result<()> {
    for piece in input.chunks(PIECE) {
        write.write_u8(STDIN).await?;
        write.write_u32_le(piece.len() as u32).await?;
        write.write_all(piece).await?;
    }
    write.write_u8(CLOSE_STDIN).await?;
    write.write_u32_le(0).await?;
    write.flush().await
}

async fn pass_on(
    read: &mut (impl AsyncRead + Unpin),
    output: &mpsc::Sender<Output>,
) -> Result<u8, Code> {
    let lost = |_| Code::CommandLost;
    loop {
        let kind = read.read_u8().await.map_err(lost)?;
        let mut left = read.read_u32_le().await.map_err(lost)? as usize;
        if kind == EXIT && left == 1 {
            return read.read_u8().await.map_err(lost);
        }
        while left > 0 {
            let mut piece = vec![0; left.min(PIECE)];
            read.read_exact(&mut piece).await.map_err(lost)?;
            left -= piece.len();
            let piece = match kind {
                STDOUT => Output::Stdout(piece),
                STDERR => Output::Stderr(piece),
                _ => continue,
            };
            output.send(piece).await.map_err(|_| Code::Ended)?;
        }
    }
}

#[cfg(test)]
mod tests;
