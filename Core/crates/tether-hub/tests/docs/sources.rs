//! The sources of the programs, for checks that what a guide names is something they read.

use std::path::{Path, PathBuf};

/// The repository the crate stands in.
pub fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// Every Rust and Swift file of the programs, without their tests, fakes and demos, with its path
/// from the root of the repository.
pub fn programs() -> Vec<(String, String)> {
    let root = root();
    let mut folders = vec![root.join("App/Sources")];
    for (parent, inner) in [("Core/crates", "src"), ("Packages", "Sources")] {
        for entry in std::fs::read_dir(root.join(parent)).unwrap() {
            folders.push(entry.unwrap().path().join(inner));
        }
    }
    let mut found = Vec::new();
    for folder in folders {
        walk(&root, &folder, &mut found);
    }
    assert!(found.len() > 200, "only {} sources were read", found.len());
    found
}

fn walk(root: &Path, folder: &Path, found: &mut Vec<(String, String)>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        let name = path.strip_prefix(root).unwrap().display().to_string();
        if ["test", "Test", "Fake", "Demo"]
            .iter()
            .any(|word| name.contains(word))
        {
            continue;
        }
        if path.is_dir() {
            walk(root, &path, found);
        } else if name.ends_with(".rs") || name.ends_with(".swift") {
            found.push((name, std::fs::read_to_string(&path).unwrap()));
        }
    }
}

/// The options, variables and settings files named as code under the `##` heading of a guide.
pub fn switches(guide: &str, heading: &str) -> Vec<String> {
    let text = std::fs::read_to_string(root().join(guide)).expect(guide);
    let text = text.replace("\r\n", "\n");
    let section = text
        .split_once(&format!("\n## {heading}\n"))
        .unwrap_or_else(|| panic!("{guide} has no heading `{heading}`"))
        .1;
    let section = section.split("\n## ").next().unwrap();
    let mut found: Vec<String> = section
        .split('`')
        .skip(1)
        .step_by(2)
        .flat_map(str::split_whitespace)
        .map(|word| word.split('=').next().unwrap().to_owned())
        .filter(|word| {
            word.starts_with("--") || word.starts_with("TETHER_") || word.ends_with(".json")
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Those of `names` that no program writes as the start of a string.
pub fn unread<'a>(programs: &[(String, String)], names: &'a [String]) -> Vec<&'a String> {
    names
        .iter()
        .filter(|name| {
            let quoted = format!("\"{name}");
            !programs.iter().any(|(_, text)| text.contains(&quoted))
        })
        .collect()
}
