//! One browser on the page's WebSocket: what it is told, and what it asks of the devices.
//!
//! Input reaches a device in the order the person made it, on a queue of that device's own, so
//! that a slow command on one device holds nothing else up. Everything that has an answer runs in
//! a task of its own.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU16, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use tether_core::device::DeviceSession;
use tether_core::host::AgentClient;
use tether_core::model::{
    DeviceDescriptor, DeviceError, DeviceResult, HidKey, ImageFormat, ImageResolution,
    KeyModifiers, Keystroke, ScreenshotRequest,
};
use tether_core::tools::ToolHost;
use tether_remote::messages::{
    ClientMessage, ErrorCode, GoodbyeReason, HostMessage, RegisteredRemoteDevice, ReplyResult,
    StreamRequest, TouchPhase, TouchPoint, VideoCodec,
};
use tether_remote::{HostConnection, HostEvent};
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use crate::screen::Screenshots;
use crate::stream::{Stream, clock};
use crate::uploads::{AppUpload, MediaUpload};
use crate::{Server, lock, map, tools};

type Socket = WebSocketStream<TokioIo<Upgraded>>;

/// How long a browser gets to prove who it is.
const HANDSHAKE: Duration = Duration::from_secs(15);
/// The page pings every second while it runs. One that stays silent for this long is frozen in a
/// background tab or on a computer that sleeps.
const SILENCE: Duration = Duration::from_secs(45);
/// How often the devices are looked at while a page is open.
const LOOK: Duration = Duration::from_secs(1);
/// A browser that is this far behind is gone, or was never going to keep up.
const MAX_WAITING: usize = 64 * 1024 * 1024;

// MARK: What goes out

/// The encrypted connection. Messages leave in the order they were sent.
pub(crate) struct Link {
    connection: Mutex<HostConnection>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    waiting: AtomicUsize,
    version: AtomicU16,
}

impl Link {
    /// Sends a message, unless the page is too old to know it or the connection has ended.
    pub fn send(&self, message: HostMessage) {
        let mut connection = lock(&self.connection);
        let _ = connection.send(message);
        self.flush(&mut connection);
    }

    pub fn reply(&self, request_id: u32, result: ReplyResult) {
        self.send(HostMessage::Reply { request_id, result });
    }

    fn receive(&self, bytes: &[u8]) -> Option<Vec<HostEvent>> {
        let mut connection = lock(&self.connection);
        let events = connection.receive(bytes).ok();
        self.flush(&mut connection);
        events
    }

    fn flush(&self, connection: &mut HostConnection) {
        let bytes = connection.take_outgoing();
        if !bytes.is_empty() {
            self.waiting.fetch_add(bytes.len(), Ordering::AcqRel);
            let _ = self.out.send(bytes);
        }
    }

    /// The bytes that have not left yet.
    pub fn waiting(&self) -> usize {
        self.waiting.load(Ordering::Acquire)
    }

    pub fn version(&self) -> u16 {
        self.version.load(Ordering::Acquire)
    }
}

/// Writes what the link sends until the link is let go of.
async fn write(
    mut sink: SplitSink<Socket, Message>,
    mut out: mpsc::UnboundedReceiver<Vec<u8>>,
    link: std::sync::Weak<Link>,
) {
    while let Some(bytes) = out.recv().await {
        let length = bytes.len();
        if sink.send(Message::Binary(bytes.into())).await.is_err() {
            return;
        }
        if let Some(link) = link.upgrade() {
            link.waiting.fetch_sub(length, Ordering::AcqRel);
        }
    }
    let _ = sink.close().await;
}

// MARK: The devices

/// The device list every page gets, read once for all of them while any page is open.
pub(crate) struct Devices {
    list: watch::Receiver<Arc<Vec<Listed>>>,
    look: Arc<Notify>,
    readers: Arc<AtomicUsize>,
}

/// A device and the name of its registration, which changes when the device was gone in between.
#[derive(Clone, PartialEq)]
struct Listed {
    device: DeviceDescriptor,
    registration: String,
}

