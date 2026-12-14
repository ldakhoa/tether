use crate::session::{Failure, exit};
use http::{HeaderValue, Uri};
use std::net::IpAddr;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteUrl(Uri);

impl RemoteUrl {
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        const INVALID: &str =
            "expected an HTTP or HTTPS URL without credentials, a query or a fragment";
        if raw.contains(['?', '#', '\\']) {
            return Err(INVALID);
        }
        let uri: Uri = raw.parse().map_err(|_| INVALID)?;
        let scheme = match uri.scheme_str() {
            Some("http") => "http",
            Some("https") => "https",
            _ => return Err(INVALID),
        };
        let authority = uri.authority().ok_or(INVALID)?;
        if authority.as_str().contains('@') {
            return Err(INVALID);
        }
        let host = authority.host();
        let suffix = authority.as_str().strip_prefix(host).ok_or(INVALID)?;
        let port = match suffix {
            "" => None,
            _ => Some(
                authority
                    .port_u16()
                    .filter(|port| *port != 0)
                    .ok_or(INVALID)?,
            ),
        };
        if !valid_host(host) {
            return Err(INVALID);
        }
        let mut normalized = format!("{scheme}://{}", host.to_ascii_lowercase());
        if let Some(port) = port.filter(|port| *port != default_port(scheme)) {
            normalized.push_str(&format!(":{port}"));
        }
        normalized.push_str(uri.path());
        Ok(Self(normalized.parse().map_err(|_| INVALID)?))
    }

    pub fn public_origin(raw: &str) -> Result<Self, String> {
        Self::origin(raw, "--public-origin")
    }

    pub fn origin(raw: &str, option: &str) -> Result<Self, String> {
        let url = Self::parse(raw).map_err(|message| format!("{option}: {message}"))?;
        if url.0.path() != "/" {
            return Err(format!(
                "{option}: give only the scheme and host, with an optional port"
            ));
        }
        Ok(url)
    }

    pub fn url(&self) -> String {
        let url = self.0.to_string();
        if self.0.path() == "/" {
            url.trim_end_matches('/').to_owned()
        } else {
            url
        }
    }

    pub fn authority(&self) -> &str {
        self.0.authority().expect("validated URL").as_str()
    }

    pub fn host(&self) -> &str {
        self.0
            .host()
            .expect("validated URL")
            .trim_matches(['[', ']'])
    }

    pub fn port(&self) -> u16 {
        self.0
            .port_u16()
            .unwrap_or_else(|| default_port(self.0.scheme_str().expect("validated URL")))
    }

    pub fn tls(&self) -> bool {
        self.0.scheme_str() == Some("https")
    }

    pub fn mcp_path(&self) -> &str {
        match self.0.path() {
            "/" => "/mcp",
            path => path,
        }
    }
}

fn default_port(scheme: &str) -> u16 {
    if scheme == "https" { 443 } else { 80 }
}

fn valid_host(host: &str) -> bool {
    if let Some(ipv6) = host.strip_prefix('[').and_then(|ip| ip.strip_suffix(']')) {
        return ipv6.parse::<IpAddr>().is_ok_and(|ip| ip.is_ipv6());
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    name.len() <= 253
        && name.split('.').all(|label| {
            let bytes = label.as_bytes();
            bytes.len() <= 63
                && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
                && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
                && bytes
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        })
}

pub fn authorization(token: &str) -> Result<HeaderValue, Failure> {
    let value = token.trim_end_matches('=');
    if value.is_empty()
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~+/".contains(&b))
    {
        return Err(Failure::new(
            exit::USAGE,
            "Pass a valid bearer token in --auth-token or TETHER_AUTH_TOKEN.",
        ));
    }
    let mut value =
        HeaderValue::from_str(&format!("Bearer {token}")).expect("validated bearer token");
    value.set_sensitive(true);
    Ok(value)
}
