//! A script is one MCP tool call per line. Record the resolved arguments, never the CLI
//! invocation, connection credentials, tool output or answers to approval prompts.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tether_core::tools::{Tool, call::ParsedCall, user_defaults::looks_secret};

use crate::render;
use crate::session::{Failure, Options, Session, exit, has_property};
use crate::spec::{Action, Cmd, Group, Opt, Parsed, Plan};

pub(crate) const REPLAY: Cmd = Cmd {
    name: "replay",
    group: Group::Touch,
    summary: "Run a saved script in order, stopping at the first failure.",
    usage: "<file|-> [--stream]",
    options: &[Opt::flag(
        "stream",
        "Run each complete stdin line immediately and flush one JSON result per line.",
    )],
    max_positionals: 1,
    notes: r#"Use --save-script <path> on each command to append a step, or write one JSON object per line.

  {"tool":"tap","arguments":{"label":"Sign In"}}
  {"tool":"press_button","arguments":{"button":"home"}}

Use names from `tether tools`. Omit arguments for a tool that takes none. Give the device at replay time with --device or TETHER_DEVICE. A hand-written run_on_devices call must be the only step, without --device, TETHER_DEVICE or --stream. Use - to read standard input. Scripts can be up to 16 MiB. Each step goes through normal approval. --json prints an array of tool results.

With replay - --stream, send one complete JSON object followed by a newline per step. Each line runs before reading the next, with the same session and approvals. Output is always JSON Lines. Earlier steps can already have run when a later line fails. An unterminated line is rejected.

When replaying on one device, the host checks its identity from connection through the last step, including while waiting for approval. Choose again if the device changes. Multi-device calls cannot be recorded. Only replay scripts you trust. Arguments are plain text. Recording potentially sensitive input such as typed text also requires --save-script-input. Leave off --save-script for secrets."#,
    example: "tether tap \"Sign In\" --save-script login.jsonl\n  tether replay login.jsonl --device \"Test iPhone\"",
    build: |parsed| {
        let path = parsed
            .positionals
            .first()
            .filter(|s| !s.is_empty())
            .ok_or("give a script path or - for stdin")?;
        if !parsed.rest.is_empty() {
            return Err("replay takes only a script path".into());
        }
        if parsed.has("stream") && path != "-" {
            return Err("--stream requires - for stdin".into());
        }
        Ok(Plan::of(Action::Replay(path.clone())))
    },
};

pub(crate) fn check_options(parsed: &Parsed, plan: &Plan) -> Result<(), &'static str> {
    if parsed.values("device").len() > 1
        && (parsed.has("save-script") || matches!(plan.action, Action::Replay(_)))
    {
        return Err(ONE_DEVICE);
    }
    match parsed.value("save-script") {
        None if parsed.has("save-script-input") => {
            Err("--save-script-input requires --save-script")
        }
        None => Ok(()),
        Some("" | "-") => Err("--save-script needs a file path"),
        Some(_) if !matches!(plan.action, Action::Tool { .. } | Action::Call { .. }) => {
            Err("--save-script only applies to individual tool calls")
        }
        Some(path) if plan.save_to.as_deref().map(Path::new) == Some(Path::new(path)) => {
            Err("use separate paths for --save-script and --output")
        }
        Some(_) => Ok(()),
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Step {
    tool: String,
    #[serde(default)]
    arguments: Map<String, Value>,
}

// Bound the whole script, including a final unterminated line, before parsing or running it.
const MAX_BYTES: u64 = 16 * 1024 * 1024;

fn read_script(reader: impl Read) -> io::Result<String> {
    let mut text = String::new();
    reader.take(MAX_BYTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_BYTES {
        return Err(io::Error::other("script exceeds 16 MiB"));
    }
    Ok(text)
}

const ONE_DEVICE: &str = "Recording or streaming a script for several devices is not supported. Save the steps for one device at a time.";

// A script gets its recipient at replay time. Rebinding the outer device argument
// cannot redirect the per-device command lists inside run_on_devices.
fn check_recipient(tool: &str, arguments: &Map<String, Value>) -> Result<(), &'static str> {
    if names_its_devices(tool) || arguments.contains_key("devices") {
        return Err(ONE_DEVICE);
    }
    Ok(())
}

fn parse(text: &str) -> Result<Vec<Step>, String> {
    let mut steps = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let number = index + 1;
        // Serde also accepts a struct as a positional array. Require named fields here.
        if !line.starts_with('{') {
            return Err(format!("line {number}: expected one JSON object per line"));
        }
        // Serde's type errors can quote the actual input, which may be private.
        let step: Step = serde_json::from_str(line).map_err(|error| {
            format!(
                "line {number}, column {}: expected a JSON object with tool and optional arguments",
                error.column()
            )
        })?;
        if step.tool.is_empty()
            || step
                .tool
                .contains(|c: char| c.is_control() || c.is_whitespace())
        {
            return Err(format!("line {number}: invalid tool name"));
        }
        if step.arguments.contains_key("devices") && !names_its_devices(&step.tool) {
            return Err(format!("line {number}: {ONE_DEVICE}"));
        }
        if step.arguments.contains_key("device") {
            return Err(format!(
                "line {number}: omit device and use --device on replay"
            ));
        }
        steps.push(step);
    }
    Ok(steps)
}

