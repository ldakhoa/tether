use super::{
    Site,
    control::Browser,
    touches::Touches,
    upload::Upload,
    video::{self, Event, Mirror},
};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tether_core::{
    device::{DeviceBackend, DeviceSession},
    host::AgentClient,
    model,
    tools::{ToolHost, ToolOutput, remote::RemoteTools},
};
use tether_remote::{ClientMessage as C, HostMessage as H, *};
use tokio::{sync::mpsc, task::JoinSet, time::Interval};
use tokio_util::sync::CancellationToken;

const ALLOWED: &[&str] = &[
    "describe_ui",
    "list_apps",
    "launch_app",
    "terminate_app",
    "type_text",
    "press_button",
    "get_device_info",
];
const FLOW: &str = "flow_step";
const INSTALL: &str = "install_uploaded_app";

fn failed(reason: &str) -> ReplyResult {
    ReplyResult::Failed(RemoteError {
        code: ErrorCode::Failed,
        message: reason.into(),
    })
}
fn reply(request_id: u32, result: ReplyResult) -> H {
    H::Reply { request_id, result }
}
fn tool(out: ToolOutput) -> ReplyResult {
    let text = out.joined_text();
    if text.len() > 2 * 1024 * 1024 {
        return failed("The tool result was too large.");
    }
    ReplyResult::Tool(ToolResult {
        text,
        is_error: out.is_error,
        images: vec![],
        truncated: false,
    })
}
struct Job {
    device: String,
    kind: String,
    cancel: CancellationToken,
}
pub struct Page {
    site: Arc<Site>,
    stop: CancellationToken,
    started: Instant,
    interval: Interval,
    version: u16,
    listed: Option<Vec<RegisteredRemoteDevice>>,
    next_id: u32,
    video: mpsc::Sender<Event>,
    events: mpsc::Receiver<Event>,
    mirrors: HashMap<u32, Mirror>,
    upload: Option<Upload>,
    jobs: HashMap<u32, Job>,
    tasks: JoinSet<(u32, ReplyResult)>,
    touches: Touches,
}

impl Drop for Page {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl Page {
    pub fn new(site: Arc<Site>, browser: Browser, version: u16) -> Self {
        let (video, events) = mpsc::channel(12);
        let mut interval = tokio::time::interval(Duration::from_millis(800));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        Self {
            site,
            touches: Touches::new(browser),
            version,
            interval,
            listed: None,
            next_id: 1,
            video,
            events,
            mirrors: HashMap::new(),
            upload: None,
            jobs: HashMap::new(),
            tasks: JoinSet::new(),
            stop: CancellationToken::new(),
            started: Instant::now(),
        }
    }

    async fn devices(&self) -> Vec<RegisteredRemoteDevice> {
        let mut devices = vec![];
        for (id, host) in &self.site.devices {
            if let Some((d, registration_id)) =
                host.registered_device().filter(|(d, _)| &d.id == id)
            {
                devices.push(RegisteredRemoteDevice {
                    registration_id,
                    device: RemoteDevice {
                        id: d.id,
                        name: d.name,
                        os_version: d.os_version,
                        model_name: d.model_name,
                        kind: DeviceKind::Emulator,
                        platform: DevicePlatform::Android,
                        can_boot: true,
                        unavailability_reason: d.unavailability_reason,
                        state: match d.state {
                            model::DeviceState::Booted => DeviceState::Booted,
                            model::DeviceState::Booting => DeviceState::Booting,
                            model::DeviceState::ShuttingDown => DeviceState::ShuttingDown,
                            model::DeviceState::Shutdown => DeviceState::Shutdown,
                            model::DeviceState::Unavailable => DeviceState::Unavailable,
                        },
                    },
                });
            }
        }
        devices.sort_by(|a, b| a.device.id.cmp(&b.device.id));
        devices
    }

    fn inventory(&mut self, devices: Vec<RegisteredRemoteDevice>) -> H {
        self.listed = Some(devices.clone());
        if self.version >= 16 {
            H::RegisteredDevices { devices }
        } else {
            H::Devices {
                devices: devices.into_iter().map(|row| row.device).collect(),
            }
        }
    }

    pub async fn next(&mut self) -> Option<H> {
        loop {
            tokio::select! {
                _ = self.stop.cancelled() => return None,
                _ = self.interval.tick(), if self.listed.is_some() => {
                    let devices = self.devices().await;
                    if self.listed.as_ref() != Some(&devices) {
                        return Some(self.inventory(devices));
                    }
                }
                result = self.tasks.join_next(), if !self.tasks.is_empty() => {
                    let (id, result) = result?.ok()?;
                    self.jobs.remove(&id);
                    return Some(reply(id, result));
                }
                event = self.events.recv() => {
                    if let Some(message) = self.frame(event?) { return Some(message); }
                }
            }
        }
    }

