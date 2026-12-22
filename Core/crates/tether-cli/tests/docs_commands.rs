//! The commands the guides tell a person to type with `tether` are commands the program has,
//! with options it names (in `tether <command> --help`, which lists the options of that command
//! and the ones every command takes). A failure names the file, the line and the word.

#[path = "../../tether-hub/tests/docs/parser.rs"]
mod parser;

/// The commands of `tether --help`: the first word of each line under a heading of the list.
fn commands() -> Vec<String> {
    let help = parser::say(env!("CARGO_BIN_EXE_tether"), &["--help"]);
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
fn every_tether_command_in_the_guides_is_one_the_program_lists() {
    let commands = commands();
    assert!(commands.contains(&"serve".to_owned()), "{commands:?}");
    assert!(commands.contains(&"hub".to_owned()), "{commands:?}");
    let problems = parser::check("tether", env!("CARGO_BIN_EXE_tether"), &commands);
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
    assert!(parser::typed("tether").len() > 50);
}
