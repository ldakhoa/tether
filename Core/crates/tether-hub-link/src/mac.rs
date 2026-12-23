//! What a Mac says about the devices it offers: the tags it gives them, the service tiers it
//! starts a simulator with, and whether anyone may watch them.
//!
//! All of it is the Mac's own statement, made in its settings (`tether serve config`). A hub shows
//! it and matches requests against it, and never takes it for something the hub's operator
//! declared (`device-profiles.json`) or for the tags of an enrolled lab phone
//! ([`crate::lab::LabSummary::tags`]).

/// The most tags one setting of a Mac holds.
pub const MAX_TAGS: usize = 16;
/// The most tags one device carries: those of the Mac and those of its platform.
pub const MAX_DEVICE_TAGS: usize = 2 * MAX_TAGS;
/// The longest tag.
pub const MAX_TAG_LENGTH: usize = 32;

/// In a Mac's hello: its devices can be held and used, and nobody can open a live view of one.
pub const FEATURE_WATCHING_OFF: &str = "watching_off";

/// The words for an empty and for a whole list, which are the settings' defaults.
pub const NONE: &str = "none";
pub const ALL: &str = "all";

/// A tag a Mac gives its devices: a lowercase letter or digit, then letters, digits, `.`, `_` or
/// `-`, 32 characters at most.
pub fn valid_tag(tag: &str) -> bool {
    tag.len() <= MAX_TAG_LENGTH
        && tag
            .bytes()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && tag.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

/// A tag a request may ask for: one a Mac gives, or one an enrolled lab phone has.
pub fn valid_wanted_tag(tag: &str) -> bool {
    valid_tag(tag) || crate::lab::valid_tag(tag)
}

/// The entries of a comma-separated list, trimmed. An empty entry is one like any other, for the
/// caller's check to refuse.
pub fn entries(text: &str) -> Vec<&str> {
    text.split(',').map(str::trim).collect()
}

/// Reads a setting of tags: a comma-separated list, or `none`.
pub fn parse_tags(text: &str, option: &str) -> Result<Vec<String>, String> {
    if text.trim() == NONE {
        return Ok(Vec::new());
    }
    named_tags(&entries(text), option)
}

/// Checks `names` as the tags of one device: valid, once each, at most [`MAX_TAGS`]. `option` is
/// what the error calls them.
pub fn named_tags(names: &[&str], option: &str) -> Result<Vec<String>, String> {
    let mut tags = Vec::new();
    for &tag in names {
        if !valid_tag(tag) || tag == NONE {
            return Err(format!(
                "{option} expects tags separated by commas, such as ci,gpu: a lowercase letter or digit, then letters, digits, dots, underscores or hyphens, at most {MAX_TAG_LENGTH} characters each, or none"
            ));
        }
        if tags.iter().any(|other| other == tag) {
            return Err(format!("{option} names the tag {tag} twice"));
        }
        tags.push(tag.to_owned());
    }
    if tags.len() > MAX_TAGS {
        return Err(format!("{option} takes at most {MAX_TAGS} tags"));
    }
    Ok(tags)
}

/// The tags of a device as another program sent them: the valid ones, once each, in order, at most
/// [`MAX_DEVICE_TAGS`].
pub fn bounded_tags(tags: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for tag in tags {
        if kept.len() == MAX_DEVICE_TAGS {
            break;
        }
        if valid_tag(&tag) && !kept.contains(&tag) {
            kept.push(tag);
        }
    }
    kept.sort_unstable();
    kept
}

/// The service tiers, from every service to the fewest.
pub const TIERS: [&str; 3] = ["stock", "lean", "slim"];

/// The names a hello carries for a tier the Mac does not start, in the order of [`TIERS`].
const REFUSED: [&str; 3] = ["no_stock_tier", "no_lean_tier", "no_slim_tier"];

/// The service tiers a Mac starts a simulator with. A Mac that says nothing starts all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tiers([bool; 3]);

impl Default for Tiers {
    fn default() -> Self {
        Self([true; 3])
    }
}

impl Tiers {
    /// Reads a setting: tiers separated by commas, or `all`.
    pub fn parse(text: &str, option: &str) -> Result<Self, String> {
        if text.trim() == ALL {
            return Ok(Self::default());
        }
        let mut accepted = [false; 3];
        for name in entries(text) {
            let Some(index) = TIERS.iter().position(|tier| *tier == name) else {
                return Err(format!(
                    "{option} expects stock, lean and slim separated by commas, or all"
                ));
            };
            if std::mem::replace(&mut accepted[index], true) {
                return Err(format!("{option} names {name} twice"));
            }
        }
        Ok(Self(accepted))
    }

    pub fn accepts(self, tier: &str) -> bool {
        TIERS
            .iter()
            .position(|name| *name == tier)
            .is_some_and(|index| self.0[index])
    }

    /// The accepted tiers by name.
    pub fn names(self) -> Vec<&'static str> {
        TIERS
            .into_iter()
            .filter(|tier| self.accepts(tier))
            .collect()
    }

    /// What the Mac adds to its hello: nothing when it starts every tier.
    pub fn features(self) -> impl Iterator<Item = &'static str> {
        REFUSED
            .into_iter()
            .zip(self.0)
            .filter_map(|(name, accepted)| (!accepted).then_some(name))
    }

    /// What a hello with these features accepts. One that refuses every tier is taken at its word:
    /// no start with a named tier goes to that Mac.
    pub fn from_features(lists: impl Fn(&str) -> bool) -> Self {
        Self(REFUSED.map(|name| !lists(name)))
    }
}

