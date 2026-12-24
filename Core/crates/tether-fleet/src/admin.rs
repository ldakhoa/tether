//! `tether-fleet admin`: a hub's administration from another computer, with an administrator
//! token. The words, the requests and the text are those of `tether hub` on the hub's own
//! computer ([`tether_hub_link::administration`]); this sends them over HTTPS.

use std::io::Write;
use std::time::{Duration, Instant};

use tether_fleet_client::http_client::{HttpClient, Listened};
use tether_fleet_client::problem::Problem;
use tether_fleet_client::remote_connect::authorization;
use tether_fleet_client::session::exit;
use tether_fleet_client::token::Given;
use tether_hub_link::administration::{
    Command, OPTIONS, Side, Step, TOKEN_FILE_VARIABLE, TOKEN_VARIABLE,
};
use tether_hub_link::refusal::Code;

use crate::profile;

const HELP: &str = "Usage: tether-fleet admin [--hub <origin>] <command> [options] [--json]

  status                       What the hub is doing: work, waiting requests, storage, Macs
  holds                        Who holds or waits for a device, and since when
  release <hold>...            End holds and waiting requests; the Mac cleans up first
      --token <id>             All of one token
      --run <run>              All of one run
      --host <mac>             All on one Mac
      --all                    All of them
      --reason <text>          Tell the holder why, in up to 200 characters. The hub keeps it
      --yes                    End more than one
  hosts                        The Macs and what each is doing
  drain <mac>                  Give a Mac's devices to no new agent
  resume <mac>                 Go on giving them out
  pools                        The device pools: warm, busy and waiting
  baselines                    The versions disposable devices start from, and which Macs have them
  baselines remove <version>   Whether a Mac's pool would be asked to remove one, such as shop@1
      --host <mac>             The Mac, by its name or id. Its workers file has to allow this
      --apply                  Ask it now, and wait up to 30 seconds for its answer
  device list                  The devices, with their Macs' tags and the hub's own
  device tag <device>          The tags of one device: its session ID, or <mac>/<device>
      --set <tag,tag>          Give it these from the hub, beside those of its Mac
      --clear                  Take the hub's tags off it
  tokens                       The hub's tokens and when each was last used
  tokens revoke <id>...        Revoke tokens and end what they hold
      --unused-for <time>      Those not used for this long, such as 90d
      --person <id>            All of one person
      --yes                    Revoke more than one
  events                       The hub's event history
      --lines <count>  --since <time>  --after <id>  --event <name>  --host <mac>
      --follow                 Go on with each event as it happens, also after the hub was away
  usage                        Bookings and device time
      --since <time>  --by <group>
  logs                         The newest lines of the hub's log that name no address or file
      --lines <count>  --since <time>
      --level <level>          Only error, or also warn, info, debug: these and the graver ones
  settings                     Every setting in force and where it comes from; no secret is shown

Set TETHER_HUB_ADMIN_TOKEN to an administrator token, or TETHER_HUB_ADMIN_TOKEN_FILE to a private
file that holds it. The hub takes them only after its operator turned on admin-tokens. HTTPS only,
except on loopback. An id that begins with a dash goes after a lone --.
Exit status: 0 done, 1 not every device is known to be free or a version was not removed, 2 usage
or --yes needed, 3 no hub, 10 refused. See docs/fleet-hub.md.";

/// The administrator token's variables, as they were when the program started.
pub fn given() -> Given {
    Given {
        value: std::env::var(TOKEN_VARIABLE).ok(),
        file: std::env::var_os(TOKEN_FILE_VARIABLE).filter(|path| !path.is_empty()),
    }
}

/// The words of a command line without the options every command of the program takes.
#[derive(Debug, Default, PartialEq, Eq)]
struct Line {
    hub: Option<String>,
    json: bool,
    help: bool,
    words: Vec<String>,
}

