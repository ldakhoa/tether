//! The environment a unit carries: a fixed list of names whose values hold no secret, copied
//! from the environment of the command that installs it. A name that would need a secret in the
//! unit is refused with the file-based way to give it; any other `TETHER_…` name is left out and
//! named, so nobody wonders why a setting did not reach the service.

use std::path::Path;

use crate::Kind;

/// Its presence requires device-pools.json, whatever the value.
pub const REQUIRE_DEVICE_POOLS: &str = "TETHER_HUB_REQUIRE_DEVICE_POOLS";

/// Names copied into the unit when the installing command has them. Each holds a location or a
/// setting, never a secret.
pub const KEPT: &[&str] = &[
    "PATH",
    "LANG",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "ANDROID_AVD_HOME",
    "ANDROID_USER_HOME",
    "ANDROID_EMULATOR_HOME",
    "ANDROID_SDK_HOME",
    "ANDROID_ADB_SERVER_PORT",
    "JAVA_HOME",
    "DEVELOPER_DIR",
    "TETHER_BUNDLE_ID",
    "TETHER_DAEMON",
    "TETHER_SIM_DEVICE_SET",
    "TETHER_SIMULATOR_NETWORK",
    "TETHER_ALLOW_DISPLAY_SLEEP",
    "TETHER_SERVE_PLATFORMS",
    "TETHER_SERVE_OFFER",
    "TETHER_SERVE_VIRTUAL_DEVICES",
    "TETHER_SERVE_TAGS",
    "TETHER_SERVE_IOS_TAGS",
    "TETHER_SERVE_ANDROID_TAGS",
    "TETHER_SERVE_SERVICE_TIERS",
    "TETHER_SERVE_SERVICE_TIER",
    "TETHER_SERVE_ANDROID_SERVICE_TIER",
    "TETHER_SERVE_SLIM_KEEP",
    "TETHER_SERVE_SLIM_DISABLE",
    "TETHER_SERVE_WATCHING",
    "TETHER_SERVE_SIMULATOR_WINDOW",
    "TETHER_SERVE_REAL_DEVICES",
    "TETHER_SERVE_DEVICE_SOUND",
    "TETHER_SERVE_SESSION_GRACE",
    "TETHER_SERVE_LOAD_LIMIT",
    "TETHER_SERVE_AGENT_DEVICES",
    "TETHER_SERVE_IOS_DEVICES",
    "TETHER_SERVE_ANDROID_DEVICES",
    "TETHER_SERVE_RUNNING_DEVICES",
    "TETHER_SERVE_DEVICE_WEIGHT",
    "TETHER_SERVE_DEVICE_MEMORY",
    "TETHER_SERVE_RESERVE_MEMORY",
    "TETHER_SERVE_EXISTING_SIMULATORS",
    "TETHER_SERVE_EXISTING_EMULATORS",
    "TETHER_SERVE_STARTS_AT_ONCE",
    "TETHER_SERVE_IOS_START_TIMEOUT",
    "TETHER_SERVE_SLIM_START_TIMEOUT",
    "TETHER_SERVE_ANDROID_START_TIMEOUT",
    "TETHER_SERVE_CREATE_TIMEOUT",
    "TETHER_SERVE_COMMAND_TIMEOUT",
    "TETHER_SERVE_IDLE_SHUTDOWN",
    "TETHER_SERVE_IDLE_DELETE",
    "TETHER_SERVE_FREE_DISK",
    "TETHER_SERVE_PRESSURE",
    "TETHER_SERVE_WARM_PRESSURE",
    "TETHER_SERVE_WARM_FREE_MEMORY",
    "TETHER_SERVE_ADB",
    "TETHER_SERVE_ANDROID_DNS",
    "TETHER_SERVE_ANDROID_GRPC_PORT",
    "TETHER_SERVE_COMPONENT_INSTALLS",
    "TETHER_SERVE_ACCEPT_ANDROID_LICENSES",
    "TETHER_ANDROID_EMULATOR_TRANSPORT",
    "TETHER_ANDROID_AGENT_DEX",
    "TETHER_MAX_SIZE",
    "TETHER_IOS_MAX_SIZE",
    "TETHER_ANDROID_MAX_SIZE",
    "TETHER_MAX_SIZE_LAN",
    "TETHER_IOS_FPS",
    "TETHER_ANDROID_FPS",
    "TETHER_MAX_BUILD_BYTES",
    "TETHER_MAX_COMMENT_BYTES",
    "TETHER_MAX_RECORDING_BYTES",
    "TETHER_BUILD_TTL_DAYS",
    "TETHER_HUB_STATE_DIR",
    "TETHER_HUB_LISTEN",
    "TETHER_HUB_PUBLIC_ORIGIN",
    "TETHER_HUB_HTTPS",
    "TETHER_HUB_TRUSTED_PROXIES",
    "TETHER_HUB_WEB_ROOT",
    "TETHER_HUB_TUNNEL",
    "TETHER_HUB_HEADERS_FILE",
    "TETHER_HUB_SESSION_GRACE",
    "TETHER_HUB_LOAD_LIMIT",
    "TETHER_HUB_AGENT_DEVICES",
    REQUIRE_DEVICE_POOLS,
    "TETHER_HUB_EVENT_DAYS",
    "TETHER_HUB_USAGE_DAYS",
    "TETHER_HUB_LOG_LEVEL",
    "TETHER_HUB_LEASE_DEFAULT",
    "TETHER_HUB_LEASE_MAX",
    "TETHER_HUB_LEASE_IDLE",
    "TETHER_HUB_QUEUE_PER_MAC",
    "TETHER_HUB_QUEUE_PER_ACCOUNT",
    "TETHER_HUB_DEVICES_PER_ACCOUNT",
    "TETHER_HUB_IOS_DEVICES_PER_ACCOUNT",
    "TETHER_HUB_ANDROID_DEVICES_PER_ACCOUNT",
    "TETHER_HUB_BOOKING_RECORDS",
    "TETHER_HUB_BOOKING_RECORDS_MAX",
    "TETHER_HUB_INSPECTION_RELEASE_WAIT",
    "TETHER_HUB_REMOVED_DEVICES",
    "TETHER_HUB_ADMISSION_TIMEOUT",
    "TETHER_HUB_AGENTS_ONLY_MACS",
    "TETHER_HUB_ADMIN_TOKENS",
    "TETHER_HUB_CLI_LOGINS",
    "TETHER_HUB_WEB_ADMINISTRATION",
    "TETHER_HUB_COMPONENT_ANDROID",
    "TETHER_HUB_COMPONENT_INSTALLS",
    "TETHER_HUB_COMPONENT_IOS",
    "TETHER_HUB_RECORDING_LIMIT",
    "TETHER_HUB_HOST_REPLY_WAIT",
    "TETHER_HUB_QUEUE_WAIT",
    "TETHER_HUB_QUEUE_WAIT_MAX",
    "TETHER_HUB_ROUTING",
    "TETHER_HUB_LOAD_HISTORY",
    "TETHER_HUB_HOST_RETENTION",
    "TETHER_HUB_BUILD_UNPACKED_MAX",
    "TETHER_HUB_MIN_FREE_DISK",
    "TETHER_HUB_SMTP_CONFIG",
    "TETHER_HUB_SMTP_HOST",
    "TETHER_HUB_SMTP_FROM",
    "TETHER_HUB_SMTP_PORT",
    "TETHER_HUB_SMTP_SECURE",
    "TETHER_HUB_SMTP_USER",
    "TETHER_HUB_SMTP_PASSWORD_FILE",
    "TETHER_HUB_SMTP_CA_FILE",
];

