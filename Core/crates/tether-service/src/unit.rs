//! The unit's file: a launchd property list or a systemd unit, written so that every argument
//! reaches the program exactly as given, and marked so that Tether knows its own.
//!
//! The marker is one line, a comment in either format, with a digest of every other line. A file
//! whose marker matches is Tether's and unchanged; one whose marker does not match was edited
//! since; one without a marker is someone else's.

use std::path::PathBuf;

use crate::{Kind, Platform, digest};

const MARKER: &str = "tether-service v1 digest=";

/// What a unit runs and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    /// The launchd label, or the systemd unit's name without `.service`.
    pub label: String,
    pub kind: Kind,
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub environment: Vec<(String, String)>,
    /// The folder the program starts in: the home folder.
    pub working_directory: PathBuf,
}

/// Whose a unit file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ownership {
    /// Tether wrote it, and nobody changed it since.
    Own,
    /// Tether wrote it, and it was edited since.
    Edited,
    /// Tether did not write it.
    Foreign,
}

/// What an installed unit runs, read back from its file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Installed {
    pub program: PathBuf,
    pub arguments: Vec<String>,
    pub environment: Vec<(String, String)>,
}

impl Installed {
    /// The value of an option in the arguments, as `--name value` or `--name=value`.
    pub fn option(&self, name: &str) -> Option<&str> {
        let mut words = self.arguments.iter();
        while let Some(word) = words.next() {
            if word == name {
                return words.next().map(String::as_str);
            }
            if let Some(value) = word
                .strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
            {
                return Some(value);
            }
        }
        None
    }

    pub fn variable(&self, name: &str) -> Option<&str> {
        self.environment
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn description(kind: Kind) -> &'static str {
    match kind {
        Kind::Hub => "Tether fleet hub",
        Kind::Mac => "Tether Mac joined to a fleet hub",
        Kind::Workers => "Tether fleet workers",
    }
}

/// Refuses text a unit cannot hold exactly: control characters, which neither format keeps.
fn check_text(what: &str, text: &str) -> Result<(), String> {
    if text.chars().any(char::is_control) {
        return Err(format!(
            "{what} holds a control character (such as a line break), which a service file cannot keep. Use a value without one."
        ));
    }
    Ok(())
}

fn check(unit: &Unit) -> Result<(), String> {
    if !unit.program.is_absolute() {
        return Err("The program's path must be absolute.".into());
    }
    check_text("The program's path", &unit.program.to_string_lossy())?;
    for argument in &unit.arguments {
        check_text("An option", argument)?;
    }
    for (name, value) in &unit.environment {
        check_text(name, value)?;
        if name.is_empty() || name.contains('=') {
            return Err(format!("“{name}” is not a variable name."));
        }
    }
    check_text("The home folder", &unit.working_directory.to_string_lossy())
}

/// The file for `unit`, with its marker.
pub fn render(platform: Platform, unit: &Unit) -> Result<String, String> {
    check(unit)?;
    let (body, at, comment): (String, usize, fn(&str) -> String) = match platform {
        Platform::Launchd => (plist(unit), 2, |text| format!("<!-- {text} -->\n")),
        Platform::Systemd => (systemd(unit), 0, |text| format!("# {text}\n")),
    };
    let lines: Vec<&str> = body.split_inclusive('\n').collect();
    let marker = comment(&format!(
        "{MARKER}{}: written by Tether's service install for {}; change it with that command, not by hand.",
        digest(body.as_bytes()),
        unit.kind.word()
    ));
    let mut text = String::with_capacity(body.len() + marker.len());
    for line in &lines[..at] {
        text.push_str(line);
    }
    text.push_str(&marker);
    for line in &lines[at..] {
        text.push_str(line);
    }
    Ok(text)
}

/// Whose `text` is: Tether's own and unchanged, Tether's and edited, or someone else's.
pub fn ownership(text: &str) -> Ownership {
    let mut marker = None;
    let mut rest = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        match line.find(MARKER) {
            Some(at) if marker.is_none() => {
                marker = Some(
                    line[at + MARKER.len()..]
                        .chars()
                        .take(16)
                        .collect::<String>(),
                );
            }
            _ => rest.push_str(line),
        }
    }
    match marker {
        None => Ownership::Foreign,
        Some(found) if found == digest(rest.as_bytes()) => Ownership::Own,
        Some(_) => Ownership::Edited,
    }
}

