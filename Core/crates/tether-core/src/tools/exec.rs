//! Runs validated tool calls against the registry's devices.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Local, SecondsFormat, Utc};

use super::call::{
    ActionObservation, FillField, Motion, ReportChoice, ScreenRequest, ScrollDirection,
    SettleOptions, TapTarget, ToolCall, last_component,
};
use super::look::{self, Look};
use super::navigation::{self, NavigationCall};
use super::session::unless_cancelled;
use super::{Content, Tool, ToolFailure, ToolHost, ToolOutput, reach, settle};
use crate::accessibility::voiceover;
use crate::ax_refs::{self, RefError, SnapshotFilter};
use crate::build::{BuildEvent, BuildRequest, install_and_launch};
use crate::crash;
use crate::device::{DeviceSession, ReplacementTarget, TypingRoute, current_cancellation, pause};
use crate::keyboard::{HardwareText, KeyboardLayout};
use crate::model::*;
use crate::ui::{self, ElementQuery, format};
use crate::upright::UprightSession;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy)]
pub struct Gesture {
    pub start: Point,
    pub end: Option<Point>,
}

tokio::task_local! {
    static GESTURE: Cell<Option<Gesture>>;
}

pub async fn observe_gesture<Call: Future>(call: Call) -> (Call::Output, Option<Gesture>) {
    GESTURE
        .scope(Cell::new(None), async {
            (call.await, GESTURE.with(Cell::get))
        })
        .await
}

fn delivered(start: Point, end: Option<Point>) {
    let _ = GESTURE.try_with(|slot| slot.set(Some(Gesture { start, end })));
}

/// Told about a long call's progress, e.g. a build moving to its next step.
pub type Progress<'a> = &'a (dyn Fn(String) + Send + Sync);

/// Raw crash reports are cut here.
pub const RAW_REPORT_LIMIT: usize = 64 * 1024;

/// `read_logs` returns at most this many bytes of text, and no line is longer than
/// `LOG_LINE_LIMIT` characters.
pub const LOG_OUTPUT_LIMIT: usize = 64 * 1024;
pub const LOG_LINE_LIMIT: usize = 1000;

/// The point a ref is touched at, from `Executor::resolve_ref`.
struct RefTouch {
    point: Point,
    /// Whether hit tests confirmed the point.
    verified: bool,
    /// How to name the element in the result.
    name: String,
    note: String,
    /// The element as the read that confirmed it had it.
    element: UiElement,
    /// The same read showed keyboard focus on this field alone.
    focused: bool,
}

struct FillTarget {
    point: Point,
    name: String,
    needs_clear: bool,
    secret: bool,
    focused: Option<UiElement>,
}

/// Whoever holds a device for the agents, asked again partway through a call that has a long
/// phase before its input or its answer: a person may take the device from the agents meanwhile,
/// with Take Control. See `CallContext::check`.
#[async_trait::async_trait]
pub(super) trait HolderCheck: Send + Sync {
    /// Whether the device with `device_id` is still the agents' to use. The inner `Err` is the
    /// holder's sentence for the agent.
    async fn ask_again(&self, device_id: &str) -> Result<Result<(), String>, ToolFailure>;
}

/// How long a call may have waited before a screen it read is handed back without asking the
/// device's holder again: a person could have taken the device during a longer wait.
pub(super) const ASK_BEFORE_A_LATE_SCREEN: Duration = Duration::from_secs(1);

/// A long gesture can keep sending touches between a person's takeover and the next check.
const GESTURE_ASK_INTERVAL: Duration = Duration::from_millis(250);

/// Per-call facts for the enclosing batch or command run. Retain the input separately from
/// anything learned afterwards, even when the observation fails. Never parse a rendered result
/// to decide what can be shown after takeover.
#[derive(Default)]
pub(super) struct CallReport {
    /// What the call sent so far, as a receipt that names nothing read from the screen.
    sent: std::sync::Mutex<Option<String>>,
    /// Which of a fill's fields, counted from 0, are known to take no secret: a caller may repeat
    /// what was typed into these only. `type_text` has the one field 0.
    plain_fields: std::sync::Mutex<std::collections::BTreeSet<usize>>,
    pub(super) before_input: OnceLock<String>,
    pub(super) withheld: OnceLock<String>,
    /// The sentence that ended the call when the device's holder refused it or its start partway,
    /// or when the agents' session ended while it started something, after which nothing more was
    /// read: a fact of the call, never read off its message, which can repeat text the agent chose
    /// (what a fill typed, say).
    refused: OnceLock<String>,
    /// How much people had used the device when the call opened it, before it read the screen.
    pub(super) person_input: OnceLock<u64>,
    /// When the call went to the device, right after the holder's last ask before it.
    pub(super) dispatched: OnceLock<tokio::time::Instant>,
}

impl CallReport {
    fn takes_plain_text(&self, field: usize) {
        self.plain_fields
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(field);
    }

    /// Whether the text typed into this field may be repeated. Not when the call ended before it
    /// found out what kind of field it is.
    pub(super) fn may_repeat_text(&self, field: usize) -> bool {
        self.plain_fields
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&field)
    }

    pub(super) fn action(&self) -> Option<String> {
        self.sent_now().clone()
    }

    fn sent_now(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.sent.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The call's receipt, unless it has one already: a one-step action's own words.
    pub(super) fn sent_once(&self, receipt: String) {
        self.sent_now().get_or_insert(receipt);
    }

    /// A successful request may be followed by a readback the caller can no longer see.
    /// Keep delivery separate, with one report for each call or batch attempt.
    pub(super) fn sent_on_success(&self, tool: Tool) {
        let receipt = match tool {
            Tool::SetDeviceSetting => "Sent the device setting.",
            Tool::SetLocation | Tool::ClearLocation | Tool::PlayRoute => {
                "Sent the location request."
            }
            Tool::OpenUrl => "Sent the request to open a URL.",
            Tool::BootDevice => "Sent the boot request.",
            Tool::ShutdownDevice => "Sent the shutdown request.",
            Tool::RestartDevice => "Sent the restart request.",
            Tool::EraseDevice | Tool::EraseSimulator => "Sent the erase request.",
            // These calls confirm a request on every successful return. Use only its
            // public tool name. The result can contain text, paths or other device data.
            // Tools which can succeed without sending anything record delivery themselves.
            Tool::LoadEmulatorSnapshot
            | Tool::SaveEmulatorSnapshot
            | Tool::DeleteEmulatorSnapshot
            | Tool::WipeEmulatorData
            | Tool::CloneSimulator
            | Tool::DuplicateEmulator
            | Tool::SetAppPermission
            | Tool::ResetKeychain
            | Tool::SendPushNotification
            | Tool::SetStatusBar
            | Tool::ClearStatusBar
            | Tool::PasteText
            | Tool::SetClipboard
            | Tool::CopySelection
            | Tool::AddMedia
            | Tool::SimulateMemoryWarning
            | Tool::SetCaDebug
            | Tool::WriteAppFile
            | Tool::EvaluateWebviewJs
            | Tool::LookinModifyView
            | Tool::SetUpDeviceControl
            | Tool::RemoveDeviceControl
            | Tool::UnpairDevice
            | Tool::ImportContacts
            | Tool::ClearContacts
            | Tool::ClearPhotos
            | Tool::ClearNotifications
            | Tool::SetRadio
            | Tool::SetTimeZone
            | Tool::SimulateBiometric
            | Tool::IncomingCall
            | Tool::IncomingSms
            | Tool::SimulateMedia
            | Tool::SplitView
            | Tool::SetCameraFeed
            | Tool::StartRecording
            | Tool::StopRecording => {
                return self.sent_once(format!("Sent the {} request.", tool.name()));
            }
            _ => return,
        };
        self.sent_once(receipt.into());
    }

    /// The call's receipt so far, replacing the last: an edit of several parts (fields, the text
    /// and then Return) keeps what it sent even when a later part fails or is withheld.
    pub(super) fn sent_so_far(&self, receipt: String) {
        *self.sent_now() = Some(receipt);
    }

    /// Records that the device's holder refused the call with `sentence`, and returns the
    /// failure that ends it.
    pub(super) fn refuse(&self, sentence: String) -> String {
        let _ = self.refused.set(sentence.clone());
        sentence
    }

    /// Whether the call ended on the holder's own refusal (see [`CallReport::refuse`]), before
    /// its first input or partway: nothing was read after it, so its failure may go back as it
    /// is.
    pub(super) fn refused(&self) -> bool {
        self.refused.get().is_some() || self.before_input.get().is_some()
    }
}

pub struct Executor<'a> {
    pub host: &'a ToolHost,
    pub virtual_lease: Option<&'a dyn crate::device_holds::DeviceHolds>,
    /// Asked again after targeting and before publishing late reads.
    pub(super) holder: &'a dyn HolderCheck,
    pub(super) report: &'a CallReport,
    pub(super) began: tokio::time::Instant,
    /// The connection making the call (see [`crate::temporary`]).
    pub owner: crate::temporary::Owner,
    /// Whose refs the call reads and uses (see [`ax_refs::RefOwner`]).
    pub(super) refs: &'a ax_refs::RefOwner,
    /// How much people had used the device when the caller last saw its screen; `None` when it
    /// never did, or when nobody else can use the device meanwhile.
    pub(super) last_look: Option<u64>,
    /// Whether `read_app_file` hands the file back instead of saving it on this Mac.
    pub returns_app_files: bool,
    /// The hold's file of a lease operation ([`super::lease_operation`]), if this is one.
    pub lease_file: Option<&'a super::lease_operation::LeaseFile>,
    /// Network requests, log entries and crash reports are limited to this session (see
    /// [`super::ToolSession::show_session_since`]).
    pub session_since: Option<std::time::SystemTime>,
    pub(super) remote_work: Option<&'a super::remote::RemoteWork>,
    /// The session that admitted an agent's start or stop, before any wait. The remote
    /// control looks after a paired browser's work itself.
    pub work: Option<&'a Arc<dyn crate::device_holds::WorkPermit>>,
}