/// The network's own proxy, through which a Mac reaches its hub. Kept for that service alone, and
/// a proxy only while its address holds no user name or password.
pub const FORWARD_PROXY: &[&str] = &[
    "https_proxy",
    "HTTPS_PROXY",
    "all_proxy",
    "ALL_PROXY",
    "no_proxy",
    "NO_PROXY",
];

/// The kept names whose value is one path. A service runs in the home folder, so a path that was
/// relative to the folder of the installing command would lead somewhere else.
pub const PATHS: &[&str] = &[
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "ANDROID_AVD_HOME",
    "ANDROID_USER_HOME",
    "ANDROID_EMULATOR_HOME",
    "ANDROID_SDK_HOME",
    "JAVA_HOME",
    "TETHER_ANDROID_AGENT_DEX",
    "DEVELOPER_DIR",
    "TETHER_DAEMON",
    "TETHER_SIM_DEVICE_SET",
    "TETHER_HUB_STATE_DIR",
    "TETHER_HUB_WEB_ROOT",
    "TETHER_HUB_TUNNEL",
    "TETHER_HUB_HEADERS_FILE",
    "TETHER_HUB_SMTP_CONFIG",
    "TETHER_HUB_SMTP_PASSWORD_FILE",
    "TETHER_HUB_SMTP_CA_FILE",
];

