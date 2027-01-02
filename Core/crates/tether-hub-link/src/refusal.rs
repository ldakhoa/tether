//! The codes a fleet hub, its clients and a Mac give a refusal, so that a script can act on it
//! without reading the sentence.
//!
//! A JSON error of the hub has `error` (a sentence for a person), `code` (a word from
//! [`Code::ALL`]), `retryable` and, where the hub knows it, `retryAfterSeconds`. The same words
//! say in a booking's receipt, in the explanation of a device and in the client's own errors why
//! something was refused. A word never changes its meaning; a client that meets one it does not
//! know goes by the status and `retryable`.
//!
//! `docs/fleet-api.md` prints this table, and the hub's contract test compares the two.

/// The longest code a client accepts from a hub.
pub const MAX_CODE: usize = 48;

macro_rules! codes {
    ($($variant:ident $word:literal [$($status:literal),*] $retryable:literal $meaning:literal;)*) => {
        /// Why something was refused.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Code {
            $(#[doc = $meaning] $variant,)*
        }

        impl Code {
            /// Every code, in the order the guide lists them.
            pub const ALL: &[Self] = &[$(Self::$variant,)*];

            /// The word on the wire.
            pub const fn word(self) -> &'static str {
                match self { $(Self::$variant => $word,)* }
            }

            /// The HTTP statuses the code comes with. Empty for a code that no HTTP refusal
            /// carries: it stands in a receipt, an explanation, a device's reply or the
            /// client's own error.
            pub const fn statuses(self) -> &'static [u16] {
                match self { $(Self::$variant => &[$($status),*],)* }
            }

            /// Whether the same request can work later: nothing was done, and what stood in
            /// the way can pass without anyone changing the request.
            pub const fn retryable(self) -> bool {
                match self { $(Self::$variant => $retryable,)* }
            }

            /// The guide's line about the code.
            pub const fn meaning(self) -> &'static str {
                match self { $(Self::$variant => $meaning,)* }
            }

            /// The code `word` names, or None for one of a later version.
            pub fn parse(word: &str) -> Option<Self> {
                match word { $($word => Some(Self::$variant),)* _ => None }
            }
        }
    };
}

