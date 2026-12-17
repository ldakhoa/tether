/// One row of `list_devices`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    /// `simulator`, `emulator` or `physical`.
    pub kind: String,
    /// `iOS`, `iPadOS`, `watchOS`, `tvOS`, `visionOS` or `android`.
    pub platform: String,
    pub os: String,
    /// `booted`, `booting`, `shutdown`, `shuttingDown` or `unavailable`.
    pub state: String,
    /// Why it is unavailable, when it is.
    pub reason: Option<String>,
}

impl Row {
    pub fn is_booted(&self) -> bool {
        self.state == "booted"
    }

    pub fn is_shut_down(&self) -> bool {
        self.state == "shutdown"
    }

    pub fn is_unavailable(&self) -> bool {
        self.state == "unavailable"
    }

    pub fn is_physical(&self) -> bool {
        self.kind == "physical"
    }

    pub fn is_emulator(&self) -> bool {
        self.kind == "emulator"
    }

    /// "iOS 26.3", "Android 16".
    pub fn system(&self) -> String {
        let platform = if self.platform == "android" {
            "Android"
        } else {
            self.platform.as_str()
        };
        format!("{platform} {}", self.os).trim().to_owned()
    }

    pub fn matches(&self, filter: &str) -> bool {
        let haystack = format!(
            "{} {} {} {} {}",
            self.name,
            self.platform,
            self.system(),
            self.kind,
            self.os
        )
        .to_lowercase();
        filter
            .split_whitespace()
            .all(|word| haystack.contains(&word.to_lowercase()))
    }
}

/// The rows of a `list_devices` table: `id | name | kind | platform | os | state`, the state
/// with the reason in brackets when the device is unavailable. A name may hold ` | `: the id is
/// the first field and the rest are the last four.
pub fn parse(table: &str) -> Vec<Row> {
    table
        .lines()
        .filter(|line| !line.starts_with("id | name"))
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(" | ").collect();
            if fields.len() < 6 {
                return None;
            }
            let last = fields.len() - 4;
            let state = fields[fields.len() - 1].trim();
            let (state, reason) = match state.split_once(" (") {
                Some((state, reason)) => (
                    state,
                    Some(reason.strip_suffix(')').unwrap_or(reason).to_owned()),
                ),
                None => (state, None),
            };
            Some(Row {
                id: fields[0].trim().to_owned(),
                name: fields[1..last].join(" | ").trim().to_owned(),
                kind: fields[last].trim().to_owned(),
                platform: fields[last + 1].trim().to_owned(),
                os: fields[last + 2].trim().to_owned(),
                state: state.to_owned(),
                reason,
            })
        })
        .collect()
}
