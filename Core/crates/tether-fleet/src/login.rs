//! `tether-fleet login --browser`: a member agrees on the hub's page, and the token comes here.
//!
//! The token is written to the file the person named, or printed once when they asked for that.
//! Where it goes is checked before the hub is asked, because the hub gives it once.

use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::NamedTempFile;
use tether_fleet_client::http_client::{HttpClient, HubAnswer};
use tether_fleet_client::library::{moment, plain};
use tether_fleet_client::problem::Problem;
use tether_fleet_client::remote_connect::authorization;
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_fleet_client::spec::{Opt, Parsed};
use tether_hub_link::administration::Verb;
use tether_hub_link::cli_login::{INTERVAL, LIFETIME, LONGEST_INTERVAL, START, TOKEN};
use tether_hub_link::cli_login::{normal, shown};
use tether_hub_link::operator_file;
use tether_hub_link::refusal::Code;

use crate::profile;

pub const OPTIONS: &[Opt] = &[
    Opt::flag(
        "browser",
        "Get a token by agreeing on the hub's page: it shows a code to type there.",
    ),
    Opt::flag(
        "print",
        "With --browser: print the token once instead of writing it to --token-file.",
    ),
    Opt::value(
        "name",
        "text",
        "With --browser: what the page and the token call this command line.",
    ),
];

const DEFAULT_NAME: &str = if cfg!(target_os = "macos") {
    "tether-fleet on macOS"
} else {
    "tether-fleet on Linux"
};
const NO_PLACE: &str =
    "say where the token goes: --token-file <path> for a private file, or --print to print it once";
const TOO_OLD: &str = "this hub cannot sign in a command line through the browser; update it, or make a token in Settings on the fleet page";
const NOT_VALID: &str = "the hub's answer was not valid";
/// The longest token file, as `--token-file` reads it.
const MAX_FILE: u64 = 4098;

/// Where the token goes.
enum Place {
    File(PathBuf),
    Print,
}

pub fn run(parsed: &Parsed, origin: &str, json: bool) -> Result<i32, Problem> {
    let place = match (parsed.value("token-file"), parsed.has("print")) {
        (Some(path), false) => Place::File(file(path)?),
        (None, true) => Place::Print,
        _ => return Err(NO_PLACE.into()),
    };
    let client = HttpClient::hub_without_token(origin, "--hub")?;
    let origin = client.hub_origin();
    let name = parsed.value("name").unwrap_or(DEFAULT_NAME);
    let pairing = Pairing::start(&client, name)?;
    if json {
        let page = format!("{origin}{}", pairing.page);
        let expires = pairing.lifetime.as_secs();
        eprintln!(
            "{}",
            json!({"page": page, "userCode": pairing.code, "expiresInSeconds": expires})
        );
    } else {
        pairing.show(&origin);
    }
    let mut answer = pairing.wait(&client)?;
    let token = answer["token"]
        .as_str()
        .filter(|token| token.len() <= 4096 && authorization(token).is_ok())
        .map(str::to_owned)
        .ok_or_else(|| Problem::new(Code::ConnectionLost, NOT_VALID))?;
    let id = plain(&answer["id"]);
    if let Place::File(path) = &place {
        write(path, &token).map_err(|()| {
            format!(
                "the token was made but could not be written; revoke the token {id} in Settings on the fleet page and try again"
            )
        })?;
    }
    // The token works whether or not the origin could be saved, so it is told first.
    let saved = profile::save(&origin);
    if json {
        if let Some(answer) = answer.as_object_mut() {
            if matches!(place, Place::File(_)) {
                answer.remove("token");
            }
            answer.insert("origin".into(), json!(origin));
        }
        print_json(&answer);
    } else {
        eprint!("{}", described(&answer));
        match &place {
            Place::Print => println!("{token}"),
            Place::File(path) => println!(
                "Wrote the token to {}. Use it with --token-file or TETHER_HUB_API_TOKEN_FILE.",
                path.display()
            ),
        }
    }
    saved?;
    Ok(exit::OK)
}

/// What the hub gave, for a person. Whose account it is comes first: a token of somebody else's
/// account means that another person typed the code.
fn described(answer: &Value) -> String {
    let mut text = format!(
        "Signed in as {}: a {} token called {}, until {}.\n",
        plain(&answer["person"]),
        plain(&answer["kind"]),
        plain(&answer["name"]),
        moment(&answer["expires"]).unwrap_or_else(|| "an unknown day".into()),
    );
    if answer["ungranted"] == true {
        let id = plain(&answer["id"]);
        text += &match answer["pool"]["name"].as_str() {
            Some(_) => format!(
                "It gets no device yet: the hub's operator has to add the token {id} to the pool {}.\n",
                plain(&answer["pool"]["name"])
            ),
            None => format!(
                "It gets no device yet: the hub's operator has to add the token {id} to a device pool.\n"
            ),
        };
    }
    text
}

/// A login this command line waits for.
struct Pairing {
    device: String,
    code: String,
    page: String,
    lifetime: Duration,
    interval: Duration,
}

