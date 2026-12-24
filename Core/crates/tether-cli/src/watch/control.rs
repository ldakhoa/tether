//! What `tether watch` sends to the device: taps, swipes, keys and the toolbar's actions, as the
//! ordinary tool calls an agent would make, approvals and all.
//!
//! They go over a second connection of their own, opened when the first is needed, on a thread of
//! their own, so a slow frame never holds up a tap and a slow call never holds up the picture.
//! Calls are sent one at a time in the order they were made. While one runs, the next ones wait
//! in a short queue, where text typed in a row and turns of the wheel are merged into one call
//! instead of piling up.
//!
//! The same connection lists the devices for the sidebar and starts, shuts down, renames and
//! deletes them. Switching to another device is a call in the queue too, so calls made before
//! the switch still go to the device they were made on.
//!
//! When Tether has nobody else to ask about a call, it asks this connection
//! ([`tether_core::terminal`]). The question goes to the view, which shows it in its status row
//! and takes the answer from the keyboard; the call waits for it.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use serde_json::{Map, Value, json};
use tether_core::terminal::{PasscodeReply, Question, Reply};

use super::gesture::{Gesture, Pos};
use super::toolbar::Action;
use crate::render::{DECLINED_PREFIX, NOBODY_HERE_PREFIX};
use crate::session::{Failure, Session, has_property};
use crate::terminal::Asker;

/// The most calls waiting behind the one that runs.
const MOST_WAITING: usize = 32;
/// How far one turn of the wheel moves the content, in points.
const WHEEL_STEP: f64 = 60.0;
/// How long the swipe that scrolls takes.
const WHEEL_SWIPE_MS: u64 = 250;
/// How far one turn of the wheel turns a watch's Digital Crown.
const CROWN_STEP: f64 = 30.0;

/// The screen a touch is on: its size in points when the frames say it, and which way it faces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub points: Option<(f64, f64)>,
    pub landscape: bool,
}

/// What the sidebar's device menu does to a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Manage {
    /// Start it; `cold` starts an Android emulator without its saved state.
    Boot {
        cold: bool,
    },
    Shutdown,
    Rename(String),
    Delete,
}

impl Manage {
    /// What the status row calls it, as the Mac's device menu does.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Boot { cold: false } => "Start",
            Self::Boot { cold: true } => "Cold Boot",
            Self::Shutdown => "Shut Down",
            Self::Rename(_) => "Rename",
            Self::Delete => "Delete",
        }
    }
}

/// One thing to do on the device.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    Gesture(Gesture, Screen),
    /// Turns of the wheel at a place: right and down are positive.
    Wheel(Pos, (f64, f64), Screen),
    /// Turns of the wheel on a watch, down positive.
    Crown(f64),
    Type(String),
    /// A `press_key` key name.
    Key(&'static str),
    Act(Action),
    /// Two fingers around a place: above 1 zooms in.
    Pinch(Pos, f64, Screen),
    /// The calls after this one go to this device.
    Retarget(Option<String>),
    /// The devices, for the sidebar.
    ListDevices,
    /// Whether the device is recording.
    RecordingStatus,
    /// A device menu action on the device with this id.
    Manage(Manage, String),
}

