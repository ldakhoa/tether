//! The Build tab, as the Mac's: **Build & Run** (the project, its scheme, or module for a Gradle
//! project, and configuration, built, installed and launched on the device shown) and **Build
//! History**, the Xcode builds Tether has seen on the Mac.
//!
//! `build_and_run` answers only when it is done, so a running build shows the time it has taken;
//! it runs on a connection of its own (see [`super::long`]) and goes on while other tabs or
//! other devices are shown. The project is remembered while the view runs.

use std::time::{Duration, Instant};

use serde_json::{Map, json};

use super::super::input::Key;
use super::super::panel::fit_text;
use super::apps::typed_path;
use super::calls::all_text;
use super::long::{LONG, STOPPED};
use super::table::{Line, Page, clean, result_of, wrap};
use super::{Answer, Ask, Context, Effects, Tab, Ui};

/// Kinds of call.
const SCHEMES: u32 = 1;
const BUILD: u32 = 2;
const HISTORY: u32 = 3;

/// The question.
const PROJECT_ASK: u32 = 1;

/// Lines that can be chosen.
const PROJECT: u32 = 1;
const SCHEME: u32 = 2;
const CONFIGURATION: u32 = 3;
const RUN: u32 = 4;
const STOP: u32 = 5;
const PERIOD: u32 = 6;
const HISTORY_SCHEME: u32 = 7;
const BACK: u32 = 8;
/// The lines of a list of schemes: the first is "Automatic" or "All Schemes".
const ITEM: u32 = 100;
/// The recent builds.
const RECENT: u32 = 10_000;

/// The most of a failure's lines kept, and the most shown, as on the Mac.
const MOST_DETAILS: usize = 200;
const SHOWN_DETAILS: usize = 8;
/// The recent builds asked for.
const RECENT_LIMIT: u64 = 20;

/// The history's periods: what the Mac calls them and what `build_history` is asked.
const PERIODS: [(&str, Option<&str>); 4] = [
    ("Today", Some("today")),
    ("7 Days", Some("7d")),
    ("30 Days", Some("30d")),
    ("All", None),
];

#[derive(Debug, Default, PartialEq)]
enum Schemes {
    #[default]
    Unread,
    Reading,
    Listed(Vec<String>),
    Failed(String),
}

#[derive(Debug)]
struct Running {
    since: Instant,
    project: String,
    device: String,
    stopping: bool,
}

/// Why a build failed, taken out of the tool's report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Failure {
    /// "building", "installing"; none when the call failed before a build.
    pub step: Option<String>,
    pub message: String,
    pub details: Vec<String>,
    /// Lines beyond those kept.
    pub more: usize,
    pub log: Option<String>,
}

pub fn parse_failure(text: &str) -> Failure {
    let mut lines = text.lines().map(clean);
    let first = lines.next().unwrap_or_default();
    let (step, message) = match first
        .strip_prefix("Build and run failed while ")
        .and_then(|rest| rest.split_once(". "))
    {
        Some((step, message)) => (Some(step.to_owned()), message.to_owned()),
        None => (None, first),
    };
    let mut failure = Failure {
        step,
        message,
        ..Failure::default()
    };
    for line in lines {
        if let Some(log) = line.strip_prefix("Full build log: ") {
            failure.log = Some(log.to_owned());
        } else if failure.details.len() < MOST_DETAILS {
            failure.details.push(line);
        } else {
            failure.more += 1;
        }
    }
    failure
}

#[derive(Debug)]
enum Ending {
    Succeeded(String),
    Failed(Failure),
    Declined,
    Stopped,
}

#[derive(Debug)]
struct Outcome {
    project: String,
    device: String,
    ending: Ending,
}

/// One of the history's recent builds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Built {
    pub started: String,
    pub scheme: String,
    pub kind: String,
    /// "succeeded", "failed (2 errors)".
    pub result: String,
    pub duration: String,
    pub configuration: Option<String>,
    pub log: Option<String>,
}

/// What `build_history` said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub builds: usize,
    pub total: String,
    pub median: String,
    /// Clean, Incremental and Unknown: how many, and their median.
    pub kinds: Vec<(&'static str, usize, String)>,
    pub failed: usize,
    /// Name, builds and median of each scheme, when there are several.
    pub schemes: Vec<(String, usize, String)>,
    pub recent: Vec<Built>,
}