/// Check structured inputs too, including a batch's inner calls. Arbitrary strings can always
/// contain secrets, so --save-script itself is opt-in and warns that it saves plain text.
fn sensitive(arguments: &Map<String, Value>) -> bool {
    fn nested(value: &Value) -> bool {
        match value {
            Value::Object(map) => sensitive(map),
            Value::Array(items) => items.iter().any(nested),
            _ => false,
        }
    }

    arguments.iter().any(|(key, value)| {
        looks_secret(key)
            || matches!(
                key.as_str(),
                "text" | "content" | "expression" | "payload" | "environment" | "sequence"
            )
            || (key == "arguments" && value.is_array())
            || (key == "key" && value.as_str().is_some_and(looks_secret))
            || (key == "url"
                && value
                    .as_str()
                    .is_some_and(|url| url.contains(['?', '#', '@'])))
            || nested(value)
    })
}

/// Whether the tool's own arguments say which devices it acts on, so that the one device chosen
/// for a replay cannot apply to it.
fn names_its_devices(tool: &str) -> bool {
    Tool::from_name(tool) == Some(Tool::RunOnDevices)
}

pub(crate) struct Recording<'a> {
    path: &'a str,
    file: Option<File>,
    line: Vec<u8>,
}

impl<'a> Recording<'a> {
    pub(crate) fn prepare(
        parsed: &'a Parsed,
        name: &str,
        arguments: &Map<String, Value>,
    ) -> Result<Option<Self>, Failure> {
        let Some(path) = parsed.value("save-script") else {
            return Ok(None);
        };
        check_recipient(name, arguments).map_err(|message| Failure::new(exit::USAGE, message))?;
        // Let the command parser recognize typed input even inside a multiline string.
        // If this client cannot parse the commands, it cannot vouch for their contents.
        let typed = || match Tool::from_name(name) {
            Some(tool @ (Tool::RunSteps | Tool::RunGoal)) => {
                ParsedCall::parse(tool, arguments, Path::new("/"))
                    .map_or(true, |parsed| parsed.call.carries_typed_text())
            }
            _ => false,
        };
        if !parsed.has("save-script-input") && (sensitive(arguments) || typed()) {
            return Err(Failure::new(
                exit::USAGE,
                "This call may contain sensitive input. Omit --save-script or add --save-script-input to save the input in plain text.",
            ));
        }
        let mut arguments = arguments.clone();
        arguments.remove("device");
        let step = Step {
            tool: name.into(),
            arguments,
        };
        let mut line = serde_json::to_vec(&step)
            .map_err(|error| Failure::new(exit::FAILED, error.to_string()))?;
        line.push(b'\n');
        let file = existing(path, &mut line).map_err(|error| {
            Failure::new(exit::FAILED, format!("Cannot record in {path}: {error}"))
        })?;
        Ok(Some(Self { path, file, line }))
    }

