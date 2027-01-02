use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::net::{IpAddr, Ipv6Addr};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::pbkdf2::{self, PBKDF2_HMAC_SHA512};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::fleet::{Shared, now};
use crate::secrets;
use crate::store::{Fleet, HostRecord, StateDir, slug};

pub(crate) mod administrator;
pub(crate) mod cli_logins;
pub(crate) mod email_change;
pub(crate) mod few;
mod guessable;
mod logo;
pub(crate) mod open_owner;
mod picture;
pub(crate) mod sign_in_proxy;
mod uses;
pub use logo::Logo;
pub use picture::Picture;
pub(crate) use uses::TokenUses;

pub const LIFETIME: Duration = Duration::from_secs(7 * 86400);
const RESET: i64 = 2 * 3600;
const WORK: NonZeroU32 = NonZeroU32::new(220_000).unwrap();
const BLOCK: i64 = 15 * 60;
/// Failed sign-ins for one account from one address before each further try has to wait.
const FREE_ATTEMPTS: u32 = 5;
/// Failed sign-ins for one account from one IPv6 /48 before each further try has to wait. Whoever
/// holds a /48 can use any of its 65,536 /64 networks, so the /48 is counted as well: enough for
/// a few people there who mistype, and no more guesses however many /64s one of them goes through.
const SITE_FREE_ATTEMPTS: u32 = 20;
/// Accounts and addresses whose recent attempts the hub remembers in full. Each record takes
/// under 200 bytes, so the table stays under a megabyte.
const REMEMBERED: usize = 4096;
/// How many of those one address may have. An address that tries more accounts pushes out its
/// own records, never another address's, so it cannot fill the table for everyone.
const REMEMBERED_PER_ADDRESS: usize = 64;
/// Records pushed out of the table that the hub still keeps, for all addresses together: a map of
/// under 9 MB when full. A record waits only after five failed password checks, and each further
/// failure buys at most a 15-minute wait, after 30 seconds, then one, two, four and eight minutes;
/// a record that waits 15 minutes is forgotten when the wait ends. Keeping this many waiting at
/// once takes some 800 checks a second, where the hub runs eight at a time.
const FORGOTTEN: usize = 200_000;
/// How often, in seconds, the hub drops kept records whose time has passed.
const FORGOTTEN_SWEEP: i64 = 60;
/// Password hashes that run at once for people who are not signed in yet. Each takes a blocking
/// thread and a core for a fraction of a second, and little memory.
const STRANGER_WORK: usize = 4;
/// How many of those are kept for addresses with no failed sign-in on record, so that addresses
/// that keep failing cannot take every turn from members who type their password right.
const CLEAN_WORK: usize = 1;
/// Addresses, each an IPv4 address or an IPv6 /48, whose failed sign-ins the hub keeps on record
/// to tell them from the rest: a map of under 5 MB when full. While it is full, the hub cannot
/// tell, and gives an address it has no room for no turn kept for the rest.
const FAILING: usize = 65_536;
/// How many of those one address, or one IPv6 /48, may take, so that it never takes them all.
const ADDRESS_WORK: usize = 2;
/// How many addresses the log names for sending forwarding headers without being a trusted proxy.
const UNLISTED_WARNINGS: usize = 4;
/// Account changes by signed-in members that run at once. Kept apart from sign-ins, so that
/// strangers sending wrong passwords cannot hold up password changes, invitations or roles.
const MEMBER_WORK: usize = 4;
/// How many of those one member may take. The rest of that member's changes wait in a queue of
/// their own, so that however many one member sends, another member's change waits behind one
/// change of each member who is asking, not behind all of them.
const ONE_MEMBER_WORK: usize = 1;
/// How many of one member's changes may wait in that queue. Any more are refused at once, rather
/// than each held for [`WORK_WAIT`] before being refused, so that a member who sends far more
/// changes than the hub makes keeps only a few of their requests waiting.
const ONE_MEMBER_WAITING: usize = 4;
/// How long a request waits for its turn before the hub answers 429. A hash takes a fraction of a
/// second, so this lets a queue of a few dozen requests through.
const WORK_WAIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    Developer,
    Qa,
    Viewer,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Team {
    people: Vec<Person>,
    links: Vec<Link>,
    workspace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    logo: Option<Logo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    disconnect_grace: Option<u64>,
    #[serde(default)]
    devices: BTreeMap<String, Display>,
    #[serde(default, skip_serializing_if = "sign_in_proxy::Removed::is_empty")]
    removed_sign_ins: sign_in_proxy::Removed,
    /// New addresses nobody has confirmed yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    email_changes: Vec<email_change::EmailChange>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Display {
    name: String,
    hidden: bool,
    #[serde(default)]
    form_factor: FormFactor,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormFactor {
    #[default]
    Auto,
    Phone,
    Tablet,
    Foldable,
    Watch,
    Tv,
    Headset,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Person {
    id: String,
    key: String,
    name: String,
    email: String,
    role: Role,
    joined: i64,
    password: Password,
    tokens: Vec<Token>,
    #[serde(default)]
    favorites: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    device_views: Vec<DeviceView>,
    /// New on each opt-in. A previous draft can never resume after disabling capture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    manual_capture: Option<String>,
    /// The identities a sign-in proxy vouches for that reach this account.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sign_in_proxy: Vec<sign_in_proxy::ProxyIdentity>,
    /// The addresses the account had before, as [`sign_in_proxy::email_hash`] keeps them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    former_emails: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    picture: Option<Picture>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DeviceView {
    id: String,
    name: String,
    filters: DeviceFilters,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceFilters {
    words: String,
    version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    factor: Option<FormFactor>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    favorites: bool,
    #[serde(default)]
    availability: String,
    #[serde(default)]
    group: String,
}

impl DeviceFilters {
    fn checked(mut self) -> Result<Self, Error> {
        if self.factor == Some(FormFactor::Auto)
            || !matches!(self.group.as_str(), "" | "form" | "mac")
            || !matches!(
                self.availability.as_str(),
                "" | "free" | "mine" | "held" | "off"
            )
            || [&self.words, &self.version]
                .iter()
                .any(|text| text.chars().count() > 160 || text.chars().any(char::is_control))
        {
            return Err(Error::Invalid(
                "Check the device filters. Search and system version can each contain up to 160 characters.",
            ));
        }
        self.words = self.words.trim().to_owned();
        self.version = self.version.trim().to_owned();
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Token {
    id: String,
    name: String,
    created: Option<i64>,
    hash: String,
    host: Option<String>,
    write: bool,
    #[serde(default)]
    devices: bool,
    expires: Option<i64>,
}

/// See [`Team::token_status`].
pub(crate) struct TokenStatus<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub write: bool,
    pub devices: bool,
    pub expires: Option<i64>,
}

/// What a token for the operational history (`/api/operations/`: events, bookings and usage)
/// stores in front of its hash. The scope lives in the hash itself rather than in a field of its
/// own, so that a hub from before the scope, which would ignore such a field and take the token
/// for a read-only library token, never matches the hash and refuses the token, and so that the
/// scope survives that hub rewriting `hub.json`.
const OPERATIONS_HASH: &str = "operations:";

impl Token {
    /// Whether the token reads the operational history, and nothing else. Only an
    /// administrator's token can, and only while its owner is one.
    fn operations(&self) -> bool {
        self.hash.starts_with(OPERATIONS_HASH)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Link {
    hash: String,
    #[serde(default)]
    issuer: Option<String>,
    email: String,
    role: Role,
    reset: Option<String>,
    expires: i64,
}

impl Link {
    fn management_id(&self) -> String {
        let kind = if self.reset.is_some() {
            "reset"
        } else {
            "invitation"
        };
        secrets::hash(&format!("tether-hub {kind} {}", self.hash))
    }

    fn valid(&self, team: &Team, time: i64) -> bool {
        self.expires > time
            && self.reset.as_ref().is_none_or(|id| {
                team.people.iter().any(|person| {
                    person.id == *id && person.role == self.role && person.email == self.email
                })
            })
            && self.issuer.as_ref().is_none_or(|id| {
                team.people
                    .iter()
                    .any(|person| person.id == *id && person.role == Role::Admin)
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Password {
    salt: String,
    digest: String,
    iterations: NonZeroU32,
}

impl Password {
    fn new(text: &str) -> Result<Self, Error> {
        check_password(text)?;
        Ok(Self::derive(text))
    }

    /// A hash of `text` with [`WORK`] iterations, whatever `text` is.
    fn derive(text: &str) -> Self {
        let salt = secrets::random_secret();
        let mut bytes = [0; 64];
        pbkdf2::derive(
            PBKDF2_HMAC_SHA512,
            WORK,
            salt.as_bytes(),
            text.as_bytes(),
            &mut bytes,
        );
        Self {
            salt,
            digest: URL_SAFE_NO_PAD.encode(bytes),
            iterations: WORK,
        }
    }

    /// Does the work of checking `text` against a password for an account that does not exist,
    /// whatever `text` is, so that a wrong sign-in takes as long whether or not the account
    /// exists.
    fn check_nothing(text: &str) {
        Self::waste(WORK, text);
    }

    fn waste(iterations: NonZeroU32, text: &str) {
        let mut bytes = [0; 64];
        pbkdf2::derive(
            PBKDF2_HMAC_SHA512,
            iterations,
            b"tether-hub: no such account",
            text.as_bytes(),
            &mut bytes,
        );
    }

    /// Whether `text` is this password. One stored with fewer iterations than [`WORK`], before
    /// the hub asked for as many, is checked with the rest done on top, so that a wrong password
    /// takes as long as for an account that does not exist. A sign-in that works stores it again
    /// with [`WORK`] (see [`Password::upgrade`]).
    fn matches(&self, text: &str) -> bool {
        if self.is_none() {
            Self::check_nothing(text);
            return false;
        }
        if let Some(rest) = WORK
            .get()
            .checked_sub(self.iterations.get())
            .and_then(NonZeroU32::new)
        {
            Self::waste(rest, text);
        }
        URL_SAFE_NO_PAD.decode(&self.digest).is_ok_and(|digest| {
            pbkdf2::verify(
                PBKDF2_HMAC_SHA512,
                self.iterations,
                self.salt.as_bytes(),
                text.as_bytes(),
                &digest,
            )
            .is_ok()
        })
    }

    /// After `text` was found to be the password of the person with `key`, stores it again with
    /// [`WORK`] iterations if it was stored with another count, unless it changed meanwhile. A
    /// sign-in still works when this cannot be saved; the next one tries again.
    fn upgrade(&self, state: &StateDir, key: &str, text: &str) {
        if self.iterations == WORK {
            return;
        }
        let stronger = Self::derive(text);
        let saved = state.update(|fleet| {
            if let Some(person) = fleet
                .team
                .people
                .iter_mut()
                .find(|person| person.key == key && person.password == *self)
            {
                person.password = stronger;
            }
            Ok::<_, io::Error>(())
        });
        if let Err(error) = saved {
            crate::log_warn(&format!(
                "could not store a password with more work: {error}"
            ));
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("Sign in to your fleet account to continue.")]
    SignedOut,
    #[error("Only a fleet administrator can do that.")]
    Forbidden,
    /// Refused for the person's role, with what the role may do instead.
    #[error("{0}")]
    Refused(&'static str),
    #[error("This fleet already has an administrator.")]
    Initialized,
    #[error("The email or password is incorrect.")]
    Credentials,
    #[error("Too many attempts. Try again later.")]
    Busy(u32),
    #[error("This link is invalid or has expired. Ask your administrator for a new one.")]
    Expired,
    /// The cause goes to the hub's log only: it names files on the hub machine.
    #[error("{}", not_saved(.0))]
    Store(#[from] io::Error),
}

/// Why a person with `role` may not create a token of this kind, or None when they may.
/// Viewers create tokens that view the fleet; developers and QA also ones that write builds or
/// control virtual devices; administrators also ones that connect a Mac. A token that controls
/// virtual devices does nothing else.
fn token_refusal(role: Role, host: bool, write: bool, devices: bool) -> Option<&'static str> {
    Some(match role {
        _ if devices && (host || write) => {
            "A token that controls virtual devices cannot also write builds or connect a Mac. Create a separate token for each."
        }
        Role::Viewer if devices => {
            "Viewers can create only tokens that view the fleet. Administrators, developers and QA can create tokens that control virtual devices."
        }
        Role::Viewer if host => {
            "Viewers can create only tokens that view the fleet. Only administrators can create tokens that connect a Mac."
        }
        Role::Viewer if write => {
            "Viewers can create only tokens that view the fleet. Administrators, developers and QA can create tokens that write builds."
        }
        Role::Developer | Role::Qa if host => {
            "Developers and QA can create tokens that view the fleet, write builds or control virtual devices. Only administrators can create tokens that connect a Mac."
        }
        _ => return None,
    })
}

/// What a new token may do. Without any of these it reads the fleet and the build library.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Scope {
    /// Connects a Mac.
    pub host: bool,
    /// Writes builds.
    pub write: bool,
    /// Controls virtual devices.
    pub devices: bool,
    /// Reads the operational history.
    pub operations: bool,
}

impl Scope {
    /// What a token of the kind called `kind` in the API may do; none for one a person cannot
    /// name there.
    pub(crate) fn of_kind(kind: &str) -> Option<Self> {
        let none = Self::default();
        Some(match kind {
            "view" => none,
            "build" => Self {
                write: true,
                ..none
            },
            "device" => Self {
                devices: true,
                ..none
            },
            _ => return None,
        })
    }
}

/// Makes a token of `person`, with the checks of their role and the limits every token has.
/// Returns its id and its secret, of which only the hash is kept.
fn add_token(
    person: &mut Person,
    hosts: &mut Vec<HostRecord>,
    name: &str,
    days: Option<u32>,
    scope: Scope,
) -> Result<(String, String), Error> {
    let Scope {
        host,
        write,
        devices,
        operations,
    } = scope;
    if let Some(refusal) = token_refusal(person.role, host, write, devices) {
        return Err(Error::Refused(refusal));
    }
    if let Some(refusal) = crate::operations::token_refusal(
        person.role == Role::Admin,
        operations,
        host || write || devices,
    ) {
        return Err(Error::Refused(refusal));
    }
    if days.is_some_and(|days| !(1..=365).contains(&days)) {
        return Err(Error::Invalid(
            "Choose a lifetime of 1 to 365 days, or no expiration.",
        ));
    }
    let name = label(name)?;
    if person.tokens.len() >= 100 {
        return Err(Error::Invalid("Revoke an old token before adding another."));
    }
    let secret = if host {
        secrets::host_token()
    } else {
        format!("thub_api_{}", secrets::random_secret())
    };
    let hash = if operations {
        format!("{OPERATIONS_HASH}{}", secrets::hash(&secret))
    } else {
        secrets::hash(&secret)
    };
    let host_id = if host {
        let id = slug(&name).ok_or(Error::Invalid(
            "Use a Mac name with at least one letter or digit.",
        ))?;
        if hosts.iter().any(|record| record.id == id) {
            return Err(Error::Invalid("That Mac name is already taken."));
        }
        hosts.push(HostRecord {
            device_tags: Default::default(),
            drain_agents: false,
            id: id.clone(),
            name: name.clone(),
            token_hash: hash.clone(),
            created_at: now(),
        });
        Some(id)
    } else {
        None
    };
    let created = now();
    let id = identifier();
    person.tokens.push(Token {
        name,
        created: Some(created),
        id: id.clone(),
        hash,
        host: host_id,
        write: !host && write,
        devices,
        expires: days.map(|days| created + i64::from(days) * 86400),
    });
    Ok((id, secret))
}

/// What a person is told when the hub could not save their change.
fn not_saved(cause: &io::Error) -> &'static str {
    match cause.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            "The hub's disk is full; free some space on it and try again."
        }
        _ => "The hub could not save the account change.",
    }
}

/// Where a request comes from, for the limits the hub keeps per address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Client {
    /// An IPv4 address, or the /64 network of an IPv6 address: a site is usually given a whole
    /// /64, so any address in it is the same client.
    Network(IpAddr),
    /// The /48 network that an IPv6 client's /64 is in, counted as well: a site is often given a
    /// whole /48, and moving to another of its /64 networks must not start every count again.
    Site(Ipv6Addr),
    /// A trusted proxy passed the request on without saying whose it is. Such requests cannot be
    /// told apart, so no limit per address applies to them, only the limits per account.
    Unknown,
}

impl Client {
    /// The client whose turns this one shares: its IPv6 /48, or itself.
    fn queue(self) -> Self {
        self.site().unwrap_or(self)
    }

    /// The /48 network of an IPv6 client.
    fn site(self) -> Option<Self> {
        match self {
            Self::Network(IpAddr::V6(network)) => Some(Self::Site(Ipv6Addr::from_bits(
                network.to_bits() & (u128::MAX << 80),
            ))),
            _ => None,
        }
    }

    /// Every client whose counts an attempt from `self` adds to: itself, and its /48.
    fn counted(self) -> impl Iterator<Item = Self> {
        std::iter::once(self).chain(self.site())
    }

    /// Failed sign-ins for one account from this client before each further try has to wait.
    fn free_attempts(self) -> u32 {
        match self {
            Self::Site(_) => SITE_FREE_ATTEMPTS,
            _ => FREE_ATTEMPTS,
        }
    }
}

impl From<IpAddr> for Client {
    fn from(address: IpAddr) -> Self {
        Self::Network(match address.to_canonical() {
            IpAddr::V6(address) => {
                IpAddr::V6(Ipv6Addr::from_bits(address.to_bits() & (u128::MAX << 64)))
            }
            address => address,
        })
    }
}

/// Limits on sign-ins and other account requests: how much password work runs at once, and how
/// often one address may try one account.
pub struct SignIns {
    /// The turns any address may have: [`STRANGER_WORK`] less [`CLEAN_WORK`].
    strangers: Arc<Semaphore>,
    /// The turns kept for addresses with no failed sign-in on record.
    clean: Arc<Semaphore>,
    members: Arc<Semaphore>,
    /// The queues of members with a change waiting or running, by the member's key.
    member_queues: Mutex<HashMap<String, MemberQueue>>,
    addresses: Mutex<HashMap<Client, Arc<Semaphore>>>,
    attempts: Mutex<Table>,
    /// Command lines that wait for a member's yes.
    pub(crate) cli_logins: cli_logins::CliLogins,
    /// Requests for another address, by the member who asks.
    email_changes: few::Few,
    warned: AtomicBool,
    /// The addresses [`SignIns::warn_unlisted_proxy`] has named in the log.
    unlisted: Mutex<Vec<IpAddr>>,
}

/// A request's turn at the hub's account work; dropping it ends the turn.
pub struct Turn {
    /// The member's place in their own queue, held while the change waits and while it runs.
    _place: Option<OwnedSemaphorePermit>,
    /// The turn among the requests of the same address, or of the same member.
    _address: Option<OwnedSemaphorePermit>,
    _work: OwnedSemaphorePermit,
}

/// One member's queue of account changes.
#[derive(Clone)]
struct MemberQueue {
    /// Places for the change that runs and those that wait: [`ONE_MEMBER_WORK`] and
    /// [`ONE_MEMBER_WAITING`].
    places: Arc<Semaphore>,
    turns: Arc<Semaphore>,
}

/// A client and the SHA-256 of an email address it tried.
type Key = (Client, String);

#[derive(Default)]
struct Attempts {
    expires: i64,
    retry: i64,
    count: u32,
    /// When the last attempt was, in the order of all attempts.
    serial: u64,
}

impl Attempts {
    /// Whether each further failure of this record makes the next try wait.
    fn waits(&self, client: Client) -> bool {
        self.count >= client.free_attempts()
    }
}

struct Table {
    records: HashMap<Key, Attempts>,
    forgotten: Forgotten,
    failing: Failing,
    serial: u64,
}

/// The addresses, each an IPv4 address or an IPv6 /48, with a failed sign-in in the last
/// [`BLOCK`] seconds, and until when. Counted when an attempt is. A sign-in that works takes its
/// address off again only when every failure from there was at that same account: someone who
/// mistyped their own password, not someone who signs in to an account of their own between
/// guesses at other people's. At [`FAILING`] addresses, those whose time has passed make room;
/// when none has, an address the hub has no room for counts as failing until the first time passes.
struct Failing {
    until: HashMap<Client, Mark>,
    capacity: usize,
    swept: i64,
    full_until: i64,
}

/// Until when an address counts as failing, and the hash of the one account its failures were
/// at, while they were all at one.
struct Mark {
    until: i64,
    account: Option<String>,
}

/// What the hub still knows of records it pushed out of its table: their failures, their waits
/// and when they expire, each under a keyed hash of its address and account. A record that comes
/// back starts from what was kept, so pushing one's own records out by trying other accounts buys
/// no more tries, and no earlier one.
///
/// A record that still waits is never dropped. At [`FORGOTTEN`] records, the ones that no longer
/// wait go first; when every record kept still waits, there is no room for one more that waits,
/// and the attempt that needed the room is refused until the first of those waits ends.
///
/// The hash is 64 bits from a key chosen at random when the hub starts, so a stranger cannot make
/// two records share one, and the chance that any two do among a full summary is below one in a
/// billion.
struct Forgotten {
    hasher: RandomState,
    records: HashMap<u64, Kept>,
    /// The most records kept: [`FORGOTTEN`], less in tests.
    capacity: usize,
    /// When records whose time had passed were last dropped.
    swept: i64,
    /// Until then every record kept still waits, so one more that waits has no room.
    full_until: i64,
}

/// One record pushed out of the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kept {
    count: u32,
    retry: i64,
    expires: i64,
}

impl Default for SignIns {
    fn default() -> Self {
        Self {
            strangers: Arc::new(Semaphore::new(STRANGER_WORK - CLEAN_WORK)),
            clean: Arc::new(Semaphore::new(CLEAN_WORK)),
            members: Arc::new(Semaphore::new(MEMBER_WORK)),
            member_queues: Mutex::default(),
            addresses: Mutex::default(),
            attempts: Mutex::new(Table {
                records: HashMap::new(),
                forgotten: Forgotten {
                    hasher: RandomState::new(),
                    records: HashMap::new(),
                    capacity: FORGOTTEN,
                    swept: now(),
                    full_until: 0,
                },
                failing: Failing {
                    until: HashMap::new(),
                    capacity: FAILING,
                    swept: now(),
                    full_until: 0,
                },
                serial: 0,
            }),
            cli_logins: cli_logins::CliLogins::default(),
            email_changes: few::Few::new(email_change::ASKS, email_change::ASKS_WINDOW, REMEMBERED),
            warned: AtomicBool::new(false),
            unlisted: Mutex::new(Vec::new()),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

impl SignIns {
    /// Waits, for a few seconds at most, for a turn at password work for someone who is not signed
    /// in: first one of the few turns its address, or its IPv6 /48, may have, then one of the
    /// hub's. Turns are given in the order asked, so a member with the right password waits behind
    /// a bounded queue rather than being refused while strangers keep the hub busy. An address
    /// with no failed sign-in on record may also take the turn kept for such addresses, so that
    /// however many addresses keep failing, it waits only behind others like it.
    pub async fn stranger_turn(&self, client: Client) -> Option<Turn> {
        let deadline = tokio::time::Instant::now() + WORK_WAIT;
        let queue = client.queue();
        let address = match queue {
            Client::Unknown => None,
            queue => {
                let queue = lock(&self.addresses)
                    .entry(queue)
                    .or_insert_with(|| Arc::new(Semaphore::new(ADDRESS_WORK)))
                    .clone();
                Some(turn(queue, deadline).await?)
            }
        };
        // Asked only now: the address's earlier requests may have failed while this one waited.
        let failing = lock(&self.attempts).failing.failing(queue, now());
        let work = if failing {
            turn(self.strangers.clone(), deadline).await?
        } else {
            tokio::select! {
                biased;
                work = turn(self.strangers.clone(), deadline) => work?,
                work = turn(self.clean.clone(), deadline) => work?,
            }
        };
        Some(Turn {
            _place: None,
            _address: address,
            _work: work,
        })
    }

    /// Waits, for a few seconds at most, for a turn at an account change by the signed-in member
    /// with this key: first the one turn that member may have, then one of the hub's. A member
    /// who sends changes faster than the hub makes them fills only their own queue, and it is
    /// their own changes that are refused: at once while [`ONE_MEMBER_WAITING`] of them wait.
    pub async fn member_turn(&self, member: &str) -> Option<Turn> {
        let deadline = tokio::time::Instant::now() + WORK_WAIT;
        let queue = lock(&self.member_queues)
            .entry(member.to_owned())
            .or_insert_with(|| MemberQueue {
                places: Arc::new(Semaphore::new(ONE_MEMBER_WORK + ONE_MEMBER_WAITING)),
                turns: Arc::new(Semaphore::new(ONE_MEMBER_WORK)),
            })
            .clone();
        let place = queue.places.try_acquire_owned().ok()?;
        let own = turn(queue.turns, deadline).await?;
        Some(Turn {
            _place: Some(place),
            _address: Some(own),
            _work: turn(self.members.clone(), deadline).await?,
        })
    }

    /// Forgets the queues of addresses and of members with nothing waiting or running.
    pub fn sweep(&self) {
        lock(&self.addresses).retain(|_, queue| Arc::strong_count(queue) > 1);
        lock(&self.member_queues).retain(|_, queue| Arc::strong_count(&queue.places) > 1);
    }

    /// Says once, in the log, that a trusted proxy does not report its clients' addresses.
    pub fn warn_unknown_client(&self, proxy: IpAddr) {
        if !self.warned.swap(true, Ordering::Relaxed) {
            crate::log_warn(&format!(
                "warning: the trusted proxy {proxy} passed on an account request without an X-Forwarded-For header, so the hub cannot tell its clients apart; until the proxy sets that header, failed sign-ins are limited per account only, for everyone behind it together"
            ));
        }
    }

    /// Says in the log that an account request with the headers a proxy adds came from
    /// `address`, which `--trusted-proxies` does not name. The hub cannot know whether that is a
    /// reverse proxy or a client that wrote the headers itself, so it says what follows if it is
    /// a proxy. Once for an address, and for the first [`UNLISTED_WARNINGS`] addresses only, so
    /// that clients who send such headers to a hub with no proxy cannot fill the log.
    pub fn warn_unlisted_proxy(&self, address: IpAddr) {
        if self.first_unlisted(address) {
            crate::log_warn(&format!(
                "warning: an account request from {address} has forwarding headers, but {address} is not in --trusted-proxies, so the hub takes it for the client; if it is your reverse proxy, everyone behind it counts as one address, and a few wrong passwords for an account make its owner wait as well: list it with --trusted-proxies or TETHER_HUB_TRUSTED_PROXIES"
            ));
        }
    }

    /// Whether `address` is one [`SignIns::warn_unlisted_proxy`] has not named yet and may name.
    fn first_unlisted(&self, address: IpAddr) -> bool {
        let mut named = lock(&self.unlisted);
        if named.len() >= UNLISTED_WARNINGS || named.contains(&address) {
            return false;
        }
        named.push(address);
        true
    }

    /// Counts an attempt to sign in to `email` from `client`, and from its IPv6 /48, or refuses
    /// it while either of them has to wait.
    fn attempt(&self, client: impl Into<Client>, email: &str) -> Result<(), Error> {
        let time = now();
        let client = client.into();
        let email = secrets::hash(email);
        let keys: Vec<Key> = client
            .counted()
            .map(|client| (client, email.clone()))
            .collect();
        let mut table = lock(&self.attempts);
        table.records.retain(|_, record| record.expires > time);
        table.forgotten.sweep(time);
        table.failing.sweep(time);
        for key in &keys {
            if !table.records.contains_key(key) {
                if let Err(until) = table.make_room(key.0, &keys, time) {
                    return Err(Error::Busy((until - time).max(1) as u32));
                }
                let record = match table.forgotten.take(key, time) {
                    Some(kept) => Attempts {
                        count: kept.count,
                        retry: kept.retry,
                        expires: kept.expires,
                        serial: 0,
                    },
                    None => Attempts {
                        expires: time + BLOCK,
                        ..Attempts::default()
                    },
                };
                table.records.insert(key.clone(), record);
            }
        }
        let retry = keys.iter().map(|key| table.records[key].retry).max();
        if let Some(retry) = retry.filter(|retry| time < *retry) {
            return Err(Error::Busy((retry - time) as u32));
        }
        table.serial += 1;
        let serial = table.serial;
        for key in &keys {
            let record = table
                .records
                .get_mut(key)
                .expect("the record was just added");
            record.count = record.count.saturating_add(1);
            if record.waits(key.0) {
                let over = record.count - key.0.free_attempts();
                record.retry = time + (30_i64 << over.min(5)).min(BLOCK);
            }
            record.expires = time + BLOCK;
            record.serial = serial;
        }
        table.failing.mark(client.queue(), &email, time);
        Ok(())
    }

    /// Forgets the failed attempts to sign in to `email` from `client` after a sign-in that worked.
    fn clear(&self, client: impl Into<Client>, email: &str) {
        let client = client.into();
        let email = secrets::hash(email);
        let mut table = lock(&self.attempts);
        for client in client.counted() {
            let key = (client, email.clone());
            table.records.remove(&key);
            table.forgotten.clear(&key);
        }
        table.failing.clear(client.queue(), &email);
    }
}

async fn turn(
    queue: Arc<Semaphore>,
    deadline: tokio::time::Instant,
) -> Option<OwnedSemaphorePermit> {
    tokio::time::timeout_at(deadline, queue.acquire_owned())
        .await
        .ok()?
        .ok()
}

impl Table {
    /// Makes room for a new record of `client`, keeping the records in `keep`. At its own limit,
    /// an address loses its record with the fewest failures, the oldest first, and when all of
    /// them wait, the one whose wait ends soonest, so that a stranger at an address that others
    /// share cannot keep them out. At the limit of the table, the record with the fewest failures
    /// goes, the oldest first, whatever its address, and records that wait go last. What goes is
    /// kept in [`Forgotten`] with its failures and its wait. When it has no room for a record that
    /// still waits, that record stays, and the answer is when to try again.
    fn make_room(&mut self, client: Client, keep: &[Key], time: i64) -> Result<(), i64> {
        let kept = |key: &Key| !keep.contains(key);
        if client != Client::Unknown {
            let own = self
                .records
                .iter()
                .filter(|((owner, _), _)| *owner == client);
            if own.clone().count() >= REMEMBERED_PER_ADDRESS
                && let Some(key) = own
                    .filter(|(key, _)| kept(key))
                    .min_by_key(|(_, record)| {
                        let waits = record.waits(client);
                        let ends = if waits { record.retry } else { 0 };
                        (waits, ends, record.count, record.serial)
                    })
                    .map(|(key, _)| key.clone())
            {
                self.forget(&key, time)?;
            }
        }
        if self.records.len() >= REMEMBERED
            && let Some(key) = self
                .records
                .iter()
                .filter(|(key, _)| kept(key))
                .min_by_key(|((owner, _), record)| {
                    (record.waits(*owner), record.count, record.serial)
                })
                .map(|(key, _)| key.clone())
        {
            self.forget(&key, time)?;
        }
        Ok(())
    }

    /// Moves the record of `key` to [`Forgotten`], unless it has no room for it.
    fn forget(&mut self, key: &Key, time: i64) -> Result<(), i64> {
        if let Some(record) = self.records.get(key) {
            self.forgotten.remember(key, record, time)?;
            self.records.remove(key);
        }
        Ok(())
    }
}

impl Forgotten {
    /// Drops, once a minute, the records whose time has passed.
    fn sweep(&mut self, time: i64) {
        if time - self.swept >= FORGOTTEN_SWEEP {
            self.records.retain(|_, kept| kept.expires > time);
            self.swept = time;
        }
    }

    fn id(&self, key: &Key) -> u64 {
        self.hasher.hash_one(key)
    }

    /// Keeps `record` of `key`. Says until when there is no room, which happens only for a record
    /// that still waits when every record kept still waits too; a record that no longer waits is
    /// dropped instead.
    fn remember(&mut self, key: &Key, record: &Attempts, time: i64) -> Result<(), i64> {
        if record.count == 0 || record.expires <= time {
            return Ok(());
        }
        let id = self.id(key);
        if let Some(kept) = self.records.get_mut(&id) {
            kept.count = kept.count.max(record.count);
            kept.retry = kept.retry.max(record.retry);
            kept.expires = kept.expires.max(record.expires);
            return Ok(());
        }
        if self.records.len() >= self.capacity && time >= self.full_until {
            // Make room: drop what has expired and what no longer waits, all at once, so that
            // this happens rarely even while the summary stays full.
            self.records
                .retain(|_, kept| kept.expires > time && kept.retry > time);
            self.swept = time;
            if self.records.len() >= self.capacity {
                let first = self.records.values().map(|kept| kept.retry).min();
                self.full_until = first.unwrap_or(time + 1);
            }
        }
        if self.records.len() < self.capacity {
            let kept = Kept {
                count: record.count,
                retry: record.retry,
                expires: record.expires,
            };
            self.records.insert(id, kept);
        } else if record.retry > time {
            return Err(self.full_until);
        }
        Ok(())
    }

    /// Takes back what was kept of `key`, unless its time has passed.
    fn take(&mut self, key: &Key, time: i64) -> Option<Kept> {
        let id = self.id(key);
        self.records.remove(&id).filter(|kept| kept.expires > time)
    }

    fn clear(&mut self, key: &Key) {
        let id = self.id(key);
        self.records.remove(&id);
    }
}

impl Failing {
    /// Drops, once a minute, the addresses whose time has passed.
    fn sweep(&mut self, time: i64) {
        if time - self.swept >= FORGOTTEN_SWEEP {
            self.until.retain(|_, mark| mark.until > time);
            self.swept = time;
        }
    }

    /// Notes a failed sign-in to `account` from `queue`, if there is room.
    fn mark(&mut self, queue: Client, account: &str, time: i64) {
        let until = time + BLOCK;
        if let Some(mark) = self.until.get_mut(&queue) {
            if mark.until <= time {
                mark.account = Some(account.into());
            } else if mark.account.as_deref() != Some(account) {
                mark.account = None;
            }
            mark.until = until;
            return;
        }
        if self.until.len() >= self.capacity && time >= self.full_until {
            self.until.retain(|_, mark| mark.until > time);
            self.swept = time;
            if self.until.len() >= self.capacity {
                let first = self.until.values().map(|mark| mark.until).min();
                self.full_until = first.unwrap_or(time + 1);
            }
        }
        if self.until.len() < self.capacity {
            let account = Some(account.into());
            self.until.insert(queue, Mark { until, account });
        }
    }

    /// Takes `queue` off the record after a sign-in to `account` that worked, unless it has also
    /// failed at another account.
    fn clear(&mut self, queue: Client, account: &str) {
        if let Some(mark) = self.until.get(&queue)
            && mark.account.as_deref() == Some(account)
        {
            self.until.remove(&queue);
        }
    }

    /// Whether `queue` has a failed sign-in on record, or may have one the hub had no room for.
    fn failing(&self, queue: Client, time: i64) -> bool {
        match self.until.get(&queue) {
            Some(mark) => mark.until > time,
            None => time < self.full_until,
        }
    }
}

/// Whether an account may have this password.
pub(crate) fn check_password(text: &str) -> Result<(), Error> {
    if text.chars().count() < 8 || text.len() > 1024 {
        return Err(Error::Invalid(
            "Use a password with at least 8 characters and at most 1,024 bytes.",
        ));
    }
    if guessable::tried_first(text) {
        return Err(Error::Invalid(guessable::REFUSAL));
    }
    Ok(())
}

pub(crate) fn address(raw: &str) -> Result<String, Error> {
    let email = raw.trim().to_ascii_lowercase();
    if email.len() > 254
        || email
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        || !email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
    {
        return Err(Error::Invalid("Enter a valid email address."));
    }
    Ok(email)
}

fn label(raw: &str) -> Result<String, Error> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
        return Err(Error::Invalid("Enter a name of 1 to 60 characters."));
    }
    Ok(name.to_string())
}

fn identifier() -> String {
    secrets::random_secret()[..22].to_owned()
}

impl Person {
    fn summary(&self) -> Value {
        json!({"id":self.id, "name":self.name, "email":self.email, "role":self.role, "joined":self.joined,
            "picture":self.picture.as_ref().map(|picture| picture.path(&self.id))})
    }

    fn revoke(&mut self, hosts: &mut Vec<HostRecord>, mut remove: impl FnMut(&Token) -> bool) {
        self.tokens.retain(|token| {
            if !remove(token) {
                return true;
            }
            if token.host.is_some() {
                hosts.retain(|host| host.token_hash != token.hash);
            }
            false
        });
    }
}

impl Team {
    pub fn is_empty(&self) -> bool {
        self.people.is_empty()
    }

    pub fn administrator_keys(&self) -> impl Iterator<Item = &str> {
        self.people
            .iter()
            .filter(|person| person.role == Role::Admin)
            .map(|person| person.key.as_str())
    }

    pub fn identities(&self) -> impl Iterator<Item = (&str, &str)> {
        self.people
            .iter()
            .map(|person| (person.key.as_str(), person.name.as_str()))
    }

    fn person(&self, key: &str) -> Result<&Person, Error> {
        self.people
            .iter()
            .find(|person| person.key == key)
            .ok_or(Error::SignedOut)
    }

    fn add(
        &mut self,
        name: String,
        email: String,
        role: Role,
        password: Password,
    ) -> Result<String, Error> {
        if self.people.iter().any(|person| person.email == email) {
            return Err(Error::Invalid(
                "Someone with that email is already on the team.",
            ));
        }
        let key = secrets::random_secret();
        self.people.push(Person {
            id: identifier(),
            key: key.clone(),
            name,
            email,
            role,
            password,
            joined: now(),
            tokens: Vec::new(),
            favorites: BTreeSet::new(),
            device_views: Vec::new(),
            manual_capture: None,
            sign_in_proxy: Vec::new(),
            former_emails: Vec::new(),
            picture: None,
        });
        Ok(key)
    }

    pub fn settings(&self, key: &str) -> Result<Value, Error> {
        let person = self.person(key)?;
        let mut result = json!({"profile":person.summary(), "workspace":self.workspace,
             "member_id":secrets::member_id(key), "manual_capture":person.manual_capture.is_some(),
             "logo": self.logo().map(Logo::path)});
        if person.role == Role::Admin {
            result["members"] = self.people.iter().map(Person::summary).collect();
            let time = now();
            let mut invitations = Vec::new();
            let mut resets = Vec::new();
            for link in self
                .links
                .iter()
                .rev()
                .filter(|link| link.valid(self, time))
            {
                let list = if link.reset.is_some() {
                    &mut resets
                } else {
                    &mut invitations
                };
                list.push(json!({
                    "id":link.management_id(), "email":link.email, "role":link.role,
                    "issuer":link.issuer, "expires":link.expires,
                }));
            }
            result["invitations"] = Value::Array(invitations);
            result["password_resets"] = Value::Array(resets);
            result["email_changes"] = Value::Array(self.email_changes_to_decide());
        }
        if let Some(change) = self.own_email_change(key) {
            result["email_change"] = change;
        }
        result["tokens"] = person.tokens.iter().map(|token| json!({
            "id":token.id, "name":token.name, "created":token.created, "host":token.host, "write":token.write,
            "devices":token.devices, "expires":token.expires, "expired":token.expires.is_some_and(|until| until <= now()),
            "operations":token.operations(), "admin":token.administrator(),
        })).collect();
        Ok(result)
    }

    pub fn logo(&self) -> Option<&Logo> {
        self.logo.as_ref()
    }

    /// Match the purpose as well as the secret. The role of a reset is private.
    pub(crate) fn link_role(&self, secret: &str, reset: bool) -> Option<Role> {
        let time = now();
        self.links
            .iter()
            .find(|link| {
                secrets::matches(&link.hash, secret)
                    && link.reset.is_some() == reset
                    && link.valid(self, time)
            })
            .map(|link| link.role)
    }

    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    /// The names of the parts that are not the same in `other`, as they stand in `hub.json`,
    /// never what is in them.
    pub(crate) fn changed_keys(&self, other: &Self) -> Vec<&'static str> {
        let Self {
            people,
            links,
            workspace,
            logo,
            disconnect_grace,
            devices,
            removed_sign_ins,
            email_changes,
        } = self;
        [
            ("team.people", *people != other.people),
            ("team.links", *links != other.links),
            ("team.workspace", *workspace != other.workspace),
            ("team.logo", *logo != other.logo),
            (
                "team.disconnect_grace",
                *disconnect_grace != other.disconnect_grace,
            ),
            ("team.devices", *devices != other.devices),
            (
                "team.removed_sign_ins",
                *removed_sign_ins != other.removed_sign_ins,
            ),
            ("team.email_changes", *email_changes != other.email_changes),
        ]
        .into_iter()
        .filter_map(|(key, differs)| differs.then_some(key))
        .collect()
    }

    pub fn disconnect_grace(&self) -> Option<u64> {
        self.disconnect_grace
            .filter(|seconds| valid_grace(*seconds))
    }

    /// Stable public IDs survive credential rotation. A removed member's
    /// ID is never reused, even when the same email rejoins.
    pub fn contributors(&self) -> crate::library::Contributors<'_> {
        self.people
            .iter()
            .map(|person| (person.id.as_str(), person.name.as_str()))
            .collect()
    }

    /// The id Macs are told for the person behind a library actor.
    pub(crate) fn member_id_of(&self, actor: &str) -> Option<String> {
        self.people
            .iter()
            .find(|person| person.id == actor)
            .map(|person| secrets::member_id(&person.key))
    }

    /// The library's id for each person, by the id Macs are told.
    pub(crate) fn member_ids(&self) -> HashMap<String, String> {
        self.people
            .iter()
            .map(|person| (secrets::member_id(&person.key), person.id.clone()))
            .collect()
    }

    pub fn actor(&self, key: &str) -> Option<crate::library::Actor> {
        let person = self.person(key).ok()?;
        Some(crate::library::Actor {
            id: person.id.clone(),
            token_id: None,
            name: person.name.clone(),
            role: person.role,
        })
    }

    pub(crate) fn capture_period(&self, key: &str) -> Option<&str> {
        self.person(key).ok()?.manual_capture.as_deref()
    }

    pub fn device_views(&self, key: &str) -> Option<Value> {
        Some(json!(self.person(key).ok()?.device_views))
    }

    pub fn dashboard(&self, key: &str, hosts: &mut [Value]) -> Option<Role> {
        let person = self.person(key).ok()?;
        for host in hosts {
            let Some(id) = host["id"].as_str().map(str::to_owned) else {
                continue;
            };
            let Some(devices) = host["devices"].as_array_mut() else {
                continue;
            };
            for device in devices {
                let Some(device_id) = device["id"].as_str() else {
                    continue;
                };
                let key = format!("{id}/{device_id}");
                if let Some(display) = self.devices.get(&key) {
                    if !display.name.is_empty() {
                        device["originalName"] = device["name"].take();
                        device["name"] = json!(display.name);
                    }
                    device["hidden"] = json!(display.hidden);
                    if display.form_factor != FormFactor::Auto {
                        device["form_factor"] = json!(display.form_factor);
                    }
                }
                device["favorite"] = json!(person.favorites.contains(&key));
            }
        }
        Some(person.role)
    }

    pub fn host_allowed(&self, hash: &str) -> bool {
        self.people.iter().all(|owner| {
            owner.tokens.iter().all(|token| {
                token.hash != hash
                    || (owner.role == Role::Admin
                        && token.expires.is_none_or(|until| until > now()))
            })
        })
    }

    pub fn forget_host(&mut self, hash: &str) {
        for person in &mut self.people {
            person
                .tokens
                .retain(|token| token.host.is_none() || token.hash != hash);
        }
    }

    pub fn api_key(&self, bearer: &str, write: bool) -> Option<(&str, &str)> {
        let secret = bearer.strip_prefix("thub_api_")?;
        if !secrets::well_formed(secret) {
            return None;
        }
        self.api_key_hash(&secrets::hash(bearer), write)
    }

    pub fn api_key_hash(&self, hash: &str, write: bool) -> Option<(&str, &str)> {
        self.scoped_key(hash, write, false)
    }

    /// A project address pins one writer. A different CI token of the same
    /// account must not be able to claim its requests.
    pub(crate) fn owns_builder(&self, key: &str, id: &str) -> bool {
        self.person(key).is_ok_and(|owner| {
            owner.tokens.iter().any(|t| {
                t.id == id && !t.devices && self.api_key_hash(&t.hash, true) == Some((key, id))
            })
        })
    }

    pub(crate) fn own_device_token(&self, key: &str, id: &str) -> Option<&str> {
        let token = self.person(key).ok()?.tokens.iter().find(|t| t.id == id)?;
        (self.device_key(&token.hash)? == key).then_some(token.hash.as_str())
    }

    pub(crate) fn device_token_id(&self, hash: &str) -> Option<&str> {
        self.scoped_key(hash, false, true).map(|(_, id)| id)
    }

    /// The id of token `hash` if it may read the operational history now: an unexpired token
    /// made for it, whose owner is still an administrator.
    pub(crate) fn operations_token(&self, hash: &str) -> Option<&str> {
        self.people
            .iter()
            .filter(|owner| owner.role == Role::Admin)
            .flat_map(|owner| owner.tokens.iter())
            .find(|token| {
                token.host.is_none()
                    && token
                        .hash
                        .strip_prefix(OPERATIONS_HASH)
                        .is_some_and(|stored| stored == hash)
                    && token.expires.is_none_or(|until| until > now())
            })
            .map(|token| token.id.as_str())
    }

    /// Each token's id, with its name and its owner's member id, for the operational history.
    pub(crate) fn token_owners(&self) -> HashMap<String, (String, String)> {
        self.people
            .iter()
            .flat_map(|owner| {
                owner
                    .tokens
                    .iter()
                    .map(|token| (token.id.clone(), (token.name.clone(), owner.id.clone())))
            })
            .collect()
    }

    pub(crate) fn mac_token_ids(&self) -> impl Iterator<Item = (&str, &str)> {
        self.mac_tokens()
            .filter(|token| token.expires.is_none_or(|until| until > now()))
            .map(|token| (token.hash.as_str(), token.id.as_str()))
    }

    /// As [`Self::mac_token_ids`], with the tokens that expired: their Macs are still listed.
    pub(crate) fn every_mac_token_id(&self) -> impl Iterator<Item = (&str, &str)> {
        self.mac_tokens()
            .map(|token| (token.hash.as_str(), token.id.as_str()))
    }

    /// Whether the token with `hash` is a Mac's token of an account, whatever that person is now.
    pub(crate) fn owns_mac(&self, hash: &str) -> bool {
        (self.people.iter())
            .flat_map(|owner| &owner.tokens)
            .any(|token| token.host.is_some() && token.hash == hash)
    }

    fn mac_tokens(&self) -> impl Iterator<Item = &Token> {
        self.people
            .iter()
            .filter(|owner| owner.role == Role::Admin)
            .flat_map(|owner| owner.tokens.iter())
            .filter(|token| token.host.is_some())
    }

    /// The device tokens of the person with account `key` that work now. None for a viewer, who
    /// can have none, and when there is no such person.
    pub(crate) fn own_device_tokens(&self, key: &str) -> Option<Vec<OwnToken<'_>>> {
        let person = (self.person(key).ok()).filter(|person| person.role != Role::Viewer)?;
        let tokens = (person.tokens.iter())
            .filter(|token| self.device_token_id(&token.hash) == Some(token.id.as_str()))
            .map(|token| OwnToken {
                id: &token.id,
                hash: &token.hash,
                name: &token.name,
            });
        Some(tokens.collect())
    }

    /// `key` as the fleet has it, for a person who is still in it and may have device tokens.
    pub(crate) fn own_key(&self, key: &str) -> Option<&str> {
        let person = (self.person(key).ok()).filter(|person| person.role != Role::Viewer)?;
        Some(person.key.as_str())
    }

    pub fn device_key(&self, hash: &str) -> Option<&str> {
        self.scoped_key(hash, false, true).map(|(key, _)| key)
    }

    /// What the holder of token `hash` may know about it: None for a token that does nothing (any
    /// more), for one of the operational history and for an administrator token.
    pub(crate) fn token_status(&self, hash: &str) -> Option<TokenStatus<'_>> {
        self.people.iter().find_map(|owner| {
            let token = owner.tokens.iter().find(|token| {
                token.hash == hash
                    && token.host.is_none()
                    && !token.operations()
                    && !token.administrator()
                    && token.expires.is_none_or(|until| until > now())
            })?;
            let changes = owner.role != Role::Viewer;
            Some(TokenStatus {
                id: &token.id,
                label: &token.name,
                write: token.write && changes,
                devices: token.devices && changes,
                expires: token.expires,
            })
        })
    }

    fn scoped_key(&self, hash: &str, write: bool, devices: bool) -> Option<(&str, &str)> {
        self.people.iter().find_map(|owner| {
            owner
                .tokens
                .iter()
                .find(|token| {
                    token.host.is_none()
                        && token.hash == hash
                        // A token for the operational history reads nothing else, and an
                        // administrator's opens only the routes made for it.
                        && !token.operations()
                        && !token.administrator()
                        && token.expires.is_none_or(|until| until > now())
                        && (!write || (token.write && owner.role != Role::Viewer))
                        && (!devices || (token.devices && owner.role != Role::Viewer))
                })
                .map(|token| (owner.key.as_str(), token.id.as_str()))
        })
    }
}

/// A device token of the person who asks.
pub(crate) struct OwnToken<'a> {
    pub id: &'a str,
    pub hash: &'a str,
    pub name: &'a str,
}

pub fn initialize(
    state: &StateDir,
    name: &str,
    email: &str,
    password: &str,
) -> Result<String, Error> {
    if state.load()?.has_accounts() {
        return Err(Error::Initialized);
    }
    let name = label(name)?;
    let email = address(email)?;
    let digest = Password::new(password)?;
    state.update(|fleet| {
        if fleet.has_accounts() {
            return Err(Error::Initialized);
        }
        fleet.team.add(name, email, Role::Admin, digest)
    })
}

fn valid_grace(seconds: u64) -> bool {
    use tether_hub_link::sessions::{MAX_GRACE, MIN_GRACE};
    (MIN_GRACE.as_secs()..=MAX_GRACE.as_secs()).contains(&seconds)
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Setup {
        name: String,
        email: String,
        password: String,
    },
    SignIn {
        email: String,
        password: String,
    },
    Accept {
        secret: String,
        name: String,
        password: String,
    },
    Password {
        current: String,
        password: String,
    },
    SignOutOthers {
        current: String,
    },
    ChangeEmail {
        current: String,
        email: String,
    },
    CancelEmailChange,
    ConfirmEmail {
        secret: String,
    },
    ApproveEmailChange {
        id: String,
    },
    RefuseEmailChange {
        id: String,
    },
    Profile {
        name: String,
    },
    ManualCapture {
        member: String,
        enabled: bool,
    },
    SaveDeviceView {
        /// Left out for the caller's own id.
        #[serde(default)]
        member: String,
        name: String,
        filters: DeviceFilters,
        replace: Option<String>,
    },
    DeleteDeviceView {
        /// Left out for the caller's own id.
        #[serde(default)]
        member: String,
        id: String,
    },
    Favorite {
        host: String,
        device: String,
        enabled: bool,
    },
    SetVisibility {
        member: String,
        devices: BTreeMap<String, Vec<String>>,
        hidden: bool,
    },
    SetFavorites {
        /// Left out for the caller's own id.
        #[serde(default)]
        member: String,
        devices: BTreeMap<String, Vec<String>>,
        enabled: bool,
    },
    Device {
        host: String,
        device: String,
        name: Option<String>,
        hidden: Option<bool>,
        form_factor: Option<FormFactor>,
    },
    Workspace {
        name: String,
    },
    // Only the binary upload route can supply a decoded logo.
    #[serde(skip)]
    SetLogo(Logo),
    RemoveLogo,
    // The caller's own picture, which has routes of its own.
    #[serde(skip)]
    SetPicture(Picture),
    #[serde(skip)]
    RemovePicture,
    DisconnectGrace {
        seconds: u64,
    },
    ResetDisconnectGrace,
    Invite {
        email: String,
        role: Role,
        #[serde(default)]
        email_link: bool,
    },
    RevokeInvitation {
        id: String,
    },
    RevokeReset {
        id: String,
    },
    Reset {
        id: String,
        #[serde(default)]
        email_link: bool,
    },
    Role {
        id: String,
        role: Role,
    },
    Remove {
        id: String,
    },
    Token {
        name: String,
        days: Option<u32>,
        host: bool,
        write: bool,
        #[serde(default)]
        devices: bool,
        #[serde(default)]
        operations: bool,
    },
    Revoke {
        id: String,
    },
}

impl Action {
    /// Whether an API token that can read may ask for this on behalf of its owner: their
    /// favorites and saved device views, which nobody else sees, and nothing else. Every action
    /// is named here, so that a new one has to be decided.
    pub fn personal(&self) -> bool {
        match self {
            Self::Favorite { .. }
            | Self::SetFavorites { .. }
            | Self::SaveDeviceView { .. }
            | Self::DeleteDeviceView { .. } => true,
            Self::Setup { .. }
            | Self::SignIn { .. }
            | Self::Accept { .. }
            | Self::Password { .. }
            | Self::SignOutOthers { .. }
            | Self::ChangeEmail { .. }
            | Self::CancelEmailChange
            | Self::ConfirmEmail { .. }
            | Self::ApproveEmailChange { .. }
            | Self::RefuseEmailChange { .. }
            | Self::Profile { .. }
            | Self::ManualCapture { .. }
            | Self::SetVisibility { .. }
            | Self::Device { .. }
            | Self::Workspace { .. }
            | Self::SetLogo(_)
            | Self::RemoveLogo
            | Self::SetPicture(_)
            | Self::RemovePicture
            | Self::DisconnectGrace { .. }
            | Self::ResetDisconnectGrace
            | Self::Invite { .. }
            | Self::RevokeInvitation { .. }
            | Self::RevokeReset { .. }
            | Self::Reset { .. }
            | Self::Role { .. }
            | Self::Remove { .. }
            | Self::Token { .. }
            | Self::Revoke { .. } => false,
        }
    }

    /// Names the caller where `member` was left out.
    fn name_owner(&mut self, owner: &str) {
        if let Self::SaveDeviceView { member, .. }
        | Self::DeleteDeviceView { member, .. }
        | Self::SetFavorites { member, .. } = self
            && member.is_empty()
        {
            owner.clone_into(member);
        }
    }

    /// Whether only a signed-in member may ask for this.
    pub fn needs_member(&self) -> bool {
        !matches!(
            self,
            Self::Setup { .. } | Self::SignIn { .. } | Self::Accept { .. }
        )
    }
}

pub enum Reply {
    /// The key of whoever is signed in from here on, and the answer.
    SignedIn(String, Value),
    Changed(Value),
    Deliver(Box<crate::mail::Delivery>),
    /// The answer, and mails that are sent after it.
    Letters(Value, Vec<crate::mail::Letter>),
}

/// A concurrent replacement or a role change must not expose the new link
/// to a stale browser, even if the relay has already accepted the message.
pub(crate) async fn deliver(
    shared: &Shared,
    cookie: Option<&str>,
    delivery: &crate::mail::Delivery,
) -> Result<Value, Error> {
    let mailer = shared.mailer.as_ref().ok_or(Error::Forbidden)?;
    let current = || {
        let member = cookie
            .and_then(|cookie| shared.member(cookie))
            .ok_or(Error::SignedOut)?;
        let team = shared.fleet().team;
        let person = team.person(&member.key)?;
        if person.role != Role::Admin {
            return Err(Error::Forbidden);
        }
        if !team.links.iter().any(|link| {
            link.hash == delivery.hash
                && link.issuer.as_ref() == Some(&person.id)
                && link.valid(&team, now())
        }) {
            return Err(Error::Expired);
        }
        Ok(())
    };
    current()?;
    let accepted = mailer.send(delivery).await;
    current()?;
    if accepted {
        Ok(json!({"delivery":"accepted","expires":delivery.expires}))
    } else {
        Ok(json!({"delivery":"unconfirmed","expires":delivery.expires,"link":delivery.link}))
    }
}

/// A personal change asked for with an API token. The token is checked in the same write as the
/// change, so one revoked meanwhile changes nothing.
pub fn apply_with_token(shared: &Shared, action: Action, token: &str) -> Result<Reply, Error> {
    if !action.personal() {
        return Err(Error::SignedOut);
    }
    let (reply, _) = shared.state.update(|fleet| {
        let actor = fleet
            .team
            .api_key(token, false)
            .ok_or(Error::SignedOut)?
            .0
            .to_owned();
        change(fleet, &actor, action, None)
    })?;
    shared.refresh();
    Ok(reply)
}

pub fn apply(
    shared: &Shared,
    action: Action,
    cookie: Option<&str>,
    local: bool,
    peer: Client,
) -> Result<Reply, Error> {
    apply_with_sign_in(shared, action, cookie, local, peer, None)
}

/// [`apply`] for a request on which a sign-in proxy vouched for `identity`: a password change
/// keeps that one linked sign-in.
pub(crate) fn apply_with_sign_in(
    shared: &Shared,
    action: Action,
    cookie: Option<&str>,
    local: bool,
    peer: Client,
    identity: Option<&crate::sign_in_proxy::token::Identity>,
) -> Result<Reply, Error> {
    let state = &shared.state;
    let member = cookie.and_then(|value| shared.member(value));
    let actor = member.as_ref().map(|member| member.key.as_str());
    let team = shared.fleet().team;
    let authenticate = |current: &str| {
        let actor = actor.ok_or(Error::SignedOut)?;
        let person = team.person(actor)?;
        shared.sign_ins.attempt(peer, &person.email)?;
        if !person.password.matches(current) {
            return Err(Error::Credentials);
        }
        shared.sign_ins.clear(peer, &person.email);
        person.password.upgrade(state, actor, current);
        Ok(actor)
    };
    let mut answer = json!({});
    let key = match action {
        Action::Setup {
            name,
            email,
            password,
        } => {
            if !local {
                return Err(Error::Forbidden);
            }
            initialize(state, &name, &email, &password)?
        }
        Action::SignIn { email, password } => {
            let email = address(&email)?;
            shared.sign_ins.attempt(peer, &email)?;
            let Some(person) = team.people.iter().find(|person| person.email == email) else {
                Password::check_nothing(&password);
                return Err(Error::Credentials);
            };
            if !person.password.matches(&password) {
                return Err(Error::Credentials);
            }
            shared.sign_ins.clear(peer, &email);
            person.password.upgrade(state, &person.key, &password);
            person.key.clone()
        }
        Action::Accept {
            secret,
            name,
            password,
        } => {
            let locate = |team: &Team| {
                let time = now();
                team.links.iter().position(|link| {
                    secrets::matches(&link.hash, &secret) && link.valid(team, time)
                })
            };
            if locate(&team).is_none() {
                return Err(Error::Expired);
            }
            let digest = Password::new(&password)?;
            let (key, email) = state.update(|fleet| {
                let team = &mut fleet.team;
                let position = locate(team).ok_or(Error::Expired)?;
                let link = team.links.remove(position);
                let key = if let Some(id) = link.reset {
                    let person = team
                        .people
                        .iter_mut()
                        .find(|person| person.id == id)
                        .ok_or(Error::Expired)?;
                    person.password = digest;
                    person.manual_capture = None;
                    person.key = secrets::random_secret();
                    person.keep_only_sign_in(None);
                    person.revoke(&mut fleet.hosts, |_| true);
                    person.key.clone()
                } else {
                    team.add(label(&name)?, link.email.clone(), link.role, digest)?
                };
                Ok::<_, Error>((key, link.email))
            })?;
            shared.sign_ins.clear(peer, &email);
            key
        }
        Action::SignOutOthers { current } => {
            let actor = authenticate(&current)?;
            let ended = shared.leave_others(actor, cookie.ok_or(Error::SignedOut)?)?;
            return Ok(Reply::Changed(json!({"ended": ended})));
        }
        Action::ChangeEmail { current, email } => {
            let owner = team.person(actor.ok_or(Error::SignedOut)?)?;
            if !owner.sign_in_proxy.is_empty() {
                return Err(Error::Refused(email_change::PROXY));
            }
            let email = address(&email)?;
            if email_change::same(&owner.email, &email) {
                return Err(Error::Invalid("This is your address already."));
            }
            let actor = authenticate(&current)?;
            let session = secrets::hash(cookie.ok_or(Error::SignedOut)?);
            let secret = secrets::random_secret();
            // Both mails have their place before anything is changed, whatever they say, so that
            // no answer depends on whether the address has an account.
            let letters = match &shared.mailer {
                None => Vec::new(),
                Some(mailer) => mailer.address_change(
                    &owner.email,
                    &email,
                    &secret,
                    team.has_address(&email),
                )?,
            };
            let hash = shared.mailer.as_ref().map(|_| secrets::hash(&secret));
            let who = secrets::member_id(actor);
            (shared.sign_ins.email_changes)
                .take(&who, now())
                .map_err(Error::Busy)?;
            let pending = state
                .update(|fleet| fleet.team.ask_email_change(actor, &email, hash, session))
                .inspect_err(|_| shared.sign_ins.email_changes.give_back(&who))?;
            shared.refresh();
            return Ok(Reply::Letters(pending, letters));
        }
        Action::CancelEmailChange => {
            let actor = actor.ok_or(Error::SignedOut)?;
            state.update(|fleet| fleet.team.cancel_email_change(actor))?;
            shared.refresh();
            return Ok(Reply::Changed(json!({})));
        }
        Action::ConfirmEmail { secret } => {
            let actor = actor.ok_or(Error::SignedOut)?;
            let session = secrets::hash(cookie.ok_or(Error::SignedOut)?);
            let moved = state.update(|fleet| fleet.team.confirm_email(actor, &secret, session))?;
            let ended = email_change::finish(shared, &moved, Some(&secrets::member_id(actor)));
            return Ok(Reply::Changed(
                json!({"email": moved.email, "ended": ended}),
            ));
        }
        Action::ApproveEmailChange { ref id } | Action::RefuseEmailChange { ref id } => {
            let actor = actor.ok_or(Error::SignedOut)?;
            let agreed = matches!(action, Action::ApproveEmailChange { .. });
            let moved = state.update(|fleet| fleet.team.settle_email_change(actor, id, agreed))?;
            shared.refresh();
            if let Some(moved) = moved {
                email_change::finish(shared, &moved, Some(&secrets::member_id(actor)));
            }
            return Ok(Reply::Changed(json!({})));
        }
        Action::Password { current, password } => {
            let actor = authenticate(&current)?;
            let digest = Password::new(&password)?;
            let (key, ended, kept) = state.update(|fleet| {
                let person = fleet
                    .team
                    .people
                    .iter_mut()
                    .find(|person| person.key == actor)
                    .ok_or(Error::SignedOut)?;
                person.password = digest;
                person.manual_capture = None;
                person.key = secrets::random_secret();
                person.keep_only_sign_in(identity);
                // Whoever knew the old password could have made one of these for themselves.
                let mut ended = Vec::new();
                person.revoke(&mut fleet.hosts, |token| {
                    let administrator = token.administrator();
                    if administrator {
                        ended.push(token.id.clone());
                    }
                    administrator
                });
                // The same person could have made any other token. Those stay, because ending
                // one takes its Mac out of the fleet or stops the script that carries it, so the
                // answer counts them and the member decides.
                let time = now();
                let kept = person
                    .tokens
                    .iter()
                    .filter(|token| token.expires.is_none_or(|until| until > time))
                    .count();
                fleet
                    .team
                    .links
                    .retain(|link| link.reset.as_ref() != Some(&person.id));
                Ok::<_, Error>((person.key.clone(), ended, kept))
            })?;
            let who = secrets::member_id(&key);
            for id in &ended {
                shared.notices.events.record_detail(
                    crate::journal::Event::AdminTokenRevoked,
                    None,
                    crate::journal::Detail::default()
                        .label(id)
                        .actor(Some(&who)),
                );
            }
            answer = json!({"admin_tokens_ended": ended.len(), "tokens_kept": kept});
            key
        }
        other => {
            let actor = actor.ok_or(Error::SignedOut)?;
            let promotes = matches!(
                other,
                Action::Role {
                    role: Role::Admin,
                    ..
                }
            );
            let (reply, disconnect) =
                state.update(|fleet| change(fleet, actor, other, shared.mailer.as_ref()))?;
            shared.refresh();
            if let Some(key) = disconnect {
                shared.disconnect_member(&key);
                if promotes {
                    // A sign-in nobody confirmed may have opened them.
                    shared.end_proxy_sessions(&key);
                }
            }
            return Ok(reply);
        }
    };
    shared.refresh();
    shared.fleet().team.person(&key)?;
    Ok(Reply::SignedIn(key, answer))
}

fn change(
    fleet: &mut Fleet,
    actor: &str,
    mut action: Action,
    mailer: Option<&crate::mail::Mailer>,
) -> Result<(Reply, Option<String>), Error> {
    action.name_owner(&secrets::member_id(actor));
    let device_key = |host: &str, device: &str| {
        if !fleet.hosts.iter().any(|record| record.id == host)
            || device.is_empty()
            || device.len() > 512
            || device.chars().any(char::is_control)
        {
            return Err(Error::Invalid("Choose a device on a Mac in this fleet."));
        }
        Ok(format!("{host}/{device}"))
    };
    let selection = |member: String, devices: BTreeMap<String, Vec<String>>| {
        if member != secrets::member_id(actor) {
            return Err(Error::Forbidden);
        }
        if devices.is_empty() || devices.values().any(Vec::is_empty) {
            return Err(Error::Invalid("Select at least one device per Mac."));
        }
        let mut keys = BTreeSet::new();
        for (host, ids) in devices {
            for id in ids {
                keys.insert(device_key(&host, &id)?);
            }
        }
        Ok(keys)
    };
    let team = &mut fleet.team;
    let position = team
        .people
        .iter()
        .position(|person| person.key == actor)
        .ok_or(Error::SignedOut)?;
    let person = &mut team.people[position];
    let mut result = json!({});
    let mut disconnect = None;
    let mut delivery = None;
    team.links.retain(|link| link.expires > now());
    match action {
        Action::Profile { name } => person.name = label(&name)?,
        Action::SetPicture(picture) => {
            result = json!({"picture": picture.path(&person.id)});
            person.picture = Some(picture);
        }
        Action::RemovePicture => {
            person.picture = None;
            result = json!({"picture": null});
        }
        Action::ManualCapture { member, enabled } => {
            if member != secrets::member_id(actor) {
                return Err(Error::Forbidden);
            }
            if enabled != person.manual_capture.is_some() {
                person.manual_capture = enabled.then(identifier);
            }
            result = json!({"manual_capture":enabled});
        }
        Action::SaveDeviceView {
            member,
            name,
            filters,
            replace,
        } => {
            if member != secrets::member_id(actor) {
                return Err(Error::Forbidden);
            }
            let name = label(&name)?;
            let filters = filters.checked()?;
            let views = &mut person.device_views;
            if views.iter().any(|view| {
                Some(&view.id) != replace.as_ref()
                    && view.name.to_lowercase() == name.to_lowercase()
            }) {
                return Err(Error::Invalid("Choose another name for this view."));
            }
            if views
                .iter()
                .any(|view| Some(&view.id) != replace.as_ref() && view.filters == filters)
            {
                return Err(Error::Invalid(
                    "These filters and grouping are already saved. Open the existing view to rename it.",
                ));
            }
            let view = DeviceView {
                id: identifier(),
                name,
                filters,
            };
            result = json!({"id": view.id});
            if let Some(id) = replace {
                let current = views
                    .iter_mut()
                    .find(|saved| saved.id == id)
                    .ok_or(Error::Invalid("This view changed. Refresh and try again."))?;
                *current = view;
            } else {
                if views.len() >= 20 {
                    return Err(Error::Invalid("Delete a saved view before adding another."));
                }
                views.push(view);
            }
        }
        Action::DeleteDeviceView { member, id } => {
            if member != secrets::member_id(actor) {
                return Err(Error::Forbidden);
            }
            let views = &mut person.device_views;
            let index = views
                .iter()
                .position(|saved| saved.id == id)
                .ok_or(Error::Invalid("This view changed. Refresh and try again."))?;
            views.remove(index);
        }
        Action::SetFavorites {
            member,
            devices,
            enabled,
        } => {
            for key in selection(member, devices)? {
                if enabled {
                    person.favorites.insert(key);
                } else {
                    person.favorites.remove(&key);
                }
            }
            if person.favorites.len() > 512 {
                return Err(Error::Invalid("You can save up to 512 favorites."));
            }
        }
        Action::Favorite {
            host,
            device,
            enabled,
        } => {
            let key = device_key(&host, &device)?;
            if enabled {
                if person.favorites.len() >= 512 && !person.favorites.contains(&key) {
                    return Err(Error::Invalid("Remove a favorite before adding another."));
                }
                person.favorites.insert(key);
            } else {
                person.favorites.remove(&key);
            }
        }
        Action::Token {
            name,
            days,
            host,
            write,
            devices,
            operations,
        } => {
            let scope = Scope {
                host,
                write,
                devices,
                operations,
            };
            let (_, secret) = add_token(person, &mut fleet.hosts, &name, days, scope)?;
            result = json!({"token":secret});
        }
        Action::Revoke { id } => {
            if !person.tokens.iter().any(|token| token.id == id) {
                return Err(Error::Invalid("No such token."));
            }
            person.revoke(&mut fleet.hosts, |token| token.id == id);
        }
        _ if person.role != Role::Admin => return Err(Error::Forbidden),
        Action::SetVisibility {
            member,
            devices,
            hidden,
        } => {
            for key in selection(member, devices)? {
                let display = team.devices.entry(key.clone()).or_default();
                display.hidden = hidden;
                if *display == Display::default() {
                    team.devices.remove(&key);
                }
            }
        }
        Action::Device {
            host,
            device,
            name,
            hidden,
            form_factor,
        } => {
            let key = device_key(&host, &device)?;
            let display = team.devices.entry(key.clone()).or_default();
            if let Some(name) = name {
                display.name = if name.trim().is_empty() {
                    String::new()
                } else {
                    label(&name)?
                };
            }
            if let Some(hidden) = hidden {
                display.hidden = hidden;
            }
            if let Some(form_factor) = form_factor {
                display.form_factor = form_factor;
            }
            if *display == Display::default() {
                team.devices.remove(&key);
            }
        }
        Action::Workspace { name } => team.workspace = label(&name)?,
        Action::SetLogo(logo) => {
            result = json!({"logo":logo.path()});
            team.logo = Some(logo);
        }
        Action::RemoveLogo => team.logo = None,
        Action::DisconnectGrace { seconds } => {
            if !valid_grace(seconds) {
                return Err(Error::Invalid(
                    "Use a disconnect grace period from 10 to 86400 seconds.",
                ));
            }
            team.disconnect_grace = Some(seconds);
        }
        Action::ResetDisconnectGrace => team.disconnect_grace = None,
        Action::RevokeInvitation { ref id } | Action::RevokeReset { ref id } => {
            let reset = matches!(action, Action::RevokeReset { .. });
            let index = team
                .links
                .iter()
                .position(|link| link.reset.is_some() == reset && link.management_id() == *id)
                .ok_or(Error::Invalid(if reset {
                    "This password reset is no longer pending."
                } else {
                    "This invitation is no longer pending."
                }))?;
            team.links.remove(index);
        }
        Action::Invite { email_link, .. } | Action::Reset { email_link, .. } => {
            let issuer = Some(person.id.clone());
            let (email, role, reset) = match action {
                Action::Invite { email, role, .. } => {
                    let email = address(&email)?;
                    if team.people.iter().any(|person| person.email == email) {
                        return Err(Error::Invalid(
                            "Someone with that email is already on the team.",
                        ));
                    }
                    team.invited_again(&email);
                    (email, role, None)
                }
                Action::Reset { id, .. } => {
                    let target = team
                        .people
                        .iter()
                        .find(|person| person.id == id)
                        .ok_or(Error::Invalid("No such team member."))?;
                    (target.email.clone(), target.role, Some(id))
                }
                _ => unreachable!(),
            };
            let secret = secrets::random_secret();
            let expires = now()
                + if reset.is_some() {
                    RESET
                } else {
                    LIFETIME.as_secs() as i64
                };
            let kind = if reset.is_some() { "reset" } else { "accept" };
            if email_link {
                let mailer = mailer.ok_or(Error::Invalid(
                    "Email delivery is not configured. Create a link to share privately.",
                ))?;
                delivery = Some(mailer.prepare(&email, reset.is_some(), &secret, expires)?);
            } else {
                result = json!({"link":format!("/{kind}#{secret}"), "expires":expires});
            }
            team.links.retain(|link| link.email != email);
            team.links.push(Link {
                hash: secrets::hash(&secret),
                issuer,
                email,
                role,
                reset,
                expires,
            });
        }
        Action::Role { ref id, .. } | Action::Remove { ref id } => {
            let index = team
                .people
                .iter()
                .position(|person| person.id == *id)
                .ok_or(Error::Invalid("No such team member."))?;
            if index == position {
                return Err(Error::Invalid(
                    "You cannot remove yourself or change your own role.",
                ));
            }
            let target = &mut team.people[index];
            if let Action::Role { role, .. } = action {
                if target.role != role {
                    target.role = role;
                    disconnect = Some(target.key.clone());
                    if role == Role::Admin {
                        target.promoted();
                    }
                    team.links.retain(|link| link.reset.as_ref() != Some(id));
                    if role != Role::Admin {
                        team.links.retain(|link| link.issuer.as_ref() != Some(id));
                        target.revoke(&mut fleet.hosts, |token| {
                            // An operations or administrator token would work again after a
                            // later promotion.
                            token.host.is_some()
                                || token.operations()
                                || token.administrator()
                                || (role == Role::Viewer && token.devices)
                        });
                    }
                }
            } else {
                target.revoke(&mut fleet.hosts, |_| true);
                team.links
                    .retain(|link| link.email != target.email && link.issuer.as_ref() != Some(id));
                team.remember_removed(index);
                team.people.remove(index);
            }
        }
        _ => unreachable!(),
    }
    Ok((
        delivery.map_or(Reply::Changed(result), Reply::Deliver),
        disconnect,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list of recent attempts is shared by the whole fleet: one address filling it must not
    /// turn away people who sign in from another.
    #[test]
    fn refuses_the_same_tokens_as_before_and_says_what_each_role_may_create() {
        for role in [Role::Admin, Role::Developer, Role::Qa, Role::Viewer] {
            for bits in 0..8 {
                let (host, write, devices) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
                let refused_before = (devices && (host || write || role == Role::Viewer))
                    || (host && role != Role::Admin)
                    || (!host && write && role == Role::Viewer);
                let refusal = token_refusal(role, host, write, devices);
                assert_eq!(
                    refusal.is_some(),
                    refused_before,
                    "{role:?} host={host} write={write} devices={devices}"
                );
                if let Some(refusal) = refusal {
                    assert_ne!(refusal, Error::Forbidden.to_string());
                }
            }
        }
    }

    #[test]
    fn tells_people_when_the_disk_is_full_and_nothing_else_about_a_failed_save() {
        let full = Error::Store(io::Error::from_raw_os_error(libc::ENOSPC));
        assert_eq!(
            full.to_string(),
            "The hub's disk is full; free some space on it and try again."
        );
        let quota = Error::Store(io::Error::from_raw_os_error(libc::EDQUOT));
        assert_eq!(quota.to_string(), full.to_string());
        let other = Error::Store(io::Error::other(
            "Could not write hub.json in the state folder /Users/someone/hub: denied.",
        ));
        assert_eq!(
            other.to_string(),
            "The hub could not save the account change."
        );
    }

    #[test]
    fn one_address_cannot_block_everyone_elses_sign_in() {
        let sign_ins = SignIns::default();
        let stranger = IpAddr::from([192, 0, 2, 4]);
        for number in 0..4096 {
            let _ = sign_ins.attempt(stranger, &format!("nobody-{number}@example.com"));
        }
        let member = sign_ins.attempt(IpAddr::from([198, 51, 100, 7]), "member@example.com");
        assert!(member.is_ok(), "a member's first sign-in: {member:?}");
    }

    fn fail(sign_ins: &SignIns, client: impl Into<Client> + Copy, email: &str, times: u32) {
        for time in 0..times {
            let attempt = sign_ins.attempt(client, email);
            assert!(attempt.is_ok(), "attempt {time} for {email}: {attempt:?}");
        }
    }

    /// Trying other accounts as often pushes an address's oldest attempts out of the table, but
    /// coming back to an account picks up its failures where they were.
    #[test]
    fn trying_other_accounts_does_not_reset_an_accounts_failures() {
        let sign_ins = SignIns::default();
        let stranger = IpAddr::from([192, 0, 2, 4]);
        fail(&sign_ins, stranger, "member@example.com", FREE_ATTEMPTS - 1);
        for number in 0..REMEMBERED_PER_ADDRESS {
            let email = format!("nobody-{number}@example.com");
            fail(&sign_ins, stranger, &email, FREE_ATTEMPTS - 1);
        }
        assert!(
            !lock(&sign_ins.attempts)
                .records
                .contains_key(&(Client::from(stranger), secrets::hash("member@example.com")))
        );
        fail(&sign_ins, stranger, "member@example.com", 1);
        assert!(matches!(
            sign_ins.attempt(stranger, "member@example.com"),
            Err(Error::Busy(_))
        ));
        let elsewhere = IpAddr::from([198, 51, 100, 7]);
        fail(&sign_ins, elsewhere, "member@example.com", 1);
    }

    /// An address whose accounts all wait can still try another one, which pushes out the account
    /// whose wait ends soonest. That account keeps its wait and its failures: coming back to it
    /// gives no earlier try, and its next failure waits longer.
    #[test]
    fn pushing_out_an_account_that_waits_buys_no_tries() {
        let sign_ins = SignIns::default();
        let stranger = IpAddr::from([192, 0, 2, 4]);
        for number in 0..REMEMBERED_PER_ADDRESS {
            fail(
                &sign_ins,
                stranger,
                &format!("nobody-{number}@example.com"),
                FREE_ATTEMPTS,
            );
        }
        fail(&sign_ins, stranger, "another@example.com", 1);
        let pushed_out = (
            Client::from(stranger),
            secrets::hash("nobody-0@example.com"),
        );
        assert!(!lock(&sign_ins.attempts).records.contains_key(&pushed_out));

        assert!(matches!(
            sign_ins.attempt(stranger, "nobody-0@example.com"),
            Err(Error::Busy(seconds)) if seconds > 20
        ));
        let table = lock(&sign_ins.attempts);
        let record = &table.records[&pushed_out];
        assert_eq!(record.count, FREE_ATTEMPTS);
        assert!(record.retry > now() + 20);
    }

    /// An address that has pushed tens of thousands of its own waiting records out of the table
    /// must still find, when it comes back to the account it is after, that account's wait.
    #[test]
    fn filling_the_summary_does_not_end_a_wait() {
        let sign_ins = SignIns::default();
        let stranger = IpAddr::from([192, 0, 2, 4]);
        let mut dummy = 0;
        let mut wait_on = |count: usize| {
            for _ in 0..count {
                let email = format!("nobody-{dummy}@example.com");
                fail(&sign_ins, stranger, &email, FREE_ATTEMPTS);
                dummy += 1;
            }
        };
        // Each of these waits, and pushes out the oldest waiting record of the address.
        wait_on(60_000);
        let mut shortened = Vec::new();
        for target in 0..20 {
            let email = format!("target-{target}@example.com");
            fail(&sign_ins, stranger, &email, FREE_ATTEMPTS);
            let key = (Client::from(stranger), secrets::hash(&email));
            let ends = lock(&sign_ins.attempts).records[&key].retry;
            wait_on(REMEMBERED_PER_ADDRESS);
            assert!(!lock(&sign_ins.attempts).records.contains_key(&key));
            if sign_ins.attempt(stranger, &email).is_ok() && now() < ends {
                shortened.push(target);
            }
        }
        assert!(
            shortened.is_empty(),
            "the waits of {} of 20 accounts ended early: {shortened:?}",
            shortened.len()
        );
    }

    /// A forgotten record gives its failures and its wait back to itself only, never to another
    /// account or address, and keeps them until its time has passed.
    #[test]
    fn a_forgotten_wait_stays_with_its_own_record() {
        let sign_ins = SignIns::default();
        let mut table = lock(&sign_ins.attempts);
        let time = now();
        let key = |address: [u8; 4], email: &str| {
            (Client::from(IpAddr::from(address)), secrets::hash(email))
        };
        let first = key([192, 0, 2, 4], "member@example.com");
        let waiting = Attempts {
            count: FREE_ATTEMPTS + 2,
            retry: time + 600,
            expires: time + BLOCK,
            serial: 0,
        };
        table.forgotten.remember(&first, &waiting, time).unwrap();
        for other in [
            key([192, 0, 2, 4], "nobody@example.com"),
            key([192, 0, 2, 5], "member@example.com"),
        ] {
            assert_eq!(table.forgotten.take(&other, time), None);
        }
        let kept = table.forgotten.take(&first, time).unwrap();
        assert_eq!((kept.count, kept.retry), (waiting.count, waiting.retry));

        table.forgotten.remember(&first, &waiting, time).unwrap();
        assert_eq!(table.forgotten.take(&first, time + BLOCK), None);
        table.forgotten.remember(&first, &waiting, time).unwrap();
        table.forgotten.clear(&first);
        assert_eq!(table.forgotten.take(&first, time), None);
    }

    /// When every record the summary keeps still waits, a record that waits is not pushed out to
    /// make room for one more: the address that tries yet another account is refused instead, and
    /// the account it is after keeps its wait. Another address still signs in, and records that no
    /// longer wait make room again.
    #[test]
    fn a_full_summary_refuses_rather_than_forgets_a_wait() {
        let sign_ins = SignIns::default();
        let capacity = 2 * REMEMBERED_PER_ADDRESS;
        lock(&sign_ins.attempts).forgotten.capacity = capacity;
        let stranger = IpAddr::from([192, 0, 2, 4]);
        fail(&sign_ins, stranger, "member@example.com", FREE_ATTEMPTS);
        // With the target, these fill the address's places in the table and every place in the
        // summary, and all of them wait.
        for number in 0..REMEMBERED_PER_ADDRESS + capacity - 1 {
            let email = format!("nobody-{number}@example.com");
            fail(&sign_ins, stranger, &email, FREE_ATTEMPTS);
        }
        let target = (Client::from(stranger), secrets::hash("member@example.com"));
        {
            let table = lock(&sign_ins.attempts);
            assert_eq!(table.forgotten.records.len(), capacity);
            let kept = table.forgotten.records[&table.forgotten.id(&target)];
            assert!(kept.retry > now());
        }
        assert!(matches!(
            sign_ins.attempt(stranger, "another@example.com"),
            Err(Error::Busy(seconds)) if seconds > 0
        ));
        assert!(matches!(
            sign_ins.attempt(stranger, "member@example.com"),
            Err(Error::Busy(_))
        ));
        let elsewhere = IpAddr::from([198, 51, 100, 7]);
        fail(&sign_ins, elsewhere, "member@example.com", 1);

        let mut table = lock(&sign_ins.attempts);
        let later = table
            .forgotten
            .records
            .values()
            .map(|kept| kept.retry)
            .max();
        let later = later.unwrap();
        let next = Attempts {
            count: FREE_ATTEMPTS,
            retry: later + 30,
            expires: later + BLOCK,
            serial: 0,
        };
        let another = (Client::from(stranger), secrets::hash("another@example.com"));
        assert_eq!(table.forgotten.remember(&another, &next, later), Ok(()));
        assert!(table.forgotten.take(&another, later).is_some());
    }

    /// The /64 networks of one IPv6 /48 share its turns at password work, and other addresses
    /// keep theirs.
    #[tokio::test]
    async fn the_networks_of_one_ipv6_48_share_its_turns() {
        let sign_ins = SignIns::default();
        let network =
            |number: u16| Client::from(IpAddr::from([0x2001, 0xdb8, 0, number, 0, 0, 0, 1]));
        let mut held = Vec::new();
        for number in 0..ADDRESS_WORK as u16 {
            held.push(sign_ins.stranger_turn(network(number)).await.unwrap());
        }
        let next = network(ADDRESS_WORK as u16);
        let waiting = tokio::time::timeout(Duration::from_millis(50), sign_ins.stranger_turn(next));
        assert!(
            waiting.await.is_err(),
            "another /64 of the same /48 got a turn"
        );
        let elsewhere = Client::from(IpAddr::from([0x2001, 0xdb8, 1, 0, 0, 0, 0, 1]));
        assert!(sign_ins.stranger_turn(elsewhere).await.is_some());
    }

    /// When many addresses fill the table, the attempt with the fewest failures, the oldest first,
    /// makes room, and accounts that wait are the last to go.
    #[test]
    fn a_full_table_makes_room_for_a_new_address() {
        let sign_ins = SignIns::default();
        let waiting = IpAddr::from([203, 0, 113, 9]);
        fail(&sign_ins, waiting, "member@example.com", FREE_ATTEMPTS);
        for address in 0..=REMEMBERED / REMEMBERED_PER_ADDRESS {
            let address = IpAddr::from([10, 0, (address >> 8) as u8, address as u8]);
            for number in 0..REMEMBERED_PER_ADDRESS {
                fail(
                    &sign_ins,
                    address,
                    &format!("nobody-{number}@example.com"),
                    1,
                );
            }
        }
        assert_eq!(lock(&sign_ins.attempts).records.len(), REMEMBERED);
        fail(
            &sign_ins,
            IpAddr::from([198, 51, 100, 7]),
            "member@example.com",
            1,
        );
        assert!(matches!(
            sign_ins.attempt(waiting, "member@example.com"),
            Err(Error::Busy(_))
        ));
    }

    /// A site's IPv6 addresses share one /64, and an IPv4 address counts the same however it is
    /// written.
    #[test]
    fn ipv6_addresses_count_by_their_64_bit_network() {
        let client = |text: &str| Client::from(text.parse::<IpAddr>().unwrap());
        assert_eq!(
            client("2001:db8::1"),
            client("2001:db8::ffff:ffff:ffff:ffff")
        );
        assert_ne!(client("2001:db8::1"), client("2001:db8:0:1::1"));
        assert_eq!(client("::ffff:192.0.2.4"), client("192.0.2.4"));
        assert_ne!(client("192.0.2.4"), client("192.0.2.5"));

        let sign_ins = SignIns::default();
        fail(
            &sign_ins,
            client("2001:db8::1"),
            "member@example.com",
            FREE_ATTEMPTS,
        );
        assert!(
            sign_ins
                .attempt(client("2001:db8::2"), "member@example.com")
                .is_err()
        );
        assert!(
            sign_ins
                .attempt(client("2001:db8:0:1::2"), "member@example.com")
                .is_ok()
        );
    }

    /// Requests a trusted proxy passed on without an address are limited per account only: many
    /// accounts that wait must not keep a member behind the same proxy out.
    #[test]
    fn requests_without_an_address_are_limited_per_account_only() {
        let sign_ins = SignIns::default();
        for number in 0..REMEMBERED_PER_ADDRESS * 2 {
            fail(
                &sign_ins,
                Client::Unknown,
                &format!("nobody-{number}@example.com"),
                FREE_ATTEMPTS,
            );
        }
        fail(&sign_ins, Client::Unknown, "member@example.com", 1);
        assert!(matches!(
            sign_ins.attempt(Client::Unknown, "nobody-0@example.com"),
            Err(Error::Busy(_))
        ));
    }

    /// One address gets only some of the turns at password work, and the rest of the hub's turns
    /// stay free for other addresses; a member's turn never waits for strangers.
    #[tokio::test]
    async fn one_address_cannot_take_every_turn() {
        let sign_ins = SignIns::default();
        let stranger = Client::from(IpAddr::from([192, 0, 2, 4]));
        let mut held = Vec::new();
        for _ in 0..ADDRESS_WORK {
            held.push(sign_ins.stranger_turn(stranger).await.unwrap());
        }
        let waiting =
            tokio::time::timeout(Duration::from_millis(50), sign_ins.stranger_turn(stranger)).await;
        assert!(waiting.is_err(), "a third turn for the same address");
        for _ in ADDRESS_WORK..STRANGER_WORK {
            let other = Client::from(IpAddr::from([198, 51, 100, held.len() as u8]));
            held.push(sign_ins.stranger_turn(other).await.unwrap());
        }
        let names: Vec<_> = (0..MEMBER_WORK)
            .map(|number| format!("member-{number}"))
            .collect();
        let _members: Vec<_> =
            futures_util::future::join_all(names.iter().map(|name| sign_ins.member_turn(name)))
                .await
                .into_iter()
                .map(Option::unwrap)
                .collect();
        held.truncate(1);
        sign_ins.stranger_turn(stranger).await.unwrap();
        drop(held);
        sign_ins.sweep();
        assert!(lock(&sign_ins.addresses).is_empty());
    }

    /// Addresses that have failed get only the turns any address may have. One with no failure
    /// on record gets the turn kept for it at once, however many requests from failing addresses
    /// wait. A sign-in that works takes an address off the record when all its failures were at
    /// that account, and a /64 that fails puts its whole /48 on it.
    #[tokio::test]
    async fn addresses_that_keep_failing_cannot_take_the_kept_turn() {
        use futures_util::FutureExt;
        let sign_ins = SignIns::default();
        let failing = (0..100u8)
            .map(|number| Client::from(IpAddr::from([198, 51, 100, number])))
            .collect::<Vec<_>>();
        for (number, client) in failing.iter().enumerate() {
            fail(
                &sign_ins,
                *client,
                &format!("nobody-{number}@example.com"),
                1,
            );
        }
        let mut held = Vec::new();
        let mut waiting = Vec::new();
        for client in &failing {
            for _ in 0..ADDRESS_WORK {
                let mut turn = Box::pin(sign_ins.stranger_turn(*client));
                match (&mut turn).now_or_never() {
                    Some(turn) => held.push(turn.unwrap()),
                    None => waiting.push(turn),
                }
            }
        }
        assert_eq!(held.len(), STRANGER_WORK - CLEAN_WORK);
        let member = Client::from(IpAddr::from([203, 0, 113, 7]));
        let turn = tokio::time::timeout(Duration::from_millis(50), sign_ins.stranger_turn(member));
        assert!(
            turn.await.is_ok_and(|turn| turn.is_some()),
            "a member waited behind {} requests from addresses that failed",
            waiting.len()
        );

        sign_ins.clear(failing[0], "nobody-0@example.com");
        let network =
            |number: u16| Client::from(IpAddr::from([0x2001, 0xdb8, 0, number, 0, 0, 0, 1]));
        fail(&sign_ins, network(1), "member@example.com", 1);
        let table = lock(&sign_ins.attempts);
        assert!(!table.failing.failing(failing[0], now()));
        assert!(table.failing.failing(failing[1], now()));
        assert!(table.failing.failing(network(2).queue(), now()));
        assert!(!table.failing.failing(member, now()));
    }

    /// Review finding: someone with one account of their own, at an address that keeps failing at
    /// other people's accounts, must not get the turn kept for clean addresses back by signing in
    /// to that account between guesses. The failures at the other accounts are still on record.
    #[test]
    fn signing_in_to_ones_own_account_does_not_clear_failures_at_others() {
        let sign_ins = SignIns::default();
        let stranger = Client::from(IpAddr::from([192, 0, 2, 4]));
        fail(&sign_ins, stranger, "member@example.com", 2);
        assert!(lock(&sign_ins.attempts).failing.failing(stranger, now()));
        // The stranger's own account: an attempt with the right password, then the clear that a
        // sign-in that works makes (as `apply` does for `SignIn` and `SignOutOthers`).
        fail(&sign_ins, stranger, "own@example.com", 1);
        sign_ins.clear(stranger, "own@example.com");
        let table = lock(&sign_ins.attempts);
        assert!(
            table
                .records
                .contains_key(&(stranger, secrets::hash("member@example.com"))),
            "the failures at the other account are still on record"
        );
        assert!(
            table.failing.failing(stranger, now()),
            "a sign-in to its own account took an address that keeps failing at another account \
             off the record, so it may take the turn kept for clean addresses again"
        );
    }

    /// One member gets one of the turns at account changes however many changes they send: the
    /// others are free for other members at once, the member's next change waits for their own
    /// turn and is refused after the bounded wait, and a member who is done leaves no queue.
    #[tokio::test(start_paused = true)]
    async fn one_member_cannot_take_every_turn_at_account_changes() {
        let sign_ins = SignIns::default();
        let held = sign_ins.member_turn("busy").await.unwrap();
        let mut others = Vec::new();
        for number in 1..MEMBER_WORK {
            let name = format!("other-{number}");
            let turn = sign_ins.member_turn(&name);
            let turn = tokio::time::timeout(Duration::from_millis(1), turn).await;
            others.push(turn.expect("another member's turn waited").unwrap());
        }
        let started = tokio::time::Instant::now();
        assert!(sign_ins.member_turn("busy").await.is_none());
        assert_eq!(started.elapsed(), WORK_WAIT);
        // The member's own turn is free again and takes the last of the hub's; a fifth member waits.
        drop(held);
        let (again, late) =
            tokio::join!(sign_ins.member_turn("busy"), sign_ins.member_turn("late"));
        assert!(again.is_some(), "the turn the same member gave back");
        assert!(
            late.is_none(),
            "a fifth member got a turn while four were taken"
        );
        drop((again, others));
        sign_ins.sweep();
        assert!(lock(&sign_ins.member_queues).is_empty());
    }

    /// A member whose own turn is taken keeps a few changes waiting for it, in the order sent, and
    /// any more are refused at once instead of after the bounded wait. Other members go on.
    #[tokio::test(start_paused = true)]
    async fn a_member_with_a_full_queue_is_refused_at_once() {
        use futures_util::FutureExt;
        let sign_ins = SignIns::default();
        let held = sign_ins.member_turn("busy").await.unwrap();
        let mut waiting: Vec<_> = (0..ONE_MEMBER_WAITING)
            .map(|_| Box::pin(sign_ins.member_turn("busy")))
            .collect();
        for turn in &mut waiting {
            assert!(turn.now_or_never().is_none(), "the change did not wait");
        }
        let started = tokio::time::Instant::now();
        assert!(sign_ins.member_turn("busy").await.is_none());
        assert_eq!(started.elapsed(), Duration::ZERO, "the refusal waited");
        let other = sign_ins.member_turn("other").now_or_never();
        assert!(other.flatten().is_some(), "another member waited");

        drop(held);
        let first = waiting.remove(0).await.unwrap();
        assert!(
            sign_ins.member_turn("busy").now_or_never().is_none(),
            "with a place free again, the next change waits instead of being refused"
        );
        drop(first);
        for turn in waiting {
            assert!(turn.await.is_some());
        }
        sign_ins.sweep();
        assert!(lock(&sign_ins.member_queues).is_empty());
    }

    /// A full queue answers within the bounded wait rather than holding the request.
    #[tokio::test(start_paused = true)]
    async fn a_turn_is_refused_after_the_bounded_wait() {
        let sign_ins = SignIns::default();
        let stranger = Client::from(IpAddr::from([192, 0, 2, 4]));
        let _held = futures_util::future::join_all(
            (0..ADDRESS_WORK).map(|_| sign_ins.stranger_turn(stranger)),
        )
        .await;
        let started = tokio::time::Instant::now();
        assert!(sign_ins.stranger_turn(stranger).await.is_none());
        assert_eq!(started.elapsed(), WORK_WAIT);
    }

    /// Members behind one NAT, or behind a proxy the hub does not trust, share an address with
    /// whoever else is there: one of them sending wrong passwords to many made-up accounts must
    /// not keep the others from signing in.
    #[test]
    fn a_stranger_sharing_an_address_cannot_lock_its_members_out() {
        let sign_ins = SignIns::default();
        let shared = IpAddr::from([192, 0, 2, 4]);
        for number in 0..REMEMBERED_PER_ADDRESS {
            let email = format!("nobody-{number}@example.com");
            fail(&sign_ins, shared, &email, FREE_ATTEMPTS);
        }
        let member = sign_ins.attempt(shared, "member@example.com");
        assert!(
            member.is_ok(),
            "a member's first sign-in from the shared address: {member:?}"
        );
    }

    /// Anyone given an IPv6 /48 has 65,536 /64 networks. Moving to the next one must not give one
    /// account five more guesses each time.
    #[test]
    fn rotating_ipv6_networks_does_not_multiply_guesses_at_one_account() {
        let sign_ins = SignIns::default();
        let mut guesses = 0;
        for network in 0..256u16 {
            let client = IpAddr::from([0x2001, 0xdb8, 0, network, 0, 0, 0, 1]);
            while sign_ins.attempt(client, "member@example.com").is_ok() {
                guesses += 1;
            }
        }
        assert!(
            guesses <= 10 * FREE_ATTEMPTS,
            "{guesses} guesses at one account from one /48 without waiting"
        );
    }

    /// A reverse proxy nobody listed sends every request from one address, so the log names it
    /// once. Clients of a hub with no proxy can write forwarding headers too: only the first few
    /// addresses are named, so they cannot fill the log.
    #[test]
    fn an_unlisted_proxy_is_named_once_and_only_the_first_few_addresses_are() {
        let sign_ins = SignIns::default();
        let proxy = IpAddr::from([172, 18, 0, 3]);
        assert!(sign_ins.first_unlisted(proxy));
        assert!(!sign_ins.first_unlisted(proxy));
        for last in 1..UNLISTED_WARNINGS as u8 {
            assert!(sign_ins.first_unlisted(IpAddr::from([192, 0, 2, last])));
        }
        assert!(!sign_ins.first_unlisted(IpAddr::from([192, 0, 2, 200])));
        assert!(!sign_ins.first_unlisted(proxy));
    }
}
