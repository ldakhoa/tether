//! The link from this Mac to a fleet hub, for Swift: `tether_hub_link::Connector` behind an
//! exported object, with the foreign trait the program that serves the browser page implements
//! (`HubLink` in `Packages/TetherAgent/Sources/TetherHubLink`, over a `RemoteControlServer`).
//!
//! The connector dials the hub, reports the devices, answers pairing requests through
//! [`FfiHubLinkHost`] and connects the circuits the hub asks for to the page server on this Mac's
//! loopback interface. It runs on the core runtime ([`crate::runtime`]) until
//! [`FfiHubLink::stop`] or until the object is dropped.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tether_hub_link::protocol::{
    HOLDER_AGENT, HOLDER_LOCAL, HOLDER_MEMBER, SESSION_HELD, SESSION_WAITING,
};
use tether_hub_link::{
    Connector, ConnectorConfig, DeviceSummary, HostActions, LinkStatus, MemberRef, SessionSummary,
};

use crate::{on_runtime, runtime};

/// How to reach the hub and the page server the hub's circuits go to. It is not `Debug`: the
/// token must never reach a log.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHubLinkConfig {
    /// The hub's origin, `https://fleet.example.com`, or `http://` with a loopback address.
    pub hub: String,
    /// This Mac's host token, as `tether-hub host add` printed it.
    pub token: String,
    /// The port of the browser page server on this Mac's loopback interface (`127.0.0.1`).
    pub page_port: u16,
    /// Whether this Mac keeps one person per device. A hub that shows sessions is then told who
    /// holds each device ([`FfiHubDevice::session`]) and names the member of each pairing.
    pub sessions: bool,
}

/// Checks a hub address as the link will read it and returns the hub's origin, such as
/// `https://fleet.example.com`, or a sentence saying what is wrong with it.
#[uniffi::export]
pub fn hub_origin(address: String) -> Result<String, FfiHubLinkError> {
    tether_hub_link::HubAddress::parse(&address)
        .map(|address| address.origin())
        .map_err(|error| FfiHubLinkError::Refused {
            message: error.to_string(),
        })
}

/// One device as the hub lists it; see `tether_hub_link::DeviceSummary` for the values.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHubDevice {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub platform: String,
    pub os_version: Option<String>,
    pub state: String,
    /// Who holds the device, on a Mac that keeps sessions; none when it is free.
    pub session: Option<FfiHubSession>,
}

/// A member of the fleet, as the hub names them. The Mac trusts the hub about who its members
/// are.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFleetMember {
    /// The hub's stable identifier for the member.
    pub id: String,
    pub name: String,
}

/// Who holds a device.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHubHolder {
    /// A member of the fleet.
    Member { member: FfiFleetMember },
    /// Someone who paired at the Mac itself: never named to the hub.
    Local,
    /// An agent, through the Mac's MCP server or the `tether` command.
    Agent,
}

/// A device's session as the hub is told it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHubSession {
    pub holder: FfiHubHolder,
    /// When it started, in seconds since 1970.
    pub since: i64,
    /// While the holder is away: when the session ends unless they come back, in seconds since
    /// 1970. None while they are connected.
    pub waiting_until: Option<i64>,
}

impl From<FfiHubSession> for SessionSummary {
    fn from(session: FfiHubSession) -> Self {
        let (holder, member) = match session.holder {
            FfiHubHolder::Member { member } => (
                HOLDER_MEMBER,
                Some(MemberRef {
                    id: member.id,
                    name: member.name,
                }),
            ),
            FfiHubHolder::Local => (HOLDER_LOCAL, None),
            FfiHubHolder::Agent => (HOLDER_AGENT, None),
        };
        SessionSummary {
            state: if session.waiting_until.is_some() {
                SESSION_WAITING
            } else {
                SESSION_HELD
            }
            .into(),
            holder: holder.into(),
            member,
            since: session.since,
            until: session.waiting_until,
        }
    }
}

