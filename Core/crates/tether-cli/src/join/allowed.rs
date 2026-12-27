//! What the person at a Mac may allow the fleet beside using the chosen devices, with the options of
//! `tether serve` for each. All are off for a new Mac.

use tether_fleet_client::switches::{self, Switch};

/// In the order of the list: what needs agents comes right after them.
pub const ALL: [Switch<&[&str]>; 8] = [
    Switch {
        word: "agents",
        label: "Agents can control them",
        detail: "",
        gives: &["--fleet-agent-access"],
        needs_first: false,
    },
    Switch {
        word: "files",
        label: "Agents can keep files for them on this Mac",
        detail: "(deleted when they are done)",
        gives: &["--fleet-agent-files"],
        needs_first: true,
    },
    Switch {
        word: "ports",
        label: "Agents can connect localhost ports",
        detail: "",
        gives: &["--fleet-agent-ports"],
        needs_first: true,
    },
    Switch {
        word: "screen",
        label: "Agents' own programs can watch and touch them live",
        detail: "",
        gives: &["--fleet-agent-screen"],
        needs_first: true,
    },
    Switch {
        word: "installs",
        label: "Install apps",
        detail: "(an app in a simulator can read your files)",
        gives: &["--allow", "install_app"],
        needs_first: false,
    },
    Switch {
        word: "screenshots",
        label: "Show screenshots on the fleet page",
        detail: "(of devices nobody has taken)",
        gives: &["--screen-previews"],
        needs_first: false,
    },
    Switch {
        word: "sound",
        label: "Hear their sound",
        detail: "(for simulators, macOS has to allow recording it)",
        gives: &["--device-sound"],
        needs_first: false,
    },
    Switch {
        word: "updates",
        label: "Fleet administrators can update Tether on this Mac",
        detail: "",
        gives: &["--hub-updates"],
        needs_first: false,
    },
];

/// The options of `tether serve` for these words.
pub fn options(words: &[String]) -> impl Iterator<Item = String> {
    switches::given(&ALL, words)
        .flat_map(|options| *options)
        .map(|option| (*option).to_owned())
}

/// Reads `--allow`.
pub fn parse(text: &str) -> Result<Vec<String>, String> {
    switches::parse(&ALL, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_become_options() {
        let words = parse("installs, agents,files").unwrap();
        assert_eq!(words, ["agents", "files", "installs"]);
        assert_eq!(
            options(&words).collect::<Vec<_>>(),
            [
                "--fleet-agent-access",
                "--fleet-agent-files",
                "--allow",
                "install_app"
            ]
        );
        assert!(parse("none").unwrap().is_empty());
        // A word of a later version allows nothing here.
        assert_eq!(options(&["later".to_owned()]).count(), 0);
        for (text, told) in [
            ("everything", "updates or none"),
            ("", "not \"\""),
            ("files", "agents,files"),
        ] {
            let said = parse(text).unwrap_err();
            assert!(said.contains(told), "{said}");
        }
    }
}
