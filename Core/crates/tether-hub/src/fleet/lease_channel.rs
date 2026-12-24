//! The hub's side of lease channels that lives with the Macs: what each Mac offers, and how a
//! channel circuit is dispatched to the Mac that serves a hold.

use tether_hub_link::HubMessage;
use tether_hub_link::lease::Feature;
use tether_hub_link::protocol::CIRCUIT_CLAIM_TIMEOUT;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::{
    AgentLease, AgentPhase, AgentSlot, Circuit, CircuitError, CircuitWait, HostFeatures, LiveHost,
    MAX_PENDING_CIRCUITS, PendingCircuit, Shared, lock, secrets,
};

/// What a Mac's hello says a lease channel can do there. Adb and commands only on a Mac that gives
/// each device to one agent once: nothing could undo what they change in it.
pub(super) fn features(features: &HostFeatures) -> Vec<Feature> {
    let mut offered = Vec::new();
    if features.lease_files {
        offered.push(Feature::Files);
    }
    if features.lease_ports {
        offered.push(Feature::Ports);
    }
    let disposable = features.agents_only && features.single_use;
    if features.lease_adb && disposable {
        offered.push(Feature::Adb);
    }
    if features.lease_commands && disposable {
        offered.push(Feature::Commands);
    }
    offered
}

/// The hold a lease channel joins: one connection of one Mac, one device at one revision, one
/// agent circuit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChannelTarget {
    pub host: String,
    pub device: String,
    pub revision: String,
    pub connection: u64,
    pub agent_circuit: String,
}

impl AgentLease<'_> {
    /// The hold this lease was dispatched as, once its agent circuit was sent.
    pub(crate) fn channel_target(&self) -> Option<ChannelTarget> {
        Some(ChannelTarget {
            host: self.host.to_owned(),
            device: self.device.to_owned(),
            revision: self.revision.clone(),
            connection: self.connection,
            agent_circuit: lock(&self.agent_circuit).clone()?,
        })
    }
}

impl Shared {
    /// What a lease channel may do on Mac `host` for a token whose pool is Mac `mac`'s.
    pub(super) fn lease_allow(&self, mac: Option<&str>, host: &LiveHost) -> Vec<&'static str> {
        let allowed = self.pools.lease_allow(mac);
        host.lease_features
            .iter()
            .filter(|feature| allowed.is_none_or(|allowed| allowed.contains(feature)))
            .map(|feature| feature.name())
            .collect()
    }

    /// What a lease channel may do on hold `target`: what its Mac offers, narrowed by the
    /// Mac's pool. Never what a device row says, which the Mac wrote. Adb and commands
    /// only on Android.
    pub(crate) fn lease_allowed(&self, target: &ChannelTarget, android: bool) -> Vec<Feature> {
        let fleet = self.fleet();
        let hosts = lock(&self.hosts);
        let Some(host) = hosts.get(&target.host).filter(|host| holds(host, target)) else {
            return Vec::new();
        };
        let mac = fleet
            .team
            .mac_token_ids()
            .find(|(hash, _)| *hash == host.token_hash)
            .map(|(_, id)| id);
        self.lease_allow(mac, host)
            .into_iter()
            .filter_map(Feature::parse)
            .filter(|feature| android || !feature.is_android_only())
            .collect()
    }

    /// Whether Mac `host` itself offers anything for such a device, whatever the pools say.
    pub(crate) fn lease_offered(&self, host: &str, android: bool) -> bool {
        lock(&self.hosts).get(host).is_some_and(|host| {
            let mut offered = host.lease_features.iter();
            offered.any(|feature| android || !feature.is_android_only())
        })
    }

    /// Whether `host` is connected and is not a Mac.
    pub(crate) fn is_without_a_mac(&self, host: &str) -> bool {
        lock(&self.hosts)
            .get(host)
            .is_some_and(|host| !host.system.is_mac())
    }

    /// Whether the hold `target` still stands: the same connection of its Mac, the same device
    /// and revision, held for an agent and not ending.
    pub(crate) fn lease_current(&self, target: &ChannelTarget) -> bool {
        lock(&self.hosts)
            .get(&target.host)
            .is_some_and(|host| holds(host, target))
    }

    /// Ask the Mac serving hold `target` to dial a lease channel circuit, allowing `allow`, and
    /// wait for it. `cancelled` ends the wait, as the hold's end does.
    pub(crate) async fn open_lease_channel(
        &self,
        target: &ChannelTarget,
        allow: Vec<Feature>,
        cancelled: CancellationToken,
    ) -> Result<Circuit, CircuitError> {
        let circuit = secrets::random_secret();
        let (deliver, delivered) = oneshot::channel();
        let claim_by = tokio::time::Instant::now() + CIRCUIT_CLAIM_TIMEOUT;
        {
            let mut hosts = lock(&self.hosts);
            let host = hosts
                .get_mut(&target.host)
                .filter(|host| holds(host, target))
                .ok_or(CircuitError::NotConnected)?;
            if host.pending_circuits >= MAX_PENDING_CIRCUITS {
                return Err(CircuitError::Busy);
            }
            host.sender
                .try_send(HubMessage::OpenLeaseChannel {
                    circuit: circuit.clone(),
                    agent_circuit: target.agent_circuit.clone(),
                    allow,
                })
                .map_err(|_| CircuitError::Busy)?;
            host.pending_circuits += 1;
            lock(&self.circuits).insert(
                circuit.clone(),
                PendingCircuit {
                    host: target.host.clone(),
                    connection: target.connection,
                    cancelled,
                    claim_by,
                    deliver,
                },
            );
        }
        CircuitWait {
            claim_by,
            shared: self,
            host: &target.host,
            connection: target.connection,
            circuit,
            delivered,
            cold: false,
        }
        .receive()
        .await
    }
}

fn holds(host: &LiveHost, target: &ChannelTarget) -> bool {
    host.connection == target.connection
        && !host.cancel.is_cancelled()
        && host.matches_agent(&target.device, &target.revision)
        && matches!(
            host.agent_leases.get(&target.device),
            Some(AgentSlot::Active { revision, phase, cancelled, .. })
                if *revision == target.revision
                    && !matches!(phase, AgentPhase::Reserved)
                    && !cancelled.is_cancelled()
        )
}