impl Pairing {
    fn start(client: &HttpClient, name: &str) -> Result<Self, Problem> {
        let body = json!({"client": name}).to_string();
        let reply = client.administer(Verb::Post, START, Some(body))?;
        let refused = |reply: HubAnswer, sentence: &str| {
            Err(Problem::answered(reply.status, reply.refusal, sentence))
        };
        match reply.status {
            200 => (),
            400 => {
                return refused(
                    reply,
                    "the hub did not take this --name; use 1 to 60 characters",
                );
            }
            409 => {
                return refused(
                    reply,
                    "this hub does not sign in command lines through the browser; make a token in Settings on the fleet page",
                );
            }
            429 => {
                return refused(
                    reply,
                    "too many command lines wait to be signed in to this hub; try again in a few minutes",
                );
            }
            // An older hub knows no such address, or wants a page's origin for it.
            401 | 403 | 404 | 405 => return Err(Problem::new(Code::HubTooOld, TOO_OLD)),
            _ => return refused(reply, "the hub could not start a sign-in"),
        }
        let answer = reply.answer;
        let read = || {
            let device = answer["device_code"].as_str()?;
            let page = answer["page"].as_str()?;
            // Both are shown to a person, so they are what they should be and nothing else.
            let plain_path = page.len() <= 64
                && page.starts_with('/')
                && (page.bytes()).all(|b| b.is_ascii_alphanumeric() || b"/-_".contains(&b));
            (plain_path && !page.starts_with("//") && !device.is_empty() && device.len() <= 128)
                .then_some(())?;
            Some(Self {
                device: device.to_owned(),
                code: shown(&normal(answer["user_code"].as_str()?)?),
                page: page.to_owned(),
                lifetime: Duration::from_secs(
                    (answer["expires_in"].as_u64()?).clamp(1, u64::from(LIFETIME)),
                ),
                interval: pause(&answer),
            })
        };
        read().ok_or_else(|| Problem::new(Code::ConnectionLost, NOT_VALID))
    }

    /// What to do now, for the person at this command line.
    fn show(&self, origin: &str) {
        eprintln!(
            "Open this page and sign in:\n\n  {origin}{}\n\nand type this code there:\n\n  {}\n\nType it only if you started this yourself. It works for {} minutes.\nWaiting…",
            self.page,
            self.code,
            self.lifetime.as_secs().div_ceil(60),
        );
    }

    /// Asks until somebody decided or the time is over. A question that got no answer is asked
    /// again: the hub makes one token however often it is asked.
    fn wait(&self, client: &HttpClient) -> Result<Value, Problem> {
        let body = json!({"device_code": self.device}).to_string();
        let end = Instant::now() + self.lifetime;
        let mut interval = self.interval;
        let ended = || {
            Problem::new(
                Code::Gone,
                "the sign-in ended before a token came; if the fleet page lists one for it, revoke it there, then start again",
            )
        };
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ended());
            }
            std::thread::sleep(interval.min(left));
            let reply = match client.administer(Verb::Post, TOKEN, Some(body.clone())) {
                Ok(reply) => reply,
                Err(problem)
                    if matches!(
                        problem.refusal.code(),
                        Some(Code::ConnectionLost | Code::HubUnreachable)
                    ) =>
                {
                    continue;
                }
                Err(problem) => return Err(problem),
            };
            match reply.status {
                200 => return Ok(reply.answer),
                202 => interval = pause(&reply.answer),
                403 => {
                    return Err(Problem::answered(
                        reply.status,
                        reply.refusal,
                        "the sign-in was refused on the fleet page, or the account that agreed changed since",
                    ));
                }
                410 => return Err(ended()),
                429 | 500.. => (),
                _ => {
                    return Err(Problem::answered(
                        reply.status,
                        reply.refusal,
                        "the hub ended the sign-in",
                    ));
                }
            }
        }
    }
}

/// How long the hub wants to be left alone, within what makes sense.
fn pause(answer: &Value) -> Duration {
    let seconds = answer["interval"].as_u64().unwrap_or(u64::from(INTERVAL));
    Duration::from_secs(seconds.clamp(1, u64::from(LONGEST_INTERVAL)))
}

/// The file `path` names, if the token may be written there: a new one in a folder this account
/// can write to, or one that is private already and holds a token or nothing.
fn file(path: &str) -> Result<PathBuf, String> {
    let path = std::path::absolute(path).map_err(|_| "--token-file needs the path of a file")?;
    let folder = path
        .parent()
        .filter(|_| path.file_name().is_some())
        .ok_or("--token-file needs the path of a file")?;
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(_) => return Err("the place named by --token-file cannot be looked at".into()),
        Ok(found) => {
            let own = found.uid() == rustix::process::geteuid().as_raw();
            let held = own.then(|| operator_file::read(&path, true, MAX_FILE).ok());
            let token = |bytes: Vec<u8>| {
                String::from_utf8(bytes).is_ok_and(|text| {
                    let text = text.trim_end_matches(['\r', '\n']);
                    text.is_empty() || authorization(text).is_ok()
                })
            };
            if !held.flatten().is_some_and(token) {
                return Err("the file named by --token-file is not a private file of yours that holds a token or nothing; name another one".into());
            }
        }
    }
    NamedTempFile::new_in(folder)
        .map(drop)
        .map_err(|_| "the folder of --token-file does not exist or cannot be written to")?;
    Ok(path)
}

/// Puts the token in place of what was there. The new file is private from the start, and a
/// link put there meanwhile is replaced, not followed.
fn write(path: &Path, token: &str) -> Result<(), ()> {
    let folder = path.parent().ok_or(())?;
    let mut file = NamedTempFile::new_in(folder).map_err(|_| ())?;
    writeln!(file, "{token}").map_err(|_| ())?;
    file.as_file().sync_all().map_err(|_| ())?;
    file.persist(path).map(drop).map_err(|_| ())
}
