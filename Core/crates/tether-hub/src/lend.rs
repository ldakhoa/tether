//! What `tether lend` needs of the hub on its own computer: to find the one that is set up, or to
//! make one that only this computer reaches; to add a Mac for each device it lends and a token
//! that borrows them; and to take all of that back.
//!
//! It asks for no email address and no password, so the hub it makes has an owner without either
//! ([`crate::accounts::open_owner`]). `init` and `admin init` give that owner both, and only they,
//! `config` and `access` open the hub to other computers.

use std::collections::BTreeMap;
use std::io;
use std::net::SocketAddr;
use std::path::Path;

use serde_json::Value;

use crate::DEFAULT_PORT;
use crate::accounts::{Error, Scope, open_owner};
use crate::admin::{self, AdminError};
use crate::command::{Settings, local_address, opened_origin};
use crate::history::History;
use crate::settings;
use crate::store::{StateDir, slug};

/// How long an unused device is kept. Longer than the hub's own default, since a person who
/// borrows a device by hand thinks between two commands.
const LEASE_IDLE: &str = "15m";
/// How many letters of the computer's name a lent device's Mac is called by: with the words and
/// numbers after them it still makes an id of its own.
const NAMED: usize = 18;

/// What is in a hub's state folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// No hub yet.
    Nothing,
    /// A hub that has an owner, who can sign in unless `open`.
    Ready { open: bool },
    /// A hub, or the beginning of one, that nobody owns yet.
    Unowned,
}

/// Looks at `folder` without changing it.
pub fn look(folder: &Path) -> Result<Standing, String> {
    let entries = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Standing::Nothing),
        entries => entries.map_err(|error| {
            let folder = folder.display();
            format!("Could not read the hub's state folder {folder}: {error}")
        })?,
    };
    settings::own_folder(folder)?;
    let fleet = StateDir::open_to_read(folder)
        .and_then(|state| state.load())
        .map_err(|error| error.to_string())?;
    if fleet.has_accounts() {
        let open = open_owner::awaits_administrator(&fleet);
        return Ok(Standing::Ready { open });
    }
    let begun = (entries.flatten()).any(|entry| {
        !matches!(
            entry.file_name().to_str(),
            Some(".gitignore" | "hub.lock" | ".DS_Store")
        )
    });
    Ok(if begun {
        Standing::Unowned
    } else {
        Standing::Nothing
    })
}

/// The settings of the hub that is made here.
fn own_settings(port: u16) -> BTreeMap<String, String> {
    let mut values = BTreeMap::from([("lease-idle".to_owned(), LEASE_IDLE.to_owned())]);
    if port != DEFAULT_PORT {
        values.insert("listen".to_owned(), format!("127.0.0.1:{port}"));
    }
    values
}

/// Makes a hub in `folder` that listens on this computer alone. One whose making was stopped is
/// finished.
pub fn make(folder: &Path, port: u16) -> Result<(), String> {
    let state = Settings::for_folder(folder).open_state()?;
    settings::own_folder(state.path())?;
    let fleet = state.load().map_err(|error| error.to_string())?;
    if !fleet.team.has_open_owner() {
        // The owner comes first: there is no moment in which a hub that runs could be claimed.
        open_owner::hold(&state).map_err(crate::command::for_the_operator)?;
    }
    settings::update(&state, |now| {
        *now = own_settings(port);
        Ok(())
    })?;
    (state.update(|fleet| {
        fleet.public_origin = Some(format!("http://localhost:{port}"));
        Ok::<_, io::Error>(())
    }))
    .map_err(|error| error.to_string())
}

/// The address at which programs on this computer reach the hub of `folder`: over loopback where
/// it listens there, else where people open it. What a running hub says counts, since an option
/// of its service can differ from its file.
pub fn address(folder: &Path) -> Result<String, String> {
    let running = status(folder);
    let said = (running.as_ref())
        .and_then(|status| status["hub"]["listen"].as_str())
        .and_then(|listen| listen.parse::<SocketAddr>().ok());
    let listening = match said {
        Some(listening) => listening,
        None => (Settings::for_folder(folder).with_file()?).listen_address()?,
    };
    if listening.ip().is_loopback() || listening.ip().is_unspecified() {
        return Ok(format!("http://{}", local_address(listening)));
    }
    Ok(opened_origin(
        &StateDir::open_to_read(folder).map_err(|error| error.to_string())?,
    ))
}

