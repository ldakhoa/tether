//! The list of devices on the left of `tether watch`, as the Mac app's sidebar lists them: real
//! devices, then simulators, then Android emulators, each with the running ones first and then by
//! name, and everything that cannot be used now in an Unavailable section at the end. Each row
//! has a mark for its state, its name and its OS; the device on screen is marked too. Nothing
//! here talks to a terminal or to Tether: the rows come from `list_devices`' table.
//!
//! The keys move a selection (arrows, j and k, Page Up and Down, Home and End), Return picks the
//! selected device, and `/` starts a filter: every word typed must appear in the device's name,
//! platform, OS or kind, as in the Mac's filter field.

use std::cmp::Ordering;

use super::frame::Area;
use super::input::Key;
use super::panel::{Canvas, fit_text, keep_in_view};

pub use tether_fleet_client::devices::{Row, parse};

/// A section of the list, in the Mac sidebar's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Devices,
    Simulators,
    Emulators,
    Unavailable,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Self::Devices => "Devices",
            Self::Simulators => "Simulators",
            Self::Emulators => "Android Emulators",
            Self::Unavailable => "Unavailable",
        }
    }

    fn of(row: &Row) -> Self {
        if row.is_unavailable() {
            return Self::Unavailable;
        }
        match row.kind.as_str() {
            "physical" => Self::Devices,
            "emulator" => Self::Emulators,
            _ => Self::Simulators,
        }
    }
}

/// Names compared as people read them: case aside, and numbers by their value ("iPhone 9"
/// before "iPhone 17").
fn natural(a: &str, b: &str) -> Ordering {
    let chunks = |text: &str| -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        for c in text.to_lowercase().chars() {
            let digit = c.is_ascii_digit();
            match out.last_mut() {
                Some((was, chunk)) if *was == digit => chunk.push(c),
                _ => out.push((digit, c.to_string())),
            }
        }
        out
    };
    let (a, b) = (chunks(a), chunks(b));
    for (x, y) in a.iter().zip(&b) {
        let order = match (x.0, y.0) {
            (true, true) => {
                let (x, y) = (x.1.trim_start_matches('0'), y.1.trim_start_matches('0'));
                x.len().cmp(&y.len()).then_with(|| x.cmp(y))
            }
            _ => x.1.cmp(&y.1),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

/// The Mac's order within a section: running first, then by name, then the newest OS.
fn display_order(a: &Row, b: &Row) -> Ordering {
    b.is_booted()
        .cmp(&a.is_booted())
        .then_with(|| natural(&a.name, &b.name))
        .then_with(|| natural(&b.os, &a.os))
        .then_with(|| a.id.cmp(&b.id))
}

/// One line of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    Header(Group),
    /// A device, by its index in the rows.
    Device(usize),
}

/// The lines for `rows` that match `filter`, in sections.
pub fn arrange(rows: &[Row], filter: &str) -> Vec<Line> {
    let mut shown: Vec<usize> = (0..rows.len())
        .filter(|&index| rows[index].matches(filter))
        .collect();
    shown.sort_by(|&a, &b| {
        Group::of(&rows[a])
            .cmp(&Group::of(&rows[b]))
            .then_with(|| display_order(&rows[a], &rows[b]))
    });
    let mut lines = Vec::new();
    let mut group = None;
    for index in shown {
        let this = Group::of(&rows[index]);
        if group != Some(this) {
            lines.push(Line::Header(this));
            group = Some(this);
        }
        lines.push(Line::Device(index));
    }
    lines
}

/// What a key did in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Not a sidebar key: the rest of the view may take it.
    Ignored,
    /// Taken; nothing else to do.
    Taken,
    /// The selected device was picked.
    Pick(Row),
    /// The device menu for the selected device.
    Menu(Row),
}

#[derive(Debug, Default)]
pub struct Sidebar {
    rows: Vec<Row>,
    /// A list has come at least once.
    loaded: bool,
    filter: String,
    /// The filter is being typed.
    editing: bool,
    /// The selected device's id.
    selected: Option<String>,
    /// The first line in view.
    first: usize,
    /// The device on screen: its id or the name it was asked for.
    watched: Option<String>,
    canvas: Canvas,
}

