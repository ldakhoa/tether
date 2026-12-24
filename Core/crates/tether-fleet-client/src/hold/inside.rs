//! The `tether-fleet device` commands that act inside the held device: the steps of
//! [`crate::steps`] and `shell`. Each has options of its own, some with a name that another device
//! command uses for something else, so they are read apart from the other commands.

use serde_json::{Map, Value};
use tether_hub_link::agent::guest as inside;
use tether_hub_link::lease::commands::{
    self, DEFAULT_SECONDS, MAX_INPUT_BYTES, MAX_SECONDS, NO_TERMINAL,
};
use tether_hub_link::refusal::Code;

use super::client::{Outcome, call, clean, lost, number, open, report, resolve, usage};
use super::exit;
use super::holder::shell_arguments;
use super::store::Store;
use super::wire::{Shell, exchange_printing};
use crate::fleet_mcp::devices::commands::RUN_IN_GUEST;
use crate::fleet_mcp::devices::guest;
use crate::problem::Problem;
use crate::spec::{self, Opt, Parsed};
use crate::steps::{self, Step};

const SHELL: &str = "shell";
const SHELL_USAGE: &str = "[--stdin] [--timeout SECONDS] -- COMMAND [ARGUMENT…]";
const SHELL_OPTIONS: &[Opt] = &[
    Opt::flag(
        "stdin",
        "Give the command what this one reads, up to 8 MiB.",
    ),
    Opt::value(
        "timeout",
        "seconds",
        "End the command after this long, 1 to 600 seconds. Default 60.",
    ),
];
/// The options that every one of these commands takes, from those of `tether-fleet device`.
const COMMON: &[&str] = &["hub", "token-file", "json", "help", "name"];

/// Runs the command that `args` names, or gives none when it is not one of these.
pub(super) fn run(args: &[String]) -> Option<Outcome> {
    let verb = verb(args)?;
    if verb == SHELL {
        return Some(shell(args));
    }
    steps::find(verb).map(|found| step(args, found))
}

/// The word after `device`, found before the options are read.
fn verb(args: &[String]) -> Option<&str> {
    let mut words = args.iter();
    let mut device = false;
    while let Some(word) = words.next() {
        match word.as_str() {
            "--" => return None,
            "--name" | "-n" | "--hub" | "--token-file" => {
                words.next();
            }
            word if word.starts_with('-') => {}
            "device" if !device => device = true,
            word => return device.then_some(word),
        }
    }
    None
}

/// The options and words after the command's name. None when its help was asked for and shown.
fn read(
    args: &[String],
    name: &str,
    text: (&str, &str),
    options: &'static [Opt],
) -> Result<Option<Parsed>, Problem> {
    let known: Vec<&Opt> = super::OPTIONS
        .iter()
        .filter(|option| COMMON.contains(&option.long))
        .chain(options)
        .collect();
    let parsed = spec::parse(args, &known).map_err(|error| wrong(name, &error))?;
    if parsed.has("help") {
        let (usage, summary) = text;
        println!("tether-fleet device {name} {usage}\n\n{summary}\n\nOptions:");
        for option in known {
            let value = option
                .value
                .map(|value| format!(" <{value}>"))
                .unwrap_or_default();
            println!("  --{}{value}\n      {}", option.long, option.help);
        }
        return Ok(None);
    }
    if let Some(option) = known
        .iter()
        .find(|option| parsed.values(option.long).len() > 1)
    {
        return Err(wrong(name, &format!("pass --{} only once", option.long)));
    }
    Ok(Some(parsed.after(2)))
}

fn wrong(name: &str, error: &str) -> Problem {
    usage(format!("{error}; see tether-fleet device {name} --help"))
}

fn step(args: &[String], step: &'static Step) -> Outcome {
    let text = (step.usage, step.summary);
    let Some(parsed) = read(args, step.name, text, step.options)? else {
        return Ok(exit::OK);
    };
    let (tool, arguments) = tool_call(step, &parsed)?;
    let store = Store::open().map_err(usage)?;
    let name = resolve(&store, parsed.value("name"))?;
    let json = parsed.has("json");
    let mut answer = call(&store, &name, tool, arguments)?;
    if answer.code == exit::OK && !json {
        answer.text = answer.text.as_deref().map(readable);
    }
    Ok(report(&answer, json))
}