/// Names that hold a secret, and the way to give it without one in the unit. A service of a kind
/// that reads it is refused while it is set; for other kinds it is left out.
pub const SECRETS: &[(&str, &[Kind], &str)] = &[
    (
        "TETHER_HUB_TOKEN",
        &[Kind::Mac],
        "Keep the Mac's token in a file only you can read and give it with --hub-token-file.",
    ),
    (
        "TETHER_HUB_ADMIN_PASSWORD",
        &[Kind::Hub],
        "Create the first administrator with `tether hub init` or `tether hub admin init` before installing, then install without TETHER_HUB_ADMIN_EMAIL and TETHER_HUB_ADMIN_PASSWORD.",
    ),
    (
        "TETHER_HUB_ADMIN_EMAIL",
        &[Kind::Hub],
        "Create the first administrator with `tether hub init` or `tether hub admin init` before installing, then install without TETHER_HUB_ADMIN_EMAIL and TETHER_HUB_ADMIN_PASSWORD.",
    ),
    (
        "TETHER_HUB_SMTP_PASSWORD",
        &[Kind::Hub],
        "Keep the SMTP password in a file only you can read and name it in TETHER_HUB_SMTP_PASSWORD_FILE.",
    ),
    (
        "TETHER_HUB_SMTP_PASS",
        &[Kind::Hub],
        "Keep the SMTP password in a file only you can read and name it in TETHER_HUB_SMTP_PASSWORD_FILE.",
    ),
    ("TETHER_HUB_ADMIN_TOKEN", &[], ""),
    ("TETHER_HUB_API_TOKEN", &[], ""),
    ("TETHER_HUB_RUN_TOKEN", &[], ""),
    ("TETHER_AUTH_TOKEN", &[], ""),
];

/// `TETHER_…` names the configuration guide lists that are neither kept nor secret, and why a
/// service does without them.
pub const ELSEWHERE: &[(&str, &str)] = &[
    (
        "TETHER_DEVICE",
        "picks a device for one command, not for a service",
    ),
    (
        "TETHER_FLEET_AGENT",
        "names one person's agent for the commands it runs",
    ),
    (
        "TETHER_FLEET_BASELINE",
        "names what one person's bookings start from, not what a service keeps",
    ),
    (
        "TETHER_FLEET_BOOKING",
        "tells one person's scripts which booking holds their device",
    ),
    (
        "TETHER_FLEET_CONTAINER_DISK_BYTES",
        "the worker supervisor sets the disk limit from the workers file",
    ),
    (
        "TETHER_FLEET_DEVICE",
        "names one person's device session for the commands they run",
    ),
    (
        "TETHER_FLEET_HEADERS_FILE",
        "headers for the fleet commands a person runs, not for the Mac's link",
    ),
    (
        "TETHER_FLEET_RUN",
        "groups one job's bookings, not a service's",
    ),
    (
        "TETHER_FLEET_SESSION",
        "names one person's device session for the commands they run",
    ),
    (
        "TETHER_HUB_ADMIN_TOKEN_FILE",
        "names the token file of the administrator's commands a person runs",
    ),
    (
        "TETHER_HUB_API_TOKEN_FILE",
        "names the token file of the fleet commands a person runs",
    ),
    (
        "TETHER_HUB_URL",
        "points the fleet commands a person runs at a hub",
    ),
    (
        "TETHER_MCP_SOCKET",
        "the socket it names goes into the unit as --socket, which the service passes on",
    ),
];

