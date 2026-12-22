//! The commands the guides tell a person to type with `tether-fleet` are commands the program
//! has, with options it names (in its help or in the help of that command). A failure names the
//! file, the line and the word.

#[path = "../../tether-hub/tests/docs/parser.rs"]
mod parser;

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