impl Sidebar {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Takes a new list, keeping the selection on the same device, or at the same place when
    /// that device is gone.
    pub fn set_rows(&mut self, rows: Vec<Row>) {
        let before = self.selected_position();
        self.rows = rows;
        self.loaded = true;
        if self.selected_row().is_none() {
            let devices = self.devices();
            self.selected = before
                .map(|at| at.min(devices.len().saturating_sub(1)))
                .and_then(|at| devices.get(at))
                .or_else(|| {
                    // Nothing was selected: the device on screen, else the first.
                    devices
                        .iter()
                        .find(|&&index| self.is_watched(&self.rows[index]))
                        .or(devices.first())
                })
                .map(|&index| self.rows[index].id.clone());
        }
    }

    /// The device on screen, by its id or by the name it was asked for.
    pub fn watch(&mut self, device: Option<&str>) {
        self.watched = device.map(str::to_owned);
        if let Some(index) = self
            .devices()
            .into_iter()
            .find(|&index| self.is_watched(&self.rows[index]))
        {
            self.selected = Some(self.rows[index].id.clone());
        }
    }

    /// The row of the device on screen, if it is listed.
    pub fn watched_row(&self) -> Option<&Row> {
        self.rows.iter().find(|row| self.is_watched(row))
    }

    fn is_watched(&self, row: &Row) -> bool {
        self.watched
            .as_deref()
            .is_some_and(|watched| row.id == watched || row.name.eq_ignore_ascii_case(watched))
    }

    pub fn is_editing(&self) -> bool {
        self.editing
    }

    #[cfg(test)]
    pub fn filter(&self) -> &str {
        &self.filter
    }

    fn lines(&self) -> Vec<Line> {
        arrange(&self.rows, &self.filter)
    }

    /// The rows shown, in order, by their index.
    fn devices(&self) -> Vec<usize> {
        self.lines()
            .into_iter()
            .filter_map(|line| match line {
                Line::Device(index) => Some(index),
                Line::Header(_) => None,
            })
            .collect()
    }

    fn selected_position(&self) -> Option<usize> {
        let id = self.selected.as_ref()?;
        self.devices()
            .iter()
            .position(|&index| &self.rows[index].id == id)
    }

    /// The selected device, when it is shown.
    pub fn selected_row(&self) -> Option<&Row> {
        self.selected_position()
            .map(|at| &self.rows[self.devices()[at]])
    }

    /// Moves the selection by `by` devices, staying within the list.
    pub fn move_by(&mut self, by: isize) {
        let devices = self.devices();
        if devices.is_empty() {
            return;
        }
        let at = self.selected_position().map_or(0, |at| {
            (at as isize + by).clamp(0, devices.len() as isize - 1) as usize
        });
        self.selected = Some(self.rows[devices[at]].id.clone());
    }

    /// Takes a key; `page` is how many devices a page moves.
    pub fn key(&mut self, key: Key, page: usize) -> Outcome {
        if self.editing {
            match key {
                Key::Char(character) => self.filter.push(character),
                Key::Backspace => {
                    self.filter.pop();
                }
                Key::Enter => self.editing = false,
                Key::Escape => {
                    self.editing = false;
                    self.filter.clear();
                }
                Key::Up | Key::Down => {
                    self.editing = false;
                    return self.key(key, page);
                }
                _ => return Outcome::Ignored,
            }
            // The selection follows the filter to what still matches.
            if self.selected_row().is_none() {
                self.move_by(0);
                if let Some(&first) = self.devices().first() {
                    self.selected = Some(self.rows[first].id.clone());
                }
            }
            return Outcome::Taken;
        }
        let page = page.max(1) as isize;
        match key {
            Key::Up | Key::Char('k') => self.move_by(-1),
            Key::Down | Key::Char('j') => self.move_by(1),
            Key::PageUp => self.move_by(-page),
            Key::PageDown => self.move_by(page),
            Key::Home => self.move_by(isize::MIN / 2),
            Key::End => self.move_by(isize::MAX / 2),
            Key::Char('/') => self.editing = true,
            Key::Escape if !self.filter.is_empty() => self.filter.clear(),
            Key::Enter => {
                return self
                    .selected_row()
                    .cloned()
                    .map_or(Outcome::Taken, Outcome::Pick);
            }
            Key::Char(' ' | 'm') => {
                return self
                    .selected_row()
                    .cloned()
                    .map_or(Outcome::Taken, Outcome::Menu);
            }
            _ => return Outcome::Ignored,
        }
        Outcome::Taken
    }

