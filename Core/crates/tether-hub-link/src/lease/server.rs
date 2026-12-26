//! The Mac's side of a lease channel: answers each stream the client opens.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::activity::{Activity, Counted};
use super::adb::{AdbDevice, Services};
use super::commands::{self, CommandDevice};
use super::data::{self, DataReader, DataWriter, Size};
use super::markers::HoldMarkers;
use super::port_list::PortList;
use super::ports::{PortDevice, Ports};
use super::screen::ScreenDevice;
use super::store::Store;
use super::{
    Answer, Code, DeviceOperation, EntryKind, Feature, Head, MAX_APK_BYTES, MAX_CHUNK,
    MAX_ENTRY_BYTES, NO_ADB, NO_EGRESS, NO_FILES, NO_PORTS, archive, mux,
};

/// A stream for files or an operation on the device, whose bytes keep the hold from going idle.
type Stream = Counted<mux::Stream>;

/// What a held device does for a lease.
#[async_trait::async_trait]
pub trait LeaseDevice: Send + Sync + 'static {
    /// Run one operation for the lease's files, under the hold and the Mac's approval rules, and
    /// say how it ended. Each operation runs at most once; a cancelled one is never repeated.
    async fn run(&self, operation: DeviceOperation, cancel: CancellationToken) -> Outcome;

    /// The way to this device's ports, made anew for each hold. None for a device whose ports
    /// Tether does not reach, such as a physical one.
    fn ports(&self) -> Option<Arc<dyn PortDevice>> {
        None
    }

    /// The way to this device's adb daemon, made anew for each hold. Only for an Android device
    /// that is deleted after its hold: nothing undoes what a shell leaves behind.
    fn adb(&self) -> Option<Arc<dyn AdbDevice>> {
        None
    }

    /// The way to this device's shell. None for a device that is no emulator.
    fn commands(&self) -> Option<Arc<dyn CommandDevice>> {
        None
    }

    /// The live picture and touches of this device, made anew for each hold. None for a device or
    /// a machine without them.
    fn screen(&self) -> Option<Arc<dyn ScreenDevice>> {
        None
    }
}

/// How an operation on the device ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub code: Code,
    pub end: End,
}

/// Whether anything of an operation may still go on once the device answered. The Mac's tools
/// hand installs and imports to a service of the system, which may finish one whose tool was
/// stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// It is over, or never reached the device.
    Known,
    /// It was cut off on the way.
    Stopped,
    /// It met its own time limit.
    TimedOut,
}

impl From<Code> for Outcome {
    fn from(code: Code) -> Self {
        Self {
            code,
            end: End::Known,
        }
    }
}

/// Everything a channel's streams share.
pub struct Channel {
    pub store: Arc<Store>,
    /// None for a device that cannot do anything for a lease (a physical one).
    pub device: Option<Arc<dyn LeaseDevice>>,
    pub allow: Vec<Feature>,
    /// The ports the Mac's pool allows port rules to use; None for any.
    pub pool_ports: Option<PortList>,
    pub cancel: CancellationToken,
    pub stall: Duration,
    /// Every operation on the device, which outlives its stream: when the hold ends it gets the
    /// cancel, and the hold waits for it before the files go and the device is released.
    pub operations: TaskTracker,
    /// How often a running operation answers [`Code::Working`]:
    /// [`WORKING_INTERVAL`](super::WORKING_INTERVAL).
    pub working: Duration,
    /// Counts every install sent to the device, whatever its outcome: once when it starts and
    /// again when it ends, so a receipt taken between the two is also seen as uncertain.
    pub installs: Arc<std::sync::atomic::AtomicU64>,
    /// Held by the hold's one operation on the device; a second one answers busy.
    pub on_device: Arc<tokio::sync::Mutex<()>>,
    /// Says on the disk that an operation runs, for a Tether that starts after a crash.
    pub markers: Arc<HoldMarkers>,
    /// The hold's port rules. None on a device without ports.
    pub ports: Option<Arc<Ports>>,
    /// The hold's adb services. None on a device without them.
    pub adb: Option<Arc<Services>>,
    /// Told of everything but the traffic of the port rules' connections.
    pub activity: Activity,
    /// Bounds the streams for files at [`super::MAX_STREAMS`].
    pub transfers: Arc<tokio::sync::Semaphore>,
}

