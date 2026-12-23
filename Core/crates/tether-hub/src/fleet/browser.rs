//! A browser keeps a bounded draft locally. The hub only confirms who
//! still has the same session. A context is never an access credential.
use super::{DeviceSummary, HOLDER_MEMBER, LiveHost, Member, Shared, host_current, lock, secrets};
use tether_hub_link::protocol::SESSION_HELD;

impl LiveHost {
    pub(super) fn browser_device(&self, device: &str) -> Option<&DeviceSummary> {
        if !self.sessions || self.browser_disabled || self.cancel.is_cancelled() {
            return None;
        }
        let mut matches = self.devices.iter().filter(|row| row.id == device);
        let row = matches.next()?;
        (matches.next().is_none()
            && row.unavailable_reason.is_none()
            && row.state != "unavailable"
            && !self.agent_leases.contains_key(device))
        .then_some(row)
    }
}

pub(super) fn holds(row: &DeviceSummary, member: &Member, session: &str) -> bool {
    row.session.as_ref().is_some_and(|hold| {
        !session.is_empty()
            && hold.id.as_deref() == Some(session)
            && hold.holder == HOLDER_MEMBER
            && hold.state == SESSION_HELD
            && hold
                .member
                .as_ref()
                .is_some_and(|owner| owner.id == member.id)
    })
}

pub(crate) enum Capture {
    Disabled,
    Enabled(String),
}

impl Shared {
    /// The ABIs whose native code this device runs, its own first; none when its host does not
    /// say. The capability for a single ABI comes before the measured list, because an older
    /// image also lists 32-bit code that its processor does not run.
    pub(crate) fn abis(&self, id: &str, device: &str) -> Vec<String> {
        use tether_hub_link::device_filter::{ARM64_ONLY, X86_ONLY};
        let hosts = lock(&self.hosts);
        let row = hosts
            .get(id)
            .and_then(|host| host.devices.iter().find(|row| row.id == device));
        let Some(row) = row else {
            return Vec::new();
        };
        [(ARM64_ONLY, "arm64-v8a"), (X86_ONLY, "x86_64")]
            .into_iter()
            .find(|(name, _)| row.capabilities.contains(name))
            .map_or_else(|| row.traits.abi.clone(), |(_, abi)| vec![abi.to_owned()])
    }

    pub(crate) fn manual_capture(
        &self,
        member: &Member,
        cookie: &str,
        id: &str,
        device: &str,
        session: &str,
    ) -> Option<Capture> {
        let registry = lock(&self.registry);
        let team = &registry.fleet.team;
        if member.cancel.is_cancelled() || team.actor(&member.key).is_none() {
            return None;
        }
        let hosts = lock(&self.hosts);
        let host = hosts.get(id)?;
        let row = host.browser_device(device)?;
        if !host_current(&registry.fleet, id, &host.token_hash)
            || row.state != "booted"
            || !holds(row, member, session)
        {
            return None;
        }
        let Some(period) = team.capture_period(&member.key) else {
            return Some(Capture::Disabled);
        };
        // Include the sign-in, host connection, opt-in period and original
        // grant. Identical display names or device IDs confer no continuity.
        let scope = serde_json::to_string(&(
            &host.browser_epoch,
            period,
            secrets::hash(cookie),
            &member.id,
            id,
            device,
            session,
            row.session.as_ref()?.since,
        ))
        .ok()?;
        Some(Capture::Enabled(secrets::hash(&scope)))
    }
}
