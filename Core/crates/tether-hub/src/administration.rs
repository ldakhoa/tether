//! What an administrator does at the hub without the fleet page: see and end holds, read the
//! settings, pause a Mac, give devices tags, remove a version from a pool, list and revoke tokens,
//! give a person another address. Signed in on the fleet page they also change what is kept on
//! the hub's own computer: its settings, alerts, launch defaults, pools, sign-in links and
//! invitations, and they add and update Macs.
//!
//! The same requests come from three sides ([`By`]): over the hub's local socket, from its own
//! user (`tether hub …`); over HTTPS with an administrator token (`tether-fleet admin …`); and
//! from an administrator signed in on the fleet page. [`Action`] names all of them, so one place
//! says what each side reaches, and a request that is not named is refused.
//!
//! Authority is asked for when a request arrives, again when its body has been read, and again
//! before each single thing it changes that takes time. Whoever stops being an administrator
//! while a request runs starts nothing more with it: what was already ended goes on to its end,
//! because a device must be cleaned up, and nothing else is.

use std::sync::Arc;

use http::{Method, StatusCode};
use serde_json::{Value, json};
use tether_hub_link::refusal::Code;

use crate::accounts::{Role, Team};
use crate::fleet::{Member, Shared};
use crate::journal::{Detail, Event};

mod access;
mod accounts;
mod alerts;
pub(crate) mod baselines;
pub mod command;
pub(crate) mod devices;
mod editing;
pub(crate) mod holds;
pub(crate) mod hosts;
pub(crate) mod joining;
mod launch_defaults;
mod pools;
mod settings;
mod sign_in_links;
pub(crate) mod status;
pub(crate) mod tokens;
mod updating;

pub(crate) use editing::Pace;

/// The answer to a request: its status and its JSON.
pub(crate) type Answer = (StatusCode, Value);

/// Names of holds and tokens take the most of a request.
pub(crate) const MAX_BODY: usize = 64 * 1024;

const REFUSED: &str = "Only administrators can do this.";

/// What an administrator token hears that asks for something its owner has to be there for.
const NOT_WITH_A_TOKEN: &str = "An administrator token cannot do this: it would widen what the token reaches. Sign in on the fleet page, or use the hub's own computer.";

/// Who asks.
#[derive(Clone)]
pub(crate) enum By {
    /// The hub's own user, over the local socket.
    Local,
    /// An administrator signed in on the fleet page.
    Person(Member),
    /// An administrator token, by the hash of its secret and its id.
    Token { hash: String, id: String },
}

impl By {
    /// Whether they may ask now.
    pub(crate) fn allowed(&self, shared: &Shared) -> bool {
        shared.refresh();
        self.stands(shared, &shared.fleet().team)
    }

    /// The same for accounts that were just read, such as those a change is about to be made to.
    fn stands(&self, shared: &Shared, team: &Team) -> bool {
        match self {
            Self::Local => true,
            Self::Person(member) => {
                !member.cancel.is_cancelled()
                    && team
                        .actor(&member.key)
                        .is_some_and(|actor| actor.role == Role::Admin)
            }
            Self::Token { hash, .. } => {
                shared.limits().admin_tokens && team.admin_token(hash).is_some()
            }
        }
    }

    /// Whether they are an administrator still, signed in or not: what they began goes on when
    /// they close the page, and not when somebody takes the role from them.
    pub(crate) fn administers(&self, shared: &Shared) -> bool {
        match self {
            Self::Person(member) => {
                shared.refresh();
                (shared.fleet().team.actor(&member.key))
                    .is_some_and(|actor| actor.role == Role::Admin)
            }
            _ => self.allowed(shared),
        }
    }

    /// Whether they may change now what the hub's own computer keeps ([`Action::widens`]).
    /// Accounts are the ones the change is about to be made beside.
    fn may_widen(&self, shared: &Shared, team: &Team) -> Result<(), Answer> {
        if !self.stands(shared, team) {
            return Err(refusal(StatusCode::FORBIDDEN, REFUSED));
        }
        match self {
            Self::Local => Ok(()),
            Self::Token { .. } => Err(refusal(StatusCode::FORBIDDEN, NOT_WITH_A_TOKEN)),
            Self::Person(_) if shared.limits().web_administration => Ok(()),
            Self::Person(_) => Err(coded(
                StatusCode::FORBIDDEN,
                Code::WebAdministrationOff,
                "This hub takes such changes on its own computer only: its setting web-administration is off.",
            )),
        }
    }