codes! {
    // What a status alone says. The hub uses these where it has nothing more exact.
    BadRequest "bad_request" [400] false
        "The request was not understood: a field is missing, of the wrong type or out of range.";
    NotSignedIn "not_signed_in" [401] false
        "The caller is not signed in, or sent no token this route takes.";
    Forbidden "forbidden" [403] false
        "The caller may not do this.";
    NotFound "not_found" [404] false
        "There is no such item, or the caller may not know it exists.";
    MethodNotAllowed "method_not_allowed" [405] false
        "The address does not take this method.";
    RequestTimeout "request_timeout" [408] false
        "The request's body took too long to arrive.";
    Conflict "conflict" [409] false
        "The request conflicts with what the hub holds.";
    Gone "gone" [410] false
        "The item existed and is no longer kept.";
    TooLarge "too_large" [413] false
        "The body is larger than the route accepts.";
    UnsupportedMediaType "unsupported_media_type" [415] false
        "The body has a content type the route does not take.";
    WrongHost "wrong_host" [421] false
        "The hub does not answer at this address.";
    TooEarly "too_early" [425] true
        "The item is not ready yet.";
    UpgradeRequired "upgrade_required" [426] false
        "The address takes only a WebSocket.";
    TooManyRequests "too_many_requests" [429] true
        "Too many requests. Wait before the next one.";
    Internal "internal" [500] false
        "The hub could not finish, and cannot say how far it came.";
    BadGateway "bad_gateway" [502] false
        "The Mac's answer did not arrive or could not be used.";
    Unavailable "unavailable" [503] false
        "The hub or a Mac cannot do this now, and the hub cannot say when it can.";
    GatewayTimeout "gateway_timeout" [504] false
        "The Mac did not answer in time.";
    StorageFull "storage_full" [507] false
        "The hub's disk is full, or a limit on what it keeps is reached.";
    DiskReserve "disk_reserve" [507] false
        "The upload would leave less free space on the hub's disk than the hub keeps free.";

    // The token and the versions.
    TokenRevoked "token_revoked" [403] false
        "The hub does not know the token: it was revoked, has expired or was never made here.";
    WrongScope "wrong_scope" [403] false
        "The hub knows the token, but it was made for something else.";
    PoolRefused "pool_refused" [403] false
        "No device pool gives this token what it asked for.";
    ClientTooOld "client_too_old" [426] false
        "The hub needs a newer client. `requiredVersion` says which.";
    HubTooOld "hub_too_old" [] false
        "The hub does not have what the client needs. The client's message says which hub version it needs.";
    HubBusy "hub_busy" [503] true
        "The hub has no turn free for this request. Nothing was done.";
    HubStopping "hub_stopping" [503] true
        "The hub is stopping. Nothing was done.";
    HubUnavailable "hub_unavailable" [503] true
        "The hub could not write the booking down, so it reserved nothing. Send the same booking again.";
    AdmissionRefused "admission_refused" [403] false
        "The operator's own check refused the booking.";
    AdmissionUnavailable "admission_unavailable" [503] true
        "The operator's own check did not answer, so the hub reserved nothing.";

    // Why a device cannot be taken, in the order the hub looks.
    NoSuchDevice "no_such_device" [404] false
        "No device has this session ID for this token.";
    HostOffline "host_offline" [503] false
        "The Mac is not connected. Nothing was sent to it. To take a device, list devices again once it is: the revision is new then.";
    PlatformUnavailable "platform_unavailable" [503] false
        "The device's Mac cannot run this platform now. List devices again once it can.";
    StaleRevision "stale_revision" [404, 409] false
        "The device changed since it was listed. List devices again.";
    MacNotForAgents "mac_not_for_agents" [409] false
        "The device's Mac also serves people, and this hub gives agents only Macs that serve agents alone.";
    Requirements "requirements" [409] false
        "The device does not meet the requirements.";
    Unreported "unreported" [409] false
        "The Mac did not report something the requirements ask about.";
    UnknownModel "unknown_model" [409] false
        "No Mac the token may use has or can make a device of that name. The sentence names the nearest.";
    AmbiguousModel "ambiguous_model" [409] false
        "The name fits several devices, which the sentence lists. Send the whole name of one.";
    SystemNotInstalled "system_not_installed" [409] false
        "No Mac the token may use has that system version for the device. The sentence says which it has.";
    AgentDrain "agent_drain" [] true
        "The operator paused the Mac for new holds.";
    Updating "updating" [] true
        "Tether on the Mac is being updated. The Mac gives out devices again afterwards.";
    HostPressure "host_pressure" [409] true
        "The Mac is over its load limit.";
    IosLimit "ios_limit" [] true
        "The Mac runs as many simulators as it allows.";
    AndroidLimit "android_limit" [] true
        "The Mac runs as many Android emulators as it allows.";
    RunningLimit "running_limit" [] true
        "The Mac runs as many simulators and emulators as it allows.";
    AgentLimit "agent_limit" [] true
        "Agents keep as many devices started on the Mac as it allows them.";
    MemoryBudget "memory_budget" [] true
        "What runs on the Mac leaves too little of its memory for this device.";
    LowMemory "low_memory" [] true
        "The Mac is short of memory, and starts wait until some is free.";
    LoadUnknown "load_unknown" [] true
        "The Mac has not reported its load lately, so the hub cannot tell whether it has room.";
    DeviceBusy "device_busy" [409] true
        "Someone uses the device, it is starting, or it is being cleaned.";
    DeviceCleaning "device_cleaning" [] true
        "The Mac removes what the last hold left on the lab phone. The phone is free afterwards.";
    DeviceLocked "device_locked" [] true
        "The lab phone is locked. Someone at the Mac has to unlock it.";
    DeviceAbsent "device_absent" [] true
        "The Mac does not see the lab phone, or cannot use it as it is. Someone has to look at the phone.";
    DeviceBlocked "device_blocked" [] true
        "The Mac could not clean the lab phone after its last hold. It tries again and gives the phone to nobody until then.";
    HostFull "host_full" [] true
        "The Mac opens as many connections as it can already.";
    Queued "queued" [] true
        "Others wait for the device already.";
    Held "held" [] true
        "Another hold or booking has the device.";
    AccountFull "account_full" [] true
        "The account holds as many devices as the hub allows at once.";
    QueueFull "queue_full" [] true
        "The Mac's queue is full.";
    AccountQueueFull "account_queue_full" [] true
        "The account waits for as many devices as the hub allows.";

    // Bookings and holds.
    StaleId "stale_id" [400] false
        "The booking ID was made too long ago, or its time is in the future. Make a new one.";
    StaleRun "stale_run" [400] false
        "The run ID was made too long ago, or its time is in the future.";
    RunClosed "run_closed" [409] false
        "The run was closed to new bookings.";
    NoDefaultLength "no_default_length" [400] false
        "The booking gives no length and the hub has no default. Send `leaseSeconds`.";
    LeaseTooLong "lease_too_long" [400, 409] false
        "The length is over the hub's limit, or over what this booking may be renewed to.";
    WaitTooLong "wait_too_long" [400] false
        "The wait asked for is longer than the hub lets a request wait.";
    InvalidLength "invalid_length" [400, 409] false
        "The length is zero, over `maxLeaseSeconds`, or shorter than what the booking has already.";
    HolderLimit "holder_limit" [429] true
        "The token holds and waits for as many devices as its `max_held` allows. The answer lists them.";
    LimitReached "limit_reached" [429] true
        "The account or the hub made as many bookings in the last hour as it may.";
    Changed "changed" [409] false
        "The booking ID was used before with another request.";
    NoSuchBooking "no_such_booking" [404] false
        "This token has no booking with this ID, or it is no longer kept.";
    Interrupted "interrupted" [409] false
        "The hub restarted during the booking. Make a new one.";
    NotReady "not_ready" [409] true
        "The booking has no device yet, or is not attached yet.";
    AlreadyAttached "already_attached" [409] false
        "The booking is attached already.";
    QueueExpired "queue_expired" [] true
        "No device was free before the wait ended.";
    ClientGone "client_gone" [] true
        "The booking waited until its turn, and nobody asked about it for a minute, so it left the line.";
    CreateFailed "create_failed" [] true
        "The Mac could not make the device for the booking. The receipt's `creation.reason` says why. What it had made of it is deleted.";
    CreateTimedOut "create_timed_out" [] true
        "The device the Mac made for the booking was not ready in time. It is deleted.";
    AttachExpired "attach_expired" [409] false
        "Nobody attached in time, so the hub let the device go. Make a new booking.";
    Cancelled "cancelled" [409] false
        "The booking was cancelled.";
    EndedByOperator "ended_by_operator" [409] false
        "An administrator ended the hold or the wait. The receipt's `reason` says why, if they did.";
    HoldEnded "hold_ended" [409, 410] false
        "The hold is over, or never began. The receipt says why.";
    DeviceReleasing "device_releasing" [503] true
        "The device is being let go. It is free shortly.";
    NotBooted "not_booted" [409] false
        "The device is not running, so there is nothing to read.";

    // An action on a device.
    OutcomeUnknown "outcome_unknown" [502, 504] false
        "The request reached the Mac and its answer did not come back. It may have been done: look at the device first.";
    InputUnavailable "input_unavailable" [] true
        "The way to send input to the device is missing. Nothing was sent.";
    DeviceStopped "device_stopped" [] false
        "The device stopped by itself during the hold, and the hold has ended. The step did not run or did not finish. Take a device again.";
    Declined "declined" [] false
        "A person declined the step. Nothing was done.";
    NobodyHere "nobody_here" [] false
        "The step needs a person's approval and nobody could give it. Nothing was done.";
    ActionFailed "action_failed" [] false
        "The device or the client could not do it. The message says what is known.";
    ServiceTierUnavailable "service_tier_unavailable" [] false
        "The Mac does not start this kind of device with the service tier asked for. Nothing was started.";
    WatchingOff "watching_off" [] false
        "The Mac's owner turned live views off.";
    NothingKept "nothing_kept" [409] false
        "The device was booked with retention `none`: the hub and the Mac store and share nothing of it.";
    TooManyBuilds "too_many_builds" [] true
        "The Mac installs as many builds as it takes at once. Nothing was sent to the device.";
    BaselineSaveRefused "baseline_save_refused" [] false
        "The held device was not saved, for the reason the message gives. Nothing changed, and the hold goes on.";
    BaselineSaveFailed "baseline_save_failed" [] false
        "The hold ended and the save failed. Check the booking receipt for the reason. Ask the operator to check the requested version in the pool and confirm cleanup of the worker slot.";
    PreloadRefused "preload_refused" [] false
        "The build was refused before anything was installed. The hold has ended.";
    PreloadFailed "preload_failed" [] false
        "Installing the build did not succeed, and `installed` is `unknown`: look before you use the device. The hold has ended.";

    // Whether a build runs on a device.
    WrongTarget "wrong_target" [] false
        "The build is made for another kind of device: another platform, a simulator instead of a real device, or the reverse.";
    WrongAbi "wrong_abi" [] false
        "The device runs none of the ABIs the APK has native code for.";
    OsTooOld "os_too_old" [] false
        "The device's system version is older than the build needs.";
    ProfileRefused "profile_refused" [] false
        "The build's provisioning profile has expired, does not contain the lab phone, or cannot be read. Nothing was installed.";
    AppKept "app_kept" [] false
        "The app belongs to the lab phone. A hold does not replace or remove it.";

    // Installing and removing iOS runtimes and Android images.
    MacTooOld "mac_too_old" [] false
        "The Mac's Tether is too old for this. Nothing was sent to it.";
    ComponentBusy "component_busy" [409] true
        "Another installation or removal for the platform still runs on the Mac, or the hub has too many requests open.";
    ComponentInUse "component_in_use" [] true
        "Devices on the Mac still use the runtime or image.";
    ComponentNotOwned "component_not_owned" [] false
        "Tether did not install the runtime or image, or it changed since, so Tether leaves it alone.";
    ComponentUnknown "component_unknown" [400] false
        "There is no such iOS runtime or Android image for the Mac, or it is not written as a version.";
    ComponentInstalling "component_installing" [] true
        "A Mac installs the system the booking asks for. The booking waits for it.";
    InstallsOff "installs_off" [409] false
        "The hub or the Mac does not allow installing this runtime or image. `by` says which.";
    InstallFailed "install_failed" [] true
        "The installation of the runtime or image failed. The tool's output is on the Mac.";
    InstallTimeout "install_timeout" [] true
        "The installation did not finish within its time limit and was stopped.";
    InsufficientDisk "insufficient_disk" [] false
        "The Mac has too little free disk space for what was asked: a device to make, a runtime or image, a build, a recording or a copied file.";
    LicenceNotAccepted "licence_not_accepted" [] false
        "The Android image asks for a license that nobody accepted on the Mac.";
    ToolsMissing "tools_missing" [] false
        "Xcode or the Android SDK's command-line tools are missing on the Mac or do not answer.";
    RemoveFailed "remove_failed" [] true
        "The removal of the runtime or image failed. The tool's output is on the Mac.";
    ComponentStopped "component_stopped" [] true
        "The installation or removal was stopped on the Mac. A removal that had begun may still finish.";
    StateUnusable "state_unusable" [] false
        "The folder on the Mac for the records of installed runtimes and images cannot be used.";

    // What the client finds by itself.
    Usage "usage" [] false
        "The command or its settings are wrong. Nothing was sent.";
    LocalUseOff "local_use_off" [] false
        "The Mac lends its devices to a fleet and takes no local commands. Ask the hub for a device.";
    LocalPortInUse "local_port_in_use" [] false
        "Another program on this computer listens on the local port asked for. No rule was made.";
    HubUnreachable "hub_unreachable" [] true
        "The client could not connect to the hub. Nothing was sent.";
    ConnectionLost "connection_lost" [] false
        "The connection to the hub broke before its answer arrived. Look before you repeat a change.";
    NoSession "no_session" [] false
        "This machine holds no such device session.";
    SessionBusy "session_busy" [] true
        "Another action runs on the held device. Nothing was sent.";
    ConfirmationNeeded "confirmation_needed" [409] false
        "The request does more than it may do unasked: it fits more than one hold or token, or takes something away that the answer names. Nothing was done. Send `yes` to do it.";

    // What an administrator changes on the fleet page.
    ChangedMeanwhile "changed_meanwhile" [409] false
        "Somebody changed it since the caller read it. Nothing was saved. `current` has it as it is now.";
    LocalOnly "local_only" [403, 409] false
        "Only the hub's own computer can do this.";
    WebAdministrationOff "web_administration_off" [403] false
        "The hub's setting `web-administration` is off, so the fleet page changes nothing here.";

    // Why a request from the sign-in proxy is not signed in.
    ProxyExpired "expired" [403] false
        "The sign-in proxy's token has expired.";
    ProxyNotYetValid "not_yet_valid" [403] false
        "The sign-in proxy's token is not valid yet.";
    ProxyWrongIssuer "wrong_issuer" [403] false
        "The sign-in proxy's token has another issuer.";
    ProxyWrongAudience "wrong_audience" [403] false
        "The sign-in proxy's token is for another audience.";
    ProxyAlgorithm "algorithm" [403] false
        "The sign-in proxy's token is signed in a way the hub does not take.";
    ProxyUnknownKey "unknown_key" [403] false
        "The sign-in proxy's token is signed with a key the hub does not know.";
    ProxyBadSignature "bad_signature" [403] false
        "The signature of the sign-in proxy's token is wrong.";
    ProxyKeysUnavailable "keys_unavailable" [403] true
        "The hub could not fetch the sign-in proxy's keys.";
    ProxyMalformed "malformed" [403] false
        "The sign-in proxy's token cannot be read.";
    ProxyNotInvited "not_invited" [403] false
        "The person behind the sign-in proxy has no invitation.";
    ProxyNeedsLink "needs_link" [403] false
        "The person has an account. They sign in once and link it.";
    ProxyRemoved "removed" [403] false
        "The person was removed from the fleet.";
    ProxyNotSetUp "not_set_up" [403] false
        "The fleet has no administrator yet.";
    ProxyEmailNotVerified "email_not_verified" [403] false
        "The sign-in proxy does not say that the person's email address is verified.";
}

