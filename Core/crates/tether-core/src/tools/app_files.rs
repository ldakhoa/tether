//! The app file tools: `list_app_files`, `read_app_file` and `write_app_file`.
//!
//! They show and change the files an installed app keeps in its data container (or in an app
//! group container), to put an app into a state a file produces (a saved document, a cached
//! response, a database) or to see what the app saved. Listing and reading ask no one: they only
//! look. Writing asks the user first, like `download_app_data`, because it changes what an app
//! has stored; the answer can be remembered for the session.
//!
//! Writing does not erase anything that cannot be got back: before a file is replaced, the old one
//! is copied to a folder Tether owns on this Mac (`<caches>/Replaced/<device>/<bundle id>/<time>/…`)
//! and the result says where, so the replacement can be undone with `write_app_file` and the kept
//! file as its `source`. So `write_app_file` is not one of the tools `Tool::erases_data` names.
//!
//! A path is relative to the container and is checked by its spelling here (no `..`, nothing
//! absolute, see [`crate::app_files`]) and again by the backend, which refuses a path whose real
//! location, symlinks followed, is outside the container. A file's content never reaches the
//! activity list: a write is summarised by its path and size only.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::args::{Args, expand_tilde};
use super::catalog::Tool;
use super::{Content, ToolFailure, ToolHost, ToolOutput};
use crate::app_files::*;
use crate::device::DeviceSession;
use crate::model::{DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform};

/// Most entries a listing shows when the agent does not ask for another number.
pub const DEFAULT_LIST_LIMIT: usize = 200;
pub const MAX_LIST_LIMIT: usize = 1000;
/// Text a read returns when the agent does not ask for another number of characters.
pub const DEFAULT_TEXT_CHARS: usize = 20_000;
pub const MAX_TEXT_CHARS: usize = 100_000;
/// How much of a file is fetched to find out whether it is text.
const PROBE_BYTES: u64 = 256 * 1024;
/// The largest image `read_app_file` returns as an image.
const MAX_IMAGE_BYTES: u64 = 4 * 1024 * 1024;
/// The largest file `read_app_file` hands to a caller that cannot see this Mac, a paired browser.
pub const MAX_REMOTE_FILE_BYTES: u64 = 4 * 1024 * 1024;
const FORMATS: [&str; 2] = ["text", "json"];
/// The most text `write_app_file` takes as `content`; a larger file goes in as `source`.
pub const MAX_CONTENT_BYTES: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSort {
    /// Folders first, then by name.
    Name,
    /// Largest first.
    Size,
    /// Newest first.
    Modified,
}