    /// The token's or the person's id, for the event history. None is the hub's own user.
    pub(crate) fn actor(&self) -> Option<&str> {
        match self {
            Self::Local => None,
            Self::Person(member) => Some(&member.id),
            Self::Token { id, .. } => Some(id),
        }
    }
}

/// Everything that can be asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Status,
    Settings,
    Holds,
    Release,
    /// How far a release is, by its id.
    Released(String),
    Hosts,
    Pools,
    /// Pauses the pool of a Mac for agents, or goes on with it.
    Drain {
        host: String,
        drain: bool,
    },
    /// The devices the hub knows, with their tags.
    Devices,
    /// The tags of one device.
    Tags(String),
    /// Gives one device its tags from the hub.
    Tag(String),
    Tokens,
    Revoke,
    /// Makes an administrator token.
    Create,
    /// The event history as it grows.
    Follow,
    /// The newest lines of the hub's own log.
    Logs,
    /// Gives a person another address, on the hub's own computer only.
    ChangeEmail,
    /// The versions disposable devices start from, with the Macs that have them.
    Baselines,
    /// Has the pool of a Mac remove one of them.
    RemoveBaseline(String),
    /// Changes settings in the hub's file.
    Set,
    /// Adds a Mac to the fleet.
    AddHost,
    /// Updates Tether on Macs, one after the other.
    UpdateHosts,
    /// How far an update is, by its id.
    HostUpdate(String),
    /// The invitations of a hub without accounts.
    Invites,
    AddInvite,
    RemoveInvite(String),
    /// Where the hub sends alerts.
    Alerts,
    SetAlert(String),
    RemoveAlert(String),
    TestAlert(String),
    /// What a launch of an app gets without asking.
    LaunchDefaults,
    SetLaunchDefaults(String),
    RemoveLaunchDefaults(String),
    /// Which tokens reach which Macs.
    DevicePools,
    SetDevicePools,
    /// Which people sign in through the proxy in front of the hub.
    SignInLinks,
    LinkSignIn,
    UnlinkSignIn,
    /// The hub's address, certificate and tunnel.
    Access,
}

impl Action {
    /// Reads what follows `admin/` in the address.
    pub(crate) fn parse(method: &Method, path: &str) -> Option<Self> {
        let parts: Vec<&str> = path.split('/').collect();
        Some(match (method, parts.as_slice()) {
            (&Method::GET, ["status"]) => Self::Status,
            (&Method::GET, ["settings"]) => Self::Settings,
            (&Method::GET, ["holds"]) => Self::Holds,
            (&Method::POST, ["holds", "release"]) => Self::Release,
            (&Method::GET, ["releases", id]) => Self::Released(decoded(id)),
            (&Method::GET, ["hosts"]) => Self::Hosts,
            (&Method::GET, ["pools"]) => Self::Pools,
            (&Method::POST, ["hosts", host, action @ ("drain" | "resume")]) => Self::Drain {
                host: decoded(host),
                drain: *action == "drain",
            },
            (&Method::GET, ["devices"]) => Self::Devices,
            (&Method::GET, ["devices", device, "tags"]) => Self::Tags(decoded(device)),
            (&Method::PUT, ["devices", device, "tags"]) => Self::Tag(decoded(device)),
            (&Method::GET, ["tokens"]) => Self::Tokens,
            (&Method::POST, ["tokens", "revoke"]) => Self::Revoke,
            (&Method::POST, ["tokens"]) => Self::Create,
            (&Method::GET, ["events", "stream"]) => Self::Follow,
            (&Method::GET, ["logs"]) => Self::Logs,
            (&Method::POST, ["accounts", "email"]) => Self::ChangeEmail,
            (&Method::GET, ["baselines"]) => Self::Baselines,
            (&Method::POST, ["hosts", host, "baselines", "remove"]) => {
                Self::RemoveBaseline(decoded(host))
            }
            (&Method::PATCH, ["settings"]) => Self::Set,
            (&Method::POST, ["hosts"]) => Self::AddHost,
            (&Method::POST, ["hosts", "update"]) => Self::UpdateHosts,
            (&Method::GET, ["hosts", "updates", id]) => Self::HostUpdate(decoded(id)),
            (&Method::GET, ["invites"]) => Self::Invites,
            (&Method::POST, ["invites"]) => Self::AddInvite,
            (&Method::DELETE, ["invites", name]) => Self::RemoveInvite(decoded(name)),
            (&Method::GET, ["alerts"]) => Self::Alerts,
            (&Method::PUT, ["alerts", name]) => Self::SetAlert(decoded(name)),
            (&Method::DELETE, ["alerts", name]) => Self::RemoveAlert(decoded(name)),
            (&Method::POST, ["alerts", name, "test"]) => Self::TestAlert(decoded(name)),
            (&Method::GET, ["launch-defaults"]) => Self::LaunchDefaults,
            (&Method::PUT, ["launch-defaults", app]) => Self::SetLaunchDefaults(decoded(app)),
            (&Method::DELETE, ["launch-defaults", app]) => Self::RemoveLaunchDefaults(decoded(app)),
            (&Method::GET, ["device-pools"]) => Self::DevicePools,
            (&Method::PUT, ["device-pools"]) => Self::SetDevicePools,
            (&Method::GET, ["sign-in-links"]) => Self::SignInLinks,
            (&Method::POST, ["sign-in-links"]) => Self::LinkSignIn,
            (&Method::DELETE, ["sign-in-links"]) => Self::UnlinkSignIn,
            (&Method::GET, ["access"]) => Self::Access,
            _ => return None,
        })
    }

