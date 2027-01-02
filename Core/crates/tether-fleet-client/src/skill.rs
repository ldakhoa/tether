//! The agent skill that ships inside the programs, and the files of one installed copy of it.
//! `tether skill` and `tether-fleet setup agent` both write and recognise them here.
//!
//! An install writes a small manifest next to the files naming each one it wrote, with its
//! SHA-256. The manifest is how a later install knows a folder is its own, and how a removal
//! knows which files are still as they were written.

pub mod cloud;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::Path;

use serde_json::{Value, json};

/// The skill's files, by name inside its folder.
pub const FILES: &[(&str, &str)] = &[
    (
        "SKILL.md",
        include_str!("../../tether-cli/skill/tether/SKILL.md"),
    ),
    (
        "reference.md",
        include_str!("../../tether-cli/skill/tether/reference.md"),
    ),
];

/// The folder name the skill lives in, which is also its `name`.
pub const FOLDER: &str = "tether";

/// What an install records, inside the skill's folder.
pub const MANIFEST: &str = ".tether-skill.json";

/// The longest manifest read.
const MAX_MANIFEST: u64 = 64 * 1024;

/// What stands where the skill's folder would be.
#[derive(Debug, PartialEq, Eq)]
pub enum State {
    Absent,
    /// A folder an earlier install wrote, with the files its manifest names.
    Ours(Vec<String>),
    /// A folder with files no manifest of ours names; the files are listed.
    Foreign(Vec<String>),
    /// Something that is not an ordinary folder.
    Blocked(String),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    pub files: Vec<String>,
    /// Which program wrote the folder, such as `tether 1.2.0`.
    pub installed_by: String,
    /// The SHA-256 of each file as it was written. Empty from an install that recorded none.
    pub digests: BTreeMap<String, String>,
    /// The agents that were set up to read this folder, when one folder serves several.
    pub agents: Vec<String>,
}

pub fn digest(bytes: &[u8]) -> String {
    let hash = ring::digest::digest(&ring::digest::SHA256, bytes);
    hash.as_ref().iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The manifest of `folder`, or `None` when there is no usable one.
pub fn read_manifest(folder: &Path) -> Option<Manifest> {
    let path = folder.join(MANIFEST);
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_MANIFEST {
        return None;
    }
    let value: Value = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
    let files = value
        .get("files")?
        .as_array()?
        .iter()
        .map(|name| {
            let name = name.as_str()?;
            // A manifest is data on disk: only plain file names inside the folder count.
            let plain = !name.is_empty()
                && name != "."
                && name != ".."
                && !name.contains(['/', '\\'])
                && name != MANIFEST;
            plain.then(|| name.to_owned())
        })
        .collect::<Option<Vec<_>>>()?;
    let text = |value: &Value| value.as_str().map(str::to_owned);
    Some(Manifest {
        files,
        installed_by: value.get("installed_by").and_then(text).unwrap_or_default(),
        digests: value
            .get("sha256")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(name, digest)| Some((name.clone(), text(digest)?)))
            .collect(),
        agents: value
            .get("agents")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(text)
            .collect(),
    })
}

/// The text of a manifest for a folder that holds [`FILES`] with the digests given.
pub fn manifest_text(
    installed_by: &str,
    digests: &BTreeMap<String, String>,
    agents: &[String],
) -> String {
    let names: Vec<&str> = FILES.iter().map(|(name, _)| *name).collect();
    let mut value = json!({
        "installed_by": installed_by,
        "files": names,
        "sha256": digests,
    });
    if !agents.is_empty() {
        value["agents"] = json!(agents);
    }
    let mut text = serde_json::to_string_pretty(&value).unwrap_or_default();
    text.push('\n');
    text
}

/// The digests of the files as this program would write them.
pub fn digests() -> BTreeMap<String, String> {
    FILES
        .iter()
        .map(|(name, content)| ((*name).to_owned(), digest(content.as_bytes())))
        .collect()
}

pub fn inspect(folder: &Path) -> Result<State, String> {
    let shown = folder.display();
    let metadata = match fs::symlink_metadata(folder) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(State::Absent),
        Err(error) => return Err(format!("cannot look at {shown}: {error}")),
    };
    if metadata.file_type().is_symlink() {
        return Ok(State::Blocked(format!(
            "{shown} is a symbolic link; remove it first"
        )));
    }
    if !metadata.is_dir() {
        return Ok(State::Blocked(format!(
            "{shown} is not a folder; remove it first"
        )));
    }
    let listed = read_manifest(folder).map(|manifest| manifest.files);
    let mut foreign = Vec::new();
    let cannot = |error| format!("cannot read {shown}: {error}");
    for entry in fs::read_dir(folder).map_err(cannot)? {
        let name = entry
            .map_err(cannot)?
            .file_name()
            .to_string_lossy()
            .into_owned();
        let ours = listed
            .as_ref()
            .is_some_and(|names| name == MANIFEST || names.contains(&name));
        if !ours {
            foreign.push(name);
        }
    }
    foreign.sort();
    if !foreign.is_empty() {
        return Ok(State::Foreign(foreign));
    }
    Ok(State::Ours(listed.unwrap_or_default()))
}

/// Writes `content` to `folder/name` so a reader sees the old file or the new one, never half.
pub fn write_atomically(folder: &Path, name: &str, content: &str) -> Result<(), String> {
    let temporary = folder.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, folder.join(name))
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "cannot write {}: {error}",
            folder.join(name).display()
        ));
    }
    Ok(())
}
