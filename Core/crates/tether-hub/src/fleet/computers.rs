//! Which entries of the fleet are one computer.
//!
//! A computer may connect several times, each time under a name and token of its own: a
//! `tether serve` for people beside disposable workers, for example. Each connection offers its
//! own devices, but processor and memory are the computer's, so the hub counts those once.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::numbers::Remembered;
use super::{LiveHost, Shared, lock};

impl LiveHost {
    /// The mark of the computer it runs on ([`tether_hub_link::machine`]). A Mac from before its
    /// hello carried the mark may still send it with its components or its catalog.
    pub(super) fn computer(&self) -> Option<&str> {
        let components = || self.components.as_ref()?.machine.as_deref();
        let catalog = || self.catalog.as_ref()?.report.machine.as_deref();
        self.machine.as_deref().or_else(components).or_else(catalog)
    }
}

impl Shared {
    /// Keeps the mark Mac `id` said hello with.
    pub(crate) fn set_machine(&self, id: &str, connection: u64, mark: Option<String>) {
        if let Some(host) = lock(&self.hosts).get_mut(id)
            && host.connection == connection
        {
            host.machine = mark.filter(|mark| tether_hub_link::machine::valid(mark));
        }
    }
}

/// Gives the rows of `listing` that are connections of one computer the same `computer`: the id
/// of the first of them. One that is away stays with the computer it was on, so that a disposable
/// worker keeps its place between two jobs. A computer with one connection gets none, and the mark
/// itself is told to nobody.
pub(super) fn attach(
    hosts: &HashMap<String, LiveHost>,
    remembered: &Remembered,
    listing: &mut [Value],
) {
    let mut rows: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, row) in listing.iter().enumerate() {
        let mark = row["id"].as_str().and_then(|id| match hosts.get(id) {
            Some(host) => host.computer().map(str::to_owned),
            None => remembered.computer(id),
        });
        if let Some(mark) = mark {
            rows.entry(mark).or_default().push(index);
        }
    }
    for same in rows.into_values().filter(|same| same.len() > 1) {
        let first = listing[same[0]]["id"].clone();
        for index in same {
            listing[index]["computer"] = json!(first);
        }
    }
}
