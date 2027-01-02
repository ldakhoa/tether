//! `tether`: a command-line client for the MCP socket Tether's app serves, for people, shell
//! scripts and CI. Each command maps onto one agent tool (`tether tools` lists them all;
//! `tether call` reaches any of them).
//!
//! Results go to stdout, messages to stderr; the exit status says what happened (see
//! `tether --help`).

fn identity() -> tether_mcp::AppIdentity {
    let executable = std::env::current_exe().unwrap_or_default();
    tether_mcp::AppIdentity::for_helper(&executable, |key| std::env::var(key).ok())
}

/// Keep command examples in help and the bundled agent skill on the selected channel.
fn channel_text(text: &str, command: &str) -> String {
    text.replace("name: tether\n", &format!("name: {command}\n"))
        .replace("mcp__tether__", &format!("mcp__{command}__"))
        .replace("tether ", &format!("{command} "))
        .replace("`tether`", &format!("`{command}`"))
}

fn version_label() -> String {
    let identity = identity();
    let version = std::env::current_exe()
        .ok()
        .filter(|_| identity.variant() == Some("nightly"))
        .and_then(|path| tether_core::identity::nightly_bundle_version(&path))
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
    format!("{} {version}", identity.command_name())
}

pub mod app;
pub mod client;
pub mod commands;
mod flow;
pub mod headless;
pub mod help;
pub mod http_bridge;
pub mod hub;
mod install_pair;
pub mod join;
pub mod lab;
pub mod lend;
mod mac_capacity;
pub mod mac_settings;
mod recording_inspect;
pub mod remote_browser;
pub mod remote_connect;
pub mod render;
mod script;
pub mod serve;
pub mod service;
pub mod session;
pub mod shutdown_all;
pub mod simulator_run;
pub mod skill;
pub mod spec;
pub mod status;
pub mod terminal;
pub mod tunnel;
pub mod watch;

use std::time::Duration;

use serde_json::{Value, json};
use tether_fleet_client as fleet;
use tether_fleet_client::caller::Caller;
use tether_fleet_client::token::Given;
use tether_fleet_client::{fleet_mcp, http_client};

use session::{Failure, Options, Session, exit, has_property, typed_value};
use spec::{Action, COMMON, Cmd, Opt, Parsed};

const DEFAULT_TIMEOUT_SECONDS: f64 = 300.0;