fn read(args: &[String]) -> Result<Line, String> {
    let mut line = Line::default();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--" => {
                line.words.push(arg.clone());
                line.words.extend(rest.by_ref().cloned());
            }
            "--json" => line.json = true,
            "--help" | "-h" => line.help = true,
            "--hub" | "--token-file" => {
                let value = rest.next().ok_or_else(|| format!("{arg} needs a value"))?;
                set(&mut line, arg, value)?;
            }
            other => {
                if let Some((name @ ("--hub" | "--token-file"), value)) = other.split_once('=') {
                    set(&mut line, name, value)?;
                    continue;
                }
                line.words.push(arg.clone());
                // The value of an option is no option of its own, whatever it looks like.
                let takes = other.strip_prefix("--").is_some_and(|name| {
                    (OPTIONS.iter()).any(|(option, takes)| *takes && *option == name)
                });
                if takes && let Some(value) = rest.next() {
                    line.words.push(value.clone());
                }
            }
        }
    }
    // The word `admin` itself, wherever the common options stood.
    if line.words.first().is_some_and(|word| word == "admin") {
        line.words.remove(0);
    }
    Ok(line)
}

fn set(line: &mut Line, name: &str, value: &str) -> Result<(), String> {
    if name != "--hub" {
        return Err(format!(
            "admin takes its token from {TOKEN_VARIABLE} or {TOKEN_FILE_VARIABLE}, not from --token-file"
        ));
    }
    if line.hub.replace(value.to_owned()).is_some() {
        return Err("pass --hub only once".into());
    }
    Ok(())
}

