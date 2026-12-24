//! The person's side of `tether watch` when it controls the device: the toolbar row, the sidebar
//! of devices, the mouse over the picture, the keyboard, and Tether's questions about calls.
//!
//! Keys are the viewer's shortcuts (each toolbar button's key, `?` for the list, `q` to quit)
//! until the Keyboard button is on; then what is typed goes to the device, Control-] gives the
//! keyboard back and Control-C still quits. Tab moves the keyboard between the sidebar and the
//! mirror: in the sidebar the arrows, j, k, `/`, Return and Space are its own, and the other keys
//! stay the toolbar's. A question from Tether is shown in the status row, anything typed before
//! it appeared is thrown away, and only y, n, Return or Esc answer it; the viewer's own questions
//! (shut down this device? its new name?) are asked the same way.
//!
//! The mouse acts on what is under it: a button, a device in the sidebar, the inspector, or the
//! screen. With Control held the wheel pinches; with Option held a drag moves a zoomed screen
//! around.
//!
//! The inspector (I) takes the keyboard as the sidebar does: Tab reaches it, number keys and
//! `[` `]` choose its tab, and its tab has the keys it lists in the status row. Its questions
//! (a menu of actions, a path to type) are asked in the status row too, and Tether's questions
//! about its calls wait there behind any question already shown.

use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use tether_core::terminal::{Question, Reply};

use super::control::{Call, Controls, Manage, Notice, Screen as Facing};
use super::frame::{self, Area, Bezel, Family};
use super::gesture::{Gesture, Map, Pincher, Spot, Tracker};
use super::input::{self, Button as MouseButton, Input, Key, MouseKind, Parser};
use super::inspector::{self, Back, Context, Effects, Inspector, Mirror, Ui};
use super::kitty::{Cells, Window};
use super::outline::Outline;
use super::panel::{Panes, Region, Sides};
use super::sidebar::{self, Outcome, Row, Sidebar};
use super::toolbar::{self, Action, Bar, Button};
use super::zoom::{View, Zoom};
use super::{Meta, Screen};

/// How long a message stays in the status row.
const MESSAGE_SHOWN: Duration = Duration::from_secs(6);
/// How often the sidebar's list is asked for again while it is shown.
pub const REFRESH: Duration = Duration::from_secs(10);
/// How far an arrow key moves a zoomed screen, in cells.
const PAN_COLUMNS: f64 = 4.0;
const PAN_ROWS: f64 = 2.0;

/// What the view does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Go,
    Quit,
}

/// What is on screen, as the input needs it.
pub struct Picture<'a> {
    /// The screen's box fitted to the mirror, before zooming.
    pub fit: Option<Cells>,
    /// What of it is shown, and where.
    pub view: Option<View>,
    /// The body drawn around it, when it is.
    pub bezel: Option<&'a Bezel>,
    pub meta: &'a Meta,
    pub size: Option<(u32, u32)>,
}

impl Picture<'_> {
    fn facing(&self) -> Facing {
        Facing {
            points: self.meta.points,
            landscape: self.size.is_some_and(|(width, height)| width > height),
        }
    }

    fn family(&self) -> Family {
        let (width, height) = self.meta.points.unwrap_or_else(|| {
            self.size
                .map_or((1.0, 2.0), |(w, h)| (f64::from(w), f64::from(h)))
        });
        frame::family(&self.meta.device, width, height)
    }

    /// Where the pointer is on the screen, in the mouse's units.
    fn map(&self, window: Window, pixels: bool) -> Option<Map> {
        let view = self.view?;
        let shown = view.shown?;
        Some(if view.is_whole() {
            Map::new(window, shown, self.bezel, pixels)
        } else {
            Map::part(window, view.whole, shown, pixels)
        })
    }
}

/// What the status row ends with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tail {
    Text(String),
    /// A question, which takes the whole row.
    /// What is asked, then how to answer it: the answer is kept when the row is too narrow
    /// for both.
    Question(String, String),
}

/// What happens when the viewer's own question is answered yes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Then {
    Manage(Manage, Row),
    /// Start the device, then watch it.
    StartAndWatch(Row),
}

/// A question the viewer asks in the status row.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Local {
    /// The device menu: a key for each action.
    Menu(Row, Vec<(char, &'static str, Manage)>),
    Confirm(String, Then),
    /// A new name being typed.
    Rename(Row, String),
    /// A question an inspector tab asked, by the tab's place.
    Tab(usize, Ui),
}

/// Where a question from Tether came from: each connection runs one call at a time, so a new
/// question from one replaces the one it asked before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asker {
    Controls,
    Inspector,
    Build,
}

type Asked = (Asker, Question, Sender<Option<Reply>>);

/// The parts of the view an inspector tab reads, gathered without borrowing the rest.
fn context<'c>(
    device: Option<&'c str>,
    sidebar: Option<&'c Sidebar>,
    meta: &'c Meta,
    mirror: &'c Mirror,
    tools: &'c [String],
    now: Instant,
) -> Context<'c> {
    Context {
        device,
        row: sidebar.and_then(Sidebar::watched_row),
        meta,
        mirror,
        tools,
        now,
    }
}

/// The inspector and what its tabs read, borrowed apart from the rest of the interaction.
macro_rules! with_inspector {
    ($self:ident, $now:expr, |$inspector:ident, $context:ident| $body:expr) => {
        match $self.inspector.as_mut() {
            Some($inspector) => {
                let $context = context(
                    $self.device.as_deref(),
                    $self.sidebar.as_ref(),
                    &$self.meta,
                    &$self.mirror,
                    &$self.tools,
                    $now,
                );
                Some($body)
            }
            None => None,
        }
    };
}

