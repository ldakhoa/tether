//! The hub's launch defaults: `launch-defaults.json` in the state folder names, for each app, the
//! launch arguments and environment variables that a launch of it on a held device gets without
//! asking, such as the address of a staging server.
//!
//! What the caller gives wins, name by name. Values go into the request to the Mac and nowhere
//! else: everything said about a launch, and everything `list` prints, is names.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use tether_hub_link::launch_defaults::{self as shared, MAX_FILE, MAX_VARIABLES, NOTE};
use tether_hub_link::operator_file::{self, Refused};

use crate::command::LaunchDefaultsOperation;
use crate::store::{Stamp, stamp};

/// The file's name in the state folder.
pub const FILE: &str = "launch-defaults.json";

/// How a refusal of the file's shape shows the format.
const EXAMPLE: &str =
    r#"{"com.example.Notes": {"environment": {"APP_SERVER": "https://staging.example.com"}}}"#;

/// What the file gives, with the values read from the hub's environment.
#[derive(Default, PartialEq)]
pub(crate) struct Defaults {
    apps: BTreeMap<String, App>,
}

#[derive(PartialEq)]
struct App {
    arguments: Map<String, Value>,
    /// Written in the file, and read from the hub's environment.
    environment: Map<String, Value>,
    /// Of those read from the environment, the app's name and the hub's.
    sources: BTreeMap<String, String>,
}

/// A variable `environment_from` names that the environment it was checked in lacks.
pub(crate) struct Missing {
    pub app: String,
    pub name: String,
    pub source: String,
}

/// The names a launch takes on a device of the hub.
fn fleet_variables(environment: &Map<String, Value>) -> bool {
    environment.is_empty()
        || tether_hub_link::agent::launch_variables(&Map::from_iter([
            ("environment".to_owned(), Value::Object(environment.clone())),
            ("terminate_running".to_owned(), Value::Bool(true)),
        ]))
}

fn contents(folder: &Path) -> Result<Option<Vec<u8>>, String> {
    let path = std::path::absolute(folder.join(FILE))
        .map_err(|error| format!("Cannot find {FILE}: {error}."))?;
    match path.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Cannot read {FILE}: {error}.")),
        Ok(_) => {}
    }
    operator_file::read(&path, true, MAX_FILE)
        .map(Some)
        .map_err(|refused| {
            let wrong = match refused {
                Refused::Unreadable => "cannot be read",
                Refused::Kind => "must be a plain file of at most 64 KiB, not a link",
                Refused::Owner => "belongs to another account",
                Refused::Open => "must be closed to other accounts (chmod 600)",
            };
            format!("{FILE} {wrong}.")
        })
}

