use super::Bindings;
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;
use tether_core::flow::format::parse_viewport;
pub use tether_core::flow::format::{Action, Step, duration, validate_name};
use tether_core::tools::{Tool, call::exact_app_id};

pub(super) const MAX_STEPS: usize = 10_000;

/// What a flow file looks like, in two lines, after one of the wrong shape.
const FLOW_SHAPE: &str = "A flow file is a mapping with a steps list, and may name the flow, its app_id and tags.\nA step is a word (back) or a mapping with one action, for example tap: Save.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: Option<u32>,
    name: Option<String>,
    #[serde(alias = "appId")]
    app_id: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    variables: Bindings,
    viewport: Option<Value>,
    steps: Vec<Value>,
}

/// Keep only the source spelling and placement of touch options. Parsing a
/// step normalizes aliases and moves every offset into the gesture arguments.
pub(super) struct SelectorSource {
    pub action: String,
    target: Option<&'static str>,
    include_at: bool,
    timeout: bool,
}

impl SelectorSource {
    fn read(step: &Value) -> Option<Self> {
        let (action, args) = step
            .as_object()?
            .iter()
            .find(|(field, _)| tether_hub_link::selector_patch::touch(field).is_some())?;
        let target = ["target", "on"]
            .into_iter()
            .find(|key| args.get(*key).is_some());
        let selector = target.map_or(args, |key| &args[key]);
        Some(Self {
            action: action.clone(),
            target,
            include_at: selector.get("at").is_some(),
            timeout: selector.get("timeout").is_some(),
        })
    }

    pub fn path(&self, index: usize) -> String {
        let mut path = format!("/steps/{index}/{}", self.action);
        if let Some(key) = self.target {
            path.push('/');
            path.push_str(key);
        }
        path
    }

    pub fn keep_options(&self, replacement: &mut Value, args: &Value) {
        if self.include_at {
            replacement["at"] = args["at"].clone();
        }
        if self.timeout
            && let Some(wait) = replacement
                .as_object_mut()
                .and_then(|map| map.remove("within"))
        {
            replacement["timeout"] = wait;
        }
    }
}

pub struct Flow {
    pub file: String,
    /// The exact file before parsing and variable expansion. Only shared with selector patches.
    pub(super) source_sha256: String,
    pub name: String,
    pub app_id: Option<String>,
    pub tags: Vec<String>,
    pub viewport: Option<[f64; 2]>,
    pub steps: Vec<Step>,
    pub(super) selector_sources: Vec<Option<SelectorSource>>,
    pub skip: bool,
    /// Where each step's `expect` entries sit in the file, one item per step. Empty when the
    /// source is not available line by line.
    pub(super) expect_lines: Vec<super::import::ExpectLines>,
    /// What a launch defaults file adds to the launches of this flow, once a run has chosen to
    /// run it. The step's own launch is untouched until the device's kind is known.
    pub(super) launch_defaults: Option<std::sync::Arc<super::launch_defaults::Applied>>,
}

fn expand(value: &mut Value, variables: &Bindings) -> Result<(), String> {
    match value {
        Value::String(text) if text.contains("${") => {
            let mut expanded = String::new();
            let mut rest = text.as_str();
            while let Some((prefix, tail)) = rest.split_once("${") {
                let (name, suffix) = tail.split_once('}').ok_or("unfinished ${variable}")?;
                validate_name(name)?;
                let replacement = variables
                    .get(name)
                    .ok_or_else(|| format!("no value for variable {name}"))?;
                expanded.push_str(prefix);
                expanded.push_str(replacement);
                if expanded.len() > 1_048_576 {
                    return Err("expanded string exceeds 1 MiB".into());
                }
                rest = suffix;
            }
            expanded.push_str(rest);
            *text = expanded;
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                expand(item, variables)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                expand(item, variables)?;
            }
        }
        _ => {}
    }
    Ok(())
}

