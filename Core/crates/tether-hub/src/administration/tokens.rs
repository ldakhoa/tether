//! The workspace's tokens, for an administrator without the fleet page: list them, revoke those
//! nobody uses, and make an administrator token on the hub's own computer. Revoking ends what a
//! token holds and its connections, the way the page's button does.

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::Arc;

use http::StatusCode;
use serde_json::{Value, json};
use tether_hub_link::administration::TOKEN_VARIABLE;

use super::{
    Answer, By, ids_field, not_saved, ok, only_fields, refusal, text_field, unconfirmed, unreadable,
};
use crate::accounts::administrator::Listed;
use crate::accounts::{Error, Scope};
use crate::fleet::Shared;
use crate::journal::{Detail, Event};
use crate::status::{ago, plain, span, write_rows};

const OFF: &str =
    "Administrator tokens are off on this hub. Turn them on with: config set admin-tokens on";

/// [`Shared::token_last_used`] of a listed token.
fn last_used(
    shared: &Shared,
    token: &Listed,
    connected: &[String],
    seen: &HashMap<String, i64>,
) -> Option<i64> {
    shared.token_last_used(&token.id, token.host.as_deref(), connected, seen)
}

pub(super) fn list(shared: &Shared) -> Value {
    let (connected, seen) = (shared.connected_hosts(), shared.history.last_seen());
    let tokens: Vec<Value> = (shared.fleet().team.listed_tokens().iter())
        .map(|token| {
            json!({
                "id": token.id, "label": token.label, "kind": token.kind,
                "person": token.person, "person_name": token.person_name, "host": token.host,
                "created": token.created,
                "last_used": last_used(shared, token, &connected, &seen),
                "expires": token.expires,
            })
        })
        .collect();
    json!({"tokens": tokens})
}