impl FileSort {
    const NAMES: [&'static str; 3] = ["name", "size", "modified"];

    fn as_str(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Size => "size",
            Self::Modified => "modified",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteSource {
    /// The text to write, as sent.
    Text(String),
    /// A file on this Mac to copy in.
    File(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppFilesCall {
    List {
        bundle_id: String,
        container: AppContainer,
        /// A normalized folder path; empty is the container itself.
        path: String,
        limit: usize,
        sort: FileSort,
        /// Answer in JSON only, for a program to read.
        json: bool,
    },
    Read {
        bundle_id: String,
        container: AppContainer,
        path: String,
        /// A folder or file on this Mac to save the whole file to.
        destination: Option<PathBuf>,
        max_chars: usize,
    },
    Write {
        bundle_id: String,
        container: AppContainer,
        path: String,
        source: WriteSource,
    },
}

// MARK: Catalog entries

impl Tool {
    pub fn is_app_files(self) -> bool {
        matches!(
            self,
            Self::ListAppFiles | Self::ReadAppFile | Self::WriteAppFile
        )
    }
}

pub fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::ListAppFiles => "list_app_files",
        Tool::ReadAppFile => "read_app_file",
        Tool::WriteAppFile => "write_app_file",
        other => unreachable!("{other:?} is not an app file tool"),
    }
}

pub fn title(tool: Tool) -> &'static str {
    match tool {
        Tool::ListAppFiles => "List app files",
        Tool::ReadAppFile => "Read app file",
        Tool::WriteAppFile => "Write app file",
        other => unreachable!("{other:?} is not an app file tool"),
    }
}

pub fn description(tool: Tool) -> &'static str {
    match tool {
        Tool::ListAppFiles => {
            "List the files and folders an installed app keeps in its data container (Documents, Library, tmp) on a simulator or an Android emulator, with each one's kind, size and modified time. Give path to look inside a folder, and group to list an app group's shared container instead. Folders come first and then files by name; sort by size or modified to see what is biggest or newest. The list is cut at limit entries and says so. Use it to find what an app saved before read_app_file. On an Android emulator the app must be debuggable. Real iPhones and iPads are not supported yet."
        }
        Tool::ReadAppFile => {
            "Read one file from an installed app's data container on a simulator or an Android emulator. A text file comes back as text, cut at max_chars characters with a note saying how much there is. Any other file is saved on this Mac, in a folder Tether owns or at destination, and the result names the path and size; a small PNG or JPEG also comes back as an image. Give destination to save the whole file, text or not, instead of reading it. Give group to read from an app group's container. Use list_app_files to find the path. On an Android emulator the app must be debuggable."
        }
        Tool::WriteAppFile => {
            "Write one file into an installed app's data container on a simulator or an Android emulator, after the user approves: content is text to write, source is a file on this Mac to copy in, and the folders above the path are created. Copying a file with source asks the user each time unless they chose not to be asked again for this agent, so do not batch many copies expecting one approval; text with content asks as usual. Use it to put the app into a state a file produces (a saved document, a cached response, a database) or to replace a file the app reads. When the path already holds a file, the old file is copied to a folder on this Mac first and the result says where, so the replacement can be undone by writing that copy back with source. The path stays inside the container: .. and absolute paths are refused. A running app may not notice the change until it reads the file again; launch_app with terminate_running starts it fresh. On an Android emulator the app must be debuggable."
        }
        other => unreachable!("{other:?} is not an app file tool"),
    }
}

pub fn input_schema(tool: Tool) -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "device".into(),
        json!({"type": "string", "description": "Device id or name from list_devices. Optional when exactly one device is booted."}),
    );
    properties.insert(
        "bundle_id".into(),
        json!({"type": "string", "description": "Bundle identifier of the installed app, for example com.example.app (the application id on Android). list_apps shows what is installed."}),
    );
    properties.insert(
        "group".into(),
        json!({"type": "string", "description": "An app group identifier such as group.com.example.app, to use that shared container instead of the app's own data container. Not for Android."}),
    );
    let mut required = vec!["bundle_id"];
    match tool {
        Tool::ListAppFiles => {
            properties.insert(
                "path".into(),
                json!({"type": "string", "description": "The folder to list, relative to the container, such as \"Documents\". Leave it out for the top of the container."}),
            );
            properties.insert(
                "limit".into(),
                json!({"type": "integer", "description": format!("The most entries to list. Default {DEFAULT_LIST_LIMIT}, at most {MAX_LIST_LIMIT}."), "minimum": 1, "maximum": MAX_LIST_LIMIT}),
            );
            properties.insert(
                "sort".into(),
                json!({"type": "string", "description": "\"name\" (folders first, then by name; the default), \"size\" (largest first) or \"modified\" (newest first).", "enum": FileSort::NAMES}),
            );
            properties.insert(
                "format".into(),
                json!({"type": "string", "description": "\"text\" (the default) or \"json\" for a program: each entry's name, kind, size in bytes and modified time in seconds since 1970.", "enum": FORMATS}),
            );
        }
        Tool::ReadAppFile => {
            required.push("path");
            properties.insert(
                "path".into(),
                json!({"type": "string", "description": "The file, relative to the container, such as \"Documents/notes.txt\"."}),
            );
            properties.insert(
                "max_chars".into(),
                json!({"type": "integer", "description": format!("The most characters of a text file to return. Default {DEFAULT_TEXT_CHARS}, at most {MAX_TEXT_CHARS}."), "minimum": 1, "maximum": MAX_TEXT_CHARS}),
            );
            properties.insert(
                "destination".into(),
                json!({"type": "string", "description": "Save the whole file on this Mac instead of reading it: an absolute path of a folder (the file keeps its name) or of the file to write. A file already there is kept and the copy gets a free name such as \"notes (2).txt\". Leave it out to read text and to save other files in Tether's own folder."}),
            );
        }
        Tool::WriteAppFile => {
            required.push("path");
            properties.insert(
                "path".into(),
                json!({"type": "string", "description": "The file to write, relative to the container, such as \"Documents/notes.txt\". Folders above it are created."}),
            );
            properties.insert(
                "content".into(),
                json!({"type": "string", "description": format!("The text to write, exactly as it should be saved (up to {} MB). Give this or source.", MAX_CONTENT_BYTES / (1024 * 1024))}),
            );
            properties.insert(
                "source".into(),
                json!({"type": "string", "description": "A file on this Mac to copy in, as an absolute path. Give this or content."}),
            );
        }
        other => unreachable!("{other:?} is not an app file tool"),
    }
    let mut schema = Map::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), Value::Object(properties));
    schema.insert("required".into(), json!(required));
    schema
}

// MARK: Parsing

impl AppFilesCall {
    pub fn parse(tool: Tool, args: &Args, home: &Path) -> Result<Self, ToolFailure> {
        let bundle_id = args.required_string("bundle_id")?.trim().to_owned();
        if bundle_id.is_empty() {
            return Err(args.required_error("bundle_id"));
        }
        let container = AppContainer::from_group(
            args.string("group")?
                .map(|group| group.trim().to_owned())
                .filter(|group| !group.is_empty())
                .as_deref(),
        );
        let path_error =
            |problem: String| ToolFailure::Invalid(format!("{}: {problem}", args.tool));
        Ok(match tool {
            Tool::ListAppFiles => Self::List {
                bundle_id,
                container,
                path: normalize_path(&args.string("path")?.unwrap_or_default())
                    .map_err(path_error)?,
                limit: args
                    .int("limit", 1, MAX_LIST_LIMIT as i64)?
                    .map_or(DEFAULT_LIST_LIMIT, |limit| limit as usize),
                sort: match args.choice("sort", &FileSort::NAMES)? {
                    Some("size") => FileSort::Size,
                    Some("modified") => FileSort::Modified,
                    _ => FileSort::Name,
                },
                json: args.choice("format", &FORMATS)? == Some("json"),
            },
            Tool::ReadAppFile => Self::Read {
                bundle_id,
                container,
                path: normalize_file_path(&args.required_string("path")?).map_err(path_error)?,
                destination: absolute_path(args, "destination", home)?,
                max_chars: args
                    .int("max_chars", 1, MAX_TEXT_CHARS as i64)?
                    .map_or(DEFAULT_TEXT_CHARS, |chars| chars as usize),
            },
            Tool::WriteAppFile => {
                let path =
                    normalize_file_path(&args.required_string("path")?).map_err(path_error)?;
                let content = args.string("content")?;
                let source = absolute_path(args, "source", home)?;
                let source = match (content, source) {
                    (Some(_), Some(_)) => {
                        return Err(path_error(
                            "give \"content\" or \"source\", not both.".into(),
                        ));
                    }
                    (None, None) => {
                        return Err(path_error(
                            "give \"content\" (the text to write) or \"source\" (a file on this Mac to copy in)."
                                .into(),
                        ));
                    }
                    (Some(text), None) => {
                        if text.len() > MAX_CONTENT_BYTES {
                            return Err(args.invalid(
                                "content",
                                &format!(
                                    "at most {} MB of text; write a larger file with \"source\"",
                                    MAX_CONTENT_BYTES / (1024 * 1024)
                                ),
                            ));
                        }
                        WriteSource::Text(text)
                    }
                    (None, Some(file)) => WriteSource::File(file),
                };
                Self::Write {
                    bundle_id,
                    container,
                    path,
                    source,
                }
            }
            other => unreachable!("{other:?} is not an app file tool"),
        })
    }

