//! What an app in the emulator can reach of this machine.
//!
//! Android's user-mode network turns a connection of the guest to `10.0.2.2` or `fec0::2` into one
//! from the emulator's process to the machine's loopback. There listen the console, adb and gRPC ports of every other emulator, and
//! perhaps somebody's adb server; an emulator image for development lets in whoever reaches its
//! adb port and gives a root shell. So the way there is closed: on macOS around the emulator's
//! process, elsewhere by rules in the guest that no app can change. In both cases a rule in the
//! guest closes the adb daemon to the guest's own apps and to neighbours on the emulated Wi-Fi;
//! the worker's adb does not come that way. Others keep the guest's own loopback inside it: what
//! listens there takes whoever reaches it for a part of the same device.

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

/// How many looks in a row may stay without an answer before the guest is ended.
///
/// One missing answer means a busy machine: while another emulator starts, it takes every
/// processor there is, and on a hosted machine with four of them that lasted 82 seconds. Looks
/// come 30 seconds apart and wait up to 30 for their answer, so five in a row are two and a half
/// minutes without any at the least and five at the most. A healthy guest gets a word in during
/// such a start; one that is silent for longer cannot be used, and nobody knows what it lets out.
const SILENT_LOOKS: u32 = 5;

const CLOSED: &str = "closed";
const ASKS_FOR_A_KEY: &str = "asks for a key";
/// Another program of the guest held the lock on the rules for longer than the wait for it.
const BUSY: &str = "busy";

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
/// `Ok(false)` when the guest answered that it does not have them, and an error when it did not
/// answer or could not look.
pub async fn close(adb: &Adb, serial: &str, isolation: Isolation) -> Result<bool, HostError> {
    let output = adb
        .shell(serial, &command(isolation), Duration::from_secs(30))
        .await?;
    let output = output.output();
    let answer = output.trim().lines().next_back().unwrap_or_default().trim();
    if answer == BUSY {
        return Err(HostError::TimedOut("Android's network rules".into()));
    }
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

/// Why a guest is not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// It said that it does not have its rules, and did not take them again.
    Rules,
    /// It did not say anything [`SILENT_LOOKS`] times in a row.
    Answer,
}

impl std::fmt::Display for Lost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rules => write!(f, "lost its network rules"),
            Self::Answer => write!(
                f,
                "did not say {SILENT_LOOKS} times in a row whether it still has its network rules"
            ),
        }
    }
}

