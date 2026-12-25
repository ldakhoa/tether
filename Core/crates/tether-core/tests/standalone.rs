//! `NOT_STANDALONE` names exactly what a server without the app's parts turns down: no window, no
//! diagnostics export, and no one to hand over to. It has a few of Tether.app's settings.

mod common;

use std::sync::Arc;

use async_trait::async_trait;
use common::*;
use serde_json::{Value, json};
use tether_core::build_history::{BuildHistory, HistoryConfig, LogRoots};
use tether_core::tools::Tool;
use tether_core::tools::buffer::{BufferCall, BufferResult, RollingBufferHost};
use tether_core::tools::standalone::{NOT_STANDALONE, Refusal};

struct NoBuffer;

#[async_trait]
impl RollingBufferHost for NoBuffer {
    async fn buffer(&self, _: &str, _: &BufferCall) -> Result<BufferResult, String> {
        Err("no frames".into())
    }
}

/// A server with the parts the standalone daemon has. When the daemon gains one, give it to this
/// server too and take its tools off `NOT_STANDALONE`.
fn standalone() -> Harness {
    Harness::with(vec![], |host| {
        host.handoff = None;
        host.headless = true;
        // The settings that change what the daemon does itself (`DaemonAppControl`), and setting
        // up control of real devices.
        host.app = Some(Arc::new(
            tether_core::app_host::fake::FakeAppHost::offering(&[
                "slim_simulators",
                "recording_format",
            ])
            .controlling(),
        ));
        host.rolling_buffer = Some(Arc::new(NoBuffer));
        host.lookin = Some(Arc::new(
            tether_core::lookin::fake::FakeLookinHost::default(),
        ));
        host.prompts = Some(Arc::new(
            tether_core::prompts::fake::FakePromptHost::default(),
        ));
        host.webinspector = Some(Arc::new(
            tether_core::webinspector::fake::FakeWebInspectorHost::default(),
        ));
        host.browser = Some(Arc::new(
            tether_core::browser_host::fake::FakeBrowserHost::default().with_client_management(),
        ));
        // `tether serve --device-sessions`, or a Mac joined to a hub.
        host.holds = Some(Arc::new(
            tether_core::device_holds::fake::FakeDeviceHolds::default(),
        ));
        host.network = Some(Arc::new(
            tether_core::network::fake::FakeNetworkHost::default(),
        ));
        // `tether serve --run-goal`.
        host.goals.set_enabled(true);
        host.build_history = Some(Arc::new(BuildHistory::new(HistoryConfig {
            store: tether_scratch::folder("standalone").join("builds.jsonl"),
            roots: LogRoots::Fixed(Vec::new()),
        })));
    })
}

#[test]
fn what_a_standalone_server_does_not_list_is_on_the_list() {
    let harness = standalone();
    for tool in Tool::ALL {
        let not_listed = NOT_STANDALONE
            .iter()
            .any(|(listed, how, _)| *listed == tool && *how == Refusal::NotListed);
        assert_eq!(
            !harness.host.offers(tool),
            not_listed,
            "{}: a standalone server and NOT_STANDALONE (tools/standalone.rs) disagree. Make the \
             tool work without the app, or list it there with the reason.",
            tool.name()
        );
    }
}

#[tokio::test]
async fn a_listed_tool_that_cannot_work_says_so_when_called() {
    let harness = standalone();
    for (tool, how, _) in NOT_STANDALONE {
        if *how != Refusal::WhenCalled {
            continue;
        }
        let (arguments, says): (Value, &str) = match tool {
            Tool::RequestUser => (json!({"message": "Sign in"}), "Nobody is here to take over"),
            Tool::RequestReview => (
                json!({"message": "Check the screen"}),
                "Nobody is here to review the screen",
            ),
            Tool::OpenWebInspector => (json!({"device": "FAKE-IPHONE"}), "running headless"),
            _ => panic!(
                "{}: add the call that shows its refusal to this test",
                tool.name()
            ),
        };
        let failure = harness.call(tool.name(), arguments).await.unwrap_err();
        assert!(
            failure.to_string().contains(says),
            "{}: {failure}",
            tool.name()
        );
    }
}

#[test]
fn each_entry_is_there_once_and_has_a_reason() {
    for (index, (tool, _, reason)) in NOT_STANDALONE.iter().enumerate() {
        assert!(!reason.is_empty(), "{}", tool.name());
        assert!(
            NOT_STANDALONE[index + 1..]
                .iter()
                .all(|(other, _, _)| other != tool),
            "{} is listed twice",
            tool.name()
        );
    }
}