/// Where people on other computers open the hub of `folder`; None while only this computer reaches
/// it.
pub fn opened(folder: &Path) -> Option<String> {
    let origin = opened_origin(&StateDir::open_to_read(folder).ok()?);
    let host = origin.split_once("://").map_or("", |(_, rest)| rest);
    let here = ["localhost", "127.", "[::1]"];
    (!here.iter().any(|name| host.starts_with(name))).then_some(origin)
}

/// What the running hub of `folder` says about itself; None when none answers.
pub fn status(folder: &Path) -> Option<Value> {
    // On a thread of its own, so it works inside and outside an async runtime.
    std::thread::scope(|scope| {
        let asked = scope.spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()?
                .block_on(crate::status::ask(folder))
                .ok()
        });
        asked.join().ok().flatten()
    })
}

/// Adds a Mac to the hub for lent device `number` of the computer called `computer`. Returns its
/// id and its token.
pub fn add_slot(folder: &Path, computer: &str, number: u8) -> Result<(String, String), String> {
    let state = StateDir::open(folder).map_err(|error| error.to_string())?;
    let computer: String = computer.trim().chars().take(NAMED).collect();
    let computer = if slug(&computer).is_some() {
        computer.trim()
    } else {
        "Mac"
    };
    let mut name = format!("{computer} lend {number}");
    for again in 2..=99 {
        match admin::add_host(&state, &name) {
            Err(AdminError::Taken(_)) => name = format!("{computer} lend {number}-{again}"),
            added => {
                return added
                    .map(|(record, token)| (record.id, token))
                    .map_err(|error| error.to_string());
            }
        }
    }
    Err("The hub has too many Macs of this name. Remove the old ones with tether hub host remove <name>.".into())
}

/// Makes a token of the hub's administrator that borrows and returns devices, and does nothing
/// else. Returns its id and the token. None when several people are administrators: whose it would
/// be is theirs to say.
pub fn add_access(folder: &Path, name: &str) -> Result<Option<(String, String)>, String> {
    let state = StateDir::open(folder).map_err(|error| error.to_string())?;
    let name: String = name.trim().chars().take(60).collect();
    let made = state.update(|fleet| {
        let owner = fleet.team.administrator_named(None)?;
        let scope = Scope {
            devices: true,
            ..Scope::default()
        };
        (fleet.team).add_token_for(&mut fleet.hosts, &owner, &name, None, scope)
    });
    match made {
        Ok((id, token, _)) => Ok(Some((id, token))),
        Err(Error::Invalid(_)) if several_administrators(&state) => Ok(None),
        Err(error) => Err(crate::command::for_the_operator(error)),
    }
}

fn several_administrators(state: &StateDir) -> bool {
    state
        .load()
        .is_ok_and(|fleet| fleet.team.administrator_keys().count() > 1)
}

/// Which of these Macs the hub still has, and whether it still has the token `access`.
pub fn known(folder: &Path, macs: &[String], access: &str) -> Result<(Vec<bool>, bool), String> {
    let fleet = StateDir::open_to_read(folder)
        .and_then(|state| state.load())
        .map_err(|error| error.to_string())?;
    let macs = (macs.iter())
        .map(|mac| fleet.hosts.iter().any(|host| host.id == *mac))
        .collect();
    Ok((macs, fleet.team.has_token(access)))
}

