//! The Reports tab: the device's system log and its diagnostic reports, in the Mac Reports tab's
//! sections and order: Crashes, Spins, Logs and Diagnostics (Crashes, ANRs, Logcat and
//! Diagnostics on Android). It opens on Logs.
//!
//! The log follows the device: while the tab shows it and it is not paused, `read_logs` is called
//! every [`POLL`] and on Control-R. The tool reads a window of time back from when it runs, so
//! each read reaches back to when the one before it was sent, and [`OVERLAP`] seconds more. A
//! line that arrived late, or that the clocks place a little early, is caught by the overlap,
//! and the lines read twice are recognised and dropped: among the lines kept from the start of
//! the new read on, each line of the new read is matched once against an identical one (same
//! time to the millisecond, process, place and message) before it counts as new. A read that hit
//! the tool's limit leaves a marked gap where lines were left out. At most [`MOST_KEPT`] lines are
//! kept, the oldest going first.
//!
//! The report sections list `list_crash_reports` of their kind when shown and on Control-R;
//! Return reads one with `read_crash_report` and shows Tether's summary: the exception, how the
//! process ended, and the crashed thread's frames.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use serde_json::{Map, Value, json};

use super::super::input::Key;
use super::super::panel::fit_text;
use super::calls::all_text;
use super::{Answer, Ask, Context, Cursor, Effects, Field, Tab, Ui, dim, json_of, selected};

const LOGS: u32 = 1;
const LIST: u32 = 2;
const READ: u32 = 3;
const PROCESS: u32 = 10;

/// How often the log is read while it is shown and not paused.
pub const POLL: Duration = Duration::from_secs(10);
/// How many seconds each read reaches back before the last one was sent.
pub const OVERLAP: u64 = 3;
/// How far back the first read goes.
const FIRST_WINDOW: u64 = 300;
/// The most lines a read asks for, the tool's own most.
const READ_LIMIT: u64 = 1000;
/// The most lines kept for scrolling back.
pub const MOST_KEPT: usize = 5000;
/// The most reports listed in a section.
const LIST_LIMIT: u64 = 100;

/// The log levels `read_logs` takes, from the least serious.
const LEVELS: [&str; 5] = ["debug", "info", "notice", "error", "fault"];

fn level_title(level: &str, android: bool) -> &'static str {
    match (level, android) {
        ("debug", _) => "Debug",
        ("info", _) => "Info",
        ("notice", true) => "Warn",
        ("notice", false) => "Notice",
        ("error", _) => "Error",
        ("fault", true) => "Fatal",
        _ => "Fault",
    }
}

/// The sections, by place.
const CRASHES: usize = 0;
const HANGS: usize = 1;
const LOG: usize = 2;
const DIAGNOSTICS: usize = 3;

fn section_titles(android: bool) -> [&'static str; 4] {
    if android {
        ["Crashes", "ANRs", "Logcat", "Diagnostics"]
    } else {
        ["Crashes", "Spins", "Logs", "Diagnostics"]
    }
}

/// The `kind` `list_crash_reports` takes for a report section.
fn kind(section: usize) -> &'static str {
    match section {
        CRASHES => "crash",
        HANGS => "hang",
        DIAGNOSTICS => "diagnostic",
        _ => "all",
    }
}

/// One log line, with the lines of its message after the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub at: Option<DateTime<Utc>>,
    pub level: String,
    /// As Tether wrote it, continuation lines included.
    pub raw: String,
    /// A mark where lines were left out, not a line of the log.
    pub gap: bool,
}

/// What one read returned.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Batch {
    pub entries: Vec<Entry>,
    /// The read hit the tool's limit: older lines in its window were left out.
    pub cut: bool,
}

/// The lines of a `read_logs` text: each starts with its time and level; a line that does not
/// continues the message before it. The notes Tether adds about lines left out mark the read as
/// cut.
pub fn parse_logs(text: &str) -> Batch {
    let mut batch = Batch::default();
    for line in text.lines() {
        if line.starts_with("… ") && batch.entries.is_empty() {
            batch.cut = true;
            continue;
        }
        if line.starts_with("No log lines match in the last ") && batch.entries.is_empty() {
            continue;
        }
        let mut words = line.splitn(3, ' ');
        let at = words
            .next()
            .and_then(|word| DateTime::parse_from_rfc3339(word).ok());
        let level = words.next().filter(|level| LEVELS.contains(level));
        match (at, level) {
            (Some(at), Some(level)) => batch.entries.push(Entry {
                at: Some(at.with_timezone(&Utc)),
                level: level.to_owned(),
                raw: line.to_owned(),
                gap: false,
            }),
            _ => {
                if let Some(last) = batch.entries.last_mut() {
                    last.raw.push('\n');
                    last.raw.push_str(line);
                }
            }
        }
    }
    batch
}

/// The log kept for the view, in time order, and where it is scrolled to.
#[derive(Debug, Default)]
pub struct Log {
    pub entries: VecDeque<Entry>,
    /// The entry at the bottom of the view; `None` follows the newest.
    pub anchor: Option<usize>,
}

impl Log {
    /// Adds what a read returned that is not already kept; returns how many lines were new.
    pub fn merge(&mut self, batch: Batch) -> usize {
        let first = batch.entries.iter().filter_map(|entry| entry.at).min();
        // The lines kept from the start of this read on, each to be matched once.
        let mut kept: HashMap<String, usize> = HashMap::new();
        if let Some(first) = first {
            for entry in self.entries.iter().rev() {
                match entry.at {
                    Some(at) if at < first => break,
                    _ if entry.gap => {}
                    _ => *kept.entry(entry.raw.clone()).or_default() += 1,
                }
            }
        }
        let mut added = 0;
        if batch.cut
            && let Some(first) = first
            && !self.entries.is_empty()
        {
            self.insert(Entry {
                at: Some(first),
                level: String::new(),
                raw: format!(
                    "lines were left out here: a read returns at most {READ_LIMIT}; filter by \
                     level or process to see them"
                ),
                gap: true,
            });
        }
        for entry in batch.entries {
            if let Some(count) = kept.get_mut(&entry.raw)
                && *count > 0
            {
                *count -= 1;
                continue;
            }
            self.insert(entry);
            added += 1;
        }
        while self.entries.len() > MOST_KEPT {
            self.entries.pop_front();
            self.anchor = self.anchor.map(|anchor| anchor.saturating_sub(1));
        }
        added
    }