/// What a file request hears while the channel has as many as it takes.
const TRANSFERS_BUSY: &str = "This hold moves as many files as it can. Try again when one ends.";

/// What a second operation on the device hears while one runs.
pub const DEVICE_BUSY: &str = "Another operation runs on the device. Try again when it ends.";

/// The answer for `code` from [`run`], which answers [`Code::Busy`] only for the device.
fn device_answer(code: Code) -> Answer {
    match code {
        Code::Busy => Answer {
            message: DEVICE_BUSY.into(),
            ..Code::Busy.into()
        },
        code => code.into(),
    }
}

/// Serve the channel on `socket` until it closes or `channel.cancel` fires. Every stream's task
/// lives in `tasks`, for the caller to wait on and end.
pub async fn serve<T>(socket: T, channel: Arc<Channel>, tasks: &mut JoinSet<()>)
where
    T: AsyncRead + AsyncWrite + Unpin + Send,
{
    use tokio_util::compat::TokioAsyncReadCompatExt;
    let cancel = channel.cancel.clone();
    let (accepted, mut streams) = mpsc::unbounded_channel();
    // The multiplexer bounds how many streams there are.
    let (opener, drive) = mux::server(socket.compat(), |stream| {
        let _ = accepted.send(stream);
    });
    tokio::pin!(drive);
    loop {
        let stream = tokio::select! {
            () = cancel.cancelled() => return,
            () = &mut drive => return,
            Some(stream) = streams.recv() => stream,
        };
        // A channel may see any number of streams, so ended ones go as new ones come.
        while tasks.try_join_next().is_some() {}
        let (channel, opener) = (channel.clone(), opener.clone());
        tasks.spawn(async move {
            let cancel = channel.cancel.clone();
            tokio::select! {
                () = cancel.cancelled() => {}
                () = handle(stream, &channel, &opener) => {}
            }
        });
    }
}

async fn handle(mut stream: mux::Stream, channel: &Channel, opener: &mux::Opener) {
    let head: Head = match data::receive_head(&mut stream, channel.stall).await {
        Ok(head) => head,
        Err(data::DataError::Io(_)) => return,
        Err(error) => {
            let code = match error {
                data::DataError::Framing => Code::InvalidRequest,
                error => error.code(),
            };
            let _ = data::send_head(&mut stream, &Answer::code(code)).await;
            return;
        }
    };
    // Each request needs its own feature: a channel for ports moves no files.
    let feature = head.feature();
    if !channel.allow.contains(&feature) {
        let refused = Answer {
            message: match feature {
                Feature::Files => NO_FILES,
                Feature::Ports => NO_PORTS,
                Feature::Adb => NO_ADB,
                Feature::Commands => commands::NO_COMMANDS,
                Feature::Egress => NO_EGRESS,
                // No request of a channel belongs to these.
                Feature::Screen | Feature::Baselines => NO_FILES,
            }
            .into(),
            ..Code::NotAllowed.into()
        };
        let _ = data::send_head(&mut stream, &refused).await;
        return;
    }
    match feature {
        // Raw bytes follow these, which do not keep the hold from going idle.
        Feature::Ports | Feature::Egress | Feature::Adb => {
            if let Some(reply) = raw(&mut stream, channel, head, opener).await {
                let _ = data::send_head(&mut stream, &reply).await;
            }
            let _ = tokio::time::timeout(channel.stall, stream.shutdown()).await;
            return;
        }
        Feature::Files | Feature::Commands | Feature::Screen | Feature::Baselines => {}
    }
    channel.activity.touch();
    let mut stream = channel.activity.count(stream);
    let head = match head {
        Head::Run {
            words,
            input,
            seconds,
        } => return commands::serve(stream, channel, words, input, seconds).await,
        head => head,
    };
    let Ok(_transfer) = channel.transfers.try_acquire() else {
        let busy = Answer {
            message: TRANSFERS_BUSY.into(),
            ..Code::Busy.into()
        };
        let _ = answer(&mut stream, busy).await;
        return;
    };
    let reply = match head {
        Head::Put {
            name,
            kind,
            size,
            replace,
        } => put(&mut stream, channel, &name, kind, size, replace).await,
        Head::Get {
            name,
            offset,
            length,
        } => get(&mut stream, channel, &name, offset, length).await,
        Head::List {} => {
            let (entries, used) = channel.store.list();
            Some(Answer {
                entries: Some(entries),
                used: Some(used),
                ..Code::Ok.into()
            })
        }
        Head::Delete { name } => Some(code(channel.store.delete(&name).await)),
        Head::PushApp { name, app, path } => {
            Some(push(&mut stream, channel, &name, app, path).await)
        }
        Head::PullApp {
            app,
            path,
            name,
            replace,
        } => Some(pull(&mut stream, channel, app, path, &name, replace).await),
        Head::AddMedia { name } => Some(
            copy_to_device(&mut stream, channel, &name, |file| {
                DeviceOperation::AddMedia { file }
            })
            .await,
        ),
        Head::Install { name } => {
            let lower = name.to_ascii_lowercase();
            let kind = if lower.ends_with(".app") {
                Some(EntryKind::Folder)
            } else if lower.ends_with(".apk") {
                Some(EntryKind::File)
            } else {
                None
            };
            Some(match kind {
                Some(kind) => install(&mut stream, channel, &name, kind).await,
                None => Code::InvalidRequest.into(),
            })
        }
        Head::Reverse { .. }
        | Head::Egress { .. }
        | Head::Forward { .. }
        | Head::Connect { .. }
        | Head::Adb { .. }
        | Head::AdbDevice {}
        | Head::Run { .. } => None,
    };
    if let Some(reply) = reply {
        let _ = answer(&mut stream, reply).await;
    }
    let _ = tokio::time::timeout(channel.stall, stream.shutdown()).await;
}

