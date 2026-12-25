use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use tether_fleet_client::render::print_json;
use tether_fleet_client::session::exit;
use tether_hub_link::health::{self, HUB_HEADER, LISTEN_VARIABLE};

use crate::workers::compare;
use crate::{android, ios, network, probe};

pub(crate) mod service;
mod worker;

const HELP: &str = "Usage: tether-fleet doctor [ios|android|hub] [--listen <address>] [--json]
       tether-fleet doctor android --serve [--json]
       tether-fleet doctor hub --hub <origin> [--json]
       tether-fleet doctor net-filter [--json]
       tether-fleet doctor service [--json]
       tether-fleet doctor --fix [service|permissions|socket|program] [--yes]
       tether-fleet doctor worker --state-dir <absolute-path> [--pool-slot <absolute-path>] [--json]
       tether-fleet doctor workers <workers-file> [--json]
Use workers to compare the devices in a pool's folders with the records of its supervisor: parked
slots, devices no record knows, records without a device and phases that take too long, each with the
command to run next. It changes nothing.
Use worker to inspect shared and dedicated cleanup markers without changing state or contacting the hub.
Check local host tools and the local hub port without booting devices.
Use hub for the port check alone. --listen overrides TETHER_HUB_LISTEN (default 127.0.0.1:48640).
On a busy loopback port, check /healthz without credentials. Only --hub contacts an explicit origin.
Use --hub to check /healthz via HTTPS (HTTP only on loopback). No credentials or redirects.
Use android --serve on a machine that will serve Android emulators to a hub: it checks the SDK, adb
and emulator, the image a lease gets, hardware acceleration (/dev/kvm on Linux), disk space in the
home folder, memory and whether the machine is itself virtual. In WSL on a Windows PC it also checks
the distribution.
Default: Android, plus iOS on macOS. Use net-filter to require only the iOS network filter.
Warnings do not change the exit status. Failed checks exit 1.";

#[derive(Debug, PartialEq)]
pub enum Status {
    Ok,
    Warning,
    Fail,
}

#[derive(Debug, PartialEq)]
pub struct Check {
    pub id: &'static str,
    pub status: Status,
    pub message: String,
    worker_generation: Option<String>,
}

