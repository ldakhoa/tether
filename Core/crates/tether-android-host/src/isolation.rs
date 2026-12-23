//! What an app in the emulator can reach of this machine.
//!
//! Android's user-mode network turns a connection of the guest to `10.0.2.2` or `fec0::2` into one
//! from the emulator's process to the machine's loopback. There listen the console, adb and gRPC ports of every other emulator, and
//! perhaps somebody's adb server; an emulator image for development lets in whoever reaches its
//! adb port and gives a root shell. So the way there is closed: on macOS around the emulator's
//! process, elsewhere by rules in the guest that no app can change. In both cases a rule in the
//! guest closes the adb daemon to the guest's own apps and to neighbours on the emulated Wi-Fi;
//! the worker's adb does not come that way.

use std::path::Path;
use std::time::Duration;

use crate::HostError;
use crate::adb::Adb;

/// Where a Metro bundler listens. A leased app may load its code from one on this machine.
pub const METRO_PORT: u16 = 8081;
/// Where a name server listens. The emulator passes the guest's questions to this machine's.
const NAME_PORT: u16 = 53;
/// Where the emulator's own network hands out addresses.
const ADDRESS_PORT: u16 = 67;
/// Where the guest's adb daemon listens inside the guest.
const GUEST_ADB_PORT: u16 = 5555;

const CLOSED: &str = "closed";
const ASKS_FOR_A_KEY: &str = "asks for a key";

/// What keeps a leased app from this machine's loopback. A device with neither is not offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Isolation {
    /// The emulator's process cannot connect there, whoever asks inside the guest.
    Machine,
    /// Rules inside Android. They hold against every app, and not against a shell: whoever has
    /// one can become root and take them away.
    Guest,
}

impl Isolation {
    /// What this machine can do for an emulator started with or without a network. Without one,
    /// the emulator itself drops what the guest sends.
    pub fn of(block_network: bool) -> Self {
        if cfg!(target_os = "macos") || block_network {
            Self::Machine
        } else {
            Self::Guest
        }
    }
}

/// The program and the arguments before it that start `emulator` without a way to this machine's
/// loopback, except to `own` ports, Metro and a name server. On macOS "localhost" covers every
/// IPv4 address of the machine itself, its address on the local network included, and not every
/// IPv6 way to write one (`::ffff:0.0.0.0`), so the emulator has no IPv6 except to those ports.
pub fn sandboxed(emulator: &Path, own: &[u16]) -> (std::path::PathBuf, Vec<String>) {
    let program = emulator.to_string_lossy().into_owned();
    (
        "/usr/bin/sandbox-exec".into(),
        vec!["-p".into(), profile(own), program],
    )
}

/// Turns off the app behind the guest's Bluetooth, for a [`sandboxed`] emulator. Its radio is a
/// program of its own that the emulator reaches over the machine's loopback. Without it that app
/// crashes at each start, whether Bluetooth is on or not, and at the second crash Android opens a
/// dialog that takes the keys of the app under test. A guest without such an app is left alone.
pub const TURN_BLUETOOTH_OFF: &str = "radio=$(cmd package query-services --brief \
     -a android.bluetooth.IBluetooth | grep -m 1 /); \
     [ -n \"$radio\" ] && pm disable-user --user 0 ${radio%%/*} >/dev/null 2>&1";

/// Both denials name their version: next to one for `ip6`, one for `ip` is not applied to IPv4.
fn profile(own: &[u16]) -> String {
    let mut profile = String::from(
        "(version 1)(allow default)(deny network-outbound (remote ip4 \"localhost:*\"))\
         (deny network-outbound (remote ip6 \"*:*\"))",
    );
    for port in own.iter().chain(&[METRO_PORT, NAME_PORT]) {
        profile.push_str(&format!(
            "(allow network-outbound (remote ip \"localhost:{port}\"))"
        ));
    }
    profile
}

/// Sets the rules `isolation` needs in the guest where they are missing and reads them back.
/// `Ok(false)` when the guest answered that it does not have them.
pub async fn close(adb: &Adb, serial: &str, isolation: Isolation) -> Result<bool, HostError> {
    let output = adb
        .shell(serial, &command(isolation), Duration::from_secs(30))
        .await?;
    let output = output.output();
    let answer = output.trim().lines().next_back().unwrap_or_default().trim();
    Ok(answer == CLOSED || (answer == ASKS_FOR_A_KEY && isolation == Isolation::Machine))
}

