//! `tether skill`: puts the agent skill that ships inside this binary where Claude Code and
//! Codex look for skills, takes it out again, and says where that is.
//!
//! The skill's files are embedded, so the command works with no network and no checkout. An
//! install writes a small manifest next to the files naming each one it wrote. That manifest
//! is how a later install knows a folder is its own, and how an uninstall knows what it may
//! remove: a folder with files the manifest does not list is never touched without `--force`,
//! and even then only the files of the skill's own names are replaced.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::commands::absolute;
use crate::session::exit;

/// The skill's files, by name inside its folder.
pub const FILES: &[(&str, &str)] = &[
    ("SKILL.md", include_str!("../skill/tether/SKILL.md")),
    ("reference.md", include_str!("../skill/tether/reference.md")),
];

/// The folder name the skill lives in, which is also its `name`.
pub const FOLDER: &str = "tether";

/// What an install records, inside the skill's folder.
pub const MANIFEST: &str = ".tether-skill.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    pub const ALL: [Self; 2] = [Self::Claude, Self::Codex];

    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    /// The agent's own folder in the home folder; its presence says the agent is in use.
    fn config_folder(self) -> &'static str {
        match self {
            Self::Claude => ".claude",
            Self::Codex => ".codex",
        }
    }

    /// Where the agent looks for skills, inside the home folder or a project. Claude Code reads
    /// `.claude/skills`; Codex reads `.agents/skills` (its documentation lists no skills folder
    /// inside `~/.codex`).
    fn skills_folder(self) -> &'static str {
        match self {
            Self::Claude => ".claude/skills",
            Self::Codex => ".agents/skills",
        }
    }

    fn after_install(self) -> &'static str {
        match self {
            Self::Claude => "Start a new Claude Code session to pick it up.",
            Self::Codex => "Restart Codex; the skill is then listed under /skills.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Install,
    Uninstall,
    Show,
    Path,
}

impl Verb {
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "install" => Some(Self::Install),
            "uninstall" => Some(Self::Uninstall),
            "show" => Some(Self::Show),
            "path" => Some(Self::Path),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub verb: Verb,
    /// The agents named on the command line; empty means the verb's default.
    pub agents: Vec<Agent>,
    pub project: Option<String>,
    pub force: bool,
}

/// What stands where the skill's folder would be.
#[derive(Debug, PartialEq, Eq)]
enum State {
    Absent,
    /// A folder an earlier install wrote, with the files its manifest names.
    Ours(Vec<String>),
    /// A folder with files no manifest of ours names; the files are listed.
    Foreign(Vec<String>),
    /// Something that is not an ordinary folder.
    Blocked(String),
}

struct Failure {
    code: i32,
    message: String,
}

fn failed(message: impl Into<String>) -> Failure {
    Failure {
        code: exit::FAILED,
        message: message.into(),
    }
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The folder every agent's skills folder sits in: the project, or the home folder.
fn base(request: &Request, home: Option<&Path>) -> Result<PathBuf, Failure> {
    match &request.project {
        Some(project) => {
            let path = PathBuf::from(absolute(project));
            if path.is_dir() {
                Ok(path)
            } else {
                Err(Failure {
                    code: exit::USAGE,
                    message: format!("--project {project} is not a folder"),
                })
            }
        }
        None => home
            .map(Path::to_path_buf)
            .ok_or_else(|| failed("HOME is not set. Name a project folder with --project.")),
    }
}

fn skill_folder(base: &Path, agent: Agent) -> PathBuf {
    base.join(agent.skills_folder()).join(FOLDER)
}

/// The names a manifest lists, or `None` when there is no usable manifest.
fn read_manifest(folder: &Path) -> Option<Vec<String>> {
    let text = fs::read_to_string(folder.join(MANIFEST)).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let names = value.get("files")?.as_array()?;
    names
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
        .collect()
}

fn inspect(folder: &Path) -> Result<State, Failure> {
    let metadata = match fs::symlink_metadata(folder) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(State::Absent),
        Err(error) => return Err(failed(format!("cannot look at {}: {error}", shown(folder)))),
    };
    if metadata.file_type().is_symlink() {
        return Ok(State::Blocked(format!(
            "{} is a symbolic link; remove it first",
            shown(folder)
        )));
    }
    if !metadata.is_dir() {
        return Ok(State::Blocked(format!(
            "{} is not a folder; remove it first",
            shown(folder)
        )));
    }
    let listed = read_manifest(folder);
    let mut foreign = Vec::new();
    let entries = fs::read_dir(folder)
        .map_err(|error| failed(format!("cannot read {}: {error}", shown(folder))))?;
    for entry in entries {
        let entry =
            entry.map_err(|error| failed(format!("cannot read {}: {error}", shown(folder))))?;
        let name = entry.file_name().to_string_lossy().into_owned();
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
fn write_atomically(folder: &Path, name: &str, content: &str) -> Result<(), String> {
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
            shown(&folder.join(name))
        ));
    }
    Ok(())
}

