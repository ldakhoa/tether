//! The operator's own program that decides on new claims (`admission-command`).
//!
//! The hub gives it one line of JSON on standard input and reads one JSON object from its standard
//! output: `{}` lets the request go on, `{"priority": n}` moves it in the queue, `{"deny": "…"}`
//! refuses it with a sentence. Anything else is a [`Reason`], which the operator reads in the event
//! log and the caller never learns.
//!
//! The program runs as the hub's user, so nobody else may be able to change it: the file, the
//! folder it is in and every folder above are checked at start, when the settings change and
//! before each run. It gets no environment of the hub but `PATH` and `HOME`, no file or socket the
//! hub has open, and a process group of its own, which is ended as a whole: nothing the program
//! starts and leaves in that group outlives the run.
//!
//! [`Runs`] bounds how many run at once, in total and for one account. Nothing here takes a lock of the fleet.

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::Semaphore;
use tokio::time::{Instant, sleep_until, timeout};
use tokio_util::sync::CancellationToken;

/// The largest answer the hub reads.
pub const MAX_ANSWER: usize = 64 * 1024;
/// The largest input `admission test` accepts. What the hub itself sends is far smaller.
pub const MAX_INPUT: usize = 64 * 1024;
/// The priorities an answer may give.
pub const PRIORITIES: std::ops::RangeInclusive<i64> = -1000..=1000;
/// The longest sentence of a refusal, in characters.
const MAX_DENIAL: usize = 500;
/// How much of the end of standard error is kept.
const MAX_SAID: usize = 2048;
/// The most fixed arguments, and the longest one.
const MAX_ARGUMENTS: usize = 32;
const MAX_ARGUMENT: usize = 4096;
/// How long a program that was told to end may take, and how long the hub reads on after the
/// program itself has ended.
const GRACE: Duration = Duration::from_millis(500);
/// Programs that run at once.
const RUNNING: usize = 8;
/// Requests that wait for a turn.
const WAITING: usize = 64;
/// Requests of one account that run or wait, and how many of those run at once: however slow the
/// program is, one account leaves turns for the others.
const ACCOUNT_PLACES: usize = 8;
const ACCOUNT_RUNNING: usize = 4;
/// How long one waits for its turn.
const TURN: Duration = Duration::from_secs(30);

// MARK: The setting

/// The program and its fixed arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    path: PathBuf,
    arguments: Vec<String>,
}

impl Program {
    /// Reads the setting: an absolute path, or a JSON list of the path and its arguments. The
    /// text is never given to a shell and never split at spaces.
    pub fn parse(text: &str, label: &str) -> Result<Self, String> {
        let wrong = || {
            format!(
                "{label} expects the absolute path of a program, or a JSON list of that path and its arguments, such as [\"/etc/tether/admission\", \"--strict\"]."
            )
        };
        let mut words = if text.trim_start().starts_with('[') {
            serde_json::from_str::<Vec<String>>(text).map_err(|_| wrong())?
        } else {
            vec![text.to_owned()]
        };
        if words.is_empty()
            || words.len() > MAX_ARGUMENTS + 1
            || words
                .iter()
                .any(|word| word.len() > MAX_ARGUMENT || word.contains('\0'))
        {
            return Err(wrong());
        }
        let path = PathBuf::from(words.remove(0));
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(wrong());
        }
        Ok(Self {
            path,
            arguments: words,
        })
    }

    /// The file to run, with every link followed, when only root and the hub's own user can
    /// change it. An argument that names a file, such as the script of an interpreter, is held to
    /// the same rule.
    pub fn trusted(&self) -> Result<PathBuf, Untrusted> {
        let program = trusted_file(&self.path)?;
        let mode = program.metadata().map_err(|_| Untrusted::Missing)?.mode();
        if mode & 0o111 == 0 {
            return Err(Untrusted::NotAProgram);
        }
        for argument in &self.arguments {
            let path = Path::new(argument);
            if path.is_absolute() && path.is_file() {
                trusted_file(path)?;
            }
        }
        Ok(program)
    }
}

