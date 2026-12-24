//! Where the hub sends alerts, for the fleet page: the destinations of `alerts.json`, how each
//! fares, a change to one, and a test. An address or a secret goes in and never comes out, since
//! whoever has a chat's address can write to it.
//!
//! What reaches into the hub's own network stays with the operator: `"private": true` cannot be
//! set here, a destination that has it cannot be pointed elsewhere, and a secret in a file of its
//! own is changed in that file.

use std::io::{self, Write};
use std::sync::Arc;
use std::time::Duration;

use http::StatusCode;
use serde_json::{Map, Value, json};
use tether_hub_link::refusal::Code;

use super::editing::{changed, changing, lock, sent_version, version, without_folder};
use super::{Answer, By, coded, not_saved, ok, only_fields, refusal, unreadable};
use crate::alerts::{self, CONFIG, Channel, Destination, Network, Sent};
use crate::fleet::Shared;
use crate::journal::Detail;

/// How often one administrator sends a test, and in which time.
const TESTS: usize = 10;
const TESTS_IN: Duration = Duration::from_secs(10 * 60);
/// How long the hub looks for the address of a new destination.
const LOOKUP: Duration = Duration::from_secs(10);

const UNKNOWN: &str = "There is no alert destination of that name.";
const NO_PUBLIC_ADDRESS: &str = "The hub found no public address for this destination. Check the URL. One in your own network is added in alerts.json on the hub's computer.";

pub(super) fn read(shared: &Shared, text: bool) -> Answer {
    ok(view(shared), text, write)
}

fn view(shared: &Shared) -> Value {
    let version = version(shared, CONFIG);
    let (config, refused) = match alerts::load(shared.state.path()) {
        Ok(config) => (config, None),
        // The hub goes on with the destinations it had.
        Err(message) => {
            let kept = (shared.alerts.config.read()).unwrap_or_else(|error| error.into_inner());
            (kept.clone(), Some(without_folder(shared, &message)))
        }
    };
    let watch = shared.watch();
    let destinations: Vec<Value> = (config.destinations.iter())
        .map(|destination| {
            let (delivered, failed) = watch.destination(&destination.name);
            let events: Vec<&str> = destination.events.iter().map(|kind| kind.name()).collect();
            json!({
                "name": destination.name, "type": destination.channel.name(), "events": events,
                "private": destination.private, "url": "set", "secret": secret(destination),
                "state": match (&failed, delivered) {
                    (Some(_), _) => "failing",
                    (None, Some(_)) => "delivered",
                    (None, None) => "unused",
                },
                "last_error": failed.map(|(at, reason)| json!({"at": at, "reason": reason})),
                "last_delivered": delivered,
            })
        })
        .collect();
    drop(watch);
    let events: Vec<Value> = (alerts::Kind::ALL.iter())
        .map(|kind| json!({"name": kind.name(), "lasting": kind.lasting()}))
        .collect();
    let mut view = json!({
        "version": version, "destinations": destinations, "events": events,
        "most": alerts::MAX_DESTINATIONS,
    });
    if let Some(refused) = refused {
        view["refused"] = refused.into();
    }
    view
}

/// What the page says of a secret: whether there is one, or that it is in the operator's file.
fn secret(destination: &Destination) -> &'static str {
    match (destination.has_secret_file(), destination.signed()) {
        (true, _) => "local_only",
        (false, true) => "set",
        (false, false) => "not set",
    }
}