/// Serve a request for ports, egress or adb, and give the last answer its stream is still to hear.
async fn raw(
    stream: &mut mux::Stream,
    channel: &Channel,
    head: Head,
    opener: &mux::Opener,
) -> Option<Answer> {
    let (stall, pool) = (channel.stall, channel.pool_ports.as_ref());
    if head.feature() != Feature::Adb {
        return match &channel.ports {
            Some(ports) => ports.serve(stream, head, opener, stall, pool).await,
            None => Some(Code::Unsupported.into()),
        };
    }
    let Some(adb) = &channel.adb else {
        return Some(Code::Unsupported.into());
    };
    // A pool may allow adb and not ports, whatever its Mac offers.
    let ports = (channel.ports.as_deref())
        .filter(|_| channel.allow.contains(&Feature::Ports))
        .map(|ports| (ports, pool));
    adb.serve(stream, head, ports, stall, channel.working).await
}

fn code<T>(result: Result<T, Code>) -> Answer {
    match result {
        Ok(_) => Code::Ok.into(),
        Err(code) => code.into(),
    }
}

async fn answer(stream: &mut Stream, answer: Answer) -> io::Result<()> {
    data::send_head(stream, &answer).await
}

/// Receive an entry. Answers `ready`, takes the data, and answers again once it is stored.
async fn put(
    stream: &mut Stream,
    channel: &Channel,
    name: &str,
    kind: EntryKind,
    size: u64,
    replace: bool,
) -> Option<Answer> {
    let reservation = match channel.store.reserve(name, kind, size, replace) {
        Ok(reservation) => reservation,
        Err(code) => return Some(code.into()),
    };
    if answer(stream, Code::Ready.into()).await.is_err() {
        return None;
    }
    let mut reader = DataReader::new(stream, Size::Exactly(size), channel.stall);
    let stored = match kind {
        EntryKind::File => receive_file(&mut reader, reservation.path())
            .await
            .map(|()| size),
        EntryKind::Folder => receive_folder(&mut reader, reservation.path()).await,
    };
    Some(match stored {
        Ok(bytes) => match reservation.commit(bytes).await {
            Ok(entry) => Answer {
                kind: Some(entry.kind),
                size: Some(entry.size),
                ..Code::Ok.into()
            },
            Err(code) => code.into(),
        },
        Err(code) => code.into(),
    })
}

