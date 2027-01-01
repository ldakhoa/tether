use super::{Action, FORMAT, Outcome};
use ring::digest::{SHA256, digest};
use rustix::fs::{AtFlags, CWD, Mode, OFlags, linkat, mkdirat, openat, renameat, unlinkat};
use rustix::io::Errno;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

const FLOWS: &str = crate::defaults::FLOWS_FOLDER;
const REPORTS: &str = ".tether/import";
const MAX_REPORT: usize = 16 * 1024 * 1024;
const READ: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NONBLOCK);

pub(super) struct Paths {
    pub source: PathBuf,
    pub flow: PathBuf,
    pub report: PathBuf,
}

impl Paths {
    /// Only class and method identifiers checked by the Swift scanner reach here.
    pub(super) fn method(&self, test: &str) -> Result<Self, String> {
        let stem = self.flow.file_stem().unwrap().to_str().unwrap();
        let name = format!("{stem}.{test}");
        if name.len() + ".candidate.yaml".len() > 255 {
            return Err("Choose a shorter file, class or method name for the import.".into());
        }
        Ok(Self {
            source: self.source.clone(),
            flow: self.flow.with_file_name(format!("{name}.yaml")),
            report: self.report.with_file_name(format!("{name}.report.json")),
        })
    }
}

fn yaml(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("yaml" | "yml")
    )
}

fn normalized(path: &Path) -> Result<PathBuf, String> {
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => result.push(name),
            Component::CurDir => (),
            Component::ParentDir if result.pop() => (),
            _ => return Err("Choose a path inside the working directory.".into()),
        }
    }
    if result
        .to_str()
        .is_none_or(|name| name.chars().any(char::is_control))
    {
        return Err("Use readable UTF-8 paths without control characters.".into());
    }
    Ok(result)
}

fn local(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() {
        return Err("Expected a nonempty path.".into());
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return normalized(path);
    }
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    if let Ok(relative) = path.strip_prefix(&cwd) {
        return normalized(relative);
    }
    let base = path
        .ancestors()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .find(|parent| fs::canonicalize(parent).is_ok_and(|resolved| resolved == cwd))
        .ok_or("Choose a path inside the working directory.")?;
    normalized(path.strip_prefix(base).unwrap())
}

pub(super) fn subflow(parent: &Path, name: &str) -> Option<PathBuf> {
    if name.contains("${") || !yaml(Path::new(name)) {
        return None;
    }
    normalized(&parent.parent()?.join(name)).ok()
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .nfc()
        .flat_map(char::to_lowercase)
        .collect()
}

fn directory(path: &Path, create: bool) -> io::Result<File> {
    let flags = READ | OFlags::DIRECTORY;
    let mut dir = File::from(openat(CWD, ".", flags, Mode::empty())?);
    for component in path.components() {
        let Component::Normal(part) = component else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        if create
            && let Err(error) = mkdirat(&dir, part, Mode::RWXU)
            && error != Errno::EXIST
        {
            return Err(error.into());
        }
        dir = File::from(openat(&dir, part, flags, Mode::empty())?);
    }
    Ok(dir)
}