impl Code {
    /// The code of a refusal that has nothing more exact to say than its status.
    pub const fn for_status(status: u16) -> Self {
        match status {
            401 => Self::NotSignedIn,
            403 => Self::Forbidden,
            404 => Self::NotFound,
            405 => Self::MethodNotAllowed,
            408 => Self::RequestTimeout,
            409 => Self::Conflict,
            410 => Self::Gone,
            413 => Self::TooLarge,
            415 => Self::UnsupportedMediaType,
            421 => Self::WrongHost,
            425 => Self::TooEarly,
            426 => Self::UpgradeRequired,
            429 => Self::TooManyRequests,
            502 => Self::BadGateway,
            503 => Self::Unavailable,
            504 => Self::GatewayTimeout,
            507 => Self::StorageFull,
            400..=499 => Self::BadRequest,
            _ => Self::Internal,
        }
    }

    /// Whether the hub cannot say if the request was carried out. The answer then has
    /// `outcome: "unknown"`.
    pub const fn outcome_unknown(self) -> bool {
        matches!(self, Self::OutcomeUnknown)
    }

    /// Whether the hub decided about a new claim, before a Mac heard of it. The hub's operator
    /// may have written the sentence, so a client shows the sentence itself.
    pub const fn decides_claim(self) -> bool {
        matches!(
            self,
            Self::AdmissionRefused
                | Self::AdmissionUnavailable
                | Self::HubBusy
                | Self::HubStopping
                | Self::HolderLimit
                | Self::MacNotForAgents
                | Self::WaitTooLong
                | Self::UnknownModel
                | Self::AmbiguousModel
                | Self::SystemNotInstalled
                | Self::InstallsOff
        )
    }