impl Executor<'_> {
    /// `holds_turn` is true when the caller already holds the device's lock (a batch), so the
    /// executor must not take it again.
    pub async fn execute(
        &self,
        parsed: &super::call::ParsedCall,
        device: Option<&DeviceDescriptor>,
        holds_turn: bool,
        progress: Progress<'_>,
    ) -> Result<ToolOutput, ToolFailure> {
        let call = &parsed.call;
        let observation = parsed.observation.as_deref();
        // The holder was last asked just before this call, so a wait is timed from here.
        let began = self.began;
        match call {
            ToolCall::ListDevices { booted_only, json } => {
                return Ok(self.list_devices(*booted_only, *json).await);
            }
            ToolCall::ListSchemes { project } => {
                let schemes = self
                    .host
                    .builder
                    .schemes(project)
                    .await
                    .map_err(|f| ToolFailure::Failed(f.report()))?;
                if schemes.is_empty() {
                    return Ok(ToolOutput::text(format!(
                        "{} has no schemes.",
                        last_component(&project.to_string_lossy())
                    )));
                }
                return Ok(ToolOutput::text(schemes.join("\n")));
            }
            ToolCall::BootDevice { cold } => {
                return boot(self.host, require(device)?, *cold).await;
            }
            ToolCall::ShutdownDevice => {
                let device = require(device)?;
                self.host.registry.shutdown(&device.id).await?;
                self.retire_refs(&device.id);
                return Ok(ToolOutput::text(format!("Shut down {}.", device.name))
                    .with_summary(format!("Shut down {}", device.name)));
            }
            ToolCall::ReleaseDevice => {
                let device = require(device)?;
                let Some(holds) = &self.host.holds else {
                    return Err(ToolFailure::Failed(
                        "This Mac does not keep one person per device, so there is nothing to release."
                            .into(),
                    ));
                };
                let text = if self
                    .host
                    .agent_owners
                    .release(&device.id, holds.as_ref())
                    .await
                {
                    format!(
                        "Released {}. The next session must wait for cleanup.",
                        device.name
                    )
                } else {
                    format!("The agents did not hold {}; nothing changed.", device.name)
                };
                return Ok(ToolOutput::text(text).with_summary(format!("Release {}", device.name)));
            }
            ToolCall::RequestUser { .. }
            | ToolCall::Unlock(_)
            | ToolCall::Review(_)
            | ToolCall::Batch { .. }
            | ToolCall::RunSteps { .. }
            | ToolCall::RunOnDevices { .. }
            | ToolCall::RunGoal { .. }
            | ToolCall::RestartDevice { .. }
            | ToolCall::EraseDevice => {
                return Err(ToolFailure::Failed("This tool runs in the session.".into()));
            }
            ToolCall::Simulators(call) => {
                let output = super::simulators::run(self, device, call, parsed).await?;
                if let super::simulators::SimulatorsCall::Erase = call {
                    self.retire_refs(&require(device)?.id);
                }
                return Ok(output);
            }
            ToolCall::Snapshots(call) => {
                let device = require(device)?;
                super::snapshots::refuse_unless_running_emulator(device)?;
                let session = self.host.registry.session(&device.id).await?;
                self.before_input(&device.id).await?;
                let output = super::snapshots::run(session.as_ref(), device, call).await?;
                if let super::snapshots::SnapshotsCall::Load { .. } = call {
                    // The screen is another one now: element refs from before mean nothing.
                    self.retire_refs(&device.id);
                }
                return Ok(output);
            }
            ToolCall::Navigation(NavigationCall::Rotate(target, timeout)) => {
                // The device's own session: the upright one would hide how it is held.
                let device = require(device)?;
                let session = self.host.registry.session(&device.id).await?;
                return super::navigation::rotate(
                    session.as_ref(),
                    device,
                    *target,
                    *timeout,
                    async || self.before_input(&device.id).await,
                    || self.report.sent_once("Sent a rotation request.".into()),
                )
                .await;
            }
            ToolCall::AppFiles(call) => {
                let device = require(device)?;
                return super::app_files::run(self, device, call).await;
            }
            ToolCall::Window(call) => {
                // The window, not the device: no session is opened.
                return super::window::run(self.host, require(device)?, call).await;
            }
            ToolCall::Tether(call) => {
                // Tether itself, not a device: no session is opened.
                return super::tether_app::run(self.host, call).await;
            }
            ToolCall::Control(call) => {
                // The host replaces the device's session itself.
                let device = require(device)?;
                self.before_input(&device.id).await?;
                let browser = *self.refs == ax_refs::RefOwner::Person;
                return super::device_control::run(self.host, device, call, browser).await;
            }
            ToolCall::ManageBrowser(action) => {
                let browser = self.host.browser.as_ref().ok_or_else(|| {
                    ToolFailure::Failed("Browser management requires tether serve.".into())
                })?;
                let result = browser
                    .manage_clients(action.clone())
                    .await
                    .map_err(ToolFailure::Failed)?;
                return Ok(ToolOutput::text(result).with_summary(action.summary()));
            }
            ToolCall::Browser(call) => {
                return super::browser::run(self.host, call).await;
            }
            ToolCall::Lookin(call) => {
                return super::lookin::run(self, require(device)?, call).await;
            }
            ToolCall::BuildHistory(call) => {
                return super::build_history::run(self.host, call).await;
            }
            ToolCall::Alert(call) => {
                let device = require(device)?;
                return super::alert::run(
                    self.host,
                    device,
                    call,
                    async || self.before_input(&device.id).await,
                    || self.report.sent_once("Tapped an alert button.".into()),
                )
                .await;
            }
            ToolCall::Web(call) => {
                let device = require(device)?;
                self.before_input(&device.id).await?;
                if let super::webview::WebCall::Element { .. } = call
                    && let Ok(session) = self.host.registry.session(&device.id).await
                {
                    self.note_person_input(session.as_ref());
                }
                return super::webview::run(self.host, device, call).await;
            }
            ToolCall::Buffer(call) => {
                return super::buffer::run(
                    self.host,
                    require(device)?,
                    call,
                    self.report,
                    self.work,
                )
                .await;
            }
            ToolCall::Network(call) => {
                return super::network::run(
                    self.host,
                    require(device)?,
                    call,
                    self.session_since,
                    self.remote_work,
                    self.report,
                    self.work,
                )
                .await;
            }
            ToolCall::Accessibility(call) => {
                let device = require(device)?;
                return super::accessibility::run(
                    self.host,
                    device,
                    call,
                    async || self.before_input(&device.id).await,
                    async || self.may_show_screen(&device.id, began).await,
                )
                .await;
            }
            _ => {}
        }

        let device = require(device)?;
        if matches!(
            call,
            ToolCall::DescribeUi {
                keyboard_only: true,
                ..
            }
        ) {
            let native = self.host.registry.session(&device.id).await?;
            let read =
                unless_cancelled(super::navigation::keyboard_geometry(native, device)).await?;
            return self.screen_result(&device.id, true, read).await;
        }
        // Opening the session can wait for a backend. On a turned display without dimensions,
        // even a tap by coordinates first reads the UI tree to map its point. Check the holder
        // after either wait, without adding a round trip for a session ready on the first poll.
        let mut setup = std::pin::pin!(async {
            let native = self.host.registry.session(&device.id).await?;
            Ok::<_, ToolFailure>(UprightSession::wrap(native).await)
        });
        let mut waited = false;
        let session = std::future::poll_fn(|cx| {
            let result = setup.as_mut().poll(cx);
            waited |= result.is_pending();
            result
        })
        .await?;
        if parsed.tool.is_serialized() && (waited || began.elapsed() >= ASK_BEFORE_A_LATE_SCREEN) {
            self.before_input(&device.id).await?;
        }
        let session = session.as_ref();
        self.note_person_input(session);
        if call.lands_a_touch() {
            session.prepare_for_input();
        }
        let mut probe = None;
        let mut after = None;
        let output = match call {
            ToolCall::Settings(call) => super::settings::run(session, device, call, self).await,
            ToolCall::AppActions(call) => super::app_actions::run(session, device, call).await,
            ToolCall::Navigation(call) => {
                super::navigation::run(
                    session,
                    device,
                    call,
                    async || self.before_input(&device.id).await,
                    |receipt| self.report.sent_once(receipt.into()),
                )
                .await
            }
            ToolCall::SimulatorControls(call) => {
                if let Some(file) = self.lease_file
                    && device.platform == DevicePlatform::Android
                    && std::fs::metadata(&file.path).is_ok_and(|metadata| {
                        metadata.len() > super::lease_operation::ANDROID_COPY_BYTES
                    })
                {
                    return Err(ToolFailure::Failed(
                        super::lease_operation::ANDROID_COPY_LIMIT.into(),
                    ));
                }
                call.run(session).await
            }
            ToolCall::Clipboard(call) => call.run(session).await,
            ToolCall::Utility(call) => call.run(session, device).await,
            ToolCall::EmulatorEvents(call) => call.run(session).await,
            ToolCall::Camera(call) => super::camera::run(session, device, call).await,
            ToolCall::UserDefaults(call) => {
                super::user_defaults::run(session, device, call, self).await
            }
            ToolCall::Language(call) => super::language::run(session, device, call, self).await,
            ToolCall::Screenshot { resolution, jpeg } => {
                let format = if *jpeg {
                    ImageFormat::Jpeg { quality: 0.8 }
                } else {
                    ImageFormat::Png
                };
                let read = screenshot(session, format, *resolution).await;
                self.screen_result(&device.id, false, read).await
            }
            ToolCall::SaveScreenshot { path } => {
                self.save_screenshot(session, device, path.as_deref()).await
            }
            ToolCall::WatchFrame(call) => {
                let read = super::watch::run(session, call).await;
                self.screen_result(&device.id, true, read).await
            }
            ToolCall::DescribeUi {
                reach,
                keyboard_only: _,
                interactive_only,
                refs,
                include_offscreen,
                reading_order,
                json,
            } => {
                let read = unless_cancelled(session.ui_tree()).await?;
                if let Err(sentence) = self.may_show_screen(&device.id, began).await? {
                    return Ok(withheld(*json, None, Withheld::Screen, &sentence));
                }
                let tree = read?;
                if let Some(targets) = reach {
                    let limit = Duration::from_millis(15_000 + 300 * targets.len() as u64);
                    let read = tokio::time::timeout(limit, reach::inspect(session, &tree, targets))
                        .await
                        .unwrap_or_else(|_| {
                            Err(ToolFailure::Failed("Touch inspection timed out.".into()))
                        });
                    return self.screen_result(&device.id, *json, read).await;
                }
                let text = if *reading_order {
                    let reader = if device.platform == DevicePlatform::Android {
                        "TalkBack"
                    } else {
                        "VoiceOver"
                    };
                    if *json {
                        voiceover::describe_json(&tree, reader)
                    } else {
                        voiceover::describe(&tree, reader)
                    }
                } else if *refs {
                    let snapshot = ax_refs::lock(&self.host.ax_refs, self.refs).snapshot(
                        &device.id,
                        tree,
                        SnapshotFilter {
                            include_offscreen: *include_offscreen,
                            interactive_only: *interactive_only,
                        },
                    );
                    if *json {
                        serde_json::json!(snapshot).to_string()
                    } else {
                        snapshot.text()
                    }
                } else if *json {
                    ui::describe_json(&tree, *interactive_only)
                } else {
                    ui::describe(&tree, *interactive_only)
                };
                Ok(ToolOutput::text(text))
            }
            ToolCall::Settle(options) => {
                let result = settle::run(
                    self.host,
                    self.refs,
                    &device.id,
                    session,
                    options.timeout_ms,
                    options.allow_changing_text,
                )
                .await?;
                if let Err(sentence) = self.may_show_screen(&device.id, began).await? {
                    return Ok(withheld(options.json, None, Withheld::Screen, &sentence));
                }
                Ok(ToolOutput::text(result.render(options.json, None)))
            }
            ToolCall::Tap { target, settle } => {
                let (point, at, note, check) = match target {
                    super::call::TapRequest::Direct(t) => {
                        if let Some(request) = observation {
                            probe =
                                super::tap::Probe::prepare(self.host, self.refs, session, request)
                                    .await?;
                        }
                        let proof =
                            super::tap::known_button(self.host, self.refs, session, t).await?;
                        self.resolve(session, &device.id, t, proof).await?
                    }
                    super::call::TapRequest::Checked {
                        reference,
                        expected,
                    } => {
                        let found = self
                            .resolve_ref(session, &device.id, reference, None, Some(*expected))
                            .await?;
                        self.before_input(&device.id).await?;
                        (
                            found.point,
                            format::point(found.point),
                            found.note,
                            Self::receipt(found.point, found.verified),
                        )
                    }
                    super::call::TapRequest::Intent(intent) => {
                        let (point, at, note, verified) =
                            super::routing::resolve(session, intent, self.virtual_lease.is_none())
                                .await?;
                        self.before_input(&device.id).await?;
                        let check = Self::receipt(point, verified);
                        (point, at, note, check)
                    }
                };
                session.tap(point).await?;
                delivered(point, None);
                self.gesture_result(
                    session,
                    &device.id,
                    began,
                    *settle,
                    settled_screen(observation),
                    format!("{check}Tapped {at}.{note}"),
                    format!("Tap {at}"),
                )
                .await
            }
            ToolCall::DoubleTap { target, settle } => {
                let (point, at, note, check) =
                    self.resolve(session, &device.id, target, None).await?;
                session.double_tap(point).await?;
                delivered(point, None);
                self.gesture_result(
                    session,
                    &device.id,
                    began,
                    *settle,
                    settled_screen(observation),
                    format!("{check}Double-tapped {at}.{note}"),
                    format!("Double tap {at}"),
                )
                .await
            }
            ToolCall::LongPress {
                target,
                duration_ms,
                settle,
            } => {
                let (point, at, note, check) =
                    self.resolve(session, &device.id, target, None).await?;
                let length = Duration::from_millis(*duration_ms);
                let output = self
                    .run_gesture(
                        parsed,
                        &device.id,
                        length,
                        session.long_press(point, length),
                        format!("{check}Long-pressed {at} for {duration_ms} ms.{note}"),
                        || format!("Started a long press on {at}"),
                    )
                    .await?;
                if output.is_error {
                    return Ok(output);
                }
                delivered(point, None);
                self.gesture_result(
                    session,
                    &device.id,
                    began,
                    *settle,
                    settled_screen(observation),
                    output.joined_text(),
                    format!("Long press {at}"),
                )
                .await
            }
            ToolCall::Swipe {
                motion,
                duration_ms,
            } => {
                let duration = Duration::from_millis(*duration_ms);
                match motion {
                    Motion::Line(from, to) => {
                        let route =
                            format!("from {} to {}", format::point(*from), format::point(*to));
                        let output = self
                            .run_gesture(
                                parsed,
                                &device.id,
                                duration,
                                session.swipe(*from, *to, duration),
                                format!("Swiped {route} in {duration_ms} ms."),
                                || format!("Started a swipe {route} over {duration_ms} ms"),
                            )
                            .await?;
                        if !output.is_error {
                            delivered(*from, Some(*to));
                        }
                        Ok(output)
                    }
                    Motion::Path(points) => {
                        // A path with corners needs time: a device follows the finger once a
                        // frame, and a corner passed between two frames is cut.
                        let duration = duration.max(crate::device::stroke_min_duration(points));
                        let duration_ms = duration.as_millis();
                        let route = format!(
                            "along a {}-point path from {}",
                            points.len(),
                            format::point(motion.start())
                        );
                        self.run_gesture(
                            parsed,
                            &device.id,
                            duration,
                            session.stroke(points, duration),
                            format!(
                                "Swiped {route} to {} in {duration_ms} ms.",
                                format::point(motion.end())
                            ),
                            || format!("Started a swipe {route} over {duration_ms} ms"),
                        )
                        .await
                    }
                }
            }
            ToolCall::DragElements {
                from,
                to,
                hold_ms,
                duration_ms,
            } => {
                self.drag_elements(
                    session,
                    &device.id,
                    [from, to],
                    *hold_ms,
                    *duration_ms,
                    parsed,
                )
                .await
            }
            ToolCall::AssertUi { query, predicate } => {
                let read = super::targeting::assert_ui(session, query, predicate).await;
                self.screen_result(&device.id, false, read).await
            }
            ToolCall::SetPickerValue {
                target,
                value,
                next,
                max_steps,
            } => {
                if device.kind != DeviceKind::Simulator
                    || !matches!(
                        device.platform,
                        DevicePlatform::Ios | DevicePlatform::IpadOs
                    )
                {
                    return Err(ToolFailure::Failed(
                        "set_picker_value requires an iOS Simulator.".into(),
                    ));
                }
                let (result, tree) = self
                    .set_picker_value(session, parsed, target, value, *next, *max_steps)
                    .await?;
                after = tree;
                Ok(result)
            }
            ToolCall::SetSlider { target, value } => {
                self.set_slider(session, &device.id, target, *value, parsed)
                    .await
            }
            ToolCall::Drag {
                motion,
                hold_ms,
                duration_ms,
            } => {
                let path = match motion {
                    Motion::Line(from, to) => vec![*from, *to],
                    Motion::Path(points) => points.clone(),
                };
                let hold = Duration::from_millis(*hold_ms);
                let duration = Duration::from_millis(*duration_ms);
                let route = match motion {
                    Motion::Line(..) => format!(
                        "from {} to {}",
                        format::point(motion.start()),
                        format::point(motion.end())
                    ),
                    Motion::Path(points) => format!(
                        "along a {}-point path from {} to {}",
                        points.len(),
                        format::point(motion.start()),
                        format::point(motion.end())
                    ),
                };
                let pause = if *hold_ms == 0 {
                    String::new()
                } else {
                    format!(" after holding {hold_ms} ms")
                };
                self.run_gesture(
                    parsed,
                    &device.id,
                    hold + duration,
                    session.drag(&path, hold, duration),
                    format!("Dragged {route} in {duration_ms} ms{pause}."),
                    || format!("Started a drag from {}", format::point(motion.start())),
                )
                .await
            }
            ToolCall::Pinch {
                center,
                scale,
                duration_ms,
            } => {
                let (center, check) = match center {
                    Some(target) => {
                        let (point, _, _, check) =
                            self.resolve(session, &device.id, target, None).await?;
                        (point, check)
                    }
                    None => {
                        let size = screen_size(session).await?;
                        self.before_input(&device.id).await?;
                        (
                            Point::new(size.width / 2.0, size.height / 2.0),
                            String::new(),
                        )
                    }
                };
                let length = Duration::from_millis(*duration_ms);
                let direction = if *scale >= 1.0 { "zoom in" } else { "zoom out" };
                let output = self
                    .run_gesture(
                        parsed,
                        &device.id,
                        length,
                        session.pinch(center, *scale, length),
                        format!(
                            "{check}Pinched at {} to {direction} ×{} in {duration_ms} ms.",
                            format::point(center),
                            format::number(*scale)
                        ),
                        || format!("Started a pinch at {}", format::point(center)),
                    )
                    .await?;
                if output.is_error {
                    return Ok(output);
                }
                delivered(center, None);
                Ok(output.with_summary(format!(
                    "Pinch ×{} at {}",
                    format::number(*scale),
                    format::point(center)
                )))
            }
            ToolCall::Gesture(call) => {
                let samples = call.prepare(session).await?;
                let length = samples.last().expect("validated samples").at;
                self.before_input(&device.id).await?;
                self.run_gesture(
                    parsed,
                    &device.id,
                    length,
                    super::gesture::play(session, &samples),
                    format!("{} completed ({} ms).", call.summary(), length.as_millis()),
                    || format!("Started a gesture ({})", call.summary()),
                )
                .await
            }
            ToolCall::FoldTimeline(call) => call.run(session, self, parsed).await,
            ToolCall::Scroll {
                direction,
                distance,
                stop_before_lift,
                search,
            } => match search {
                Some(search) => {
                    let searched = self
                        .scroll_to(
                            session,
                            &device.id,
                            *direction,
                            *distance,
                            search,
                            *stop_before_lift,
                            &mut after,
                        )
                        .await;
                    // Whether the element turned up is how a search of seconds ended. An
                    // observation after a search that found it asks for itself.
                    if self.report.before_input.get().is_none()
                        && (observation.is_none() || searched.is_err())
                        && !matches!(
                            searched,
                            Err(ToolFailure::Cancelled | ToolFailure::Denied(_))
                        )
                        && let Err(sentence) = self.may_show_screen(&device.id, began).await?
                    {
                        return Ok(self.withheld_call(parsed, &sentence));
                    }
                    searched
                }
                None => {
                    let size = screen_size(session).await?;
                    self.before_input(&device.id).await?;
                    scroll(session, size, *direction, *distance, *stop_before_lift).await
                }
            },
            ToolCall::TypeText {
                text,
                submit,
                hardware: None,
                clear: true,
                typing: TypingRoute::Auto,
            } if device.kind == DeviceKind::Emulator
                && device.platform == DevicePlatform::Android =>
            {
                session.replace_text(text).await?;
                let sent = typed_receipt(true, text);
                self.report.sent_so_far(sent.to_owned());
                if *submit {
                    self.before_input(&device.id).await?;
                    press_return(session, "Replaced the focused field.").await?;
                    self.report.sent_so_far(format!("{sent} Pressed Return."));
                }
                Ok(ToolOutput::text(if *submit {
                    "Replaced the focused field and pressed Return."
                } else {
                    "Replaced the focused field."
                }))
            }
            ToolCall::TypeText {
                text,
                hardware,
                submit,
                clear,
                typing,
            } => {
                let before = session.ui_tree().await.ok();
                let automatic = *clear && *typing == TypingRoute::Auto && hardware.is_none();
                let target = self
                    .before_typing(session, &device.id, automatic.then_some(text))
                    .await?;
                type_text(
                    session,
                    before,
                    text,
                    hardware.as_ref(),
                    *typing,
                    target,
                    *submit,
                    *clear,
                    &mut after,
                    self,
                )
                .await
            }
            ToolCall::Fill { fields, submit } => {
                self.fill(session, &device.id, fields, *submit).await
            }
            ToolCall::ImeAction => {
                super::navigation::ime_action(session, device, async || {
                    self.before_input(&device.id).await
                })
                .await
            }
            ToolCall::PressKey {
                stroke,
                name,
                modifiers,
            } => {
                session.press(*stroke).await?;
                let mut keys = modifiers.clone();
                keys.push(name.clone());
                Ok(ToolOutput::text(format!("Pressed {}.", keys.join("+"))))
            }
            ToolCall::KeySequence { strokes } => {
                let receipt = |count| {
                    let noun = if count == 1 { "key" } else { "keys" };
                    format!("Pressed {count} {noun}.")
                };
                for (index, &stroke) in strokes.iter().enumerate() {
                    if current_cancellation().is_some_and(|token| token.is_cancelled()) {
                        return Err(ToolFailure::Cancelled);
                    }
                    session.press(stroke).await?;
                    self.report.sent_so_far(receipt(index + 1));
                }
                Ok(ToolOutput::text(receipt(strokes.len())))
            }
            ToolCall::PressButton {
                button,
                name,
                hold_ms,
            } => {
                let shown = name.replace('_', " ");
                match hold_ms {
                    Some(hold_ms) => {
                        session
                            .hold_button(*button, Duration::from_millis(*hold_ms))
                            .await?;
                        Ok(ToolOutput::text(format!(
                            "Held the {shown} button for {hold_ms} ms."
                        )))
                    }
                    None => {
                        session.press_button(*button).await?;
                        let simulator_volume = name.starts_with("volume")
                            && super::settings::is_ios_simulator(&session.device());
                        let note = if simulator_volume {
                            " On an iOS simulator a volume button moves the simulator's own volume by one sixteenth, on top of the Mac's volume; to mute it in one step, call set_device_setting with volume 0."
                        } else {
                            ""
                        };
                        Ok(ToolOutput::text(format!(
                            "Pressed the {shown} button.{note}"
                        )))
                    }
                }
            }
            ToolCall::RotateCrown {
                amount,
                duration_ms,
            } => {
                if !session.capabilities().contains(Capabilities::DIGITAL_CROWN) {
                    return Err(ToolFailure::Failed(
                        "This device has no Digital Crown.".into(),
                    ));
                }
                session
                    .rotate_crown(*amount, Duration::from_millis(*duration_ms))
                    .await?;
                Ok(ToolOutput::text(format!(
                    "Turned the Digital Crown by {amount} over {duration_ms} ms."
                )))
            }
            ToolCall::SystemAction { action } => {
                session.perform(*action).await?;
                Ok(ToolOutput::text(match action {
                    SystemAction::Shake => "Shook the device.".to_owned(),
                    SystemAction::ToggleMute => "Flipped the ring/silent switch.".to_owned(),
                    other => format!("Opened {}.", other.display_name()),
                }))
            }
            ToolCall::WaitFor {
                query,
                timeout_ms,
                gone,
                screen,
            } => {
                let read = async {
                    let (message, tree, timed_out) =
                        match wait_for(session, query, *timeout_ms, *gone, None).await? {
                            Waited::Met(message, tree) => (message, tree, false),
                            Waited::TimedOut { message, tree } => (message, tree, true),
                        };
                    if screen.is_none() {
                        return Ok((message, None, timed_out));
                    }
                    match look::at_rest(session, tree).await {
                        Ok(tree) => Ok((message, Some(tree), timed_out)),
                        Err(ToolFailure::Cancelled) => Err(ToolFailure::Cancelled),
                        // The wait did run out: say so even when the screen cannot be read again.
                        Err(_) if timed_out => Err(ToolFailure::Failed(message)),
                        Err(error) => Err(error),
                    }
                }
                .await;
                if let Err(ToolFailure::Cancelled) = read {
                    return Err(ToolFailure::Cancelled);
                }
                // How the wait ended is a read of the device as much as the screen is.
                if let Err(sentence) = self.may_show_screen(&device.id, began).await? {
                    return Ok(match screen {
                        Some(screen) => withheld(screen.json, None, Withheld::Screen, &sentence),
                        None => withheld(false, None, Withheld::Outcome, &sentence),
                    });
                }
                let (mut message, tree, timed_out) = read?;
                let (Some(screen), Some(tree)) = (screen, tree) else {
                    return if timed_out {
                        Err(ToolFailure::Failed(message))
                    } else {
                        Ok(ToolOutput::text(message))
                    };
                };
                if timed_out {
                    message.push_str(SCREEN_INCLUDED);
                }
                let shown = Shown {
                    snapshot: true,
                    diff: false,
                    interactive_only: screen.interactive_only,
                    json: screen.json,
                };
                let mut output =
                    self.observed(&device.id, None, Some(&message), tree, shown, timed_out);
                if timed_out {
                    output.summary = Some(message);
                }
                return Ok(output);
            }
            ToolCall::ListApps {
                include_system,
                running_only,
                json,
            } => list_apps(session, device, *include_system, *running_only, *json).await,
            ToolCall::LaunchApp {
                bundle_id,
                name,
                arguments,
                android_extras,
                environment,
                terminate_running,
                overrides,
                wait,
            } => {
                if !environment.is_empty() && device.kind != DeviceKind::Simulator {
                    return Err(ToolFailure::Failed(format!(
                        "launch_app's environment works on simulators only, and {} is not one. Launch without it, or pass what the app needs as arguments.",
                        device.name
                    )));
                }
                let (bundle_id, shown) = match (bundle_id, name) {
                    (Some(bundle_id), _) => (bundle_id.clone(), bundle_id.clone()),
                    (None, Some(name)) => {
                        let app = find_app_named(session, name).await?;
                        let shown = format!("{} ({})", app.name, app.bundle_id);
                        (app.bundle_id, shown)
                    }
                    (None, None) => {
                        return Err(ToolFailure::Invalid(
                            "launch_app: give \"bundle_id\" or \"name\" of the app.".into(),
                        ));
                    }
                };
                let extras =
                    device.platform == DevicePlatform::Android && !android_extras.is_empty();
                let options = overrides.applied(AppLaunchOptions {
                    arguments: if extras {
                        Vec::new()
                    } else {
                        arguments.clone()
                    },
                    android_extras: if extras {
                        android_extras.clone()
                    } else {
                        Vec::new()
                    },
                    environment: environment.clone(),
                    terminate_running: *terminate_running,
                });
                if options.terminate_running {
                    last_touch_answered(session).await?;
                }
                if name.is_some() || options.terminate_running {
                    self.before_input(&device.id).await?;
                }
                let pid =
                    crate::trace::during("app_launch", session.launch_app(&bundle_id, &options))
                        .await?;
                let wait = wait.unwrap_or(DRAW_WAIT);
                let drawn = wait_until_drawn(session, &bundle_id, pid, &mut after, wait).await;
                let pid = pid.map(|p| format!(" (pid {p})")).unwrap_or_default();
                let variables = match environment.len() {
                    0 => String::new(),
                    1 => " with 1 environment variable".to_owned(),
                    n => format!(" with {n} environment variables"),
                };
                let launched = format!("Launched {shown}{pid}{variables}.");
                self.report.sent_once(launched.clone());
                // Whether the app drew is how a wait ended. An observation asks for itself.
                if (observation.is_none() || drawn.is_err())
                    && !matches!(drawn, Err(ToolFailure::Cancelled))
                    && let Err(sentence) = self.may_show_screen(&device.id, began).await?
                {
                    return Ok(withheld(
                        false,
                        Some(&launched),
                        Withheld::Outcome,
                        &sentence,
                    ));
                }
                Ok(ToolOutput::text(format!("{launched}{}", drawn?.note(wait))))
            }
            ToolCall::TerminateApp { bundle_id } => {
                last_touch_answered(session).await?;
                self.before_input(&device.id).await?;
                session.terminate_app(bundle_id).await?;
                Ok(ToolOutput::text(format!("Terminated {bundle_id}.")))
            }
            ToolCall::InstallApp { path } => {
                session.install_app(Path::new(path)).await?;
                Ok(ToolOutput::text(format!(
                    "Installed {} on {}.",
                    last_component(path),
                    device.name
                )))
            }
            ToolCall::UninstallApp { bundle_id } => {
                session.uninstall_app(bundle_id).await?;
                Ok(ToolOutput::text(format!(
                    "Uninstalled {bundle_id} from {}.",
                    device.name
                )))
            }
            ToolCall::ClearAppData { bundle_id } => {
                if let Some(lease) = self.virtual_lease {
                    unless_cancelled(lease.agent_call(&device.id))
                        .await?
                        .map_err(ToolFailure::Denied)?;
                }
                if current_cancellation().is_some_and(|token| token.is_cancelled()) {
                    return Err(ToolFailure::Cancelled);
                }
                self.retire_refs(&device.id);
                session.clear_app_data(bundle_id).await?;
                Ok(ToolOutput::text(format!(
                    "Cleared data for {bundle_id} on {}. The app is still installed.",
                    device.name
                )))
            }
            ToolCall::OpenUrl { url } => {
                session.open_url(url).await?;
                Ok(ToolOutput::text(format!("Opened {url}.")))
            }
            ToolCall::GetForegroundApp => match session.foreground_app().await? {
                Some(app) => Ok(ToolOutput::text(format!(
                    "Foreground app: {} ({}).",
                    app.name, app.bundle_id
                ))),
                None => Ok(ToolOutput::text(
                    "No app is in the foreground (the Home Screen, or the device cannot tell).",
                )),
            },
            ToolCall::DownloadAppData {
                bundle_id,
                destination,
            } => {
                let folder = destination
                    .clone()
                    .unwrap_or_else(|| self.host.paths.downloads.clone());
                std::fs::create_dir_all(&folder).map_err(|e| {
                    ToolFailure::Failed(format!("Could not create {}: {e}.", folder.display()))
                })?;
                let package = session.download_app_data(bundle_id, &folder).await?;
                Ok(ToolOutput::text(format!(
                    "Downloaded the data of {bundle_id} to {}.",
                    package.display()
                )))
            }
            ToolCall::StartRecording { path, write_index } => {
                let service = self.recording()?;
                let (path, index) = (path.clone(), *write_index);
                let start = super::left_running::start_recording(
                    self.host, service, self.work, &device.id, path, index,
                );
                let (started, runs_on) = match self.remote_work {
                    Some(work) => work.dispatch(start).await??,
                    None => start.await?,
                };
                let recording = started.map_err(ToolFailure::Failed)?;
                if let Some(work) = self.remote_work {
                    let _ = work.recording.set(recording.path.clone());
                    if crate::device::current_cancellation()
                        .is_some_and(|token| token.is_cancelled())
                    {
                        return Err(ToolFailure::Cancelled);
                    }
                }
                if !runs_on {
                    // Its movie is offered to no one: it may hold the next holder's first frames.
                    return Ok(super::left_running::cleanup_pending(
                        self.report,
                        "The recording",
                        &device.name,
                    ));
                }
                Ok(ToolOutput::text(format!(
                    "Recording {} to {}. Call stop_recording to finish the movie.",
                    device.name, recording.path
                )))
            }
            ToolCall::StopRecording => {
                let service = self.recording()?;
                let stopped =
                    super::left_running::stop_recording(self.host, service, self.work, &device.id);
                let (path, index_path) = match self.remote_work {
                    Some(work) => work.dispatch(stopped).await??,
                    None => stopped.await?,
                }
                .map_err(ToolFailure::Failed)?;
                if self.remote_work.is_some()
                    && crate::device::current_cancellation()
                        .is_some_and(|token| token.is_cancelled())
                {
                    return Err(ToolFailure::Cancelled);
                }
                if let Some(index_path) = index_path {
                    return Ok(ToolOutput::text(
                        serde_json::json!({"path": path, "index_path": index_path}).to_string(),
                    ));
                }
                Ok(ToolOutput::text(format!(
                    "Saved the recording of {} to {}.",
                    device.name,
                    path.display()
                )))
            }
            ToolCall::RecordingStatus => {
                let active = self
                    .recording()?
                    .recording_status(&device.id)
                    .await
                    .map_err(ToolFailure::Failed)?;
                Ok(ToolOutput::text(
                    serde_json::json!({"active": active}).to_string(),
                ))
            }
            ToolCall::ListCrashReports {
                kind,
                app,
                limit,
                json,
                wait_seconds,
            } => {
                list_reports(
                    session,
                    ReportFilter {
                        since: self.session_since,
                        kind: *kind,
                        app: app.as_deref(),
                        limit: *limit,
                    },
                    Duration::from_secs(*wait_seconds),
                    *json,
                )
                .await
            }
            ToolCall::ReadCrashReport { report, raw, json } => match report {
                ReportChoice::Id(id) => {
                    read_report(session, id, *raw, *json, self.session_since).await
                }
                ReportChoice::Latest { app, wait_seconds } => {
                    read_latest_report(
                        session,
                        self.session_since,
                        app.as_deref(),
                        Duration::from_secs(*wait_seconds),
                        *raw,
                        *json,
                    )
                    .await
                }
            },
            ToolCall::ReadLogs {
                filter,
                last_seconds,
                limit,
                json,
            } => {
                let requested = Duration::from_secs(*last_seconds);
                let now = SystemTime::now();
                let window = self
                    .session_since
                    .map(|since| now.duration_since(since).unwrap_or_default());
                let interval = window.map_or(requested, |age| age.min(requested));
                let mut entries = if interval.is_zero() {
                    Vec::new()
                } else {
                    session.recent_logs(filter, interval, *limit).await?
                };
                // Some backends round the query up to a whole second. Filter
                // the actual events before computing counts or text limits.
                if let Some(since) = self.session_since {
                    let until = SystemTime::now();
                    entries.retain(|entry| {
                        !entry.date_is_estimated
                            && entry.date > since
                            && entry.date <= until
                            && now.duration_since(entry.date).unwrap_or_default() <= requested
                    });
                }
                if *json {
                    return Ok(ToolOutput::text(capped_log_json(&entries, *limit as usize)));
                }
                if entries.is_empty() {
                    if window.is_some_and(|age| age <= requested) {
                        return Ok(ToolOutput::text("No log lines match in this session."));
                    }
                    return Ok(ToolOutput::text(format!(
                        "No log lines match in the last {last_seconds} seconds."
                    )));
                }
                Ok(ToolOutput::text(capped_logs(&entries, *limit as usize)))
            }
            ToolCall::BuildAndRun {
                project,
                scheme,
                configuration,
            } => {
                let request = BuildRequest {
                    project: project.clone(),
                    scheme: scheme.clone(),
                    configuration: configuration.clone(),
                };
                let started = Instant::now();
                let observer = |event: BuildEvent| {
                    if let BuildEvent::Step(step) = event {
                        progress(format!("Build and run: {}", step.describe()));
                    }
                };
                let failed = |f: crate::build::BuildFailure| ToolFailure::Failed(f.report());
                let product = self
                    .host
                    .builder
                    .build(&request, device, &observer)
                    .await
                    .map_err(failed)?;
                let turn = if holds_turn {
                    None
                } else {
                    Some(self.host.locks.lock(&device.id).await)
                };
                // The build may have taken minutes, and a person may have taken the device
                // meanwhile: ask its holder again, under the turn, before anything reaches it.
                if let Err(sentence) = self.holder.ask_again(&device.id).await? {
                    let sentence = self.report.refuse(sentence);
                    return Err(ToolFailure::Failed(format!(
                        "Built {}, but did not install or launch it: {}",
                        product.scheme,
                        super::session::no_longer_held(&sentence)
                    )));
                }
                let installing = tokio::time::Instant::now();
                let _ = self.report.dispatched.set(installing);
                self.report.sent_so_far(format!(
                    "Built {} and began installing it on {}.",
                    product.scheme, device.name
                ));
                let pid = install_and_launch(session, &product, &observer)
                    .await
                    .map_err(failed)?;
                drop(turn);
                let process = pid.map(|p| format!(" (pid {p})")).unwrap_or_default();
                let launched = format!(
                    "Built {} and launched {}{process} on {} in {:.1} s.",
                    product.scheme,
                    product.bundle_id,
                    device.name,
                    started.elapsed().as_secs_f64(),
                );
                self.report.sent_so_far(launched.clone());
                let drawn =
                    wait_until_drawn(session, &product.bundle_id, pid, &mut None, DRAW_WAIT)
                        .await?;
                // Whether the app drew is how a wait ended, as for `launch_app`.
                if let Err(sentence) = self.may_show_screen(&device.id, installing).await? {
                    return Ok(withheld(
                        false,
                        Some(&launched),
                        Withheld::Outcome,
                        &sentence,
                    ));
                }
                Ok(
                    ToolOutput::text(format!("{launched}{}", drawn.note(DRAW_WAIT)))
                        .with_summary(format!("Build and run {}", product.scheme)),
                )
            }
            ToolCall::ListDevices { .. }
            | ToolCall::ListSchemes { .. }
            | ToolCall::BootDevice { .. }
            | ToolCall::ShutdownDevice
            | ToolCall::RestartDevice { .. }
            | ToolCall::EraseDevice
            | ToolCall::ReleaseDevice
            | ToolCall::RequestUser { .. }
            | ToolCall::Unlock(_)
            | ToolCall::Review(_)
            | ToolCall::Batch { .. }
            | ToolCall::RunSteps { .. }
            | ToolCall::RunOnDevices { .. }
            | ToolCall::RunGoal { .. }
            | ToolCall::Lookin(_)
            | ToolCall::Buffer(_)
            | ToolCall::Network(_)
            | ToolCall::Accessibility(_)
            | ToolCall::Alert(_)
            | ToolCall::Web(_)
            | ToolCall::Simulators(_)
            | ToolCall::Snapshots(_)
            | ToolCall::AppFiles(_)
            | ToolCall::Window(_)
            | ToolCall::Tether(_)
            | ToolCall::Control(_)
            | ToolCall::Browser(_)
            | ToolCall::ManageBrowser(_)
            | ToolCall::BuildHistory(_) => Err(ToolFailure::Failed("Unreachable".into())),
        }?;
        if output.is_error {
            return Ok(output);
        }
        // A long input can finish after takeover even without a screen request. Keep only
        // receipts that describe the input itself. A scroll search also reports what it found.
        if matches!(
            call,
            ToolCall::Swipe { .. }
                | ToolCall::Drag { .. }
                | ToolCall::DragElements { .. }
                | ToolCall::Pinch { .. }
                | ToolCall::PressKey { .. }
                | ToolCall::PressButton { .. }
                | ToolCall::KeySequence { .. }
                | ToolCall::ImeAction
                | ToolCall::InstallApp { .. }
                | ToolCall::UninstallApp { .. }
                | ToolCall::TerminateApp { .. }
                | ToolCall::ClearAppData { .. }
                | ToolCall::RotateCrown { .. }
                | ToolCall::SystemAction { .. }
                | ToolCall::Gesture(_)
                | ToolCall::Scroll { search: None, .. }
        ) {
            self.report.sent_once(output.joined_text());
        }
        // A gesture that settled with return_ui has already returned the quiet screen.
        let Some(request) = observation.filter(|r| !r.settle) else {
            return Ok(output);
        };
        let action = output.joined_text();
        let (mut observed, withheld) = self
            .observe_action(session, &device.id, began, request, &action, probe, after)
            .await
            .map_err(|e| match e {
                ToolFailure::Cancelled => e,
                _ => ToolFailure::Failed(observation_failed(&action, parsed.tool.name(), &e)),
            })?;
        if !withheld {
            observed.summary = output.summary;
        }
        Ok(observed)
    }

    fn recording(&self) -> Result<&Arc<dyn crate::host::RecordingService>, ToolFailure> {
        self.host.recording.as_ref().ok_or_else(|| {
            ToolFailure::Failed(
                "Screen recording is not available: this host has no recording service.".into(),
            )
        })
    }

    fn retire_refs(&self, device_id: &str) {
        self.host.ax_refs.retire(device_id);
    }

    /// The action's result with what its observation asked for. The `bool` is true when that is
    /// withheld: the device's holder refused the agents once the wait and the reads were over
    /// (see [`Executor::may_show_screen`]). Nothing read after the action, how its wait ended
    /// included, is returned then.
    #[allow(clippy::too_many_arguments)]
    async fn observe_action(
        &self,
        session: &dyn DeviceSession,
        device_id: &str,
        began: tokio::time::Instant,
        request: &ActionObservation,
        action: &str,
        probe: Option<super::tap::Probe>,
        after: Option<UiElement>,
    ) -> Result<(ToolOutput, bool), ToolFailure> {
        let read = self
            .read_observation(session, request, action, probe, after)
            .await;
        if let Err(ToolFailure::Cancelled) = read {
            return Err(ToolFailure::Cancelled);
        }
        if let Err(sentence) = self.may_show_screen(device_id, began).await? {
            let asked = Shown::of(request);
            let kind = if asked.snapshot || asked.diff {
                Withheld::Screen
            } else {
                Withheld::Outcome
            };
            return Ok((
                withheld(
                    request.json,
                    self.report.action().as_deref(),
                    kind,
                    &sentence,
                ),
                true,
            ));
        }
        let (message, tree, shown, timed_out) = match read? {
            Observation::Said(output) => return Ok((output, false)),
            Observation::Read {
                message,
                tree,
                shown,
                timed_out,
            } => (message, tree, shown, timed_out),
        };
        let wait = request.wait.is_some().then_some(message.as_str());
        let mut output = self.observed(device_id, Some(action), wait, tree, shown, timed_out);
        if timed_out {
            output.summary = Some("Timed out waiting for the element".into());
        }
        Ok((output, false))
    }

    /// Everything [`Executor::observe_action`] reads from the device, before it asks whether
    /// any of it may go back.
    async fn read_observation(
        &self,
        session: &dyn DeviceSession,
        request: &ActionObservation,
        action: &str,
        probe: Option<super::tap::Probe>,
        after: Option<UiElement>,
    ) -> Result<Observation, ToolFailure> {
        let mut shown = Shown::of(request);
        let mut timed_out = false;
        let (mut message, mut tree) = if let Some(condition) = &request.wait {
            let start = tokio::time::Instant::now();
            if let Some(probe) = probe
                && probe.confirm(session, condition, start).await?
            {
                let message = format!(
                    "Element with {} appeared after {} ms.",
                    condition.query.description(),
                    start.elapsed().as_millis()
                );
                return Ok(Observation::Said(ToolOutput::text(if request.json {
                    serde_json::json!({"action": action, "wait_for": message}).to_string()
                } else {
                    format!("{action}\n{message}")
                })));
            }
            let waited = wait_for(
                session,
                &condition.query,
                condition
                    .timeout_ms
                    .saturating_sub(start.elapsed().as_millis() as u64),
                condition.gone,
                after,
            )
            .await?;
            match waited {
                Waited::Met(message, tree) => (message, tree),
                Waited::TimedOut { message, tree } => {
                    if !(shown.snapshot || shown.diff) {
                        // The batch may have asked for the screen in case a wait runs out.
                        let Some(screen) = request.screen_on_timeout else {
                            return Err(ToolFailure::Failed(message));
                        };
                        shown = Shown {
                            snapshot: true,
                            diff: false,
                            interactive_only: screen.interactive_only,
                            json: screen.json,
                        };
                    }
                    timed_out = true;
                    (message, tree)
                }
            }
        } else {
            let tree = match after {
                Some(tree) => tree,
                None => unless_cancelled(session.ui_tree()).await??,
            };
            (String::new(), tree)
        };
        if shown.snapshot || shown.diff {
            let rest = request.rest_ms.map(Duration::from_millis);
            tree = match look::at_rest_within(session, tree, rest).await {
                Ok(tree) => tree,
                Err(ToolFailure::Cancelled) => return Err(ToolFailure::Cancelled),
                // The wait did run out: keep that error when the screen cannot be read again.
                Err(_) if timed_out => return Err(ToolFailure::Failed(message)),
                Err(error) => return Err(error),
            };
            if let Some(condition) = &request.wait {
                let holds = ui::matches(&condition.query, &tree).is_empty() == condition.gone;
                if timed_out {
                    message.push_str(" The action was delivered: do not repeat it blindly.");
                    message.push_str(if holds {
                        HOLDS_ON_THE_SCREEN_INCLUDED
                    } else {
                        SCREEN_INCLUDED
                    });
                } else if !holds {
                    message.push_str(" That changed again before the screen came to rest.");
                }
            }
        }
        Ok(Observation::Read {
            message,
            tree,
            shown,
            timed_out,
        })
    }

    /// Check before changing the diff baseline or writing a file, even inside a run. The run
    /// still checks at its own boundaries, including for commands that return quickly.
    async fn may_show_screen(
        &self,
        device_id: &str,
        began: tokio::time::Instant,
    ) -> Result<Result<(), String>, ToolFailure> {
        if began.elapsed() >= ASK_BEFORE_A_LATE_SCREEN {
            let answer = self.holder.ask_again(device_id).await?;
            if let Err(sentence) = &answer {
                let _ = self.report.withheld.set(sentence.clone());
            }
            return Ok(answer);
        }
        Ok(Ok(()))
    }

    async fn screen_result(
        &self,
        device_id: &str,
        json: bool,
        read: Result<ToolOutput, ToolFailure>,
    ) -> Result<ToolOutput, ToolFailure> {
        if !matches!(read, Err(ToolFailure::Cancelled))
            && let Err(sentence) = self.may_show_screen(device_id, self.began).await?
        {
            return Ok(withheld(json, None, Withheld::Screen, &sentence));
        }
        read
    }

    /// The result of an observation: the action and the wait's outcome when there are any, and
    /// the screen as a ref snapshot or as changes since the last one.
    fn observed(
        &self,
        device_id: &str,
        action: Option<&str>,
        wait: Option<&str>,
        tree: UiElement,
        shown: Shown,
        is_error: bool,
    ) -> ToolOutput {
        let mut result = serde_json::json!({});
        let mut lines = Vec::new();
        if let Some(action) = action {
            result["action"] = serde_json::json!(action);
            lines.push(action.to_owned());
        }
        if let Some(wait) = wait {
            result["wait_for"] = serde_json::json!(wait);
            lines.push(wait.to_owned());
        }
        if shown.snapshot {
            let snapshot = ax_refs::lock(&self.host.ax_refs, self.refs).snapshot(
                device_id,
                tree,
                SnapshotFilter {
                    interactive_only: shown.interactive_only,
                    include_offscreen: false,
                },
            );
            if shown.json {
                result["ui"] = serde_json::json!(snapshot);
            } else {
                lines.push(snapshot.text());
            }
        } else if shown.diff {
            let diff = ax_refs::lock(&self.host.ax_refs, self.refs).diff(device_id, tree);
            if shown.json {
                result["diff"] = serde_json::json!(diff);
            } else {
                lines.push(diff.text());
            }
        }
        let mut output = ToolOutput::text(if shown.json {
            result.to_string()
        } else {
            lines.join("\n")
        });
        output.is_error = is_error;
        output
    }

    #[allow(clippy::too_many_arguments)]
    async fn gesture_result(
        &self,
        session: &dyn DeviceSession,
        device_id: &str,
        began: tokio::time::Instant,
        options: Option<SettleOptions>,
        screen: Option<ScreenRequest>,
        text: String,
        summary: String,
    ) -> Result<ToolOutput, ToolFailure> {
        self.report.sent_once(text.clone());
        let text = if let Some(options) = options {
            let mut result = settle::run(
                self.host,
                self.refs,
                device_id,
                session,
                options.timeout_ms,
                false,
            )
            .await
            .map_err(|error| match error {
                ToolFailure::Cancelled => error,
                other => ToolFailure::Failed(format!("{text} Could not settle: {other}")),
            })?;
            if let Err(sentence) = self.may_show_screen(device_id, began).await? {
                return Ok(withheld(
                    options.json,
                    Some(&text),
                    Withheld::Screen,
                    &sentence,
                ));
            }
            match screen {
                // The settled screen with fresh refs, where the diff would have been.
                Some(screen) => {
                    let tree = match result.take_tree() {
                        Some(tree) => tree,
                        None => unless_cancelled(session.ui_tree()).await??,
                    };
                    let snapshot = ax_refs::lock(&self.host.ax_refs, self.refs).snapshot(
                        device_id,
                        tree,
                        SnapshotFilter {
                            interactive_only: screen.interactive_only,
                            include_offscreen: false,
                        },
                    );
                    result.render_with_ui(options.json, &text, &snapshot)
                }
                None => result.render(options.json, Some(&text)),
            }
        } else {
            text
        };
        Ok(ToolOutput::text(text).with_summary(summary))
    }

    /// Keeps the count from before the call reads the screen, so that a touch during the read
    /// counts as one the caller has not seen.
    fn note_person_input(&self, session: &dyn DeviceSession) {
        let _ = self
            .report
            .person_input
            .set(self.host.person_input.count(session));
    }

    /// Refuses a touch at bare coordinates once a person used the device after the caller's last
    /// look at it: see [`super::person_input`].
    fn unused_since_last_look(&self, session: &dyn DeviceSession) -> Result<(), ToolFailure> {
        match self.last_look {
            Some(seen) if seen != self.host.person_input.count(session) => {
                Err(ToolFailure::Failed(super::person_input::USED_SINCE.into()))
            }
            _ => Ok(()),
        }
    }

    /// The point to touch, how to name it ("\"Sign In\" at (201, 295)"), and a note to append.
    async fn resolve(
        &self,
        session: &dyn DeviceSession,
        device_id: &str,
        target: &TapTarget,
        proof: Option<(UiElement, bool)>,
    ) -> Result<(Point, String, String, String), ToolFailure> {
        // Whoever leases the device over the network gets a receipt for the point touched, which
        // always takes the second full look at the screen.
        let leased = self.virtual_lease.is_some();
        let (point, at, note, verified) = match target {
            TapTarget::Point(point) => {
                self.unused_since_last_look(session)?;
                return Ok((*point, format::point(*point), String::new(), String::new()));
            }
            TapTarget::Ref(reference) | TapTarget::RefAt(reference, _) => {
                let place = match target {
                    TapTarget::RefAt(_, place) => Some(*place),
                    _ => None,
                };
                let found = self
                    .resolve_ref(session, device_id, reference, place, None)
                    .await?;
                let at = format!(
                    "{reference} {} at {}",
                    found.name,
                    format::point(found.point)
                );
                (found.point, at, found.note, found.verified)
            }
            TapTarget::Element(query) | TapTarget::ElementAt(query, _) => {
                let place = match target {
                    TapTarget::ElementAt(_, place) => Some(*place),
                    _ => None,
                };
                let (tree, at_rest) = match proof {
                    Some(result) => result,
                    None => tree_with_element_at_rest(session, query).await?,
                };
                let element =
                    resolve_clear_of_keyboard(query, &tree).map_err(ToolFailure::Failed)?;
                let mut note = String::new();
                if !element.is_enabled {
                    note.push_str(" Note: the element is disabled.");
                }
                if !at_rest {
                    note.push_str(
                        " Note: the element was still moving; check the screen before the next step.",
                    );
                }
                let clip = ax_refs::clipped_elements(&tree)
                    .find_map(|(node, clip)| std::ptr::eq(element, node).then_some(clip))
                    .unwrap_or(tree.frame);
                let rest = if at_rest && !leased {
                    reach::Rest::Proven
                } else {
                    reach::Rest::confirmed(at_rest)
                };
                let (clip, wanted) = super::targeting::clear_of_bar(&tree, element, clip)?;
                let (point, verified) = match place {
                    Some(place) => reach::touch_at(session, element, clip, place, rest).await?,
                    None => reach::touch(session, element, clip, wanted, rest).await?,
                };
                super::targeting::check_point(session, &tree, element, point).await?;
                note.push_str(&super::targeting::bar_note(&tree, element, point));
                let at = format!(
                    "{} at {}",
                    element_name(element, query),
                    format::point(point)
                );
                (point, at, note, verified)
            }
        };
        // Even a first-pass match can have suspended while checking the target.
        self.before_input(device_id).await?;
        Ok((point, at, note, Self::receipt(point, verified)))
    }

    /// Where to touch the element a ref names, after the same live checks a tap by ref makes.
    ///
    /// The ref must still identify one element (see `RefState::resolve`). An element that is no
    /// longer where the read that issued the ref had it, because the keyboard came up and moved
    /// the form, for example, is touched at its new place only once two reads in a row find it
    /// there and a hit test a moment later still lands on it. Anything else refuses, and no touch
    /// is sent.
    async fn resolve_ref(
        &self,
        session: &dyn DeviceSession,
        device_id: &str,
        reference: &str,
        place: Option<[f64; 2]>,
        if_checked: Option<bool>,
    ) -> Result<RefTouch, ToolFailure> {
        let failure = |error: RefError| ToolFailure::Failed(error.message(reference));
        let id = ax_refs::lock(&self.host.ax_refs, self.refs)
            .get(device_id)
            .ok_or_else(|| failure(RefError::NoSnapshot))?
            .check(reference)
            .map_err(failure)?;
        // Whoever leases the device over the network gets a receipt for the point touched, which
        // always takes the second full look at the screen.
        let known = if self.virtual_lease.is_some() || place.is_some() || if_checked.is_some() {
            None
        } else {
            super::tap::known_ref(self.host, self.refs, session, id).await?
        };
        if let Some((element, clip, focused)) = known {
            let rest = reach::Rest::Proven;
            let (point, verified) =
                reach::touch(session, &element, clip, element.tap_point(), rest).await?;
            return Ok(RefTouch {
                point,
                verified,
                name: ui::display_name(&element),
                note: String::new(),
                element,
                focused,
            });
        }
        let resolve = |tree: &UiElement| -> Result<(Rect, Option<Rect>), ToolFailure> {
            let target = ax_refs::lock(&self.host.ax_refs, self.refs)
                .get_mut(device_id)
                .ok_or_else(|| failure(RefError::NoSnapshot))?
                .resolve(id, tree)
                .map_err(failure)?;
            Ok((target.element.frame, target.previous))
        };
        let mut tree = unless_cancelled(session.ui_tree_for_target()).await??;
        let (mut frame, previous) = resolve(&tree)?;
        let mut unmoved = previous.is_some_and(|before| same_place(frame, before));
        // Moved since the ref was issued: wait for it to come to rest where it is now.
        for _ in 1..REST_READS {
            if unmoved {
                break;
            }
            crate::trace::during("waiting", pause(REST_PAUSE)).await?;
            tree = unless_cancelled(session.ui_tree_for_target()).await??;
            let (now, _) = resolve(&tree)?;
            unmoved = same_place(now, frame);
            frame = now;
        }
        let keyboard = navigation::keyboard_top(&tree);
        let target = ax_refs::lock(&self.host.ax_refs, self.refs)
            .get_mut(device_id)
            .ok_or_else(|| failure(RefError::NoSnapshot))?
            .resolve(id, &tree)
            .map_err(failure)?;
        let element = target.element;
        // Where a selector for the same element would touch it: a switch row is
        // touched on its switch, not in the middle of its label.
        let (clip, wanted) = super::targeting::clear_of_bar(&tree, element, target.clip)?;
        if keyboard.is_some_and(|top| element.frame.y < top && wanted.y >= top) {
            return Err(ToolFailure::Failed(format!(
                "offscreen: {reference} is covered by the keyboard. Call hide_keyboard or scroll it into view."
            )));
        }
        if !element.is_enabled {
            return Err(ToolFailure::Failed(reach::DISABLED.into()));
        }
        let rest = match if_checked {
            Some(expected) if unmoved => reach::Rest::Checked(expected),
            Some(_) => return Err(ToolFailure::Failed(reach::UNSTABLE.into())),
            None => reach::Rest::confirmed(unmoved),
        };
        let (point, verified) = match place {
            Some(place) => reach::touch_at(session, element, clip, place, rest).await?,
            None => reach::touch(session, element, clip, wanted, rest).await?,
        };
        super::targeting::check_point(session, &tree, element, point).await?;
        Ok(RefTouch {
            point,
            verified,
            name: ui::display_name(element),
            note: super::targeting::bar_note(&tree, element, point),
            element: element.clone(),
            focused: ui::only_focused_field(&tree, element),
        })
    }

    async fn fill_target(
        &self,
        session: &dyn DeviceSession,
        device_id: &str,
        selector: &TapTarget,
    ) -> Result<FillTarget, ToolFailure> {
        match selector {
            TapTarget::Ref(reference) => {
                // A ref takes the checks a tap by ref takes; its point is the confirmed one.
                let found = self
                    .resolve_ref(session, device_id, reference, None, None)
                    .await?;
                let name = format!("{reference} {}", ui::display_name_with_role(&found.element));
                let field = &found.element;
                // Without the screen, a control that is no text field may pass the text
                // on to a secure one.
                let secret = !ui::is_text_field(field) || ui::may_take_a_secret(Some(field), field);
                Ok(FillTarget {
                    point: found.point,
                    name,
                    needs_clear: needs_clearing(field),
                    secret,
                    focused: found.focused.then_some(found.element),
                })
            }
            TapTarget::Element(query) => {
                let (tree, _) = tree_with_element_at_rest(session, query).await?;
                let element =
                    resolve_clear_of_keyboard(query, &tree).map_err(ToolFailure::Failed)?;
                let element = field_around(element, &tree);
                super::targeting::check_point(session, &tree, element, element.center()).await?;
                Ok(FillTarget {
                    point: element.center(),
                    name: element_name(element, query),
                    needs_clear: needs_clearing(element),
                    secret: ui::may_take_a_secret(Some(element), &tree),
                    focused: ui::only_focused_field(&tree, element).then(|| element.clone()),
                })
            }
            TapTarget::Point(_) | TapTarget::RefAt(..) | TapTarget::ElementAt(..) => Err(
                ToolFailure::Invalid("fill: a field is found by label, identifier or ref.".into()),
            ),
        }
    }

    async fn fill(
        &self,
        session: &dyn DeviceSession,
        device_id: &str,
        fields: &[FillField],
        submit: bool,
    ) -> Result<ToolOutput, ToolFailure> {
        let mut lines = Vec::new();
        for (index, field) in fields.iter().enumerate() {
            let result: Result<String, ToolFailure> = async {
                let target = self.fill_target(session, device_id, &field.target).await?;
                let FillTarget {
                    point,
                    name,
                    needs_clear,
                    secret,
                    focused,
                } = target;
                if !secret {
                    self.report.takes_plain_text(index);
                }
                let replace = field.clear && needs_clear;
                // A second tap can collapse the selection even if the app refuses the edit.
                // A keyboard or paste route still takes the ordinary tap and focus checks.
                let mut target = None;
                if replace
                    && focused.is_some()
                    && super::settings::is_ios_simulator(&session.device())
                {
                    target = self
                        .before_typing(session, device_id, Some(&field.text))
                        .await?;
                    // The form can change while checking which process can accept the edit.
                    let current = self.fill_target(session, device_id, &field.target).await?;
                    if current.focused != focused
                        || current.secret != secret
                        || current.point != point
                    {
                        return Err(ToolFailure::Failed(
                            "The field or its focus changed. Check the form before trying again."
                                .into(),
                        ));
                    }
                }
                self.before_input(device_id).await?;
                if target.is_none() {
                    session.tap(point).await?;
                    self.report
                        .sent_so_far(fill_receipt(index + 1, fields.len()));
                    // Compose can move the cursor until Android's 300 ms double-tap window
                    // closes, undoing a selection made before then.
                    let focus = if session.device().platform == DevicePlatform::Android {
                        Duration::from_millis(350)
                    } else {
                        Duration::from_millis(250)
                    };
                    pause(focus).await?;
                    target = self
                        .before_typing(session, device_id, replace.then_some(&field.text))
                        .await?;
                }
                if let Some(target) = target {
                    session.replace_text_in_app(&field.text, target).await?;
                    self.report
                        .sent_so_far(fill_receipt(index + 1, fields.len()));
                } else {
                    if replace {
                        clear_with_layout(session, KeyboardLayout::Us, self, device_id).await?;
                    }
                    session.type_text(&field.text).await?;
                }
                Ok(format!(
                    "Filled {name} with {}.",
                    shown_text(&field.text, secret)
                ))
            }
            .await;
            match result {
                Ok(line) => lines.push(line),
                Err(ToolFailure::Cancelled) => return Err(ToolFailure::Cancelled),
                Err(error) => {
                    let mut text = format!(
                        "Could not fill field {} ({}): {error}",
                        index + 1,
                        field.target.describe()
                    );
                    if !lines.is_empty() {
                        text.push_str(&format!("\nFilled before it:\n{}", lines.join("\n")));
                    }
                    return Err(ToolFailure::Failed(text));
                }
            }
        }
        if submit {
            self.before_input(device_id).await?;
            press_return(session, &lines.join("\n")).await?;
            let sent = fill_receipt(fields.len(), fields.len());
            self.report.sent_so_far(format!("{sent} Pressed Return."));
            lines.push("Pressed Return.".into());
        }
        Ok(ToolOutput::text(lines.join("\n")))
    }

    /// Watch the holder while touches are in flight. Cancellation is local to this gesture.
    /// Always wait for the fingers to lift, including when the host plays one atomic request.
    /// Once refused, never settle, observe or retry even if the device is already free again.
    pub(super) async fn run_gesture<E: Into<ToolFailure>>(
        &self,
        parsed: &super::call::ParsedCall,
        device_id: &str,
        length: Duration,
        gesture: impl Future<Output = Result<(), E>>,
        completed: String,
        started: impl FnOnce() -> String,
    ) -> Result<ToolOutput, ToolFailure> {
        if length < ASK_BEFORE_A_LATE_SCREEN {
            gesture.await.map_err(Into::into)?;
            return Ok(ToolOutput::text(completed));
        }
        let call = current_cancellation();
        let stop = call
            .as_ref()
            .map_or_else(CancellationToken::new, CancellationToken::child_token);
        let gesture = crate::device::with_cancellation(stop.clone(), gesture);
        tokio::pin!(gesture);
        let watch = async {
            loop {
                tokio::time::sleep(GESTURE_ASK_INTERVAL).await;
                if let Err(sentence) = self.holder.ask_again(device_id).await? {
                    return Ok::<_, ToolFailure>(sentence);
                }
            }
        };
        let taken = tokio::select! {
            result = &mut gesture => {
                result.map_err(Into::into)?;
                return Ok(ToolOutput::text(completed));
            }
            taken = watch => taken,
        };
        stop.cancel();
        let result = gesture.await.map_err(Into::into);
        let sentence = taken?;
        if call.is_some_and(|token| token.is_cancelled()) {
            return Err(ToolFailure::Cancelled);
        }
        match result {
            Ok(()) => self.report.sent_once(completed),
            Err(ToolFailure::Cancelled) => self.report.sent_once(format!(
                "{}, stopped partway when the device was taken.",
                started()
            )),
            // The backend did not confirm delivery. Keep its diagnostic private.
            Err(_) => self.report.sent_once(
                "The device may have received part or all of the gesture. Do not repeat it without checking the device.".into(),
            ),
        }
        let _ = self.report.withheld.set(sentence.clone());
        Ok(self.withheld_call(parsed, &sentence))
    }

    /// Some automatic routes can fail before a single key is sent. Ask before Select All,
    /// then check the holder again after any lookup of the foreground app.
    async fn before_typing(
        &self,
        session: &dyn DeviceSession,
        device_id: &str,
        replacement: Option<&str>,
    ) -> Result<Option<ReplacementTarget>, ToolFailure> {
        let ready = match replacement {
            Some(text) => session.auto_replacement_target(text).await,
            None => Ok(None),
        };
        self.before_input(device_id).await?;
        ready.map_err(ToolFailure::from)
    }

    /// Ask after targeting and before each separate input. A refusal at this point
    /// stops a run before the command, even if the device is given back immediately.
    pub(super) async fn before_input(&self, device_id: &str) -> Result<(), ToolFailure> {
        if let Err(sentence) = self.holder.ask_again(device_id).await? {
            if self.report.action().is_some() {
                // A compound action can lose its grant between two inputs.
                // Keep the prior receipt, even if this check would pass later.
                let _ = self.report.withheld.set(sentence.clone());
            } else {
                let _ = self.report.before_input.set(sentence.clone());
            }
            return Err(ToolFailure::Failed(self.report.refuse(sentence)));
        }
        if current_cancellation().is_some_and(|token| token.is_cancelled()) {
            return Err(ToolFailure::Cancelled);
        }
        Ok(())
    }

    /// A later input can be refused even though the first one reached the device.
    /// Keep its receipt and withhold what the call read between inputs.
    pub(super) async fn before_more_input(
        &self,
        device_id: &str,
        parsed: &super::call::ParsedCall,
    ) -> Result<Option<ToolOutput>, ToolFailure> {
        if let Err(sentence) = self.holder.ask_again(device_id).await? {
            let _ = self.report.withheld.set(sentence.clone());
            return Ok(Some(self.withheld_call(parsed, &sentence)));
        }
        if current_cancellation().is_some_and(|token| token.is_cancelled()) {
            return Err(ToolFailure::Cancelled);
        }
        Ok(None)
    }

    fn withheld_call(&self, parsed: &super::call::ParsedCall, sentence: &str) -> ToolOutput {
        let (kind, json) = super::session::withholds_call(parsed);
        withheld(json, self.report.action().as_deref(), kind, sentence)
    }

    fn receipt(point: Point, verified: bool) -> String {
        if verified {
            format!(
                "{}\n",
                serde_json::json!({"reach":"verified", "point":[point.x, point.y]})
            )
        } else {
            String::new()
        }
    }

    async fn list_devices(&self, booted_only: bool, json: bool) -> ToolOutput {
        let all = self.host.registry.devices(true).await;
        let devices: Vec<&DeviceDescriptor> = all
            .iter()
            .filter(|d| !booted_only || d.is_booted())
            .collect();
        if json {
            return ToolOutput::text(super::device_list::devices_json(&devices).to_string());
        }
        if devices.is_empty() {
            return ToolOutput::text(if booted_only {
                "No device is booted."
            } else {
                "No devices found."
            });
        }
        let mut lines = vec!["id | name | kind | platform | os | state".to_owned()];
        for device in &devices {
            let mut state = device.state.as_str().to_owned();
            if let Some(reason) = &device.unavailability_reason {
                state.push_str(&format!(" ({reason})"));
            }
            lines.push(format!(
                "{} | {} | {} | {} | {} | {state}",
                device.id,
                device.name,
                device.kind.as_str(),
                device.platform.as_str(),
                device.os_version
            ));
        }
        lines.extend(super::device_list::shared_cache_notes(&devices));
        ToolOutput::text(lines.join("\n"))
    }

    async fn save_screenshot(
        &self,
        session: &dyn DeviceSession,
        device: &DeviceDescriptor,
        path: Option<&Path>,
    ) -> Result<ToolOutput, ToolFailure> {
        let explicit_file = path.filter(|p| p.extension().is_some() && !p.is_dir());
        let destination = match explicit_file {
            Some(file) => file.to_path_buf(),
            None => {
                let folder = path
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| self.host.paths.screenshots.clone());
                unused_name(
                    &folder,
                    &default_screenshot_name(&device.name, Local::now()),
                )
            }
        };
        let jpeg = destination
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"));
        let format = if jpeg {
            ImageFormat::Jpeg { quality: 0.9 }
        } else {
            ImageFormat::Png
        };
        let shot = session
            .screenshot(ScreenshotRequest::new(format, ImageResolution::Native))
            .await;
        if let Err(sentence) = self.may_show_screen(&device.id, self.began).await? {
            return Ok(withheld(false, None, Withheld::Screen, &sentence));
        }
        let shot = shot?;
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                ToolFailure::Failed(format!("Could not create {}: {e}.", parent.display()))
            })?;
        }
        std::fs::write(&destination, &shot.data).map_err(|e| {
            ToolFailure::Failed(format!("Could not write {}: {e}.", destination.display()))
        })?;
        Ok(ToolOutput::text(format!(
            "Saved a {}×{} {} screenshot of {} to {}.",
            shot.image_width,
            shot.image_height,
            if jpeg { "JPEG" } else { "PNG" },
            device.name,
            destination.display()
        ))
        .with_summary(format!(
            "Save screenshot to {}",
            last_component(&destination.to_string_lossy())
        )))
    }
}

