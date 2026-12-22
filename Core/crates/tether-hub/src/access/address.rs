//! Publishes the hub's address as a DNS record, for a hub on a private network whose name would
//! otherwise need a record made by hand. Off unless the operator asks for it.
//!
//! The hub changes and deletes only the record it wrote itself. `access-address.json` keeps that
//! record's id and value, and a random mark that is also in the record's comment. It is written
//! before every change, so a run that ends at any point leaves enough for the next one to find
//! the record again.
use std::net::IpAddr;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::dns::{Dns, Provider};
use super::provider::{Client, Reach, Record, Zone, certain, kind};
use super::{Origin, Settings};
use crate::secrets::{operator_file, random_secret};
use crate::store::write_json;

#[cfg(test)]
mod tests;

const FILE: &str = "access-address.json";
const COMMENT: &str = "Tether Fleet hub address";

const STATE: &str =
    "Check access-address.json and the permissions on your private hub state folder.";
const NONE: &str = "Give --address, or name the hub's own address with --https.";
const DIFFERENT: &str =
    "The hub listens on the --https address. Leave --address out or give the same one.";
const NEVER: &str = "Give an address other machines can use. Loopback, link-local and reserved ones are not published.";
const SHARED: &str = "This address is in the shared range 100.64.0.0/10, which some overlay networks use. Add --allow-shared-range to publish it.";
const PUBLIC: &str = "This is a public address, so the name would lead strangers to the hub. Add --public to publish it.";
const ELSEWHERE: &str = "This hub wrote its record for another name or provider. Remove it first with publish-address --remove and the earlier settings. If that record is gone, delete access-address.json.";
const EDITED: &str =
    "The record this hub wrote was changed at the DNS provider. It was left as it is.";
const ALIAS: &str =
    "The name already points elsewhere with a CNAME, ALIAS or NS record. Nothing was changed.";
const PROXIED: &str =
    "The name already has a record behind the provider's proxy. Nothing was changed.";
const OTHER: &str = "The name already has a record with another address. Nothing was changed.";
const SEVERAL: &str = "The name already has several address records. Nothing was changed.";
const BESIDE: &str =
    "The name now has another address record beside this hub's. Remove one of them.";
const FAMILY: &str =
    "The address changed between IPv4 and IPv6. Use publish-address --remove, then publish again.";

pub(super) const VISIBLE: &str = "Everyone who knows the name will be able to look up this address in public DNS, also when it is a private one.";

/// What an operator allows on the command line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddressOptions {
    pub address: Option<String>,
    /// `--allow-shared-range`
    pub shared: bool,
    pub public: bool,
}

/// The address to publish: the one the hub's own HTTPS listens on, or the given one.
pub(super) fn choose(
    settings: &Settings,
    options: &AddressOptions,
) -> Result<IpAddr, &'static str> {
    let parse = |text: &str| text.trim().parse::<IpAddr>().map_err(|_| NEVER);
    // On loopback the hub is behind something else on this machine, whose address is given.
    let own = settings
        .get("https")
        .map(parse)
        .transpose()?
        .filter(|address| !address.is_loopback());
    let given = options.address.as_deref().map(parse).transpose()?;
    let address = match (own, given) {
        (Some(own), Some(given)) if own != given => return Err(DIFFERENT),
        (Some(address), _) | (None, Some(address)) => address,
        (None, None) => return Err(NONE),
    };
    let (private, shared) = match address {
        IpAddr::V4(ip) => (ip.is_private(), matches!(ip.octets(), [100, 64..=127, ..])),
        IpAddr::V6(ip) => (ip.is_unique_local(), false),
    };
    if private || shared && options.shared {
        Ok(address)
    } else if shared {
        Err(SHARED)
    } else if !crate::public_https::public(address) {
        Err(NEVER)
    } else if options.public {
        Ok(address)
    } else {
        Err(PUBLIC)
    }
}

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Owned {
    /// The provider's id. None while the hub does not know whether its record was created.
    id: Option<String>,
    mark: String,
    value: IpAddr,
    /// The value of a change that was asked for and not confirmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next: Option<IpAddr>,
}

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Last {
    at: i64,
    problem: Option<String>,
}

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct State {
    version: u32,
    name: String,
    provider: Provider,
    record: Option<Owned>,
    last: Option<Last>,
}

