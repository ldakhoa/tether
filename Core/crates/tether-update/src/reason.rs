//! Why an update was refused or failed: one word for programs and one sentence for people. The
//! Mac, the hub and the commands of both use this table.

use serde::{Deserialize, Serialize};

macro_rules! reasons {
    ($($(#[$doc:meta])* $name:ident, $word:literal, $sentence:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum Reason {
            $($(#[$doc])* #[serde(rename = $word)] $name,)*
            /// A reason a newer version gave.
            #[serde(other, rename = "unknown")]
            Unknown,
        }

        impl Reason {
            /// Every reason this version gives.
            pub const ALL: &[Self] = &[$(Self::$name),*];

            pub fn as_str(self) -> &'static str {
                match self { $(Self::$name => $word,)* Self::Unknown => "unknown" }
            }

            pub fn sentence(self) -> &'static str {
                match self {
                    $(Self::$name => $sentence,)*
                    Self::Unknown => "The Mac gave a reason this version does not know.",
                }
            }
        }
    };
}

reasons! {
    // This copy cannot be updated by Tether.
    App, "app",
        "This is the command inside the Tether app. Update the app: it brings its own tether.";
    Checkout, "checkout",
        "This Tether was built from a checkout. Pull the version you want and build it again.";
    Container, "container",
        "This Tether runs in a container. Start the container again from the newer image.";
    Npx, "npx",
        "This Tether runs from npx's cache, which npx may empty. Install it with npm install \
         --global @tether-cli/tether, then install the service again.";
    ProjectPackage, "project_package",
        "This Tether is a dependency of a project. Change its version in that project.";
    OtherTap, "other_tap",
        "This Tether came from another Homebrew tap than ldakhoa/tether. Update it with brew, \
         then restart its services.";
    UnknownInstall, "unknown_install",
        "Tether cannot tell how it was installed here. Install the newer version the way you \
         installed this one, then restart its services.";
    NotOwned, "not_owned",
        "Another user owns this installation or its package manager, or others may write to them. \
         Whoever installed it updates it; Tether never uses sudo.";
    ManagerMissing, "manager_missing",
        "The package manager that installed this Tether is gone. Update it by hand, then restart \
         its services.";
    // The request does not fit.
    NoService, "no_service",
        "No service runs from this installation, so nothing has to be restarted. Update it with \
         the package manager that installed it.";
    UpdatesOff, "updates_off",
        "Updates from the hub are off on this Mac. Its owner allows them with tether serve \
         --hub-updates, or runs tether update there.";
    UpdatedByItsMachine, "updated_by_its_machine",
        "This worker is updated with its machine. The machine takes updates from the hub once \
         \"hub_updates\": true is in its workers file; otherwise run tether update there.";
    NoSupervisor, "no_supervisor",
        "The supervisor of its workers did not answer. See tether-fleet service status on that \
         machine.";
    TooOld, "too_old",
        "Tether on this Mac is too old to be updated from the hub, or it is the Mac app, which \
         updates itself. Update it there once.";
    HubHere, "hub_here",
        "The hub runs from the same installation. Update both on that machine with tether update \
         --backup <folder>.";
    Busy, "update_busy",
        "Another update runs on this Mac.";
    OlderVersion, "older_version",
        "This Mac runs a newer version already, and Tether does not install older ones.";
    VersionUnavailable, "version_unavailable",
        "The package manager does not offer this version. Homebrew offers only the newest one.";
    LookupFailed, "lookup_failed",
        "The package manager did not say which versions there are. Check that this machine \
         reaches the internet.";
    BackupNeeded, "backup_needed",
        "A hub is updated only with a fresh backup, because an older hub cannot open what a \
         newer one wrote. Name a folder for it with --backup <folder>.";
    UnitEdited, "unit_edited",
        "The file of one of its services was edited by hand. Install that service again with \
         --force, then update.";
    ServiceDown, "service_down",
        "One of its services is on but not running. See tether service status, and repair it \
         before the update.";
    RestartDue, "restart_due",
        "Another version is installed already than the one its services run. Restart them with \
         tether service restart, then update.";
    CannotPause, "cannot_pause",
        "The Mac cannot be kept from giving devices to agents: its Tether or its hub is older \
         than this. Drain it with tether hub host drain-agents and use --now.";
    // The update did not end well.
    Interrupted, "interrupted",
        "The update was interrupted, by a restart of the Mac for example.";
    HoldsRemain, "holds_remain",
        "Agents still hold devices after an hour. Update later, or with --now, which ends their \
         holds.";
    WorkersRemain, "workers_remain",
        "The workers did not finish in time.";
    InsufficientDisk, "insufficient_disk",
        "The Mac has too little free disk space.";
    CopyFailed, "copy_failed",
        "The present version could not be copied aside, so nothing was installed.";
    InstallFailed, "install_failed",
        "The package manager failed. Its output is in the update folder on the Mac.";
    InstallTimeout, "install_timeout",
        "The package manager did not finish within its time limit and was stopped.";
    WrongVersion, "wrong_version",
        "The package manager finished, but another version is there than the one asked for.";
    BackupFailed, "backup_failed",
        "The hub's state could not be backed up, so the new hub was not started.";
    NotStopped, "not_stopped",
        "A service did not stop in time.";
    NotStarted, "not_started",
        "The new version did not start or did not answer.";
    NotJoined, "not_joined",
        "The new version started but did not reach the hub that the old one was connected to.";
    NotReturned, "not_returned",
        "The previous version could not be started again either. Someone has to look at the Mac.";
    StateUnusable, "state_unusable",
        "Tether's private folder for updates cannot be used on the Mac.";
}

impl std::fmt::Display for Reason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.sentence())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_has_its_own_word_and_a_newer_one_is_read_as_unknown() {
        let mut words = std::collections::HashSet::new();
        for reason in Reason::ALL {
            assert!(words.insert(reason.as_str()), "{reason:?}");
            let json = serde_json::to_string(reason).unwrap();
            assert_eq!(json, format!("\"{}\"", reason.as_str()));
            assert_eq!(serde_json::from_str::<Reason>(&json).unwrap(), *reason);
            assert!(reason.sentence().ends_with('.'));
        }
        assert_eq!(
            serde_json::from_str::<Reason>("\"later\"").unwrap(),
            Reason::Unknown
        );
    }
}