impl Call {
    /// What the status row calls it.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Gesture(Gesture::Tap(_), _) => "Tap",
            Self::Gesture(Gesture::LongPress(..), _) => "Long press",
            Self::Gesture(Gesture::Swipe(..), _) => "Swipe",
            Self::Gesture(Gesture::Drag(..), _) => "Drag",
            Self::Wheel(..) | Self::Crown(_) => "Scroll",
            Self::Type(_) => "Typing",
            Self::Key(_) => "Key",
            Self::Pinch(..) => "Pinch",
            Self::Retarget(_) | Self::RecordingStatus => "",
            Self::ListDevices => "Devices",
            Self::Manage(manage, _) => manage.label(),
            Self::Act(action) => match action {
                Action::Back => "Back",
                Action::Home => "Home",
                Action::Switcher => "App switcher",
                Action::Screenshot => "Screenshot",
                Action::Rotate | Action::RotateRight => "Rotate",
                Action::Fold => "Fold",
                Action::Unfold => "Unfold",
                Action::Lock => "Lock",
                Action::VolumeUp => "Volume up",
                Action::VolumeDown => "Volume down",
                Action::Record => "Record",
                Action::StopRecord => "Stop recording",
                Action::Siri => "Siri",
                Action::Fingerprint => "Fingerprint",
                Action::Keyboard | Action::Keys | Action::Devices | Action::Inspector => "",
            },
        }
    }

    /// Whether it needs the screen's size in points.
    fn needs_points(&self) -> Option<Screen> {
        match self {
            Self::Gesture(_, screen) | Self::Wheel(_, _, screen) | Self::Pinch(_, _, screen) => {
                Some(*screen)
            }
            _ => None,
        }
    }

    /// Takes `next` into this call when the two can be one: text typed in a row, turns of the
    /// wheel at the same place.
    fn merge(&mut self, next: &Call) -> bool {
        match (self, next) {
            (Self::Type(text), Self::Type(more)) => {
                text.push_str(more);
                true
            }
            (Self::Wheel(at, turns, screen), Self::Wheel(next_at, more, next_screen))
                if screen == next_screen
                    && (at.x - next_at.x).abs() < 0.02
                    && (at.y - next_at.y).abs() < 0.02 =>
            {
                turns.0 += more.0;
                turns.1 += more.1;
                true
            }
            (Self::Crown(turns), Self::Crown(more)) => {
                *turns += more;
                true
            }
            // One list or one question is as good as two in a row.
            (Self::ListDevices, Self::ListDevices)
            | (Self::RecordingStatus, Self::RecordingStatus) => true,
            _ => false,
        }
    }
}

/// The calls waiting, which the view adds to and the thread takes from.
#[derive(Debug, Default)]
struct Queue {
    calls: VecDeque<Call>,
    closed: bool,
}

impl Queue {
    /// Adds `call`, merged into the last one waiting when it can be; `false` when too many wait.
    fn push(&mut self, call: Call) -> bool {
        if let Some(last) = self.calls.back_mut()
            && last.merge(&call)
        {
            return true;
        }
        if self.calls.len() >= MOST_WAITING {
            return false;
        }
        self.calls.push_back(call);
        true
    }
}

/// What the thread tells the view.
#[derive(Debug)]
pub enum Notice {
    /// A call worked; what to show for it, if anything.
    Done(Option<String>),
    /// A call failed: what to show.
    Failed(String),
    /// The person declined a call.
    Declined(&'static str),
    /// Tether asks the person about a call: the answer goes back on the sender, `None` when
    /// nobody answers.
    Question(Question, Sender<Option<Reply>>),
    /// The `list_devices` table.
    Devices(String),
    /// The device is recording or not, and what to say about it (where the movie went).
    Recording(bool, Option<String>),
    /// A device menu action ended: on which device, whether it worked, and what to say.
    Managed {
        manage: Manage,
        device: String,
        worked: bool,
        text: Option<String>,
    },
}

/// Where calls go.
pub trait Controls {
    /// Queues `call`; `false` when it was dropped because too many wait.
    fn send(&mut self, call: Call) -> bool;
    /// What the thread has to say, if anything.
    fn take(&mut self) -> Option<Notice>;
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;

/// Calls made over a second connection, by a thread that owns it.
pub struct Sent {
    shared: Shared,
    notices: Receiver<Notice>,
}

impl Sent {
    /// Starts the thread. `connect` opens the connection, with the asker to give it, when the first
    /// call is made; `tools` are this Tether's and `device` is the one to name in each call.
    /// `wake` and `wake_to_ask` are written to whenever there is a notice and a question.
    pub fn start(
        connect: impl FnOnce(Box<dyn Asker>) -> Result<Session, Failure> + Send + 'static,
        tools: Vec<Value>,
        device: Option<String>,
        wake: impl Write + Send + 'static,
        wake_to_ask: impl Write + Send + 'static,
    ) -> Self {
        let shared: Shared = Arc::default();
        let (notify, notices) = channel();
        let asker = Box::new(ViewAsker {
            notices: notify.clone(),
            wake: wake_to_ask,
            wrap: Notice::Question,
        });
        let worker = Worker {
            shared: shared.clone(),
            notify,
            wake,
            tools,
            device,
            sizes: [None, None],
        };
        // Not joined: it ends when the view closes the queue, or with the process mid-call.
        std::thread::spawn(move || worker.run(connect, asker));
        Self { shared, notices }
    }
}

impl Controls for Sent {
    fn send(&mut self, call: Call) -> bool {
        let (queue, ready) = &*self.shared;
        let Ok(mut queue) = queue.lock() else {
            return false;
        };
        let sent = queue.push(call);
        ready.notify_one();
        sent
    }