/// The call for the holder. What the device would refuse is said here, before anything is sent.
fn tool_call(step: &Step, parsed: &Parsed) -> Result<(&'static str, Map<String, Value>), Problem> {
    let error = |error: String| wrong(step.name, &error);
    if !parsed.rest.is_empty() {
        return Err(error("unexpected `--`".into()));
    }
    steps::at_most(parsed, step.max_positionals).map_err(error)?;
    let (operation, mut arguments) = (step.build)(parsed).map_err(error)?;
    // A payload file made for one app names it.
    if operation == "send_push_notification"
        && !arguments.contains_key("bundle_id")
        && let Some(app) = arguments["payload"].get("Simulator Target Bundle").cloned()
    {
        arguments.insert("bundle_id".into(), app);
    }
    if let Some(complaint) = inside::complaint(operation, &arguments) {
        return Err(usage(format!(
            "{complaint} See tether-fleet device {} --help.",
            step.name
        )));
    }
    guest::call_of(operation, arguments)
        .ok_or_else(|| usage("unknown device command; try tether-fleet device --help"))
}

fn shell(args: &[String]) -> Outcome {
    let summary = "Run one command inside the held Android emulator, never on the Mac. Its output and exit status are this command's own.\nOnly an emulator that is deleted with its hold takes one: device connect NAME --platform android --capabilities single_use --boot --allow-guest-commands.\nFor a pipe: tether-fleet device shell -- sh -c 'ps -A | grep example'";
    let Some(parsed) = read(args, SHELL, (SHELL_USAGE, summary), SHELL_OPTIONS)? else {
        return Ok(exit::OK);
    };
    if !parsed.positionals.is_empty() {
        return Err(wrong(SHELL, "put `--` before the command"));
    }
    if parsed.rest.is_empty() {
        return Err(Problem::new(Code::Usage, NO_TERMINAL));
    }
    let seconds = number(&parsed, "timeout", 1..=u64::from(MAX_SECONDS))?
        .unwrap_or_else(|| DEFAULT_SECONDS.into());
    let input = if parsed.has("stdin") {
        input(&mut std::io::stdin().lock())?
    } else {
        Vec::new()
    };
    commands::check(&parsed.rest, input.len() as u64, seconds as u32)
        .map_err(|code| usage(commands::refused(code).message))?;
    let store = Store::open().map_err(usage)?;
    let name = resolve(&store, parsed.value("name"))?;
    let json = parsed.has("json");
    let arguments = shell_arguments(&parsed.rest, &input, seconds);
    let (mut stream, request) = open(&store, &name, RUN_IN_GUEST, arguments)?;
    // From here a Control-C ends this process, and the holder ends the command with it.
    let ended = exchange_printing(
        &mut stream,
        &request,
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
    );
    drop(stream);
    Ok(match ended {
        // The command's own exit status, with nothing added to what it printed.
        Shell::Answered(answer) if answer.outcome == "done" => answer.code,
        Shell::Answered(answer) => report(&answer, json),
        Shell::Lost => report(&lost(&name, RUN_IN_GUEST, &request.arguments), json),
        Shell::Unwritable => Problem::new(
            Code::ActionFailed,
            "Cannot write the command's output here, so the command was ended.",
        )
        .report("tether-fleet", json),
    })
}

/// What the command reads, whole, so that a slow writer on this side does not use up its time.
fn input(source: &mut impl std::io::Read) -> Result<Vec<u8>, Problem> {
    use std::io::Read;
    let mut input = Vec::new();
    source
        .take(MAX_INPUT_BYTES + 1)
        .read_to_end(&mut input)
        .map_err(|_| usage("could not read stdin"))?;
    if input.len() as u64 > MAX_INPUT_BYTES {
        return Err(usage("a command reads at most 8 MiB"));
    }
    Ok(input)
}

