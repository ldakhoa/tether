use std::sync::Arc;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use http::{HeaderValue, Method, Response, StatusCode, header};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use hyper::body::Incoming;
use serde_json::{Value, json};
use tether_hub_link::agent::{
    MAX_REPLY, MAX_REQUEST, Reply, Request, UNSUPPORTED, receive, screenshot_mime, send,
};
use tether_reach::{Answer, Outcome, Query, Target as TouchTarget};
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::timeout;

use tether_hub_link::refusal::Code;

use super::super::{Body, NOT_JSON, Shared, full, other_type, secure};
use super::{Circuit, Target, revoked};
use crate::ConnectionPermit;
use crate::fleet::{AgentLease, CircuitError, KeptLease};
use crate::inspections::MacTurn;

/// A refusal: its status, why, and the sentence.
type Failure = (StatusCode, Code, &'static str);
type Payload = (&'static str, Vec<u8>);

#[cfg(test)]
mod tests;

const LOST: Failure = (
    StatusCode::BAD_GATEWAY,
    Code::BadGateway,
    "The device connection ended.",
);
const INVALID: Failure = (
    StatusCode::BAD_GATEWAY,
    Code::BadGateway,
    "Invalid device response.",
);
const DENIED: Failure = (
    StatusCode::FORBIDDEN,
    Code::TokenRevoked,
    "Device access ended.",
);
const OVERLOADED: Failure = (
    StatusCode::CONFLICT,
    Code::HostPressure,
    "The Mac is over its CPU or memory limit.",
);
const BUSY: Failure = (
    StatusCode::SERVICE_UNAVAILABLE,
    Code::HubBusy,
    "No inspection slot is available.",
);
const RELEASING: Failure = (
    StatusCode::SERVICE_UNAVAILABLE,
    Code::DeviceReleasing,
    "The device is still being let go after its last use.",
);
const TIMEOUT: Failure = (
    StatusCode::GATEWAY_TIMEOUT,
    Code::GatewayTimeout,
    "The device did not answer in time.",
);
const IN_USE: Failure = (
    StatusCode::CONFLICT,
    Code::DeviceBusy,
    "Choose a free, booted virtual device.",
);
const NOT_BOOTED: Failure = (
    StatusCode::CONFLICT,
    Code::NotBooted,
    "Choose a free, booted virtual device.",
);
const MIB: usize = 1024 * 1024;

enum Read {
    Screen(&'static str),
    Tree,
    Reach(Vec<TouchTarget>),
}

impl Read {
    fn parse(action: &str, query: Option<&str>) -> Result<Self, Failure> {
        match (action, query) {
            ("screenshot", None | Some("format=png")) => Ok(Self::Screen("png")),
            ("screenshot", Some("format=jpeg")) => Ok(Self::Screen("jpeg")),
            ("ui-tree", None) => Ok(Self::Tree),
            ("screenshot" | "ui-tree", _) => Err((
                StatusCode::BAD_REQUEST,
                Code::BadRequest,
                "Only screenshots accept format=png or format=jpeg.",
            )),
            _ => Err((
                StatusCode::NOT_FOUND,
                Code::NotFound,
                "No such device operation.",
            )),
        }
    }

    async fn reach(request: http::Request<Incoming>) -> Result<Self, Failure> {
        let invalid = (
            StatusCode::BAD_REQUEST,
            Code::BadRequest,
            "Provide 1 to 64 touch targets with a role, a label or identifier, and a frame.",
        );
        if request.uri().query().is_some() {
            return Err(invalid);
        }
        if other_type(&request) {
            return Err((
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                Code::UnsupportedMediaType,
                NOT_JSON,
            ));
        }
        let body = Limited::new(request.into_body(), tether_reach::BODY_LIMIT).collect();
        let bytes = timeout(Duration::from_secs(10), body)
            .await
            .map_err(|_| {
                (
                    StatusCode::REQUEST_TIMEOUT,
                    Code::RequestTimeout,
                    "The request body timed out.",
                )
            })?
            .map_err(|error| {
                if error.is::<LengthLimitError>() {
                    (
                        StatusCode::PAYLOAD_TOO_LARGE,
                        Code::TooLarge,
                        "The reach request exceeds 64 KiB.",
                    )
                } else {
                    invalid
                }
            })?
            .to_bytes();
        let query: Query = serde_json::from_slice(&bytes).map_err(|_| invalid)?;
        if !query.valid() {
            return Err(invalid);
        }
        Ok(Self::Reach(query.targets))
    }

    fn requests(&self) -> Result<Vec<Request>, Failure> {
        match self {
            Self::Screen(format) => Ok(vec![Request {
                tool: "screenshot".into(),
                arguments: serde_json::Map::from_iter([("format".into(), json!(format))]),
            }]),
            Self::Tree => Ok(vec![Request {
                tool: "query_ui_tree".into(),
                arguments: Default::default(),
            }]),
            Self::Reach(targets) => {
                let mut requests = Vec::new();
                let mut rest = targets.as_slice();
                while !rest.is_empty() {
                    let mut count = rest.len();
                    loop {
                        let request = Request {
                            tool: "query_ui_tree".into(),
                            arguments: serde_json::Map::from_iter([(
                                "reach".into(),
                                json!(&rest[..count]),
                            )]),
                        };
                        if serde_json::to_vec(&request).map_err(|_| INVALID)?.len() <= MAX_REQUEST {
                            requests.push(request);
                            rest = &rest[count..];
                            break;
                        }
                        count /= 2;
                        if count == 0 {
                            return Err((
                                StatusCode::PAYLOAD_TOO_LARGE,
                                Code::TooLarge,
                                "A touch target exceeds the device request limit.",
                            ));
                        }
                    }
                }
                Ok(requests)
            }
        }
    }

    fn payload(&self, reply: Reply) -> Result<Payload, Failure> {
        match (self, reply) {
            (Self::Screen(format), Reply::Image { mime, data }) => {
                if data.len() > (8 * MIB).div_ceil(3) * 4 {
                    return Err(INVALID);
                }
                let image = STANDARD.decode(data).map_err(|_| INVALID)?;
                let kind = screenshot_mime(&image).ok_or(INVALID)?;
                if image.len() > 8 * MIB || mime != kind || kind != format!("image/{format}") {
                    return Err(INVALID);
                }
                Ok((kind, image))
            }
            (Self::Tree, Reply::Done { text }) if text.len() <= 2 * MIB => {
                let tree: Value = serde_json::from_str(&text).map_err(|_| INVALID)?;
                if !["width", "height"].iter().all(|key| {
                    tree["screen"][key]
                        .as_f64()
                        .is_some_and(|value| value > 0.0)
                }) || !tree["elements"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().all(Value::is_object))
                {
                    return Err(INVALID);
                }
                Ok(("application/json", text.into_bytes()))
            }
            (_, Reply::Failed { .. }) => Err((
                StatusCode::BAD_GATEWAY,
                Code::BadGateway,
                "The Mac could not read the device.",
            )),
            _ => Err(INVALID),
        }
    }
}

fn reach_results(reply: Reply, count: usize) -> Result<Option<Vec<Outcome>>, Failure> {
    match reply {
        Reply::Failed { message } if message == UNSUPPORTED => Ok(None),
        Reply::Done { text } if text.len() <= tether_reach::BODY_LIMIT => {
            let answer: Answer = serde_json::from_str(&text).map_err(|_| INVALID)?;
            if answer.results.len() != count {
                return Ok(None);
            }
            if !answer.results.iter().all(Outcome::valid) {
                return Err(INVALID);
            }
            Ok(Some(answer.results))
        }
        _ => Err(INVALID),
    }
}

/// Where an inspection's session with its Mac is, for how it ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The device is connected and the circuit is quiet.
    Idle,
    /// A request is with the Mac.
    Asking,
    /// The hub has asked the Mac to let the device go.
    Closing,
    /// The session is over, or cannot be ended any better than by closing the circuit.
    Done,
}

/// A Mac's session with a device it has connected for an inspection. The inspection ends it with
/// the release exchange: the hub keeps the device from others until the Mac says it has let it go,
/// unless the circuit fails, the Mac answers with anything else or the device changes on the Mac.
/// Dropped before that (the inspection ran out of time, its client gave up, or it failed), it ends
/// the session in a task of its own, which keeps the device and the Mac's turn until it is done.
struct Connected<'l, 'a> {
    shared: &'l Arc<Shared>,
    lease: &'l AgentLease<'a>,
    turn: &'l MacTurn<'l>,
    host: Option<(Circuit, Option<ConnectionPermit>)>,
    phase: Phase,
}

impl Connected<'_, '_> {
    fn circuit(&mut self) -> &mut Circuit {
        &mut self
            .host
            .as_mut()
            .expect("the circuit is kept until dropped")
            .0
    }

    /// Sends `request` and returns the Mac's reply.
    async fn ask(&mut self, request: &Request) -> Result<Reply, Failure> {
        self.phase = Phase::Asking;
        self.turn.sent();
        let reply = async {
            send(self.circuit(), request, MAX_REQUEST).await?;
            receive(self.circuit(), MAX_REPLY).await
        }
        .await;
        // A circuit that failed cannot carry the release exchange any more.
        self.phase = if reply.is_ok() {
            Phase::Idle
        } else {
            Phase::Done
        };
        reply.map_err(|_| LOST)
    }

    /// Asks the Mac to let the device go, and waits until it has.
    async fn release(&mut self) -> Result<(), Failure> {
        if !self.lease.begin_release() {
            self.phase = Phase::Done;
            return Err(LOST);
        }
        self.phase = Phase::Closing;
        let released = async {
            send(self.circuit(), &disconnect(), MAX_REQUEST).await?;
            receive::<Reply>(self.circuit(), MAX_REQUEST).await
        }
        .await;
        self.phase = Phase::Done;
        match released {
            Ok(Reply::Released) => Ok(()),
            _ => Err(LOST),
        }
    }
}

impl Drop for Connected<'_, '_> {
    fn drop(&mut self) {
        let Some((circuit, permit)) = self.host.take() else {
            return;
        };
        // An exchange under way has already marked the device as being let go.
        if self.phase == Phase::Done
            || (self.phase != Phase::Closing && !self.lease.begin_release())
        {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let lease = self.lease.keep(self.shared.clone());
        let turn = self.turn.keep();
        runtime.spawn(end(circuit, permit, self.phase, lease, turn));
    }
}

fn disconnect() -> Request {
    Request {
        tool: "disconnect_device".into(),
        arguments: Default::default(),
    }
}

/// How long the hub keeps a device after closing a circuit with a request still on it. The Mac
/// cannot say when it has let the device go then (anything the hub sends ends the request and
/// the session at once), and nothing bounds how long it takes, so this is a guess: the five
/// seconds the Mac waits on the release exchange, far more than letting a device go takes. The
/// Mac refuses anyone else until it has, whatever the hub does.
const CLOSED_HOLD: Duration = Duration::from_secs(5);

/// Ends a session that its inspection left: with the release exchange if the circuit is quiet or
/// the exchange has begun, and otherwise by closing the circuit, which ends the Mac's request
/// and its hold. The device, and the Mac's turn that it counts against, are kept until then.
async fn end(
    mut circuit: Circuit,
    permit: Option<ConnectionPermit>,
    phase: Phase,
    lease: KeptLease,
    turn: Option<OwnedSemaphorePermit>,
) {
    // How long the hub waits for the Mac to say it has let the device go, which the
    // `inspection-release-wait` setting decides: the Mac gives itself five seconds to let it go
    // and five more to say so. A circuit with a request still on it is closed instead, and then
    // the guess below stands as it is.
    let limit = match phase {
        Phase::Idle | Phase::Closing => {
            Duration::from_secs(lease.shared.limits().inspection_release_wait)
        }
        Phase::Asking | Phase::Done => CLOSED_HOLD,
    };
    let ending = async {
        match phase {
            Phase::Idle => {
                if send(&mut circuit, &disconnect(), MAX_REQUEST).await.is_ok() {
                    let _ = receive::<Reply>(&mut circuit, MAX_REQUEST).await;
                }
            }
            Phase::Closing => {
                let _ = receive::<Reply>(&mut circuit, MAX_REQUEST).await;
            }
            Phase::Asking | Phase::Done => {
                drop(circuit);
                tokio::time::sleep(CLOSED_HOLD).await;
            }
        }
    };
    tokio::select! {
        biased;
        _ = lease.shared.shutdown.cancelled() => {}
        _ = lease.disconnected.cancelled() => {}
        _ = timeout(limit, ending) => {}
    }
    drop((permit, lease, turn));
}

async fn inspect<'l>(
    shared: &'l Arc<Shared>,
    hash: &str,
    lease: &'l AgentLease<'_>,
    turn: &'l MacTurn<'l>,
    operation: Read,
) -> Result<Payload, Failure> {
    let requests = operation.requests()?;
    let circuit = lease.open().await.map_err(|reason| match reason {
        CircuitError::Busy => BUSY,
        CircuitError::Unavailable => IN_USE,
        CircuitError::Overloaded => OVERLOADED,
        CircuitError::TimedOut => TIMEOUT,
        _ => LOST,
    })?;
    let mut host = Circuit::new(circuit.socket);
    match receive(&mut host, MAX_REQUEST).await.map_err(|_| LOST)? {
        Reply::Ready => {}
        Reply::Failed { .. } | Reply::Waiting { .. } => return Err(IN_USE),
        _ => return Err(INVALID),
    }
    // From here on the Mac has connected the device, and every way out ends that session.
    let mut host = Connected {
        shared,
        lease,
        turn,
        host: Some((host, circuit.permit)),
        phase: Phase::Idle,
    };
    turn.ready();
    if !shared.allows_device_agent(hash) {
        return Err(DENIED);
    }
    // The Mac has answered, so the inspection now waits for one of the hub's turns as well.
    let _admitted = turn.admit().await;
    let mut results = Vec::new();
    let mut response = Err(INVALID);
    for request in requests {
        if !shared.allows_device_agent(hash) {
            return Err(DENIED);
        }
        if lease.expired() {
            return Err(TIMEOUT);
        }
        let reply = host.ask(&request).await?;
        if let Read::Reach(targets) = &operation {
            let count = request.arguments["reach"].as_array().ok_or(INVALID)?.len();
            match reach_results(reply, count) {
                Ok(Some(batch)) => results.extend(batch),
                Ok(None) => {
                    results =
                        vec![
                            Outcome::unknown("This Mac did not provide matching touch checks.");
                            targets.len()
                        ];
                    break;
                }
                Err(reason) => {
                    response = Err(reason);
                    break;
                }
            }
        } else {
            response = operation.payload(reply);
        }
    }
    if lease.expired() {
        return Err(TIMEOUT);
    }
    host.release().await?;
    if let Read::Reach(targets) = operation
        && results.len() == targets.len()
    {
        return Ok((
            "application/json",
            serde_json::to_vec(&Answer { results }).map_err(|_| INVALID)?,
        ));
    }
    response
}

/// How long a client refused for want of an inspection turn should wait before asking again.
const BUSY_RETRY_AFTER: u64 = 2;

pub(super) async fn read(
    shared: &Arc<Shared>,
    hash: &str,
    target: &Target,
    action: String,
    request: http::Request<Incoming>,
) -> Response<Body> {
    let refuse = |(status, code, message): Failure| {
        let after = (status == StatusCode::SERVICE_UNAVAILABLE).then_some(BUSY_RETRY_AFTER);
        super::refuse(shared, status, code, message, after)
    };
    let parsed = if action == "reach" && request.method() == Method::POST {
        Read::reach(request).await
    } else {
        Read::parse(&action, request.uri().query())
    };
    let operation = match parsed {
        Ok(operation) => operation,
        Err(reason) => return refuse(reason),
    };
    // A device the hub keeps while its Mac lets it go, after an earlier inspection or at the end
    // of an agent's connection, is free again within seconds.
    if shared.agent_releasing(&target.host, &target.device) {
        return refuse(RELEASING);
    }
    if target.summary["state"] != "booted" {
        return refuse(NOT_BOOTED);
    }
    if target.summary["busy"] != false {
        return refuse(IN_USE);
    }
    // A turn of this device's Mac: Macs that have stopped answering keep one turn each and none
    // of the hub's.
    let Some(turn) = shared.inspections.try_take(&target.host) else {
        return refuse(BUSY);
    };
    let mut lease = match shared.reserve_inspection(&target.host, &target.device, &target.revision)
    {
        Ok(lease) => lease,
        Err(CircuitError::Overloaded) => return refuse(OVERLOADED),
        Err(CircuitError::Busy) => return refuse(IN_USE),
        Err(_) => return refuse(LOST),
    };
    let limit = match &operation {
        Read::Screen(_) => Duration::from_secs(10),
        Read::Tree => Duration::from_secs(15),
        Read::Reach(targets) => Duration::from_millis(15_000 + 300 * targets.len() as u64),
    };
    let limit = target.lease_limit.map_or(limit, |cap| cap.min(limit));
    let until = tokio::time::Instant::now() + limit;
    lease.expires_at = Some(until);
    let result = tokio::select! {
        biased;
        _ = shared.shutdown.cancelled() => Err(LOST),
        _ = lease.disconnected.cancelled() => Err(LOST),
        _ = revoked(shared, hash) => Err(DENIED),
        _ = tokio::time::sleep_until(until) => Err(TIMEOUT),
        answer = inspect(shared, hash, &lease, &turn, operation) => answer,
    };
    if !shared.allows_device_agent(hash) {
        turn.answered();
        return refuse(DENIED);
    }
    let result = if lease.expired() {
        Err(TIMEOUT)
    } else {
        result
    };
    match result {
        Ok((kind, bytes)) => {
            turn.succeeded();
            let mut response = Response::new(full(bytes));
            response
                .headers_mut()
                .insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
            secure(shared, response)
        }
        // The Mac said its device was ready, but no turn of the hub came free in time.
        Err(TIMEOUT) if turn.waiting() => {
            turn.timed_out();
            refuse(BUSY)
        }
        Err(TIMEOUT) => {
            turn.timed_out();
            refuse(TIMEOUT)
        }
        Err(LOST) => {
            // The hub stopping, or a change on the Mac's side (someone there taking the device, or
            // the device no longer booted) that the hub has heard of, is not the Mac failing to
            // answer. A failed circuit, a reply that cannot be read, or the Mac's connection going
            // is, and so is a circuit the Mac closes for a change before its report arrives.
            if shared.shutdown.is_cancelled()
                || (lease.disconnected.is_cancelled() && !lease.host_gone())
            {
                turn.answered();
            } else {
                turn.lost();
            }
            refuse(LOST)
        }
        Err(reason) => {
            turn.answered();
            refuse(reason)
        }
    }
}
