//! The inspector on the right of `tether watch`, as the Mac app's inspector: a row of tabs with
//! the Mac's names in the Mac's order, and the chosen tab below it, about the device watched.
//!
//! Each tab is a [`Tab`]: a model of what it shows, made from the results of the tool calls it
//! asks for, drawn as lines of text. A tab is told when it is shown, when a call's answer
//! arrives, when a key or the mouse reaches it, and when another device is watched; it answers
//! with [`Effects`]: calls to make, a line for the status row, a question to ask there (a menu, a
//! line of text), or text to hand to the terminal's clipboard. Nothing here touches
//! a terminal or a connection, so every tab is tested from recorded results.
//!
//! A tab asks for calls only while it is shown. They go over a connection of their own
//! ([`calls`]), so a slow one never holds up a tap or a frame. Switching device starts every tab
//! again: what is waiting to be read for the old device is dropped and late answers for it are
//! thrown away.

mod accessibility;
mod actions;
mod agent;
mod apps;
mod build;
mod calls;
mod controls;
mod info;
mod long;
mod network;
mod reports;
mod settings;
mod table;

use std::time::Instant;

use serde_json::Value;

use super::Meta;
use super::control::Screen;
use super::frame::Area;
use super::gesture::Pos;
use super::input::{Key, MouseKind};
use super::outline::Outline;
use super::panel::{Canvas, fit_text};
use super::sidebar::Row;

use calls::Answer;
#[cfg(test)]
pub use calls::tests::text as result_text;
pub use calls::{Ask, Back, Fetcher, Reply, TabCalls};
pub use long::Lanes;

/// What the mirror is doing, for the Info tab.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Mirror {
    /// The most frames asked for each second.
    pub fps: u32,
    /// The longest side asked for, in pixels, when one is.
    pub edge: Option<u32>,
    /// Every device pixel was asked for.
    pub native: bool,
    /// The last image's size in pixels.
    pub image: Option<(u32, u32)>,
    /// Frames received each second, measured.
    pub rate: Option<f64>,
    /// Images go to the terminal as files it reads rather than through its input.
    pub files: bool,
    /// Frames come; false while no device is watched or its frames stopped.
    pub running: bool,
}

/// What a tab knows of the view while it works.
pub struct Context<'a> {
    /// The device watched: its id or the name it was asked for.
    pub device: Option<&'a str>,
    /// Its row in the device list, once the list has come.
    pub row: Option<&'a Row>,
    /// What the frames say about it.
    pub meta: &'a Meta,
    pub mirror: &'a Mirror,
    /// The names of this Tether's tools.
    pub tools: &'a [String],
    pub now: Instant,
}

impl Context<'_> {
    pub fn has(&self, tool: &str) -> bool {
        self.tools.iter().any(|name| name == tool)
    }

    /// The device's platform: `iOS`, `android`… from the list, else from the frames.
    pub fn platform(&self) -> Option<&str> {
        self.row
            .map(|row| row.platform.as_str())
            .filter(|platform| !platform.is_empty())
            .or(self.meta.device.platform.as_deref())
    }

    pub fn is_android(&self) -> bool {
        self.platform()
            .is_some_and(|platform| platform.eq_ignore_ascii_case("android"))
    }

    /// The device is not running, as the list says.
    pub fn is_off(&self) -> bool {
        self.row.is_some_and(|row| !row.is_booted())
    }

    /// What to call the device.
    pub fn name(&self) -> String {
        self.row
            .map(|row| row.name.clone())
            .or_else(|| self.device.map(str::to_owned))
            .unwrap_or_else(|| "the device".into())
    }
}

/// A question a tab asks in the status row; the answer comes back to it by `id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ui {
    /// A key for each choice.
    Menu {
        title: String,
        choices: Vec<(char, String, u32)>,
    },
    /// A line of text, which pastes add to.
    Prompt {
        label: String,
        text: String,
        id: u32,
    },
}

/// What a tab wants done.
#[derive(Debug, Default)]
pub struct Effects {
    pub calls: Vec<Ask>,
    pub say: Option<String>,
    pub ui: Option<Ui>,
    /// Text for the terminal's clipboard (OSC 52), and what it is.
    pub copy: Option<(String, String)>,
    /// The device list should be asked for again.
    pub devices: bool,
    /// The call that runs for minutes should stop.
    pub stop: bool,
    /// A tap on the device, sent over the controls' connection.
    pub tap: Option<(Pos, Screen)>,
}

impl Effects {
    pub fn call(&mut self, ask: Ask) {
        self.calls.push(ask);
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.say = Some(text.into());
    }
}

