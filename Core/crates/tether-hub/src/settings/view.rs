//! Every setting of the running hub: the value in force, where it came from, and whether a
//! change waits for a restart.
//!
//! The answer leaves the hub's computer, so nothing in it may be a secret or say where files
//! are. A setting that is a path or a program is only `set` or `not set`, and so is each variable
//! and file of [`OTHERS`] unless it is a plain number.

use std::io::{self, Write};
use std::path::Path;

use serde_json::{Value, json};

use super::{Apply, Form, Live, Setting, Source, TABLE};

const SET: &str = "set";
const NOT_SET: &str = "not set";

/// What the hub takes besides [`TABLE`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A variable whose value is never shown.
    Variable,
    /// A variable that is a number, with its default.
    Number(u64),
    /// A private file in the state folder, by whether the hub reads it while it runs.
    File(Apply),
}

/// Every other variable the hub reads and every other file its operator writes. A test looks for
/// variables in the code that are missing here.
const OTHERS: &[(&str, Kind)] = &[
    ("TETHER_HUB_ADMIN_EMAIL", Kind::Variable),
    ("TETHER_HUB_ADMIN_PASSWORD", Kind::Variable),
    ("TETHER_HUB_REQUIRE_DEVICE_POOLS", Kind::Variable),
    ("TETHER_HUB_SMTP_CONFIG", Kind::Variable),
    ("TETHER_HUB_SMTP_HOST", Kind::Variable),
    ("TETHER_HUB_SMTP_FROM", Kind::Variable),
    ("TETHER_HUB_SMTP_PORT", Kind::Variable),
    ("TETHER_HUB_SMTP_SECURE", Kind::Variable),
    ("TETHER_HUB_SMTP_USER", Kind::Variable),
    ("TETHER_HUB_SMTP_PASSWORD_FILE", Kind::Variable),
    ("TETHER_HUB_SMTP_CA_FILE", Kind::Variable),
    // Refused at start; listed so that whoever set them sees it.
    ("TETHER_HUB_SMTP_PASSWORD", Kind::Variable),
    ("TETHER_HUB_SMTP_PASS", Kind::Variable),
    ("TETHER_MAX_BUILD_BYTES", Kind::Number(500 * MIB)),
    ("TETHER_MAX_COMMENT_BYTES", Kind::Number(5 * MIB)),
    ("TETHER_MAX_RECORDING_BYTES", Kind::Number(2048 * MIB)),
    ("TETHER_BUILD_TTL_DAYS", Kind::Number(7)),
    ("access.json", Kind::File(Apply::Restart)),
    ("alerts.json", Kind::File(Apply::Live)),
    ("device-pools.json", Kind::File(Apply::Live)),
    ("launch-defaults.json", Kind::File(Apply::Live)),
    ("review-hooks.json", Kind::File(Apply::Restart)),
    ("sign-in-proxy.json", Kind::File(Apply::Live)),
];

const MIB: u64 = 1024 * 1024;

/// Why a setting cannot be changed on the fleet page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Closed {
    /// Only the hub's own computer may change it.
    LocalOnly,
    /// The hub reads it when it starts.
    Restart,
    /// An option or a variable gives it, and what the file says does not count.
    Pinned(Source),
}

impl Closed {
    fn word(self) -> &'static str {
        match self {
            Self::LocalOnly => "local_only",
            Self::Restart => "restart",
            Self::Pinned(_) => "pinned",
        }
    }
}

impl Live {
    /// Why `setting` cannot be changed on the fleet page now. None when it can.
    pub(crate) fn closed(&self, setting: &Setting) -> Option<Closed> {
        if setting.local_only {
            Some(Closed::LocalOnly)
        } else if self.variables.contains(setting.key) {
            Some(Closed::Pinned(Source::Variable))
        } else if self.pinned.contains_key(setting.key) {
            Some(Closed::Pinned(Source::Option))
        } else if setting.apply == Apply::Restart {
            Some(Closed::Restart)
        } else if setting.off_only
            && (self.limits.shown().get(setting.key))
                .map_or(setting.default, String::as_str)
                .eq_ignore_ascii_case("off")
        {
            // It can be turned off there and not on again.
            Some(Closed::LocalOnly)
        } else {
            None
        }
    }

