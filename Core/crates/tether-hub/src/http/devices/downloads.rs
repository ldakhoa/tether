//! What a system that no Mac has yet would change: which Macs could make a device that runs it once
//! they had it, and whether everybody who has a say lets a booking install it there.

use tether_components::{Component, Platform, Policy};

use super::Shared;
use super::catalog::Maker;

/// Who does not allow bookings to install the system, in the order they are asked.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Switch {
    /// The hub's `component-installs`.
    Hub,
    /// The hub's `component-ios` or `component-android`.
    Allowlist,
    /// The Mac's row of the device pools.
    Pool,
    /// The Mac's `--component-installs`, or no Tether is connected there that could install.
    Mac,
}

impl Switch {
    pub fn word(self) -> &'static str {
        match self {
            Self::Hub => "hub",
            Self::Allowlist => "allowlist",
            Self::Pool => "pool",
            Self::Mac => "mac",
        }
    }

    /// Who has to act, and how.
    pub fn sentence(self) -> &'static str {
        match self {
            Self::Hub => {
                "This hub installs no systems for bookings. Its operator allows it with the \
                 setting component-installs=bookings."
            }
            Self::Allowlist => {
                "This hub does not allow that version. Its operator names the allowed ones in \
                 the settings component-ios and component-android."
            }
            Self::Pool => {
                "The device pool lets no booking install a system. The hub's operator decides \
                 that with `downloads` in the Mac's row."
            }
            Self::Mac => {
                "No connected Mac that could run it installs systems for bookings. The Mac's \
                 owner allows it with --component-installs bookings."
            }
        }
    }
}

/// A Mac as it would be with one system more.
pub(super) struct Offer {
    pub maker: Maker,
    pub component: Component,
    /// The Mac that would install it and what allows it to, or who does not.
    pub installer: Result<String, Switch>,
}

/// What each of `makers` could offer with one of `components` more. The makers are those the token
/// may use, so nothing here tells of another Mac.
pub(super) fn offers(shared: &Shared, makers: &[Maker], components: &[Component]) -> Vec<Offer> {
    if makers.is_empty() || components.is_empty() {
        return Vec::new();
    }
    let limits = shared.limits();
    let installers = shared.installers();
    let closed = shared.without_downloads();
    let installer = |maker: &Maker, component: &Component| {
        let allowed = match component.platform() {
            Platform::Ios => limits.component_ios,
            Platform::Android => limits.component_android,
        };
        if limits.component_installs != Policy::Bookings {
            return Err(Switch::Hub);
        }
        if !allowed.allows(component) {
            return Err(Switch::Allowlist);
        }
        let own = (maker.catalog.report.machine.as_ref()).and_then(|mark| installers.get(mark));
        if closed.contains(&maker.id) || own.is_some_and(|own| !own.pool) {
            return Err(Switch::Pool);
        }
        own.filter(|own| own.serves)
            .map(|own| own.mac.clone())
            .ok_or(Switch::Mac)
    };
    let mut found = Vec::new();
    for maker in makers {
        for component in components {
            if let Some(with) = maker.with(component) {
                found.push(Offer {
                    installer: installer(maker, component),
                    maker: with,
                    component: component.clone(),
                });
            }
        }
    }
    found
}
