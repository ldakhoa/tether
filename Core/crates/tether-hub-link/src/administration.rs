//! Running a fleet hub from a terminal: the words, the requests and the waiting that `tether hub`
//! on the hub's own computer and `tether-fleet admin` on another share.
//!
//! Both sides send the same requests, over the hub's local socket or over HTTPS, and the hub
//! writes the text both print, so that the two commands show the same thing. Nothing here opens a
//! connection: [`Session`] says what to send next and reads what came back.

use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

/// The variable `tether-fleet admin` reads its token from; with `_FILE`, a file that holds it.
pub const TOKEN_VARIABLE: &str = "TETHER_HUB_ADMIN_TOKEN";
pub const TOKEN_FILE_VARIABLE: &str = "TETHER_HUB_ADMIN_TOKEN_FILE";

/// The longest reason an administrator may give, in characters.
pub const MAX_REASON: usize = 200;
/// The most days an administrator token lasts.
pub const MAX_TOKEN_DAYS: u32 = 90;
/// How long a command waits for the devices it released.
pub const RELEASE_WAIT: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(500);

/// A released device: the Mac let it go and cleaned up, or never held it.
pub const RELEASED: &str = "released";
/// The hold is over at the hub, and the Mac has not said yet that it cleaned up.
pub const CLEANING: &str = "cleaning";
/// The Mac is away. It keeps its hold closed by its own rules, and nobody can say more now.
pub const UNREACHABLE: &str = "unreachable";
/// The Mac refused to end the hold, which goes on.
pub const REFUSED: &str = "refused";

/// What the holder of a device is told when an administrator ended the hold.
pub fn ended_message(reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("An administrator ended this hold: {reason}"),
        None => "An administrator ended this hold.".to_owned(),
    }
}

/// A reason as it is kept and shown: one line of at most [`MAX_REASON`] characters. None for one
/// that says nothing.
pub fn reason(text: &str) -> Result<Option<String>, String> {
    let line: String = (text.chars())
        .map(|c| if hidden(c) { ' ' } else { c })
        .collect();
    let line = line.trim();
    if line.chars().count() > MAX_REASON {
        return Err(format!("A reason has at most {MAX_REASON} characters."));
    }
    Ok((!line.is_empty()).then(|| line.to_owned()))
}

/// Characters that move the cursor, or turn the direction of the text around them.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The kinds of token `token create --kind` makes on the hub's own computer.
const TOKEN_KINDS: [&str; 3] = ["view", "build", "device"];

/// The options of these commands: their names, and whether each takes a value.
pub const OPTIONS: &[(&str, bool)] = &[
    ("token", true),
    ("run", true),
    ("host", true),
    ("all", false),
    ("yes", false),
    ("reason", true),
    ("unused-for", true),
    ("person", true),
    ("admin", false),
    ("name", true),
    ("days", true),
    ("kind", true),
    ("for", true),
    ("pool", true),
    ("lines", true),
    ("since", true),
    ("after", true),
    ("event", true),
    ("by", true),
    ("set", true),
    ("clear", false),
    ("level", true),
    ("follow", false),
    ("apply", false),
];

/// Where a command runs. Some exist on one side only, because the other has them already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// `tether hub`, on the hub's computer.
    Near,
    /// `tether-fleet admin`, on another one.
    Far,
}

/// What [`Call::path`]'s `baselines/remove` answers without `apply`: the Mac would be asked.
pub const REMOVABLE: &str = "removable";

/// How a request is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    /// Reads, and changes nothing.
    Get,
    Post,
    /// Sets one thing to what the body says. Sent twice it does the same as once.
    Put,
}

/// A request to the hub. `path` has no prefix: the socket and the HTTPS address have their own.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub verb: Verb,
    pub path: String,
    /// What is sent with it; None reads.
    pub body: Option<Value>,
}

impl Call {
    fn read(path: impl Into<String>) -> Self {
        Self {
            verb: Verb::Get,
            path: path.into(),
            body: None,
        }
    }

    fn post(path: impl Into<String>, body: Value) -> Self {
        Self {
            verb: Verb::Post,
            path: path.into(),
            body: Some(body),
        }
    }

    fn put(path: impl Into<String>, body: Value) -> Self {
        Self {
            verb: Verb::Put,
            path: path.into(),
            body: Some(body),
        }
    }

    /// The path on the hub's local socket.
    pub fn near(&self) -> String {
        format!("/v1/{}", self.path)
    }

