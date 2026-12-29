//! The hub's side of lease channels and screens that lives with the Macs: what each Mac offers,
//! and how a hold's circuit is dispatched to the Mac that serves it.

use tether_hub_link::HubMessage;
use tether_hub_link::lease::port_list::PortList;
use tether_hub_link::lease::{Feature, screen};
use tether_hub_link::protocol::CIRCUIT_CLAIM_TIMEOUT;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::store::Fleet;

use super::pools::Pools;
use super::{
    AgentLease, AgentPhase, AgentSlot, Circuit, CircuitError, CircuitWait, HostFeatures, LiveHost,
    MAX_PENDING_CIRCUITS, PendingCircuit, Shared, lock, secrets,
};

/// What a Mac's hello says a hold can do there beside its tools. Adb and commands only on a Mac
/// that gives each device to one agent once: nothing could undo what they change in it. Egress
/// only there too: a device that stays has apps in it whose traffic is no client's to see.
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
    if features.lease_screen {
        offered.push(Feature::Screen);
    }
    if features.lease_egress && features.lease_ports && disposable {
        offered.push(Feature::Egress);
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
    /// What to offer before dispatch. The listing may already be using a newer pool.
    /// A reservation describes the route but cannot open a channel.
    pub(crate) fn reserved_metro(&self) -> bool {
        let registry = lock(&self.shared.registry);
        let hosts = lock(&self.shared.hosts);
        let Some(host) = hosts.get(self.host) else {
            return false;
        };
        let Some(AgentSlot::Active {
            purpose: super::AgentPurpose::Automation,
            phase: AgentPhase::Reserved,
            revision,
            rules,
            cancelled,
            ..
        }) = host.agent_leases.get(self.device)
        else {
            return false;
        };
        let mac = Shared::mac_id(&registry.fleet, host);
        host.connection == self.connection
            && !self.disconnected.is_cancelled()
            && !self.expired()
            && !cancelled.is_cancelled()
            && revision == &self.revision
            && host.matches_agent(self.device, revision)
            && super::host_current(&registry.fleet, self.host, &host.token_hash)
            && Shared::metro_port(rules, mac, host)
            && Shared::lease_allow(rules, mac, host).contains(&Feature::Ports.name())
    }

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
    /// What a hold may do beside its tools on Mac `host` by the pools in `rules`, in which the Mac
    /// is `mac`. A pool that names ports gives none to a Mac too old to check them, and egress
    /// nowhere: all of a device's web traffic is more than the ports it names.
    pub(super) fn lease_allow(
        rules: &Pools,
        mac: Option<&str>,
        host: &LiveHost,
    ) -> Vec<&'static str> {
        let allowed = rules.lease_allow(mac);
        let named = rules.lease_ports(mac).is_some();
        let unchecked = named && !host.lease_port_list;
        host.lease_features
            .iter()
            .filter(|feature| allowed.is_none_or(|allowed| allowed.contains(feature)))
            .filter(|&&feature| !(unchecked && feature == Feature::Ports))
            .filter(|&&feature| !(named && feature == Feature::Egress))
            .map(|feature| feature.name())
            .collect()
    }

    /// The additional port restriction for Metro. The hold must also allow ports.
    pub(super) fn metro_port(rules: &Pools, mac: Option<&str>, host: &LiveHost) -> bool {
        host.lease_metro
            && rules
                .lease_ports(mac)
                .is_none_or(|ports| ports.contains(tether_hub_link::protocol::METRO_PORT))
    }

    /// What a pool row calls the Mac of `host`.
    pub(super) fn mac_id<'a>(fleet: &'a Fleet, host: &LiveHost) -> Option<&'a str> {
        fleet
            .pool_macs()
            .find(|(hash, _)| *hash == host.token_hash)
            .map(|(_, id)| id)
    }

    /// The ports the pool of the Mac of hold `target` names for its channel, or None for any.
    fn pool_ports(&self, target: &ChannelTarget) -> Option<PortList> {
        let fleet = self.fleet();
        let hosts = lock(&self.hosts);
        let host = hosts.get(&target.host)?;
        let mac = Self::mac_id(&fleet, host);
        self.rules_of(host, &target.device)
            .lease_ports(mac)
            .cloned()
    }

    /// Whether the hold `target` gets no ports only because its pool names ports and its Mac
    /// is too old to check them.
    pub(crate) fn lease_ports_unchecked(&self, target: &ChannelTarget) -> bool {
        let fleet = self.fleet();
        let hosts = lock(&self.hosts);
        let Some(host) = hosts.get(&target.host) else {
            return false;
        };
        let mac = Self::mac_id(&fleet, host);
        let rules = self.rules_of(host, &target.device);
        let allowed = rules.lease_allow(mac);
        host.lease_features.contains(&Feature::Ports)
            && !host.lease_port_list
            && allowed.is_none_or(|allowed| allowed.contains(&Feature::Ports))
            && rules.lease_ports(mac).is_some()
    }

    /// What hold `target` may do beside its tools: what its Mac offers, narrowed by the
    /// Mac's pool. Never what a device row says, which the Mac wrote. Adb, commands and egress
    /// only on Android.
    pub(crate) fn lease_allowed(&self, target: &ChannelTarget, android: bool) -> Vec<Feature> {
        self.lease_permissions(target, android).0
    }

    /// Resolve the channel features and Metro port against the same hold and pool snapshot.
    pub(crate) fn lease_permissions(
        &self,
        target: &ChannelTarget,
        android: bool,
    ) -> (Vec<Feature>, bool) {
        let fleet = self.fleet();
        let hosts = lock(&self.hosts);
        let Some(host) = hosts.get(&target.host).filter(|host| holds(host, target)) else {
            return (Vec::new(), false);
        };
        let rules = self.rules_of(host, &target.device);
        let mac = Self::mac_id(&fleet, host);
        let allow = Self::lease_allow(&rules, mac, host)
            .into_iter()
            .filter_map(Feature::parse)
            .filter(|feature| android || !feature.is_android_only())
            .collect();
        (allow, Self::metro_port(&rules, mac, host))
    }

    /// Whether Mac `host` itself offers anything of what is `wanted`, whatever the pools say.
    pub(crate) fn lease_offered(&self, host: &str, wanted: impl Fn(Feature) -> bool) -> bool {
        lock(&self.hosts)
            .get(host)
            .is_some_and(|host| host.lease_features.iter().any(|&feature| wanted(feature)))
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
        let agent_circuit = target.agent_circuit.clone();
        let ports = self.pool_ports(target);
        self.open_hold_circuit(target, cancelled, |circuit| HubMessage::OpenLeaseChannel {
            circuit,
            agent_circuit,
            allow,
            ports,
        })
        .await
    }

    /// Ask the Mac serving hold `target` to dial a circuit for its screen, as
    /// [`Self::open_lease_channel`] does for its channel.
    pub(crate) async fn open_lease_screen(
        &self,
        target: &ChannelTarget,
        options: screen::Options,
        cancelled: CancellationToken,
    ) -> Result<Circuit, CircuitError> {
        let agent_circuit = target.agent_circuit.clone();
        self.open_hold_circuit(target, cancelled, |circuit| HubMessage::OpenLeaseScreen {
            circuit,
            agent_circuit,
            jpeg_fps: options.jpeg_fps,
        })
        .await
    }

    async fn open_hold_circuit(
        &self,
        target: &ChannelTarget,
        cancelled: CancellationToken,
        message: impl FnOnce(String) -> HubMessage,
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
                .try_send(message(circuit.clone()))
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

#[cfg(test)]
mod tests {
    use super::super::lab_tests::{connect, lab_features, lab_hub, row};
    use super::*;

    /// A pool that names ports gives them only to a Mac that checks the list, and sends it
    /// with each channel.
    #[tokio::test]
    async fn a_pools_port_list_reaches_the_mac_and_an_older_mac_gets_no_ports() {
        let pool = |mac: &str, token: &str| {
            serde_json::json!([{"mac": mac, "mode": "agents_only", "tokens": [token],
                "limits": {"ports": [8081, "3000-3999"]}}])
        };
        for checks in [true, false] {
            let hub = lab_hub(Some(&pool));
            let features = HostFeatures {
                lease_files: true,
                lease_ports: true,
                lease_port_list: checks,
                // More than the ports of a list, so a pool with one leaves it out.
                lease_egress: true,
                ..lab_features()
            };
            let _receiver = connect(&hub, features, vec![row("SIM", "simulator", None)]);
            let listing = hub.shared.agent_listing(&hub.hash);
            let mac = listing
                .iter()
                .find(|host| host["id"] == hub.mac.as_str())
                .unwrap();
            let offered = match checks {
                true => serde_json::json!(["files", "ports"]),
                false => serde_json::json!(["files"]),
            };
            assert_eq!(mac["lease_allow"], offered);
            let target = ChannelTarget {
                host: hub.mac.clone(),
                device: "SIM".into(),
                revision: String::new(),
                connection: 0,
                agent_circuit: String::new(),
            };
            assert_eq!(hub.shared.lease_ports_unchecked(&target), !checks);
            assert_eq!(
                hub.shared.pool_ports(&target),
                Some(PortList::parse("8081,3000-3999").unwrap())
            );
        }
    }
}