    /// The first line in view in `area`, its title row aside.
    fn first_line(&self, rows: usize) -> usize {
        let lines = self.lines();
        let selected = self.selected_position().and_then(|at| {
            let index = self.devices()[at];
            lines.iter().position(|line| *line == Line::Device(index))
        });
        // A device's section title comes into view with the first device under it.
        let selected = selected.map(|at| if at == 1 { 0 } else { at });
        keep_in_view(self.first, selected.unwrap_or(0), rows, lines.len())
    }

    /// The device on the cell row `row` (from 1) of `area`, if any.
    pub fn row_at(&self, area: Area, row: u16) -> Option<Row> {
        let rows = usize::from(area.rows.saturating_sub(1));
        let offset = usize::from(row.checked_sub(area.row + 1)?);
        if offset >= rows {
            return None;
        }
        match self.lines().get(self.first_line(rows) + offset)? {
            Line::Device(index) => Some(self.rows[*index].clone()),
            Line::Header(_) => None,
        }
    }

    /// Selects `row`.
    pub fn select(&mut self, row: &Row) {
        self.selected = Some(row.id.clone());
    }

    /// Draws the sidebar in `area`: a title row (or the filter), then the list, and a line on
    /// the right. `focused` colours the selection as the keyboard's; `again` redraws every row.
    pub fn draw(&mut self, area: Area, focused: bool, again: bool) -> String {
        let width = usize::from(area.columns.saturating_sub(1));
        let rows = usize::from(area.rows.saturating_sub(1));
        self.first = self.first_line(rows);
        let edge = "\x1b[2m│\x1b[0m";
        let title = if self.editing || !self.filter.is_empty() {
            let cursor = if self.editing { "▏" } else { "" };
            format!(
                "\x1b[1m{}\x1b[0m",
                fit_text(&format!(" / {}{cursor}", self.filter), width)
            )
        } else if focused {
            format!("\x1b[1;4m{}\x1b[0m", fit_text(" Devices", width))
        } else {
            format!("\x1b[1m{}\x1b[0m", fit_text(" Devices", width))
        };
        let mut out = vec![format!("{title}{edge}")];
        let lines = self.lines();
        let selected = self.selected_row().map(|row| row.id.clone());
        for line in lines.iter().skip(self.first).take(rows) {
            let text = match *line {
                Line::Header(group) => {
                    format!(
                        "\x1b[2m{}\x1b[0m",
                        fit_text(&format!(" {}", group.title()), width)
                    )
                }
                Line::Device(index) => {
                    let row = &self.rows[index];
                    self.device_line(row, width, selected.as_deref() == Some(&row.id), focused)
                }
            };
            out.push(format!("{text}{edge}"));
        }
        if lines.is_empty() {
            let empty = if !self.loaded {
                " Loading…".to_owned()
            } else if self.filter.is_empty() {
                " No devices.".to_owned()
            } else {
                format!(" Nothing matches “{}”.", self.filter)
            };
            out.push(format!("\x1b[2m{}\x1b[0m{edge}", fit_text(&empty, width)));
        }
        let blank = format!("{}{edge}", " ".repeat(width));
        out.resize(usize::from(area.rows), blank);
        self.canvas.paint(area, &out, again)
    }

