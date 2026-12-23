//! `device_ports`: connect ports of the held device with this machine, through the hub's lease
//! channel. The tool is listed only with `--allow-ports`.

use std::time::Duration;

use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use tether_hub_link::dial::Dialer;
use tether_hub_link::refusal::Code;
use tokio_util::sync::CancellationToken;

use super::channel::{self, refused, text};
use super::{State, coded, failure};
use crate::lease_channel::ChannelError;
use crate::lease_channel::ports::{Direction, Rule};

/// How long the hub may take to close the connection of a hold after the hold's channel.
const CLOSING: Duration = Duration::from_secs(1);

pub(super) fn schema() -> Value {
    json!({
        "action":{"type":"string","enum":["list","reverse","forward","close"]},
        "devicePort":{"type":"integer","minimum":1024,"maximum":65535,"description":"The port on the device's localhost."},
        "localPort":{"type":"integer","minimum":0,"maximum":65535,"description":"The port on this machine's localhost. reverse: default is devicePort. forward: default is a free one, returned as localPort."},
        "direction":{"type":"string","enum":["reverse","forward"],"description":"close: which rule of devicePort."}
    })
}

pub(super) const DESCRIPTION: &str = "Connect localhost ports of the held simulator or emulator with this machine until the hold ends. reverse: apps on the device reach a server here (Metro, a local API). forward: this machine reaches a server on the device; every local program can use that port. list shows rules and why one ended; close ends one. Traffic does not keep an idle hold.";

/// Run one `device_ports` action for connection `id`.
pub(super) async fn call(
    state: &mut State,
    dialer: &Dialer,
    token: &str,
    id: &str,
    mut arguments: Map<String, Value>,
    cancel: &CancellationToken,
) -> Result<CallToolResult, ()> {
    let action = match arguments.remove("action") {
        Some(Value::String(action)) => action,
        _ => return Err(()),
    };
    let mut port = |key: &str| {
        arguments
            .remove(key)
            .map(|value| {
                let port = value.as_u64().and_then(|port| u16::try_from(port).ok());
                port.ok_or(())
            })
            .transpose()
    };
    let (device, local) = (port("devicePort")?, port("localPort")?);
    let direction = match arguments.remove("direction") {
        None => None,
        Some(value) => match value.as_str() {
            Some("reverse") => Some(Direction::Reverse),
            Some("forward") => Some(Direction::Forward),
            _ => return Err(()),
        },
    };
    // Checked before anything is sent.
    let complete = match action.as_str() {
        "list" => device.is_none() && local.is_none() && direction.is_none(),
        "reverse" | "forward" => device.is_some() && direction.is_none(),
        "close" => device.is_some() && local.is_none() && direction.is_some(),
        _ => false,
    };
    if !complete || !arguments.is_empty() {
        return Err(());
    }
    if state
        .current
        .as_ref()
        .is_none_or(|connection| connection.id != id)
    {
        return Ok(failure(super::CONNECT_FIRST));
    }
    // The rules end with the hold. A channel that just closed gives the hub a moment to say that
    // the hold did too.
    let wait = match &state.channel {
        Some(open) if open.belongs_to(id) && open.channel.is_closed() => CLOSING,
        _ => Duration::ZERO,
    };
    if let Some(connection) = state.current.as_mut()
        && let Some(said) = connection.end_within(wait).await
    {
        state.current = None;
        state.channel = None;
        let why = said.unwrap_or_else(|| super::HUB_ENDED.into());
        return Ok(coded(
            &format!("The hold on this device ended, and every port rule with it. {why}"),
            &Code::HoldEnded.into(),
        ));
    }
    let Some(device) = device else {
        // Only this side is asked, so a list opens no channel and works after one ended.
        let rules = match &state.channel {
            Some(open) if open.belongs_to(id) => open.channel.rules(),
            _ => Vec::new(),
        };
        return Ok(text(json!({ "rules": rules })));
    };
    if action == "close" && !channel::is_open(state, id) {
        return Ok(failure(
            "No port rule is open: the channel to the Mac ended, and its rules with it.",
        ));
    }
    let channel = match channel::open(state, dialer, token, id, cancel).await {
        Ok(channel) => channel,
        Err(result) => return Ok(result),
    };
    let ruled = |rule: Rule| text(json!({ "rule": rule }));
    let operation = async {
        match (action.as_str(), direction) {
            ("close", Some(direction)) => channel
                .end_rule(direction, device)
                .await
                .map(|()| text(json!({"closed":true}))),
            ("reverse", _) => channel
                .reverse(device, local.unwrap_or(device))
                .await
                .map(ruled),
            _ => channel.forward(local.unwrap_or(0), device).await.map(ruled),
        }
    };
    let closing = action == "close";
    let result = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            let sentence = if closing {
                "Cancelled. The port is still closing on the Mac."
            } else {
                // Nothing holds the rule's stream any more, and the Mac ends the rule with it.
                "Cancelled. The port was not opened."
            };
            return Ok(coded(sentence, &Code::Cancelled.into()));
        }
        result = operation => result,
    };
    Ok(result.unwrap_or_else(|error| match error {
        ChannelError::Unknown => coded(
            "The channel to the Mac ended, and every port rule of this hold with it.",
            &Code::ConnectionLost.into(),
        ),
        error => refused(error),
    }))
}

