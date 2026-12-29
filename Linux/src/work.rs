//! What happens away from the window, so that it never waits for a device: one thread looks at the
//! devices and the chosen one's screen, one does what the person asks, in order, and starting or
//! stopping a simulator, which can take minutes, gets a thread of its own.

use std::collections::VecDeque;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{Value, json};

use crate::host::{Answer, Failure, Host, Place};

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub model: String,
    pub platform: String,
    pub os: String,
    pub running: bool,
    /// Why it cannot be used now, in the host's words.
    pub unavailable: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    pub role: String,
    pub label: String,
    pub value: String,
}

/// One picture of a screen.
pub struct Frame {
    /// The screen's size in points, which touches are given in.
    pub points: (f32, f32),
    pub pixels: (u32, u32),
    pub rgba: Vec<u8>,
}

/// Something to do on a device. Places are in points on its screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Tap(f32, f32),
    Swipe {
        from: (f32, f32),
        to: (f32, f32),
        took: Duration,
    },
    /// Turns of the wheel at a place: how far the content moves right and down, on a screen of
    /// this size.
    Scroll {
        at: (f32, f32),
        by: (f32, f32),
        screen: (f32, f32),
    },
    Type(String),
    Key {
        name: String,
        modifiers: Vec<&'static str>,
    },
    Button(&'static str),
}

/// What the window learns.
pub enum News {
    Devices(Vec<Device>),
    /// There is no connection to the host, and why.
    Lost(String),
    Frame(String, Frame),
    /// The screen of this device cannot be shown, and why.
    Blind(String, String),
    Elements(String, Vec<Element>),
    /// How the last thing the person did ended.
    Acted(Answer<()>),
    /// The device with this id started or stopped, or did not.
    Powered(String, Answer<()>),
}

// MARK: Looking

/// What the looking thread should look at, set from the window.
pub struct Eyes {
    wanted: Mutex<Wanted>,
    changed: Condvar,
}

#[derive(Clone, Default, PartialEq)]
struct Wanted {
    device: String,
    /// The longer side of the picture as the window shows it, in pixels.
    edge: u32,
    hidden: bool,
    closed: bool,
    /// Counts the reasons to look again at once.
    nudges: u64,
}

/// Asked for until the window has shown a picture and knows how large that is.
const FIRST_EDGE: u32 = 1536;

impl Eyes {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            wanted: Mutex::new(Wanted {
                edge: FIRST_EDGE,
                ..Wanted::default()
            }),
            changed: Condvar::new(),
        })
    }

    fn set(&self, change: impl FnOnce(&mut Wanted)) {
        change(&mut self.wanted.lock().unwrap_or_else(PoisonError::into_inner));
        self.changed.notify_all();
    }

    pub fn device(&self, id: &str) {
        self.set(|wanted| wanted.device = id.into());
    }

    /// Rounded up, so that resizing the window does not ask for a new picture at every step.
    pub fn edge(&self, pixels: f32) {
        self.set(|wanted| wanted.edge = (pixels.clamp(256.0, 8192.0) as u32).next_multiple_of(128));
    }

    pub fn hidden(&self, hidden: bool) {
        self.set(|wanted| wanted.hidden = hidden);
    }

    pub fn nudge(&self) {
        self.set(|wanted| wanted.nudges += 1);
    }

    pub fn close(&self) {
        self.set(|wanted| wanted.closed = true);
    }

    fn wanted(&self) -> Wanted {
        self.wanted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Waits, but not past a change of what is wanted.
    fn rest(&self, since: &Wanted, longest: Duration) {
        let guard = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self
            .changed
            .wait_timeout_while(guard, longest, |now| now == since);
    }
}

const LIST_EVERY: Duration = Duration::from_secs(2);
/// Unchanged pictures in a row after which the screen counts as settled.
const SETTLED: u32 = 2;

