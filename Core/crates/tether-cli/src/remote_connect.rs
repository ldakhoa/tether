//! Remote endpoint selection and the URL-only connection profile.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use base64::Engine;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::render::print_json;
use crate::session::{Failure, Options, Session, exit};

pub use tether_fleet_client::remote_connect::{RemoteUrl, authorization};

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
    Ok(config
        .join(crate::identity().command_name())
        .join("remote.json"))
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

/// The remote Tether a command goes to, if any: `--url`, then `TETHER_URL`, then the saved
/// connection. `--socket` names a Tether on this Mac, so without `--url` neither the environment
/// nor a saved connection can send the command to another one.
pub fn target(options: &Options) -> Result<Option<RemoteUrl>, Failure> {
    if options.url.is_none() && options.socket.is_some() {
        return Ok(None);
    }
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
