//! Who joins the fleet: a new Mac, and the invitations of a hub without accounts. The fleet page
//! and `tether hub host|invite …` go through [`crate::admin`] alike; what the commands print is
//! written here for both.

use std::io::{self, Write};
use std::sync::Arc;
use std::time::Duration;

use http::StatusCode;
use serde_json::{Value, json};

use super::editing::{changed, changing};
use super::{Answer, By, coded, not_saved, ok, only_fields, refusal, unreadable};
use crate::accounts::Team;
use crate::admin::{self, AdminError};
use crate::command::{grants, opened_origin};
use crate::fleet::Shared;
use crate::journal::Detail;
use crate::store::{Fleet, HostRecord, InviteRecord};
use tether_hub_link::mac_join::Link;
use tether_hub_link::refusal::Code;

/// How many Macs, or invitations, one administrator adds in an hour.
const AN_HOUR: usize = 10;
const HOUR: Duration = Duration::from_secs(60 * 60);

/// Why somebody or something was not added or removed.
enum Refused {
    /// Whoever asks may not do it any more.
    Not(Answer),
    Admin(AdminError),
}

impl From<AdminError> for Refused {
    fn from(error: AdminError) -> Self {
        Self::Admin(error)
    }
}

impl From<io::Error> for Refused {
    fn from(error: io::Error) -> Self {
        Self::Admin(error.into())
    }
}

impl From<Refused> for Answer {
    fn from(refused: Refused) -> Self {
        let error = match refused {
            Refused::Not(answer) => return answer,
            Refused::Admin(error) => error,
        };
        let status = match error {
            AdminError::Name => StatusCode::BAD_REQUEST,
            AdminError::Missing { .. } => StatusCode::NOT_FOUND,
            AdminError::Accounts | AdminError::Taken(_) | AdminError::Connected(_) => {
                StatusCode::CONFLICT
            }
            AdminError::Link => StatusCode::FORBIDDEN,
            AdminError::Io(error) => return not_saved(&error),
        };
        refusal(status, &error.to_string())
    }
}

/// Whether `by` may still do it, asked with the lock of the state folder held.
fn may<'a>(shared: &'a Shared, by: &'a By) -> impl FnOnce(&Team) -> Result<(), Refused> + 'a {
    |team| by.may_widen(shared, team).map_err(Refused::Not)
}

fn too_many(what: &str) -> Answer {
    coded(
        StatusCode::TOO_MANY_REQUESTS,
        Code::TooManyRequests,
        &format!("You added {AN_HOUR} {what} within an hour. Wait, or use the hub's own computer."),
    )
}

fn name_of(body: &Value) -> Result<String, Answer> {
    match super::text_field(body, "name")? {
        Some(name) => Ok(name.trim().to_owned()),
        None => Err(unreadable()),
    }
}

fn link(origin: &str, secret: &str) -> Link {
    Link {
        origin: origin.to_owned(),
        secret: secret.to_owned(),
    }
}

/// The command that joins a Mac to the hub opened at `origin` with a token in a file.
fn join_command(origin: &str) -> String {
    format!("tether serve --hub {origin} --hub-token-file <file>")
}

/// What `host add` prints: the only time the link and the token are shown.
pub(crate) fn write_host(
    record: &HostRecord,
    token: &str,
    secret: &str,
    origin: &str,
    out: &mut impl Write,
) -> io::Result<()> {
    writeln!(out, "Added the Mac “{}” as {}.", record.name, record.id)?;
    writeln!(out)?;
    writeln!(
        out,
        "Run this on that Mac, or paste it in the Tether app under Settings ▸ Remote ▸ Join Fleet. It works once, within an hour, and is shown only now:"
    )?;
    writeln!(out)?;
    let link = link(origin, secret);
    writeln!(out, "  {}", link.command())?;
    writeln!(out)?;
    writeln!(
        out,
        "On a Linux machine, or in Ubuntu on a Windows PC, run this instead:"
    )?;
    writeln!(out)?;
    writeln!(out, "  {}", link.linux_command())?;
    writeln!(out)?;
    writeln!(
        out,
        "For a script, or an older Tether app, use this token instead. It stops working once the link is used:"
    )?;
    writeln!(out)?;
    writeln!(out, "  {token}")?;
    writeln!(out)?;
    writeln!(
        out,
        "A script keeps it in a file only you can read (chmod 600) and runs:"
    )?;
    writeln!(out)?;
    writeln!(out, "  {}", join_command(origin))?;
    writeln!(out)?;
    writeln!(out, "{}", grants("that Mac"))
}

/// What `invite add` prints: the only time the link is shown.
pub(crate) fn write_invite(
    record: &InviteRecord,
    secret: &str,
    origin: &str,
    out: &mut impl Write,
) -> io::Result<()> {
    writeln!(out, "Added the invite “{}” as {}.", record.name, record.id)?;
    writeln!(out)?;
    writeln!(
        out,
        "Its join link, shown only this once. Anyone who opens it joins the fleet:"
    )?;
    writeln!(out)?;
    writeln!(out, "  {}", join_link(origin, secret))
}

