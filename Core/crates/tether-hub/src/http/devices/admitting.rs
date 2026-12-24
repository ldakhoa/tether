//! What a new claim goes through between the hub's fixed checks and its place in a queue: the
//! token's `max_held`, and the operator's admission program (see [`crate::admission_command`]).
//!
//! The program runs while no lock is held, so a slow one delays only the claims that wait for it.
//! Whatever it was told may have changed when it answers; the caller checks everything again.
use super::*;
use crate::admission_command::{Decision, Program, Stopped};
use crate::fleet::holders::{Full, Holding, NewClaim};
use crate::journal::{Detail, Event};
use serde_json::Map;
use std::borrow::Cow;
use tether_hub_link::metadata;

/// The most candidates the program is told about.
const MAX_CANDIDATES: usize = 16;

/// How a claim was made, as the program reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Booking,
    Connect,
    Any,
    Flow,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Self::Booking => "booking",
            Self::Connect => "connect",
            Self::Any => "any",
            Self::Flow => "flow",
        }
    }
}

/// A device the claim may get.
pub(super) struct Candidate<'a> {
    pub host: &'a str,
    pub device: &'a str,
    /// Its row in the list, or what is known of one whose Mac is away.
    pub summary: Cow<'a, Value>,
}

impl<'a> From<&'a Target> for Candidate<'a> {
    fn from(target: &'a Target) -> Self {
        Self {
            host: &target.host,
            device: &target.device,
            summary: Cow::Borrowed(&target.summary),
        }
    }
}

/// One claim, as the program is told about it.
pub(super) struct Question<'a> {
    pub request: &'a str,
    pub kind: Kind,
    pub run: Option<&'a str>,
    /// What the caller asked for besides the devices.
    pub requirements: Value,
    pub candidates: &'a [Candidate<'a>],
    /// The session of the device the claim gets if the program agrees; None while it may still
    /// be any of the candidates, or one that is not there yet.
    pub device: Option<&'a str>,
    pub metadata: Option<&'a Map<String, Value>>,
}

/// Why a claim does not go on.
pub(super) enum Stop {
    Denied(String),
    Failed,
    Busy,
    Stopping,
}

/// The one line the program reads. It names tokens, members, Macs and devices as the operator
/// does and holds no token, hash, address or anything of an app.
pub(super) fn input(shared: &Shared, hash: &str, question: &Question<'_>) -> Vec<u8> {
    let token = shared.device_token(hash);
    let label = token
        .as_deref()
        .and_then(|id| shared.fleet().team.token_owners().remove(id))
        // A name is free text; one that holds an email address is left out.
        .map(|(name, _)| name)
        .filter(|name| !name.contains('@'));
    let principal = shared.device_principal(hash).unwrap_or_default();
    let (of_token, of_member) = shared
        .holders
        .holding(token.as_deref().unwrap_or_default(), &principal);
    let waiting = shared.waiting_for(
        question
            .candidates
            .iter()
            .map(|target| (target.host, target.device)),
    );
    let candidates: Vec<Value> = question
        .candidates
        .iter()
        .take(MAX_CANDIDATES)
        .map(|target| {
            let row = &target.summary;
            json!({
                "session": row["sessionId"],
                "mac": row["host"],
                "platform": row["platform"],
                "model": row["model"],
                "tags": row["lab"]["tags"].as_array().cloned().unwrap_or_default(),
            })
        })
        .collect();
    let mut input = json!({
        "version": 1,
        "request": question.request,
        "kind": question.kind.word(),
        "token": {"id": token, "label": label},
        "requirements": question.requirements,
        "candidates": candidates,
        "device": question.device,
        "waiting": waiting,
        "holding": {"token": of_token, "member": of_member},
        "metadata": question.metadata.cloned().unwrap_or_default(),
    });
    if let Some(member) = shared.device_owner(hash) {
        input["member"] = member.into();
    }
    if let Some(run) = question.run {
        input["run"] = run.into();
    }
    let mut line = input.to_string().into_bytes();
    line.push(b'\n');
    line
}

/// Runs the program for a claim. The answer is its priority, or why it does not go on. A failure
/// is recorded with its reason for the operator, and the caller is told only that it failed.
pub(super) async fn decide(
    shared: &Shared,
    hash: &str,
    program: &Program,
    question: &Question<'_>,
) -> Result<i32, Stop> {
    let line = input(shared, hash, question);
    let limit = Duration::from_secs(shared.limits().admission_timeout);
    let account = shared.device_principal(hash).unwrap_or_default();
    let decision = shared
        .admission_runs
        .decide(&account, program, &line, limit, &shared.shutdown)
        .await;
    let (reason, stop) = match decision {
        Ok(Decision::Admit { priority }) => return Ok(priority),
        Ok(Decision::Deny(sentence)) => return Err(Stop::Denied(sentence)),
        Err(Stopped::Stopping) => return Err(Stop::Stopping),
        Err(Stopped::Busy) => ("busy", Stop::Busy),
        Err(Stopped::Failed(reason)) => (reason.word(), Stop::Failed),
    };
    let token = shared.device_token(hash);
    shared.notices.events.record_detail(
        Event::AdmissionFailed,
        None,
        Detail::default()
            .booking(question.request)
            .actor(token.as_deref())
            .reason(reason),
    );
    shared
        .operations
        .refused(token.as_deref(), "admission-failed");
    Err(stop)
}