    fn take(&mut self) -> Option<Notice> {
        self.notices.try_recv().ok()
    }
}

impl Drop for Sent {
    fn drop(&mut self) {
        let (queue, ready) = &*self.shared;
        if let Ok(mut queue) = queue.lock() {
            queue.closed = true;
            queue.calls.clear();
        }
        ready.notify_one();
    }
}

/// Puts Tether's questions to the view, as the notice `wrap` makes, and waits for the answer.
pub struct ViewAsker<W, N> {
    pub notices: Sender<N>,
    pub wake: W,
    pub wrap: fn(Question, Sender<Option<Reply>>) -> N,
}

impl<W: Write + Send, N: Send> Asker for ViewAsker<W, N> {
    fn ask(&mut self, question: &Question) -> Option<Reply> {
        let (answer, answered) = channel();
        self.notices
            .send((self.wrap)(question.clone(), answer))
            .ok()?;
        let _ = self.wake.write(&[0]);
        // A view that is gone drops the sender: nobody answers.
        answered.recv().ok().flatten()
    }

    /// Declined: the view shows what is typed into it. The answer the server gives then says to
    /// run `tether unlock --enter` in a terminal.
    fn ask_passcode(&mut self, _client: &str, _device: &str) -> Option<PasscodeReply> {
        Some(PasscodeReply::Declined)
    }
}

struct Worker<W> {
    shared: Shared,
    notify: Sender<Notice>,
    wake: W,
    tools: Vec<Value>,
    device: Option<String>,
    /// The screen's size in points, upright and turned, when the frames do not say it.
    sizes: [Option<(f64, f64)>; 2],
}

impl<W: Write> Worker<W> {
    fn run(
        mut self,
        connect: impl FnOnce(Box<dyn Asker>) -> Result<Session, Failure>,
        asker: Box<dyn Asker>,
    ) {
        let mut connect = Some((connect, asker));
        let mut session: Option<Session> = None;
        while let Some(call) = self.next() {
            if let Call::Retarget(device) = call {
                self.device = device;
                self.sizes = [None, None];
                continue;
            }
            if session.is_none()
                && let Some((connect, asker)) = connect.take()
            {
                match connect(asker) {
                    Ok(opened) => session = Some(opened),
                    Err(failure) => {
                        self.tell(Notice::Failed(format!(
                            "Could not connect to send it: {}",
                            failure.message
                        )));
                        continue;
                    }
                }
            }
            let Some(session) = session.as_mut() else {
                self.tell(Notice::Failed("Not connected.".into()));
                continue;
            };
            let notice = self.call(session, &call);
            self.tell(notice);
            // The list changes after any of these: the sidebar shows it at once.
            if matches!(call, Call::Manage(..)) {
                let notice = self.call(session, &Call::ListDevices);
                self.tell(notice);
            }
        }
    }

    /// The next call, waiting for one; `None` once the view is gone.
    fn next(&self) -> Option<Call> {
        let (queue, ready) = &*self.shared;
        let mut queue = queue.lock().ok()?;
        loop {
            if queue.closed {
                return None;
            }
            if let Some(call) = queue.calls.pop_front() {
                return Some(call);
            }
            queue = ready.wait(queue).ok()?;
        }
    }

    fn tell(&mut self, notice: Notice) {
        if self.notify.send(notice).is_ok() {
            let _ = self.wake.write(&[0]);
        }
    }

    fn call(&mut self, session: &mut Session, call: &Call) -> Notice {
        let points = match call.needs_points() {
            Some(Screen {
                points: Some(points),
                ..
            }) => Some(points),
            Some(Screen {
                points: None,
                landscape,
            }) => match self.size(session, landscape) {
                Some(points) => Some(points),
                None => return Notice::Failed("Could not tell the screen's size.".into()),
            },
            None => None,
        };
        let Some((tool, mut arguments)) = request(call, points.unwrap_or((0.0, 0.0))) else {
            return Notice::Done(None);
        };
        // A device menu action names its device itself.
        if let Some(device) = &self.device
            && !arguments.contains_key("device")
            && session
                .tool(tool)
                .is_some_and(|tool| has_property(tool, "device"))
        {
            arguments.insert("device".into(), json!(device));
        }
        if session.tool(tool).is_none() {
            return Notice::Failed(format!("This Tether does not offer {tool}."));
        }
        outcome(call, session.call_quietly(tool, arguments))
    }

