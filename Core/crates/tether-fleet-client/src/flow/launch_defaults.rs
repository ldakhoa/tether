//! Launch settings shared by a set of flows.
//!
//! A file named `launch-defaults.yaml` beside the flows (or the file given with
//! `--launch-defaults`) lists, per app, the launch `arguments` and `environment` every launch of
//! that app gets, and `environment_from`, the variables of the process that runs the flows whose
//! values the app gets. Those values are read when the run starts and are never written to the
//! file, the report or the output. A flow's own `launch` wins, name by name.
//!
//! The defaults stay apart from a flow's own launch until the launch is sent: only then is the
//! kind of the device known. An iOS simulator gets the arguments and the environment; an Android
//! emulator gets the arguments, and one line names the variables it did not get.

use super::Flow;
use super::format::{Action, validate_name};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tether_core::flow::format::validate_launch;
use tether_core::tools::Tool;
use tether_core::tools::call::exact_app_id;

/// The file looked for beside the flows when `--launch-defaults` is not given.
pub(super) const FILE_NAME: &str = "launch-defaults.yaml";

const MAX_FILE: u64 = 64 * 1024;
const MAX_APPS: usize = 64;
const MAX_VARIABLES: usize = 32;
const RESERVED_RUNNER_NAMES: [&str; 4] = [
    "TETHER_HUB_API_TOKEN",
    "TETHER_HUB_API_TOKEN_FILE",
    "TETHER_HUB_RUN_TOKEN",
    "TETHER_HUB_TOKEN",
];

/// Whether `path` names the defaults file, which `flow run` never takes for a flow.
pub(super) fn is_defaults_file(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .is_some_and(|name| name == FILE_NAME)
}

/// `environment_from` as a file writes it: a list of names the app and the run share, or a
/// mapping from the app's name to the run's name.
#[derive(Deserialize)]
#[serde(untagged)]
enum Sources {
    Same(Vec<String>),
    Renamed(BTreeMap<String, String>),
}

impl Default for Sources {
    fn default() -> Self {
        Self::Same(Vec::new())
    }
}

#[derive(Default)]
struct Raw {
    arguments: Map<String, Value>,
    environment: Map<String, Value>,
    environment_from: Sources,
}