    pub(crate) fn append(self) -> Result<(), Failure> {
        // Create a new script only once the first call has succeeded. A concurrent creator
        // must not let us bypass the privacy and format checks on an existing file.
        let file = match self.file {
            Some(file) => Ok(file),
            None => OpenOptions::new()
                .create_new(true)
                .append(true)
                .mode(0o600)
                .open(self.path),
        };
        file.and_then(|mut file| file.write_all(&self.line))
            .map_err(|error| {
                Failure::new(
                    exit::FAILED,
                    format!(
                        "The tool succeeded but could not append to {}: {error}",
                        self.path
                    ),
                )
            })
    }
}

/// Check the open file itself and keep it locked through the call and append. A second
/// recorder fails before acting instead of interleaving steps or waiting through approval.
fn existing(path: &str, line: &mut Vec<u8>) -> io::Result<Option<File>> {
    let file = match OpenOptions::new()
        .read(true)
        .append(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Some(parent) = Path::new(path).parent()
                && !parent.as_os_str().is_empty()
                && !parent.is_dir()
            {
                return Err(error);
            }
            if line.len() as u64 > MAX_BYTES {
                return Err(io::Error::other("script would exceed 16 MiB"));
            }
            return Ok(None);
        }
        result => result?,
    };
    let metadata = file.metadata()?;
    // SAFETY: geteuid takes no arguments and has no preconditions.
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err(io::Error::other(
            "use a private regular file you own (mode 0600)",
        ));
    }
    // SAFETY: the open descriptor belongs to file until it drops, releasing this lock.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let text = read_script(&file)?;
    for step in parse(&text).map_err(io::Error::other)? {
        check_recipient(&step.tool, &step.arguments).map_err(io::Error::other)?;
    }
    if !text.is_empty() && !text.ends_with('\n') {
        line.insert(0, b'\n');
    }
    if (text.len() + line.len()) as u64 > MAX_BYTES {
        return Err(io::Error::other("script would exceed 16 MiB"));
    }
    Ok(Some(file))
}

pub(crate) fn replay(
    path: &str,
    stream: bool,
    options: &Options,
    device: Option<&str>,
    json: bool,
) -> Result<i32, Failure> {
    if device.is_some_and(|name| name.trim().is_empty()) {
        return Err(Failure::new(exit::USAGE, "--device needs a name or id"));
    }
    if stream {
        return stream_steps(options, device);
    }
    let text = if path == "-" {
        read_script(io::stdin().lock())
    } else {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .and_then(|file| {
                if !file.metadata()?.is_file() {
                    return Err(io::Error::other("expected a regular file or - for stdin"));
                }
                read_script(file)
            })
    }
    .map_err(|error| Failure::new(exit::FAILED, format!("Cannot read {path}: {error}")))?;
    let mut steps =
        parse(&text).map_err(|error| Failure::new(exit::USAGE, format!("{path}: {error}")))?;
    if steps.is_empty() {
        return Err(Failure::new(exit::USAGE, "The script contains no steps."));
    }
    let total = steps.len();
    let mut session = if let Some(index) =
        steps.iter().position(|step| names_its_devices(&step.tool))
    {
        // One self-contained call pins its own recipients in run_on_devices.
        // It cannot change the recipient of an earlier or later step.
        if total != 1 || device.is_some() {
            return Err(Failure::new(
                exit::USAGE,
                format!(
                    "Step {} of {total} ({}) names its own devices. Replay it alone without --device or TETHER_DEVICE.",
                    index + 1,
                    steps[index].tool
                ),
            ));
        }
        Session::open(options)?
    } else {
        Session::open_script(options, device)?
    };
    // Check all tools before the first side effect. For newer tools the server's own
    // validator is authoritative, as with `tether call`.
    for (index, step) in steps.iter_mut().enumerate() {
        let number = index + 1;
        prepare_step(&session, step, device, &format!("Step {number} of {total}"))?;
    }

    // Stream even large image results without keeping the whole run in memory.
    let mut code = exit::OK;
    if json {
        println!("[");
    }
    for (index, step) in steps.into_iter().enumerate() {
        eprintln!("Step {} of {total} ({})", index + 1, step.tool);
        let result = match session.call(&step.tool, step.arguments) {
            Ok(result) => result,
            Err(failure) => {
                code = crate::fail(&failure);
                break;
            }
        };
        if json && index != 0 {
            println!(",");
        }
        code = render::show(
            &result,
            &render::Output {
                tool: &step.tool,
                json,
                save_to: None,
                path_only: false,
            },
        );
        if code != exit::OK {
            break;
        }
    }
    if json {
        println!("]");
    }
    Ok(code)
}