/// Removes these Macs and tokens from the hub. One that is gone already is no failure.
pub fn take_back(folder: &Path, macs: &[String], tokens: &[String]) -> Result<(), String> {
    let state = StateDir::open(folder).map_err(|error| error.to_string())?;
    // By id alone: a name can belong to a Mac that somebody added.
    let there = state.load().map_err(|error| error.to_string())?.hosts;
    for mac in macs {
        if !there.iter().any(|host| host.id == *mac) {
            continue;
        }
        match admin::remove_host(&state, mac) {
            Ok(_) | Err(AdminError::Missing { .. }) => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    if !tokens.is_empty() {
        (state.update(|fleet| {
            fleet.team.revoke_tokens(&mut fleet.hosts, tokens);
            Ok::<_, io::Error>(())
        }))
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// What people keep in a hub, by the table that lists it. The rest of the database is the hub's
/// own history.
const KEPT: [&str; 6] = [
    "builds",
    "recordings",
    "flow_runs",
    "flow_videos",
    "comments",
    "webhooks",
];

/// The files a hub that only lent devices has in its folder.
const FILES: [&str; 10] = [
    ".gitignore",
    ".DS_Store",
    "hub.json",
    "hub.lock",
    "sessions.json",
    "settings.json",
    "hub.sock",
    "hub.sqlite3",
    "hub.sqlite3-wal",
    "hub.sqlite3-shm",
];

const UNREADABLE: &str = "it could not be read in full";

/// Why others would miss the hub [`make`] made with `port` in `folder`, or None when it has no
/// people, Macs or settings of theirs. Ask after [`take_back`]; the hub may run. What cannot be
/// read counts as something to keep.
pub fn shared(folder: &Path, port: u16) -> Option<&'static str> {
    let Ok(fleet) = StateDir::open_to_read(folder).and_then(|state| state.load()) else {
        return Some(UNREADABLE);
    };
    if !fleet.team.is_untouched(&[]) {
        return Some("it has people, invitations or tokens of its own");
    }
    if !fleet.hosts.is_empty() || !fleet.invites.is_empty() {
        return Some("other Macs use it");
    }
    if settings::read(folder).ok() != Some(own_settings(port)) {
        return Some("its settings were changed");
    }
    None
}

/// [`shared`], and what else a stopped hub holds beside what lending put there.
fn keeps(folder: &Path, port: u16) -> Option<&'static str> {
    if let Some(reason) = shared(folder, port) {
        return Some(reason);
    }
    match History::open_to_read(folder) {
        Err(_) => return Some(UNREADABLE),
        Ok(None) => {}
        Ok(Some(history)) => {
            if history.unread_changes() {
                return Some(UNREADABLE);
            }
            let database = history.database();
            for table in KEPT {
                let query = format!("SELECT EXISTS(SELECT 1 FROM {table})");
                match database.query_row(&query, [], |row| row.get::<_, bool>(0)) {
                    Ok(false) => {}
                    Ok(true) => return Some("it has builds, recordings or runs"),
                    Err(_) => return Some(UNREADABLE),
                }
            }
        }
    }
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Some(UNREADABLE);
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return Some(UNREADABLE);
        };
        let known = (entry.file_name().to_str()).is_some_and(|name| FILES.contains(&name));
        if !known && !is_empty_folder(&entry.path()) {
            return Some("its folder has files that lending did not make");
        }
    }
    None
}

fn is_empty_folder(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|found| found.is_dir())
        && std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

