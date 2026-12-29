//! The dashboard can take the one attachment of a reservation it made. The browser
//! speaks only the screen protocol. It never receives a device token or an agent socket.
use super::*;
use futures_util::{SinkExt, StreamExt};
use tether_hub_link::lease::{Feature, activity, screen::Options};
use tokio_tungstenite::tungstenite::Message;

#[derive(Clone)]
pub(super) struct Page {
    cookie: String,
    cancelled: CancellationToken,
}

pub(super) fn offered(shared: &Shared, target: &Target) -> bool {
    target.summary["kind"] == "emulator"
        && target.summary["platform"]
            .as_str()
            .is_some_and(|p| p.eq_ignore_ascii_case("android"))
        && target.summary["capabilities"]
            .as_array()
            .is_some_and(|list| list.iter().any(|c| c == "screen"))
        && shared.is_without_a_mac(&target.host)
}

pub(in crate::http) fn page_screen(
    shared: &Shared,
    mut request: Request<Incoming>,
) -> Response<Body> {
    let headers = request.headers();
    let Some(cookie) = crate::http::session_cookie(shared, headers) else {
        return crate::http::not_member(shared);
    };
    if !crate::http::same_origin(shared, headers) || headers.contains_key(header::AUTHORIZATION) {
        return error(
            shared,
            StatusCode::FORBIDDEN,
            "Open the screen on the signed-in dashboard.",
        );
    }
    let Some(member) = shared.member(&cookie) else {
        return crate::http::not_member(shared);
    };
    let Some(accept) = websocket_accept(headers) else {
        return error(
            shared,
            StatusCode::UPGRADE_REQUIRED,
            "Expected a WebSocket.",
        );
    };
    let Some((id, token_id)) = request
        .uri()
        .path()
        .strip_prefix("/api/account/bookings/")
        .and_then(|rest| rest.strip_suffix("/screen"))
        .and_then(|rest| rest.split_once('/'))
    else {
        return no_such_booking(shared);
    };
    let Some(token) = shared
        .own_tokens(&member.key)
        .into_iter()
        .find(|t| t.id == token_id)
    else {
        return no_such_booking(shared);
    };
    let mut entries = shared
        .bookings
        .live
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(entry) = entries.get_mut(&(token.hash, id.to_owned())) else {
        return no_such_booking(shared);
    };
    let refused = || {
        error(
            shared,
            StatusCode::CONFLICT,
            "The reserved emulator is no longer available.",
        )
    };
    if !entry.browser
        || entry.status != "reserved"
        || entry.handover.is_some()
        || entry.over().is_some()
        || entry.principal != member.id
        || !entry.names().is_some_and(|(session, revision)| {
            request.uri().query()
                == Some(format!("sessionId={session}&revision={revision}").as_str())
        })
    {
        return refused();
    }
    request.extensions_mut().insert(Page {
        cookie,
        cancelled: member.cancel,
    });
    let Some(attach) = entry.attach.take() else {
        return refused();
    };
    if attach.send(request).is_err() {
        return refused();
    }
    entry.status = "attaching";
    entry.note(shared);
    switching(accept)
}

/// Neither kind of client can send commands before the worker grants the device.
/// A transport ping during a slow start does not abandon the reservation.
pub(super) async fn left(socket: &mut WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>) {
    while let Some(Ok(Message::Ping(_) | Message::Pong(_))) = socket.next().await {}
}

/// Keep the agent circuit for the lifetime of the screen. Only the worker can grant the hold.
pub(super) async fn show(
    shared: &Shared,
    page: Page,
    m: &Measurements,
    lease: &crate::fleet::AgentLease<'_>,
    mut client: WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>,
    mut host: Circuit,
) {
    let Some(target) = lease.channel_target() else {
        return;
    };
    let current = || {
        !page.cancelled.is_cancelled()
            && !m.stop.is_cancelled()
            && !lease.expired()
            && shared.member(&page.cookie).is_some_and(|member| {
                shared
                    .own_tokens(&member.key)
                    .iter()
                    .any(|t| t.hash == m.key.0)
            })
            && shared.allows_device_agent(&m.key.0)
            && shared.lease_current(&target)
            && shared.is_without_a_mac(&target.host)
            && shared
                .lease_allowed(&target, true)
                .contains(&Feature::Screen)
    };
    let activity = activity::Activity::default();
    let open = async {
        let reply =
            agent::with_deadline(Duration::from_secs(15), receive(&mut host, MAX_REQUEST)).await;
        let failure = |message: &str| Err(message.to_owned());
        if !current() {
            return failure("This booking is no longer available.");
        }
        match reply {
            Ok(Ok(Reply::Ready)) => {}
            Ok(Ok(Reply::Failed { message })) => return Err(message),
            _ => return failure("The worker did not grant this booking."),
        }
        let _ = m.grant.set(("ready", m.elapsed()));
        // A reserved worker may have created its emulator without starting it.
        // Use the same idempotent request, admission and approvals as the CLI.
        let boot = agent::Request {
            tool: "boot_device".into(),
            arguments: Default::default(),
        };
        let limit = boot.host_reply_limit(lease.longest_start().unwrap_or(START_SECONDS));
        let start = Instant::now();
        let result = agent::with_deadline(limit, async {
            send(
                &mut outbound::Writer::new(&mut host, current),
                &boot,
                MAX_REQUEST,
            )
            .await?;
            receive(&mut host, MAX_REPLY).await
        })
        .await;
        if !current() {
            return failure("This booking is no longer available.");
        }
        match result {
            Ok(Ok(Reply::Done { .. })) => {}
            Ok(Ok(Reply::Failed { message })) => return Err(message),
            Err(_) => return failure("The worker timed out starting the emulator."),
            _ => return failure("The worker could not start the emulator."),
        }
        let _ = m.boot_reply.set(start.elapsed().as_millis() as u64);
        let _ = m.boot_done.set(());
        let options = Options { jpeg_fps: Some(15) };
        shared
            .open_lease_screen(&target, options, page.cancelled.child_token())
            .await
            .map_err(|_| "The emulator screen is not available.".to_owned())
    };
    let socket = tokio::select! {
        biased;
        () = page.cancelled.cancelled() => return,
        () = left(&mut client) => return,
        result = open => result,
    };
    let socket = match socket {
        Ok(socket) if current() => socket,
        Err(message) if current() => {
            // The same failure the worker gives the holder on the attach socket. Bound
            // the last message and never forward a successful tool's output.
            let text: String = message.chars().take(1024).collect();
            let end = json!({"type":"ended", "code":"action_failed", "message":text});
            let _ = tokio::time::timeout(
                Duration::from_secs(1),
                client.send(Message::text(end.to_string())),
            )
            .await;
            return;
        }
        _ => return,
    };
    let _permit = socket.permit;
    let mac = WsByteStream::new(socket.socket).heeding(activity.clone());
    let over = async {
        let idle = Duration::from_secs(shared.limits().lease_idle);
        let mut deadline = Instant::now() + idle;
        let revoked = async {
            while current() {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        };
        tokio::select! {
            _ = activity::until(&mut deadline, idle, Some(&activity), host.read_u8()) => {},
            () = page.cancelled.cancelled() => {},
            () = m.stop.cancelled() => {},
            () = revoked => {},
        }
    };
    screen::pass(client, mac, over).await;
}