    /// Every setting as it is in force. `variable` reads the hub's environment, and `folder` is
    /// its state folder.
    pub(crate) fn view(
        &self,
        variable: impl Fn(&str) -> Option<std::ffi::OsString>,
        folder: &Path,
    ) -> Value {
        let limits = self.limits.shown();
        let mut settings: Vec<Value> = (TABLE.iter())
            .map(|setting| {
                let (given, source) =
                    match (self.pinned.get(setting.key), self.file.get(setting.key)) {
                        (Some(text), _) if self.variables.contains(setting.key) => {
                            (Some(text), Source::Variable)
                        }
                        (Some(text), _) => (Some(text), Source::Option),
                        (None, Some(text)) => (Some(text), Source::File),
                        (None, None) => (None, Source::Default),
                    };
                let value = if setting.path {
                    if given.is_some() { SET } else { NOT_SET }
                } else {
                    // The limits as they are applied, else the text that was given.
                    (limits.get(setting.key).or(given)).map_or(setting.default, String::as_str)
                };
                let mut row = json!({
                    "key": setting.key, "value": value, "source": source.word(),
                    "applies": setting.apply.word(),
                    "restart_needed": self.waiting.iter().any(|key| key == setting.key),
                    "kind": setting.form.word(),
                    "choices": choices(setting),
                    "default": setting.default,
                    "about": setting.help,
                    "editable": self.closed(setting).map_or(json!(true), |why| json!(why.word())),
                });
                if let Form::Count(least, most)
                | Form::Span(least, most)
                | Form::Days(least, most)
                | Form::Size(least, most) = setting.form
                {
                    row["least"] = least.into();
                    row["most"] = most.into();
                }
                row
            })
            .collect();
        settings.extend(OTHERS.iter().map(|(key, kind)| {
            let (value, source, apply) = match kind {
                Kind::Variable => match variable(key) {
                    Some(_) => (SET.to_owned(), Source::Variable, Apply::Restart),
                    None => (NOT_SET.to_owned(), Source::Default, Apply::Restart),
                },
                // Read the way the hub reads them: what is no number counts as absent.
                Kind::Number(default) => {
                    let given = variable(key)
                        .and_then(|text| text.to_str()?.parse::<u64>().ok())
                        .filter(|number| *number > 0);
                    match given {
                        Some(number) => (number.to_string(), Source::Variable, Apply::Restart),
                        None => (default.to_string(), Source::Default, Apply::Restart),
                    }
                }
                Kind::File(apply) => match folder.join(key).symlink_metadata() {
                    Ok(_) => (SET.to_owned(), Source::File, *apply),
                    Err(_) => (NOT_SET.to_owned(), Source::Default, *apply),
                },
            };
            json!({
                "key": key, "value": value, "source": source.word(), "applies": apply.word(),
                "restart_needed": false, "editable": Closed::LocalOnly.word(),
            })
        }));
        // A file that is refused leaves the values above in force.
        let mut view = json!({"settings": settings, "file_refused": self.failing()});
        if let Some(fault) = &self.failing {
            view["fault"] = super::without_folder(folder, fault).into();
        }
        view
    }
}

/// The words that can be chosen: for a switch both, or only `off` where that is all that can be
/// done from another computer.
fn choices(setting: &Setting) -> Vec<&'static str> {
    match setting.form {
        Form::Flag if setting.off_only => vec!["off"],
        Form::Flag => vec!["on", "off"],
        _ => setting.words.to_vec(),
    }
}