fn manifest_text() -> String {
    let names: Vec<&str> = FILES.iter().map(|(name, _)| *name).collect();
    let mut text = serde_json::to_string_pretty(&json!({
        "installed_by": format!("tether {}", env!("CARGO_PKG_VERSION")),
        "files": names,
    }))
    .unwrap_or_default();
    text.push('\n');
    text
}

fn install_one(agent: Agent, base: &Path, force: bool) -> Result<Vec<String>, Failure> {
    let folder = skill_folder(base, agent);
    match inspect(&folder)? {
        State::Blocked(reason) => return Err(failed(format!("{}: {reason}.", agent.label()))),
        State::Foreign(names) if !force => {
            return Err(failed(format!(
                "{}: {} holds files Tether did not write ({}). Nothing was changed. Run again \
                 with --force to write the skill there anyway: files with the skill's own names \
                 are replaced, the others are left alone.",
                agent.label(),
                shown(&folder),
                names.join(", ")
            )));
        }
        State::Absent | State::Ours(_) | State::Foreign(_) => {}
    }
    fs::create_dir_all(&folder)
        .map_err(|error| failed(format!("cannot create {}: {error}", shown(&folder))))?;
    // The manifest goes first: if a write below fails, the files that did land are still
    // known to be ours.
    write_atomically(&folder, MANIFEST, &manifest_text()).map_err(failed)?;
    let mut lines = vec![format!(
        "{}: installed the Tether skill in {}",
        agent.label(),
        shown(&folder)
    )];
    for (name, content) in FILES {
        let path = folder.join(name);
        let unchanged = fs::read_to_string(&path).is_ok_and(|current| current == *content);
        if unchanged {
            lines.push(format!("  unchanged {}", shown(&path)));
        } else {
            write_atomically(&folder, name, content).map_err(failed)?;
            lines.push(format!("  wrote {}", shown(&path)));
        }
    }
    lines.push(format!("  {}", agent.after_install()));
    Ok(lines)
}

fn uninstall_one(agent: Agent, base: &Path) -> Result<Vec<String>, Failure> {
    let folder = skill_folder(base, agent);
    match inspect(&folder)? {
        State::Absent => Ok(vec![format!(
            "{}: the Tether skill is not installed at {}",
            agent.label(),
            shown(&folder)
        )]),
        State::Blocked(reason) => Err(failed(format!("{}: {reason}.", agent.label()))),
        State::Ours(_) | State::Foreign(_) => {
            let Some(names) = read_manifest(&folder) else {
                return Err(failed(format!(
                    "{}: {} was not installed by `tether skill install`; left alone.",
                    agent.label(),
                    shown(&folder)
                )));
            };
            let mut lines = vec![format!(
                "{}: removed the Tether skill from {}",
                agent.label(),
                shown(&folder)
            )];
            for name in names.iter().map(String::as_str).chain([MANIFEST]) {
                let path = folder.join(name);
                match fs::remove_file(&path) {
                    Ok(()) => lines.push(format!("  removed {}", shown(&path))),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(failed(format!(
                            "{}: cannot remove {}: {error}",
                            agent.label(),
                            shown(&path)
                        )));
                    }
                }
            }
            match fs::remove_dir(&folder) {
                Ok(()) => lines.push(format!("  removed {}", shown(&folder))),
                Err(_) => lines.push(format!("  kept {}: it holds other files", shown(&folder))),
            }
            Ok(lines)
        }
    }
}

fn path_line(agent: Agent, base: &Path) -> Result<String, Failure> {
    let folder = skill_folder(base, agent);
    let status = match inspect(&folder)? {
        State::Absent => "not installed",
        State::Ours(names) if names.is_empty() => "not installed",
        State::Ours(_) => "installed",
        State::Foreign(_) => "a folder Tether did not write is there",
        State::Blocked(_) => "blocked by something that is not a folder",
    };
    Ok(format!(
        "{:<13}{}  ({status})",
        format!("{}:", agent.label()),
        shown(&folder)
    ))
}

/// The agents to act on: the ones asked for; else, for an install and `path`, those whose
/// configuration folder is in the home folder; for an uninstall, both.
fn agents_for(request: &Request, home: Option<&Path>) -> Result<Vec<Agent>, Failure> {
    if !request.agents.is_empty() {
        return Ok(Agent::ALL
            .into_iter()
            .filter(|agent| request.agents.contains(agent))
            .collect());
    }
    match request.verb {
        Verb::Uninstall | Verb::Path | Verb::Show => Ok(Agent::ALL.to_vec()),
        Verb::Install => {
            let found: Vec<Agent> = Agent::ALL
                .into_iter()
                .filter(|agent| home.is_some_and(|h| h.join(agent.config_folder()).is_dir()))
                .collect();
            if found.is_empty() {
                Err(failed(
                    "Neither ~/.claude nor ~/.codex exists, so there is no agent to install for. \
                     Name one with --claude or --codex.",
                ))
            } else {
                Ok(found)
            }
        }
    }
}

