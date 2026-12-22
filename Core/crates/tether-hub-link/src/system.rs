//! Which system the machine at the other end of a link runs.
//!
//! The link was made for Macs, so a machine that says nothing is one. Any other machine adds one
//! word to its hello, which a hub from before does not know and leaves aside: it then shows the
//! machine as it shows a Mac. The hub's sentences are written about Macs too; [`HostSystem::says`]
//! words one of them for the machine it is about.

use std::borrow::Cow;

/// The systems a machine of a fleet runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum HostSystem {
    #[default]
    Mac,
    LinuxX86,
    LinuxArm,
}

impl HostSystem {
    /// Every system but a Mac, which has no word of its own.
    const OTHERS: [Self; 2] = [Self::LinuxX86, Self::LinuxArm];

    /// The system this program was built for.
    pub fn here() -> Self {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => Self::LinuxX86,
            ("linux", _) => Self::LinuxArm,
            _ => Self::Mac,
        }
    }

    /// What the machine adds to its hello: nothing on a Mac.
    pub fn feature(self) -> Option<&'static str> {
        match self {
            Self::Mac => None,
            Self::LinuxX86 => Some("host_linux_x86_64"),
            Self::LinuxArm => Some("host_linux_arm64"),
        }
    }

    /// The system of a machine whose hello has these features.
    pub fn from_features(lists: impl Fn(&str) -> bool) -> Self {
        Self::OTHERS
            .into_iter()
            .find(|system| system.feature().is_some_and(&lists))
            .unwrap_or_default()
    }

    /// The word in the hub's lists, where a Mac has none.
    pub fn word(self) -> Option<&'static str> {
        match self {
            Self::Mac => None,
            Self::LinuxX86 => Some("linux-x86_64"),
            Self::LinuxArm => Some("linux-arm64"),
        }
    }

    /// The system a list names. A word of a later version is some machine that is not a Mac, and
    /// `None` says so.
    pub fn from_word(word: Option<&str>) -> Option<Self> {
        match word {
            None => Some(Self::Mac),
            Some(word) => Self::OTHERS
                .into_iter()
                .find(|system| system.word() == Some(word)),
        }
    }

    /// The machine for a person: `Mac` or `Linux machine`.
    pub fn noun(self) -> &'static str {
        match self {
            Self::Mac => "Mac",
            Self::LinuxX86 | Self::LinuxArm => "Linux machine",
        }
    }

    pub fn is_mac(self) -> bool {
        self == Self::Mac
    }

    /// `sentence`, written about a Mac, for this machine. Sentences that two programs compare
    /// travel as they are; this is only for what a person reads at the end.
    pub fn says(self, sentence: &str) -> Cow<'_, str> {
        if self.is_mac() {
            Cow::Borrowed(sentence)
        } else {
            Cow::Owned(about_a_machine(sentence))
        }
    }
}

/// `sentence` with "machine" for each whole word "Mac", and "machines" for "Macs".
pub fn about_a_machine(sentence: &str) -> String {
    let mut out = String::with_capacity(sentence.len() + 16);
    let mut rest = sentence;
    while let Some(at) = rest.find("Mac") {
        let (before, found) = rest.split_at(at);
        out.push_str(before);
        let after = &found["Mac".len()..];
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        let plural = after.starts_with('s') && !word(after[1..].chars().next());
        if word(out.chars().next_back()) || (word(after.chars().next()) && !plural) {
            out.push_str("Mac");
        } else {
            out.push_str("machine");
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hello_and_a_list_name_every_system_but_a_mac() {
        assert_eq!(HostSystem::Mac.feature(), None);
        assert_eq!(HostSystem::Mac.word(), None);
        for system in HostSystem::OTHERS {
            let sent = system.feature().unwrap();
            assert_eq!(HostSystem::from_features(|name| name == sent), system);
            assert_eq!(HostSystem::from_word(system.word()), Some(system));
        }
        // A Mac from before, and one of now, say nothing.
        assert_eq!(HostSystem::from_features(|_| false), HostSystem::Mac);
        assert_eq!(HostSystem::from_word(None), Some(HostSystem::Mac));
        assert_eq!(HostSystem::from_word(Some("plan9-mips")), None);
    }

    #[test]
    fn a_sentence_about_a_mac_can_be_told_of_another_machine() {
        assert_eq!(
            HostSystem::LinuxX86.says("The device's Mac serves people; a hub of Macs, this Mac's."),
            "The device's machine serves people; a hub of machines, this machine's."
        );
        // Only whole words.
        assert_eq!(
            HostSystem::LinuxArm.says("macOS, MacBook, iMac, Machine, Mac"),
            "macOS, MacBook, iMac, Machine, machine"
        );
        assert_eq!(HostSystem::Mac.says("This Mac."), "This Mac.");
    }
}