/// The view as text.
pub(crate) fn write_view(view: &Value, out: &mut impl Write) -> io::Result<()> {
    let mut rows = vec![["SETTING", "VALUE", "FROM", "A CHANGE APPLIES"].map(str::to_owned)];
    for setting in view["settings"].as_array().into_iter().flatten() {
        let text = |name: &str| setting[name].as_str().unwrap_or("-").to_owned();
        let applies = match (setting["applies"].as_str(), &setting["restart_needed"]) {
            (_, Value::Bool(true)) => "one waits for a restart",
            (Some("live"), _) => "at once",
            _ => "after a restart",
        };
        rows.push([
            text("key"),
            text("value"),
            text("source"),
            applies.to_owned(),
        ]);
    }
    crate::status::write_rows(&rows, "", out)?;
    if view["file_refused"] == true {
        writeln!(
            out,
            "\nThe hub refuses settings.json as it is now and keeps the values above. {}",
            view["fault"].as_str().unwrap_or("Its log says why.")
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::{Applied, Followed, Limits};
    use super::*;
    use crate::store::StateDir;

    fn entry<'a>(view: &'a Value, key: &str) -> &'a Value {
        (view["settings"].as_array().unwrap().iter())
            .find(|setting| setting["key"] == key)
            .unwrap_or_else(|| panic!("{key} is missing"))
    }

    /// Whether a setting is called like something that must not be shown.
    fn called_like_a_secret(key: &str) -> bool {
        let key = key.to_lowercase();
        [
            "secret",
            "password",
            "pass",
            "token",
            "credential",
            "key",
            "auth",
            "user",
            "email",
        ]
        .iter()
        .any(|word| key.contains(word))
    }

    /// Settings called like a secret that are none, each with all it can say.
    const HARMLESS: &[(&str, &[&str])] = &[("admin-tokens", &["on", "off"])];

    #[test]
    fn every_setting_is_listed_and_none_that_is_called_like_a_secret_is_printed() {
        const CANARY: &str = "/Users/someone/hunter2";
        let folder = tempfile::tempdir().unwrap();
        for (key, kind) in OTHERS {
            if let Kind::File(_) = kind {
                std::fs::write(folder.path().join(key), CANARY).unwrap();
            }
        }
        // Everything that can be given is given, by an option, by a variable and in the file.
        let all = || TABLE.iter().map(|setting| (setting.key, CANARY.to_owned()));
        for (pinned, variables, file, source) in [
            (
                all().collect(),
                BTreeSet::new(),
                Default::default(),
                "option",
            ),
            (
                all().collect(),
                TABLE.iter().map(|setting| setting.key).collect(),
                Default::default(),
                "variable",
            ),
            (Default::default(), BTreeSet::new(), all().collect(), "file"),
        ] {
            let live = Live::new(Applied {
                pinned,
                variables,
                file,
                ..Applied::default()
            });
            let view = live.view(|_| Some(CANARY.into()), folder.path());
            for setting in TABLE {
                let shown = entry(&view, setting.key);
                assert_eq!(shown["source"], source, "{}", setting.key);
                assert_eq!(shown["applies"], setting.apply.word(), "{}", setting.key);
                if let Some((_, values)) = HARMLESS.iter().find(|(key, _)| *key == setting.key) {
                    // It cannot be given anything else.
                    assert!((setting.check)(CANARY, setting.key).is_err());
                    for value in *values {
                        (setting.check)(value, setting.key).unwrap();
                    }
                } else if setting.path || called_like_a_secret(setting.key) {
                    assert_eq!(shown["value"], SET, "{} is printed", setting.key);
                }
            }
            for (key, kind) in OTHERS {
                let shown = entry(&view, key);
                match kind {
                    Kind::Number(default) => {
                        assert_eq!(shown["value"], default.to_string(), "{key}");
                        assert!(!called_like_a_secret(key), "{key}");
                    }
                    _ => assert_eq!(shown["value"], SET, "{key} is printed"),
                }
            }
            assert_eq!(
                view["settings"].as_array().unwrap().len(),
                TABLE.len() + OTHERS.len()
            );
            // The same holds for the text people read.
            let mut out = Vec::new();
            write_view(&view, &mut out).unwrap();
            let text = String::from_utf8(out).unwrap();
            for key in (TABLE.iter().map(|setting| setting.key)).chain(OTHERS.iter().map(|o| o.0)) {
                let line = text
                    .lines()
                    .find(|line| line.split_whitespace().next() == Some(key))
                    .unwrap_or_else(|| panic!("{key} is missing"));
                let harmless = HARMLESS.iter().any(|(harmless, _)| *harmless == key);
                if called_like_a_secret(key) && !harmless {
                    assert!(!line.contains(CANARY), "{line}");
                }
            }
        }
    }

    #[test]
    fn no_variable_the_hub_reads_is_forgotten() {
        fn walk(folder: &Path, found: &mut BTreeSet<String>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    // Tests give apps variables of these names on purpose.
                    if !path.ends_with("tests") {
                        walk(&path, found);
                    }
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for start in ["\"TETHER_HUB_", "\"TETHER_MAX_", "\"TETHER_BUILD_"] {
                        for (at, _) in text.match_indices(start) {
                            let rest = &text[at + 1..];
                            let name: String = (rest.chars())
                                .take_while(|c| c.is_ascii_uppercase() || *c == '_')
                                .collect();
                            // A name that is put together, such as `TETHER_HUB_{…}`, is none, and
                            // neither is a prefix, such as the ones above.
                            if rest[name.len()..].starts_with('"') && !name.ends_with('_') {
                                found.insert(name);
                            }
                        }
                    }
                }
            }
        }
        let mut found = BTreeSet::new();
        walk(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(found.contains("TETHER_HUB_LISTEN"), "{found:?}");
        for name in &found {
            assert!(
                TABLE
                    .iter()
                    .any(|setting| setting.variable == Some(name.as_str()))
                    || OTHERS.iter().any(|(key, _)| *key == name.as_str()),
                "{name} is read by the hub and missing in `settings`"
            );
        }
    }

    #[test]
    fn shows_where_a_value_comes_from_and_what_waits_for_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let state = StateDir::open(folder.path()).unwrap();
        let mut live = Live::new(Applied {
            limits: Limits {
                lease_max: 7200,
                ..Limits::default()
            },
            pinned: [
                ("lease-max", "120m".to_owned()),
                ("event-days", "10".to_owned()),
            ]
            .into(),
            variables: ["event-days"].into(),
            file: [("load-limit", "70".to_owned())].into(),
            ..Applied::default()
        });
        live.mark(folder.path());
        let none = |_: &str| None;
        let view = live.view(none, folder.path());
        assert_eq!(
            *entry(&view, "lease-max"),
            json!({"key": "lease-max", "value": "2h", "source": "option", "applies": "live",
                   "restart_needed": false, "kind": "span", "choices": [], "default": "1h",
                   "least": 60, "most": 43200, "editable": "pinned",
                   "about": "The longest a booking may last, renewals included, 1m to 12h; a Mac's max_lease_seconds still lowers it."})
        );
        for (key, editable, choices) in [
            ("queue-per-mac", json!(true), json!([])),
            ("devices-per-account", json!(true), json!(["off"])),
            ("ios-devices-per-account", json!(true), json!(["off"])),
            ("android-devices-per-account", json!(true), json!(["off"])),
            ("routing", json!(true), json!(["list", "warm"])),
            ("agents-only-macs", json!(true), json!(["on", "off"])),
            ("cli-logins", json!(true), json!(["off"])),
            // It is off, and is turned on at the hub only.
            ("admin-tokens", json!("local_only"), json!(["off"])),
            ("load-limit", json!("restart"), json!(["off"])),
            ("event-days", json!("pinned"), json!([])),
            ("listen", json!("local_only"), json!([])),
            ("admission-command", json!("local_only"), json!(["off"])),
        ] {
            let shown = entry(&view, key);
            assert_eq!(
                (&shown["editable"], &shown["choices"]),
                (&editable, &choices),
                "{key}"
            );
        }
        assert_eq!(entry(&view, "alerts.json")["editable"], "local_only");
        assert_eq!(view["fault"], Value::Null);
        assert_eq!(entry(&view, "event-days")["source"], "variable");
        assert_eq!(entry(&view, "load-limit")["value"], "70");
        assert_eq!(entry(&view, "queue-per-mac")["value"], "32");
        assert_eq!(entry(&view, "queue-per-mac")["source"], "default");
        assert_eq!(entry(&view, "alerts.json")["value"], NOT_SET);
        assert_eq!(entry(&view, "TETHER_HUB_SMTP_USER")["value"], NOT_SET);

        super::super::update(&state, |values| {
            values.insert("load-limit".into(), "60".into());
            values.insert("queue-per-mac".into(), "8".into());
            Ok(())
        })
        .unwrap();
        assert!(matches!(
            live.follow(folder.path()),
            Followed::Applied { .. }
        ));
        let view = live.view(none, folder.path());
        let limit = entry(&view, "load-limit");
        assert_eq!(
            limit["value"], "70",
            "the value in force, not the one that waits"
        );
        assert_eq!(limit["restart_needed"], true);
        assert_eq!(entry(&view, "queue-per-mac")["value"], "8");
        assert_eq!(entry(&view, "queue-per-mac")["source"], "file");
        assert_eq!(view["file_refused"], false);

        // A file that cannot be used changes nothing that is in force.
        std::fs::write(super::super::path(folder.path()), "{").unwrap();
        assert!(matches!(live.follow(folder.path()), Followed::Refused(_)));
        let view = live.view(none, folder.path());
        assert_eq!(entry(&view, "queue-per-mac")["value"], "8");
        assert_eq!(view["file_refused"], true);
        let mut out = Vec::new();
        write_view(&view, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("one waits for a restart"), "{text}");
        assert!(text.contains("settings.json is not valid"), "{text}");
        assert!(
            view["fault"]
                .as_str()
                .unwrap()
                .starts_with("settings.json ")
        );
        assert!(!view.to_string().contains(folder.path().to_str().unwrap()));
        assert!(!text.contains(folder.path().to_str().unwrap()), "{text}");
    }
}