    /// Whether an administrator token may ask for it. Every action is named, so that a new one
    /// has to be decided.
    pub(crate) fn for_token(&self) -> bool {
        match self {
            Self::Status
            | Self::Settings
            | Self::Holds
            | Self::Release
            | Self::Released(_)
            | Self::Hosts
            | Self::Pools
            | Self::Drain { .. }
            | Self::Devices
            | Self::Tags(_)
            | Self::Tag(_)
            | Self::Tokens
            | Self::Revoke
            | Self::Follow
            | Self::Logs
            | Self::Baselines
            | Self::RemoveBaseline(_) => true,
            // A token never makes another, which would outlive it.
            Self::Create => false,
            // Whoever sets an address receives its password resets.
            Self::ChangeEmail => false,
            // A token that got into the wrong hands must not widen its own reach, or see where
            // to try.
            Self::Set
            | Self::AddHost
            | Self::UpdateHosts
            | Self::HostUpdate(_)
            | Self::Invites
            | Self::AddInvite
            | Self::RemoveInvite(_)
            | Self::Alerts
            | Self::SetAlert(_)
            | Self::RemoveAlert(_)
            | Self::TestAlert(_)
            | Self::LaunchDefaults
            | Self::SetLaunchDefaults(_)
            | Self::RemoveLaunchDefaults(_)
            | Self::DevicePools
            | Self::SetDevicePools
            | Self::SignInLinks
            | Self::LinkSignIn
            | Self::UnlinkSignIn
            | Self::Access => false,
        }
    }

    /// Whether it changes what the hub's own computer keeps. The setting `web-administration`
    /// says whether the fleet page may.
    pub(crate) fn widens(&self) -> bool {
        matches!(
            self,
            Self::Set
                | Self::AddHost
                | Self::UpdateHosts
                | Self::AddInvite
                | Self::RemoveInvite(_)
                | Self::SetAlert(_)
                | Self::RemoveAlert(_)
                | Self::TestAlert(_)
                | Self::SetLaunchDefaults(_)
                | Self::RemoveLaunchDefaults(_)
                | Self::SetDevicePools
                | Self::LinkSignIn
                | Self::UnlinkSignIn
        )
    }

    /// Whether it exists only on the hub's own computer. Over HTTP it is answered like an address
    /// the hub does not have.
    pub(crate) fn only_here(&self) -> bool {
        matches!(self, Self::ChangeEmail)
    }

