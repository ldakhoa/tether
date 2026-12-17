//! What a tool's result looks like on the terminal: text as it came, images saved to files,
//! or the result itself as JSON.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::Value;

use crate::session::exit;

/// How the server words a refused approval ("The user declined to install Notes on …") and a
/// refused hand-off. It reports both as an ordinary tool error, so the words are all there is.
pub const DECLINED_PREFIX: &str = "The user declined to ";

/// How the server words a call that needed a person when nobody could be asked.
pub use tether_core::terminal::NOBODY_HERE_PREFIX;

pub struct Output<'a> {
    pub tool: &'a str,
    pub json: bool,
    /// `-o`: a file, or a folder to put a default-named file in.
    pub save_to: Option<&'a str>,
    /// Print only the saved files' paths on stdout; the tool's text goes to stderr.
    pub path_only: bool,
}

pub fn print_json(value: &Value) {
    let text = if std::io::stdout().is_terminal() {
        serde_json::to_string_pretty(value)
    } else {
        serde_json::to_string(value)
    };
    println!("{}", text.unwrap_or_default());
}

fn blocks<'a>(result: &'a Value, kind: &str) -> impl Iterator<Item = &'a Value> {
    let kind = kind.to_owned();
    result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(move |b| b.get("type").and_then(Value::as_str) == Some(kind.as_str()))
}

pub fn texts(result: &Value) -> Vec<&str> {
    blocks(result, "text")
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect()
}

fn extension_for(mime: &str) -> String {
    match mime {
        "image/png" => "png".into(),
        "image/jpeg" | "image/jpg" => "jpg".into(),
        other => other.rsplit('/').next().unwrap_or("bin").to_owned(),
    }
}

fn default_name(tool: &str, extension: &str, folder: &Path, index: Option<usize>) -> PathBuf {
    let label = if tool == "screenshot" {
        "screenshot".to_owned()
    } else {
        tool.replace('_', "-")
    };
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let suffix = index.map(|i| format!("-{}", i + 1)).unwrap_or_default();
    let base = format!("tether-{label}-{stamp}{suffix}");
    let first = folder.join(format!("{base}.{extension}"));
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|n| folder.join(format!("{base}-{n}.{extension}")))
        .find(|p| !p.exists())
        .expect("some number is free")
}

/// Writes every image of the result to a file and returns the paths.
pub fn save_images(
    result: &Value,
    tool: &str,
    save_to: Option<&str>,
) -> Result<Vec<PathBuf>, String> {
    let images: Vec<&Value> = blocks(result, "image").collect();
    let mut saved = Vec::new();
    for (index, image) in images.iter().enumerate() {
        let data = image
            .get("data")
            .and_then(Value::as_str)
            .ok_or("an image in the result has no data")?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| format!("an image in the result is not valid base64: {e}"))?;
        let mime = image
            .get("mimeType")
            .and_then(Value::as_str)
            .unwrap_or("image/png");
        let extension = extension_for(mime);
        let numbered = (images.len() > 1).then_some(index);
        let path = match save_to {
            Some(target) if !Path::new(target).is_dir() => {
                let target = Path::new(target);
                match numbered {
                    None => target.to_path_buf(),
                    Some(i) => {
                        let stem = target
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let name = match target.extension() {
                            Some(ext) => format!("{stem}-{}.{}", i + 1, ext.to_string_lossy()),
                            None => format!("{stem}-{}", i + 1),
                        };
                        target.with_file_name(name)
                    }
                }
            }
            Some(folder) => default_name(tool, &extension, Path::new(folder), numbered),
            None => default_name(tool, &extension, Path::new("."), numbered),
        };
        std::fs::write(&path, &bytes)
            .map_err(|e| format!("could not write {}: {e}", path.display()))?;
        saved.push(path);
    }
    Ok(saved)
}

/// `get_pasteboard`'s answer, `{"text": ...}`: the text, or `Some(None)` when there is none.
fn pasteboard_text(texts: &[&str]) -> Option<Option<String>> {
    let value: Value = serde_json::from_str(texts.first()?).ok()?;
    match value.get("text")? {
        Value::String(text) => Some(Some(text.clone())),
        Value::Null => Some(None),
        _ => None,
    }
}

