//! A booking that lets a Mac install the system it asks for.
//!
//! Nothing that exists fits, nothing can be made from what the Macs have, and a Mac with a slot
//! would make the device if it had the system. The hub then asks the Tether on that computer to
//! install it, once ([`crate::components::booked`]), and the booking waits. When the system is
//! there the Mac offers the device, and the booking takes the slot as any other
//! ([`super::preparing`]).
//!
//! The installation is the Mac's from the moment it is asked: a booking that ends leaves it alone,
//! and one whose Mac is away waits for the Mac's word and asks nobody else.
use std::collections::HashSet;

use tether_components::{Component, Platform, Reason};
use tether_hub_link::components::code;
use tether_hub_link::creation::component_of;

use super::choosing::unattended;
use super::preparing::Opening;
use super::*;
use crate::components::booked::{self, Progress, Start};

/// How long a Mac that has the system may take to offer a device that runs it. It is asked to look
/// again, which it does every 15 seconds at most.
const OFFERED: Duration = Duration::from_secs(180);
/// How long a Mac is left alone that works on something the hub did not ask for.
const BUSY: Duration = Duration::from_secs(30);

/// A Mac that would make the device if it had `component`.
#[derive(Clone)]
pub(super) struct Site {
    pub opening: Opening,
    pub component: Component,
    /// The Mac that installs it: the same computer, under its own name in the fleet.
    pub mac: String,
}

/// The installation a booking waits for.
struct Followed {
    id: String,
    mac: String,
    machine: String,
    component: Component,
    /// When it was over, as far as the Mac says.
    over: Option<Instant>,
}

impl Followed {
    // A worker can report its catalog before the installer replies, or after the
    // installer restarted and forgot the request. Only an offer from that computer counts.
    fn arrived(&self, progress: Progress, openings: &[Opening]) -> bool {
        progress == Progress::Installed
            || openings.iter().any(|opening| {
                if opening.machine != self.machine {
                    return false;
                }
                let entry = &opening.entry;
                // The runtime identifier drops the patch number. A request by image
                // can still name 26.3 when the worker reports version 26.3.1.
                component_of(&entry.image).as_ref() == Some(&self.component)
                    || (entry.platform == "iOS"
                        && Component::parse(Platform::Ios, &entry.os_version, None).as_ref()
                            == Ok(&self.component))
            })
    }
}

#[derive(Default)]
pub(super) struct Installing {
    followed: Option<Followed>,
    /// The receipt still reports the download while the booking waits for a free slot.
    arrived: Option<Component>,
    /// Where this booking does not try again, by the Mac and the component's key.
    tried: HashSet<(String, String)>,
    failed: Option<Code>,
    /// Until when a Mac is left alone.
    resting: HashMap<String, Instant>,
}

impl Installing {
    /// Whether the booking waits for an installation now.
    pub fn waits(&self) -> bool {
        self.followed.is_some()
    }

    fn place(site: &Site) -> (String, String) {
        (site.mac.clone(), site.component.key())
    }

    /// The followed installation did not help. Another Mac may.
    fn give_up(&mut self, reason: Code) {
        if let Some(followed) = self.followed.take() {
            (self.tried).insert((followed.mac, followed.component.key()));
        }
        self.failed = Some(reason);
    }

    /// Goes on with a booking that nothing fits: follows the installation it waits for, or asks a
    /// Mac of `sites`. An error is the end of the booking.
    pub fn step(
        &mut self,
        shared: &Shared,
        key: &Key,
        principal: &str,
        sites: &[Site],
    ) -> Result<(), End> {
        if let Some(followed) = &mut self.followed {
            match shared.components.progress(&followed.id, &followed.mac) {
                Progress::Open => {
                    followed.over = None;
                    return Ok(());
                }
                Progress::Installed | Progress::Forgotten => {
                    if followed.over.get_or_insert_with(Instant::now).elapsed() < OFFERED {
                        // The Mac may have several slots, and each tells of itself.
                        let own = sites.iter().filter(|site| site.mac == followed.mac);
                        for site in own {
                            shared.rescan(&site.opening.host);
                        }
                        return Ok(());
                    }
                    shared
                        .components
                        .of_no_use(&followed.mac, &followed.component);
                    // Nobody knows what a Mac that forgot the request did, so no other is asked.
                    let forgotten = shared.components.progress(&followed.id, &followed.mac)
                        == Progress::Forgotten;
                    if forgotten {
                        return Err(("unavailable", Code::InstallFailed));
                    }
                    self.give_up(Code::InstallFailed);
                }
                Progress::Refused(Reason::ComponentBusy) => {
                    let mac = followed.mac.clone();
                    self.resting.insert(mac, Instant::now() + BUSY);
                    self.followed = None;
                }
                Progress::Refused(reason) => self.give_up(code(reason)),
                Progress::Unsent => self.followed = None,
            }
        }
        self.ask(shared, key, principal, sites)
    }