fn xml(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

fn plist(unit: &Unit) -> String {
    let mut text = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n",
    );
    let key = |text: &mut String, name: &str| text.push_str(&format!("  <key>{name}</key>\n"));
    let string = |text: &mut String, indent: &str, value: &str| {
        text.push_str(&format!("{indent}<string>{}</string>\n", xml(value)));
    };
    key(&mut text, "Label");
    string(&mut text, "  ", &unit.label);
    key(&mut text, "ProgramArguments");
    text.push_str("  <array>\n");
    string(&mut text, "    ", &unit.program.to_string_lossy());
    for argument in &unit.arguments {
        string(&mut text, "    ", argument);
    }
    text.push_str("  </array>\n");
    if !unit.environment.is_empty() {
        key(&mut text, "EnvironmentVariables");
        text.push_str("  <dict>\n");
        for (name, value) in &unit.environment {
            text.push_str(&format!("    <key>{}</key>\n", xml(name)));
            string(&mut text, "    ", value);
        }
        text.push_str("  </dict>\n");
    }
    key(&mut text, "WorkingDirectory");
    string(&mut text, "  ", &unit.working_directory.to_string_lossy());
    // Starts at login; after a crash again ten seconds later; after a clean stop not until
    // `tether service start` or the next login.
    key(&mut text, "RunAtLoad");
    text.push_str("  <true/>\n");
    key(&mut text, "KeepAlive");
    text.push_str("  <dict>\n    <key>SuccessfulExit</key>\n    <false/>\n  </dict>\n");
    key(&mut text, "ThrottleInterval");
    text.push_str("  <integer>10</integer>\n");
    key(&mut text, "ExitTimeOut");
    text.push_str(&format!(
        "  <integer>{}</integer>\n",
        unit.kind.stop_timeout_for(&unit.arguments).as_secs()
    ));
    // Interactive runs without launchd's resource limits; Standard has light ones.
    key(&mut text, "ProcessType");
    string(
        &mut text,
        "  ",
        if unit.kind.may_be_throttled_for(&unit.arguments) {
            "Standard"
        } else {
            "Interactive"
        },
    );
    if !unit.kind.may_be_throttled_for(&unit.arguments) {
        key(&mut text, "LowPriorityIO");
        text.push_str("  <false/>\n");
    }
    key(&mut text, "Umask");
    text.push_str("  <integer>63</integer>\n");
    // When the job's own process ends (a crash, a kill), launchd would kill its process group:
    // the daemon it started must finish retiring devices and exit by itself instead.
    key(&mut text, "AbandonProcessGroup");
    text.push_str("  <true/>\n");
    // The program writes its own bounded log (--log-file); launchd's would grow without limit.
    key(&mut text, "StandardOutPath");
    string(&mut text, "  ", "/dev/null");
    key(&mut text, "StandardErrorPath");
    string(&mut text, "  ", "/dev/null");
    text.push_str("</dict>\n</plist>\n");
    text
}