pub struct Interaction<'a> {
    controls: &'a mut dyn Controls,
    tools: Vec<String>,
    /// The mouse reports pixels.
    pixels: bool,
    parser: Parser,
    tracker: Tracker,
    pincher: Pincher,
    /// The buttons for the device on screen, and what they were worked out for.
    buttons: Vec<Button>,
    buttons_for: Option<(Meta, Family, bool)>,
    bar: Option<Bar>,
    bar_for: Option<(u16, Vec<Action>)>,
    hover: Option<Action>,
    pressed: Option<Action>,
    capture: bool,
    help: bool,
    message: Option<(String, Instant)>,
    /// Tether's question shown, and the ones waiting behind it.
    asking: Option<Asked>,
    waiting: VecDeque<Asked>,
    local: Option<Local>,
    drawn_bar: String,
    /// The devices, when this Tether lists them.
    sidebar: Option<Sidebar>,
    show_sidebar: bool,
    focus: Region,
    next_refresh: Option<Instant>,
    zoom: Zoom,
    /// Where an Option-drag that moves the zoomed screen was last.
    panning: Option<(u32, u32)>,
    /// When the recording started, while the device records.
    recording: Option<Instant>,
    /// The device watched: its id or the name it was asked for, and what to call it.
    device: Option<String>,
    name: Option<String>,
    /// Its frames stopped coming.
    stopped: bool,
    /// A device being started, to watch once it has.
    start_then_watch: Option<String>,
    /// The device to watch now, for the view to take.
    switch: Option<Option<String>>,
    /// The inspector, when the view has one.
    inspector: Option<Inspector>,
    show_inspector: bool,
    /// The inspector was opened after the sidebar, and wins when only one fits.
    inspector_last: bool,
    /// What the frames say and how the mirror runs, for the inspector.
    meta: Meta,
    mirror: Mirror,
    /// Text to hand to the terminal's clipboard at the next draw.
    copy: Option<String>,
}

impl<'a> Interaction<'a> {
    /// `tools` are the names of this Tether's tools; `pixels` says the terminal reports the mouse
    /// in pixels.
    pub fn new(controls: &'a mut dyn Controls, tools: Vec<String>, pixels: bool) -> Self {
        let sidebar = tools
            .iter()
            .any(|tool| tool == "list_devices")
            .then(Sidebar::default);
        Self {
            controls,
            tools,
            pixels,
            parser: Parser::default(),
            tracker: Tracker::default(),
            pincher: Pincher::default(),
            buttons: Vec::new(),
            buttons_for: None,
            bar: None,
            bar_for: None,
            hover: None,
            pressed: None,
            capture: false,
            help: false,
            message: None,
            asking: None,
            waiting: VecDeque::new(),
            local: None,
            drawn_bar: String::new(),
            sidebar,
            show_sidebar: false,
            focus: Region::Mirror,
            next_refresh: None,
            zoom: Zoom::default(),
            panning: None,
            recording: None,
            device: None,
            name: None,
            stopped: false,
            start_then_watch: None,
            switch: None,
            inspector: None,
            show_inspector: false,
            inspector_last: false,
            meta: Meta::default(),
            mirror: Mirror::default(),
            copy: None,
        }
    }

    /// Gives the view an inspector, hidden until it is asked for.
    pub fn set_inspector(&mut self, inspector: Inspector) {
        self.inspector = Some(inspector);
        self.buttons_for = None;
    }

    /// What the frames say and how the mirror runs now, for the inspector's Info tab.
    pub fn observe(&mut self, meta: &Meta, mirror: Mirror) {
        if self.meta != *meta {
            self.meta = meta.clone();
        }
        self.mirror = mirror;
    }

    fn inspector_shown(&self) -> bool {
        self.show_inspector && self.inspector.is_some()
    }

    /// Does what an inspector tab asked for.
    fn apply(&mut self, tab: usize, effects: Effects, now: Instant) {
        if let Some(text) = effects.say {
            self.say(text, now);
        }
        if let Some(ui) = effects.ui {
            self.local = Some(Local::Tab(tab, ui));
        }
        if let Some((text, what)) = effects.copy {
            self.copy = Some(inspector::osc52(&text));
            self.say(
                format!("{what} handed to the terminal's clipboard, if it allows it."),
                now,
            );
        }
        if effects.devices && self.sidebar.is_some() {
            self.send(Call::ListDevices, now);
        }
        if let Some((at, screen)) = effects.tap {
            self.send(Call::Gesture(Gesture::Tap(at), screen), now);
        }
    }

    /// What the inspector points at on the screen, while it is shown.
    pub fn outline(&self) -> Option<Outline> {
        self.inspector
            .as_ref()
            .filter(|_| self.inspector_shown())
            .and_then(Inspector::outline)
    }

    /// Shows Tether's question, or keeps it waiting behind the one shown. A connection asks one
    /// question at a time: a new one from it replaces its earlier one, which is no longer asked.
    fn ask(&mut self, asked: Asked, screen: &mut dyn Screen) {
        self.waiting.retain(|(from, _, _)| *from != asked.0);
        if self
            .asking
            .as_ref()
            .is_some_and(|(from, _, _)| *from == asked.0)
        {
            self.asking = None;
        }
        if self.asking.is_some() {
            self.waiting.push_back(asked);
            return;
        }
        screen.discard_input();
        self.parser.reset();
        self.tracker.cancel();
        self.pressed = None;
        self.help = false;
        self.asking = Some(asked);
    }

    /// Starts on `device`, or with the sidebar open to choose one when there is none and this
    /// Tether lists devices; `watching` says frames come.
    pub fn start(&mut self, device: Option<&str>, watching: bool, now: Instant) {
        self.device = device.map(str::to_owned);
        self.stopped = !watching;
        if let Some(sidebar) = self.sidebar.as_mut() {
            sidebar.watch(device);
        }
        if let Some(inspector) = self.inspector.as_mut() {
            inspector.follow(device);
        }
        // The list names the device on the status row and is ready when the sidebar opens.
        if watching && self.sidebar.is_some() {
            self.send(Call::ListDevices, now);
        }
        if watching && self.has("recording_status") {
            self.send(Call::RecordingStatus, now);
        }
        if !watching && self.sidebar.is_some() {
            self.open_sidebar(now);
        }
    }

    /// The terminal modes the view turns on: mouse reports, in pixels when the terminal has
    /// them, and marked pastes.
    pub fn modes(&self) -> Vec<u8> {
        let mut modes = input::MOUSE_ON.to_vec();
        if self.pixels {
            modes.extend_from_slice(input::PIXELS_ON);
        }
        modes.extend_from_slice(input::PASTE_ON);
        modes
    }