impl Flow {
    pub fn has_launch_variables(&self) -> bool {
        self.steps.iter().any(|step| {
            matches!(&step.action,
            Action::Call{tool:Tool::LaunchApp,args,..} if args.get("environment").is_some())
        })
    }

    /// The steps that need a Mac that can open links, end apps, wait for a launch as long as the
    /// step asks and touch a place inside an element. Empty when the flow uses none.
    pub fn app_control_steps(&self) -> Vec<&'static str> {
        let mut found = Vec::new();
        let mut note = |name: &'static str| {
            if !found.contains(&name) {
                found.push(name);
            }
        };
        for step in &self.steps {
            match &step.action {
                Action::Call {
                    tool: Tool::OpenUrl,
                    ..
                } => note("open_url"),
                Action::Call {
                    tool: Tool::TerminateApp,
                    ..
                } => note("terminate"),
                Action::Call {
                    tool: Tool::LaunchApp,
                    args,
                    ..
                } if args.get("wait_seconds").is_some() => note("a launch wait"),
                Action::Touch { args, .. } if args.get("at").is_some() => {
                    note("a touch place (at)")
                }
                _ => {}
            }
        }
        found
    }

    /// Whether a step takes the device off the network or brings it back.
    pub fn has_network_steps(&self) -> bool {
        (self.steps.iter()).any(|step| matches!(step.action, Action::Network { .. }))
    }

    /// The apps the launch steps name.
    pub fn launched_apps(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().filter_map(|step| match &step.action {
            Action::Call {
                tool: Tool::LaunchApp,
                args,
                ..
            } => args["bundle_id"].as_str(),
            _ => None,
        })
    }

    pub fn clear_targets(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().filter_map(|step| match &step.action {
            Action::Call {
                tool: Tool::ClearAppData,
                args,
                ..
            } => args["bundle_id"].as_str(),
            _ => None,
        })
    }

    pub fn matches_app(&self, bundle: &str) -> bool {
        self.app_id.as_deref().is_none_or(|app| app == bundle)
            && self.clear_targets().all(|target| target == bundle)
    }

    pub fn read(path: &str, variables: &Bindings, launch: Option<&str>) -> Result<Self, String> {
        let source = fs::read_to_string(path).map_err(|error| error.to_string())?;
        Self::parse_with_build(path, &source, variables, launch)
    }

    pub(super) fn parse(path: &str, source: &str, variables: &Bindings) -> Result<Self, String> {
        Self::parse_with_build(path, source, variables, None)
    }

    fn parse_with_build(
        path: &str,
        source: &str,
        variables: &Bindings,
        launch: Option<&str>,
    ) -> Result<Self, String> {
        Self::parse_observed(path, source, variables, launch, |_| {})
    }

    pub(super) fn parse_observed(
        path: &str,
        source: &str,
        variables: &Bindings,
        launch: Option<&str>,
        mut observe: impl FnMut(&Value),
    ) -> Result<Self, String> {
        if source.len() > 1_048_576 {
            return Err("flow file exceeds 1 MiB".into());
        }
        let yaml: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(source).map_err(|error| error.to_string())?;
        let mut doc: Document =
            serde_json::from_value(serde_json::to_value(yaml).map_err(|error| error.to_string())?)
                .map_err(|error| format!("{error}\n{FLOW_SHAPE}"))?;
        if doc.version.unwrap_or(1) != 1 {
            return Err("unsupported flow version; use version: 1".into());
        }
        if !(1..=MAX_STEPS).contains(&doc.steps.len()) {
            return Err(format!("a flow needs 1 to {MAX_STEPS} steps"));
        }
        let viewport = doc.viewport.map(parse_viewport).transpose()?;
        for name in doc.variables.keys() {
            validate_name(name)?;
        }
        doc.variables.extend(variables.clone());
        let app_id = doc
            .app_id
            .map(|identifier| {
                let mut value = Value::String(identifier);
                expand(&mut value, &doc.variables)?;
                value
                    .as_str()
                    .filter(|app| exact_app_id(app))
                    .map(str::to_owned)
                    .ok_or_else(|| "app_id needs an exact bundle ID or package name".to_owned())
            })
            .transpose()?;
        let lines = super::import::step_lines(source).unwrap_or_default();
        let mut steps = Vec::new();
        let mut selector_sources = Vec::with_capacity(doc.steps.len());
        for (index, mut value) in doc.steps.into_iter().enumerate() {
            selector_sources.push(SelectorSource::read(&value));
            let variable_action = value.as_str().is_some_and(|word| word.contains("${"));
            let step = expand(&mut value, &doc.variables)
                .and_then(|()| {
                    observe(&value);
                    scoped_step(value, app_id.as_deref(), launch)
                })
                .map_err(|message| match lines.get(index) {
                    Some(line) => format!("step {}: {message} (line {line})", index + 1),
                    None => format!("step {}: {message}", index + 1),
                })?;
            if variable_action && step.name == "clear_state" {
                return Err(format!("step {}: write clear_state explicitly", index + 1));
            }
            steps.push(step);
        }
        Ok(Self {
            file: path.into(),
            source_sha256: crate::skill::digest(source.as_bytes()),
            name: doc.name.unwrap_or_else(|| path.into()),
            app_id,
            tags: doc.tags,
            viewport,
            expect_lines: super::import::expect_lines(source)
                .filter(|lines| lines.len() == steps.len())
                .unwrap_or_default(),
            steps,
            selector_sources,
            skip: false,
            launch_defaults: None,
        })
    }
}