    /// The word for it in the event history.
    fn word(&self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Settings => "settings",
            Self::Holds => "holds",
            Self::Release => "release",
            Self::Released(_) => "release-progress",
            Self::Hosts => "hosts",
            Self::Pools => "pools",
            Self::Drain { drain: true, .. } => "drain",
            Self::Drain { drain: false, .. } => "resume",
            Self::Devices => "devices",
            Self::Tags(_) => "device-tags",
            Self::Tag(_) => "device-tag",
            Self::Tokens => "tokens",
            Self::Revoke => "tokens-revoke",
            Self::Create => "token-create",
            Self::Follow => "events",
            Self::Logs => "logs",
            Self::ChangeEmail => "account-email",
            Self::Baselines => "baselines",
            Self::RemoveBaseline(_) => "baseline-remove",
            Self::Set => "settings-set",
            Self::AddHost => "host-add",
            Self::UpdateHosts => "hosts-update",
            Self::HostUpdate(_) => "hosts-update-progress",
            Self::Invites => "invites",
            Self::AddInvite => "invite-add",
            Self::RemoveInvite(_) => "invite-remove",
            Self::Alerts => "alerts",
            Self::SetAlert(_) => "alert-set",
            Self::RemoveAlert(_) => "alert-remove",
            Self::TestAlert(_) => "alert-test",
            Self::LaunchDefaults => "launch-defaults",
            Self::SetLaunchDefaults(_) => "launch-defaults-set",
            Self::RemoveLaunchDefaults(_) => "launch-defaults-remove",
            Self::DevicePools => "device-pools",
            Self::SetDevicePools => "device-pools-set",
            Self::SignInLinks => "sign-in-links",
            Self::LinkSignIn => "sign-in-link",
            Self::UnlinkSignIn => "sign-in-unlink",
            Self::Access => "access",
        }
    }

    /// Whether a body comes with it.
    pub(crate) fn takes_body(&self) -> bool {
        matches!(
            self,
            Self::Release
                | Self::Tag(_)
                | Self::Revoke
                | Self::Create
                | Self::ChangeEmail
                | Self::RemoveBaseline(_)
                | Self::Set
                | Self::AddHost
                | Self::UpdateHosts
                | Self::AddInvite
                | Self::SetAlert(_)
                | Self::RemoveAlert(_)
                | Self::SetLaunchDefaults(_)
                | Self::RemoveLaunchDefaults(_)
                | Self::SetDevicePools
                | Self::LinkSignIn
                | Self::UnlinkSignIn
        )
    }
}

/// One part of an address, with its escapes undone. What is no text stays as it came and then
/// names nothing.
fn decoded(part: &str) -> String {
    // A plus and an ampersand are themselves in a path; the decoder for forms gives them meaning.
    let part = part.replace('+', "%2B").replace('&', "%26");
    form_urlencoded::parse(format!("v={part}").as_bytes())
        .next()
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default()
}

/// Whether the answer is asked for with its text (`?format=text`). An error names what is wrong
/// with the query.
pub(crate) fn in_words(query: Option<&str>) -> Result<bool, Answer> {
    match query {
        None | Some("" | "format=json") => Ok(false),
        Some("format=text") => Ok(true),
        Some(_) => Err(refusal(
            StatusCode::BAD_REQUEST,
            "Check the query: only format=text or format=json go here.",
        )),
    }
}

/// Refuses `action` to whoever may not ask for it now. An administrator token's use is recorded.
pub(crate) fn admit(shared: &Shared, by: &By, action: &Action) -> Result<(), Answer> {
    if !by.allowed(shared) {
        return Err(refusal(StatusCode::FORBIDDEN, REFUSED));
    }
    if let By::Token { .. } = by {
        if !action.for_token() {
            return Err(refusal(StatusCode::FORBIDDEN, no_token(action)));
        }
        used(shared, by, action.word());
    }
    if action.widens() {
        by.may_widen(shared, &shared.fleet().team)?;
    }
    Ok(())
}

/// Why an administrator token may not ask for `action`.
fn no_token(action: &Action) -> &'static str {
    match action {
        Action::Create => {
            "An administrator token cannot make tokens. Sign in on the fleet page, or use the hub's own computer."
        }
        _ => NOT_WITH_A_TOKEN,
    }
}