impl Devices {
    pub fn following(host: &Arc<ToolHost>, stop: CancellationToken) -> Self {
        let (sender, list) = watch::channel(Arc::default());
        let look = Arc::new(Notify::new());
        let readers = Arc::new(AtomicUsize::new(0));
        let (host, wake, open) = (host.clone(), look.clone(), readers.clone());
        tokio::spawn(stop.run_until_cancelled_owned(async move {
            loop {
                if open.load(Ordering::Acquire) == 0 {
                    wake.notified().await;
                }
                let devices = host.registry.devices(false).await;
                sender.send_if_modified(|known: &mut Arc<Vec<Listed>>| {
                    let list: Vec<Listed> = devices
                        .into_iter()
                        .map(|device| Listed {
                            registration: known
                                .iter()
                                .find(|other| other.device.id == device.id)
                                .map_or_else(new_registration, |known| known.registration.clone()),
                            device,
                        })
                        .collect();
                    let changed = **known != list;
                    *known = list.into();
                    changed
                });
                let _ = tokio::time::timeout(LOOK, wake.notified()).await;
            }
        }));
        Self {
            list,
            look,
            readers,
        }
    }

    /// Looks again now, after something that changes the list.
    pub fn look(&self) {
        self.look.notify_one();
    }
}

fn new_registration() -> String {
    uuid::Uuid::new_v4().to_string()
}

// MARK: One browser

pub(crate) struct Client {
    pub server: Arc<Server>,
    pub link: Arc<Link>,
    /// Who the browser is, from the moment it proved it.
    who: OnceLock<AgentClient>,
    /// Ends everything that belongs to this connection.
    pub closed: CancellationToken,
    /// The browser lost its access, which also withdraws the calls that outlive a connection.
    pub revoked: CancellationToken,
    pub calls: Arc<Semaphore>,
    streams: Mutex<HashMap<u32, Arc<Stream>>>,
    next_stream: AtomicU32,
    inputs: Mutex<HashMap<String, mpsc::UnboundedSender<Input>>>,
    /// Why each device last refused input, so that the person hears each reason once.
    refused: Mutex<HashMap<String, String>>,
    pub media: tokio::sync::Mutex<Option<MediaUpload>>,
    pub app: tokio::sync::Mutex<Option<AppUpload>>,
    /// Withdraws the app that is being installed, by device.
    pub installing: Mutex<HashMap<String, CancellationToken>>,
}

/// What goes through a device's queue, in the order it came.
enum Input {
    Touches(Vec<TouchPoint>),
    Button(tether_remote::messages::HardwareButton),
    Text(String),
    Key(Keystroke),
    Turn(u32, tether_remote::messages::Orientation),
    Screenshot(u32),
}

pub(crate) async fn serve(server: Arc<Server>, socket: Socket) {
    let Ok(connection) = server.access.connection(&server.options.host_name) else {
        return;
    };
    let (sink, stream) = socket.split();
    let (out, queue) = mpsc::unbounded_channel();
    let link = Arc::new(Link {
        connection: Mutex::new(connection),
        out,
        waiting: AtomicUsize::new(0),
        version: AtomicU16::new(1),
    });
    let writer = tokio::spawn(write(sink, queue, Arc::downgrade(&link)));
    let client = Arc::new(Client {
        link,
        who: OnceLock::new(),
        closed: CancellationToken::new(),
        revoked: CancellationToken::new(),
        calls: Arc::new(Semaphore::new(tools::AT_ONCE)),
        streams: Mutex::default(),
        next_stream: AtomicU32::new(1),
        inputs: Mutex::default(),
        refused: Mutex::default(),
        media: Default::default(),
        app: Default::default(),
        installing: Mutex::default(),
        server,
    });
    client.clone().read(stream).await;
    client.closed.cancel();
    for stream in lock(&client.streams).values() {
        stream.end.cancel();
    }
    for installing in lock(&client.installing).values() {
        installing.cancel();
    }
    // Calls that go on keep the link, so the writer is given the time for a goodbye only.
    drop(client);
    let _ = tokio::time::timeout(Duration::from_millis(300), writer).await;
}