    /// The path at the hub's address.
    pub fn far(&self) -> String {
        if self.path.starts_with("operations/") {
            format!("/api/{}", self.path)
        } else {
            format!("/api/v1/{}", self.path)
        }
    }
}

/// One command, read from its words.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    call: Call,
    /// Whether the answer names a job to wait for.
    waits: bool,
    /// Whether the answer is a stream that goes on.
    follows: bool,
}

impl Eq for Command {}

/// Whether `word` begins a command of `side`, so that another parser leaves it to this one.
pub fn begins(word: &str, side: Side) -> bool {
    matches!(
        word,
        "holds" | "release" | "settings" | "token" | "tokens" | "device" | "devices"
    ) || (side == Side::Near && word == "account")
        || (side == Side::Far
            && matches!(
                word,
                "status"
                    | "hosts"
                    | "drain"
                    | "resume"
                    | "pools"
                    | "events"
                    | "usage"
                    | "logs"
                    | "baselines"
            ))
}

/// One part of a path or query, with everything but plain characters escaped.
fn escaped(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

impl Command {
    /// Reads the words after `tether hub` or `tether-fleet admin`, options included.
    pub fn parse(words: &[impl AsRef<str>], side: Side) -> Result<Self, String> {
        let mut plain = Vec::new();
        let mut given: Vec<(&str, &str)> = Vec::new();
        let mut words = words.iter().map(AsRef::as_ref);
        while let Some(word) = words.next() {
            // What follows a lone `--` is no option: an id may begin with a dash.
            if word == "--" {
                plain.extend(words);
                break;
            }
            let Some(name) = word.strip_prefix("--") else {
                plain.push(word);
                continue;
            };
            let (name, inline) = match name.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (name, None),
            };
            let (name, takes) = OPTIONS
                .iter()
                .find(|(option, takes)| *option == name && (*takes || inline.is_none()))
                .ok_or_else(|| format!("Unknown option --{name}."))?;
            let value = match (takes, inline) {
                (false, _) => "",
                (true, Some(value)) => value,
                (true, None) => words
                    .next()
                    .ok_or_else(|| format!("--{name} needs a value."))?,
            };
            if given.iter().any(|(option, _)| option == name) {
                return Err(format!("Give --{name} once."));
            }
            given.push((name, value));
        }
        let value = |name: &str| given.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
        let allowed = |command: &str, names: &[&str]| match given
            .iter()
            .find(|(name, _)| !names.contains(name))
        {
            Some((name, _)) => Err(format!("--{name} does not go with {command}.")),
            None => Ok(()),
        };
        let read = |path: &str| Self {
            call: Call::read(path),
            waits: false,
            follows: false,
        };
        let far = side == Side::Far;
        Ok(match plain.as_slice() {
            ["holds"] => {
                allowed("holds", &[])?;
                read("admin/holds")
            }
            ["settings"] => {
                allowed("settings", &[])?;
                read("admin/settings")
            }
            ["release", ids @ ..] => {
                allowed("release", &["token", "run", "host", "all", "yes", "reason"])?;
                let filters = ["token", "run", "host", "all"];
                let chosen = filters.iter().filter(|name| value(name).is_some()).count();
                if chosen + usize::from(!ids.is_empty()) != 1 {
                    return Err(
                        "Say what to release: a hold from holds, --token <id>, --run <run>, \
                         --host <mac> or --all."
                            .into(),
                    );
                }
                let mut body = Map::new();
                if !ids.is_empty() {
                    body.insert("holds".into(), json!(ids));
                }
                for name in ["token", "run", "host"] {
                    if let Some(text) = value(name) {
                        body.insert(name.into(), json!(text));
                    }
                }
                if value("all").is_some() {
                    body.insert("all".into(), json!(true));
                }
                if let Some(text) = value("reason")
                    && let Some(text) = reason(text)?
                {
                    body.insert("reason".into(), json!(text));
                }
                body.insert("yes".into(), json!(value("yes").is_some()));
                Self {
                    call: Call::post("admin/holds/release", body.into()),
                    waits: true,
                    follows: false,
                }
            }
            ["token", "list"] | ["tokens"] | ["tokens", "list"] => {
                allowed("token list", &[])?;
                read("admin/tokens")
            }
            ["token" | "tokens", "revoke", ids @ ..] => {
                allowed("token revoke", &["unused-for", "person", "yes"])?;
                let chosen = ["unused-for", "person"]
                    .iter()
                    .filter(|name| value(name).is_some())
                    .count();
                if chosen + usize::from(!ids.is_empty()) != 1 {
                    return Err(
                        "Say which tokens: their ids from token list, --unused-for 90d or \
                         --person <id>."
                            .into(),
                    );
                }
                let mut body = Map::new();
                if !ids.is_empty() {
                    body.insert("tokens".into(), json!(ids));
                }
                if let Some(text) = value("unused-for") {
                    body.insert("unused_for".into(), json!(text));
                }
                if let Some(text) = value("person") {
                    body.insert("person".into(), json!(text));
                }
                body.insert("yes".into(), json!(value("yes").is_some()));
                Self {
                    call: Call::post("admin/tokens/revoke", body.into()),
                    waits: false,
                    follows: false,
                }
            }
            ["token", "create"] if !far && value("admin").is_none() => {
                allowed("token create", &["kind", "name", "for", "days", "pool"])?;
                let kind = value("kind").filter(|kind| TOKEN_KINDS.contains(kind));
                let (Some(kind), Some(name), Some(person)) = (kind, value("name"), value("for"))
                else {
                    return Err(format!(
                        "Give --kind {}, --name <name> and --for <id or address>, or --admin, \
                         --name <name> and --days <1 to {MAX_TOKEN_DAYS}>. A Mac's token comes \
                         from host add.",
                        TOKEN_KINDS.join("|")
                    ));
                };
                let mut body = json!({"kind": kind, "name": name, "person": person});
                if let Some(text) = value("days") {
                    let days = text.parse::<u32>().ok();
                    let days = days.filter(|days| (1..=365).contains(days));
                    body["days"] = json!(days.ok_or("--days is a number from 1 to 365.")?);
                }
                if let Some(pool) = value("pool") {
                    body["pool"] = json!(pool);
                }
                Self {
                    call: Call::post("admin/tokens", body),
                    waits: false,
                    follows: false,
                }
            }
            ["token", "create"] if !far => {
                allowed("token create", &["admin", "name", "days", "person"])?;
                let days = value("days")
                    .and_then(|text| text.parse::<u32>().ok())
                    .filter(|days| (1..=MAX_TOKEN_DAYS).contains(days));
                let (Some(_), Some(name), Some(days)) = (value("admin"), value("name"), days)
                else {
                    return Err(format!(
                        "Give --admin, --name <name> and --days <1 to {MAX_TOKEN_DAYS}>. Other \
                         tokens are made in Settings on the fleet page."
                    ));
                };
                let mut body = json!({"name": name, "days": days});
                if let Some(person) = value("person") {
                    body["person"] = json!(person);
                }
                Self {
                    call: Call::post("admin/tokens", body),
                    waits: false,
                    follows: false,
                }
            }
            ["devices"] | ["device", "list"] => {
                allowed("device list", &[])?;
                read("admin/devices")
            }
            ["device", "tag", device @ ..] if !device.is_empty() => {
                allowed("device tag", &["set", "clear"])?;
                let path = format!("admin/devices/{}/tags", escaped(&device.join(" ")));
                let tags = match (value("set"), value("clear")) {
                    (None, None) => return Ok(read(&path)),
                    (Some(text), None) => crate::mac::parse_tags(text, "--set")?,
                    (None, Some(_)) => Vec::new(),
                    (Some(_), Some(_)) => {
                        return Err("Give --set or --clear, not both.".into());
                    }
                };
                Self {
                    call: Call::put(path, json!({"tags": tags})),
                    waits: false,
                    follows: false,
                }
            }
            ["device", ..] => {
                return Err(
                    "device takes list, or tag <device> with --set <tag,tag>, with --clear, or \
                     with neither to read the tags."
                        .into(),
                );
            }
            ["account", "email", old, new] if !far => {
                allowed("account email", &[])?;
                Self {
                    call: Call::post("admin/accounts/email", json!({"old": old, "new": new})),
                    waits: false,
                    follows: false,
                }
            }
            ["account", ..] if !far => {
                return Err("account takes email <address now> <new address>.".into());
            }
            ["status"] if far => {
                allowed("status", &[])?;
                read("admin/status")
            }
            ["hosts"] if far => {
                allowed("hosts", &[])?;
                read("admin/hosts")
            }
            ["pools"] if far => {
                allowed("pools", &[])?;
                read("admin/pools")
            }
            ["baselines"] | ["baselines", "list"] if far => {
                allowed("baselines", &[])?;
                read("admin/baselines")
            }
            ["baselines", "remove", id] if far => {
                allowed("baselines remove", &["host", "apply"])?;
                let host = value("host").ok_or("Say which pool: --host <mac>, from baselines.")?;
                crate::baseline::version(id)?;
                let body = json!({"baseline": id, "apply": value("apply").is_some()});
                Self {
                    call: Call::post(
                        format!("admin/hosts/{}/baselines/remove", escaped(host)),
                        body,
                    ),
                    waits: false,
                    follows: false,
                }
            }
            ["baselines", ..] if far => {
                return Err(
                    "baselines takes nothing, or remove <name@version> with --host <mac>.".into(),
                );
            }
            [action @ ("drain" | "resume"), host] if far => {
                allowed(action, &[])?;
                Self {
                    call: Call::post(format!("admin/hosts/{}/{action}", escaped(host)), json!({})),
                    waits: false,
                    follows: false,
                }
            }
            [kind @ ("events" | "usage" | "logs")] if far => {
                // Each option, and what the hub calls it.
                let (path, names): (&str, &[(&str, &str)]) = match *kind {
                    "events" => (
                        "operations/events",
                        &[
                            ("lines", "lines"),
                            ("since", "since"),
                            ("after", "after"),
                            ("event", "event"),
                            ("host", "host"),
                        ],
                    ),
                    "usage" => ("operations/usage", &[("since", "since"), ("by", "by")]),
                    _ => (
                        "admin/logs",
                        &[("since", "since"), ("level", "level"), ("lines", "limit")],
                    ),
                };
                let follows = *kind == "events" && value("follow").is_some();
                let mut options: Vec<&str> = names.iter().map(|(option, _)| *option).collect();
                if *kind == "events" {
                    options.push("follow");
                }
                allowed(kind, &options)?;
                let query: Vec<String> = (names.iter())
                    .filter_map(|(option, name)| {
                        Some(format!("{name}={}", escaped(value(option)?)))
                    })
                    .collect();
                let path = if follows { "admin/events/stream" } else { path };
                let mark = if query.is_empty() { "" } else { "?" };
                Self {
                    call: Call::read(format!("{path}{mark}{}", query.join("&"))),
                    waits: false,
                    follows,
                }
            }
            _ if far => {
                return Err(
                    "admin takes status, holds, release, hosts, drain <mac>, resume <mac>, pools, \
                     baselines, baselines remove <name@version>, device list, device tag <device>, \
                     tokens, tokens revoke, events, usage, logs or settings."
                        .into(),
                );
            }
            ["token", ..] => {
                return Err("token takes list, revoke or create.".into());
            }
            _ => return Err("Say holds, release, settings, token, device or account.".into()),
        })
    }

    /// Begins the exchange. With `json` the hub's data is printed, else the text it writes.
    pub fn session(&self, json: bool) -> Session {
        let mut call = self.call.clone();
        if !json {
            in_words(&mut call);
        }
        Session {
            json,
            waits: self.waits,
            job: false,
            until: Instant::now() + RELEASE_WAIT,
            next: call,
        }
    }

    /// Whether the answer to [`Session::call`] is a stream of events that goes on, each to be
    /// printed with [`Self::told`].
    pub fn follows(&self) -> bool {
        self.follows
    }

    /// One event of the stream as it is printed: a line of JSON, or the line the hub wrote for
    /// it. None for what is no event.
    pub fn told(&self, data: &str, json: bool) -> Option<String> {
        let mut event: Value = serde_json::from_str(data).ok()?;
        let text = event.as_object_mut()?.remove("text");
        Some(if json {
            format!("{event}\n")
        } else {
            printable(text?.as_str()?).replace('\n', " ") + "\n"
        })
    }

    /// Whether the command waits for devices to become free.
    pub fn waits(&self) -> bool {
        self.waits
    }

    /// Whether the command changes something: when no answer comes, it may have been done.
    pub fn changes(&self) -> bool {
        self.call.body.is_some()
    }
}