/// Deletes the stopped hub [`make`] made with `port` in `folder`, unless it holds anything else by
/// now: then it stays, and the reason comes back.
pub fn unmake(folder: &Path, port: u16) -> Result<Option<&'static str>, String> {
    if folder.symlink_metadata().is_err() {
        return Ok(None);
    }
    if let Some(reason) = keeps(folder, port) {
        return Ok(Some(reason));
    }
    std::fs::remove_dir_all(folder)
        .map_err(|error| format!("Could not delete {}: {error}", folder.display()))?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: u16 = 48_699;

    fn folder() -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("hub");
        (root, folder)
    }

    #[test]
    fn a_made_hub_is_owned_from_the_start_and_reached_from_this_computer_alone() {
        let (_root, folder) = folder();
        assert_eq!(look(&folder), Ok(Standing::Nothing));
        make(&folder, PORT).unwrap();
        assert_eq!(look(&folder), Ok(Standing::Ready { open: true }));
        let settings = Settings::for_folder(&folder).with_file().unwrap();
        assert!(settings.listen_address().unwrap().ip().is_loopback());
        assert_eq!(opened(&folder), None);
        assert_eq!(settings.get("lease-idle"), Some("15m"));
        for opens in ["public-origin", "https", "tunnel"] {
            assert_eq!(settings.get(opens), None, "{opens}");
        }
        assert_eq!(
            address(&folder).unwrap(),
            format!("http://127.0.0.1:{PORT}")
        );
        // A second time finishes what the first began, and changes nothing.
        let before = StateDir::open(&folder).unwrap().load().unwrap();
        make(&folder, PORT).unwrap();
        assert_eq!(StateDir::open(&folder).unwrap().load().unwrap(), before);
    }

    #[test]
    fn a_hub_that_nobody_owns_is_left_to_its_operator() {
        let (_root, folder) = folder();
        let state = StateDir::open(&folder).unwrap();
        assert_eq!(look(&folder), Ok(Standing::Nothing), "an empty folder");
        admin::add_host(&state, "Studio").unwrap();
        assert_eq!(look(&folder), Ok(Standing::Unowned));
        assert!(make(&folder, PORT).is_err());
        assert!(!state.load().unwrap().has_accounts());
        crate::accounts::initialize(&state, "Ana", "ana@example.com", "a password of tests")
            .unwrap();
        assert_eq!(look(&folder), Ok(Standing::Ready { open: false }));
    }

    #[test]
    fn each_lent_device_is_a_mac_of_its_own_and_the_token_only_borrows() {
        let (_root, folder) = folder();
        make(&folder, PORT).unwrap();
        let long = "A computer with a very long name that goes on";
        let mut ids: Vec<String> = (1..=16)
            .chain([1])
            .map(|number| add_slot(&folder, long, number).unwrap().0)
            .collect();
        ids.push(add_slot(&folder, "电脑", 1).unwrap().0);
        let count = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), count, "{ids:?}");

        let (id, token) = add_access(&folder, "tether lend").unwrap().unwrap();
        assert!(token.starts_with("thub_api_"));
        let fleet = StateDir::open(&folder).unwrap().load().unwrap();
        let listed = fleet.team.listed_tokens();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].id.as_str(), listed[0].kind), (&*id, "devices"));

        let state = StateDir::open(&folder).unwrap();
        let (theirs, _) = admin::add_host(&state, "Studio").unwrap();
        let all = |there: bool| Ok((vec![there; ids.len()], there));
        assert_eq!(known(&folder, &ids, &id), all(true));
        take_back(&folder, &ids, std::slice::from_ref(&id)).unwrap();
        assert_eq!(known(&folder, &ids, &id), all(false));
        take_back(&folder, &ids, &[id]).unwrap();
        let left = state.load().unwrap();
        assert_eq!(left.hosts, [theirs]);
        assert!(left.team.is_untouched(&[]));
    }

    #[test]
    fn with_several_administrators_the_token_is_theirs_to_make() {
        let (_root, folder) = folder();
        make(&folder, PORT).unwrap();
        let state = StateDir::open(&folder).unwrap();
        (state.update(|fleet| {
            let owner = fleet.team.clone();
            fleet.team = owner.with_a_second_administrator();
            Ok::<_, io::Error>(())
        }))
        .unwrap();
        assert_eq!(add_access(&folder, "tether lend").unwrap(), None);
    }

    #[test]
    fn a_hub_is_deleted_only_while_it_holds_nothing_but_the_lending() {
        let (_root, folder) = folder();
        let fresh = || {
            let _ = std::fs::remove_dir_all(&folder);
            make(&folder, PORT).unwrap();
            drop(History::open(&folder, 1_000).unwrap());
            StateDir::open(&folder).unwrap()
        };
        fresh();
        assert_eq!(unmake(&folder, PORT), Ok(None));
        assert!(!folder.exists());
        assert_eq!(unmake(&folder, PORT), Ok(None), "it is gone already");

        let kept = |what: &str| {
            assert!(unmake(&folder, PORT).unwrap().is_some(), "{what}");
            assert!(folder.join("hub.json").is_file(), "{what}");
        };
        let state = fresh();
        admin::add_host(&state, "Studio").unwrap();
        kept("another Mac");

        let state = fresh();
        open_owner::set_up(&state, "ana@example.com", "a password of tests").unwrap();
        kept("an administrator who signs in");

        fresh();
        add_access(&folder, "Mine").unwrap().unwrap();
        kept("a token somebody uses");

        let state = fresh();
        settings::update(&state, |now| {
            now.insert("lease-idle".into(), "5m".into());
            Ok(())
        })
        .unwrap();
        kept("changed settings");

        fresh();
        std::fs::write(folder.join("alerts.json"), "{}").unwrap();
        kept("a file of the operator");

        fresh();
        std::fs::write(folder.join("hub.sqlite3"), "not a database").unwrap();
        kept("a history that cannot be read");
    }

    #[test]
    fn the_tables_that_keep_a_hub_exist() {
        let (_root, folder) = folder();
        std::fs::create_dir(&folder).unwrap();
        let history = History::open(&folder, 1_000).unwrap();
        for table in KEPT {
            let query = format!("SELECT EXISTS(SELECT 1 FROM {table})");
            let found: bool = (history.database())
                .query_row(&query, [], |row| row.get(0))
                .unwrap();
            assert!(!found, "{table}");
        }
    }
}
