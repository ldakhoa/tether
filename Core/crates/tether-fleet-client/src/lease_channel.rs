//! A client's side of a lease channel: the files a held device keeps on its Mac, its ports
//! ([`ports`]), and on an Android emulator commands ([`commands`]) and adb ([`adb`]).
//!
//! Ask for a channel on the attach circuit of a held device ([`request_grant`]), then open it
//! ([`LeaseChannel::open`]). Every operation is one stream of the channel. Nothing here retries:
//! when a put, delete, install or device copy ends without an answer, its outcome is unknown and
//! the caller decides what to do. Folders travel as tar streams; a folder that comes back is
//! unpacked into a private temporary folder next to its destination, with the same checks the
//! Mac applies, and renamed into place only once it is whole.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tether_hub_link::WsByteStream;
use tether_hub_link::agent::{self, MAX_REPLY, MAX_REQUEST, Reply, Request};
use tether_hub_link::dial::{DialError, Dialer};
use tether_hub_link::lease::data::{self, DataReader, DataWriter, Size};
use tether_hub_link::lease::{
    Answer, Code, Entry, EntryKind, Grant, Head, MAX_CHUNK, MAX_ENTRY_BYTES, OLD_HUB,
    OPERATION_LIMIT, STALL, TOOL, archive, mux,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};
use tokio_util::compat::TokioAsyncReadCompatExt;
use tokio_util::sync::CancellationToken;

pub mod adb;
pub mod commands;
mod egress;
pub mod hosts;
pub mod ports;

/// Why a channel operation did not happen, or may not have.
#[derive(Debug, thiserror::Error)]
pub enum ChannelError {
    #[error("{OLD_HUB}")]
    HubTooOld,
    /// The hub or Mac refused a channel, in its own words.
    #[error("{0}")]
    Refused(String),
    /// The Mac answered with a code.
    #[error("{message}")]
    Answered { code: Code, message: String },
    /// The channel or its stream ended before an answer to a change: the outcome is unknown.
    #[error("The channel ended before the Mac answered. Check the entry before trying again.")]
    Unknown,
    /// The channel or its stream ended before an answer to a read, which changes nothing.
    #[error("The channel ended before the Mac answered. Nothing was changed; ask again.")]
    Interrupted,
    /// The channel or its stream ended while a command ran or was about to.
    #[error(
        "The channel ended before the Mac said how the command did. It may have run, in part or whole. Check the device before running it again."
    )]
    CommandUnknown,
    /// The connection that holds the device is gone, and the hold with it.
    #[error("{}", crate::flow::replay::CONNECTION_LOST)]
    ConnectionLost,
    /// Another program on this machine listens on the local port a `forward` asked for.
    #[error("Port {0} is in use on this computer. Choose another, or 0 for a free one.")]
    LocalPortInUse(u16),
    /// A local file or folder could not be read or written.
    #[error("{0}")]
    Local(String),
}

impl ChannelError {
    fn answered(answer: Answer) -> Self {
        Self::Answered {
            code: answer.code,
            message: answer.message,
        }
    }

    /// The same error for a read, whose interruption changed nothing.
    fn read(self) -> Self {
        match self {
            Self::Unknown => Self::Interrupted,
            other => other,
        }
    }
}

/// How long opening a channel may take in all: the hub waits up to about 10 seconds for the Mac,
/// and a hub that takes the connection and then says nothing is not waited for longer.
pub const OPEN_LIMIT: Duration = Duration::from_secs(20);

/// Ask for a lease channel on the attach circuit `stream` of a held device. A hub that answers
/// gives a key for one channel; an older hub forwards the request, and the Mac says so.
pub async fn request_grant(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
) -> Result<Grant, ChannelError> {
    let request = Request {
        tool: TOOL.into(),
        arguments: Default::default(),
    };
    agent::send(stream, &request, MAX_REQUEST)
        .await
        .map_err(|_| ChannelError::ConnectionLost)?;
    match agent::receive(stream, MAX_REPLY)
        .await
        .map_err(|_| ChannelError::ConnectionLost)?
    {
        Reply::Done { text } => serde_json::from_str(&text).map_err(|_| ChannelError::HubTooOld),
        Reply::Failed { message } if message == OLD_HUB => Err(ChannelError::HubTooOld),
        Reply::Failed { message } => Err(ChannelError::Refused(message)),
        _ => Err(ChannelError::HubTooOld),
    }
}

/// An open lease channel.
pub struct LeaseChannel {
    line: Line,
    metro_allowed: bool,
    driver: tokio::task::JoinHandle<()>,
    adb: adb::Slot,
    operation_limit: Duration,
}

