//! What went wrong in a fleet command, for a person and for a script: one sentence, a code from
//! [`tether_hub_link::refusal`], whether the same request can work later, and the exit status.

use serde_json::{Value, json};
use tether_hub_link::refusal::{Code, Refusal};

use crate::session::exit;

/// A failed fleet request or command. The sentence names no token and repeats nothing a proxy
/// sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The HTTP status, when the hub or a proxy answered.
    pub status: Option<u16>,
    pub refusal: Refusal,
    message: String,
    exit: i32,
}

impl Problem {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            status: None,
            refusal: code.into(),
            message: message.into(),
            exit: exit_status(code),
        }
    }

    /// An answer that was not the expected one.
    pub fn answered(status: u16, refusal: Refusal, message: impl Into<String>) -> Self {
        let exit = match refusal.code() {
            // Without a code from the hub only the status speaks, and a server error may come
            // from a proxy: that is no refusal.
            _ if !refusal.named && !matches!(status, 401 | 403 | 404 | 409) => exit::USAGE,
            Some(code) => exit_status(code),
            None if (400..500).contains(&status) => exit::REFUSED,
            None => exit::USAGE,
        };
        Self {
            status: Some(status),
            refusal,
            message: message.into(),
            exit,
        }
    }

    /// What a device call's own answer said. `refusal` is None when it named no reason.
    pub fn of_call(refusal: Option<Refusal>, message: impl Into<String>) -> Self {
        let refusal = refusal.unwrap_or_else(|| Code::ActionFailed.into());
        Self {
            status: None,
            exit: refusal.code().map_or(exit::FAILED, exit_status),
            refusal,
            message: message.into(),
        }
    }

    /// The same problem with other words.
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }

    /// The same problem with another exit status.
    pub fn with_exit(mut self, status: i32) -> Self {
        self.exit = status;
        self
    }

    /// Reads what [`Problem::json`] wrote, from this program's own holder.
    pub(crate) fn read(value: &Value) -> Option<Self> {
        let refusal = Refusal::read(0, value.to_string().as_bytes());
        if !refusal.named {
            return None;
        }
        Some(Self {
            status: None,
            refusal,
            message: value["message"]
                .as_str()?
                .chars()
                .filter(|ch| !ch.is_control())
                // An operator's own reason may be 500 characters, and a limit lists what is held.
                .take(4096)
                .collect(),
            exit: i32::try_from(value["exitStatus"].as_i64()?).ok()?,
        })
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn code(&self) -> Option<Code> {
        self.refusal.code()
    }

    pub fn is(&self, code: Code) -> bool {
        self.code() == Some(code)
    }

    pub fn exit_status(&self) -> i32 {
        self.exit
    }

    /// The one object `--json` prints to standard error.
    pub fn json(&self) -> Value {
        let mut value = json!({
            "code": self.refusal.word(),
            "message": self.message,
            "retryable": self.refusal.retryable,
            "exitStatus": self.exit,
        });
        describe(&mut value, &self.refusal);
        value
    }

    /// Prints the problem to standard error, as `program: sentence` or as one JSON object, and
    /// returns the exit status.
    pub fn report(&self, program: &str, json: bool) -> i32 {
        if json {
            eprintln!("{}", self.json());
        } else {
            eprintln!("{program}: {}", printable(&self.message));
        }
        self.exit
    }
}

/// Text of any length that a hub or a Mac may have written, safe to show in a terminal: every
/// control character but line feed and tab is replaced.
pub(crate) fn printable(text: &str) -> String {
    text.replace(
        |ch: char| ch.is_control() && !matches!(ch, '\n' | '\t'),
        "\u{fffd}",
    )
}

/// Whether a command line asks for JSON. Read from the raw arguments, so that a command line that
/// cannot be parsed is still answered in the form it asked for.
pub fn wants_json(args: &[String]) -> bool {
    args.iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--json")
}

