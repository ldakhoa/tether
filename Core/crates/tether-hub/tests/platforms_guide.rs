//! What the guides say about the systems Tether runs on, against the files that decide it: the
//! version the Mac app is built for, the runners of the automated checks and the systems the
//! packages are published for.

// Only the way to the repository is used here.
#[allow(dead_code)]
#[path = "docs/sources.rs"]
mod sources;

fn read(path: &str) -> String {
    std::fs::read_to_string(sources::root().join(path))
        .expect(path)
        .replace("\r\n", "\n")
}

/// The workflows of the automated checks, each with the runners it names whose label starts with
/// one of `kinds` and goes on with a version.
fn runners(kinds: &[&str]) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(sources::root().join(".github/workflows")).unwrap() {
        let entry = entry.unwrap();
        let file = entry.file_name().into_string().unwrap();
        let text = std::fs::read_to_string(entry.path()).unwrap();
        for word in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-') {
            let named = kinds.iter().any(|kind| {
                word.strip_prefix(kind).is_some_and(|version| {
                    version == "latest" || version.starts_with(|c: char| c.is_ascii_digit())
                })
            });
            if named {
                found.push((file.clone(), word.to_owned()));
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

#[test]
fn the_guide_on_new_releases_names_the_version_and_runner_in_use() {
    let guide = read("docs/devices.md");
    let section = guide
        .split_once("\n## New system and Xcode releases\n")
        .unwrap()
        .1;
    let section = section.split("\n## ").next().unwrap().replace('\n', " ");
    let project = read("Project.swift");
    let target = project.split_once(".macOS(\"").unwrap().1;
    let major = target.split(['.', '"']).next().unwrap();
    assert!(
        section.contains(&format!("needs macOS {major} or later")),
        "{section}"
    );
    let runners = runners(&["macos-", "xcode-"]);
    assert!(!runners.is_empty());
    for (file, runner) in runners {
        assert!(
            section.contains(&format!("`{runner}`")),
            "{file} runs on {runner}: {section}"
        );
    }
}

#[test]
fn the_table_of_systems_offers_windows_the_browser_and_wsl_while_nothing_is_built_for_it() {
    let guide = read("docs/fleet.md");
    let section = guide
        .split_once("\n## What each system can do\n")
        .unwrap()
        .1;
    let rows: Vec<Vec<&str>> = section
        .lines()
        .skip_while(|line| !line.starts_with('|'))
        .take_while(|line| line.starts_with('|'))
        .skip(2)
        .map(|line| line.trim_matches('|').split('|').map(str::trim).collect())
        .collect();
    assert!(rows.len() >= 6, "{rows:?}");
    for row in &rows {
        assert_eq!(row.len(), 4, "{row:?}");
        // Everything in the table is something a Mac does.
        assert!(row[1].starts_with("Yes"), "{row:?}");
        assert_eq!(
            row[3].starts_with("Yes"),
            row[0].contains("in a browser") && row[0].starts_with("Open"),
            "{row:?}"
        );
    }
    // The workers a Windows PC lends are Linux programs inside WSL 2.
    let workers = "Lend Android emulators to agents and CI";
    let workers = rows.iter().find(|row| row[0] == workers).unwrap();
    assert!(workers[3].starts_with("In [WSL 2]"), "{workers:?}");
    // Both Windows runners exercise Linux builds inside WSL. A native Windows build or
    // another Windows workflow needs its own entry in the platform guide.
    assert!(
        section.contains("standalone host")
            && section.contains("standalone.md#windows-11-x64-with-wsl-2")
    );
    let windows = runners(&["windows-"]);
    assert_eq!(windows.len(), 2, "{windows:?}");
    for ((file, runner), expected) in windows
        .iter()
        .zip(["fleet-windows-wsl.yml", "standalone-linux.yml"])
    {
        assert_eq!(file, expected, "{runner}");
        let workflow = read(&format!(".github/workflows/{file}"));
        let job = workflow
            .split_once(&format!("runs-on: {runner}"))
            .unwrap()
            .1;
        assert!(
            job.contains("wsl @guest") && job.contains("--exec"),
            "{file}"
        );
        assert!(!job.contains("cargo build"), "{file}");
    }
    let package: serde_json::Value =
        serde_json::from_str(&read("Tools/tether-distribution/package.json")).unwrap();
    assert_eq!(package["os"], serde_json::json!(["darwin"]));
}
