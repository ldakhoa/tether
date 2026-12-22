//! The commands the guides tell a person to type with `tether-hub` are commands the program
//! has, with options it names. A failure names the file, the line and the word.

#[path = "docs/parser.rs"]
mod parser;

/// The commands of `tether-hub --help`: the second word of each usage line, and the alias the
/// help names for the log.
fn commands() -> Vec<String> {
    let help = parser::say(env!("CARGO_BIN_EXE_tether-hub"), &["--help"]);
    let mut commands: Vec<String> = help
        .lines()
        .filter(|line| line.starts_with("  tether-hub "))
        .filter_map(|line| line.split_whitespace().nth(1))
        .map(str::to_owned)
        .collect();
    if help.contains("(alias: events)") {
        commands.push("events".into());
    }
    commands.sort();
    commands.dedup();
    commands
}

#[test]
fn every_tether_hub_command_in_the_guides_is_one_the_program_lists() {
    let commands = commands();
    assert!(commands.contains(&"serve".to_owned()), "{commands:?}");
    let problems = parser::check("tether-hub", env!("CARGO_BIN_EXE_tether-hub"), &commands);
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
    // The guides do use the program: a parser that found nothing would pass.
    assert!(parser::typed("tether-hub").len() > 10);
}
