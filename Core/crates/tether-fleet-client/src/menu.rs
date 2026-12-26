//! The two lists a person answers: the devices, then what else is allowed. Arrows move, Space
//! ticks, Return goes on. A computer can have more simulators than a terminal has lines, so the second
//! list has a screen of its own.
//!
//! [`Menu`] is the list without a terminal, which the tests press keys on. [`ask`] shows it.

use std::io::IsTerminal;
use std::time::Duration;

use crate::tty::{self, Event, Terminal, quits};

/// The lines around the list: the title, an empty line, the hint and the line of the cursor.
const AROUND: usize = 4;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    /// Shown after the label, such as the system.
    pub detail: String,
    pub on: bool,
    /// The setting this one means nothing without, by its place among the settings.
    pub needs: Option<usize>,
}

/// What a key led to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Stay,
    Done,
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct Menu {
    pub title: String,
    /// What can be chosen. At least one has to be.
    pub rows: Vec<Row>,
    /// Settings on the next screen, each on or off by itself.
    pub settings: Vec<Row>,
    /// The line above the settings.
    pub heading: String,
    /// How many rows can be chosen together. Where that is one, choosing another moves the tick.
    most: usize,
    on_settings: bool,
    /// The row the cursor is on, among those shown.
    at: usize,
    message: &'static str,
}

impl Menu {
    pub fn new(title: String, rows: Vec<Row>, heading: String, settings: Vec<Row>) -> Self {
        Self {
            title,
            at: first_on(&rows),
            rows,
            settings,
            heading,
            most: usize::MAX,
            on_settings: false,
            message: "",
        }
    }

    /// The same list, of which no more than `most` rows can be chosen.
    pub fn at_most(mut self, most: usize) -> Self {
        self.most = most.max(1);
        self
    }

    /// Ticks or unticks the row the cursor is on.
    fn choose(&mut self) {
        let on = !self.rows[self.at].on;
        if on && self.most == 1 {
            self.rows.iter_mut().for_each(|row| row.on = false);
        } else if on && self.rows.iter().filter(|row| row.on).count() >= self.most {
            self.message = "No more can be chosen. Untick one first.";
            return;
        }
        self.rows[self.at].on = on;
    }

    fn count(&self) -> usize {
        if self.on_settings {
            self.settings.len()
        } else {
            self.rows.len()
        }
    }

    /// Switches a setting, with the one it needs, or with those that need it.
    fn switch(&mut self, at: usize) {
        let on = !self.settings[at].on;
        self.settings[at].on = on;
        if on {
            if let Some(needed) = self.settings[at].needs {
                self.settings[needed].on = true;
            }
        } else {
            (self.settings.iter_mut())
                .filter(|row| row.needs == Some(at))
                .for_each(|row| row.on = false);
        }
    }

    /// Reads the bytes of one key press, or of several that came at once.
    pub fn press(&mut self, bytes: &[u8]) -> Step {
        let mut rest = bytes;
        while !rest.is_empty() {
            let (key, length) = match rest {
                [0x1b, b'[' | b'O', b'A', ..] => (b'k', 3),
                [0x1b, b'[' | b'O', b'B', ..] => (b'j', 3),
                [0x1b, ..] => {
                    // Esc alone, or a key this list has no use for.
                    return if quits(rest) {
                        Step::Cancelled
                    } else {
                        Step::Stay
                    };
                }
                [key, ..] => (*key, 1),
                [] => break,
            };
            rest = &rest[length..];
            self.message = "";
            match key {
                b'k' => self.at = self.at.checked_sub(1).unwrap_or(self.count() - 1),
                b'j' => self.at = (self.at + 1) % self.count(),
                b' ' if self.on_settings => self.switch(self.at),
                b' ' => self.choose(),
                b'a' if !self.on_settings && self.most >= self.rows.len() => {
                    let on = !self.rows.iter().all(|row| row.on);
                    self.rows.iter_mut().for_each(|row| row.on = on);
                }
                b'\r' | b'\n' => {
                    if !self.rows.iter().any(|row| row.on) {
                        self.message = "Choose at least one with Space.";
                    } else if self.on_settings || self.settings.is_empty() {
                        return Step::Done;
                    } else {
                        (self.on_settings, self.at) = (true, 0);
                    }
                }
                b'b' if self.on_settings => {
                    (self.on_settings, self.at) = (false, first_on(&self.rows));
                }
                b'q' | 0x03 | 0x04 => return Step::Cancelled,
                _ => {}
            }
        }
        Step::Stay
    }