/// Why a program may not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Untrusted {
    Missing,
    NotAProgram,
    Owner,
    Writable,
    Folder,
}

impl Untrusted {
    /// The sentence for the operator. It names no path: it is also written to the hub's log.
    pub fn sentence(self, label: &str) -> String {
        let why = match self {
            Self::Missing => "the program, or a file it is given, cannot be read",
            Self::NotAProgram => "it is not a program: it must be a regular file that can be run",
            Self::Owner => "the program, or a file it is given, belongs to another user",
            Self::Writable => {
                "the program, or a file it is given, can be changed by other users; run chmod go-w on it"
            }
            Self::Folder => {
                "the folder of the program or of a file it is given, or one above it, belongs to another user or can be changed by other users"
            }
        };
        format!(
            "{label}: {why}. Only root and the user that runs the hub may be able to change it."
        )
    }
}

/// Follows `path` to its file and checks the file and the folders above it, on both ends of a link.
fn trusted_file(path: &Path) -> Result<PathBuf, Untrusted> {
    let found = path.canonicalize().map_err(|_| Untrusted::Missing)?;
    let meta = found.symlink_metadata().map_err(|_| Untrusted::Missing)?;
    if !meta.is_file() {
        return Err(Untrusted::NotAProgram);
    }
    if !own(&meta) {
        return Err(Untrusted::Owner);
    }
    if meta.mode() & 0o022 != 0 {
        return Err(Untrusted::Writable);
    }
    trusted_folders(&found)?;
    // The folder the link is in: who can change it can point the setting somewhere else.
    if let Some(parent) = path.parent() {
        let parent = parent.canonicalize().map_err(|_| Untrusted::Missing)?;
        trusted_folders(&parent.join("program"))?;
    }
    Ok(found)
}

fn trusted_folders(file: &Path) -> Result<(), Untrusted> {
    for (depth, folder) in file.ancestors().skip(1).enumerate() {
        let meta = folder.symlink_metadata().map_err(|_| Untrusted::Missing)?;
        // Nobody can move another user's entry in a folder with the sticky bit, such as /tmp. The
        // program's own folder gets no such allowance.
        let sticky = depth > 0 && meta.mode() & 0o1000 != 0;
        if !own(&meta) || (meta.mode() & 0o022 != 0 && !sticky) {
            return Err(Untrusted::Folder);
        }
    }
    Ok(())
}

fn own(meta: &std::fs::Metadata) -> bool {
    // SAFETY: geteuid has no arguments and cannot fail.
    owned(meta.uid(), unsafe { libc::geteuid() })
}

fn owned(owner: u32, hub: u32) -> bool {
    owner == 0 || owner == hub
}

// MARK: The answer

/// What the program decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Go on with this priority; 0 when the program gave none.
    Admit {
        priority: i32,
    },
    Deny(String),
}

/// Why a run gave no decision. The words are the typed reasons of the `admission.failed` event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    NotTrusted,
    NotStarted,
    ExitStatus,
    Signal,
    TimedOut,
    OutputTooLarge,
    InvalidAnswer,
}

impl Reason {
    pub fn word(self) -> &'static str {
        match self {
            Self::NotTrusted => "not-trusted",
            Self::NotStarted => "not-started",
            Self::ExitStatus => "exit-status",
            Self::Signal => "signal",
            Self::TimedOut => "timed-out",
            Self::OutputTooLarge => "output-too-large",
            Self::InvalidAnswer => "invalid-answer",
        }
    }

    /// What the operator reads in `admission test`.
    pub fn sentence(self) -> &'static str {
        match self {
            Self::NotTrusted => {
                "The program is missing, or someone other than root and this user can change it."
            }
            Self::NotStarted => "The program could not be started.",
            Self::ExitStatus => "The program ended with a status other than 0.",
            Self::Signal => "The program was ended by a signal.",
            Self::TimedOut => "The program did not end within admission-timeout.",
            Self::OutputTooLarge => "The program wrote more than 64 KiB.",
            Self::InvalidAnswer => {
                "The program did not write one JSON object with a priority from -1000 to 1000 or a deny sentence of 1 to 500 characters."
            }
        }
    }
}