fn require(device: Option<&DeviceDescriptor>) -> Result<&DeviceDescriptor, ToolFailure> {
    device.ok_or_else(|| ToolFailure::Failed("This tool needs a device.".into()))
}

/// "Fake iPhone 2026-12-03 at 10.15.00.png", like the macOS screenshot names.
pub fn default_screenshot_name(device_name: &str, now: DateTime<Local>) -> String {
    let safe: String = device_name
        .chars()
        .map(|c| if c == '/' || c == ':' { '-' } else { c })
        .collect();
    format!("{safe} {}.png", now.format("%Y-%m-%d at %H.%M.%S"))
}

/// `folder/name`, or `folder/name (2)` and so on when that exists.
pub fn unused_name(folder: &Path, name: &str) -> PathBuf {
    numbered_names(folder, name)
        .find(|p| !p.exists())
        .expect("some number is free")
}

/// `name` in `folder`, then the same with " (2)", " (3)" and so on before the extension.
pub(super) fn numbered_names(folder: &Path, name: &str) -> impl Iterator<Item = PathBuf> {
    let path = Path::new(name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let extension = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let numbered = (2..).map(move |n| format!("{stem} ({n}){extension}"));
    std::iter::once(name.to_owned())
        .chain(numbered)
        .map(|name| folder.join(name))
}

pub(super) async fn screen_size(session: &dyn DeviceSession) -> Result<Size, ToolFailure> {
    match session.display_info() {
        Some(info) => Ok(info.point_size()),
        None => Ok(session.ui_tree().await?.frame.size()),
    }
}

async fn screenshot(
    session: &dyn DeviceSession,
    format_choice: ImageFormat,
    resolution: ImageResolution,
) -> Result<ToolOutput, ToolFailure> {
    let shot = session
        .screenshot(ScreenshotRequest::new(format_choice, resolution))
        .await?;
    let points = shot.point_size;
    let scale = format::number(shot.scale);
    let text = match resolution {
        ImageResolution::Points => {
            let width = (points.width.round() as i64).max(1);
            let height = (points.height.round() as i64).max(1);
            format!(
                "Screen is {} points at {scale}x. The image is {width}×{height} pixels, one per point, so image coordinates are point coordinates.",
                format::size(points)
            )
        }
        ImageResolution::Native => format!(
            "Screen is {} points at {scale}x. The image is {}×{} native pixels; divide image coordinates by {scale} to get points.",
            format::size(points),
            shot.image_width,
            shot.image_height
        ),
    };
    Ok(ToolOutput {
        content: vec![
            Content::Image {
                data: shot.data,
                mime_type: shot.format.mime_type(),
            },
            Content::Text(text),
        ],
        summary: None,
        is_error: false,
    })
}

/// [`ui::resolve`], refusing what the on-screen keyboard covers.
///
/// iOS leaves elements the keyboard hides out of the tree, so with the keyboard up a label may
/// match nothing, or only the page's title that repeats the label of a button now under the
/// keyboard; an element partly under it would be touched on the keyboard. Each of these says to
/// hide the keyboard first instead of tapping something else.
pub(crate) fn resolve_clear_of_keyboard<'a>(
    query: &ElementQuery,
    tree: &'a UiElement,
) -> Result<&'a UiElement, String> {
    let keyboard_top = navigation::keyboard_top(tree);
    let resolved = ui::resolve(query, tree);
    let Some(top) = keyboard_top else {
        return resolved;
    };
    const ADVICE: &str =
        "Call hide_keyboard first (or scroll the element into view), then try again.";
    let element = match resolved {
        Ok(element) => element,
        Err(message) if ui::matches(query, tree).is_empty() => {
            return Err(format!(
                "{message} The keyboard is up, and the system leaves what it covers out of the tree, so the element may be under it. {ADVICE}"
            ));
        }
        Err(message) => return Err(message),
    };
    let point = element.tap_point();
    if point.y >= top && element.frame.y < top {
        return Err(format!(
            "The element with {} ({}) is partly under the keyboard: a touch at {} would land on the keyboard. {ADVICE}",
            query.description(),
            ui::line(element),
            format::point(point)
        ));
    }
    let is_title = ui::role_key(&element.role) == "heading";
    if is_title && matches!(query, ElementQuery::Label(_)) {
        return Err(format!(
            "Only {} matches {}, and the keyboard is up. The system leaves what the keyboard covers out of the tree, so the element you mean (a button with the same label, say) may be under it. {ADVICE} To tap the heading itself, tap its coordinates.",
            ui::line(element),
            query.description()
        ));
    }
    Ok(element)
}

