//! Which connection of a computer installs systems for the devices its workers make.
//!
//! A worker that makes a device for a booking is a Mac of its own to the hub, and so is the
//! Tether on the same computer that installs runtimes and images. Both send the computer's mark
//! ([`tether_hub_link::machine`]), and that is what brings them together here.

use std::collections::{HashMap, HashSet};

use tether_components::Policy;

use super::{Shared, lock};

/// Who installs systems on one computer.
pub(crate) struct Installer {
    pub mac: String,
    /// Whether that Mac serves bookings.
    pub serves: bool,
    /// Whether no pool keeps bookings from it.
    pub pool: bool,
}

impl Shared {
    /// The connected Macs that take requests about components, by the mark of the computer.
    pub(crate) fn installers(&self) -> HashMap<String, Installer> {
        let fleet = self.fleet();
        let macs: HashMap<_, _> = fleet.pool_macs().collect();
        let rules = self.pools();
        let mut found: HashMap<String, Installer> = HashMap::new();
        for (id, host) in lock(&self.hosts).iter() {
            let Some(report) = host
                .components
                .as_ref()
                .filter(|_| !host.cancel.is_cancelled())
            else {
                continue;
            };
            let Some(mark) = &report.machine else {
                continue;
            };
            let own = Installer {
                mac: id.clone(),
                serves: report.policy == Policy::Bookings.as_str(),
                pool: rules.downloads(macs.get(host.token_hash.as_str()).copied()),
            };
            match found.get_mut(mark) {
                None => {
                    found.insert(mark.clone(), own);
                }
                // Two accounts of one computer: one that serves bookings, else the first by id,
                // and what either pool forbids stays forbidden.
                Some(other) => {
                    let pool = own.pool && other.pool;
                    if (!own.serves, &own.mac) < (!other.serves, &other.mac) {
                        *other = own;
                    }
                    other.pool = pool;
                }
            }
        }
        found
    }

    /// The connected Macs whose pool lets no booking have a system installed for them.
    pub(crate) fn without_downloads(&self) -> HashSet<String> {
        let fleet = self.fleet();
        let macs: HashMap<_, _> = fleet.pool_macs().collect();
        let rules = self.pools();
        (lock(&self.hosts).iter())
            .filter(|(_, host)| !rules.downloads(macs.get(host.token_hash.as_str()).copied()))
            .map(|(id, _)| id.clone())
            .collect()
    }
}