    fn device_line(&self, row: &Row, width: usize, selected: bool, focused: bool) -> String {
        let (mark, colour) = match row.state.as_str() {
            "booted" => ("●", "38;5;70"),
            "booting" | "shuttingDown" => ("◐", "38;5;178"),
            "unavailable" => ("⊘", "38;5;244"),
            _ => ("○", "38;5;244"),
        };
        let watched = if self.is_watched(row) { "▸" } else { " " };
        let system = row.system();
        let room = width.saturating_sub(3);
        let system_width = system.chars().count().min(room / 2);
        let name_width = room.saturating_sub(system_width + 1);
        let name = fit_text(&row.name, name_width);
        let system = fit_text(&system, system_width);
        let background = match (selected, focused) {
            (true, true) => "48;5;25;38;5;231",
            (true, false) => "48;5;238;38;5;252",
            _ => "49;39",
        };
        let weight = if self.is_watched(row) { ";1" } else { "" };
        let dim = if row.is_unavailable() && !selected {
            ";2"
        } else {
            ""
        };
        let body = format!("\x1b[0;{background}{weight}{dim}m");
        let mark_colour = if selected && focused { "" } else { colour };
        let mark = if mark_colour.is_empty() {
            mark.to_owned()
        } else {
            format!("\x1b[{mark_colour}m{mark}{body}")
        };
        format!(
            "{body}{watched}{mark} {name} \x1b[22{dim}m{}{system}\x1b[0m",
            if selected { "" } else { "\x1b[2m" }
        )
    }

    /// Redraws every row at the next draw.
    pub fn forget(&mut self) {
        self.canvas.forget();
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const TABLE: &str = "id | name | kind | platform | os | state
00000000-0000-0000-0000-00000000A001 | Test iPhone | simulator | iOS | 26.3 | booted
00000000-0000-0000-0000-00000000A002 | Test iPad | simulator | iPadOS | 26.3 | shutdown
00000000-0000-0000-0000-00000000A003 | iPhone 9 | simulator | iOS | 18.6 | shutdown
00000000-0000-0000-0000-00000000A004 | Test Pixel | emulator | android | 16 | shutdown
00000000-0000-0000-0000-00000000A005 | Test Phone | physical | iOS | 26.2 | booted
00000000-0000-0000-0000-00000000A006 | Old Watch | simulator | watchOS | 9.0 | unavailable (runtime not installed)
00000000-0000-0000-0000-00000000A007 | iPhone 17 | simulator | iOS | 26.3 | shutdown";

    fn names(sidebar: &Sidebar) -> Vec<String> {
        sidebar
            .lines()
            .into_iter()
            .map(|line| match line {
                Line::Header(group) => format!("# {}", group.title()),
                Line::Device(index) => sidebar.rows[index].name.clone(),
            })
            .collect()
    }

    pub fn loaded() -> Sidebar {
        let mut sidebar = Sidebar::default();
        sidebar.set_rows(parse(TABLE));
        sidebar
    }

    #[test]
    fn the_table_is_read_with_reasons_and_names_that_hold_bars() {
        let rows = parse(TABLE);
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[0].id, "00000000-0000-0000-0000-00000000A001");
        assert_eq!(rows[3].system(), "Android 16");
        assert_eq!(rows[5].state, "unavailable");
        assert_eq!(rows[5].reason.as_deref(), Some("runtime not installed"));
        let odd = parse("A | One | Two | simulator | iOS | 26.3 | booted\nnonsense\n");
        assert_eq!(odd.len(), 1);
        assert_eq!(odd[0].name, "One | Two");
        assert!(parse("No devices found.").is_empty());
    }

    #[test]
    fn devices_are_grouped_and_ordered_as_the_mac_sidebar_does() {
        assert_eq!(
            names(&loaded()),
            [
                "# Devices",
                "Test Phone",
                "# Simulators",
                "Test iPhone",
                "iPhone 9",
                "iPhone 17",
                "Test iPad",
                "# Android Emulators",
                "Test Pixel",
                "# Unavailable",
                "Old Watch",
            ]
        );
    }

