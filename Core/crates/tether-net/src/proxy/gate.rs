//! The user name and password a proxy asks of clients on the network.
//!
//! A listener on every interface serves any device on the local network. With credentials set,
//! only a device that was given them (they are typed into its Wi-Fi proxy settings) can send
//! traffic through this Mac. The setup page stays open, since it only hands out the public
//! root certificate.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http::header::{self, HeaderMap, HeaderValue};
use http::{Response, StatusCode};
use ring::digest::{SHA256, digest};

use super::body::ProxyBody;
use super::forward::text_response;

/// The user name and password a device's proxy asks for (HTTP Basic, RFC 7617).
#[derive(Clone, PartialEq, Eq)]
pub struct ProxyCredentials {
    user: String,
    password: String,
}

impl std::fmt::Debug for ProxyCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The password stays out of logs.
        f.debug_struct("ProxyCredentials")
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

impl ProxyCredentials {
    /// Credentials a proxy can ask for, or why these cannot be used: Basic authentication has
    /// no way to carry a colon in the user name, and empty credentials protect nothing.
    pub fn new(user: impl Into<String>, password: impl Into<String>) -> Result<Self, &'static str> {
        let (user, password) = (user.into(), password.into());
        if user.is_empty() || password.is_empty() {
            Err("The proxy's user name and password must not be empty.")
        } else if user.contains(':') {
            Err("The proxy's user name must not contain a colon.")
        } else if user.chars().chain(password.chars()).any(char::is_control) {
            Err("The proxy's user name and password must not contain control characters.")
        } else {
            Ok(Self { user, password })
        }
    }

    pub fn user(&self) -> &str {
        &self.user
    }

    pub fn password(&self) -> &str {
        &self.password
    }
}

/// Checks what a client sends in `Proxy-Authorization`.
pub(crate) struct Gate {
    /// SHA-256 of `user:password`. Digests are compared instead of the text, so the time the
    /// comparison takes says nothing about how much of a guess was right.
    expected: [u8; 32],
}

impl Gate {
    pub fn new(credentials: &ProxyCredentials) -> Self {
        let pair = format!("{}:{}", credentials.user, credentials.password);
        Self {
            expected: sha256(pair.as_bytes()),
        }
    }

    /// True when `headers` carry the right user name and password.
    pub fn admits(&self, headers: &HeaderMap) -> bool {
        headers
            .get_all(header::PROXY_AUTHORIZATION)
            .iter()
            .any(|value| self.admits_value(value.as_bytes()))
    }

    /// True when `value`, the text of a `Proxy-Authorization` header, is right.
    pub fn admits_value(&self, value: &[u8]) -> bool {
        let Ok(value) = std::str::from_utf8(value) else {
            return false;
        };
        let Some((scheme, encoded)) = value.trim().split_once(' ') else {
            return false;
        };
        if !scheme.eq_ignore_ascii_case("basic") {
            return false;
        }
        let Ok(pair) = STANDARD.decode(encoded.trim()) else {
            return false;
        };
        sha256(&pair) == self.expected
    }

    /// True when the head of a request, as read off the wire, carries the right credentials.
    pub fn admits_head(&self, head: &[u8]) -> bool {
        head.split(|b| *b == b'\n').skip(1).any(|line| {
            let Some(colon) = line.iter().position(|b| *b == b':') else {
                return false;
            };
            line[..colon].eq_ignore_ascii_case(b"proxy-authorization")
                && self.admits_value(&line[colon + 1..])
        })
    }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(digest(&SHA256, bytes).as_ref());
    out
}

/// The answer to a request without the right credentials: 407, asking for them.
pub(crate) fn ask() -> Response<ProxyBody> {
    let mut response = text_response(
        StatusCode::PROXY_AUTHENTICATION_REQUIRED,
        "This proxy needs the user name and password Tether shows for this device.",
    );
    response.headers_mut().insert(
        header::PROXY_AUTHENTICATE,
        HeaderValue::from_static("Basic realm=\"Tether\", charset=\"UTF-8\""),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> Gate {
        Gate::new(&ProxyCredentials::new("tether", "correct horse").unwrap())
    }

    fn basic(pair: &str) -> String {
        format!("Basic {}", STANDARD.encode(pair))
    }

    #[test]
    fn only_the_right_user_name_and_password_are_admitted() {
        let gate = gate();
        assert!(gate.admits_value(basic("tether:correct horse").as_bytes()));
        assert!(
            gate.admits_value(
                basic("tether:correct horse")
                    .replace("Basic", "basic")
                    .as_bytes()
            )
        );
        for wrong in [
            basic("tether:correct hors"),
            basic("tether:correct horse "),
            basic("other:correct horse"),
            basic("tether"),
            "Bearer dGV0aGVyOmNvcnJlY3QgaG9yc2U=".to_owned(),
            "Basic not base64!".to_owned(),
            "Basic".to_owned(),
            String::new(),
        ] {
            assert!(!gate.admits_value(wrong.as_bytes()), "{wrong}");
        }
    }

    #[test]
    fn a_request_head_is_read_for_its_credentials() {
        let gate = gate();
        let right = format!(
            "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com\r\nproxy-authorization: {}\r\n\r\n",
            basic("tether:correct horse")
        );
        assert!(gate.admits_head(right.as_bytes()));
        let wrong = right.replace("proxy-authorization", "authorization");
        assert!(!gate.admits_head(wrong.as_bytes()));
        assert!(!gate.admits_head(b"CONNECT example.com:443 HTTP/1.1\r\n\r\n"));
    }

    #[test]
    fn credentials_basic_authentication_cannot_carry_are_named() {
        assert!(ProxyCredentials::new("tether", "pass:word").is_ok());
        assert!(ProxyCredentials::new("te:ther", "password").is_err());
        assert!(ProxyCredentials::new("", "password").is_err());
        assert!(ProxyCredentials::new("tether", "").is_err());
        assert!(ProxyCredentials::new("tether", "pass\nword").is_err());
    }

    #[test]
    fn the_password_is_not_printed() {
        let text = format!(
            "{:?}",
            ProxyCredentials::new("tether", "correct horse").unwrap()
        );
        assert!(!text.contains("correct horse"), "{text}");
    }
}