fn write(view: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    let destinations = view["destinations"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    if destinations.is_empty() {
        writeln!(out, "No alert destinations.")?;
    }
    for destination in destinations {
        let events: Vec<&str> = (destination["events"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .collect();
        writeln!(
            out,
            "{}\t{}\t{}\t{}",
            destination["name"].as_str().unwrap_or_default(),
            destination["type"].as_str().unwrap_or_default(),
            destination["state"].as_str().unwrap_or_default(),
            events.join(",")
        )?;
    }
    match view["refused"].as_str() {
        Some(refused) => writeln!(out, "The hub refused the changed file: {refused}"),
        None => Ok(()),
    }
}

/// One change to a destination, as it was sent.
struct Wanted {
    version: String,
    channel: Channel,
    url: Option<String>,
    /// None leaves the secret as it is, and `Some(None)` takes it away.
    secret: Option<Option<String>>,
    events: Vec<Value>,
}

impl Wanted {
    fn read(body: &Value) -> Result<Self, Answer> {
        if !body["private"].is_null() {
            return Err(local_only(
                "Only the hub's own computer lets alerts go to a private address: put \"private\": true into alerts.json there.",
            ));
        }
        if !body["secret_file"].is_null() {
            return Err(local_only(
                "The file of a secret is named in alerts.json on the hub's own computer. Send the secret itself here.",
            ));
        }
        only_fields(body, &["version", "type", "url", "secret", "events"])?;
        let secret = match body.get("secret") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(Value::String(secret)) => Some(Some(secret.clone())),
            Some(_) => return Err(unreadable()),
        };
        Ok(Self {
            version: sent_version(body)?,
            channel: match body["type"].as_str() {
                Some("slack") => Channel::Slack,
                Some("webhook") => Channel::Webhook,
                _ => return Err(unreadable()),
            },
            url: super::text_field(body, "url")?.map(str::to_owned),
            secret,
            events: match &body["events"] {
                Value::Array(events) if events.iter().all(Value::is_string) => events.clone(),
                _ => return Err(unreadable()),
            },
        })
    }

    /// `entry` with the change in it, or a new entry. The refusals are the ones that need to know
    /// what was there; the rest is for the check every `alerts.json` goes through.
    fn applied(
        self,
        name: &str,
        entry: Option<&Map<String, Value>>,
    ) -> Result<Map<String, Value>, Answer> {
        let is_new = entry.is_none();
        let mut entry = entry.cloned().unwrap_or_default();
        let private = entry.get("private") == Some(&Value::Bool(true));
        let from_file = entry.get("secret_file").is_some_and(|file| !file.is_null());
        let other_type = !is_new && entry.get("type") != Some(&self.channel.name().into());
        if private && (self.url.is_some() || other_type) {
            return Err(local_only(
                "This destination is on a private address. It is pointed elsewhere on the hub's own computer only.",
            ));
        }
        if from_file && (self.secret.is_some() || other_type) {
            return Err(local_only(
                "The secret of this destination is in a file on the hub's own computer and is changed only there.",
            ));
        }
        if self.url.is_none() && (is_new || other_type) {
            return Err(refusal(
                StatusCode::BAD_REQUEST,
                "Give the URL of the destination.",
            ));
        }
        entry.insert("name".into(), name.into());
        entry.insert("type".into(), self.channel.name().into());
        entry.insert("events".into(), self.events.into());
        if let Some(url) = self.url {
            entry.insert("url".into(), url.into());
        }
        if self.channel == Channel::Slack && other_type && self.secret.is_none() {
            entry.remove("secret");
        }
        match self.secret {
            Some(Some(secret)) => {
                entry.insert("secret".into(), secret.into());
            }
            Some(None) => {
                entry.remove("secret");
            }
            None => {}
        }
        Ok(entry)
    }
}

fn local_only(sentence: &str) -> Answer {
    coded(StatusCode::CONFLICT, Code::LocalOnly, sentence)
}

fn starting() -> Answer {
    refusal(
        StatusCode::SERVICE_UNAVAILABLE,
        "The hub is still starting. Try again in a moment.",
    )
}

/// Whether the hub finds `url` outside its own network now. Each delivery looks again, since a
/// name can lead elsewhere later. One sentence stands for a name that is not found and for an
/// address that is not public, so that nobody learns from here which names the network has.
async fn reachable(network: &dyn Network, url: &str) -> Result<(), Answer> {
    let Some((host, _)) = crate::webhooks::destination(url) else {
        return Err(refusal(
            StatusCode::BAD_REQUEST,
            "Use an https:// URL with a host name and a path.",
        ));
    };
    match tokio::time::timeout(LOOKUP, network.resolve(host)).await {
        Ok(Ok(addresses))
            if !addresses.is_empty() && crate::public_https::allowed(false, &addresses) =>
        {
            Ok(())
        }
        _ => Err(refusal(StatusCode::BAD_REQUEST, NO_PUBLIC_ADDRESS)),
    }
}

pub(super) async fn set(
    shared: &Arc<Shared>,
    by: &By,
    name: String,
    body: Value,
    text: bool,
) -> Answer {
    let wanted = match Wanted::read(&body) {
        Ok(wanted) if alerts::is_name(&name) => wanted,
        Ok(_) => {
            return refusal(
                StatusCode::BAD_REQUEST,
                "Use a name of letters, digits and -, at most 64.",
            );
        }
        Err(refused) => return refused,
    };
    if let Some(url) = &wanted.url {
        let Some(network) = shared.alerts.network() else {
            return starting();
        };
        if let Err(refused) = reachable(network.as_ref(), url).await {
            return refused;
        }
    }
    changing(shared, by, move |shared, by| {
        let sent = wanted.version.clone();
        edit(shared, by, "alert-set", &name, &sent, text, |entries| {
            let at = position(entries, &name);
            let entry = at.and_then(|at| entries[at].as_object());
            let entry = Value::Object(wanted.applied(&name, entry)?);
            match at {
                Some(at) => entries[at] = entry,
                None => entries.push(entry),
            }
            Ok(())
        })
    })
    .await
}

pub(super) async fn remove(
    shared: &Arc<Shared>,
    by: &By,
    name: String,
    body: Value,
    text: bool,
) -> Answer {
    changing(shared, by, move |shared, by| {
        only_fields(&body, &["version"])?;
        let sent = sent_version(&body)?;
        edit(shared, by, "alert-remove", &name, &sent, text, |entries| {
            let Some(at) = position(entries, &name) else {
                return Err(refusal(StatusCode::NOT_FOUND, UNKNOWN));
            };
            entries.remove(at);
            Ok(())
        })
    })
    .await
}

fn position(entries: &[Value], name: &str) -> Option<usize> {
    entries.iter().position(|entry| entry["name"] == name)
}

/// Changes the list in `alerts.json` and saves it when the hub would take the whole file. Entries
/// `change` does not touch stay as the operator wrote them.
fn edit(
    shared: &Shared,
    by: &By,
    what: &str,
    name: &str,
    sent: &str,
    text: bool,
    change: impl FnOnce(&mut Vec<Value>) -> Result<(), Answer>,
) -> Result<Answer, Answer> {
    let folder = shared.state.path();
    let held = lock(shared, by, CONFIG, sent, || view(shared))?;
    // What the hub refuses is for the operator to repair: a change on top of it could bring back
    // what somebody meant to take out.
    alerts::load(folder).map_err(|message| {
        local_only(&format!(
            "{} Repair the file on the hub's computer first.",
            without_folder(shared, &message)
        ))
    })?;
    let path = folder.join(CONFIG);
    let mut file = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| not_saved(&error))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => json!({"destinations": []}),
        Err(error) => return Err(not_saved(&error)),
    };
    let Some(entries) = file["destinations"].as_array_mut() else {
        return Err(unreadable());
    };
    change(entries)?;
    let bytes = serde_json::to_vec(&file).map_err(|error| not_saved(&error))?;
    alerts::parse(folder, &bytes)
        .map_err(|message| refusal(StatusCode::BAD_REQUEST, &without_folder(shared, &message)))?;
    crate::store::write_json(&path, &file).map_err(|error| not_saved(&error))?;
    drop(held);
    changed(shared, by, what, vec![name.to_owned()], Detail::default());
    Ok(read(shared, text))
}