fn load(dir: &Path) -> Result<Option<State>, &'static str> {
    let path = dir.join(FILE);
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_file() => {}
        _ => return Err(STATE),
    }
    let bytes = operator_file(&path, true, 16 * 1024).ok_or(STATE)?;
    let state: State = serde_json::from_slice(&bytes).map_err(|_| STATE)?;
    if state.version != 1 {
        return Err(STATE);
    }
    Ok(Some(state))
}

fn save(dir: &Path, state: &State) -> Result<(), &'static str> {
    write_json(&dir.join(FILE), state).map_err(|_| STATE)
}

/// What `access status` shows of the record. None when publishing was never used.
pub(super) fn view(dir: &Path) -> Option<Value> {
    match load(dir) {
        Ok(None) => None,
        Ok(Some(state)) => Some(json!({
            "name": state.name,
            "provider": state.provider.name(),
            "published": state.record.as_ref().filter(|r| r.id.is_some()).map(|r| r.value),
            "checked": state.last.as_ref().map(|last| last.at),
            "problem": state.last.as_ref().and_then(|last| last.problem.as_ref()),
        })),
        Err(problem) => Some(json!({"name":null,"provider":null,"published":null,
            "checked":null,"problem":problem})),
    }
}

/// The same for a person, a line each.
pub(super) fn lines(view: &Value) -> String {
    let mut text = match (view["published"].as_str(), view["name"].as_str()) {
        (Some(address), Some(name)) => format!("Address record of this hub: {name} → {address}\n"),
        _ => "Address record of this hub: none\n".to_owned(),
    };
    if let Some(problem) = view["problem"].as_str() {
        text.push_str(&format!("Address problem: {problem}\n"));
    }
    text
}

enum Ours<'a> {
    Missing,
    Found(&'a Record),
    Changed,
}

fn ours<'a>(rows: &'a [Record], owned: Option<&Owned>) -> Ours<'a> {
    let Some(owned) = owned else {
        return Ours::Missing;
    };
    let row = rows.iter().find(|row| match &owned.id {
        Some(id) => row.id == *id,
        None => row.comment == owned.mark,
    });
    match row {
        None => Ours::Missing,
        Some(row)
            if !row.proxied
                && row
                    .address()
                    .is_some_and(|v| v == owned.value || Some(v) == owned.next) =>
        {
            Ours::Found(row)
        }
        Some(_) => Ours::Changed,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Create,
    /// The id of this hub's record and the address it has now.
    Change(String, IpAddr),
    /// The wanted record is there; the id when it is this hub's own.
    Keep(Option<String>),
}

fn decide(rows: &[Record], owned: Option<&Owned>, wanted: IpAddr) -> Result<Step, &'static str> {
    match ours(rows, owned) {
        Ours::Changed => Err(EDITED),
        Ours::Found(_) if rows.len() > 1 => Err(SEVERAL),
        Ours::Found(row) => match row.address() {
            Some(value) if value == wanted => Ok(Step::Keep(Some(row.id.clone()))),
            Some(value) if value.is_ipv4() == wanted.is_ipv4() => {
                Ok(Step::Change(row.id.clone(), value))
            }
            _ => Err(FAMILY),
        },
        Ours::Missing => match rows {
            [] => Ok(Step::Create),
            [row] if row.proxied => Err(PROXIED),
            [row] => match row.address() {
                Some(value) if value == wanted => Ok(Step::Keep(None)),
                Some(_) => Err(OTHER),
                None => Err(ALIAS),
            },
            rows if rows.iter().any(|row| row.address().is_none()) => Err(ALIAS),
            _ => Err(SEVERAL),
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Created,
    Changed,
    Unchanged,
    /// The wanted record is there already and is not this hub's.
    Present,
    Removed,
    Nothing,
}

impl Outcome {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Changed => "changed",
            Self::Unchanged => "unchanged",
            Self::Present => "already-there",
            Self::Removed => "removed",
            Self::Nothing => "nothing-to-remove",
        }
    }
}

/// The provider's side of one run.
struct Session<'a> {
    dir: &'a Path,
    name: &'a str,
    client: Client,
    zone: Zone,
    state: State,
}