/// One tab of the inspector.
pub trait Tab {
    /// Its name on the Mac, and a shorter one for a narrow tab row.
    fn title(&self) -> &'static str;
    fn short(&self) -> &'static str;
    /// Why it has nothing to show for this Tether or this device, in a line; `None` when it has.
    fn unavailable(&self, context: &Context) -> Option<String>;
    /// Forgets everything: another device, or none, is watched.
    fn reset(&mut self);
    /// The tab is shown: asks for what it needs now (a first load, a refresh that is due).
    fn due(&mut self, context: &Context, effects: &mut Effects);
    /// When it wants `due` again even if nothing happens.
    fn deadline(&self) -> Option<Instant> {
        None
    }
    /// When the call `tag` answered next was sent to Tether, told just before its answer: what
    /// a tab that reads a time window starts the next window from.
    fn sent(&mut self, _tag: u32, _at: Instant) {}
    /// The answer to one of its calls, made for the device it shows now.
    fn answer(&mut self, tag: u32, answer: Answer, context: &Context, effects: &mut Effects);
    /// A key while the inspector has the keyboard; `false` when it is not one of the tab's.
    fn key(&mut self, key: Key, context: &Context, effects: &mut Effects) -> bool;
    /// Pasted text while the inspector has the keyboard; `false` when the tab does not take it.
    fn paste(&mut self, _text: &str, _context: &Context, _effects: &mut Effects) -> bool {
        false
    }
    /// A press on the line `line` (from 0) of what it drew.
    fn click(&mut self, _line: usize, _context: &Context, _effects: &mut Effects) {}
    /// The wheel over it, down positive.
    fn scroll(&mut self, _by: isize) {}
    /// The answer to a question it asked in the status row: the text for a prompt.
    fn chosen(
        &mut self,
        _id: u32,
        _text: Option<String>,
        _context: &Context,
        _effects: &mut Effects,
    ) {
    }
    /// Its lines, each exactly `width` characters wide once its styles are left out; `focused`
    /// says the inspector has the keys, to colour a selection as the keyboard's.
    fn draw(&mut self, width: usize, rows: usize, focused: bool, context: &Context) -> Vec<String>;
    /// Its keys, for the status row.
    fn hint(&self, context: &Context) -> String;
    /// A field of its own is being typed into: it takes every key first.
    fn editing(&self) -> bool {
        false
    }
    /// Whether the answers to what it does (not to what it reads) still reach it once another
    /// device is followed, for what goes on regardless, as a build does.
    fn outlives_device(&self) -> bool {
        false
    }
    /// What it points at on the device's screen, to outline over the mirror.
    fn outline(&self) -> Option<Outline> {
        None
    }
}

/// A tab's place on the tab row, in columns from the panel's left edge (its separator is 0).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Placed {
    tab: usize,
    from: usize,
    to: usize,
    text: String,
}

/// The tab row laid out for a width: full names when they fit, else short ones; when even
/// those do not fit, as many as fit around the chosen one, with ‹ and › saying more are there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabBar {
    placed: Vec<Placed>,
    more_before: bool,
    more_after: bool,
    width: usize,
}

impl TabBar {
    pub fn lay_out(titles: &[(&str, &str)], selected: usize, width: usize) -> Self {
        let place = |names: &[(usize, &str)], start: usize| -> Vec<Placed> {
            let mut at = start;
            names
                .iter()
                .map(|&(tab, name)| {
                    let text = format!(" {name} ");
                    let length = text.chars().count();
                    let placed = Placed {
                        tab,
                        from: at,
                        to: at + length,
                        text,
                    };
                    at += length;
                    placed
                })
                .collect()
        };
        let fits = |placed: &[Placed], room: usize| placed.last().is_none_or(|p| p.to <= room);
        let full: Vec<(usize, &str)> = titles.iter().map(|t| t.0).enumerate().collect();
        let short: Vec<(usize, &str)> = titles.iter().map(|t| t.1).enumerate().collect();
        for names in [&full, &short] {
            let placed = place(names, 1);
            if fits(&placed, width) {
                return Self {
                    placed,
                    more_before: false,
                    more_after: false,
                    width,
                };
            }
        }
        // A window of short names around the chosen one, the first column kept for ‹ and the
        // last for ›.
        let selected = selected.min(titles.len().saturating_sub(1));
        let (mut first, mut last) = (selected, selected);
        let room = width.saturating_sub(2);
        let length = |from: usize, to: usize| -> usize {
            short[from..=to]
                .iter()
                .map(|(_, name)| name.chars().count() + 2)
                .sum()
        };
        loop {
            let mut grew = false;
            if last + 1 < short.len() && length(first, last + 1) <= room {
                last += 1;
                grew = true;
            }
            if first > 0 && length(first - 1, last) <= room {
                first -= 1;
                grew = true;
            }
            if !grew {
                break;
            }
        }
        let mut placed = place(&short[first..=last], 2);
        if let Some(only) = placed.first_mut()
            && only.to > width
        {
            // Not even the chosen one fits: cut its name.
            let keep = width.saturating_sub(2).max(1);
            only.text = fit_text(&only.text, keep);
            only.to = only.from + keep;
        }
        Self {
            placed,
            more_before: first > 0,
            more_after: last + 1 < short.len(),
            width,
        }
    }