    /// Puts `entry` after every one not later than it, keeping the view where it was.
    fn insert(&mut self, entry: Entry) {
        let at = self
            .entries
            .iter()
            .rposition(|kept| kept.at <= entry.at)
            .map_or(0, |index| index + 1);
        self.entries.insert(at, entry);
        if let Some(anchor) = self.anchor.as_mut()
            && at <= *anchor
        {
            *anchor += 1;
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.anchor = None;
    }

    fn bottom(&self) -> usize {
        self.anchor
            .unwrap_or(self.entries.len().saturating_sub(1))
            .min(self.entries.len().saturating_sub(1))
    }

    /// Moves the view by `by` lines of the log, following again past the newest.
    fn move_by(&mut self, by: isize) {
        if self.entries.is_empty() {
            return;
        }
        let bottom = self.bottom().saturating_add_signed(by);
        self.anchor = (bottom < self.entries.len() - 1).then_some(bottom);
    }
}

/// The time of a line on this Mac's clock: `14:02:07.415`.
fn local_time(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%H:%M:%S%.3f").to_string()
}

/// The part of a line after its time and level, `NotesDemo[4242] (com.example.Notes/sync) Sync
/// failed`, as the process and the message, leaving out the process id and the subsystem.
pub fn brief(rest: &str) -> String {
    // The process ends at its id, `[4242]`, when one follows its first word, or at the first
    // space.
    let word = rest.find(' ').unwrap_or(rest.len());
    let pid = rest[..word].find('[').and_then(|at| {
        let digits = rest[at + 1..word].strip_suffix(']')?;
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some((at, word - 1))
    });
    let (process, after) = match pid {
        Some((at, close)) => (&rest[..at], &rest[close + 1..]),
        None => rest.split_at(rest.find(' ').unwrap_or(rest.len())),
    };
    let mut message = after.strip_prefix(' ').unwrap_or(after);
    if message.starts_with('(')
        && let Some(close) = message.find(") ")
    {
        message = &message[close + 2..];
    }
    format!("{process} {message}")
}

/// An entry's text as shown: local time, level letter and the rest of the line (`full`), or the
/// process and message alone, then its other lines indented.
fn shown(entry: &Entry, full: bool) -> (String, &'static str) {
    if entry.gap {
        return (format!(" … {}", entry.raw), "2");
    }
    let mut lines = entry.raw.lines();
    let first = lines.next().unwrap_or_default();
    let rest = first.splitn(3, ' ').nth(2).unwrap_or_default();
    let (letter, style) = match entry.level.as_str() {
        "fault" => ("F", "35"),
        "error" => ("E", "31"),
        "notice" => ("N", ""),
        "info" => ("I", "2"),
        _ => ("D", "2"),
    };
    let time = entry.at.map(local_time).unwrap_or_default();
    let rest = if full { rest.to_owned() } else { brief(rest) };
    let mut text = format!(" {time} {letter} {rest}");
    for line in lines {
        text.push_str("\n   ");
        text.push_str(line);
    }
    (text, style)
}

/// `text` as lines of `width`: cut with an ellipsis, or wrapped with the lines after the first
/// indented.
fn layout(text: &str, width: usize, wrap: bool) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split('\n') {
        if !wrap {
            out.push(fit_text(line, width));
            continue;
        }
        let chars: Vec<char> = line.chars().filter(|c| !c.is_control()).collect();
        let mut at = 0;
        let mut first = true;
        loop {
            let indent = if first { 0 } else { 2 };
            let room = width.saturating_sub(indent).max(1);
            let end = (at + room).min(chars.len());
            let piece: String = chars[at..end].iter().collect();
            out.push(fit_text(&format!("{}{piece}", " ".repeat(indent)), width));
            at = end;
            first = false;
            if at >= chars.len() {
                break;
            }
        }
    }
    out
}

/// One diagnostic report in a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub id: String,
    pub name: String,
    pub process: Option<String>,
    pub date: Option<DateTime<Utc>>,
}

/// The reports in a `list_crash_reports` result in JSON; `None` when it is not one.
pub fn parse_reports(result: &Value) -> Option<Vec<Report>> {
    let reports = json_of(result)?.get("reports")?.as_array()?.clone();
    Some(
        reports
            .iter()
            .filter_map(|report| {
                let text = |key: &str| report.get(key).and_then(Value::as_str).map(str::to_owned);
                Some(Report {
                    id: text("id")?,
                    name: text("name").unwrap_or_default(),
                    process: text("process"),
                    date: text("date")
                        .and_then(|date| DateTime::parse_from_rfc3339(&date).ok())
                        .map(|date| date.with_timezone(&Utc)),
                })
            })
            .collect(),
    )
}