fn prepare_step(
    session: &Session,
    step: &mut Step,
    device: Option<&str>,
    context: &str,
) -> Result<(), Failure> {
    let schema = session
        .require(&step.tool)
        .map_err(|failure| Failure::new(failure.code, format!("{context}: {}", failure.message)))?;
    if let Some(device) = device
        && has_property(schema, "device")
    {
        step.arguments.insert("device".into(), json!(device));
    } else if schema
        .pointer("/inputSchema/required")
        .and_then(Value::as_array)
        .is_some_and(|keys| keys.iter().any(|key| key == "device"))
    {
        return Err(Failure::new(
            exit::USAGE,
            format!(
                "{context} ({}) requires --device or TETHER_DEVICE.",
                step.tool
            ),
        ));
    }
    if let Some(tool) = Tool::from_name(&step.tool) {
        // Only check syntax locally. The server expands ~ under its own home directory.
        ParsedCall::parse(tool, &step.arguments, Path::new("/"))
            .map_err(|error| Failure::new(exit::USAGE, format!("{context}: {error}")))?;
    }
    Ok(())
}

// A newline is the producer's commit boundary. Never try to repair a partial
// tool call on disconnect. Reading in lockstep also bounds queued input.
fn stream_steps(options: &Options, device: Option<&str>) -> Result<i32, Failure> {
    let mut input = io::stdin().lock().take(MAX_BYTES + 1);
    let mut output = io::stdout().lock();
    let mut session = Session::open_script(options, device)?;
    let mut line = String::new();
    let mut number = 0;
    let mut executed = false;
    loop {
        line.clear();
        let n = input
            .read_line(&mut line)
            .map_err(|err| Failure::new(exit::FAILED, format!("Cannot read stdin: {err}")))?;
        if n == 0 {
            break;
        }
        number += 1;
        if input.limit() == 0 {
            return Err(Failure::new(exit::FAILED, "script exceeds 16 MiB"));
        }
        if !line.ends_with('\n') {
            return Err(Failure::new(
                exit::USAGE,
                format!("Step {number}: incomplete line, missing newline."),
            ));
        }
        let Some(mut step) = parse(&line)
            .map_err(|err| Failure::new(exit::USAGE, format!("stdin line {number}: {err}")))?
            .pop()
        else {
            continue;
        };
        check_recipient(&step.tool, &step.arguments)
            .map_err(|message| Failure::new(exit::USAGE, format!("Step {number}: {message}")))?;
        prepare_step(&session, &mut step, device, &format!("Step {number}"))?;
        let result = session.call(&step.tool, step.arguments)?;
        let code = render::result_code(&result);
        writeln!(output, "{result}")
            .and_then(|_| output.flush())
            .map_err(|err| Failure::new(exit::FAILED, format!("Cannot write result: {err}")))?;
        executed = true;
        if code != exit::OK {
            return Ok(code);
        }
    }
    if !executed {
        return Err(Failure::new(exit::USAGE, "The script contains no steps."));
    }
    Ok(exit::OK)
}
