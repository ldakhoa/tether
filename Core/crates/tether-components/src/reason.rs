//! Why something was refused or failed: one word for programs, whether asking again helps, and
//! one sentence for people. The Mac, the hub and both commands use this table.

use serde::{Deserialize, Serialize};

macro_rules! reasons {
    ($($(#[$doc:meta])* $name:ident, $word:literal, $repeat:literal, $sentence:literal;)*) => {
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

            /// Whether the same request can succeed later without anyone changing anything.
            pub fn repeat_helps(self) -> bool {
                match self { $(Self::$name => $repeat,)* Self::Unknown => false }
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
    ComponentBusy, "component_busy", true,
        "Another installation or removal for this platform is still running on the Mac.";
    ComponentInUse, "component_in_use", true,
        "Devices on the Mac still use it.";
    ComponentNotOwned, "component_not_owned", false,
        "Tether did not install it, or it changed since, so Tether leaves it alone.";
    ComponentUnknown, "component_unknown", false,
        "There is no such iOS runtime or Android image for this Mac.";
    InstallsOff, "installs_off", false,
        "Installing iOS runtimes and Android images is off or not allowed for this one.";
    InstallFailed, "install_failed", true,
        "The installation failed. Its output is in the log on the Mac.";
    InstallTimeout, "install_timeout", true,
        "The installation did not finish within its time limit and was stopped.";
    InsufficientDisk, "insufficient_disk", false,
        "The Mac has too little free disk space.";
    LicenceNotAccepted, "licence_not_accepted", false,
        "Its Android license is not accepted on the Mac.";
    /// Not a failure of the installation itself: there was nothing to run.
    ToolsMissing, "tools_missing", false,
        "The platform's tools (Xcode, or the Android SDK command-line tools and a JDK) are \
         missing on the Mac or do not answer.";
    RemoveFailed, "remove_failed", true,
        "The removal failed. Its output is in the log on the Mac.";
    Stopped, "component_stopped", true,
        "The Mac or a person there stopped it. A removal that had begun may still finish.";
    StateUnusable, "state_unusable", false,
        "Tether's private folder for its component records cannot be used on the Mac.";
}

/// A refusal or failure, with the few typed facts that go with it. It never holds tool output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    pub reason: Reason,
    /// Whether an installer or a removal had been started: then it failed, otherwise it was
    /// refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub started: bool,
    /// Whether that was another request's work, which this one only waited for.
    #[serde(skip)]
    pub joined: bool,
    /// With `insufficient_disk`: how much space is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_bytes: Option<u64>,
    /// With `licence_not_accepted`: the SDK's name of the license.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub licence: Option<String>,
    /// With `component_in_use`: how many devices use it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub devices: Option<u32>,
}

impl From<Reason> for Refusal {
    fn from(reason: Reason) -> Self {
        Self {
            reason,
            started: false,
            joined: false,
            missing_bytes: None,
            licence: None,
            devices: None,
        }
    }
}

impl Refusal {
    pub fn after_start(mut self) -> Self {
        self.started = true;
        self
    }

    pub(crate) fn after_joining(mut self) -> Self {
        self.joined = true;
        self
    }

    /// Drops what does not look like a value this crate makes. For a refusal another machine
    /// sent.
    pub fn checked(mut self) -> Self {
        self.licence = self.licence.filter(|id| valid_licence(id));
        self
    }

    /// The reason's sentence with its facts.
    pub fn message(&self) -> String {
        let sentence = self.reason.sentence();
        match self.reason {
            Reason::InsufficientDisk => match self.missing_bytes {
                Some(bytes) => format!("{sentence} Free {} more.", gigabytes(bytes)),
                None => sentence.into(),
            },
            Reason::ComponentInUse => match self.devices {
                Some(1) => format!("{sentence} Delete the 1 device first."),
                Some(count) => format!("{sentence} Delete the {count} devices first."),
                None => sentence.into(),
            },
            Reason::LicenceNotAccepted => match &self.licence {
                Some(id) => format!(
                    "{sentence} It is called {id}. Read it on the Mac with `sdkmanager \
                     --licenses`, then accept it there or allow Tether to with \
                     --accept-android-licenses."
                ),
                None => sentence.into(),
            },
            _ => sentence.into(),
        }
    }
}

/// The SDK names its licenses with lower-case words: `android-sdk-license`.
pub(crate) fn valid_licence(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// "8.4 GB", rounded up so that freeing the named amount is enough.
pub(crate) fn gigabytes(bytes: u64) -> String {
    let tenths = bytes.div_ceil(100_000_000);
    format!("{}.{} GB", tenths / 10, tenths % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_is_one_word_with_a_sentence_and_survives_json() {
        for reason in Reason::ALL {
            let word = reason.as_str();
            // Fits the reason of a journal event.
            assert!(word.len() <= 32 && word.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
            assert!(reason.sentence().ends_with('.'));
            let text = serde_json::to_string(reason).unwrap();
            assert_eq!(text, format!("\"{word}\""));
            assert_eq!(serde_json::from_str::<Reason>(&text).unwrap(), *reason);
        }
        let newer: Reason = serde_json::from_str("\"from_the_future\"").unwrap();
        assert_eq!(newer, Reason::Unknown);
    }

    #[test]
    fn a_refusal_says_what_is_missing_and_drops_strange_licence_names() {
        let mut refusal = Refusal::from(Reason::InsufficientDisk);
        refusal.missing_bytes = Some(1_210_000_000);
        assert!(refusal.message().ends_with("Free 1.3 GB more."));
        let mut refusal = Refusal::from(Reason::LicenceNotAccepted);
        refusal.licence = Some("android-sdk-license".into());
        assert!(refusal.message().contains("sdkmanager --licenses"));
        refusal.licence = Some("x; rm".into());
        assert_eq!(refusal.checked().licence, None);
    }
}
