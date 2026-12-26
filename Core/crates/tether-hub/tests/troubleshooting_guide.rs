//! The troubleshooting guide as a person finds their way through it: its opening list reaches
//! every group of failures and every group is in the list, so a section added to the guide
//! stays reachable. The commands the guide names are checked with every other guide in
//! `docs_commands.rs`.

#[path = "docs/sources.rs"]
mod sources;

use std::path::PathBuf;

fn guide() -> String {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../docs/fleet-troubleshooting.md");
    std::fs::read_to_string(path).expect("docs/fleet-troubleshooting.md")
}

/// The anchor a heading gets on the page: lower case, punctuation dropped, spaces as hyphens.
fn anchor(heading: &str) -> String {
    heading
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-')
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

#[test]
fn every_link_of_the_opening_list_reaches_a_group_and_every_group_is_in_the_list() {
    let text = guide();
    let headings: Vec<(usize, String)> = text
        .lines()
        .enumerate()
        .filter_map(|(index, line)| Some((index + 1, anchor(line.strip_prefix("## ")?))))
        .collect();
    let first = text
        .lines()
        .position(|line| line.starts_with("## "))
        .unwrap();
    let links: Vec<(usize, &str)> = text
        .lines()
        .enumerate()
        .take(first)
        .filter_map(|(index, line)| {
            Some((
                index + 1,
                line.strip_prefix("- [")?
                    .split_once("](#")?
                    .1
                    .strip_suffix(')')?,
            ))
        })
        .collect();
    for (line, link) in &links {
        assert!(
            headings.iter().any(|(_, heading)| heading == link),
            "docs/fleet-troubleshooting.md:{line}: the link `#{link}` reaches no `##` heading"
        );
    }
    for (line, heading) in &headings {
        assert!(
            links.iter().any(|(_, link)| link == heading),
            "docs/fleet-troubleshooting.md:{line}: the group `{heading}` is not in the opening list"
        );
    }
}

#[test]
fn the_guide_is_grouped_by_where_a_person_is_stuck() {
    let text = guide();
    // Only the titles of the links count: the paragraph above them says "hub" and "Mac" too.
    let list: String = text
        .lines()
        .take_while(|line| !line.starts_with("## "))
        .filter_map(|line| Some(line.strip_prefix("- [")?.split_once("](")?.0))
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase();
    // A person who cannot start the hub, join a Mac, sign in, open a device, upload a build,
    // use an agent or read a run finds a link for it.
    for place in ["hub", "mac", "sign in", "device", "build", "agent", "run"] {
        assert!(
            list.contains(place),
            "the opening list has nothing for `{place}`:\n{list}"
        );
    }
}

#[test]
fn every_switch_the_video_group_names_is_one_a_program_reads() {
    let named = sources::switches(
        "docs/fleet-troubleshooting.md",
        "Video hitches or an emulator has no picture",
    );
    for expected in [
        "--allow-screenshots",
        "--load-limit",
        "TETHER_ANDROID_BACKEND",
    ] {
        assert!(named.iter().any(|name| name == expected), "{named:?}");
    }
    let unread = sources::unread(&sources::programs(), &named);
    assert!(
        unread.is_empty(),
        "the guide names what no program reads: {unread:?}"
    );
}