/// How long `launch_app` and `build_and_run` wait for the launched app to draw its first screen,
/// unless the launch asks for another time (`wait_seconds`, up to 120 s). The wait ends as soon as
/// the app has drawn, so a long limit costs only an app that is slow or never draws.
const DRAW_WAIT: Duration = Duration::from_secs(30);

/// The sentence that ends the message of a wait that ran out when the screen it last read
/// follows the message.
pub(super) const SCREEN_INCLUDED: &str = " The latest screen is included.";

/// [`SCREEN_INCLUDED`] when the condition holds on that screen after all.
pub(super) const HOLDS_ON_THE_SCREEN_INCLUDED: &str =
    " The condition holds on the latest screen, which is included.";

/// What a call or a run's step keeps back once the device's holder refused the agents after it
/// read the device (see [`Executor::may_show_screen`]). Whatever it sent was delivered; nothing
/// it read is returned, not even how a wait ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Withheld {
    /// It asked for the screen (and may have waited first).
    Screen,
    /// It asked for no screen, but waited or read the device in some other way.
    Outcome,
}

impl Withheld {
    /// The key of the sentence in a JSON result.
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Screen => "screen_withheld",
            Self::Outcome => "outcome_withheld",
        }
    }

    /// "The screen is not shown: the device is no longer the agents' to use. …", with the
    /// holder's own sentence at the end.
    pub(super) fn sentence(self, holder: &str) -> String {
        let what = match self {
            Self::Screen => "The screen is not shown",
            Self::Outcome => "How it ended is not shown",
        };
        format!("{what}: {}", super::session::no_longer_held(holder))
    }

    /// The activity list's line.
    pub(super) fn summary(self) -> String {
        let what = match self {
            Self::Screen => "Screen not shown",
            Self::Outcome => "Outcome not shown",
        };
        format!("{what}: {}", super::session::NO_LONGER_HELD)
    }
}