    /// The tab under `column` (from 0, the separator), if any.
    pub fn at(&self, column: usize) -> Option<usize> {
        self.placed
            .iter()
            .find(|placed| (placed.from..placed.to).contains(&column))
            .map(|placed| placed.tab)
    }

    /// The row, its separator not included: the chosen tab in reverse video, bold while the
    /// inspector has the keyboard.
    pub fn draw(&self, selected: usize, focused: bool) -> String {
        let mut out = String::new();
        let mut at = 1;
        if self.more_before {
            out.push_str("\x1b[2m‹\x1b[0m");
            at = 2;
        }
        for placed in &self.placed {
            if placed.from > at {
                out.push_str(&" ".repeat(placed.from - at));
            }
            let style = match (placed.tab == selected, focused) {
                (true, true) => "1;7",
                (true, false) => "7",
                (false, _) => "2",
            };
            out.push_str(&format!("\x1b[{style}m{}\x1b[0m", placed.text));
            at = placed.to;
        }
        // From the column after the separator to the last one.
        let end = self.width;
        let after = usize::from(self.more_after);
        if at < end + 1 - after {
            out.push_str(&" ".repeat(end + 1 - after - at));
        }
        if self.more_after {
            out.push_str("\x1b[2m›\x1b[0m");
        }
        out
    }

    /// The text of the row without its styles, for tests.
    #[cfg(test)]
    pub fn plain(&self, selected: usize) -> String {
        strip(&self.draw(selected, false))
    }
}