fn join_link(origin: &str, secret: &str) -> String {
    format!("{origin}/join#{secret}")
}

/// What `invite remove` prints.
pub(crate) fn write_invite_removed(name: &str, out: &mut impl Write) -> io::Result<()> {
    writeln!(
        out,
        "Removed the invite “{name}”. Everyone who joined with it is signed out."
    )
}

/// What `invite list` prints. `add` is the command that adds one.
pub(crate) fn write_invites(fleet: &Fleet, add: &str, out: &mut impl Write) -> io::Result<()> {
    if fleet.invites.is_empty() {
        writeln!(out, "No invites. Add one with: {add}")?;
    }
    for invite in &fleet.invites {
        writeln!(out, "{}\t{}", invite.id, invite.name)?;
    }
    Ok(())
}

/// Adds a Mac and answers with its token, this once.
pub(super) async fn add_host(shared: &Arc<Shared>, by: &By, body: Value, text: bool) -> Answer {
    changing(shared, by, move |shared, by| {
        only_fields(&body, &["name", "confirm"])?;
        let name = name_of(&body)?;
        if super::text_field(&body, "confirm")?.map(str::trim) != Some(&name) {
            return Err(coded(
                StatusCode::CONFLICT,
                Code::ConfirmationNeeded,
                &format!(
                    "{} Send the same name as confirm to add it.",
                    grants("that Mac")
                ),
            ));
        }
        if !shared.pace.may(by, "host-add", AN_HOUR, HOUR) {
            return Err(too_many("Macs"));
        }
        let (record, token, secret) =
            admin::add_host_with_link_if(&shared.state, &name, may(shared, by))
                .map_err(Answer::from)?;
        shared.refresh();
        let origin = opened_origin(&shared.state);
        changed(
            shared,
            by,
            "host-add",
            Vec::new(),
            Detail::mac(&record.id, Some(&record.name)),
        );
        let link = link(&origin, &secret);
        let answer = json!({
            "host": {"id": record.id, "name": record.name},
            "token": token, "command": join_command(&origin), "grants": grants("that Mac"),
            "join": {
                "command": link.command(),
                "linux_command": link.linux_command(),
                "expires_in": tether_hub_link::mac_join::LIFETIME,
            },
        });
        Ok(ok(answer, text, |_, out| {
            write_host(&record, &token, &secret, &origin, out)
        }))
    })
    .await
}

/// The invitations, without their links: those are shown when they are made.
pub(super) fn invites(shared: &Shared, text: bool) -> Answer {
    let registry = shared.fleet();
    let list: Vec<Value> = (registry.invites.iter())
        .map(|invite| json!({"id": invite.id, "name": invite.name, "created": invite.created_at}))
        .collect();
    // With accounts, people are invited by address on the page's Settings.
    let answer = json!({"invites": list, "accounts": registry.has_accounts()});
    ok(answer, text, |_, out| {
        write_invites(&registry, "tether hub invite add <name>", out)
    })
}

/// Makes an invitation and answers with its link, this once.
pub(super) async fn add_invite(shared: &Arc<Shared>, by: &By, body: Value, text: bool) -> Answer {
    changing(shared, by, move |shared, by| {
        only_fields(&body, &["name"])?;
        let name = name_of(&body)?;
        if !shared.pace.may(by, "invite-add", AN_HOUR, HOUR) {
            return Err(too_many("invitations"));
        }
        let (record, secret) =
            admin::add_invite_if(&shared.state, &name, may(shared, by)).map_err(Answer::from)?;
        shared.refresh();
        let origin = opened_origin(&shared.state);
        changed(
            shared,
            by,
            "invite-add",
            vec![record.id.clone()],
            Detail::default(),
        );
        let answer = json!({
            "invite": {"id": record.id, "name": record.name},
            "link": join_link(&origin, &secret),
        });
        Ok(ok(answer, text, |_, out| {
            write_invite(&record, &secret, &origin, out)
        }))
    })
    .await
}

/// Removes an invitation, which signs everybody out who joined with it.
pub(super) async fn remove_invite(
    shared: &Arc<Shared>,
    by: &By,
    name: String,
    text: bool,
) -> Answer {
    changing(shared, by, move |shared, by| {
        let record =
            admin::remove_invite_if(&shared.state, &name, may(shared, by)).map_err(Answer::from)?;
        shared.refresh();
        changed(
            shared,
            by,
            "invite-remove",
            vec![record.id.clone()],
            Detail::default(),
        );
        let answer = json!({"removed": {"id": record.id, "name": record.name}});
        Ok(ok(answer, text, |_, out| {
            write_invite_removed(&record.name, out)
        }))
    })
    .await
}