/// Looks every `every` whether the guest is still closed, and returns when it must not go on.
/// `look` is [`close`] on that guest. One that says it is open is asked once more at once: when
/// Android writes its own rules while the look sets these, the look misses what it just set.
pub async fn watch<F>(every: Duration, mut look: impl FnMut() -> F) -> Lost
where
    F: Future<Output = Result<bool, HostError>>,
{
    let mut silent = 0;
    loop {
        tokio::time::sleep(every).await;
        match look().await {
            Ok(true) => silent = 0,
            Ok(false) => match look().await {
                Ok(true) => silent = 0,
                _ => return Lost::Rules,
            },
            Err(_) => silent += 1,
        }
        if silent == SILENT_LOOKS {
            return Lost::Answer;
        }
    }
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
/// are there. `iptables` ends with 4 when it could not get the lock.
fn script(isolation: Isolation) -> String {
    let mut lines = vec![
        format!("no() {{ [ $1 = 4 ] && echo {BUSY}; exit 1; }}"),
        "keep() { t=$1; c=$2; shift 2; \
         $t -w 5 -t raw -C $c \"$@\" 2>/dev/null || $t -w 5 -t raw -I $c \"$@\" || no $?; \
         $t -w 5 -t raw -C $c \"$@\" || no $?; }"
            .to_owned(),
    ];
    for (tool, own) in [("iptables", "127.0.0.0/8"), ("ip6tables", "::1")] {
        lines.push(format!(
            "keep {tool} PREROUTING -p tcp --dport {GUEST_ADB_PORT} -j DROP"
        ));
        for end in ["-s", "-d"] {
            lines.push(format!(
                "keep {tool} PREROUTING ! -i lo {end} {own} -j DROP"
            ));
            lines.push(format!("keep {tool} OUTPUT ! -o lo {end} {own} -j DROP"));
        }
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
        assert!(!machine.contains("--dport 54:8080"));
        assert_eq!(machine.matches("dport 5555").count(), 2);
    }

    /// Runs the script with stand-ins for the two programs that keep their rules in files, and
    /// returns what it printed and each rule as `<program> <chain> <rule>`.
    fn rules(isolation: Isolation, folder: &Path, takes: &str) -> (String, Vec<String>) {
        let table = folder.join("rules");
        let mut stand_ins = String::new();
        for tool in ["iptables", "ip6tables"] {
            // `<tool> -w 5 -t raw -C|-I <chain> <rule>`
            stand_ins.push_str(&format!(
                "{tool}() {{ shift 4; \
                 way=$1; shift; \
                 if [ $way = -C ]; then grep -qxF -- \"{tool} $*\" '{table}'; \
                 else case \"$*\" in {takes}) echo \"{tool} $*\" >> '{table}';; *) return 1;; esac; fi; }}\n",
                table = table.display()
            ));
        }
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("{stand_ins}{}", script(isolation))])
            .output()
            .unwrap();
        (
            String::from_utf8(output.stdout).unwrap(),
            std::fs::read_to_string(table)
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect(),
        )
    }

    #[test]
    fn loopback_addresses_stay_inside_every_guest() {
        for isolation in [Isolation::Machine, Isolation::Guest] {
            let folder = tempfile::tempdir().unwrap();
            let (answer, set) = rules(isolation, folder.path(), "*");
            assert_eq!(answer.trim(), CLOSED);
            for (tool, own) in [("iptables", "127.0.0.0/8"), ("ip6tables", "::1")] {
                for end in ["-s", "-d"] {
                    for rule in [
                        format!("{tool} PREROUTING ! -i lo {end} {own} -j DROP"),
                        format!("{tool} OUTPUT ! -o lo {end} {own} -j DROP"),
                    ] {
                        assert!(set.contains(&rule), "{isolation:?} {rule}: {set:?}");
                    }
                }
            }
            // The next look finds them all and adds none.
            let (answer, again) = rules(isolation, folder.path(), "*");
            assert_eq!(answer.trim(), CLOSED);
            assert_eq!(again, set);
        }
    }

    #[tokio::test]
    async fn a_guest_whose_firewall_is_busy_has_not_said_that_it_is_open() {
        let folder = tempfile::tempdir().unwrap();
        let (answer, _) = rules(Isolation::Guest, folder.path(), "*dport*) return 4;; *");
        assert_eq!(answer.trim(), BUSY);
        let fake = FakeAdb::start(move |_| Reply {
            status: 1,
            ..Reply::ok(answer.clone())
        })
        .await;
        for isolation in [Isolation::Machine, Isolation::Guest] {
            let look = close(&fake.adb(), "emulator-5600", isolation).await;
            assert!(matches!(look, Err(HostError::TimedOut(_))), "{look:?}");
        }
    }

    #[test]
    fn a_guest_that_refuses_one_of_the_loopback_rules_is_not_closed() {
        let folder = tempfile::tempdir().unwrap();
        let (answer, _) = rules(Isolation::Machine, folder.path(), "*dport*|PREROUTING*");
        assert_eq!(answer, "");
    }

    /// Why a guest ends that answers its looks like this, and after how many; `None` when it
    /// goes on through all of them.
    async fn after(answers: &[Option<bool>]) -> Option<(Lost, usize)> {
        let looks = std::cell::Cell::new(0);
        let watching = watch(Duration::from_millis(1), || {
            let answer = answers.get(looks.get()).copied();
            looks.set(looks.get() + 1);
            async move {
                match answer {
                    Some(Some(closed)) => Ok(closed),
                    Some(None) => Err(HostError::TimedOut("the look".into())),
                    None => std::future::pending().await,
                }
            }
        });
        tokio::time::timeout(Duration::from_millis(300), watching)
            .await
            .ok()
            .map(|lost| (lost, looks.get()))
    }

    #[tokio::test]
    async fn a_guest_goes_on_through_a_busy_spell_and_not_through_silence() {
        let (yes, no, silent) = (Some(true), Some(false), None);
        // Four looks without an answer, again and again: a slow machine.
        let slow = [silent, silent, silent, silent, yes].repeat(4);
        assert_eq!(after(&slow).await, None);
        assert_eq!(
            after(&[yes, silent, silent, silent, silent, silent, yes]).await,
            Some((Lost::Answer, 6))
        );
        assert_eq!(after(&[yes, no, yes, yes]).await, None);
        assert_eq!(after(&[yes, no, no, yes]).await, Some((Lost::Rules, 3)));
        assert_eq!(after(&[yes, no, silent]).await, Some((Lost::Rules, 3)));
        assert_eq!(
            after(&[silent, silent, no, no]).await,
            Some((Lost::Rules, 4))
        );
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