/// The lines of one report as the tab shows it, each with its style: Tether's summary with the
/// exception and the crashed thread marked, or the report's first lines as written when Tether
/// could not summarise it.
pub fn summary_lines(result: &Value) -> Vec<(String, &'static str)> {
    let Some(report) = json_of(result) else {
        // An older Tether answers in text.
        return all_text(result)
            .lines()
            .map(|line| (line.to_owned(), ""))
            .collect();
    };
    if let Some(summary) = report.get("summary").and_then(Value::as_str) {
        return summary
            .lines()
            .map(|line| {
                let style = if line.starts_with("Exception:") {
                    "1;31"
                } else if line.starts_with("Crashed thread") || line.starts_with("Last exception") {
                    "1"
                } else if line.starts_with("Termination:") || line.starts_with("Message:") {
                    "33"
                } else if line.starts_with("  ") {
                    ""
                } else {
                    "2"
                };
                (line.to_owned(), style)
            })
            .collect();
    }
    let mut lines = vec![(
        "Tether cannot summarise this report; its first lines as written:".to_owned(),
        "2",
    )];
    if let Some(original) = report.get("original").and_then(Value::as_str) {
        lines.extend(original.lines().take(400).map(|line| (line.to_owned(), "")));
    }
    lines
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Load {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed(String),
}

#[derive(Debug, Default)]
struct Listing {
    load: Load,
    reports: Vec<Report>,
    cursor: Cursor,
}

/// One report open.
#[derive(Debug)]
struct Detail {
    title: String,
    lines: Vec<(String, &'static str)>,
    loading: bool,
    scroll: usize,
}

pub struct Reports {
    section: usize,
    log: Log,
    /// Not read while paused.
    paused: bool,
    level: usize,
    process: String,
    search: Field,
    /// The entry the last search went to.
    found: Option<usize>,
    wrap: bool,
    /// When the last log read was sent: the next one reaches back to it.
    since: Option<Instant>,
    reading: bool,
    next_read: Option<Instant>,
    /// Why the last read failed, until one works.
    failed: Option<String>,
    /// What changed the log's reads, so that a read made before is not mixed in.
    filters: u32,
    lists: [Listing; 4],
    detail: Option<Detail>,
    /// Rows of content the last draw had, for the page keys.
    page: usize,
}

impl Default for Reports {
    fn default() -> Self {
        Self {
            section: LOG,
            log: Log::default(),
            paused: false,
            level: 2,
            process: String::new(),
            search: Field::default(),
            found: None,
            wrap: false,
            since: None,
            reading: false,
            next_read: None,
            failed: None,
            filters: 0,
            lists: Default::default(),
            detail: None,
            page: 1,
        }
    }
}

impl Reports {
    /// Asks for the log since the last read, or for the last few minutes at first.
    fn read_log(&mut self, context: &Context, effects: &mut Effects) {
        if !context.has("read_logs") {
            return;
        }
        let mut arguments = Map::new();
        arguments.insert("level".into(), json!(LEVELS[self.level]));
        arguments.insert("limit".into(), json!(READ_LIMIT));
        if !self.process.is_empty() {
            arguments.insert("process".into(), json!(self.process));
        }
        let mut ask = Ask::read(LOGS + self.filters * 16, "read_logs", arguments);
        match self.since {
            Some(since) => ask.since = Some((since, OVERLAP)),
            None => {
                ask.arguments
                    .insert("last_seconds".into(), json!(FIRST_WINDOW));
            }
        }
        effects.call(ask);
        self.reading = true;
    }

    /// Starts the log again, for another level or process.
    fn restart_log(&mut self, context: &Context, effects: &mut Effects) {
        self.log.clear();
        self.since = None;
        self.found = None;
        self.failed = None;
        self.filters += 1;
        self.reading = false;
        self.read_log(context, effects);
    }

    fn list(&mut self, section: usize, context: &Context, effects: &mut Effects) {
        if !context.has("list_crash_reports") {
            return;
        }
        let mut arguments = Map::new();
        arguments.insert("kind".into(), json!(kind(section)));
        arguments.insert("limit".into(), json!(LIST_LIMIT));
        arguments.insert("format".into(), json!("json"));
        effects.call(Ask::read(
            LIST + section as u32 * 16,
            "list_crash_reports",
            arguments,
        ));
        let listing = &mut self.lists[section];
        if listing.load != Load::Ready {
            listing.load = Load::Loading;
        }
    }

    fn open(&mut self, context: &Context, effects: &mut Effects) {
        let listing = &self.lists[self.section];
        let Some(report) = listing.reports.get(listing.cursor.selected).cloned() else {
            return;
        };
        if !context.has("read_crash_report") {
            effects.say("This Tether does not offer read_crash_report.");
            return;
        }
        let mut arguments = Map::new();
        arguments.insert("id".into(), json!(report.id));
        arguments.insert("format".into(), json!("json"));
        effects.call(Ask::read(READ, "read_crash_report", arguments));
        let date = report.date.map(|date| {
            date.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        });
        self.detail = Some(Detail {
            title: [Some(report.name.clone()), date]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · "),
            lines: Vec::new(),
            loading: true,
            scroll: 0,
        });
    }

    fn switch(&mut self, by: isize, context: &Context, effects: &mut Effects) {
        self.section = (self.section as isize + by).rem_euclid(4) as usize;
        self.detail = None;
        self.enter(context, effects);
    }

    /// The section is shown: a report list is read again each time.
    fn enter(&mut self, context: &Context, effects: &mut Effects) {
        if self.section != LOG {
            self.list(self.section, context, effects);
        }
    }

    /// Goes to the next entry that matches the search, newer with `newer`, from the one shown.
    fn find(&mut self, newer: bool, effects: &mut Effects) {
        if self.search.text.is_empty() {
            return;
        }
        let count = self.log.entries.len();
        let from = self.found.unwrap_or(if newer { 0 } else { count });
        let matches = |index: &usize| {
            let entry = &self.log.entries[*index];
            !entry.gap && self.search.matches(&entry.raw)
        };
        let found = if newer {
            (from + usize::from(self.found.is_some())..count).find(matches)
        } else {
            (0..from).rev().find(matches)
        };
        match found {
            Some(index) => {
                self.found = Some(index);
                self.log.anchor = (index + 1 < count).then_some(index);
            }
            None => effects.say(format!("No more lines with “{}”.", self.search.text)),
        }
    }

    fn log_key(&mut self, key: Key, context: &Context, effects: &mut Effects) -> bool {
        if self.search.editing {
            self.search.key(key);
            if !self.search.editing && !self.search.text.is_empty() {
                self.found = None;
                self.find(false, effects);
            }
            return true;
        }
        let page = self.page.max(1) as isize;
        match key {
            Key::Up | Key::Char('k') => self.log.move_by(-1),
            Key::Down | Key::Char('j') => self.log.move_by(1),
            Key::PageUp => self.log.move_by(-page),
            Key::PageDown => self.log.move_by(page),
            Key::Home => self.log.anchor = Some(0),
            Key::End | Key::Char('G' | 'F') => self.log.anchor = None,
            Key::Char(' ') => {
                self.paused = !self.paused;
                if !self.paused {
                    self.next_read = None;
                }
            }
            Key::Char('v') => {
                self.level = (self.level + 1) % LEVELS.len();
                self.restart_log(context, effects);
            }
            Key::Char('p') => {
                effects.ui = Some(Ui::Prompt {
                    label: "Only the process (empty for all)".into(),
                    text: self.process.clone(),
                    id: PROCESS,
                });
            }
            Key::Char('/') => self.search.editing = true,
            Key::Char('n') => self.find(true, effects),
            Key::Char('N') => self.find(false, effects),
            Key::Escape if !self.search.text.is_empty() => {
                self.search = Field::default();
                self.found = None;
            }
            Key::Char('c') => {
                // The next read still starts from the last one: clearing loses nothing new.
                self.log.clear();
                self.found = None;
            }
            Key::Char('w') => self.wrap = !self.wrap,
            Key::Control('r') if !self.reading => self.read_log(context, effects),
            Key::Control('r') => {}
            _ => return false,
        }
        true
    }

    fn draw_log(&mut self, width: usize, room: usize, lines: &mut Vec<String>) {
        let count = self.log.entries.len();
        if count == 0 {
            let text = match (&self.failed, self.since.is_some()) {
                (Some(failed), _) => format!(" {failed}"),
                (None, true) => " No log lines yet.".to_owned(),
                (None, false) => " Reading the log…".to_owned(),
            };
            lines.push(dim(&text, width));
            return;
        }
        // From the entry at the bottom up, then down from it when the top is reached first.
        let bottom = self.log.bottom();
        let style_of = |index: usize, style: &'static str, entry: &Entry| -> String {
            if Some(index) == self.found {
                "43;30".to_owned()
            } else if !self.search.text.is_empty() && !entry.gap && self.search.matches(&entry.raw)
            {
                "7".to_owned()
            } else {
                style.to_owned()
            }
        };
        let mut above: Vec<String> = Vec::new();
        let mut index = bottom + 1;
        while index > 0 && above.len() < room {
            index -= 1;
            let entry = &self.log.entries[index];
            let (text, style) = shown(entry, self.wrap);
            let style = style_of(index, style, entry);
            let mut pieces = layout(&text, width, self.wrap);
            while let Some(piece) = pieces.pop() {
                if above.len() < room {
                    above.push(format!("\x1b[{style}m{piece}\x1b[0m"));
                }
            }
        }
        above.reverse();
        let mut index = bottom + 1;
        while above.len() < room && index < count {
            let entry = &self.log.entries[index];
            let (text, style) = shown(entry, self.wrap);
            let style = style_of(index, style, entry);
            for piece in layout(&text, width, self.wrap) {
                if above.len() < room {
                    above.push(format!("\x1b[{style}m{piece}\x1b[0m"));
                }
            }
            index += 1;
        }
        lines.extend(above);
    }

    fn draw_list(&mut self, width: usize, room: usize, focused: bool, lines: &mut Vec<String>) {
        let listing = &mut self.lists[self.section];
        let empty = match &listing.load {
            Load::Idle | Load::Loading if listing.reports.is_empty() => {
                Some(" Reading the reports…".to_owned())
            }
            Load::Failed(text) if listing.reports.is_empty() => Some(format!(" {text}")),
            _ if listing.reports.is_empty() => Some(" No reports.".to_owned()),
            _ => None,
        };
        if let Some(empty) = empty {
            lines.push(dim(&empty, width));
            return;
        }
        self.page = (room / 2).max(1);
        let range = listing.cursor.window(listing.reports.len(), self.page);
        for index in range {
            let report = &listing.reports[index];
            let date = report
                .date
                .map(|date| date.with_timezone(&Local).format("%m-%d %H:%M").to_string())
                .unwrap_or_default();
            let title = report.process.as_deref().unwrap_or(&report.name);
            let name_room = width.saturating_sub(3 + date.chars().count());
            let first = format!(" {} {date} ", fit_text(title, name_room));
            let second = fit_text(&format!("   {}", report.name), width);
            if index == listing.cursor.selected {
                lines.push(selected(&first, width, focused));
                lines.push(selected(&second, width, focused));
            } else {
                lines.push(fit_text(&first, width));
                lines.push(format!("\x1b[2m{second}\x1b[0m"));
            }
        }
    }

    fn draw_detail(&mut self, width: usize, room: usize, lines: &mut Vec<String>) {
        let Some(detail) = self.detail.as_mut() else {
            return;
        };
        lines.push(format!(
            "\x1b[1m{}\x1b[0m",
            fit_text(&format!(" ‹ {}", detail.title), width)
        ));
        if detail.loading {
            lines.push(dim(" Reading the report…", width));
            return;
        }
        let mut shown: Vec<String> = Vec::new();
        for (line, style) in &detail.lines {
            for piece in layout(&format!(" {line}"), width, self.wrap) {
                shown.push(format!("\x1b[{style}m{piece}\x1b[0m"));
            }
        }
        let room = room.saturating_sub(1);
        detail.scroll = detail.scroll.min(shown.len().saturating_sub(room));
        self.page = room.max(1);
        lines.extend(shown.into_iter().skip(detail.scroll).take(room));
    }
}

impl Tab for Reports {
    fn title(&self) -> &'static str {
        "Reports"
    }

    fn short(&self) -> &'static str {
        "Reports"
    }

    fn unavailable(&self, context: &Context) -> Option<String> {
        (!context.has("read_logs") && !context.has("list_crash_reports"))
            .then(|| "This Tether reads no logs or reports (read_logs, list_crash_reports).".into())
    }

    fn reset(&mut self) {
        let (section, wrap) = (self.section, self.wrap);
        *self = Self {
            section,
            wrap,
            ..Self::default()
        };
    }

    fn due(&mut self, context: &Context, effects: &mut Effects) {
        if self.section == LOG {
            if !self.paused
                && !self.reading
                && self.next_read.is_none_or(|due| context.now >= due)
                && context.has("read_logs")
            {
                self.read_log(context, effects);
            }
        } else if self.lists[self.section].load == Load::Idle {
            self.list(self.section, context, effects);
        }
    }

    fn deadline(&self) -> Option<Instant> {
        (self.section == LOG && !self.paused && !self.reading)
            .then_some(self.next_read)
            .flatten()
    }

    fn sent(&mut self, tag: u32, at: Instant) {
        if tag == LOGS + self.filters * 16 {
            self.since = Some(at);
        }
    }

    fn answer(&mut self, tag: u32, answer: Answer, context: &Context, effects: &mut Effects) {
        if tag % 16 == LOGS {
            if tag != LOGS + self.filters * 16 {
                // A read made with filters since changed.
                return;
            }
            self.reading = false;
            self.next_read = Some(context.now + POLL);
            match answer {
                Answer::Done(result) => {
                    self.failed = None;
                    self.log.merge(parse_logs(&all_text(&result)));
                }
                Answer::Failed(text) => self.failed = Some(text),
                Answer::Declined => self.failed = Some("Declined.".into()),
                Answer::Missing(tool) => {
                    self.failed = Some(format!("This Tether does not offer {tool}."));
                }
            }
            return;
        }
        if tag % 16 == LIST {
            let section = (tag / 16) as usize;
            let Some(listing) = self.lists.get_mut(section) else {
                return;
            };
            match answer {
                Answer::Done(result) => match parse_reports(&result) {
                    Some(reports) => {
                        listing.reports = reports;
                        listing.load = Load::Ready;
                    }
                    None => listing.load = Load::Failed(all_text(&result)),
                },
                Answer::Failed(text) => listing.load = Load::Failed(text),
                Answer::Declined => listing.load = Load::Failed("Declined.".into()),
                Answer::Missing(tool) => {
                    listing.load = Load::Failed(format!("This Tether does not offer {tool}."))
                }
            }
            return;
        }
        if tag == READ
            && let Some(detail) = self.detail.as_mut()
        {
            detail.loading = false;
            detail.lines = match answer {
                Answer::Done(result) => summary_lines(&result),
                Answer::Failed(text) => vec![(text, "2")],
                Answer::Declined => vec![("Declined.".into(), "2")],
                Answer::Missing(tool) => {
                    vec![(format!("This Tether does not offer {tool}."), "2")]
                }
            };
        }
        let _ = effects;
    }

    fn key(&mut self, key: Key, context: &Context, effects: &mut Effects) -> bool {
        if self.section == LOG && self.search.editing {
            return self.log_key(key, context, effects);
        }
        match key {
            Key::Char('<') | Key::Left => {
                self.switch(-1, context, effects);
                return true;
            }
            Key::Char('>') | Key::Right => {
                self.switch(1, context, effects);
                return true;
            }
            _ => {}
        }
        if self.section == LOG {
            return context.has("read_logs") && self.log_key(key, context, effects);
        }
        let page = self.page;
        if let Some(detail) = self.detail.as_mut() {
            match key {
                Key::Escape | Key::Backspace => self.detail = None,
                Key::Up | Key::Char('k') => detail.scroll = detail.scroll.saturating_sub(1),
                Key::Down | Key::Char('j') => detail.scroll += 1,
                Key::PageUp => detail.scroll = detail.scroll.saturating_sub(page),
                Key::PageDown | Key::Char(' ') => detail.scroll += page,
                Key::Home => detail.scroll = 0,
                Key::End | Key::Char('G') => detail.scroll = usize::MAX / 2,
                Key::Char('w') => self.wrap = !self.wrap,
                _ => return false,
            }
            return true;
        }
        let listing = &mut self.lists[self.section];
        if listing.cursor.key(key, listing.reports.len(), page) {
            return true;
        }
        match key {
            Key::Enter => self.open(context, effects),
            Key::Control('r') => self.list(self.section, context, effects),
            _ => return false,
        }
        true
    }

    fn paste(&mut self, text: &str, _: &Context, _: &mut Effects) -> bool {
        if self.section == LOG && self.search.editing {
            self.search.paste(text);
            return true;
        }
        false
    }

    fn click(&mut self, line: usize, context: &Context, effects: &mut Effects) {
        if line == 0 {
            // The row of sections: the next one.
            self.switch(1, context, effects);
            return;
        }
        if self.section == LOG || self.detail.is_some() {
            return;
        }
        let listing = &mut self.lists[self.section];
        let index = listing.cursor.top + (line - 1) / 2;
        if index < listing.reports.len() {
            if listing.cursor.selected == index {
                self.open(context, effects);
            } else {
                listing.cursor.selected = index;
            }
        }
    }

    fn scroll(&mut self, by: isize) {
        if self.section == LOG {
            self.log.move_by(by);
        } else if let Some(detail) = self.detail.as_mut() {
            detail.scroll = detail.scroll.saturating_add_signed(by);
        } else {
            let listing = &mut self.lists[self.section];
            listing.cursor.move_by(by, listing.reports.len());
        }
    }

    fn chosen(&mut self, id: u32, text: Option<String>, context: &Context, effects: &mut Effects) {
        if id == PROCESS
            && let Some(text) = text
        {
            let process = text.trim().to_owned();
            if process != self.process {
                self.process = process;
                self.restart_log(context, effects);
            }
        }
    }

    fn draw(&mut self, width: usize, rows: usize, focused: bool, context: &Context) -> Vec<String> {
        let android = context.is_android();
        let mut lines = Vec::new();
        let mut bar = String::new();
        let mut plain = 0;
        for (index, title) in section_titles(android).iter().enumerate() {
            let text = format!(" {title} ");
            plain += text.chars().count();
            let style = if index == self.section { "7" } else { "2" };
            bar.push_str(&format!("\x1b[{style}m{text}\x1b[0m"));
        }
        if plain <= width {
            lines.push(format!("{bar}{}", " ".repeat(width - plain)));
        } else {
            let title = section_titles(android)[self.section];
            lines.push(fit_text(&format!(" ‹ {title} ›"), width));
        }
        if self.section == LOG {
            if !context.has("read_logs") {
                lines.push(dim(" This Tether does not read logs (read_logs).", width));
                return lines;
            }
            let state = if self.paused {
                "paused"
            } else if self.log.anchor.is_some() {
                "scrolled back"
            } else {
                "following"
            };
            let process = if self.process.is_empty() {
                "every process"
            } else {
                self.process.as_str()
            };
            let level = level_title(LEVELS[self.level], android);
            let status = format!(" {level} and up · {process} · {state}");
            let count = format!("{} ", self.log.entries.len());
            let room = width.saturating_sub(count.chars().count());
            lines.push(format!("\x1b[2m{}{count}\x1b[0m", fit_text(&status, room)));
            if let Some(line) = self.search.line("Find", width) {
                lines.push(line);
            }
            let footer = self
                .failed
                .as_ref()
                .filter(|_| !self.log.entries.is_empty())
                .map(|failed| dim(&format!(" {failed}"), width));
            let room = rows.saturating_sub(lines.len() + usize::from(footer.is_some()));
            self.page = room.max(1);
            self.draw_log(width, room, &mut lines);
            if let Some(footer) = footer {
                lines.push(footer);
            }
        } else if !context.has("list_crash_reports") {
            lines.push(dim(
                " This Tether does not list reports (list_crash_reports).",
                width,
            ));
        } else if self.detail.is_some() {
            let room = rows.saturating_sub(lines.len());
            self.draw_detail(width, room, &mut lines);
        } else {
            let room = rows.saturating_sub(lines.len());
            self.draw_list(width, room, focused, &mut lines);
        }
        lines.truncate(rows);
        lines
    }

    fn hint(&self, _: &Context) -> String {
        if self.search.editing {
            return "type to find · Return finds it · Esc clears it".into();
        }
        if self.section == LOG {
            let pause = if self.paused { "resume" } else { "pause" };
            return format!(
                "< > sections · Space {pause} · F follows · v level · p process · / n N find · \
                 w wrap · c clear · ^R read"
            );
        }
        if self.detail.is_some() {
            return "arrows scroll · w wrap · Esc back".into();
        }
        "< > sections · Return opens · ^R reads again".into()
    }

    fn editing(&self) -> bool {
        self.section == LOG && self.search.editing
    }
}