/// What a person reads instead of the JSON of a reading step. Everything in it comes from the
/// device, so no field may start a line of its own.
fn readable(text: &str) -> String {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return text.to_owned();
    };
    let field = |row: &Value, key: &str| match &row[key] {
        Value::Null => "-".to_owned(),
        Value::String(text) => clean(text),
        other => clean(&other.to_string()),
    };
    let list = |key: &str, none: &str, line: &dyn Fn(&Value) -> String| {
        let rows = value[key].as_array()?;
        let mut lines: Vec<String> = rows.iter().map(line).collect();
        if lines.is_empty() {
            lines.push(none.into());
        }
        if value["cut"] == true {
            lines.push("There was more than this.".into());
        }
        Some(lines.join("\n"))
    };
    let apps = |app: &Value| {
        let running = if app["running"] == true {
            "  running"
        } else {
            ""
        };
        format!(
            "{}  {} {}{running}",
            field(app, "bundleId"),
            field(app, "name"),
            field(app, "version")
        )
    };
    let permission = |row: &Value| {
        format!(
            "{:<24} {}",
            field(row, "service"),
            field(row, "authorization")
        )
    };
    let entry = |row: &Value| {
        let message = one_line(row["message"].as_str().unwrap_or_default());
        format!(
            "{} {:<6} {}[{}] {message}",
            field(row, "time"),
            field(row, "level"),
            field(row, "process"),
            field(row, "pid")
        )
    };
    let report = |row: &Value| {
        format!(
            "{}  {}  {:<10} {}",
            field(row, "id"),
            field(row, "date"),
            field(row, "kind"),
            field(row, "process")
        )
    };
    if let Some(text) = list("apps", "No apps.", &apps)
        .or_else(|| list("permissions", "No permissions recorded.", &permission))
        .or_else(|| list("entries", "No log lines.", &entry))
        .or_else(|| list("reports", "No reports.", &report))
    {
        return text;
    }
    if let Some(app) = value.get("app") {
        return if app.is_null() {
            "No app is in front.".into()
        } else {
            format!("{}  {}", field(app, "bundleId"), field(app, "name"))
        };
    }
    if let Some(settings) = value["settings"].as_object() {
        let mut lines = vec![
            format!("{:<24} {}", "language", field(&value, "language")),
            format!("{:<24} {}", "region", field(&value, "region")),
        ];
        lines.extend(
            settings
                .iter()
                .filter(|(_, setting)| setting["supported"] == true)
                .map(|(name, setting)| format!("{:<24} {}", clean(name), field(setting, "value"))),
        );
        if value["readFailed"] == true {
            lines.push("Some settings could not be read.".into());
        }
        return lines.join("\n");
    }
    if let Some(summary) = value["summary"].as_str() {
        let mut parts = vec![summary.to_owned()];
        parts.extend(value["original"].as_str().map(str::to_owned));
        if value["cut"] == true {
            parts.push("The report was longer than this.".into());
        }
        return parts.join("\n\n");
    }
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| text.to_owned())
}