    fn has(&self, tool: &str) -> bool {
        self.tools.iter().any(|name| name == tool)
    }

    /// Where each region is in `window`.
    pub fn panes(&self, window: Window) -> Panes {
        Panes::lay_out(
            window,
            Sides {
                toolbar: true,
                sidebar: self.show_sidebar,
                inspector: self.inspector_shown(),
                inspector_last: self.inspector_last,
            },
        )
    }

    /// Whether this Tether lists devices, so that the view can show them.
    pub fn has_sidebar(&self) -> bool {
        self.sidebar.is_some()
    }

    /// Draws everything again at the next draw, after the screen was cleared.
    pub fn forget(&mut self) {
        self.drawn_bar.clear();
        if let Some(sidebar) = self.sidebar.as_mut() {
            sidebar.forget();
        }
        if let Some(inspector) = self.inspector.as_mut() {
            inspector.forget();
        }
    }

    pub fn zoom(&self) -> Zoom {
        self.zoom
    }

    /// What to call the device watched, once the list says.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The device to watch from now on, once, when the person chose another one.
    pub fn take_switch(&mut self) -> Option<Option<String>> {
        self.switch.take()
    }

    /// The frames stopped coming with this error. With a sidebar, the view stays and shows it
    /// to choose another device; `false` when there is none and the view ends.
    pub fn lost(&mut self, text: &str, now: Instant) -> bool {
        if self.sidebar.is_none() {
            return false;
        }
        self.say(text.lines().next().unwrap_or(text).to_owned(), now);
        self.stopped = true;
        self.recording = None;
        self.zoom.fit();
        self.capture = false;
        self.tracker.cancel();
        self.pincher.cancel();
        if !self.show_sidebar {
            self.open_sidebar(now);
        } else {
            self.focus = Region::Sidebar;
            self.refresh(now);
        }
        true
    }

    fn open_sidebar(&mut self, now: Instant) {
        self.show_sidebar = true;
        self.inspector_last = false;
        self.focus = Region::Sidebar;
        self.refresh(now);
    }

    fn refresh(&mut self, now: Instant) {
        self.send(Call::ListDevices, now);
        self.next_refresh = Some(now + REFRESH);
    }

    /// When the view must wake for this side even if nothing comes: a pinch to send, the
    /// recording's clock, the list to ask for again.
    pub fn deadline(&self, now: Instant) -> Option<Instant> {
        let clock = self.recording.map(|since| {
            let elapsed = now.saturating_duration_since(since);
            since + Duration::from_secs(elapsed.as_secs() + 1)
        });
        let refresh = self.next_refresh.filter(|_| self.show_sidebar);
        let shown = self.inspector_shown();
        let inspector = self
            .inspector
            .as_ref()
            .and_then(|inspector| inspector.deadline(shown));
        [self.pincher.due_at(), clock, refresh, inspector]
            .into_iter()
            .flatten()
            .min()
    }

    /// Does what is due: sends a pinch once the wheel rests, asks for the list again.
    pub fn tick(&mut self, picture: &Picture, now: Instant) {
        if let Some((at, scale)) = self.pincher.take(now) {
            self.send(Call::Pinch(at, scale, picture.facing()), now);
        }
        if self.show_sidebar && self.next_refresh.is_none_or(|due| now >= due) {
            self.refresh(now);
        }
        let shown = self.inspector_shown();
        let mut effects = Effects::default();
        let tab = with_inspector!(self, now, |inspector, context| {
            inspector.tick(shown, &context, &mut effects);
            inspector.selected()
        });
        if let Some(tab) = tab {
            self.apply(tab, effects, now);
        }
    }

    /// Works the buttons out again when the device, its shape or the recording changed, and
    /// lays them out for the window.
    fn arrange(&mut self, picture: &Picture, columns: u16, name: &str) {
        let key = (
            picture.meta.clone(),
            picture.family(),
            self.recording.is_some(),
        );
        if self.buttons_for.as_ref() != Some(&key) {
            let tools = self.tools.clone();
            let has = move |tool: &str| tools.iter().any(|name| name == tool);
            let inspector = self.inspector.is_some();
            self.buttons = toolbar::buttons(&key.0.device, key.1, &has, key.2, inspector);
            self.buttons_for = Some(key);
            self.bar_for = None;
        }
        let shape = (
            columns,
            self.buttons.iter().map(|button| button.action).collect(),
        );
        if self.bar_for.as_ref() != Some(&shape) || self.bar.is_none() {
            self.bar = Some(Bar::lay_out(name, &self.buttons, columns));
            self.bar_for = Some(shape);
        }
    }

    /// Draws the toolbar on the first row and the sidebar when either changed; `again` draws
    /// them anyway, after the screen was cleared. `name` is the device's name when the list
    /// has not said it.
    pub fn draw(
        &mut self,
        screen: &mut dyn Screen,
        panes: &Panes,
        picture: &Picture,
        name: &str,
        again: bool,
        now: Instant,
    ) -> io::Result<()> {
        let window = screen.window();
        let name = self.name.clone().unwrap_or_else(|| name.to_owned());
        self.arrange(picture, window.columns, &name);
        if let Some(bar) = &self.bar {
            let mut active = Vec::new();
            if self.capture {
                active.push(Action::Keyboard);
            }
            if self.show_sidebar {
                active.push(Action::Devices);
            }
            if self.inspector_shown() {
                active.push(Action::Inspector);
            }
            let clock = toolbar::clock(
                self.recording
                    .map_or(0, |since| now.saturating_duration_since(since).as_secs()),
            );
            let line = bar.draw(1, self.hover, self.pressed, &active, &clock);
            if again || line != self.drawn_bar {
                screen.write(line.as_bytes())?;
                self.drawn_bar = line;
            }
        }
        if let (Some(sidebar), Some(area)) = (self.sidebar.as_mut(), panes.sidebar) {
            let drawn = sidebar.draw(area, self.focus == Region::Sidebar, again);
            if !drawn.is_empty() {
                screen.write(drawn.as_bytes())?;
            }
        }
        if let Some(area) = panes.inspector {
            let focused = self.focus == Region::Inspector;
            let drawn = with_inspector!(self, now, |inspector, context| {
                inspector.draw(area, focused, again, &context)
            });
            if let Some(drawn) = drawn.filter(|drawn| !drawn.is_empty()) {
                screen.write(drawn.as_bytes())?;
            }
        }
        if let Some(copy) = self.copy.take() {
            screen.write(copy.as_bytes())?;
        }
        Ok(())
    }