fn in_words(call: &mut Call) {
    let mark = if call.path.contains('?') { '&' } else { '?' };
    call.path.push(mark);
    call.path.push_str("format=text");
}

/// How a command ended, or what it does next.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Send [`Session::call`] again after this long.
    Wait(Duration),
    /// Print this. `complete` is false when a device is not known to be free, or what a Mac was
    /// asked for is not done.
    Done { output: String, complete: bool },
    /// The hub refused. `usage` says that the command has to be written differently.
    Refused { message: String, usage: bool },
}

/// The exchange with the hub for one command.
#[derive(Debug)]
pub struct Session {
    json: bool,
    waits: bool,
    /// Whether the job has been accepted: from here on only reads are sent.
    job: bool,
    until: Instant,
    next: Call,
}

impl Session {
    pub fn call(&self) -> &Call {
        &self.next
    }

    /// Takes the hub's answer to [`Self::call`].
    pub fn answered(&mut self, status: u16, mut answer: Value) -> Step {
        if !(200..300).contains(&status) {
            return refused(status, &answer);
        }
        let settled = answer["settled"] != false;
        if self.waits
            && !settled
            && Instant::now() < self.until
            && let Some(id) = answer["id"].as_str()
        {
            self.job = true;
            self.next = Call::read(format!("admin/releases/{}", escaped(id)));
            if !self.json {
                in_words(&mut self.next);
            }
            return Step::Wait(POLL);
        }
        // One thing a Mac was asked for says itself what became of it.
        let one = answer["result"].as_str();
        let complete = match one {
            Some(result) => {
                result == REMOVABLE || result == crate::baseline::removal::Answer::Removed.word()
            }
            None => {
                !self.waits
                    || (settled
                        && (answer["items"].as_array().into_iter().flatten())
                            .all(|item| item["result"] == RELEASED))
            }
        };
        let output = if self.json {
            if let Some(fields) = answer.as_object_mut() {
                fields.remove("text");
            }
            serde_json::to_string_pretty(&answer).unwrap_or_default() + "\n"
        } else {
            printable(answer["text"].as_str().unwrap_or_default())
        };
        Step::Done { output, complete }
    }

