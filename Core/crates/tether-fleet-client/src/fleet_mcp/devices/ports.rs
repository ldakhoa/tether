//! `device_ports`: connect ports of the held device with this machine, through the hub's lease
//! channel. The tool is listed only with `--allow-ports`.

use std::time::Duration;

use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use tether_hub_link::dial::Dialer;
use tether_hub_link::protocol::METRO_PORT;
use tether_hub_link::refusal::Code;
use tokio_util::sync::CancellationToken;

use super::channel::{self, refused, text};
use super::{State, coded, failure};
use crate::lease_channel::ChannelError;
use crate::lease_channel::hosts::{AllowHosts, Reach, destination};
use crate::lease_channel::ports::{Direction, Rule};
use crate::spec::FleetDeviceAccess;

/// How long the hub may take to close the connection of a hold after the hold's channel.
const CLOSING: Duration = Duration::from_secs(1);

/// What the options allow beyond a port of this machine.
pub(super) struct May {
    /// The hosts of `--allow-hosts`.
    hosts: Option<AllowHosts>,
    /// `--allow-egress`.
    egress: bool,
}

impl From<&FleetDeviceAccess> for May {
    fn from(access: &FleetDeviceAccess) -> Self {
        Self {
            hosts: access.hosts.clone(),
            egress: access.egress,
        }
    }
}

pub(super) fn schema(may: &May) -> Value {
    let mut schema = json!({
        "action":{"type":"string","enum":["list","reverse","forward","close","metro"]},
        "devicePort":{"type":"integer","minimum":1024,"maximum":65535,"description":"The port on the device's localhost."},
        "localPort":{"type":"integer","minimum":0,"maximum":65535,"description":"The port on this machine's localhost. reverse: default is devicePort. forward: default is a free one, returned as localPort."},
        "direction":{"type":"string","enum":["reverse","forward"],"description":"close: which rule of devicePort."}
    });
    if may.hosts.is_some() {
        schema["host"] = json!({"type":"string","description":"reverse: lead the port to this HOST:PORT, reached from this machine, instead of a server on it, e.g. api.internal:443. Only hosts the operator listed."});
    }
    if may.egress {
        schema["action"] = json!({
            "type":"string",
            "enum":["list","reverse","forward","close","metro","egress_on","egress_off"],
            "description":"egress_on: lead the HTTP and HTTPS traffic of an emulator with capability egress through this machine, by its system proxy, until egress_off or the end of the hold. Raw sockets, UDP and QUIC, and apps that ignore the proxy, do not take it. Neither takes other arguments."
        });
    }
    schema
}

pub(super) const DESCRIPTION: &str = "Connect localhost ports of the held simulator or emulator with this machine until the hold ends. With explicit permission, metro checks local Metro on port 8081 and opens or verifies that private reverse rule. It takes no other options. Use reverse for a local API and forward to let programs here reach a device port. list shows rules and why one ended. close ends one. Traffic does not keep an idle hold.";

/// Permissions are fixed when a server starts or a session connects, for both alike.
const NO_HOSTS: &str = "Leading a port to a host other than this computer needs --allow-hosts HOST[:PORT] from the start. Nothing was opened.";
const EGRESS_NOT_ALLOWED: &str = "Leading the emulator's web traffic through this computer needs --allow-ports and --allow-egress from the start. Nothing was changed.";

