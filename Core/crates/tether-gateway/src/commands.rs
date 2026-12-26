//! The commands the gateway answers.

use serde_json::{Map, Value, json};

use crate::act;
use crate::answer::Refusal;
use crate::hub::Hub;
use crate::screen;
use crate::sessions::{Caller, Session, Sessions};

const COMMANDS: &str = "This gateway knows `devices`, `open`, `install`, `snapshot`, `screenshot`, `press`, `click`, `fill` and `close`. Nothing was sent to the device.";

/// One command as the tool sent it.
pub struct Call<'a> {
    pub token: &'a str,
    pub caller: &'a Caller,
    pub session: &'a str,
    pub command: &'a str,
    pub positionals: &'a [Value],
    pub flags: &'a Map<String, Value>,
}

impl Call<'_> {
    fn flag(&self, name: &str) -> Option<&str> {
        self.flags.get(name)?.as_str()
    }

    /// Refuses an option the gateway would otherwise ignore: the answer would not be what was
    /// asked for, and nothing would say so.
    pub fn takes(&self, options: &[&str]) -> Result<(), Refusal> {
        /// Where to connect and how to print, which concern only the tool, and which device.
        const ALWAYS: &[&str] = &[
            "daemonBaseUrl",
            "daemonTransport",
            "verbose",
            "json",
            "session",
            "stateDir",
            "platform",
            "device",
            "udid",
            "serial",
        ];
        let unknown = self.flags.iter().find(|(name, value)| {
            !ALWAYS.contains(&name.as_str())
                && !options.contains(&name.as_str())
                && !matches!(value, Value::Null | Value::Bool(false))
        });
        match unknown {
            Some((name, _)) => Err(Refusal::new(
                "UNSUPPORTED_OPERATION",
                format!(
                    "This gateway does not know the option {name:?} of `{}`.",
                    self.command
                ),
            )),
            None => Ok(()),
        }
    }

    /// Whether the caller's words about the device fit `device`.
    fn wants(&self, device: &Value) -> bool {
        self.flag("platform").is_none_or(|platform| {
            device["platform"] == platform || (platform == "apple" && device["platform"] == "ios")
        }) && ["udid", "serial"]
            .iter()
            .filter_map(|name| self.flag(name))
            .all(|id| device["id"] == id)
            && self.flag("device").is_none_or(|name| {
                device["id"] == name
                    || device["name"]
                        .as_str()
                        .is_some_and(|own| own.eq_ignore_ascii_case(name))
            })
    }
    /// The device the session looks at. A session never moves to another device by itself.
    pub fn current(&self, rows: &[Value], session: &Session) -> Result<Value, Refusal> {
        let device = (rows.iter())
            .filter(|row| row["sessionId"].as_str() == session.device.as_deref())
            .find_map(screen::device)
            .ok_or_else(|| {
                Refusal::new(
                    "DEVICE_NOT_FOUND",
                    "The device of this session is not in the fleet any more.",
                )
                .hint("Run `close`, then choose another device.")
            })?;
        if self.wants(&device) {
            return Ok(device);
        }
        Err(Refusal::new(
            "INVALID_ARGS",
            format!(
                "This session looks at {}, not at the device asked for.",
                device["name"]
            ),
        )
        .hint("Run `close` first, or use another session."))
    }

    /// The devices this call may use, each with its row: the one of the session if it has one.
    pub fn fitting<'r>(
        &self,
        rows: &'r [Value],
        session: &Session,
    ) -> Result<Vec<(&'r Value, Value)>, Refusal> {
        let current = match session.device {
            Some(_) => Some(self.current(rows, session)?),
            None => None,
        };
        let fitting: Vec<_> = (rows.iter())
            .filter_map(|row| Some((row, screen::device(row)?)))
            .filter(|(_, device)| match &current {
                Some(current) => current["id"] == device["id"],
                None => self.wants(device),
            })
            .collect();
        if fitting.is_empty() {
            return Err(
                Refusal::new("DEVICE_NOT_FOUND", "No device of the fleet fits.")
                    .hint("Run `devices` to see what this token may use."),
            );
        }
        Ok(fitting)
    }
}