/// `text` without its escape sequences.
#[cfg(test)]
pub fn strip(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// The inspector: its tabs, the one shown, and the calls they make.
pub struct Inspector {
    calls: Box<dyn TabCalls>,
    tabs: Vec<Box<dyn Tab>>,
    selected: usize,
    /// Counts the devices followed, so that late answers for an earlier one are told apart.
    epoch: u64,
    device: Option<String>,
    canvas: Canvas,
}

impl Inspector {
    /// The tabs this build has, in the Mac's order.
    pub fn new(calls: Box<dyn TabCalls>) -> Self {
        let mut inspector = Self::with_tabs(
            calls,
            vec![
                Box::new(settings::DeviceSettings::default()),
                Box::new(info::Info::default()),
                Box::new(apps::Apps::default()),
                Box::new(reports::Reports::default()),
                Box::new(network::Network::default()),
                Box::new(build::Build::default()),
                Box::new(actions::AppActions::default()),
                Box::new(accessibility::Accessibility::default()),
                Box::new(agent::Agent::default()),
            ],
        );
        inspector.open_on("Info");
        inspector
    }

    /// Shows the tab called `title` first, when there is one: the Mac's inspector opens on Info,
    /// which is not its first tab.
    fn open_on(&mut self, title: &str) {
        self.selected = self
            .tabs
            .iter()
            .position(|tab| tab.title() == title)
            .unwrap_or(0);
    }

    pub fn with_tabs(calls: Box<dyn TabCalls>, tabs: Vec<Box<dyn Tab>>) -> Self {
        Self {
            calls,
            tabs,
            selected: 0,
            epoch: 0,
            device: None,
            canvas: Canvas::default(),
        }
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    #[cfg(test)]
    pub fn select(&mut self, tab: usize) {
        if tab < self.tabs.len() {
            self.selected = tab;
        }
    }

    /// Follows `device` from now on: every tab starts again.
    pub fn follow(&mut self, device: Option<&str>) {
        if self.device.as_deref() == device {
            return;
        }
        self.device = device.map(str::to_owned);
        self.epoch += 1;
        self.calls.drop_reads();
        for tab in &mut self.tabs {
            tab.reset();
        }
    }

    /// Sends what a tab asked for, marked as its and as the device's; `false` when the queue
    /// was full.
    fn apply(&mut self, tab: usize, effects: &mut Effects) -> bool {
        let mut all_sent = true;
        for mut ask in effects.calls.drain(..) {
            ask.tab = tab;
            ask.epoch = self.epoch;
            ask.device = self.device.clone();
            all_sent &= self.calls.send(ask);
        }
        if effects.stop && !self.calls.cancel() {
            effects.say("This connection cannot stop a build: it runs to its end on the Mac.");
        }
        all_sent
    }

    /// Lets the tab shown ask for what is due, while the inspector is shown.
    pub fn tick(&mut self, shown: bool, context: &Context, effects: &mut Effects) {
        if !shown || self.device.is_none() {
            return;
        }
        let tab = &mut self.tabs[self.selected];
        if tab.unavailable(context).is_none() {
            tab.due(context, effects);
        }
        self.send(self.selected, effects);
    }

    fn send(&mut self, tab: usize, effects: &mut Effects) {
        if !self.apply(tab, effects) {
            effects.say("Too much at once: Tether is still busy with the inspector's calls.");
        }
    }

    /// What the tab shown points at on the screen.
    pub fn outline(&self) -> Option<Outline> {
        self.device.as_ref()?;
        self.tabs[self.selected].outline()
    }

    /// When the tab shown wants to be asked again.
    pub fn deadline(&self, shown: bool) -> Option<Instant> {
        shown.then(|| self.tabs[self.selected].deadline()).flatten()
    }

    /// Takes what the calls' thread has to say: answers go to their tab, questions back to the
    /// view.
    pub fn take(&mut self) -> Option<Back> {
        self.calls.take()
    }

    /// An answer: to its tab when it is for the device followed now. An action's answer for an
    /// earlier device is still said; a read's is dropped.
    pub fn answer(&mut self, reply: Reply, context: &Context, effects: &mut Effects) {
        let kept = self
            .tabs
            .get(reply.tab)
            .is_some_and(|tab| !reply.read && tab.outlives_device());
        if reply.tab >= self.tabs.len() || (reply.epoch != self.epoch && !kept) {
            if !reply.read {
                match reply.answer {
                    Answer::Done(result) => {
                        if let Some(line) = calls::first_line(&result) {
                            effects.say(line);
                        }
                    }
                    Answer::Failed(text) => effects.say(text),
                    Answer::Declined => effects.say("Declined."),
                    Answer::Missing(tool) => {
                        effects.say(format!("This Tether does not offer {tool}."))
                    }
                }
            }
            return;
        }
        self.tabs[reply.tab].sent(reply.tag, reply.sent);
        self.tabs[reply.tab].answer(reply.tag, reply.answer, context, effects);
        self.send(reply.tab, effects);
    }

    /// A key while the inspector has the keyboard; `false` when it is neither the tab's nor
    /// the inspector's.
    pub fn key(&mut self, key: Key, context: &Context, effects: &mut Effects) -> bool {
        let tab = self.selected;
        if self.tabs[tab].editing() {
            let taken = self.tabs[tab].key(key, context, effects);
            self.send(tab, effects);
            return taken;
        }
        match key {
            Key::Char(digit @ '1'..='9') => {
                let index = digit as usize - '1' as usize;
                if index < self.tabs.len() {
                    self.selected = index;
                }
                return true;
            }
            Key::Char('[') => {
                self.selected = (self.selected + self.tabs.len() - 1) % self.tabs.len();
                return true;
            }
            Key::Char(']') => {
                self.selected = (self.selected + 1) % self.tabs.len();
                return true;
            }
            _ => {}
        }
        if self.tabs[tab].unavailable(context).is_some() {
            return false;
        }
        let taken = self.tabs[tab].key(key, context, effects);
        self.send(tab, effects);
        taken
    }

    pub fn paste(&mut self, text: &str, context: &Context, effects: &mut Effects) -> bool {
        let tab = self.selected;
        if self.tabs[tab].unavailable(context).is_some() {
            return false;
        }
        let taken = self.tabs[tab].paste(text, context, effects);
        self.send(tab, effects);
        taken
    }

    /// The answer to a question tab `tab` asked in the status row.
    pub fn chosen(
        &mut self,
        tab: usize,
        id: u32,
        text: Option<String>,
        context: &Context,
        effects: &mut Effects,
    ) {
        if let Some(target) = self.tabs.get_mut(tab) {
            target.chosen(id, text, context, effects);
            self.send(tab, effects);
        }
    }

    /// The mouse in `area`, at the cell `column`, `row` (from 1).
    pub fn mouse(
        &mut self,
        kind: MouseKind,
        area: Area,
        column: u16,
        row: u16,
        context: &Context,
        effects: &mut Effects,
    ) {
        let tab = self.selected;
        match kind {
            MouseKind::Press(_) if row == area.row => {
                let bar = self.bar(area);
                if let Some(chosen) = bar.at(usize::from(column.saturating_sub(area.column))) {
                    self.selected = chosen;
                }
            }
            MouseKind::Press(_) => {
                if self.tabs[tab].unavailable(context).is_none() {
                    let line = usize::from(row.saturating_sub(area.row + 1));
                    self.tabs[tab].click(line, context, effects);
                    self.send(tab, effects);
                }
            }
            MouseKind::Wheel(_, down) if down != 0 => {
                self.tabs[tab].scroll(isize::from(down));
            }
            _ => {}
        }
    }

    fn bar(&self, area: Area) -> TabBar {
        let titles: Vec<(&str, &str)> = self
            .tabs
            .iter()
            .map(|tab| (tab.title(), tab.short()))
            .collect();
        TabBar::lay_out(
            &titles,
            self.selected,
            usize::from(area.columns.saturating_sub(1)),
        )
    }

    /// Draws the inspector in `area`: a line on its left, the tab row, then the tab shown.
    /// Only rows that changed are written; `again` writes them all.
    pub fn draw(&mut self, area: Area, focused: bool, again: bool, context: &Context) -> String {
        let width = usize::from(area.columns.saturating_sub(1));
        let rows = usize::from(area.rows.saturating_sub(1));
        let edge = "\x1b[2m│\x1b[0m";
        let mut out = vec![format!(
            "{edge}{}",
            self.bar(area).draw(self.selected, focused)
        )];
        let tab = &mut self.tabs[self.selected];
        let body = if self.device.is_none() {
            vec![dim(" No device is being watched.", width)]
        } else if let Some(why) = tab.unavailable(context) {
            vec![dim(&format!(" {why}"), width)]
        } else {
            tab.draw(width, rows, focused, context)
        };
        out.extend(
            body.into_iter()
                .take(rows)
                .map(|line| format!("{edge}{line}")),
        );
        let blank = format!("{edge}{}", " ".repeat(width));
        out.resize(usize::from(area.rows), blank);
        self.canvas.paint(area, &out, again)
    }

    /// The tab's keys, for the status row.
    pub fn hint(&self, context: &Context) -> String {
        let tab = &self.tabs[self.selected];
        let own = if self.device.is_some() && tab.unavailable(context).is_none() {
            format!("{} · ", tab.hint(context))
        } else {
            String::new()
        };
        format!("{own}1–{} or [ ] tabs · Tab to the screen", self.tabs.len())
    }

    pub fn forget(&mut self) {
        self.canvas.forget();
    }
}

/// A selection in a list and the first item shown, kept so that the selection stays in view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cursor {
    pub selected: usize,
    pub top: usize,
}

impl Cursor {
    /// Moves the selection by `by` items among `count`.
    pub fn move_by(&mut self, by: isize, count: usize) {
        self.selected = self
            .selected
            .saturating_add_signed(by)
            .min(count.saturating_sub(1));
    }

    /// The keys that move a selection: arrows, j and k, the page keys, Home and End, and G for
    /// the end. `page` is how many items one screen holds. `false` when `key` is not one.
    pub fn key(&mut self, key: Key, count: usize, page: usize) -> bool {
        let page = page.max(1) as isize;
        match key {
            Key::Up | Key::Char('k') => self.move_by(-1, count),
            Key::Down | Key::Char('j') => self.move_by(1, count),
            Key::PageUp => self.move_by(-page, count),
            Key::PageDown => self.move_by(page, count),
            Key::Home => self.selected = 0,
            Key::End | Key::Char('G') => self.selected = count.saturating_sub(1),
            _ => return false,
        }
        true
    }

    /// The items to show when `shown` fit, the selection among them.
    pub fn window(&mut self, count: usize, shown: usize) -> std::ops::Range<usize> {
        self.selected = self.selected.min(count.saturating_sub(1));
        let shown = shown.max(1);
        if self.selected < self.top {
            self.top = self.selected;
        } else if self.selected >= self.top + shown {
            self.top = self.selected + 1 - shown;
        }
        self.top = self.top.min(count.saturating_sub(shown));
        self.top..(self.top + shown).min(count)
    }
}

/// A line of text typed into a tab, such as a filter: `/` starts it, Return keeps it, Esc clears
/// it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Field {
    pub text: String,
    pub editing: bool,
}