fn one_line(text: &str) -> String {
    text.replace(char::is_control, " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    /// The tool call that a command line leads to, or the sentence of its refusal.
    fn read_call(words: &[&str]) -> Result<Value, String> {
        let args = args(words);
        let step = verb(&args).and_then(steps::find).ok_or("no step")?;
        let parsed = read(&args, step.name, ("", ""), step.options)
            .map_err(|problem| problem.message().to_owned())?
            .ok_or("help")?;
        tool_call(step, &parsed)
            .map(|(tool, arguments)| json!([tool, arguments]))
            .map_err(|problem| problem.message().to_owned())
    }

    #[test]
    fn every_command_becomes_the_call_of_its_tool() {
        let app = "com.example.Notes";
        for (words, tool, arguments) in [
            (
                vec!["apps", "--system", "--running"],
                "device_app",
                json!({"action":"list","include_system":true,"running_only":true}),
            ),
            (
                vec!["foreground"],
                "device_app",
                json!({"action":"foreground"}),
            ),
            (
                vec!["uninstall", app],
                "device_app",
                json!({"action":"uninstall","bundle_id":app}),
            ),
            (
                vec!["permissions", "list", app],
                "device_app",
                json!({"action":"permissions","bundle_id":app}),
            ),
            (
                vec!["permissions", "grant", "photos", app],
                "device_app",
                json!({"action":"grant_permission","service":"photos","bundle_id":app}),
            ),
            (
                vec!["permissions", "revoke", "camera", app],
                "device_app",
                json!({"action":"revoke_permission","service":"camera","bundle_id":app}),
            ),
            (
                vec!["permissions", "reset", "all", app],
                "device_app",
                json!({"action":"reset_permission","service":"all","bundle_id":app}),
            ),
            (
                vec!["defaults", app],
                "device_app",
                json!({"action":"get_defaults","bundle_id":app}),
            ),
            (
                vec!["defaults", app, "set", "tour", "false"],
                "device_app",
                json!({"action":"set_default","bundle_id":app,"key":"tour","value":false}),
            ),
            (
                vec![
                    "defaults",
                    app,
                    "delete",
                    "tour",
                    "--domain",
                    "group.com.example.app",
                ],
                "device_app",
                json!({"action":"delete_default","bundle_id":app,"key":"tour","domain":"group.com.example.app"}),
            ),
            (
                vec!["settings"],
                "device_state",
                json!({"action":"settings"}),
            ),
            (
                vec!["settings", "set", "appearance", "dark"],
                "device_state",
                json!({"action":"set","setting":"appearance","value":"dark"}),
            ),
            (
                vec!["language", "fr", "--region", "CA"],
                "device_state",
                json!({"action":"language","language":"fr","region":"CA"}),
            ),
            (
                vec!["timezone", "Asia/Singapore"],
                "device_state",
                json!({"action":"time_zone","zone":"Asia/Singapore"}),
            ),
            (
                vec!["location", "set", "59.5,-18"],
                "device_state",
                json!({"action":"location","latitude":59.5,"longitude":-18}),
            ),
            (
                vec!["location", "clear"],
                "device_state",
                json!({"action":"clear_location"}),
            ),
            (
                vec!["location", "route", "1,2", "3,4", "--speed", "2"],
                "device_state",
                json!({"action":"route","points":[{"latitude":1,"longitude":2},{"latitude":3,"longitude":4}],"speed":2}),
            ),
            (
                vec!["status-bar", "clean", "--time", "9:41"],
                "device_state",
                json!({"action":"status_bar","clean":true,"time":"9:41"}),
            ),
            (
                vec!["status-bar", "clear"],
                "device_state",
                json!({"action":"clear_status_bar"}),
            ),
            (
                vec!["push", app, "--title", "Hello"],
                "device_state",
                json!({"action":"push","bundle_id":app,"payload":{"aps":{"alert":{"title":"Hello"}}}}),
            ),
            (
                vec!["keychain", "reset"],
                "device_state",
                json!({"action":"reset_keychain"}),
            ),
            (
                vec!["biometric", "face-id", "match"],
                "device_state",
                json!({"action":"biometric","sensor":"face_id","event":"match"}),
            ),
            (
                vec!["memory-warning"],
                "device_state",
                json!({"action":"memory_warning"}),
            ),
            (
                vec!["sms", "5550100", "See", "you"],
                "device_state",
                json!({"action":"sms","number":"5550100","text":"See you"}),
            ),
            (
                vec!["incoming-call", "5550100"],
                "device_state",
                json!({"action":"ring_call","number":"5550100"}),
            ),
            (
                vec!["incoming-call", "end", "5550100"],
                "device_state",
                json!({"action":"end_call","number":"5550100"}),
            ),
            (
                vec!["logs", "--process", "Notes", "--last", "60"],
                "device_logs",
                json!({"action":"read","process":"Notes","last_seconds":60}),
            ),
            (
                vec!["crashes", "--app", "Notes", "--wait", "5"],
                "device_logs",
                json!({"action":"crashes","app":"Notes","wait_seconds":5}),
            ),
            (
                vec!["crash", "--latest", "--raw"],
                "device_logs",
                json!({"action":"crash","latest":true,"raw":true}),
            ),
        ] {
            let line = [vec!["device", "--name", "logs"], words].concat();
            assert_eq!(read_call(&line), Ok(json!([tool, arguments])), "{line:?}");
        }
        // A payload made for one app says which.
        let payload = r#"{"Simulator Target Bundle":"com.example.Notes","aps":{"alert":"Hello"}}"#;
        let call = read_call(&["device", "push", payload]).unwrap();
        assert_eq!(call[1]["bundle_id"], "com.example.Notes");
        assert!(read_call(&["device", "push", r#"{"aps":{"alert":"Hello"}}"#]).is_err());
    }

    #[test]
    fn every_command_is_in_the_help_and_none_hides_another() {
        for step in steps::COMMANDS {
            let line = format!("\n  device {}", step.name);
            assert!(super::super::HELP.contains(&line), "{}", step.name);
            let asked = args(&["device", step.name, "--help"]);
            assert!(
                read(&asked, step.name, ("", ""), step.options)
                    .unwrap()
                    .is_none()
            );
        }
        assert!(super::super::HELP.contains("\n  device shell"));
        for other in ["connect", "launch", "install", "files", "keyboard"] {
            assert!(run(&args(&["device", other])).is_none(), "{other}");
        }
        assert_eq!(verb(&args(&["device", "--name=a", "logs"])), Some("logs"));
        assert_eq!(verb(&args(&["device", "-n", "logs", "tap"])), Some("tap"));
        assert_eq!(verb(&args(&["device", "--", "logs"])), None);
    }

    #[test]
    fn a_wrong_command_is_refused_here_and_names_the_help() {
        for (words, said) in [
            (
                vec!["device", "apps", "extra"],
                "unexpected argument \"extra\"",
            ),
            (vec!["device", "apps", "--clear"], "unknown option --clear"),
            (
                vec!["device", "logs", "--limit", "0"],
                "`limit` is a whole number",
            ),
            (
                vec!["device", "logs", "--limit", "5", "--limit", "6"],
                "only once",
            ),
            (
                vec!["device", "uninstall", "/Users/someone/app"],
                "`bundle_id`",
            ),
            (
                vec!["device", "permissions", "reset", "all"],
                "`bundle_id` is missing",
            ),
            (
                vec!["device", "settings", "set", "posture", "folded"],
                "fold step",
            ),
            (vec!["device", "foreground", "--", "x"], "unexpected `--`"),
        ] {
            let error = read_call(&words).unwrap_err();
            assert!(error.contains(said), "{words:?}: {error}");
            assert!(
                error.contains(&format!("device {} --help", words[1])),
                "{error}"
            );
        }
    }

    #[test]
    fn the_help_of_shell_states_the_limits_the_code_uses() {
        let timeout = SHELL_OPTIONS
            .iter()
            .find(|option| option.long == "timeout")
            .unwrap();
        assert!(timeout.help.contains(&format!(
            "1 to {MAX_SECONDS} seconds. Default {DEFAULT_SECONDS}."
        )));
    }

    #[test]
    fn a_shell_needs_a_command_and_takes_a_bounded_input() {
        let refused = |words: &[&str]| shell(&args(words)).unwrap_err().message().to_owned();
        assert_eq!(refused(&["device", "shell"]), NO_TERMINAL);
        assert_eq!(refused(&["device", "shell", "--"]), NO_TERMINAL);
        assert!(refused(&["device", "shell", "ls"]).contains("put `--` before the command"));
        assert!(refused(&["device", "shell", "--timeout", "601", "--", "ls"]).contains("1 to 600"));
        assert_eq!(input(&mut &b"\x00\xff"[..]).unwrap(), b"\x00\xff");
        assert!(input(&mut std::io::repeat(0)).is_err());
    }

    #[test]
    fn answers_are_shown_as_lines_that_the_device_cannot_forge() {
        let shown = |value: Value| readable(&value.to_string());
        assert_eq!(
            shown(
                json!({"apps":[{"name":"Notes","bundleId":"com.example.Notes","version":"1.2","running":true}],"cut":true})
            ),
            "com.example.Notes  Notes 1.2  running\nThere was more than this."
        );
        assert_eq!(shown(json!({"entries":[],"cut":false})), "No log lines.");
        assert_eq!(
            shown(
                json!({"entries":[{"time":"2026-01-02T03:04:05.000Z","level":"error","process":"Notes","pid":7,"message":"one\ntwo\u{1b}[2J"}],"cut":false})
            ),
            "2026-01-02T03:04:05.000Z error  Notes[7] one two [2J"
        );
        assert_eq!(shown(json!({"app":null})), "No app is in front.");
        assert_eq!(
            shown(
                json!({"settings":{"appearance":{"value":"dark","supported":true},"charger":{"value":null,"supported":false}},"language":"en","region":null,"readFailed":false})
            ),
            format!(
                "{:<24} en\n{:<24} -\n{:<24} dark",
                "language", "region", "appearance"
            )
        );
        assert_eq!(
            shown(json!({"id":"a","summary":"Crashed.","original":"raw","cut":false})),
            "Crashed.\n\nraw"
        );
        assert_eq!(readable("Granted photos."), "Granted photos.");
    }
}