/// Closes the guest before it is offered, or says why it cannot be.
pub async fn require(adb: &Adb, serial: &str, isolation: Isolation) -> Result<(), HostError> {
    if close(adb, serial, isolation).await? {
        return Ok(());
    }
    Err(HostError::Setup(
        match isolation {
            Isolation::Machine => {
                "Android did not take the rule that keeps apps from its adb daemon, so the device \
                 is not offered."
            }
            Isolation::Guest => {
                "Android did not take the rules that keep apps from this machine's loopback, so \
                 the device is not offered. Use a google_apis or default system image, or block \
                 the device's network."
            }
        }
        .into(),
    ))
}

/// The shell command of [`close`]. An image without a way to root answers whether its adb
/// daemon asks for a key instead.
fn command(isolation: Isolation) -> String {
    let script = script(isolation).replace('\'', r"'\''");
    format!(
        "if [ \"$(id -u)\" = 0 ]; then sh -c '{script}'; \
         elif [ \"$(su 0 id -u 2>/dev/null)\" = 0 ]; then su 0 sh -c '{script}'; \
         elif [ \"$(getprop ro.adb.secure)\" = 1 ]; then echo '{ASKS_FOR_A_KEY}'; fi"
    )
}

/// Puts each rule first in its chain unless it is there, checks it, and prints `closed` when all
/// are there.
fn script(isolation: Isolation) -> String {
    let mut lines = vec![
        "keep() { t=$1; c=$2; shift 2; \
         $t -w 5 -t raw -C $c \"$@\" 2>/dev/null || $t -w 5 -t raw -I $c \"$@\" || exit 1; \
         $t -w 5 -t raw -C $c \"$@\" || exit 1; }"
            .to_owned(),
    ];
    for tool in ["iptables", "ip6tables"] {
        lines.push(format!(
            "keep {tool} PREROUTING -p tcp --dport {GUEST_ADB_PORT} -j DROP"
        ));
    }
    if isolation == Isolation::Guest {
        // The networks the emulator answers for, whole: which of their addresses lead to this
        // machine's loopback is the emulator's affair.
        for (tool, network) in [
            ("iptables", "10.0.2.0/24"),
            ("ip6tables", "fec0::/10"),
            ("ip6tables", "fe80::/10"),
        ] {
            for (protocol, open) in [
                ("tcp", [NAME_PORT, METRO_PORT]),
                ("udp", [NAME_PORT, ADDRESS_PORT]),
            ] {
                for ports in between(&open) {
                    lines.push(format!(
                        "keep {tool} OUTPUT ! -o lo -d {network} -p {protocol} --dport {ports} -j DROP"
                    ));
                }
            }
        }
    }
    lines.push(format!("echo {CLOSED}"));
    lines.join("\n")
}