/// What asks the Mac over a channel. The channel's own tasks keep a copy, which leads nowhere
/// once the channel is dropped.
#[derive(Clone)]
struct Line {
    opener: mux::Opener,
    allow: Arc<[tether_hub_link::lease::Feature]>,
    ports: Arc<ports::Rules>,
    /// Cancelled when the channel ended, whoever ended it.
    closed: CancellationToken,
    stall: Duration,
}

impl Drop for LeaseChannel {
    fn drop(&mut self) {
        self.line.closed.cancel();
        self.line.ports.end_all();
        self.driver.abort();
    }
}

impl Line {
    async fn ask(&self, head: &Head) -> Result<(mux::Stream, Answer), ChannelError> {
        let mut stream = self
            .opener
            .open()
            .await
            .map_err(|_| ChannelError::Unknown)?;
        data::send_head(&mut stream, head)
            .await
            .map_err(|_| ChannelError::Unknown)?;
        let answer = data::receive_head(&mut stream, self.stall)
            .await
            .map_err(|_| ChannelError::Unknown)?;
        Ok((stream, answer))
    }

    async fn simple(&self, head: Head) -> Result<Answer, ChannelError> {
        let (_, answer) = self.ask(&head).await?;
        if answer.code == Code::Ok {
            Ok(answer)
        } else {
            Err(ChannelError::answered(answer))
        }
    }
}

impl LeaseChannel {
    /// Open the channel `grant` names, with the token that held the device.
    pub async fn open(dialer: &Dialer, token: &str, grant: &Grant) -> Result<Self, ChannelError> {
        let socket =
            dialer
                .open_lease_channel(token, &grant.key)
                .await
                .map_err(|error| match error {
                    DialError::Rejected(sentence)
                    | DialError::Failed(sentence)
                    | DialError::Refused(sentence, _) => ChannelError::Refused(sentence),
                    _ => ChannelError::Refused("The hub did not open the channel.".into()),
                })?;
        Ok(Self::from_grant(WsByteStream::new(socket), grant))
    }

