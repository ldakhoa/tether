use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::net::IpAddr;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::pbkdf2::{self, PBKDF2_HMAC_SHA512};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::fleet::{Shared, now};
use crate::secrets;
use crate::store::{Fleet, HostRecord, StateDir, slug};

pub const LIFETIME: Duration = Duration::from_secs(7 * 86400);
const RESET: i64 = 2 * 3600;
const WORK: NonZeroU32 = NonZeroU32::new(220_000).unwrap();
const BLOCK: i64 = 15 * 60;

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
    disconnect_grace: Option<u64>,
    #[serde(default)]
    devices: BTreeMap<String, Display>,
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
        if text.chars().count() < 8 || text.len() > 1024 {
            return Err(Error::Invalid(
                "Use a password with at least 8 characters and at most 1,024 bytes.",
            ));
        }
        let salt = secrets::random_secret();
        let mut bytes = [0; 64];
        pbkdf2::derive(
            PBKDF2_HMAC_SHA512,
            WORK,
            salt.as_bytes(),
            text.as_bytes(),
            &mut bytes,
        );
        Ok(Self {
            salt,
            digest: URL_SAFE_NO_PAD.encode(bytes),
            iterations: WORK,
        })
    }

    fn matches(&self, text: &str) -> bool {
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
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("Sign in to your fleet account to continue.")]
    SignedOut,
    #[error("Only a fleet administrator can do that.")]
    Forbidden,
    #[error("This fleet already has an administrator.")]
    Initialized,
    #[error("The email or password is incorrect.")]
    Credentials,
    #[error("Too many attempts. Try again later.")]
    Busy(u32),
    #[error("This link is invalid or has expired. Ask your administrator for a new one.")]
    Expired,
    #[error("The hub could not save the account change.")]
    Store(#[from] io::Error),
}

pub struct SignIns {
    pub slots: Arc<Semaphore>,
    attempts: Mutex<HashMap<(IpAddr, String), Attempts>>,
}

#[derive(Default)]
struct Attempts {
    expires: i64,
    retry: i64,
    count: u32,
}

impl Default for SignIns {
    fn default() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(4)),
            attempts: Mutex::default(),
        }
    }
}

impl SignIns {
    fn attempt(&self, peer: IpAddr, email: &str) -> Result<(), Error> {
        let time = now();
        let mut attempts = self
            .attempts
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        attempts.retain(|_, record| record.expires > time);
        let key = (peer, secrets::hash(email));
        if attempts.len() >= 4096 && !attempts.contains_key(&key) {
            return Err(Error::Busy(60));
        }
        let record = attempts.entry(key).or_default();
        if time < record.retry {
            return Err(Error::Busy((record.retry - time) as u32));
        }
        record.count += 1;
        if record.count >= 5 {
            record.retry = time + (30_i64 << (record.count - 5).min(5)).min(BLOCK);
        }
        record.expires = time + BLOCK;
        Ok(())
    }

    fn clear(&self, peer: IpAddr, email: &str) {
        self.attempts
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&(peer, secrets::hash(email)));
    }
}

