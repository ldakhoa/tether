//! What the person at a Mac may allow the fleet beside using the chosen devices. Each is a switch in
//! the list, a word of `--allow` and options of `tether serve`. All are off for a new Mac.

pub struct Allowed {
    /// Its word in `--allow`, in the record and in `--json`.
    pub word: &'static str,
    pub label: &'static str,
    /// What to know before turning it on.
    pub detail: &'static str,
    options: &'static [&'static str],
    /// Whether it means nothing unless agents may control the devices.
    pub needs_agents: bool,
}

pub const AGENTS: &str = "agents";

/// In the order of the list: what needs agents comes right after them.
pub const ALL: [Allowed; 8] = [
    Allowed {
        word: AGENTS,
        label: "Agents can control them",
        detail: "",
        options: &["--fleet-agent-access"],
        needs_agents: false,
    },
    Allowed {
        word: "files",
        label: "Agents can keep files for them on this Mac",
        detail: "(deleted when they are done)",
        options: &["--fleet-agent-files"],
        needs_agents: true,
    },
    Allowed {
        word: "ports",
        label: "Agents can connect localhost ports",
        detail: "",
        options: &["--fleet-agent-ports"],
        needs_agents: true,
    },
    Allowed {
        word: "screen",
        label: "Agents' own programs can watch and touch them live",
        detail: "",
        options: &["--fleet-agent-screen"],
        needs_agents: true,
    },
    Allowed {
        word: "installs",
        label: "Install apps",
        detail: "(an app in a simulator can read your files)",
        options: &["--allow", "install_app"],
        needs_agents: false,
    },
    Allowed {
        word: "screenshots",
        label: "Show screenshots on the fleet page",
        detail: "(of devices nobody has taken)",
        options: &["--screen-previews"],
        needs_agents: false,
    },
    Allowed {
        word: "sound",
        label: "Hear their sound",
        detail: "(for simulators, macOS has to allow recording it)",
        options: &["--device-sound"],
        needs_agents: false,
    },
    Allowed {
        word: "updates",
        label: "Fleet administrators can update Tether on this Mac",
        detail: "",
        options: &["--hub-updates"],
        needs_agents: false,
    },
];

/// The options of `tether serve` for these words.
pub fn options(words: &[String]) -> impl Iterator<Item = String> {
    ALL.iter()
        .filter(|allowed| words.iter().any(|word| word == allowed.word))
        .flat_map(|allowed| allowed.options)
        .map(|option| (*option).to_owned())
}

/// Reads `--allow`: words separated by commas, or none.
pub fn parse(text: &str) -> Result<Vec<String>, String> {
    if text.trim() == "none" {
        return Ok(Vec::new());
    }
    let given: Vec<&str> = text.split(',').map(str::trim).collect();
    if let Some(unknown) = (given.iter()).find(|word| ALL.iter().all(|one| one.word != **word)) {
        let words: Vec<&str> = ALL.iter().map(|allowed| allowed.word).collect();
        return Err(format!(
            "--allow takes {} or none, not \"{unknown}\"",
            words.join(", ")
        ));
    }
    let chosen: Vec<&Allowed> = (ALL.iter())
        .filter(|allowed| given.contains(&allowed.word))
        .collect();
    if let Some(alone) =
        (chosen.iter()).find(|allowed| allowed.needs_agents && !given.contains(&AGENTS))
    {
        return Err(format!(
            "--allow {} needs agents too: --allow agents,{0}",
            alone.word
        ));
    }
    Ok(chosen
        .iter()
        .map(|allowed| allowed.word.to_owned())
        .collect())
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