impl<'a> Session<'a> {
    async fn open(
        dir: &'a Path,
        origin: &'a Origin,
        dns: &Dns,
        reach: &Reach,
    ) -> Result<Self, &'static str> {
        let state = state(dir, origin, dns)?;
        let client = dns.client(reach)?;
        let zone = client.zone(&origin.host).await?;
        Ok(Self {
            dir,
            name: &origin.host,
            client,
            zone,
            state,
        })
    }

    /// The records at the name that decide where it leads.
    async fn rows(&self) -> Result<Vec<Record>, &'static str> {
        let mut rows = self.client.records(&self.zone, self.name).await?;
        rows.retain(|row| match row.kind.as_str() {
            "A" | "AAAA" | "CNAME" | "ALIAS" => true,
            // The zone's own name servers are listed at its top by some providers.
            "NS" => !self.zone.is_apex(self.name),
            _ => false,
        });
        Ok(rows)
    }

    fn keep(&mut self, record: Owned) -> Result<(), &'static str> {
        if self.state.record.as_ref() == Some(&record) {
            return Ok(());
        }
        self.state.record = Some(record);
        save(self.dir, &self.state)
    }

    async fn create(&mut self, wanted: IpAddr) -> Result<Outcome, &'static str> {
        // A create that was never confirmed may still arrive, so its mark is used again.
        let pending = match self.state.record.take() {
            Some(record) if record.id.is_none() => Owned {
                next: Some(wanted),
                ..record
            },
            _ => Owned {
                id: None,
                mark: format!("{COMMENT} {}", random_secret()),
                value: wanted,
                next: None,
            },
        };
        self.keep(pending.clone())?;
        let answer = self
            .client
            .create(&self.zone, self.name, wanted, &pending.mark)
            .await;
        if let Ok(id) = &answer {
            self.keep(confirmed(&pending, id, wanted))?;
        }
        let rows = match self.rows().await {
            Ok(rows) => rows,
            Err(problem) => return answer.map(|_| Outcome::Created).map_err(|_| problem),
        };
        match (ours(&rows, self.state.record.as_ref()), answer) {
            (Ours::Found(row), _) if row.address() == Some(wanted) => {
                let id = row.id.clone();
                let alone = rows.len() == 1;
                self.keep(confirmed(&pending, &id, wanted))?;
                if alone {
                    Ok(Outcome::Created)
                } else {
                    Err(BESIDE)
                }
            }
            (_, Ok(_)) => Ok(Outcome::Created),
            (_, Err(problem)) => {
                if certain(problem) {
                    self.state.record = None;
                    save(self.dir, &self.state)?;
                }
                Err(problem)
            }
        }
    }

    async fn change(
        &mut self,
        id: &str,
        now: IpAddr,
        wanted: IpAddr,
    ) -> Result<Outcome, &'static str> {
        let owned = self.state.record.clone().ok_or(STATE)?;
        let pending = Owned {
            id: Some(id.to_owned()),
            value: now,
            next: Some(wanted),
            ..owned
        };
        self.keep(pending.clone())?;
        let answer = self
            .client
            .change(&self.zone, id, self.name, wanted, &pending.mark)
            .await;
        if let Err(problem) = answer {
            let rows = self.rows().await.map_err(|_| problem)?;
            let made = matches!(ours(&rows, Some(&pending)),
                Ours::Found(row) if row.address() == Some(wanted));
            if !made {
                return Err(problem);
            }
        }
        self.keep(confirmed(&pending, id, wanted))?;
        Ok(Outcome::Changed)
    }
}

fn confirmed(pending: &Owned, id: &str, value: IpAddr) -> Owned {
    Owned {
        id: Some(id.to_owned()),
        mark: pending.mark.clone(),
        value,
        next: None,
    }
}

/// The saved state for this name and provider, or a new one.
fn state(dir: &Path, origin: &Origin, dns: &Dns) -> Result<State, &'static str> {
    let fresh = State {
        version: 1,
        name: origin.host.clone(),
        provider: dns.provider,
        record: None,
        last: None,
    };
    match load(dir)? {
        Some(state) if state.name == fresh.name && state.provider == fresh.provider => Ok(state),
        Some(state) if state.record.is_some() => Err(ELSEWHERE),
        _ => Ok(fresh),
    }
}