/// What a call returns in place of what it read once the device's holder refused it: the
/// action it performed, if any (under `action` in JSON), and why nothing more follows.
pub(super) fn withheld(
    json: bool,
    action: Option<&str>,
    kind: Withheld,
    holder: &str,
) -> ToolOutput {
    let why = kind.sentence(holder);
    let text = if json {
        let mut result = serde_json::Map::new();
        if let Some(action) = action {
            result.insert("action".into(), serde_json::json!(action));
        }
        result.insert(kind.key().into(), serde_json::json!(why));
        serde_json::Value::Object(result).to_string()
    } else {
        action
            .into_iter()
            .chain([why.as_str()])
            .collect::<Vec<_>>()
            .join("\n")
    };
    ToolOutput {
        content: vec![Content::Text(text)],
        summary: Some(kind.summary()),
        is_error: true,
    }
}

/// The message of an action whose observation failed: the action's own words, then why.
fn observation_failed(action: &str, tool: &str, error: &ToolFailure) -> String {
    format!(
        "{action} Post-{tool} observation failed: {error} Inspect the current UI before retrying."
    )
}

/// How long an app that is about to be ended may take to act on the touch before.
const TOUCH_ANSWER: Duration = Duration::from_millis(800);

/// The band at the top of the screen that the status bar takes; an element below it is the
/// app's own.
const STATUS_BAR_BAND: f64 = 60.0;