    /// The code of a word the event history keeps for a refused booking. The history's own
    /// words stay as they were stored.
    pub fn of_history(word: &str) -> Option<Self> {
        HISTORY
            .iter()
            .find(|(stored, _)| *stored == word)
            .map(|&(_, code)| code)
    }
}

/// The history's words for a refused booking, and the code the caller got.
/// `invalid-length` and `not-allowed` stand for more than one code; the plainest is listed.
pub const HISTORY: &[(&str, Code)] = &[
    ("not-allowed", Code::TokenRevoked),
    ("changed", Code::Changed),
    ("invalid-length", Code::InvalidLength),
    ("stale-id", Code::StaleId),
    ("stale-run", Code::StaleRun),
    ("run-closed", Code::RunClosed),
    ("hub-unavailable", Code::HubUnavailable),
    ("no-such-device", Code::StaleRevision),
    ("limit-reached", Code::LimitReached),
    ("host-offline", Code::HostOffline),
    ("platform-unavailable", Code::PlatformUnavailable),
    ("admission-denied", Code::AdmissionRefused),
    ("holder-limit", Code::HolderLimit),
    ("mac-not-for-agents", Code::MacNotForAgents),
    ("requirements", Code::Requirements),
    ("unreported", Code::Unreported),
    ("unknown-model", Code::UnknownModel),
    ("ambiguous-model", Code::AmbiguousModel),
    ("system-not-installed", Code::SystemNotInstalled),
];