    /// The end of the status row.
    pub fn tail(&mut self, now: Instant) -> Tail {
        if let Some((_, question, _)) = &self.asking {
            let (asked, answer) = prompt(question);
            return Tail::Question(asked, answer);
        }
        if let Some(local) = &self.local {
            return Tail::Question(local_prompt(local), String::new());
        }
        if self
            .message
            .as_ref()
            .is_some_and(|(_, since)| now.duration_since(*since) > MESSAGE_SHOWN)
        {
            self.message = None;
        }
        if self.help {
            return Tail::Text(toolbar::help(&self.buttons));
        }
        if let Some((message, _)) = &self.message {
            return Tail::Text(message.clone());
        }
        if self.capture {
            return Tail::Text("typing into the device · Control-] stops · Control-C quits".into());
        }
        if self.inspector_shown() && self.focus == Region::Inspector {
            let hint = with_inspector!(self, now, |inspector, context| inspector.hint(&context));
            if let Some(hint) = hint {
                return Tail::Text(hint);
            }
        }
        if self.show_sidebar && self.focus == Region::Sidebar {
            let selected = self.sidebar.as_ref().and_then(Sidebar::selected_row);
            if let Some(row) = selected
                && row.is_unavailable()
            {
                let why = row.reason.as_deref().unwrap_or("it cannot be used now");
                return Tail::Text(format!("{}: {why}", row.name));
            }
            if self.sidebar.as_ref().is_some_and(Sidebar::is_editing) {
                return Tail::Text("type to filter · Return keeps it · Esc clears it".into());
            }
            return Tail::Text(
                "Return watches · Space acts · / filters · Tab to the screen · q to quit".into(),
            );
        }
        if self.zoom.is_zoomed() {
            return Tail::Text(format!(
                "zoom {}× · arrows or Option-drag move · 0 fits",
                self.zoom.level()
            ));
        }
        let overflow = self.bar.as_ref().is_some_and(|bar| bar.overflow);
        Tail::Text(if overflow {
            "more buttons: ? lists every key · q to quit".into()
        } else {
            "? for keys · q to quit".into()
        })
    }

    fn say(&mut self, message: impl Into<String>, now: Instant) {
        self.message = Some((message.into(), now));
    }

    /// Takes in what the terminal sent.
    pub fn input(
        &mut self,
        bytes: &[u8],
        window: Window,
        panes: &Panes,
        picture: &Picture,
        now: Instant,
    ) -> Flow {
        for input in self.parser.feed(bytes) {
            if self.read(input, window, panes, picture, now) == Flow::Quit {
                return Flow::Quit;
            }
        }
        Flow::Go
    }

    fn read(
        &mut self,
        input: Input,
        window: Window,
        panes: &Panes,
        picture: &Picture,
        now: Instant,
    ) -> Flow {
        if self.asking.is_some() {
            if let Input::Key(key) = input {
                return self.answer(key);
            }
            return Flow::Go;
        }
        if self.local.is_some() {
            match input {
                Input::Key(key) => return self.answer_local(key, now),
                Input::Paste(text) => {
                    if let Some(Local::Tab(_, Ui::Prompt { text: typed, .. })) = &mut self.local {
                        typed.extend(text.chars().filter(|c| !c.is_control()));
                    }
                }
                Input::Mouse(_) => {}
            }
            return Flow::Go;
        }
        match input {
            Input::Key(key) if self.capture => self.typed(key, now),
            Input::Key(key) => self.shortcut(key, panes, picture, now),
            Input::Paste(text) if self.capture => {
                self.send(Call::Type(text), now);
                Flow::Go
            }
            Input::Paste(text) if self.sidebar.as_ref().is_some_and(Sidebar::is_editing) => {
                for character in text.chars().filter(|c| !c.is_control()) {
                    self.sidebar_key(Key::Char(character), panes, now);
                }
                Flow::Go
            }
            Input::Paste(text) if self.focus == Region::Inspector && self.inspector_shown() => {
                let mut effects = Effects::default();
                let taken = with_inspector!(self, now, |inspector, context| {
                    (
                        inspector.paste(&text, &context, &mut effects),
                        inspector.selected(),
                    )
                });
                if let Some((taken, tab)) = taken {
                    self.apply(tab, effects, now);
                    if !taken {
                        self.say("This tab takes no pasted text.", now);
                    }
                }
                Flow::Go
            }
            Input::Paste(_) => {
                self.say("Turn on Keyboard (k) to paste into the device.", now);
                Flow::Go
            }
            Input::Mouse(mouse) => {
                self.mouse(mouse, window, panes, picture, now);
                Flow::Go
            }
        }
    }

    fn answer(&mut self, key: Key) -> Flow {
        let reply = match key {
            Key::Char('y' | 'Y') => Some(Reply::Yes),
            Key::Enter if matches!(self.asking, Some((_, Question::HandOver { .. }, _))) => {
                Some(Reply::Yes)
            }
            Key::Char('n' | 'N') | Key::Enter | Key::Escape => Some(Reply::No),
            Key::Control('c') => {
                self.asking = None;
                self.waiting.clear();
                return Flow::Quit;
            }
            _ => return Flow::Go,
        };
        if let Some((_, _, answer)) = self.asking.take() {
            let _ = answer.send(reply);
        }
        self.asking = self.waiting.pop_front();
        Flow::Go
    }

