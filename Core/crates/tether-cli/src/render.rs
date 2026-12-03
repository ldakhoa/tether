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

/// Prints the result and returns the exit status.
pub fn show(result: &Value, output: &Output) -> i32 {
    let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
    let texts = texts(result);
    let code = if !is_error {
        exit::OK
    } else if texts
        .first()
        .is_some_and(|t| t.starts_with(DECLINED_PREFIX))
    {
        exit::DECLINED
    } else {
        exit::FAILED
    };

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
            write_text(true, text);
        }
        return code;
    }

    let saved = match save_images(result, output.tool, output.save_to) {
        Ok(saved) => saved,
        Err(message) => {
            eprintln!("tether: {message}");
            return exit::FAILED;
        }
    };
    let to_stderr = output.path_only && !saved.is_empty();
    for text in texts {
        write_text(to_stderr, text);
    }
    for path in &saved {
        write_text(false, &path.to_string_lossy());
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn extensions_follow_the_mime_type() {
        assert_eq!(extension_for("image/png"), "png");
        assert_eq!(extension_for("image/jpeg"), "jpg");
        assert_eq!(extension_for("image/webp"), "webp");
    }
}