    /// The lines to show in a terminal of this size, none wider than it. A list that is too long
    /// shows the part around the cursor.
    pub fn lines(&self, height: usize, width: usize) -> Vec<String> {
        let widest = |rows: &[Row]| (rows.iter().map(|row| columns(&row.label)).max()).unwrap_or(0);
        let (title, rows) = if self.on_settings {
            (&self.heading, &self.settings)
        } else {
            (&self.title, &self.rows)
        };
        // Details stand in a column beside names, and right after the longer words of a setting.
        let names = if self.on_settings { 0 } else { widest(rows) };
        // The last line stays empty: the cursor waits there.
        let shown = rows.len().min(height.saturating_sub(AROUND).max(1));
        let first = self.at.saturating_sub(shown / 2).min(rows.len() - shown);
        let mut lines = vec![title.clone()];
        lines.extend(
            (rows.iter().enumerate().skip(first).take(shown)).map(|(at, row)| {
                let pointer = if at == self.at { "❯" } else { " " };
                let tick = if row.on { "x" } else { " " };
                let inside = if row.needs.is_some() { "  " } else { "" };
                let space = " ".repeat(names.saturating_sub(columns(&row.label)));
                format!(
                    "{pointer} {inside}[{tick}] {}{space}   {}",
                    row.label, row.detail
                )
                .trim_end()
                .to_owned()
            }),
        );
        let more = match (first > 0, first + shown < rows.len()) {
            (true, true) => "More above and below. ",
            (true, false) => "More above. ",
            (false, true) => "More below. ",
            (false, false) => "",
        };
        let keys = if self.on_settings {
            "↑↓ move   Space switch   Return finish   b back   q cancel"
        } else if self.most < self.rows.len() {
            "↑↓ move   Space choose   Return next   q cancel"
        } else {
            "↑↓ move   Space choose   a all   Return next   q cancel"
        };
        lines.push(String::new());
        lines.push(if self.message.is_empty() {
            format!("{more}{keys}")
        } else {
            self.message.to_owned()
        });
        lines.iter().map(|line| cut(line, width)).collect()
    }
}

fn first_on(rows: &[Row]) -> usize {
    rows.iter().position(|row| row.on).unwrap_or(0)
}

/// How many columns a terminal gives `text`, near enough to keep a line from wrapping.
fn columns(text: &str) -> usize {
    text.chars().map(wide).sum()
}

fn wide(letter: char) -> usize {
    if letter as u32 >= 0x1100 && !('\u{2000}'..='\u{2bff}').contains(&letter) {
        2
    } else {
        1
    }
}

fn cut(line: &str, width: usize) -> String {
    let mut used = 0;
    // The last column stays free: some terminals wrap as soon as it is written.
    line.chars()
        .filter(|letter| !letter.is_control())
        .take_while(|letter| {
            used += wide(*letter);
            used < width
        })
        .collect()
}

/// Whether a list can be shown: a person is here, and standard output is their terminal.
pub fn available() -> bool {
    tty::available()
        && std::io::stdout().is_terminal()
        && std::env::var("TERM").is_ok_and(|term| !term.is_empty() && term != "dumb")
}

/// Shows `menu` until it is answered. The list is wiped afterwards, so only what the command
/// says next stays on the screen. None when the person cancelled.
pub fn ask(mut menu: Menu) -> Result<Option<Menu>, String> {
    let failed = |error: std::io::Error| format!("Could not use this terminal: {error}");
    let mut terminal = Terminal::open().map_err(failed)?;
    terminal.discard_input();
    // Hides the cursor while the list is up.
    terminal.write(b"\x1b[?25l").map_err(failed)?;
    let mut above = 0;
    let step = loop {
        let window = terminal.window();
        let lines = menu.lines(window.rows.into(), window.columns.into());
        let text = format!("{}{}\r\n", wiped(above), lines.join("\r\n"));
        if terminal.write(text.as_bytes()).is_err() {
            break Step::Cancelled;
        }
        above = lines.len();
        match terminal.wait(Duration::from_secs(3600)) {
            Event::Input(bytes) => match menu.press(&bytes) {
                Step::Stay => {}
                step => break step,
            },
            Event::Stop(_) => break Step::Cancelled,
            _ => {}
        }
    };
    let _ = terminal.write(format!("{}\x1b[?25h", wiped(above)).as_bytes());
    Ok((step == Step::Done).then_some(menu))
}

