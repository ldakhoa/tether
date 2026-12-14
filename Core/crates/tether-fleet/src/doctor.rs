use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;

use crate::{android, ios, network, probe};

const HELP: &str = "Usage: tether-fleet doctor [ios|android|net-filter] [--json]
Check local host tools and the default hub port. No hub connection or device boot.
Default: Android, plus iOS on macOS. Use net-filter to require only the iOS network filter.
Warnings do not change the exit status. Failed checks exit 1.";

#[derive(Debug, PartialEq)]
pub enum Status {
    Ok,
    Warning,
    Fail,
}

#[derive(Debug)]
pub struct Check {
    pub id: &'static str,
    pub status: Status,
    pub message: String,
}

impl Check {
    pub fn new(id: &'static str, status: Status, message: impl Into<String>) -> Self {
        Self {
            id,
            status,
            message: message.into(),
        }
    }

    pub fn required(id: &'static str, ready: bool, pass: &str, fail: &str) -> Self {
        if ready {
            Self::new(id, Status::Ok, pass)
        } else {
            Self::new(id, Status::Fail, fail)
        }
    }

    pub fn optional(id: &'static str, ready: bool, pass: &str, warning: &str) -> Self {
        if ready {
            Self::new(id, Status::Ok, pass)
        } else {
            Self::new(id, Status::Warning, warning)
        }
    }

    fn label(&self) -> &str {
        match self.status {
            Status::Ok => "ok",
            Status::Warning => "warning",
            Status::Fail => "fail",
        }
    }
}

fn port_check(port: u16) -> Check {
    let address = (Ipv4Addr::LOCALHOST, port);
    Check::required(
        "hub_port",
        TcpListener::bind(address).is_ok(),
        &format!("The default hub port {port} is free on loopback."),
        &format!(
            "Cannot bind 127.0.0.1:{port}. Check for an existing hub before starting another."
        ),
    )
}

fn supports_web_build(version: &str) -> bool {
    let Some(version) = version.trim().strip_prefix('v') else {
        return false;
    };
    let parts = version
        .split('.')
        .map(str::parse::<u32>)
        .collect::<Vec<_>>();
    matches!(parts.as_slice(), [Ok(major), Ok(minor), Ok(_)] if (*major, *minor) >= (22, 18))
}

fn node_check() -> Check {
    let version = std::env::var_os("PATH")
        .and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join("node"))
                .find(|file| file.is_file())
        })
        .filter(|file| {
            [
                "/opt/homebrew/bin/node",
                "/usr/local/bin/node",
                "/usr/bin/node",
            ]
            .iter()
            .any(|name| file == Path::new(name))
        })
        .and_then(|file| {
            probe::read(
                probe::command(file).arg("--version"),
                Duration::from_secs(3),
                128,
            )
        });
    Check::optional(
        "node",
        matches!(version, Some((true, ref text)) if supports_web_build(text)),
        "Node.js supports building the web client.",
        "Could not confirm Node.js 22.18+ in a standard location. Only web source builds need it.",
    )
}

fn report(groups: [(&str, Option<Vec<Check>>); 3], as_json: bool) -> i32 {
    let mut ok = true;
    let mut result = json!({});
    for (name, checks) in groups {
        let Some(checks) = checks else {
            result[name] = Value::Null;
            continue;
        };
        if !as_json {
            println!("{name}:");
        }
        let mut items = Vec::new();
        for check in checks {
            ok &= check.status != Status::Fail;
            if as_json {
                items.push(json!({"id":check.id, "status":check.label(), "message":check.message}));
            } else {
                println!("  {:7} {}", check.label(), check.message);
            }
        }
        result[name] = Value::Array(items);
    }
    if as_json {
        result["ok"] = Value::Bool(ok);
        print_json(&result);
    }
    if ok { exit::OK } else { exit::FAILED }
}

pub fn run(args: &[String]) -> Result<i32, String> {
    let mut as_json = false;
    let mut words = Vec::new();
    for word in args {
        match word.as_str() {
            "--json" if !as_json => as_json = true,
            other => words.push(other),
        }
    }
    let (check_ios, check_android) = match words.as_slice() {
        ["doctor", "--help" | "-h"]
        | ["doctor", "android" | "ios" | "net-filter", "--help" | "-h"] => {
            println!("{HELP}");
            return Ok(exit::OK);
        }
        ["doctor", "net-filter"] => {
            return Ok(report(
                [
                    ("common", None),
                    ("ios", Some(vec![network::check()])),
                    ("android", None),
                ],
                as_json,
            ));
        }
        ["doctor", "ios"] => (true, false),
        ["doctor", "android"] => (false, true),
        ["doctor"] => (cfg!(target_os = "macos"), true),
        _ => return Err(HELP.into()),
    };
    Ok(report(
        [
            ("common", Some(vec![node_check(), port_check(48640)])),
            ("ios", check_ios.then(ios::checks)),
            (
                "android",
                check_android.then(|| android::Sdk::locate().checks()),
            ),
        ],
        as_json,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_check_does_not_interfere_with_a_running_server() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert_eq!(port_check(port).status, Status::Fail);
        assert_eq!(port_check(0).status, Status::Ok);
    }

    #[test]
    fn node_check_observes_the_source_build_minimum() {
        for version in ["v22.18.0\n", "v23.0.0", "v26.4.2"] {
            assert!(supports_web_build(version));
        }
        for version in [
            "v22.17.9",
            "v21.22.0",
            "v26",
            "v22.18.0-beta",
            "v30.1.2\nextra",
        ] {
            assert!(!supports_web_build(version));
        }
    }
}