/// Reads an answer. Fields the hub does not know are ignored; a known one of the wrong type or out
/// of range is not.
pub fn decision(output: &[u8]) -> Result<Decision, Reason> {
    let Ok(Value::Object(answer)) = serde_json::from_slice::<Value>(output) else {
        return Err(Reason::InvalidAnswer);
    };
    let priority = match answer.get("priority") {
        None => 0,
        Some(value) => value
            .as_i64()
            .filter(|n| PRIORITIES.contains(n))
            .and_then(|n| i32::try_from(n).ok())
            .ok_or(Reason::InvalidAnswer)?,
    };
    match answer.get("deny") {
        None => Ok(Decision::Admit { priority }),
        Some(Value::String(text)) => {
            let text: String = text.chars().filter(|c| !c.is_control()).collect();
            let text = text.trim();
            if text.is_empty() || text.chars().count() > MAX_DENIAL {
                return Err(Reason::InvalidAnswer);
            }
            Ok(Decision::Deny(text.to_owned()))
        }
        Some(_) => Err(Reason::InvalidAnswer),
    }
}

// MARK: One run

/// What a run left: its decision, and the end of what it wrote to standard error.
#[derive(Debug)]
pub struct Outcome {
    pub decision: Result<Decision, Reason>,
    pub said: String,
}

/// The process group of a running program. Dropping it ends the whole group at once: the caller
/// went away or the hub stops.
struct Group(Option<i32>);

impl Group {
    fn signal(&self, signal: i32) {
        if let Some(group) = self.0 {
            // SAFETY: killpg has no memory preconditions. The group was made for this program; its
            // number is not given to another one while a member lives.
            unsafe {
                libc::killpg(group, signal);
            }
        }
    }

    /// Ends what is left of the group after its leader ended.
    fn end(&mut self) {
        self.signal(libc::SIGKILL);
        self.0 = None;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.end();
    }
}