/// What the Mac answers when the device has no way to take one kind of input, with the kind's
/// name. The Mac says so only when nothing was sent.
pub const INPUT_PATHS: &[(&str, &str)] = &[
    (
        "touch",
        "Touch input is not available on this device now. Nothing was sent.",
    ),
    (
        "multi-touch",
        "Multi-touch input is not available on this device now. Nothing was sent.",
    ),
    (
        "keyboard",
        "Keyboard input is not available on this device now. Nothing was sent.",
    ),
];

/// The kind of input that `sentence`, one of [`INPUT_PATHS`], says is missing.
pub fn input_path(sentence: &str) -> Option<&'static str> {
    INPUT_PATHS
        .iter()
        .find(|(_, known)| *known == sentence)
        .map(|&(path, _)| path)
}

impl Code {
    /// The code of one of the fixed sentences a hub or a Mac answers a device request with. The
    /// device connection carries only the sentence, so that an older client still reads it.
    pub fn of_sentence(sentence: &str) -> Option<Self> {
        use crate::agent;
        use crate::capacity::StartLimit;
        Some(match sentence {
            agent::RESERVED => Self::DeviceBusy,
            agent::QUEUE_EXPIRED => Self::QueueExpired,
            agent::QUEUE_FULL => Self::QueueFull,
            agent::ACCOUNT_FULL => Self::AccountFull,
            agent::INSTALL_DECLINED | agent::APP_CONTROL_DECLINED | agent::RESTART_DECLINED => {
                Self::Declined
            }
            agent::guest::DECLINED => Self::Declined,
            agent::guest::NEEDS_APPROVAL
            | agent::guest::NOBODY_AT_A_WORKER
            | agent::guest::UNANSWERED => Self::NobodyHere,
            agent::INSTALL_NEEDS_APPROVAL
            | agent::INSTALL_NOT_ALLOWED
            | agent::APP_CONTROL_NOBODY
            | agent::APP_REMOVAL_NOBODY
            | agent::APP_CONTROL_NOT_ALLOWED
            | agent::RESTART_NEEDS_APPROVAL
            | agent::RESTART_UNANSWERED => Self::NobodyHere,
            agent::APP_CONTROL_HOLD_ENDED => Self::HoldEnded,
            agent::DEVICE_STOPPED => Self::DeviceStopped,
            // The Mac had no room and restarted nothing.
            agent::RESTART_NO_TURN => Self::HostPressure,
            agent::build::TOO_MANY_BUILDS => Self::TooManyBuilds,
            agent::INSUFFICIENT_DISK => Self::InsufficientDisk,
            agent::SERVICE_TIER_UNAVAILABLE => Self::ServiceTierUnavailable,
            agent::WATCHING_OFF => Self::WatchingOff,
            agent::NOTHING_KEPT => Self::NothingKept,
            agent::BUILD_FOR_DEVICES
            | agent::BUILD_FOR_SIMULATORS
            | agent::BUILD_FOR_OTHER_PLATFORM => Self::WrongTarget,
            agent::PROFILE_EXPIRED | agent::PROFILE_WITHOUT_PHONE | agent::PROFILE_UNREADABLE => {
                Self::ProfileRefused
            }
            agent::APP_KEPT_ON_PHONE => Self::AppKept,
            agent::LAB_BUILDS_UNSUPPORTED => Self::MacTooOld,
            // A hub adds a line about its launch defaults to it.
            _ if sentence.lines().next() == Some(agent::COMMAND_STOPPED) => Self::OutcomeUnknown,
            _ if sentence.starts_with(agent::ABI_REFUSED) => Self::WrongAbi,
            _ if sentence.starts_with(agent::OS_REFUSED) => Self::OsTooOld,
            _ if StartLimit::from_sentence(sentence).is_some() => {
                return StartLimit::from_sentence(sentence).map(StartLimit::code);
            }
            _ if input_path(sentence).is_some() => Self::InputUnavailable,
            _ if sentence.starts_with(agent::SAVE_REFUSED) => Self::BaselineSaveRefused,
            _ => return None,
        })
    }
}

