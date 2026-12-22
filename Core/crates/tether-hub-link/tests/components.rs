//! iOS runtimes and Android images over the link, against a stand-in hub that says which
//! features it has: what an older hub hears, and what a Mac answers one that asks.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tether_components::Policy;
use tether_components::testing::StandIns;
use tether_hub_link::protocol::{FEATURE_COMPONENTS, PROTOCOL_VERSION};
use tether_hub_link::{
    ComponentOptions, Connector, ConnectorConfig, DeviceSummary, HostActions, MemberRef,
};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

const STEP: Duration = Duration::from_secs(20);

struct Quiet;

#[async_trait::async_trait]
impl HostActions for Quiet {
    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err("no pairing in this test".into())
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        Vec::new()
    }
}

struct Mac {
    hub: TcpListener,
    connector: Connector,
    tools: StandIns,
    _folder: tempfile::TempDir,
}

impl Mac {
    async fn start(policy: Policy) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let tools = StandIns::new(folder.path());
        let hub = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = ConnectorConfig::new(
            format!("http://{}", hub.local_addr().unwrap()),
            "test-only-token",
            "127.0.0.1:9".parse().unwrap(),
        );
        config.load_source = None;
        config.components = Some(ComponentOptions {
            policy,
            accept_android_licences: false,
            tools: tools.tools(),
            folder: folder.path().join("components"),
        });
        let connector = Connector::start(config, Arc::new(Quiet)).unwrap();
        Self {
            hub,
            connector,
            tools,
            _folder: folder,
        }
    }

    /// Takes the Mac's next connection and welcomes it with these features.
    async fn welcome(&self, features: &[&str]) -> Link {
        let (stream, _) = timeout(STEP, self.hub.accept()).await.unwrap().unwrap();
        let mut link = Link(tokio_tungstenite::accept_async(stream).await.unwrap());
        let hello = link.next("hello").await;
        let offered = hello["features"].as_array().unwrap();
        assert!(offered.contains(&json!(FEATURE_COMPONENTS)), "{hello}");
        link.send(&json!({
            "type": "welcome", "protocol": PROTOCOL_VERSION,
            "host_id": "studio", "host_name": "Studio", "features": features,
        }))
        .await;
        link
    }
}

struct Link(WebSocketStream<TcpStream>);

impl Link {
    async fn send(&mut self, message: &Value) {
        self.0
            .send(Message::text(message.to_string()))
            .await
            .unwrap();
    }

    async fn read(&mut self) -> Value {
        loop {
            if let Message::Text(text) = self.0.next().await.unwrap().unwrap() {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    async fn next(&mut self, kind: &str) -> Value {
        self.until(kind, |_| true).await
    }

    async fn until(&mut self, kind: &str, wanted: impl Fn(&Value) -> bool) -> Value {
        timeout(STEP, async {
            loop {
                let message = self.read().await;
                if message["type"] == kind && wanted(&message) {
                    return message;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no {kind}"))
    }
}

fn ask(id: &str, action: &str) -> Value {
    json!({"type": "component", "id": id, "action": action, "platform": "ios",
           "version": "26.0", "origin": "administrator"})
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_hub_hears_nothing_about_components_and_cannot_ask() {
    let mac = Mac::start(Policy::Administrators).await;
    let mut link = mac.welcome(&[]).await;
    link.send(&ask("a1", "install")).await;
    link.send(&ask("a2", "list")).await;
    let heard = timeout(Duration::from_secs(2), async {
        loop {
            let message = link.read().await;
            let kind = message["type"].as_str().unwrap();
            assert!(!kind.starts_with("component"), "{message}");
        }
    });
    assert!(heard.await.is_err(), "the link stayed open");
    assert_eq!(mac.tools.calls(), Vec::<String>::new());
    mac.connector.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_connection_opens_with_the_report_and_a_list_is_answered() {
    let mac = Mac::start(Policy::Administrators).await;
    let mut link = mac.welcome(&[FEATURE_COMPONENTS]).await;
    let report = link.next("components").await;
    assert_eq!(report["policy"], "administrators", "{report}");
    link.send(&ask("b1", "install")).await;
    link.until("components", |report| report["runs"][0]["state"] == "done")
        .await;
    drop(link);

    let mut link = mac.welcome(&[FEATURE_COMPONENTS]).await;
    let report = link.next("components").await;
    assert_eq!(report["runs"][0]["id"], "b1", "{report}");
    assert_eq!(report["runs"][0]["state"], "done", "{report}");
    // The same request again, as after a lost answer, is the same work.
    link.send(&ask("b1", "install")).await;
    link.send(&ask("b2", "list")).await;
    let list = link.next("component_list").await;
    assert_eq!(list["id"], "b2", "{list}");
    assert_eq!(list["rows"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(mac.tools.changes().len(), 1, "{:?}", mac.tools.calls());
    mac.connector.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mac_that_did_not_opt_in_says_so_and_runs_nothing() {
    let mac = Mac::start(Policy::Off).await;
    let mut link = mac.welcome(&[FEATURE_COMPONENTS]).await;
    assert_eq!(link.next("components").await["policy"], "off");
    link.send(&ask("c1", "install")).await;
    let report = link
        .until("components", |report| report["runs"][0]["id"] == "c1")
        .await;
    assert_eq!(report["runs"][0]["state"], "refused", "{report}");
    assert!(report.to_string().contains("installs_off"), "{report}");
    link.send(&ask("c2", "list")).await;
    let list = link.next("component_list").await;
    assert!(list.to_string().contains("installs_off"), "{list}");
    assert_eq!(mac.tools.calls(), Vec::<String>::new());
    mac.connector.stop().await;
}