    /// The line shown in the activity feed while the call runs. A write names its file and size,
    /// never its content.
    pub fn summary(&self) -> String {
        match self {
            Self::List {
                bundle_id, path, ..
            } if path.is_empty() => format!("List files of {bundle_id}"),
            Self::List {
                bundle_id, path, ..
            } => format!("List {path} of {bundle_id}"),
            Self::Read {
                bundle_id, path, ..
            } => format!("Read {path} of {bundle_id}"),
            Self::Write {
                bundle_id,
                path,
                source,
                ..
            } => format!("Write {path} ({}) in {bundle_id}", source.size_text()),
        }
    }

    /// Whether this is a write that copies a file from this Mac (`source`), not text (`content`):
    /// the part of `write_app_file` that is asked every time unless the person stopped the
    /// question (`Tool::asking`).
    pub fn copies_mac_file(&self) -> bool {
        matches!(
            self,
            Self::Write {
                source: WriteSource::File(_),
                ..
            }
        )
    }

    /// For the call that asks first: the question (title, detail) and what is being allowed.
    /// Only a write asks. The detail names the file and how big it is, not what is in it.
    pub fn approval(&self, client: &str, device: &str) -> Option<(String, String, String)> {
        let Self::Write {
            bundle_id,
            container,
            path,
            source,
        } = self
        else {
            return None;
        };
        let what = match source {
            WriteSource::Text(_) => format!("{} of text", source.size_text()),
            // The whole path: the person decides whether this Mac file may leave the Mac.
            WriteSource::File(file) => {
                format!("the file {} ({})", file.display(), source.size_text())
            }
        };
        Some((
            format!("Write {path} in {bundle_id} on {device}?"),
            format!(
                "{client} wants to write {what} to {path} in {} of {bundle_id}.{KEEPS_OLD_FILE}",
                container.phrase()
            ),
            format!("write {path} in {bundle_id}"),
        ))
    }
}

/// How the question about a write says what becomes of a file already there.
pub(super) const KEEPS_OLD_FILE: &str =
    " A file already there is copied to a folder on this Mac first, so it can be put back.";
/// The same for a lease operation, which keeps nothing outside the hold's files.
pub(super) const REPLACES_OLD_FILE: &str = " A file already there is replaced; no copy is kept.";

impl WriteSource {
    /// `12 bytes`, `1.5 KB`; a file that cannot be looked at is shown by its name alone.
    fn size_text(&self) -> String {
        match self {
            Self::Text(text) => size_text(text.len() as u64),
            Self::File(file) => std::fs::metadata(file)
                .map_or_else(|_| "size unknown".into(), |meta| size_text(meta.len())),
        }
    }
}

fn absolute_path(args: &Args, key: &str, home: &Path) -> Result<Option<PathBuf>, ToolFailure> {
    let Some(text) = args.non_empty(key)? else {
        return Ok(None);
    };
    let expanded = expand_tilde(&text, home);
    if !expanded.starts_with('/') {
        return Err(ToolFailure::Invalid(format!(
            "{}: \"{key}\" must be an absolute path on this Mac.",
            args.tool
        )));
    }
    Ok(Some(PathBuf::from(expanded)))
}

// MARK: Running

fn failure(error: DeviceError, device: &DeviceDescriptor) -> ToolFailure {
    match error {
        DeviceError::Unsupported(_) => ToolFailure::Failed(match device.kind {
            DeviceKind::Physical => format!(
                "App files can be listed, read and written on simulators and Android emulators only for now, and {} is a real device.",
                device.name
            ),
            _ => format!(
                "App files cannot be listed, read or written on {}: it does not support it.",
                device.name
            ),
        }),
        other => ToolFailure::from(other),
    }
}

fn mac_failure(what: &str, path: &Path, error: &std::io::Error) -> ToolFailure {
    ToolFailure::Failed(format!("Could not {what} {}: {error}.", path.display()))
}

/// `2026-12-04 18:15`, in the Mac's time zone.
fn date_text(seconds: Option<i64>) -> String {
    seconds
        .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
        .map_or_else(
            || "-".into(),
            |time| {
                time.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            },
        )
}

/// A new folder `<parent>/<time>` (with `-2`, `-3` … when the same second is taken), created.
fn new_timestamped_folder(parent: &Path) -> Result<PathBuf, ToolFailure> {
    std::fs::create_dir_all(parent).map_err(|e| mac_failure("create", parent, &e))?;
    let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
    for attempt in 1..100 {
        let name = if attempt == 1 {
            stamp.clone()
        } else {
            format!("{stamp}-{attempt}")
        };
        let folder = parent.join(name);
        match std::fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(mac_failure("create", &folder, &error)),
        }
    }
    Err(ToolFailure::Failed(format!(
        "Could not find a free folder below {}.",
        parent.display()
    )))
}

/// Where the files an app file tool keeps on this Mac go for one device and app.
fn kept_parent(host: &ToolHost, kind: &str, device: &DeviceDescriptor, bundle_id: &str) -> PathBuf {
    host.paths
        .caches
        .join(kind)
        .join(safe_component(&device.id.to_string()))
        .join(safe_component(bundle_id))
}