    fn frame(&mut self, event: Event) -> Option<H> {
        Some(match event {
            Event::Format(id, shape) => self.mirrors.get_mut(&id)?.format(id, shape),
            Event::Turn(stream_id, orientation) => {
                self.mirrors.get(&stream_id)?.shape?;
                H::OrientationChanged {
                    stream_id,
                    orientation,
                }
            }
            Event::Frame(frame) => {
                self.mirrors.get(&frame.stream_id)?.shape?;
                H::VideoFrame(frame)
            }
            Event::End(stream_id) => {
                let mirror = self.mirrors.remove(&stream_id)?;
                self.cancel(&mirror.screen.recipient.id);
                if let Some(request) = mirror.pending {
                    return Some(reply(request, failed("The screen did not start.")));
                }
                H::StreamEnded {
                    stream_id,
                    reason: "The screen stopped.".into(),
                }
            }
        })
    }

    fn cancel(&mut self, id: &str) {
        self.touches.cancel(id);
        if self.upload.as_ref().is_some_and(|u| u.recipient.id == id) {
            self.upload = None;
        }
        for job in self.jobs.values().filter(|j| j.device == id) {
            job.cancel.cancel();
        }
    }

    /// Always re-read the live session. A reused slot or a queued stream end
    /// must not inherit a previous page's screen, file or authorization.
    fn live(
        &self,
        id: &str,
    ) -> Option<(&Mirror, Arc<tether_android_host::session::AndroidSession>)> {
        let mirror = self
            .mirrors
            .values()
            .find(|m| m.screen.recipient.id == id)?;
        let session = self.site.devices.get(id)?.session_now(id).ok()?;
        mirror.screen.authorized(session.registration())?;
        Some((mirror, session))
    }

    fn tools(&self) -> Vec<RemoteTool> {
        let mut tools = RemoteTools::new(self.site.host.clone())
            .tools()
            .into_iter()
            .filter(|t| ALLOWED.contains(&t.name()))
            .map(|t| RemoteTool {
                name: t.name().into(),
                title: t.title().into(),
            })
            .collect::<Vec<_>>();
        for name in [FLOW, "flow_cancel", INSTALL] {
            tools.push(RemoteTool {
                name: name.into(),
                title: name.replace('_', " "),
            });
        }
        tools
    }

    fn run(
        &mut self,
        request: u32,
        device: String,
        kind: String,
        args: String,
        file: Option<Upload>,
    ) -> Option<H> {
        let mut pending_format = None;
        let recipient = self.live(&device).and_then(|(mirror, _)| {
            let recipient = &mirror.screen.recipient;
            let allowed = match &file {
                Some(upload) => upload.recipient == *recipient && kind == INSTALL,
                None if kind == FLOW && mirror.shape.is_none() => {
                    pending_format = Some(mirror.screen.format_ready());
                    true
                }
                None => mirror.shape.is_some() && kind != INSTALL,
            };
            allowed.then(|| recipient.clone())
        });
        let Some(recipient) = recipient else {
            return Some(reply(request, failed("Open the current device screen.")));
        };
        if self.jobs.contains_key(&request) || self.jobs.values().any(|j| j.device == device) {
            return Some(reply(
                request,
                failed("Open this device and wait for its current operation."),
            ));
        }
        let host = self.site.host.clone();
        let cancel = self.stop.child_token();
        self.jobs.insert(
            request,
            Job {
                device: device.clone(),
                kind: kind.clone(),
                cancel: cancel.clone(),
            },
        );
        self.tasks.spawn(async move {
            if let Some(mut ready) = pending_format {
                let resumed = tokio::select! {
                    _ = cancel.cancelled() => false,
                    result = tokio::time::timeout(Duration::from_secs(10), ready.wait_for(|value| *value)) =>
                        matches!(result, Ok(Ok(_))),
                };
                if !resumed || cancel.is_cancelled() {
                    return (request, failed("The screen stopped during resize."));
                }
            }
            let call = execute(host, device, kind, args, file, cancel);
            let answer = tether_core::device::with_registration(
                &recipient.id,
                &recipient.registration,
                call,
            )
            .await;
            (request, answer)
        });
        None
    }