/// Sends a test alert to `name` now, as `tether hub alerts test` does.
pub(super) async fn test(shared: &Arc<Shared>, by: &By, name: &str, text: bool) -> Answer {
    let destination = match alerts::load(shared.state.path()) {
        Ok(config) => config.named(name).cloned(),
        Err(message) => return local_only(&without_folder(shared, &message)),
    };
    let Some(destination) = destination else {
        return refusal(StatusCode::NOT_FOUND, UNKNOWN);
    };
    let Some(network) = shared.alerts.network() else {
        return starting();
    };
    if !shared.pace.may(by, "alert-test", TESTS, TESTS_IN) {
        return coded(
            StatusCode::TOO_MANY_REQUESTS,
            Code::TooManyRequests,
            "You sent ten test alerts within ten minutes. Wait a little.",
        );
    }
    changed(
        shared,
        by,
        "alert-test",
        vec![name.to_owned()],
        Detail::default(),
    );
    let sent = alerts::test(network.as_ref(), &destination, None).await;
    if sent == Sent::Delivered {
        shared.watch().delivered(name);
    }
    let message = alerts::told(name, sent).unwrap_or_else(|failed| failed);
    let result = match sent {
        // Nothing is tried again for a test.
        Sent::Retry => "no-answer",
        sent => sent.code(),
    };
    let answer = json!({
        "name": name, "delivered": sent == Sent::Delivered, "result": result, "message": message,
    });
    ok(answer, text, |_, out| writeln!(out, "{message}"))
}