/// A caller that cannot see this Mac gets the file itself (see [`send`]).
pub async fn run(
    executor: &super::exec::Executor<'_>,
    device: &DeviceDescriptor,
    call: &AppFilesCall,
) -> Result<ToolOutput, ToolFailure> {
    let host = executor.host;
    let session = host.registry.session(&device.id).await?;
    let session = session.as_ref();
    match call {
        AppFilesCall::List {
            bundle_id,
            container,
            path,
            limit,
            sort,
            json,
        } => {
            list(
                session, device, bundle_id, container, path, *limit, *sort, *json,
            )
            .await
        }
        AppFilesCall::Read {
            bundle_id,
            container,
            path,
            ..
        } if executor.returns_app_files => {
            send(host, session, device, bundle_id, container, path).await
        }
        AppFilesCall::Read {
            bundle_id,
            container,
            path,
            destination,
            max_chars,
        } => match executor.lease_file {
            Some(file) => {
                let pulled = lease_pull(session, device, bundle_id, container, path, file).await;
                lease_reason(session, bundle_id, container, path, pulled).await
            }
            None => {
                read(
                    host,
                    session,
                    device,
                    bundle_id,
                    container,
                    path,
                    destination.as_deref(),
                    *max_chars,
                )
                .await
            }
        },
        AppFilesCall::Write {
            bundle_id,
            container,
            path,
            source,
        } => {
            let written = write(
                executor, session, device, bundle_id, container, path, source,
            )
            .await;
            if executor.lease_file.is_some() {
                lease_reason(session, bundle_id, container, path, written).await
            } else {
                written
            }
        }
    }
}

fn sorted(mut entries: Vec<AppFileEntry>, sort: FileSort) -> Vec<AppFileEntry> {
    let is_folder = |entry: &AppFileEntry| entry.kind == FileKind::Folder;
    let by_name = |a: &AppFileEntry, b: &AppFileEntry| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    };
    match sort {
        FileSort::Name => {
            entries.sort_by(|a, b| is_folder(b).cmp(&is_folder(a)).then_with(|| by_name(a, b)))
        }
        FileSort::Size => entries.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| by_name(a, b))),
        FileSort::Modified => {
            entries.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| by_name(a, b)));
        }
    }
    entries
}

#[allow(clippy::too_many_arguments)]
async fn list(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    bundle_id: &str,
    container: &AppContainer,
    path: &str,
    limit: usize,
    sort: FileSort,
    json: bool,
) -> Result<ToolOutput, ToolFailure> {
    let entries = session
        .list_app_files(bundle_id, container, path)
        .await
        .map_err(|error| failure(error, device))?;
    let total = entries.len();
    let summary = format!(
        "Listed {total} {} of {bundle_id}",
        if total == 1 { "entry" } else { "entries" }
    );
    if json {
        let shown: Vec<Value> = sorted(entries, sort)
            .iter()
            .take(limit)
            .map(|entry| {
                json!({
                    "name": entry.name,
                    "kind": entry.kind.as_str(),
                    "size": entry.size,
                    "modified": entry.modified,
                })
            })
            .collect();
        return Ok(ToolOutput::text(
            json!({"path": path, "total": total, "entries": shown}).to_string(),
        )
        .with_summary(summary));
    }
    let place = if path.is_empty() {
        container.phrase()
    } else {
        format!("{path} in {}", container.phrase())
    };
    if total == 0 {
        return Ok(ToolOutput::text(format!(
            "{place} of {bundle_id} on {} is empty.",
            device.name
        )));
    }
    let shown = sorted(entries, sort);
    let mut lines = vec![format!(
        "{place} of {bundle_id} on {}: {total} {}.",
        device.name,
        if total == 1 { "entry" } else { "entries" }
    )];
    for entry in shown.iter().take(limit) {
        let size = match entry.kind {
            FileKind::Folder => "-".to_owned(),
            _ => size_text(entry.size),
        };
        let suffix = match entry.kind {
            FileKind::Folder => "/",
            FileKind::Link => " (link)",
            FileKind::Other => " (other)",
            FileKind::File => "",
        };
        lines.push(format!(
            "{:<6} {:>9}  {}  {}{suffix}",
            entry.kind.as_str(),
            size,
            date_text(entry.modified),
            entry.name
        ));
    }
    if total > limit {
        lines.push(format!(
            "Showing {limit} of {total}, sorted by {}; give limit for more, or path to look inside a folder.",
            sort.as_str()
        ));
    }
    lines.push(
        "read_app_file reads a file and write_app_file changes one; give a folder's name in path to look inside it."
            .into(),
    );
    Ok(ToolOutput::text(lines.join("\n")).with_summary(summary))
}

/// What is at `path`, or the sentence for why a read or write cannot go on.
async fn existing(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    bundle_id: &str,
    container: &AppContainer,
    path: &str,
) -> Result<Option<AppFileEntry>, ToolFailure> {
    session
        .app_file_info(bundle_id, container, path)
        .await
        .map_err(|error| failure(error, device))
}

/// The file's text, at most `max_chars` characters, without a character cut in half.
fn text_of(bytes: &[u8], max_chars: usize) -> (String, usize) {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => std::str::from_utf8(&bytes[..error.valid_up_to()]).expect("valid up to"),
    };
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => (text[..end].to_owned(), end),
        None => (text.to_owned(), text.len()),
    }
}

/// Why a hold's copy into or out of an app failed, where the device says so for certain: the app
/// is not on it, or the path goes through a file. Otherwise `result` as it is.
async fn lease_reason(
    session: &dyn DeviceSession,
    bundle_id: &str,
    container: &AppContainer,
    path: &str,
    result: Result<ToolOutput, ToolFailure>,
) -> Result<ToolOutput, ToolFailure> {
    use super::lease_operation::{APP_NOT_ON_DEVICE, APP_PATH_THROUGH_FILE};
    if !matches!(result, Err(ToolFailure::Failed(_))) {
        return result;
    }
    // Every device has system apps, so an empty list says nothing.
    if let Ok(apps) = session.installed_apps().await
        && !apps.is_empty()
        && !apps.iter().any(|app| app.bundle_id == bundle_id)
    {
        return Err(ToolFailure::Failed(APP_NOT_ON_DEVICE.into()));
    }
    for (end, _) in path.match_indices('/') {
        match session
            .app_file_info(bundle_id, container, &path[..end])
            .await
        {
            Ok(Some(above)) if above.kind == FileKind::Folder => {}
            Ok(Some(above)) if above.kind == FileKind::File => {
                return Err(ToolFailure::Failed(APP_PATH_THROUGH_FILE.into()));
            }
            _ => break,
        }
    }
    result
}

