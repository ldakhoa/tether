use super::*;
use crate::admin::add_host;
use crate::fleet::{FleetRules, Member, now};
use crate::history::History;
use crate::origin::OriginPolicy;
use crate::store::StateDir;
use tether_hub_link::protocol::FEATURE_CONFIRM_SESSIONS;
use tokio::io::AsyncReadExt;
use tokio_tungstenite::tungstenite::protocol::Role;

#[tokio::test]
async fn wire_size_hub_control_writes_stop_at_the_unmasked_payload_limit() {
    use tether_hub_link::protocol::{MAX_MESSAGE_BYTES, control_socket_config};

    let (client, server) = tokio::io::duplex(MAX_MESSAGE_BYTES + 64);
    let mut client = WebSocketStream::from_raw_socket(
        client,
        Role::Client,
        Some(control_socket_config(Role::Client)),
    )
    .await;
    let mut server = WebSocketStream::from_raw_socket(
        server,
        Role::Server,
        Some(control_socket_config(Role::Server)),
    )
    .await;
    let cancel = CancellationToken::new();
    let message = text(&HubMessage::Rescan);
    let mut body = message.into_text().unwrap().to_string();
    body.extend(std::iter::repeat_n(' ', MAX_MESSAGE_BYTES - body.len()));
    assert!(send(&mut server, &cancel, Message::text(body.clone())).await);
    let received = client.next().await.unwrap().unwrap();
    assert_eq!(received.len(), MAX_MESSAGE_BYTES);
    assert!(matches!(
        serde_json::from_str(received.to_text().unwrap()),
        Ok(HubMessage::Rescan)
    ));
    body.push(' ');
    assert!(!send(&mut server, &cancel, Message::text(body)).await);
}

#[derive(Clone, Copy, Debug)]
enum Stall {
    BadHello,
    WrongVersion,
    Welcome,
    Members,
    Grace,
    Command,
    Heartbeat,
    Confirmation,
    BadMessage,
}

async fn stalled(frame: Stall, cancel: bool) {
    let folder = tempfile::tempdir().unwrap();
    let state = StateDir::open(folder.path()).unwrap();
    let (record, _) = add_host(&state, "Mac").unwrap();
    let shared = Arc::new(
        Shared::new(
            state,
            History::open(folder.path(), now()).unwrap(),
            OriginPolicy::new(None),
            Default::default(),
            None,
            FleetRules::default(),
        )
        .unwrap(),
    );

    // One byte cannot hold even an empty ping. Leave the selected frame
    // partially written and stop reading until the control task returns.
    let (server, peer) = tokio::io::duplex(1);
    let socket = WebSocketStream::from_raw_socket(server, Role::Server, None).await;
    let mut client = WebSocketStream::from_raw_socket(peer, Role::Client, None).await;
    let task = tokio::spawn(run(shared.clone(), record, socket));
    let hello = HostMessage::Hello {
        protocol: if matches!(frame, Stall::WrongVersion) {
            PROTOCOL_VERSION + 1
        } else {
            PROTOCOL_VERSION
        },
        tether_version: "test".into(),
        features: [
            FEATURE_SESSIONS,
            FEATURE_DISCONNECT_GRACE,
            FEATURE_CONFIRM_SESSIONS,
        ]
        .map(String::from)
        .into(),
        machine: None,
    };
    if matches!(frame, Stall::BadHello) {
        client.send(Message::text("{")).await.unwrap();
    } else {
        client
            .send(Message::text(serde_json::to_string(&hello).unwrap()))
            .await
            .unwrap();
    }
    let drain = match frame {
        Stall::BadHello | Stall::WrongVersion | Stall::Welcome => 0,
        Stall::Members => 1,
        Stall::Grace => 2,
        _ => 3,
    };
    for step in 0..drain {
        let sent = client.next().await.unwrap().unwrap();
        let message: HubMessage = serde_json::from_str(sent.to_text().unwrap()).unwrap();
        assert!(matches!(
            (step, message),
            (0, HubMessage::Welcome { .. })
                | (1, HubMessage::Members { .. })
                | (2, HubMessage::DisconnectGrace { .. })
        ));
    }
    let mut pairing = None;
    match frame {
        Stall::Command => {
            let hub = shared.clone();
            pairing = Some(tokio::spawn(async move {
                let member = Member {
                    key: "test".into(),
                    id: "member".into(),
                    name: "Member".into(),
                    cancel: CancellationToken::new(),
                };
                hub.request_pairing("mac", "Web".into(), &member).await
            }));
        }
        Stall::Heartbeat => tokio::time::advance(HEARTBEAT_INTERVAL).await,
        Stall::Confirmation => {
            let report = HostMessage::Devices {
                devices: vec![],
                capacity: None,
                worker: None,
            };
            client
                .send(Message::text(serde_json::to_string(&report).unwrap()))
                .await
                .unwrap();
        }
        Stall::BadMessage => client.send(Message::text("{")).await.unwrap(),
        _ => {}
    }
    // With paused time the runtime advances only once the writer is blocked.
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(!task.is_finished(), "{frame:?}");
    let live = shared.host_cancel("mac");
    assert_eq!(
        live.is_none(),
        matches!(frame, Stall::BadHello | Stall::WrongVersion)
    );
    let bound = if cancel {
        live.as_ref().unwrap_or(&shared.shutdown).cancel();
        Duration::from_millis(100)
    } else {
        Duration::from_secs(6)
    };
    timeout(bound, task)
        .await
        .unwrap_or_else(|_| panic!("writer hung on {frame:?}"))
        .unwrap();
    assert!(shared.host_cancel("mac").is_none());
    assert!(live.is_none_or(|token| token.is_cancelled()));
    if let Some(request) = pairing {
        // The browser must not have to wait for its longer reply timeout.
        let result = timeout(Duration::from_millis(100), request)
            .await
            .unwrap()
            .unwrap();
        assert!(result.unwrap_err().contains("disconnected"));
    }
    let mut bytes = vec![];
    client.get_mut().read_to_end(&mut bytes).await.unwrap();
    let first_byte = match frame {
        Stall::BadHello | Stall::WrongVersion | Stall::BadMessage => 0x88, // close
        Stall::Heartbeat => 0x89,                                          // ping
        _ => 0x81,                                                         // text
    };
    assert_eq!(bytes, [first_byte], "{frame:?}");
}

#[tokio::test(start_paused = true)]
async fn stalled_frames_retire_the_control_link() {
    for frame in [
        Stall::BadHello,
        Stall::WrongVersion,
        Stall::Welcome,
        Stall::Members,
        Stall::Grace,
        Stall::Command,
        Stall::Heartbeat,
        Stall::Confirmation,
        Stall::BadMessage,
    ] {
        stalled(frame, false).await;
    }
}

#[tokio::test(start_paused = true)]
async fn cancellation_interrupts_partial_writes_without_waiting_for_a_close() {
    for frame in [
        Stall::BadHello,
        Stall::Welcome,
        Stall::Command,
        Stall::BadMessage,
    ] {
        stalled(frame, true).await;
    }
}