async fn receive_file(
    reader: &mut DataReader<'_, Stream>,
    path: &std::path::Path,
) -> Result<(), Code> {
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc_nofollow())
        .open(path)
        .await
        .map_err(|_| Code::Internal)?;
    while let Some(chunk) = reader.next().await.map_err(|error| error.code())? {
        file.write_all(&chunk).await.map_err(|_| Code::Internal)?;
    }
    file.sync_all().await.map_err(|_| Code::Internal)?;
    Ok(())
}

fn libc_nofollow() -> i32 {
    rustix::fs::OFlags::NOFOLLOW.bits() as i32
}

/// Unpack a tar stream as it arrives. Returns what its files take.
async fn receive_folder(
    reader: &mut DataReader<'_, Stream>,
    path: &std::path::Path,
) -> Result<u64, Code> {
    let (chunks, source) = mpsc::channel::<Vec<u8>>(8);
    let destination = path.to_owned();
    let unpack = tokio::task::spawn_blocking(move || {
        let result = archive::unpack(ChannelReader::new(source), &destination, MAX_ENTRY_BYTES);
        result.map(|unpacked| unpacked.bytes)
    });
    let mut chunks = Some(chunks);
    let received = loop {
        match reader.next().await {
            Ok(Some(chunk)) => {
                // The unpacker stops reading at the archive's end or at its first refusal.
                if let Some(sender) = &chunks
                    && sender.send(chunk).await.is_err()
                {
                    chunks = None;
                }
            }
            Ok(None) => break Ok(()),
            Err(error) => break Err(error.code()),
        }
    };
    drop(chunks);
    let unpacked = unpack.await.map_err(|_| Code::Internal)?;
    // A transfer that failed is the reason, whatever the unpacker made of the bytes it had.
    received?;
    unpacked.map_err(|error| error.code())
}

/// Reads the chunks a channel delivers, from a blocking task.
struct ChannelReader {
    source: mpsc::Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    at: usize,
}

impl ChannelReader {
    fn new(source: mpsc::Receiver<Vec<u8>>) -> Self {
        Self {
            source,
            chunk: Vec::new(),
            at: 0,
        }
    }
}

impl io::Read for ChannelReader {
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

/// Writes into a channel, from a blocking task.
struct ChannelWriter {
    sink: mpsc::Sender<Vec<u8>>,
    buffer: Vec<u8>,
}

impl io::Write for ChannelWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = bytes.len().min(MAX_CHUNK - self.buffer.len());
        self.buffer.extend_from_slice(&bytes[..count]);
        if self.buffer.len() == MAX_CHUNK {
            self.flush()?;
        }
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::replace(&mut self.buffer, Vec::with_capacity(MAX_CHUNK));
        self.sink
            .blocking_send(chunk)
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))
    }
}

/// Send an entry: a range of a file, or a folder as a tar stream.
async fn get(
    stream: &mut Stream,
    channel: &Channel,
    name: &str,
    offset: u64,
    length: Option<u64>,
) -> Option<Answer> {
    let (entry, path, _hold) = match channel.store.read(name) {
        Ok(found) => found,
        Err(code) => return Some(code.into()),
    };
    match entry.kind {
        EntryKind::File => {
            use tokio::io::{AsyncReadExt, AsyncSeekExt};
            let Ok(mut file) = tokio::fs::File::open(&path).await else {
                return Some(Code::Internal.into());
            };
            let Ok(metadata) = file.metadata().await else {
                return Some(Code::Internal.into());
            };
            let total = metadata.len();
            if offset > total {
                return Some(Code::InvalidRequest.into());
            }
            let count = length.map_or(total - offset, |length| length.min(total - offset));
            if file.seek(io::SeekFrom::Start(offset)).await.is_err() {
                return Some(Code::Internal.into());
            }
            let ready = Answer {
                kind: Some(EntryKind::File),
                size: Some(count),
                ..Code::Ok.into()
            };
            if answer(stream, ready).await.is_err() {
                return None;
            }
            let mut writer = DataWriter::new(stream);
            let mut left = count;
            let mut buffer = vec![0; MAX_CHUNK];
            while left > 0 {
                let want = buffer.len().min(left as usize);
                let Ok(read) = file.read(&mut buffer[..want]).await else {
                    return None;
                };
                if read == 0 {
                    // The file shrank under the read: end without a digest, so the client
                    // takes nothing.
                    return None;
                }
                if !within(channel.stall, writer.write(&buffer[..read])).await {
                    return None;
                }
                left -= read as u64;
            }
            let _ = tokio::time::timeout(channel.stall, writer.finish()).await;
            None
        }
        EntryKind::Folder => {
            // A range is part of a file. A folder goes as a whole.
            if offset > 0 || length.is_some() {
                return Some(Code::NotAFile.into());
            }
            let ready = Answer {
                kind: Some(EntryKind::Folder),
                ..Code::Ok.into()
            };
            if answer(stream, ready).await.is_err() {
                return None;
            }
            let (sink, mut chunks) = mpsc::channel(8);
            let pack = tokio::task::spawn_blocking(move || {
                let mut writer = ChannelWriter {
                    sink,
                    buffer: Vec::with_capacity(MAX_CHUNK),
                };
                archive::pack(&path, &mut writer)
            });
            let mut writer = DataWriter::new(stream);
            while let Some(chunk) = chunks.recv().await {
                if !within(channel.stall, writer.write(&chunk)).await {
                    return None;
                }
            }
            // A folder that could not be packed ends without a digest.
            if matches!(pack.await, Ok(Ok(()))) {
                let _ = tokio::time::timeout(channel.stall, writer.finish()).await;
            }
            None
        }
    }
}