    fn answer_local(&mut self, key: Key, now: Instant) -> Flow {
        if key == Key::Control('c') {
            self.local = None;
            return Flow::Quit;
        }
        let Some(local) = self.local.take() else {
            return Flow::Go;
        };
        match local {
            Local::Menu(row, choices) => {
                let chosen = match key {
                    Key::Char(character) => choices
                        .iter()
                        .find(|(key, _, _)| *key == character.to_ascii_lowercase())
                        .map(|(_, _, manage)| manage.clone()),
                    Key::Escape | Key::Enter => return Flow::Go,
                    _ => None,
                };
                match chosen {
                    Some(Manage::Shutdown) => {
                        self.local = Some(Local::Confirm(
                            format!(
                                "Shut down “{}”? Apps running on it, and any agent using it, \
                                 will stop. y/N",
                                row.name
                            ),
                            Then::Manage(Manage::Shutdown, row),
                        ));
                    }
                    Some(Manage::Delete) => {
                        self.local = Some(Local::Confirm(
                            format!(
                                "Delete “{}”? Its apps and data go with it; this cannot be \
                                 undone. y/N",
                                row.name
                            ),
                            Then::Manage(Manage::Delete, row),
                        ));
                    }
                    Some(Manage::Rename(_)) => {
                        let name = row.name.clone();
                        self.local = Some(Local::Rename(row, name));
                    }
                    Some(manage) => self.manage(manage, &row, now),
                    // Another key: the menu stays.
                    None => self.local = Some(Local::Menu(row, choices)),
                }
            }
            Local::Confirm(text, then) => match key {
                Key::Char('y' | 'Y') => match then {
                    Then::Manage(manage, row) => self.manage(manage, &row, now),
                    Then::StartAndWatch(row) => {
                        self.start_then_watch = Some(row.id.clone());
                        self.manage(Manage::Boot { cold: false }, &row, now);
                    }
                },
                Key::Char('n' | 'N') | Key::Enter | Key::Escape => {}
                _ => self.local = Some(Local::Confirm(text, then)),
            },
            Local::Rename(row, mut name) => match key {
                Key::Char(character) => {
                    name.push(character);
                    self.local = Some(Local::Rename(row, name));
                }
                Key::Backspace => {
                    name.pop();
                    self.local = Some(Local::Rename(row, name));
                }
                Key::Enter => {
                    let name = name.trim().to_owned();
                    if !name.is_empty() && name != row.name {
                        self.manage(Manage::Rename(name), &row, now);
                    }
                }
                Key::Escape => {}
                _ => self.local = Some(Local::Rename(row, name)),
            },
            Local::Tab(tab, ui) => self.answer_tab(tab, ui, key, now),
        }
        Flow::Go
    }

    /// A key while an inspector tab's question is shown.
    fn answer_tab(&mut self, tab: usize, ui: Ui, key: Key, now: Instant) {
        let chosen = match (ui, key) {
            (Ui::Menu { title, choices }, Key::Char(character)) => {
                let id = choices
                    .iter()
                    .find(|(key, _, _)| *key == character)
                    .map(|(_, _, id)| *id);
                if id.is_none() {
                    // Another key: the menu stays.
                    self.local = Some(Local::Tab(tab, Ui::Menu { title, choices }));
                }
                id.map(|id| (id, None))
            }
            (Ui::Menu { .. }, Key::Escape | Key::Enter) => None,
            (ui @ Ui::Menu { .. }, _) => {
                self.local = Some(Local::Tab(tab, ui));
                None
            }
            (Ui::Confirm { id, .. }, Key::Char('y' | 'Y')) => Some((id, Some(String::new()))),
            (Ui::Confirm { .. }, Key::Char('n' | 'N') | Key::Enter | Key::Escape) => None,
            (ui @ Ui::Confirm { .. }, _) => {
                self.local = Some(Local::Tab(tab, ui));
                None
            }
            (Ui::Prompt { id, text, .. }, Key::Enter) => Some((id, Some(text))),
            (Ui::Prompt { .. }, Key::Escape) => None,
            (
                Ui::Prompt {
                    label,
                    mut text,
                    id,
                },
                key,
            ) => {
                match key {
                    Key::Char(character) => text.push(character),
                    Key::Backspace => {
                        text.pop();
                    }
                    Key::Control('u') => text.clear(),
                    _ => {}
                }
                self.local = Some(Local::Tab(tab, Ui::Prompt { label, text, id }));
                None
            }
        };
        let Some((id, text)) = chosen else {
            return;
        };
        let mut effects = Effects::default();
        let done = with_inspector!(self, now, |inspector, context| {
            inspector.chosen(tab, id, text, &context, &mut effects);
        });
        if done.is_some() {
            self.apply(tab, effects, now);
        }
    }

    fn manage(&mut self, manage: Manage, row: &Row, now: Instant) {
        let doing = match &manage {
            Manage::Boot { .. } => format!("Starting {}…", row.name),
            Manage::Shutdown => format!("Shutting down {}…", row.name),
            Manage::Rename(name) => format!("Renaming {} to {name}…", row.name),
            Manage::Delete => format!("Deleting {}…", row.name),
        };
        self.say(doing, now);
        self.send(Call::Manage(manage, row.id.clone()), now);
    }

    /// The device menu's actions for `row`, with the Mac's names, where this Tether has the tool.
    fn menu(&self, row: &Row) -> Vec<(char, &'static str, Manage)> {
        let mut out = Vec::new();
        let managed = !row.is_physical();
        if row.is_shut_down() && self.has("boot_device") {
            out.push(('s', "Start", Manage::Boot { cold: false }));
            if row.is_emulator() {
                out.push(('c', "Cold Boot", Manage::Boot { cold: true }));
            }
        }
        if row.is_booted() && managed && self.has("shutdown_device") {
            out.push(('h', "Shut Down…", Manage::Shutdown));
        }
        if managed && self.has("rename_simulator") {
            out.push(('r', "Rename…", Manage::Rename(String::new())));
        }
        if managed && self.has("delete_simulator") {
            out.push(('d', "Delete…", Manage::Delete));
        }
        out
    }

    fn open_menu(&mut self, row: Row, now: Instant) {
        let choices = self.menu(&row);
        if choices.is_empty() {
            self.say(format!("Nothing to do to {} from here.", row.name), now);
        } else {
            self.local = Some(Local::Menu(row, choices));
        }
    }