/// Whether a launched app had drawn when the launch tool answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drawn {
    Yes,
    /// The wait ran out first.
    NotYet,
    /// The device cannot say which app is in front or what is on screen.
    CannotTell,
}

impl Drawn {
    /// What the launch result adds: nothing unless the app had not drawn yet.
    fn note(self, waited: Duration) -> String {
        match self {
            Self::NotYet => format!(
                " The app had not drawn its first screen yet after {} s: call wait_for with an element you expect to wait for it. An app without accessibility elements, as many games are, always takes the whole wait.",
                waited.as_secs()
            ),
            Self::Yes | Self::CannotTell => String::new(),
        }
    }
}

/// Whether the tree shows anything of the app besides the status bar: a leaf with a size that
/// reaches below the status bar's band.
fn shows_app_content(tree: &UiElement) -> bool {
    let band = tree.frame.y + STATUS_BAR_BAND;
    tree.flattened().into_iter().skip(1).any(|e| {
        e.children.is_empty()
            && e.frame.width > 0.0
            && e.frame.height > 0.0
            && e.frame.y + e.frame.height > band
    })
}

/// Gives an app about to be ended the time to act on the touch before. A tap answers when it is
/// delivered, and a switch changes up to half a second later: ended before that, the app would
/// lose a change the agent was told it had made. Waits only while the display is drawing or a
/// touch has yet to show its effect, and never longer than [`TOUCH_ANSWER`].
async fn last_touch_answered(session: &dyn DeviceSession) -> DeviceResult<()> {
    let deadline = tokio::time::Instant::now() + TOUCH_ANSWER;
    while session
        .display_still_for()
        .is_some_and(|still| still < look::SETTLED)
        && tokio::time::Instant::now() < deadline
    {
        crate::trace::during("waiting", pause(Duration::from_millis(10))).await?;
    }
    Ok(())
}

/// Whether a tree shows the launched app, judged by the process the device says the tree came
/// from. None when the device cannot say, or the launch did not report a process.
fn tree_of_launched(session: &dyn DeviceSession, launched: Option<i32>) -> Option<bool> {
    let launched = launched?;
    session.ui_tree_process_id().map(|read| read == launched)
}

/// Waits, for at most `wait` ([`DRAW_WAIT`] unless the launch sets it), until `bundle_id` is the
/// frontmost app and its tree shows more than the status bar. A launch answers when the process
/// starts, before the first screen is drawn, so a screenshot or a tree read right after it shows an
/// empty screen. The wait never fails the launch: a device that cannot tell is not waited on.
///
/// A device that says which app was in front for a tree answers whether the tree is the launched
/// app's by itself, and nothing else is asked: a system alert over the launched app, such as a
/// permission question at its first launch, counts as the app's screen, and is what the result
/// shows. Otherwise the frontmost app is asked before each read, so that a tree with content is
/// known to have been read with the app in front. So is a session's first read, before which the
/// device has named no process, and every read after one that showed content of another app.
async fn wait_until_drawn(
    session: &dyn DeviceSession,
    bundle_id: &str,
    launched: Option<i32>,
    observed: &mut Option<UiElement>,
    wait: Duration,
) -> Result<Drawn, ToolFailure> {
    let deadline = tokio::time::Instant::now() + wait;
    let mut by_process = true;
    loop {
        let look = Look::begin(session);
        let in_front = if by_process && tree_of_launched(session, launched).is_some() {
            None
        } else {
            Some(
                match crate::trace::during("front_app", session.foreground_app()).await {
                    Ok(app) => app.is_some_and(|app| app.bundle_id == bundle_id),
                    Err(DeviceError::Unsupported(_)) => true,
                    Err(DeviceError::Cancelled) => return Err(ToolFailure::Cancelled),
                    Err(_) => false,
                },
            )
        };
        let mut read_again = false;
        match crate::trace::during("ui_discovery", session.ui_tree()).await {
            Ok(tree) if shows_app_content(&tree) => {
                let ours = match (tree_of_launched(session, launched), in_front) {
                    (Some(true), _) => true,
                    (_, Some(in_front)) => in_front,
                    (Some(false), None) => {
                        // Another process's content: ask for the front app with the next read.
                        by_process = false;
                        read_again = true;
                        false
                    }
                    (None, None) => false,
                };
                if ours {
                    *observed = Some(tree);
                    return Ok(Drawn::Yes);
                }
            }
            Err(DeviceError::Unsupported(_)) => return Ok(Drawn::CannotTell),
            Err(DeviceError::Cancelled) => return Err(ToolFailure::Cancelled),
            _ => {}
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(Drawn::NotYet);
        }
        if !read_again {
            look.next(session, deadline).await?;
        }
    }
}

/// How many times the tree is read while an element keeps moving, and the wait between reads.
const REST_READS: usize = 4;
const REST_PAUSE: Duration = Duration::from_millis(200);

/// How a result names an element. One with no label or identifier, like a SwiftUI text field
/// found by its placeholder, is named by the role and the label it was asked for.
fn element_name(element: &UiElement, query: &ElementQuery) -> String {
    let name = ui::display_name(element);
    match query {
        ElementQuery::Label(label) if name == element.role => {
            format!("{} {}", element.role, format::q(label))
        }
        _ => name,
    }
}

/// How long a tool that acts on an element keeps looking for it. `launch_app` returns before the
/// first screen is drawn, so the element a call names may not exist yet.
const APPEAR_WAIT: Duration = Duration::from_secs(3);
/// On a simulator WebKit can take longer to answer than the native page takes to draw.
const TRANSITION_GRACE: Duration = Duration::from_secs(2);

/// Return the first tree with a match, or the last one read before giving up.
async fn tree_with_match(
    session: &dyn DeviceSession,
    query: &ElementQuery,
) -> Result<(UiElement, Look), ToolFailure> {
    let mut deadline = tokio::time::Instant::now() + APPEAR_WAIT;
    let mut initial_frame = session.display_change_token();
    let mut look = Look::begin(session);
    let mut tree = session.ui_tree_for_target().await?;
    loop {
        let now = tokio::time::Instant::now();
        if !ui::matches(query, &tree).is_empty() {
            return Ok((tree, look));
        }
        if now >= deadline {
            // Extend a miss only once, and only if the simulator redrew while we
            // were searching. A still screen keeps the usual missing-target cost.
            let changed = initial_frame
                .take()
                .zip(session.display_change_token())
                .is_some_and(|(first, last)| first != last);
            let device = session.device();
            if !changed
                || device.kind != DeviceKind::Simulator
                || !matches!(
                    device.platform,
                    DevicePlatform::Ios | DevicePlatform::IpadOs
                )
            {
                return Ok((tree, look));
            }
            deadline += TRANSITION_GRACE;
            if now >= deadline {
                return Ok((tree, look));
            }
        }
        look.next(session, deadline).await?;
        // WebKit can start answering hit tests after it has drawn the last frame.
        // A miss must reopen the whole search, even when the picture is unchanged.
        look = Look::begin(session);
        tree = session.ui_tree().await?;
    }
}

/// The tree once the element the query names has stopped moving, and whether it did.
///
/// A screen that has just appeared can still shift its content: a list that gains a row a moment
/// after it opens moves every row below it, and a touch at the place read before that lands on a
/// neighbour. A display that has not drawn for a moment before and since the read answers that by
/// itself, and on a simulator so do hit tests that keep finding the element where it was read.
/// Otherwise the tree is read until two reads in a row put the element in the same place.
/// An element that never rests (it is animated) is used where the last read found it.
async fn tree_with_element_at_rest(
    session: &dyn DeviceSession,
    query: &ElementQuery,
) -> Result<(UiElement, bool), ToolFailure> {
    let (tree, look) = tree_with_match(session, query).await?;
    check_at_rest(session, query, tree, look).await
}

pub(super) async fn check_at_rest(
    session: &dyn DeviceSession,
    query: &ElementQuery,
    mut tree: UiElement,
    mut look: Look,
) -> Result<(UiElement, bool), ToolFailure> {
    let mut frame = resolve_clear_of_keyboard(query, &tree)
        .map_err(ToolFailure::Failed)?
        .frame;
    for _ in 1..REST_READS {
        let read = tokio::time::Instant::now();
        if (look.can_rest_by(super::tap::MOVED, session) && look.rests(session).await?)
            || super::tap::stays_put(session, query, &tree, look.began).await?
            || look.rests(session).await?
        {
            return Ok((tree, true));
        }
        let left = REST_PAUSE.saturating_sub(read.elapsed());
        crate::trace::during("waiting", pause(left)).await?;
        look = Look::begin(session);
        tree = session.ui_tree_for_target().await?;
        let now = resolve_clear_of_keyboard(query, &tree)
            .map_err(ToolFailure::Failed)?
            .frame;
        if same_place(now, frame) {
            return Ok((tree, true));
        }
        frame = now;
    }
    Ok((tree, false))
}

/// True when the frames differ by less than half a point on every edge.
pub(super) fn same_place(a: Rect, b: Rect) -> bool {
    let near = |a: f64, b: f64| (a - b).abs() < 0.5;
    near(a.x, b.x) && near(a.y, b.y) && near(a.width, b.width) && near(a.height, b.height)
}

pub(super) fn scroll_points(
    screen: Rect,
    direction: ScrollDirection,
    distance: f64,
) -> (Point, Point) {
    let center = screen.center();
    let dx = screen.width * distance / 2.0;
    let dy = screen.height * distance / 2.0;
    // The finger moves opposite to the way the content is revealed.
    match direction {
        ScrollDirection::Down => (
            Point::new(center.x, center.y + dy),
            Point::new(center.x, center.y - dy),
        ),
        ScrollDirection::Up => (
            Point::new(center.x, center.y - dy),
            Point::new(center.x, center.y + dy),
        ),
        ScrollDirection::Right => (
            Point::new(center.x + dx, center.y),
            Point::new(center.x - dx, center.y),
        ),
        ScrollDirection::Left => (
            Point::new(center.x - dx, center.y),
            Point::new(center.x + dx, center.y),
        ),
    }
}

