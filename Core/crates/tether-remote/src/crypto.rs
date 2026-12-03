//! Keys and the Noise and SPAKE2 parameters. No cipher here is ours: X25519, ChaCha20-Poly1305
//! and SHA-256 through `snow` (the Noise Protocol Framework), SPAKE2 over Ed25519 through
//! `spake2`, and HKDF-SHA-256 to turn the SPAKE2 key into the Noise pre-shared key.

use hkdf::Hkdf;
use sha2::{Digest, Sha256};

use crate::error::ProtocolError;

/// First contact: authenticated by the code through SPAKE2, it exchanges long-term keys.
pub const NOISE_PAIRING: &str = "Noise_XXpsk3_25519_ChaChaPoly_SHA256";
/// Every later session: both long-term keys are already known to the other side.
pub const NOISE_SESSION: &str = "Noise_KK_25519_ChaChaPoly_SHA256";

pub const KEY_LEN: usize = 32;

/// A long-term X25519 key pair. Platforms keep the private key in their secure store
/// (the Keychain on Apple platforms).
#[derive(Clone, PartialEq, Eq)]
pub struct KeyPair {
    pub private_key: Vec<u8>,
    pub public_key: Vec<u8>,
}

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyPair")
            .field("public_key", &fingerprint(&self.public_key))
            .finish_non_exhaustive()
    }
}

impl KeyPair {
    pub(crate) fn validate(&self) -> Result<(), ProtocolError> {
        if self.private_key.len() == KEY_LEN && self.public_key.len() == KEY_LEN {
            Ok(())
        } else {
            Err(ProtocolError::InvalidKey)
        }
    }
}

pub fn generate_keypair() -> KeyPair {
    let params = NOISE_SESSION
        .parse()
        .expect("the Noise pattern name is valid");
    let keypair = snow::Builder::new(params)
        .generate_keypair()
        .expect("the system random source works");
    KeyPair {
        private_key: keypair.private,
        public_key: keypair.public,
    }
}

/// A short, stable rendering of a public key for people to compare, e.g. `7KQ2-M9XD-4TJA`.
pub fn fingerprint(public_key: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let digest = Sha256::digest(public_key);
    let mut bits: u64 = 0;
    for byte in &digest[..8] {
        bits = (bits << 8) | u64::from(*byte);
    }
    let mut out = String::with_capacity(14);
    for index in 0..12 {
        if index > 0 && index % 4 == 0 {
            out.push('-');
        }
        let shift = 64 - 5 * (index + 1);
        out.push(ALPHABET[((bits >> shift) & 31) as usize] as char);
    }
    out
}

/// 128 random bits as lowercase hex, for client and host identifiers.
pub fn random_id() -> String {
    let mut bytes = [0u8; 16];
    fill_random(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn fill_random(bytes: &mut [u8]) {
    getrandom::getrandom(bytes).expect("the system random source works");
}

pub(crate) fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u32).to_be_bytes());
        hasher.update(part);
    }
    hasher.finalize().into()
}

/// The Noise pre-shared key for pairing, bound to the hellos both sides exchanged.
pub(crate) fn pairing_psk(spake_key: &[u8], transcript: &[u8]) -> [u8; KEY_LEN] {
    let mut psk = [0u8; KEY_LEN];
    Hkdf::<Sha256>::new(Some(transcript), spake_key)
        .expand(b"tether-remote v1 pairing psk", &mut psk)
        .expect("32 bytes is a valid HKDF-SHA-256 output length");
    psk
}

pub(crate) const SPAKE_CLIENT_ID: &[u8] = b"tether-remote client";
pub(crate) const SPAKE_HOST_ID: &[u8] = b"tether-remote host";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keypairs_are_32_byte_x25519_keys() {
        let a = generate_keypair();
        let b = generate_keypair();
        assert!(a.validate().is_ok());
        assert_ne!(a.public_key, b.public_key);
    }

    #[test]
    fn fingerprints_are_stable_and_readable() {
        let key = [7u8; 32];
        let print = fingerprint(&key);
        assert_eq!(print, fingerprint(&key));
        assert_eq!(print.len(), 14);
        assert_eq!(print.matches('-').count(), 2);
        assert_ne!(print, fingerprint(&[8u8; 32]));
    }

    #[test]
    fn ids_are_random_hex() {
        let id = random_id();
        assert_eq!(id.len(), 32);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(id, random_id());
    }

    #[test]
    fn the_psk_depends_on_the_transcript() {
        assert_ne!(pairing_psk(b"k", b"a"), pairing_psk(b"k", b"b"));
        assert_ne!(pairing_psk(b"k", b"a"), pairing_psk(b"j", b"a"));
    }
}