/// What goes into a unit, and what was left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Environment {
    /// Name and value, in the order of [`KEPT`] and then [`FORWARD_PROXY`].
    pub kept: Vec<(String, String)>,
    /// `TETHER_…` names that were set but are not passed on, and those of [`FORWARD_PROXY`] that
    /// hold a password.
    pub left_out: Vec<String>,
    /// `PATH` entries dropped because they were not absolute.
    pub dropped_path_entries: usize,
}

/// Builds the unit's environment for `kind` from `names` (the variables that are set) and
/// `variable` (their values), with relative paths made absolute against `current`. Refuses a
/// secret the kind would need, naming the file-based way.
pub fn for_unit(
    kind: Kind,
    names: &[String],
    variable: impl Fn(&str) -> Option<String>,
    current: &Path,
) -> Result<Environment, String> {
    for (name, kinds, instead) in SECRETS {
        if kinds.contains(&kind) && variable(name).is_some() {
            return Err(format!(
                "{name} is set, and a service keeps no secret in its file. {instead}"
            ));
        }
    }
    let mut environment = Environment::default();
    for name in KEPT {
        let value = variable(name);
        // This flag depends only on presence. Keep it even when the shell value is
        // empty or cannot be written to a unit. Only the name needs to survive.
        if kind == Kind::Hub && *name == REQUIRE_DEVICE_POOLS {
            if value.is_some() || names.iter().any(|key| key == REQUIRE_DEVICE_POOLS) {
                environment.kept.push(((*name).to_owned(), "1".to_owned()));
            }
            continue;
        }
        let Some(value) = value else {
            continue;
        };
        if value.is_empty() || value.contains(['\0', '\n', '\r']) {
            continue;
        }
        let value = if *name == "PATH" {
            let (path, dropped) = absolute_path(&value);
            environment.dropped_path_entries = dropped;
            if path.is_empty() {
                continue;
            }
            path
        } else if PATHS.contains(name) {
            let path = current.join(value);
            crate::files::text(&path)?.to_owned()
        } else {
            value
        };
        environment.kept.push(((*name).to_owned(), value));
    }
    let mut left_out: Vec<String> = names
        .iter()
        .filter(|name| name.starts_with("TETHER_") && !KEPT.contains(&name.as_str()))
        // Set by a supervising command for its own child, never by a person; and the socket,
        // which the unit carries as --socket.
        .filter(|name| !matches!(name.as_str(), "TETHER_SUPERVISOR_PID" | "TETHER_MCP_SOCKET"))
        .cloned()
        .collect();
    if kind == Kind::Mac {
        for name in FORWARD_PROXY {
            let Some(value) = variable(name) else {
                continue;
            };
            if value.is_empty() || value.contains(['\0', '\n', '\r']) {
                continue;
            }
            if value.contains('@') {
                left_out.push((*name).to_owned());
            } else {
                environment.kept.push(((*name).to_owned(), value));
            }
        }
    }
    left_out.sort();
    left_out.dedup();
    environment.left_out = left_out;
    Ok(environment)
}

