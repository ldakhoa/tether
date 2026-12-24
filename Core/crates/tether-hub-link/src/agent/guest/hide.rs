//! What a log line, a crash report or an app's preferences may say about the Mac.
//!
//! An app on a simulator runs as a process of the Mac, so what it writes is full of the Mac's
//! folders. Before any text leaves the Mac, [`MacNames::hide`] puts `~` for a home folder,
//! `<device>` for a device's folder, `<tmp>` for a temporary folder, `<user>` for the account's
//! name and `<mac>` for the computer's.

use serde_json::Value;

/// The names of this Mac that no reply may hold.
#[derive(Debug, Clone, Default)]
pub struct MacNames {
    home: String,
    account: String,
    hosts: Vec<String>,
    /// The folder names of the home and of the temporary folder, wherever they are.
    folders: Vec<(Vec<String>, &'static str)>,
}

impl MacNames {
    /// `home` and `temporary` are absolute folders, `host` the computer's name.
    pub fn new(home: &str, temporary: Option<&str>, host: Option<&str>) -> Self {
        let home = home.trim_end_matches('/').to_owned();
        let account = home.rsplit('/').next().unwrap_or_default().to_owned();
        let mut hosts = Vec::new();
        if let Some(host) = host.map(str::trim).filter(|host| host.len() > 1) {
            hosts.push(host.to_owned());
            // `Test-Mac.local` is also written `Test-Mac`. The longer name is looked for first.
            if let Some((first, _)) = host.split_once('.')
                && first.len() > 1
                && !first.bytes().all(|b| b.is_ascii_digit())
            {
                hosts.push(first.to_owned());
            }
        }
        // `localhost` says nothing.
        hosts.retain(|host| !host.eq_ignore_ascii_case("localhost"));
        let folders = [(Some(home.as_str()), "~"), (temporary, "<tmp>")]
            .into_iter()
            .filter_map(|(folder, name)| {
                let parts = parts(folder?);
                let names = without_firmlink(&parts);
                (!names.is_empty()).then(|| {
                    let names = names.iter().map(|part| part.name.to_owned()).collect();
                    (names, name)
                })
            })
            .collect();
        Self {
            home,
            account,
            hosts,
            folders,
        }
    }

    /// Hides `home` as well, where the tools were given another folder as their home. Its
    /// account is not looked for as a word: one named `root` would be found in every log.
    pub fn and_home(mut self, home: &str) -> Self {
        let parts = parts(home);
        let names = without_firmlink(&parts);
        if !names.is_empty() {
            let names = names.iter().map(|part| part.name.to_owned()).collect();
            self.folders.push((names, "~"));
        }
        self
    }

    /// `text` without the Mac's folders, account or name.
    pub fn hide(&self, text: &str) -> String {
        // Folder names end at a space below, so a home with one is replaced as a whole first.
        let whole;
        let text = if self.home.contains(char::is_whitespace) {
            whole = text.replace(&self.home, "~");
            &whole
        } else {
            text
        };
        let mut shown = String::with_capacity(text.len());
        let mut before = None;
        let mut at = 0;
        while let Some(next) = text[at..].chars().next() {
            let rest = &text[at..];
            let starts = !before.is_some_and(in_path);
            let hidden = if separators(rest) > 0 {
                self.folder(rest, starts)
            } else if !before.is_some_and(|c: char| in_word(c) || c == '.') {
                self.word(rest)
            } else {
                None
            };
            if let Some((name, length)) = hidden {
                shown.push_str(name);
                at += length;
                before = text[..at].chars().next_back();
            } else {
                shown.push(next);
                at += next.len_utf8();
                before = Some(next);
            }
        }
        shown
    }

    /// [`Self::hide`] for every text in `value`, the names of its fields too.
    pub fn hide_in(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.hide(text),
            Value::Array(items) => items.iter_mut().for_each(|item| self.hide_in(item)),
            Value::Object(fields) => {
                *fields = std::mem::take(fields)
                    .into_iter()
                    .map(|(name, mut value)| {
                        self.hide_in(&mut value);
                        (self.hide(&name), value)
                    })
                    .collect();
            }
            _ => {}
        }
    }