    /// The screen's size in points from a screenshot, once for each way it faces, for a Tether
    /// whose frames do not give it.
    fn size(&mut self, session: &mut Session, landscape: bool) -> Option<(f64, f64)> {
        let slot = usize::from(landscape);
        if self.sizes[slot].is_none() {
            let mut arguments = Map::new();
            if let Some(device) = &self.device
                && self
                    .tools
                    .iter()
                    .find(|tool| tool.get("name").and_then(Value::as_str) == Some("screenshot"))
                    .is_some_and(|tool| has_property(tool, "device"))
            {
                arguments.insert("device".into(), json!(device));
            }
            let result = session.call("screenshot", arguments).ok()?;
            self.sizes[slot] = super::screenshot_points(&result);
        }
        self.sizes[slot]
    }
}

/// A point in the screen's points, to one decimal.
fn point(pos: Pos, points: (f64, f64)) -> Value {
    let round = |value: f64| (value * 10.0).round() / 10.0;
    json!({"x": round(pos.x * points.0), "y": round(pos.y * points.1)})
}

fn path(positions: &[Pos], points: (f64, f64)) -> Value {
    Value::Array(positions.iter().map(|pos| point(*pos, points)).collect())
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// The tool and arguments for `call` on a screen `points` in size; `None` for what is not sent.
fn request(call: &Call, points: (f64, f64)) -> Option<(&'static str, Map<String, Value>)> {
    let press = |button: &str| Some(("press_button", object(json!({"button": button}))));
    match call {
        Call::Gesture(Gesture::Tap(at), _) => Some(("tap", object(point(*at, points)))),
        Call::Gesture(Gesture::LongPress(at, held), _) => {
            let mut arguments = object(point(*at, points));
            arguments.insert("duration_ms".into(), json!(held));
            Some(("long_press", arguments))
        }
        Call::Gesture(Gesture::Swipe(positions, duration), _) => Some((
            "swipe",
            object(json!({"path": path(positions, points), "duration_ms": duration})),
        )),
        Call::Gesture(Gesture::Drag(positions, held, duration), _) => Some((
            "drag",
            object(json!({
                "path": path(positions, points),
                "hold_ms": held,
                "duration_ms": duration,
            })),
        )),
        Call::Wheel(at, (right, down), _) => {
            // The content follows the wheel, so the finger moves the other way, within the
            // screen.
            let (width, height) = points;
            let inside = |value: f64, most: f64| value.clamp(1.0, (most - 1.0).max(1.0));
            let from = (inside(at.x * width, width), inside(at.y * height, height));
            let to = (
                inside(from.0 - right * WHEEL_STEP, width),
                inside(from.1 - down * WHEEL_STEP, height),
            );
            if (to.0 - from.0).abs() < 1.0 && (to.1 - from.1).abs() < 1.0 {
                return None;
            }
            let start = Pos {
                x: from.0 / width,
                y: from.1 / height,
            };
            let end = Pos {
                x: to.0 / width,
                y: to.1 / height,
            };
            Some((
                "swipe",
                object(json!({
                    "path": path(&[start, end], points),
                    "duration_ms": WHEEL_SWIPE_MS,
                })),
            ))
        }
        Call::Crown(turns) => {
            let amount = (turns * CROWN_STEP).clamp(-1000.0, 1000.0);
            (amount != 0.0).then(|| ("rotate_crown", object(json!({"amount": amount}))))
        }
        Call::Pinch(at, scale, _) => {
            let mut arguments = object(point(*at, points));
            arguments.insert("scale".into(), json!((scale * 100.0).round() / 100.0));
            Some(("pinch", arguments))
        }
        Call::Retarget(_) => None,
        Call::ListDevices => Some(("list_devices", Map::new())),
        Call::RecordingStatus => Some(("recording_status", Map::new())),
        Call::Manage(manage, device) => {
            let mut arguments = object(json!({"device": device}));
            let tool = match manage {
                Manage::Boot { cold } => {
                    if *cold {
                        arguments.insert("cold_boot".into(), json!(true));
                    }
                    "boot_device"
                }
                Manage::Shutdown => "shutdown_device",
                Manage::Rename(name) => {
                    arguments.insert("name".into(), json!(name));
                    "rename_simulator"
                }
                Manage::Delete => "delete_simulator",
            };
            Some((tool, arguments))
        }
        Call::Type(text) => Some(("type_text", object(json!({"text": text})))),
        Call::Key(key) => Some(("press_key", object(json!({"key": key})))),
        Call::Act(action) => match action {
            Action::Back => Some(("go_back", Map::new())),
            Action::Home => press("home"),
            Action::Switcher => press("app_switcher"),
            Action::Lock => press("lock"),
            Action::VolumeUp => press("volume_up"),
            Action::VolumeDown => press("volume_down"),
            Action::Screenshot => Some(("save_screenshot", Map::new())),
            Action::Record => Some(("start_recording", Map::new())),
            Action::StopRecord => Some(("stop_recording", Map::new())),
            Action::Siri => press("siri"),
            Action::Fingerprint => Some((
                "system_action",
                object(json!({"action": "touch_fingerprint"})),
            )),
            Action::Rotate => Some(("rotate", object(json!({"orientation": "left"})))),
            Action::RotateRight => Some(("rotate", object(json!({"orientation": "right"})))),
            Action::Fold | Action::Unfold => {
                let value = if *action == Action::Fold {
                    "closed"
                } else {
                    "open"
                };
                Some((
                    "set_device_setting",
                    object(json!({"setting": "posture", "value": value})),
                ))
            }
            Action::Keyboard | Action::Keys | Action::Devices | Action::Inspector => None,
        },
    }
}

/// The first line of the result's first text.
fn first_line(result: &Value) -> Option<String> {
    result
        .get("content")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|block| block.get("text").and_then(Value::as_str))
        .and_then(|text| text.lines().next())
        .map(str::to_owned)
}

/// Every text of the result, one after another.
fn all_text(result: &Value) -> String {
    result
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// What the view shows for `call`'s result.
fn outcome(call: &Call, result: Result<Value, Failure>) -> Notice {
    let notice = said(call, result);
    match (call, notice) {
        // A device without recordings is simply not recording.
        (Call::RecordingStatus, Notice::Failed(_) | Notice::Declined(_)) => Notice::Done(None),
        (Call::Manage(manage, device), Notice::Failed(text)) => Notice::Managed {
            manage: manage.clone(),
            device: device.clone(),
            worked: false,
            text: Some(text),
        },
        (Call::Manage(manage, device), Notice::Declined(label)) => Notice::Managed {
            manage: manage.clone(),
            device: device.clone(),
            worked: false,
            text: Some(format!("{label} declined.")),
        },
        (_, notice) => notice,
    }
}

fn said(call: &Call, result: Result<Value, Failure>) -> Notice {
    let label = call.label();
    let result = match result {
        Ok(result) => result,
        Err(failure) => return Notice::Failed(format!("{label}: {}", failure.message)),
    };
    let text = first_line(&result);
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        let text = text.unwrap_or_else(|| "it failed.".into());
        if text.starts_with(DECLINED_PREFIX) {
            return Notice::Declined(label);
        }
        if text.starts_with(NOBODY_HERE_PREFIX) {
            return Notice::Failed(format!("{label}: nobody was here to approve it."));
        }
        return Notice::Failed(format!("{label}: {text}"));
    }
    match call {
        Call::ListDevices => return Notice::Devices(all_text(&result)),
        Call::RecordingStatus => {
            let active = first_line(&result)
                .and_then(|line| serde_json::from_str::<Value>(&line).ok())
                .and_then(|line| line.get("active").and_then(Value::as_bool));
            return Notice::Recording(active == Some(true), None);
        }
        Call::Act(Action::Record) => return Notice::Recording(true, text),
        Call::Act(Action::StopRecord) => return Notice::Recording(false, text),
        Call::Manage(manage, device) => {
            return Notice::Managed {
                manage: manage.clone(),
                device: device.clone(),
                worked: true,
                text,
            };
        }
        _ => {}
    }
    // What a screenshot, a turn or a fold did is worth saying; a tap is seen on the screen.
    let says = matches!(
        call,
        Call::Act(
            Action::Screenshot
                | Action::Rotate
                | Action::RotateRight
                | Action::Fold
                | Action::Unfold
        )
    );
    Notice::Done(text.filter(|_| says))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn pos(x: f64, y: f64) -> Pos {
        Pos { x, y }
    }

    const UPRIGHT: Screen = Screen {
        points: Some((400.0, 800.0)),
        landscape: false,
    };

    #[test]
    fn typing_and_the_wheel_merge_while_a_call_runs() {
        let mut queue = Queue::default();
        assert!(queue.push(Call::Type("he".into())));
        assert!(queue.push(Call::Type("llo".into())));
        assert!(queue.push(Call::Key("return")));
        assert!(queue.push(Call::Wheel(pos(0.5, 0.5), (0.0, 1.0), UPRIGHT)));
        assert!(queue.push(Call::Wheel(pos(0.505, 0.5), (0.0, 2.0), UPRIGHT)));
        // Somewhere else: a call of its own.
        assert!(queue.push(Call::Wheel(pos(0.1, 0.1), (0.0, 1.0), UPRIGHT)));
        assert_eq!(
            Vec::from(queue.calls.clone()),
            [
                Call::Type("hello".into()),
                Call::Key("return"),
                Call::Wheel(pos(0.5, 0.5), (0.0, 3.0), UPRIGHT),
                Call::Wheel(pos(0.1, 0.1), (0.0, 1.0), UPRIGHT),
            ]
        );
        // Taps never merge, and the queue stops growing.
        let tap = Call::Gesture(Gesture::Tap(pos(0.5, 0.5)), UPRIGHT);
        for _ in queue.calls.len()..MOST_WAITING {
            assert!(queue.push(tap.clone()));
        }
        assert!(!queue.push(tap.clone()));
        assert_eq!(queue.calls.len(), MOST_WAITING);
        // Text still merges into the last one waiting when it is text.
        let mut queue = Queue::default();
        for _ in 0..1000 {
            assert!(queue.push(Call::Type("a".into())));
        }
        assert_eq!(queue.calls.len(), 1);
    }

    #[test]
    fn gestures_become_calls_in_points() {
        let points = (400.0, 800.0);
        let tap = Call::Gesture(Gesture::Tap(pos(0.25, 0.5)), UPRIGHT);
        assert_eq!(
            request(&tap, points),
            Some(("tap", object(json!({"x": 100.0, "y": 400.0}))))
        );
        let long = Call::Gesture(Gesture::LongPress(pos(0.0, 1.0), 900), UPRIGHT);
        assert_eq!(
            request(&long, points),
            Some((
                "long_press",
                object(json!({"x": 0.0, "y": 800.0, "duration_ms": 900}))
            ))
        );
        let swipe = Call::Gesture(
            Gesture::Swipe(vec![pos(0.5, 1.0), pos(0.5, 0.5)], 250),
            UPRIGHT,
        );
        assert_eq!(
            request(&swipe, points),
            Some((
                "swipe",
                object(json!({
                    "path": [{"x": 200.0, "y": 800.0}, {"x": 200.0, "y": 400.0}],
                    "duration_ms": 250,
                }))
            ))
        );
        let drag = Call::Gesture(
            Gesture::Drag(vec![pos(0.1, 0.1), pos(0.9, 0.1)], 800, 300),
            UPRIGHT,
        );
        assert_eq!(
            request(&drag, points),
            Some((
                "drag",
                object(json!({
                    "path": [{"x": 40.0, "y": 80.0}, {"x": 360.0, "y": 80.0}],
                    "hold_ms": 800,
                    "duration_ms": 300,
                }))
            ))
        );
    }

    #[test]
    fn the_wheel_moves_the_content_from_the_pointer() {
        let points = (400.0, 800.0);
        // Two turns down: the finger goes up 120 points.
        let down = Call::Wheel(pos(0.5, 0.5), (0.0, 2.0), UPRIGHT);
        assert_eq!(
            request(&down, points),
            Some((
                "swipe",
                object(json!({
                    "path": [{"x": 200.0, "y": 400.0}, {"x": 200.0, "y": 280.0}],
                    "duration_ms": WHEEL_SWIPE_MS,
                }))
            ))
        );
        // Near the top, the stroke stops at the screen's edge; at the edge, there is none.
        let near = Call::Wheel(pos(0.5, 0.05), (0.0, 2.0), UPRIGHT);
        let (_, arguments) = request(&near, points).unwrap();
        assert_eq!(arguments["path"][1], json!({"x": 200.0, "y": 1.0}));
        let edge = Call::Wheel(pos(0.5, 0.0), (0.0, 2.0), UPRIGHT);
        assert_eq!(request(&edge, (400.0, 800.0)), None);
        // A watch turns its crown instead, down toward the end of a list.
        assert_eq!(
            request(&Call::Crown(2.0), points),
            Some(("rotate_crown", object(json!({"amount": 60.0}))))
        );
        assert_eq!(request(&Call::Crown(0.0), points), None);
    }

    #[test]
    fn keys_and_buttons_become_their_tools() {
        let points = (0.0, 0.0);
        assert_eq!(
            request(&Call::Type("hi".into()), points),
            Some(("type_text", object(json!({"text": "hi"}))))
        );
        assert_eq!(
            request(&Call::Key("return"), points),
            Some(("press_key", object(json!({"key": "return"}))))
        );
        let act = |action| request(&Call::Act(action), points).unwrap();
        assert_eq!(act(Action::Back), ("go_back", Map::new()));
        assert_eq!(
            act(Action::Home),
            ("press_button", object(json!({"button": "home"})))
        );
        assert_eq!(
            act(Action::Switcher),
            ("press_button", object(json!({"button": "app_switcher"})))
        );
        assert_eq!(act(Action::Screenshot), ("save_screenshot", Map::new()));
        assert_eq!(
            act(Action::RotateRight),
            ("rotate", object(json!({"orientation": "right"})))
        );
        assert_eq!(
            act(Action::Fold),
            (
                "set_device_setting",
                object(json!({"setting": "posture", "value": "closed"}))
            )
        );
        assert_eq!(request(&Call::Act(Action::Keyboard), points), None);
    }

    fn text(text: &str, error: bool) -> Value {
        json!({"isError": error, "content": [{"type": "text", "text": text}]})
    }

    #[test]
    fn results_become_short_status_lines() {
        let tap = Call::Gesture(Gesture::Tap(pos(0.5, 0.5)), UPRIGHT);
        assert!(matches!(
            outcome(&tap, Ok(text("Tapped at (200, 400).", false))),
            Notice::Done(None)
        ));
        let screenshot = Call::Act(Action::Screenshot);
        let saved = "Saved a 1206×2622 PNG screenshot of Test iPhone to /Users/someone/a.png.";
        assert!(matches!(
            outcome(&screenshot, Ok(text(saved, false))),
            Notice::Done(Some(line)) if line == saved
        ));
        let declined = format!("{DECLINED_PREFIX}tap.");
        assert!(matches!(
            outcome(&tap, Ok(text(&declined, true))),
            Notice::Declined("Tap")
        ));
        let nobody = format!("{NOBODY_HERE_PREFIX}approve it.");
        assert!(matches!(
            outcome(&tap, Ok(text(&nobody, true))),
            Notice::Failed(line) if line == "Tap: nobody was here to approve it."
        ));
        assert!(matches!(
            outcome(&tap, Ok(text("No such device.\nMore.", true))),
            Notice::Failed(line) if line == "Tap: No such device."
        ));
        assert!(matches!(
            outcome(&tap, Err(Failure::new(1, "Tether closed the connection."))),
            Notice::Failed(line) if line == "Tap: Tether closed the connection."
        ));
    }

    #[test]
    fn device_actions_recordings_and_pinches_become_their_tools() {
        let points = (400.0, 800.0);
        let id = "00000000-0000-0000-0000-00000000A001".to_owned();
        let manage = |manage| request(&Call::Manage(manage, id.clone()), points).unwrap();
        assert_eq!(
            manage(Manage::Boot { cold: false }),
            ("boot_device", object(json!({"device": id})))
        );
        assert_eq!(
            manage(Manage::Boot { cold: true }),
            (
                "boot_device",
                object(json!({"device": id, "cold_boot": true}))
            )
        );
        assert_eq!(
            manage(Manage::Shutdown),
            ("shutdown_device", object(json!({"device": id})))
        );
        assert_eq!(
            manage(Manage::Rename("Test Phone".into())),
            (
                "rename_simulator",
                object(json!({"device": id, "name": "Test Phone"}))
            )
        );
        assert_eq!(
            manage(Manage::Delete),
            ("delete_simulator", object(json!({"device": id})))
        );
        assert_eq!(
            request(&Call::ListDevices, points),
            Some(("list_devices", Map::new()))
        );
        assert_eq!(
            request(&Call::RecordingStatus, points),
            Some(("recording_status", Map::new()))
        );
        assert_eq!(request(&Call::Retarget(Some(id.clone())), points), None);
        let act = |action| request(&Call::Act(action), points).unwrap();
        assert_eq!(act(Action::Record), ("start_recording", Map::new()));
        assert_eq!(act(Action::StopRecord), ("stop_recording", Map::new()));
        assert_eq!(
            act(Action::Siri),
            ("press_button", object(json!({"button": "siri"})))
        );
        assert_eq!(
            act(Action::Fingerprint),
            (
                "system_action",
                object(json!({"action": "touch_fingerprint"}))
            )
        );
        assert_eq!(
            request(&Call::Pinch(pos(0.25, 0.5), 1.0 / 1.25, UPRIGHT), points),
            Some((
                "pinch",
                object(json!({"x": 100.0, "y": 400.0, "scale": 0.8}))
            ))
        );
    }

    #[test]
    fn device_and_recording_results_become_notices() {
        let table = "id | name\n--- | ---\nA | Test iPhone";
        assert!(matches!(
            outcome(&Call::ListDevices, Ok(text(table, false))),
            Notice::Devices(all) if all == table
        ));
        let status = Call::RecordingStatus;
        assert!(matches!(
            outcome(&status, Ok(text(r#"{"active":true}"#, false))),
            Notice::Recording(true, None)
        ));
        // Tether without recordings for this device: simply not recording.
        assert!(matches!(
            outcome(&status, Ok(text("Recording is not available here.", true))),
            Notice::Done(None)
        ));
        let saved = "Saved the recording of Test iPhone to /Users/someone/a.mov.";
        assert!(matches!(
            outcome(&Call::Act(Action::StopRecord), Ok(text(saved, false))),
            Notice::Recording(false, Some(line)) if line == saved
        ));
        let delete = Call::Manage(Manage::Delete, "A".into());
        let declined = format!("{DECLINED_PREFIX}delete_simulator.");
        assert!(matches!(
            outcome(&delete, Ok(text(&declined, true))),
            Notice::Managed { manage: Manage::Delete, worked: false, text: Some(line), .. }
                if line == "Delete declined."
        ));
        assert!(matches!(
            outcome(&delete, Ok(text("Deleted Test iPad.", false))),
            Notice::Managed { worked: true, device, .. } if device == "A"
        ));
        let boot = Call::Manage(Manage::Boot { cold: false }, "A".into());
        assert!(matches!(
            outcome(&boot, Ok(text("No runtime.", true))),
            Notice::Managed { worked: false, text: Some(line), .. } if line.ends_with("No runtime.")
        ));
    }

    #[derive(Clone)]
    struct Wakes(Arc<Mutex<usize>>);

    impl Write for Wakes {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            *self.0.lock().unwrap() += 1;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_question_goes_to_the_view_and_its_answer_back() {
        let (notify, notices) = channel();
        let wakes = Wakes(Arc::default());
        let mut asker = ViewAsker {
            notices: notify,
            wake: wakes.clone(),
            wrap: Notice::Question,
        };
        let question = Question::Approve {
            client: "tether-cli".into(),
            tool: "tap".into(),
            title: "Tap on Test iPhone?".into(),
            detail: None,
            erases_data: false,
        };
        let view = std::thread::spawn(move || {
            let Ok(Notice::Question(asked, answer)) = notices.recv_timeout(Duration::from_secs(5))
            else {
                panic!("no question");
            };
            answer.send(Some(Reply::Yes)).unwrap();
            asked
        });
        assert_eq!(asker.ask(&question), Some(Reply::Yes));
        assert_eq!(view.join().unwrap(), question);
        assert_eq!(*wakes.0.lock().unwrap(), 1);

        // A view that goes away without answering: nobody answered.
        let (notify, notices) = channel();
        let mut asker = ViewAsker {
            notices: notify,
            wake: wakes,
            wrap: Notice::Question,
        };
        let view = std::thread::spawn(move || drop(notices.recv()));
        assert_eq!(asker.ask(&question), None);
        view.join().unwrap();
    }
}