/// Run one `device_ports` action for connection `id`.
pub(super) async fn call(
    state: &mut State,
    dialer: &Dialer,
    token: &str,
    id: &str,
    may: &May,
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
    let (device, mut local) = (port("devicePort")?, port("localPort")?);
    let mut host = match arguments.remove("host") {
        None => None,
        Some(value) => Some(value.as_str().and_then(destination).ok_or(())?),
    };
    if host.is_some() && (local.is_some() || action != "reverse") {
        return Err(());
    }
    // This machine by its name is the usual rule, which needs no list.
    if let Some((_, port)) = host.take_if(|(host, _)| host.is_this_computer()) {
        local = Some(port);
    }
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
        "list" | "metro" | "egress_on" | "egress_off" => {
            device.is_none() && local.is_none() && direction.is_none()
        }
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
    if host.is_some() && may.hosts.is_none() {
        return Ok(coded(NO_HOSTS, &Code::Usage.into()));
    }
    if action.starts_with("egress") && !may.egress {
        return Ok(coded(EGRESS_NOT_ALLOWED, &Code::Usage.into()));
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
    if action == "list" {
        // Only this side is asked, so a list opens no channel and works after one ended.
        let rules = match &state.channel {
            Some(open) if open.belongs_to(id) => open.channel.rules(),
            _ => Vec::new(),
        };
        return Ok(text(json!({ "rules": rules })));
    }
    let closing = matches!(action.as_str(), "close" | "egress_off");
    if closing && !channel::is_open(state, id) {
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
        if action == "metro" {
            let rule = channel.metro(METRO_PORT).await?;
            return Ok(text(json!({
                "rule": rule,
                "metro": {"mechanism":"reverse","devicePort":METRO_PORT,"preparation":"prepared",
                    "next":"Only the route is prepared. If needed, boot the device and check Metro again before launching the app."}
            })));
        }
        let closed = |()| text(json!({"closed":true}));
        let Some(device) = device else {
            // Checked above: only these two name no port.
            if closing {
                return channel.end_egress().await.map(closed);
            }
            return channel
                .egress(Reach::new(may.hosts.clone()))
                .await
                .map(ruled);
        };
        if let (Some((host, port)), Some(hosts)) = (host, &may.hosts) {
            let reach = Reach::new(Some(hosts.clone()));
            return channel
                .reverse_host(device, reach, host, port)
                .await
                .map(ruled);
        }
        match (action.as_str(), direction) {
            ("close", Some(direction)) => channel.end_rule(direction, device).await.map(closed),
            ("reverse", _) => channel
                .reverse(device, local.unwrap_or(device))
                .await
                .map(ruled),
            _ => channel.forward(local.unwrap_or(0), device).await.map(ruled),
        }
    };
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
    use std::path::Path;
    use std::sync::Arc;

    use tether_hub_link::WsByteStream;
    use tether_hub_link::agent::{MAX_REPLY, MAX_REQUEST, Reply, Request, receive, send};
    use tether_hub_link::lease::markers::HoldMarkers;
    use tether_hub_link::lease::ports::{Arrivals, PortDevice, Ports};
    use tether_hub_link::lease::scope::Io;
    use tether_hub_link::lease::server::{self, Channel};
    use tether_hub_link::lease::store::Store;
    use tether_hub_link::lease::{self, Feature, MAX_STREAMS};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::oneshot;
    use tokio::time::timeout;

    use super::super::Devices;
    use super::*;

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
            json!({"action":"metro","devicePort":8081}),
            json!({"action":"metro","localPort":3000}),
            json!({"action":"metro","host":"example.org:8081"}),
            json!({"action":"metro","direction":"reverse"}),
            json!({"action":"reverse"}),
            json!({"action":"reverse","devicePort":70000}),
            json!({"action":"reverse","devicePort":"8081"}),
            json!({"action":"forward","devicePort":8081,"direction":"forward"}),
            json!({"action":"close","devicePort":8081}),
            json!({"action":"close","devicePort":8081,"direction":"both"}),
            json!({"action":"reverse","devicePort":8081,"host":"example.com"}),
            json!({"action":"reverse","devicePort":8081,"host":"https://example.com:443"}),
            json!({"action":"reverse","devicePort":8081,"localPort":1,"host":"example.com:443"}),
            json!({"action":"forward","devicePort":8081,"host":"example.com:443"}),
            json!({"action":"list","host":"example.com:443"}),
            json!({"action":"egress_on","devicePort":8081}),
            json!({"action":"egress_on","host":"example.com:443"}),
            json!({"action":"egress_off","direction":"reverse"}),
        ] {
            assert!(call(wrong.clone()).await.is_err(), "{wrong}");
        }
        let result = call(json!({"action":"reverse","devicePort":8081})).await;
        let answer = serde_json::to_string(&result.unwrap()).unwrap();
        assert!(answer.contains("Connect to this device first."), "{answer}");
        let asked = call(json!({"action":"metro"})).await.unwrap();
        assert!(
            json!(asked)
                .to_string()
                .contains("Connect to this device first.")
        );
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

    /// The Mac's side of the hub in these tests opens no port on a device.
    struct Unused;

    #[async_trait::async_trait]
    impl PortDevice for Unused {
        async fn reverse(&self, _port: u16, _arrivals: Arrivals) -> Result<(), lease::Code> {
            Ok(())
        }
        async fn end_reverse(&self, _port: u16) -> Result<(), lease::Code> {
            Ok(())
        }
        async fn set_proxy(&self, _port: u16) -> Result<(), lease::Code> {
            Ok(())
        }
        async fn clear_proxy(&self) -> Result<(), lease::Code> {
            Ok(())
        }
        async fn check_forward(&self, _port: u16) -> Result<(), lease::Code> {
            Ok(())
        }
        async fn connect(&self, _port: u16) -> Result<Box<dyn Io>, lease::Code> {
            Err(lease::Code::NothingListening)
        }
        async fn close(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn a_lost_channel_ends_the_open_rules_and_answers_connection_lost() {
        let folder = tempfile::tempdir().unwrap();
        let kept = folder.path().join("lease");
        let served = Arc::new(Channel {
            store: Store::new(kept.clone(), Arc::new(|_: &Path| Ok(u64::MAX / 4))),
            device: None,
            allow: vec![Feature::Ports],
            pool_ports: None,
            cancel: CancellationToken::new(),
            stall: Duration::from_secs(5),
            operations: Default::default(),
            working: Duration::from_millis(50),
            installs: Default::default(),
            on_device: Default::default(),
            markers: HoldMarkers::begin(&kept, "device").unwrap(),
            ports: Some(Ports::new(Arc::new(Unused), Default::default(), None)),
            adb: None,
            activity: Default::default(),
            transfers: Arc::new(tokio::sync::Semaphore::new(MAX_STREAMS)),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let access = FleetDeviceAccess {
            ports: true,
            ..FleetDeviceAccess::default()
        };
        let devices = Devices::new(&origin, "token", false, access).unwrap();
        let (id, revision) = ("A".repeat(43), "b".repeat(43));
        let cancel = CancellationToken::new();
        let call = async |tool: &str, arguments: Value| {
            let arguments = arguments.as_object().unwrap().clone();
            devices.call(tool, arguments, &cancel).await.unwrap()
        };
        let (lose, lost) = oneshot::channel::<()>();
        let hub = async {
            let accept = async || {
                let (socket, _) = listener.accept().await.unwrap();
                let socket = tokio_tungstenite::accept_async(socket).await.unwrap();
                WsByteStream::new(socket)
            };
            let mut circuit = accept().await;
            send(&mut circuit, &Reply::Ready, MAX_REPLY).await.unwrap();
            let asked: Request = receive(&mut circuit, MAX_REQUEST).await.unwrap();
            assert_eq!(asked.tool, lease::TOOL);
            let text = json!({"key":"c".repeat(43),"allow":["ports"]}).to_string();
            send(&mut circuit, &Reply::Done { text }, MAX_REPLY)
                .await
                .unwrap();
            let channel = accept().await;
            let mut tasks = tokio::task::JoinSet::new();
            tokio::select! {
                () = server::serve(channel, served, &mut tasks) => {}
                _ = lost => {}
            }
            // The channel is dropped here; the hold's own circuit stays open.
            tasks.shutdown().await;
            std::future::pending::<()>().await;
            drop(circuit);
        };
        let client = async {
            let held = json!({"sessionId":id,"revision":revision});
            assert_ne!(call("connect_device", held).await.is_error, Some(true));
            // A port of this machine, free a moment ago, to listen on.
            let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = free.local_addr().unwrap().port();
            drop(free);
            let forward = json!({
                "sessionId":id,"action":"forward","devicePort":8081,"localPort":port,
            });
            let opened = call("device_ports", forward.clone()).await;
            assert_ne!(opened.is_error, Some(true), "{opened:?}");
            assert!(TcpStream::connect(("127.0.0.1", port)).await.is_ok());
            lose.send(()).unwrap();
            // The listener here closes with the channel.
            timeout(Duration::from_secs(20), async {
                while TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the listener closes");
            let close = json!({
                "sessionId":id,"action":"close","devicePort":8081,"direction":"forward",
            });
            let refused = call("device_ports", close).await;
            assert_eq!(refused.is_error, Some(true));
            let said = json!(refused).to_string();
            assert!(said.contains("the channel to the Mac ended"), "{said}");
            let listed = json!({"sessionId":id,"action":"list"});
            let listed = json!(call("device_ports", listed).await).to_string();
            assert!(listed.contains("Ask for it again."), "{listed}");
        };
        timeout(Duration::from_secs(60), async {
            tokio::select! {
                () = hub => unreachable!("the hub stays"),
                () = client => {}
            }
        })
        .await
        .unwrap();
    }

    #[test]
    fn the_tool_is_offered_only_with_its_option() {
        let offered = |ports| {
            let tools = devices(ports).tools;
            tools.iter().any(|tool| tool.name == "device_ports")
        };
        assert!(offered(true));
        assert!(!offered(false));
        let schema = |hosts: Option<&str>, egress: bool| {
            let access = FleetDeviceAccess {
                ports: true,
                hosts: hosts.map(|hosts| hosts.parse().unwrap()),
                egress,
                ..FleetDeviceAccess::default()
            };
            let devices = Devices::new("http://127.0.0.1:1", "token", false, access).unwrap();
            let mut tools = devices.tools.into_iter();
            let tool = tools.find(|tool| tool.name == "device_ports").unwrap();
            Value::Object((*tool.input_schema).clone())["properties"].clone()
        };
        assert!(schema(Some("api.internal"), false)["host"].is_object());
        assert!(schema(None, true)["host"].is_null());
        let actions = |egress| schema(None, egress)["action"]["enum"].to_string();
        assert!(actions(true).contains("egress_on"));
        assert!(!actions(false).contains("egress"));
    }
}