impl Field {
    /// A key while it is being typed into; `true` when the text changed.
    pub fn key(&mut self, key: Key) -> bool {
        match key {
            Key::Char(character) => {
                self.text.push(character);
                true
            }
            Key::Backspace => self.text.pop().is_some(),
            Key::Control('u') => {
                let had = !self.text.is_empty();
                self.text.clear();
                had
            }
            Key::Enter => {
                self.editing = false;
                false
            }
            Key::Escape => {
                self.editing = false;
                let had = !self.text.is_empty();
                self.text.clear();
                had
            }
            _ => false,
        }
    }

    pub fn paste(&mut self, text: &str) {
        self.text.extend(text.chars().filter(|c| !c.is_control()));
    }

    /// Whether `haystack` holds the text, case ignored.
    pub fn matches(&self, haystack: &str) -> bool {
        self.text.is_empty() || haystack.to_lowercase().contains(&self.text.to_lowercase())
    }

    /// Its line: the text with a caret while typed into, `label` before it.
    pub fn line(&self, label: &str, width: usize) -> Option<String> {
        if self.editing {
            Some(format!(
                "\x1b[4m{}\x1b[0m",
                fit_text(&format!(" {label}: {}▏", self.text), width)
            ))
        } else if !self.text.is_empty() {
            Some(dim(&format!(" {label}: {}", self.text), width))
        } else {
            None
        }
    }
}

