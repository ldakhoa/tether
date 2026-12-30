//! `device_adb`: an adb server on this machine for the held emulator, through the hub's lease
//! channel. The tool is listed only with `--allow-adb`.
//!
//! The agent does not send adb commands through this tool. It is for the builds and test runners
//! of its own machine, which start `adb` themselves and find the emulator by their environment.

use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use tether_hub_link::dial::Dialer;
use tether_hub_link::refusal::Code;
use tokio_util::sync::CancellationToken;

use super::channel::{self, refused, text};
use super::{State, coded, failure};

pub(super) const DESCRIPTION: &str = "Open an adb server on this machine for the held single-use Android emulator, until the hold ends. Returns the environment that leads adb, Gradle, Maestro or Appium there; set it for those commands only. adb can install apps and change anything on the emulator. forward and reverse also need --allow-ports and a hold that allows ports. Every local program can use the server. This hold captures no flow afterwards.";

/// What a request for a flow capture hears once adb was opened: a recording could then rest on
/// changes it does not show.
pub(super) const NO_CAPTURE: &str = "adb was opened on this hold and could have changed the device unseen, so no flow can be captured. Capture on a new hold, before opening adb. Nothing was sent.";

/// Open the endpoint for connection `id`, or name the one it has.
pub(super) async fn call(
    state: &mut State,
    dialer: &Dialer,
    token: &str,
    id: &str,
    arguments: Map<String, Value>,
    cancel: &CancellationToken,
) -> Result<CallToolResult, ()> {
    if !arguments.is_empty() {
        return Err(());
    }
    if state
        .current
        .as_ref()
        .is_none_or(|connection| connection.id != id)
    {
        return Ok(failure(super::CONNECT_FIRST));
    }
    // A clean capture is never changed from the side.
    if state.attached() {
        return Ok(failure(
            "End capture before opening adb, which changes the device from the side. Nothing was sent.",
        ));
    }
    let channel = match channel::open(state, dialer, token, id, cancel).await {
        Ok(channel) => channel,
        Err(result) => return Ok(result),
    };
    let endpoint = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            return Ok(coded("Cancelled. adb was not opened.", &Code::Cancelled.into()));
        }
        endpoint = channel.adb() => endpoint,
    };
    Ok(match endpoint {
        Ok(endpoint) => {
            // The server listens since this step and not before, so a refused one leaves the hold
            // as it was.
            if let Some(connection) = state.current.as_mut() {
                connection.adb_opened = true;
            }
            let environment = endpoint.environment().into_iter();
            let environment: Map<String, Value> = environment
                .map(|(name, value)| (name.to_owned(), json!(value)))
                .collect();
            text(json!({ "adb": endpoint, "environment": environment }))
        }
        Err(error) => refused(error),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use tether_hub_link::lease::adb::{AdbDevice, Services};
    use tether_hub_link::lease::scope::Io;
    use tether_hub_link::lease::server::Channel;
    use tether_hub_link::lease::{self, AdbAbout, Feature, NO_PORTS};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::Notify;

    use super::super::Devices;
    use super::super::fetched::tests as mac;
    use super::*;
    use crate::spec::FleetDeviceAccess;

    /// The adb daemon of a held emulator that nobody asks for a service.
    struct Idle;

    #[async_trait::async_trait]
    impl AdbDevice for Idle {
        async fn about(&self) -> Result<AdbAbout, lease::Code> {
            Ok(AdbAbout::default())
        }

        async fn open(&self, _service: &str) -> Result<Box<dyn Io>, lease::Code> {
            Err(lease::Code::DeviceFailed)
        }

        async fn close(&self) {}
    }

    fn devices(adb: bool) -> Devices {
        let access = FleetDeviceAccess {
            adb,
            ports: true,
            ..FleetDeviceAccess::default()
        };
        Devices::new("http://127.0.0.1:1", "token", false, access).unwrap()
    }

    #[tokio::test]
    async fn the_tool_is_offered_only_with_its_option_and_acts_only_on_a_hold() {
        let offered = |adb| {
            let tools = devices(adb).tools;
            tools.iter().any(|tool| tool.name == "device_adb")
        };
        assert!(offered(true));
        assert!(!offered(false));
        let session = "A".repeat(43);
        let call = async |adb, arguments: Value| {
            let arguments = arguments.as_object().unwrap().clone();
            devices(adb)
                .call("device_adb", arguments, &CancellationToken::new())
                .await
        };
        assert!(call(false, json!({"sessionId":session})).await.is_err());
        let command = json!({"sessionId":session,"command":"shell ls"});
        assert!(call(true, command).await.is_err());
        let answer = call(true, json!({"sessionId":session})).await.unwrap();
        let answer = serde_json::to_string(&answer).unwrap();
        assert!(answer.contains("Connect to this device first."), "{answer}");
    }

    /// A Mac's side that offers adb beside `more`.
    fn offering(folder: &std::path::Path, more: Feature) -> Arc<Channel> {
        let mut channel = mac::channel(folder, Arc::default());
        let offered = Arc::get_mut(&mut channel).unwrap();
        offered.allow = vec![more, Feature::Adb];
        offered.adb = Some(Services::new(Arc::new(Idle), Default::default()));
        channel
    }

    /// The port of the adb server `device_adb` answered with.
    fn port(opened: &Value) -> u16 {
        let text = opened["content"][0]["text"].as_str().unwrap();
        let opened: Value = serde_json::from_str(text).unwrap();
        opened["adb"]["port"].as_u64().unwrap().try_into().unwrap()
    }

    /// What the adb server on `port` answers to `requests`, sent on one connection.
    async fn asked(port: u16, requests: &[&str]) -> String {
        let mut tool = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        for request in requests {
            let request = format!("{:04x}{request}", request.len());
            tool.write_all(request.as_bytes()).await.unwrap();
        }
        let mut answer = String::new();
        tool.read_to_string(&mut answer).await.unwrap();
        answer
    }

    #[tokio::test]
    async fn adb_opens_no_port_that_the_options_here_do_not_allow() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let folder = tempfile::tempdir().unwrap();
        let channel = offering(folder.path(), Feature::Ports);
        let access = FleetDeviceAccess {
            adb: true,
            ..FleetDeviceAccess::default()
        };
        let devices = Devices::new(&origin, "token", false, access).unwrap();
        let client = async move {
            let (id, revision) = mac::held();
            let held = json!({"sessionId":id,"revision":revision});
            mac::call(&devices, "connect_device", held).await.unwrap();
            let arguments = json!({"sessionId":id});
            let opened = mac::call(&devices, "device_adb", arguments).await.unwrap();
            let port = port(&opened);
            let refused = format!("FAIL{:04x}{NO_PORTS}", NO_PORTS.len());
            assert!(NO_PORTS.contains("--allow-ports"));
            assert_eq!(asked(port, &["host:forward:tcp:0;tcp:9000"]).await, refused);
            // The first OKAY says that the device was chosen, the second that it was asked.
            let device = async |request| asked(port, &["host:transport-any", request]).await;
            let reverse = device("reverse:forward:tcp:9000;tcp:5432").await;
            assert_eq!(reverse, format!("OKAYOKAY{refused}"));
            assert_eq!(device("tcp:9000").await, format!("OKAY{refused}"));
            assert_eq!(asked(port, &["host:list-forward"]).await, "OKAY0000");
            assert_eq!(device("reverse:list-forward").await, "OKAYOKAY0000");
        };
        tokio::time::timeout(Duration::from_secs(30), async {
            tokio::join!(mac::hub(&listener, channel), client)
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn asking_for_another_sessions_files_leaves_the_open_adb_server_alone() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let folder = tempfile::tempdir().unwrap();
        let channel = offering(folder.path(), Feature::Files);
        let local = tempfile::tempdir().unwrap();
        let access = FleetDeviceAccess {
            adb: true,
            files: Some(local.path().to_owned()),
            ..FleetDeviceAccess::default()
        };
        let devices = Devices::new(&origin, "token", false, access).unwrap();
        let client = async move {
            let (id, revision) = mac::held();
            let held = json!({"sessionId":id,"revision":revision});
            mac::call(&devices, "connect_device", held).await.unwrap();
            let opened = mac::call(&devices, "device_adb", json!({"sessionId":id}))
                .await
                .unwrap();
            let port = port(&opened);
            assert_eq!(asked(port, &["host:list-forward"]).await, "OKAY0000");

            let other = json!({"sessionId":"B".repeat(43), "action":"list"});
            let refused = mac::call(&devices, "device_files", other).await.unwrap();
            assert_eq!(refused["isError"], true);
            assert!(refused.to_string().contains(super::super::CONNECT_FIRST));
            let state = devices.state.lock().await;
            assert!(channel::is_open(&state, &id));
            drop(state);
            assert_eq!(asked(port, &["host:list-forward"]).await, "OKAY0000");
        };
        tokio::time::timeout(Duration::from_secs(30), async {
            tokio::join!(mac::hub(&listener, channel), client)
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn adb_and_a_flow_capture_never_share_a_hold() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let folder = tempfile::tempdir().unwrap();
        let channel = offering(folder.path(), Feature::Files);
        let access = FleetDeviceAccess {
            adb: true,
            installs: true,
            clear_state: true,
            files: Some(folder.path().to_owned()),
            ..FleetDeviceAccess::default()
        };
        let devices = Devices::new(&origin, "token", false, access).unwrap();
        let lost = Arc::new(Notify::new());
        let losing = lost.clone();
        let client = async move {
            let (id, revision) = mac::held();
            let connect = async |more: Value| {
                let mut arguments = json!({"sessionId":id});
                let more = more.as_object().unwrap().clone();
                arguments.as_object_mut().unwrap().extend(more);
                let answer = mac::call(&devices, "connect_device", arguments).await;
                answer.unwrap()
            };
            let open = async || {
                let arguments = json!({"sessionId":id});
                mac::call(&devices, "device_adb", arguments).await.unwrap()
            };
            let held = connect(json!({"revision":revision,"capture":true})).await;
            assert_ne!(held["isError"], true, "{held}");
            let refused = open().await;
            assert_eq!(refused["isError"], true, "{refused}");
            assert!(refused.to_string().contains("End capture"), "{refused}");
            // The capture is discarded, so adb opens, and then none begins any more.
            let discarded = connect(json!({"capture":false})).await;
            assert_ne!(discarded["isError"], true, "{discarded}");
            let opened = open().await;
            assert!(opened.to_string().contains("ANDROID_SERIAL"), "{opened}");
            let no_capture = async || {
                for capture in [
                    json!({"capture":true}),
                    json!({"capture":true,"reset":true,"buildId":7}),
                ] {
                    let refused = connect(capture).await;
                    assert_eq!(refused["isError"], true, "{refused}");
                    assert!(refused.to_string().contains(NO_CAPTURE), "{refused}");
                }
            };
            no_capture().await;
            // The hold and its adb go on.
            assert_eq!(open().await, opened);
            // The channel is lost and its adb server with it, but not what adb did.
            lost.notify_waiters();
            let server = ("127.0.0.1", port(&opened));
            while TcpStream::connect(server).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            no_capture().await;
            // Nor does a new channel, which has no adb of its own, make the device clean again.
            let list = json!({"sessionId":id,"action":"list"});
            let listed = mac::call(&devices, "device_files", list).await.unwrap();
            assert_ne!(listed["isError"], true, "{listed}");
            no_capture().await;
        };
        tokio::time::timeout(Duration::from_secs(30), async {
            tokio::join!(mac::hub_that_loses(&listener, channel, losing), client)
        })
        .await
        .unwrap();
    }
}
