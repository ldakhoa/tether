//! Remote endpoint selection and the URL-only connection profile.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::IpAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use base64::Engine;
use http::{HeaderValue, Uri};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::render::print_json;
use crate::session::{Failure, Options, Session, exit};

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
        let url = Self::parse(raw).map_err(|message| format!("--public-origin: {message}"))?;
        if url.0.path() != "/" {
            return Err(
                "--public-origin: give only the scheme and host, with an optional port".into(),
            );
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

    pub(crate) fn host(&self) -> &str {
        self.0
            .host()
            .expect("validated URL")
            .trim_matches(['[', ']'])
    }

    pub(crate) fn port(&self) -> u16 {
        self.0
            .port_u16()
            .unwrap_or_else(|| default_port(self.0.scheme_str().expect("validated URL")))
    }

    pub(crate) fn tls(&self) -> bool {
        self.0.scheme_str() == Some("https")
    }

    pub(crate) fn mcp_path(&self) -> &str {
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

fn profile_path() -> Result<PathBuf, Failure> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|home| !home.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })
        .ok_or_else(|| {
            Failure::new(
                exit::FAILED,
                "Set XDG_CONFIG_HOME or HOME to use a saved connection.",
            )
        })?;
    Ok(config.join("tether").join("remote.json"))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    url: String,
}

fn profile_error(error: impl std::fmt::Display) -> Failure {
    Failure::new(
        exit::FAILED,
        format!("Remote connection profile (remote.json): {error}"),
    )
}

fn load(path: &Path) -> Result<Option<RemoteUrl>, Failure> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(profile_error(error)),
    };
    let profile: Profile = serde_json::from_slice(&bytes).map_err(profile_error)?;
    RemoteUrl::parse(&profile.url)
        .map(Some)
        .map_err(profile_error)
}

fn save(path: &Path, url: &RemoteUrl) -> Result<(), Failure> {
    let directory = path.parent().expect("profile directory");
    fs::create_dir_all(directory).map_err(profile_error)?;
    let temp = directory.join(format!(".remote-{}.tmp", random_token()?));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temp)
        .map_err(profile_error)?;
    let result = (|| {
        serde_json::to_writer(&mut file, &Profile { url: url.url() })?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(profile_error)
}

pub fn target(options: &Options) -> Result<Option<RemoteUrl>, Failure> {
    if let Some(raw) = options
        .url
        .clone()
        .or_else(|| std::env::var("TETHER_URL").ok())
    {
        return RemoteUrl::parse(&raw)
            .map(Some)
            .map_err(|message| Failure::new(exit::USAGE, message));
    }
    match profile_path() {
        Ok(path) => load(&path),
        // Without a home or config directory there is no saved target.
        Err(_) => Ok(None),
    }
}

pub fn token(flag: Option<&str>) -> Option<String> {
    flag.map(str::to_owned)
        .or_else(|| std::env::var("TETHER_AUTH_TOKEN").ok())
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

pub fn random_token() -> Result<String, Failure> {
    let mut random = [0; 32];
    SystemRandom::new()
        .fill(&mut random)
        .map_err(|_| Failure::new(exit::FAILED, "Could not get random bytes from the system."))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random))
}

pub fn connect(raw: Option<&str>, options: &Options, json_output: bool) -> Result<(), Failure> {
    let path = profile_path()?;
    let url = if let Some(raw) = raw {
        let url = RemoteUrl::parse(raw).map_err(|message| Failure::new(exit::USAGE, message))?;
        Session::open_remote(url.clone(), options)?;
        save(&path, &url)?;
        Some(url)
    } else {
        load(&path)?
    };
    let url = url.map(|url| url.url());
    if json_output {
        print_json(&serde_json::json!({ "url": url }));
    } else if let Some(url) = url {
        if raw.is_some() {
            println!("Connected to {url}. Set TETHER_AUTH_TOKEN for future commands.");
        } else {
            println!("{url}");
        }
    } else {
        println!("No remote connection is saved.");
    }
    Ok(())
}

pub fn disconnect(json_output: bool) -> Result<(), Failure> {
    if let Ok(path) = profile_path() {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(profile_error(error)),
        }
    }
    if json_output {
        print_json(&serde_json::json!({ "url": null }));
    } else {
        println!("No remote connection is saved.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_origins_and_keeps_explicit_endpoints() {
        let url = RemoteUrl::parse("HTTPS://EXAMPLE.COM:443/mcp").unwrap();
        assert_eq!(url.url(), "https://example.com/mcp");
        assert_eq!(url.port(), 443);
        assert!(url.tls());
        assert_eq!(url.mcp_path(), "/mcp");
        let url = RemoteUrl::public_origin("http://[::1]:8080/").unwrap();
        assert_eq!(url.url(), "http://[::1]:8080");
        assert_eq!(url.authority(), "[::1]:8080");
        assert_eq!(url.host(), "::1");
        assert_eq!(url.port(), 8080);
    }

    #[test]
    fn rejects_non_http_urls_and_addresses_that_could_carry_credentials() {
        for raw in [
            "ftp://example.com",
            "/mcp",
            "https://",
            "https://user:secret@example.com",
            "https://example.com/?token=secret",
            "https://example.com/#secret",
            "https://example.com:65536",
            "https://example.com:",
            "https://example.com:0",
            "https://example.com:port",
            "https://[invalid]",
            "https://bad..example.com",
        ] {
            assert!(RemoteUrl::parse(raw).is_err(), "{raw}");
        }
        assert!(RemoteUrl::public_origin("https://example.com/mcp").is_err());
    }
}
