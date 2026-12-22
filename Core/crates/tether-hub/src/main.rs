//! `tether-hub`: runs a fleet hub and manages its Macs and invites. `tether hub` runs the same
//! commands (see `tether_hub::command`).

use std::process::ExitCode;

use tether_hub::command::{
    self, ACCESS_OPTIONS, COMPONENT_OPTIONS, Command, ComponentCommand, Settings,
};

const PROGRAM: &str = "tether-hub";

enum Invocation {
    Help,
    Run(Command, Box<Settings>),
}

fn parse(arguments: impl Iterator<Item = String>) -> Result<Invocation, String> {
    let mut settings = Settings::default();
    let mut words = Vec::new();
    let mut access = Vec::new();
    let mut json = false;
    let (mut lines, mut since, mut after, mut follow) = (None, None, None, false);
    let (mut event, mut host, mut csv, mut by) = (None, None, false, None);
    let mut request = None;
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
        // Every setting of the table is an option of the same name.
        if let Some(setting) = flag.strip_prefix("--").and_then(tether_hub::settings::find) {
            let text = value(&flag)?;
            settings.set_option(setting.key, text);
            continue;
        }
        // `component` has options of its own, `--host` among them, which may repeat.
        if words.first().is_some_and(|word| word == "component")
            && let Some((_, takes)) = COMPONENT_OPTIONS
                .iter()
                .find(|(name, takes)| flag == format!("--{name}") && (*takes || inline.is_none()))
        {
            let text = if *takes { Some(value(&flag)?) } else { None };
            words.push(flag);
            words.extend(text);
            continue;
        }
        match flag.as_str() {
            "--event" => event = Some(value("--event")?),
            "--host" => host = Some(value("--host")?),
            "--by" => by = Some(value("--by")?),
            "--request" => request = Some(value("--request")?),
            "--csv" if inline.is_none() => csv = true,
            "--lines" => lines = Some(value("--lines")?),
            "--since" => since = Some(value("--since")?),
            "--after" => after = Some(value("--after")?),
            "--follow" if inline.is_none() => follow = true,
            "--json" => json = true,
            "-h" | "--help" => return Ok(Invocation::Help),
            "help" if words.is_empty() => return Ok(Invocation::Help),
            flag if flag.starts_with("--") => {
                let known = ACCESS_OPTIONS
                    .iter()
                    .find(|(name, takes)| flag[2..] == **name && (*takes || inline.is_none()));
                let Some((_, takes)) = known else {
                    return Err(format!("Unknown option {flag}."));
                };
                access.push(flag.to_owned());
                if *takes {
                    access.push(value(flag)?);
                }
            }
            _ => words.push(argument),
        }
    }
    if words.is_empty() {
        return Ok(Invocation::Help);
    }
    if let Some(flag) = access.first().filter(|_| words[0] != "access") {
        return Err(format!("{flag} goes with access."));
    }
    words.extend(access);
    if words[0] == "component" {
        // Its own sentence says more than "Unknown command".
        let operation: Vec<&str> = words[1..].iter().map(String::as_str).collect();
        ComponentCommand::parse(&operation)?;
    }
    if let Some(file) = request {
        words.extend(["--request".to_owned(), file]);
    }
    let command = match Command::parse(&words) {
        Some(Command::Component { operation, .. }) => Command::Component { operation, json },
        Some(Command::Status { .. }) => Command::Status { json },
        Some(Command::Logs { options, .. }) => Command::Logs { json, options },
        Some(Command::Usage { csv, since, by, .. }) => Command::Usage {
            json,
            csv,
            since,
            by,
        },
        Some(Command::Access { operation, .. }) => Command::Access { operation, json },
        Some(Command::Config(command::Config::List { .. })) => {
            Command::Config(command::Config::List { json })
        }
        Some(_) if json => {
            return Err(
                "--json goes with status, access, component, config list, logs, events or usage."
                    .into(),
            );
        }
        Some(command) => command,
        None => return Err(format!("Unknown command.\n\n{}", command::usage(PROGRAM))),
    };
    let command = command
        .with_log_options(lines.as_deref(), since.as_deref(), after.as_deref(), follow)?
        .with_operations_options(event.as_deref(), host.as_deref(), csv, by.as_deref())?;
    if json && csv {
        return Err("Choose either --json or --csv.".into());
    }
    Ok(Invocation::Run(command, Box::new(settings)))
}

