//! The device pools in force. A running hub follows `device-pools.json`: a changed file that can
//! be used replaces all rules at once, so there is never a moment without them. A file that is
//! refused, or one that is gone, leaves the rules as they are. That matters most for a file that
//! is gone: no file means that every token reaches every Mac, and an editor that takes the old
//! file away before it puts the new one there must not open the fleet in between.
//!
//! What was granted stays: a hold keeps the rules it was granted under
//! ([`super::super::AgentSlot::Active`]). A booking that waits is asked again at once, the way it
//! is when a device gets other tags.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::super::{AgentSlot, LiveHost, Shared, lock};
use super::{FILE, Pools};
use crate::journal::{Detail, Event};
use crate::store::{Stamp, stamp};

/// The rules in force and the file they follow.
pub(in crate::fleet) struct Live {
    current: Arc<Pools>,
    /// Which rules these are: another number after each change.
    number: u64,
    seen: Stamp,
    /// Why the file is refused, while it is.
    failing: Option<String>,
}

/// What a look at the file found.
pub(super) enum Followed {
    Same,
    /// Other rules are in force.
    Applied,
    /// The rules are the same, and a refused file can be used again.
    Restored,
    /// The changed file is refused and the last good rules stay. Told once for each reason.
    Refused(String),
}

impl Live {
    /// The active rules while a grant holds the pool lock through dispatch.
    pub(in crate::fleet) fn rules(&self) -> &Arc<Pools> {
        &self.current
    }

    /// The rules a hub starts with. A file it cannot use stops the start.
    pub(in crate::fleet) fn start(folder: &Path, required: bool) -> io::Result<Self> {
        let seen = stamp(&folder.join(FILE));
        Ok(Self {
            current: Arc::new(Pools::load(folder, required)?),
            number: 0,
            seen,
            failing: None,
        })
    }

    /// Reads the file again if it changed.
    pub(super) fn follow(&mut self, folder: &Path) -> Followed {
        let now = stamp(&folder.join(FILE));
        if self.seen == now {
            return Followed::Same;
        }
        self.seen = now;
        let read = if self.seen.is_none() && self.current.configured() {
            Err(format!(
                "{FILE} is gone. The hub keeps the rules it had until it starts again."
            ))
        } else {
            Pools::load(folder, false).map_err(|error| match error.kind() {
                io::ErrorKind::InvalidData => error.to_string(),
                _ => format!("Could not read {FILE}."),
            })
        };
        match read {
            Ok(pools) => {
                let restored = self.failing.take().is_some();
                if *self.current != pools {
                    self.current = Arc::new(pools);
                    self.number += 1;
                    Followed::Applied
                } else if restored {
                    Followed::Restored
                } else {
                    Followed::Same
                }
            }
            Err(message) if self.failing.as_ref() != Some(&message) => {
                self.failing = Some(message.clone());
                Followed::Refused(message)
            }
            Err(_) => Followed::Same,
        }
    }
}

impl Shared {
    /// The device pools in force. Whoever asks more than one thing asks one answer of this, so
    /// that all of it is from the same rules.
    pub(in crate::fleet) fn pools(&self) -> Arc<Pools> {
        lock(&self.pools).current.clone()
    }

    /// Which rules are in force, to tell later whether others are.
    pub(crate) fn pool_rules(&self) -> u64 {
        lock(&self.pools).number
    }

    /// Why the hub refused `device-pools.json` as it is now, if it did.
    pub(crate) fn pools_refused(&self) -> Option<String> {
        lock(&self.pools).failing.clone()
    }

    /// The rules the hold of `device` was granted under. Without a hold, the ones in force.
    pub(in crate::fleet) fn rules_of(&self, host: &LiveHost, device: &str) -> Arc<Pools> {
        match host.agent_leases.get(device) {
            Some(AgentSlot::Active { rules, .. }) => rules.clone(),
            _ => self.pools(),
        }
    }

