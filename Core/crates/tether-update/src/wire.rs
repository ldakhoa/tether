//! What the Mac and the hub say to each other about updates. The hub reads these from Macs and
//! the Mac reads requests from a hub: every field is a number, a word from a closed list or a
//! [`Version`], and [`Report::checked`] drops an id that is not one.

use serde::{Deserialize, Serialize};
pub use tether_components::valid_id;

use crate::{Reason, Version};

/// Where an update is. After one ended this stays where it ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Asks the package manager for the version.
    Checking,
    /// Copies the present version aside.
    Copying,
    /// The Mac gives out no device; agents finish with theirs, and the workers stop.
    Waiting,
    /// The package manager runs. The services still run the old version.
    Installing,
    /// The services stop, start with the new version and have to answer.
    Restarting,
    /// The new version did not come up: the services go back to the previous one.
    Returning,
    /// A stage of a newer version.
    #[default]
    #[serde(other)]
    Unknown,
}

impl Stage {
    pub fn word(self) -> &'static str {
        match self {
            Self::Checking => "checking",
            Self::Copying => "copying",
            Self::Waiting => "waiting",
            Self::Installing => "installing",
            Self::Restarting => "restarting",
            Self::Returning => "returning",
            Self::Unknown => "unknown",
        }
    }

    /// What happens in it, for people.
    pub fn spoken(self) -> &'static str {
        match self {
            Self::Checking => "asking the package manager for the version",
            Self::Copying => "copying the present version aside",
            Self::Waiting => "waiting for agents to finish with their devices",
            Self::Installing => "installing",
            Self::Restarting => "restarting the services with the new version",
            Self::Returning => "going back to the previous version",
            Self::Unknown => "working",
        }
    }
}

/// How an update ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The new version runs and answered.
    Updated,
    /// This version ran already.
    Current,
    /// It did not end with the new version running; the reason and the stage say why.
    #[serde(other)]
    Failed,
}

/// A hub's request. The version is the only choice it makes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    pub version: Version,
    /// Do not wait for agents to finish with their devices.
    #[serde(default)]
    pub now: bool,
}

/// One update, running or the last one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub id: String,
    /// Whether a hub asked for it; otherwise a person at the Mac did.
    #[serde(default)]
    pub by_hub: bool,
    pub from: Version,
    /// None until the package manager said which version is the newest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Version>,
    pub stage: Stage,
    /// None while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// The stage it failed in, which is not `returning` when it went back afterwards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_at: Option<Stage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    /// Whether the previous version could not be started again either.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub down: bool,
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    /// Whether the hub said it noted how this one ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub noted: bool,
}

/// A request that started nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    pub id: String,
    pub reason: Reason,
}

/// What a Mac tells its hub: when it connects, when something changed, and every few seconds
/// while an update runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// Whether this Mac takes updates from the hub (`tether serve --hub-updates`).
    #[serde(default)]
    pub allowed: bool,
    /// The newest version the Mac heard of from its package manager.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newest: Option<Version>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<Progress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<Refused>,
    /// The random id of the supervisor this worker belongs to ([`crate::supervised`]): one update
    /// serves every worker that says the same. None on a Mac that stands for itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

impl Report {
    /// The report without what cannot be true.
    pub fn checked(mut self) -> Self {
        self.update = self.update.filter(|update| valid_id(&update.id));
        self.refused = self.refused.filter(|refused| valid_id(&refused.id));
        self.machine = self.machine.filter(|machine| valid_id(machine));
        self
    }

    /// The update that runs now.
    pub fn running(&self) -> Option<&Progress> {
        self.update
            .as_ref()
            .filter(|update| update.outcome.is_none())
    }
}

impl Progress {
    /// Whether the hub gives out no device of the Mac because of it. The first two stages can
    /// still end it without anyone having noticed.
    pub fn pauses(&self) -> bool {
        self.outcome.is_none() && !matches!(self.stage, Stage::Checking | Stage::Copying)
    }
}

/// The hub's answer to a report with an update.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Noted {
    pub id: String,
    /// While the update holds the Mac's devices back ([`Progress::pauses`]): the hub gives out
    /// none, and agents still hold, or are being given, this many. None says that the hub has
    /// noted how the update ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holds: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_peers_words_are_read_and_an_impossible_id_is_dropped() {
        let text = r#"{"allowed":true,"later":1,"update":{"id":"a1","from":"0.7.0","to":"0.8.0",
            "stage":"polishing","outcome":"abandoned","reason":"moon","started_at":5}}"#;
        let report: Report = serde_json::from_str(text).unwrap();
        let update = report.clone().checked().update.unwrap();
        assert_eq!(update.stage, Stage::Unknown);
        assert_eq!(update.outcome, Some(Outcome::Failed));
        assert_eq!(update.reason, Some(Reason::Unknown));
        let odd = text.replace("\"a1\"", "\"../a1\"");
        let report: Report = serde_json::from_str(&odd).unwrap();
        assert_eq!(report.checked().update, None);
        let of = |machine: &str| {
            let text = format!(r#"{{"allowed":true,"machine":"{machine}"}}"#);
            serde_json::from_str::<Report>(&text)
                .unwrap()
                .checked()
                .machine
        };
        assert_eq!(of("7f3a-1").as_deref(), Some("7f3a-1"));
        assert_eq!(of("/Users/someone"), None);
    }

    #[test]
    fn a_request_holds_a_version_and_nothing_a_package_manager_would_read() {
        let read = |text: &str| serde_json::from_str::<Request>(text);
        assert!(!read(r#"{"id":"a","version":"0.8.0"}"#).unwrap().now);
        for version in [
            "latest",
            "0.8.0 --registry=https://example.com",
            "file:../x",
        ] {
            assert!(read(&format!(r#"{{"id":"a","version":"{version}"}}"#)).is_err());
        }
        // Anything else in it is left out.
        let request = read(r#"{"id":"a","version":"0.8.0","package":"x","channel":"beta"}"#);
        assert_eq!(
            serde_json::to_string(&request.unwrap()).unwrap(),
            r#"{"id":"a","version":"0.8.0","now":false}"#
        );
    }
}