fn write_text(to_stderr: bool, text: &str) {
    let text = if text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    };
    let result = if to_stderr {
        std::io::stderr().write_all(text.as_bytes())
    } else {
        std::io::stdout().write_all(text.as_bytes())
    };
    let _ = result;
}

/// Rewrites the tool names in `text` as the commands that run them.
///
/// Tool texts speak to an agent on MCP ("Call describe_ui to see what is available"), where the
/// tool is the thing to call; on the command line the thing to run is `tether elements`, or
/// `tether call <tool>` for a tool without a command. Only whole words that are tool names with
/// an underscore are changed: `tap` and `type` are plain words too, and `include_system` is an
/// argument, not a tool. A name already inside backticks is replaced inside them, and a name
/// after `--allow ` is kept, since that option takes tool names.
pub fn use_commands(text: &str) -> String {
    let names: Vec<&str> = tether_core::tools::Tool::ALL
        .iter()
        .map(|tool| tool.name())
        .filter(|name| name.contains('_'))
        .collect();
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(is_word) {
        let (before, from) = rest.split_at(start);
        let end = from.find(|c: char| !is_word(c)).unwrap_or(from.len());
        let (word, after) = from.split_at(end);
        result.push_str(before);
        // `--allow open_url` names the tool for `tether serve --allow`, which takes tool names.
        if names.contains(&word) && !result.ends_with("--allow ") {
            let command = crate::commands::command_for_tool(word);
            let in_ticks = before.ends_with('`') && after.starts_with('`');
            if in_ticks {
                result.push_str(command.trim_matches('`'));
            } else if let Some((option, rest_after)) = named_option(word, after) {
                // "launch_app with terminate_running" reads as the command with its option.
                result.push_str(&format!("{} {option}`", command.trim_end_matches('`')));
                rest = rest_after;
                continue;
            } else {
                result.push_str(&command);
            }
        } else {
            result.push_str(word);
        }
        rest = after;
    }
    result.push_str(rest);
    result
}

/// Arguments that tool texts name ("launch_app with terminate_running") and that the command
/// line spells as an option of another name: tool, argument, option.
const ARGUMENT_OPTIONS: &[(&str, &str, &str)] = &[
    ("launch_app", "terminate_running", "--restart"),
    ("list_apps", "running_only", "--running"),
    ("list_apps", "include_system", "--system"),
    ("list_crash_reports", "wait_seconds", "--wait"),
    ("read_crash_report", "wait_seconds", "--wait"),
    ("read_crash_report", "latest", "--latest"),
];

/// Values that tool texts name ("incoming_call and action \"end\"") and that the command line
/// takes as a word: tool, phrase, word.
const ARGUMENT_WORDS: &[(&str, &str, &str)] = &[("incoming_call", " and action \"end\"", "end")];

/// When `after` (the text following `tool`) starts with a phrase in [`ARGUMENT_WORDS`], or with
/// " with <argument>" for an argument in [`ARGUMENT_OPTIONS`], what the command line writes and
/// the text after it.
fn named_option<'a>(tool: &str, after: &'a str) -> Option<(&'static str, &'a str)> {
    for (name, phrase, word) in ARGUMENT_WORDS {
        if *name == tool
            && let Some(rest) = after.strip_prefix(phrase)
        {
            return Some((word, rest));
        }
    }
    let named = after.strip_prefix(" with ")?;
    ARGUMENT_OPTIONS
        .iter()
        .filter(|(name, _, _)| *name == tool)
        .find_map(|(_, argument, option)| {
            let rest = named.strip_prefix(argument)?;
            let whole_word = !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_');
            whole_word.then_some((*option, rest))
        })
}

/// Tools whose pictures are already files in the review's folder, which their text names.
const IMAGES_IN_REVIEW_FOLDER: &[&str] = &["request_review", "get_review"];