    fn from_grant<T>(socket: T, grant: &Grant) -> Self
    where
        T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let mut channel = Self::on(socket, grant.allow.clone());
        channel.metro_allowed = grant.metro;
        channel
    }

    /// As [`Self::open`], ended by `cancel` (`None`) or after `limit`. Either leaves the hold as
    /// it is: the hub replaces the unused key at the next request.
    pub async fn open_within(
        dialer: &Dialer,
        token: &str,
        grant: &Grant,
        cancel: &CancellationToken,
        limit: Duration,
    ) -> Result<Option<Self>, ChannelError> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Ok(None),
            opened = tokio::time::timeout(limit, Self::open(dialer, token, grant)) => match opened {
                Ok(opened) => opened.map(Some),
                Err(_) => Err(ChannelError::Refused(
                    "The hub did not open the channel in time. Try again.".into(),
                )),
            },
        }
    }

    /// A channel on a byte stream already open to the Mac's side.
    pub fn on<T>(socket: T, allow: Vec<tether_hub_link::lease::Feature>) -> Self
    where
        T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let ports = Arc::<ports::Rules>::default();
        let arriving = ports.clone();
        let (opener, drive) = mux::client(socket.compat(), move |stream| arriving.arrived(stream));
        let closed = CancellationToken::new();
        let over = closed.clone().drop_guard();
        Self {
            metro_allowed: false,
            line: Line {
                opener,
                allow: allow.into(),
                ports,
                closed,
                stall: STALL,
            },
            driver: tokio::spawn(async move {
                let _over = over;
                drive.await;
            }),
            adb: adb::Slot::default(),
            operation_limit: OPERATION_LIMIT,
        }
    }

    /// The same channel with other limits, for tests.
    #[doc(hidden)]
    pub fn with_limits(mut self, stall: Duration, operation_limit: Duration) -> Self {
        self.line.stall = stall;
        self.operation_limit = operation_limit;
        self
    }

    /// Whether the channel has ended: closed by the hub, the Mac or the network.
    pub fn is_closed(&self) -> bool {
        self.driver.is_finished()
    }

    /// What the hub allowed this channel.
    pub fn allow(&self) -> &[tether_hub_link::lease::Feature] {
        &self.line.allow
    }

    async fn ask(&self, head: &Head) -> Result<(mux::Stream, Answer), ChannelError> {
        self.line.ask(head).await
    }

    async fn simple(&self, head: Head) -> Result<Answer, ChannelError> {
        self.line.simple(head).await
    }

    /// An operation on the device: the Mac answers `working` while it runs (a person's approval,
    /// a long copy or install), each within the stall limit, and the final answer within
    /// [`OPERATION_LIMIT`].
    async fn on_device(&self, head: Head) -> Result<Answer, ChannelError> {
        let operation = async {
            let (mut stream, mut answer) = self.ask(&head).await?;
            while answer.code == Code::Working {
                answer = data::receive_head(&mut stream, self.line.stall)
                    .await
                    .map_err(|_| ChannelError::Unknown)?;
            }
            Ok(answer)
        };
        let answer = tokio::time::timeout(self.operation_limit, operation)
            .await
            .map_err(|_| ChannelError::Unknown)??;
        if answer.code == Code::Ok {
            Ok(answer)
        } else {
            Err(ChannelError::answered(answer))
        }
    }

    /// Every entry, and what they take together.
    pub async fn list(&self) -> Result<(Vec<Entry>, u64), ChannelError> {
        let answer = self
            .simple(Head::List {})
            .await
            .map_err(ChannelError::read)?;
        Ok((answer.entries.unwrap_or_default(), answer.used.unwrap_or(0)))
    }

    pub async fn delete(&self, name: &str) -> Result<(), ChannelError> {
        self.simple(Head::Delete { name: name.into() })
            .await
            .map(drop)
    }

    /// Copy entry `name` into app `app`'s data folder at `path`, with the Mac's approval.
    pub async fn push_app(&self, name: &str, app: &str, path: &str) -> Result<(), ChannelError> {
        self.on_device(Head::PushApp {
            name: name.into(),
            app: app.into(),
            path: path.into(),
        })
        .await
        .map(drop)
    }

    /// Copy the file at `path` in app `app`'s data folder to entry `name`.
    pub async fn pull_app(
        &self,
        app: &str,
        path: &str,
        name: &str,
        replace: bool,
    ) -> Result<u64, ChannelError> {
        let answer = self
            .on_device(Head::PullApp {
                app: app.into(),
                path: path.into(),
                name: name.into(),
                replace,
            })
            .await?;
        Ok(answer.size.unwrap_or(0))
    }

    pub async fn add_media(&self, name: &str) -> Result<(), ChannelError> {
        self.on_device(Head::AddMedia { name: name.into() })
            .await
            .map(drop)
    }

    /// Install the `.app` folder or `.apk` entry `name`, with the Mac's approval.
    pub async fn install(&self, name: &str) -> Result<(), ChannelError> {
        self.on_device(Head::Install { name: name.into() })
            .await
            .map(drop)
    }

    /// Store the local file or folder at `local` as entry `name`.
    pub async fn put(
        &self,
        local: &Path,
        name: &str,
        replace: bool,
    ) -> Result<Entry, ChannelError> {
        let metadata = tokio::fs::symlink_metadata(local)
            .await
            .map_err(|_| ChannelError::Local("Cannot read the local file or folder.".into()))?;
        let (kind, mut source, size) = if metadata.is_file() {
            let file = open_no_follow(local)
                .await
                .map_err(|_| ChannelError::Local("Cannot read the local file.".into()))?;
            (EntryKind::File, file, metadata.len())
        } else if metadata.is_dir() {
            // Pack into a private temporary file first: a put declares its size.
            let folder = local.to_owned();
            let packed = tokio::task::spawn_blocking(move || -> io::Result<std::fs::File> {
                let mut file = tempfile::tempfile()?;
                archive::pack(&folder, &mut file)?;
                Ok(file)
            })
            .await
            .map_err(|_| ChannelError::Local("Cannot pack the local folder.".into()))?
            .map_err(|_| ChannelError::Local("Cannot pack the local folder.".into()))?;
            let mut file = tokio::fs::File::from_std(packed);
            let size = file
                .seek(io::SeekFrom::End(0))
                .await
                .map_err(|_| ChannelError::Local("Cannot pack the local folder.".into()))?;
            file.seek(io::SeekFrom::Start(0))
                .await
                .map_err(|_| ChannelError::Local("Cannot pack the local folder.".into()))?;
            (EntryKind::Folder, file, size)
        } else {
            return Err(ChannelError::Local(
                "Only a file or a folder can be sent, not a link or device.".into(),
            ));
        };
        if size > MAX_ENTRY_BYTES {
            return Err(ChannelError::answered(Code::TooLarge.into()));
        }
        let head = Head::Put {
            name: name.into(),
            kind,
            size,
            replace,
        };
        let (mut stream, answer) = self.ask(&head).await?;
        if answer.code != Code::Ready {
            return Err(ChannelError::answered(answer));
        }
        let mut writer = DataWriter::new(&mut stream);
        let mut buffer = vec![0; MAX_CHUNK];
        let mut left = size;
        while left > 0 {
            let want = buffer.len().min(left as usize);
            let read = source
                .read(&mut buffer[..want])
                .await
                .map_err(|_| ChannelError::Local("Cannot read the local file.".into()))?;
            if read == 0 {
                // The file shrank while it was sent; the Mac drops what it received.
                return Err(ChannelError::Local(
                    "The local file changed while it was sent.".into(),
                ));
            }
            if within(self.line.stall, writer.write(&buffer[..read]))
                .await
                .is_err()
            {
                return Err(refusal_after_write(&mut stream).await);
            }
            left -= read as u64;
        }
        if within(self.line.stall, writer.finish()).await.is_err() {
            return Err(refusal_after_write(&mut stream).await);
        }
        let answer = data::receive_head::<Answer>(&mut stream, self.line.stall)
            .await
            .map_err(|_| ChannelError::Unknown)?;
        if answer.code != Code::Ok {
            return Err(ChannelError::answered(answer));
        }
        Ok(Entry {
            name: name.into(),
            kind,
            size: answer.size.unwrap_or(size),
        })
    }

    /// Fetch entry `name` to `destination`: a file's bytes from `offset`, at most `length` of
    /// them, or a whole folder. Refuses to replace what is there unless `replace`.
    pub async fn get(
        &self,
        name: &str,
        destination: &Path,
        offset: u64,
        length: Option<u64>,
        replace: bool,
    ) -> Result<Entry, ChannelError> {
        let parent = destination
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_owned();
        let exists = tokio::fs::symlink_metadata(destination).await.is_ok();
        if exists && !replace {
            return Err(ChannelError::Local(
                "Something is at the destination already. Ask to replace it.".into(),
            ));
        }
        let head = Head::Get {
            name: name.into(),
            offset,
            length,
        };
        let (mut stream, answer) = self.ask(&head).await.map_err(ChannelError::read)?;
        if answer.code != Code::Ok {
            return Err(ChannelError::answered(answer));
        }
        let kind = answer.kind.unwrap_or(EntryKind::File);
        let size = answer
            .size
            .map_or(Size::AtMost(MAX_ENTRY_BYTES), Size::Exactly);
        let mut reader = DataReader::new(&mut stream, size, self.line.stall);
        let local = |_| ChannelError::Local("Cannot write the destination.".into());
        match kind {
            EntryKind::File => {
                let temporary = tempfile::Builder::new()
                    .prefix(".tether-")
                    .tempfile_in(&parent)
                    .map_err(local)?;
                let mut file = tokio::fs::File::from_std(temporary.reopen().map_err(local)?);
                let mut received = 0;
                while let Some(chunk) =
                    reader.next().await.map_err(|_| ChannelError::Interrupted)?
                {
                    file.write_all(&chunk).await.map_err(local)?;
                    received += chunk.len() as u64;
                }
                file.sync_all().await.map_err(local)?;
                let result = if replace {
                    temporary.persist(destination).map(drop)
                } else {
                    temporary.persist_noclobber(destination).map(drop)
                };
                result.map_err(|error| local(error.error))?;
                Ok(Entry {
                    name: name.into(),
                    kind,
                    size: received,
                })
            }
            EntryKind::Folder => {
                // Shared with the unpacker: a cancelled `get` drops this future while the
                // unpacker still writes, and the folder must go after its last file, not before.
                let temporary = Arc::new(
                    tempfile::Builder::new()
                        .prefix(".tether-")
                        .tempdir_in(&parent)
                        .map_err(local)?,
                );
                let unpacked = temporary.path().join("folder");
                let (chunks, source) = tokio::sync::mpsc::channel::<Vec<u8>>(8);
                let target = unpacked.clone();
                let writing = temporary.clone();
                let unpack = tokio::task::spawn_blocking(move || {
                    let result = archive::unpack(Feed::new(source), &target, MAX_ENTRY_BYTES);
                    drop(writing);
                    result
                });
                let mut chunks = Some(chunks);
                let received = loop {
                    match reader.next().await {
                        Ok(Some(chunk)) => {
                            if let Some(sender) = &chunks
                                && sender.send(chunk).await.is_err()
                            {
                                chunks = None;
                            }
                        }
                        Ok(None) => break Ok(()),
                        Err(_) => break Err(ChannelError::Interrupted),
                    }
                };
                drop(chunks);
                let unpacked_result = unpack.await.map_err(|_| ChannelError::Interrupted)?;
                received?;
                // The unpacker has ended and given up its share.
                let temporary = Arc::into_inner(temporary).ok_or(ChannelError::Interrupted)?;
                let unpacked_size = unpacked_result
                    .map_err(|_| {
                        ChannelError::Local(
                            "The folder that came back was not safe to unpack.".into(),
                        )
                    })?
                    .bytes;
                // The old folder waits beside the new one until the new one is in place, and goes
                // back when it cannot be: the temporary folder deletes what it still holds.
                let aside = temporary.path().join("replaced");
                if exists {
                    std::fs::rename(destination, &aside).map_err(local)?;
                }
                if let Err(error) = rename_into_place(&unpacked, destination) {
                    if exists && let Err(put_back) = put_back(&aside, destination) {
                        // Deleting the temporary folder now would delete the person's folder
                        // with it: keep it and say where it is. The path stays on this machine.
                        let kept = temporary.keep();
                        return Err(ChannelError::Local(format!(
                            "The folder could not be put in place ({error}), and the folder it \
                             was to replace could not be put back ({put_back}). It is in {}.",
                            kept.join("replaced").display()
                        )));
                    }
                    return Err(local(error));
                }
                Ok(Entry {
                    name: name.into(),
                    kind,
                    size: unpacked_size,
                })
            }
        }
    }
}

