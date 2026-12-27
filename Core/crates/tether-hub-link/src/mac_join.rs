//! The link that adds a computer to a fleet: what the hub, `tether join` on a Mac and
//! `tether-fleet join` on Linux and in WSL have to agree on.
//!
//! The hub makes a Mac's entry and a link with a secret of its own. The secret works once and for
//! [`LIFETIME`]: it is exchanged for the Mac's host token, which therefore passes through no
//! clipboard, file or shell history on its way. The secret stands after the `#`, so a browser or
//! a preview that opens the link does not send it.

/// Where the secret is exchanged for the host token.
pub const PATH: &str = "/api/v1/hosts/join";
/// The path of the link itself.
pub const PAGE: &str = "/join-mac";
/// How long a link works, in seconds.
pub const LIFETIME: i64 = 3600;

/// A link somebody pasted, in its two parts.
#[derive(Clone, PartialEq, Eq)]
pub struct Link {
    /// Where the hub answers, without a slash at its end.
    pub origin: String,
    pub secret: String,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link")
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

impl Link {
    /// Reads a link, with the quotes or spaces it may have been copied with. None when it is
    /// another address.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text
            .trim_matches(|letter: char| letter.is_whitespace() || letter == '\'' || letter == '"');
        let (address, secret) = text.split_once('#')?;
        let origin = address.strip_suffix(PAGE)?;
        let known = origin.starts_with("https://") || origin.starts_with("http://");
        let whole = !secret.is_empty()
            && (secret.bytes())
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
        (known && whole).then(|| Self {
            origin: origin.to_owned(),
            secret: secret.to_owned(),
        })
    }

    /// The link as the hub shows it.
    pub fn address(&self) -> String {
        format!("{}{PAGE}#{}", self.origin, self.secret)
    }

    /// The command to run on the Mac. A shell would take a bare `#` for a comment only after a
    /// space; the quotes keep the rest of the address safe too.
    pub fn command(&self) -> String {
        format!("tether join '{}'", self.address())
    }

    /// The command to run on a Linux machine, or in WSL on a Windows PC.
    pub fn linux_command(&self) -> String {
        format!("tether-fleet join '{}'", self.address())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_read_as_it_was_made_and_other_addresses_are_none() {
        let link = Link {
            origin: "https://fleet.example.com".into(),
            secret: "a-b_C1".into(),
        };
        assert_eq!(Link::parse(&link.address()), Some(link.clone()));
        assert_eq!(
            Link::parse(&format!(" '{}'\n", link.address())),
            Some(link.clone())
        );
        assert!(!format!("{link:?}").contains("a-b_C1"));
        for other in [
            "",
            "https://fleet.example.com",
            "https://fleet.example.com/join#a-b_C1",
            "https://fleet.example.com/join-mac",
            "https://fleet.example.com/join-mac#",
            "https://fleet.example.com/join-mac#a b",
            "ftp://fleet.example.com/join-mac#a-b_C1",
        ] {
            assert_eq!(Link::parse(other), None, "{other}");
        }
    }
}