async fn within(stall: Duration, write: impl Future<Output = io::Result<()>>) -> bool {
    matches!(tokio::time::timeout(stall, write).await, Ok(Ok(())))
}

/// Whether a question to the person at the Mac can show `path` as it is: nothing in it moves the
/// cursor, starts a line or changes the direction of the text around it.
fn askable_path(path: &str) -> bool {
    let misleads = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            )
    };
    !path.is_empty() && path.len() <= 1024 && !path.chars().any(misleads)
}

async fn push(
    stream: &mut Stream,
    channel: &Channel,
    name: &str,
    app: String,
    path: String,
) -> Answer {
    if !crate::agent::exact_app_id(&app) || !askable_path(&path) {
        return Code::InvalidRequest.into();
    }
    copy_to_device(stream, channel, name, |source| {
        DeviceOperation::PushAppFile { app, path, source }
    })
    .await
}

/// Copy file entry `name` to the device with `operation`. The entry is kept from being replaced
/// or deleted meanwhile, and room for the copy is set aside.
async fn copy_to_device(
    stream: &mut Stream,
    channel: &Channel,
    name: &str,
    operation: impl FnOnce(std::path::PathBuf) -> DeviceOperation,
) -> Answer {
    let Some(device) = &channel.device else {
        return Code::Unsupported.into();
    };
    let (entry, path, hold) = match channel.store.read(name) {
        Ok(found) => found,
        Err(code) => return code.into(),
    };
    if entry.kind != EntryKind::File {
        return Code::NotAFile.into();
    }
    let room = match channel.store.copy_room(entry.size) {
        Ok(room) => room,
        Err(code) => return code.into(),
    };
    let (code, kept) = run(stream, channel, device, operation(path), (hold, room)).await;
    // These answers say that nothing reached the device.
    if let (
        Code::Busy
        | Code::Declined
        | Code::NeedsApproval
        | Code::DeviceLimit
        | Code::SandboxMedia
        | Code::NotAFile
        | Code::NotAFolder
        | Code::UnknownApp,
        Some((_, room)),
    ) = (code, kept)
    {
        room.take_back();
    }
    device_answer(code)
}

/// Install entry `name`, which must be of `kind`, kept from being replaced or deleted meanwhile.
async fn install(stream: &mut Stream, channel: &Channel, name: &str, kind: EntryKind) -> Answer {
    let Some(device) = &channel.device else {
        return Code::Unsupported.into();
    };
    let (entry, bundle, hold) = match channel.store.read(name) {
        Ok(found) => found,
        Err(code) => return code.into(),
    };
    if kind != entry.kind {
        return match kind {
            EntryKind::File => Code::NotAFile,
            EntryKind::Folder => Code::NotAFolder,
        }
        .into();
    }
    // An `.apk` is the only file among builds.
    if kind == EntryKind::File && entry.size > MAX_APK_BYTES {
        return Code::DeviceLimit.into();
    }
    let operation = DeviceOperation::Install { bundle };
    device_answer(run(stream, channel, device, operation, hold).await.0)
}