    /// The longest hold the pool of Mac `host` allows now. None is no limit of a pool.
    pub(crate) fn pool_limit(&self, host: &str) -> Option<Duration> {
        let fleet = self.fleet();
        let hosts = lock(&self.hosts);
        let mac = Self::mac_id(&fleet, hosts.get(host)?);
        let limit = self.pools().max_lease_seconds(mac)?;
        Some(Duration::from_secs(limit.get().into()))
    }

    /// Reads `device-pools.json` again if it changed. New claims go by the new rules from here
    /// on, and whoever waits for a device is asked again. A file that is refused changes nothing
    /// and is journaled once.
    pub(crate) fn follow_pools(&self) {
        let followed = lock(&self.pools).follow(self.state.path());
        let event = match &followed {
            Followed::Same => return,
            Followed::Applied | Followed::Restored => Event::Reloaded,
            Followed::Refused(_) => Event::ReloadFailed,
        };
        match followed {
            Followed::Applied => {
                crate::log_open(crate::LogLevel::Info, "device-pools.json changed: applied");
                self.tags_changed.send_modify(|count| *count += 1);
                // A raised `max_held` may let waiting requests in.
                for host in lock(&self.hosts).values() {
                    host.queue.refresh();
                }
            }
            Followed::Refused(message) => {
                crate::log_warn(&format!("could not apply the device pools: {message}"));
            }
            _ => {}
        }
        self.notices.events.record_detail(
            event,
            None,
            Detail::default().reason("device-pools-json"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::Mode;
    use super::*;

    const MAC: &str = "0123456789012345678901";
    const TOKEN: &str = "abcdefghijabcdefghij_-";

    fn write(folder: &Path, text: &str) {
        // A new file each time, as every careful writer makes it.
        let new = folder.join("new");
        std::fs::write(&new, text).unwrap();
        std::fs::rename(new, folder.join(FILE)).unwrap();
    }

    fn row(token: &str) -> String {
        format!(r#"[{{"mac":"{MAC}","tokens":[{token}],"mode":"shared"}}]"#)
    }

    #[test]
    fn a_changed_file_replaces_the_rules_and_a_refused_or_missing_one_never_does() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path();
        let mut live = Live::start(path, false).unwrap();
        let allows = |live: &Live| live.current.allows(Some(MAC), TOKEN, Mode::Shared);
        assert!(allows(&live), "no file: every token reaches every Mac");

        write(path, &row(""));
        assert!(matches!(live.follow(path), Followed::Applied));
        assert!(!allows(&live));
        assert_eq!(live.number, 1);
        assert!(matches!(live.follow(path), Followed::Same));

        // The same rules in other words are no change.
        write(path, &format!(" {}", row("")));
        assert!(matches!(live.follow(path), Followed::Same));
        assert_eq!(live.number, 1);

        for broken in ["{", "null", ""] {
            write(path, broken);
            live.follow(path);
            assert!(!allows(&live), "{broken:?}");
            assert!(live.failing.is_some());
        }
        std::fs::remove_file(path.join(FILE)).unwrap();
        assert!(matches!(live.follow(path), Followed::Refused(said) if said.contains("is gone")));
        assert!(!allows(&live), "a missing file opens nothing");
        assert_eq!(live.number, 1);

        write(path, &row(""));
        assert!(matches!(live.follow(path), Followed::Restored));
        assert!(live.failing.is_none());

        write(path, &row(&format!("\"{TOKEN}\"")));
        assert!(matches!(live.follow(path), Followed::Applied));
        assert!(allows(&live));
        assert_eq!(live.number, 2);
    }

    #[test]
    fn a_link_in_place_of_the_file_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path();
        write(path, &row(""));
        let mut live = Live::start(path, true).unwrap();
        std::fs::write(path.join("other.json"), row(&format!("\"{TOKEN}\""))).unwrap();
        std::fs::remove_file(path.join(FILE)).unwrap();
        std::os::unix::fs::symlink(path.join("other.json"), path.join(FILE)).unwrap();
        assert!(matches!(live.follow(path), Followed::Refused(_)));
        assert!(!live.current.allows(Some(MAC), TOKEN, Mode::Shared));
    }
}
