//! The hub's side of a Mac's control channel.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{Sink, SinkExt, StreamExt};
use tether_hub_link::protocol::{
    CLOSE_PROTOCOL_ERROR, CLOSE_TOKEN_REVOKED, CLOSE_UNSUPPORTED_PROTOCOL, FEATURE_ADMISSION,
    FEATURE_DEVICE_AGENT, FEATURE_DISCONNECT_GRACE, FEATURE_END_SESSION, FEATURE_LOAD,
    FEATURE_RUNTIMES, FEATURE_SESSIONS, FEATURE_TRANSFER_SESSION, HEARTBEAT_INTERVAL,
    HEARTBEAT_TIMEOUT, HostMessage, HubMessage, PROTOCOL_VERSION, truncate,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_util::sync::CancellationToken;

use crate::fleet::{HostFeatures, Shared};
use crate::store::HostRecord;

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// A peer can stop reading while the control loop is inside a send, so the
/// heartbeat and outer cancellation checks alone cannot retire it. On failure
/// drop the entire link: even a cancelled write may have sent part of a frame.
async fn send(
    sink: &mut (impl Sink<Message> + Unpin),
    cancel: &CancellationToken,
    frame: Message,
) -> bool {
    tokio::select! {
        biased;
        () = cancel.cancelled() => false,
        () = tokio::time::sleep(WRITE_TIMEOUT) => false,
        result = sink.send(frame) => result.is_ok(),
    }
}

fn close_frame(code: u16, reason: &str) -> Message {
    Message::Close(Some(CloseFrame {
        code: CloseCode::from(code),
        reason: reason.to_owned().into(),
    }))
}

/// Runs the control channel of Mac `record` until it ends.
pub async fn run(
    shared: Arc<Shared>,
    record: HostRecord,
    mut socket: WebSocketStream<impl AsyncRead + AsyncWrite + Unpin>,
) {
    let read_hello = async {
        loop {
            match socket.next().await {
                Some(Ok(Message::Text(text))) => {
                    return serde_json::from_str::<HostMessage>(&text).ok();
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => return None,
            }
        }
    };
    let hello = tokio::select! {
        biased;
        () = shared.shutdown.cancelled() => return,
        hello = timeout(HELLO_TIMEOUT, read_hello) => hello,
    };
    // Whether the Mac reports events: the hub then takes them, and says so in its welcome.
    let offered = |name: &str| {
        matches!(
            &hello,
            Ok(Some(HostMessage::Hello { features, .. }))
                if features.iter().any(|feature| feature == name)
        )
    };
    let reports_events = offered(tether_hub_link::protocol::FEATURE_EVENTS);
    let save_receipts = reports_events && offered(tether_hub_link::protocol::FEATURE_SAVE_RECEIPTS);
    let (tether_version, machine, features) = match hello {
        Ok(Some(HostMessage::Hello {
            protocol,
            tether_version,
            features,
            machine,
        })) => {
            if protocol != PROTOCOL_VERSION {
                let reason = format!(
                    "This hub speaks version {PROTOCOL_VERSION} of the link and the Mac version {protocol}; update the older one."
                );
                send(
                    &mut socket,
                    &shared.shutdown,
                    close_frame(CLOSE_UNSUPPORTED_PROTOCOL, &reason),
                )
                .await;
                return;
            }
            let mut version = tether_version;
            truncate(&mut version);
            // A Mac from before sessions lists nothing: the hub shows no session states for it.
            let lists = |name: &str| features.iter().any(|feature| feature == name);
            (
                version,
                machine,
                HostFeatures {
                    disconnect_grace: lists(FEATURE_DISCONNECT_GRACE),
                    runtimes: lists(FEATURE_RUNTIMES),
                    rescan: lists(tether_hub_link::protocol::FEATURE_RESCAN),
                    baselines: lists(tether_hub_link::protocol::FEATURE_BASELINES),
                    sessions: lists(FEATURE_SESSIONS),
                    confirm_sessions: lists(tether_hub_link::protocol::FEATURE_CONFIRM_SESSIONS),
                    unwanted_devices: lists(tether_hub_link::protocol::FEATURE_UNWANTED_DEVICES),
                    admission: lists(FEATURE_ADMISSION),
                    end_session: lists(FEATURE_END_SESSION),
                    transfer_session: lists(FEATURE_TRANSFER_SESSION),
                    manage_devices: lists(tether_hub_link::protocol::FEATURE_MANAGE_DEVICES),
                    device_agent: lists(FEATURE_DEVICE_AGENT),
                    app_control: lists(tether_hub_link::protocol::FEATURE_APP_CONTROL),
                    service_except: lists(tether_hub_link::protocol::FEATURE_SERVICE_EXCEPT),
                    android_tiers: lists(tether_hub_link::protocol::FEATURE_ANDROID_TIERS),
                    guest_tools: lists(tether_hub_link::protocol::FEATURE_GUEST_TOOLS),
                    flow_network: lists(tether_hub_link::protocol::FEATURE_FLOW_NETWORK),
                    restart_with_build: lists(
                        tether_hub_link::protocol::FEATURE_RESTART_WITH_BUILD,
                    ),
                    restart_settings: lists(tether_hub_link::protocol::FEATURE_RESTART_SETTINGS),
                    saves_baselines: lists(tether_hub_link::protocol::FEATURE_SAVE_BASELINE),
                    agents_only: lists(tether_hub_link::protocol::FEATURE_AGENTS_ONLY),
                    single_use: lists(tether_hub_link::protocol::FEATURE_SINGLE_USE),
                    lease_idle: lists(tether_hub_link::protocol::FEATURE_LEASE_IDLE),
                    keeps_nothing: lists(tether_hub_link::protocol::FEATURE_KEEP_NOTHING),
                    creates: lists(tether_hub_link::protocol::FEATURE_CREATE_DEVICE),
                    lease_files: lists(tether_hub_link::protocol::FEATURE_LEASE_FILES),
                    lease_ports: lists(tether_hub_link::protocol::FEATURE_LEASE_PORTS),
                    lease_port_list: lists(tether_hub_link::protocol::FEATURE_LEASE_PORT_LIST),
                    lease_metro: lists(tether_hub_link::protocol::FEATURE_LEASE_METRO),
                    lease_adb: lists(tether_hub_link::protocol::FEATURE_LEASE_ADB),
                    lease_commands: lists(tether_hub_link::protocol::FEATURE_LEASE_COMMANDS),
                    lease_screen: lists(tether_hub_link::protocol::FEATURE_LEASE_SCREEN),
                    lease_egress: lists(tether_hub_link::protocol::FEATURE_LEASE_EGRESS),
                    lab_devices: lists(tether_hub_link::lab::FEATURE_LAB_DEVICES),
                    lab_builds: lists(tether_hub_link::lab::FEATURE_LAB_BUILDS),
                    components: lists(tether_hub_link::protocol::FEATURE_COMPONENTS),
                    updates: lists(tether_hub_link::protocol::FEATURE_UPDATES),
                    updating: lists(tether_hub_link::protocol::FEATURE_UPDATING),
                    tiers: tether_hub_link::mac::Tiers::from_features(lists),
                    watching_off: lists(tether_hub_link::mac::FEATURE_WATCHING_OFF),
                    system: tether_hub_link::system::HostSystem::from_features(lists),
                    screen_previews: lists(tether_hub_link::protocol::FEATURE_SCREEN_PREVIEWS),
                    events: lists(tether_hub_link::protocol::FEATURE_EVENTS),
                    traits: lists(tether_hub_link::device_traits::FEATURE_DEVICE_TRAITS),
                },
            )
        }
        _ => {
            send(
                &mut socket,
                &shared.shutdown,
                close_frame(CLOSE_PROTOCOL_ERROR, "Expected hello."),
            )
            .await;
            return;
        }
    };

    let (sender, mut outgoing) = mpsc::channel::<HubMessage>(64);
    let cancel = shared.shutdown.child_token();
    let close = Arc::new(Mutex::new(None));
    // Events a Mac kept while it was away keep their time, back to when the hub last saw it.
    let previous_end = shared.history.last_seen().get(&record.id).copied();
    let Some(connection) = shared.connect_host(
        &record,
        sender,
        tether_version,
        features,
        cancel.clone(),
        close.clone(),
    ) else {
        crate::log_open(
            crate::LogLevel::Info,
            &format!(
                "Mac {} was removed or given a new token before it said hello; refused it",
                record.id
            ),
        );
        shared.notices.events.record_detail(
            crate::journal::Event::Refused,
            None,
            crate::journal::Detail::mac(&record.id, None).reason("removed"),
        );
        send(
            &mut socket,
            &shared.shutdown,
            close_frame(CLOSE_TOKEN_REVOKED, crate::fleet::MAC_TOKEN_REFUSED),
        )
        .await;
        return;
    };
    shared.set_machine(&record.id, connection, machine);
    crate::log_open(
        crate::LogLevel::Info,
        &format!("Mac {} connected", record.id),
    );
    let mut supported = vec![
        FEATURE_LOAD.to_owned(),
        FEATURE_SESSIONS.to_owned(),
        FEATURE_ADMISSION.to_owned(),
    ];
    let confirm = features.confirm_sessions
        && features.sessions
        && !features.agents_only
        && !features.single_use;
    if confirm {
        supported.push(tether_hub_link::protocol::FEATURE_CONFIRM_SESSIONS.to_owned());
    }
    if features.runtimes {
        supported.push(FEATURE_RUNTIMES.to_owned());
    }
    if features.rescan {
        supported.push(tether_hub_link::protocol::FEATURE_RESCAN.to_owned());
    }
    if features.baselines {
        supported.push(tether_hub_link::protocol::FEATURE_BASELINES.to_owned());
    }
    if features.creates {
        supported.push(tether_hub_link::protocol::FEATURE_CREATE_DEVICE.to_owned());
    }
    if reports_events {
        supported.push(tether_hub_link::protocol::FEATURE_EVENTS.to_owned());
        if save_receipts {
            supported.push(tether_hub_link::protocol::FEATURE_SAVE_RECEIPTS.to_owned());
        }
    }
    if crate::fleet::lab_devices(&features) {
        supported.push(tether_hub_link::lab::FEATURE_LAB_DEVICES.to_owned());
    }
    if features.components {
        supported.push(tether_hub_link::protocol::FEATURE_COMPONENTS.to_owned());
    }
    if features.updates {
        supported.push(tether_hub_link::protocol::FEATURE_UPDATES.to_owned());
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
    let welcomed = send(&mut sink, &cancel, text(&welcome)).await
        && (!features.sessions || send(&mut sink, &cancel, text(&members)).await);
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
                    if !send(&mut sink, &cancel, text(&HubMessage::DisconnectGrace { seconds })).await {
                        ended = "went away";
                        break;
                    }
                }
                Some(message) = outgoing.recv() => {
                    if !shared.control_current(&record.id, connection, &message) {
                        continue;
                    }
                    let message = shared.outgoing_control(message);
                    if !send(&mut sink, &cancel, text(&message)).await {
                        ended = "went away";
                        break;
                    }
                }
                _ = heartbeat.tick() => {
                    if heard.elapsed() > HEARTBEAT_TIMEOUT {
                        ended = "stopped answering";
                        break;
                    }
                    if !send(&mut sink, &cancel, Message::Ping(Default::default())).await {
                        ended = "went away";
                        break;
                    }
                }
                incoming = stream.next() => {
                    heard = Instant::now();
                    match incoming {
                        Some(Ok(Message::Text(body))) => match serde_json::from_str::<HostMessage>(&body) {
                            // A Mac that did not say it reports events has none taken.
                            Ok(HostMessage::Events { events, dropped, receipt }) => {
                                if reports_events {
                                    let receipt = receipt.filter(|id| *id != 0 && save_receipts
                                        && events.iter().any(tether_hub_link::protocol::HostEvent::ends_save));
                                    // A worker with a receipt will retry on this connection or the
                                    // next. Do not report this batch twice if storage is busy.
                                    let saved = timeout(WRITE_TIMEOUT, crate::http::saves_ended(&shared, &events)).await;
                                    if receipt.is_some() && !matches!(saved, Ok(true)) {
                                        continue;
                                    }
                                    shared.note_warmed(&record.id, connection, &events);
                                    shared.operations.reports.receive(
                                        &shared.notices.events,
                                        &crate::operations::host_events::Sender {
                                            mac: &record.id,
                                            label: &record.name,
                                            connection,
                                            previous_end,
                                            worker: shared.worker_of(&record.id, connection),
                                        },
                                        shared.bookings.journal_reports(events),
                                        dropped,
                                        Instant::now(),
                                    );
                                    if let Some(receipt) = receipt
                                        && !send(&mut sink, &cancel, text(&HubMessage::SaveReceipt { receipt })).await
                                    {
                                        ended = "went away";
                                        break;
                                    }
                                }
                            }
                            Ok(message) => {
                                let report = matches!(message, HostMessage::Devices { .. });
                                handle(&shared, &record.id, connection, message);
                                if report && let Some(reply) = shared.unwanted_devices(&record.id, connection)
                                    && !send(&mut sink, &cancel, text(&reply)).await
                                {
                                    ended = "went away";
                                    break;
                                }
                                if report && confirm {
                                    let Some(reply) = shared.confirmed_sessions(&record.id, connection) else { break };
                                    if !send(&mut sink, &cancel, text(&reply)).await {
                                        ended = "went away";
                                        break;
                                    }
                                }
                            },
                            Err(_) => {
                                send(&mut sink, &cancel, close_frame(CLOSE_PROTOCOL_ERROR, "Unreadable message.")).await;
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
    shared
        .operations
        .closing(connection, crate::operations::close_code(ended));
    shared.disconnect_host(&record.id, connection);
    shared.components.lost(connection);
    crate::log_open(crate::LogLevel::Info, &format!("Mac {} {ended}", record.id));
}

fn text(message: &HubMessage) -> Message {
    Message::text(serde_json::to_string(message).expect("messages serialize"))
}

fn handle(shared: &Shared, id: &str, connection: u64, message: HostMessage) {
    match message {
        HostMessage::Runtimes { inventory } => shared.set_runtimes(id, connection, inventory),
        HostMessage::Baselines { report } => shared.set_baselines(id, connection, report),
        HostMessage::Catalog { report } => shared.set_catalog(id, connection, report),
        HostMessage::Creation { booking, progress } => {
            shared.note_creation(id, connection, &booking, progress);
        }
        HostMessage::Devices {
            devices,
            capacity,
            worker,
        } => {
            // First, so that whoever waits is woken by the devices and sees both.
            shared.set_capacity(id, connection, capacity);
            shared.set_worker_devices(id, connection, devices, worker);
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
        HostMessage::Components(report) => shared.set_components(id, connection, report),
        HostMessage::Updates(report) => shared.set_updates(id, connection, report),
        HostMessage::ComponentList(answer) => shared.components.listed(id, answer.checked()),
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
        HostMessage::ScreenPreviewAnswer { request, jpeg } => {
            shared.answer_preview(id, connection, request, jpeg.as_deref());
        }
        HostMessage::BaselineRemoval { request, answer } => {
            shared.answer_removal(id, connection, request, answer);
        }
        // A repeated hello, or a newer Mac's message this hub does not know: neither needs an
        // answer, and the link stays up.
        HostMessage::Hello { .. } | HostMessage::Unknown | HostMessage::Events { .. } => {}
    }
}

#[cfg(test)]
mod writer_tests;