    /// Watches `row` when it can be watched: a shut-down device is offered a start first.
    fn pick(&mut self, row: Row, now: Instant) {
        if self.device.as_deref() == Some(row.id.as_str())
            || self.device.as_deref() == Some(row.name.as_str())
        {
            // Watched again after its frames stopped.
            if self.stopped {
                self.watch(row, now);
            }
            return;
        }
        if row.is_unavailable() {
            let why = row.reason.as_deref().unwrap_or("it cannot be used now");
            self.say(format!("{}: {why}", row.name), now);
        } else if row.is_shut_down() {
            if self.has("boot_device") {
                self.local = Some(Local::Confirm(
                    format!("“{}” is shut down. Start it first? y/N", row.name),
                    Then::StartAndWatch(row),
                ));
            } else {
                self.say(format!("{} is shut down.", row.name), now);
            }
        } else {
            self.watch(row, now);
        }
    }

    /// Switches the view to `row`: the frames, the calls and the toolbar follow.
    fn watch(&mut self, row: Row, now: Instant) {
        self.device = Some(row.id.clone());
        self.name = Some(row.name.clone());
        self.stopped = false;
        if let Some(sidebar) = self.sidebar.as_mut() {
            sidebar.watch(Some(&row.id));
        }
        if let Some(inspector) = self.inspector.as_mut() {
            inspector.follow(Some(&row.id));
        }
        self.send(Call::Retarget(Some(row.id.clone())), now);
        self.recording = None;
        if self.has("recording_status") {
            self.send(Call::RecordingStatus, now);
        }
        self.zoom.fit();
        self.capture = false;
        self.tracker.cancel();
        self.pincher.cancel();
        self.panning = None;
        self.buttons_for = None;
        self.switch = Some(Some(row.id.clone()));
        self.say(format!("Watching {}.", row.name), now);
    }

    fn typed(&mut self, key: Key, now: Instant) -> Flow {
        let name = match key {
            Key::Control('c') => return Flow::Quit,
            Key::Control(']') => {
                self.capture = false;
                return Flow::Go;
            }
            Key::Char(character) => {
                self.send(Call::Type(character.to_string()), now);
                return Flow::Go;
            }
            Key::Enter => "return",
            Key::Tab => "tab",
            Key::Backspace => "delete",
            Key::Escape => "escape",
            Key::Up => "up",
            Key::Down => "down",
            Key::Left => "left",
            Key::Right => "right",
            Key::Home => "home",
            Key::End => "end",
            Key::PageUp => "pageup",
            Key::PageDown => "pagedown",
            Key::Control(_) | Key::Delete | Key::BackTab => return Flow::Go,
        };
        self.send(Call::Key(name), now);
        Flow::Go
    }

    /// A key for the sidebar; `false` when it is not one of its keys.
    fn sidebar_key(&mut self, key: Key, panes: &Panes, now: Instant) -> bool {
        let page = panes
            .sidebar
            .map_or(1, |area| usize::from(area.rows.saturating_sub(2)));
        let Some(sidebar) = self.sidebar.as_mut() else {
            return false;
        };
        match sidebar.key(key, page) {
            Outcome::Ignored => false,
            Outcome::Taken => true,
            Outcome::Pick(row) => {
                self.pick(row, now);
                true
            }
            Outcome::Menu(row) => {
                self.open_menu(row, now);
                true
            }
        }
    }

    fn shortcut(&mut self, key: Key, panes: &Panes, picture: &Picture, now: Instant) -> Flow {
        if matches!(key, Key::Tab | Key::BackTab) {
            self.focus = panes.next_focus(self.focus, key == Key::BackTab);
            return Flow::Go;
        }
        if panes.sidebar.is_some()
            && self.focus == Region::Sidebar
            && self.sidebar_key(key, panes, now)
        {
            return Flow::Go;
        }
        if panes.inspector.is_some() && self.focus == Region::Inspector && key != Key::Control('c')
        {
            let mut effects = Effects::default();
            let taken = with_inspector!(self, now, |inspector, context| {
                (
                    inspector.key(key, &context, &mut effects),
                    inspector.selected(),
                )
            });
            if let Some((taken, tab)) = taken {
                self.apply(tab, effects, now);
                if taken {
                    return Flow::Go;
                }
            }
        }
        if self.zoom.is_zoomed()
            && self.focus == Region::Mirror
            && let Some(fit) = picture.fit
        {
            let (columns, rows) = match key {
                Key::Left => (-PAN_COLUMNS, 0.0),
                Key::Right => (PAN_COLUMNS, 0.0),
                Key::Up => (0.0, -PAN_ROWS),
                Key::Down => (0.0, PAN_ROWS),
                _ => (0.0, 0.0),
            };
            if columns != 0.0 || rows != 0.0 {
                self.zoom.pan(columns, rows, fit, panes.uncovered());
                return Flow::Go;
            }
        }
        match key {
            Key::Char('q') | Key::Control('c') | Key::Escape => Flow::Quit,
            Key::Char('z') => {
                if !self.zoom.zoom_in() {
                    self.say("That is as close as it zooms.", now);
                }
                Flow::Go
            }
            Key::Char('Z') => {
                self.zoom.zoom_out();
                Flow::Go
            }
            Key::Char('0') => {
                self.zoom.fit();
                Flow::Go
            }
            Key::Char(character) => {
                if let Some(action) = toolbar::action_for(&self.buttons, character) {
                    self.act(action, now);
                }
                Flow::Go
            }
            _ => Flow::Go,
        }
    }

    fn act(&mut self, action: Action, now: Instant) {
        match action {
            Action::Keyboard => {
                self.capture = !self.capture;
                self.help = false;
            }
            Action::Keys => self.help = !self.help,
            Action::Devices => {
                if self.show_sidebar {
                    self.show_sidebar = false;
                    self.focus = Region::Mirror;
                } else {
                    self.open_sidebar(now);
                }
            }
            Action::Inspector => {
                if self.show_inspector {
                    self.show_inspector = false;
                    if self.focus == Region::Inspector {
                        self.focus = Region::Mirror;
                    }
                } else {
                    self.show_inspector = true;
                    self.inspector_last = true;
                    self.focus = Region::Inspector;
                }
            }
            Action::Record if self.device.is_none() && self.sidebar.is_some() => {
                self.say("Choose a device to record first.", now);
            }
            _ => self.send(Call::Act(action), now),
        }
    }