async fn scroll(
    session: &dyn DeviceSession,
    screen: Size,
    direction: ScrollDirection,
    distance: f64,
    stop_before_lift: bool,
) -> Result<ToolOutput, ToolFailure> {
    let (from, to) = direction.stroke(screen.width, screen.height, distance);
    let duration = Duration::from_millis(400);
    if stop_before_lift {
        crate::device::controlled_swipe(session, from, to, duration).await?;
    } else {
        session.swipe(from, to, duration).await?;
    }
    delivered(from, Some(to));
    Ok(ToolOutput::text(format!(
        "Scrolled {} (swiped from {} to {}).",
        direction.as_str(),
        format::point(from),
        format::point(to)
    )))
}

/// Typed text as a result repeats it. Text that may be a secret is not repeated: results are kept
/// in agents' transcripts and logs.
fn shown_text(text: &str, secret: bool) -> String {
    if secret {
        "hidden text".into()
    } else {
        format::quoted(text, 60)
    }
}

/// Whether a field holds something a clear has to remove. A secure field does not show what
/// it holds, so it is cleared whenever it reports no value.
fn needs_clearing(element: &UiElement) -> bool {
    match element.value.as_deref() {
        Some(value) => !value.is_empty(),
        None => ui::is_secure_field(element),
    }
}

/// The text field `element` is part of, or `element` itself. A Compose text field that holds
/// text shows its label as a separate element inside it, which a label finds first; what it holds
/// and whether it needs clearing are the field's.
fn field_around<'a>(element: &'a UiElement, tree: &'a UiElement) -> &'a UiElement {
    fn contains(parent: &UiElement, element: &UiElement) -> bool {
        parent
            .children
            .iter()
            .any(|child| std::ptr::eq(child, element) || contains(child, element))
    }
    fn innermost<'a>(node: &'a UiElement, element: &UiElement) -> Option<&'a UiElement> {
        if !contains(node, element) {
            return None;
        }
        let inner = node
            .children
            .iter()
            .find_map(|child| innermost(child, element));
        inner.or(ui::is_text_field(node).then_some(node))
    }
    if ui::is_text_field(element) {
        return element;
    }
    innermost(tree, element).unwrap_or(element)
}

/// Empties the focused field: select all (Command-A, on Android Control-A), then delete.
async fn clear_with_layout(
    session: &dyn DeviceSession,
    layout: KeyboardLayout,
    executor: &Executor<'_>,
    device: &str,
) -> Result<(), ToolFailure> {
    let filling = executor.report.action().is_some();
    session
        .press(layout.select_all(session.device().platform))
        .await?;
    executor.report.sent_once("Sent Select All.".into());
    executor.before_input(device).await?;
    session
        .press(Keystroke::plain(HidKey::DELETE_BACKWARD))
        .await?;
    if !filling {
        executor
            .report
            .sent_so_far("Sent a request to clear the field.".into());
    }
    executor.before_input(device).await
}

/// The receipt of typing `text` (see [`CallReport`]): what was sent, never the text itself.
fn typed_receipt(clear: bool, text: &str) -> &'static str {
    match (clear, text.is_empty()) {
        (true, true) => "Sent a request to clear the field.",
        (true, false) => "Sent replacement text.",
        (false, true) => "No text was requested.",
        (false, false) => "Sent text input.",
    }
}

/// The receipt of a fill that has sent input to `done` of its `total` fields.
fn fill_receipt(done: usize, total: usize) -> String {
    match done {
        _ if done == total => "Sent input to the requested fields.".to_owned(),
        1 => format!("Sent input to field 1 of {total}."),
        _ => format!("Sent input to fields 1–{done} of {total}."),
    }
}

/// Presses Return after an edit. A failure keeps `done`, what the edit said before it, so what
/// was typed is not lost with it.
async fn press_return(session: &dyn DeviceSession, done: &str) -> Result<(), ToolFailure> {
    session
        .press(Keystroke::plain(HidKey::RETURN))
        .await
        .map_err(|error| match error {
            DeviceError::Cancelled => ToolFailure::Cancelled,
            error => ToolFailure::Failed(format!("{done}\nReturn could not be pressed: {error}")),
        })
}

/// Part of what `type_text` answers when a web page was on screen and, after reading it again for
/// a while, its fields still show that none of them took the text (see [`page_took_nothing`]).
pub(crate) const UNFOCUSED_PAGE: &str =
    "no field's value changed in a page where no field reports keyboard focus";

/// What a host that answers a held device with a bare receipt still says when `reply`, a
/// `type_text` answer, reports a page that took nothing: a fixed sentence without the typed
/// text, which a flow fails on as it does on the answer itself.
pub fn page_dropped_receipt(reply: &str) -> Option<&'static str> {
    reply.contains(UNFOCUSED_PAGE).then_some(
        "Sent the keystrokes, but no field's value changed in a page where no field reports keyboard focus, so the text may not have been typed. Tap a field in the page first, then check the screen.",
    )
}

/// How often, and how far apart, the page is read again before the text counts as not taken: a
/// web page can report a new value well after the keys arrived.
const PAGE_REREADS: u32 = 4;
const PAGE_REREAD_PAUSE: std::time::Duration = std::time::Duration::from_millis(500);

/// Whether this one read shows that no field of the page holds `text`. Anything that leaves room
/// for the text to have arrived answers no: a focused element or a keyboard on screen, a changed
/// value, no field in the read, a field that hides its value, or one that already shows the text.
fn shows_nothing_typed(before: &UiElement, after: &UiElement, text: &str) -> bool {
    // Fields reformat what they are given, so only letters and digits are compared.
    let plain = |value: &str| {
        value
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let typed = plain(text);
    let fields: Vec<&UiElement> = after
        .flattened()
        .into_iter()
        .filter(|element| ui::is_text_field(element))
        .collect();
    ui::contains_web_content(after)
        && ui::focused(after).is_none()
        && !navigation::inspect_keyboard(after).showing
        && ui::changed_value(before, after).is_none()
        && !typed.is_empty()
        && !fields.is_empty()
        && fields.iter().all(|field| {
            let value = field.value.as_deref().unwrap_or_default();
            !field.role.to_ascii_lowercase().contains("secure")
                && !value.contains(['\u{2022}', '\u{25cf}'])
                && !plain(value).contains(&typed)
        })
}

/// Whether an iOS page dropped the typed text: every read, over a short wait, shows that none of
/// its fields took it. A read that fails answers no.
async fn page_took_nothing(
    session: &dyn DeviceSession,
    before: &UiElement,
    after: &UiElement,
    text: &str,
) -> Result<bool, ToolFailure> {
    if !matches!(
        session.device().platform,
        DevicePlatform::Ios | DevicePlatform::IpadOs
    ) || !shows_nothing_typed(before, after, text)
    {
        return Ok(false);
    }
    for _ in 0..PAGE_REREADS {
        pause(PAGE_REREAD_PAUSE).await?;
        match session.ui_tree().await {
            Ok(later) if shows_nothing_typed(before, &later, text) => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// Types into the focused field and says what the device could tell about where it went.
#[allow(clippy::too_many_arguments)]
async fn type_text(
    session: &dyn DeviceSession,
    before: Option<UiElement>,
    text: &str,
    hardware: Option<&HardwareText>,
    typing: TypingRoute,
    replacement_target: Option<ReplacementTarget>,
    submit: bool,
    clear: bool,
    observed: &mut Option<UiElement>,
    executor: &Executor<'_>,
) -> Result<ToolOutput, ToolFailure> {
    let report = executor.report;
    let device = session.device().id;
    let sent = typed_receipt(clear, text);
    let in_app = typing == TypingRoute::Direct || replacement_target.is_some();
    // A simulator refuses such text only when it comes to type it, after the field is cleared. A
    // keyboard layout has checked its text already and may enter more.
    if clear
        && hardware.is_none()
        && typing == TypingRoute::Keys
        && session.device().kind == DeviceKind::Simulator
        && crate::keyboard::keystrokes_for(text).is_none()
    {
        let warning = if session.capabilities().contains(Capabilities::SANDBOXED) {
            crate::flow::KEYS_US_ONLY_SANDBOX
        } else {
            crate::flow::KEYS_US_ONLY
        };
        return Err(ToolFailure::Failed(warning.into()));
    }
    if let Some(hardware) = hardware {
        if clear {
            clear_with_layout(session, hardware.layout, executor, &device).await?;
        }
        hardware
            .send_checked(session, submit, |index| {
                let device = &device;
                async move {
                    if index > 0 {
                        report.sent_so_far("Sent part of the requested text.".into());
                    }
                    executor.before_input(device).await
                }
            })
            .await?;
    } else if let Some(target) = replacement_target {
        session.replace_text_in_app(text, target).await?;
    } else if clear && typing == TypingRoute::Direct {
        // Only the app can say whether it accepts a direct edit. Never send Delete first.
        session
            .type_text_routed(text, TypingRoute::DirectReplace)
            .await?;
    } else {
        if clear {
            clear_with_layout(session, KeyboardLayout::Us, executor, &device).await?;
        }
        session.type_text_routed(text, typing).await?;
    }
    report.sent_so_far(sent.to_owned());
    let after = match (&before, text.is_empty()) {
        (Some(_), false) => session.ui_tree().await.ok(),
        _ => None,
    };
    let dropped = match (&before, &after) {
        (Some(before), Some(after)) if ui::focused(before).is_none() => {
            page_took_nothing(session, before, after, text).await?
        }
        _ => false,
    };
    let focused = before.as_ref().and_then(ui::focused);
    let changed = match (&before, &after) {
        (Some(before), Some(after)) => ui::changed_value(before, after),
        _ => None,
    };
    let target = focused.or(changed.as_ref().map(|(element, _)| *element));
    let secret = before.is_none()
        || [&before, &after]
            .into_iter()
            .flatten()
            .any(|screen| ui::may_take_a_secret(target, screen));
    if !secret {
        report.takes_plain_text(0);
    }
    let shown = shown_text(text, secret);
    let focused_name = focused.map(ui::display_name_with_role);
    let sentence = if clear && text.is_empty() {
        match focused_name {
            Some(name) => format!("Cleared {name}."),
            None => "Cleared the focused field.".to_owned(),
        }
    } else if let Some(name) = focused_name {
        format!("Typed {shown} into {name}.")
    } else if text.is_empty() {
        "Typed nothing: the text was empty.".to_owned()
    } else if before.is_some() && after.is_some() {
        match changed {
            Some((element, value)) => format!(
                "Typed {shown}: {} now holds {}.",
                ui::display_name_with_role(element),
                format::q(&value)
            ),
            // A page with no focused field drops what is typed at it. A flow fails on this
            // sentence (see `UNFOCUSED_PAGE`).
            None if dropped => format!(
                "Sent the keystrokes for {shown}, but {UNFOCUSED_PAGE}, so the text may not have been typed. Tap a field in the page first, then check with describe_ui or a screenshot."
            ),
            None => format!(
                "Sent the keystrokes for {shown}, but no field's value changed and this device cannot report which element has keyboard focus, so the text may not have been typed. If no text field was focused, nothing received it: tap a field first, then check with describe_ui or a screenshot."
            ),
        }
    } else {
        format!(
            "Sent the keystrokes for {shown}. This device cannot report which element has keyboard focus and the screen could not be read to check, so it is not confirmed that any field received the text."
        )
    };
    let sentence = if clear && in_app && !dropped {
        "Replaced the focused field.".to_owned()
    } else if clear && !text.is_empty() && !in_app {
        format!("Cleared the field first. {sentence}")
    } else {
        sentence
    };
    if submit {
        executor.before_input(&device).await?;
        press_return(session, &sentence).await?;
        report.sent_so_far(format!("{sent} Pressed Return."));
        return Ok(ToolOutput::text(format!("{sentence} Pressed Return.")));
    }
    // The field check is already a fresh read. A subsequent Return can
    // navigate, so never pass a pre-submit tree to the observation.
    *observed = after;
    Ok(ToolOutput::text(sentence))
}

/// How a wait ended, with the last tree it read.
enum Waited {
    Met(String, UiElement),
    TimedOut { message: String, tree: UiElement },
}

/// What [`Executor::read_observation`] read, before anything of it goes back.
enum Observation {
    /// A result complete in itself.
    Said(ToolOutput),
    /// The wait's message (empty without a wait) and the screen it ended on, to show as `shown`
    /// says.
    Read {
        message: String,
        tree: UiElement,
        shown: Shown,
        timed_out: bool,
    },
}

/// What an observation shows of the screen it read.
#[derive(Clone, Copy)]
struct Shown {
    snapshot: bool,
    diff: bool,
    interactive_only: bool,
    json: bool,
}

impl Shown {
    fn of(request: &ActionObservation) -> Self {
        Self {
            snapshot: request.snapshot,
            diff: request.diff,
            interactive_only: request.interactive_only,
            json: request.json,
        }
    }
}

/// The screen a settled gesture returns in place of settle's diff, when `return_ui` asked.
fn settled_screen(observation: Option<&ActionObservation>) -> Option<ScreenRequest> {
    observation
        .filter(|o| o.settle && o.snapshot)
        .map(|o| ScreenRequest {
            interactive_only: o.interactive_only,
            json: o.json,
        })
}

async fn wait_for(
    session: &dyn DeviceSession,
    query: &ElementQuery,
    timeout_ms: u64,
    gone: bool,
    mut after: Option<UiElement>,
) -> Result<Waited, ToolFailure> {
    let start = tokio::time::Instant::now();
    let deadline = start + Duration::from_millis(timeout_ms);
    loop {
        let look = Look::begin(session);
        let tree = match after.take() {
            Some(tree) => tree,
            None => unless_cancelled(session.ui_tree()).await??,
        };
        let present = !ui::matches(query, &tree).is_empty();
        if present != gone {
            let elapsed = start.elapsed().as_millis();
            let what = if gone { "is gone" } else { "appeared" };
            return Ok(Waited::Met(
                format!(
                    "Element with {} {what} after {elapsed} ms.",
                    query.description()
                ),
                tree,
            ));
        }
        if tokio::time::Instant::now() >= deadline {
            let what = if gone { "to disappear" } else { "to appear" };
            return Ok(Waited::TimedOut {
                message: format!(
                    "Timed out after {timeout_ms} ms waiting for the element with {} {what}.",
                    query.description()
                ),
                tree,
            });
        }
        look.next(session, deadline).await?;
    }
}

async fn list_apps(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    include_system: bool,
    running_only: bool,
    json: bool,
) -> Result<ToolOutput, ToolFailure> {
    let running: Option<Vec<String>> = if running_only {
        Some(session.running_apps().await.map_err(|error| match error {
            DeviceError::Unsupported(_) => ToolFailure::Failed(format!(
                "{} cannot tell which apps are running, so running_only does not work there. list_apps without it shows what is installed.",
                device.name
            )),
            other => ToolFailure::from(other),
        })?)
    } else {
        None
    };
    let mut apps: Vec<AppInfo> = session
        .installed_apps()
        .await?
        .into_iter()
        .filter(|a| match &running {
            // Running apps are listed whether or not they ship with the OS: Settings is one.
            Some(running) => running.contains(&a.bundle_id),
            None => include_system || !a.is_system_app,
        })
        .collect();
    apps.sort_by_key(|a| a.name.to_lowercase());
    if json {
        let apps: Vec<serde_json::Value> = apps
            .iter()
            .map(|app| {
                serde_json::json!({
                    "name": app.name,
                    "bundleId": app.bundle_id,
                    "version": app.version,
                    "system": app.is_system_app,
                    "developer": app.is_developer_app,
                    "removable": app.is_removable,
                    "running": app.process_id.is_some() || running.is_some(),
                    "pid": app.process_id,
                })
            })
            .collect();
        return Ok(ToolOutput::text(
            serde_json::json!({ "apps": apps }).to_string(),
        ));
    }
    if apps.is_empty() {
        return Ok(ToolOutput::text(if running_only {
            "No app is running."
        } else if include_system {
            "No apps are installed."
        } else {
            "No user apps are installed. Pass include_system to see system apps."
        }));
    }
    let lines: Vec<String> = apps
        .iter()
        .map(|app| {
            let mut line = format!("{} ({})", app.name, app.bundle_id);
            if let Some(version) = &app.version {
                line.push_str(&format!(" {version}"));
            }
            if app.is_system_app {
                line.push_str(" [system]");
            }
            match (app.process_id, &running) {
                (Some(pid), _) => line.push_str(&format!(" [running, pid {pid}]")),
                (None, Some(_)) => line.push_str(" [running]"),
                (None, None) => {}
            }
            line
        })
        .collect();
    Ok(ToolOutput::text(lines.join("\n")))
}

/// The installed app whose display name is `name`, ignoring case. Several of that name are
/// listed instead, so the agent can choose by bundle id.
async fn find_app_named(session: &dyn DeviceSession, name: &str) -> Result<AppInfo, ToolFailure> {
    let wanted = name.trim().to_lowercase();
    let apps = session.installed_apps().await?;
    let mut matches: Vec<AppInfo> = apps
        .iter()
        .filter(|app| app.name.trim().to_lowercase() == wanted)
        .cloned()
        .collect();
    match matches.len() {
        1 => Ok(matches.remove(0)),
        0 => {
            let mut similar: Vec<String> = apps
                .iter()
                .filter(|app| app.name.to_lowercase().contains(&wanted))
                .map(|app| format!("{} ({})", app.name, app.bundle_id))
                .collect();
            similar.sort();
            let hint = if similar.is_empty() {
                "list_apps shows what is installed.".to_owned()
            } else {
                format!("Similar names: {}.", similar.join(", "))
            };
            Err(ToolFailure::Failed(format!(
                "No installed app is named \"{name}\". {hint}"
            )))
        }
        _ => {
            matches.sort_by(|a, b| a.bundle_id.cmp(&b.bundle_id));
            let list: Vec<String> = matches
                .iter()
                .map(|app| format!("{} ({})", app.name, app.bundle_id))
                .collect();
            Err(ToolFailure::Failed(format!(
                "More than one installed app is named \"{name}\": {}. Launch one with its bundle_id.",
                list.join(", ")
            )))
        }
    }
}

pub fn utc(date: SystemTime) -> String {
    DateTime::<Utc>::from(date).to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Which reports `list_crash_reports` is asked for.
#[derive(Clone, Copy)]
struct ReportFilter<'a> {
    since: Option<SystemTime>,
    kind: Option<ReportKind>,
    app: Option<&'a str>,
    limit: usize,
}

fn visible_report(report: &DiagnosticReport, since: Option<SystemTime>) -> bool {
    since.is_none_or(|start| {
        !report.date_is_estimated && report.date > start && report.date <= SystemTime::now()
    })
}

impl ReportFilter<'_> {
    /// The reports that match, newest first, not cut to the limit.
    fn matching<'r>(&self, reports: &'r [DiagnosticReport]) -> Vec<&'r DiagnosticReport> {
        let mut found: Vec<&DiagnosticReport> = reports
            .iter()
            .filter(|r| visible_report(r, self.since))
            .filter(|r| self.kind.is_none_or(|k| r.kind == k))
            .filter(|r| {
                self.app.is_none_or(|app| {
                    r.process_name.eq_ignore_ascii_case(app)
                        || r.bundle_id
                            .as_deref()
                            .is_some_and(|b| b.eq_ignore_ascii_case(app))
                })
            })
            .collect();
        found.sort_by_key(|r| std::cmp::Reverse(r.date));
        found
    }
}

/// How often `list_crash_reports` looks again while it waits.
const REPORT_POLL: Duration = Duration::from_millis(1500);

/// The device's reports, after waiting up to `wait` for one that matches `filter` and is newer
/// than the call, and whether one came.
async fn reports_after_waiting(
    session: &dyn DeviceSession,
    filter: ReportFilter<'_>,
    wait: Duration,
) -> Result<(Vec<DiagnosticReport>, bool), ToolFailure> {
    let started = SystemTime::now();
    let mut reports = session.diagnostic_reports().await?;
    let mut waited_for_a_new_one = false;
    if !wait.is_zero() {
        // A report counts as new when it is dated after the call began, or was not there at the
        // first look (a report is dated by the crash, which came before the call).
        let known: Vec<String> = filter
            .matching(&reports)
            .iter()
            .map(|r| r.id.clone())
            .collect();
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let has_new = filter
                .matching(&reports)
                .iter()
                .any(|r| r.date >= started || !known.contains(&r.id));
            let now = tokio::time::Instant::now();
            if has_new {
                waited_for_a_new_one = true;
                break;
            }
            if now >= deadline {
                break;
            }
            pause(REPORT_POLL.min(deadline - now)).await?;
            reports = session.diagnostic_reports().await?;
        }
    }
    Ok((reports, waited_for_a_new_one))
}