/// Whether `show` writes the result's images to files: always for a picture the tool made, and for
/// a review's pictures only when `--output` asks for copies.
fn writes_images(tool: &str, save_to: Option<&str>) -> bool {
    save_to.is_some() || !IMAGES_IN_REVIEW_FOLDER.contains(&tool)
}

pub(crate) fn result_code(result: &Value) -> i32 {
    if result.get("isError").and_then(Value::as_bool) != Some(true) {
        return exit::OK;
    }
    let texts = texts(result);
    if texts
        .first()
        .is_some_and(|t| t.starts_with(DECLINED_PREFIX))
    {
        exit::DECLINED
    } else if texts
        .first()
        .is_some_and(|t| t.starts_with(NOBODY_HERE_PREFIX))
    {
        exit::NOBODY_HERE
    } else {
        exit::FAILED
    }
}

/// Prints the result and returns the exit status.
pub fn show(result: &Value, output: &Output) -> i32 {
    let texts = texts(result);
    let code = result_code(result);
    let is_error = code != exit::OK;

    if !is_error
        && output.tool == "manage_browser_clients"
        && let Some(value) = texts
            .first()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
    {
        if output.json {
            print_json(&value);
        } else if let Some(clients) = value["clients"].as_array() {
            if clients.is_empty() {
                println!("No browsers connected.");
            }
            for client in clients {
                let id = client["id"].as_str().unwrap_or_default();
                let name = client["name"].as_str().unwrap_or_default();
                println!(
                    "{}  {}  ({})",
                    id.escape_default(),
                    name.escape_debug(),
                    client["fingerprint"].as_str().unwrap_or_default()
                );
            }
        } else if let Some(url) = value["url"].as_str() {
            println!("New private link: {url}");
            println!("The old link is invalid. Existing pairings still work.");
        } else if let Some(ids) = value["disconnected"].as_array() {
            match ids.len() {
                0 => println!("No browser pairings to revoke."),
                1 => println!("Revoked one browser pairing."),
                n => println!("Revoked {n} browser pairings."),
            }
        } else {
            print_json(&value);
        }
        return code;
    }
    if output.json {
        print_json(result);
        if output.save_to.is_some() && !is_error {
            match save_images(result, output.tool, output.save_to) {
                Ok(paths) => {
                    for path in paths {
                        eprintln!("Saved {}", path.display());
                    }
                }
                Err(message) => {
                    eprintln!("tether: {message}");
                    return exit::FAILED;
                }
            }
        }
        return code;
    }

    if is_error {
        if texts.is_empty() {
            eprintln!("tether: {} failed.", output.tool);
        }
        for text in texts {
            write_text(true, &use_commands(text));
        }
        return code;
    }

    if output.tool == "get_pasteboard"
        && let Some(text) = pasteboard_text(&texts)
    {
        // The text exactly as it is on the device, for a pipe: no newline added, no rewriting.
        match text {
            Some(text) => {
                let _ = std::io::stdout().write_all(text.as_bytes());
            }
            None => eprintln!("The pasteboard holds no text."),
        }
        return code;
    }

    let saved = if !writes_images(output.tool, output.save_to) {
        Vec::new()
    } else {
        match save_images(result, output.tool, output.save_to) {
            Ok(saved) => saved,
            Err(message) => {
                eprintln!("tether: {message}");
                return exit::FAILED;
            }
        }
    };
    let to_stderr = output.path_only && !saved.is_empty();
    for text in texts {
        write_text(to_stderr, &use_commands(text));
    }
    for path in &saved {
        write_text(false, &path.to_string_lossy());
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_pictures_are_copied_only_when_asked() {
        assert!(writes_images("screenshot", None));
        assert!(!writes_images("request_review", None));
        assert!(!writes_images("get_review", None));
        assert!(writes_images("get_review", Some("review.png")));
    }

    #[test]
    fn pasteboard_answers_are_read_as_text_none_or_not_at_all() {
        assert_eq!(
            pasteboard_text(&[r#"{"text":"a\nb"}"#]),
            Some(Some("a\nb".into()))
        );
        assert_eq!(pasteboard_text(&[r#"{"text":null}"#]), Some(None));
        assert_eq!(pasteboard_text(&["Approval was declined."]), None);
        assert_eq!(pasteboard_text(&[]), None);
    }
    use serde_json::json;

    #[test]
    fn declined_is_told_apart_from_failed() {
        let declined = json!({"isError": true, "content": [{"type": "text", "text": "The user declined to install Notes."}]});
        let failed =
            json!({"isError": true, "content": [{"type": "text", "text": "No such app."}]});
        let output = Output {
            tool: "install_app",
            json: true,
            save_to: None,
            path_only: false,
        };
        assert_eq!(show(&declined, &output), exit::DECLINED);
        assert_eq!(show(&failed, &output), exit::FAILED);
        assert_eq!(show(&json!({"content": []}), &output), exit::OK);
    }

    #[test]
    fn nobody_to_ask_has_its_own_exit_code() {
        let nobody = json!({"isError": true, "content": [{"type": "text", "text":
            "Nobody is here to approve the request to open https://example.com: nobody is watching Tether."}]});
        let output = Output {
            tool: "open_url",
            json: true,
            save_to: None,
            path_only: false,
        };
        assert_eq!(show(&nobody, &output), exit::NOBODY_HERE);
        assert_ne!(exit::NOBODY_HERE, exit::DECLINED);
    }

    #[test]
    fn tool_names_become_commands() {
        // `tether serve --allow` takes tool names, so the name after it stays one.
        assert_eq!(
            use_commands("start the daemon with --allow open_url (or --allow all)."),
            "start the daemon with --allow open_url (or --allow all)."
        );
        assert_eq!(
            use_commands(
                "No element with label \"x\" is on screen. Call describe_ui to see what is available."
            ),
            "No element with label \"x\" is on screen. Call `tether elements` to see what is available."
        );
        assert_eq!(
            use_commands("Use set_device_setting, then list_apps."),
            "Use `tether device-settings set`, then `tether apps`."
        );
        // Names without an underscore are plain words, arguments are not tools, and longer
        // words that hold a tool's name are left alone.
        assert_eq!(
            use_commands("tap the field, then type; pass include_system or wait_seconds"),
            "tap the field, then type; pass include_system or wait_seconds"
        );
        assert_eq!(
            use_commands("list_apps_now and my_list_apps and list_apps2"),
            "list_apps_now and my_list_apps and list_apps2"
        );
        assert_eq!(
            use_commands("Run `network_status`, or (network_start)."),
            "Run `tether network status`, or (`tether network start`)."
        );
        assert_eq!(use_commands(""), "");
        // An argument with an option of another name is written as that option.
        assert_eq!(
            use_commands("must be relaunched (launch_app with terminate_running)."),
            "must be relaunched (`tether launch --restart`)."
        );
        assert_eq!(
            use_commands("list_apps with running_only shows it; launch_app with language too"),
            "`tether apps --running` shows it; `tether launch` with language too"
        );
        assert_eq!(
            use_commands("launch_app with terminate_running_later"),
            "`tether launch` with terminate_running_later"
        );
        assert_eq!(use_commands("é read_logs é"), "é `tether logs` é");
        assert_eq!(
            use_commands("or ended with incoming_call and action \"end\"."),
            "or ended with `tether incoming-call end`."
        );
    }

    #[test]
    fn every_named_option_belongs_to_its_tools_command() {
        for (tool, _, option) in ARGUMENT_OPTIONS {
            let command = crate::commands::command_for_tool(tool);
            let name = command.trim_matches('`').trim_start_matches("tether ");
            let cmd = crate::commands::find(name)
                .unwrap_or_else(|| panic!("{tool} has no command of its own"));
            assert!(
                cmd.options
                    .iter()
                    .any(|o| o.long == option.trim_start_matches("--")),
                "`tether {name}` has no {option}"
            );
        }
    }

    #[test]
    fn extensions_follow_the_mime_type() {
        assert_eq!(extension_for("image/png"), "png");
        assert_eq!(extension_for("image/jpeg"), "jpg");
        assert_eq!(extension_for("image/webp"), "webp");
    }
}