pub fn run(args: &[String], given: &Given) -> Result<i32, Problem> {
    let line = read(args)?;
    if line.help || line.words.is_empty() {
        println!("{HELP}");
        return Ok(if line.help { exit::OK } else { exit::USAGE });
    }
    let command = Command::parse(&line.words, Side::Far)?;
    let origin = profile::origin(line.hub.as_deref())?;
    let token = given
        .resolve_named(None, TOKEN_FILE_VARIABLE)?
        .filter(|token| authorization(token).is_ok())
        .ok_or_else(|| {
            format!(
                "set {TOKEN_VARIABLE} to an administrator token, or {TOKEN_FILE_VARIABLE} to a private file that holds one"
            )
        })?;
    let client = HttpClient::hub(&origin, "--hub", Some(&token))?;
    if command.follows() {
        return follow(&client, &command, line.json);
    }
    let mut session = command.session(line.json);
    loop {
        let call = session.call();
        let body = call.body.as_ref().map(ToString::to_string);
        let reply = match client.administer(call.verb, &call.far(), body) {
            Ok(reply) => reply,
            // The hub goes on with a release it took; only asking how far it is failed.
            Err(problem)
                if session.may_ask_again()
                    && problem.refusal.code() == Some(Code::ConnectionLost) =>
            {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            Err(problem) => return Err(unanswered(problem, command.changes())),
        };
        match session.answered(reply.status, reply.answer) {
            Step::Wait(time) => std::thread::sleep(time),
            Step::Done { output, complete } => {
                let mut out = std::io::stdout();
                (out.write_all(output.as_bytes()).and_then(|()| out.flush()))
                    .map_err(|error| error.to_string())?;
                if !complete && command.waits() {
                    eprintln!("tether-fleet: Not every device is known to be free.");
                }
                return Ok(if complete { exit::OK } else { exit::FAILED });
            }
            Step::Refused { message, usage } => {
                let problem = Problem::answered(reply.status, reply.refusal, message);
                return Err(if usage {
                    problem.with_exit(exit::USAGE)
                } else {
                    problem
                });
            }
        }
    }
}

/// The shortest and the longest wait before the hub is asked again for the stream it lost.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);

/// Prints the hub's events as they happen. Once there was a stream, a lost one is taken up again
/// after the last event, so that nothing is missed and nothing printed twice.
fn follow(client: &HttpClient, command: &Command, json: bool) -> Result<i32, Problem> {
    let mut session = command.session(json);
    let path = session.call().far();
    let mut last = None;
    let mut connected = false;
    let mut away = false;
    let mut pause = FIRST_PAUSE;
    loop {
        let mut failed = None;
        let mut out = std::io::stdout().lock();
        let began = Instant::now();
        let listened = client.listen(&path, &mut last, &mut |data| {
            let Some(line) = command.told(data, json) else {
                return true;
            };
            let printed = out.write_all(line.as_bytes()).and_then(|()| out.flush());
            failed = printed.err();
            failed.is_none()
        });
        match listened {
            Ok(Listened::Enough) => {
                return match failed {
                    // Whoever read this, such as `head`, has what it wanted.
                    None => Ok(exit::OK),
                    Some(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(exit::OK),
                    Some(error) => Err(error.to_string().into()),
                };
            }
            Ok(Listened::Lost) => {
                connected = true;
                away = false;
                if began.elapsed() > LONGEST_PAUSE {
                    pause = FIRST_PAUSE;
                }
            }
            // The hub, or a proxy while it starts again, may have room for this in a moment.
            Ok(Listened::Refused(answer)) if connected && passes(answer.status) => {}
            Ok(Listened::Refused(answer)) => {
                let message = match session.answered(answer.status, answer.answer) {
                    Step::Refused { message, .. } => message,
                    _ => "The hub gave no stream of events.".to_owned(),
                };
                return Err(Problem::answered(answer.status, answer.refusal, message));
            }
            Err(problem)
                if connected
                    && matches!(
                        problem.refusal.code(),
                        Some(Code::ConnectionLost | Code::HubUnreachable)
                    ) => {}
            Err(problem) => return Err(problem),
        }
        if !std::mem::replace(&mut away, true) {
            eprintln!("tether-fleet: The stream of events ended. Trying again.");
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(LONGEST_PAUSE);
    }
}

/// Whether a refusal with this status says nothing about the request itself.
fn passes(status: u16) -> bool {
    matches!(status, 429 | 502 | 503 | 504)
}

/// Adds what a lost answer to a change means.
fn unanswered(problem: Problem, changes: bool) -> Problem {
    if !changes || problem.refusal.code() != Some(Code::ConnectionLost) {
        return problem;
    }
    let message = format!(
        "{}. The change may have been made; look before you try again",
        problem.message()
    );
    problem.with_message(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Result<Line, String> {
        read(&text.split(' ').map(str::to_owned).collect::<Vec<_>>())
    }

    #[test]
    fn the_common_options_may_stand_anywhere_and_values_stay_values() {
        let read = line("--hub https://hub.example.com admin release --json h1 --yes").unwrap();
        assert_eq!(read.hub.as_deref(), Some("https://hub.example.com"));
        assert!(read.json);
        assert_eq!(read.words, ["release", "h1", "--yes"]);
        let read = line("admin release h1 --reason --json").unwrap();
        assert!(!read.json);
        assert_eq!(read.words, ["release", "h1", "--reason", "--json"]);
        let read = line("admin tokens revoke -- --json").unwrap();
        assert!(!read.json);
        assert_eq!(read.words, ["tokens", "revoke", "--", "--json"]);
        assert!(line("admin status --hub a --hub b").is_err());
        assert!(line("admin status --token-file f").is_err());
    }

    #[test]
    fn every_command_of_the_help_is_one_that_is_read() {
        for text in [
            "status",
            "holds",
            "release h1",
            "hosts",
            "drain m",
            "resume m",
            "pools",
            "baselines",
            "baselines remove shop@1 --host m --apply",
            "device list",
            "device tag d1",
            "tokens",
            "tokens revoke t1",
            "events",
            "events --follow",
            "usage",
            "logs",
            "settings",
        ] {
            let words: Vec<&str> = text.split(' ').collect();
            assert!(Command::parse(&words, Side::Far).is_ok(), "{text}");
            assert!(HELP.contains(&format!("\n  {}", words[0])), "{text}");
        }
        for (name, _) in OPTIONS {
            // Making a token is for the hub's own computer.
            if !matches!(*name, "admin" | "kind" | "name" | "for" | "days" | "pool") {
                assert!(HELP.contains(&format!("--{name}")), "{name}");
            }
        }
    }
}