async fn list_reports(
    session: &dyn DeviceSession,
    filter: ReportFilter<'_>,
    wait: Duration,
    json: bool,
) -> Result<ToolOutput, ToolFailure> {
    let (reports, waited_for_a_new_one) = reports_after_waiting(session, filter, wait).await?;
    let matching: Vec<&DiagnosticReport> = filter
        .matching(&reports)
        .into_iter()
        .take(filter.limit)
        .collect();
    if json {
        let reports: Vec<_> = matching
            .iter()
            .map(|r| {
                serde_json::json!({
                    "id": r.id,
                    "kind": r.kind.as_str(),
                    "name": r.name,
                    "process": r.process_name,
                    "bundleId": r.bundle_id,
                    "date": utc(r.date),
                })
            })
            .collect();
        return Ok(ToolOutput::text(
            serde_json::json!({ "reports": reports }).to_string(),
        ));
    }
    let waited_note = format!("No new report appeared in {} s.", wait.as_secs());
    if matching.is_empty() {
        let what = filter
            .kind
            .map(|k| format!("{} reports", k.as_str()))
            .unwrap_or_else(|| "reports".into());
        let of = filter.app.map(|a| format!(" for {a}")).unwrap_or_default();
        let scope = if filter.since.is_some() {
            "in this session"
        } else {
            "on this device"
        };
        let mut text = format!("No {what}{of} {scope}.");
        if wait.is_zero() {
            text.push_str(" A report can take up to a minute to be written after a crash; call list_crash_reports with wait_seconds to keep looking for one.");
        } else {
            text = format!("{text} {waited_note}");
        }
        return Ok(ToolOutput::text(text));
    }
    let mut lines = Vec::new();
    if !wait.is_zero() && !waited_for_a_new_one {
        lines.push(format!("{waited_note} These were already there:"));
    }
    lines.push("id | kind | process | bundle id | date".to_owned());
    lines.extend(matching.iter().map(|r| {
        format!(
            "{} | {} | {} | {} | {}",
            r.id,
            r.kind.as_str(),
            r.process_name,
            r.bundle_id.as_deref().unwrap_or("-"),
            utc(r.date)
        )
    }));
    let mut footer =
        "read_crash_report with latest reads the newest crash report in one step.".to_owned();
    if wait.is_zero() {
        footer.push_str(" A crash from the last minute may not be listed yet: list_crash_reports with wait_seconds waits for its report.");
    }
    if matching.iter().any(|r| r.kind == ReportKind::Crash) {
        lines.push(footer);
    }
    Ok(ToolOutput::text(lines.join("\n")))
}

/// Reads the newest crash report, of `app` when given, after waiting up to `wait` for one
/// newer than the call. The text starts with which report it is.
async fn read_latest_report(
    session: &dyn DeviceSession,
    since: Option<SystemTime>,
    app: Option<&str>,
    wait: Duration,
    raw: bool,
    json: bool,
) -> Result<ToolOutput, ToolFailure> {
    let filter = ReportFilter {
        since,
        kind: Some(ReportKind::Crash),
        app,
        limit: 1,
    };
    let (reports, came) = reports_after_waiting(session, filter, wait).await?;
    let of = app.map(|a| format!(" of {a}")).unwrap_or_default();
    let Some(newest) = filter.matching(&reports).into_iter().next() else {
        let scope = if since.is_some() {
            "in this session"
        } else {
            "on this device"
        };
        let mut text = format!("No crash report{of} {scope}.");
        if wait.is_zero() {
            text.push_str(" A report can take up to a minute to be written after a crash; call read_crash_report with wait_seconds to keep looking for one.");
        } else {
            text.push_str(&format!(" None appeared in {} s.", wait.as_secs()));
        }
        return Err(ToolFailure::Failed(text));
    };
    let mut heading = format!(
        "Newest crash report{of}: {} ({}, {}).",
        newest.id,
        newest.process_name,
        utc(newest.date)
    );
    if !wait.is_zero() && !came {
        heading = format!(
            "No new crash report appeared in {} s; this one was already there. {heading}",
            wait.as_secs()
        );
    }
    let mut output = read_report(session, &newest.id, raw, json, since).await?;
    if !json && let Some(Content::Text(text)) = output.content.first_mut() {
        *text = format!("{heading}\n{text}");
    }
    Ok(output)
}

async fn read_report(
    session: &dyn DeviceSession,
    id: &str,
    raw: bool,
    json: bool,
    since: Option<SystemTime>,
) -> Result<ToolOutput, ToolFailure> {
    // Report IDs come from the device's list. Some backends use paths or diagnostic tags as IDs.
    let missing = || ToolFailure::Failed("This report is no longer on the device.".to_owned());
    let reports = session.diagnostic_reports().await?;
    let mut matches = reports.iter().filter(|report| report.id == id);
    let report = matches
        .next()
        .filter(|r| visible_report(r, since))
        .ok_or_else(missing)?;
    if since.is_some() && matches.any(|other| !visible_report(other, since)) {
        return Err(missing());
    }
    let data = session.read_diagnostic_report(id).await?;
    if since.is_some() {
        // The backend can replace a report under a reusable path while
        // fetching it. Withhold the body unless the same event remains.
        let current = session.diagnostic_reports().await?;
        let mut found = current.iter().filter(|item| item.id == id);
        if found.next() != Some(report) || found.any(|item| item != report) {
            return Err(missing());
        }
    }
    let summary = crash::summarize(&data).map(|summary| summary.text());
    let original = raw.then(|| {
        let full = String::from_utf8_lossy(&data);
        let mut cut = full.len().min(RAW_REPORT_LIMIT);
        while !full.is_char_boundary(cut) {
            cut -= 1;
        }
        let total = full.len();
        (full[..cut].to_owned(), total)
    });
    if json {
        let truncated = original
            .as_ref()
            .is_some_and(|(text, total)| text.len() < *total);
        return Ok(ToolOutput::text(
            serde_json::json!({
                "summary": summary,
                "original": original.map(|(text, _)| text),
                "originalTruncated": truncated,
            })
            .to_string(),
        ));
    }
    let mut text = summary.unwrap_or_else(|| {
        if raw {
            "Tether cannot summarise this report; here it is as written.".to_owned()
        } else {
            "Tether cannot summarise this report. Pass raw: true to read it as written.".to_owned()
        }
    });
    if let Some((original, total)) = original {
        text.push_str("\n\nRaw report:\n");
        text.push_str(&original);
        if original.len() < total {
            text.push_str(&format!("\n… cut at 64 KB of {} KB.", total.div_ceil(1024)));
        }
    }
    Ok(ToolOutput::text(text))
}

fn capped_log_json(entries: &[LogEntry], limit: usize) -> String {
    fn bounded(value: &str) -> String {
        let mut chars = value.chars();
        let mut text: String = chars.by_ref().take(LOG_LINE_LIMIT).collect();
        if chars.next().is_some() {
            text.push('…');
        }
        text
    }
    let mut remaining = LOG_OUTPUT_LIMIT - 128;
    let mut lines = Vec::new();
    for entry in entries.iter().rev().take(limit) {
        let line = serde_json::json!({
            "time": DateTime::<Utc>::from(entry.date).to_rfc3339_opts(SecondsFormat::Millis, true),
            "level": entry.level.as_str(),
            "process": bounded(&entry.process),
            "pid": entry.process_id,
            "subsystem": entry.subsystem.as_deref().map(bounded),
            "category": entry.category.as_deref().map(bounded),
            "message": bounded(&entry.message),
        })
        .to_string();
        if line.len() + 1 > remaining {
            break;
        }
        remaining -= line.len() + 1;
        lines.push(line);
    }
    lines.reverse();
    format!(
        r#"{{"entries":[{}],"omitted":{},"at_limit":{}}}"#,
        lines.join(","),
        entries.len() - lines.len(),
        entries.len() >= limit
    )
}

/// The newest `limit` entries, as lines, within `LOG_OUTPUT_LIMIT` bytes. Older lines are the
/// ones dropped, and the text says how many and how to ask for less.
fn capped_logs(entries: &[LogEntry], limit: usize) -> String {
    let skipped_by_count = entries.len().saturating_sub(limit);
    let mut lines: Vec<String> = entries[skipped_by_count..]
        .iter()
        .map(|entry| {
            let line = log_line(entry);
            if line.chars().count() > LOG_LINE_LIMIT {
                let cut: String = line.chars().take(LOG_LINE_LIMIT).collect();
                format!("{cut}…")
            } else {
                line
            }
        })
        .collect();
    let mut size: usize = lines.iter().map(|l| l.len() + 1).sum();
    let mut skipped_by_size = 0;
    while size > LOG_OUTPUT_LIMIT && lines.len() > 1 {
        size -= lines.remove(0).len() + 1;
        skipped_by_size += 1;
    }
    let skipped = skipped_by_count + skipped_by_size;
    let mut text = lines.join("\n");
    if skipped > 0 {
        text = format!(
            "… {skipped} older lines left out (at most {limit} lines and 64 KB are returned). Narrow with process, subsystem, text, level or a smaller last_seconds to see them.\n{text}"
        );
    } else if entries.len() >= limit {
        text = format!(
            "… Showing the newest {limit} lines, the limit; older ones may exist. Raise limit (up to 1000) or narrow with process, subsystem, text, level or a smaller last_seconds.\n{text}"
        );
    }
    text
}

/// `2026-12-03T02:14:50.000Z error NotesDemo[4242] (com.example.Notes/sync) Sync failed`
pub fn log_line(entry: &LogEntry) -> String {
    let mut line = format!(
        "{} {} {}",
        DateTime::<Utc>::from(entry.date).to_rfc3339_opts(SecondsFormat::Millis, true),
        entry.level.as_str(),
        entry.process
    );
    if let Some(pid) = entry.process_id {
        line.push_str(&format!("[{pid}]"));
    }
    match (&entry.subsystem, &entry.category) {
        (Some(subsystem), Some(category)) => line.push_str(&format!(" ({subsystem}/{category})")),
        (Some(subsystem), None) => line.push_str(&format!(" ({subsystem})")),
        _ => {}
    }
    line.push(' ');
    line.push_str(&entry.message);
    line
}

pub(super) async fn boot(
    host: &ToolHost,
    device: &DeviceDescriptor,
    cold: bool,
) -> Result<ToolOutput, ToolFailure> {
    host.registry.check_recipient(device).await?;
    let (description, summary) = if cold {
        check_cold_boot(device)?;
        host.registry.cold_boot(&device.id).await?;
        (
            format!("Booted {} cold, without its saved state.", device.name),
            format!("Cold boot {}", device.name),
        )
    } else {
        host.registry.boot(&device.id).await?;
        (
            format!("Booted {}.", device.name),
            format!("Boot {}", device.name),
        )
    };
    super::lifecycle::retire_refs(host, &device.id);
    Ok(ToolOutput::text(description).with_summary(summary))
}

/// A cold boot starts a stopped Android emulator without the state it saved when it last shut
/// down. Anything else is refused with a sentence that says why, before anything happens.
fn check_cold_boot(device: &DeviceDescriptor) -> Result<(), ToolFailure> {
    if device.kind != DeviceKind::Emulator {
        return Err(ToolFailure::Failed(format!(
            "cold_boot is for Android emulators, and {} is not one; boot_device without it starts it.",
            device.name
        )));
    }
    if matches!(device.state, DeviceState::Booted | DeviceState::Booting) {
        return Err(ToolFailure::Failed(format!(
            "{} is already running, so it cannot boot cold; shutdown_device first, then boot_device with cold_boot.",
            device.name
        )));
    }
    Ok(())
}