fn object(value: Value) -> Option<Map<String, Value>> {
    match value {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

struct App {
    arguments: Map<String, Value>,
    environment: Map<String, Value>,
    /// The app's variable name and the name of the variable of the run it is read from.
    environment_from: Vec<(String, String)>,
}

/// Settings for apps, by bundle or package identifier.
#[derive(Default)]
pub(super) struct LaunchDefaults {
    origin: String,
    apps: BTreeMap<String, App>,
}

/// What one app gets, with the values read from the run's environment.
struct Extra {
    arguments: Map<String, Value>,
    environment: Map<String, Value>,
}

/// The defaults of the apps one flow launches, ready to join each launch.
#[derive(Default)]
pub(super) struct Applied {
    apps: BTreeMap<String, Extra>,
}

fn put(options: &mut Map<String, Value>, key: &str, name: &str, value: Value) -> bool {
    let slot = options
        .entry(key)
        .or_insert_with(|| Value::Object(Map::new()));
    match slot.as_object_mut() {
        Some(map) if !map.contains_key(name) => {
            map.insert(name.into(), value);
            true
        }
        _ => false,
    }
}

impl Extra {
    /// Adds what the launch has no value for. Without `environment` (an Android emulator) it
    /// adds the arguments only, and returns the names of the variables left out.
    fn merge(&self, args: &mut Value, environment: bool) -> Vec<String> {
        let Some(options) = args.as_object_mut() else {
            return Vec::new();
        };
        for (name, value) in &self.arguments {
            put(options, "arguments", name, value.clone());
        }
        if !environment {
            let own = options.get("environment").and_then(Value::as_object);
            return self
                .environment
                .keys()
                .filter(|name| own.is_none_or(|map| !map.contains_key(*name)))
                .cloned()
                .collect();
        }
        let mut added = false;
        for (name, value) in &self.environment {
            added |= put(options, "environment", name, value.clone());
        }
        if added {
            options
                .entry("terminate_running")
                .or_insert(Value::Bool(true));
        }
        Vec::new()
    }
}

impl Applied {
    /// Whether any launch gets an environment: the run then reports no step text, as for a
    /// flow that sets variables itself.
    pub(super) fn has_environment(&self) -> bool {
        self.apps
            .values()
            .any(|extra| !extra.environment.is_empty())
    }

    /// Adds the defaults of the launched app to `args`. The result names the variables a device
    /// that takes none (`environment` false) went without, never their values.
    pub(super) fn merge(&self, args: &mut Value, environment: bool) -> Vec<String> {
        let Some(extra) = args["bundle_id"].as_str().and_then(|id| self.apps.get(id)) else {
            return Vec::new();
        };
        extra.merge(args, environment)
    }
}

impl LaunchDefaults {
    /// Reads the file `--launch-defaults` names, or `launch-defaults.yaml` in the folder of
    /// `flow`. A missing optional file is not an error; a named one must exist.
    pub(super) fn find(explicit: Option<&str>, flow: &str) -> Result<Option<Self>, String> {
        let path: PathBuf = match explicit {
            Some(path) => path.into(),
            None => {
                let folder = Path::new(flow).parent().unwrap_or(Path::new(""));
                let candidate = folder.join(FILE_NAME);
                if !candidate.is_file() {
                    return Ok(None);
                }
                candidate
            }
        };
        Self::read(&path).map(Some)
    }

    /// Reads and checks one defaults file.
    pub(super) fn read(path: &Path) -> Result<Self, String> {
        let unreadable = || format!("cannot read the launch defaults file {}", path.display());
        let file = fs::File::open(path).map_err(|_| unreadable())?;
        let length = file.metadata().map_err(|_| unreadable())?.len();
        if length > MAX_FILE {
            return Err("the launch defaults file is larger than 64 KiB".into());
        }
        let source = fs::read_to_string(path).map_err(|_| unreadable())?;
        let mut defaults = Self::parse(&source)
            .map_err(|error| format!("launch defaults {}: {error}", path.display()))?;
        defaults.origin = path.display().to_string();
        Ok(defaults)
    }

    pub(super) fn parse(source: &str) -> Result<Self, String> {
        let yaml: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(source).map_err(|error| error.to_string())?;
        if yaml.is_null() {
            return Ok(Self::default());
        }
        // Read app by app and field by field: a parser's own message about a wrong shape repeats
        // the value it found, which may be a secret.
        let shape = |at: &str| {
            format!(
                "{at}. The file maps an app identifier to arguments, environment and \
                 environment_from, for example: com.example.Notes: {{arguments: {{}}, \
                 environment_from: [APP_TOKEN]}}"
            )
        };
        let Value::Object(listed) =
            serde_json::to_value(yaml).map_err(|_| shape("not a mapping"))?
        else {
            return Err(shape("not a mapping"));
        };
        let mut raw = BTreeMap::new();
        for (id, fields) in listed {
            let Value::Object(fields) = fields else {
                return Err(shape(&format!("{id} needs a mapping")));
            };
            let mut app = Raw::default();
            for (field, value) in fields {
                let wrong = || shape(&format!("{id}: {field} has the wrong shape"));
                match field.as_str() {
                    "arguments" => app.arguments = object(value).ok_or_else(wrong)?,
                    "environment" => app.environment = object(value).ok_or_else(wrong)?,
                    "environment_from" => {
                        app.environment_from =
                            serde_json::from_value(value).map_err(|_| wrong())?;
                    }
                    _ => return Err(shape(&format!("{id}: unknown setting {field}"))),
                }
            }
            raw.insert(id, app);
        }
        if raw.len() > MAX_APPS {
            return Err(format!("the file lists more than {MAX_APPS} apps"));
        }
        let mut apps = BTreeMap::new();
        for (id, app) in raw {
            let environment_from: Vec<(String, String)> = match app.environment_from {
                Sources::Same(names) => {
                    names.into_iter().map(|name| (name.clone(), name)).collect()
                }
                Sources::Renamed(map) => map.into_iter().collect(),
            };
            if app.environment.len() + environment_from.len() > MAX_VARIABLES {
                return Err(format!(
                    "{id}: at most {MAX_VARIABLES} environment variables"
                ));
            }
            for (name, runner) in &environment_from {
                if app.environment.contains_key(name) {
                    return Err(format!(
                        "{id}: give {name} in environment or in environment_from, not both"
                    ));
                }
                validate_name(runner).map_err(|error| format!("{id}: {error}"))?;
                if RESERVED_RUNNER_NAMES.contains(&runner.as_str()) {
                    return Err(format!("{id}: {runner} is reserved for fleet access"));
                }
            }
            // Names and values meet the rules of a flow's own launch, which are checked here
            // once with a stand-in for each value read later.
            let mut environment = app.environment.clone();
            for (name, _) in &environment_from {
                environment.insert(name.clone(), Value::String("x".into()));
            }
            let mut launch = json!({"bundle_id": id});
            if !app.arguments.is_empty() {
                launch["arguments"] = Value::Object(app.arguments.clone());
            }
            if !environment.is_empty() {
                launch["environment"] = Value::Object(environment);
                launch["terminate_running"] = json!(true);
            }
            if !exact_app_id(&id) {
                return Err("each key needs an exact bundle ID or package name".into());
            }
            validate_launch(&launch).map_err(|error| format!("{id}: {error}"))?;
            apps.insert(
                id,
                App {
                    arguments: app.arguments,
                    environment: app.environment,
                    environment_from,
                },
            );
        }
        Ok(Self {
            origin: String::new(),
            apps,
        })
    }

    /// Reads the variables the launches of `flow` need from the run (`lookup`) and checks each
    /// launch as it will be sent. `fleet` also holds the variables to what a fleet device takes.
    /// Nothing here runs a step or touches a device. The result is `None` when no launch of the
    /// flow has defaults.
    pub(super) fn resolve(
        &self,
        flow: &Flow,
        fleet: bool,
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<Arc<Applied>>, String> {
        let origin = if self.origin.is_empty() {
            "the launch defaults"
        } else {
            &self.origin
        };
        let mut applied = Applied::default();
        for (index, step) in flow.steps.iter().enumerate() {
            let Action::Call {
                tool: Tool::LaunchApp,
                args,
                ..
            } = &step.action
            else {
                continue;
            };
            let Some((id, app)) = args["bundle_id"]
                .as_str()
                .and_then(|id| self.apps.get_key_value(id))
            else {
                continue;
            };
            let number = index + 1;
            let variables = !app.environment.is_empty() || !app.environment_from.is_empty();
            if variables && args["terminate_running"] == Value::Bool(false) {
                return Err(format!(
                    "step {number}: this launch sets terminate_running to false, so the \
                     environment in {origin} would never reach an app that is running. Remove \
                     terminate_running from the step, or the environment from the defaults."
                ));
            }
            if !app.arguments.is_empty()
                && args.get("arguments").is_some_and(|own| !own.is_object())
            {
                return Err(format!(
                    "step {number}: this launch gives arguments as a list, and {origin} gives \
                     named arguments for the same app. Use one form."
                ));
            }
            let extra = applied.apps.entry(id.clone()).or_insert_with(|| Extra {
                arguments: app.arguments.clone(),
                environment: app.environment.clone(),
            });
            for (name, runner) in &app.environment_from {
                let own = args["environment"]
                    .as_object()
                    .is_some_and(|map| map.contains_key(name));
                if own || extra.environment.contains_key(name) {
                    continue;
                }
                let value = lookup(runner)
                    .filter(|text| !text.is_empty())
                    .ok_or_else(|| {
                        format!(
                            "step {number}: the launch defaults {origin} read {runner} from the \
                         environment of this run, and it is missing or empty"
                        )
                    })?;
                if value.contains('\0') {
                    return Err(format!(
                        "step {number}: the value of {runner} holds a NUL character"
                    ));
                }
                extra.environment.insert(name.clone(), Value::String(value));
            }
            let mut merged = args.clone();
            extra.merge(&mut merged, true);
            validate_launch(&merged)
                .map_err(|error| format!("step {number}: the launch with {origin}: {error}"))?;
            if fleet
                && merged["environment"].is_object()
                && !tether_hub_link::agent::launch_variables(merged.as_object().unwrap())
            {
                return Err(format!(
                    "step {number}: a fleet device takes at most 32 launch variables, named \
                     APP_ or QA_ followed by capitals, digits or underscores, with values up to \
                     4096 bytes. Rename the variables in {origin}."
                ));
            }
        }
        Ok((!applied.apps.is_empty()).then(|| Arc::new(applied)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::Bindings;
    use serde_json::json;

    fn flow(source: &str) -> Flow {
        Flow::parse("test", source, &Bindings::new()).unwrap()
    }

    const DEFAULTS: &str = "com.example.Notes:\n  arguments: {mode: demo, retries: 2}\n  \
                            environment: {APP_REGION: eu}\n  environment_from: [APP_TOKEN]\n";

    fn env(name: &str) -> Option<String> {
        (name == "APP_TOKEN").then(|| "token-value".to_owned())
    }

    /// The launch of the flow's first step as the runner sends it, for a device of the kind.
    fn sent(
        source: &str,
        defaults: &str,
        fleet: bool,
        ios: bool,
    ) -> Result<(Value, Vec<String>), String> {
        let flow = flow(source);
        let applied = LaunchDefaults::parse(defaults)
            .unwrap()
            .resolve(&flow, fleet, env)?
            .expect("the app has defaults");
        let Action::Call { args, .. } = &flow.steps[0].action else {
            panic!("not a call")
        };
        let mut args = args.clone();
        let dropped = applied.merge(&mut args, ios);
        Ok((args, dropped))
    }

    const PLAIN: &str = "app_id: com.example.Notes\nsteps: [launch]";

    #[test]
    fn a_launch_gets_the_defaults_and_its_own_settings_win_name_by_name() {
        let (args, dropped) = sent(PLAIN, DEFAULTS, false, true).unwrap();
        assert!(dropped.is_empty());
        assert_eq!(args["arguments"], json!({"mode": "demo", "retries": 2}));
        assert_eq!(
            args["environment"],
            json!({"APP_REGION": "eu", "APP_TOKEN": "token-value"})
        );
        assert_eq!(args["terminate_running"], true);

        let own = "app_id: com.example.Notes\nsteps:\n  - launch: {arguments: {mode: live}, env: {APP_REGION: us, APP_TOKEN: mine}}";
        let flow = flow(own);
        let applied = LaunchDefaults::parse(DEFAULTS)
            .unwrap()
            .resolve(&flow, false, |_| panic!("an own value is never read"))
            .unwrap()
            .unwrap();
        let Action::Call { args, .. } = &flow.steps[0].action else {
            panic!()
        };
        let mut args = args.clone();
        applied.merge(&mut args, true);
        assert_eq!(args["arguments"], json!({"mode": "live", "retries": 2}));
        assert_eq!(
            args["environment"],
            json!({"APP_REGION": "us", "APP_TOKEN": "mine"})
        );
    }

    #[test]
    fn the_flows_own_launch_variables_do_not_come_from_the_defaults() {
        // The defaults stay apart from the step, so a flow without variables of its own is not
        // taken for one that needs an iOS simulator.
        let flow = flow(PLAIN);
        assert!(!flow.has_launch_variables());
        let applied = LaunchDefaults::parse(DEFAULTS)
            .unwrap()
            .resolve(&flow, true, env)
            .unwrap()
            .unwrap();
        assert!(!flow.has_launch_variables());
        assert!(
            applied.has_environment(),
            "the run is private once values are read"
        );
    }

    #[test]
    fn an_android_emulator_gets_the_arguments_and_the_names_left_out_never_the_values() {
        let (args, dropped) = sent(PLAIN, DEFAULTS, true, false).unwrap();
        assert_eq!(args["arguments"], json!({"mode": "demo", "retries": 2}));
        assert!(args.get("environment").is_none() && args.get("terminate_running").is_none());
        assert_eq!(dropped, ["APP_REGION", "APP_TOKEN"]);
        assert!(!json!(dropped).to_string().contains("token-value"));
    }

    #[test]
    fn another_app_is_left_alone() {
        let other = flow("app_id: com.example.Other\nsteps: [launch]");
        let applied = LaunchDefaults::parse(DEFAULTS)
            .unwrap()
            .resolve(&other, false, |_| panic!("not read for another app"))
            .unwrap();
        assert!(applied.is_none());
    }

    #[test]
    fn a_missing_variable_names_the_runs_variable_and_its_value_never_appears() {
        let defaults = LaunchDefaults::parse(
            "com.example.Notes: {environment_from: {APP_TOKEN: STAGING_API_TOKEN}}",
        )
        .unwrap();
        let flow = flow(PLAIN);
        for lookup in [None, Some(String::new())] {
            let error = defaults
                .resolve(&flow, false, |_| lookup.clone())
                .err()
                .unwrap();
            assert!(
                error.contains("STAGING_API_TOKEN") && error.contains("missing or empty"),
                "{error}"
            );
            assert!(error.starts_with("step 1:"), "{error}");
        }
        // The app's name is what the launch carries; the run's name is where the value is read.
        let applied = defaults
            .resolve(&flow, false, |name| {
                (name == "STAGING_API_TOKEN").then(|| "secret-text".to_owned())
            })
            .unwrap()
            .unwrap();
        let mut args = json!({"bundle_id": "com.example.Notes"});
        applied.merge(&mut args, true);
        assert_eq!(args["environment"], json!({"APP_TOKEN": "secret-text"}));
    }

    #[test]
    fn a_launch_that_never_ends_a_running_app_is_refused_naming_the_step_and_the_file() {
        let flow = flow(
            "app_id: com.example.Notes\nsteps:\n  - back\n  - launch: {terminate_running: false}",
        );
        let mut defaults = LaunchDefaults::parse(DEFAULTS).unwrap();
        defaults.origin = "ci/launch-defaults.yaml".into();
        let error = defaults.resolve(&flow, false, env).err().unwrap();
        assert!(
            error.starts_with("step 2:") && error.contains("ci/launch-defaults.yaml"),
            "{error}"
        );
        assert!(error.contains("terminate_running"));
        // Arguments alone need no restart.
        let args_only =
            LaunchDefaults::parse("com.example.Notes: {arguments: {mode: demo}}").unwrap();
        assert!(args_only.resolve(&flow, false, env).is_ok());
    }

    #[test]
    fn named_arguments_and_a_list_for_one_launch_are_refused() {
        let flow = flow("app_id: com.example.Notes\nsteps:\n  - launch: {arguments: [one]}");
        let defaults =
            LaunchDefaults::parse("com.example.Notes: {arguments: {mode: demo}}").unwrap();
        let error = defaults.resolve(&flow, false, env).err().unwrap();
        assert!(error.contains("list"), "{error}");
    }

    #[test]
    fn a_fleet_device_takes_only_the_variables_the_hub_allows() {
        let source = "com.example.Notes: {environment: {EDITOR_MODE: test}}";
        let flow = flow(PLAIN);
        let defaults = LaunchDefaults::parse(source).unwrap();
        assert!(defaults.resolve(&flow, false, env).is_ok());
        let error = defaults.resolve(&flow, true, env).err().unwrap();
        assert!(
            error.contains("APP_") && error.contains("step 1"),
            "{error}"
        );
    }

    #[test]
    fn a_file_beyond_the_limits_or_the_launch_rules_is_refused() {
        for (source, wants) in [
            ("com.example.Notes: {environment: {HOME: x}}", "reserved"),
            (
                "com.example.Notes: {environment_from: [DYLD_INSERT_LIBRARIES]}",
                "reserved",
            ),
            (
                "com.example.Notes: {environment_from: {APP_A: TETHER_HUB_API_TOKEN}}",
                "reserved",
            ),
            (
                "com.example.Notes: {environment_from: {APP_A: TETHER_HUB_TOKEN}}",
                "reserved",
            ),
            (
                "com.example.Notes: {environment_from: {APP_A: 'not a name'}}",
                "name",
            ),
            (
                "com.example.Notes: {environment: {APP_A: [1]}}",
                "environment",
            ),
            (
                "com.example.Notes: {environment: {APP_A: x}, environment_from: [APP_A]}",
                "not both",
            ),
            ("com.example.Notes: {arguments: {-bad: 1}}", "arguments"),
            ("com.example.Notes: {arguments: {a: []}}", "arguments"),
            (
                "com.example.Notes: {arguments: {a: [1, {b: c}]}}",
                "arguments",
            ),
            ("com.example.Notes: {colour: red}", "unknown setting colour"),
            ("not an app id: {}", "exact bundle ID"),
            ("[1, 2]", "maps an app identifier"),
        ] {
            let error = LaunchDefaults::parse(source)
                .err()
                .unwrap_or_else(|| panic!("{source}"));
            assert!(error.contains(wants), "{source}: {error}");
        }
        let many: String = (0..=MAX_VARIABLES)
            .map(|index| format!("APP_V{index}: x, "))
            .collect();
        let error =
            LaunchDefaults::parse(&format!("com.example.Notes: {{environment: {{{many}}}}}"))
                .err()
                .unwrap();
        assert!(error.contains("at most 32"));
    }

    #[test]
    fn a_wrong_shape_is_refused_without_repeating_the_value() {
        for source in [
            "hunter2",
            "com.example.Notes: hunter2",
            "com.example.Notes: {environment: hunter2}",
            "com.example.Notes: {arguments: hunter2}",
            "com.example.Notes: {environment_from: hunter2}",
            "com.example.Notes: {environment_from: {APP_A: [hunter2]}}",
        ] {
            let error = LaunchDefaults::parse(source)
                .err()
                .unwrap_or_else(|| panic!("{source}"));
            assert!(!error.contains("hunter2"), "{source}: {error}");
        }
    }

    #[test]
    fn the_guides_example_is_a_valid_defaults_file() {
        let guide = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/flows.md"),
        )
        .unwrap();
        let mut found = 0;
        for block in guide.split("```yml\n").skip(1) {
            let block = block.split("```").next().unwrap();
            if block.starts_with("# launch-defaults") {
                LaunchDefaults::parse(block).unwrap();
                found += 1;
            }
        }
        assert_eq!(
            found, 1,
            "the guide has one defaults example, marked in its first line"
        );
    }

    #[test]
    fn the_file_beside_the_flows_is_found_and_a_named_file_must_exist() {
        let folder = tempfile::tempdir().unwrap();
        let flow_path = folder.path().join("a.yaml").to_string_lossy().into_owned();
        assert!(LaunchDefaults::find(None, &flow_path).unwrap().is_none());
        fs::write(folder.path().join(FILE_NAME), DEFAULTS).unwrap();
        assert!(LaunchDefaults::find(None, &flow_path).unwrap().is_some());
        let missing = folder
            .path()
            .join("none.yaml")
            .to_string_lossy()
            .into_owned();
        let error = LaunchDefaults::find(Some(&missing), &flow_path)
            .err()
            .unwrap();
        assert!(error.contains("cannot read the launch defaults file"));
        fs::write(
            folder.path().join("big.yaml"),
            vec![b'#'; (MAX_FILE + 1) as usize],
        )
        .unwrap();
        let big = folder
            .path()
            .join("big.yaml")
            .to_string_lossy()
            .into_owned();
        assert!(
            LaunchDefaults::find(Some(&big), &flow_path)
                .err()
                .unwrap()
                .contains("64 KiB")
        );
    }

    #[test]
    fn only_the_defaults_file_name_is_kept_out_of_the_flows() {
        assert!(is_defaults_file("launch-defaults.yaml"));
        assert!(is_defaults_file("flows/launch-defaults.yaml"));
        assert!(!is_defaults_file("flows/launch-defaults.yml"));
        assert!(!is_defaults_file("flows/my-launch-defaults.yaml"));
    }
}