/// Run `operation` on the device once, in a task of its own that the hold waits for when it
/// ends, and answer [`Code::Working`] on `stream` until it is done. `keep` (an entry kept from
/// being deleted, or room set aside) lives as long as the operation, and comes back with its
/// code unless the client went away first. While another operation of the hold runs, this one
/// does not start and answers [`Code::Busy`].
async fn run<K: Send + 'static>(
    stream: &mut Stream,
    channel: &Channel,
    device: &Arc<dyn LeaseDevice>,
    operation: DeviceOperation,
    keep: K,
) -> (Code, Option<K>) {
    let Ok(one) = channel.on_device.clone().try_lock_owned() else {
        return (Code::Busy, Some(keep));
    };
    let limit = operation.limit();
    // A Tether that crashes while the operation runs must know of it when it starts again.
    if channel.markers.running(limit, true).is_err() {
        return (Code::Internal, Some(keep));
    }
    let markers = channel.markers.clone();
    let device = device.clone();
    let cancel = channel.cancel.child_token();
    let installs =
        matches!(operation, DeviceOperation::Install { .. }).then(|| channel.installs.clone());
    let count = |installs: &Option<Arc<std::sync::atomic::AtomicU64>>| {
        if let Some(installs) = installs {
            installs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    };
    count(&installs);
    let mut running = channel.operations.spawn(async move {
        let outcome = markers
            .while_running(limit, device.run(operation, cancel))
            .await;
        markers.ended(outcome.end, limit);
        let code = outcome.code;
        // The app may have changed up to here: count the install again as it ends.
        count(&installs);
        drop(one);
        (code, keep)
    });
    let mut working = tokio::time::interval_at(
        tokio::time::Instant::now() + channel.working,
        channel.working,
    );
    loop {
        tokio::select! {
            done = &mut running => {
                return match done {
                    Ok((code, keep)) => (code, Some(keep)),
                    Err(_) => (Code::Internal, None),
                };
            }
            _ = working.tick() => {
                // A client that is gone leaves the operation running to its end: it is never
                // repeated, and its outcome is unknown to the client. What it keeps is dropped
                // when it ends.
                if !within(channel.stall, answer(stream, Code::Working.into())).await {
                    return (Code::Ended, None);
                }
            }
        }
    }
}

async fn pull(
    stream: &mut Stream,
    channel: &Channel,
    app: String,
    path: String,
    name: &str,
    replace: bool,
) -> Answer {
    if !crate::agent::exact_app_id(&app) || !askable_path(&path) {
        return Code::InvalidRequest.into();
    }
    let Some(device) = &channel.device else {
        return Code::Unsupported.into();
    };
    // The file's size is not known before the device copied it: room is set aside up to every
    // limit, and the device stops at it.
    let reservation = match channel.store.reserve_up_to(name, EntryKind::File, replace) {
        Ok(reservation) => reservation,
        Err(code) => return code.into(),
    };
    let destination = reservation.path().to_owned();
    let operation = DeviceOperation::PullAppFile {
        app,
        path,
        name: name.to_owned(),
        destination: destination.clone(),
        limit: reservation.size(),
    };
    // The room stays set aside while the device writes, even if the client leaves meanwhile.
    let reservation = match run(stream, channel, device, operation, reservation).await {
        (Code::Ok, Some(reservation)) => reservation,
        // Larger than the room left: say which limit it met.
        (Code::TooLarge, Some(reservation)) => return reservation.over().into(),
        (Code::Ok, None) => return Code::Internal.into(),
        (code, _) => return device_answer(code),
    };
    // Only a plain file the device wrote is taken.
    let size = match tokio::fs::symlink_metadata(&destination).await {
        Ok(metadata) if metadata.is_file() => metadata.len(),
        _ => return Code::DeviceFailed.into(),
    };
    match reservation.commit(size).await {
        Ok(entry) => Answer {
            kind: Some(entry.kind),
            size: Some(entry.size),
            ..Code::Ok.into()
        },
        Err(code) => code.into(),
    }
}