/// The answer to a claim that does not go on. The operator's sentence is passed on as written.
pub(super) fn respond(shared: &Shared, stop: &Stop) -> Response<Body> {
    let (status, code, sentence) = match stop {
        Stop::Denied(sentence) => (
            StatusCode::FORBIDDEN,
            Code::AdmissionRefused,
            sentence.as_str(),
        ),
        Stop::Failed => (
            StatusCode::SERVICE_UNAVAILABLE,
            Code::AdmissionUnavailable,
            "This hub could not decide on the request. Try again, or ask its operator.",
        ),
        Stop::Busy => (
            StatusCode::SERVICE_UNAVAILABLE,
            Code::HubBusy,
            "Too many requests wait for this hub's decision. Try again shortly.",
        ),
        Stop::Stopping => (
            StatusCode::SERVICE_UNAVAILABLE,
            Code::HubStopping,
            "The hub is stopping. Try again shortly.",
        ),
    };
    refuse(shared, status, code, sentence, None)
}

/// The refusal of a token that holds and waits for as many devices as it may.
pub(super) fn holder_limit(shared: &Shared, full: Full) -> Response<Body> {
    let sentence = format!(
        "This token may hold and wait for {} at once. Release one, or use one it has.",
        if full.limit == 1 {
            "one device".to_owned()
        } else {
            format!("{} devices", full.limit)
        }
    );
    json_response(
        shared,
        StatusCode::TOO_MANY_REQUESTS,
        json!({
            "error": sentence, "code": Code::HolderLimit.word(),
            "limit": full.limit, "total": full.total, "held": full.held,
        }),
    )
}

/// The refusal of a device whose Mac also serves people while `agents-only-macs` is on.
pub(super) fn not_for_agents(shared: &Shared) -> Response<Body> {
    refuse(
        shared,
        StatusCode::CONFLICT,
        Code::MacNotForAgents,
        "This hub gives agents only devices on Macs that serve agents alone. List devices again and choose another.",
        None,
    )
}

/// A direct claim that may go on.
#[derive(Default)]
pub(super) struct Admitted {
    pub priority: i32,
    /// Counts the claim until its hold ends.
    pub holding: Option<Holding>,
    /// Whether the metadata the caller sent was used, for the answer.
    pub metadata: Option<&'static str>,
}

/// The metadata header of a direct claim; an error is the sentence for the caller.
fn sent(headers: &http::HeaderMap) -> Result<Option<Map<String, Value>>, &'static str> {
    let mut values = headers.get_all(metadata::HEADER).iter();
    match (values.next(), values.next()) {
        (None, _) => Ok(None),
        (Some(value), None) => metadata::from_header(value.as_bytes()).map(Some),
        _ => Err(metadata::RULE),
    }
}

/// Decides on a direct claim before its connection is accepted.
pub(super) async fn connect(
    shared: &Shared,
    hash: &str,
    headers: &http::HeaderMap,
    flexible: bool,
    requirements: Value,
    targets: &[Target],
) -> Result<Admitted, Response<Body>> {
    let metadata =
        sent(headers).map_err(|sentence| error(shared, StatusCode::BAD_REQUEST, sentence))?;
    let program = shared.admission_program();
    let told = metadata.as_ref().map(|_| match program {
        Some(_) => metadata::USED,
        None => metadata::IGNORED,
    });
    // An automatic queue may have lost every candidate: there is nothing to claim.
    if targets.is_empty() {
        return Ok(Admitted {
            metadata: told,
            ..Admitted::default()
        });
    }
    let (Some(token), Some(principal)) = (shared.device_token(hash), shared.device_principal(hash))
    else {
        return Err(not_allowed(shared, hash));
    };
    let limit = shared.max_held(&token);
    let full = |full| {
        shared.operations.refused(Some(&token), "holder-limit");
        holder_limit(shared, full)
    };
    shared.holders.check(&token, limit).map_err(full)?;
    let request = uuid::Uuid::new_v4().to_string();
    let mut priority = 0;
    if let Some(program) = program {
        let candidates: Vec<Candidate> = targets.iter().map(Candidate::from).collect();
        let kind = if headers
            .get(metadata::FLOW_HEADER)
            .is_some_and(|value| value == "1")
        {
            Kind::Flow
        } else if flexible {
            Kind::Any
        } else {
            Kind::Connect
        };
        let question = Question {
            request: &request,
            kind,
            run: None,
            requirements,
            candidates: &candidates,
            device: match targets {
                [only] => Some(only.session()),
                _ => None,
            },
            metadata: metadata.as_ref(),
        };
        priority = decide(shared, hash, &program, &question)
            .await
            .map_err(|stop| {
                if matches!(stop, Stop::Denied(_)) {
                    shared.operations.refused(Some(&token), "admission-denied");
                }
                respond(shared, &stop)
            })?;
        if !shared.allows_device_agent(hash) {
            return Err(not_allowed(shared, hash));
        }
    }
    let device = match targets {
        [only] => only.summary["name"].as_str().map(str::to_owned),
        _ => None,
    };
    let holding = shared
        .holders
        .claim(
            NewClaim {
                token: token.clone(),
                principal,
                id: request,
                device,
                run: None,
                booking: false,
                flow: headers
                    .get(metadata::FLOW_HEADER)
                    .is_some_and(|value| value == "1"),
                agent: (headers.get(agent_label::HEADER))
                    .and_then(|value| agent_label::from_header(value.as_bytes())),
            },
            limit,
        )
        .map_err(full)?;
    Ok(Admitted {
        priority,
        holding: Some(holding),
        metadata: told,
    })
}