    fn ask(
        &mut self,
        shared: &Shared,
        key: &Key,
        principal: &str,
        sites: &[Site],
    ) -> Result<(), End> {
        let left: Vec<&Site> = (sites.iter())
            .filter(|site| !self.tried.contains(&Self::place(site)))
            .collect();
        // One that somebody waits for already serves this booking too, whoever asked for it and
        // whether or not its Mac could make a device right now.
        for site in &left {
            if let Some(id) = shared.components.installs(&site.mac, &site.component) {
                self.follow(id, site);
                return Ok(());
            }
        }
        if unattended(shared, key) || still_returning(shared, &key.0) {
            return Ok(());
        }
        let now = Instant::now();
        self.resting.retain(|_, until| *until > now);
        let mut waits = false;
        for site in left {
            let opening = &site.opening;
            // The computer must have room for the device now, or the system would be there for
            // nothing. The place is given back at once: the installation takes minutes.
            let room = opening.open
                && !self.resting.contains_key(&site.mac)
                && shared.bookings.shorts.of(opening).is_none()
                && shared
                    .reserve_creation(
                        &opening.host,
                        opening.entry.kind() == "emulator",
                        &key.0,
                        principal,
                    )
                    .is_ok();
            if !room {
                waits = true;
                continue;
            }
            match booked::start(shared, &site.mac, &site.component, principal) {
                Start::Follow(id) => {
                    self.follow(id, site);
                    return Ok(());
                }
                Start::Busy => waits = true,
                Start::Failed(reason) => {
                    self.tried.insert(Self::place(site));
                    self.failed = Some(code(reason));
                }
            }
        }
        match self.failed {
            Some(reason) if !waits => Err(("unavailable", reason)),
            _ => Ok(()),
        }
    }

    fn follow(&mut self, id: String, site: &Site) {
        self.arrived = None;
        self.followed = Some(Followed {
            id,
            mac: site.mac.clone(),
            machine: site.opening.machine.clone(),
            component: site.component.clone(),
            over: None,
        });
    }

    /// Something fits now, so the booking needs no installation any more.
    pub fn over(&mut self, shared: &Shared, openings: &[Opening]) {
        if let Some(followed) = self.followed.take() {
            let progress = shared.components.progress(&followed.id, &followed.mac);
            self.arrived = followed
                .arrived(progress, openings)
                .then_some(followed.component);
        }
    }

    /// For the receipt: the system, and how far it is. Never which Mac installs it.
    pub fn shown(&self, shared: &Shared) -> Option<Value> {
        let (component, state) = if let Some(component) = &self.arrived {
            (component, "installed")
        } else {
            let followed = self.followed.as_ref()?;
            let state = match shared.components.progress(&followed.id, &followed.mac) {
                Progress::Installed => "installed",
                _ => "installing",
            };
            (&followed.component, state)
        };
        let mut shown = json!({
            "platform": component.platform().as_str(), "version": component.version(),
            "state": state,
        });
        if let Some(tag) = component.tag() {
            shown["tag"] = tag.as_str().into();
        }
        Some(shown)
    }
}

/// Whether the hub just started and a Mac of the token is not back yet, which may have what the
/// booking asks for.
fn still_returning(shared: &Shared, hash: &str) -> bool {
    !shared.bookings.turns.settled()
        && (shared.agent_hosts(hash).iter()).any(|host| host["state"] == "offline")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_requested_system_on_the_same_computer_confirms_a_forgotten_install() {
        let image = "com.apple.CoreSimulator.SimRuntime.iOS-26-2";
        let followed = Followed {
            id: "request".into(),
            mac: "installer".into(),
            machine: "desk".into(),
            component: component_of(image).unwrap(),
            over: None,
        };
        let mut slot = Opening::on("shelf", "iOS", None);
        slot.open = false;
        slot.entry.image = image.into();
        slot.entry.os_version = "26.2".into();
        assert!(!followed.arrived(Progress::Forgotten, std::slice::from_ref(&slot)));
        slot.machine = "desk".into();
        assert!(followed.arrived(Progress::Forgotten, std::slice::from_ref(&slot)));
        assert!(followed.arrived(Progress::Open, std::slice::from_ref(&slot)));
        slot.entry.image = "com.apple.CoreSimulator.SimRuntime.iOS-26-4".into();
        slot.entry.os_version = "26.4".into();
        assert!(!followed.arrived(Progress::Forgotten, &[slot]));
        assert!(followed.arrived(Progress::Installed, &[]));
    }

    #[test]
    fn an_ios_patch_is_in_the_workers_version_but_not_its_runtime_identifier() {
        let followed = Followed {
            id: "request".into(),
            mac: "installer".into(),
            machine: "desk".into(),
            component: Component::parse(Platform::Ios, "26.3.1", None).unwrap(),
            over: None,
        };
        let mut slot = Opening::on("desk", "iOS", None);
        slot.entry.image = "com.apple.CoreSimulator.SimRuntime.iOS-26-3".into();
        slot.entry.os_version = "26.3".into();
        assert!(!followed.arrived(Progress::Open, std::slice::from_ref(&slot)));
        slot.entry.os_version = "26.3.1".into();
        assert!(followed.arrived(Progress::Open, std::slice::from_ref(&slot)));
        assert!(followed.arrived(Progress::Forgotten, &[slot]));
    }
}
