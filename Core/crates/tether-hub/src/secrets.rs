//! Tokens, invite secrets and session ids: 256 random bits each, kept only as SHA-256 hashes.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::{SecureRandom, SystemRandom};
use subtle::ConstantTimeEq;

/// Bounded input supplied by the hub operator. Reject devices, symbolic links
/// and files that another account can change or (for secrets) read.
pub(crate) fn operator_file(path: &std::path::Path, private: bool, limit: u64) -> Option<Vec<u8>> {
    tether_hub_link::operator_file::read(path, private, limit).ok()
}

/// What a host token starts with, so that one is recognisable where it is pasted.
pub const HOST_TOKEN_PREFIX: &str = "thub_host_";

/// 32 random bytes in URL-safe base64 without padding (43 characters).
pub fn random_secret() -> String {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system's random number generator works");
    URL_SAFE_NO_PAD.encode(bytes)
}

/// A code a person reads from one screen and types on another ([`tether_hub_link::cli_login`]).
pub(crate) fn user_code() -> String {
    use tether_hub_link::cli_login::{LENGTH, LETTERS};
    // Bytes over the last whole round of the alphabet are thrown away: every letter is as likely.
    let fair = u8::MAX - u8::MAX % LETTERS.len() as u8;
    let mut code = String::with_capacity(LENGTH);
    while code.len() < LENGTH {
        let mut bytes = [0u8; 16];
        SystemRandom::new()
            .fill(&mut bytes)
            .expect("the system's random number generator works");
        let letters = bytes.iter().filter(|byte| **byte < fair);
        code.extend(
            letters
                .map(|byte| char::from(LETTERS[usize::from(*byte) % LETTERS.len()]))
                .take(LENGTH - code.len()),
        );
    }
    code
}

/// A new host token.
pub fn host_token() -> String {
    format!("{HOST_TOKEN_PREFIX}{}", random_secret())
}

/// The SHA-256 of `secret`, as stored: URL-safe base64 without padding.
pub fn hash(secret: &str) -> String {
    URL_SAFE_NO_PAD.encode(ring::digest::digest(
        &ring::digest::SHA256,
        secret.as_bytes(),
    ))
}

/// The identifier the hub gives the member of an invite, from the hash of the invite's secret:
/// stable while the invite lasts, never the same for two invites (an invite's id can be reused
/// after a removal, its secret not), and no help in finding the secret. Macs keep it with the
/// pairings members make, to know every browser of one member as one person.
pub fn member_id(secret_hash: &str) -> String {
    let digest = hash(&format!("tether-hub member {secret_hash}"));
    format!("m_{}", &digest[..22])
}

/// Whether `secret` hashes to `stored`, compared in constant time.
pub fn matches(stored: &str, secret: &str) -> bool {
    bool::from(stored.as_bytes().ct_eq(hash(secret).as_bytes()))
}

/// Whether `text` looks like a secret this hub makes: 43 URL-safe base64 characters, optionally
/// after the host token prefix. Anything else is refused before hashing.
pub fn well_formed(text: &str) -> bool {
    let body = text.strip_prefix(HOST_TOKEN_PREFIX).unwrap_or(text);
    body.len() == 43
        && body
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_random_and_match_only_their_hash() {
        let a = random_secret();
        let b = random_secret();
        assert_ne!(a, b);
        assert!(well_formed(&a));
        assert!(well_formed(&host_token()));
        assert!(!well_formed("short"));
        assert!(matches(&hash(&a), &a));
        assert!(!matches(&hash(&a), &b));
        let codes: std::collections::BTreeSet<String> = (0..64).map(|_| user_code()).collect();
        assert_eq!(codes.len(), 64);
        for code in codes {
            assert_eq!(tether_hub_link::cli_login::normal(&code), Some(code));
        }
    }
}