/// Whether `word` names a use of an administrator token that changes nothing: what [`Action`]
/// only reads, and the usage history. The event history joins these for an hour; whatever is not
/// named here has rows of its own.
pub(crate) fn only_reads(word: &str) -> bool {
    matches!(
        word,
        "status"
            | "settings"
            | "holds"
            | "release-progress"
            | "hosts"
            | "pools"
            | "devices"
            | "device-tags"
            | "tokens"
            | "events"
            | "usage"
            | "logs"
            | "baselines"
            | "hosts-update-progress"
            | "invites"
            | "alerts"
            | "launch-defaults"
            | "device-pools"
            | "sign-in-links"
            | "access"
    )
}

/// Records the use of an administrator token, by its id and what it asked for.
pub(crate) fn used(shared: &Shared, by: &By, word: &str) {
    shared.notices.events.record_detail(
        Event::AdminTokenUsed,
        None,
        Detail::default().actor(by.actor()).reason(word),
    );
}

/// Does what was asked. `body` has been read since [`admit`], and may have taken its time.
pub(crate) async fn run(
    shared: &Arc<Shared>,
    by: &By,
    action: Action,
    text: bool,
    body: Option<Value>,
) -> Answer {
    if !by.allowed(shared) {
        return refusal(StatusCode::FORBIDDEN, REFUSED);
    }
    // Not even where [`admit`] was left out.
    if let By::Token { .. } = by
        && !action.for_token()
        && !action.only_here()
    {
        return refusal(StatusCode::FORBIDDEN, no_token(&action));
    }
    if action.widens()
        && let Err(refused) = by.may_widen(shared, &shared.fleet().team)
    {
        return refused;
    }
    let now = crate::fleet::now();
    if action.takes_body() && !body.as_ref().is_some_and(Value::is_object) {
        return unreadable();
    }
    let body = body.unwrap_or_default();
    match action {
        Action::Status => status::read(shared, text, now).await,
        Action::Settings => ok(settings::read(shared), text, |view, out| {
            crate::settings::write_view(view, out)
        }),
        Action::Holds => {
            let list = holds::list(shared);
            ok(list, text, |list, out| holds::write_list(list, now, out))
        }
        Action::Release => holds::release(shared, by, &body, text),
        Action::Released(id) => match shared.releases.view(&id) {
            Some(job) => ok(job, text, holds::write_release),
            None => refusal(
                StatusCode::NOT_FOUND,
                "The hub does not know this release. It forgets one after a few minutes, and all when it restarts; holds shows what is held now.",
            ),
        },
        Action::Hosts => ok(hosts::list(shared), text, |list, out| {
            hosts::write_hosts(list, now, out)
        }),
        Action::Pools => ok(hosts::pools(shared), text, hosts::write_pools),
        Action::Drain { host, drain } => hosts::drain(shared, by, &host, drain, text).await,
        Action::Devices => ok(devices::list(shared), text, devices::write_list),
        Action::Tags(device) => devices::read(shared, &device, text),
        Action::Tag(device) => devices::tag(shared, by, &device, &body, text).await,
        Action::Tokens => {
            let list = tokens::list(shared);
            ok(list, text, |list, out| tokens::write_list(list, now, out))
        }
        Action::Revoke => tokens::revoke(shared, by, &body, text).await,
        Action::Create => tokens::create(shared, by, &body, text).await,
        Action::ChangeEmail => accounts::change_email(shared, by, &body, text).await,
        Action::Baselines => ok(baselines::list(shared), text, baselines::write_list),
        Action::RemoveBaseline(host) => baselines::remove(shared, by, &host, &body, text).await,
        Action::Set => settings::set(shared, by, body, text).await,
        Action::AddHost => joining::add_host(shared, by, body, text).await,
        Action::UpdateHosts => updating::begin(shared, by, body, text).await,
        Action::HostUpdate(id) => updating::progress(shared, &id, text),
        Action::Invites => joining::invites(shared, text),
        Action::AddInvite => joining::add_invite(shared, by, body, text).await,
        Action::RemoveInvite(name) => joining::remove_invite(shared, by, name, text).await,
        Action::Alerts => alerts::read(shared, text),
        Action::SetAlert(name) => alerts::set(shared, by, name, body, text).await,
        Action::RemoveAlert(name) => alerts::remove(shared, by, name, body, text).await,
        Action::TestAlert(name) => alerts::test(shared, by, &name, text).await,
        Action::LaunchDefaults => launch_defaults::read(shared, text),
        Action::SetLaunchDefaults(app) => launch_defaults::set(shared, by, app, body, text).await,
        Action::RemoveLaunchDefaults(app) => {
            launch_defaults::remove(shared, by, app, body, text).await
        }
        Action::DevicePools => pools::read(shared, text),
        Action::SetDevicePools => pools::set(shared, by, body, text).await,
        Action::SignInLinks => sign_in_links::read(shared, text),
        Action::LinkSignIn => sign_in_links::link(shared, by, body, text).await,
        Action::UnlinkSignIn => sign_in_links::unlink(shared, by, body, text).await,
        Action::Access => access::read(shared, text).await,
        // Answered where they arrive over HTTP (`http::admin`): on the hub's own computer the
        // whole history and the whole log are at hand.
        Action::Follow | Action::Logs => refusal(StatusCode::NOT_FOUND, "Nothing here."),
    }
}