/// `PATH` with absolute folders only, each once, in order; and how many entries were dropped.
pub fn absolute_path(path: &str) -> (String, usize) {
    let mut kept: Vec<&str> = Vec::new();
    let mut dropped = 0;
    for entry in path.split(':') {
        if entry.starts_with('/') && !entry.split('/').any(|part| part == "..") {
            if !kept.contains(&entry) {
                kept.push(entry);
            }
        } else if !entry.is_empty() {
            dropped += 1;
        } else {
            // An empty entry means the current folder.
            dropped += 1;
        }
    }
    (kept.join(":"), dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(pairs: &[(&str, &str)]) -> (Vec<String>, impl Fn(&str) -> Option<String> + use<>) {
        let owned: Vec<(String, String)> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        let names = owned.iter().map(|(name, _)| name.clone()).collect();
        (names, move |name: &str| {
            owned
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        })
    }

    #[test]
    fn refuses_every_secret_the_kind_reads_and_names_the_file_way() {
        for (name, kinds, instead) in SECRETS {
            for kind in Kind::ALL {
                let (names, variable) = lookup(&[(name, "secret-value"), ("PATH", "/usr/bin")]);
                let result = for_unit(kind, &names, variable, Path::new("/Users/someone"));
                if kinds.contains(&kind) {
                    let error = result.unwrap_err();
                    assert!(error.contains(name), "{error}");
                    assert!(error.contains(instead));
                    assert!(!error.contains("secret-value"));
                } else {
                    let environment = result.unwrap();
                    assert!(
                        environment
                            .kept
                            .iter()
                            .all(|(_, value)| value != "secret-value")
                    );
                    assert!(environment.left_out.contains(&(*name).to_owned()));
                }
            }
        }
    }

    #[test]
    fn pool_preflight_keeps_the_requirement_even_without_a_value() {
        let flag = "TETHER_HUB_REQUIRE_DEVICE_POOLS";
        for value in ["", "0", "1", "ignored\ntext"] {
            let (names, variable) = lookup(&[(flag, value), ("TETHER_HUB_LISTEN", "")]);
            let unit = for_unit(Kind::Hub, &names, variable, Path::new("/")).unwrap();
            assert_eq!(unit.kept, [(flag.to_owned(), "1".to_owned())]);
        }
        let absent = for_unit(Kind::Hub, &[], |_| None, Path::new("/")).unwrap();
        assert!(absent.kept.is_empty());
        // A non-Unicode value can supply a name without a readable value.
        let names = [flag.to_owned()];
        let unreadable = for_unit(Kind::Hub, &names, |_| None, Path::new("/")).unwrap();
        assert_eq!(unreadable.kept, [(flag.to_owned(), "1".to_owned())]);
    }

    #[test]
    fn a_workers_unit_does_not_inherit_the_container_disk_limit() {
        let (names, variable) = lookup(&[("TETHER_FLEET_CONTAINER_DISK_BYTES", "1")]);
        let environment = for_unit(Kind::Workers, &names, variable, Path::new("/")).unwrap();
        assert!(environment.kept.is_empty());
        assert_eq!(environment.left_out, ["TETHER_FLEET_CONTAINER_DISK_BYTES"]);
    }

    #[test]
    fn keeps_listed_settings_and_names_the_rest() {
        let (names, variable) = lookup(&[
            (
                "PATH",
                "/opt/homebrew/bin:bin:/usr/bin::./tools:/opt/homebrew/bin:/a/../b",
            ),
            ("ANDROID_HOME", "/Users/someone/Library/Android/sdk"),
            ("TETHER_HUB_PUBLIC_ORIGIN", "https://fleet.example.com"),
            ("TETHER_SOMETHING_NEW", "1"),
            ("TETHER_SUPERVISOR_PID", "4"),
            ("HOME", "/Users/someone"),
            ("SSH_AUTH_SOCK", "/tmp/agent"),
        ]);
        let environment = for_unit(Kind::Hub, &names, variable, Path::new("/")).unwrap();
        assert_eq!(
            environment.kept,
            [
                ("PATH".to_owned(), "/opt/homebrew/bin:/usr/bin".to_owned()),
                (
                    "ANDROID_HOME".to_owned(),
                    "/Users/someone/Library/Android/sdk".to_owned()
                ),
                (
                    "TETHER_HUB_PUBLIC_ORIGIN".to_owned(),
                    "https://fleet.example.com".to_owned()
                ),
            ]
        );
        assert_eq!(environment.left_out, ["TETHER_SOMETHING_NEW"]);
        assert_eq!(environment.dropped_path_entries, 4);
    }

    #[test]
    fn a_macs_service_keeps_the_networks_proxy_but_never_its_password() {
        let set = [
            ("HTTPS_PROXY", "http://proxy.example.com:3128"),
            ("ALL_PROXY", "http://someone:hidden@proxy.example.com:3128"),
            ("no_proxy", "localhost,.example.com"),
            ("NO_PROXY", ""),
        ];
        let (names, variable) = lookup(&set);
        let environment = for_unit(Kind::Mac, &names, variable, Path::new("/")).unwrap();
        assert_eq!(
            environment.kept,
            [
                (
                    "HTTPS_PROXY".to_owned(),
                    "http://proxy.example.com:3128".to_owned()
                ),
                ("no_proxy".to_owned(), "localhost,.example.com".to_owned()),
            ]
        );
        assert_eq!(environment.left_out, ["ALL_PROXY"]);
        // No other service reaches a hub through it.
        for kind in [Kind::Hub, Kind::Workers] {
            let (names, variable) = lookup(&set);
            let environment = for_unit(kind, &names, variable, Path::new("/")).unwrap();
            assert_eq!(environment, Environment::default());
        }
    }

    #[test]
    fn every_name_in_the_configuration_guide_has_a_decision() {
        let guide = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../docs/fleet-configuration.md"
        ))
        .unwrap();
        let mut undecided = Vec::new();
        for (index, _) in guide.match_indices("TETHER_") {
            let name: String = guide[index..]
                .chars()
                .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
                .collect();
            // `TETHER_HUB_…` in prose names a family, not a variable.
            if name.ends_with('_') {
                continue;
            }
            let decided = KEPT.contains(&name.as_str())
                || SECRETS.iter().any(|(secret, _, _)| *secret == name)
                || ELSEWHERE.iter().any(|(other, _)| *other == name);
            if !decided && !undecided.contains(&name) {
                undecided.push(name);
            }
        }
        assert!(
            undecided.is_empty(),
            "Decide whether a service keeps these (KEPT), refuses them (SECRETS) or does without them (ELSEWHERE): {undecided:?}"
        );
    }

    /// A service runs in the home folder: a path given relative to where the person stood is
    /// written out. Every kept name that sounds like a path is on the list or explained here.
    #[test]
    fn relative_paths_are_written_out() {
        for name in PATHS {
            assert!(KEPT.contains(name), "{name}");
            let (names, variable) = lookup(&[(name, "fleet/x")]);
            let environment = for_unit(
                Kind::Hub,
                &names,
                variable,
                Path::new("/Users/someone/work"),
            )
            .unwrap();
            assert_eq!(
                environment.kept,
                [((*name).to_owned(), "/Users/someone/work/fleet/x".to_owned())]
            );
            let (names, variable) = lookup(&[(name, "/srv/x")]);
            let environment =
                for_unit(Kind::Hub, &names, variable, Path::new("/Users/someone")).unwrap();
            assert_eq!(environment.kept[0].1, "/srv/x");
        }
        for name in KEPT {
            let sounds = ["_HOME", "_DIR", "_ROOT", "_FILE", "_CONFIG", "_SET"]
                .iter()
                .any(|end| name.ends_with(end));
            assert!(!sounds || PATHS.contains(name), "{name}");
        }
    }

    #[test]
    fn path_goes_when_nothing_absolute_remains() {
        let (names, variable) = lookup(&[("PATH", "bin:.:"), ("ANDROID_ADB_SERVER_PORT", "5038")]);
        let environment = for_unit(Kind::Mac, &names, variable, Path::new("/")).unwrap();
        assert_eq!(
            environment.kept,
            [("ANDROID_ADB_SERVER_PORT".to_owned(), "5038".to_owned())]
        );
        assert_eq!(environment.dropped_path_entries, 3);
    }
}