    /// The name for the folder that `text` starts with, and how much of `text` it stands for.
    /// `starts` says that a path begins here rather than going on.
    fn folder(&self, text: &str, starts: bool) -> Option<(&'static str, usize)> {
        let parts = parts(text);
        if starts
            && let Some(at) = parts
                .windows(2)
                .position(|two| two[0].name == "Devices" && is_device_id(two[1].name))
        {
            return Some(("<device>", parts[at + 1].end));
        }
        let parts = without_firmlink(&parts);
        let is = |at: usize, name: &str| {
            parts
                .get(at)
                .is_some_and(|part| part.name.eq_ignore_ascii_case(name))
        };
        for (names, shown) in &self.folders {
            if names.iter().enumerate().all(|(at, name)| is(at, name)) {
                return Some((shown, parts[names.len() - 1].end));
            }
        }
        if is(0, "Users")
            && let Some(account) = parts.get(1)
        {
            // An address such as `example.com/users/42` is no folder of the Mac.
            let own = account.name.eq_ignore_ascii_case(&self.account);
            if own || (starts && parts[0].name == "Users" && account.name != "Shared") {
                return Some(("~", account.end));
            }
        }
        if !starts {
            return None;
        }
        if is(0, "tmp") {
            return Some(("<tmp>", parts[0].end));
        }
        if is(0, "var") && is(1, "tmp") {
            return Some(("<tmp>", parts[1].end));
        }
        if is(0, "var") && is(1, "folders") && parts.len() > 3 {
            let last = if ["T", "C", "X", "0"].iter().any(|name| is(4, name)) {
                4
            } else {
                3
            };
            return Some(("<tmp>", parts[last].end));
        }
        None
    }

    fn word(&self, text: &str) -> Option<(&'static str, usize)> {
        let names = self
            .hosts
            .iter()
            .map(|host| (host, "<mac>"))
            .chain([(&self.account, "<user>")]);
        for (name, shown) in names {
            if name.len() < 2
                || !text
                    .get(..name.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(name))
            {
                continue;
            }
            let mut after = text[name.len()..].chars();
            let ends = match after.next() {
                // `com.someone.app` names an app; `by someone.` ends a sentence.
                Some('.') => !after.next().is_some_and(in_word),
                Some(next) => !in_word(next),
                None => true,
            };
            if ends {
                return Some((shown, name.len()));
            }
        }
        None
    }
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn in_path(c: char) -> bool {
    in_word(c) || matches!(c, '-' | '.' | '~' | '>')
}

/// The length of the separators `text` starts with: `/`, `\/` as JSON writes it, or `%2F`.
fn separators(text: &str) -> usize {
    let mut at = 0;
    loop {
        let rest = &text[at..];
        at += if rest.starts_with('/') {
            1
        } else if rest.starts_with("\\/") {
            2
        } else if rest
            .get(..3)
            .is_some_and(|code| code.eq_ignore_ascii_case("%2F"))
        {
            3
        } else {
            return at;
        };
    }
}

struct Part<'a> {
    name: &'a str,
    /// Where it ends in the text.
    end: usize,
}

/// The first folder names of the path `text` starts with. A device's folder is fewer deep.
fn parts(text: &str) -> Vec<Part<'_>> {
    const MOST: usize = 16;
    let mut parts = Vec::new();
    let mut at = 0;
    while parts.len() < MOST {
        let start = at + separators(&text[at..]);
        if start == at {
            break;
        }
        let rest = &text[start..];
        let length = rest
            .char_indices()
            .find(|(at, c)| {
                c.is_whitespace()
                    || c.is_control()
                    || matches!(
                        c,
                        '\\' | '"'
                            | '\''
                            | '<'
                            | '>'
                            | '|'
                            | ','
                            | ';'
                            | ':'
                            | '('
                            | ')'
                            | '['
                            | ']'
                            | '{'
                            | '}'
                    )
                    || separators(&rest[*at..]) > 0
            })
            .map_or(rest.len(), |(at, _)| at);
        if length == 0 {
            break;
        }
        at = start + length;
        parts.push(Part {
            name: &rest[..length],
            end: at,
        });
    }
    parts
}

/// The same folder has several paths: `/private/tmp` is `/tmp`, and `/System/Volumes/Data/Users`
/// is `/Users`.
fn without_firmlink<'p, 'a>(parts: &'p [Part<'a>]) -> &'p [Part<'a>] {
    let starts = |parts: &[Part<'_>], names: &[&str]| {
        parts.len() > names.len()
            && names
                .iter()
                .zip(parts)
                .all(|(name, part)| part.name.eq_ignore_ascii_case(name))
    };
    let mut parts = parts;
    if starts(parts, &["System", "Volumes", "Data"]) {
        parts = &parts[3..];
    }
    if starts(parts, &["private"]) {
        parts = &parts[1..];
    }
    parts
}