    fn send(&mut self, call: Call, now: Instant) {
        if !self.controls.send(call) {
            self.say(
                "Too much at once: Tether is still busy with what was sent.",
                now,
            );
        }
    }

    /// The cell under a mouse report, from 0.
    fn cell(&self, window: Window, x: u32, y: u32) -> (u32, u32) {
        match (self.pixels, frame::cell_size(window)) {
            (true, Some((width, height))) => (x / width, y / height),
            _ => (x, y),
        }
    }

    fn mouse(
        &mut self,
        mouse: input::Mouse,
        window: Window,
        panes: &Panes,
        picture: &Picture,
        now: Instant,
    ) {
        let (column, row) = self.cell(window, mouse.x, mouse.y);
        let cell = |value: u32| u16::try_from(value + 1).unwrap_or(u16::MAX);
        let region = panes.at(cell(column), cell(row));
        let on_bar = region == Region::Toolbar;
        let button = if on_bar {
            self.bar.as_ref().and_then(|bar| bar.at(column))
        } else {
            None
        };
        // What started on the screen or the toolbar ends there, wherever the pointer went.
        let busy = self.tracker.pressed() || self.panning.is_some() || self.pressed.is_some();
        if region == Region::Sidebar && !busy {
            if let Some(area) = panes.sidebar {
                self.sidebar_mouse(mouse, area, cell(row), now);
            }
            return;
        }
        if region == Region::Inspector && !busy {
            if let Some(area) = panes.inspector {
                if let MouseKind::Press(_) = mouse.kind {
                    self.focus = Region::Inspector;
                }
                self.hover = None;
                let mut effects = Effects::default();
                let (column, row) = (cell(column), cell(row));
                let tab = with_inspector!(self, now, |inspector, context| {
                    inspector.mouse(mouse.kind, area, column, row, &context, &mut effects);
                    inspector.selected()
                });
                if let Some(tab) = tab {
                    self.apply(tab, effects, now);
                }
            }
            return;
        }
        if let MouseKind::Press(_) = mouse.kind
            && region == Region::Mirror
        {
            self.focus = Region::Mirror;
        }
        let map = picture.map(window, self.pixels);
        let has_home_button = picture
            .bezel
            .is_some_and(|bezel| bezel.home_button.is_some());
        match mouse.kind {
            MouseKind::Move => self.hover = button,
            MouseKind::Press(MouseButton::Middle) => {}
            MouseKind::Press(pressed) => {
                if on_bar {
                    self.pressed = button;
                    return;
                }
                if region != Region::Mirror {
                    return;
                }
                if mouse.held.alt && self.zoom.is_zoomed() && pressed == MouseButton::Left {
                    self.panning = Some((mouse.x, mouse.y));
                    return;
                }
                let Some(map) = map else {
                    return;
                };
                let right = pressed == MouseButton::Right;
                match map.locate(mouse.x, mouse.y, has_home_button) {
                    Spot::Screen(pos) => self.tracker.press(pos, right, false, now),
                    Spot::Below(pos) if !right => self.tracker.press(pos, false, true, now),
                    Spot::HomeButton => self.send(Call::Act(Action::Home), now),
                    Spot::Below(_) | Spot::Outside => {}
                }
            }
            MouseKind::Drag => {
                if self.pressed.is_some() {
                    self.hover = button;
                } else if let Some(from) = self.panning {
                    self.pan_by_mouse(from, (mouse.x, mouse.y), window, panes, picture);
                    self.panning = Some((mouse.x, mouse.y));
                } else if let Some(map) = map {
                    self.tracker.moved(&map, map.follow(mouse.x, mouse.y), now);
                }
            }
            MouseKind::Release => {
                if let Some(pressed) = self.pressed.take() {
                    if button == Some(pressed) {
                        self.act(pressed, now);
                    }
                    return;
                }
                if self.panning.take().is_some() {
                    return;
                }
                let Some(map) = map else {
                    self.tracker.cancel();
                    return;
                };
                let at = map.follow(mouse.x, mouse.y);
                if let Some(gesture) = self.tracker.release(&map, at, now) {
                    self.send(Call::Gesture(gesture, picture.facing()), now);
                }
            }
            MouseKind::Wheel(right, down) => {
                if self.tracker.pressed() || region != Region::Mirror {
                    return;
                }
                let Some(map) = map else {
                    return;
                };
                if let Spot::Screen(pos) = map.locate(mouse.x, mouse.y, has_home_button) {
                    if mouse.held.control && self.has("pinch") {
                        if down != 0 {
                            self.pincher.turn(pos, down < 0, now);
                        }
                        return;
                    }
                    let call = if picture.meta.device.is_watch() && self.has("rotate_crown") {
                        Call::Crown(f64::from(down))
                    } else {
                        Call::Wheel(pos, (f64::from(right), f64::from(down)), picture.facing())
                    };
                    self.send(call, now);
                }
            }
        }
    }

    /// An Option-drag from `from` to `to`, in the mouse's units: the screen moves with the
    /// pointer, as a hand moves paper.
    fn pan_by_mouse(
        &mut self,
        from: (u32, u32),
        to: (u32, u32),
        window: Window,
        panes: &Panes,
        picture: &Picture,
    ) {
        let Some(fit) = picture.fit else {
            return;
        };
        let (width, height) = match (self.pixels, frame::cell_size(window)) {
            (true, Some((width, height))) => (f64::from(width), f64::from(height)),
            _ => (1.0, 1.0),
        };
        let columns = (f64::from(to.0) - f64::from(from.0)) / width;
        let rows = (f64::from(to.1) - f64::from(from.1)) / height;
        self.zoom.pan(-columns, -rows, fit, panes.uncovered());
    }

    fn sidebar_mouse(&mut self, mouse: input::Mouse, area: Area, row: u16, now: Instant) {
        let Some(sidebar) = self.sidebar.as_mut() else {
            return;
        };
        match mouse.kind {
            MouseKind::Press(pressed) => {
                self.focus = Region::Sidebar;
                let Some(device) = sidebar.row_at(area, row) else {
                    return;
                };
                sidebar.select(&device);
                match pressed {
                    MouseButton::Left => self.pick(device, now),
                    MouseButton::Right => self.open_menu(device, now),
                    MouseButton::Middle => {}
                }
            }
            MouseKind::Wheel(_, down) if down != 0 => {
                sidebar.move_by(isize::from(down.signum()));
            }
            MouseKind::Move => self.hover = None,
            _ => {}
        }
    }