/// Looks until the window closes.
pub fn look(place: &Place, eyes: &Eyes, tell: impl Fn(News)) {
    let mut host = None;
    let mut view = View::default();
    loop {
        let wanted = eyes.wanted();
        if wanted.closed {
            return;
        }
        if wanted.hidden {
            eyes.rest(&wanted, Duration::from_secs(3600));
            continue;
        }
        let pause = match view.step(place, &mut host, &wanted, &tell) {
            Ok(pause) => pause,
            Err(why) => {
                host = None;
                view = View::default();
                tell(News::Lost(why));
                LIST_EVERY
            }
        };
        eyes.rest(&wanted, pause);
    }
}

#[derive(Default)]
struct View {
    listed: Option<Instant>,
    running: Vec<String>,
    device: String,
    edge: u32,
    /// The host's name for the picture shown now.
    have: Option<String>,
    unchanged: u32,
    nudges: u64,
}

impl View {
    /// Looks once and says how long to wait before the next look.
    fn step(
        &mut self,
        place: &Place,
        host: &mut Option<Host>,
        wanted: &Wanted,
        tell: &impl Fn(News),
    ) -> Answer<Duration> {
        let host = match host {
            Some(host) => host,
            None => host.insert(place.connect_or_start()?),
        };
        let nudged = self.nudges != wanted.nudges;
        self.nudges = wanted.nudges;
        if nudged {
            self.unchanged = 0;
        }
        if nudged || self.listed.is_none_or(|at| at.elapsed() >= LIST_EVERY) {
            let devices = parse_devices(&host.json("list_devices", &json!({"format": "json"}))?);
            self.listed = Some(Instant::now());
            self.running = devices
                .iter()
                .filter(|device| device.running)
                .map(|device| device.id.clone())
                .collect();
            tell(News::Devices(devices));
        }
        if self.device != wanted.device || !self.running.contains(&wanted.device) {
            self.device.clone_from(&wanted.device);
            self.have = None;
        }
        if self.edge != wanted.edge {
            self.edge = wanted.edge;
            self.have = None;
        }
        if !self.running.contains(&self.device) {
            return Ok(LIST_EVERY);
        }
        match self.frame(host) {
            Ok(Some(frame)) => {
                self.unchanged = 0;
                tell(News::Frame(self.device.clone(), frame));
            }
            Ok(None) => self.unchanged = self.unchanged.saturating_add(1),
            Err(Failure::Gone) => return Err(Failure::Gone.into()),
            Err(Failure::Refused(why)) => {
                self.have = None;
                tell(News::Blind(self.device.clone(), why));
                return Ok(Duration::from_secs(1));
            }
        }
        if self.unchanged == SETTLED {
            match host.json(
                "describe_ui",
                &json!({"device": self.device, "format": "json"}),
            ) {
                Ok(tree) => tell(News::Elements(self.device.clone(), parse_elements(&tree))),
                Err(Failure::Gone) => return Err(Failure::Gone.into()),
                // The picture is there, and the list follows with the next change.
                Err(Failure::Refused(_)) => {}
            }
        }
        // Asking costs the simulator work, so a screen where nothing happens is asked less often.
        Ok(Duration::from_millis(match self.unchanged {
            0 => 10,
            1..20 => 60,
            _ => 300,
        }))
    }

    /// The screen, or nothing when it is still the one shown.
    fn frame(&mut self, host: &mut Host) -> Result<Option<Frame>, Failure> {
        let mut arguments = json!({
            "device": self.device, "resolution": "native", "max_long_edge": self.edge,
        });
        if let Some(have) = &self.have {
            arguments["have"] = json!(have);
        }
        let said = host.call("watch_frame", &arguments)?;
        let facts: Value = serde_json::from_str(&said.text).unwrap_or_default();
        let Some(picture) = said.picture else {
            return Ok(None);
        };
        let side = |key: &str| facts[key].as_f64().filter(|side| *side >= 1.0);
        let unreadable = || Failure::Refused("The picture of the screen could not be read.".into());
        let points = side("point_width").zip(side("point_height"));
        let (width, height) = points.ok_or_else(unreadable)?;
        let (pixels, rgba) = decode(&picture).ok_or_else(unreadable)?;
        self.have = facts["frame"].as_str().map(str::to_owned);
        Ok(Some(Frame {
            points: (width as f32, height as f32),
            pixels,
            rgba,
        }))
    }
}