/// The ranges of ports that leave out `open`, which is in order.
fn between(open: &[u16]) -> Vec<String> {
    let mut ranges = Vec::new();
    let mut first = 0;
    for port in open {
        ranges.push(format!("{first}:{}", port - 1));
        first = port + 1;
    }
    ranges.push(format!("{first}:65535"));
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_adb::{FakeAdb, Reply};

    #[test]
    fn the_rules_leave_a_name_server_and_metro_open_and_nothing_else() {
        assert_eq!(between(&[53, 8081]), ["0:52", "54:8080", "8082:65535"]);
        let guest = script(Isolation::Guest);
        for tool in ["iptables", "ip6tables"] {
            assert!(guest.contains(&format!(
                "keep {tool} PREROUTING -p tcp --dport 5555 -j DROP"
            )));
        }
        for network in ["10.0.2.0/24", "fec0::/10", "fe80::/10"] {
            for ports in [
                "tcp --dport 54:8080",
                "tcp --dport 8082:65535",
                "udp --dport 68:65535",
            ] {
                assert!(
                    guest.contains(&format!("OUTPUT ! -o lo -d {network} -p {ports} -j DROP")),
                    "{network} {ports}"
                );
            }
        }
        let machine = script(Isolation::Machine);
        assert!(!machine.contains("OUTPUT"));
        assert_eq!(machine.matches("dport 5555").count(), 2);
    }

    #[test]
    fn turns_off_the_app_behind_bluetooth_and_no_other() {
        let folder = tempfile::tempdir().unwrap();
        let disabled = |services: &str| {
            let calls = folder.path().join("calls");
            let _ = std::fs::remove_file(&calls);
            let script = format!(
                "cmd() {{ printf '{services}'; }}; pm() {{ echo \"$*\" > '{}'; }}; \
                 {TURN_BLUETOOTH_OFF}; echo next",
                calls.display()
            );
            let output = std::process::Command::new("/bin/sh")
                .args(["-c", &script])
                .output()
                .unwrap();
            assert_eq!(output.stdout, b"next\n");
            std::fs::read_to_string(calls).unwrap_or_default()
        };
        assert_eq!(
            disabled(
                "1 services found:\\n  Service #0:\\n    priority=0 match=0x108000\\n    \
                 com.example.radio/com.android.bluetooth.btservice.AdapterService\\n"
            ),
            "disable-user --user 0 com.example.radio\n"
        );
        assert_eq!(disabled("No services found\\n"), "");
    }

    #[test]
    fn the_sandbox_opens_only_the_named_ports_of_this_machine() {
        let (program, arguments) = sandboxed(Path::new("/sdk/emulator/emulator"), &[9600]);
        assert_eq!(program, Path::new("/usr/bin/sandbox-exec"));
        assert_eq!(arguments.last().unwrap(), "/sdk/emulator/emulator");
        let profile = &arguments[1];
        let denied = profile.find("(deny network-outbound (remote ip6 \"*:*\"))");
        assert!(denied.is_some());
        for port in [9600, 8081, 53] {
            // The last rule that matches decides.
            assert!(
                profile.find(&format!("\"localhost:{port}\"")) > denied,
                "{port}"
            );
        }
        assert_eq!(profile.matches("allow network-outbound").count(), 3);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_sandbox_refuses_every_way_to_write_this_machine() {
        use std::net::{Ipv6Addr, TcpListener};

        let open = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let [open, closed] = [&open, &closed].map(|listener| listener.local_addr().unwrap().port());
        // The same ports over IPv6, for `::1`. Somebody else may hold one of them there.
        let _six = [open, closed].map(|port| TcpListener::bind((Ipv6Addr::LOCALHOST, port)));
        let reaches = |sandbox: bool, host: &str, port: u16| {
            let connect = Path::new("/usr/bin/nc");
            let (program, before) = if sandbox {
                sandboxed(connect, &[open])
            } else {
                (connect.into(), vec![])
            };
            std::process::Command::new(program)
                .args(before)
                .args(["-z", "-w", "5", host, &port.to_string()])
                .output()
                .unwrap()
                .status
                .success()
        };
        for host in [
            "127.0.0.1",
            "0.0.0.0",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:0.0.0.0",
        ] {
            assert!(reaches(false, host, closed), "{host} without a sandbox");
            assert!(!reaches(true, host, closed), "{host}");
        }
        for host in ["127.0.0.1", "::1"] {
            assert!(reaches(true, host, open), "{host} on a port of its own");
        }
    }

    #[tokio::test]
    async fn a_guest_is_closed_only_when_it_says_so() {
        for (reply, machine, guest) in [
            (Reply::ok("closed\n"), true, true),
            (Reply::ok("asks for a key\n"), true, false),
            (Reply::ok(""), false, false),
            (
                Reply::failed("iptables: No chain/target/match by that name.", 1),
                false,
                false,
            ),
        ] {
            let fake = FakeAdb::start(move |_| reply.clone()).await;
            let adb = Adb::new(fake.socket.clone());
            for (isolation, closed) in [(Isolation::Machine, machine), (Isolation::Guest, guest)] {
                assert_eq!(
                    close(&adb, "emulator-5600", isolation).await.unwrap(),
                    closed
                );
                assert_eq!(
                    require(&adb, "emulator-5600", isolation).await.is_ok(),
                    closed
                );
            }
        }
    }
}