#[cfg(test)]
mod tests {
    use super::super::calls::tests::text;
    use super::super::tests::context;
    use super::super::{Mirror, strip};
    use super::*;
    use crate::watch::Meta;

    fn line(second: u32, milli: u32, level: &str, message: &str) -> String {
        format!(
            "2026-12-03T02:14:{second:02}.{milli:03}Z {level} NotesDemo[4242] (com.example.Notes/sync) {message}"
        )
    }

    fn batch(lines: &[String]) -> Batch {
        parse_logs(&lines.join("\n"))
    }

    fn raws(log: &Log) -> Vec<String> {
        log.entries
            .iter()
            .map(|entry| entry.raw.rsplit(' ').next().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn log_text_becomes_entries_with_their_continuations_and_cut_marks() {
        let text = format!(
            "… 12 older lines left out (at most 1000 lines and 64 KB are returned). Narrow…\n{}\n  second line\n{}",
            line(1, 0, "error", "Sync failed"),
            line(2, 500, "notice", "Saved")
        );
        let batch = parse_logs(&text);
        assert!(batch.cut);
        assert_eq!(batch.entries.len(), 2);
        assert_eq!(batch.entries[0].level, "error");
        assert!(batch.entries[0].raw.ends_with("Sync failed\n  second line"));
        assert_eq!(
            parse_logs("No log lines match in the last 14 seconds."),
            Batch::default()
        );
        let showing = parse_logs(&format!(
            "… Showing the newest 1000 lines, the limit; older ones may exist.\n{}",
            line(3, 0, "info", "x")
        ));
        assert!(showing.cut);
    }

    #[test]
    fn overlapping_reads_add_each_line_once_and_late_ones_in_their_place() {
        let mut log = Log::default();
        assert_eq!(
            log.merge(batch(&[
                line(1, 0, "notice", "a"),
                line(2, 0, "notice", "b"),
                line(2, 0, "notice", "b"),
            ])),
            3
        );
        // The next read reaches back over b and b; one more b came in the same millisecond, and
        // a line from before them arrived late.
        assert_eq!(
            log.merge(batch(&[
                line(1, 500, "notice", "late"),
                line(2, 0, "notice", "b"),
                line(2, 0, "notice", "b"),
                line(2, 0, "notice", "b"),
                line(4, 0, "notice", "c"),
            ])),
            3
        );
        assert_eq!(raws(&log), ["a", "late", "b", "b", "b", "c"]);
        // The same read again adds nothing.
        assert_eq!(
            log.merge(batch(&[
                line(2, 0, "notice", "b"),
                line(4, 0, "notice", "c")
            ])),
            0
        );
        // A read cut by its limit leaves a mark before what it returned.
        let mut cut = batch(&[line(9, 0, "notice", "d")]);
        cut.cut = true;
        log.merge(cut);
        assert!(log.entries[6].gap, "{:?}", log.entries);
        assert_eq!(raws(&log)[7], "d");
    }

    #[test]
    fn the_view_keeps_its_place_as_lines_come_and_the_oldest_go() {
        let mut log = Log::default();
        let lines: Vec<String> = (0..50)
            .map(|n| line(n, 0, "notice", &format!("m{n}")))
            .collect();
        log.merge(batch(&lines));
        log.move_by(-10);
        assert_eq!(log.anchor, Some(39));
        // A late line before the place shown moves it on with its entry.
        log.merge(batch(&[line(5, 1, "notice", "late")]));
        assert_eq!(log.anchor, Some(40));
        assert!(log.entries[40].raw.ends_with("m39"));
        // Down past the newest follows again.
        log.move_by(100);
        assert_eq!(log.anchor, None);
        // At most MOST_KEPT lines are kept.
        let many: Vec<String> = (0..MOST_KEPT + 10)
            .map(|n| {
                format!(
                    "2026-12-03T03:{:02}:{:02}.{:03}Z notice P[1] m{n}",
                    n / 60_000,
                    n / 1000 % 60,
                    n % 1000
                )
            })
            .collect();
        log.merge(batch(&many));
        assert_eq!(log.entries.len(), MOST_KEPT);
    }

    #[test]
    fn a_cut_line_shows_the_process_and_message() {
        assert_eq!(
            brief("NotesDemo[4242] (com.example.Notes/sync) Sync failed (code 3)"),
            "NotesDemo Sync failed (code 3)"
        );
        assert_eq!(brief("kernel[0] memory pressure"), "kernel memory pressure");
        assert_eq!(
            brief("ActivityManager Start proc [1]"),
            "ActivityManager Start proc [1]"
        );
        // A process with a space in its name keeps its id with the message.
        assert_eq!(brief("Notes Demo[12] saved"), "Notes Demo[12] saved");
        assert_eq!(brief(""), " ");
    }

    fn tools() -> Vec<String> {
        ["read_logs", "list_crash_reports", "read_crash_report"]
            .map(str::to_owned)
            .to_vec()
    }

    #[test]
    fn the_log_reads_on_a_beat_from_where_the_last_read_was_sent() {
        let (meta, mirror, tools) = (Meta::default(), Mirror::default(), tools());
        let mut context = context(None, &meta, &mirror, &tools);
        let start = context.now;
        let mut reports = Reports::default();
        let mut effects = Effects::default();
        reports.due(&context, &mut effects);
        reports.due(&context, &mut effects);
        assert_eq!(effects.calls.len(), 1);
        let first = effects.calls.remove(0);
        assert_eq!(first.tool, "read_logs");
        assert_eq!(first.arguments["last_seconds"], json!(300));
        assert_eq!(first.arguments["level"], json!("notice"));
        assert_eq!(first.since, None);
        // Sent a little after it was asked for, and answered.
        reports.sent(first.tag, start + Duration::from_millis(200));
        reports.answer(
            first.tag,
            Answer::Done(text(&line(1, 0, "notice", "hello"), false)),
            &context,
            &mut effects,
        );
        assert_eq!(reports.deadline(), Some(start + POLL));
        reports.due(&context, &mut effects);
        assert!(effects.calls.is_empty());
        context.now = start + POLL;
        reports.due(&context, &mut effects);
        let next = effects.calls.remove(0);
        assert_eq!(
            next.since,
            Some((start + Duration::from_millis(200), OVERLAP))
        );
        assert!(!next.arguments.contains_key("last_seconds"));
        // Paused: nothing is read.
        reports.sent(next.tag, context.now);
        reports.answer(
            next.tag,
            Answer::Done(text("No log lines match in the last 13 seconds.", false)),
            &context,
            &mut effects,
        );
        reports.key(Key::Char(' '), &context, &mut effects);
        context.now += POLL * 3;
        reports.due(&context, &mut effects);
        assert!(effects.calls.is_empty());
        assert_eq!(reports.deadline(), None);
        // Another level starts again from the last five minutes, and a read for the old one is
        // thrown away.
        reports.key(Key::Char(' '), &context, &mut effects);
        reports.key(Key::Char('v'), &context, &mut effects);
        let error = effects.calls.remove(0);
        assert_eq!(error.arguments["level"], json!("error"));
        assert_eq!(error.arguments["last_seconds"], json!(300));
        reports.answer(
            next.tag,
            Answer::Done(text(&line(5, 0, "notice", "old"), false)),
            &context,
            &mut effects,
        );
        assert!(reports.log.entries.is_empty());
    }

    #[test]
    fn the_log_is_drawn_followed_searched_and_filtered_by_process() {
        let (meta, mirror, tools) = (Meta::default(), Mirror::default(), tools());
        let context = context(None, &meta, &mirror, &tools);
        let mut reports = Reports::default();
        let mut effects = Effects::default();
        reports.due(&context, &mut effects);
        let read = effects.calls.remove(0);
        let lines: Vec<String> = (0..20)
            .map(|n| {
                line(
                    n,
                    0,
                    if n == 4 { "error" } else { "notice" },
                    &format!("message {n}"),
                )
            })
            .collect();
        reports.answer(
            read.tag,
            Answer::Done(text(&lines.join("\n"), false)),
            &context,
            &mut effects,
        );
        let drawn: Vec<String> = reports
            .draw(90, 8, true, &context)
            .iter()
            .map(|l| strip(l))
            .collect();
        assert_eq!(drawn.len(), 8);
        assert!(
            drawn[0].starts_with(" Crashes  Spins  Logs  Diagnostics"),
            "{drawn:?}"
        );
        assert!(
            drawn[1].starts_with(" Notice and up · every process · following"),
            "{drawn:?}"
        );
        assert!(drawn[1].trim_end().ends_with("20"), "{drawn:?}");
        assert!(drawn[7].contains(" N NotesDemo message 19"), "{drawn:?}");
        for line in reports.draw(60, 8, true, &context) {
            assert_eq!(strip(&line).chars().count(), 60, "{line:?}");
        }
        // Find goes to the newest match; N to older ones.
        reports.key(Key::Char('/'), &context, &mut effects);
        assert!(reports.editing());
        for character in "message 4".chars() {
            reports.key(Key::Char(character), &context, &mut effects);
        }
        reports.key(Key::Enter, &context, &mut effects);
        assert_eq!(reports.found, Some(4));
        assert_eq!(reports.log.anchor, Some(4));
        let drawn: Vec<String> = reports
            .draw(60, 8, true, &context)
            .iter()
            .map(|l| strip(l))
            .collect();
        assert!(drawn[2].starts_with(" Find: message 4"), "{drawn:?}");
        assert!(
            drawn
                .iter()
                .any(|line| line.contains(" E NotesDemo message 4")),
            "{drawn:?}"
        );
        reports.key(Key::Char('N'), &context, &mut effects);
        assert_eq!(
            effects.say.as_deref(),
            Some("No more lines with “message 4”.")
        );
        // F follows again.
        reports.key(Key::Char('F'), &context, &mut effects);
        assert_eq!(reports.log.anchor, None);
        // A process: the prompt, then the log starts again for it.
        reports.key(Key::Char('p'), &context, &mut effects);
        assert!(matches!(effects.ui, Some(Ui::Prompt { id: PROCESS, .. })));
        reports.chosen(PROCESS, Some(" NotesDemo ".into()), &context, &mut effects);
        let read = effects.calls.remove(0);
        assert_eq!(read.arguments["process"], json!("NotesDemo"));
        assert!(reports.log.entries.is_empty());
        // Wrapping shows a long line whole.
        reports.answer(
            read.tag,
            Answer::Done(text(&line(30, 0, "notice", &"x".repeat(120)), false)),
            &context,
            &mut effects,
        );
        let cut = reports.draw(40, 10, true, &context);
        reports.key(Key::Char('w'), &context, &mut effects);
        let wrapped = reports.draw(40, 10, true, &context);
        assert!(
            wrapped
                .iter()
                .filter(|line| strip(line).contains('x'))
                .count()
                > 1
        );
        assert_eq!(
            cut.iter().filter(|line| strip(line).contains('x')).count(),
            1
        );
    }

    fn crash_list() -> Value {
        text(
            &json!({"reports": [
                {"id": "NotesDemo-2026-12-03-021450.ips", "kind": "crash", "name": "NotesDemo-2026-12-03-021450",
                 "process": "NotesDemo", "bundleId": "com.example.Notes", "date": "2026-12-03T02:14:50Z"},
                {"id": "Other.ips", "kind": "crash", "name": "Other", "process": null, "date": "2026-12-02T10:00:00Z"}
            ]})
            .to_string(),
            false,
        )
    }

    #[test]
    fn a_crash_report_opens_on_its_exception_and_crashed_thread() {
        let summary = "Process: NotesDemo (com.example.Notes) 1.0\nOS: iOS 26.1\nDate: 2026-12-03 02:14:50\n\
                       Exception: EXC_BAD_ACCESS (SIGSEGV)\nTermination: Namespace SIGNAL, Code 11\n\
                       Crashed thread 0 (main):\n  0  NotesDemo  Store.save() + 40 (Store.swift:12)\n  1  NotesDemo  main + 12";
        let lines = summary_lines(&text(
            &json!({"summary": summary, "original": null, "originalTruncated": false}).to_string(),
            false,
        ));
        let styled: Vec<(&str, &str)> = lines.iter().map(|(l, s)| (l.as_str(), *s)).collect();
        assert!(styled.contains(&("Exception: EXC_BAD_ACCESS (SIGSEGV)", "1;31")));
        assert!(styled.contains(&("Crashed thread 0 (main):", "1")));
        assert!(styled.contains(&("  0  NotesDemo  Store.save() + 40 (Store.swift:12)", "")));
        // Without a summary: the report as written.
        let raw = summary_lines(&text(
            &json!({"summary": null, "original": "{\"bug_type\":\"309\"}\nline two", "originalTruncated": false}).to_string(),
            false,
        ));
        assert_eq!(
            raw[0].0,
            "Tether cannot summarise this report; its first lines as written:"
        );
        assert_eq!(raw[2].0, "line two");

        let (meta, mirror, tools) = (Meta::default(), Mirror::default(), tools());
        let context = context(None, &meta, &mirror, &tools);
        let mut reports = Reports::default();
        let mut effects = Effects::default();
        // To Crashes: the list is read.
        reports.key(Key::Char('<'), &context, &mut effects);
        reports.key(Key::Char('<'), &context, &mut effects);
        assert_eq!(reports.section, CRASHES);
        let list = effects.calls.pop().unwrap();
        assert_eq!(list.tool, "list_crash_reports");
        assert_eq!(list.arguments["kind"], json!("crash"));
        reports.answer(list.tag, Answer::Done(crash_list()), &context, &mut effects);
        let drawn: Vec<String> = reports
            .draw(50, 10, true, &context)
            .iter()
            .map(|l| strip(l).trim_end().to_owned())
            .collect();
        assert!(drawn[1].starts_with(" NotesDemo"), "{drawn:?}");
        assert_eq!(drawn[2], "   NotesDemo-2026-12-03-021450");
        assert!(drawn[3].starts_with(" Other"), "{drawn:?}");
        // Return reads the selected one; Esc goes back to the list.
        reports.key(Key::Enter, &context, &mut effects);
        let read = effects.calls.pop().unwrap();
        assert_eq!(read.tool, "read_crash_report");
        assert_eq!(
            read.arguments["id"],
            json!("NotesDemo-2026-12-03-021450.ips")
        );
        let drawn: Vec<String> = reports
            .draw(50, 10, true, &context)
            .iter()
            .map(|l| strip(l).trim_end().to_owned())
            .collect();
        assert_eq!(drawn[2], " Reading the report…");
        reports.answer(
            READ,
            Answer::Done(text(&json!({"summary": summary}).to_string(), false)),
            &context,
            &mut effects,
        );
        let drawn: Vec<String> = reports
            .draw(50, 12, true, &context)
            .iter()
            .map(|l| strip(l).trim_end().to_owned())
            .collect();
        assert!(
            drawn[1].starts_with(" ‹ NotesDemo-2026-12-03-021450"),
            "{drawn:?}"
        );
        assert!(
            drawn.contains(&" Exception: EXC_BAD_ACCESS (SIGSEGV)".to_owned()),
            "{drawn:?}"
        );
        assert!(
            drawn.contains(&" Crashed thread 0 (main):".to_owned()),
            "{drawn:?}"
        );
        assert!(reports.key(Key::Escape, &context, &mut effects));
        assert!(reports.detail.is_none());
    }

    #[test]
    fn missing_tools_and_failures_are_said_in_one_line() {
        let (meta, mirror) = (Meta::default(), Mirror::default());
        let none = Vec::new();
        assert!(
            Reports::default()
                .unavailable(&context(None, &meta, &mirror, &none))
                .is_some()
        );
        let only_reports = vec!["list_crash_reports".to_owned()];
        let context_reports = context(None, &meta, &mirror, &only_reports);
        let mut reports = Reports::default();
        assert!(reports.unavailable(&context_reports).is_none());
        let drawn: Vec<String> = reports
            .draw(70, 5, true, &context_reports)
            .iter()
            .map(|l| strip(l).trim_end().to_owned())
            .collect();
        assert_eq!(drawn[1], " This Tether does not read logs (read_logs).");
        let mut effects = Effects::default();
        reports.due(&context_reports, &mut effects);
        assert!(effects.calls.is_empty());
        // A read that fails says why in place of the log; Android names its own sections.
        let tools = tools();
        let row = crate::watch::sidebar::Row {
            id: "emulator-5554".into(),
            name: "Test Pixel".into(),
            kind: "emulator".into(),
            platform: "android".into(),
            os: "16".into(),
            state: "booted".into(),
            reason: None,
        };
        let android = context(Some(&row), &meta, &mirror, &tools);
        let mut reports = Reports::default();
        reports.due(&android, &mut effects);
        let read = effects.calls.remove(0);
        reports.answer(
            read.tag,
            Answer::Failed("adb is not running.".into()),
            &android,
            &mut effects,
        );
        let drawn: Vec<String> = reports
            .draw(70, 5, true, &android)
            .iter()
            .map(|l| strip(l).trim_end().to_owned())
            .collect();
        assert!(
            drawn[0].starts_with(" Crashes  ANRs  Logcat  Diagnostics"),
            "{drawn:?}"
        );
        assert!(drawn[1].starts_with(" Warn and up"), "{drawn:?}");
        assert_eq!(drawn[2], " adb is not running.");
    }
}