fn note(failure: Failure, err: &mut Vec<String>, code: &mut i32) {
    err.push(failure.message);
    // A usage error outranks a plain failure.
    if *code == exit::OK || failure.code == exit::USAGE {
        *code = failure.code;
    }
}

/// Runs the request against `home`; returns the lines for stdout and the lines for stderr, and
/// the exit status.
pub fn execute(request: &Request, home: Option<&Path>) -> (Vec<String>, Vec<String>, i32) {
    if request.verb == Verb::Show {
        let text = FILES[0].1;
        return (
            vec![text.trim_end_matches('\n').to_owned()],
            vec![],
            exit::OK,
        );
    }
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut code = exit::OK;
    let (agents, base) = match (agents_for(request, home), base(request, home)) {
        (Ok(agents), Ok(base)) => (agents, base),
        (Err(failure), _) | (_, Err(failure)) => {
            note(failure, &mut err, &mut code);
            return (out, err, code);
        }
    };
    for agent in agents {
        let result = match request.verb {
            Verb::Install => install_one(agent, &base, request.force),
            Verb::Uninstall => uninstall_one(agent, &base),
            Verb::Path => path_line(agent, &base).map(|line| vec![line]),
            Verb::Show => unreachable!("handled above"),
        };
        match result {
            Ok(lines) => out.extend(lines),
            Err(failure) => note(failure, &mut err, &mut code),
        }
    }
    (out, err, code)
}

/// `tether skill …` for the real home folder.
pub fn run(request: &Request) -> i32 {
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let (out, err, code) = execute(request, home.as_deref());
    for line in out {
        println!("{line}");
    }
    for line in err {
        eprintln!("tether: {line}");
    }
    code
}

/// The text of one of the skill's files, for tests and `tether skill show`.
pub fn file(name: &str) -> Option<&'static str> {
    FILES
        .iter()
        .find(|(file_name, _)| *file_name == name)
        .map(|(_, content)| *content)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(label: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("tether-skill-unit-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn request(verb: Verb, agents: &[Agent]) -> Request {
        Request {
            verb,
            agents: agents.to_vec(),
            project: None,
            force: false,
        }
    }

    #[test]
    fn the_skill_is_embedded() {
        assert!(FILES[0].1.starts_with("---\nname: tether\n"));
        assert_eq!(file("reference.md"), Some(FILES[1].1));
        assert_eq!(file("nope"), None);
    }

    #[test]
    fn each_agent_reads_a_different_folder() {
        let base = Path::new("/base");
        assert_eq!(
            skill_folder(base, Agent::Claude),
            Path::new("/base/.claude/skills/tether")
        );
        assert_eq!(
            skill_folder(base, Agent::Codex),
            Path::new("/base/.agents/skills/tether")
        );
    }

    #[test]
    fn a_manifest_may_only_name_plain_files() {
        let folder = scratch("manifest");
        for (text, expected) in [
            (r#"{"files":["SKILL.md"]}"#, Some(vec!["SKILL.md"])),
            (r#"{"files":["../x"]}"#, None),
            (r#"{"files":["a/b"]}"#, None),
            (r#"{"files":[".."]}"#, None),
            (r#"{"files":[1]}"#, None),
            ("not json", None),
        ] {
            fs::write(folder.join(MANIFEST), text).unwrap();
            let expected = expected.map(|v| v.into_iter().map(String::from).collect::<Vec<_>>());
            assert_eq!(read_manifest(&folder), expected, "{text}");
        }
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn install_then_uninstall_leaves_nothing_behind() {
        let home = scratch("roundtrip");
        let (out, err, code) = execute(&request(Verb::Install, &[Agent::Claude]), Some(&home));
        assert_eq!(code, 0, "{err:?}");
        assert!(out.iter().any(|l| l.contains("wrote")));
        let folder = skill_folder(&home, Agent::Claude);
        assert_eq!(
            fs::read_to_string(folder.join("SKILL.md")).unwrap(),
            FILES[0].1
        );
        let (_, err, code) = execute(&request(Verb::Uninstall, &[Agent::Claude]), Some(&home));
        assert_eq!(code, 0, "{err:?}");
        assert!(!folder.exists());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn install_without_agents_needs_one_to_exist() {
        let home = scratch("none");
        let (_, err, code) = execute(&request(Verb::Install, &[]), Some(&home));
        assert_eq!(code, exit::FAILED);
        assert!(err[0].contains("--claude"), "{err:?}");
        fs::create_dir_all(home.join(".codex")).unwrap();
        let (out, _, code) = execute(&request(Verb::Install, &[]), Some(&home));
        assert_eq!(code, 0);
        assert!(out[0].starts_with("Codex:"), "{out:?}");
        assert!(!home.join(".claude").exists());
        let _ = fs::remove_dir_all(&home);
    }
}