fn contents(parent: &File, path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let file = File::from(openat(
        parent,
        path.file_name().unwrap(),
        READ,
        Mode::empty(),
    )?);
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

pub(super) fn read(path: &Path) -> Option<String> {
    let parent = directory(path.parent()?, false).ok()?;
    String::from_utf8(contents(&parent, path, super::super::replay::MAX_SOURCE).ok()?).ok()
}

pub(super) fn accepts(path: &Path, format: &str) -> bool {
    let extension = path.extension().and_then(|part| part.to_str());
    match format {
        FORMAT => yaml(path) && path.file_stem().is_some_and(|stem| stem != "config"),
        "xcuitest" => extension == Some("swift"),
        "espresso" => matches!(extension, Some("kt" | "java")),
        "appium" => matches!(extension, Some("py" | "java" | "kt" | "js" | "ts")),
        _ => false,
    }
}

pub(super) fn discover(
    inputs: &[String],
    out: Option<&str>,
    format: &str,
) -> Result<Vec<Paths>, String> {
    if inputs.is_empty() {
        return Err("Choose a source file or folder.".into());
    }
    let output = local(out.unwrap_or(FLOWS))?;
    if Path::new(&path_key(&output)).starts_with(REPORTS) {
        return Err("--out cannot be inside .tether/import".into());
    }
    let reports = Path::new(REPORTS).join(output.strip_prefix(FLOWS).unwrap_or(&output));
    let mut files = Vec::new();
    for input in inputs {
        let path = local(input)?;
        if let Some(parent) = path.parent() {
            directory(parent, false).map_err(|error| format!("{input}: {error}"))?;
        }
        let name = if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            &path
        };
        let meta = fs::symlink_metadata(name).map_err(|error| format!("{input}: {error}"))?;
        if meta.is_dir() {
            directory(&path, false).map_err(|error| format!("{input}: {error}"))?;
            let before = files.len();
            for entry in fs::read_dir(name).map_err(|error| error.to_string())? {
                let file = entry.map_err(|error| error.to_string())?.path();
                if accepts(&file, format) {
                    files.push(normalized(&file)?);
                    if files.len() > 500 {
                        return Err("Import at most 500 flows at once.".into());
                    }
                }
            }
            if before == files.len() {
                return Err(format!("No flow files in {input}."));
            }
        } else if meta.is_file() && accepts(&path, format) {
            files.push(path);
        } else {
            return Err(format!("Not a flow file or directory: {input}"));
        }
        if files.len() > 500 {
            return Err("Import at most 500 flows at once.".into());
        }
    }
    files.sort();
    let mut base = files[0].parent().unwrap();
    for file in &files {
        while !file.starts_with(base) {
            base = base.parent().unwrap();
        }
    }
    Ok(files
        .iter()
        .map(|source| {
            let relative = source.strip_prefix(base).unwrap();
            Paths {
                source: source.clone(),
                flow: output.join(relative).with_extension("yaml"),
                report: reports.join(relative).with_extension("report.json"),
            }
        })
        .collect())
}

/// Check the final names, including collisions between a test and another file.
pub(super) fn check_outputs(outcomes: &[Outcome]) -> Result<(), String> {
    let mut occupied = HashSet::new();
    for item in outcomes {
        for path in [&item.paths.flow, &item.paths.report] {
            if !occupied.insert(path_key(path)) {
                return Err(format!("Output collision: {}", path.display()));
            }
        }
    }
    for item in outcomes {
        for path in [&item.paths.flow, &item.paths.report] {
            if path
                .ancestors()
                .skip(1)
                .any(|parent| occupied.contains(&path_key(parent)))
            {
                return Err(format!("Output is also a directory: {}", path.display()));
            }
        }
    }
    Ok(())
}

pub(super) fn checksum(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(super) fn existing(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match directory(path.parent().unwrap(), false)
        .and_then(|parent| contents(&parent, path, MAX_REPORT))
    {
        Ok(data) => Ok(Some(data)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Cannot use {}: {error}", path.display())),
    }
}

struct PendingWrite {
    path: PathBuf,
    data: Vec<u8>,
    before: Option<String>,
}

impl PendingWrite {
    fn save(self) -> io::Result<()> {
        let parent = directory(self.path.parent().unwrap(), true)?;
        let name = self.path.file_name().unwrap();
        let temp = format!(".import-{}", Uuid::new_v4());
        let mut file = File::from(openat(
            &parent,
            &temp,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?);
        let result = (|| {
            file.write_all(&self.data)?;
            file.sync_all()?;
            if let Some(expected) = self.before {
                if checksum(&contents(&parent, &self.path, MAX_REPORT)?) != expected {
                    return Err(io::Error::other("output changed during import"));
                }
                renameat(&parent, &temp, &parent, name)?;
            } else {
                linkat(&parent, &temp, &parent, name, AtFlags::empty())?;
            }
            Ok(())
        })();
        let _ = unlinkat(parent, &temp, AtFlags::empty());
        result
    }
}

pub(super) fn save_verified(path: &Path, yaml: String) -> Result<(), String> {
    PendingWrite {
        path: path.to_owned(),
        data: yaml.into_bytes(),
        before: None,
    }
    .save()
    .map_err(|_| "Cannot save a new verified copy. Check the path and permissions.".into())
}

pub(crate) fn save_draft(name: &str, yaml: String) -> Result<String, &'static str> {
    if !(1..=80).contains(&name.len())
        || !name.as_bytes()[0].is_ascii_alphanumeric()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(
            "Use a 1–80 character file stem starting with a letter or digit, with ASCII letters, digits, underscores or hyphens only.",
        );
    }
    let path = format!("{FLOWS}/{name}.yaml");
    PendingWrite { path: PathBuf::from(&path), data: yaml.into_bytes(), before: None }
        .save()
        .map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => "That flow already exists. Choose a different name.",
            _ => "Could not create the flow. Check that .tether/flows is writable and contains no linked directories.",
        })?;
    Ok(path)
}

