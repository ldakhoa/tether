//! The commands the guides tell a person to type with `tether-fleet` are commands the program
//! has, with options it names (in its help or in the help of that command). A failure names the
//! file, the line and the word.

#[path = "../../tether-hub/tests/docs/parser.rs"]
mod parser;

use std::process::{Command, Stdio};

use tether_fleet_client::steps;

/// The exit status when no hold has the name, or none is there.
const NO_SESSION: i32 = 9;

/// The commands of `tether-fleet --help`: the first word of each indented line.
fn commands() -> Vec<String> {
    let help = parser::say(env!("CARGO_BIN_EXE_tether-fleet"), &["--help"]);
    let mut commands: Vec<String> = help
        .lines()
        .filter(|line| line.starts_with("  ") && !line.starts_with("   "))
        .filter_map(|line| line.split_whitespace().next())
        .filter(|word| word.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
        .map(str::to_owned)
        .collect();
    commands.sort();
    commands.dedup();
    commands
}

#[test]
fn every_tether_fleet_command_in_the_guides_is_one_the_program_lists() {
    let commands = commands();
    assert!(commands.contains(&"devices".to_owned()), "{commands:?}");
    let problems = parser::check(
        "tether-fleet",
        env!("CARGO_BIN_EXE_tether-fleet"),
        &commands,
    );
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
    assert!(parser::typed("tether-fleet").len() > 20);
}

/// The commands that act inside a held device get as far as looking for the hold, so their words
/// and values are ones the program takes. Any mistake in them ends with the status for usage.
#[test]
fn every_command_inside_a_device_in_the_guides_is_read_whole() {
    let home = tempfile::tempdir().unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for line in parser::typed("tether-fleet") {
        let Some([device, verb]) = line.words.get(1..3) else {
            continue;
        };
        if device != "device" || (verb != "shell" && steps::find(verb).is_none()) {
            continue;
        }
        let answer = Command::new(env!("CARGO_BIN_EXE_tether-fleet"))
            .args(&line.words[1..])
            .env_clear()
            .env("HOME", home.path())
            .env("XDG_STATE_HOME", home.path())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(
            answer.status.code(),
            Some(NO_SESSION),
            "{}: {}",
            line.at(verb),
            String::from_utf8_lossy(&answer.stderr)
        );
        seen.insert(verb.clone());
    }
    for verb in ["shell", "permissions", "location", "push", "logs", "crash"] {
        assert!(seen.contains(verb), "no guide shows `device {verb}`");
    }
}

/// The table of `docs/fleet-device-control.md` names every command there is, each by its name.
#[test]
fn the_guide_lists_every_command_inside_a_device() {
    let guide = include_str!("../../../../docs/fleet-device-control.md");
    let section = guide
        .split_once("### Work inside the held device")
        .and_then(|(_, rest)| rest.split_once("```sh"))
        .expect("the guide has the section and its first example")
        .0;
    let named: Vec<&str> = section
        .split('`')
        .skip(1)
        .step_by(2)
        .map(|word| word.trim_start_matches("device "))
        .collect();
    for step in steps::COMMANDS {
        assert!(named.contains(&step.name), "the table lacks {}", step.name);
    }
    assert!(named.contains(&"shell"));
}
