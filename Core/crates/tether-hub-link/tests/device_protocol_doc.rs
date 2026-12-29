//! `docs/fleet-device-protocol.md` describes the device WebSocket for people who write their own
//! client. These tests hold its tool table and worked example to the code, so a tool or argument
//! added to `Request::operation()`, `Request::build_id()` or the steps of `agent::guest` fails here
//! until the page has it.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};
use tether_hub_link::agent::{RESTART_WITH_BUILD, Request, SAVE_BASELINE, guest};

const PAGE: &str = include_str!("../../../../docs/fleet-device-protocol.md");
const AGENT: &str = include_str!("../src/agent.rs");

/// Names in backticks, in order.
fn code_spans(text: &str) -> Vec<&str> {
    text.split('`').skip(1).step_by(2).collect()
}

/// The page's tool table: each tool with the argument names in its row, and whether the row
/// allows no arguments at all ("none").
fn documented() -> BTreeMap<String, (BTreeSet<String>, bool)> {
    let table = PAGE
        .split_once("| Tool | Arguments |")
        .expect("the page has the tool table")
        .1;
    let mut tools = BTreeMap::new();
    for row in table
        .lines()
        .skip(2)
        .take_while(|line| line.starts_with('|'))
    {
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        let [_, tool, arguments, _] = cells[..] else {
            panic!("a row has a tool and its arguments: {row}")
        };
        let tool = code_spans(tool);
        assert_eq!(tool.len(), 1, "one tool per row: {row}");
        let bare = arguments.starts_with("none");
        let arguments = code_spans(arguments)
            .into_iter()
            .map(str::to_owned)
            .collect();
        tools.insert(tool[0].to_owned(), (arguments, bare));
    }
    tools
}

/// The body of `fn name` in agent.rs, up to the next function at the same depth.
fn function(name: &str) -> &'static str {
    let start = AGENT
        .find(&format!("pub fn {name}("))
        .unwrap_or_else(|| panic!("agent.rs has fn {name}"));
    let rest = &AGENT[start..];
    let end = rest[1..]
        .find("\n    pub fn ")
        .map_or(rest.len(), |end| end + 1);
    &rest[..end]
}

/// Every quoted name the code reads from a request: the tools it matches on, the fields it
/// allows and the arguments it looks up. What it writes for the Mac (`insert`, the operation's
/// own name) is not something a client sends.
fn accepted() -> (BTreeSet<String>, BTreeSet<String>) {
    let mut tools = BTreeSet::new();
    let mut arguments = BTreeSet::new();
    for body in ["operation", "build_id", "immediate_start", "service_tier"].map(function) {
        let lines: Vec<&str> = body.lines().map(str::trim).collect();
        for (index, &line) in lines.iter().enumerate() {
            if line.starts_with("args.insert(") || line.starts_with("return Some((\"") {
                continue;
            }
            // The tools the code matches by their constants.
            if line.starts_with("RESTART_WITH_BUILD") {
                tools.insert(RESTART_WITH_BUILD.to_owned());
            }
            if line.starts_with("SAVE_BASELINE") {
                tools.insert(SAVE_BASELINE.to_owned());
            }
            // A tool alone on its line is followed by its condition; an argument is not.
            let condition = line.ends_with('"')
                && lines
                    .get(index + 1)
                    .is_some_and(|next| next.starts_with("if "));
            let quoted: Vec<&str> = line.split('"').skip(1).step_by(2).collect();
            if let Some(tool) = line.strip_prefix('"').and_then(|l| l.split('"').next())
                && (line.contains("\" =>") || line.contains("\" if") || condition)
                && line.chars().nth(1).is_some_and(|c| c.is_ascii_lowercase())
                && !line.contains("\" | \"")
            {
                tools.insert(tool.to_owned());
                // The arguments named on the same line, after the tool.
                for name in quoted.iter().skip(1) {
                    if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                        arguments.insert((*name).to_owned());
                    }
                }
                continue;
            }
            for name in quoted {
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    arguments.insert(name.to_owned());
                }
            }
        }
    }
    // Names the code writes for the Mac, or compares a value with, rather than reads.
    for written in [
        "describe_ui",
        "long_press",
        "set_device_setting",
        "setting",
        "posture",
        "json",
        "refs",
        "save",
        "immediate",
        "auto",
        "direct",
        "keys",
    ] {
        arguments.remove(written);
    }
    for tool in &tools {
        arguments.remove(tool);
    }
    // `operation` hands the steps inside the device to a table of their own.
    for step in guest::names() {
        tools.insert(step.to_owned());
        arguments.extend(guest::arguments(step).map(|(name, _)| name.to_owned()));
    }
    (tools, arguments)
}