/// A word of a systemd command line or assignment: double-quoted, with backslashes and quotes
/// escaped as C escapes, `%` doubled against specifiers and (for command lines) `$` doubled
/// against variable expansion.
fn systemd_quoted(text: &str, command: bool) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for character in text.chars() {
        match character {
            '\\' => quoted.push_str("\\\\"),
            '"' => quoted.push_str("\\\""),
            '%' => quoted.push_str("%%"),
            '$' if command => quoted.push_str("$$"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

/// Reads the words [`systemd_quoted`] wrote.
fn systemd_words(line: &str, command: bool) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut characters = line.chars().peekable();
    loop {
        while characters.peek() == Some(&' ') {
            characters.next();
        }
        match characters.next() {
            None => return Some(words),
            Some('"') => {}
            Some(_) => return None,
        }
        let mut word = String::new();
        loop {
            match characters.next()? {
                '"' => break,
                '\\' => word.push(characters.next()?),
                '%' => {
                    characters.next_if_eq(&'%')?;
                    word.push('%');
                }
                '$' if command => {
                    characters.next_if_eq(&'$')?;
                    word.push('$');
                }
                other => word.push(other),
            }
        }
        words.push(word);
    }
}

fn systemd(unit: &Unit) -> String {
    let mut text = format!(
        "[Unit]\nDescription={}\n\n[Service]\nType=simple\nExecStart=",
        description(unit.kind)
    );
    let words: Vec<String> = std::iter::once(unit.program.to_string_lossy().into_owned())
        .chain(unit.arguments.iter().cloned())
        .map(|word| systemd_quoted(&word, true))
        .collect();
    text.push_str(&words.join(" "));
    text.push('\n');
    for (name, value) in &unit.environment {
        text.push_str(&format!(
            "Environment={}\n",
            systemd_quoted(&format!("{name}={value}"), false)
        ));
    }
    // After a crash again ten seconds later; after a clean stop not until `start` or the next
    // login. A stop sends SIGTERM to every process of the unit and waits for all of them, so the
    // daemon finishes retiring devices even when the program that started it has died. Workers
    // differ: see [`WORKERS_KEEP_THEIR_LEASES`].
    let processes = if unit.kind == Kind::Workers {
        WORKERS_KEEP_THEIR_LEASES
    } else {
        "KillMode=control-group"
    };
    text.push_str(&format!(
        "Restart=on-failure\nRestartSec=10\nTimeoutStopSec={}\n{processes}\nUMask=0077\nNoNewPrivileges=yes\nStandardOutput=journal\nStandardError=journal\n\n[Install]\nWantedBy=default.target\n",
        unit.kind.stop_timeout_for(&unit.arguments).as_secs()
    ));
    text
}

/// A signal for the workers' service is for the supervisor alone: it drains, and a worker whose
/// device someone holds finishes that lease, as it does when the supervisor itself is killed and
/// starts again. With `control-group` every worker and emulator would end with it. For the same
/// reason one emulator that the kernel stops for lack of memory does not stop the service.
const WORKERS_KEEP_THEIR_LEASES: &str = "KillMode=process\nOOMPolicy=continue";

/// The folder of the workers in a system unit: systemd's `StateDirectory=tether-fleet`. The
/// workers file and the pool, state and tokens folders it names are inside.
pub const SYSTEM_WORKERS_DIR: &str = "/var/lib/tether-fleet";
/// Where the unit looks for the Android SDK when the environment names none.
const SYSTEM_ANDROID_SDK: &str = "/opt/android-sdk";
/// Home folders: a system unit hides them from its service, or they are on another machine.
const HIDDEN: &[&str] = &["/home", "/root", "/run/user", "/Users"];
/// What the workers take from the environment of the command that prints the unit.
const SYSTEM_WORKERS_KEEP: &[&str] = &[
    "ANDROID_HOME",
    "ANDROID_SDK_ROOT",
    "TETHER_ANDROID_AGENT_DEX",
    "TETHER_HUB_HEADERS_FILE",
];

/// A hardened systemd system unit for the disposable Android workers of a Linux machine, run by a
/// dedicated user. The only device it may open is `/dev/kvm`. Tether never installs it.
pub fn render_system_workers(
    program: &str,
    arguments: &[String],
    environment: &[(String, String)],
) -> Result<String, String> {
    check_text("The program's path", program)?;
    let mut kept: Vec<(&str, &str)> = environment
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .filter(|(name, _)| SYSTEM_WORKERS_KEEP.contains(name))
        .collect();
    if !kept
        .iter()
        .any(|(name, _)| matches!(*name, "ANDROID_HOME" | "ANDROID_SDK_ROOT"))
    {
        kept.push(("ANDROID_HOME", SYSTEM_ANDROID_SDK));
    }
    let hidden = |path: &str| {
        HIDDEN
            .iter()
            .any(|folder| std::path::Path::new(path).starts_with(folder))
    };
    if hidden(program) {
        return Err(format!(
            "A system unit cannot run {program}: it sees no home folders. Install tether-fleet outside them, for example in /usr/local/bin."
        ));
    }
    for (name, value) in &kept {
        check_text(name, value)?;
        if hidden(value) {
            return Err(format!(
                "{name} is {value}, and a system unit sees no home folders. Set {name} to a path outside them on the machine that will run the workers."
            ));
        }
    }
    let mut text = format!(
        "# A hardened system unit for the Tether fleet workers of a Linux machine. Tether never\n\
         # installs it. As root:\n\
         #   useradd --system --home-dir {SYSTEM_WORKERS_DIR} --shell /usr/sbin/nologin --groups kvm tether-fleet\n\
         #   install -d -m 0700 -o tether-fleet -g tether-fleet {SYSTEM_WORKERS_DIR}\n\
         #   save this as /etc/systemd/system/tether-fleet-workers.service\n\
         # As tether-fleet, with the same ANDROID_HOME: tether-fleet worker setup and check. The\n\
         # workers file and its pool, state and tokens folders belong in {SYSTEM_WORKERS_DIR}. Then:\n\
         #   systemctl daemon-reload && systemctl enable --now tether-fleet-workers\n\
         # Emulators draw in software. For baselines with --gpu host, add DeviceAllow=char-drm rw and\n\
         # the group of /dev/dri/renderD128.\n\
         [Unit]\nDescription={}\nWants=network-online.target\nAfter=network-online.target\n\n[Service]\nType=simple\nUser=tether-fleet\nGroup=tether-fleet\nSupplementaryGroups=kvm\nExecStart=",
        description(Kind::Workers)
    );
    let mut words = vec![systemd_quoted(program, true)];
    for argument in arguments {
        check_text("An option", argument)?;
        words.push(systemd_quoted(argument, true));
    }
    text.push_str(&words.join(" "));
    text.push('\n');
    for (name, value) in kept {
        text.push_str(&format!(
            "Environment={}\n",
            systemd_quoted(&format!("{name}={value}"), false)
        ));
    }
    // No MemoryDenyWriteExecute and no @resources filter: an emulator writes the code it runs and
    // sets the priority of its threads. ProtectClock would allow a second device.
    text.push_str(&format!(
        "StateDirectory=tether-fleet\nStateDirectoryMode=0700\nRestart=on-failure\nRestartSec=10\nTimeoutStopSec={}\n{WORKERS_KEEP_THEIR_LEASES}\nUMask=0077\n\
         DevicePolicy=closed\nDeviceAllow=/dev/kvm rw\n\
         NoNewPrivileges=yes\nCapabilityBoundingSet=\nAmbientCapabilities=\n\
         ProtectSystem=strict\nProtectHome=yes\nPrivateTmp=yes\n\
         ProtectKernelTunables=yes\nProtectKernelModules=yes\nProtectKernelLogs=yes\nProtectControlGroups=yes\n\
         ProtectHostname=yes\nProtectProc=invisible\nRestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK\n\
         RestrictNamespaces=yes\nRestrictRealtime=yes\nRestrictSUIDSGID=yes\nLockPersonality=yes\n\
         SystemCallArchitectures=native\nSystemCallFilter=@system-service\nSystemCallErrorNumber=EPERM\n\n\
         [Install]\nWantedBy=multi-user.target\n",
        Kind::Workers.stop_timeout().as_secs()
    ));
    Ok(text)
}

/// The state folder of the hub in a system unit: systemd's `StateDirectory=tether-hub`.
pub const SYSTEM_STATE_DIR: &str = "/var/lib/tether-hub";

/// A hardened systemd system unit for the hub on a Linux server, run by a dedicated user. Tether
/// never installs it: `tether-hub service print --system` shows it for an administrator to copy.
pub fn render_system(
    program: &str,
    arguments: &[String],
    environment: &[(String, String)],
) -> Result<String, String> {
    check_text("The program's path", program)?;
    for argument in arguments {
        check_text("An option", argument)?;
    }
    // Binding a port below 1024 (HTTPS at the public port 443, or a low --listen port) needs
    // one capability.
    let low_port = low_port(arguments, environment);
    let capability = if low_port { "CAP_NET_BIND_SERVICE" } else { "" };
    let mut text = String::from(
        "# A hardened system unit for the Tether fleet hub on a Linux server. Tether never installs\n\
         # it. As root:\n\
         #   useradd --system --home-dir /var/lib/tether-hub --shell /usr/sbin/nologin tether-hub\n\
         #   install -d -m 0700 -o tether-hub -g tether-hub /var/lib/tether-hub\n\
         #   save this as /etc/systemd/system/tether-hub.service\n\
         #   systemctl daemon-reload && systemctl enable --now tether-hub\n\
         # Create the first administrator before the first start:\n\
         #   sudo -u tether-hub TETHER_HUB_STATE_DIR=/var/lib/tether-hub tether-hub admin init\n\
         [Unit]\nDescription=Tether fleet hub\nWants=network-online.target\nAfter=network-online.target\n\n[Service]\nType=simple\nUser=tether-hub\nGroup=tether-hub\nExecStart=",
    );
    let words: Vec<String> = std::iter::once(program.to_owned())
        .chain(arguments.iter().cloned())
        .map(|word| systemd_quoted(&word, true))
        .collect();
    text.push_str(&words.join(" "));
    text.push('\n');
    text.push_str("Environment=\"TETHER_HUB_STATE_DIR=/var/lib/tether-hub\"\n");
    for (name, value) in environment {
        if name.starts_with("TETHER_HUB_") && name != "TETHER_HUB_STATE_DIR" {
            check_text(name, value)?;
            text.push_str(&format!(
                "Environment={}\n",
                systemd_quoted(&format!("{name}={value}"), false)
            ));
        }
    }
    text.push_str(&format!(
        "StateDirectory=tether-hub\nStateDirectoryMode=0700\nRestart=on-failure\nRestartSec=10\nTimeoutStopSec={}\nKillMode=control-group\nUMask=0077\n\
         NoNewPrivileges=yes\nCapabilityBoundingSet={capability}\nAmbientCapabilities={capability}\n\
         ProtectSystem=strict\nProtectHome=yes\nPrivateTmp=yes\nPrivateDevices=yes\nDevicePolicy=closed\n\
         ProtectKernelTunables=yes\nProtectKernelModules=yes\nProtectKernelLogs=yes\nProtectControlGroups=yes\n\
         ProtectClock=yes\nProtectHostname=yes\nProtectProc=invisible\nRestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX\n\
         RestrictNamespaces=yes\nRestrictRealtime=yes\nRestrictSUIDSGID=yes\nLockPersonality=yes\n\
         SystemCallArchitectures=native\nSystemCallFilter=@system-service\nSystemCallFilter=~@privileged @resources\nSystemCallErrorNumber=EPERM\n\n\
         [Install]\nWantedBy=multi-user.target\n",
        Kind::Hub.stop_timeout().as_secs()
    ));
    Ok(text)
}

/// Whether the hub would bind a port below 1024: HTTPS (from `--https` or `TETHER_HUB_HTTPS`)
/// or a `--listen`/`TETHER_HUB_LISTEN` address with a low port.
fn low_port(arguments: &[String], environment: &[(String, String)]) -> bool {
    let variable = |name: &str| {
        environment
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
    };
    let option = |name: &str| {
        let mut found = None;
        let mut words = arguments.iter();
        while let Some(word) = words.next() {
            if word == name {
                found = words.next().map(String::as_str);
            } else if let Some(value) = word
                .strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
            {
                found = Some(value);
            }
        }
        found
    };
    let https = option("--https")
        .or_else(|| variable("TETHER_HUB_HTTPS"))
        .is_some();
    let listen = option("--listen").or_else(|| variable("TETHER_HUB_LISTEN"));
    let low_listen = listen
        .and_then(|address| address.rsplit(':').next())
        .and_then(|port| port.parse::<u16>().ok())
        .is_some_and(|port| port < 1024);
    https || low_listen
}

/// Reads what a unit Tether wrote runs. `None` when the text is not one of its units.
pub fn parse(platform: Platform, text: &str) -> Option<Installed> {
    match platform {
        Platform::Launchd => {
            let value = plist::Value::from_reader_xml(text.as_bytes()).ok()?;
            let dictionary = value.as_dictionary()?;
            let mut words = dictionary
                .get("ProgramArguments")?
                .as_array()?
                .iter()
                .map(|word| word.as_string().map(str::to_owned))
                .collect::<Option<Vec<_>>>()?
                .into_iter();
            let program = PathBuf::from(words.next()?);
            let environment = match dictionary.get("EnvironmentVariables") {
                None => Vec::new(),
                Some(value) => value
                    .as_dictionary()?
                    .iter()
                    .map(|(name, value)| Some((name.clone(), value.as_string()?.to_owned())))
                    .collect::<Option<Vec<_>>>()?,
            };
            Some(Installed {
                program,
                arguments: words.collect(),
                environment,
            })
        }
        Platform::Systemd => {
            let mut installed = None;
            let mut environment = Vec::new();
            for line in text.lines() {
                if let Some(command) = line.strip_prefix("ExecStart=") {
                    let mut words = systemd_words(command, true)?.into_iter();
                    installed = Some((PathBuf::from(words.next()?), words.collect::<Vec<_>>()));
                } else if let Some(assignment) = line.strip_prefix("Environment=") {
                    let word = systemd_words(assignment, false)?.into_iter().next()?;
                    let (name, value) = word.split_once('=')?;
                    environment.push((name.to_owned(), value.to_owned()));
                }
            }
            let (program, arguments) = installed?;
            Some(Installed {
                program,
                arguments,
                environment,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text with every character a path or option may hold that either format treats specially.
    pub(crate) const AWKWARD: &str = "/Users/some one/it's \"quoted\" 100% $HOME & <x> \\back;";

    fn unit(kind: Kind) -> Unit {
        Unit {
            label: "dev.tether.Tether.service.hub".into(),
            kind,
            program: PathBuf::from("/opt/homebrew/bin/tether"),
            arguments: vec![
                "hub".into(),
                "serve".into(),
                "--state-dir".into(),
                AWKWARD.into(),
                format!("--web-root={AWKWARD}"),
                String::new(),
            ],
            environment: vec![
                ("PATH".into(), "/opt/homebrew/bin:/usr/bin".into()),
                ("ANDROID_HOME".into(), AWKWARD.into()),
            ],
            working_directory: PathBuf::from("/Users/some one"),
        }
    }

    #[test]
    fn every_argument_survives_both_formats_exactly() {
        for platform in [Platform::Launchd, Platform::Systemd] {
            let unit = unit(Kind::Hub);
            let text = render(platform, &unit).unwrap();
            let read = parse(platform, &text).unwrap();
            assert_eq!(read.program, unit.program);
            assert_eq!(read.arguments, unit.arguments);
            assert_eq!(read.environment, unit.environment);
            assert_eq!(read.option("--state-dir"), Some(AWKWARD));
            assert_eq!(read.option("--web-root"), Some(AWKWARD));
            assert_eq!(ownership(&text), Ownership::Own);
        }
    }

    #[test]
    fn systemd_escaping_follows_the_documented_rules() {
        let text = render(Platform::Systemd, &unit(Kind::Hub)).unwrap();
        // systemd.service(5): C escapes inside double quotes, %% for a literal %, $$ for a
        // literal $ in command lines (Environment= does not expand $).
        assert!(text.contains(r#""/Users/some one/it's \"quoted\" 100%% $$HOME & <x> \\back;""#));
        assert!(text.contains(
            r#"Environment="ANDROID_HOME=/Users/some one/it's \"quoted\" 100%% $HOME & <x> \\back;""#
        ));
        assert!(text.contains("TimeoutStopSec=60\n"));
        assert!(text.contains("Restart=on-failure\nRestartSec=10\n"));
        assert!(text.starts_with("# tether-service v1 digest="));
    }

    #[test]
    fn stop_limits_and_priority_are_in_the_unit() {
        for (kind, seconds) in [(Kind::Hub, 60), (Kind::Mac, 120), (Kind::Workers, 1800)] {
            let plist = render(Platform::Launchd, &unit(kind)).unwrap();
            assert!(plist.contains(&format!(
                "<key>ExitTimeOut</key>\n  <integer>{seconds}</integer>"
            )));
            let priority = if kind == Kind::Hub {
                "Standard"
            } else {
                "Interactive"
            };
            assert!(plist.contains(&format!(
                "<key>ProcessType</key>\n  <string>{priority}</string>"
            )));
            assert!(plist.contains("<key>SuccessfulExit</key>\n    <false/>"));
            assert!(plist.contains("<key>ThrottleInterval</key>\n  <integer>10</integer>"));
            let systemd = render(Platform::Systemd, &unit(kind)).unwrap();
            assert!(systemd.contains(&format!("TimeoutStopSec={seconds}\n")));
        }
    }

    #[test]
    fn the_property_list_passes_plutil() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("unit.plist");
        std::fs::write(&path, render(Platform::Launchd, &unit(Kind::Mac)).unwrap()).unwrap();
        let plutil = std::path::Path::new("/usr/bin/plutil");
        if !plutil.exists() {
            return; // Linux: the plist crate's parse above stands in.
        }
        let output = std::process::Command::new(plutil)
            .arg("-lint")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[test]
    fn tells_its_own_from_edited_and_foreign_files() {
        for platform in [Platform::Launchd, Platform::Systemd] {
            let text = render(platform, &unit(Kind::Hub)).unwrap();
            assert_eq!(ownership(&text), Ownership::Own);
            let edited = text.replace("serve", "serve2");
            assert_eq!(ownership(&edited), Ownership::Edited);
            let unmarked: String = text
                .lines()
                .filter(|line| !line.contains(MARKER))
                .map(|line| format!("{line}\n"))
                .collect();
            assert_eq!(ownership(&unmarked), Ownership::Foreign);
        }
        assert_eq!(ownership(""), Ownership::Foreign);
    }

    #[test]
    fn refuses_line_breaks_it_cannot_keep() {
        let mut broken = unit(Kind::Hub);
        broken.arguments.push("two\nlines".into());
        assert!(
            render(Platform::Systemd, &broken)
                .unwrap_err()
                .contains("control character")
        );
        let mut relative = unit(Kind::Hub);
        relative.program = PathBuf::from("tether");
        assert!(render(Platform::Launchd, &relative).is_err());
    }

    #[test]
    fn the_system_unit_is_hardened_and_runs_as_its_own_user() {
        let text = render_system("/usr/local/bin/tether-hub", &["serve".into()], &[]).unwrap();
        for line in [
            "User=tether-hub\n",
            "ProtectSystem=strict\n",
            "NoNewPrivileges=yes\n",
            "CapabilityBoundingSet=\n",
            "StateDirectory=tether-hub\n",
            "TimeoutStopSec=60\n",
            "WantedBy=multi-user.target\n",
            "SystemCallErrorNumber=EPERM\n",
            "KillMode=control-group\n",
        ] {
            assert!(text.contains(line), "{line}");
        }
        // The account is made without its folder, and the hub makes no folder in /var/lib itself.
        let folder = text
            .find("install -d -m 0700 -o tether-hub -g tether-hub /var/lib/tether-hub\n")
            .expect("the comment makes the state folder");
        assert!(text.find("useradd").unwrap() < folder);
        assert!(folder < text.find("tether-hub admin init").unwrap());
        let https = render_system(
            "/usr/local/bin/tether-hub",
            &["serve".into(), "--https".into(), "192.0.2.4".into()],
            &[(
                "TETHER_HUB_PUBLIC_ORIGIN".into(),
                "https://fleet.example.com".into(),
            )],
        )
        .unwrap();
        assert!(https.contains("AmbientCapabilities=CAP_NET_BIND_SERVICE\n"));
        assert!(
            https.contains("Environment=\"TETHER_HUB_PUBLIC_ORIGIN=https://fleet.example.com\"\n")
        );
        for (arguments, environment) in [
            (
                vec!["serve".to_owned()],
                vec![(
                    "TETHER_HUB_HTTPS".to_owned(),
                    "fleet.example.com".to_owned(),
                )],
            ),
            (
                vec!["serve".to_owned(), "--listen=0.0.0.0:80".to_owned()],
                vec![],
            ),
            (
                vec!["serve".to_owned()],
                vec![("TETHER_HUB_LISTEN".to_owned(), "[::]:443".to_owned())],
            ),
        ] {
            let text =
                render_system("/usr/local/bin/tether-hub", &arguments, &environment).unwrap();
            assert!(
                text.contains("AmbientCapabilities=CAP_NET_BIND_SERVICE\n"),
                "{arguments:?} {environment:?}"
            );
        }
        let high = render_system(
            "/usr/local/bin/tether-hub",
            &["serve".into(), "--listen".into(), "0.0.0.0:48640".into()],
            &[],
        )
        .unwrap();
        assert!(high.contains("AmbientCapabilities=\n"));
    }

    #[test]
    fn the_job_leaves_its_daemon_to_finish_alone() {
        for kind in [Kind::Hub, Kind::Mac, Kind::Workers] {
            let text = render(Platform::Launchd, &unit(kind)).unwrap();
            assert!(text.contains("<key>AbandonProcessGroup</key>\n  <true/>"));
            let text = render(Platform::Systemd, &unit(kind)).unwrap();
            let workers = kind == Kind::Workers;
            assert_eq!(text.contains("KillMode=control-group\n"), !workers);
            assert_eq!(
                text.contains("KillMode=process\nOOMPolicy=continue\n"),
                workers
            );
        }
    }

    /// The emulators of a leased device run arbitrary apps: the unit gives them the one device
    /// they need and a folder of their own.
    #[test]
    fn the_system_unit_of_workers_opens_kvm_and_nothing_else() {
        let file = format!("{SYSTEM_WORKERS_DIR}/workers.json");
        let arguments = ["worker".to_owned(), "run".to_owned(), file];
        let program = "/usr/local/bin/tether-fleet";
        let text = render_system_workers(
            program,
            &arguments,
            &[
                ("LANG".into(), "C.UTF-8".into()),
                ("TETHER_HUB_LISTEN".into(), "0.0.0.0:1".into()),
            ],
        )
        .unwrap();
        for line in [
            "User=tether-fleet\n",
            "SupplementaryGroups=kvm\n",
            "DevicePolicy=closed\nDeviceAllow=/dev/kvm rw\n",
            "ProtectSystem=strict\nProtectHome=yes\n",
            "NoNewPrivileges=yes\nCapabilityBoundingSet=\n",
            "StateDirectory=tether-fleet\nStateDirectoryMode=0700\n",
            "KillMode=process\nOOMPolicy=continue\n",
            "TimeoutStopSec=1800\n",
            "Environment=\"ANDROID_HOME=/opt/android-sdk\"\n",
        ] {
            assert!(text.contains(line), "{line}");
        }
        // Either would keep the emulator from starting, the third would open /dev/rtc.
        for line in ["PrivateDevices", "MemoryDenyWriteExecute", "ProtectClock"] {
            assert!(!text.contains(line), "{line}");
        }
        assert_eq!(text.matches("\nDeviceAllow=").count(), 1);
        assert!(!text.contains("LANG=") && !text.contains("TETHER_HUB_LISTEN"));
        let read = parse(Platform::Systemd, &text).unwrap();
        assert_eq!(read.program, std::path::Path::new(program));
        assert_eq!(read.arguments, arguments);

        let sdk = |path: &str| vec![("ANDROID_HOME".to_owned(), path.to_owned())];
        let text = render_system_workers(program, &arguments, &sdk("/srv/sdk")).unwrap();
        assert!(text.contains("\"ANDROID_HOME=/srv/sdk\""));
        assert!(!text.contains(SYSTEM_ANDROID_SDK));
        let refused = render_system_workers(program, &arguments, &sdk("/home/someone/Sdk"));
        assert!(refused.unwrap_err().contains("ANDROID_HOME"));
        let refused = render_system_workers("/home/someone/tether-fleet", &arguments, &[]);
        assert!(refused.unwrap_err().contains("/usr/local/bin"));
    }

    /// A hub that joins this Mac runs the Mac's daemon: launchd and systemd give it the
    /// Mac's stop time and its own, and launchd does not throttle it.
    #[test]
    fn a_joined_hub_stops_and_runs_like_a_mac() {
        let alone = unit(Kind::Hub);
        let mut joined = unit(Kind::Hub);
        joined.arguments.push("--join".into());
        let text = render(Platform::Launchd, &alone).unwrap();
        assert!(
            text.contains("<key>ExitTimeOut</key>\n  <integer>60</integer>"),
            "{text}"
        );
        assert!(text.contains("<string>Standard</string>"), "{text}");
        let text = render(Platform::Launchd, &joined).unwrap();
        assert!(
            text.contains("<key>ExitTimeOut</key>\n  <integer>180</integer>"),
            "{text}"
        );
        assert!(text.contains("<string>Interactive</string>"), "{text}");
        assert!(text.contains("<key>LowPriorityIO</key>"), "{text}");
        let text = render(Platform::Systemd, &joined).unwrap();
        assert!(text.contains("TimeoutStopSec=180\n"), "{text}");
        let text = render(Platform::Systemd, &alone).unwrap();
        assert!(text.contains("TimeoutStopSec=60\n"), "{text}");
    }
}
