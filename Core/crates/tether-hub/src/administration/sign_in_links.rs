//! Which people sign in through the proxy in front of the hub, for the fleet page: the same
//! links as `tether hub sign-in-proxy list|link|unlink`. A link is a way into an account, so an
//! administrator gives one to others only: to their own account they link with their password,
//! on the page's account settings.

use std::io;
use std::sync::Arc;

use http::StatusCode;
use serde_json::{Value, json};
use tether_hub_link::refusal::Code;

use super::editing::{changed, changed_meanwhile, changing, sent_version, version_of};
use super::{Answer, By, coded, not_saved, ok, only_fields, refusal, text_field, unreadable};
use crate::accounts::sign_in_proxy::{Changed, link_if, role_name, unlink_if};
use crate::accounts::{Error, Team};
use crate::fleet::Shared;
use crate::journal::Detail;
use crate::sign_in_proxy::command::write_list;
use crate::sign_in_proxy::config;

/// Why nothing was linked or unlinked.
enum Refused {
    Not(Answer),
    Team(Error),
}

impl From<Error> for Refused {
    fn from(error: Error) -> Self {
        Self::Team(error)
    }
}

impl From<io::Error> for Refused {
    fn from(error: io::Error) -> Self {
        Self::Team(error.into())
    }
}

impl From<Refused> for Answer {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Not(answer) => answer,
            Refused::Team(Error::Store(error)) => not_saved(&error),
            Refused::Team(error) => refusal(StatusCode::BAD_REQUEST, &error.to_string()),
        }
    }
}

pub(super) fn read(shared: &Shared, text: bool) -> Answer {
    let team = shared.fleet().team;
    ok(view(shared, &team), text, |_, out| write_list(&team, out))
}

fn view(shared: &Shared, team: &Team) -> Value {
    let links: Vec<Value> = (team.sign_in_links().into_iter())
        .map(|(email, role, issuer, subject, linked)| {
            json!({
                "email": email, "role": role_name(role), "issuer": issuer, "subject": subject,
                "linked": linked,
            })
        })
        .collect();
    let (removed, full) = team.removed_people();
    // Whom a link would be for: without the proxy's settings there is none to make.
    let issuer = config::read(shared.state.path()).ok().flatten();
    json!({
        "version": links_version(team), "links": links,
        "issuer": issuer.map(|rules| rules.issuer),
        "removed_people": removed, "removed_people_full": full,
    })
}

/// The accounts share their file with much else, so the version is that of the links alone.
fn links_version(team: &Team) -> String {
    version_of(
        "sign-in-links",
        format!("{:?}", team.sign_in_links()).as_bytes(),
    )
}

/// Whether `by` may change the sign-ins of person `id`, asked with the accounts as the file has
/// them and its lock held.
fn may(shared: &Shared, by: &By, sent: &str, team: &Team, id: &str) -> Result<(), Answer> {
    by.may_widen(shared, team)?;
    if links_version(team) != sent {
        return Err(changed_meanwhile(view(shared, team)));
    }
    if let By::Person(member) = by
        && team.actor(&member.key).is_some_and(|actor| actor.id == id)
    {
        return Err(refusal(
            StatusCode::CONFLICT,
            "This is your own account. Link or unlink your sign-in under Settings, with your password.",
        ));
    }
    if team.last_with_password_only(id) {
        return Err(refusal(
            StatusCode::CONFLICT,
            "This is the last administrator who signs in without the proxy. Somebody must get in when the proxy does not answer.",
        ));
    }
    Ok(())
}

pub(super) async fn link(shared: &Arc<Shared>, by: &By, body: Value, text: bool) -> Answer {
    changing(shared, by, move |shared, by| {
        only_fields(&body, &["version", "email", "subject"])?;
        let sent = sent_version(&body)?;
        let (Some(email), Some(subject)) =
            (text_field(&body, "email")?, text_field(&body, "subject")?)
        else {
            return Err(unreadable());
        };
        let Ok(Some(rules)) = config::read(shared.state.path()) else {
            // What is wrong with the file is said where it can be repaired.
            return Err(coded(
                StatusCode::CONFLICT,
                Code::LocalOnly,
                "This hub has no sign-in proxy that works. Set it up on the hub's computer first.",
            ));
        };
        let done = link_if(&shared.state, email, &rules.issuer, subject, |team, id| {
            may(shared, by, &sent, team, id).map_err(Refused::Not)
        })
        .map_err(Answer::from)?;
        finish(shared, by, "sign-in-link", &done);
        Ok(read(shared, text))
    })
    .await
}

pub(super) async fn unlink(shared: &Arc<Shared>, by: &By, body: Value, text: bool) -> Answer {
    changing(shared, by, move |shared, by| {
        only_fields(&body, &["version", "email"])?;
        let sent = sent_version(&body)?;
        let email = text_field(&body, "email")?.ok_or_else(unreadable)?;
        let done = unlink_if(&shared.state, email, |team, id| {
            may(shared, by, &sent, team, id).map_err(Refused::Not)
        })
        .map_err(Answer::from)?;
        finish(shared, by, "sign-in-unlink", &done);
        shared.end_unlinked_sessions();
        Ok(read(shared, text))
    })
    .await
}

/// Takes the change into the running hub and records it, with the id of the person it concerns.
fn finish(shared: &Shared, by: &By, what: &str, done: &Changed) {
    shared.refresh();
    if done.sign_ins > 0 {
        changed(
            shared,
            by,
            what,
            vec![done.person.clone()],
            Detail::default(),
        );
    }
}
