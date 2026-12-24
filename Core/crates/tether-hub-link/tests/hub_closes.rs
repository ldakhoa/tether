//! What the person at a Mac reads when the hub closes the Mac's control channel, and how soon the
//! Mac tries again. The hub is a stand-in that closes with one code and one reason.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tether_hub_link::protocol::{
    CLOSE_PROTOCOL_ERROR, CLOSE_REPLACED, CLOSE_TOKEN_REVOKED, CLOSE_UNSUPPORTED_PROTOCOL,
    CONTROL_PATH, PROTOCOL_VERSION,
};
use tether_hub_link::{
    Connector, ConnectorConfig, DeviceSummary, HostActions, LinkStatus, MemberRef,
    REJECTED_RETRY_DELAY,
};
use tokio::net::TcpListener;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

const STEP: Duration = Duration::from_secs(10);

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

/// Starts a Mac against a hub that, once it has heard the hello (and, with `welcomed`, sent the
/// welcome), closes the link with `code` and `reason`. Returns the status the Mac settles on.
async fn close_with(code: u16, reason: &str, welcomed: bool) -> LinkStatus {
    let hub = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = ConnectorConfig::new(
        format!("http://{}", hub.local_addr().unwrap()),
        "test-only-token",
        "127.0.0.1:9".parse().unwrap(),
    );
    config.load_source = None;
    let connector = Connector::start(config, Arc::new(Quiet)).unwrap();
    let mut status = connector.subscribe();

    let (stream, _) = timeout(STEP, hub.accept()).await.unwrap().unwrap();
    let mut control =
        tokio_tungstenite::accept_hdr_async(stream, |request: &Request, response: Response| {
            assert_eq!(request.uri().path(), CONTROL_PATH);
            Ok(response)
        })
        .await
        .unwrap();
    loop {
        let message = timeout(STEP, control.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Message::Text(text) = message
            && serde_json::from_str::<serde_json::Value>(&text).unwrap()["type"] == "hello"
        {
            break;
        }
    }
    if welcomed {
        let welcome = serde_json::json!({
            "type": "welcome", "protocol": PROTOCOL_VERSION,
            "host_id": "studio", "host_name": "Studio",
        });
        control
            .send(Message::text(welcome.to_string()))
            .await
            .unwrap();
    }
    control
        .send(Message::Close(Some(CloseFrame {
            code: CloseCode::from(code),
            reason: reason.to_owned().into(),
        })))
        .await
        .unwrap();
    let settled = timeout(
        STEP,
        status.wait_for(|status| {
            matches!(
                status,
                LinkStatus::Rejected { .. } | LinkStatus::Disconnected { .. }
            )
        }),
    )
    .await
    .expect("the Mac noticed the close")
    .unwrap()
    .clone();
    connector.stop().await;
    settled
}

#[tokio::test]
async fn a_hub_that_speaks_another_protocol_is_named_with_both_numbers_and_not_retried_soon() {
    let sentence = format!(
        "This hub speaks version {} of the link and the Mac version {}; update the older one.",
        PROTOCOL_VERSION + 1,
        PROTOCOL_VERSION
    );
    assert_eq!(
        refused_for(close_with(CLOSE_UNSUPPORTED_PROTOCOL, &sentence, false).await),
        sentence
    );
    // A hub that gives no reason still gets a sentence a person can act on.
    assert_eq!(
        refused_for(close_with(CLOSE_UNSUPPORTED_PROTOCOL, "", false).await),
        "The hub runs a version of Tether this Mac cannot talk to."
    );
}

/// The reason of a refusal, after checking that the Mac waits for minutes before it asks again
/// (the wait is spread over half to all of [`REJECTED_RETRY_DELAY`] so many Macs do not return
/// at once).
fn refused_for(status: LinkStatus) -> String {
    let LinkStatus::Rejected { reason, retry_in } = status else {
        panic!("not a refusal: {status:?}");
    };
    assert!(
        (REJECTED_RETRY_DELAY / 2..=REJECTED_RETRY_DELAY).contains(&retry_in),
        "{retry_in:?}"
    );
    reason
}

#[tokio::test]
async fn the_other_closes_show_their_reason_or_a_plain_sentence_and_only_refusals_wait_long() {
    for (code, reason, welcomed, shown, refused) in [
        (
            CLOSE_PROTOCOL_ERROR,
            "Unreadable message.",
            true,
            "Unreadable message.",
            false,
        ),
        (
            CLOSE_PROTOCOL_ERROR,
            "Expected hello.",
            false,
            "Expected hello.",
            false,
        ),
        (
            CLOSE_PROTOCOL_ERROR,
            "",
            true,
            "The hub refused a message.",
            false,
        ),
        (
            CloseCode::Away.into(),
            "",
            true,
            "The hub is restarting.",
            false,
        ),
        (
            CLOSE_TOKEN_REVOKED,
            "",
            false,
            "The hub no longer accepts this token.",
            true,
        ),
        (
            CLOSE_REPLACED,
            "",
            true,
            "Another connection with this Mac's token took its place on the hub.",
            true,
        ),
        (4999, "", true, "The hub closed the link.", false),
    ] {
        let settled = close_with(code, reason, welcomed).await;
        match (settled, refused) {
            (rejected @ LinkStatus::Rejected { .. }, true) => {
                assert_eq!(refused_for(rejected), shown, "code {code}");
            }
            (LinkStatus::Disconnected { reason, retry_in }, false) => {
                assert_eq!(reason, shown, "code {code}");
                assert!(
                    retry_in <= Duration::from_secs(30),
                    "code {code}: {retry_in:?}"
                );
            }
            (other, _) => panic!("code {code}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn the_guide_quotes_what_a_mac_says_when_another_took_its_place() {
    let said = refused_for(close_with(CLOSE_REPLACED, "", true).await);
    let guide = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/fleet-macs.md"),
    )
    .unwrap();
    // The sentence may be wrapped anywhere.
    let guide = guide.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        guide.contains(&said),
        "docs/fleet-macs.md does not quote: {said}"
    );
}
