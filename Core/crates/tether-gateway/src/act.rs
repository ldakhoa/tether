//! The commands that change a device. Each needs the device the session holds since `open`.

use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tether_hub_link::agent::{INSTALL_NOT_SENT, Reply, exact_app_id};

use crate::answer::Refusal;
use crate::commands::{Call, id};
use crate::hold::{Held, Missed};
use crate::hub::Hub;
use crate::screen;
use crate::sessions::Session;

/// How long an action waits for a quiet screen, unless the caller says otherwise. The Mac waits
/// at most half a minute.
const SETTLE_MS: u64 = 10_000;
const MAX_SETTLE_MS: u64 = 30_000;

/// How long an `open` waits for the device its session has just given back, and how often it looks.
const RETURN_WAIT: Duration = Duration::from_secs(25);
const RETURN_LOOK: Duration = Duration::from_secs(1);

/// Sends one step to the held device. A refusal of the Mac leaves the hold; a lost connection
/// ends it.
async fn ask(session: &mut Session, tool: &str, arguments: Value) -> Result<Reply, Refusal> {
    let held = session.held.as_mut().ok_or_else(not_open)?;
    match held.ask(tool, arguments).await {
        Some(Reply::Failed { message })
            if tool == "install_app" && INSTALL_NOT_SENT.contains(&message.as_str()) =>
        {
            Err(Refusal::new("COMMAND_FAILED", message))
        }
        Some(Reply::Failed { message }) => {
            Err(Refusal::new("COMMAND_FAILED", message).after_sending())
        }
        Some(reply) => Ok(reply),
        None => {
            session.held = None;
            session.ended = true;
            Err(Refusal::new(
                "COMMAND_FAILED",
                "The connection to the device was lost, and the hold is over.",
            )
            .hint("The action may have been done. Run `open` to take a device again.")
            .after_sending())
        }
    }
}

pub fn not_open() -> Refusal {
    Refusal::new("SESSION_NOT_FOUND", "This session holds no device.")
        .hint("Run `open` with the ID of an app first, such as `open com.example.app`.")
}

pub async fn tree(session: &mut Session) -> Result<Value, Refusal> {
    let unreadable = || Refusal::new("COMMAND_FAILED", "The screen could not be read.");
    let Reply::Done { text } = ask(session, "query_ui_tree", json!({})).await? else {
        return Err(unreadable());
    };
    let tree: Value = serde_json::from_str(&text).map_err(|_| unreadable())?;
    session.seen = screen::nodes(&tree, false);
    Ok(tree)
}

pub async fn screenshot(session: &mut Session) -> Result<Vec<u8>, Refusal> {
    let reply = ask(session, "screenshot", json!({"format": "png"})).await?;
    let bytes = match reply {
        Reply::Image { data, .. } => STANDARD.decode(data).ok(),
        _ => None,
    };
    bytes.ok_or_else(|| Refusal::new("COMMAND_FAILED", "The Mac sent no picture."))
}

/// Installs a build from the hub's library on the simulator already held by this session.
/// The gateway never opens a path or downloads an app.
pub async fn install(hub: &Hub, session: &mut Session, call: &Call<'_>) -> Result<Value, Refusal> {
    call.takes(&[])?;
    let invalid = || {
        Refusal::new(
            "INVALID_ARGS",
            "Give `install` one positive build ID from the hub's library.",
        )
    };
    let [build] = call.positionals else {
        return Err(invalid());
    };
    let build = match build {
        Value::String(id) if id.bytes().all(|b| b.is_ascii_digit()) => id.parse().ok(),
        other => other.as_i64(),
    }
    .filter(|id| *id > 0)
    .ok_or_else(invalid)?;
    if session.held.is_none() {
        return Err(not_open().hint("Run `open` with the simulator selected and no app ID first."));
    }
    if call
        .flags
        .get("session")
        .is_some_and(|name| !name.is_null() && name.as_str() != Some(call.session))
    {
        return Err(Refusal::new(
            "INVALID_ARGS",
            "The session option must match the session holding the simulator.",
        ));
    }
    if ["device", "udid", "serial", "platform"].iter().any(|key| {
        call.flags
            .get(*key)
            .is_some_and(|value| !value.is_null() && !value.is_string())
    }) {
        return Err(Refusal::new(
            "INVALID_ARGS",
            "The device selector must be text.",
        ));
    }
    let device = call.current(&hub.devices(call.token).await?, session)?;
    if device["kind"] != "simulator"
        || !matches!(device["appleOs"].as_str(), Some("ios" | "ipados"))
    {
        return Err(Refusal::new(
            "UNSUPPORTED_OPERATION",
            "Only iOS and iPadOS simulators support `install` here.",
        ));
    }
    session.seen.clear();
    let reply = ask(session, "install_app", json!({"buildId": build})).await?;
    if !matches!(reply, Reply::Done { .. }) {
        return Err(
            Refusal::new("COMMAND_FAILED", "The Mac did not confirm the install.").after_sending(),
        );
    }
    Ok(json!({
        "session": call.session, "device": device["name"], "id": device["id"],
        "buildId": build, "message": "Installed",
    }))
}