/// The state of the link.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHubLinkStatus {
    /// Opening the link, the first time or again.
    Connecting,
    /// The hub took this Mac, under this id and name.
    Connected { host_id: String, host_name: String },
    /// The hub refused this Mac (an unknown or removed token, a version it does not speak, or
    /// another Mac with the same token). The sentence says what to do; the link tries again only
    /// after `retry_in`, which is minutes.
    Refused { reason: String, retry_in: Duration },
    /// The link failed or dropped; it tries again after `retry_in`.
    Disconnected { reason: String, retry_in: Duration },
    /// [`FfiHubLink::stop`] was called.
    Stopped,
}

impl From<LinkStatus> for FfiHubLinkStatus {
    fn from(status: LinkStatus) -> Self {
        match status {
            LinkStatus::Connecting => Self::Connecting,
            LinkStatus::Connected { host_id, host_name } => Self::Connected { host_id, host_name },
            LinkStatus::Rejected { reason, retry_in } => Self::Refused { reason, retry_in },
            LinkStatus::Disconnected { reason, retry_in } => {
                Self::Disconnected { reason, retry_in }
            }
            LinkStatus::Stopped => Self::Stopped,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiHubLinkError {
    /// The link could not start, or this Mac would not open a pairing; the message says why.
    #[error("{message}")]
    Refused { message: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiHubLinkError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Refused {
            message: format!("The Mac failed unexpectedly: {}", error.reason),
        }
    }
}

/// What this Mac does for the hub, implemented in Swift. The async methods may be called several
/// at once, from any thread.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiHubLinkHost: Send + Sync {
    /// Opens a pairing for one browser and returns its code. `requester` names the member and
    /// their browser as the hub reports them, such as "Test team (Chrome on Mac)". `member` is
    /// who the member is, to keep with the pairing; a hub from before sessions gives none, and
    /// the pairing is then a person of its own.
    async fn start_pairing(
        &self,
        requester: String,
        member: Option<FfiFleetMember>,
    ) -> Result<String, FfiHubLinkError>;

    /// The devices now.
    async fn devices(&self) -> Vec<FfiHubDevice>;

    /// The hub keeps this grace period, in seconds, for device sessions on every Mac of the
    /// fleet. Called after each welcome from a hub that shows sessions, when
    /// [`FfiHubLinkConfig::sessions`] is on.
    async fn session_grace(&self, seconds: u64);

    /// The ids of every member of the fleet now: end the sessions of members not among them.
    /// Called in order, one at a time, when [`FfiHubLinkConfig::sessions`] is on.
    async fn members(&self, ids: Vec<String>);

    /// The link's state changed. Called on a Rust thread, in order; must return quickly.
    fn status_changed(&self, status: FfiHubLinkStatus);
}

struct Actions(Arc<dyn FfiHubLinkHost>);

#[async_trait]
impl HostActions for Actions {
    async fn start_pairing(
        &self,
        requester: &str,
        member: Option<MemberRef>,
    ) -> Result<String, String> {
        let member = member.map(|member| FfiFleetMember {
            id: member.id,
            name: member.name,
        });
        self.0
            .start_pairing(requester.to_owned(), member)
            .await
            .map_err(|FfiHubLinkError::Refused { message }| message)
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        self.0
            .devices()
            .await
            .into_iter()
            .map(|device| {
                DeviceSummary {
                    id: device.id,
                    name: device.name,
                    kind: device.kind,
                    platform: device.platform,
                    os_version: device.os_version,
                    state: device.state,
                    session: device.session.map(SessionSummary::from),
                }
                .truncated()
            })
            .collect()
    }

    async fn session_grace(&self, grace: Duration) {
        self.0.session_grace(grace.as_secs()).await;
    }

    async fn members(&self, members: Vec<String>) {
        self.0.members(members).await;
    }
}

/// A running link to a hub. Dropping it stops the link, as [`FfiHubLink::stop`] does without
/// waiting.
#[derive(uniffi::Object)]
pub struct FfiHubLink {
    connector: Mutex<Option<Connector>>,
}

#[uniffi::export]
impl FfiHubLink {
    /// Checks the configuration and starts the link. `host` hears every status change, starting
    /// with `Connecting`, until `Stopped`.
    #[uniffi::constructor]
    pub fn start(
        config: FfiHubLinkConfig,
        host: Arc<dyn FfiHubLinkHost>,
    ) -> Result<Arc<Self>, FfiHubLinkError> {
        let page = SocketAddr::from((Ipv4Addr::LOCALHOST, config.page_port));
        let mut connector_config = ConnectorConfig::new(config.hub, config.token, page);
        // The core and the programs around it share one version.
        connector_config.tether_version = env!("CARGO_PKG_VERSION").into();
        // Swift reports device changes as they happen (`devices_changed`).
        connector_config.device_poll_interval = None;
        connector_config.sessions = config.sessions;
        let _entered = runtime().enter();
        let connector = Connector::start(connector_config, Arc::new(Actions(host.clone())))
            .map_err(|error| FfiHubLinkError::Refused {
                message: error.to_string(),
            })?;
        let mut updates = connector.subscribe();
        // Reports every change until the link stops; ends with the connector's task.
        runtime().spawn(async move {
            loop {
                let status = updates.borrow_and_update().clone();
                let stopped = status == LinkStatus::Stopped;
                host.status_changed(status.into());
                if stopped {
                    return;
                }
                if updates.changed().await.is_err() {
                    // The connector was dropped without stopping: say it for it.
                    host.status_changed(FfiHubLinkStatus::Stopped);
                    return;
                }
            }
        });
        Ok(Arc::new(Self {
            connector: Mutex::new(Some(connector)),
        }))
    }

    /// The link's state now.
    pub fn status(&self) -> FfiHubLinkStatus {
        self.lock()
            .as_ref()
            .map_or(FfiHubLinkStatus::Stopped, |connector| {
                connector.status().into()
            })
    }

    /// Asks the link to read the host's devices now and send them to the hub if they changed.
    pub fn devices_changed(&self) {
        if let Some(connector) = self.lock().as_ref() {
            connector.devices_changed();
        }
    }

    /// Closes the link and every circuit, and returns once they are closed. The hub shows this Mac
    /// as not connected at once. Calling it again does nothing.
    pub async fn stop(&self) {
        let connector = self.lock().take();
        if let Some(connector) = connector {
            on_runtime(connector.stop()).await;
        }
    }
}

impl FfiHubLink {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Connector>> {
        self.connector
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::*;

    struct Recorder {
        statuses: mpsc::UnboundedSender<FfiHubLinkStatus>,
        refuses: bool,
        members: std::sync::Mutex<Vec<Option<FfiFleetMember>>>,
    }

    impl Recorder {
        fn new(statuses: mpsc::UnboundedSender<FfiHubLinkStatus>, refuses: bool) -> Self {
            Self {
                statuses,
                refuses,
                members: std::sync::Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl FfiHubLinkHost for Recorder {
        async fn start_pairing(
            &self,
            requester: String,
            member: Option<FfiFleetMember>,
        ) -> Result<String, FfiHubLinkError> {
            self.members.lock().unwrap().push(member);
            if self.refuses {
                Err(FfiHubLinkError::Refused {
                    message: format!("Not now, {requester}."),
                })
            } else {
                Ok("123456".into())
            }
        }

        async fn devices(&self) -> Vec<FfiHubDevice> {
            vec![FfiHubDevice {
                id: "00000000-0000-0000-0000-00000000A001".into(),
                name: "Test iPhone ".to_owned() + &"x".repeat(300),
                kind: "simulator".into(),
                platform: "iOS".into(),
                os_version: Some("26.3".into()),
                state: "booted".into(),
                session: Some(FfiHubSession {
                    holder: FfiHubHolder::Member {
                        member: FfiFleetMember {
                            id: "m_1".into(),
                            name: "Test team".into(),
                        },
                    },
                    since: 1_800_000_000,
                    waiting_until: Some(1_800_000_300),
                }),
            }]
        }

        async fn session_grace(&self, _: u64) {}

        async fn members(&self, _: Vec<String>) {}

        fn status_changed(&self, status: FfiHubLinkStatus) {
            let _ = self.statuses.send(status);
        }
    }

    async fn next_status(
        heard: &mut mpsc::UnboundedReceiver<FfiHubLinkStatus>,
    ) -> FfiHubLinkStatus {
        tokio::time::timeout(Duration::from_secs(10), heard.recv())
            .await
            .expect("a status in time")
            .expect("the link reports")
    }

    fn config(hub: &str) -> FfiHubLinkConfig {
        FfiHubLinkConfig {
            hub: hub.into(),
            token: "thub_host_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into(),
            page_port: 48632,
            sessions: true,
        }
    }

    #[test]
    fn reads_a_hub_address_as_the_link_does() {
        assert_eq!(
            hub_origin("https://fleet.example.com/".into()),
            Ok("https://fleet.example.com".into())
        );
        assert_eq!(
            hub_origin("http://127.0.0.1:8080".into()),
            Ok("http://127.0.0.1:8080".into())
        );
        assert!(hub_origin("http://fleet.example.com".into()).is_err());
        assert!(hub_origin("fleet.example.com".into()).is_err());
    }

    #[test]
    fn refuses_an_address_the_link_cannot_use() {
        let (statuses, _) = mpsc::unbounded_channel();
        let host = Arc::new(Recorder::new(statuses, false));
        let error = FfiHubLink::start(config("http://fleet.example.com"), host.clone())
            .err()
            .expect("plain HTTP off this Mac is refused");
        assert!(error.to_string().contains("https"), "{error}");
        let mut empty = config("https://fleet.example.com");
        empty.token = " ".into();
        assert!(FfiHubLink::start(empty, host).is_err());
    }

    #[test]
    fn reports_each_status_until_it_is_stopped() {
        // A port nothing listens on: the link fails, says why and waits to try again.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let (statuses, mut heard) = mpsc::unbounded_channel();
        let link = FfiHubLink::start(
            config(&format!("http://127.0.0.1:{port}")),
            Arc::new(Recorder::new(statuses, false)),
        )
        .unwrap();
        runtime().block_on(async {
            assert_eq!(next_status(&mut heard).await, FfiHubLinkStatus::Connecting);
            match next_status(&mut heard).await {
                FfiHubLinkStatus::Disconnected { reason, retry_in } => {
                    assert!(!reason.is_empty());
                    assert!(retry_in > Duration::ZERO);
                }
                other => panic!("expected a dropped link, not {other:?}"),
            }
            link.stop().await;
            link.stop().await;
            assert_eq!(link.status(), FfiHubLinkStatus::Stopped);
            let mut last = None;
            while let Ok(Some(status)) =
                tokio::time::timeout(Duration::from_secs(2), heard.recv()).await
            {
                last = Some(status);
            }
            assert_eq!(last, Some(FfiHubLinkStatus::Stopped));
        });
    }

    #[test]
    fn passes_pairing_and_devices_through() {
        let (statuses, _) = mpsc::unbounded_channel();
        let recorder = Arc::new(Recorder::new(statuses.clone(), false));
        let actions = Actions(recorder.clone());
        let refusing = Actions(Arc::new(Recorder::new(statuses, true)));
        runtime().block_on(async {
            assert_eq!(
                actions
                    .start_pairing(
                        "Test team (Chrome on Mac)",
                        Some(MemberRef {
                            id: "m_1".into(),
                            name: "Test team".into()
                        })
                    )
                    .await,
                Ok("123456".to_owned())
            );
            assert_eq!(
                *recorder.members.lock().unwrap(),
                [Some(FfiFleetMember {
                    id: "m_1".into(),
                    name: "Test team".into()
                })]
            );
            assert_eq!(
                refusing.start_pairing("Test team", None).await,
                Err("Not now, Test team.".to_owned())
            );
            let devices = actions.devices().await;
            assert_eq!(devices.len(), 1);
            assert_eq!(devices[0].os_version.as_deref(), Some("26.3"));
            // A session goes to the hub with its state named.
            let session = devices[0].session.as_ref().unwrap();
            assert_eq!(
                (session.state.as_str(), session.holder.as_str()),
                (SESSION_WAITING, HOLDER_MEMBER)
            );
            assert_eq!(session.until, Some(1_800_000_300));
            // Long names are cut to what the hub keeps.
            assert_eq!(
                devices[0].name.chars().count(),
                tether_hub_link::protocol::MAX_FIELD_CHARS
            );
        });
    }
}
