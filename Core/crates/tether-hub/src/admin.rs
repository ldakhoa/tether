//! Adding and removing Macs and invites: what `tether-hub host …` and `tether-hub invite …` do.
//! A running hub notices the change within a second, and at once for a member's next request.

use std::io;

use crate::fleet::now;
use crate::secrets;
use crate::store::{Fleet, HostRecord, InviteRecord, StateDir, slug};

#[derive(Debug, thiserror::Error)]
pub enum AdminError {
    #[error("Give a name with at least one letter or digit.")]
    Name,
    #[error("“{0}” is taken: remove it first, or pick another name.")]
    Taken(String),
    #[error("There is no {kind} “{name}”.")]
    Missing { kind: &'static str, name: String },
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Adds a Mac and returns its record and its token, which is shown only this once.
pub fn add_host(state: &StateDir, name: &str) -> Result<(HostRecord, String), AdminError> {
    let id = slug(name).ok_or(AdminError::Name)?;
    let token = secrets::host_token();
    let record = HostRecord {
        id: id.clone(),
        name: name.trim().to_owned(),
        token_hash: secrets::hash(&token),
        created_at: now(),
    };
    state.update(|fleet| {
        if fleet.hosts.iter().any(|host| host.id == id) {
            return Err(AdminError::Taken(id.clone()));
        }
        fleet.hosts.push(record.clone());
        Ok(())
    })?;
    Ok((record, token))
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
        Ok(fleet.hosts.remove(index))
    })
}

/// Adds an invite and returns its record and its secret, which is shown only this once.
pub fn add_invite(state: &StateDir, name: &str) -> Result<(InviteRecord, String), AdminError> {
    let id = slug(name).ok_or(AdminError::Name)?;
    let secret = secrets::random_secret();
    let record = InviteRecord {
        id: id.clone(),
        name: name.trim().to_owned(),
        secret_hash: secrets::hash(&secret),
        created_at: now(),
    };
    state.update(|fleet| {
        if fleet.invites.iter().any(|invite| invite.id == id) {
            return Err(AdminError::Taken(id.clone()));
        }
        fleet.invites.push(record.clone());
        Ok(())
    })?;
    Ok((record, secret))
}

/// Removes an invite, by id or name, which ends every session it opened.
pub fn remove_invite(state: &StateDir, name: &str) -> Result<InviteRecord, AdminError> {
    state.update(|fleet| {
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