impl Check {
    pub fn new(id: &'static str, status: Status, message: impl Into<String>) -> Self {
        Self {
            id,
            status,
            message: message.into(),
            worker_generation: None,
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

fn health_status(reply: &[u8]) -> Status {
    let Some((head, "ok\n")) = std::str::from_utf8(reply)
        .ok()
        .and_then(|text| text.split_once("\r\n\r\n"))
    else {
        return Status::Fail;
    };
    let mut headers = head.split("\r\n");
    if !headers
        .next()
        .is_some_and(|line| line.starts_with("HTTP/1.1 200 "))
    {
        return Status::Fail;
    }
    for header in headers {
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case(HUB_HEADER)
        {
            return if value.trim() == "ok" {
                Status::Ok
            } else {
                Status::Fail
            };
        }
    }
    Status::Warning
}

fn port_check(listen: SocketAddr) -> Check {
    let address = health::local_address(listen);
    let check = |status, message| Check::new("hub_port", status, message);
    if !address.ip().is_loopback() {
        return check(
            Status::Warning,
            format!(
                "Skipped {address}: doctor only checks loopback. Use tether-hub health on the hub machine."
            ),
        );
    }
    match TcpListener::bind(address) {
        Ok(_) if address.port() == 0 => {
            return check(
                Status::Ok,
                format!("An automatic port is available on {}.", address.ip()),
            );
        }
        Ok(_) => return check(Status::Ok, format!("The hub address {address} is free.")),
        Err(error) if error.kind() != std::io::ErrorKind::AddrInUse => {
            return check(Status::Fail, format!("Cannot bind {address}: {error}"));
        }
        Err(_) => (),
    }
    let status = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .and_then(|runtime| runtime.block_on(health::response(address, Duration::from_secs(1))))
        .map_or(Status::Fail, |reply| health_status(&reply));
    let message = match status {
        Status::Ok => format!("A Fleet hub is already running on {address}."),
        Status::Warning => format!(
            "{address} answers /healthz but did not identify itself. It may be an older hub."
        ),
        Status::Fail => format!(
            "{address} is in use and did not answer as a healthy hub. Check the service or choose another --listen address."
        ),
    };
    check(status, message)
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

/// The socket `tether` on this computer uses.
fn local_socket() -> std::path::PathBuf {
    let variable = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    if let Some(path) = variable("TETHER_MCP_SOCKET") {
        return path.into();
    }
    let program = std::env::current_exe().unwrap_or_default();
    let identity = tether_core::identity::AppIdentity::for_helper(&program, variable);
    identity.socket_path(Path::new(&variable("HOME").unwrap_or_else(|| "/".into())))
}

/// A Mac that lends its devices away takes no local commands: said here as `tether` says it.
/// Nothing to say while a Tether answers at the socket.
fn local_use_check(socket: &Path) -> Option<Check> {
    if std::os::unix::net::UnixStream::connect(socket).is_ok() {
        return None;
    }
    let hub = tether_core::statefile::local_use_off(socket)?;
    Some(Check::new(
        "local_use",
        Status::Ok,
        tether_core::statefile::local_use_off_sentence(&hub),
    ))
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
        "Node.js 22.18+ was not found in a standard location. Only building the web client from source needs it; prebuilt binaries do not.",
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
                let mut item =
                    json!({"id":check.id, "status":check.label(), "message":check.message});
                if let Some(generation) = check.worker_generation {
                    item["worker_generation"] = Value::String(generation);
                }
                items.push(item);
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

const LOCAL_USAGE: &str = "tether-fleet doctor [ios|android|hub] [--listen <address>] [--json]";
const SERVE_USAGE: &str = "tether-fleet doctor android --serve [--json]";
const HUB_USAGE: &str = "tether-fleet doctor hub --hub <origin> [--json]";
const NET_FILTER_USAGE: &str = "tether-fleet doctor net-filter [--json]";
const WORKER_USAGE: &str =
    "tether-fleet doctor worker --state-dir <absolute-path> [--pool-slot <absolute-path>] [--json]";
const WORKERS_USAGE: &str = "tether-fleet doctor workers <workers-file> [--json]";

/// A wrong doctor argument: what was wrong and the form to type instead. Repeats no value from
/// the command line, which may hold a token typed in the wrong place.
fn wrong(problem: &str, usage: &str) -> String {
    format!("{problem}\nUsage: {usage}\nRun tether-fleet doctor --help for every check.")
}

pub fn run(args: &[String]) -> Result<i32, String> {
    // `doctor service` and `doctor --fix` check and repair the services `tether service` installs.
    let rest = args.get(1..).unwrap_or_default();
    if rest.first().is_some_and(|word| word == "service") || rest.iter().any(|word| word == "--fix")
    {
        return service::run(rest);
    }
    let mut as_json = false;
    let mut words = Vec::new();
    let mut listen = None;
    let mut origin = None;
    let mut serve = false;
    let mut arguments = args.iter();
    let twice = |option: &str| {
        wrong(
            &format!("{option} was given twice; give it once."),
            LOCAL_USAGE,
        )
    };
    while let Some(word) = arguments.next() {
        match word.as_str() {
            "--json" if as_json => return Err(twice("--json")),
            "--json" => as_json = true,
            "--serve" if serve => return Err(twice("--serve")),
            "--serve" => serve = true,
            "--hub" | "--listen" if (word == "--hub" && origin.is_some()) || (word == "--listen" && listen.is_some()) => {
                return Err(twice(word));
            }
            "--hub" => {
                origin = Some(arguments.next().map(String::as_str).ok_or_else(|| {
                    wrong(
                        "--hub needs the hub's origin, for example --hub https://fleet.example.com.",
                        HUB_USAGE,
                    )
                })?)
            }
            "--listen" => {
                listen = Some(arguments.next().map(String::as_str).ok_or_else(|| {
                    wrong(
                        "--listen needs a port or an address with a port, for example --listen 127.0.0.1:48640.",
                        LOCAL_USAGE,
                    )
                })?)
            }
            flag if flag.starts_with("--hub=") => {
                if origin.is_some() {
                    return Err(twice("--hub"));
                }
                origin = flag.strip_prefix("--hub=")
            }
            flag if flag.starts_with("--listen=") => {
                if listen.is_some() {
                    return Err(twice("--listen"));
                }
                listen = flag.strip_prefix("--listen=")
            }
            other => words.push(other),
        }
    }
    if serve && (words != ["doctor", "android"] || listen.is_some() || origin.is_some()) {
        return Err(wrong(
            "--serve goes with doctor android alone.",
            SERVE_USAGE,
        ));
    }
    if serve {
        // Nothing of the hub's port or the web build matters to a worker.
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .filter(|home| home.is_absolute())
            .unwrap_or_else(std::env::temp_dir);
        let checks = android::Sdk::locate().serve_checks(&home);
        return Ok(report(
            [("common", None), ("ios", None), ("android", Some(checks))],
            as_json,
        ));
    }
    if let ["doctor", "worker", rest @ ..] = words.as_slice() {
        if rest
            .first()
            .is_some_and(|word| matches!(*word, "--help" | "-h"))
        {
            println!("{HELP}");
            return Ok(exit::OK);
        }
        if listen.is_some() || origin.is_some() {
            return Err(wrong(
                "doctor worker checks this machine's worker state only; leave out --hub and --listen.",
                WORKER_USAGE,
            ));
        }
        let mut state = None;
        let mut slot = None;
        for pair in rest.chunks(2) {
            let (flag, directory) = match *pair {
                [flag, directory] => (flag, directory),
                [flag] if matches!(flag, "--state-dir" | "--pool-slot") => {
                    return Err(wrong(
                        &format!("{flag} needs an absolute path."),
                        WORKER_USAGE,
                    ));
                }
                _ => {
                    return Err(wrong(
                        "doctor worker takes only --state-dir, --pool-slot and --json.",
                        WORKER_USAGE,
                    ));
                }
            };
            let target = match flag {
                "--state-dir" if state.is_none() => &mut state,
                "--pool-slot" if slot.is_none() => &mut slot,
                "--state-dir" | "--pool-slot" => {
                    return Err(wrong(
                        &format!("{flag} was given twice; give it once."),
                        WORKER_USAGE,
                    ));
                }
                _ => {
                    return Err(wrong(
                        "doctor worker takes only --state-dir, --pool-slot and --json.",
                        WORKER_USAGE,
                    ));
                }
            };
            let path = Path::new(directory.trim_end_matches('/'));
            if !path.is_absolute() || directory.split('/').any(|c| matches!(c, "." | "..")) {
                return Err(wrong(
                    &format!("{flag} needs an absolute path without . or .. in it."),
                    WORKER_USAGE,
                ));
            }
            *target = Some(path);
        }
        let state = state.ok_or_else(|| {
            wrong(
                "doctor worker needs --state-dir with the worker's state folder.",
                WORKER_USAGE,
            )
        })?;
        let checks = worker::checks(state, slot).ok_or_else(|| {
            wrong(
                "--pool-slot must name a numbered slot folder, 1 to 16, inside the pool, such as <pool>/1.",
                WORKER_USAGE,
            )
        })?;
        return Ok(report(
            [("common", Some(checks)), ("ios", None), ("android", None)],
            as_json,
        ));
    }
    if let ["doctor", "workers", rest @ ..] = words.as_slice() {
        if rest
            .first()
            .is_some_and(|word| matches!(*word, "--help" | "-h"))
        {
            println!("{HELP}");
            return Ok(exit::OK);
        }
        if listen.is_some() || origin.is_some() {
            return Err(wrong(
                "doctor workers checks this machine's worker pool only; leave out --hub and --listen.",
                WORKERS_USAGE,
            ));
        }
        let [file] = rest else {
            return Err(wrong(
                "doctor workers takes one workers file and --json.",
                WORKERS_USAGE,
            ));
        };
        if file.starts_with('-') {
            return Err(wrong(
                "doctor workers takes one workers file and --json.",
                WORKERS_USAGE,
            ));
        }
        let mut checks = crate::workers::wsl_checks(Path::new(file));
        checks.extend(compare::checks(Path::new(file)));
        return Ok(report(
            [("common", Some(checks)), ("ios", None), ("android", None)],
            as_json,
        ));
    }
    if let Some(raw) = origin {
        if listen.is_some() {
            return Err(wrong(
                "--hub and --listen check different things: --hub a hub at an address, --listen the hub port on this machine. Give one of them.",
                HUB_USAGE,
            ));
        }
        if words != ["doctor", "hub"] {
            return Err(wrong("--hub goes with doctor hub.", HUB_USAGE));
        }
        let address = tether_hub_link::HubAddress::parse(raw).map_err(|error| {
            wrong(
                &format!("{error} For example: --hub https://fleet.example.com"),
                HUB_USAGE,
            )
        })?;
        // The service headers go with the health check, as with every request to the hub. Their
        // names are shown, never their values.
        let variable = tether_hub_link::service_headers::FLEET_VARIABLE;
        let source = tether_hub_link::service_headers::fleet();
        let headers = match &source {
            Ok(file) => file.current(),
            Err(_) => Default::default(),
        };
        let check = match tether_fleet_client::http_client::probe_hub_health(&address, &headers) {
            Ok(()) => Check::new(
                "hub_health",
                Status::Ok,
                "Fleet /healthz responded. Login and WebSockets were not tested.",
            ),
            Err(reason) => Check::new("hub_health", Status::Fail, reason),
        };
        let mut checks = vec![check];
        if std::env::var_os(variable).is_some_and(|path| !path.is_empty()) {
            checks.push(match source {
                Ok(file) => match file.problem() {
                    None => Check::new(
                        "service_headers",
                        Status::Ok,
                        format!(
                            "Sent {} service header(s) from {variable}: {}.",
                            headers.names().len(),
                            headers.names().join(", ")
                        ),
                    ),
                    Some(reason) => Check::new("service_headers", Status::Fail, reason),
                },
                Err(reason) => Check::new("service_headers", Status::Fail, reason),
            });
        }
        return Ok(report(
            [("common", Some(checks)), ("ios", None), ("android", None)],
            as_json,
        ));
    }
    let (check_ios, check_android) = match words.as_slice() {
        ["doctor", "--help" | "-h"]
        | [
            "doctor",
            "android" | "ios" | "hub" | "net-filter",
            "--help" | "-h",
        ] => {
            println!("{HELP}");
            return Ok(exit::OK);
        }
        ["doctor", "net-filter"] if listen.is_none() => {
            return Ok(report(
                [
                    ("common", None),
                    ("ios", Some(vec![network::check()])),
                    ("android", None),
                ],
                as_json,
            ));
        }
        ["doctor", "net-filter"] => {
            return Err(wrong(
                "doctor net-filter takes no --listen.",
                NET_FILTER_USAGE,
            ));
        }
        ["doctor", "ios"] => (true, false),
        ["doctor", "android"] => (false, true),
        ["doctor", "hub"] => (false, false),
        ["doctor"] => (cfg!(target_os = "macos"), true),
        ["doctor", rest @ ..] if rest.iter().any(|word| word.starts_with('-')) => {
            return Err(wrong(
                "doctor takes only --hub, --listen and --json (and, with worker, --state-dir and --pool-slot).",
                LOCAL_USAGE,
            ));
        }
        _ => {
            return Err(wrong(
                "doctor takes one check: ios, android, hub, net-filter, worker or workers.",
                LOCAL_USAGE,
            ));
        }
    };
    let configured = std::env::var(LISTEN_VARIABLE)
        .ok()
        .filter(|value| !value.is_empty());
    let address = health::listen_address(listen.or(configured.as_deref())).map_err(|_| {
        wrong(
            "Use a port, or an IP address with a port, for --listen or TETHER_HUB_LISTEN.",
            LOCAL_USAGE,
        )
    })?;
    let mut common = Vec::new();
    if check_ios || check_android {
        common.push(node_check());
    }
    common.push(port_check(address));
    common.extend(local_use_check(&local_socket()));
    Ok(report(
        [
            ("common", Some(common)),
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
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        assert_eq!(
            port_check(listener.local_addr().unwrap()).status,
            Status::Fail
        );
        assert_eq!(
            port_check("127.0.0.1:0".parse().unwrap()).status,
            Status::Ok
        );
        assert_eq!(
            port_check("192.0.2.1:443".parse().unwrap()).status,
            Status::Warning
        );
    }

    #[test]
    fn health_needs_the_status_body_and_hub_marker() {
        assert_eq!(
            health_status(b"HTTP/1.1 200 OK\r\nX-Tether-Hub: ok\r\n\r\nok\n"),
            Status::Ok
        );
        assert_eq!(
            health_status(b"HTTP/1.1 200 OK\r\n\r\nok\n"),
            Status::Warning
        );
        for reply in [
            "HTTP/1.1 302 Found\r\nX-Tether-Hub: ok\r\n\r\nok\n",
            "HTTP/1.1 200 OK\r\nX-Tether-Hub: no\r\n\r\nok\n",
            "HTTP/1.1 200 OK\r\n\r\nX-Tether-Hub: ok\r\n\r\nok\n",
            "HTTP/1.1 200 OK\r\nX-Tether-Hub: ok\r\n\r\nnot ok\n",
        ] {
            assert_eq!(health_status(reply.as_bytes()), Status::Fail);
        }
    }

    #[test]
    fn a_mac_that_lends_its_devices_is_named_while_nothing_answers_there() {
        let folder = std::env::temp_dir().join(format!("tether-local-use-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let socket = folder.join("s");
        assert_eq!(local_use_check(&socket), None);
        tether_core::statefile::write_local_use_off(&socket, "https://hub.example.com").unwrap();
        let check = local_use_check(&socket).unwrap();
        assert_eq!((check.id, check.status), ("local_use", Status::Ok));
        assert!(
            check.message.ends_with("through https://hub.example.com."),
            "{}",
            check.message
        );
        std::fs::remove_dir_all(folder).unwrap();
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
