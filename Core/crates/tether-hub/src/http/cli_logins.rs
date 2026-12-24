//! Signing in a command line through the browser: the two addresses the command line asks, and
//! the one the page uses to say yes or no. `accounts::cli_logins` keeps the pairings.

use tether_hub_link::cli_login::{INTERVAL, LIFETIME, PAGE};

use super::*;
use crate::accounts::cli_logins::{self, Asked, DAYS, Grant, Poll};
use crate::accounts::{Error, Role, Scope};
use crate::journal::{Detail, Event};

const OFF: &str = "This hub does not sign in command lines through the browser. Make a token in Settings on the fleet page instead.";
const UNKNOWN: &str = "No command line waits with this code. Check the letters, or start again: a code works once, for ten minutes.";
const UNREAD: &str = "Check the fields and try again.";

fn off(shared: &Shared) -> Option<Response<Body>> {
    let on = shared.limits().cli_logins && shared.fleet().has_accounts();
    (!on).then(|| error(shared, StatusCode::CONFLICT, OFF))
}

/// The fields of a request, none of which the hub does not know. A field it left out could be
/// a limit somebody meant.
async fn fields(request: Request<Incoming>, known: &[&str]) -> Option<serde_json::Value> {
    let body = read_json(request).await?;
    let all_known = (body.as_object()?.keys()).all(|key| known.contains(&key.as_str()));
    all_known.then_some(body)
}

/// Both of a command line's addresses. It has no cookie and no token, so a request that names
/// an origin comes from a page: another site's could only fill the table.
pub(super) async fn command_line(
    shared: &Arc<Shared>,
    request: Request<Incoming>,
    peer: &proxy::Peer<'_>,
) -> Response<Body> {
    if request.headers().contains_key(header::ORIGIN) && !same_origin(shared, request.headers()) {
        let (headers, path) = (request.headers(), request.uri().path());
        return refusals::origin(shared, headers, peer.sender(headers), path, false);
    }
    if let Some(refusal) = not_json(shared, &request) {
        return refusal;
    }
    shared.refresh();
    if request.uri().path() == tether_hub_link::cli_login::TOKEN {
        return token(shared, request).await;
    }
    let client = peer.client(request.headers());
    let address = (client != accounts::Client::Unknown)
        .then(|| peer.client_ip(request.headers()).to_canonical().to_string());
    let name = match fields(request, &["client"]).await {
        Some(body) => match &body["client"] {
            serde_json::Value::Null => Ok("Command line".to_owned()),
            serde_json::Value::String(name) => cli_logins::name(name),
            _ => Err(Error::Invalid(UNREAD)),
        },
        None => Err(Error::Invalid(UNREAD)),
    };
    let name = match name {
        Ok(name) => name,
        Err(failure) => return account_error(shared, failure),
    };
    if let Some(refusal) = off(shared) {
        return refusal;
    }
    let logins = &shared.sign_ins.cli_logins;
    match logins.start(name, address, client, crate::fleet::now()) {
        Ok(started) => json_response(
            shared,
            StatusCode::OK,
            json!({
                "device_code": started.device,
                "user_code": tether_hub_link::cli_login::shown(&started.user),
                "page": PAGE, "expires_in": LIFETIME, "interval": INTERVAL,
            }),
        ),
        Err(wait) => refuse(
            shared,
            StatusCode::TOO_MANY_REQUESTS,
            Code::TooManyRequests,
            "Too many command lines wait to be signed in. Try again later.",
            Some(u64::from(wait)),
        ),
    }
}

/// Answers a command line that asks whether somebody agreed. The token is made here and stands
/// in this answer only. When the answer is lost, so is the token: asking again cannot make a
/// second one, and the member sees it in Settings and can revoke it.
async fn token(shared: &Arc<Shared>, request: Request<Incoming>) -> Response<Body> {
    let body = fields(request, &["device_code"]).await;
    let Some(code) = body
        .as_ref()
        .and_then(|body| body["device_code"].as_str())
        .filter(|code| code.len() <= 128)
    else {
        return error(shared, StatusCode::BAD_REQUEST, UNREAD);
    };
    if let Some(refusal) = off(shared) {
        return refusal;
    }
    match shared.sign_ins.cli_logins.poll(code, crate::fleet::now()) {
        Poll::Waiting { interval, early } => json_response(
            shared,
            StatusCode::ACCEPTED,
            json!({"status": if early { "slow_down" } else { "pending" }, "interval": interval}),
        ),
        Poll::Denied => error(
            shared,
            StatusCode::FORBIDDEN,
            "The sign-in was refused on the fleet page.",
        ),
        Poll::Gone => error(
            shared,
            StatusCode::GONE,
            "This sign-in has ended or was used. Start it again.",
        ),
        Poll::Agreed(grant) => make(shared, grant).await,
    }
}