fn scoped_step(
    mut value: Value,
    app_id: Option<&str>,
    launch: Option<&str>,
) -> Result<Step, String> {
    if let Some(word @ ("clear_state" | "clearState" | "launch" | "launchApp")) = value.as_str() {
        let target = if matches!(word, "launch" | "launchApp") {
            app_id.or(launch)
        } else {
            app_id
        };
        value = json!({(word): target.ok_or("a bare clear_state or launch requires app_id")?});
    }
    if let Some(fields) = value.as_object_mut() {
        for (alias, key) in [("clearState", "clear_state"), ("launchApp", "launch")] {
            if let Some(action) = fields.remove(alias)
                && fields.insert(key.into(), action).is_some()
            {
                return Err(format!("duplicate {key} action"));
            }
        }
        if let Some(options) = fields.get_mut("launch").and_then(Value::as_object_mut) {
            if let Some(app) = app_id.or(launch) {
                options.entry("bundle_id").or_insert_with(|| json!(app));
            }
            if let Some(env) = options.remove("env")
                && options.insert("environment".into(), env).is_some()
            {
                return Err("duplicate launch environment".into());
            }
            if ["environment", "arguments"]
                .iter()
                .any(|key| match options.get(*key) {
                    Some(Value::Object(map)) => !map.is_empty(),
                    Some(Value::Array(list)) => !list.is_empty(),
                    _ => false,
                })
            {
                options
                    .entry("terminate_running")
                    .or_insert(Value::Bool(true));
            }
        }
    }
    let step = Step::parse(value)?;
    if let Some(app) = app_id
        && let Action::Call {
            tool: Tool::ClearAppData | Tool::LaunchApp,
            args,
            ..
        } = &step.action
        && args["bundle_id"] != app
    {
        return Err("the target does not match app_id".into());
    }
    Ok(step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_network_step_is_offline_or_online_and_nothing_else() {
        let parse = |step: &str| Flow::parse("test", &format!("steps: [{step}]"), &Bindings::new());
        for (step, wanted) in [("{network: offline}", true), ("{network: online}", false)] {
            let flow = parse(step).unwrap();
            assert!(flow.has_network_steps());
            assert!(
                matches!(flow.steps[0].action, Action::Network { offline } if offline == wanted)
            );
        }
        for step in [
            "network",
            "{network: 'off'}",
            "{network: true}",
            "{network: {offline: true}}",
        ] {
            assert!(parse(step).is_err(), "{step}");
        }
        assert!(!parse("back").unwrap().has_network_steps());
    }

    #[test]
    fn scoped_actions_resolve_variables_and_bare_keywords_before_replay() {
        for source in [
            "app_id: com.example.Notes\nsteps: [clear_state, launch]",
            "appId: com.example.Notes\nsteps: [clearState, launchApp]",
            "app_id: '${APP}'\nsteps: [{clearState: '${APP}'}, {launchApp: {env: {EDITOR_MODE: test}}}]",
            "steps: [{clear_state: com.example.Notes}, {launch: com.example.Notes}]",
        ] {
            let flow = Flow::parse(
                "test",
                source,
                &Bindings::from([("APP".into(), "com.example.Notes".into())]),
            )
            .unwrap();
            assert!(flow.matches_app("com.example.Notes"));
            assert!(!flow.matches_app("com.example.notes"));
            assert_eq!(
                flow.clear_targets().collect::<Vec<_>>(),
                ["com.example.Notes"]
            );
            assert_eq!(flow.steps[0].name, "clear_state");
            let Action::Call {
                tool: Tool::LaunchApp,
                args,
                ..
            } = &flow.steps[1].action
            else {
                panic!("missing launch")
            };
            assert_eq!(args["bundle_id"], "com.example.Notes");
        }
    }

    fn parsed(source: &str) -> Result<Flow, String> {
        Flow::parse("test", source, &Bindings::new())
    }

    fn names(flow: &Flow) -> Vec<&str> {
        flow.steps.iter().map(|step| step.name.as_str()).collect()
    }

    #[test]
    fn camel_case_names_and_options_parse_like_the_native_ones() {
        let flow = parsed(
            r#"app_id: com.example.Notes
viewport: {width: 390, height: 844}
steps:
  - tapOn: {text: Save, timeout: 2}
  - doubleTapOn: {label: Save}
  - longPressOn: {on: {label: Save}, durationMs: 1500}
  - inputText: {text: hello, replace: true}
  - pressKey: Enter
  - imeAction
  - pressButton: power
  - pressButton: recent_apps
  - pressButton: back
  - openUrl: 'example://open'
  - setOrientation: landscape
  - setPosture: folded
  - assertVisible: {text: Saved}
  - {tapOn: {text: Next}, expect: {appear: [{text: 'Page 1/20', ignoreNumbers: true}]}}
  - assertNotVisible: {label: Error}
"#,
        )
        .unwrap();
        assert_eq!(
            names(&flow),
            [
                "tap",
                "double_tap",
                "long_press",
                "type",
                "key",
                "ime_action",
                "button",
                "button",
                "back",
                "open_url",
                "rotate",
                "fold",
                "visible",
                "tap",
                "absent"
            ]
        );
        assert_eq!(flow.viewport, Some([390.0, 844.0]));
        let native = parsed(
            r#"app_id: com.example.Notes
steps:
  - tap: {label: Save, within: 2}
  - long_press: {target: {label: Save}, duration_ms: 1500}
"#,
        )
        .unwrap();
        let (Action::Touch { args: a, .. }, Action::Touch { args: b, .. }) =
            (&flow.steps[2].action, &native.steps[1].action)
        else {
            panic!("long press is a touch");
        };
        assert_eq!(a, b);
    }

    #[test]
    fn a_file_giving_both_spellings_of_one_thing_is_refused() {
        for source in [
            "steps: [{tapOn: Save, tap: Save}]",
            "steps: [{tap: {label: Save, text: Save}}]",
            "steps: [{tap: {label: Save, within: 1, timeout: 1}}]",
            "steps: [{type: {text: a, clear: true, replace: true}}]",
            "appId: a.b\napp_id: a.b\nsteps: [launch]",
            "steps: [{long_press: {label: a, duration_ms: 5, durationMs: 5}}]",
        ] {
            assert!(parsed(source).is_err(), "{source}");
        }
    }

    #[test]
    fn a_misspelt_name_offers_the_closest_accepted_one() {
        let message = parsed("steps: [tapon: Save]").err().unwrap();
        assert!(message.contains("Did you mean"), "{message}");
        let message = parsed("steps: [{tap: {label: Save, withn: 2}}]")
            .err()
            .unwrap();
        assert!(message.contains("within"), "{message}");
        let message = parsed("steps: [{tap: Save, type: x}]").err().unwrap();
        assert!(message.contains("one action"), "{message}");
    }

    #[test]
    fn a_touch_place_is_a_pair_of_fractions_beside_an_element() {
        let flow = parsed("steps: [{tap: {label: Slider, at: [0.8, 0.5]}}, {tapOn: {label: Row, at: [0, 1]}}, {long_press: {target: {label: Row}, at: [0.1, 0.1]}}]").unwrap();
        for step in &flow.steps {
            let Action::Touch { args, .. } = &step.action else {
                panic!("a touch");
            };
            assert!(args.get("at").is_some(), "{}", step.name);
        }
        for source in [
            "steps: [{tap: {label: A, at: [1.5, 0.5]}}]",
            "steps: [{tap: {label: A, at: [0.5]}}]",
            "steps: [{tap: {label: A, at: [-0.1, 0.5]}}]",
            "steps: [{tap: {label: A, at: [0.5, 0.5, 0.5]}}]",
            "steps: [{tap: {label: A, at: x}}]",
            "steps: [{tap: {point: [10, 20], at: [0.5, 0.5]}}]",
            "steps: [{pinch: {label: A, at: [0.5, 0.5]}}]",
        ] {
            assert!(parsed(source).is_err(), "{source}");
        }
    }

    #[test]
    fn flows_restart_for_arguments_and_environment_but_not_a_plain_launch() {
        let flow = Flow::parse(
            "test",
            r#"app_id: com.example.Notes
steps:
  - launch
  - launchApp: {env: {PUBLIC_MODE: demo}}
  - launch: {arguments: {demo: true}}
  - launch: {arguments: [-demo]}
  - launch: {arguments: [], environment: {}}
"#,
            &Bindings::new(),
        )
        .unwrap();
        let restarts: Vec<_> = flow
            .steps
            .iter()
            .map(|step| {
                let Action::Call { args, .. } = &step.action else {
                    panic!()
                };
                args["terminate_running"] == true
            })
            .collect();
        assert_eq!(restarts, [false, true, true, true, false]);
    }

    #[test]
    fn unscoped_ambiguous_and_unsafe_resets_fail_validation() {
        for source in [
            "steps: [clear_state]",
            "steps: [clearState]",
            "steps: [launchApp]",
            "appId: a.b\napp_id: a.b\nsteps: [clear_state]",
            "app_id: a.b\nsteps: [{clear_state: a.c}]",
            "app_id: a.b\nsteps: [clear_state, {launch: a.c}]",
            "app_id: a.b\nsteps: [{launchApp: {env: {HOME: unsafe}}}]",
            "app_id: a.b\nsteps: [{launchApp: {env: {}, environment: {}}}]",
            "steps: [{clearState: a.b, clear_state: a.b}]",
            "steps: [{clear_state: {bundle_id: a.b, device: other}}]",
            "steps: [{clear_state: a.b, expect: {visible: Ready}}]",
            "steps: [{clear_state: null}]",
            "steps: [{clear_state: true}]",
            "app_id: a.b\nvariables: {ACTION: clear_state}\nsteps: ['${ACTION}']",
            "app_id: a.b\nvariables: {SUFFIX: State}\nsteps: ['clear${SUFFIX}']",
        ] {
            assert!(
                Flow::parse("bad", source, &Bindings::new()).is_err(),
                "{source}"
            );
        }
        for target in [
            "",
            ".",
            "a.b.",
            "a..b",
            "..",
            "name",
            "a.b c",
            "com.-bad",
            "a.b;",
            "--app.bad",
            "x.y/",
            "a.b\n",
            "a.b\0",
            "a.b👋",
            &"a.b".repeat(86),
        ] {
            let source = json!({"steps":[{"clear_state":target}]}).to_string();
            assert!(
                Flow::parse("bad", &source, &Bindings::new()).is_err(),
                "{target:?}"
            );
        }
    }

    #[test]
    fn the_guide_contains_valid_flows() {
        let guide = include_str!("../../../../../docs/flows.md");
        for block in guide.split("```yaml\n").skip(1) {
            let (yaml, _) = block.split_once("```").unwrap();
            Flow::parse("example.yaml", yaml, &Bindings::new()).unwrap();
            // The schema `flow schema` prints takes what the guide shows.
            let document: Value = serde_yaml_ng::from_str(yaml).unwrap();
            let schema = super::super::schema::schema();
            tether_core::flow::schema::conforms(&schema, &schema, &document)
                .unwrap_or_else(|error| panic!("{error}\n{yaml}"));
        }
    }

    #[test]
    fn substitution_is_single_pass_and_does_not_change_yaml_structure() {
        let yaml = "variables: {who: guest}\nsteps:\n  - type: 'Hello ${who}! '";
        let variables = Bindings::from([("who".into(), "${other}\n  - back".into())]);
        let flow = Flow::parse("example", yaml, &variables).unwrap();
        assert_eq!(flow.steps.len(), 1);
        let Action::Call { args, .. } = &flow.steps[0].action else {
            panic!()
        };
        assert_eq!(args["text"], "Hello ${other}\n  - back! ");
    }

    #[test]
    fn scroll_defaults_and_search_overrides_are_distinct() {
        for (step, expected, searching) in [
            ("scroll", json!({"direction":"down"}), false),
            ("{scroll: {}}", json!({"direction":"down"}), false),
            ("{scroll: up}", json!({"direction":"up"}), false),
            (
                "{scroll: {stop_before_lift: true}}",
                json!({"direction":"down","stop_before_lift":true}),
                false,
            ),
            (
                "{scroll: {until: Ready}}",
                json!({"direction":"down","distance":0.4}),
                true,
            ),
            (
                "{scroll: {until: Ready, direction: left, distance: 0.2}}",
                json!({"direction":"left","distance":0.2}),
                true,
            ),
        ] {
            let flow =
                Flow::parse("example", &format!("steps: [{step}]"), &Bindings::new()).unwrap();
            let Action::Scroll { args, until } = &flow.steps[0].action else {
                panic!("{step}")
            };
            assert_eq!(*args, expected);
            assert_eq!(until.is_some(), searching);
        }
    }

    #[test]
    fn expected_changes_are_validated_offline_even_on_later_steps() {
        for invalid in [
            "{}",
            "[]",
            "null",
            "{appear: []}",
            "{gone: null}",
            "{gone: {id: save}}",
            "{appear: [Ready]}",
            "{appear: [[save]]}",
            "{gone: [{}]}",
            "{appear: [{role: button}]}",
            "{appear: [{id: tab1, ignore_numbers: true}]}",
            "{appear: [{text: Ready, ignore_numbers: true}]}",
            "{gone: [{text: Page1, ignore_numbers: 'true'}]}",
            "{gone: [{text: Page1, ignore_numbers: null}]}",
            "{appear: [{text: Page1, ignore_numbers: true}, {text: Page22, ignore_numbers: true}]}",
            "{appear: [{text: Page12, role: text}], gone: [{text: Page1, ignore_numbers: true}]}",
            "{appear: [{id: x, text: Ready}]}",
            "{appear: [{text: ' '}]}",
            "{gone: [{id: ''}]}",
            "{gone: [{id: x, role: AX}]}",
            "{gone: [{id: x, role: null}]}",
            "{gone: [{id: x, selected: 1}]}",
            "{appear: [{id: x, checked: 'false'}]}",
            "{gone: [{id: x, checked: null}]}",
            "{appear: [{id: x, selected: null}]}",
            "{appear: [{id: x, typo: true}]}",
            "{gone: [{label: Ready}]}",
            "{appear: [{id: x}], visible: x}",
            "{absent: x, gone: [{id: y}]}",
            "{gone: [{id: x}], within: 1}",
            "{appear: [{id: x, within: 2}]}",
            "{appear: [{text: Ready, role: AXStaticText}, {role: text, text: Ready}]}",
            "{appear: [{id: save, selected: true}], gone: [{id: save}]}",
            "{appear: [{id: save}], gone: [{id: save}]}",
        ] {
            let yaml = format!("steps: [back, {{tap: Save, expect: {invalid}}}]");
            assert!(
                Flow::parse("invalid", &yaml, &Bindings::new()).is_err(),
                "{invalid}"
            );
        }
        for count in [64, 65] {
            let items = (0..count)
                .map(|index| format!("{{id: row{index}}}"))
                .collect::<Vec<_>>()
                .join(",");
            let yaml = format!("steps: [{{long_press: Save, expect: {{gone: [{items}]}}}}]");
            assert_eq!(
                Flow::parse("limit", &yaml, &Bindings::new()).is_ok(),
                count == 64
            );
        }
    }

    #[test]
    fn rejects_bad_files_before_any_action() {
        for yaml in [
            "version: 2\nsteps: [back]",
            "steps: []",
            "steps: [back]\nsteps: [settle]",
            "steps: [{tap: {id: first, id: second}}]",
            "steps: [{visible: {id: sound, checked: 'false'}}]",
            "steps: [{assertVisible: {id: sound, checked: null}}]",
            "steps: [{tap: {id: sound, checked: true}}]",
            "steps: [{absent: {id: sound, checked: false}}]",
            "steps: [{tap: {id: first, exact: true}}]",
            "steps: [{tap: {role: button, within: 0.00001}}]",
            "steps: [{tap: {role: button, index: -1}}]",
            "steps: [{tap: {id: ''}}]",
            "steps: [{tap: [1, 2]}]",
            "steps: [{tap: [0, 0], viewport: [0, 40]}]",
            "steps: [{tap: {id: button}, viewport: [10, 20]}]",
            "steps: [{button: home, viewport: [10, 20]}]",
            "steps: [{button: home, expect: {appear: [{text: Home}]}}]",
            "steps: [{tap: Save, key: return}]",
            "steps: [{long_press: {id: first, duration_ms: 12}}]",
            "steps: [{pinch: {target: map, scale: 1}}]",
            "steps: [{scroll: {direction: sideways}}]",
            "steps: [{scroll: {until: null}}]",
            "steps: [{scroll: {until: Ready, stop_before_lift: false}}]",
            "steps: [{scroll: {until: Ready, stop_before_lift: true}}]",
            "steps: [{scroll: {stop_before_lift: 1}}]",
            "steps: [{scroll: {until: Ready, distance: 0}}]",
            "steps: [{scroll: {distance: 1.01}}]",
            "steps: [{type: {secret: NO-NAME}}]",
            "steps: [{type: {secret: TOKEN, text: extra}}]",
            "steps: [{type: {text: test, device: other}}]",
            "steps: [{launch: {bundle_id: example, typo: true}}]",
            "steps: [{launch: {bundle_id: example, environment: {HOME: example}}}]",
            "steps: [{open_url: 'not a url'}]",
            "steps: [{type: '${UNSET}'}]",
            "steps: [{shell: 'echo no'}]",
        ] {
            assert!(
                Flow::parse("bad", yaml, &Bindings::new()).is_err(),
                "{yaml}"
            );
        }
    }
}