/// The text of `build_history`; `None` when it is not one.
pub fn parse_report(text: &str) -> Option<Report> {
    let mut lines = text.lines();
    let first = lines.next()?;
    let mut report = Report::default();
    if first.starts_with("No builds ") {
        return Some(report);
    }
    // The value after `label` in a line of "label value" parts.
    fn part(line: &str, label: &str) -> String {
        line.split_once(label)
            .map(|(_, rest)| rest.split([',', ';']).next().unwrap_or_default())
            .unwrap_or_default()
            .trim_end_matches('.')
            .trim()
            .to_owned()
    }
    let count = |text: &str| {
        text.split_whitespace()
            .next()
            .and_then(|n| n.parse::<usize>().ok())
    };
    report.builds = count(first)?;
    report.total = part(first, "total ");
    report.median = part(first, "median ");
    let mut rows = false;
    for line in lines {
        if rows {
            let fields: Vec<&str> = line.split(" | ").collect();
            if fields.len() < 12 {
                continue;
            }
            let given = |field: &str| (field != "-" && field != "(deleted)").then(|| clean(field));
            report.recent.push(Built {
                started: clean(fields[0]),
                scheme: clean(fields[1]),
                kind: clean(fields[4]),
                result: clean(fields[5]),
                duration: clean(fields[6]),
                configuration: given(fields[9]),
                log: given(fields[11]),
            });
        } else if line.starts_with("started | ") {
            rows = true;
        } else if let Some(rest) = line.strip_prefix("- ") {
            if let Some((name, rest)) = rest.split_once(": ") {
                report
                    .schemes
                    .push((clean(name), count(rest).unwrap_or(0), part(rest, "median ")));
            }
        } else if line.starts_with("Succeeded: ") {
            report.failed = count(&part(line, "failed: ")).unwrap_or(0);
        } else {
            for (prefix, title) in [
                ("Clean: ", "Clean"),
                ("Incremental: ", "Incremental"),
                ("Kind unknown: ", "Unknown"),
            ] {
                if let Some(rest) = line.strip_prefix(prefix)
                    && let Some(builds) = count(rest)
                {
                    report.kinds.push((title, builds, part(rest, "median ")));
                }
            }
        }
    }
    Some(report)
}

/// The history's choices and what was read with them.
#[derive(Debug)]
struct History {
    period: usize,
    scheme: Option<String>,
    report: Option<Report>,
    /// The schemes with builds, from the last read of all of them.
    schemes: Vec<String>,
    failed: Option<String>,
    stale: bool,
    reading: bool,
    /// Changes with the choices, so that a read made for earlier ones is not shown.
    generation: u32,
}

impl Default for History {
    fn default() -> Self {
        Self {
            period: 1,
            scheme: None,
            report: None,
            schemes: Vec::new(),
            failed: None,
            stale: true,
            reading: false,
            generation: 0,
        }
    }
}

impl History {
    /// Reads again with new choices.
    fn again(&mut self) {
        self.stale = true;
        self.reading = false;
        self.generation += 1;
        self.report = None;
        self.failed = None;
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
enum View {
    #[default]
    Main,
    Schemes,
    HistorySchemes,
}

#[derive(Default)]
pub struct Build {
    project: Option<String>,
    schemes: Schemes,
    /// The scheme or module chosen; none is "Automatic".
    scheme: Option<String>,
    release: bool,
    running: Option<Running>,
    outcome: Option<Outcome>,
    history: History,
    view: View,
    page: Page,
}

/// The project's name: its file's, without the extension.
fn name(path: &str) -> &str {
    let file = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path);
    file.strip_suffix(".xcodeproj")
        .or_else(|| file.strip_suffix(".xcworkspace"))
        .unwrap_or(file)
}

fn has_history(context: &Context) -> bool {
    context.has("build_history") && !context.is_android()
}

fn scheme_word(context: &Context) -> &'static str {
    if context.is_android() {
        "Module"
    } else {
        "Scheme"
    }
}

impl Build {
    fn set_project(&mut self, typed: &str, effects: &mut Effects) {
        let path = typed_path(typed);
        if path.is_empty() {
            return;
        }
        let path = crate::commands::absolute(&path);
        self.scheme = None;
        self.schemes = Schemes::Unread;
        effects.say(format!("Project: {}", name(&path)));
        self.project = Some(path);
    }

    fn ask_project(&mut self, text: String, effects: &mut Effects) {
        effects.ui = Some(Ui::Prompt {
            label: "Project (.xcodeproj, .xcworkspace or Gradle folder)".into(),
            text,
            id: PROJECT_ASK,
        });
    }

    fn read_schemes(&mut self, effects: &mut Effects) {
        let Some(project) = &self.project else { return };
        let mut arguments = Map::new();
        arguments.insert("project".into(), json!(project));
        effects.call(Ask::read(SCHEMES, "list_schemes", arguments));
        self.schemes = Schemes::Reading;
    }

    fn read_history(&mut self, effects: &mut Effects) {
        let history = &mut self.history;
        let mut arguments = Map::new();
        if let Some(since) = PERIODS[history.period].1 {
            arguments.insert("since".into(), json!(since));
        }
        if let Some(scheme) = &history.scheme {
            arguments.insert("scheme".into(), json!(scheme));
        }
        arguments.insert("limit".into(), json!(RECENT_LIMIT));
        effects.call(Ask::read(
            HISTORY + history.generation * 16,
            "build_history",
            arguments,
        ));
        history.stale = false;
        history.reading = true;
    }

    fn run(&mut self, context: &Context, effects: &mut Effects) {
        if self.running.is_some() {
            effects.say("A build is still running: s stops it.");
            return;
        }
        let Some(project) = self.project.clone() else {
            self.ask_project(String::new(), effects);
            return;
        };
        if context.is_off() {
            effects.say(format!(
                "{} is not running: start it to build and run.",
                context.name()
            ));
            return;
        }
        let mut arguments = Map::new();
        arguments.insert("project".into(), json!(project));
        if let Some(scheme) = &self.scheme {
            arguments.insert("scheme".into(), json!(scheme));
        }
        arguments.insert("configuration".into(), json!(self.configuration()));
        effects.call(Ask::act(BUILD, LONG, arguments));
        self.outcome = None;
        self.running = Some(Running {
            since: context.now,
            project: name(&project).to_owned(),
            device: context.name().to_owned(),
            stopping: false,
        });
        self.page.choose(STOP);
    }