fn decode(data: &str) -> Option<((u32, u32), Vec<u8>)> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    (info.color_type == png::ColorType::Rgba).then_some(((info.width, info.height), rgba))
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().into()
}

pub fn parse_devices(list: &Value) -> Vec<Device> {
    let rows = list["devices"].as_array().into_iter().flatten();
    rows.map(|row| Device {
        id: text(&row["id"]),
        name: text(&row["name"]),
        model: text(&row["model"]),
        platform: text(&row["platform"]),
        os: text(&row["os"]),
        running: row["state"] == "booted",
        unavailable: row["unavailable_reason"].as_str().map(str::to_owned),
    })
    .collect()
}

/// The elements that say something, in reading order.
pub fn parse_elements(tree: &Value) -> Vec<Element> {
    fn push(node: &Value, out: &mut Vec<Element>) {
        for child in node["children"].as_array().into_iter().flatten() {
            let element = Element {
                role: text(&child["role"]),
                label: text(&child["label"]),
                value: text(&child["value"]),
            };
            if !element.label.is_empty() || !element.value.is_empty() {
                out.push(element);
            }
            push(child, out);
        }
    }
    let mut out = Vec::new();
    push(&tree["root"], &mut out);
    out
}

// MARK: Doing

/// Adds `act` to what waits. Typing and turns of the wheel that follow each other become one, so
/// that a slow device does not fall behind the person.
fn queue(waiting: &mut VecDeque<(String, Act)>, device: String, act: Act) {
    if let Some((before, last)) = waiting.back_mut()
        && *before == device
    {
        match (last, &act) {
            (Act::Type(text), Act::Type(more)) => return text.push_str(more),
            (Act::Scroll { by, .. }, Act::Scroll { by: more, .. }) => {
                by.0 += more.0;
                by.1 += more.1;
                return;
            }
            _ => {}
        }
    }
    waiting.push_back((device, act));
}

/// Does what is asked, one after the other, until the window closes.
pub fn act(place: &Place, eyes: &Eyes, asks: &Receiver<(String, Act)>, tell: impl Fn(News)) {
    let mut host: Option<Host> = None;
    let mut waiting = VecDeque::new();
    loop {
        if waiting.is_empty() {
            let Ok((device, act)) = asks.recv() else {
                return;
            };
            queue(&mut waiting, device, act);
        }
        for (device, act) in asks.try_iter() {
            queue(&mut waiting, device, act);
        }
        let Some((device, act)) = waiting.pop_front() else {
            continue;
        };
        let Some((tool, arguments)) = request(&device, &act) else {
            continue;
        };
        let mut attempt = || -> Result<(), Failure> {
            let open = match &mut host {
                Some(open) => open,
                None => host.insert(place.connect().map_err(|_| Failure::Gone)?),
            };
            open.call(tool, &arguments).map(drop)
        };
        let result = attempt();
        if result == Err(Failure::Gone) {
            // Not tried again: the device may have done it before the connection ended.
            host = None;
        }
        tell(News::Acted(result.map_err(Into::into)));
        eyes.nudge();
    }
}