/// Why a hub refused, as a client reads it: the code, whether the same request can work later,
/// and what else the hub said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    word: String,
    pub retryable: bool,
    pub retry_after: Option<u64>,
    /// The version `client_too_old` asks for.
    pub required_version: Option<String>,
    /// Whether the hub named the code. False for one made from the status alone, as an older hub
    /// or a proxy leaves it.
    pub named: bool,
}

/// The longest decision a client shows, in characters. An operator's sentence fits.
const MAX_DECISION: usize = 500;

/// The longest wait a client repeats, a day.
const MAX_RETRY_AFTER: u64 = 86_400;

impl From<Code> for Refusal {
    fn from(code: Code) -> Self {
        Self {
            word: code.word().into(),
            retryable: code.retryable(),
            retry_after: None,
            required_version: None,
            named: false,
        }
    }
}

impl Refusal {
    /// Reads the body of a refused request. What is not in the form the hub sends counts as
    /// absent: a proxy in between may have written anything.
    pub fn read(status: u16, body: &[u8]) -> Self {
        let value: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
        let word = value["code"].as_str().filter(|word| well_formed(word));
        let (Some(word), Some(retryable)) = (word, value["retryable"].as_bool()) else {
            return Code::for_status(status).into();
        };
        Self {
            word: word.into(),
            retryable,
            retry_after: value["retryAfterSeconds"]
                .as_u64()
                .filter(|&seconds| seconds <= MAX_RETRY_AFTER),
            required_version: value["requiredVersion"]
                .as_str()
                .filter(|version| crate::client::release(version).is_some())
                .map(str::to_owned),
            named: true,
        }
    }

