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

/// The workflows of the automated checks, as one text.
fn workflows() -> String {
    std::fs::read_dir(sources::root().join(".github/workflows"))
        .unwrap()
        .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect()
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
    let workflows = workflows();
    let mut runners: Vec<&str> = workflows
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .filter(|word| {
            ["macos-", "xcode-"].iter().any(|kind| {
                word.strip_prefix(kind)
                    .is_some_and(|version| version.starts_with(|c: char| c.is_ascii_digit()))
            })
        })
        .collect();
    runners.sort_unstable();
    runners.dedup();
    assert!(!runners.is_empty());
    for runner in runners {
        assert!(
            section.contains(&format!("`{runner}`")),
            "the checks run on {runner}: {section}"
        );
    }
}

#[test]
fn the_table_of_systems_offers_windows_only_the_browser_while_nothing_is_built_for_it() {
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
    // The day something is built or published for Windows, the table has to say so.
    assert!(!workflows().contains("windows-"));
    let package: serde_json::Value =
        serde_json::from_str(&read("Tools/tether-distribution/package.json")).unwrap();
    assert_eq!(package["os"], serde_json::json!(["darwin"]));
}