/// A copy of an app file into a hold's file, which never takes more than the room the hold has
/// left. The size is checked before and while copying, so a file that grows meanwhile is cut off
/// one byte past the limit and refused.
async fn lease_pull(
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    bundle_id: &str,
    container: &AppContainer,
    path: &str,
    file: &super::lease_operation::LeaseFile,
) -> Result<ToolOutput, ToolFailure> {
    use super::lease_operation::{
        ANDROID_COPY_BYTES, ANDROID_COPY_LIMIT, APP_FILE_TOO_LARGE, APP_PATH_IS_FOLDER, NO_APP_FILE,
    };
    let info = existing(session, device, bundle_id, container, path).await?;
    if info
        .as_ref()
        .is_some_and(|info| info.kind == FileKind::Folder)
    {
        return Err(ToolFailure::Failed(APP_PATH_IS_FOLDER.into()));
    }
    let Some(info) = info.filter(|info| info.kind == FileKind::File) else {
        return Err(ToolFailure::Failed(NO_APP_FILE.into()));
    };
    let limit = file.limit.unwrap_or(u64::MAX);
    if device.platform == DevicePlatform::Android && info.size > ANDROID_COPY_BYTES {
        return Err(ToolFailure::Failed(ANDROID_COPY_LIMIT.into()));
    }
    if info.size > limit {
        return Err(ToolFailure::Failed(APP_FILE_TOO_LARGE.into()));
    }
    let copied = session
        .pull_app_file(
            bundle_id,
            container,
            path,
            &file.path,
            Some(limit.saturating_add(1)),
        )
        .await
        .map_err(|error| failure(error, device))?;
    if copied > limit {
        let _ = std::fs::remove_file(&file.path);
        return Err(ToolFailure::Failed(APP_FILE_TOO_LARGE.into()));
    }
    Ok(ToolOutput::text(format!("Copied {}.", size_text(copied)))
        .with_summary(format!("Read {path} of {bundle_id}")))
}

#[allow(clippy::too_many_arguments)]
async fn read(
    host: &ToolHost,
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    bundle_id: &str,
    container: &AppContainer,
    path: &str,
    destination: Option<&Path>,
    max_chars: usize,
) -> Result<ToolOutput, ToolFailure> {
    let Some(info) = existing(session, device, bundle_id, container, path).await? else {
        return Err(ToolFailure::Failed(format!(
            "There is no file {path} in {} of {bundle_id} on {}. list_app_files shows what is there.",
            container.phrase(),
            device.name
        )));
    };
    if info.kind == FileKind::Folder {
        return Err(ToolFailure::Failed(format!(
            "{path} is a folder. list_app_files with path \"{path}\" lists what is in it."
        )));
    }
    let name = file_name(path).to_owned();
    let summary = format!("Read {path} of {bundle_id}");

    // The agent named where to put it: save the whole file there, text or not. A file already on
    // this Mac is never replaced (reading must not cost the person a file): the copy gets the
    // next free name, "notes (2).txt", and the result names it.
    if let Some(destination) = destination {
        let (folder, file) = if destination.is_dir() || destination.to_string_lossy().ends_with('/')
        {
            (destination.to_path_buf(), name.clone())
        } else {
            let file = destination
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| name.clone());
            let folder = destination
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            (folder, file)
        };
        let target = super::exec::unused_name(&folder, &file);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| mac_failure("create", parent, &e))?;
        }
        let copied = session
            .pull_app_file(bundle_id, container, path, &target, None)
            .await
            .map_err(|error| failure(error, device))?;
        return Ok(ToolOutput::text(format!(
            "Saved {path} ({}) to {}.",
            size_text(copied),
            target.display()
        ))
        .with_summary(summary));
    }

    // Fetch the start to see what kind of file it is; the probe is removed again.
    let staging = host.paths.caches.join("Staging");
    std::fs::create_dir_all(&staging).map_err(|e| mac_failure("create", &staging, &e))?;
    let probe_file = staging.join(uuid::Uuid::new_v4().to_string());
    let pulled = session
        .pull_app_file(bundle_id, container, path, &probe_file, Some(PROBE_BYTES))
        .await;
    let probe = pulled
        .map_err(|error| failure(error, device))
        .and_then(|_| std::fs::read(&probe_file).map_err(|e| mac_failure("read", &probe_file, &e)));
    let _ = std::fs::remove_file(&probe_file);
    let probe = probe?;
    let size = info.size.max(probe.len() as u64);
    let cut_probe = size > probe.len() as u64;

    if is_text(&probe, cut_probe) {
        let (text, used) = text_of(&probe, max_chars);
        // The whole file is shown only when neither the probe nor max_chars cut it.
        let complete = !cut_probe && used == probe.len();
        let mut result = format!("{path} of {bundle_id} ({}), text:\n{text}", size_text(size));
        if !complete {
            result.push_str(&format!(
                "\n[Showing the first {} of {}. Give destination to save the whole file on this Mac, or max_chars for more of the text.]",
                size_text(used as u64),
                size_text(size)
            ));
        }
        return Ok(ToolOutput::text(result).with_summary(summary));
    }

    // Not text: keep the whole file on this Mac.
    let folder = new_timestamped_folder(&kept_parent(host, "AppFiles", device, bundle_id))?;
    let target = mirrored_path(&folder, container, path);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| mac_failure("create", parent, &e))?;
    }
    let copied = session
        .pull_app_file(bundle_id, container, path, &target, None)
        .await
        .map_err(|error| failure(error, device))?;
    let mut content = Vec::new();
    let mut result = format!(
        "{path} of {bundle_id} is not text. Saved it ({}) to {}.",
        size_text(copied),
        target.display()
    );
    if let Some(mime_type) = image_type(&probe)
        && copied <= MAX_IMAGE_BYTES
    {
        match std::fs::read(&target) {
            Ok(data) => {
                result.push_str(" It is an image, shown below.");
                content.push(Content::Text(result));
                content.push(Content::Image { data, mime_type });
                return Ok(ToolOutput {
                    content,
                    summary: Some(summary),
                    is_error: false,
                });
            }
            Err(error) => return Err(mac_failure("read", &target, &error)),
        }
    }
    Ok(ToolOutput::text(result).with_summary(summary))
}