    fn stop(&mut self, effects: &mut Effects) {
        if let Some(running) = self.running.as_mut() {
            running.stopping = true;
            effects.stop = true;
        }
    }

    fn configuration(&self) -> &'static str {
        if self.release { "Release" } else { "Debug" }
    }

    fn ended(&mut self, answer: Answer, effects: &mut Effects) {
        let Some(running) = self.running.take() else {
            return;
        };
        let ending = match answer {
            Answer::Declined => Ending::Declined,
            Answer::Missing(tool) => Ending::Failed(Failure {
                message: format!("This Tether does not offer {tool}."),
                ..Failure::default()
            }),
            Answer::Failed(text) if text == STOPPED => Ending::Stopped,
            Answer::Failed(text) => Ending::Failed(parse_failure(&text)),
            Answer::Done(result) => Ending::Succeeded(all_text(&result)),
        };
        effects.say(match &ending {
            Ending::Succeeded(text) => clean(text.lines().next().unwrap_or("Built.")),
            Ending::Failed(failure) => format!("Build and run failed: {}", failure.message),
            Ending::Declined => "Build and run declined.".into(),
            Ending::Stopped => "Build stopped.".into(),
        });
        self.outcome = Some(Outcome {
            project: running.project,
            device: running.device,
            ending,
        });
        // The build just made joins the history.
        self.history.stale = true;
    }

    /// A chosen line was pressed.
    fn press(&mut self, action: u32, context: &Context, effects: &mut Effects) {
        match action {
            PROJECT => {
                self.ask_project(self.project.clone().unwrap_or_default(), effects);
            }
            SCHEME => self.show(View::Schemes, context, effects),
            CONFIGURATION => self.release = !self.release,
            RUN => self.run(context, effects),
            STOP => self.stop(effects),
            PERIOD => {
                self.history.period = (self.history.period + 1) % PERIODS.len();
                self.history.again();
            }
            HISTORY_SCHEME => self.show(View::HistorySchemes, context, effects),
            BACK => {
                self.view = View::Main;
                self.page.reset();
            }
            recent if recent >= RECENT => self.copy_log(recent, effects),
            item if item >= ITEM => {
                let index = (item - ITEM) as usize;
                if self.view == View::Schemes {
                    let Schemes::Listed(schemes) = &self.schemes else {
                        return;
                    };
                    self.scheme = index.checked_sub(1).and_then(|i| schemes.get(i)).cloned();
                    self.view = View::Main;
                    self.page.reset();
                    self.page.choose(SCHEME);
                } else {
                    self.history.scheme = index
                        .checked_sub(1)
                        .and_then(|i| self.history.schemes.get(i))
                        .cloned();
                    self.history.again();
                    self.view = View::Main;
                    self.page.reset();
                    self.page.choose(HISTORY_SCHEME);
                }
            }
            _ => {}
        }
    }

    /// Shows a list of schemes.
    fn show(&mut self, view: View, context: &Context, effects: &mut Effects) {
        if view == View::Schemes {
            if self.project.is_none() {
                self.ask_project(String::new(), effects);
                return;
            }
            if !context.has("list_schemes") {
                effects.say("This Tether does not offer list_schemes.");
                return;
            }
            if matches!(self.schemes, Schemes::Unread | Schemes::Failed(_)) {
                self.read_schemes(effects);
            }
        }
        self.view = view;
        self.page.reset();
    }

    /// Copies the path of a build's log: `action`'s recent build, else the failed build's.
    fn copy_log(&mut self, action: u32, effects: &mut Effects) {
        let recent = action
            .checked_sub(RECENT)
            .and_then(|at| self.history.report.as_ref()?.recent.get(at as usize))
            .map(|build| build.log.clone());
        let log = match recent {
            Some(log) => log,
            None => match &self.outcome {
                Some(Outcome {
                    ending: Ending::Failed(failure),
                    ..
                }) => failure.log.clone(),
                _ => None,
            },
        };
        match log {
            Some(log) => effects.copy = Some((log, "The build log's path".into())),
            None => effects.say("There is no build log to copy the path of."),
        }
    }

    fn outcome_lines(&self, width: usize, context: &Context) -> Vec<Line> {
        let Some(outcome) = &self.outcome else {
            return Vec::new();
        };
        let mut lines = vec![Line::blank()];
        // Say which build it was once another device is shown.
        if outcome.device != context.name() {
            lines.extend(Line::paragraph(
                &format!("{} on {}:", outcome.project, outcome.device),
                1,
                width,
                "2",
            ));
        }
        match &outcome.ending {
            Ending::Succeeded(text) => {
                lines.push(Line::styled(" ✓ Succeeded", "1;32"));
                lines.extend(Line::paragraph(text, 1, width, ""));
            }
            Ending::Declined => lines.push(Line::styled(" Declined", "1;33")),
            Ending::Stopped => lines.push(Line::styled(" ■ Stopped", "1")),
            Ending::Failed(failure) => {
                let title = match &failure.step {
                    Some(step) => format!(" ✗ Failed while {step}"),
                    None => " ✗ Failed".into(),
                };
                lines.push(Line::styled(title, "1;31"));
                lines.extend(Line::paragraph(&failure.message, 1, width, ""));
                for detail in failure.details.iter().take(SHOWN_DETAILS) {
                    lines.extend(Line::paragraph(detail, 2, width, "31"));
                }
                let more = failure.details.len().saturating_sub(SHOWN_DETAILS) + failure.more;
                if more > 0 {
                    lines.push(Line::dim(format!(" {more} more in the log")));
                }
                if let Some(log) = &failure.log {
                    lines.extend(Line::paragraph(
                        &format!("Build Log: {log} (l copies the path)"),
                        1,
                        width,
                        "2",
                    ));
                }
            }
        }
        lines
    }

    fn history_lines(&self, width: usize) -> Vec<Line> {
        let history = &self.history;
        let mut lines = vec![
            Line::blank(),
            Line::heading("Build History"),
            Line::labelled("Period", PERIODS[history.period].0).on(PERIOD),
            Line::labelled("Scheme", history.scheme.as_deref().unwrap_or("All Schemes"))
                .on(HISTORY_SCHEME),
        ];
        if let Some(failed) = &history.failed {
            lines.extend(Line::paragraph(failed, 1, width, "31"));
            return lines;
        }
        let Some(report) = &history.report else {
            lines.push(Line::dim(" Reading the builds…"));
            return lines;
        };
        if report.builds == 0 {
            let title = if PERIODS[history.period].1.is_none() {
                " No Builds Yet"
            } else {
                " No Builds in This Period"
            };
            lines.push(Line::styled(title, "1"));
            lines.extend(Line::paragraph(
                "Builds from Xcode, xcodebuild and Build & Run appear here a few seconds after \
                 they finish.",
                1,
                width,
                "2",
            ));
            return lines;
        }
        lines.push(Line::labelled("Builds", report.builds.to_string()));
        lines.push(Line::labelled("Total Time", report.total.clone()));
        lines.push(Line::labelled("Median", report.median.clone()));
        for (title, builds, median) in &report.kinds {
            lines.push(Line::labelled(
                &format!("{builds} {title}"),
                format!("median {median}"),
            ));
        }
        lines.push(Line::labelled(
            "Results",
            match report.failed {
                0 => "All succeeded".to_owned(),
                failed => format!("{failed} failed"),
            },
        ));
        if !report.schemes.is_empty() {
            lines.push(Line::heading("By Scheme: Builds · Median"));
            for (scheme, builds, median) in &report.schemes {
                lines.extend(Line::paragraph(
                    &format!("{scheme}: {builds} · {median}"),
                    1,
                    width,
                    "",
                ));
            }
        }
        if !report.recent.is_empty() {
            lines.push(Line::heading("Recent Builds"));
        }
        for (index, build) in report.recent.iter().enumerate() {
            let action = RECENT + index as u32;
            let (mark, style) = match build.result.split(' ').next() {
                Some("succeeded") => ("✓", ""),
                Some("failed") => ("✗", "31"),
                _ => ("?", ""),
            };
            lines.push(
                Line::styled(
                    format!(" {mark} {} · {}", build.scheme, build.duration),
                    style,
                )
                .on(action),
            );
            let mut about = vec![build.started.clone(), build.kind.clone()];
            about.extend(build.configuration.clone());
            if build.result != "succeeded" {
                about.push(build.result.clone());
            }
            lines.push(Line::dim(format!("   {}", about.join(" · "))).on(action));
        }
        lines
    }

    fn main_lines(&self, width: usize, context: &Context) -> Vec<Line> {
        let mut lines = vec![
            Line::heading("Build & Run"),
            Line::labelled(
                "Project",
                self.project.as_deref().map_or("No Project", name),
            )
            .on(PROJECT),
        ];
        if let Some(path) = &self.project {
            lines.extend(
                wrap(path, width.saturating_sub(4))
                    .into_iter()
                    .map(|line| Line::dim(format!("   {line}")).on(PROJECT)),
            );
        } else {
            lines.extend(Line::paragraph(
                "Press p, or paste the path of a project on the Mac that runs Tether.",
                1,
                width,
                "2",
            ));
        }
        lines.push(
            Line::labelled(
                scheme_word(context),
                self.scheme.as_deref().unwrap_or("Automatic"),
            )
            .on(SCHEME),
        );
        if let Schemes::Failed(text) = &self.schemes {
            lines.extend(Line::paragraph(text, 1, width, "31"));
        }
        let configuration = if context.is_android() {
            "Build Type"
        } else {
            "Configuration"
        };
        lines.push(Line::labelled(configuration, self.configuration()).on(CONFIGURATION));
        match &self.running {
            Some(running) => {
                let seconds = context
                    .now
                    .saturating_duration_since(running.since)
                    .as_secs();
                let doing = if running.stopping {
                    "Stopping"
                } else {
                    "Building and running"
                };
                lines.push(Line::styled(format!(" ● {doing}… {}", clock(seconds)), "1"));
                lines.extend(Line::paragraph(
                    &format!("{} on {}", running.project, running.device),
                    1,
                    width,
                    "2",
                ));
                lines.push(Line::styled(" ■ Stop", "").on(STOP));
            }
            None => lines.push(Line::styled(" ▶ Build & Run", "1").on(RUN)),
        }
        lines.extend(self.outcome_lines(width, context));
        if has_history(context) {
            lines.extend(self.history_lines(width));
        }
        lines
    }

    fn scheme_lines(&self, width: usize, context: &Context) -> Vec<Line> {
        let history = self.view == View::HistorySchemes;
        let (title, first, chosen) = if history {
            ("Scheme", "All Schemes", &self.history.scheme)
        } else {
            (scheme_word(context), "Automatic", &self.scheme)
        };
        let mut lines = vec![Line::styled(" ‹ Build", "1").on(BACK), Line::heading(title)];
        let listed: &[String] = match &self.schemes {
            _ if history => &self.history.schemes,
            Schemes::Listed(schemes) => schemes,
            Schemes::Failed(text) => {
                lines.extend(Line::paragraph(text, 1, width, "31"));
                return lines;
            }
            Schemes::Unread | Schemes::Reading => {
                lines.push(Line::dim(" Reading the project…"));
                return lines;
            }
        };
        let rows = std::iter::once(None).chain(listed.iter().map(Some));
        for (index, scheme) in rows.enumerate() {
            let mark = if scheme == chosen.as_ref() {
                "●"
            } else {
                " "
            };
            let text = scheme.map_or(first, String::as_str);
            lines.push(Line::styled(format!(" {mark} {text}"), "").on(ITEM + index as u32));
        }
        lines
    }
}

