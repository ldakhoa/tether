//! Signing in a command line through a browser: what the hub and `tether-fleet login --browser`
//! have to agree on.
//!
//! The command line asks for a pairing and gets two codes. It keeps the device code, with which
//! alone the token is fetched, and shows the user code, which a signed-in member types on the
//! hub's page to say that the command line is theirs. The pattern is RFC 8628's. The page's
//! address never carries the code, so that nobody can be sent a link that only needs a click.

/// Where a pairing is asked for.
pub const START: &str = "/api/v1/cli/logins";
/// Where the device code is exchanged for the token once somebody agreed.
pub const TOKEN: &str = "/api/v1/cli/logins/token";
/// The hub's page on which the user code is typed.
pub const PAGE: &str = "/cli-login";
/// How long a pairing lasts, in seconds.
pub const LIFETIME: u32 = 600;
/// How long a command line waits between two questions, in seconds, and by how much that grows
/// each time it did not.
pub const INTERVAL: u32 = 5;
/// The longest wait between two questions, in seconds.
pub const LONGEST_INTERVAL: u32 = 60;
/// The letters of a user code: no vowels, so that it spells nothing, and none that is easily
/// read as another.
pub const LETTERS: &[u8; 20] = b"BCDFGHJKLMNPQRSTVWXZ";
/// How many letters a user code has.
pub const LENGTH: usize = 8;

/// A user code as a person typed it, in the one form the hub knows: letters of either case, with
/// or without spaces and hyphens. None when it cannot be one.
pub fn normal(typed: &str) -> Option<String> {
    let mut code = String::with_capacity(LENGTH);
    for letter in typed.chars() {
        if matches!(letter, ' ' | '-') {
            continue;
        }
        let letter = letter.to_ascii_uppercase();
        if code.len() == LENGTH || !LETTERS.contains(&u8::try_from(letter).ok()?) {
            return None;
        }
        code.push(letter);
    }
    (code.len() == LENGTH).then_some(code)
}

/// A user code as it is shown, in two halves.
pub fn shown(code: &str) -> String {
    match code.split_at_checked(LENGTH / 2) {
        Some((first, second)) => format!("{first}-{second}"),
        None => code.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_read_however_it_is_typed_and_nothing_else_is_one() {
        for typed in ["BCDF-GHJK", "bcdfghjk", " bcdf ghjk ", "b-c-d-f-g-h-j-k"] {
            assert_eq!(normal(typed).as_deref(), Some("BCDFGHJK"), "{typed}");
        }
        for typed in [
            "",
            "BCDF-GHJ",
            "BCDF-GHJKL",
            "ACDF-GHJK",
            "BCDF-GH1K",
            "BCDF_GHJK",
            "BCDF-GHJ\u{212a}",
        ] {
            assert_eq!(normal(typed), None, "{typed}");
        }
        assert_eq!(shown("BCDFGHJK"), "BCDF-GHJK");
        assert_eq!(normal(&shown("BCDFGHJK")).as_deref(), Some("BCDFGHJK"));
    }
}