enum Invocation {
    Help(Option<&'static Cmd>),
    Version,
    Run(&'static Cmd, Parsed),
}

/// The words before the command may be common options; the first other word is the command.
fn read_invocation(args: &[String]) -> Result<Invocation, String> {
    let common: Vec<&Opt> = COMMON.iter().collect();
    let mut leading: Vec<String> = Vec::new();
    let mut leading_url = None;
    let mut index = 0;
    let mut help_asked = false;
    while index < args.len() {
        let token = &args[index];
        if token == "--version" || token == "-V" {
            return Ok(Invocation::Version);
        }
        if !token.starts_with('-') || token == "--" {
            break;
        }
        let (option, attached) = if let Some(long) = token.strip_prefix("--") {
            let (name, attached) = match long.split_once('=') {
                Some((name, _)) => (name, true),
                None => (long, false),
            };
            (common.iter().find(|o| o.long == name), attached)
        } else {
            let mut chars = token[1..].chars();
            let short = chars.next();
            (
                common.iter().find(|o| o.short == short),
                !chars.as_str().is_empty(),
            )
        };
        let option = option.ok_or_else(|| format!("unknown option {token}"))?;
        help_asked |= option.long == "help";
        // A command may have its own --url option. Before the command it always selects the
        // connection; after the command its own option takes precedence.
        if option.long == "url" {
            let value = if attached {
                token.split_once('=').map(|(_, value)| value)
            } else {
                index += 1;
                args.get(index).map(String::as_str)
            };
            leading_url = Some(value.ok_or("--url needs a value")?.to_owned());
            index += 1;
            continue;
        }
        leading.push(token.clone());
        index += 1;
        if option.value.is_some() && !attached {
            let value = args
                .get(index)
                .ok_or_else(|| format!("{token} needs a value"))?;
            leading.push(value.clone());
            index += 1;
        }
    }
    let Some(word) = args.get(index) else {
        return if help_asked {
            Ok(Invocation::Help(None))
        } else {
            Err("missing command".into())
        };
    };
    if word == "help" {
        return match args.get(index + 1) {
            None => Ok(Invocation::Help(None)),
            Some(name) => commands::find(name)
                .map(|c| Invocation::Help(Some(c)))
                .ok_or_else(|| commands::unknown_command(name)),
        };
    }
    let command = commands::find(word).ok_or_else(|| commands::unknown_command(word))?;
    let mut words = leading;
    words.extend_from_slice(&args[index + 1..]);
    let options: Vec<&Opt> = command.options.iter().chain(COMMON.iter()).collect();
    let mut parsed = spec::parse(&words, &options)?;
    parsed.connection_url = if command.options.iter().any(|option| option.long == "url") {
        leading_url
    } else {
        parsed.value("url").map(str::to_owned).or(leading_url)
    };
    if parsed.has("help") {
        return Ok(Invocation::Help(Some(command)));
    }
    if let Some(extra) = parsed.positionals.get(command.max_positionals) {
        return Err(format!("unexpected argument \"{extra}\""));
    }
    Ok(Invocation::Run(command, parsed))
}

struct Globals {
    device: Option<String>,
    json: bool,
    options: Options,
}

fn globals(command: &Cmd, parsed: &Parsed) -> Result<Globals, String> {
    let connection_timeout = if commands::uses_settle_timeout(command, parsed) {
        None
    } else {
        parsed.value("timeout")
    };
    let seconds = match connection_timeout {
        Some(text) => text
            .parse::<f64>()
            .ok()
            .filter(|s| s.is_finite() && *s > 0.0)
            .ok_or_else(|| {
                format!("--timeout must be a number of seconds above 0, not \"{text}\"")
            })?,
        None => {
            commands::default_timeout_seconds(command, parsed).unwrap_or(DEFAULT_TIMEOUT_SECONDS)
        }
    };
    Ok(Globals {
        device: parsed
            .value("device")
            .map(str::to_owned)
            .or_else(simulator_run::device_from_environment),
        json: parsed.has("json"),
        options: Options {
            socket: parsed
                .value("socket")
                .filter(|path| !path.is_empty())
                .map(std::path::PathBuf::from),
            url: parsed.connection_url.clone(),
            auth_token: parsed.value("auth-token").map(str::to_owned),
            no_launch: parsed.has("no-launch"),
            timeout: Duration::from_secs_f64(seconds.min(1.0e7)),
            verbose: parsed.has("verbose"),
            agent: session::agent(parsed.value("agent"), &|name| std::env::var(name).ok())?,
        },
    })
}

fn usage_error(command: Option<&Cmd>, message: &str) -> i32 {
    eprintln!("tether: {message}");
    match command {
        Some(command) => eprintln!(
            "Usage: tether {} {}\nTry `tether {} --help`.",
            command.name, command.usage, command.name
        ),
        None => eprintln!("Try `tether --help`."),
    }
    exit::USAGE
}

fn fail(failure: &Failure) -> i32 {
    eprintln!("tether: {}", failure.message);
    failure.code
}

/// "name  first sentence", one line per tool.
fn tool_lines(tools: &[Value]) -> Vec<String> {
    let width = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .map(str::len)
        .max()
        .unwrap_or(0);
    tools
        .iter()
        .map(|tool| {
            let name = tool.get("name").and_then(Value::as_str).unwrap_or("?");
            let description = tool
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let sentence = description
                .split_once(". ")
                .map_or(description, |(first, _)| first)
                .trim_end_matches('.');
            let line: String = if sentence.chars().count() > 100 {
                format!("{}…", sentence.chars().take(99).collect::<String>())
            } else {
                sentence.to_owned()
            };
            format!("{name:<width$}  {line}")
        })
        .collect()
}

/// One tool in full: its whole description, then each argument with its type, whether it is
/// required, what it means and the values it allows.
fn tool_detail(tool: &Value) -> String {
    let name = tool.get("name").and_then(Value::as_str).unwrap_or("?");
    let mut text = format!("{name}\n");
    if let Some(description) = tool.get("description").and_then(Value::as_str) {
        text.push_str(&format!("\n{description}\n"));
    }
    let schema = tool.get("inputSchema");
    let properties = schema
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object);
    let required: Vec<&str> = schema
        .and_then(|s| s.get("required"))
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    match properties.filter(|p| !p.is_empty()) {
        None => text.push_str("\nArguments: none.\n"),
        Some(properties) => {
            text.push_str(&format!(
                "\nArguments (key=value after the name in `tether call {name}`, or --args '<json>'):\n"
            ));
            for (key, property) in properties {
                text.push_str(&argument_lines(
                    key,
                    property,
                    required.contains(&key.as_str()),
                    "  ",
                ));
            }
        }
    }
    text.trim_end().to_owned()
}

/// `name  type, required` and under it the description and the allowed values; an array of
/// objects lists the properties of its items one level further in.
fn argument_lines(key: &str, property: &Value, required: bool, indent: &str) -> String {
    let kind = type_name(property);
    let need = if required { "required" } else { "optional" };
    let mut text = format!("{indent}{key}  {kind}, {need}\n");
    let deeper = format!("{indent}    ");
    if let Some(description) = property.get("description").and_then(Value::as_str) {
        text.push_str(&format!("{deeper}{description}\n"));
    }
    if let Some(values) = property.get("enum").and_then(Value::as_array) {
        let values: Vec<String> = values
            .iter()
            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
            .collect();
        text.push_str(&format!("{deeper}One of: {}.\n", values.join(", ")));
    }
    if let Some(items) = property.get("items")
        && let Some(inner) = items.get("properties").and_then(Value::as_object)
    {
        let inner_required: Vec<&str> = items
            .get("required")
            .and_then(Value::as_array)
            .map(|names| names.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        text.push_str(&format!("{deeper}Each item has:\n"));
        for (inner_key, inner_property) in inner {
            text.push_str(&argument_lines(
                inner_key,
                inner_property,
                inner_required.contains(&inner_key.as_str()),
                &format!("{deeper}  "),
            ));
        }
    }
    text
}

/// `string`, `integer`, `array of string`: the schema's type in words.
fn type_name(property: &Value) -> String {
    let declared = match property.get("type") {
        Some(Value::String(kind)) => kind.clone(),
        Some(Value::Array(kinds)) => kinds
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" or "),
        _ => "any".to_owned(),
    };
    match property.get("items").and_then(|items| items.get("type")) {
        Some(Value::String(item)) if declared == "array" => format!("array of {item}"),
        _ => declared,
    }
}

fn execute(
    command: &'static Cmd,
    parsed: &Parsed,
    hub_token: &Given,
    run_token: Option<&str>,
) -> i32 {
    let globals = match globals(command, parsed) {
        Ok(globals) => globals,
        Err(message) => return usage_error(Some(command), &message),
    };
    let plan = match (command.build)(parsed) {
        Ok(plan) => plan,
        Err(message) => return usage_error(Some(command), &message),
    };
    if let Err(message) = script::check_options(parsed, &plan) {
        return usage_error(Some(command), message);
    }
    if let Action::Replay(path) = &plan.action {
        return script::replay(
            path,
            parsed.has("stream"),
            &globals.options,
            globals.device.as_deref(),
            globals.json,
        )
        .unwrap_or_else(|failure| fail(&failure));
    }
    if plan.action == Action::InstallPair {
        return install_pair::run(parsed, &globals).unwrap_or_else(|error| fail(&error));
    }
    if plan.action == Action::Status {
        return status::run(&globals.options, globals.json);
    }
    if parsed.value("token-file").is_some()
        && parsed.value("hub").is_none()
        && parsed.value("watch-hub").is_none()
        && !matches!(plan.action, Action::FleetMcp { .. })
    {
        return usage_error(
            Some(command),
            "--token-file needs --hub, --watch-hub or mcp fleet",
        );
    }
    // Read only for a command that sends it: a wrong file stops no other command.
    let token = || hub_token.resolve(parsed.value("token-file"));
    if plan.action == Action::Flow {
        let token = match token() {
            Ok(token) if parsed.value("hub").is_some() => token,
            Err(message) if parsed.value("hub").is_some() => {
                return usage_error(Some(command), &message);
            }
            _ => hub_token.value.clone(),
        };
        let context = tether_fleet_client::Globals {
            device: globals.device,
            json: globals.json,
            local: Some(session::flow_connector(globals.options)),
        };
        return flow::run(parsed, &context, token.as_deref(), run_token);
    }
    if let Action::FleetMcp {
        origin,
        screenshots,
        devices,
        build_project,
    } = &plan.action
    {
        let token = match hub_token.resolve_for(parsed.value("token-file"), Some(origin)) {
            Ok(token) => token,
            Err(message) => return usage_error(Some(command), &message),
        };
        // This command has no options for them, so the variables alone say.
        let caller = match Caller::of(&Default::default()) {
            Ok(caller) => caller,
            Err(message) => return usage_error(Some(command), &message),
        };
        return fleet_mcp::run(
            origin,
            token.as_deref(),
            *screenshots,
            devices.clone(),
            build_project.clone(),
            caller,
        );
    }
    if let Action::ReplayMcp(device) = plan.action {
        let token = match token() {
            Ok(token) => token,
            Err(message) if parsed.value("watch-hub").is_some() => {
                return usage_error(Some(command), &message);
            }
            Err(_) => None,
        };
        return flow::replay::run(
            device,
            session::flow_connector(globals.options),
            parsed.value("watch-hub"),
            token.as_deref(),
        );
    }
    let result = match &plan.action {
        Action::Connect(url) => Some(remote_connect::connect(
            url.as_deref(),
            &globals.options,
            globals.json,
        )),
        Action::Disconnect => Some(remote_connect::disconnect(globals.json)),
        Action::Tunnel(request) => Some(tunnel::run(request, &globals.options, globals.json)),
        _ => None,
    };
    if let Some(result) = result {
        return result.map_or_else(|failure| fail(&failure), |()| exit::OK);
    }
    if let Action::Skill(request) = &plan.action {
        return skill::run(request);
    }
    if let Action::App(verb) = plan.action {
        return app::app(verb, &mut app::Machine::live(&globals.options)).print();
    }
    if let Action::Headless(request) = &plan.action {
        let output = headless::Output {
            json: globals.json,
            verbose: globals.options.verbose,
        };
        return headless::run(request, output, &app::Machine::live(&globals.options));
    }
    if let Action::Serve(request) = &plan.action {
        return serve::run(request, &globals.options, globals.json);
    }
    if let Action::ServeConfig(config, request) = &plan.action {
        return serve::config(config, request, globals.json);
    }
    if let Action::Hub(request) = &plan.action {
        return hub::run(request, &globals.options, globals.json);
    }
    if let Action::Lab(request) = &plan.action {
        return lab::run(request, globals.json);
    }
    if let Action::Join(request) = &plan.action {
        return join::run(request, globals.json);
    }
    if let Action::Lend(request) = &plan.action {
        return lend::run(request, globals.json);
    }
    if let Action::Mcp(verb) = plan.action {
        return app::mcp(
            verb,
            globals.json,
            &mut app::Machine::live(&globals.options),
        )
        .print();
    }
    if let Action::Watch(request) = &plan.action {
        return watch::run(request, globals.options, globals.device.as_deref());
    }
    let mut options = globals.options;
    options.no_launch |= plan.never_launches;
    let mut session = match Session::open(&options) {
        Ok(session) => session,
        Err(failure) if matches!(plan.action, Action::RemoteBrowser(_)) => {
            eprintln!("tether: {}", remote_browser::unreachable_message(&failure));
            return failure.code;
        }
        Err(failure) => return fail(&failure),
    };
    if let Action::RemoteBrowser(request) = &plan.action {
        return remote_browser::run(request, session, globals.json);
    }
    if let Action::SimulatorRun(request) = &plan.action {
        return simulator_run::run(request, &mut simulator_run::Live { session });
    }
    if let Action::ShutdownAll(request) = &plan.action {
        return shutdown_all::run(*request, session, globals.json);
    }
    let (name, mut arguments, pairs) = match plan.action {
        Action::Tools(Some(name)) => {
            let Some(tool) = session.tool(&name) else {
                eprintln!(
                    "tether: this Tether does not offer a tool called \"{name}\". `tether tools` lists the ones it does."
                );
                return exit::FAILED;
            };
            if globals.json {
                render::print_json(tool);
            } else {
                println!("{}", tool_detail(tool));
            }
            return exit::OK;
        }
        Action::Tools(None) => {
            if globals.json {
                render::print_json(&json!({"tools": session.tools}));
            } else {
                for line in tool_lines(&session.tools) {
                    println!("{line}");
                }
                println!("\n`tether tools <tool>` shows a tool's full description and arguments.");
            }
            return exit::OK;
        }
        Action::Call { tool, args, pairs } => (tool, args, pairs),
        Action::Tool { tool, args } => (tool.to_owned(), args, Vec::new()),
        Action::InstallPair
        | Action::Status
        | Action::Flow
        | Action::Replay(_)
        | Action::Connect(_)
        | Action::Disconnect
        | Action::Tunnel(_)
        | Action::Skill(_)
        | Action::App(_)
        | Action::Mcp(_)
        | Action::FleetMcp { .. }
        | Action::ReplayMcp(_)
        | Action::Headless(_)
        | Action::Serve(_)
        | Action::ServeConfig(..)
        | Action::Hub(_)
        | Action::Lab(_)
        | Action::Join(_)
        | Action::Lend(_)
        | Action::RemoteBrowser(_)
        | Action::ShutdownAll(_)
        | Action::SimulatorRun(_)
        | Action::Watch(_) => {
            unreachable!("handled above")
        }
    };
    let tool = match session.require(&name) {
        Ok(tool) => tool.clone(),
        Err(failure) => return fail(&failure),
    };
    for (key, raw) in &pairs {
        match typed_value(&tool, key, raw) {
            Ok(value) => {
                arguments.insert(key.clone(), value);
            }
            Err(message) => return usage_error(Some(command), &message),
        }
    }
    if let Some(device) = &globals.device
        && !arguments.contains_key("device")
        && has_property(&tool, "device")
    {
        arguments.insert("device".into(), json!(device));
    }
    let recording = match script::Recording::prepare(parsed, &name, &arguments) {
        Ok(recording) => recording,
        Err(failure) => return fail(&failure),
    };
    let result = match session.call(&name, arguments) {
        Ok(result) => result,
        Err(failure) => return fail(&failure),
    };
    let code = render::show(
        &result,
        &render::Output {
            tool: &name,
            json: globals.json,
            save_to: plan.save_to.as_deref(),
            path_only: plan.path_only,
        },
    );
    if code == exit::OK
        && let Some(recording) = recording
        && let Err(failure) = recording.append()
    {
        return fail(&failure);
    }
    code
}

/// Runs the command line (without the program name) and returns the exit status.
pub fn run_with_hub_tokens(args: &[String], hub_token: &Given, run_token: Option<&str>) -> i32 {
    if let Some(code) = recording_inspect::run(args) {
        return code;
    }
    // A closed pipe (`tether tools | head`) must end the command quietly, not kill it noisily.
    // SAFETY: setting a signal disposition.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    if let Some((words, only)) = service::words(args) {
        return service::run(words, only);
    }
    if let [first, words @ ..] = args
        && first == "update"
    {
        return service::update(words);
    }
    // The fleet's own client answers these, as in `tether-fleet`. It starts the process that holds
    // a device as this program with `device __hold`.
    match args.first().map(String::as_str) {
        Some("borrow") => {
            return fleet::hold::borrow(args, hub_token, &fleet::profile::origin);
        }
        Some("return") => return fleet::hold::give_back(args),
        Some("device") if args.len() == 2 && args[1] == "__hold" => {
            return fleet::hold::run(args, hub_token, &fleet::profile::origin);
        }
        _ => (),
    }
    let mut args = args.to_vec();
    let capture = match service::log_capture(&mut args) {
        Ok(capture) => capture,
        Err(message) => return usage_error(None, &message),
    };
    let code = run_invocation(&args, hub_token, run_token);
    if let Some(capture) = capture {
        capture.finish();
    }
    code
}