pub(super) fn write_list(list: &Value, now: i64, out: &mut impl Write) -> io::Result<()> {
    let tokens = list["tokens"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    if tokens.is_empty() {
        return writeln!(out, "No tokens.");
    }
    let text = |value: &Value| value.as_str().unwrap_or("-").to_owned();
    let mut rows = vec![
        [
            "TOKEN",
            "NAME",
            "KIND",
            "PERSON",
            "CREATED",
            "LAST USED",
            "ENDS IN",
        ]
        .map(str::to_owned),
    ];
    for token in tokens {
        rows.push([
            text(&token["id"]),
            text(&token["label"]),
            text(&token["kind"]),
            text(&token["person_name"]),
            (token["created"].as_i64())
                .map_or_else(|| "-".to_owned(), |created| ago(Some(created), now)),
            ago(token["last_used"].as_i64(), now),
            match token["expires"].as_i64() {
                None => "never".to_owned(),
                Some(expires) if expires <= now => "ended".to_owned(),
                Some(expires) if expires - now >= 2 * 86_400 => {
                    format!("{} days", (expires - now) / 86_400)
                }
                Some(expires) => span(expires - now),
            },
        ]);
    }
    write_rows(&rows, "", out)
}

fn unsaved(error: Error) -> Answer {
    match &error {
        Error::Store(cause) => not_saved(cause),
        Error::Forbidden => refusal(StatusCode::FORBIDDEN, super::REFUSED),
        _ => refusal(StatusCode::BAD_REQUEST, &error.to_string()),
    }
}

/// The tokens a request means. A Mac's token goes only by its id: without it the Mac is out of
/// the fleet, which neither its owner nor a long silence asks for.
fn chosen(shared: &Shared, by: &By, body: &Value) -> Result<Vec<Listed>, Answer> {
    only_fields(body, &["tokens", "unused_for", "person", "yes"])?;
    let ids = ids_field(body, "tokens")?;
    let unused = text_field(body, "unused_for")?;
    let person = text_field(body, "person")?;
    let mut tokens = shared.fleet().team.listed_tokens();
    match (ids, unused, person) {
        (Some(ids), None, None) => {
            tokens.retain(|token| ids.contains(&token.id.as_str()));
            if ids
                .iter()
                .any(|id| !tokens.iter().any(|token| token.id == **id))
            {
                return Err(refusal(
                    StatusCode::NOT_FOUND,
                    "Nothing was revoked: one of these tokens is unknown.",
                ));
            }
            if matches!(by, By::Token { .. }) && tokens.iter().any(|token| token.host.is_some()) {
                return Err(refusal(
                    StatusCode::FORBIDDEN,
                    "Nothing was revoked: one of these tokens connects a Mac, and an administrator token cannot remove a Mac.",
                ));
            }
        }
        (None, Some(unused), None) => {
            let seconds = crate::operations::usage::parse_since(unused).map_err(|_| {
                refusal(
                    StatusCode::BAD_REQUEST,
                    "The time without a use is a duration such as 24h or 90d, up to 400d.",
                )
            })?;
            let before = crate::fleet::now() - seconds;
            tokens.retain(|token| {
                token.host.is_none()
                    && shared.token_uses.idle_since(&token.id, token.created) <= before
            });
        }
        (None, None, Some(person)) => {
            if !shared.fleet().team.has_person(person) {
                return Err(refusal(
                    StatusCode::NOT_FOUND,
                    "The workspace has nobody with this id. The list of tokens shows whose each one is.",
                ));
            }
            tokens.retain(|token| token.host.is_none() && token.person == person);
        }
        _ => {
            return Err(refusal(
                StatusCode::BAD_REQUEST,
                "Name the tokens in one way: tokens, unused_for or person.",
            ));
        }
    }
    Ok(tokens)
}

pub(super) async fn revoke(shared: &Arc<Shared>, by: &By, body: &Value, text: bool) -> Answer {
    if !matches!(body["yes"], Value::Null | Value::Bool(_)) {
        return unreadable();
    }
    let tokens = match chosen(shared, by, body) {
        Ok(tokens) => tokens,
        Err(refused) => return refused,
    };
    if tokens.len() > 1 && body["yes"] != true {
        return unconfirmed(
            format!(
                "{} tokens match. Nothing was revoked; confirm with yes to revoke them all.",
                tokens.len()
            ),
            tokens.iter().map(line).collect(),
        );
    }
    let ids: Vec<String> = tokens.iter().map(|token| token.id.clone()).collect();
    let (writer, asker) = (shared.clone(), by.clone());
    let done = tokio::task::spawn_blocking(move || {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let gone = writer.state.update(|fleet| {
            // Asked once more of the accounts this changes: the wait for the file can be long.
            if !asker.stands(&writer, &fleet.team) {
                return Err(Error::Forbidden);
            }
            Ok(fleet.team.revoke_tokens(&mut fleet.hosts, &ids))
        })?;
        for id in &gone {
            writer.notices.events.record_detail(
                Event::AdminTokenRevoked,
                None,
                Detail::default().label(id).actor(asker.actor()),
            );
        }
        // Ends what these tokens hold and their connections now, not at the next request.
        writer.refresh();
        Ok::<_, Error>(gone)
    })
    .await;
    let gone = match done {
        Ok(Ok(gone)) => gone,
        Ok(Err(error)) => return unsaved(error),
        Err(error) => return not_saved(&error),
    };
    let revoked: Vec<Value> = (tokens.iter())
        .filter(|token| gone.contains(&token.id))
        .map(|token| {
            json!({"id": token.id, "label": token.label, "kind": token.kind,
                "person": token.person, "person_name": token.person_name, "host": token.host})
        })
        .collect();
    ok(json!({"revoked": revoked}), text, write_revoked)
}

/// One line that tells a token from the others, for the question before several are revoked.
fn line(token: &Listed) -> String {
    format!(
        "{}  {} ({}, {})",
        token.id, token.label, token.kind, token.person_name
    )
}

fn write_revoked(answer: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    let revoked = answer["revoked"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if revoked.is_empty() {
        return writeln!(out, "Nothing to revoke: no token matches.");
    }
    for token in revoked {
        let text = |name: &str| plain(token[name].as_str().unwrap_or("?"));
        writeln!(
            out,
            "Revoked {}, “{}” of {}.",
            text("id"),
            text("label"),
            text("person_name")
        )?;
    }
    Ok(())
}

/// Makes an administrator token: for the administrator who asks, or on the hub's own computer for
/// the one it names. Its secret is in this answer and nowhere else.
pub(super) async fn create(shared: &Arc<Shared>, by: &By, body: &Value, text: bool) -> Answer {
    if !body["kind"].is_null() {
        return create_for(shared, by, body, text).await;
    }
    if !shared.limits().admin_tokens {
        return refusal(StatusCode::CONFLICT, OFF);
    }
    if let Err(refused) = only_fields(body, &["name", "days", "person"]) {
        return refused;
    }
    let (name, person) = match (text_field(body, "name"), text_field(body, "person")) {
        (Ok(Some(name)), Ok(person)) => (name.to_owned(), person.map(str::to_owned)),
        _ => return unreadable(),
    };
    let days = body["days"].clone();
    let (writer, asker) = (shared.clone(), by.clone());
    let done = tokio::task::spawn_blocking(move || {
        let made = writer.state.update(|fleet| {
            if !asker.stands(&writer, &fleet.team) {
                return Err(Error::Forbidden);
            }
            let owner = match &asker {
                By::Local => fleet.team.administrator_named(person.as_deref())?,
                // Someone on the page makes tokens for themselves only.
                By::Person(member) => (fleet.team.actor(&member.key))
                    .map(|actor| actor.id)
                    .filter(|own| person.as_ref().is_none_or(|person| person == own))
                    .ok_or(Error::Invalid(
                        "You can make an administrator token for yourself only.",
                    ))?,
                By::Token { .. } => return Err(Error::Forbidden),
            };
            fleet.team.add_administrator_token(&owner, &name, &days)
        })?;
        writer.notices.events.record_detail(
            Event::AdminTokenCreated,
            None,
            Detail::default().label(&made.id).actor(asker.actor()),
        );
        writer.refresh();
        Ok::<_, Error>(made)
    })
    .await;
    match done {
        Ok(Ok(made)) => ok(
            json!({"id": made.id, "token": made.secret, "person": made.person,
                "expires": made.expires}),
            text,
            write_created,
        ),
        Ok(Err(error)) => unsaved(error),
        Err(error) => not_saved(&error),
    }
}

/// Makes a view, build or device token for the person named, asked for on the hub's own computer
/// only. Its secret is in this answer and nowhere else.
async fn create_for(shared: &Arc<Shared>, by: &By, body: &Value, text: bool) -> Answer {
    if !matches!(by, By::Local) {
        return refusal(
            StatusCode::FORBIDDEN,
            "A view, build or device token is made in Settings on the fleet page, or on the hub's own computer.",
        );
    }
    if let Err(refused) = only_fields(body, &["kind", "name", "person", "days", "pool"]) {
        return refused;
    }
    let fields = (
        text_field(body, "kind"),
        text_field(body, "name"),
        text_field(body, "person"),
        text_field(body, "pool"),
    );
    let (Ok(Some(kind)), Ok(Some(name)), Ok(Some(person)), Ok(pool)) = fields else {
        return unreadable();
    };
    let scope = match kind {
        "view" => Scope::default(),
        "build" => Scope {
            write: true,
            ..Scope::default()
        },
        "device" => Scope {
            devices: true,
            ..Scope::default()
        },
        _ => return unreadable(),
    };
    let days = match &body["days"] {
        Value::Null => None,
        days => match days.as_u64().and_then(|days| u32::try_from(days).ok()) {
            Some(days) => Some(days),
            None => return unreadable(),
        },
    };
    // The hub does not write `device-pools.json`: it says which rows take the new token.
    let pool = match pool {
        None => None,
        Some(_) if !scope.devices => {
            return refusal(
                StatusCode::BAD_REQUEST,
                "Nothing was made: only a device token goes into a pool.",
            );
        }
        Some(pool) => {
            let macs = shared.macs_of_pool(pool);
            if macs.is_empty() {
                return refusal(
                    StatusCode::NOT_FOUND,
                    "Nothing was made: device-pools.json names no pool like this.",
                );
            }
            Some(json!({"name": pool, "macs": macs}))
        }
    };
    let ungranted = scope.devices && shared.has_device_pools();
    let (writer, asker) = (shared.clone(), by.clone());
    let (kind, name, person) = (kind.to_owned(), name.to_owned(), person.to_owned());
    let done = tokio::task::spawn_blocking(move || {
        let made = writer.state.update(|fleet| {
            let owner = fleet.team.member_named(&person)?;
            let (id, secret, expires) =
                (fleet.team).add_token_for(&mut fleet.hosts, &owner, &name, days, scope)?;
            Ok::<_, Error>(
                json!({"id": id, "token": secret, "kind": kind, "person": owner,
                "expires": expires, "pool": pool, "ungranted": ungranted}),
            )
        })?;
        writer.notices.events.record_detail(
            Event::AdminTokenCreated,
            None,
            Detail::default()
                .label(made["id"].as_str().unwrap_or_default())
                .actor(asker.actor()),
        );
        writer.refresh();
        Ok::<_, Error>(made)
    })
    .await;
    match done {
        Ok(Ok(made)) => ok(made, text, write_token),
        // What the person's role does not allow, answered as the page answers it.
        Ok(Err(error @ Error::Refused(_))) => refusal(StatusCode::FORBIDDEN, &error.to_string()),
        Ok(Err(error)) => unsaved(error),
        Err(error) => not_saved(&error),
    }
}

fn write_token(answer: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    let text = |name: &str| answer[name].as_str().unwrap_or("?");
    writeln!(out, "Made {} token {}.", text("kind"), text("id"))?;
    writeln!(out)?;
    writeln!(out, "Its secret, shown only this once:")?;
    writeln!(out)?;
    writeln!(out, "  {}", text("token"))?;
    writeln!(out)?;
    if answer["expires"].is_null() {
        writeln!(
            out,
            "It works until it is revoked: tether hub token revoke -- {}",
            text("id")
        )?;
    }
    if answer["ungranted"] == true {
        let macs = answer["pool"]["macs"].as_array();
        writeln!(
            out,
            "This hub has device pools, so the token holds no device yet. Add its ID to \"tokens\" in\ndevice-pools.json{} and start the hub again.",
            if macs.is_some() {
                " for these Macs,"
            } else {
                ""
            }
        )?;
        for mac in macs.into_iter().flatten().filter_map(Value::as_str) {
            writeln!(out, "  {}", plain(mac))?;
        }
    }
    Ok(())
}

fn write_created(answer: &Value, out: &mut Vec<u8>) -> io::Result<()> {
    let text = |name: &str| answer[name].as_str().unwrap_or("?");
    writeln!(out, "Made administrator token {}.", text("id"))?;
    writeln!(out)?;
    writeln!(out, "Its secret, shown only this once:")?;
    writeln!(out)?;
    writeln!(out, "  {}", text("token"))?;
    writeln!(out)?;
    writeln!(
        out,
        "Keep it in a file only you can read (chmod 600), and give that file to tether-fleet admin\nin {TOKEN_VARIABLE}_FILE. Whoever has it can end every hold and pause every Mac."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_tokens_with_their_last_use() {
        let now = 100 * 86_400;
        let token = |id: &str, created: Value, used: Value, expires: Value| {
            json!({"id": id, "label": "Night build", "kind": "devices", "person": "p1",
                "person_name": "Test admin", "host": null, "created": created, "last_used": used,
                "expires": expires})
        };
        let list = json!({"tokens": [
            token("a", json!(now - 60), json!(now - 120), json!(now + 30 * 86_400)),
            token("b", json!(null), json!(null), json!(null)),
            token("c", json!(null), json!(null), json!(now - 1)),
        ]});
        let mut out = Vec::new();
        write_list(&list, now, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let line = |id: &str| text.lines().find(|line| line.starts_with(id)).unwrap();
        for part in [
            "Night build",
            "devices",
            "Test admin",
            "2 min ago",
            "30 days",
        ] {
            assert!(line("a ").contains(part), "{part}: {text}");
        }
        assert!(line("b ").trim_end().ends_with("never"), "{text}");
        assert!(line("c ").contains("ended"), "{text}");
    }

    #[test]
    fn says_what_was_revoked() {
        let mut out = Vec::new();
        write_revoked(&json!({"revoked": []}), &mut out).unwrap();
        write_revoked(
            &json!({"revoked": [{"id": "t1", "label": "Old\u{1b} one", "person_name": "Test admin"}]}),
            &mut out,
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Nothing to revoke: no token matches.\nRevoked t1, “Old? one” of Test admin.\n"
        );
    }
}
