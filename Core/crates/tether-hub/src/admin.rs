//! Adding and removing Macs and invites: what `tether-hub host …` and `tether-hub invite …` do.
//! A running hub notices the change within a second, and at once for a member's next request.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::accounts::Team;
use crate::fleet::now;
use crate::secrets;
use crate::store::{Fleet, HostRecord, InviteRecord, StateDir, failed, slug};

#[derive(Debug, thiserror::Error)]
pub enum AdminError {
    #[error("This fleet uses accounts. Invite people from Settings on the fleet page.")]
    Accounts,
    #[error("Give a name with at least one letter or digit, on one line and of at most 100 bytes.")]
    Name,
    #[error("“{0}” is taken: remove it first, or pick another name.")]
    Taken(String),
    #[error("There is no {kind} “{name}”.")]
    Missing { kind: &'static str, name: String },
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// The longest name of a Mac or an invite, in bytes.
const MAX_NAME: usize = 100;

/// The id made from `name`, for a name that fits the page and one line of a terminal.
fn named(name: &str) -> Result<String, AdminError> {
    let name = name.trim();
    if name.len() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(AdminError::Name);
    }
    slug(name).ok_or(AdminError::Name)
}

/// Adds a Mac and returns its record and its token, which is shown only this once.
pub fn add_host(state: &StateDir, name: &str) -> Result<(HostRecord, String), AdminError> {
    add_host_if(state, name, |_| Ok(()))
}

/// The same when `may` agrees to it, asked about the accounts as the file has them.
pub(crate) fn add_host_if<E: From<AdminError> + From<io::Error>>(
    state: &StateDir,
    name: &str,
    may: impl FnOnce(&Team) -> Result<(), E>,
) -> Result<(HostRecord, String), E> {
    let id = named(name)?;
    let token = secrets::host_token();
    let record = HostRecord {
        device_tags: Default::default(),
        drain_agents: false,
        id: id.clone(),
        name: name.trim().to_owned(),
        token_hash: secrets::hash(&token),
        created_at: now(),
    };
    state.update::<_, E>(|fleet| {
        may(&fleet.team)?;
        if fleet.hosts.iter().any(|host| host.id == id) {
            return Err(AdminError::Taken(id.clone()).into());
        }
        fleet.hosts.push(record.clone());
        Ok(())
    })?;
    Ok((record, token))
}

/// Pause admissions for this host registration. Removing and adding a
/// host creates a new registration, even if its display name is reused.
pub fn drain_agents(state: &StateDir, name: &str, drain: bool) -> Result<HostRecord, AdminError> {
    state.update(|fleet| {
        let index = find(&fleet.hosts, name, |host| (&host.id, &host.name)).ok_or_else(|| {
            AdminError::Missing {
                kind: "Mac",
                name: name.to_owned(),
            }
        })?;
        let record = &mut fleet.hosts[index];
        record.drain_agents = drain;
        Ok(record.clone())
    })
}

/// Removes a Mac, by id or name; a connected one is disconnected.
pub fn remove_host(state: &StateDir, name: &str) -> Result<HostRecord, AdminError> {
    state.update(|fleet| {
        let index = find(&fleet.hosts, name, |host| (&host.id, &host.name)).ok_or_else(|| {
            AdminError::Missing {
                kind: "Mac",
                name: name.to_owned(),
            }
        })?;
        let removed = fleet.hosts.remove(index);
        fleet.team.forget_host(&removed.token_hash);
        Ok(removed)
    })
}

/// Removes the Mac of `record` as [`remove_host`] does, if it is still the same registration and
/// nobody paused it meanwhile.
pub(crate) fn retire_host(state: &StateDir, record: &HostRecord) -> Result<(), AdminError> {
    state.update(|fleet| {
        let same = |host: &HostRecord| {
            host.id == record.id && host.token_hash == record.token_hash && !host.drain_agents
        };
        let index = (fleet.hosts.iter().position(same)).ok_or_else(|| AdminError::Missing {
            kind: "Mac",
            name: record.name.clone(),
        })?;
        fleet.hosts.remove(index);
        fleet.team.forget_host(&record.token_hash);
        Ok(())
    })
}

/// Adds an invite and returns its record and its secret, which is shown only this once.
pub fn add_invite(state: &StateDir, name: &str) -> Result<(InviteRecord, String), AdminError> {
    add_invite_if(state, name, |_| Ok(()))
}

/// The same when `may` agrees to it.
pub(crate) fn add_invite_if<E: From<AdminError> + From<io::Error>>(
    state: &StateDir,
    name: &str,
    may: impl FnOnce(&Team) -> Result<(), E>,
) -> Result<(InviteRecord, String), E> {
    let id = named(name)?;
    let secret = secrets::random_secret();
    let record = InviteRecord {
        id: id.clone(),
        name: name.trim().to_owned(),
        secret_hash: secrets::hash(&secret),
        created_at: now(),
    };
    state.update::<_, E>(|fleet| {
        may(&fleet.team)?;
        if fleet.has_accounts() {
            return Err(AdminError::Accounts.into());
        }
        if fleet.invites.iter().any(|invite| invite.id == id) {
            return Err(AdminError::Taken(id.clone()).into());
        }
        fleet.invites.push(record.clone());
        Ok(())
    })?;
    Ok((record, secret))
}

/// Removes an invite, by id or name, which ends every session it opened.
pub fn remove_invite(state: &StateDir, name: &str) -> Result<InviteRecord, AdminError> {
    remove_invite_if(state, name, |_| Ok(()))
}

/// The same when `may` agrees to it.
pub(crate) fn remove_invite_if<E: From<AdminError> + From<io::Error>>(
    state: &StateDir,
    name: &str,
    may: impl FnOnce(&Team) -> Result<(), E>,
) -> Result<InviteRecord, E> {
    state.update::<_, E>(|fleet| {
        may(&fleet.team)?;
        let index =
            find(&fleet.invites, name, |invite| (&invite.id, &invite.name)).ok_or_else(|| {
                AdminError::Missing {
                    kind: "invite",
                    name: name.to_owned(),
                }
            })?;
        Ok(fleet.invites.remove(index))
    })
}

/// The file in the state folder that holds the token of the Mac the hub runs on, when it runs
/// with `tether hub serve --join`. Only its owner may read it.
pub const LOCAL_HOST_TOKEN_FILE: &str = "this-mac.token";

/// The Mac the hub runs on, as a host of the hub.
#[derive(Debug)]
pub struct LocalHost {
    pub record: HostRecord,
    /// The file holding its token.
    pub token_file: PathBuf,
    /// Whether it was added now, rather than found from an earlier run.
    pub added: bool,
}

/// The Mac the hub runs on as a host: the one whose token [`LOCAL_HOST_TOKEN_FILE`] holds, or,
/// when there is none yet or the hub no longer has it, a new host named `name` (or `name 2`,
/// `name 3`… when that is taken), whose token is written there for its owner only. The token
/// is never returned: whoever joins reads the file.
pub fn local_host(state: &StateDir, name: &str) -> Result<LocalHost, AdminError> {
    let token_file = state.path().join(LOCAL_HOST_TOKEN_FILE);
    if let Some(token) = read_token(&token_file)? {
        let hash = secrets::hash(&token);
        if let Some(record) = state
            .load()?
            .hosts
            .into_iter()
            .find(|host| host.token_hash == hash)
        {
            fs::set_permissions(&token_file, fs::Permissions::from_mode(0o600))
                .map_err(|error| failed("write", &token_file, error))?;
            return Ok(LocalHost {
                record,
                token_file,
                added: false,
            });
        }
    }
    let name = name.trim();
    let mut attempt = name.to_owned();
    let mut number = 1;
    let (record, token) = loop {
        match add_host(state, &attempt) {
            Err(AdminError::Taken(_)) if number < 100 => {
                number += 1;
                attempt = format!("{name} {number}");
            }
            result => break result?,
        }
    };
    if let Err(error) = write_token(&token_file, &token) {
        let _ = remove_host(state, &record.id);
        return Err(error.into());
    }
    Ok(LocalHost {
        record,
        token_file,
        added: true,
    })
}

fn read_token(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text.trim().to_owned()).filter(|token| !token.is_empty())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failed("read", path, error)),
    }
}

/// Writes the token to a new file only its owner can read, then moves it into place.
fn write_token(path: &Path, token: &str) -> io::Result<()> {
    let temporary = path.with_extension("token.new");
    let _ = fs::remove_file(&temporary);
    (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(format!("{token}\n").as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })()
    .map_err(|error| failed("write", path, error))
}

/// The fleet as stored.
pub fn fleet(state: &StateDir) -> io::Result<Fleet> {
    state.load()
}

fn find<T>(items: &[T], wanted: &str, key: impl Fn(&T) -> (&String, &String)) -> Option<usize> {
    let wanted = wanted.trim();
    items
        .iter()
        .position(|item| key(item).0 == wanted)
        .or_else(|| items.iter().position(|item| key(item).1 == wanted))
}
