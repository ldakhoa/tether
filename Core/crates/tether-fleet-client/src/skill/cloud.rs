//! The portable cloud skill has no client registration or Mac server.
//! Exports never change an existing folder or the user's MCP settings.

use std::fs;
use std::path::{Path, PathBuf};

use rustix::fs::{CWD, RenameFlags, renameat_with};

const SKILL: &str = include_str!("../../../../../Tools/tether-cloud/skills/tether-cloud/SKILL.md");
const CONNECT: &str =
    include_str!("../../../../../Tools/tether-cloud/skills/tether-cloud/references/connect.md");
const CHECK: &str =
    include_str!("../../../../../Tools/tether-cloud/skills/tether-cloud/references/check.md");
const SCRIPT: &str =
    include_str!("../../../../../Tools/tether-cloud/skills/tether-cloud/scripts/check.py");
const OPENAI: &str =
    include_str!("../../../../../Tools/tether-cloud/skills/tether-cloud/agents/openai.yaml");

pub(crate) fn body() -> Option<&'static str> {
    SKILL
        .split_once("\n---\n")
        .map(|(_, guide)| guide.trim_start())
}

/// Stdio and CLI readers do not have the plugin's relative paths.
pub(crate) fn with_references(text: &str) -> String {
    let skill = text
        .replace(
            "[Connect an agent](references/connect.md)",
            "Connect an agent below",
        )
        .replace("[Run a check](references/check.md)", "Run a check below");
    format!("{skill}\n{CONNECT}\n{CHECK}")
}

/// Publish a complete new skill, including the helper, in one rename.
pub fn export(skills: &Path) -> Result<PathBuf, String> {
    if skills.as_os_str().is_empty() {
        return Err("Give the directory that holds your agent's skills.".into());
    }
    let folder = skills.join("tether-cloud");
    let cannot = |error: std::io::Error| {
        format!(
            "Cannot export the cloud skill to {}. {error}",
            folder.display()
        )
    };
    fs::create_dir_all(skills).map_err(cannot)?;
    let temp = tempfile::tempdir_in(skills).map_err(cannot)?;
    for part in ["agents", "references", "scripts"] {
        fs::create_dir(temp.path().join(part)).map_err(cannot)?;
    }
    for (name, content) in [
        ("agents/openai.yaml", OPENAI),
        ("references/check.md", CHECK),
        ("references/connect.md", CONNECT),
        ("scripts/check.py", SCRIPT),
        ("SKILL.md", SKILL),
    ] {
        fs::write(temp.path().join(name), content).map_err(cannot)?;
    }
    renameat_with(CWD, temp.path(), CWD, &folder, RenameFlags::NOREPLACE).map_err(|error| {
        if error == rustix::io::Errno::EXIST {
            format!(
                "{} already exists. Choose another skills directory to leave this copy untouched.",
                folder.display()
            )
        } else {
            cannot(error.into())
        }
    })?;
    let _ = temp.keep();
    Ok(folder)
}