/// The last step of a folder `get`; a seam for tests.
fn rename_into_place(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if tests::FAIL_RENAME.with(std::cell::Cell::get) {
        return Err(io::ErrorKind::Other.into());
    }
    std::fs::rename(from, to)
}

/// Put a replaced folder back where it was after the new one could not take its place; a seam
/// for tests.
fn put_back(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if tests::FAIL_PUT_BACK.with(std::cell::Cell::get) {
        return Err(io::ErrorKind::Other.into());
    }
    std::fs::rename(from, to)
}

/// Why a put stopped while its data was sent: the Mac may have refused it halfway (a full disk,
/// a stall) and said so before closing. Without such an answer the outcome is unknown.
async fn refusal_after_write(stream: &mut mux::Stream) -> ChannelError {
    match data::receive_head::<Answer>(stream, Duration::from_secs(2)).await {
        Ok(answer) if answer.code != Code::Ok => ChannelError::answered(answer),
        _ => ChannelError::Unknown,
    }
}

async fn within(
    stall: Duration,
    write: impl Future<Output = io::Result<()>>,
) -> Result<(), ChannelError> {
    match tokio::time::timeout(stall, write).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(ChannelError::Unknown),
    }
}

async fn open_no_follow(path: &Path) -> io::Result<tokio::fs::File> {
    tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
        .open(path)
        .await
}