/// Brings the record to `wanted`. With `dry_run` it only says what it would do. The caller holds
/// the lock for DNS requests.
pub(super) async fn publish(
    dir: &Path,
    origin: &Origin,
    dns: &Dns,
    reach: &Reach,
    wanted: IpAddr,
    dry_run: bool,
) -> Result<Outcome, &'static str> {
    let mut session = Session::open(dir, origin, dns, reach).await?;
    let rows = session.rows().await?;
    let step = decide(&rows, session.state.record.as_ref(), wanted)?;
    if dry_run {
        return Ok(match step {
            Step::Create => Outcome::Created,
            Step::Change(..) => Outcome::Changed,
            Step::Keep(Some(_)) => Outcome::Unchanged,
            Step::Keep(None) => Outcome::Present,
        });
    }
    match step {
        Step::Create => session.create(wanted).await,
        Step::Change(id, now) => session.change(&id, now, wanted).await,
        Step::Keep(Some(id)) => {
            if let Some(owned) = session.state.record.clone() {
                session.keep(confirmed(&owned, &id, wanted))?;
            }
            Ok(Outcome::Unchanged)
        }
        Step::Keep(None) => Ok(Outcome::Present),
    }
}

/// Deletes the record this hub wrote, and nothing else.
pub(super) async fn remove(
    dir: &Path,
    origin: &Origin,
    dns: &Dns,
    reach: &Reach,
    dry_run: bool,
) -> Result<Outcome, &'static str> {
    if state(dir, origin, dns)?.record.is_none() {
        return Ok(Outcome::Nothing);
    }
    let session = Session::open(dir, origin, dns, reach).await?;
    let rows = session.rows().await?;
    let id = match ours(&rows, session.state.record.as_ref()) {
        Ours::Changed => return Err(EDITED),
        Ours::Missing => None,
        Ours::Found(row) => Some(row.id.clone()),
    };
    let outcome = if id.is_some() {
        Outcome::Removed
    } else {
        Outcome::Nothing
    };
    if dry_run {
        return Ok(outcome);
    }
    if let Some(id) = id
        && let Err(problem) = session.client.delete(&session.zone, &id).await
    {
        let rows = session.rows().await.map_err(|_| problem)?;
        if rows.iter().any(|row| row.id == id) {
            return Err(problem);
        }
    }
    forget(dir)?;
    Ok(outcome)
}

fn forget(dir: &Path) -> Result<(), &'static str> {
    match std::fs::remove_file(dir.join(FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(STATE),
        _ => Ok(()),
    }
}

/// Keeps how the last attempt ended, for `access status`.
pub(super) fn note(
    dir: &Path,
    origin: &Origin,
    dns: &Dns,
    problem: Option<&str>,
) -> Result<(), &'static str> {
    let mut state = match load(dir)? {
        Some(state) => state,
        None => state(dir, origin, dns)?,
    };
    state.last = Some(Last {
        at: crate::fleet::now(),
        problem: problem.map(str::to_owned),
    });
    save(dir, &state)
}

pub(super) fn sentence(outcome: Outcome, name: &str, wanted: Option<IpAddr>, dry: bool) -> String {
    let record = wanted.map_or_else(String::new, |address| {
        format!("{} record {name} → {address}", kind(address))
    });
    match (outcome, dry) {
        (Outcome::Created, false) => format!("Created the {record}."),
        (Outcome::Created, true) => format!("Would create the {record}."),
        (Outcome::Changed, false) => format!("Changed this hub's record: {record}."),
        (Outcome::Changed, true) => format!("Would change this hub's record: {record}."),
        (Outcome::Unchanged, _) => format!("The {record} is up to date."),
        (Outcome::Present, _) => format!(
            "The {record} was there already. This hub did not write it and will not change it."
        ),
        (Outcome::Removed, false) => format!("Deleted this hub's address record for {name}."),
        (Outcome::Removed, true) => format!("Would delete this hub's address record for {name}."),
        (Outcome::Nothing, _) => format!("This hub has no address record for {name}."),
    }
}