    pub async fn receive(&mut self, message: C) -> Option<Option<H>> {
        self.touches.finish_lifts().await;
        let (message, selected) = match message {
            C::CallTool {
                request_id,
                device_id,
                tool,
                arguments_json,
            } if tool == "flow_boot" => {
                let Some(registration) =
                    serde_json::from_str::<HashMap<String, String>>(&arguments_json)
                        .ok()
                        .filter(|args| args.len() == 1)
                        .and_then(|mut args| args.remove("registration"))
                else {
                    return Some(Some(reply(request_id, failed("Choose the device again."))));
                };
                (
                    C::Boot {
                        request_id,
                        device_id,
                    },
                    Some(registration),
                )
            }
            other => (other, None),
        };
        let boot = matches!(message, C::Boot { .. });
        let out = match message {
            C::Goodbye { .. } => return None,
            C::SubscribeDevices => {
                let devices = self.devices().await;
                Some(self.inventory(devices))
            }
            C::Ping {
                nonce,
                client_time_us,
            } => Some(H::Pong {
                nonce,
                client_time_us,
                host_time_us: self.started.elapsed().as_micros() as u64,
            }),
            C::ListTools { request_id } => Some(reply(
                request_id,
                ReplyResult::Tools {
                    tools: self.tools(),
                },
            )),
            C::StartStream {
                request_id,
                request,
            } => {
                let stream = self.next_id;
                self.next_id = stream.checked_add(1)?;
                let host = self.site.devices.get(&request.device_id)?;
                if let Some(mut mirror) = Mirror::open(
                    host,
                    request,
                    request_id,
                    stream,
                    self.video.clone(),
                    self.stop.clone(),
                    self.started,
                )
                .await
                {
                    let id = mirror.screen.recipient.id.clone();
                    if let Some(old) = self
                        .mirrors
                        .iter()
                        .find(|(_, old)| old.screen.recipient.id == id)
                        .map(|(key, _)| *key)
                        && let Some(previous) = self.mirrors.remove(&old)
                    {
                        self.touches.cancel(&id);
                        if !mirror.screen.resize_from(&previous.screen) {
                            self.cancel(&id);
                        }
                    }
                    self.mirrors.insert(stream, mirror);
                    None
                } else {
                    Some(reply(
                        request_id,
                        failed("Start the emulator and choose Auto or MJPEG."),
                    ))
                }
            }
            C::RequestKeyframe { stream_id } => {
                if let Some(m) = self.mirrors.get(&stream_id) {
                    m.stream.keyframe();
                }
                None
            }
            C::StopStream { stream_id } => {
                if let Some(m) = self.mirrors.remove(&stream_id) {
                    self.cancel(&m.screen.recipient.id);
                }
                None
            }
            C::Boot {
                request_id,
                device_id,
            }
            | C::Shutdown {
                request_id,
                device_id,
            } => {
                let host = self.site.devices.get(&device_id)?.clone();
                if let Some(token) = &selected
                    && (token.is_empty()
                        || !host.registered_device().is_some_and(|(row, registration)| {
                            row.id == device_id
                                && row.state == model::DeviceState::Shutdown
                                && *token == registration
                        }))
                {
                    Some(reply(request_id, failed("Choose the device again.")))
                } else if self.jobs.contains_key(&request_id)
                    || self.jobs.values().any(|j| j.device == device_id)
                {
                    Some(reply(request_id, failed("This device is busy.")))
                } else {
                    self.cancel(&device_id);
                    self.mirrors
                        .retain(|_, m| m.screen.recipient.id != device_id);
                    self.jobs.insert(
                        request_id,
                        Job {
                            device: device_id.clone(),
                            kind: "power".into(),
                            cancel: self.stop.child_token(),
                        },
                    );
                    self.tasks.spawn(async move {
                        let ok = if let Some(token) = selected {
                            host.start_selected(&device_id, Some(&token)).await.is_ok()
                        } else if boot {
                            host.boot(&device_id).await.is_ok()
                        } else {
                            host.shutdown(&device_id).await.is_ok()
                        };
                        (
                            request_id,
                            if ok {
                                ReplyResult::Done
                            } else {
                                failed("Power change failed. Check this device.")
                            },
                        )
                    });
                    None
                }
            }
            C::Touches { ref device_id, .. }
            | C::Text { ref device_id, .. }
            | C::Button { ref device_id, .. } => {
                let id = device_id.clone();
                let ok = self.input(&id, message).await.is_some();
                if !ok {
                    self.touches.cancel(&id);
                }
                (!ok).then_some(H::InputRefused {
                    device_id: id,
                    message: "Input stopped. Check the screen before continuing.".into(),
                })
            }
            C::CallTool {
                request_id,
                device_id,
                tool,
                arguments_json,
            } => {
                if tool == "flow_cancel" {
                    let original = serde_json::from_str::<serde_json::Value>(&arguments_json)
                        .ok()?["requestId"]
                        .as_u64()?;
                    if let Some(job) = self.jobs.get(&u32::try_from(original).ok()?)
                        && job.device == device_id
                        && job.kind == FLOW
                    {
                        job.cancel.cancel();
                    }
                    Some(reply(request_id, ReplyResult::Done))
                } else if tool == FLOW || ALLOWED.contains(&tool.as_str()) {
                    self.run(request_id, device_id, tool, arguments_json, None)
                } else {
                    Some(reply(request_id, failed("This tool is unavailable.")))
                }
            }
            C::AppUploadChunk {
                request_id,
                device_id,
                file_name,
                offset,
                total_bytes,
                data,
            } => {
                let recipient = self
                    .live(&device_id)
                    .filter(|_| {
                        !self.jobs.contains_key(&request_id)
                            && !self.jobs.values().any(|job| job.device == device_id)
                    })
                    .map(|(mirror, _)| mirror.screen.recipient.clone());
                let Some(recipient) = recipient else {
                    self.upload = None;
                    return Some(Some(reply(
                        request_id,
                        failed("Open the receiving emulator and wait for its current operation."),
                    )));
                };
                match Upload::append(
                    &mut self.upload,
                    &self.site.scratch,
                    &recipient,
                    file_name,
                    total_bytes,
                    offset,
                    data,
                ) {
                    Err(()) => {
                        self.upload = None;
                        Some(reply(
                            request_id,
                            failed("Choose one complete APK for this emulator."),
                        ))
                    }
                    Ok(None) => Some(reply(request_id, ReplyResult::Done)),
                    Ok(Some(file)) => self.run(
                        request_id,
                        device_id,
                        INSTALL.into(),
                        String::new(),
                        Some(file),
                    ),
                }
            }
            C::CancelAppUpload { device_id } => {
                if self
                    .upload
                    .as_ref()
                    .is_some_and(|u| u.recipient.id == device_id)
                {
                    self.upload = None;
                }
                for job in self
                    .jobs
                    .values()
                    .filter(|j| j.device == device_id && j.kind == INSTALL)
                {
                    job.cancel.cancel();
                }
                None
            }
            C::Screenshot { request_id, .. }
            | C::SetOrientation { request_id, .. }
            | C::MediaUploadChunk { request_id, .. }
            | C::SetPosture { request_id, .. } => {
                Some(reply(request_id, failed("Unavailable on this host.")))
            }
            _ => None,
        };
        Some(out)
    }