/// Moves up over `lines` that were written and clears them.
fn wiped(lines: usize) -> String {
    match lines {
        0 => String::new(),
        lines => format!("\r\x1b[{lines}A\x1b[J"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(label: &str, detail: &str, on: bool) -> Row {
        Row {
            label: label.into(),
            detail: detail.into(),
            on,
            needs: None,
        }
    }

    fn menu() -> Menu {
        Menu::new(
            "Which devices?".into(),
            vec![
                row("Test iPhone", "iOS 27.1", false),
                row("Test iPad", "iOS 27.1", false),
            ],
            "Settings".into(),
            vec![row("Start at login", "", true)],
        )
    }

    fn ticked(menu: &Menu) -> Vec<bool> {
        (menu.rows.iter().chain(&menu.settings))
            .map(|row| row.on)
            .collect()
    }

    #[test]
    fn keys_move_tick_and_answer() {
        let mut menu = menu();
        // Nothing is chosen yet, so Return says what to do.
        assert_eq!(menu.press(b"\r"), Step::Stay);
        assert!(menu.lines(24, 80).last().unwrap().contains("at least one"));
        // Down and around, with either set of keys.
        assert_eq!(menu.press(b"\x1b[B j\x1bOB"), Step::Stay);
        assert_eq!((ticked(&menu), menu.at), (vec![false, true, true], 1));
        assert_eq!(menu.press(b"a"), Step::Stay);
        assert_eq!(ticked(&menu), [true, true, true]);
        menu.press(b"a");
        assert_eq!(ticked(&menu), [false, false, true]);
        menu.press(b"\x1b[A ");

        // The settings, back to the devices, and there again. "a" is only for devices.
        assert_eq!(menu.press(b"\r a"), Step::Stay);
        assert_eq!(ticked(&menu), [true, false, false]);
        assert_eq!(menu.press(b"b"), Step::Stay);
        assert!(menu.lines(24, 80)[0].contains("Which devices"));
        for keys in [b"q".as_slice(), b"\x1b", b"\x03", b"\rq"] {
            assert_eq!(menu.clone().press(keys), Step::Cancelled, "{keys:?}");
        }
        // Page down is not Esc.
        assert_eq!(menu.press(b"\x1b[6~"), Step::Stay);
        assert_eq!(menu.press(b"\r\r"), Step::Done);
    }

    #[test]
    fn each_list_has_a_screen() {
        let mut menu = menu();
        menu.press(b"j ");
        assert_eq!(
            menu.lines(24, 80),
            [
                "Which devices?",
                "  [ ] Test iPhone   iOS 27.1",
                "❯ [x] Test iPad     iOS 27.1",
                "",
                "↑↓ move   Space choose   a all   Return next   q cancel",
            ]
        );
        menu.press(b"\r");
        assert_eq!(
            menu.lines(24, 80),
            [
                "Settings",
                "❯ [x] Start at login",
                "",
                "↑↓ move   Space switch   Return finish   b back   q cancel",
            ]
        );
    }

    #[test]
    fn a_long_list_follows_the_cursor_and_never_wraps() {
        let mut rows: Vec<Row> = (0..40)
            .map(|at| row(&format!("Test iPhone {at}"), "iOS 27.1", false))
            .collect();
        rows[30].on = true;
        let mut menu = Menu::new("Which devices?".into(), rows, "Settings".into(), vec![]);
        // What was chosen before is in sight.
        assert!(
            menu.lines(12, 80)
                .contains(&"❯ [x] Test iPhone 30   iOS 27.1".to_owned())
        );
        for at in 0..40 {
            let lines = menu.lines(12, 24);
            assert!(lines.len() < 12, "{lines:?}");
            assert!(lines.iter().all(|line| columns(line) < 24), "{lines:?}");
            let pointers = lines.iter().filter(|line| line.starts_with('❯')).count();
            assert_eq!(pointers, 1, "{at}: {lines:?}");
            menu.press(b"j");
        }
        // Even a terminal of no height shows the row the cursor is on.
        assert!(menu.lines(0, 80).iter().any(|line| line.starts_with('❯')));
    }

    #[test]
    fn a_setting_brings_the_one_it_needs() {
        let mut inner = row("Files", "", false);
        inner.needs = Some(0);
        let mut menu = Menu::new(
            "x".into(),
            vec![row("Test iPhone", "", true)],
            "Settings".into(),
            vec![row("Agents", "", false), inner],
        );
        menu.press(b"\rj ");
        assert_eq!(ticked(&menu), [true, true, true]);
        assert!(menu.lines(24, 80).contains(&"❯   [x] Files".to_owned()));
        menu.press(b"k ");
        assert_eq!(ticked(&menu), [true, false, false]);
    }

    #[test]
    fn a_list_can_take_one_or_a_few() {
        let rows = |on| (0..3).map(|at| row("Android", "", at == on)).collect();
        let list = |most| Menu::new("x".into(), rows(0), String::new(), vec![]).at_most(most);
        let mut one = list(1);
        one.press(b"j ");
        assert_eq!(ticked(&one), [false, true, false]);
        assert!(!one.lines(24, 80).last().unwrap().contains("a all"));
        one.press(b"a");
        assert_eq!(ticked(&one), [false, true, false]);
        let mut two = list(2);
        two.press(b"j j ");
        assert_eq!(ticked(&two), [true, true, false]);
        assert!(two.lines(24, 80).last().unwrap().contains("Untick one"));
        two.press(b"k j ");
        assert_eq!(ticked(&two), [true, false, true]);
    }

    #[test]
    fn a_name_cannot_send_the_terminal_a_command() {
        let menu = Menu::new(
            "x".into(),
            vec![row("a\x1b[2Jb", "", false)],
            String::new(),
            vec![],
        );
        assert!(!menu.lines(24, 80).join("").contains('\x1b'));
    }
}