/// A successful answer; with `text`, also as `write` prints it.
fn ok(
    mut answer: Value,
    text: bool,
    write: impl FnOnce(&Value, &mut Vec<u8>) -> std::io::Result<()>,
) -> Answer {
    if text {
        let mut out = Vec::new();
        // Writing to memory does not fail.
        let _ = write(&answer, &mut out);
        answer["text"] = String::from_utf8_lossy(&out).into();
    }
    (StatusCode::OK, answer)
}

pub(crate) fn refusal(status: StatusCode, sentence: &str) -> Answer {
    (status, json!({"error": sentence}))
}

/// A refusal a program can tell from the others of its status.
fn coded(status: StatusCode, code: Code, sentence: &str) -> Answer {
    (status, json!({"error": sentence, "code": code.word()}))
}

pub(crate) fn unreadable() -> Answer {
    refusal(StatusCode::BAD_REQUEST, "Check the fields and try again.")
}

/// The hub could not write its files. The cause names them, so it goes to the hub's log only.
fn not_saved(cause: &dyn std::fmt::Display) -> Answer {
    crate::log_error(&format!(
        "could not save a change an administrator made: {cause}"
    ));
    refusal(
        StatusCode::INTERNAL_SERVER_ERROR,
        "The hub could not save the change. Look at its log.",
    )
}

/// The most matches a refusal names.
const NAMED: usize = 20;

/// Asks for `yes` before more than one thing is changed, saying how many and which.
fn unconfirmed(sentence: String, matches: Vec<String>) -> Answer {
    let more = matches.len().saturating_sub(NAMED);
    let named: Vec<String> = matches.into_iter().take(NAMED).collect();
    (
        StatusCode::CONFLICT,
        json!({
            "error": sentence, "code": Code::ConfirmationNeeded.word(),
            "matches": named, "more": more,
        }),
    )
}

/// A field that is text when it is there at all.
fn text_field<'a>(body: &'a Value, name: &str) -> Result<Option<&'a str>, Answer> {
    match &body[name] {
        Value::Null => Ok(None),
        Value::String(text) if !text.is_empty() => Ok(Some(text)),
        _ => Err(unreadable()),
    }
}

/// A field that is a list of ids when it is there at all.
fn ids_field<'a>(body: &'a Value, name: &str) -> Result<Option<Vec<&'a str>>, Answer> {
    match &body[name] {
        Value::Null => Ok(None),
        Value::Array(list) if !list.is_empty() => list
            .iter()
            .map(|id| id.as_str().ok_or_else(unreadable))
            .collect::<Result<_, _>>()
            .map(Some),
        _ => Err(unreadable()),
    }
}

/// Refuses a field this hub does not know: a choice that was left unread could end too much.
fn only_fields(body: &Value, names: &[&str]) -> Result<(), Answer> {
    let known = (body.as_object().into_iter().flatten()).all(|(name, _)| names.contains(&&**name));
    if known { Ok(()) } else { Err(unreadable()) }
}

#[cfg(test)]
mod tests;