/// "42 s", "2 min 05 s".
fn clock(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        _ => format!("{} min {:02} s", seconds / 60, seconds % 60),
    }
}

impl Tab for Build {
    fn title(&self) -> &'static str {
        "Build & Run"
    }

    fn short(&self) -> &'static str {
        "Build"
    }

    fn unavailable(&self, context: &Context) -> Option<String> {
        (!context.has(LONG)).then(|| "This Tether does not build and run (build_and_run).".into())
    }

    fn reset(&mut self) {
        // The project and a build under way are the person's, not the device's.
        if self.schemes == Schemes::Reading {
            self.schemes = Schemes::Unread;
        }
        self.history.again();
        self.view = View::Main;
        self.page.reset();
    }

    fn due(&mut self, context: &Context, effects: &mut Effects) {
        if self.project.is_some() && self.schemes == Schemes::Unread && context.has("list_schemes")
        {
            self.read_schemes(effects);
        }
        if has_history(context) && self.history.stale && !self.history.reading {
            self.read_history(effects);
        }
    }

    fn deadline(&self) -> Option<Instant> {
        // The clock of the build.
        self.running.as_ref().map(|running| {
            running.since + Duration::from_secs(running.since.elapsed().as_secs() + 1)
        })
    }

    fn answer(&mut self, tag: u32, answer: Answer, _: &Context, effects: &mut Effects) {
        match tag % 16 {
            SCHEMES => {
                self.schemes = match result_of(answer) {
                    Ok(result) => {
                        let text = all_text(&result);
                        if text.ends_with(" has no schemes.") {
                            Schemes::Failed(text)
                        } else {
                            Schemes::Listed(
                                text.lines()
                                    .map(clean)
                                    .filter(|line| !line.is_empty())
                                    .collect(),
                            )
                        }
                    }
                    Err(text) => Schemes::Failed(text),
                };
            }
            BUILD => self.ended(answer, effects),
            HISTORY => {
                if tag != HISTORY + self.history.generation * 16 {
                    return;
                }
                let history = &mut self.history;
                history.reading = false;
                match result_of(answer) {
                    Ok(result) => {
                        let text = all_text(&result);
                        history.report = parse_report(&text);
                        history.failed = history.report.is_none().then(|| clean(&text));
                        if let Some(report) = &history.report
                            && history.scheme.is_none()
                            && report.builds > 0
                        {
                            history.schemes = report
                                .schemes
                                .iter()
                                .map(|(name, _, _)| name.as_str())
                                .chain(report.recent.iter().map(|build| build.scheme.as_str()))
                                // "Notes (Notes.xcodeproj)" is the scheme Notes.
                                .map(|name| {
                                    name.split_once(" (")
                                        .map_or(name, |(name, _)| name)
                                        .to_owned()
                                })
                                .collect();
                            history.schemes.sort();
                            history.schemes.dedup();
                        }
                    }
                    Err(text) => history.failed = Some(text),
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, key: Key, context: &Context, effects: &mut Effects) -> bool {
        if self.view != View::Main {
            match key {
                Key::Escape | Key::Backspace => self.press(BACK, context, effects),
                Key::Enter => {
                    if let Some(action) = self.page.chosen() {
                        self.press(action, context, effects);
                    }
                }
                key => return self.page.key(key),
            }
            return true;
        }
        match key {
            Key::Char('p') => self.press(PROJECT, context, effects),
            Key::Char('m') => self.press(SCHEME, context, effects),
            Key::Char('c') => self.press(CONFIGURATION, context, effects),
            Key::Char('b') => self.run(context, effects),
            Key::Char('s') => self.stop(effects),
            Key::Char('t') if has_history(context) => self.press(PERIOD, context, effects),
            Key::Char('f') if has_history(context) => {
                self.press(HISTORY_SCHEME, context, effects);
            }
            Key::Char('l') => {
                let chosen = self.page.chosen().unwrap_or(0);
                self.copy_log(chosen, effects);
            }
            Key::Control('r') => {
                self.history.again();
                self.schemes = Schemes::Unread;
            }
            Key::Enter => {
                if let Some(action) = self.page.chosen() {
                    self.press(action, context, effects);
                }
            }
            key => return self.page.key(key),
        }
        true
    }

    fn paste(&mut self, text: &str, _: &Context, effects: &mut Effects) -> bool {
        self.ask_project(typed_path(text), effects);
        true
    }

    fn click(&mut self, line: usize, context: &Context, effects: &mut Effects) {
        if let Some(action) = self.page.click(line) {
            self.press(action, context, effects);
        }
    }

    fn scroll(&mut self, by: isize) {
        self.page.scroll(by);
    }

    fn chosen(&mut self, id: u32, text: Option<String>, _: &Context, effects: &mut Effects) {
        if id == PROJECT_ASK
            && let Some(text) = text
        {
            self.set_project(&text, effects);
        }
    }

    fn draw(&mut self, width: usize, rows: usize, focused: bool, context: &Context) -> Vec<String> {
        let lines = match self.view {
            View::Main => self.main_lines(width, context),
            View::Schemes | View::HistorySchemes => self.scheme_lines(width, context),
        };
        let mut drawn = self.page.render(&lines, width, rows, focused);
        drawn.resize(rows.min(drawn.len()), fit_text("", width));
        drawn
    }

    fn hint(&self, context: &Context) -> String {
        if self.view != View::Main {
            return "Return chooses · Esc back".into();
        }
        let run = if self.running.is_some() {
            "s Stop"
        } else {
            "b Build & Run"
        };
        let history = if has_history(context) {
            " · t period · f history scheme"
        } else {
            ""
        };
        let scheme = scheme_word(context).to_lowercase();
        format!("{run} · p project · m {scheme} · c configuration{history} · l log path")
    }

    fn outlives_device(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::calls::tests::text;
    use super::super::tests::context;
    use super::super::{Mirror, strip};
    use super::*;
    use crate::watch::Meta;
    use crate::watch::sidebar::Row;

    fn tools() -> Vec<String> {
        ["build_and_run", "list_schemes", "build_history"]
            .map(str::to_owned)
            .to_vec()
    }

    fn row(platform: &str, state: &str) -> Row {
        Row {
            id: "00000000-0000-0000-0000-00000000A001".into(),
            name: "Test iPhone".into(),
            kind: "simulator".into(),
            platform: platform.into(),
            os: "26".into(),
            state: state.into(),
            reason: None,
        }
    }

    const HISTORY_TEXT: &str = "\
3 builds since 2026-11-26 00:00: total 1 min 20 s, median 12 s, mean 26 s, longest 1 min 05 s.
Clean: 1 build, median 1 min 05 s, total 1 min 05 s
Incremental: 2 builds, median 7.5 s, total 15 s
Succeeded: 2, failed: 1.

By scheme (most total time first):
- Notes (Notes.xcodeproj): 2 builds, median 38 s, total 1 min 16 s; clean median 1 min 05 s
- Widgets: 1 builds, median 4.2 s, total 4.2 s

All builds, most recent:
started | scheme | project | action | kind | result | duration | compile tasks | platform | configuration | source | log
2026-12-03 14:02 | Notes | Notes.xcodeproj | build | incremental | succeeded | 11 s | 4 | iOS Simulator | Debug | tether | /Users/someone/a.log
2026-12-03 13:50 | Notes | Notes.xcodeproj | build | clean | failed (2 errors) | 1 min 05 s | - | iOS Simulator | Debug | xcode | (deleted)";

    fn drawn(tab: &mut Build, width: usize, rows: usize, context: &Context) -> Vec<String> {
        tab.draw(width, rows, true, context)
            .iter()
            .map(|line| {
                let line = strip(line);
                assert_eq!(line.chars().count(), width, "{line:?}");
                line.trim_end().to_owned()
            })
            .collect()
    }

    fn has(lines: &[String], text: &str) -> bool {
        lines.iter().any(|line| line.contains(text))
    }

    /// A tab with a project set and its schemes read.
    fn ready(context: &Context, effects: &mut Effects) -> Build {
        let mut tab = Build::default();
        tab.chosen(
            PROJECT_ASK,
            Some("/Users/someone/Notes/Notes.xcodeproj".into()),
            context,
            effects,
        );
        tab.due(context, effects);
        for ask in std::mem::take(&mut effects.calls) {
            let result = match ask.tool {
                "list_schemes" => text("Notes\nWidgets", false),
                _ => text(HISTORY_TEXT, false),
            };
            tab.answer(ask.tag, Answer::Done(result), context, effects);
        }
        effects.say = None;
        tab
    }

    #[test]
    fn a_project_is_typed_or_pasted_and_its_schemes_listed_for_choosing() {
        let (meta, mirror, tools) = (Meta::default(), Mirror::default(), tools());
        let row = row("iOS", "booted");
        let context = context(Some(&row), &meta, &mirror, &tools);
        let mut tab = Build::default();
        let mut effects = Effects::default();
        tab.due(&context, &mut effects);
        assert_eq!(effects.calls.len(), 1, "the history, before any project");
        effects.calls.clear();
        let lines = drawn(&mut tab, 60, 20, &context);
        assert!(has(&lines, "Project        No Project"), "{lines:?}");
        assert!(has(&lines, "Scheme         Automatic"), "{lines:?}");
        assert!(has(&lines, "▶ Build & Run"), "{lines:?}");
        // Build & Run without a project asks for one.
        tab.key(Key::Char('b'), &context, &mut effects);
        assert!(matches!(effects.ui.take(), Some(Ui::Prompt { .. })));
        assert!(effects.calls.is_empty());
        tab.paste(
            "'/Users/someone/My App/Notes.xcodeproj' ",
            &context,
            &mut effects,
        );
        let Some(Ui::Prompt { text: typed, .. }) = effects.ui.take() else {
            panic!("a prompt with the path");
        };
        assert_eq!(typed, "/Users/someone/My App/Notes.xcodeproj");
        tab.chosen(PROJECT_ASK, Some(typed), &context, &mut effects);
        tab.due(&context, &mut effects);
        let ask = effects.calls.remove(0);
        assert_eq!(ask.tool, "list_schemes");
        assert_eq!(
            ask.arguments["project"],
            json!("/Users/someone/My App/Notes.xcodeproj")
        );
        tab.key(Key::Char('m'), &context, &mut effects);
        assert!(has(
            &drawn(&mut tab, 40, 20, &context),
            "Reading the project"
        ));
        tab.answer(
            ask.tag,
            Answer::Done(text("Notes\nWidgets", false)),
            &context,
            &mut effects,
        );
        let lines = drawn(&mut tab, 40, 20, &context);
        assert!(
            has(&lines, "● Automatic") && has(&lines, "Widgets"),
            "{lines:?}"
        );
        for key in [Key::Down, Key::Down, Key::Down, Key::Enter] {
            tab.key(key, &context, &mut effects);
        }
        assert_eq!(tab.scheme.as_deref(), Some("Widgets"));
        tab.key(Key::Char('c'), &context, &mut effects);
        let lines = drawn(&mut tab, 40, 20, &context);
        assert!(has(&lines, "Scheme         Widgets"), "{lines:?}");
        assert!(has(&lines, "Configuration  Release"), "{lines:?}");
    }

    #[test]
    fn a_build_shows_its_time_stops_and_outlives_the_device() {
        let (meta, mirror, tools) = (Meta::default(), Mirror::default(), tools());
        let row = row("iOS", "booted");
        let mut context = context(Some(&row), &meta, &mirror, &tools);
        let mut effects = Effects::default();
        let mut tab = ready(&context, &mut effects);
        tab.key(Key::Char('b'), &context, &mut effects);
        let ask = effects.calls.remove(0);
        assert_eq!((ask.tool, ask.read), ("build_and_run", false));
        assert_eq!(ask.arguments["configuration"], json!("Debug"));
        assert!(!ask.arguments.contains_key("scheme"), "Automatic");
        context.now += Duration::from_secs(65);
        let lines = drawn(&mut tab, 50, 30, &context);
        assert!(has(&lines, "Building and running… 1 min 05 s"), "{lines:?}");
        assert!(has(&lines, "■ Stop"), "{lines:?}");
        assert!(tab.deadline().is_some());
        tab.key(Key::Char('b'), &context, &mut effects);
        assert!(effects.calls.is_empty(), "one at a time");
        // Another device: the build goes on, and its answer still arrives.
        tab.reset();
        assert!(tab.outlives_device());
        assert!(has(
            &drawn(&mut tab, 50, 30, &context),
            "Building and running"
        ));
        tab.key(Key::Char('s'), &context, &mut effects);
        assert!(effects.stop);
        assert!(has(&drawn(&mut tab, 50, 30, &context), "Stopping…"));
        tab.answer(
            ask.tag,
            Answer::Failed(STOPPED.into()),
            &context,
            &mut effects,
        );
        assert!(has(&drawn(&mut tab, 50, 30, &context), "■ Stopped"));
        assert_eq!(effects.say.as_deref(), Some("Build stopped."));
        assert_eq!(tab.deadline(), None);
    }

    #[test]
    fn a_failure_lists_the_first_errors_and_copies_the_log_path() {
        let (meta, mirror, tools) = (Meta::default(), Mirror::default(), tools());
        let row = row("iOS", "booted");
        let context = context(Some(&row), &meta, &mirror, &tools);
        let mut effects = Effects::default();
        let mut tab = ready(&context, &mut effects);
        tab.run(&context, &mut effects);
        let mut report = "Build and run failed while building. The build failed.\n".to_owned();
        for n in 1..=12 {
            report.push_str(&format!("Note.swift:{n}: error: no such thing\n"));
        }
        report.push_str("Full build log: /Users/someone/build.log");
        tab.answer(1 + 1, Answer::Failed(report), &context, &mut effects);
        let lines = drawn(&mut tab, 60, 40, &context);
        assert!(has(&lines, "✗ Failed while building"), "{lines:?}");
        assert!(has(&lines, "Note.swift:8:"), "{lines:?}");
        assert!(!has(&lines, "Note.swift:9:"), "{lines:?}");
        assert!(has(&lines, "4 more in the log"), "{lines:?}");
        tab.key(Key::Char('l'), &context, &mut effects);
        assert_eq!(effects.copy.take().unwrap().0, "/Users/someone/build.log");
        // Declined, and a build that works.
        tab.run(&context, &mut effects);
        tab.answer(BUILD, Answer::Declined, &context, &mut effects);
        assert!(has(&drawn(&mut tab, 60, 40, &context), "Declined"));
        tab.run(&context, &mut effects);
        let done = "Built Notes and launched com.example.Notes on Test iPhone in 42.0 s.";
        tab.answer(
            BUILD,
            Answer::Done(text(done, false)),
            &context,
            &mut effects,
        );
        let lines = drawn(&mut tab, 80, 40, &context);
        assert!(has(&lines, "✓ Succeeded") && has(&lines, done), "{lines:?}");
    }

    #[test]
    fn the_history_is_read_with_its_period_and_scheme_and_hidden_on_android() {
        let (meta, mirror, tools) = (Meta::default(), Mirror::default(), tools());
        let ios = row("iOS", "shutdown");
        let ios_context = context(Some(&ios), &meta, &mirror, &tools);
        let mut effects = Effects::default();
        let mut tab = Build::default();
        tab.due(&ios_context, &mut effects);
        let ask = effects.calls.remove(0);
        assert_eq!(ask.arguments["since"], json!("7d"));
        assert_eq!(ask.arguments["limit"], json!(20));
        tab.answer(
            ask.tag,
            Answer::Done(text(HISTORY_TEXT, false)),
            &ios_context,
            &mut effects,
        );
        let lines = drawn(&mut tab, 60, 60, &ios_context);
        for expected in [
            "Period         7 Days",
            "Builds         3",
            "Total Time     1 min 20 s",
            "Median         12 s",
            "1 Clean        median 1 min 05 s",
            "2 Incremental  median 7.5 s",
            "Results        1 failed",
            "Notes (Notes.xcodeproj): 2 · 38 s",
            "✓ Notes · 11 s",
            "2026-12-03 13:50 · clean · Debug · failed (2 errors)",
        ] {
            assert!(has(&lines, expected), "{expected}: {lines:?}");
        }
        assert_eq!(tab.history.schemes, ["Notes", "Widgets"]);
        // A shut down simulator has a history, but nothing to run on.
        tab.project = Some("/Users/someone/Notes.xcodeproj".into());
        tab.run(&ios_context, &mut effects);
        assert!(effects.say.take().unwrap().contains("not running"));
        tab.key(Key::Char('t'), &ios_context, &mut effects);
        tab.due(&ios_context, &mut effects);
        let ask = effects.calls.pop().unwrap();
        assert_eq!(ask.arguments["since"], json!("30d"));
        tab.answer(
            ask.tag,
            Answer::Done(text("No builds since 2026-11-03 match.", false)),
            &ios_context,
            &mut effects,
        );
        assert!(has(
            &drawn(&mut tab, 60, 60, &ios_context),
            "No Builds in This Period"
        ));
        tab.key(Key::Char('f'), &ios_context, &mut effects);
        for key in [Key::Down, Key::Down, Key::Enter] {
            drawn(&mut tab, 60, 60, &ios_context);
            tab.key(key, &ios_context, &mut effects);
        }
        assert_eq!(tab.history.scheme.as_deref(), Some("Notes"));
        let android = row("android", "booted");
        let context = context(Some(&android), &meta, &mirror, &tools);
        let lines = drawn(&mut tab, 60, 60, &context);
        assert!(
            has(&lines, "Module") && has(&lines, "Build Type"),
            "{lines:?}"
        );
        assert!(!has(&lines, "Build History"), "{lines:?}");
    }

    #[test]
    fn errors_of_the_tools_are_shown_where_they_belong() {
        let (meta, mirror) = (Meta::default(), Mirror::default());
        let none = Vec::new();
        let why = Build::default().unavailable(&context(None, &meta, &mirror, &none));
        assert!(why.unwrap().contains("build_and_run"));
        let tools = tools();
        let row = row("iOS", "booted");
        let context = context(Some(&row), &meta, &mirror, &tools);
        let mut effects = Effects::default();
        let mut tab = ready(&context, &mut effects);
        tab.schemes = Schemes::Reading;
        tab.answer(
            SCHEMES,
            Answer::Failed("No Xcode project at /Users/someone/Notes.".into()),
            &context,
            &mut effects,
        );
        assert!(has(&drawn(&mut tab, 60, 40, &context), "No Xcode project"));
        assert_eq!(parse_report("Something else."), None);
    }
}