#[cfg(test)]
mod tests {
    use tether_hub_link::WsByteStream;
    use tether_hub_link::agent::{MAX_REPLY, Reply, send};
    use tokio::net::TcpListener;
    use tokio::sync::oneshot;
    use tokio::time::timeout;

    use super::super::Devices;
    use super::*;
    use crate::spec::FleetDeviceAccess;

    fn devices(ports: bool) -> Devices {
        let access = FleetDeviceAccess {
            ports,
            ..FleetDeviceAccess::default()
        };
        Devices::new("http://127.0.0.1:1", "token", false, access).unwrap()
    }

    #[tokio::test]
    async fn arguments_are_checked_before_the_hold() {
        let devices = devices(true);
        let call = async |arguments: Value| {
            let mut arguments = arguments.as_object().unwrap().clone();
            arguments.insert("sessionId".into(), json!("A".repeat(43)));
            devices
                .call("device_ports", arguments, &CancellationToken::new())
                .await
        };
        for wrong in [
            json!({}),
            json!({"action":"open","devicePort":8081}),
            json!({"action":"list","devicePort":8081}),
            json!({"action":"reverse"}),
            json!({"action":"reverse","devicePort":70000}),
            json!({"action":"reverse","devicePort":"8081"}),
            json!({"action":"forward","devicePort":8081,"direction":"forward"}),
            json!({"action":"close","devicePort":8081}),
            json!({"action":"close","devicePort":8081,"direction":"both"}),
            json!({"action":"reverse","devicePort":8081,"host":"example.com"}),
        ] {
            assert!(call(wrong.clone()).await.is_err(), "{wrong}");
        }
        let result = call(json!({"action":"reverse","devicePort":8081})).await;
        let answer = serde_json::to_string(&result.unwrap()).unwrap();
        assert!(answer.contains("Connect to this device first."), "{answer}");
    }

    #[tokio::test]
    async fn a_port_call_after_the_hold_ended_says_why() {
        const ENDED: &str = "An administrator ended this session: Needed for a release.";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (id, revision) = ("A".repeat(43), "b".repeat(43));
        for said in [Some(ENDED), None] {
            let access = FleetDeviceAccess {
                ports: true,
                ..FleetDeviceAccess::default()
            };
            let devices = Devices::new(&origin, "token", false, access).unwrap();
            let cancel = CancellationToken::new();
            let call = async |tool: &str, arguments: Value| {
                let arguments = arguments.as_object().unwrap().clone();
                devices.call(tool, arguments, &cancel).await.unwrap()
            };
            let (end, ending) = oneshot::channel::<()>();
            let hub = async {
                let (socket, _) = listener.accept().await.unwrap();
                let socket = tokio_tungstenite::accept_async(socket).await.unwrap();
                let mut stream = WsByteStream::new(socket);
                send(&mut stream, &Reply::Ready, MAX_REPLY).await.unwrap();
                ending.await.unwrap();
                if let Some(said) = said {
                    let message = said.into();
                    send(&mut stream, &Reply::Failed { message }, MAX_REPLY)
                        .await
                        .unwrap();
                }
            };
            let client = async {
                let held = json!({"sessionId":id,"revision":revision});
                assert_ne!(call("connect_device", held).await.is_error, Some(true));
                let list = json!({"sessionId":id,"action":"list"});
                let open = call("device_ports", list.clone()).await;
                assert_ne!(open.is_error, Some(true));
                end.send(()).unwrap();
                // The end takes a moment to arrive.
                let ended = loop {
                    let answer = call("device_ports", list.clone()).await;
                    if answer.is_error == Some(true) {
                        break answer;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                };
                let content = ended.structured_content.unwrap();
                assert_eq!(content["code"], "hold_ended", "{content}");
                let why = content["error"].as_str().unwrap();
                assert!(why.contains("every port rule with it"), "{why}");
                assert!(
                    why.contains(said.unwrap_or(super::super::HUB_ENDED)),
                    "{why}"
                );
                let after = call("device_ports", list).await;
                assert!(
                    json!(after)
                        .to_string()
                        .contains("Connect to this device first.")
                );
            };
            timeout(Duration::from_secs(10), async { tokio::join!(hub, client) })
                .await
                .unwrap();
        }
    }

    #[test]
    fn the_tool_is_offered_only_with_its_option() {
        let offered = |ports| {
            let tools = devices(ports).tools;
            tools.iter().any(|tool| tool.name == "device_ports")
        };
        assert!(offered(true));
        assert!(!offered(false));
    }
}