/// Reads and checks the file in `folder`, with `lookup` for the variables of `environment_from`.
/// No file is no defaults. A variable `lookup` does not have is returned beside them.
pub(crate) fn load(
    folder: &Path,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<(Defaults, Vec<Missing>), String> {
    match listed(folder)? {
        Some(listed) => parse(listed, lookup),
        None => Ok((Defaults::default(), Vec::new())),
    }
}

/// What the file in `folder` lists, as it is written there. Its values are secrets.
pub(crate) fn listed(folder: &Path) -> Result<Option<Value>, String> {
    let Some(bytes) = contents(folder)? else {
        return Ok(None);
    };
    // The parser's place in the file, never what it found there.
    let listed = serde_json::from_slice::<Value>(&bytes).map_err(|error| {
        format!(
            "{FILE} is not valid JSON at line {}, column {}.",
            error.line(),
            error.column()
        )
    })?;
    Ok(Some(listed))
}

/// Checks what a file lists.
fn parse(
    listed: Value,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<(Defaults, Vec<Missing>), String> {
    let mut missing = Vec::new();
    let listed = shared::parse(listed, EXAMPLE, |source| {
        // Every TETHER_ variable is the hub's or the Mac's own, and the secrets the
        // configuration guide names are among them.
        (source.starts_with("TETHER_"))
            .then_some("is one of Tether's own variables, which no app is given")
    })
    .map_err(|error| format!("{FILE}: {error}"))?;
    let unfit = |id: &str| {
        format!(
            "{FILE}: {id}: a device of the hub takes variables named APP_ or QA_ followed by \
             capitals, digits or underscores, with values up to 4096 bytes"
        )
    };
    let mut apps = BTreeMap::new();
    for (id, app) in listed {
        let mut environment = app.environment;
        // Names are checked with a stand-in, so that a missing value does not hide a bad name.
        let mut named = environment.clone();
        for (name, _) in &app.environment_from {
            named.insert(name.clone(), Value::String("x".into()));
        }
        if !fleet_variables(&named) {
            return Err(unfit(&id));
        }
        let mut sources = BTreeMap::new();
        for (name, source) in app.environment_from {
            match lookup(&source).filter(|value| !value.is_empty()) {
                Some(value) => {
                    environment.insert(name.clone(), Value::String(value));
                }
                None => missing.push(Missing {
                    app: id.clone(),
                    name: name.clone(),
                    source: source.clone(),
                }),
            }
            sources.insert(name, source);
        }
        if !fleet_variables(&environment) {
            return Err(unfit(&id));
        }
        apps.insert(
            id,
            App {
                arguments: app.arguments,
                environment,
                sources,
            },
        );
    }
    Ok((Defaults { apps }, missing))
}

/// What the running hub takes: every variable must be there.
pub(crate) fn read(
    folder: &Path,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<Defaults, String> {
    whole(load(folder, lookup)?)
}

/// Whether the running hub would take a file that lists `listed`.
pub(crate) fn check(
    listed: Value,
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<Defaults, String> {
    if serde_json::to_vec_pretty(&listed).map_or(0, |bytes| bytes.len() as u64) > MAX_FILE {
        return Err(format!("{FILE} must be a plain file of at most 64 KiB."));
    }
    whole(parse(listed, lookup)?)
}

fn whole((defaults, missing): (Defaults, Vec<Missing>)) -> Result<Defaults, String> {
    match missing.first() {
        None => Ok(defaults),
        Some(Missing { app, name, source }) => Err(format!(
            "{FILE}: {app}: {name} is read from {source} in the hub's environment, which is \
             missing or empty"
        )),
    }
}

/// What the defaults did to one launch.
#[derive(Debug, PartialEq)]
pub(crate) struct Added {
    app: String,
    arguments: Vec<String>,
    variables: Vec<String>,
    /// Variables a device that takes none went without.
    left_out: Vec<String>,
}

impl Added {
    /// Whether the request to the Mac holds something the caller did not send.
    pub(crate) fn changed(&self) -> bool {
        !self.arguments.is_empty() || !self.variables.is_empty()
    }

    /// What the answer of a launch that ran begins with, in place of the Mac's own text.
    pub(crate) fn launched(&self) -> String {
        format!("Launched {}.", self.app)
    }

    fn names(&self) -> String {
        let mut parts = Vec::new();
        if !self.arguments.is_empty() {
            parts.push(format!("arguments {}", self.arguments.join(", ")));
        }
        if !self.variables.is_empty() {
            parts.push(format!("variables {}", self.variables.join(", ")));
        }
        if parts.is_empty() {
            "none added".to_owned()
        } else {
            parts.join("; ")
        }
    }

    /// What the answer of a launch that ran says.
    pub(crate) fn note(&self) -> String {
        let mut note = format!("{NOTE}: {}.", self.names());
        if !self.left_out.is_empty() {
            note.push_str(&format!(
                " {} started without {}: launch variables work on an iOS simulator only.",
                self.app,
                self.left_out.join(", ")
            ));
        }
        note
    }

    /// What the answer of a launch the Mac refused says, if the hub had a part in it.
    pub(crate) fn refused_note(&self) -> Option<String> {
        self.changed()
            .then(|| format!("{NOTE} were part of this launch: {}.", self.names()))
    }
}

impl Defaults {
    /// Adds to the arguments of a `launch_app` what its app has a default for and the caller
    /// did not give. `variables` says whether the device takes launch variables. A list of
    /// arguments is the caller's whole answer. `Err` is a refusal of the launch.
    pub(crate) fn add(
        &self,
        launch: &mut Map<String, Value>,
        variables: bool,
    ) -> Result<Option<Added>, String> {
        let Some((id, app)) = launch
            .get("bundle_id")
            .and_then(Value::as_str)
            .and_then(|id| self.apps.get_key_value(id))
        else {
            return Ok(None);
        };
        // The names of `defaults` that the caller's object under `key` leaves open. A value
        // that is not an object goes to the Mac as it is, which refuses it or takes it whole.
        let open = |key: &str, defaults: &Map<String, Value>| -> Vec<(String, Value)> {
            let own = match launch.get(key) {
                None => None,
                Some(Value::Object(own)) => Some(own),
                Some(_) => return Vec::new(),
            };
            defaults
                .iter()
                .filter(|(name, _)| own.is_none_or(|own| !own.contains_key(*name)))
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect()
        };
        let arguments = open("arguments", &app.arguments);
        let mut environment = open("environment", &app.environment);
        let mut left_out = Vec::new();
        if !variables {
            left_out = environment.drain(..).map(|(name, _)| name).collect();
        }
        let added = Added {
            app: id.clone(),
            arguments: arguments.iter().map(|(name, _)| name.clone()).collect(),
            variables: environment.iter().map(|(name, _)| name.clone()).collect(),
            left_out,
        };
        if !added.changed() {
            return Ok((!added.left_out.is_empty()).then_some(added));
        }
        if launch.get("terminate_running") == Some(&Value::Bool(false)) {
            return Err(format!(
                "This launch sets terminate_running to false, so the hub's launch defaults for \
                 {id} would never reach an app that is running. Leave terminate_running out. No \
                 app was launched."
            ));
        }
        for (key, fields) in [("arguments", arguments), ("environment", environment)] {
            if fields.is_empty() {
                continue;
            }
            if let Some(object) = launch
                .entry(key)
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
            {
                object.extend(fields);
            }
        }
        let count = launch
            .get("environment")
            .and_then(Value::as_object)
            .map_or(0, Map::len);
        if count > MAX_VARIABLES {
            return Err(format!(
                "A launch takes at most {MAX_VARIABLES} variables, and this one has {count} \
                 with the hub's launch defaults for {id}. No app was launched."
            ));
        }
        launch.insert("terminate_running".into(), Value::Bool(true));
        Ok(Some(added))
    }

    /// Whether `app` has an entry that gives a launch something.
    pub(crate) fn lists(&self, app: &str) -> bool {
        self.apps.get(app).is_some_and(|app| {
            !app.arguments.is_empty() || !app.environment.is_empty() || !app.sources.is_empty()
        })
    }

    /// The apps and the names each gets: what `GET /api/v1/launch-defaults` answers.
    pub(crate) fn names(&self) -> Value {
        let items: Vec<Value> = self
            .apps
            .iter()
            .map(|(id, app)| {
                json!({
                    "app": id,
                    "arguments": app.arguments.keys().collect::<Vec<_>>(),
                    "environment": (app.environment.keys())
                        .chain(app.sources.keys().filter(|name| !app.environment.contains_key(*name)))
                        .collect::<Vec<_>>(),
                })
            })
            .collect();
        json!({ "items": items })
    }

    /// What the fleet page shows an administrator: the names, and apart from the others those
    /// whose values the hub reads from its own environment. Never a value, nor where one is.
    pub(crate) fn page(&self) -> Vec<Value> {
        (self.apps.iter())
            .map(|(id, app)| {
                let written = (app.environment.keys())
                    .filter(|name| !app.sources.contains_key(*name))
                    .collect::<Vec<_>>();
                json!({
                    "app": id, "arguments": app.arguments.keys().collect::<Vec<_>>(),
                    "variables": written, "from_hub": app.sources.keys().collect::<Vec<_>>(),
                })
            })
            .collect()
    }

    /// What `launch-defaults list` prints: a line for each app, without values.
    pub(crate) fn lines(&self) -> Vec<String> {
        self.apps
            .iter()
            .map(|(id, app)| {
                let mut parts = Vec::new();
                if !app.arguments.is_empty() {
                    let names: Vec<&str> = app.arguments.keys().map(String::as_str).collect();
                    parts.push(format!("arguments {}", names.join(", ")));
                }
                let written: Vec<&str> = (app.environment.keys())
                    .filter(|name| !app.sources.contains_key(*name))
                    .map(String::as_str)
                    .collect();
                if !written.is_empty() {
                    parts.push(format!("variables {}", written.join(", ")));
                }
                if !app.sources.is_empty() {
                    let names: Vec<String> = (app.sources.iter())
                        .map(|(name, source)| format!("{name} from {source}"))
                        .collect();
                    parts.push(format!("from the environment {}", names.join(", ")));
                }
                if parts.is_empty() {
                    parts.push("nothing".to_owned());
                }
                format!("{id}: {}", parts.join("; "))
            })
            .collect()
    }
}

/// `launch-defaults check|list`. A variable of `environment_from` that this command does not
/// have is a note and no failure: the hub's service has an environment of its own.
pub(crate) fn command(
    operation: LaunchDefaultsOperation,
    folder: &Path,
    out: &mut impl io::Write,
) -> Result<(), String> {
    let (defaults, missing) = load(folder, |name| std::env::var(name).ok())?;
    let written = |error: io::Error| error.to_string();
    let present = stamp(&folder.join(FILE)).is_some();
    match operation {
        LaunchDefaultsOperation::List if !defaults.apps.is_empty() => {
            for line in defaults.lines() {
                writeln!(out, "{line}").map_err(written)?;
            }
        }
        LaunchDefaultsOperation::Check if present => {
            let count = defaults.apps.len();
            let apps = if count == 1 { "app" } else { "apps" };
            writeln!(out, "{FILE} is valid: {count} {apps}.").map_err(written)?;
        }
        _ => writeln!(
            out,
            "No launch defaults: a launch gets what its caller gives."
        )
        .map_err(written)?,
    }
    if operation == LaunchDefaultsOperation::Check {
        for Missing { app, name, source } in missing {
            writeln!(
                out,
                "Note: {app}: {name} is read from {source}, which is not set here. The hub needs \
                 it in its own environment and refuses the file without it."
            )
            .map_err(written)?;
        }
    }
    Ok(())
}

/// The defaults in force, following the file.
#[derive(Default)]
pub(crate) struct Live {
    current: Arc<Defaults>,
    seen: Option<Stamp>,
    /// Why the file is refused, while it is.
    failing: Option<String>,
}

/// What a look at the file found.
pub(crate) enum Followed {
    /// Nothing to tell.
    Same,
    /// Other defaults are in force, or a refused file can be used again.
    Applied,
    /// The changed file is refused and the last good one stays. Told once for each reason.
    Refused(String),
}

impl Live {
    /// Reads the file a hub starts with. A file it cannot use stops the start: a launch must
    /// not reach another server because of a typing mistake.
    pub(crate) fn start(
        folder: &Path,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let seen = stamp(&folder.join(FILE));
        Ok(Self {
            current: Arc::new(read(folder, lookup)?),
            seen: Some(seen),
            failing: None,
        })
    }

    pub(crate) fn current(&self) -> Arc<Defaults> {
        self.current.clone()
    }

    /// Reads the file again if it changed.
    pub(crate) fn follow(
        &mut self,
        folder: &Path,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Followed {
        let now = stamp(&folder.join(FILE));
        if self.seen == Some(now) {
            return Followed::Same;
        }
        self.seen = Some(now);
        match read(folder, lookup) {
            Ok(defaults) => {
                let restored = self.failing.take().is_some();
                if !restored && *self.current == defaults {
                    return Followed::Same;
                }
                self.current = Arc::new(defaults);
                Followed::Applied
            }
            Err(message) if self.failing.as_ref() != Some(&message) => {
                self.failing = Some(message.clone());
                Followed::Refused(message)
            }
            Err(_) => Followed::Same,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const SECRET: &str = "made-up-secret-value";

    fn write(folder: &Path, text: &str) {
        let path = folder.join(FILE);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn environment(name: &str) -> Option<String> {
        (name == "STAGING_TOKEN").then(|| SECRET.to_owned())
    }

    fn defaults(folder: &Path) -> Defaults {
        write(
            folder,
            r#"{"com.example.notes": {"arguments": {"mode": "demo", "retries": 2},
                "environment": {"APP_REGION": "eu"},
                "environment_from": {"APP_TOKEN": "STAGING_TOKEN"}}}"#,
        );
        read(folder, environment).unwrap()
    }

    fn launch(fields: Value) -> Map<String, Value> {
        let mut launch = Map::from_iter([("bundle_id".to_owned(), json!("com.example.notes"))]);
        launch.extend(fields.as_object().cloned().unwrap());
        launch
    }

    #[test]
    fn the_callers_value_wins_name_by_name_and_only_listed_apps_get_anything() {
        let folder = tempfile::tempdir().unwrap();
        let defaults = defaults(folder.path());
        let mut plain = launch(json!({}));
        let added = defaults.add(&mut plain, true).unwrap().unwrap();
        assert_eq!(
            Value::Object(plain),
            json!({"bundle_id": "com.example.notes",
                "arguments": {"mode": "demo", "retries": 2},
                "environment": {"APP_REGION": "eu", "APP_TOKEN": SECRET},
                "terminate_running": true})
        );
        assert_eq!(
            added.note(),
            "Launch defaults from the hub: arguments mode, retries; variables APP_REGION, APP_TOKEN."
        );
        let mut own = launch(json!({"arguments": {"mode": "live"},
            "environment": {"APP_TOKEN": "mine"}, "terminate_running": true}));
        let added = defaults.add(&mut own, true).unwrap().unwrap();
        assert_eq!(own["arguments"], json!({"mode": "live", "retries": 2}));
        assert_eq!(
            own["environment"],
            json!({"APP_REGION": "eu", "APP_TOKEN": "mine"})
        );
        assert!(!added.note().contains("APP_TOKEN") && !added.note().contains("mine"));
        // A list of arguments is the caller's whole answer.
        let mut listed = launch(json!({"arguments": ["-mode", "live"]}));
        defaults.add(&mut listed, true).unwrap().unwrap();
        assert_eq!(listed["arguments"], json!(["-mode", "live"]));
        let mut other = Map::from_iter([("bundle_id".to_owned(), json!("com.example.other"))]);
        assert_eq!(defaults.add(&mut other, true).unwrap(), None);
        assert_eq!(other.len(), 1);
        // Everything given already: nothing is added, and a running app stays.
        let mut full = launch(json!({"arguments": {"mode": "a", "retries": 1},
            "environment": {"APP_REGION": "b", "APP_TOKEN": "c"}, "terminate_running": false}));
        assert_eq!(defaults.add(&mut full, true).unwrap(), None);
    }

    #[test]
    fn a_device_without_variables_gets_the_arguments_and_the_names_left_out() {
        let folder = tempfile::tempdir().unwrap();
        let mut android = launch(json!({}));
        let added = defaults(folder.path())
            .add(&mut android, false)
            .unwrap()
            .unwrap();
        assert!(!android.contains_key("environment"));
        assert_eq!(android["arguments"], json!({"mode": "demo", "retries": 2}));
        let note = added.note();
        assert!(
            note.contains("com.example.notes started without APP_REGION, APP_TOKEN"),
            "{note}"
        );
        assert!(!note.contains(SECRET) && !note.contains("eu."), "{note}");
    }

    #[test]
    fn a_launch_that_keeps_a_running_app_or_takes_too_many_variables_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let defaults = defaults(folder.path());
        let mut kept = launch(json!({"terminate_running": false}));
        let refusal = defaults.add(&mut kept, true).unwrap_err();
        assert!(
            refusal.contains("terminate_running") && !refusal.contains(SECRET),
            "{refusal}"
        );
        let own: Map<String, Value> = (0..31)
            .map(|index| (format!("APP_V{index}"), json!("x")))
            .collect();
        let mut many = launch(json!({"environment": own, "terminate_running": true}));
        let refusal = defaults.add(&mut many, true).unwrap_err();
        assert!(refusal.contains("has 33"), "{refusal}");
    }

    #[test]
    fn a_tether_variable_a_missing_one_and_a_name_no_device_takes_are_refused() {
        let folder = tempfile::tempdir().unwrap();
        for (file, wants) in [
            (
                r#"{"com.example.a": {"environment_from": {"APP_A": "TETHER_HUB_SMTP_PASSWORD"}}}"#,
                "TETHER_HUB_SMTP_PASSWORD",
            ),
            (
                r#"{"com.example.a": {"environment_from": {"APP_A": "TETHER_HUB_SMTP_PASSWORD"}}}"#,
                "own variables",
            ),
            (
                r#"{"com.example.a": {"environment_from": {"APP_A": "NOT_SET"}}}"#,
                "NOT_SET",
            ),
            (
                r#"{"com.example.a": {"environment": {"EDITOR": "x"}}}"#,
                "APP_ or QA_",
            ),
            (
                r#"{"com.example.a": {"environment_from": ["NOT_SET"]}}"#,
                "APP_ or QA_",
            ),
            (r#"{"com.example.a": "#, "line 1"),
        ] {
            write(folder.path(), file);
            let error = read(folder.path(), |_| None).map(|_| ()).unwrap_err();
            assert!(
                error.starts_with(FILE) && error.contains(wants),
                "{file}: {error}"
            );
        }
        write(folder.path(), "{}");
        std::fs::set_permissions(
            folder.path().join(FILE),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        let error = read(folder.path(), |_| None).map(|_| ()).unwrap_err();
        assert!(error.contains("chmod 600"), "{error}");
    }

    #[test]
    fn no_secret_the_configuration_guide_names_can_be_given_to_an_app() {
        let guide = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/fleet-configuration.md"),
        )
        .unwrap();
        let mut secrets = 0;
        for name in guide.split('`') {
            let variable = !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_');
            if variable
                && ["TOKEN", "PASSWORD", "SECRET", "_PASS"]
                    .iter()
                    .any(|word| name.contains(word))
            {
                assert!(
                    name.starts_with("TETHER_"),
                    "{name} would be given to an app"
                );
                secrets += 1;
            }
        }
        assert!(secrets > 0, "the guide names the hub's secrets");
    }

    #[test]
    fn a_broken_edit_keeps_the_last_good_file_and_is_told_once() {
        let folder = tempfile::tempdir().unwrap();
        let mut live = Live::start(folder.path(), environment).unwrap();
        assert!(live.current().apps.is_empty());
        assert!(matches!(
            live.follow(folder.path(), environment),
            Followed::Same
        ));
        write(
            folder.path(),
            r#"{"com.example.notes": {"arguments": {"mode": "demo"}}}"#,
        );
        assert!(matches!(
            live.follow(folder.path(), environment),
            Followed::Applied
        ));
        let in_force = live.current();
        write(folder.path(), r#"{"com.example.notes": 1}"#);
        assert!(matches!(
            live.follow(folder.path(), environment),
            Followed::Refused(_)
        ));
        assert!(*live.current() == *in_force);
        // The same fault again is not told again.
        write(folder.path(), r#"{"com.example.notes":  1}"#);
        assert!(matches!(
            live.follow(folder.path(), environment),
            Followed::Same
        ));
        std::fs::remove_file(folder.path().join(FILE)).unwrap();
        assert!(matches!(
            live.follow(folder.path(), environment),
            Followed::Applied
        ));
        assert!(live.current().apps.is_empty());
        write(folder.path(), "[]");
        assert!(Live::start(folder.path(), environment).is_err());
    }

    #[test]
    fn neither_the_listing_nor_the_route_holds_a_value() {
        let folder = tempfile::tempdir().unwrap();
        let defaults = defaults(folder.path());
        let lines = defaults.lines().join("\n");
        assert_eq!(
            lines,
            "com.example.notes: arguments mode, retries; variables APP_REGION; from the \
             environment APP_TOKEN from STAGING_TOKEN"
        );
        let names = defaults.names();
        assert_eq!(
            names,
            json!({"items": [{"app": "com.example.notes", "arguments": ["mode", "retries"],
                "environment": ["APP_REGION", "APP_TOKEN"]}]})
        );
        assert!(!lines.contains(SECRET) && !names.to_string().contains(SECRET));
    }
}