async fn make(shared: &Arc<Shared>, grant: Grant) -> Response<Body> {
    let writer = shared.clone();
    let done = tokio::task::spawn_blocking(move || {
        let ungranted = ungranted(&writer, grant.kind);
        let macs = (grant.pool.as_deref()).map(|pool| writer.macs_of_pool(pool));
        let made = writer.state.update(|fleet| {
            // Asked again of the accounts this changes: the member may be gone, have another
            // password or have another role since they agreed.
            let owner = fleet.team.actor(&grant.key).ok_or(Error::Refused(
                "The account that agreed to this sign-in changed since. Start it again.",
            ))?;
            let kind = cli_logins::allowed(owner.role, grant.kind)?;
            let (id, secret, expires) = fleet.team.add_token_for(
                &mut fleet.hosts,
                &owner.id,
                &grant.name,
                Some(grant.days),
                Scope::of_kind(kind).unwrap_or_default(),
            )?;
            let mut made = json!({
                "id": id, "token": secret, "kind": kind, "name": grant.name,
                "person": owner.name, "expires": expires, "ungranted": ungranted,
            });
            if let Some(pool) = &grant.pool {
                made["pool"] = json!({"name": pool, "macs": macs});
            }
            Ok::<_, Error>(made)
        })?;
        writer.notices.events.record_detail(
            Event::AccountCliLogin,
            None,
            Detail::default()
                .label(made["id"].as_str().unwrap_or_default())
                .actor(Some(&crate::secrets::member_id(&grant.key))),
        );
        writer.refresh();
        Ok::<_, Error>(made)
    })
    .await;
    match done {
        Ok(Ok(made)) => json_response(shared, StatusCode::OK, made),
        Ok(Err(failure)) => account_error(shared, failure),
        Err(_) => error(
            shared,
            StatusCode::INTERNAL_SERVER_ERROR,
            "The hub could not make the token.",
        ),
    }
}

/// Whether a token of this kind has to be named in `device-pools.json` before it gets a device.
fn ungranted(shared: &Shared, kind: &str) -> bool {
    kind == "device" && shared.has_device_pools()
}

/// The signed-in member behind a request of the page, with the key they are signed in with.
fn person(shared: &Shared, headers: &HeaderMap) -> Option<(String, crate::library::Actor)> {
    let member = member(shared, headers)?;
    let actor = shared.fleet().team.actor(&member.key)?;
    Some((member.key, actor))
}

/// What the page may offer. The pairings that wait are not listed: which one is theirs, a member
/// knows by its code.
pub(super) fn offered(shared: &Shared, headers: &HeaderMap) -> Response<Body> {
    let Some((_, actor)) = person(shared, headers) else {
        return not_member(shared);
    };
    let mut answer = json!({
        "enabled": shared.limits().cli_logins,
        "kinds": cli_logins::kinds(actor.role), "max_days": DAYS,
    });
    if actor.role == Role::Admin {
        answer["pools"] = json!(shared.pool_names());
    }
    json_response(shared, StatusCode::OK, answer)
}

/// A member looks at the request behind a user code, agrees to it or refuses it. The page's
/// origin was checked before this.
pub(super) async fn decide(
    shared: &Arc<Shared>,
    request: Request<Incoming>,
    peer: &proxy::Peer<'_>,
) -> Response<Body> {
    let Some((key, actor)) = person(shared, request.headers()) else {
        return not_member(shared);
    };
    if let Some(refusal) = not_json(shared, &request) {
        return refusal;
    }
    let client = peer.client(request.headers());
    let known = ["action", "user_code", "kind", "days", "name", "pool"];
    let Some(body) = fields(request, &known).await else {
        return error(shared, StatusCode::BAD_REQUEST, UNREAD);
    };
    let Some(code) = body["user_code"].as_str().filter(|code| code.len() <= 64) else {
        return error(shared, StatusCode::BAD_REQUEST, UNREAD);
    };
    if let Some(refusal) = off(shared) {
        return refusal;
    }
    let logins = &shared.sign_ins.cli_logins;
    let now = crate::fleet::now();
    let found = match body["action"].as_str() {
        Some("look") => logins.look(code, &actor.id, client, now),
        Some("deny") => logins.decide(code, &actor.id, client, now, None),
        Some("approve") => match grant(shared, key, actor.role, &body) {
            Ok(grant) => logins.decide(code, &actor.id, client, now, Some(grant)),
            Err(failure) => Err(failure),
        },
        _ => return error(shared, StatusCode::BAD_REQUEST, UNREAD),
    };
    match found {
        Ok(Some(asked)) => {
            let mut answer = described(&asked);
            if body["action"] == "approve" {
                let kind = body["kind"].as_str().unwrap_or_default();
                answer["ungranted"] = json!(ungranted(shared, kind));
            }
            json_response(shared, StatusCode::OK, answer)
        }
        Ok(None) => error(shared, StatusCode::NOT_FOUND, UNKNOWN),
        Err(failure) => account_error(shared, failure),
    }
}

fn described(asked: &Asked) -> serde_json::Value {
    json!({"client": asked.name, "address": asked.address, "asked": asked.asked,
        "expires": asked.expires})
}

/// What the member chose, held against what they may make in Settings.
fn grant(
    shared: &Shared,
    key: String,
    role: Role,
    body: &serde_json::Value,
) -> Result<Grant, Error> {
    let text = |name: &str| match &body[name] {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::String(text) => Ok(Some(text.as_str())),
        _ => Err(Error::Invalid(UNREAD)),
    };
    let kind = cli_logins::allowed(role, text("kind")?.unwrap_or_default())?;
    let days = (body["days"].as_u64())
        .and_then(|days| u32::try_from(days).ok())
        .filter(|days| (1..=DAYS).contains(days))
        .ok_or(Error::Invalid("Choose a lifetime of 1 to 365 days."))?;
    let name = cli_logins::name(text("name")?.unwrap_or("Command line"))?;
    let pool = text("pool")?;
    if let Some(pool) = pool {
        if role != Role::Admin {
            return Err(Error::Refused(
                "Only an administrator can choose a device pool.",
            ));
        }
        if kind != "device" {
            return Err(Error::Invalid("Only a device token goes into a pool."));
        }
        if shared.macs_of_pool(pool).is_empty() {
            return Err(Error::Invalid("There is no device pool like this."));
        }
    }
    Ok(Grant {
        key,
        kind,
        name,
        days,
        pool: pool.map(str::to_owned),
    })
}