/// Reads a setting that names one tier.
pub fn parse_tier(text: &str, option: &str) -> Result<&'static str, String> {
    TIERS
        .into_iter()
        .find(|tier| *tier == text.trim())
        .ok_or_else(|| format!("{option} expects stock, lean or slim"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_is_short_lowercase_and_starts_with_a_letter_or_digit() {
        for tag in ["ci", "0", "gpu.m4_pro-2", &"a".repeat(32)] {
            assert!(valid_tag(tag), "{tag}");
        }
        for tag in [
            "",
            "-ci",
            ".ci",
            "_ci",
            "CI",
            "c i",
            "é",
            "a,b",
            &"a".repeat(33),
        ] {
            assert!(!valid_tag(tag), "{tag}");
        }
        // A lab phone's tag may start with a hyphen, and can still be asked for.
        assert!(valid_wanted_tag("-ci") && valid_wanted_tag("a.b") && !valid_wanted_tag("A"));
    }

    #[test]
    fn a_setting_of_tags_is_a_bounded_list_without_repeats() {
        assert_eq!(parse_tags("ci, gpu", "--tags").unwrap(), ["ci", "gpu"]);
        assert!(parse_tags("none", "--tags").unwrap().is_empty());
        let many = |count: usize| {
            (0..count)
                .map(|n| format!("t{n}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        assert_eq!(parse_tags(&many(16), "--tags").unwrap().len(), 16);
        for text in ["", "ci,", "ci,ci", "ci,none", "Ci", &many(17)] {
            let error = parse_tags(text, "--tags").unwrap_err();
            assert!(error.starts_with("--tags "), "{error}");
        }
    }

    #[test]
    fn tags_from_another_program_are_filtered_and_bounded() {
        let sent = ["b", "a", "a", "BAD", "x\ny", ""]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(bounded_tags(sent), ["a", "b"]);
        let many = (0..1000).map(|n| format!("t{n}")).collect();
        assert_eq!(bounded_tags(many).len(), MAX_DEVICE_TAGS);
    }

    #[test]
    fn a_hello_names_the_tiers_a_mac_refuses() {
        assert_eq!(Tiers::default().features().count(), 0);
        assert_eq!(Tiers::from_features(|_| false), Tiers::default());
        let some = Tiers::parse("slim,stock", "--service-tiers").unwrap();
        assert_eq!(some.names(), ["stock", "slim"]);
        let sent: Vec<_> = some.features().collect();
        assert_eq!(sent, ["no_lean_tier"]);
        assert_eq!(Tiers::from_features(|name| sent.contains(&name)), some);
        assert!(!some.accepts("lean") && !some.accepts("other"));
        for text in ["", "fast", "slim,slim", "all,slim"] {
            assert!(Tiers::parse(text, "--service-tiers").is_err(), "{text}");
        }
    }
}