/// A value that a step inside the device takes for an argument the page names.
fn step_sample(step: &str, argument: &str) -> Value {
    match (step, argument) {
        ("set_app_permission", "action") => json!("grant"),
        ("simulate_biometric", "action") => json!("match"),
        ("incoming_call", "action") => json!("ring"),
        ("set_user_default", "value") => json!({ "seen": [1, 2] }),
        ("set_user_default", "type") => json!("dictionary"),
        ("set_device_setting", "value") => json!("dark"),
        (_, "include_system" | "running_only" | "clean" | "latest" | "raw") => json!(true),
        (_, "bundle_id") => json!("com.example.lakeside"),
        (_, "service") => json!("photos"),
        (_, "domain") => json!("group.com.example.lakeside"),
        (_, "key") => json!("showTour"),
        (_, "setting") => json!("appearance"),
        (_, "language") => json!("fr"),
        (_, "region") => json!("CA"),
        (_, "locale") => json!("fr_CA"),
        (_, "zone") => json!("Asia/Singapore"),
        (_, "latitude") => json!(59.3293),
        (_, "longitude") => json!(18.0686),
        (_, "points") => json!([
            { "latitude": 59.3293, "longitude": 18.0686 },
            { "latitude": 59.3300, "longitude": 18.0700 }
        ]),
        (_, "speed") => json!(1.4),
        (_, "time") => json!("9:41"),
        (_, "data_network") => json!("wifi"),
        (_, "wifi_mode" | "cellular_mode") => json!("active"),
        (_, "wifi_bars" | "cellular_bars") => json!(3),
        (_, "operator_name") => json!("Lakeside"),
        (_, "battery_state") => json!("charged"),
        (_, "battery_level") => json!(100),
        (_, "sensor") => json!("face_id"),
        (_, "payload") => json!({ "aps": { "alert": "Cabin ready" } }),
        (_, "number") => json!("5550100"),
        (_, "text") => json!("Cabin ready"),
        (_, "process" | "app") => json!("Lakeside"),
        (_, "subsystem") => json!("com.example.lakeside"),
        (_, "level") => json!("error"),
        (_, "last_seconds" | "limit" | "wait_seconds") => json!(60),
        (_, "kind") => json!("crash"),
        (_, "id") => json!("0123456789abcdef0123456789abcdef"),
        (step, other) => panic!("give the test a sample value for `{other}` of `{step}`"),
    }
}

/// The smallest step around one documented argument.
fn step_request(step: &str, argument: &str) -> Request {
    let mut arguments: Map<String, Value> = guest::arguments(step)
        .filter(|(name, required)| *required || *name == argument)
        .map(|(name, _)| (name.to_owned(), step_sample(step, name)))
        .collect();
    if step == "read_crash_report" && argument != "latest" {
        // One report by its id, or the newest one of an app.
        let which = if argument == "raw" { "id" } else { "latest" };
        if argument != "id" {
            arguments.insert(which.into(), step_sample(step, which));
        }
    }
    Request {
        tool: step.into(),
        arguments,
    }
}

/// A value the code accepts for each argument the page names.
fn sample(argument: &str) -> Value {
    match argument {
        "x" | "y" | "from_x" | "from_y" | "to_x" | "to_y" | "distance" => json!(100),
        "holdMs" | "duration_ms" | "timeout_ms" => json!(500),
        "scale" => json!(1.5),
        "label" | "identifier" | "text" => json!("Book a cabin"),
        "ref" => json!("@e3"),
        "format" => json!("png"),
        "direction" => json!("down"),
        "orientation" => json!("landscape"),
        "value" => json!("half-open"),
        "key" => json!("return"),
        "typing" => json!("keys"),
        "button" => json!("home"),
        "bundle_id" => json!("com.example.lakeside"),
        "buildId" => json!(7),
        "name" => json!("shop@1"),
        "at" => json!([0.9, 0.5]),
        "wait_seconds" => json!(60),
        "url" => json!("https://example.com/cabins"),
        "reach" => json!([{ "label": "Book" }]),
        "arguments" => json!({ "-demo": "1" }),
        "environment" => json!({ "APP_DEMO": "1" }),
        "clear" | "stop_before_lift" | "terminate_running" | "if_checked" => json!(true),
        "admission" => json!("immediate"),
        "serviceTier" => json!({ "name": "lean", "keep": [] }),
        other => panic!("give the test a sample value for `{other}`"),
    }
}