/// The colours of a selected row: blue while the panel has the keys, grey otherwise, as the
/// sidebar's.
pub fn selected(text: &str, width: usize, focused: bool) -> String {
    let style = if focused {
        "48;5;25;38;5;231"
    } else {
        "48;5;238;38;5;252"
    };
    format!("\x1b[{style}m{}\x1b[0m", fit_text(text, width))
}

/// A dim line of `width`.
pub fn dim(text: &str, width: usize) -> String {
    format!("\x1b[2m{}\x1b[0m", fit_text(text, width))
}

/// A section's title line, as the Mac's inspector titles its cards.
pub fn heading(text: &str, width: usize) -> String {
    format!("\x1b[1m{}\x1b[0m", fit_text(&format!(" {text}"), width))
}

/// A label and its value on one line: the label dim in a column of `label` characters, the
/// value cut to what is left.
pub fn labelled(label: &str, value: &str, label_width: usize, width: usize) -> String {
    let label = fit_text(&format!(" {label}"), label_width.min(width));
    let rest = width.saturating_sub(label_width.min(width));
    format!("\x1b[2m{label}\x1b[0m{}", fit_text(value, rest))
}

/// `text` cut in the middle to `width` characters, as the Mac cuts identifiers.
pub fn middle(text: &str, width: usize) -> String {
    let chars: Vec<char> = text.chars().filter(|c| !c.is_control()).collect();
    if chars.len() <= width {
        return chars.into_iter().collect();
    }
    if width < 3 {
        return chars.into_iter().take(width).collect();
    }
    let head = (width - 1) / 2;
    let tail = width - 1 - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// The terminal's clipboard set to `text` (OSC 52). The terminal decides whether to allow it;
/// nothing on this Mac is written by this process.
pub fn osc52(text: &str) -> String {
    use base64::Engine;
    let data = base64::engine::general_purpose::STANDARD.encode(text);
    format!("\x1b]52;c;{data}\x1b\\")
}

/// The JSON object in a result's first text, when it is one.
pub fn json_of(result: &Value) -> Option<Value> {
    serde_json::from_str(&calls::all_text(result)).ok()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    /// What went through a [`FakeCalls`]: the calls as they were queued, and what the thread is
    /// to say, one per `take`; a `None` ends a round of the view's loop.
    #[derive(Default)]
    pub struct Calls {
        pub sent: Vec<Ask>,
        pub backs: VecDeque<Option<Back>>,
        pub drops: usize,
    }

    /// Calls kept for the test to look at, through the handle it keeps.
    #[derive(Default, Clone)]
    pub struct FakeCalls(pub Rc<RefCell<Calls>>);

    impl TabCalls for FakeCalls {
        fn send(&mut self, ask: Ask) -> bool {
            self.0.borrow_mut().sent.push(ask);
            true
        }
        fn take(&mut self) -> Option<Back> {
            self.0.borrow_mut().backs.pop_front().flatten()
        }
        fn drop_reads(&mut self) {
            self.0.borrow_mut().drops += 1;
        }
    }

    /// An answer for the tab at `tab` (from 0) to its call `tag`, for the first device followed:
    /// a result, or with `Err("declined")` a declined call and other errors a failed one.
    pub fn reply(tab: usize, tag: u32, read: bool, result: Result<Value, &str>) -> Back {
        Back::Reply(Reply {
            tab,
            tag,
            epoch: 1,
            read,
            tool: "test",
            sent: Instant::now(),
            answer: match result {
                Ok(result) => Answer::Done(result),
                Err("declined") => Answer::Declined,
                Err(text) => Answer::Failed(text.into()),
            },
        })
    }

    pub fn context<'a>(
        row: Option<&'a Row>,
        meta: &'a Meta,
        mirror: &'a Mirror,
        tools: &'a [String],
    ) -> Context<'a> {
        Context {
            device: row.map(|row| row.id.as_str()),
            row,
            meta,
            mirror,
            tools,
            now: Instant::now(),
        }
    }

    const TITLES: [(&str, &str); 9] = [
        ("Device Settings", "Settings"),
        ("Info", "Info"),
        ("Apps", "Apps"),
        ("Reports", "Reports"),
        ("Network", "Network"),
        ("Build & Run", "Build"),
        ("App Actions", "Actions"),
        ("Accessibility", "A11y"),
        ("Agent", "Agent"),
    ];

    #[test]
    fn the_tab_row_uses_full_names_then_short_ones_then_a_window_around_the_chosen_one() {
        let three = &TITLES[1..4];
        let bar = TabBar::lay_out(three, 0, 47);
        assert_eq!(bar.plain(0), format!("{:47}", " Info  Apps  Reports"));
        assert_eq!(bar.plain(0).chars().count(), 47);
        assert_eq!(bar.at(1), Some(0));
        assert_eq!(bar.at(7), Some(1));
        assert_eq!(bar.at(13), Some(2));
        assert_eq!(bar.at(30), None);
        // Nine tabs in 70 columns: short names.
        let bar = TabBar::lay_out(&TITLES, 3, 70);
        assert!(
            bar.plain(3)
                .starts_with(" Settings  Info  Apps  Reports  Network ")
        );
        assert_eq!(bar.plain(3).chars().count(), 70);
        assert!(!bar.more_before && !bar.more_after);
        // In 35: a window around the chosen tab, with marks for the rest.
        let bar = TabBar::lay_out(&TITLES, 4, 35);
        let plain = bar.plain(4);
        assert_eq!(plain.chars().count(), 35, "{plain:?}");
        assert!(plain.starts_with('‹') && plain.ends_with('›'), "{plain:?}");
        assert!(plain.contains(" Network "));
        assert_eq!(bar.at(0), None);
        // The first and last tabs keep their side's mark off.
        let first = TabBar::lay_out(&TITLES, 0, 35).plain(0);
        assert!(first.starts_with("  Settings"), "{first:?}");
        let last = TabBar::lay_out(&TITLES, 8, 35).plain(8);
        assert!(last.starts_with('‹') && last.contains("Agent"), "{last:?}");
        // Too narrow for even one name: it is cut.
        let tiny = TabBar::lay_out(&TITLES, 0, 6).plain(0);
        assert_eq!(tiny.chars().count(), 6, "{tiny:?}");
    }

    #[test]
    fn a_cursor_keeps_its_selection_in_view_and_within_the_list() {
        let mut cursor = Cursor::default();
        assert_eq!(cursor.window(0, 5), 0..0);
        assert!(cursor.key(Key::Down, 20, 5));
        assert_eq!(cursor.window(20, 5), 0..5);
        assert!(cursor.key(Key::PageDown, 20, 5));
        assert_eq!(cursor.selected, 6);
        assert_eq!(cursor.window(20, 5), 2..7);
        assert!(cursor.key(Key::Char('G'), 20, 5));
        assert_eq!(cursor.window(20, 5), 15..20);
        cursor.move_by(-100, 20);
        assert_eq!(cursor.window(20, 5), 0..5);
        // The list shrinks under the selection.
        cursor.selected = 19;
        assert_eq!(cursor.window(3, 5), 0..3);
        assert_eq!(cursor.selected, 2);
        assert!(!cursor.key(Key::Char('x'), 3, 5));
    }

    #[test]
    fn a_field_is_typed_kept_and_cleared() {
        let mut field = Field {
            editing: true,
            ..Field::default()
        };
        for character in "Notes".chars() {
            assert!(field.key(Key::Char(character)));
        }
        assert!(field.key(Key::Backspace));
        assert!(field.matches("com.example.NOTEPAD"));
        assert!(!field.matches("Safari"));
        assert_eq!(
            strip(&field.line("Filter", 20).unwrap()),
            " Filter: Note▏      "
        );
        assert!(!field.key(Key::Enter));
        assert!(!field.editing);
        assert_eq!(
            strip(&field.line("Filter", 20).unwrap()),
            " Filter: Note       "
        );
        field.editing = true;
        assert!(field.key(Key::Escape));
        assert!(field.text.is_empty() && field.line("Filter", 20).is_none());
    }

    #[test]
    fn identifiers_are_cut_in_the_middle_and_copied_through_the_terminal() {
        assert_eq!(
            middle("00000000-0000-0000-0000-00000000A001", 15),
            "0000000…000A001"
        );
        assert_eq!(middle("short", 15), "short");
        assert_eq!(osc52("A001"), "\x1b]52;c;QTAwMQ==\x1b\\");
    }

    /// A tab that asks for one read when shown, and says what it got.
    #[derive(Default)]
    struct Probe {
        loaded: Option<String>,
        asked: bool,
        resets: usize,
    }

    impl Tab for Probe {
        fn title(&self) -> &'static str {
            "Probe"
        }
        fn short(&self) -> &'static str {
            "Probe"
        }
        fn unavailable(&self, context: &Context) -> Option<String> {
            (!context.has("list_apps")).then(|| "This Tether does not list apps.".into())
        }
        fn reset(&mut self) {
            *self = Self {
                resets: self.resets + 1,
                ..Self::default()
            };
        }
        fn due(&mut self, _: &Context, effects: &mut Effects) {
            if !self.asked {
                self.asked = true;
                effects.call(Ask::read(1, "list_apps", serde_json::Map::new()));
            }
        }
        fn answer(&mut self, _: u32, answer: Answer, _: &Context, _: &mut Effects) {
            self.loaded = Some(format!("{answer:?}"));
        }
        fn key(&mut self, _: Key, _: &Context, _: &mut Effects) -> bool {
            false
        }
        fn draw(&mut self, width: usize, _: usize, _: bool, _: &Context) -> Vec<String> {
            vec![fit_text(
                self.loaded.as_deref().unwrap_or("Loading…"),
                width,
            )]
        }
        fn hint(&self, _: &Context) -> String {
            "probe".into()
        }
    }

    #[test]
    fn a_tab_asks_only_while_shown_and_late_answers_for_another_device_are_dropped() {
        let calls = FakeCalls::default();
        let mut inspector = Inspector::with_tabs(
            Box::new(calls.clone()),
            vec![Box::new(Probe::default()), Box::new(Probe::default())],
        );
        let meta = Meta::default();
        let mirror = Mirror::default();
        let tools = vec!["list_apps".to_owned()];
        let context = context(None, &meta, &mirror, &tools);
        let mut effects = Effects::default();
        // No device yet: nothing.
        inspector.tick(true, &context, &mut effects);
        inspector.follow(Some("A"));
        // Hidden: nothing.
        inspector.tick(false, &context, &mut effects);
        assert!(calls.0.borrow().sent.is_empty());
        inspector.tick(true, &context, &mut effects);
        inspector.tick(true, &context, &mut effects);
        inspector.select(1);
        inspector.tick(true, &context, &mut effects);
        let calls_made = std::mem::take(&mut calls.0.borrow_mut().sent);
        assert_eq!(calls_made.len(), 2);
        assert_eq!(
            calls_made
                .iter()
                .map(|ask| (ask.tab, ask.epoch, ask.device.clone()))
                .collect::<Vec<_>>(),
            [(0, 1, Some("A".into())), (1, 1, Some("A".into()))]
        );
        // Another device: reads waiting are dropped, the tabs start again.
        inspector.follow(Some("B"));
        assert_eq!(calls.0.borrow().drops, 2);
        let reply = |epoch, read| Reply {
            tab: 1,
            tag: 1,
            epoch,
            read,
            tool: "list_apps",
            sent: Instant::now(),
            answer: Answer::Done(result_text("Uninstalled X from A.", false)),
        };
        inspector.answer(reply(1, true), &context, &mut effects);
        assert_eq!(effects.say, None);
        inspector.answer(reply(1, false), &context, &mut effects);
        assert_eq!(effects.say.as_deref(), Some("Uninstalled X from A."));
        let area = Area {
            column: 101,
            columns: 40,
            row: 2,
            rows: 10,
        };
        let drawn = strip(&inspector.draw(area, true, false, &context));
        assert!(drawn.contains("Loading…"), "{drawn:?}");
        inspector.answer(reply(2, true), &context, &mut effects);
        let drawn = strip(&inspector.draw(area, true, false, &context));
        assert!(drawn.contains("Done"), "{drawn:?}");
        // Without the tool, one line says so and no call is made.
        let none: Vec<String> = Vec::new();
        let bare = super::tests::context(None, &meta, &mirror, &none);
        inspector.select(0);
        inspector.tick(true, &bare, &mut effects);
        assert!(calls.0.borrow().sent.is_empty());
        let drawn = strip(&inspector.draw(area, true, true, &bare));
        assert!(
            drawn.contains("This Tether does not list apps."),
            "{drawn:?}"
        );
        // Keys: numbers and brackets choose tabs.
        assert!(inspector.key(Key::Char('2'), &context, &mut effects));
        assert_eq!(inspector.selected(), 1);
        assert!(inspector.key(Key::Char(']'), &context, &mut effects));
        assert_eq!(inspector.selected(), 0);
        assert!(inspector.key(Key::Char('['), &context, &mut effects));
        assert_eq!(inspector.selected(), 1);
        assert!(!inspector.key(Key::Char('q'), &context, &mut effects));
    }
}