/// The tool and arguments for `act`, or nothing for a scroll that goes nowhere.
fn request(device: &str, act: &Act) -> Option<(&'static str, Value)> {
    let swipe = |from: (f32, f32), to: (f32, f32), took: Duration| {
        (
            "swipe",
            json!({
                "device": device,
                "from_x": from.0.floor(), "from_y": from.1.floor(),
                "to_x": to.0.floor(), "to_y": to.1.floor(),
                "duration_ms": took.as_millis().clamp(50, 2000) as u64,
            }),
        )
    };
    Some(match act {
        Act::Tap(x, y) => (
            "tap",
            json!({"device": device, "x": x.floor(), "y": y.floor()}),
        ),
        Act::Swipe { from, to, took } => swipe(*from, *to, *took),
        Act::Scroll { at, by, screen } => {
            if by.0.hypot(by.1) < 4.0 {
                return None;
            }
            let inside = |place: f32, side: f32| place.clamp(1.0, (side - 1.0).max(1.0));
            let to = (inside(at.0 + by.0, screen.0), inside(at.1 + by.1, screen.1));
            swipe(*at, to, Duration::from_millis(200))
        }
        Act::Type(text) => ("type_text", json!({"device": device, "text": text})),
        Act::Key { name, modifiers } => (
            "press_key",
            json!({"device": device, "key": name, "modifiers": modifiers}),
        ),
        Act::Button(button) => ("press_button", json!({"device": device, "button": button})),
    })
}