fn command(program: &Program, file: &Path) -> Command {
    let mut command = Command::new(file);
    command
        .arg0(&program.path)
        .args(&program.arguments)
        .env_clear()
        .env("TETHER_ADMISSION", "1")
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    for name in ["PATH", "HOME"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let highest = highest_descriptor();
    // SAFETY: the closure runs between fork and exec and only makes system calls that are safe
    // there; it allocates nothing and takes no lock.
    unsafe {
        command.pre_exec(move || {
            close_on_exec(highest);
            Ok(())
        });
    }
    command
}

/// The highest number a descriptor of this process may have, bounded so that a machine with no
/// limit does not make each run slow.
fn highest_descriptor() -> i32 {
    // SAFETY: getdtablesize has no arguments and cannot fail.
    unsafe { libc::getdtablesize() }.clamp(256, 65_536)
}

/// Marks every descriptor but the three standard ones to close when the program starts. The hub
/// opens its own that way already; this also covers what a library or the hub's parent left open.
fn close_on_exec(highest: i32) {
    #[cfg(target_os = "linux")]
    {
        const CLOSE_RANGE_CLOEXEC: libc::c_uint = 4;
        // SAFETY: the call takes numbers only. An older kernel answers with an error.
        let done = unsafe {
            libc::syscall(
                libc::SYS_close_range,
                3 as libc::c_uint,
                libc::c_uint::MAX,
                CLOSE_RANGE_CLOEXEC,
            )
        };
        if done == 0 {
            return;
        }
    }
    for descriptor in 3..highest {
        // SAFETY: fcntl with F_SETFD takes numbers only; a number that is not open is an error
        // without effect.
        unsafe {
            libc::fcntl(descriptor, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
}

/// Keeps the last [`MAX_SAID`] bytes.
fn keep(tail: &mut Vec<u8>, more: &[u8]) {
    tail.extend_from_slice(more);
    if tail.len() > MAX_SAID {
        tail.drain(..tail.len() - MAX_SAID);
    }
}

/// The tail as lines without control characters, so that it cannot steer the terminal it is
/// printed in.
fn readable(tail: &[u8]) -> String {
    String::from_utf8_lossy(tail)
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// Runs the program once with `input` as its one line of standard input. Dropping the future ends
/// the program and everything in its group.
pub async fn run(program: &Program, input: &[u8], limit: Duration) -> Outcome {
    let failed = |reason| Outcome {
        decision: Err(reason),
        said: String::new(),
    };
    let checked = {
        let program = program.clone();
        tokio::task::spawn_blocking(move || program.trusted()).await
    };
    let Ok(Ok(file)) = checked else {
        return failed(Reason::NotTrusted);
    };
    let Ok(mut child) = command(program, &file).spawn() else {
        return failed(Reason::NotStarted);
    };
    let mut group = Group(child.id().and_then(|id| i32::try_from(id).ok()));
    let mut said = Vec::new();
    let result = exchange(&mut child, &mut group, input, limit, &mut said).await;
    if result.is_err() && group.0.is_some() {
        group.end();
        let _ = timeout(GRACE, child.wait()).await;
    }
    Outcome {
        decision: result.and_then(|output| decision(&output)),
        said: readable(&said),
    }
}

/// Feeds the program, reads its answer and waits for its end.
async fn exchange(
    child: &mut Child,
    group: &mut Group,
    input: &[u8],
    limit: Duration,
    said: &mut Vec<u8>,
) -> Result<Vec<u8>, Reason> {
    let (Some(mut stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(Reason::NotStarted);
    };
    let mut stdin = child.stdin.take();
    let mut unsent = input;
    let mut output = Vec::new();
    let mut read = [0; 4096];
    let mut noise = [0; 1024];
    let (mut answering, mut talking) = (true, true);
    let mut ended: Option<ExitStatus> = None;
    let mut deadline = Instant::now() + limit;
    loop {
        if ended.is_some() && !answering && !talking {
            break;
        }
        tokio::select! {
            sent = async { stdin.as_mut().unwrap().write(unsent).await }, if stdin.is_some() => {
                match sent {
                    Ok(count) if count > 0 && count < unsent.len() => unsent = &unsent[count..],
                    // All of it was sent, or the program does not read its input, which is its
                    // choice.
                    _ => stdin = None,
                }
            }
            count = stdout.read(&mut read), if answering => match count {
                Ok(count) if count > 0 => {
                    if output.len() + count > MAX_ANSWER {
                        return Err(Reason::OutputTooLarge);
                    }
                    output.extend_from_slice(&read[..count]);
                }
                _ => answering = false,
            },
            count = stderr.read(&mut noise), if talking => match count {
                Ok(count) if count > 0 => keep(said, &noise[..count]),
                _ => talking = false,
            },
            status = child.wait(), if ended.is_none() => {
                // What the program started does not outlive it, and one that left the group and
                // kept the pipe open does not hold the answer back for longer than the grace.
                group.end();
                stdin = None;
                ended = Some(status.map_err(|_| Reason::NotStarted)?);
                deadline = Instant::now() + GRACE;
            }
            _ = sleep_until(deadline) => {
                if ended.is_some() {
                    break;
                }
                group.signal(libc::SIGTERM);
                let _ = timeout(GRACE, child.wait()).await;
                return Err(Reason::TimedOut);
            }
        }
    }
    match ended {
        Some(status) if status.success() => Ok(output),
        Some(status) if status.code().is_some() => Err(Reason::ExitStatus),
        _ => Err(Reason::Signal),
    }
}

// MARK: Turns

/// Why a request got no decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// The program failed.
    Failed(Reason),
    /// Too many requests wait for the program, of this account or of all.
    Busy,
    /// The hub is stopping.
    Stopping,
}

/// What the program last wrote to standard error, for `tether hub logs`. In memory only.
#[derive(Clone, Debug)]
pub struct Said {
    pub at: i64,
    /// Why that run failed, or nothing when it gave a decision.
    pub reason: Option<&'static str>,
    pub text: String,
}

/// What one account may use of the turns.
#[derive(Debug)]
struct Account {
    places: Semaphore,
    turns: Semaphore,
}

/// The accounts that have a request here, each with how many.
type Accounts = HashMap<String, (usize, Arc<Account>)>;

/// One request of an account. The account is forgotten when its last request ends.
struct Share<'a> {
    runs: &'a Runs,
    name: &'a str,
    account: Arc<Account>,
}

impl Drop for Share<'_> {
    fn drop(&mut self) {
        let mut accounts = self.runs.accounts();
        if let Some((requests, _)) = accounts.get_mut(self.name) {
            *requests -= 1;
            if *requests == 0 {
                accounts.remove(self.name);
            }
        }
    }
}

/// The turns of the program: at most [`RUNNING`] at once, and [`WAITING`] more in line. One
/// account has at most [`ACCOUNT_PLACES`] of them, and [`ACCOUNT_RUNNING`] that run.
#[derive(Debug)]
pub struct Runs {
    places: Semaphore,
    turns: Semaphore,
    accounts: Mutex<Accounts>,
    said: Mutex<Option<Said>>,
}

impl Default for Runs {
    fn default() -> Self {
        Self {
            places: Semaphore::new(RUNNING + WAITING),
            turns: Semaphore::new(RUNNING),
            accounts: Mutex::default(),
            said: Mutex::new(None),
        }
    }
}

impl Runs {
    fn accounts(&self) -> MutexGuard<'_, Accounts> {
        self.accounts.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn share<'a>(&'a self, name: &'a str) -> Share<'a> {
        let mut accounts = self.accounts();
        let (requests, account) = accounts.entry(name.to_owned()).or_insert_with(|| {
            let account = Account {
                places: Semaphore::new(ACCOUNT_PLACES),
                turns: Semaphore::new(ACCOUNT_RUNNING),
            };
            (0, Arc::new(account))
        });
        *requests += 1;
        let account = account.clone();
        Share {
            runs: self,
            name,
            account,
        }
    }

    /// Waits for a turn of `account` and runs the program. Dropping the future gives the turn back
    /// and ends the program.
    pub async fn decide(
        &self,
        account: &str,
        program: &Program,
        input: &[u8],
        limit: Duration,
        stop: &CancellationToken,
    ) -> Result<Decision, Stopped> {
        let share = self.share(account);
        let Ok(_own_place) = share.account.places.try_acquire() else {
            return Err(Stopped::Busy);
        };
        let Ok(_place) = self.places.try_acquire() else {
            return Err(Stopped::Busy);
        };
        let work = async {
            // The account's own turn first: a request that waits for that is not in the line of
            // the others.
            let turns = async {
                let own = share.account.turns.acquire().await;
                (own, self.turns.acquire().await)
            };
            let Ok((Ok(_own_turn), Ok(_turn))) = timeout(TURN, turns).await else {
                return Err(Stopped::Busy);
            };
            let outcome = run(program, input, limit).await;
            if !outcome.said.is_empty() || outcome.decision.is_err() {
                *self.said.lock().unwrap_or_else(|e| e.into_inner()) = Some(Said {
                    at: crate::fleet::now(),
                    reason: outcome.decision.as_ref().err().map(|reason| reason.word()),
                    text: outcome.said,
                });
            }
            outcome.decision.map_err(Stopped::Failed)
        };
        tokio::select! {
            biased;
            _ = stop.cancelled() => Err(Stopped::Stopping),
            decided = work => decided,
        }
    }

    /// What the program last wrote to standard error, or that it failed without a word.
    pub fn said(&self) -> Option<Said> {
        self.said.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[cfg(test)]
mod tests;