/// A file in Tether's staging folder, removed when it goes out of scope, a cancelled call
/// included.
struct Staged(PathBuf);

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// `read_app_file` for a caller that cannot see this Mac: the whole file comes back with the
/// answer, as long as it is no larger than [`MAX_REMOTE_FILE_BYTES`], nothing stays on the Mac
/// and no answer names a path on it. The text is JSON that says what kind of file it is; the
/// bytes are an attachment (none for an empty file).
async fn send(
    host: &ToolHost,
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    bundle_id: &str,
    container: &AppContainer,
    path: &str,
) -> Result<ToolOutput, ToolFailure> {
    let Some(info) = existing(session, device, bundle_id, container, path).await? else {
        return Err(ToolFailure::Failed(format!(
            "There is no file {path} in {} of {bundle_id} on {}.",
            container.phrase(),
            device.name
        )));
    };
    if info.kind == FileKind::Folder {
        return Err(ToolFailure::Failed(format!("{path} is a folder.")));
    }
    let too_large = |size: u64| {
        ToolFailure::Failed(format!(
            "{path} is {}, more than the {} a browser can be sent. Open it with Tether on the Mac.",
            size_text(size),
            size_text(MAX_REMOTE_FILE_BYTES)
        ))
    };
    if info.size > MAX_REMOTE_FILE_BYTES {
        return Err(too_large(info.size));
    }
    let staging = host.paths.caches.join("Staging");
    let unreadable =
        || ToolFailure::Failed(format!("Tether could not copy {path} off the device."));
    std::fs::create_dir_all(&staging).map_err(|_| unreadable())?;
    let staged = Staged(staging.join(uuid::Uuid::new_v4().to_string()));
    // One byte more than is allowed, to notice a file that grew since it was looked at.
    session
        .pull_app_file(
            bundle_id,
            container,
            path,
            &staged.0,
            Some(MAX_REMOTE_FILE_BYTES + 1),
        )
        .await
        .map_err(|error| match failure(error, device) {
            ToolFailure::Failed(message) => ToolFailure::Failed(
                message.replace(&staged.0.display().to_string(), "a file of Tether's"),
            ),
            other => other,
        })?;
    let data = std::fs::read(&staged.0).map_err(|_| unreadable())?;
    let size = data.len() as u64;
    if size > MAX_REMOTE_FILE_BYTES {
        return Err(too_large(size));
    }
    let image = image_type(&data);
    let kind = if data.is_empty() {
        "empty"
    } else if image.is_some() {
        "image"
    } else if is_text(&data, false) {
        "text"
    } else {
        "binary"
    };
    let mut content = vec![Content::Text(
        json!({"path": path, "size": size, "kind": kind}).to_string(),
    )];
    if !data.is_empty() {
        content.push(Content::Image {
            data,
            mime_type: image.unwrap_or("application/octet-stream"),
        });
    }
    Ok(ToolOutput {
        content,
        summary: Some(format!("Read {path} of {bundle_id}")),
        is_error: false,
    })
}