/// Starts or stops a simulator and says how it went.
pub fn power(place: Place, eyes: Arc<Eyes>, device: String, on: bool, tell: impl Fn(News)) {
    let tool = if on { "boot_device" } else { "shutdown_device" };
    let result = place.connect().and_then(|mut host| {
        host.call(tool, &json!({"device": device}))
            .map(drop)
            .map_err(Into::into)
    });
    tell(News::Powered(device, result));
    eyes.nudge();
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc::channel;

    use super::*;

    /// A host with one running phone, whose screen never changes. It is gone once it has told
    /// what is on it.
    fn serve(listener: &UnixListener, asked: &std::sync::mpsc::Sender<Value>) {
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, 2, 4);
        encoder.set_color(png::ColorType::Rgb);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[200; 24]).unwrap();
        writer.finish().unwrap();
        let picture = base64::engine::general_purpose::STANDARD.encode(png);

        let (stream, _) = listener.accept().unwrap();
        let mut answers = stream.try_clone().unwrap();
        for line in BufReader::new(stream).lines() {
            let message: Value = serde_json::from_str(&line.unwrap()).unwrap();
            if message["id"].is_null() {
                continue;
            }
            let said = |value: Value| json!({"type": "text", "text": value.to_string()});
            let arguments = &message["params"]["arguments"];
            let tool = message["params"]["name"].as_str().unwrap_or_default();
            let content = match tool {
                "list_devices" => vec![said(json!({"devices": [
                    {"id": "a", "name": "Phone", "state": "booted"}]}))],
                "watch_frame" if arguments["have"] == "one" => {
                    vec![said(json!({"frame": "one", "unchanged": true}))]
                }
                "watch_frame" => vec![
                    json!({"type": "image", "data": picture, "mimeType": "image/png"}),
                    said(json!({"frame": "one", "point_width": 100, "point_height": 200})),
                ],
                "describe_ui" => vec![said(json!({"root": {"children": [
                    {"role": "Button", "label": "Reserve"}]}}))],
                _ => Vec::new(),
            };
            asked.send(message["params"].clone()).unwrap();
            let note = json!({"jsonrpc": "2.0", "method": "notifications/message"});
            let answer = json!({"id": message["id"], "result": {"content": content}});
            writeln!(answers, "{note}\n{answer}").unwrap();
            if tool == "describe_ui" {
                return;
            }
        }
    }

    #[test]
    fn looks_at_the_chosen_device_and_says_when_the_host_is_gone() {
        let folder = std::env::temp_dir().join(format!("tether-window-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let socket = folder.join("mcp.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (tell_asked, asked) = channel();
        let host = std::thread::spawn(move || serve(&listener, &tell_asked));

        let place = Place {
            application: String::new(),
            socket,
            daemon: None,
            may_start: false,
        };
        let eyes = Eyes::new();
        let (tell, news) = channel();
        let looking = {
            let eyes = eyes.clone();
            std::thread::spawn(move || look(&place, &eyes, move |news| tell.send(news).unwrap()))
        };
        let next = || news.recv_timeout(Duration::from_secs(10)).unwrap();
        let News::Devices(devices) = next() else {
            panic!("the devices come first")
        };
        assert_eq!(devices[0].name, "Phone");
        // The window chooses one, before it knows how large it will show it.
        eyes.device("a");
        let News::Frame(device, frame) = next() else {
            panic!("then the picture")
        };
        assert_eq!((device.as_str(), frame.pixels), ("a", (2, 4)));
        assert_eq!((frame.points, frame.rgba.len()), ((100.0, 200.0), 32));
        let News::Elements(_, elements) = next() else {
            panic!("then what is on it, once it rests")
        };
        assert_eq!(elements[0].label, "Reserve");
        let News::Lost(why) = next() else {
            panic!("then the host is gone")
        };
        assert!(!why.is_empty());

        eyes.close();
        looking.join().unwrap();
        host.join().unwrap();
        std::fs::remove_dir_all(folder).unwrap();
        let tools: Vec<Value> = asked.try_iter().map(|call| call["name"].clone()).collect();
        assert_eq!(
            tools.iter().filter(|tool| *tool == "describe_ui").count(),
            1
        );
    }

    #[test]
    fn typing_and_scrolling_that_wait_become_one_and_keep_their_order() {
        let mut waiting = VecDeque::new();
        let scroll = |down| Act::Scroll {
            at: (10.0, 10.0),
            by: (0.0, down),
            screen: (300.0, 600.0),
        };
        let acts = [
            Act::Type("a".into()),
            Act::Type("b".into()),
            Act::Tap(1.0, 1.0),
            Act::Type("c".into()),
            scroll(-40.0),
            scroll(-20.0),
        ];
        for act in acts {
            queue(&mut waiting, "a".into(), act);
        }
        queue(&mut waiting, "b".into(), scroll(-1.0));
        let acts: Vec<Act> = waiting.into_iter().map(|(_, act)| act).collect();
        assert_eq!(
            acts,
            [
                Act::Type("ab".into()),
                Act::Tap(1.0, 1.0),
                Act::Type("c".into()),
                scroll(-60.0),
                scroll(-1.0),
            ]
        );
    }

    #[test]
    fn a_small_scroll_is_not_sent_and_a_long_one_stays_on_the_screen() {
        let scroll = |down| Act::Scroll {
            at: (100.0, 50.0),
            by: (0.0, down),
            screen: (300.0, 600.0),
        };
        assert_eq!(request("a", &scroll(2.0)), None);
        let (tool, arguments) = request("a", &scroll(-400.0)).unwrap();
        assert_eq!(tool, "swipe");
        assert_eq!(
            (&arguments["to_x"], &arguments["to_y"]),
            (&json!(100.0), &json!(1.0))
        );
    }

    #[test]
    fn reads_the_devices_and_the_elements_that_say_something() {
        let devices = parse_devices(&json!({"devices": [
            {"id": "a", "name": "Phone", "state": "booted"},
            {"id": "b", "name": "Tablet", "state": "unavailable", "unavailable_reason": "Paused."},
        ]}));
        assert!(devices[0].running && !devices[1].running);
        assert_eq!(devices[1].unavailable.as_deref(), Some("Paused."));
        let elements = parse_elements(&json!({"root": {"children": [
            {"role": "Other", "label": null, "children": [
                {"role": "Button", "label": "Reserve", "value": null, "children": []}]}]}}));
        assert_eq!(elements.len(), 1);
        assert_eq!(elements[0].label, "Reserve");
    }

    #[test]
    fn waiting_for_a_look_ends_when_the_person_chooses_another_device() {
        let eyes = Eyes::new();
        let before = eyes.wanted();
        eyes.device("b");
        let began = Instant::now();
        eyes.rest(&before, Duration::from_secs(5));
        assert!(began.elapsed() < Duration::from_secs(1));
    }
}