/// Adds what only some refusals have.
pub(crate) fn describe(value: &mut Value, refusal: &Refusal) {
    if let Some(seconds) = refusal.retry_after {
        value["retryAfterSeconds"] = json!(seconds);
    }
    if let Some(version) = &refusal.required_version {
        value["requiredVersion"] = json!(version);
    }
    if refusal.code().is_some_and(Code::outcome_unknown) {
        value["outcome"] = json!("unknown");
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Problem {}

impl From<Problem> for String {
    fn from(problem: Problem) -> Self {
        problem.message
    }
}

/// A plain sentence is about the command itself: its arguments, its settings or a local file.
impl From<String> for Problem {
    fn from(message: String) -> Self {
        Self::new(Code::Usage, message)
    }
}

impl From<&str> for Problem {
    fn from(message: &str) -> Self {
        Self::new(Code::Usage, message)
    }
}

/// The exit status of a command that ended with `code`. `docs/fleet-cli.md` has the table.
pub fn exit_status(code: Code) -> i32 {
    use Code::*;
    match code {
        ActionFailed | InputUnavailable | TooManyBuilds | PreloadFailed | InstallFailed
        | InstallTimeout | RemoveFailed | ComponentStopped | BaselineSaveFailed => exit::FAILED,
        HubUnreachable | ConnectionLost => exit::UNREACHABLE,
        Declined => exit::DECLINED,
        NobodyHere => exit::NOBODY_HERE,
        HoldEnded | DeviceStopped | Interrupted | OutcomeUnknown | Cancelled | EndedByOperator => {
            exit::HOLD_ENDED
        }
        NoSession => exit::NO_SESSION,
        // The command asked for something it may not have, or that is not possible as asked.
        BadRequest
        | NotSignedIn
        | Forbidden
        | NotFound
        | Conflict
        | Gone
        | TooLarge
        | UnsupportedMediaType
        | UpgradeRequired
        | TokenRevoked
        | WrongScope
        | PoolRefused
        | ClientTooOld
        | HubTooOld
        | AdmissionRefused
        | MacNotForAgents
        | NoSuchDevice
        | StaleRevision
        | Requirements
        | Unreported
        | UnknownModel
        | AmbiguousModel
        | SystemNotInstalled
        | ServiceTierUnavailable
        | WatchingOff
        | NothingKept
        | WrongTarget
        | WrongAbi
        | OsTooOld
        | ProfileRefused
        | AppKept
        | StaleId
        | StaleRun
        | RunClosed
        | NoDefaultLength
        | LeaseTooLong
        | WaitTooLong
        | InvalidLength
        | LimitReached
        | Changed
        | NoSuchBooking
        | AlreadyAttached
        | NotBooted
        | SessionBusy
        | PreloadRefused
        | BaselineSaveRefused
        | ChangedMeanwhile
        | LocalOnly
        | WebAdministrationOff
        | MacTooOld
        | ComponentBusy
        | ComponentInUse
        | ComponentNotOwned
        | ComponentUnknown
        | InstallsOff
        | InsufficientDisk
        | LicenceNotAccepted
        | ToolsMissing
        | StateUnusable
        | ProxyExpired
        | ProxyNotYetValid
        | ProxyWrongIssuer
        | ProxyWrongAudience
        | ProxyAlgorithm
        | ProxyUnknownKey
        | ProxyBadSignature
        | ProxyMalformed
        | ProxyNotInvited
        | ProxyNeedsLink
        | ProxyRemoved
        | ProxyNotSetUp
        | ProxyEmailNotVerified
        | LocalUseOff => exit::REFUSED,
        // There was no device to have, now or before the wait ended.
        HostOffline | PlatformUnavailable | AgentDrain | Updating | HostPressure | LoadUnknown
        | DeviceBusy | DeviceCleaning | DeviceLocked | DeviceAbsent | DeviceBlocked | HostFull
        | Queued | Held | ComponentInstalling | AccountFull | QueueFull | AccountQueueFull
        | IosLimit | AndroidLimit | RunningLimit | AgentLimit | MemoryBudget | LowMemory
        | HolderLimit | QueueExpired | ClientGone | CreateFailed | CreateTimedOut
        | AttachExpired | DeviceReleasing | NotReady => exit::NO_DEVICE,
        Usage | LocalPortInUse | ConfirmationNeeded | MethodNotAllowed | RequestTimeout
        | WrongHost | TooEarly | TooManyRequests | Internal | BadGateway | Unavailable
        | GatewayTimeout | StorageFull | DiskReserve | HubBusy | HubStopping | HubUnavailable
        | AdmissionUnavailable | ProxyKeysUnavailable => exit::USAGE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_is_one_object_a_script_can_act_on() {
        let refusal = Refusal::read(
            503,
            br#"{"code":"admission_unavailable","retryable":true,"retryAfterSeconds":5}"#,
        );
        let problem = Problem::answered(503, refusal, "The check did not answer.");
        assert_eq!(
            problem.json(),
            json!({"code":"admission_unavailable","message":"The check did not answer.",
                "retryable":true,"exitStatus":2,"retryAfterSeconds":5})
        );
        let unknown = Problem::new(Code::OutcomeUnknown, "Look first.").json();
        assert_eq!(unknown["outcome"], "unknown");
        assert_eq!(Problem::read(&unknown).unwrap().json(), unknown);
        assert_eq!(Problem::read(&json!({"message":"x"})), None);
        assert_eq!(unknown["retryable"], false);
        assert_eq!(Problem::from("Pass --x.").exit_status(), exit::USAGE);
    }

    #[test]
    fn a_status_without_a_code_is_a_refusal_only_when_the_hub_would_say_so() {
        for (status, exit) in [
            (401, 10),
            (403, 10),
            (404, 10),
            (409, 10),
            (418, 2),
            (502, 2),
            (507, 2),
        ] {
            let problem = Problem::answered(status, Refusal::read(status, b""), "x");
            assert_eq!(problem.exit_status(), exit, "{status}");
        }
        let later = Refusal::read(409, br#"{"code":"a_later_word","retryable":false}"#);
        assert_eq!(Problem::answered(409, later, "x").exit_status(), 10);
    }

    /// `docs/fleet-cli.md` has one table for every fleet command. A code it does not name is a
    /// refusal, so a code that ends otherwise must stand in its row.
    #[test]
    fn the_guide_lists_every_exit_status_and_its_codes() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../docs/fleet-cli.md");
        let guide = std::fs::read_to_string(path).unwrap();
        let rows: Vec<(i32, &str)> = guide
            .lines()
            .skip_while(|line| *line != "## Exit statuses")
            .skip(1)
            .take_while(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let mut cells = line.strip_prefix("| ")?.split(" | ");
                let status = cells.next()?.parse().ok()?;
                Some((status, cells.nth(1)?))
            })
            .collect();
        let listed: Vec<i32> = rows.iter().map(|row| row.0).collect();
        assert_eq!(listed, (0..=12).collect::<Vec<_>>());
        assert_eq!(
            [
                exit::OK,
                exit::FAILED,
                exit::USAGE,
                exit::UNREACHABLE,
                exit::DECLINED,
                exit::MISSING_TOOL,
                exit::ALREADY_RUNNING,
                exit::NOBODY_HERE,
                exit::HOLD_ENDED,
                exit::NO_SESSION,
                exit::REFUSED,
                exit::NO_DEVICE,
                exit::HOLD_LOST,
            ],
            *listed
        );
        let named: Vec<(i32, &str)> = rows
            .iter()
            .flat_map(|(status, codes)| {
                codes
                    .split('`')
                    .skip(1)
                    .step_by(2)
                    .map(|word| (*status, word))
            })
            .collect();
        for (_, word) in &named {
            assert!(Code::parse(word).is_some(), "{word} is no code");
        }
        for code in Code::ALL {
            let documented = (named.iter())
                .find(|(_, word)| *word == code.word())
                .map_or(exit::REFUSED, |row| row.0);
            assert_eq!(exit_status(*code), documented, "{}", code.word());
        }
    }

    #[test]
    fn text_from_a_hub_or_a_mac_cannot_drive_the_terminal() {
        assert_eq!(
            printable("a\u{1b}]0;x\u{7}\r\u{7f}\u{9b}2J\n\tb"),
            "a\u{fffd}]0;x\u{fffd}\u{fffd}\u{fffd}\u{fffd}2J\n\tb"
        );
    }
}