/// The smallest request around one documented argument that the tool needs.
fn request(tool: &str, argument: &str) -> Request {
    if guest::kind(tool).is_some() {
        return step_request(tool, argument);
    }
    let mut arguments = Map::new();
    let mut add = |name: &str| {
        arguments.insert(name.to_owned(), sample(name));
    };
    add(argument);
    match (tool, argument) {
        (_, "x") => add("y"),
        (_, "y") => add("x"),
        ("tap", "holdMs" | "at") => add("label"),
        ("tap", "if_checked") => add("ref"),
        ("double_tap", "at") => add("ref"),
        ("pinch", "scale" | "duration_ms") => add("ref"),
        ("scroll", "distance" | "stop_before_lift") => add("direction"),
        ("rotate", "timeout_ms") => add("orientation"),
        ("type_text", "clear" | "typing") => add("text"),
        ("swipe", _) => ["from_x", "from_y", "to_x", "to_y"]
            .into_iter()
            .for_each(add),
        ("launch_app", "environment") => {
            ["bundle_id", "terminate_running"].into_iter().for_each(add)
        }
        ("launch_app", "arguments" | "terminate_running" | "wait_seconds") => add("bundle_id"),
        ("boot_device", "serviceTier") => add("admission"),
        _ => {}
    }
    Request {
        tool: tool.into(),
        arguments,
    }
}

fn accepts(request: &Request) -> bool {
    request.operation().is_some() || request.build_id().is_some() || request.disconnect()
}

#[test]
fn every_documented_tool_and_argument_is_accepted() {
    for (tool, (arguments, bare)) in documented() {
        let empty = Request {
            tool: tool.clone(),
            arguments: Map::new(),
        };
        // The hub passes some incomplete requests on for the Mac to refuse, so only this way.
        if bare {
            assert!(accepts(&empty), "`{tool}` with no arguments is refused");
        }
        for argument in arguments {
            let request = request(&tool, &argument);
            assert!(
                request.arguments.contains_key(&argument),
                "`{tool}` has no `{argument}`"
            );
            assert!(
                accepts(&request),
                "`{tool}` refuses the documented `{argument}`: {}",
                Value::Object(request.arguments)
            );
        }
    }
}

#[test]
fn a_guarded_tap_keeps_the_guard_and_accepts_only_a_ref() {
    let mut tap = request("tap", "if_checked");
    for state in [false, true] {
        tap.arguments.insert("if_checked".into(), json!(state));
        assert_eq!(tap.operation(), Some(("tap", tap.arguments.clone())));
    }
    for extra in ["at", "holdMs", "x", "identifier", "label"] {
        let mut mixed = request("tap", "if_checked");
        mixed.arguments.insert(extra.into(), sample(extra));
        assert!(!accepts(&mixed));
    }
    tap.arguments.insert("if_checked".into(), json!("true"));
    assert!(!accepts(&tap));
}

#[test]
fn every_accepted_tool_and_argument_is_documented() {
    let page = documented();
    let (tools, arguments) = accepted();
    assert!(
        tools.contains("tap") && arguments.contains("holdMs"),
        "{tools:?} {arguments:?}"
    );
    let mut documented_tools: BTreeSet<String> = page.keys().cloned().collect();
    documented_tools.remove("disconnect_device");
    assert_eq!(
        tools, documented_tools,
        "the tools Request::operation() and build_id() accept, and the page's table"
    );
    let named: BTreeSet<String> = page
        .values()
        .flat_map(|row| row.0.iter().cloned())
        .collect();
    let missing: Vec<&String> = arguments.difference(&named).collect();
    assert!(missing.is_empty(), "the page does not name {missing:?}");
    let extra: Vec<&String> = named.difference(&arguments).collect();
    assert!(
        extra.is_empty(),
        "the page names {extra:?}, which the code does not read"
    );
}

#[test]
fn the_worked_example_has_the_right_lengths() {
    let example = PAGE
        .split_once("## A worked example")
        .expect("the page has the example")
        .1;
    let block = example.split("```").nth(1).expect("a code block");
    let mut frames = 0;
    for line in block.lines() {
        let Some(at) = line.find('{') else { continue };
        let head: Vec<&str> = line[..at].split_whitespace().collect();
        let [_, _, a, b, c, d] = head[..] else {
            panic!("a frame line is: who, arrow, four bytes, JSON: {line}")
        };
        let length = u32::from_str_radix(&format!("{a}{b}{c}{d}"), 16).unwrap() as usize;
        let body = &line[at..];
        serde_json::from_str::<Value>(body).unwrap_or_else(|_| panic!("JSON: {body}"));
        assert_eq!(length, body.len(), "{line}");
        frames += 1;
    }
    assert_eq!(frames, 7);
}