impl Client {
    /// Reads until the browser goes away, falls silent or loses its access.
    async fn read(self: Arc<Self>, mut socket: SplitStream<Socket>) {
        let opened = Instant::now();
        let mut heard = opened;
        let mut connected = None;
        loop {
            let until = match connected {
                Some(_) => heard + SILENCE,
                None => opened + HANDSHAKE,
            };
            let message = tokio::select! {
                message = socket.next() => message,
                () = tokio::time::sleep_until(until) => return,
                () = self.revoked.cancelled() => return self.goodbye(GoodbyeReason::Revoked),
                () = self.server.stop.cancelled() => {
                    return self.goodbye(GoodbyeReason::ServerStopping);
                }
            };
            let bytes = match message {
                Some(Ok(Message::Binary(bytes))) => bytes,
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                _ => return,
            };
            heard = Instant::now();
            let Some(events) = self.link.receive(&bytes) else {
                return;
            };
            for event in events {
                match event {
                    HostEvent::ClientPaired(client) => {
                        let generation = lock(&self.link.connection).paired_generation();
                        if !self.server.access.paired(client, generation) {
                            return;
                        }
                    }
                    HostEvent::Established {
                        client_id,
                        client_name,
                        version,
                    } => {
                        self.link.version.store(version, Ordering::Release);
                        connected = self
                            .server
                            .access
                            .connected(&client_id, self.revoked.clone());
                        if connected.is_none() {
                            return self.goodbye(GoodbyeReason::Revoked);
                        }
                        let _ = self.who.set(AgentClient {
                            id: client_id,
                            name: client_name,
                            version: None,
                        });
                    }
                    HostEvent::Rejected(_) => return,
                    HostEvent::Message(ClientMessage::Goodbye { .. }) => return,
                    HostEvent::Message(message) => self.handle(message).await,
                }
            }
            if self.link.waiting() > MAX_WAITING {
                return;
            }
        }
    }

    fn goodbye(&self, reason: GoodbyeReason) {
        self.link.send(HostMessage::Goodbye { reason });
    }

    /// Who the browser is. Only called once it has proved it.
    pub fn who(&self) -> AgentClient {
        self.who
            .get()
            .cloned()
            .unwrap_or_else(|| AgentClient::new("Browser"))
    }