    pub fn word(&self) -> &str {
        &self.word
    }

    /// The hub's own sentence, when it says what the hub decided about a new claim
    /// ([`Code::decides_claim`]): at most 500 characters and no control characters.
    pub fn decision(&self, sentence: &str) -> Option<String> {
        if !self.named || !self.code().is_some_and(Code::decides_claim) {
            return None;
        }
        let sentence: String = sentence
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_DECISION)
            .collect();
        (!sentence.is_empty()).then_some(sentence)
    }

    /// The code, or None for one of a later version.
    pub fn code(&self) -> Option<Code> {
        Code::parse(&self.word)
    }
}

/// Whether `word` has the form of a code, known or not. A client shows no other text from a hub
/// as a code.
pub fn well_formed(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= MAX_CODE
        && word.starts_with(|c: char| c.is_ascii_lowercase())
        && !word.ends_with('_')
        && !word.contains("__")
        && word
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_code_has_one_well_formed_word_and_a_line_for_the_guide() {
        let mut words = HashSet::new();
        for &code in Code::ALL {
            assert!(well_formed(code.word()), "{}", code.word());
            assert!(words.insert(code.word()), "{} twice", code.word());
            assert_eq!(Code::parse(code.word()), Some(code));
            assert!(code.meaning().ends_with('.'), "{}", code.word());
            // The guide prints the line in a table.
            assert!(!code.meaning().contains(['|', '\n']), "{}", code.word());
            assert!(code.statuses().iter().all(|s| (400..600).contains(s)));
        }
        assert_eq!(Code::parse("a_later_word"), None);
        for word in ["", "Held", "a b", "_a", "a_", "a__b", "9a", "a-b"] {
            assert!(!well_formed(word), "{word:?}");
        }
        assert!(!well_formed(&"a".repeat(MAX_CODE + 1)));
    }

    #[test]
    fn a_status_without_a_named_reason_still_has_a_code() {
        for status in 400..600 {
            let code = Code::for_status(status);
            let own = code.statuses().contains(&status);
            // A status the table does not list falls back to the class it belongs to.
            assert!(
                own || matches!(code, Code::BadRequest | Code::Internal),
                "{status}"
            );
        }
        assert_eq!(Code::for_status(400), Code::BadRequest);
        assert_eq!(Code::for_status(418), Code::BadRequest);
        assert_eq!(Code::for_status(500), Code::Internal);
        assert_eq!(Code::for_status(503), Code::Unavailable);
    }

    #[test]
    fn what_may_have_been_done_is_never_worth_a_repeat() {
        for code in [
            Code::OutcomeUnknown,
            Code::Internal,
            Code::BadGateway,
            Code::GatewayTimeout,
            Code::Unavailable,
            Code::PreloadFailed,
            Code::Interrupted,
            Code::ConnectionLost,
            Code::ActionFailed,
        ] {
            assert!(!code.retryable(), "{}", code.word());
        }
        assert!(Code::OutcomeUnknown.outcome_unknown());
        assert!(!Code::HubBusy.outcome_unknown());
    }

    #[test]
    fn a_client_reads_a_code_only_in_the_form_the_hub_sends() {
        let read = |status, body: &str| Refusal::read(status, body.as_bytes());
        let full = read(
            503,
            r#"{"error":"x","code":"hub_busy","retryable":true,"retryAfterSeconds":2}"#,
        );
        assert_eq!(full.code(), Some(Code::HubBusy));
        assert!(full.named && full.retryable && full.retry_after == Some(2));
        // A code of a later hub is kept, and its own word on repeating counts.
        let later = read(409, r#"{"code":"a_later_word","retryable":true}"#);
        assert_eq!((later.word(), later.code()), ("a_later_word", None));
        assert!(later.retryable);
        for body in [
            "",
            "<html>",
            r#"{"error":"x"}"#,
            r#"{"code":"hub_busy"}"#,
            r#"{"code":"Not a word","retryable":true}"#,
        ] {
            let old = read(503, body);
            assert_eq!(old.code(), Some(Code::Unavailable), "{body}");
            assert!(!old.named && !old.retryable, "{body}");
        }
        let old = read(
            426,
            r#"{"code":"client_too_old","retryable":false,"requiredVersion":"1.2.0"}"#,
        );
        assert_eq!(old.required_version.as_deref(), Some("1.2.0"));
        let bad = read(
            426,
            r#"{"code":"client_too_old","retryable":false,"requiredVersion":"a b"}"#,
        );
        assert_eq!(bad.required_version, None);
    }

    #[test]
    fn a_hubs_decision_about_a_claim_is_shown_in_its_own_words() {
        let refused = |code: &str| {
            Refusal::read(
                403,
                format!(r#"{{"code":"{code}","retryable":false}}"#).as_bytes(),
            )
        };
        assert_eq!(
            refused("admission_refused").decision("Ask in /help\u{1b}[2J first."),
            Some("Ask in /help[2J first.".into())
        );
        let long = "é".repeat(600);
        let shown = refused("holder_limit").decision(&long).unwrap();
        assert_eq!(shown.chars().count(), MAX_DECISION);
        assert_eq!(refused("admission_refused").decision("\n"), None);
        assert_eq!(refused("token_revoked").decision("Any."), None);
        // Without a code from the hub, a proxy may have written the sentence.
        assert_eq!(Refusal::from(Code::HubBusy).decision("Any."), None);
    }

    #[test]
    fn the_fixed_sentences_of_a_device_connection_have_codes() {
        for (path, sentence) in INPUT_PATHS {
            assert_eq!(input_path(sentence), Some(*path));
            assert_eq!(Code::of_sentence(sentence), Some(Code::InputUnavailable));
            // Anything around the sentence means that something else happened first.
            assert_eq!(Code::of_sentence(&format!("Tapped. {sentence}")), None);
        }
        assert_eq!(
            Code::of_sentence(crate::agent::QUEUE_EXPIRED),
            Some(Code::QueueExpired)
        );
        assert_eq!(
            Code::of_sentence(crate::agent::build::TOO_MANY_BUILDS),
            Some(Code::TooManyBuilds)
        );
        assert_eq!(
            Code::of_sentence(crate::agent::SERVICE_TIER_UNAVAILABLE),
            Some(Code::ServiceTierUnavailable)
        );
        assert_eq!(
            Code::of_sentence(crate::agent::WATCHING_OFF),
            Some(Code::WatchingOff)
        );
        assert_eq!(
            Code::of_sentence(crate::agent::NOTHING_KEPT),
            Some(Code::NothingKept)
        );
        assert_eq!(
            Code::of_sentence(crate::agent::INSUFFICIENT_DISK),
            Some(Code::InsufficientDisk)
        );
        for refused in [
            crate::agent::SAVE_NOT_OFFERED,
            crate::agent::SAVE_POOL,
            crate::agent::SAVE_NAME,
            crate::agent::SAVE_NAME_TAKEN,
            crate::agent::SAVE_DEVICE_OFF,
            crate::agent::SAVE_COMMANDS,
            crate::agent::SAVE_NETWORK,
            crate::agent::SAVE_LAUNCH_DEFAULTS,
            crate::agent::SAVE_PASTEBOARD,
            crate::agent::SAVE_NOT_RECORDED,
        ] {
            assert_eq!(
                Code::of_sentence(refused),
                Some(Code::BaselineSaveRefused),
                "{refused}"
            );
        }
        assert_eq!(
            Code::of_sentence(crate::agent::COMMAND_STOPPED),
            Some(Code::OutcomeUnknown)
        );
        assert_eq!(
            Code::of_sentence(crate::agent::guest::DECLINED),
            Some(Code::Declined)
        );
        assert_eq!(
            Code::of_sentence(crate::agent::guest::NEEDS_APPROVAL),
            Some(Code::NobodyHere)
        );
        assert_eq!(
            Code::of_sentence(crate::agent::guest::NOBODY_AT_A_WORKER),
            Some(Code::NobodyHere)
        );
        assert_eq!(Code::of_sentence("Something else."), None);
    }

    #[test]
    fn the_words_the_history_keeps_have_codes() {
        for (word, code) in HISTORY {
            assert_eq!(Code::of_history(word), Some(*code));
        }
        assert_eq!(Code::of_history("something-else"), None);
    }
}