fn run_invocation(args: &[String], hub_token: &Given, run_token: Option<&str>) -> i32 {
    match read_invocation(args) {
        Ok(Invocation::Help(None)) => {
            print!(
                "{}",
                channel_text(
                    &help::overview(commands::COMMANDS),
                    identity().command_name()
                )
            );
            exit::OK
        }
        Ok(Invocation::Help(Some(command))) => {
            print!(
                "{}",
                channel_text(&help::command(command), identity().command_name())
            );
            exit::OK
        }
        Ok(Invocation::Version) => {
            println!("{}", version_label());
            exit::OK
        }
        Ok(Invocation::Run(command, parsed)) => execute(command, &parsed, hub_token, run_token),
        Err(message) => usage_error(None, &message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_name_typed_as_a_command_is_answered_with_its_command() {
        let hint = commands::unknown_command;
        assert_eq!(
            hint("handle-alert"),
            "unknown command \"handle-alert\"; did you mean `tether alert` (handle_alert)?"
        );
        assert!(hint("describe_ui").ends_with("did you mean `tether elements` (describe_ui)?"));
        assert!(hint("describe").contains("`tether elements` (describe_ui)"));
        assert!(hint("button").contains("`tether press` (press_button)"));
        assert_eq!(hint("frobnicate"), "unknown command \"frobnicate\"");
        assert_eq!(hint("get"), "unknown command \"get\"");
    }

    fn words(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn options_may_come_before_or_after_the_command() {
        for args in [
            ["--json", "-d", "iPhone", "tap", "OK"].as_slice(),
            ["tap", "OK", "--json", "--device=iPhone"].as_slice(),
        ] {
            let Ok(Invocation::Run(command, parsed)) = read_invocation(&words(args)) else {
                panic!("did not parse {args:?}");
            };
            assert_eq!(command.name, "tap");
            assert_eq!(parsed.positionals, ["OK"]);
            assert!(parsed.has("json"));
            assert_eq!(parsed.value("device"), Some("iPhone"));
        }
    }

    #[test]
    fn help_version_and_mistakes() {
        assert!(
            matches!(read_invocation(&words(&["help", "tap"])), Ok(Invocation::Help(Some(c))) if c.name == "tap")
        );
        assert!(matches!(
            read_invocation(&words(&["tap", "-h"])),
            Ok(Invocation::Help(Some(_)))
        ));
        assert!(matches!(
            read_invocation(&words(&["-V"])),
            Ok(Invocation::Version)
        ));
        assert!(read_invocation(&words(&["--wat", "tap"])).is_err());
    }

    #[test]
    fn a_tool_is_shown_in_full() {
        let tool = json!({
            "name": "list_crash_reports",
            "description": "List reports. Use it after a crash.",
            "inputSchema": {"type": "object", "properties": {
                "kind": {"type": "string", "description": "Which reports.", "enum": ["crash", "hang"]},
                "limit": {"type": "integer", "description": "At most this many."},
                "names": {"type": "array", "items": {"type": "string"}, "description": "Some names."},
                "fields": {"type": "array", "description": "The fields.", "items": {
                    "type": "object",
                    "properties": {"label": {"type": "string", "description": "The label."}, "text": {"type": "string"}},
                    "required": ["text"],
                }},
            }, "required": ["limit"]},
        });
        assert_eq!(
            tool_detail(&tool),
            "\
list_crash_reports

List reports. Use it after a crash.

Arguments (key=value after the name in `tether call list_crash_reports`, or --args '<json>'):
  fields  array of object, optional
      The fields.
      Each item has:
        label  string, optional
            The label.
        text  string, required
  kind  string, optional
      Which reports.
      One of: crash, hang.
  limit  integer, required
      At most this many.
  names  array of string, optional
      Some names."
        );
        let bare = json!({"name": "get_alert", "description": "Read the alert.", "inputSchema": {"type": "object", "properties": {}}});
        assert!(tool_detail(&bare).ends_with("Arguments: none."));
    }

    #[test]
    fn tool_lines_are_one_sentence_each() {
        let tools = vec![
            json!({"name": "tap", "description": "Tap a point. Prefer a label."}),
            json!({"name": "list_devices", "description": "List devices."}),
        ];
        assert_eq!(
            tool_lines(&tools),
            ["tap           Tap a point", "list_devices  List devices"]
        );
    }
}