    /// Runs `work` for as long as the browser is connected.
    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        tokio::spawn(self.closed.clone().run_until_cancelled_owned(work));
    }

    async fn handle(self: &Arc<Self>, message: ClientMessage) {
        match message {
            ClientMessage::SubscribeDevices => self.spawn(self.clone().tell_devices()),
            ClientMessage::SubscribeAgents => self.spawn(self.clone().tell_agents()),
            ClientMessage::Ping {
                nonce,
                client_time_us,
            } => self.link.send(HostMessage::Pong {
                nonce,
                client_time_us,
                host_time_us: clock(),
            }),
            ClientMessage::Boot {
                request_id,
                device_id,
            } => self.start_or_stop(request_id, device_id, true),
            ClientMessage::Shutdown {
                request_id,
                device_id,
            } => self.start_or_stop(request_id, device_id, false),
            ClientMessage::StartStream {
                request_id,
                request,
            }
            | ClientMessage::PreviewStream {
                request_id,
                request,
            } => self.spawn(self.clone().stream(request_id, request)),
            ClientMessage::StopStream { stream_id } => {
                if let Some(stream) = lock(&self.streams).remove(&stream_id) {
                    stream.end.cancel();
                }
            }
            ClientMessage::RequestKeyframe { stream_id } => {
                if let Some(stream) = lock(&self.streams).get(&stream_id) {
                    stream.show_again();
                }
            }
            ClientMessage::VideoAck {
                stream_id,
                sequence,
            } => {
                if let Some(stream) = lock(&self.streams).get(&stream_id) {
                    stream.acknowledge(sequence);
                }
            }
            ClientMessage::Touches { device_id, touches } => {
                self.input(device_id, Input::Touches(touches));
            }
            ClientMessage::Button { device_id, button } => {
                self.input(device_id, Input::Button(button));
            }
            ClientMessage::Text { device_id, text } => self.input(device_id, Input::Text(text)),
            ClientMessage::Key { device_id, key } => {
                let stroke = Keystroke::new(HidKey(key.usage), KeyModifiers(key.modifiers));
                self.input(device_id, Input::Key(stroke));
            }
            ClientMessage::SetOrientation {
                request_id,
                device_id,
                orientation,
            } => self.input(device_id, Input::Turn(request_id, orientation)),
            ClientMessage::Screenshot {
                request_id,
                device_id,
            } => self.input(device_id, Input::Screenshot(request_id)),
            ClientMessage::ListTools { request_id } => {
                let tools = tools::offered(&self.server, self.link.version());
                self.link.reply(request_id, ReplyResult::Tools { tools });
            }
            ClientMessage::CallTool {
                request_id,
                device_id,
                tool,
                arguments_json,
            } => tools::call(self, request_id, device_id, tool, arguments_json),
            ClientMessage::MediaUploadChunk {
                request_id,
                device_id,
                file_extension,
                offset,
                total_bytes,
                data,
            } => {
                let piece = (offset, total_bytes, data);
                self.take_media(request_id, device_id, file_extension, piece)
                    .await;
            }
            ClientMessage::AppUploadChunk {
                request_id,
                device_id,
                file_name,
                offset,
                total_bytes,
                data,
            } => {
                let piece = (offset, total_bytes, data);
                self.take_app(request_id, device_id, file_name, piece).await;
            }
            ClientMessage::CancelAppUpload { device_id } => self.cancel_app(&device_id).await,
            // This host sends no sound, and says so to a page that would listen.
            ClientMessage::Listen { .. } => self.link.send(HostMessage::DeviceSound {
                enabled: false,
                devices: Vec::new(),
            }),
            ClientMessage::SetPosture { request_id, .. } => self.link.reply(
                request_id,
                map::failed(ErrorCode::Unsupported, "This device does not fold."),
            ),
            ClientMessage::EndSession { request_id, .. }
            | ClientMessage::TakeOver { request_id, .. }
            | ClientMessage::TakeOverExact { request_id, .. }
            | ClientMessage::ResumeSession { request_id, .. } => self.link.reply(
                request_id,
                map::failed(
                    ErrorCode::Unsupported,
                    "This host keeps no device sessions.",
                ),
            ),
            // A host without sessions, sound or folding devices has nothing to do for these, and
            // learns from the acknowledgements what the feedback would tell it.
            ClientMessage::Feedback(_)
            | ClientMessage::ShowDevices { .. }
            | ClientMessage::ShowDeviceViews { .. }
            | ClientMessage::FoldableTouches { .. }
            | ClientMessage::ConfigureFoldableModel { .. }
            | ClientMessage::FoldableModelAck { .. }
            | ClientMessage::Microphone { .. }
            | ClientMessage::MicrophonePacket { .. }
            | ClientMessage::Goodbye { .. } => {}
        }
    }

    // MARK: Lists

    async fn tell_devices(self: Arc<Self>) {
        let devices = &self.server.devices;
        let _reading = Reading::new(devices);
        let mut list = devices.list.clone();
        // Before the first look there is nothing to tell.
        if list.borrow().is_empty() {
            let _ = tokio::time::timeout(Duration::from_secs(5), list.changed()).await;
        }
        loop {
            let now = list.borrow_and_update().clone();
            self.end_stopped(&now);
            let rows = now.iter().map(|listed| map::device(&listed.device));
            self.link.send(if self.link.version() >= 16 {
                HostMessage::RegisteredDevices {
                    devices: rows
                        .zip(now.iter())
                        .map(|(device, listed)| RegisteredRemoteDevice {
                            device,
                            registration_id: listed.registration.clone(),
                        })
                        .collect(),
                }
            } else {
                HostMessage::Devices {
                    devices: rows.collect(),
                }
            });
            if list.changed().await.is_err() {
                return;
            }
        }
    }

    /// Ends the streams of devices that no longer run. Started again, a device gets a new one.
    fn end_stopped(&self, now: &[Listed]) {
        let streams: Vec<_> = lock(&self.streams).values().cloned().collect();
        for stream in streams {
            let device = now
                .iter()
                .map(|listed| &listed.device)
                .find(|device| device.id == stream.device_id);
            match device {
                Some(device) if device.is_booted() => {}
                Some(device) => {
                    self.end_stream(&stream, format!("{} is not running.", device.name));
                }
                None => self.end_stream(&stream, "The device is no longer available.".into()),
            }
        }
    }

    fn end_stream(&self, stream: &Stream, reason: String) {
        let stream_id = stream.info.stream_id;
        if lock(&self.streams).remove(&stream_id).is_some() {
            stream.end.cancel();
            self.link
                .send(HostMessage::StreamEnded { stream_id, reason });
        }
    }

    async fn tell_agents(self: Arc<Self>) {
        let feed = &self.server.feed;
        let access = &self.server.access;
        let mut changes = feed.changes();
        let mut told = None;
        let who = self.who().id;
        let mut driving = Vec::new();
        loop {
            let change = *changes.borrow_and_update();
            let news = feed.read(told, &who, |id| access.is_browser(id));
            if told != Some(change) || driving != news.driving {
                driving.clone_from(&news.driving);
                self.link.send(HostMessage::Agents(news));
            }
            told = Some(change);
            let expiry = feed.next_expiry().unwrap_or(Duration::from_secs(3600));
            tokio::select! {
                changed = changes.changed() => if changed.is_err() { return },
                () = tokio::time::sleep(expiry + Duration::from_millis(10)) => {}
            }
        }
    }

    // MARK: Devices

    fn start_or_stop(self: &Arc<Self>, request_id: u32, device_id: String, start: bool) {
        if !start {
            let streams: Vec<_> = lock(&self.streams).values().cloned().collect();
            for stream in streams
                .iter()
                .filter(|stream| stream.device_id == device_id)
            {
                self.end_stream(stream, "The device is shutting down.".into());
            }
        }
        // The device goes on starting when the page is closed, so this belongs to nobody.
        let client = self.clone();
        tokio::spawn(async move {
            let server = &client.server;
            let registry = &server.host.registry;
            let work = async {
                if start {
                    registry.boot(&device_id).await
                } else {
                    registry.shutdown(&device_id).await
                }
            };
            tokio::pin!(work);
            // The list says "starting" as soon as the launcher does.
            let result = loop {
                tokio::select! {
                    result = &mut work => break result,
                    () = tokio::time::sleep(LOOK) => server.devices.look(),
                }
            };
            server.devices.look();
            client.link.reply(request_id, map::done(result));
        });
    }

    pub async fn session(&self, device_id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
        self.server.host.registry.session(device_id).await
    }

    pub fn streams_device(&self, device_id: &str) -> bool {
        lock(&self.streams)
            .values()
            .any(|stream| stream.device_id == device_id)
    }

    async fn stream(self: Arc<Self>, request_id: u32, request: StreamRequest) {
        let started = async {
            if !request.codecs.contains(&VideoCodec::Mjpeg) {
                return Err(DeviceError::Unsupported(
                    "a picture other than Motion JPEG. Choose Automatic or Motion JPEG in the page's video settings".into(),
                ));
            }
            let session = self.session(&request.device_id).await?;
            let id = self.next_stream.fetch_add(1, Ordering::Relaxed);
            let stream = Stream::new(id, &request, &*session, self.closed.child_token())?;
            let screen = match self.server.screens.open(&request.device_id).await {
                Some(screen) => screen,
                None => Arc::new(Screenshots::new(session.clone(), request.max_long_side)),
            };
            Ok((Arc::new(stream), session, screen))
        }
        .await;
        let (stream, session, screen) = match started {
            Ok(started) => started,
            Err(error) => {
                let error = ReplyResult::Failed(map::error(&error));
                return self.link.reply(request_id, error);
            }
        };
        lock(&self.streams).insert(stream.info.stream_id, stream.clone());
        self.link
            .reply(request_id, ReplyResult::StreamStarted(stream.info.clone()));
        let run = stream.run(&request, session, screen, &self.link);
        if let Some(Err(reason)) = stream.end.run_until_cancelled(run).await {
            self.end_stream(&stream, reason);
        }
    }

    // MARK: Input

    fn input(self: &Arc<Self>, device_id: String, input: Input) {
        let mut inputs = lock(&self.inputs);
        let queue = inputs.entry(device_id).or_insert_with_key(|device_id| {
            let (sender, queue) = mpsc::unbounded_channel();
            let (client, device_id) = (Arc::downgrade(self), device_id.clone());
            self.spawn(async move { deliver(client, &device_id, queue).await });
            sender
        });
        let _ = queue.send(input);
    }

    async fn apply(&self, device_id: &str, input: Input) {
        let session = self.session(device_id).await;
        let result = match (input, session) {
            (Input::Turn(request_id, orientation), session) => {
                let turned = match session {
                    Ok(session) => session.rotate_to(map::held(orientation)).await,
                    Err(error) => Err(error),
                };
                return self.link.reply(request_id, map::done(turned));
            }
            (Input::Screenshot(request_id), session) => {
                let picture = match session {
                    Ok(session) => screenshot(&*session).await,
                    Err(error) => Err(error),
                };
                let result =
                    picture.unwrap_or_else(|error| ReplyResult::Failed(map::error(&error)));
                return self.link.reply(request_id, result);
            }
            (_, Err(error)) => Err(error),
            (Input::Touches(touches), Ok(session)) => {
                let size = session.display_info().map(|info| info.point_size());
                let multi = map::capabilities(session.capabilities()).multi_touch;
                match map::touches(&touches, size.unwrap_or_default(), multi) {
                    touches if touches.is_empty() => Ok(()),
                    touches => session.send_touches(&touches).await,
                }
            }
            (Input::Button(button), Ok(session)) => session.press_button(map::button(button)).await,
            (Input::Text(text), Ok(session)) => session.type_text(&text).await,
            (Input::Key(stroke), Ok(session)) => session.press(stroke).await,
        };
        match result {
            Ok(()) => drop(lock(&self.refused).remove(device_id)),
            Err(error) => self.refuse(device_id, error.to_string()),
        }
    }

    /// Input has no answer of its own. The person is told once why it did nothing, and again when
    /// the reason changes.
    fn refuse(&self, device_id: &str, message: String) {
        let told = lock(&self.refused).insert(device_id.to_owned(), message.clone());
        if told.as_ref() != Some(&message) {
            self.link.send(HostMessage::InputRefused {
                device_id: device_id.to_owned(),
                message,
            });
        }
    }
}