/// Writes a flow over the file with the checksum `before`, or a new one.
pub(super) fn save_finished(path: &Path, yaml: &str, before: Option<String>) -> Result<(), String> {
    PendingWrite {
        path: path.to_owned(),
        data: yaml.as_bytes().to_vec(),
        before,
    }
    .save()
    .map_err(|error| format!("Cannot write {}: {error}", path.display()))
}

/// Remove the published candidate only while it still holds the replayed bytes.
pub(super) fn discard_candidate(path: &Path, expected: &[u8]) -> io::Result<()> {
    let parent = directory(path.parent().unwrap(), false)?;
    if contents(&parent, path, MAX_REPORT)? == expected {
        unlinkat(&parent, path.file_name().unwrap(), AtFlags::empty())?;
    }
    Ok(())
}

/// Replaces the `finish` object of a saved report, and of `report`, its contents.
pub(super) fn set_finish(path: &Path, report: &mut Value, finish: Value) -> Result<(), String> {
    const INVALID: &str = "Invalid import report.";
    let saved = serde_json::to_vec_pretty(report).map_err(|_| INVALID)?;
    let mut next = report.clone();
    let fields = next.as_object_mut().ok_or(INVALID)?;
    fields.remove("checksum");
    fields.insert("finish".into(), finish);
    let signature = checksum(next.to_string().as_bytes());
    next["checksum"] = json!(signature);
    let data = serde_json::to_vec_pretty(&next).map_err(|_| INVALID)?;
    if data.len() > MAX_REPORT {
        return Err("Import report exceeds 16 MiB.".into());
    }
    PendingWrite {
        path: path.to_owned(),
        data,
        before: Some(checksum(&saved)),
    }
    .save()
    .map_err(|error| format!("Cannot write {}: {error}", path.display()))?;
    *report = next;
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Writing {
    /// Only where nothing is yet.
    New,
    /// Replace unedited output of the same source.
    Overwrite,
    /// Skip what is unchanged, and stop at anything else.
    Resume,
    /// Skip what is unchanged, and replace unedited output of a source that changed.
    Finish,
}

pub(super) fn publish(
    outcomes: &mut [Outcome],
    mode: Writing,
    mut remaining: usize,
    agent: Option<&super::repair::Agent<'_>>,
) -> Result<(), String> {
    let resume = matches!(mode, Writing::Resume | Writing::Finish);
    let sources: HashSet<_> = outcomes
        .iter()
        .flat_map(|item| item.files.iter().map(|file| path_key(file)))
        .collect();
    let mut writes = Vec::new();
    for item in outcomes {
        let paths = &item.paths;
        let refuse = || {
            format!(
                "Existing output for {} is not an unedited import from this source.",
                paths.source.display()
            )
        };
        for path in [&paths.flow, &paths.report] {
            if sources.contains(&path_key(path)) {
                return Err(format!("Cannot replace an input: {}", path.display()));
            }
        }
        let mut flow = existing(&paths.flow)?;
        let report = existing(&paths.report)?;
        if mode == Writing::New && (report.is_some() || flow.is_some()) {
            return Err(format!(
                "Output for {} already exists. Review it before using --overwrite.",
                paths.source.display()
            ));
        }
        let on_disk = flow.as_deref().map(checksum);
        let mut before = on_disk.clone();
        let mut previous_repair = None;
        let mut previous_finish = None;
        let mut replaced_output = None;
        if let Some(data) = &report {
            let mut previous: Value = serde_json::from_slice(data).map_err(|_| refuse())?;
            if serde_json::to_vec_pretty(&previous).map_err(|_| refuse())? != *data {
                return Err(refuse());
            }
            let signature = previous
                .as_object_mut()
                .and_then(|object| object.remove("checksum"))
                .ok_or_else(refuse)?;
            // A flow finished by an agent is not what the converter wrote, but it is ours.
            let finished =
                super::finish::wrote(&previous["finish"], &paths.flow, before.as_deref());
            if signature != checksum(previous.to_string().as_bytes())
                || previous["version"] != 1
                || previous["source"]["format"] != item.report["source"]["format"]
                || previous["source"]["files"][0] != json!(paths.source)
                || previous["source"]["test"] != item.report["source"]["test"]
                || previous["output"]["path"] != json!(paths.flow)
                || (flow.is_some() && !finished && previous["output"]["sha256"] != json!(before))
            {
                return Err(refuse());
            }
            let same_source = previous["source"]["revisions"] == item.report["source"]["revisions"];
            if finished && resume {
                // The converter kept an earlier flow until replay replaced it.
                // Compare the scan with that original decision. The finish
                // record checks the actual replacement and its target.
                if mode == Writing::Finish
                    && same_source
                    && item.yaml.is_none()
                    && previous["output"]["retained"] == true
                {
                    replaced_output = Some(previous["output"].take());
                }
                flow = None;
                before = None;
            }
            previous_repair = previous.as_object_mut().and_then(|o| o.remove("repair"));
            previous_finish = previous
                .as_object_mut()
                .and_then(|o| o.remove("finish"))
                .map(|finish| {
                    if same_source {
                        finish
                    } else {
                        super::finish::started_over(&finish)
                    }
                });
        } else if flow.is_some() {
            return Err(refuse());
        }
        item.retained = item.yaml.is_none() && flow.is_some();
        let hash = item
            .yaml
            .as_ref()
            .map(|yaml| checksum(yaml.as_bytes()))
            .or_else(|| before.clone());
        item.report["output"] = replaced_output
            .unwrap_or_else(|| json!({"path":paths.flow,"sha256":hash,"retained":item.retained}));
        if resume && let Some(review) = previous_repair {
            item.report["repair"] = review;
        }
        if resume && let Some(finish) = previous_finish {
            item.report["finish"] = finish;
        }
        item.report["checksum"] = json!(checksum(item.report.to_string().as_bytes()));
        let data = serde_json::to_vec_pretty(&item.report).map_err(|error| error.to_string())?;
        if data.len() > MAX_REPORT {
            return Err("Import report exceeds 16 MiB.".into());
        }
        if resume && let Some(saved) = &report {
            let same = *saved == data
                && (item.yaml.is_none() || flow.is_some())
                && (mode == Writing::Finish || !item.retained)
                && (agent.is_none() || item.yaml.is_some() || !item.report["repair"].is_null());
            if same {
                item.action = Action::Unchanged;
                continue;
            }
            // With an unchanged source a new scan can change the meaning of a
            // saved replay. Do not replace its report before checking that replay.
            if mode == Writing::Finish
                && item.report["finish"]["units"]
                    .as_array()
                    .is_some_and(|units| {
                        units.iter().any(|unit| {
                            matches!(
                                unit["state"].as_str(),
                                Some("finished" | "captured" | "dropped")
                            )
                        })
                    })
            {
                return Err(format!(
                    "The import report changed for {}. Review the earlier output and import in a new folder with --out.",
                    paths.source.display()
                ));
            }
            if mode == Writing::Resume {
                return Err(format!(
                    "Source or output changed for {}. Review the existing import before continuing.",
                    paths.source.display()
                ));
            }
        }
        if remaining == 0 {
            item.action = Action::Deferred;
            continue;
        }
        remaining -= 1;
        item.action = Action::Written;
        if let Some(yaml) = item.yaml.take() {
            writes.push((
                PendingWrite {
                    path: paths.flow.clone(),
                    data: yaml.into_bytes(),
                    before: on_disk,
                },
                false,
            ));
        }
        writes.push((
            PendingWrite {
                path: paths.report.clone(),
                data,
                before: report.as_deref().map(checksum),
            },
            item.report["complete"] == false,
        ));
    }
    // Preflight the entire batch before invoking an agent or publishing any
    // output. Each completed review is a checkpoint for the next attempt.
    for (mut write, incomplete) in writes {
        if incomplete && let Some(agent) = agent {
            let mut report: Value =
                serde_json::from_slice(&write.data).map_err(|_| "Invalid import report.")?;
            report.as_object_mut().unwrap().remove("checksum");
            report["repair"] = agent.review(&report)?;
            report["checksum"] = json!(checksum(report.to_string().as_bytes()));
            write.data =
                serde_json::to_vec_pretty(&report).map_err(|_| "Invalid import review.")?;
            if write.data.len() > MAX_REPORT {
                return Err("Import report exceeds 16 MiB.".into());
            }
        }
        let path = write.path.clone();
        write
            .save()
            .map_err(|error| format!("Cannot write {}: {error}", path.display()))?;
    }
    Ok(())
}
