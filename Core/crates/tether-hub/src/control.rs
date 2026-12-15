//! The hub's side of a Mac's control channel.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tether_hub_link::protocol::{
    CLOSE_PROTOCOL_ERROR, CLOSE_UNSUPPORTED_PROTOCOL, DeviceSummary, FEATURE_ADMISSION,
    FEATURE_DEVICE_AGENT, FEATURE_DISCONNECT_GRACE, FEATURE_END_SESSION, FEATURE_LOAD,
    FEATURE_RUNTIMES, FEATURE_SESSIONS, FEATURE_TRANSFER_SESSION, HEARTBEAT_INTERVAL,
    HEARTBEAT_TIMEOUT, HostMessage, HubMessage, MAX_DEVICES, PROTOCOL_VERSION, truncate,
};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use crate::fleet::{CircuitSocket, HostFeatures, Shared};
use crate::log;
use crate::store::HostRecord;

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

fn close_frame(code: u16, reason: &str) -> Message {
    Message::Close(Some(CloseFrame {
        code: CloseCode::from(code),
        reason: reason.to_owned().into(),
    }))
}

/// Runs the control channel of Mac `record` until it ends.
pub async fn run(shared: Arc<Shared>, record: HostRecord, mut socket: CircuitSocket) {
    let hello = timeout(HELLO_TIMEOUT, async {
        loop {
            match socket.next().await {
                Some(Ok(Message::Text(text))) => {
                    return serde_json::from_str::<HostMessage>(&text).ok();
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => return None,
            }
        }
    })
    .await;
    let (tether_version, features, confirm) = match hello {
        Ok(Some(HostMessage::Hello {
            protocol,
            tether_version,
            features,
        })) => {
            if protocol != PROTOCOL_VERSION {
                let reason = format!(
                    "This hub speaks version {PROTOCOL_VERSION} of the link and the Mac version {protocol}; update the older one."
                );
                let _ = socket
                    .send(close_frame(CLOSE_UNSUPPORTED_PROTOCOL, &reason))
                    .await;
                return;
            }
            let mut version = tether_version;
            truncate(&mut version);
            // A Mac from before sessions lists nothing: the hub shows no session states for it.
            let lists = |name: &str| features.iter().any(|feature| feature == name);
            (
                version,
                HostFeatures {
                    disconnect_grace: lists(FEATURE_DISCONNECT_GRACE),
                    runtimes: lists(FEATURE_RUNTIMES),
                    rescan: lists(tether_hub_link::protocol::FEATURE_RESCAN),
                    sessions: lists(FEATURE_SESSIONS),
                    admission: lists(FEATURE_ADMISSION),
                    end_session: lists(FEATURE_END_SESSION),
                    transfer_session: lists(FEATURE_TRANSFER_SESSION),
                    manage_devices: lists(tether_hub_link::protocol::FEATURE_MANAGE_DEVICES),
                    device_agent: lists(FEATURE_DEVICE_AGENT),
                    agents_only: lists(tether_hub_link::protocol::FEATURE_AGENTS_ONLY),
                    single_use: lists(tether_hub_link::protocol::FEATURE_SINGLE_USE),
                },
                lists(tether_hub_link::protocol::FEATURE_CONFIRM_SESSIONS)
                    && lists(FEATURE_SESSIONS)
                    && !lists(tether_hub_link::protocol::FEATURE_AGENTS_ONLY)
                    && !lists(tether_hub_link::protocol::FEATURE_SINGLE_USE),
            )
        }
        _ => {
            let _ = socket
                .send(close_frame(CLOSE_PROTOCOL_ERROR, "Expected hello."))
                .await;
            return;
        }
    };

    let (sender, mut outgoing) = mpsc::channel::<HubMessage>(64);
    let cancel = shared.shutdown.child_token();
    let close = Arc::new(Mutex::new(None));
    let connection = shared.connect_host(
        &record,
        sender,
        tether_version,
        features,
        cancel.clone(),
        close.clone(),
    );
    log(&format!("Mac {} connected", record.id));
    let mut supported = vec![
        FEATURE_LOAD.to_owned(),
        FEATURE_SESSIONS.to_owned(),
        FEATURE_ADMISSION.to_owned(),
    ];
    if confirm {
        supported.push(tether_hub_link::protocol::FEATURE_CONFIRM_SESSIONS.to_owned());
    }
    if features.runtimes {
        supported.push(FEATURE_RUNTIMES.to_owned());
    }
    if features.rescan {
        supported.push(tether_hub_link::protocol::FEATURE_RESCAN.to_owned());
    }
    let updates_grace = features.sessions && features.disconnect_grace;
    let mut grace = shared.disconnect_grace.subscribe();
    if updates_grace {
        supported.push(FEATURE_DISCONNECT_GRACE.to_owned());
        grace.mark_changed();
    }
    let welcome = HubMessage::Welcome {
        protocol: PROTOCOL_VERSION,
        host_id: record.id.clone(),
        host_name: record.name.clone(),
        features: supported,
        session_grace_seconds: Some(shared.session_grace.as_secs()),
        // Always sent, so that a Mac tells "no limit" (0) from a hub that does not say (absent).
        load_limit_percent: Some(shared.load_limit.unwrap_or(0)),
        agent_devices: shared.agent_devices,
    };
    let (mut sink, mut stream) = socket.split();
    let mut ended = "closed the link";
    let members = shared.members_message();
    let welcomed = sink.send(text(&welcome)).await.is_ok()
        && (!features.sessions || sink.send(text(&members)).await.is_ok());
    if !welcomed {
        ended = "went away";
    } else {
        let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
        heartbeat.reset();
        let mut heard = Instant::now();
        loop {
            tokio::select! {
                () = cancel.cancelled() => {
                    let (code, reason) = close
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .clone()
                        .unwrap_or((1001, String::new()));
                    let _ = timeout(Duration::from_secs(2), sink.send(close_frame(code, &reason))).await;
                    ended = "was disconnected";
                    break;
                }
                Ok(()) = grace.changed(), if updates_grace => {
                    let seconds = (*grace.borrow_and_update()).unwrap_or(shared.session_grace.as_secs());
                    if sink.send(text(&HubMessage::DisconnectGrace { seconds })).await.is_err() {
                        ended = "went away";
                        break;
                    }
                }
                Some(message) = outgoing.recv() => {
                    let message = shared.outgoing_control(message);
                    if sink.send(text(&message)).await.is_err() {
                        ended = "went away";
                        break;
                    }
                }
                _ = heartbeat.tick() => {
                    if heard.elapsed() > HEARTBEAT_TIMEOUT {
                        ended = "stopped answering";
                        break;
                    }
                    if sink.send(Message::Ping(Default::default())).await.is_err() {
                        ended = "went away";
                        break;
                    }
                }
                incoming = stream.next() => {
                    heard = Instant::now();
                    match incoming {
                        Some(Ok(Message::Text(body))) => match serde_json::from_str::<HostMessage>(&body) {
                            Ok(message) => {
                                let report = confirm && matches!(message, HostMessage::Devices { .. });
                                handle(&shared, &record.id, connection, message);
                                if report {
                                    let Some(reply) = shared.confirmed_sessions(&record.id, connection) else { break };
                                    if sink.send(text(&reply)).await.is_err() { break }
                                }
                            },
                            Err(_) => {
                                let _ = sink.send(close_frame(CLOSE_PROTOCOL_ERROR, "Unreadable message.")).await;
                                ended = "sent an unreadable message";
                                break;
                            }
                        },
                        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                        Some(Ok(_)) => {}
                    }
                }
            }
        }
    }
    shared.disconnect_host(&record.id, connection);
    log(&format!("Mac {} {ended}", record.id));
}

fn text(message: &HubMessage) -> Message {
    Message::text(serde_json::to_string(message).expect("messages serialize"))
}

fn handle(shared: &Shared, id: &str, connection: u64, message: HostMessage) {
    match message {
        HostMessage::Runtimes { inventory } => shared.set_runtimes(id, connection, inventory),
        HostMessage::Devices { devices } => {
            let devices: Vec<DeviceSummary> = devices
                .into_iter()
                .take(MAX_DEVICES)
                .map(DeviceSummary::truncated)
                .collect();
            shared.set_devices(id, connection, devices);
        }
        HostMessage::PairingCode { request, code } => {
            let digits: String = code.chars().filter(char::is_ascii_digit).collect();
            let result = if (6..=9).contains(&digits.len()) && digits.len() == code.trim().len() {
                Ok(digits)
            } else {
                Err("The Mac sent a pairing code the page cannot use.".to_owned())
            };
            shared.answer_pairing(id, connection, request, result);
        }
        HostMessage::PairingFailed {
            request,
            mut reason,
        } => {
            truncate(&mut reason);
            shared.answer_pairing(id, connection, request, Err(reason));
        }
        HostMessage::Load(report) => shared.set_load(id, connection, report),
        HostMessage::SessionEndAnswer {
            request,
            ended,
            reason,
        } => {
            let result = if ended {
                Ok(())
            } else {
                let mut reason =
                    reason.unwrap_or_else(|| "The Mac did not end the session.".to_owned());
                truncate(&mut reason);
                Err(reason)
            };
            shared.answer_end(id, connection, request, result);
        }
        // A repeated hello, or a newer Mac's message this hub does not know: neither needs an
        // answer, and the link stays up.
        HostMessage::Hello { .. } | HostMessage::Unknown => {}
    }
}
