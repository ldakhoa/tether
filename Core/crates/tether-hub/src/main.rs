//! `tether-hub`: runs a fleet hub and manages its Macs and invites. `tether hub` runs the same
//! commands (see `tether_hub::command`).

use std::path::PathBuf;
use std::process::ExitCode;

use tether_hub::command::{self, Command, Settings};

const PROGRAM: &str = "tether-hub";

enum Invocation {
    Help,
    Run(Command, Box<Settings>),
}

fn parse(arguments: impl Iterator<Item = String>) -> Result<Invocation, String> {
    let mut settings = Settings::default();
    let mut words = Vec::new();
    let mut json = false;
    let mut arguments = arguments.peekable();
    while let Some(argument) = arguments.next() {
        let (flag, inline) = match argument.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_owned(), Some(value.to_owned()))
            }
            _ => (argument.clone(), None),
        };
        let mut value = |name: &str| {
            inline
                .clone()
                .or_else(|| arguments.next())
                .ok_or_else(|| format!("{name} needs a value."))
        };
        match flag.as_str() {
            "--state-dir" => settings.state_dir = Some(PathBuf::from(value("--state-dir")?)),
            "--listen" => settings.listen = Some(value("--listen")?),
            "--public-origin" => settings.public_origin = Some(value("--public-origin")?),
            "--trusted-proxies" => settings.trusted_proxies = Some(value("--trusted-proxies")?),
            "--web-root" => settings.web_root = Some(PathBuf::from(value("--web-root")?)),
            "--session-grace" => settings.session_grace = Some(value("--session-grace")?),
            "--load-limit" => settings.load_limit = Some(value("--load-limit")?),
            "--agent-devices" => settings.agent_devices = Some(value("--agent-devices")?),
            "--json" => json = true,
            "-h" | "--help" => return Ok(Invocation::Help),
            "help" if words.is_empty() => return Ok(Invocation::Help),
            flag if flag.starts_with("--") => return Err(format!("Unknown option {flag}.")),
            _ => words.push(argument),
        }
    }
    if words.is_empty() {
        return Ok(Invocation::Help);
    }
    let command = match Command::parse(&words) {
        Some(Command::Status { .. }) => Command::Status { json },
        Some(_) if json => return Err("--json goes with status.".into()),
        Some(command) => command,
        None => return Err(format!("Unknown command.\n\n{}", command::usage(PROGRAM))),
    };
    Ok(Invocation::Run(command, Box::new(settings)))
}

#[tokio::main]
async fn main() -> ExitCode {
    let (command, settings) = match parse(std::env::args().skip(1)) {
        Ok(Invocation::Help) => {
            print!("{}", command::usage(PROGRAM));
            return ExitCode::SUCCESS;
        }
        Ok(Invocation::Run(command, settings)) => (command, settings),
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let settings = settings.with_environment(|name| std::env::var(name).ok());
    match command::run(&command, &settings, PROGRAM, &mut std::io::stdout()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_reads_the_proxy_list() {
        let arguments = ["serve", "--trusted-proxies=192.0.2.4,::1"];
        let Invocation::Run(Command::Serve, settings) =
            parse(arguments.into_iter().map(str::to_owned)).unwrap()
        else {
            panic!("expected serve");
        };
        assert_eq!(settings.trusted_proxies.as_deref(), Some("192.0.2.4,::1"));
    }
}