fn address(raw: &str) -> Result<String, Error> {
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
        json!({"id":self.id, "name":self.name, "email":self.email, "role":self.role, "joined":self.joined})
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
        });
        Ok(key)
    }

    pub fn settings(&self, key: &str) -> Result<Value, Error> {
        let person = self.person(key)?;
        let mut result = json!({"profile":person.summary(), "workspace":self.workspace});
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
        }
        result["tokens"] = person.tokens.iter().map(|token| json!({
            "id":token.id, "name":token.name, "created":token.created, "host":token.host, "write":token.write,
            "devices":token.devices, "expires":token.expires, "expired":token.expires.is_some_and(|until| until <= now()),
        })).collect();
        Ok(result)
    }

    pub fn workspace(&self) -> &str {
        &self.workspace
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

    pub fn actor(&self, key: &str) -> Option<crate::library::Actor> {
        let person = self.person(key).ok()?;
        Some(crate::library::Actor {
            id: person.id.clone(),
            token_id: None,
            name: person.name.clone(),
            role: person.role,
        })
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

    pub(crate) fn device_token_id(&self, hash: &str) -> Option<&str> {
        self.scoped_key(hash, false, true).map(|(_, id)| id)
    }

    pub(crate) fn mac_token_ids(&self) -> impl Iterator<Item = (&str, &str)> {
        self.people
            .iter()
            .filter(|owner| owner.role == Role::Admin)
            .flat_map(|owner| owner.tokens.iter())
            .filter(|token| token.host.is_some() && token.expires.is_none_or(|until| until > now()))
            .map(|token| (token.hash.as_str(), token.id.as_str()))
    }

    pub fn device_key(&self, hash: &str) -> Option<&str> {
        self.scoped_key(hash, false, true).map(|(key, _)| key)
    }

    fn scoped_key(&self, hash: &str, write: bool, devices: bool) -> Option<(&str, &str)> {
        self.people.iter().find_map(|owner| {
            owner
                .tokens
                .iter()
                .find(|token| {
                    token.host.is_none()
                        && token.hash == hash
                        && token.expires.is_none_or(|until| until > now())
                        && (!write || (token.write && owner.role != Role::Viewer))
                        && (!devices || (token.devices && owner.role != Role::Viewer))
                })
                .map(|token| (owner.key.as_str(), token.id.as_str()))
        })
    }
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
    Profile {
        name: String,
    },
    SaveDeviceView {
        member: String,
        name: String,
        filters: DeviceFilters,
        replace: Option<String>,
    },
    DeleteDeviceView {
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
    DisconnectGrace {
        seconds: u64,
    },
    ResetDisconnectGrace,
    Invite {
        email: String,
        role: Role,
    },
    RevokeInvitation {
        id: String,
    },
    RevokeReset {
        id: String,
    },
    Reset {
        id: String,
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
    },
    Revoke {
        id: String,
    },
}

pub enum Reply {
    SignedIn(String),
    Changed(Value),
}

pub fn apply(
    shared: &Shared,
    action: Action,
    cookie: Option<&str>,
    local: bool,
    peer: IpAddr,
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
        Ok(actor)
    };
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
                let _ = Password::new(&password);
                return Err(Error::Credentials);
            };
            if !person.password.matches(&password) {
                return Err(Error::Credentials);
            }
            shared.sign_ins.clear(peer, &email);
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
                    person.key = secrets::random_secret();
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
        Action::Password { current, password } => {
            let actor = authenticate(&current)?;
            let digest = Password::new(&password)?;
            state.update(|fleet| {
                let person = fleet
                    .team
                    .people
                    .iter_mut()
                    .find(|person| person.key == actor)
                    .ok_or(Error::SignedOut)?;
                person.password = digest;
                person.key = secrets::random_secret();
                fleet
                    .team
                    .links
                    .retain(|link| link.reset.as_ref() != Some(&person.id));
                Ok::<_, Error>(person.key.clone())
            })?
        }
        other => {
            let actor = actor.ok_or(Error::SignedOut)?;
            let (body, disconnect) = state.update(|fleet| change(fleet, actor, other))?;
            shared.refresh();
            if let Some(key) = disconnect {
                shared.disconnect_member(&key);
            }
            return Ok(Reply::Changed(body));
        }
    };
    shared.refresh();
    shared.fleet().team.person(&key)?;
    Ok(Reply::SignedIn(key))
}

fn change(
    fleet: &mut Fleet,
    actor: &str,
    action: Action,
) -> Result<(Value, Option<String>), Error> {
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
    team.links.retain(|link| link.expires > now());
    match action {
        Action::Profile { name } => person.name = label(&name)?,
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
        } => {
            if devices && (host || write || person.role == Role::Viewer) {
                return Err(Error::Forbidden);
            }
            if host && person.role != Role::Admin {
                return Err(Error::Forbidden);
            }
            if !host && write && person.role == Role::Viewer {
                return Err(Error::Forbidden);
            }
            if days.is_some_and(|days| !(1..=365).contains(&days)) {
                return Err(Error::Invalid(
                    "Choose a lifetime of 1 to 365 days, or no expiration.",
                ));
            }
            let name = label(&name)?;
            if person.tokens.len() >= 100 {
                return Err(Error::Invalid("Revoke an old token before adding another."));
            }
            let secret = if host {
                secrets::host_token()
            } else {
                format!("thub_api_{}", secrets::random_secret())
            };
            let hash = secrets::hash(&secret);
            let host_id = if host {
                let id = slug(&name).ok_or(Error::Invalid(
                    "Use a Mac name with at least one letter or digit.",
                ))?;
                if fleet.hosts.iter().any(|record| record.id == id) {
                    return Err(Error::Invalid("That Mac name is already taken."));
                }
                fleet.hosts.push(HostRecord {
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
            person.tokens.push(Token {
                name,
                created: Some(created),
                id: identifier(),
                hash,
                host: host_id,
                write: !host && write,
                devices,
                expires: days.map(|days| created + i64::from(days) * 86400),
            });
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
        Action::Invite { .. } | Action::Reset { .. } => {
            let issuer = Some(person.id.clone());
            let (email, role, reset) = match action {
                Action::Invite { email, role } => {
                    let email = address(&email)?;
                    if team.people.iter().any(|person| person.email == email) {
                        return Err(Error::Invalid(
                            "Someone with that email is already on the team.",
                        ));
                    }
                    (email, role, None)
                }
                Action::Reset { id } => {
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
            team.links.retain(|link| link.email != email);
            team.links.push(Link {
                hash: secrets::hash(&secret),
                issuer,
                email,
                role,
                reset,
                expires,
            });
            result = json!({"link":format!("/{kind}#{secret}"), "expires":expires});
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
                    team.links.retain(|link| link.reset.as_ref() != Some(id));
                    if role != Role::Admin {
                        team.links.retain(|link| link.issuer.as_ref() != Some(id));
                        target.revoke(&mut fleet.hosts, |token| {
                            token.host.is_some() || (role == Role::Viewer && token.devices)
                        });
                    }
                }
            } else {
                target.revoke(&mut fleet.hosts, |_| true);
                team.links
                    .retain(|link| link.email != target.email && link.issuer.as_ref() != Some(id));
                team.people.remove(index);
            }
        }
        _ => unreachable!(),
    }
    Ok((result, disconnect))
}