    #[test]
    fn the_filter_keeps_the_devices_that_match_every_word() {
        let mut sidebar = loaded();
        for c in "/ios 26".chars() {
            assert_eq!(sidebar.key(Key::Char(c), 5), Outcome::Taken);
        }
        assert!(sidebar.is_editing());
        assert_eq!(
            names(&sidebar),
            [
                "# Devices",
                "Test Phone",
                "# Simulators",
                "Test iPhone",
                "iPhone 17"
            ]
        );
        // q is typed into the filter, not taken as a key of the view.
        assert_eq!(sidebar.key(Key::Char('q'), 5), Outcome::Taken);
        assert_eq!(sidebar.filter(), "ios 26q");
        assert!(names(&sidebar).is_empty());
        sidebar.key(Key::Backspace, 5);
        sidebar.key(Key::Enter, 5);
        assert!(!sidebar.is_editing());
        assert_eq!(sidebar.filter(), "ios 26");
        // Esc clears it; a second Esc is not the sidebar's.
        assert_eq!(sidebar.key(Key::Escape, 5), Outcome::Taken);
        assert_eq!(sidebar.filter(), "");
        assert_eq!(sidebar.key(Key::Escape, 5), Outcome::Ignored);
        // Words match the kind and the platform as people write it.
        sidebar.key(Key::Char('/'), 5);
        for c in "android".chars() {
            sidebar.key(Key::Char(c), 5);
        }
        assert_eq!(names(&sidebar), ["# Android Emulators", "Test Pixel"]);
        // The selection follows to what still matches.
        assert_eq!(sidebar.selected_row().unwrap().name, "Test Pixel");
    }

    #[test]
    fn the_selection_moves_and_stays_on_its_device_when_the_list_changes() {
        let mut sidebar = loaded();
        sidebar.watch(Some("Test iPhone"));
        assert_eq!(sidebar.selected_row().unwrap().name, "Test iPhone");
        assert_eq!(sidebar.key(Key::Down, 5), Outcome::Taken);
        assert_eq!(sidebar.key(Key::Char('j'), 5), Outcome::Taken);
        assert_eq!(sidebar.selected_row().unwrap().name, "iPhone 17");
        sidebar.key(Key::Char('k'), 5);
        assert_eq!(sidebar.selected_row().unwrap().name, "iPhone 9");
        sidebar.key(Key::Home, 5);
        assert_eq!(sidebar.selected_row().unwrap().name, "Test Phone");
        sidebar.key(Key::Up, 5);
        assert_eq!(sidebar.selected_row().unwrap().name, "Test Phone");
        sidebar.key(Key::End, 5);
        assert_eq!(sidebar.selected_row().unwrap().name, "Old Watch");
        sidebar.key(Key::PageUp, 3);
        assert_eq!(sidebar.selected_row().unwrap().name, "iPhone 17");
        // iPhone 9 boots: it moves up its section, and the selection goes with the device.
        sidebar.move_by(-1);
        assert_eq!(sidebar.selected_row().unwrap().name, "iPhone 9");
        let booted = TABLE.replace(
            "iPhone 9 | simulator | iOS | 18.6 | shutdown",
            "iPhone 9 | simulator | iOS | 18.6 | booted",
        );
        sidebar.set_rows(parse(&booted));
        assert_eq!(sidebar.selected_row().unwrap().name, "iPhone 9");
        assert_eq!(names(&sidebar)[3], "iPhone 9");
        assert_eq!(names(&sidebar)[4], "Test iPhone");
        // Deleted: the selection stays at its place.
        let deleted: String = booted
            .lines()
            .filter(|line| !line.contains("iPhone 9"))
            .collect::<Vec<_>>()
            .join("\n");
        sidebar.set_rows(parse(&deleted));
        assert_eq!(sidebar.selected_row().unwrap().name, "Test iPhone");
        // Return picks it, Space opens its menu.
        assert!(
            matches!(sidebar.key(Key::Enter, 5), Outcome::Pick(row) if row.name == "Test iPhone")
        );
        assert!(
            matches!(sidebar.key(Key::Char(' '), 5), Outcome::Menu(row) if row.name == "Test iPhone")
        );
        assert_eq!(sidebar.key(Key::Char('h'), 5), Outcome::Ignored);
    }