pub async fn run(hub: &Hub, sessions: &Sessions, call: &Call<'_>) -> Result<Value, Refusal> {
    match call.command {
        "devices" => {
            call.takes(&[])?;
            let devices: Vec<Value> = (hub.devices(call.token).await?.iter())
                .filter_map(screen::device)
                .filter(|device| call.wants(device))
                .collect();
            return Ok(json!({"devices": devices}));
        }
        "open" | "install" | "snapshot" | "screenshot" | "press" | "click" | "fill" => {}
        "close" if call.positionals.is_empty() => {}
        other => {
            return Err(Refusal::new(
                "UNSUPPORTED_OPERATION",
                format!("`{}` is not available here.", other.escape_debug()),
            )
            .hint(COMMANDS));
        }
    }
    let slot = (sessions.session(call.caller, call.session))
        .ok_or_else(|| Refusal::new("COMMAND_FAILED", "Too many sessions are open."))?;
    let done = with_slot(hub, sessions, &slot, call).await;
    drop(slot);
    sessions.forget(call.caller, call.session);
    done
}

async fn with_slot(
    hub: &Hub,
    sessions: &Sessions,
    slot: &tokio::sync::Mutex<Session>,
    call: &Call<'_>,
) -> Result<Value, Refusal> {
    let mut session = slot.lock().await;
    if session.ended && !matches!(call.command, "open" | "close") {
        return Err(Refusal::new(
            "SESSION_NOT_FOUND",
            "The hold of this session ended, and the device went back to the fleet.",
        )
        .hint("Run `open` to take a device again. It may be another one."));
    }
    let done = in_session(hub, sessions, &mut session, call).await;
    session.used = std::time::Instant::now();
    done
}

async fn in_session(
    hub: &Hub,
    sessions: &Sessions,
    session: &mut Session,
    call: &Call<'_>,
) -> Result<Value, Refusal> {
    match call.command {
        "open" => act::open(hub, session, call).await,
        "install" => act::install(hub, session, call).await,
        "press" | "click" | "fill" => act::touch(session, call).await,
        "snapshot" => {
            call.takes(&["snapshotInteractiveOnly", "snapshotForceFull"])?;
            let device = looked_at(hub, session, call).await?;
            let tree = if session.held.is_some() {
                act::tree(session).await?
            } else {
                hub.tree(call.token, id(&device)).await?
            };
            let interactive = call.flags.get("snapshotInteractiveOnly") == Some(&json!(true));
            Ok(act::snapshot(&tree, interactive))
        }
        "screenshot" => {
            call.takes(&[])?;
            let device = looked_at(hub, session, call).await?;
            let bytes = if session.held.is_some() {
                act::screenshot(session).await?
            } else {
                hub.screenshot(call.token, id(&device)).await?
            };
            let file = sessions.keep(call.caller, bytes).ok_or_else(|| {
                Refusal::new("COMMAND_FAILED", "Too many screenshots wait to be fetched.")
                    .hint("Try again in two minutes.")
            })?;
            let name = "screenshot.png";
            Ok(json!({
                "path": name,
                "artifacts": [{"field": "path", "artifactId": file, "fileName": name}],
            }))
        }
        _ => {
            session.give_back().await;
            Ok(json!({"session": call.session}))
        }
    }
}

pub fn id(device: &Value) -> &str {
    device["id"].as_str().unwrap_or_default()
}

/// The device a reading command looks at: the one of the session, or else the first started and
/// free one that fits.
async fn looked_at(hub: &Hub, session: &mut Session, call: &Call<'_>) -> Result<Value, Refusal> {
    let rows = hub.devices(call.token).await?;
    if session.device.is_some() {
        return call.current(&rows, session);
    }
    let device = (call.fitting(&rows, session)?.into_iter())
        .find_map(|(row, device)| screen::readable(row).then_some(device))
        .ok_or_else(|| {
            Refusal::new(
                "DEVICE_IN_USE",
                "Every device that fits is in use or not started.",
            )
            .hint("Try again later. `open` can start a device.")
        })?;
    session.device = Some(id(&device).to_owned());
    Ok(device)
}