    async fn input(&mut self, id: &str, message: C) -> Option<()> {
        let (mirror, session) = self.live(id)?;
        let shape = mirror.shape?;
        match message {
            C::Touches { touches, .. } => {
                let points = video::points(shape, &touches)?;
                self.touches.send(id, session, &points).await
            }
            C::Text { text, .. } if text.len() <= 64 * 1024 => session.type_text(&text).await.ok(),
            C::Button { button, .. } => session
                .press_button(match button {
                    HardwareButton::Home => model::HardwareButton::Home,
                    HardwareButton::Lock => model::HardwareButton::Lock,
                    HardwareButton::VolumeUp => model::HardwareButton::VolumeUp,
                    HardwareButton::VolumeDown => model::HardwareButton::VolumeDown,
                    HardwareButton::AppSwitcher => model::HardwareButton::AppSwitcher,
                    HardwareButton::Siri => return None,
                })
                .await
                .ok(),
            _ => None,
        }
    }
}

async fn execute(
    host: Arc<ToolHost>,
    device: String,
    kind: String,
    args: String,
    file: Option<Upload>,
    cancel: CancellationToken,
) -> ReplyResult {
    let client = AgentClient::new("Paired browser");
    if let Some(file) = file {
        let Ok(file) = tokio::task::spawn_blocking(move || {
            tether_device_agent::android_package_id(file.path()).map(|_| file)
        })
        .await
        else {
            return failed("Could not read this APK.");
        };
        let Ok(file) = file else {
            return failed("Choose an APK with one valid app ID.");
        };
        let Some(path) = file.path().to_str() else {
            return failed("Cannot stage this APK.");
        };
        if cancel.is_cancelled() {
            return failed("Install stopped.");
        }
        return match RemoteTools::new(host)
            .install_uploaded_app(client, &device, path, Duration::from_secs(180), cancel)
            .await
        {
            Ok(out) if !out.is_error => ReplyResult::Done,
            _ => failed("Install was refused or failed. Check the device and host approval."),
        };
    }
    let output = if kind == FLOW {
        let grant = cancel.clone();
        tether_core::flow::browser::replay(host, client, device, args, cancel, move || {
            !grant.is_cancelled()
        })
        .await
    } else {
        RemoteTools::new(host)
            .call(
                client,
                &device,
                &kind,
                &args,
                Duration::from_secs(60),
                cancel,
            )
            .await
    };
    match output {
        Ok(out) => tool(out),
        Err(_) => failed("The tool was refused or stopped. Check the device."),
    }
}