/// Hands a device its input one piece after the other. Moves that piled up meanwhile count as
/// one, so the finger never trails further and further behind the pointer.
async fn deliver(
    client: std::sync::Weak<Client>,
    device_id: &str,
    mut queue: mpsc::UnboundedReceiver<Input>,
) {
    let mut next = None;
    loop {
        let mut input = match next.take() {
            Some(input) => input,
            None => match queue.recv().await {
                Some(input) => input,
                None => return,
            },
        };
        while is_move(&input)
            && let Ok(newer) = queue.try_recv()
        {
            if is_move(&newer) && fingers(&newer) == fingers(&input) {
                input = newer;
            } else {
                next = Some(newer);
                break;
            }
        }
        let Some(client) = client.upgrade() else {
            return;
        };
        client.apply(device_id, input).await;
    }
}

fn is_move(input: &Input) -> bool {
    matches!(input, Input::Touches(touches)
        if touches.iter().all(|touch| touch.phase == TouchPhase::Moved))
}

fn fingers(input: &Input) -> Vec<u8> {
    match input {
        Input::Touches(touches) => touches.iter().map(|touch| touch.finger).collect(),
        _ => Vec::new(),
    }
}

async fn screenshot(session: &dyn DeviceSession) -> DeviceResult<ReplyResult> {
    let orientation = session.orientation();
    let mut request = ScreenshotRequest::new(ImageFormat::Png, ImageResolution::Native);
    request.quarter_turns = orientation.quarter_turns_to_upright();
    Ok(ReplyResult::Screenshot {
        png: session.screenshot(request).await?.data,
        orientation: map::orientation(orientation),
    })
}

/// Keeps the device list fresh while a page reads it.
struct Reading(Arc<AtomicUsize>);

impl Reading {
    fn new(devices: &Devices) -> Self {
        devices.readers.fetch_add(1, Ordering::AcqRel);
        devices.look();
        Self(devices.readers.clone())
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
