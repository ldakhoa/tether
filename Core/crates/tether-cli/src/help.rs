//! `--help`: the top-level overview grouped by what the commands do, and one page per command.

use crate::spec::{COMMON, Cmd, Group, Opt};

const COLUMN: usize = 30;

fn option_line(option: &Opt) -> String {
    let mut left = String::from("  ");
    match option.short {
        Some(short) => left.push_str(&format!("-{short}, ")),
        None => left.push_str("    "),
    }
    left.push_str(&format!("--{}", option.long));
    if let Some(value) = option.value {
        left.push_str(&format!(" <{value}>"));
    }
    if left.len() < COLUMN {
        format!("{left:<COLUMN$}{}", option.help)
    } else {
        format!("{left}\n{:<COLUMN$}{}", "", option.help)
    }
}

pub const EXIT_CODES: &str = "\
Exit codes:
  0  success
  1  the tool reported an error, or Tether did not answer within --timeout
  2  bad usage: an unknown command or option, a missing or wrong argument
  3  Tether is not running, not reachable, or its MCP server is off
  4  you declined an approval (in Tether, or in this terminal)
  5  the running Tether does not have the tool the command needs
  6  tether headless: another Tether already serves the socket
  7  it needs a person (an approval, a passcode, or request_user) and nobody could be asked:
     no Tether window, no terminal for the daemon, and this command not run in one";

pub fn overview(commands: &[Cmd]) -> String {
    let mut text = String::new();
    text.push_str("tether: drive Tether's simulators and devices from the command line.\n\n");
    text.push_str("Usage:\n  tether [options] <command> [arguments]\n  tether <command> --help\n");
    // The column follows the longest name, so a long name never runs into its summary.
    let width = commands.iter().map(|c| c.name.len()).max().unwrap_or(0) + 2;
    for group in Group::ALL {
        text.push_str(&format!("\n{}:\n", group.title()));
        for command in commands.iter().filter(|c| c.group == group) {
            text.push_str(&format!("  {:<width$}{}\n", command.name, command.summary));
        }
    }
    text.push_str("\nOptions for every command:\n");
    for option in COMMON {
        text.push_str(&option_line(option));
        text.push('\n');
    }
    text.push_str("  -V, --version               Print the version.\n");
    text.push_str("\nTether asks you before it installs, removes, opens URLs, copies app data, changes its\nsettings or builds: in its window, in the terminal `tether serve` runs in, or, with neither,\nin the terminal you run the command in (never from piped input). The command waits for your\nanswer, up to --timeout. With nobody to ask it fails with exit code 7.\n");
    text.push_str("\nImages in a result (screenshots) are saved to files, never printed.\n");
    text.push('\n');
    text.push_str(EXIT_CODES);
    text.push_str("\n\nEnvironment:\n");
    text.push_str(
        "  TETHER_URL            Remote MCP URL, after --url and --socket and before the saved connection.\n",
    );
    text.push_str("  TETHER_AUTH_TOKEN     Bearer token for remote MCP and tunnel (overridden by --auth-token).\n");
    text.push_str("  TETHER_MCP_SOCKET     The socket to connect to (--socket replaces it). Default:\n                        Tether's own, in ~/Library/Application Support/Tether.\n");
    text.push_str(
        "  TETHER_MCP_NO_LAUNCH  Set to 1 to never start Tether (same as --no-launch).\n",
    );
    text.push_str("  TETHER_BUNDLE_ID      The build of Tether to start, switch and quit: dev.tether.Tether.debug for a\n                        Debug build (for contributors; a tool inside an app uses that app). Default:\n                        the release, dev.tether.Tether. Pair it with --socket.\n");
    text.push_str("  TETHER_DEVICE         The device a command acts on when none is given (--device replaces it).\n                        `tether simulator run` sets it for the command it runs.\n");
    text.push_str("\nExamples:\n  tether devices\n  tether screenshot -o home.png\n  tether tap \"Sign In\"\n  tether call list_apps include_system=true --json\n  tether skill install\n");
    text.push_str("\nEvery command has --help with an example. `tether tools` lists every tool\nTether offers, `tether tools <tool>` shows one with its arguments, and\n`tether call <tool>` runs any of them by name.\n");
    text
}

pub fn command(command: &Cmd) -> String {
    let mut text = format!("tether {}: {}\n\n", command.name, command.summary);
    text.push_str(
        &format!("Usage:\n  tether {} {}\n", command.name, command.usage).replace(" \n", "\n"),
    );
    if !command.options.is_empty() {
        text.push_str("\nOptions:\n");
        for option in command.options {
            text.push_str(&option_line(option));
            text.push('\n');
        }
    }
    text.push_str("\nOptions for every command:\n");
    // The agent setup commands only read and write files: the connection options mean nothing.
    let common = COMMON.iter().filter(|option| {
        !command.options.iter().any(|specific| specific.long == option.long)
            && (command.group != Group::Agents || option.long == "help")
            && !(matches!(option.long, "save-script" | "save-script-input")
                && matches!(command.name, "status" | "connect" | "disconnect" | "tunnel" | "app"
                    | "mcp" | "headless" | "serve" | "remote" | "simulator" | "watch" | "tools" | "replay"))
            && !(matches!(command.name, "app" | "mcp" | "headless" | "tunnel" | "connect" | "disconnect")
                && option.long == "url")
            && !(matches!(command.name, "app" | "mcp" | "headless" | "disconnect")
                && option.long == "auth-token")
            // `watch` draws on the terminal: there is no result to print as JSON.
            && !(command.name == "watch" && option.long == "json")
            // `app` and `mcp` act on Tether itself, not on a device.
            && !(matches!(command.name, "app" | "mcp" | "simulator") && option.long == "device")
            // headless serves every device, starts Tether itself and runs until it quits.
            && !(command.name == "headless"
                && matches!(option.long, "device" | "no-launch" | "timeout"))
    });
    for option in common {
        let mut shortened = *option;
        // The device option is explained once, in the overview; here it is a reminder.
        if shortened.long == "device" {
            shortened.help =
                "The device to act on. Left out, $TETHER_DEVICE, else the one booted device.";
        }
        text.push_str(&option_line(&shortened));
        text.push('\n');
    }
    if !command.notes.is_empty() {
        text.push_str(&format!("\n{}\n", command.notes));
    }
    text.push_str(&format!("\nExample:\n  {}\n", command.example));
    text.push_str("\nSee `tether --help` for the exit codes.\n");
    text
}