async fn write(
    executor: &super::exec::Executor<'_>,
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    bundle_id: &str,
    container: &AppContainer,
    path: &str,
    source: &WriteSource,
) -> Result<ToolOutput, ToolFailure> {
    // The file to copy in: the one the agent named, or the text put in a file of ours.
    let staging = executor.host.paths.caches.join("Staging");
    let mut staged: Option<PathBuf> = None;
    let (file, size) = match source {
        WriteSource::File(file) => {
            let meta = std::fs::metadata(file).map_err(|error| {
                ToolFailure::Failed(match error.kind() {
                    std::io::ErrorKind::NotFound => {
                        format!("There is no file at {}.", file.display())
                    }
                    _ => format!("Could not read {}: {error}.", file.display()),
                })
            })?;
            if !meta.is_file() {
                return Err(ToolFailure::Failed(format!(
                    "{} is a folder, not a file.",
                    file.display()
                )));
            }
            (file.clone(), meta.len())
        }
        WriteSource::Text(text) => {
            std::fs::create_dir_all(&staging).map_err(|e| mac_failure("create", &staging, &e))?;
            let file = staging.join(uuid::Uuid::new_v4().to_string());
            std::fs::write(&file, text).map_err(|e| mac_failure("write", &file, &e))?;
            staged = Some(file.clone());
            (file, text.len() as u64)
        }
    };
    let result = write_staged(
        executor, session, device, bundle_id, container, path, &file, size,
    )
    .await;
    if let Some(staged) = staged {
        let _ = std::fs::remove_file(staged);
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn write_staged(
    executor: &super::exec::Executor<'_>,
    session: &dyn DeviceSession,
    device: &DeviceDescriptor,
    bundle_id: &str,
    container: &AppContainer,
    path: &str,
    file: &Path,
    size: u64,
) -> Result<ToolOutput, ToolFailure> {
    let old = existing(session, device, bundle_id, container, path).await?;
    if let Some(old) = &old
        && old.kind == FileKind::Folder
    {
        if executor.lease_file.is_some() {
            return Err(ToolFailure::Failed(
                super::lease_operation::APP_PATH_IS_FOLDER.into(),
            ));
        }
        return Err(ToolFailure::Failed(format!(
            "{path} is a folder in {} of {bundle_id}; a file cannot replace it. Nothing was changed.",
            container.phrase()
        )));
    }
    if executor.lease_file.is_some()
        && device.platform == DevicePlatform::Android
        && size > super::lease_operation::ANDROID_COPY_BYTES
    {
        return Err(ToolFailure::Failed(
            super::lease_operation::ANDROID_COPY_LIMIT.into(),
        ));
    }
    // Keep what is there before anything is changed; when that fails, nothing has been. A lease
    // operation keeps nothing outside the hold's files, so it keeps no copy.
    let mut kept: Option<(PathBuf, u64)> = None;
    if let Some(old) = &old
        && executor.lease_file.is_none()
    {
        executor.before_input(&device.id).await?;
        let folder =
            new_timestamped_folder(&kept_parent(executor.host, "Replaced", device, bundle_id))?;
        let target = mirrored_path(&folder, container, path);
        let cannot_keep = |why: String| {
            ToolFailure::Failed(format!(
                "Could not keep a copy of the old {path} first ({why}), so nothing was changed."
            ))
        };
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| cannot_keep(e.to_string()))?;
        }
        let copied = session
            .pull_app_file(bundle_id, container, path, &target, None)
            .await
            .map_err(|error| match error {
                DeviceError::Cancelled => ToolFailure::Cancelled,
                other => cannot_keep(other.to_string()),
            })?;
        if copied != old.size {
            let _ = std::fs::remove_file(&target);
            return Err(cannot_keep(format!(
                "{copied} of {} bytes were copied",
                old.size
            )));
        }
        kept = Some((target, copied));
    }
    // Both the metadata lookup and the backup copy can outlast the agent's turn.
    executor.before_input(&device.id).await?;
    session
        .push_app_file(bundle_id, container, path, file)
        .await
        .map_err(|error| failure(error, device))?;

    let mut text = format!(
        "Wrote {path} ({}) in {} of {bundle_id} on {}.",
        size_text(size),
        container.phrase(),
        device.name
    );
    // Look again, so the agent hears what the device really holds.
    match session.app_file_info(bundle_id, container, path).await {
        Ok(Some(now)) if now.size == size => {}
        Ok(Some(now)) => text.push_str(&format!(
            " The device reports {} there, not {}.",
            size_text(now.size),
            size_text(size)
        )),
        Ok(None) => text.push_str(" The device does not show the file afterwards."),
        Err(_) => {}
    }
    match &kept {
        Some((target, copied)) => text.push_str(&format!(
            " It replaced a file of {}; the old file is kept at {}. To undo, call write_app_file with the same path and source set to that file.",
            size_text(*copied),
            target.display()
        )),
        None if old.is_some() => text.push_str(" It replaced a file; no copy was kept."),
        None => text.push_str(" The file is new. Nothing was replaced."),
    }
    text.push_str(
        " A running app that already read the file keeps what it has until it reads it again; launch_app with terminate_running starts it fresh.",
    );
    Ok(ToolOutput::text(text)
        .with_summary(format!("Wrote {path} ({}) in {bundle_id}", size_text(size))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::call::{ParsedCall, ToolCall};

    fn parse(tool: Tool, value: Value) -> Result<AppFilesCall, ToolFailure> {
        let parsed = ParsedCall::parse(tool, value.as_object().unwrap(), Path::new("/Users/me"))?;
        match parsed.call {
            ToolCall::AppFiles(call) => Ok(call),
            other => panic!("{other:?}"),
        }
    }

    fn invalid(tool: Tool, value: Value) -> String {
        match parse(tool, value).unwrap_err() {
            ToolFailure::Invalid(message) => message,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn list_defaults_and_choices() {
        let call = parse(Tool::ListAppFiles, json!({"bundle_id": " com.a.b "})).unwrap();
        assert_eq!(
            call,
            AppFilesCall::List {
                bundle_id: "com.a.b".into(),
                container: AppContainer::Data,
                path: String::new(),
                limit: DEFAULT_LIST_LIMIT,
                sort: FileSort::Name,
                json: false,
            }
        );
        let call = parse(
            Tool::ListAppFiles,
            json!({"bundle_id": "a", "path": "./Documents//Notes/", "limit": 5, "sort": "size", "group": "group.a", "format": "json"}),
        )
        .unwrap();
        assert_eq!(
            call,
            AppFilesCall::List {
                bundle_id: "a".into(),
                container: AppContainer::Group("group.a".into()),
                path: "Documents/Notes".into(),
                limit: 5,
                sort: FileSort::Size,
                json: true,
            }
        );
        assert!(
            invalid(Tool::ListAppFiles, json!({"bundle_id": "a", "limit": 0})).contains("limit")
        );
        assert!(
            invalid(Tool::ListAppFiles, json!({"bundle_id": "a", "sort": "x"})).contains("sort")
        );
        assert!(invalid(Tool::ListAppFiles, json!({})).contains("bundle_id"));
    }

    #[test]
    fn paths_that_leave_the_container_are_refused_by_every_tool() {
        for bad in ["../x", "Documents/../../x", "/etc/hosts", "~/x"] {
            for tool in [Tool::ListAppFiles, Tool::ReadAppFile, Tool::WriteAppFile] {
                let mut value = json!({"bundle_id": "a", "path": bad});
                if tool == Tool::WriteAppFile {
                    value["content"] = json!("x");
                }
                let message = invalid(tool, value);
                assert!(message.contains(&format!("{}:", tool.name())), "{message}");
                assert!(
                    message.contains("inside") || message.contains("stay inside"),
                    "{message}"
                );
            }
        }
    }

    #[test]
    fn read_needs_a_file_and_takes_a_destination() {
        assert!(
            invalid(Tool::ReadAppFile, json!({"bundle_id": "a"})).contains("\"path\" is required")
        );
        assert!(
            invalid(Tool::ReadAppFile, json!({"bundle_id": "a", "path": "/"})).contains("inside")
        );
        assert!(
            invalid(Tool::ReadAppFile, json!({"bundle_id": "a", "path": ""})).contains("required")
        );
        let call = parse(
            Tool::ReadAppFile,
            json!({"bundle_id": "a", "path": "Documents/x.db", "destination": "~/Desktop", "max_chars": 50}),
        )
        .unwrap();
        assert_eq!(
            call,
            AppFilesCall::Read {
                bundle_id: "a".into(),
                container: AppContainer::Data,
                path: "Documents/x.db".into(),
                destination: Some(PathBuf::from("/Users/me/Desktop")),
                max_chars: 50,
            }
        );
        assert!(
            invalid(
                Tool::ReadAppFile,
                json!({"bundle_id": "a", "path": "x", "destination": "relative/dir"})
            )
            .contains("absolute path")
        );
    }

    #[test]
    fn write_takes_content_or_a_source() {
        let call = parse(
            Tool::WriteAppFile,
            json!({"bundle_id": "a", "path": "Documents/n.txt", "content": ""}),
        )
        .unwrap();
        assert_eq!(
            call,
            AppFilesCall::Write {
                bundle_id: "a".into(),
                container: AppContainer::Data,
                path: "Documents/n.txt".into(),
                source: WriteSource::Text(String::new()),
            }
        );
        let call = parse(
            Tool::WriteAppFile,
            json!({"bundle_id": "a", "path": "n.txt", "source": "/tmp/x"}),
        )
        .unwrap();
        assert!(matches!(
            call,
            AppFilesCall::Write {
                source: WriteSource::File(_),
                ..
            }
        ));
        assert!(
            invalid(Tool::WriteAppFile, json!({"bundle_id": "a", "path": "n"}))
                .contains("\"content\"")
        );
        assert!(
            invalid(
                Tool::WriteAppFile,
                json!({"bundle_id": "a", "path": "n", "content": "x", "source": "/x"})
            )
            .contains("not both")
        );
        assert!(
            invalid(
                Tool::WriteAppFile,
                json!({"bundle_id": "a", "path": "n", "source": "x"})
            )
            .contains("absolute path")
        );
        let big = "x".repeat(MAX_CONTENT_BYTES + 1);
        assert!(
            invalid(
                Tool::WriteAppFile,
                json!({"bundle_id": "a", "path": "n", "content": big})
            )
            .contains("source")
        );
    }

    #[test]
    fn a_write_summary_and_approval_never_show_the_content() {
        let secret = "hunter2-the-password";
        let call = parse(
            Tool::WriteAppFile,
            json!({"bundle_id": "com.a.b", "path": "Documents/n.txt", "content": secret}),
        )
        .unwrap();
        let summary = call.summary();
        assert_eq!(summary, "Write Documents/n.txt (20 bytes) in com.a.b");
        assert!(!summary.contains(secret));
        let (title, detail, what) = call.approval("Claude", "iPhone 17").unwrap();
        for text in [&title, &detail, &what] {
            assert!(!text.contains(secret), "{text}");
        }
        assert_eq!(title, "Write Documents/n.txt in com.a.b on iPhone 17?");
        assert!(detail.contains("Claude wants to write 20 bytes of text to Documents/n.txt"));
        assert!(detail.contains("copied to a folder on this Mac first"));
        // Reading and listing ask no one.
        let read = parse(Tool::ReadAppFile, json!({"bundle_id": "a", "path": "x"})).unwrap();
        assert!(read.approval("c", "d").is_none());
    }

    #[test]
    fn listings_sort_the_way_they_say() {
        let entry = |name: &str, kind, size, modified| AppFileEntry {
            name: name.into(),
            kind,
            size,
            modified: Some(modified),
        };
        let entries = vec![
            entry("b.txt", FileKind::File, 5, 100),
            entry("Zeta", FileKind::Folder, 0, 50),
            entry("a.txt", FileKind::File, 900, 10),
            entry("alpha", FileKind::Folder, 0, 200),
        ];
        let names = |sort| -> Vec<String> {
            sorted(entries.clone(), sort)
                .into_iter()
                .map(|e| e.name)
                .collect()
        };
        assert_eq!(names(FileSort::Name), ["alpha", "Zeta", "a.txt", "b.txt"]);
        assert_eq!(names(FileSort::Size), ["a.txt", "b.txt", "alpha", "Zeta"]);
        assert_eq!(
            names(FileSort::Modified),
            ["alpha", "b.txt", "Zeta", "a.txt"]
        );
    }

    #[test]
    fn text_is_cut_on_a_character() {
        let (text, used) = text_of("héllo wörld".as_bytes(), 4);
        assert_eq!(text, "héll");
        assert_eq!(used, 5);
        let (text, used) = text_of(b"short", 100);
        assert_eq!((text.as_str(), used), ("short", 5));
        let cut = &"é".as_bytes()[..1];
        let (text, used) = text_of(&[b'a', cut[0]], 100);
        assert_eq!((text.as_str(), used), ("a", 1));
    }

    #[test]
    fn the_catalog_entries_are_complete() {
        for tool in [Tool::ListAppFiles, Tool::ReadAppFile, Tool::WriteAppFile] {
            assert!(tool.is_app_files());
            assert!(tool.description().len() > 100);
            let schema = tool.input_schema();
            let properties = schema["properties"].as_object().unwrap();
            assert!(properties.contains_key("device"));
            assert!(properties.contains_key("group"));
        }
        assert_eq!(
            Tool::WriteAppFile.input_schema()["required"],
            json!(["bundle_id", "path"])
        );
        assert_eq!(
            Tool::ListAppFiles.input_schema()["required"],
            json!(["bundle_id"])
        );
    }
}