/// Feeds a blocking unpacker from a channel of chunks.
struct Feed {
    source: tokio::sync::mpsc::Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    at: usize,
}

impl Feed {
    fn new(source: tokio::sync::mpsc::Receiver<Vec<u8>>) -> Self {
        Self {
            source,
            chunk: Vec::new(),
            at: 0,
        }
    }
}

impl io::Read for Feed {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.at == self.chunk.len() {
            match self.source.blocking_recv() {
                Some(chunk) => {
                    self.chunk = chunk;
                    self.at = 0;
                }
                None => return Ok(0),
            }
        }
        let count = buffer.len().min(self.chunk.len() - self.at);
        buffer[..count].copy_from_slice(&self.chunk[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

/// Resolve `path` against `root` and require it to stay inside: the folder a person gave the
/// MCP server with `--allow-files`. The path's parent must exist; links are resolved first, so
/// a link cannot lead outside.
pub fn inside(root: &Path, path: &str) -> Result<PathBuf, ChannelError> {
    let outside =
        || ChannelError::Local("Use a path inside the folder given with --allow-files.".into());
    let root = root.canonicalize().map_err(|_| outside())?;
    let candidate = Path::new(path);
    let joined = if candidate.is_absolute() {
        candidate.to_owned()
    } else {
        root.join(candidate)
    };
    let name = joined.file_name().ok_or_else(outside)?.to_owned();
    let parent = joined
        .parent()
        .ok_or_else(outside)?
        .canonicalize()
        .map_err(|_| outside())?;
    let resolved = match std::fs::symlink_metadata(parent.join(&name)) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            parent.join(&name).canonicalize().map_err(|_| outside())?
        }
        _ => parent.join(&name),
    };
    if resolved.starts_with(&root) && resolved != root {
        Ok(resolved)
    } else {
        Err(outside())
    }
}

#[cfg(test)]
mod tests;