    /// Takes what the calls' thread has to say. A question throws away what was typed before it
    /// appeared, so that only keys pressed after seeing it answer it.
    pub fn notices(&mut self, screen: &mut dyn Screen, now: Instant) {
        while let Some(back) = self.inspector.as_mut().and_then(Inspector::take) {
            match back {
                Back::Question(question, answer) => {
                    self.ask((Asker::Inspector, question, answer), screen);
                }
                Back::BuildQuestion(question, answer) => {
                    self.ask((Asker::Build, question, answer), screen);
                }
                Back::Reply(reply) => {
                    let tab = reply.tab;
                    let mut effects = Effects::default();
                    with_inspector!(self, now, |inspector, context| {
                        inspector.answer(reply, &context, &mut effects)
                    });
                    self.apply(tab, effects, now);
                }
            }
        }
        while let Some(notice) = self.controls.take() {
            match notice {
                Notice::Done(Some(text)) | Notice::Failed(text) => self.say(text, now),
                Notice::Done(None) => {}
                Notice::Declined(label) => self.say(format!("{label} declined."), now),
                Notice::Question(question, answer) => {
                    self.ask((Asker::Controls, question, answer), screen);
                }
                Notice::Devices(table) => {
                    if let Some(sidebar) = self.sidebar.as_mut() {
                        sidebar.set_rows(sidebar::parse(&table));
                        if let Some(row) = sidebar.watched_row() {
                            self.name = Some(row.name.clone());
                        }
                    }
                }
                Notice::Recording(on, text) => {
                    match (on, self.recording) {
                        (true, None) => self.recording = Some(now),
                        (false, _) => self.recording = None,
                        (true, Some(_)) => {}
                    }
                    if let Some(text) = text {
                        self.say(text, now);
                    }
                }
                Notice::Managed {
                    manage,
                    device,
                    worked,
                    text,
                } => {
                    let waiting = self.start_then_watch.as_deref() == Some(device.as_str());
                    if waiting && matches!(manage, Manage::Boot { .. }) {
                        self.start_then_watch = None;
                        let row = self
                            .sidebar
                            .as_ref()
                            .and_then(|sidebar| {
                                sidebar.rows().iter().find(|row| row.id == device).cloned()
                            })
                            .unwrap_or_else(|| Row {
                                id: device.clone(),
                                name: device.clone(),
                                kind: String::new(),
                                platform: String::new(),
                                os: String::new(),
                                state: "booted".into(),
                                reason: None,
                            });
                        if worked {
                            self.watch(row, now);
                            continue;
                        }
                    }
                    if let Some(text) = text {
                        self.say(text, now);
                    }
                }
            }
        }
    }
}

/// A question in one line, and how to answer it.
fn prompt(question: &Question) -> (String, String) {
    match question {
        Question::Approve {
            title,
            detail,
            erases_data,
            ..
        } => {
            let mut line = title.clone();
            if let Some(detail) = detail {
                line.push_str(&format!(" {detail}"));
            }
            if *erases_data {
                line.push_str(" This cannot be undone.");
            }
            (line, "Allow it this once? y/N".into())
        }
        Question::HandOver {
            client,
            device,
            message,
        } => {
            let target = device
                .as_deref()
                .map(|name| format!(" on {name}"))
                .unwrap_or_default();
            (
                format!("{client} needs you{target}: {message}"),
                "Return when done, n if you will not.".into(),
            )
        }
        // Declined before it gets here (`ViewAsker::ask_passcode`).
        Question::Passcode { device, .. } => (
            format!("{device} needs its passcode: run tether unlock --enter in a terminal."),
            "n to go on.".into(),
        ),
    }
}

/// The viewer's own question in one line.
fn local_prompt(local: &Local) -> String {
    match local {
        Local::Menu(row, choices) => {
            let choices: Vec<String> = choices
                .iter()
                .map(|(key, label, _)| format!("{key} {label}"))
                .collect();
            format!("{}: {} · Esc cancels", row.name, choices.join(" · "))
        }
        Local::Confirm(text, _) => text.clone(),
        Local::Rename(row, name) => {
            format!(
                "New name for “{}”: {name}▏ · Return renames · Esc cancels",
                row.name
            )
        }
        Local::Tab(_, Ui::Menu { title, choices }) => {
            let choices: Vec<String> = choices
                .iter()
                .map(|(key, label, _)| format!("{key} {label}"))
                .collect();
            format!("{title}: {} · Esc cancels", choices.join(" · "))
        }
        Local::Tab(_, Ui::Confirm { text, .. }) => format!("{text} y/N"),
        Local::Tab(_, Ui::Prompt { label, text, .. }) => {
            format!("{label}: {text}▏ · Return · Esc cancels")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_device_menu_offers_what_the_device_and_tether_can_do() {
        struct None_;
        impl Controls for None_ {
            fn send(&mut self, _: Call) -> bool {
                true
            }
            fn take(&mut self) -> Option<Notice> {
                None
            }
        }
        let mut controls = None_;
        let tools = [
            "list_devices",
            "boot_device",
            "shutdown_device",
            "rename_simulator",
            "delete_simulator",
        ]
        .map(str::to_owned)
        .to_vec();
        let interaction = Interaction::new(&mut controls, tools, false);
        let rows = sidebar::parse(sidebar::tests::TABLE);
        let keys = |name: &str| -> Vec<&'static str> {
            let row = rows.iter().find(|row| row.name == name).unwrap();
            interaction
                .menu(row)
                .into_iter()
                .map(|(_, label, _)| label)
                .collect()
        };
        assert_eq!(keys("Test iPhone"), ["Shut Down…", "Rename…", "Delete…"]);
        assert_eq!(keys("Test iPad"), ["Start", "Rename…", "Delete…"]);
        assert_eq!(
            keys("Test Pixel"),
            ["Start", "Cold Boot", "Rename…", "Delete…"]
        );
        // A real device is managed on the device itself.
        assert!(keys("Test Phone").is_empty());
    }
}