/// What `open` opens: nothing, which only takes the device, an app or an address.
enum Target<'a> {
    Nothing,
    App(&'a str),
    Address(&'a str),
}

impl<'a> Target<'a> {
    fn read(call: &'a Call<'_>) -> Result<Self, Refusal> {
        let words: Option<Vec<&str>> = call.positionals.iter().map(Value::as_str).collect();
        match words.as_deref() {
            Some([]) => Ok(Self::Nothing),
            Some([app]) if exact_app_id(app) => Ok(Self::App(app)),
            Some([address]) if address.contains(':') => Ok(Self::Address(address)),
            Some([_]) => Err(Refusal::new(
                "INVALID_ARGS",
                "`open` needs the ID of an app or an address, not an app's name.",
            )
            .hint("Use the bundle or package ID, such as `open com.example.app`.")),
            _ => Err(Refusal::new(
                "UNSUPPORTED_OPERATION",
                "Open the app first, and the address with a second `open`.",
            )),
        }
    }
}

/// Takes a device unless the session holds one already, starts it if needed and opens the target.
pub async fn open(hub: &Hub, session: &mut Session, call: &Call<'_>) -> Result<Value, Refusal> {
    call.takes(&["relaunch", "snapshot", "noRecord"])?;
    let target = Target::read(call)?;
    if session.ended {
        session.reset();
    }
    let (device, new) = take(hub, session, call).await?;
    let opened = start(session, call, &device, &target).await;
    if new && opened.is_err() {
        // The tool takes a failed `open` for no session, so nobody would give the device back.
        session.give_back().await;
    }
    opened
}

async fn start(
    session: &mut Session,
    call: &Call<'_>,
    device: &Value,
    target: &Target<'_>,
) -> Result<Value, Refusal> {
    let mut answer = json!({
        "session": call.session,
        "platform": device["platform"],
        "target": device["target"],
        "device": device["name"],
        "id": device["id"],
        "kind": device["kind"],
    });
    if device["booted"] != true
        && matches!(
            ask(session, "boot_device", json!({})).await?,
            Reply::Waiting { .. }
        )
    {
        return Err(Refusal::new(
            "DEVICE_IN_USE",
            "The Mac has no room to start the device now.",
        )
        .hint("Try again shortly, or choose a device that is started."));
    }
    let name = match target {
        Target::Nothing => {
            answer["message"] = json!("Opened");
            return Ok(answer);
        }
        Target::App(app) => {
            let mut arguments = json!({"bundle_id": app});
            if call.flags.get("relaunch") == Some(&json!(true)) {
                arguments["terminate_running"] = json!(true);
            }
            ask(session, "launch_app", arguments).await?;
            answer["appBundleId"] = json!(app);
            app
        }
        Target::Address(url) => {
            ask(session, "open_url", json!({"url": url})).await?;
            url
        }
    };
    answer["message"] = json!(format!("Opened: {name}"));
    if call.flags.get("snapshot") != Some(&json!(false)) {
        settle(session, SETTLE_MS).await?;
        let tree = tree(session).await?;
        answer["snapshot"] = snapshot(&tree, true);
    }
    Ok(answer)
}

pub fn snapshot(tree: &Value, interactive: bool) -> Value {
    json!({
        "nodes": screen::nodes(tree, interactive),
        "truncated": false,
        "viewport": tree["screen"],
    })
}

/// The device the session holds, or a free one that fits what the call asks for. The second
/// value says whether it was taken now.
async fn take(hub: &Hub, session: &mut Session, call: &Call<'_>) -> Result<(Value, bool), Refusal> {
    let until = Instant::now() + RETURN_WAIT;
    loop {
        let rows = hub.devices(call.token).await?;
        if session.held.is_some() {
            return Ok((call.current(&rows, session)?, false));
        }
        let fitting = call.fitting(&rows, session)?;
        if let Some(device) = take_one(hub, session, call, &fitting).await? {
            return Ok((device, true));
        }
        let returning = (session.returning())
            .is_some_and(|own| fitting.iter().any(|(_, device)| id(device) == own));
        if !returning || Instant::now() >= until {
            return Err(
                Refusal::new("DEVICE_IN_USE", "Every device that fits is in use.")
                    .hint("Try again later, or ask for another device."),
            );
        }
        tokio::time::sleep(RETURN_LOOK).await;
    }
}

/// Takes the first of `fitting` that is free, or nothing when none is.
async fn take_one(
    hub: &Hub,
    session: &mut Session,
    call: &Call<'_>,
    fitting: &[(&Value, Value)],
) -> Result<Option<Value>, Refusal> {
    // Started ones first. One that is taken between the list and the hold is passed over.
    let started = |started: bool| {
        (fitting.iter())
            .filter(|(row, _)| row["busy"] == false)
            .filter(move |(_, device)| (device["booted"] == true) == started)
    };
    for (row, device) in started(true).chain(started(false)) {
        let revision = row["revision"].as_str();
        match Held::open(hub.origin(), call.token, id(device), revision).await {
            Ok(held) => {
                session.reset();
                session.device = Some(id(device).to_owned());
                session.held = Some(held);
                return Ok(Some(device.clone()));
            }
            Err(Missed::Taken) => {}
            Err(Missed::Failed(refusal)) => return Err(refusal),
        }
    }
    Ok(None)
}

/// Waits for a quiet screen. Returns whether it became quiet and how long that took. The Mac says
/// only that the wait is over, so one that took the whole limit counts as a screen still moving.
async fn settle(session: &mut Session, limit: u64) -> Result<(bool, u64), Refusal> {
    let started = Instant::now();
    let reply = ask(session, "settle", json!({"timeout_ms": limit})).await;
    let waited = started.elapsed().as_millis() as u64;
    match reply {
        Ok(Reply::Done { .. }) => Ok((waited < limit, waited)),
        // An action was done, whatever the wait after it says.
        Err(refusal) if session.ended => Err(refusal),
        _ => Ok((false, waited)),
    }
}

/// `press`, `click` and `fill`.
pub async fn touch(session: &mut Session, call: &Call<'_>) -> Result<Value, Refusal> {
    call.takes(&["settle", "timeoutMs", "noRecord"])?;
    if session.held.is_none() {
        return Err(not_open());
    }
    let fills = call.command == "fill";
    let unreadable = || {
        Refusal::new("INVALID_ARGS", "The target cannot be read.")
            .hint("Use a ref such as @e3, `label=\"…\"`, `id=\"…\"`, or two coordinates.")
    };
    let words: Vec<&str> = (call.positionals.iter().map(Value::as_str))
        .collect::<Option<_>>()
        .ok_or_else(unreadable)?;
    let (target, text) = match (fills, words.as_slice()) {
        (false, target @ ([_] | [_, _])) => (target, None),
        (true, [target @ .., text]) if matches!(target.len(), 1 | 2) => (target, Some(*text)),
        _ => return Err(unreadable()),
    };
    let settles = call.flags.get("settle") == Some(&json!(true));
    if settles && session.seen.is_empty() {
        tree(session).await?;
    }
    let mut answer = json!({});
    let place = match target {
        [x, y] => {
            let point = |word: &str| word.parse::<f64>().ok().filter(|value| value.is_finite());
            let (x, y) = (
                point(x).ok_or_else(unreadable)?,
                point(y).ok_or_else(unreadable)?,
            );
            answer = json!({"x": x, "y": y});
            json!({"x": x, "y": y})
        }
        [target] => {
            let reference = match target.strip_prefix('@') {
                Some(reference) => {
                    if !reference.starts_with('e')
                        || !reference[1..].bytes().all(|byte| byte.is_ascii_digit())
                    {
                        return Err(unreadable());
                    }
                    reference.to_owned()
                }
                None => find(session, target).await?,
            };
            // Typing after a touch that opened something else would lose the text, or put it in
            // whatever has the focus there.
            let role = (session.seen.iter())
                .find(|node| node["ref"] == reference.as_str())
                .and_then(|node| node["type"].as_str());
            if let Some(role) = role.filter(|role| fills && !screen::takes_text(role)) {
                return Err(Refusal::new(
                    "INVALID_ARGS",
                    format!("@{reference} is a {role}, which takes no text."),
                )
                .hint("Run `snapshot -i` and use the ref of a text field."));
            }
            answer["ref"] = json!(reference);
            json!({"ref": format!("@{reference}")})
        }
        _ => return Err(unreadable()),
    };
    let before = std::mem::take(&mut session.seen);
    if let Reply::Gesture { point: [x, y], .. } = ask(session, "tap", place).await? {
        answer["x"] = json!(x);
        answer["y"] = json!(y);
    }
    answer["message"] = json!(match text {
        Some(text) => {
            ask(session, "type_text", json!({"text": text, "clear": true})).await?;
            format!("Filled {} chars", text.chars().count())
        }
        None => format!("Tapped {}", target.join(" ")),
    });
    if settles {
        let limit = (call.flags.get("timeoutMs").and_then(Value::as_u64))
            .unwrap_or(SETTLE_MS)
            .clamp(1, MAX_SETTLE_MS);
        let (settled, waited) = settle(session, limit).await?;
        // The action is done: a screen that cannot be read does not make it fail.
        let mut state = json!({
            "settled": settled, "waitedMs": waited, "captures": 2, "quietMs": 250,
            "timeoutMs": limit,
        });
        match tree(session).await {
            Ok(_) => state["diff"] = screen::change(&before, &session.seen),
            Err(_) => state["hint"] = json!("The screen could not be read. Run `snapshot -i`."),
        }
        answer["settle"] = state;
    }
    Ok(answer)
}

/// The ref of the one element that `label="…"` or `id="…"` names in full.
async fn find(session: &mut Session, selector: &str) -> Result<String, Refusal> {
    let known = selector.split_once('=').and_then(|(key, value)| {
        let field = match key {
            "label" => "label",
            "id" => "identifier",
            _ => return None,
        };
        let value = match value.strip_prefix('"') {
            Some(quoted) => quoted.strip_suffix('"')?,
            None => value,
        };
        (!value.is_empty() && !value.contains('"')).then_some((field, value))
    });
    let Some((field, value)) = known else {
        return Err(Refusal::new(
            "UNSUPPORTED_OPERATION",
            "This gateway finds an element by a ref, by `label=\"…\"` or by `id=\"…\"` only.",
        )
        .hint("Run `snapshot -i` and use a ref."));
    };
    tree(session).await?;
    let mut found = (session.seen.iter()).filter(|node| node[field] == value);
    match (found.next(), found.next()) {
        (Some(node), None) => Ok(node["ref"].as_str().unwrap_or_default().to_owned()),
        (None, _) => Err(Refusal::new(
            "COMMAND_FAILED",
            "No element on the screen fits the selector.",
        )
        .hint("Run `snapshot -i` to see what is there.")),
        _ => Err(Refusal::new(
            "AMBIGUOUS_MATCH",
            "Several elements on the screen fit the selector.",
        )
        .hint("Run `snapshot -i` and use the ref of the one you mean.")),
    }
}