/// The settings `serve` would run with, for `tether-hub service install` and `print`.
fn serve_settings(options: &[String]) -> Result<Settings, String> {
    let words = std::iter::once("serve".to_owned()).chain(options.iter().cloned());
    match parse(words)? {
        Invocation::Run(Command::Serve, settings) => Ok(*settings),
        _ => Err("These are not options of tether-hub serve.".into()),
    }
}

/// `serve --log-file <path>`: the program writes its own bounded log (a macOS service). Only
/// `serve` takes it out; any other command refuses it as an unknown option.
fn serve_log_file(arguments: &mut Vec<String>) -> Result<Option<std::path::PathBuf>, String> {
    if arguments.first().is_some_and(|word| word == "serve") {
        tether_service::log::take_log_file(arguments)
    } else {
        Ok(None)
    }
}

fn main() -> ExitCode {
    let mut arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.first().map(String::as_str) {
        Some("--version" | "-V") => {
            println!("{PROGRAM} {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some("service") => {
            let code = tether_hub::service::run(&arguments[1..], &serve_settings);
            return ExitCode::from(u8::try_from(code).unwrap_or(1));
        }
        _ => {}
    }
    let capture = match serve_log_file(&mut arguments) {
        Ok(Some(path)) => {
            match tether_service::log::capture(&path, PROGRAM, env!("CARGO_PKG_VERSION")) {
                Ok(capture) => Some(capture),
                Err(error) => {
                    eprintln!("Could not open the log {}: {error}", path.display());
                    return ExitCode::FAILURE;
                }
            }
        }
        Ok(None) => None,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let code = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime.block_on(run(arguments)),
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    };
    if let Some(capture) = capture {
        capture.finish();
    }
    code
}

async fn run(arguments: Vec<String>) -> ExitCode {
    let (command, settings) = match parse(arguments.into_iter()) {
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
        assert_eq!(settings.get("trusted-proxies"), Some("192.0.2.4,::1"));
    }

    #[test]
    fn access_options_go_with_access_only() {
        let read = |arguments: &[&str]| parse(arguments.iter().map(|word| (*word).to_owned()));
        for arguments in [
            &["access", "issue", "--staging", "--config", "/etc/dns.json"][..],
            &["access", "issue", "/etc/dns.json", "--staging"],
            &["access", "--staging", "issue", "--config=/etc/dns.json"],
        ] {
            let Ok(Invocation::Run(Command::Access { operation, .. }, _)) = read(arguments) else {
                panic!("{arguments:?}");
            };
            assert!(matches!(operation, command::AccessOperation::Trial(file, _)
                if file == std::path::Path::new("/etc/dns.json")));
        }
        for arguments in [
            &["host", "add", "Studio", "--yes"][..],
            &["serve", "--config", "/etc/dns.json"],
            &["access", "status", "--yes"],
            &["access", "renew", "/etc/dns.json", "--staging"],
            &["access", "issue", "/etc/dns.json", "--staging=1"],
            &[
                "access",
                "issue",
                "/etc/dns.json",
                "--config",
                "/etc/other.json",
            ],
            &["access", "issue", "--staging"],
            &["access", "publish-address", "/etc/dns.json", "--address"],
            &[
                "access",
                "publish-address",
                "/etc/dns.json",
                "--remove",
                "--public",
            ],
        ] {
            assert!(read(arguments).is_err(), "{arguments:?}");
        }
    }

    #[test]
    fn only_serve_takes_a_log_file() {
        let words = |text: &str| text.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let mut arguments = words("serve --log-file /Users/someone/hub.log --listen 127.0.0.1:0");
        assert_eq!(
            serve_log_file(&mut arguments).unwrap(),
            Some("/Users/someone/hub.log".into())
        );
        assert_eq!(arguments, words("serve --listen 127.0.0.1:0"));
        // Any other command keeps the option, and its parser refuses it.
        let mut arguments = words("status --log-file /Users/someone/hub.log");
        assert_eq!(serve_log_file(&mut arguments).unwrap(), None);
        assert!(parse(arguments.into_iter()).is_err());
    }
}