    /// Whether a lost answer may be asked for again: the job runs at the hub without this command.
    pub fn may_ask_again(&self) -> bool {
        self.job && Instant::now() < self.until
    }
}

/// The hub's text as it is safe to print. The hub does the same to every name; an address that is
/// no hub might not.
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if c != '\n' && hidden(c) { '?' } else { c })
        .collect()
}

fn refused(status: u16, answer: &Value) -> Step {
    let mut message = match answer["error"].as_str() {
        // What a hub from before these commands says to every address it does not know.
        Some("Nothing here.") | None if status == 404 => {
            "This hub is older than this command. Update it first.".to_owned()
        }
        // A hub from before a method was used at all.
        _ if status == 405 => "This hub is older than this command. Update it first.".to_owned(),
        Some(sentence) => printable(sentence).replace('\n', " "),
        None => format!("The hub answered {status}."),
    };
    let matches = answer["matches"].as_array();
    for item in matches.into_iter().flatten().filter_map(Value::as_str) {
        message.push_str("\n  ");
        message.push_str(&printable(item).replace('\n', " "));
    }
    if let Some(more) = answer["more"].as_u64().filter(|more| *more > 0) {
        message.push_str(&format!("\n  and {more} more"));
    }
    Step::Refused {
        message,
        usage: answer["code"] == crate::refusal::Code::ConfirmationNeeded.word(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(words: &[&str], side: Side) -> Result<Call, String> {
        Command::parse(words, side).map(|command| command.call)
    }

    #[test]
    fn both_sides_send_the_same_requests() {
        for words in [
            &["holds"][..],
            &["settings"],
            &["release", "h1", "--reason", "Needed for a release"],
            &["release", "--all", "--yes"],
            &["token", "list"],
            &["token", "revoke", "--unused-for", "90d", "--yes"],
            &["device", "list"],
            &["device", "tag", "studio-mac/Pixel_9"],
            &["device", "tag", "studio-mac/Pixel_9", "--set", "ci,gpu"],
            &["device", "tag", "studio-mac/Pixel_9", "--clear"],
        ] {
            assert!(parsed(words, Side::Near).is_ok(), "{words:?}");
            assert_eq!(parsed(words, Side::Near), parsed(words, Side::Far));
        }
        let release = parsed(&["release", "--host=studio-mac"], Side::Far).unwrap();
        assert_eq!(release.far(), "/api/v1/admin/holds/release");
        assert_eq!(release.near(), "/v1/admin/holds/release");
        assert_eq!(
            release.body,
            Some(json!({"host": "studio-mac", "yes": false}))
        );
        let events = parsed(&["events", "--host", "Studio Mac"], Side::Far).unwrap();
        assert_eq!(events.far(), "/api/operations/events?host=Studio%20Mac");
        let drain = parsed(&["drain", "a/../b"], Side::Far).unwrap();
        assert_eq!(drain.far(), "/api/v1/admin/hosts/a%2F..%2Fb/drain");
    }

    #[test]
    fn a_version_is_removed_from_one_macs_pool_and_only_with_apply() {
        assert_eq!(
            parsed(&["baselines"], Side::Far).unwrap().far(),
            "/api/v1/admin/baselines"
        );
        let words = ["baselines", "remove", "shop@1", "--host", "Studio Mac"];
        let look = parsed(&words, Side::Far).unwrap();
        assert_eq!(
            look.far(),
            "/api/v1/admin/hosts/Studio%20Mac/baselines/remove"
        );
        assert_eq!(
            look.body,
            Some(json!({"baseline": "shop@1", "apply": false}))
        );
        let apply = parsed(&[&words[..], &["--apply"]].concat(), Side::Far).unwrap();
        assert_eq!(
            apply.body,
            Some(json!({"baseline": "shop@1", "apply": true}))
        );
        for wrong in [
            &["baselines", "remove", "shop@1", "--apply"][..],
            &["baselines", "remove", "shop", "--host", "m"],
            &["baselines", "remove", "--host", "m"],
            &["baselines", "remove", "shop@1", "shop@2", "--host", "m"],
            &["baselines", "remove", "shop@1", "--host", "m", "--yes"],
            &["baselines", "--apply"],
        ] {
            assert!(parsed(wrong, Side::Far).is_err(), "{wrong:?}");
        }
        // At the Mac itself this is `tether-fleet baseline remove`.
        assert!(parsed(&["baselines"], Side::Near).is_err());
        assert!(begins("baselines", Side::Far) && !begins("baselines", Side::Near));
    }

    #[test]
    fn a_removal_is_done_only_when_the_mac_says_so() {
        let words = ["baselines", "remove", "shop@1", "--host", "m", "--apply"];
        let command = Command::parse(&words, Side::Far).unwrap();
        for (result, done) in [
            ("removed", true),
            (REMOVABLE, true),
            ("pending", false),
            ("in_use", false),
            ("not_allowed", false),
            ("no_such_version", false),
            ("failed", false),
        ] {
            let answer = json!({"result": result, "text": "One line.\n"});
            let step = command.session(false).answered(200, answer);
            let output = "One line.\n".to_owned();
            assert_eq!(
                step,
                Step::Done {
                    output,
                    complete: done
                },
                "{result}"
            );
        }
    }

    #[test]
    fn events_can_be_followed_and_the_log_read_from_another_computer_only() {
        let words = &[
            "events",
            "--follow",
            "--since",
            "2h",
            "--host",
            "Studio Mac",
        ];
        let follow = Command::parse(words, Side::Far).unwrap();
        assert!(follow.follows() && !follow.changes());
        assert_eq!(
            follow.session(false).call().far(),
            "/api/v1/admin/events/stream?since=2h&host=Studio%20Mac&format=text"
        );
        assert!(!Command::parse(&["events"], Side::Far).unwrap().follows());
        let logs = &["logs", "--level", "warn", "--lines", "20", "--since", "1h"];
        assert_eq!(
            parsed(logs, Side::Far).unwrap().far(),
            "/api/v1/admin/logs?since=1h&level=warn&limit=20"
        );
        assert!(begins("logs", Side::Far) && !begins("logs", Side::Near));
        for wrong in [
            &["logs", "--follow"][..],
            &["logs", "--event", "worker.connected"],
            &["usage", "--follow"],
            &["events", "--level", "warn"],
            &["events", "--follow=yes"],
        ] {
            assert!(parsed(wrong, Side::Far).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn an_event_that_is_followed_is_one_line() {
        let command = Command::parse(&["events", "--follow"], Side::Far).unwrap();
        let data = r#"{"event":"hub.reloaded","text":"10:15 hub\u001b[2J\nreloaded"}"#;
        assert_eq!(
            command.told(data, false).as_deref(),
            Some("10:15 hub?[2J reloaded\n")
        );
        assert_eq!(
            command.told(data, true).as_deref(),
            Some("{\"event\":\"hub.reloaded\"}\n")
        );
        assert_eq!(command.told("[1]", true), None);
        assert_eq!(command.told("{}", false), None);
    }

    #[test]
    fn tags_are_read_set_or_cleared_and_checked_before_they_are_sent() {
        let tag = |more: &[&str]| parsed(&[&["device", "tag"][..], more].concat(), Side::Near);
        let read = tag(&["studio-mac/Test", "iPhone"]).unwrap();
        assert_eq!(read.verb, Verb::Get);
        assert_eq!(
            read.far(),
            "/api/v1/admin/devices/studio-mac%2FTest%20iPhone/tags"
        );
        let set = tag(&["d1", "--set", "ci, gpu"]).unwrap();
        assert_eq!(set.verb, Verb::Put);
        assert_eq!(set.body, Some(json!({"tags": ["ci", "gpu"]})));
        for clear in [&["d1", "--clear"][..], &["d1", "--set", "none"]] {
            assert_eq!(tag(clear).unwrap().body, Some(json!({"tags": []})));
        }
        let many = |count: usize| {
            let tags: Vec<String> = (0..count).map(|n| format!("t{n}")).collect();
            tags.join(",")
        };
        assert!(tag(&["d1", "--set", &many(crate::mac::MAX_TAGS)]).is_ok());
        assert!(tag(&[]).is_err());
        for wrong in [
            &["d1", "--set", "Not a tag"][..],
            &["d1", "--set", &many(crate::mac::MAX_TAGS + 1)],
            &["d1", "--set", ""],
            &["d1", "--set", "ci,ci"],
            &["d1", "--set", "ci", "--clear"],
            &["d1", "--clear", "--yes"],
        ] {
            assert!(tag(wrong).is_err(), "{wrong:?}");
        }
        assert!(parsed(&["holds", "--clear"], Side::Near).is_err());
        assert!(parsed(&["device"], Side::Far).is_err());
    }

    #[test]
    fn a_release_names_one_kind_of_choice() {
        for words in [
            &["release"][..],
            &["release", "h1", "--all"],
            &["release", "--run", "r", "--host", "m"],
            &["release", "--all", "--admin"],
            &["release", "--all", "--all"],
            &["release", "--run"],
            &["token", "revoke"],
            &["token", "revoke", "t1", "--person", "p1"],
            &["token", "create", "--name", "Night shift", "--days", "30"],
            &["token", "create", "--admin", "--name", "x", "--days", "91"],
            &["token", "create", "--admin", "--name", "x"],
        ] {
            assert!(parsed(words, Side::Near).is_err(), "{words:?}");
        }
        // Another computer never makes a token.
        let create = &["token", "create", "--admin", "--name", "x", "--days", "9"];
        assert!(parsed(create, Side::Near).is_ok());
        assert!(parsed(create, Side::Far).is_err());
    }

    #[test]
    fn an_address_is_changed_on_the_hubs_computer_only() {
        let words = &["account", "email", "dev@example.com", "new@example.com"];
        assert!(begins("account", Side::Near) && !begins("account", Side::Far));
        let call = parsed(words, Side::Near).unwrap();
        assert_eq!(call.near(), "/v1/admin/accounts/email");
        let body = json!({"old": "dev@example.com", "new": "new@example.com"});
        assert_eq!(call.body, Some(body));
        assert!(parsed(words, Side::Far).is_err());
        for wrong in [
            &["account"][..],
            &["account", "email", "dev@example.com"],
            &["account", "email", "a@example.com", "b@example.com", "c"],
            &["account", "name", "dev@example.com", "Test"],
            &[
                "account",
                "email",
                "a@example.com",
                "b@example.com",
                "--yes",
            ],
        ] {
            assert!(parsed(wrong, Side::Near).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_view_build_or_device_token_is_asked_for_on_the_hubs_computer_only() {
        let words = &[
            "token",
            "create",
            "--kind",
            "device",
            "--name",
            "Night shift",
            "--for",
            "ci@example.com",
            "--days",
            "30",
            "--pool",
            "ci",
        ];
        let made = parsed(words, Side::Near).unwrap();
        assert_eq!(made.near(), "/v1/admin/tokens");
        let body = json!({"kind": "device", "name": "Night shift", "person": "ci@example.com",
            "days": 30, "pool": "ci"});
        assert_eq!(made.body, Some(body));
        assert!(parsed(words, Side::Far).is_err());
        for wrong in [
            &["token", "create", "--kind", "view", "--name", "x"][..],
            &["token", "create", "--kind", "view", "--for", "a"],
            &["token", "create", "--name", "x", "--for", "a"],
            &[
                "token", "create", "--kind", "admin", "--name", "x", "--for", "a",
            ],
            &[
                "token", "create", "--kind", "host", "--name", "x", "--for", "a",
            ],
            &[
                "token", "create", "--kind", "view", "--admin", "--name", "x", "--for", "a",
            ],
            &[
                "token", "create", "--kind", "view", "--name", "x", "--for", "a", "--days", "0",
            ],
            &[
                "token", "create", "--kind", "view", "--name", "x", "--for", "a", "--days", "366",
            ],
            &[
                "token", "create", "--kind", "view", "--name", "x", "--for", "a", "--person", "p1",
            ],
        ] {
            assert!(parsed(wrong, Side::Near).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn an_id_may_begin_with_a_dash_after_two_of_them() {
        assert!(parsed(&["token", "revoke", "--x_1"], Side::Near).is_err());
        let revoke = parsed(
            &["token", "revoke", "--yes", "--", "--x_1", "-y"],
            Side::Near,
        );
        assert_eq!(
            revoke.unwrap().body,
            Some(json!({"tokens": ["--x_1", "-y"], "yes": true}))
        );
    }

    #[test]
    fn a_reason_is_one_bounded_line() {
        assert_eq!(reason(" a\nb\u{1b} "), Ok(Some("a b".into())));
        assert_eq!(reason(" \n"), Ok(None));
        assert!(reason(&"é".repeat(MAX_REASON)).is_ok());
        assert!(reason(&"é".repeat(MAX_REASON + 1)).is_err());
        assert_eq!(
            ended_message(Some("Needed")),
            "An administrator ended this hold: Needed"
        );
    }

    #[test]
    fn a_release_is_waited_for_and_only_free_devices_complete_it() {
        let command = Command::parse(&["release", "--all", "--yes"], Side::Near).unwrap();
        let mut session = command.session(true);
        assert!(!session.may_ask_again(), "nothing says the hub took it");
        let running = json!({"id": "j1", "settled": false, "items": [{"result": CLEANING}]});
        assert_eq!(session.answered(202, running), Step::Wait(POLL));
        assert_eq!(session.call().near(), "/v1/admin/releases/j1");
        assert_eq!(session.call().body, None, "a release is never sent twice");
        assert!(session.may_ask_again());
        for (result, all) in [
            (RELEASED, true),
            (CLEANING, false),
            (UNREACHABLE, false),
            (REFUSED, false),
        ] {
            let end = json!({"id": "j1", "settled": true, "items": [{"result": result}]});
            let Step::Done { complete, .. } = session.answered(200, end) else {
                panic!("the job is settled");
            };
            assert_eq!(complete, all, "{result}");
        }
    }

    #[test]
    fn a_refusal_says_which_and_asks_for_yes_as_a_usage_error() {
        let command = Command::parse(&["release", "--all"], Side::Far).unwrap();
        let answer = json!({"error": "2 holds match.", "code": "confirmation_needed",
            "matches": ["Test iPhone on Studio Mac", "Bad\u{1b}[2J"], "more": 3});
        let Step::Refused { message, usage } = command.session(false).answered(409, answer) else {
            panic!("refused");
        };
        assert!(usage);
        assert_eq!(
            message,
            "2 holds match.\n  Test iPhone on Studio Mac\n  Bad?[2J\n  and 3 more"
        );
        let old = json!({"error": "Nothing here."});
        let Step::Refused { message, usage } = command.session(false).answered(404, old) else {
            panic!("refused");
        };
        assert!(!usage && message.contains("older"));
        let old = json!({"error": "Use GET or POST."});
        let Step::Refused { message, .. } = command.session(false).answered(405, old) else {
            panic!("refused");
        };
        assert!(message.contains("older"), "{message}");
    }

    #[test]
    fn text_from_the_hub_cannot_drive_the_terminal() {
        let command = Command::parse(&["holds"], Side::Far).unwrap();
        let mut session = command.session(false);
        assert_eq!(session.call().far(), "/api/v1/admin/holds?format=text");
        let step = session.answered(200, json!({"text": "a\u{1b}]0;x\nb\u{202e}\n"}));
        let Step::Done { output, .. } = step else {
            panic!("done");
        };
        assert_eq!(output, "a?]0;x\nb?\n");
    }
}