    fn area(rows: u16) -> Area {
        Area {
            column: 1,
            columns: 30,
            row: 2,
            rows,
        }
    }

    /// The text of each row the sidebar drew, without its colours: a row starts at each move
    /// of the cursor.
    pub fn plain(drawn: &str) -> Vec<String> {
        let mut rows: Vec<String> = Vec::new();
        let mut chars = drawn.chars();
        while let Some(c) = chars.next() {
            if c != '\x1b' {
                if let Some(row) = rows.last_mut() {
                    row.push(c);
                }
                continue;
            }
            // CSI: parameters up to the final letter.
            chars.next();
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    if c == 'H' {
                        rows.push(String::new());
                    }
                    break;
                }
            }
        }
        rows
    }

    #[test]
    fn rows_show_the_state_the_name_and_the_os_and_the_watched_device() {
        let mut sidebar = loaded();
        sidebar.watch(Some("00000000-0000-0000-0000-00000000A001"));
        let drawn = plain(&sidebar.draw(area(14), true, false));
        assert_eq!(drawn.len(), 14);
        assert_eq!(drawn[0], format!("{}│", fit_text(" Devices", 29)));
        assert_eq!(drawn[1], format!("{}│", fit_text(" Devices", 29)));
        assert!(drawn[2].starts_with(" ● Test Phone"), "{:?}", drawn[2]);
        assert!(drawn[2].ends_with("iOS 26.2│"), "{:?}", drawn[2]);
        assert!(drawn[4].starts_with("▸● Test iPhone"), "{:?}", drawn[4]);
        assert!(drawn[5].starts_with(" ○ iPhone 9"), "{:?}", drawn[5]);
        assert!(drawn[11].starts_with(" ⊘ Old Watch"), "{:?}", drawn[11]);
        for row in &drawn {
            assert_eq!(row.chars().count(), 30, "{row:?}");
        }
        // Nothing changed: nothing written.
        assert_eq!(sidebar.draw(area(14), true, false), "");
        // The selection moves: two rows are written again.
        sidebar.move_by(1);
        assert_eq!(plain(&sidebar.draw(area(14), true, false)).len(), 2);
    }

    #[test]
    fn a_short_sidebar_scrolls_to_keep_the_selection_in_view() {
        let mut sidebar = loaded();
        sidebar.key(Key::End, 5);
        let drawn = plain(&sidebar.draw(area(5), true, false));
        // A title row and four lines, the last of them the selected device.
        assert_eq!(drawn.len(), 5);
        assert!(drawn[4].contains("Old Watch"), "{drawn:?}");
        assert!(drawn[3].contains("Unavailable"), "{drawn:?}");
        // The cell under the pointer finds its device; section titles find none.
        assert_eq!(sidebar.row_at(area(5), 6).unwrap().name, "Old Watch");
        assert_eq!(sidebar.row_at(area(5), 5), None);
        assert_eq!(sidebar.row_at(area(5), 2), None);
        assert_eq!(sidebar.row_at(area(5), 7), None);
        sidebar.key(Key::Home, 5);
        let drawn = plain(&sidebar.draw(area(5), true, true));
        assert!(drawn[1].contains("Devices"), "{drawn:?}");
        assert!(drawn[2].contains("Test Phone"), "{drawn:?}");
    }

    #[test]
    fn an_empty_or_unloaded_list_says_so() {
        let mut sidebar = Sidebar::default();
        let drawn = plain(&sidebar.draw(area(4), false, false));
        assert!(drawn[1].contains("Loading…"));
        sidebar.set_rows(Vec::new());
        assert!(plain(&sidebar.draw(area(4), false, true))[1].contains("No devices."));
        assert_eq!(sidebar.key(Key::Enter, 5), Outcome::Taken);
    }
}