fn is_device_id(name: &str) -> bool {
    name.len() == 36
        && name.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const DEVICE: &str = "00000000-0000-0000-0000-00000000A001";

    fn mac() -> MacNames {
        MacNames::new(
            "/Users/someone",
            Some("/var/folders/zz/abc123/T/"),
            Some("Test-Mac.local"),
        )
    }

    fn shows(text: &str, expected: &str) {
        assert_eq!(mac().hide(text), expected, "{text}");
    }

    #[test]
    fn folders_of_the_mac_get_a_plain_name() {
        shows(
            &format!(
                "Loading /Users/someone/Library/Developer/CoreSimulator/Devices/{DEVICE}/data/Containers/Data/Application/x/Documents/notes.db"
            ),
            "Loading <device>/data/Containers/Data/Application/x/Documents/notes.db",
        );
        shows(
            "open(\"/Users/someone/code/lakeside/main.swift:12\")",
            "open(\"~/code/lakeside/main.swift:12\")",
        );
        shows("cwd=/Users/someone", "cwd=~");
        shows("cwd=/Users/someone/", "cwd=~/");
        shows(
            "wrote /private/var/folders/zz/abc123/T/a.png",
            "wrote <tmp>/a.png",
        );
        shows("wrote /var/folders/q1/other/C/a.png", "wrote <tmp>/a.png");
        shows(
            "wrote /private/tmp/a.png and /tmp/b",
            "wrote <tmp>/a.png and <tmp>/b",
        );
        shows("/System/Volumes/Data/Users/someone/x", "~/x");
        shows("/private/var/tmp/x", "<tmp>/x");
    }

    #[test]
    fn a_path_is_found_however_it_is_written() {
        shows("file:///Users/someone/a.txt", "file:~/a.txt");
        shows(
            r#"{"path":"\/Users\/someone\/a.txt"}"#,
            r#"{"path":"~\/a.txt"}"#,
        );
        shows(
            "url=file%3A%2F%2F%2FUsers%2Fsomeone%2Fa",
            "url=file%3A~%2Fa",
        );
        shows("/users/SOMEONE/a", "~/a");
        shows("/Volumes/Data/Users/someone/a", "/Volumes/Data~/a");
        // Another account of the same Mac.
        shows("/Users/another/a", "~/a");
    }

    #[test]
    fn addresses_and_paths_of_the_device_stay() {
        for text in [
            "GET https://example.com/users/42 200",
            "GET https://example.com/tmp/42 200",
            "/data/local/tmp/shot.png",
            "/data/user/0/com.example.lakeside/files",
            "/Users/Shared/x",
            "com.someone.lakeside launched",
            "someone_else and someones",
            "3/4 done, 50%",
            "é/ü ~ <none>",
        ] {
            shows(text, text);
        }
    }

    #[test]
    fn the_account_and_the_computer_are_not_named() {
        shows("login by someone.", "login by <user>.");
        shows("someone@Test-Mac.local: ok", "<user>@<mac>: ok");
        shows("host=test-mac", "host=<mac>");
        shows("Someone's Mac", "<user>'s Mac");
    }

    #[test]
    fn a_home_outside_users_or_with_a_space_is_hidden_too() {
        let elsewhere = MacNames::new("/Volumes/Work/homes/builder", None, None);
        assert_eq!(elsewhere.hide("/Volumes/Work/homes/builder/x"), "~/x");
        let worker = MacNames::new("/srv/state/AgentFiles", None, None).and_home("/home/ci");
        assert_eq!(
            worker.hide("/srv/state/AgentFiles/a, /home/ci/b and ci"),
            "~/a, ~/b and ci"
        );
        let spaced = MacNames::new("/Volumes/My Disk/builder", None, None);
        assert_eq!(spaced.hide("at /Volumes/My Disk/builder/x"), "at ~/x");
        // Nothing known: the general folders are still hidden, and nothing panics.
        let nothing = MacNames::new("", None, Some(""));
        assert_eq!(nothing.hide("/Users/someone/x /"), "~/x /");
    }

    #[test]
    fn every_text_of_a_value_is_read() {
        let mut value = json!({
            "/Users/someone/key": ["/tmp/a", 1, null, {"b": "/Users/someone"}],
        });
        mac().hide_in(&mut value);
        assert_eq!(value, json!({"~/key": ["<tmp>/a", 1, null, {"b": "~"}]}));
    }
}
