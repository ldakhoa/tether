//! Updates of a machine that runs workers. A worker cannot update itself: it runs from the
//! installation of its supervisor, beside others that do too. What a hub asks of one worker is
//! therefore left with the supervisor, in one private folder ([`Post`]), and the supervisor has
//! `tether update` do it once for the machine.
//!
//! The folder holds the machine's random id, a mark that is there only while the workers file
//! allows updates, and one file per request, written whole: its id, the version and whether to
//! wait for agents. The supervisor deletes a request before it does anything, so it is carried
//! out at most once, and drops one that is older than [`PATIENCE`]. The worker's word counts for
//! nothing else: the supervisor asks its own workers file again, and the updater decides about
//! the version.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tether_service::{files, unit::Installed};

use crate::state::now;
use crate::{Reason, Request, Version, valid_id};

/// Names a worker's folder ([`Post`]) in its environment. A worker from before it ignores it and
/// has the hub take it for one that is too old.
pub const VARIABLE: &str = "TETHER_FLEET_WORKER_MACHINE";
/// How long a worker waits for its supervisor, and how old a request may be. Shorter than the
/// hub waits for the worker.
pub const PATIENCE: Duration = Duration::from_secs(60);
const LOOK: Duration = Duration::from_millis(200);
/// The most requests that wait. Each worker leaves one at a time.
const WAITING: usize = 16;
const LIMIT: u64 = 1024;
const MACHINE: &str = "machine";
const ALLOWED: &str = "allowed";
const REQUEST: &str = ".request";
const ANSWER: &str = ".answer";

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    id: String,
    version: Version,
    now: bool,
    /// In seconds since 1970.
    at: i64,
}

#[derive(Debug, Serialize, Deserialize)]
struct Answer {
    /// None when the update began.
    refused: Option<Reason>,
}

/// The private folder a supervisor shares with its workers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Post {
    root: PathBuf,
}

impl Post {
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    /// The one this process's supervisor named, for a worker.
    pub fn of_this_worker() -> Option<Self> {
        std::env::var_os(VARIABLE)
            .map(PathBuf::from)
            .filter(|root| root.is_absolute())
            .map(Self::at)
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    fn is_private(&self) -> bool {
        self.root.is_dir() && files::inspect(&self.root, true).is_none()
    }

    /// What a private file of the folder says. None for one that is missing, a link, open to
    /// others, or something else than it should be.
    fn read<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        let path = self.root.join(name);
        if !self.is_private() || files::inspect(&path, false).is_some() {
            return None;
        }
        serde_json::from_str(&files::read_own(&path, LIMIT).ok()??).ok()
    }

    fn write<T: Serialize>(&self, name: &str, value: &T) -> Result<(), String> {
        let text = serde_json::to_string(value).map_err(|error| error.to_string())?;
        files::write_private(&self.root.join(name), &text)
    }

    fn remove(&self, name: &str) -> bool {
        files::remove(&self.root.join(name)) == Ok(true)
    }

    /// The names of the folder's files that end with `ending`.
    fn names(&self, ending: &str) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.ends_with(ending))
            .collect();
        names.sort();
        names
    }

    /// The supervisor's part, once when it starts: makes the folder, gives the machine the id
    /// `fresh` makes unless it has one, and forgets what was asked of an earlier supervisor.
    pub fn open(&self, fresh: impl FnOnce() -> String) -> Result<(), String> {
        files::private_folder(&self.root)?;
        if files::inspect(&self.root, true).is_some() {
            files::tighten(&self.root, true)?;
        }
        self.allow(false);
        for name in self.names(ANSWER) {
            self.remove(&name);
        }
        match self.machine() {
            Some(_) => Ok(()),
            None => self.write(MACHINE, &fresh()),
        }
    }

    /// The machine's id.
    pub fn machine(&self) -> Option<String> {
        self.read::<String>(MACHINE).filter(|id| valid_id(id))
    }

    /// Takes requests from now on, or none any more and forgets those that wait. True when it is
    /// as `allowed` says.
    pub fn allow(&self, allowed: bool) -> bool {
        if allowed {
            return self.allows() || (self.write(ALLOWED, &true).is_ok() && self.allows());
        }
        self.remove(ALLOWED);
        for name in self.names(REQUEST) {
            self.remove(&name);
        }
        !self.allows()
    }

    /// Whether the machine takes updates from its hub.
    pub fn allows(&self) -> bool {
        self.read::<bool>(ALLOWED) == Some(true)
    }

    /// The next request, taken out of the folder before it is returned.
    pub fn take(&self) -> Option<Request> {
        self.take_at(now())
    }

    fn take_at(&self, now: i64) -> Option<Request> {
        for name in self.names(REQUEST) {
            let order = self.read::<Order>(&name);
            // One that cannot be taken away would be carried out again and again.
            if !self.remove(&name) {
                continue;
            }
            if let Some(order) = order.filter(|order| {
                valid_id(&order.id)
                    && name == format!("{}{REQUEST}", order.id)
                    && order.at.abs_diff(now) <= PATIENCE.as_secs()
            }) {
                return Some(Request {
                    id: order.id,
                    version: order.version,
                    now: order.now,
                });
            }
        }
        None
    }

    /// Says what came of a request, for the worker that waits.
    pub fn answer(&self, id: &str, said: Result<(), Reason>) {
        let answer = Answer {
            refused: said.err(),
        };
        if valid_id(id) {
            let _ = self.write(&format!("{id}{ANSWER}"), &answer);
        }
    }

    /// The worker's part: leaves the hub's request and waits for what the supervisor says.
    pub fn ask(&self, request: &Request) -> Result<(), Reason> {
        self.ask_within(request, PATIENCE)
    }

    fn ask_within(&self, request: &Request, within: Duration) -> Result<(), Reason> {
        if !valid_id(&request.id) {
            return Err(Reason::StateUnusable);
        }
        if !self.allows() {
            return Err(Reason::UpdatedByItsMachine);
        }
        if self.names(REQUEST).len() >= WAITING {
            return Err(Reason::Busy);
        }
        let (order, answer) = (
            format!("{}{REQUEST}", request.id),
            format!("{}{ANSWER}", request.id),
        );
        self.write(
            &order,
            &Order {
                id: request.id.clone(),
                version: request.version,
                now: request.now,
                at: now(),
            },
        )
        .map_err(|_| Reason::StateUnusable)?;
        let mut waited = Duration::ZERO;
        loop {
            if let Some(said) = self.read::<Answer>(&answer) {
                self.remove(&answer);
                return said.refused.map_or(Ok(()), Err);
            }
            // Whoever removes the request decides what becomes of it: once the supervisor has,
            // its answer or the update itself follows.
            if !self.allows() && self.remove(&order) {
                return Err(Reason::UpdatedByItsMachine);
            }
            if waited >= within {
                return if self.remove(&order) {
                    Err(Reason::NoSupervisor)
                } else {
                    Ok(())
                };
            }
            std::thread::sleep(LOOK);
            waited += LOOK;
        }
    }
}

/// What a supervisor's own status says about its targets, read by the updater before and after
/// it exchanges the installation.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Targets {
    /// Those with a worker that is connected to the hub.
    pub answering: Vec<String>,
    /// Each connected worker must hear that its hub stopped giving out devices.
    pub connected: usize,
    pub held: bool,
    /// Those the supervisor starts nothing for any more, after failures.
    pub stopped: Vec<String>,
}

/// Whether the Linux workers file permits a hub request. None for an installation we
/// cannot update, even locally. A pinned daemon could keep serving the old version.
pub(crate) fn linux_updates(installed: &Installed) -> Option<bool> {
    let file = workers_file(installed)?;
    if !Path::new(file["state"].as_str()?).is_absolute() || !file["daemon"].is_null() {
        return None;
    }
    Some(file["hub_updates"] == true)
}

fn read(path: &Path) -> Option<serde_json::Value> {
    const FILE: u64 = 1 << 20;
    serde_json::from_str(&files::read_own(path, FILE).ok()??).ok()
}

fn workers_file(installed: &Installed) -> Option<serde_json::Value> {
    let file = installed
        .arguments
        .iter()
        .skip_while(|word| *word != "run")
        .nth(1)?;
    let file = Path::new(file);
    if files::inspect(file, false).is_some() {
        return None;
    }
    read(file)
}

/// The status the supervisor with the process id `pid` wrote. None without one: the workers file
/// or the status cannot be read, or an earlier supervisor left it.
pub(crate) fn targets(installed: &Installed, pid: u32) -> Option<Targets> {
    let folder = PathBuf::from(workers_file(installed)?["state"].as_str()?);
    let status = read(&folder.join("status.json"))?;
    if status["pid"].as_u64() != Some(pid.into()) {
        return None;
    }
    let slots = status["slots"].as_array()?;
    let mut found = Targets {
        connected: slots
            .iter()
            .filter(|slot| slot["hub"] == "connected")
            .count(),
        held: slots.iter().any(|slot| slot["state"] == "held"),
        ..Targets::default()
    };
    for target in status["targets"].as_array()? {
        // What was learned from bookings may be gone after a restart, and nobody asked for it
        // in the file.
        let Some(id) = target["baseline"]
            .as_str()
            .filter(|_| target["learned"] != true)
        else {
            continue;
        };
        let answers = slots.iter().any(|slot| {
            slot["baseline"] == id
                && slot["hub"] == "connected"
                && matches!(slot["state"].as_str(), Some("open" | "ready" | "held"))
        });
        if answers {
            found.answering.push(id.to_owned());
        } else if target["stopped"] == true {
            found.stopped.push(id.to_owned());
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    struct Place {
        _root: tempfile::TempDir,
        post: Post,
    }

    fn place() -> Place {
        let root = tempfile::tempdir().unwrap();
        let post = Post::at(root.path().canonicalize().unwrap().join("update"));
        Place { _root: root, post }
    }

    fn opened() -> Place {
        let place = place();
        place.post.open(|| "machine-1".into()).unwrap();
        assert!(place.post.allow(true));
        place
    }

    fn request(id: &str) -> Request {
        Request {
            id: id.into(),
            version: Version::parse("0.8.0").unwrap(),
            now: false,
        }
    }

    fn order(id: &str, at: i64) -> String {
        format!(r#"{{"id":"{id}","version":"0.8.0","now":false,"at":{at}}}"#)
    }

    /// Leaves `text` where a worker leaves the request `name`.
    fn leave(post: &Post, name: &str, text: &str) -> PathBuf {
        let path = post.path().join(format!("{name}{REQUEST}"));
        files::write_private(&path, text).unwrap();
        path
    }

    #[test]
    fn the_id_is_made_once_and_nothing_asked_of_an_earlier_supervisor_is_left() {
        let place = opened();
        let post = &place.post;
        assert_eq!(post.machine().as_deref(), Some("machine-1"));
        leave(post, "a1", &order("a1", now()));
        post.answer("a0", Ok(()));
        post.open(|| panic!("it has an id")).unwrap();
        assert_eq!(post.machine().as_deref(), Some("machine-1"));
        assert!(!post.allows(), "until the new supervisor read its file");
        assert_eq!(post.take(), None);
        assert_eq!(std::fs::read_dir(post.path()).unwrap().count(), 1);
        // One that is no id is replaced.
        files::write_private(&post.path().join(MACHINE), "\"../x\"").unwrap();
        post.open(|| "machine-2".into()).unwrap();
        assert_eq!(post.machine().as_deref(), Some("machine-2"));
    }

    #[test]
    fn a_machine_that_does_not_allow_it_is_left_no_request() {
        let place = place();
        let post = &place.post;
        let refused = Err(Reason::UpdatedByItsMachine);
        assert_eq!(post.ask(&request("a1")), refused, "no supervisor ever ran");
        post.open(|| "machine-1".into()).unwrap();
        assert_eq!(post.ask(&request("a1")), refused);
        assert!(post.names(REQUEST).is_empty());
        assert!(post.allow(true));
        // The permission goes while a request waits.
        let asked = std::thread::scope(|scope| {
            let asking = scope.spawn(|| post.ask_within(&request("a1"), LONG));
            while post.names(REQUEST).is_empty() {
                std::thread::yield_now();
            }
            post.write(ALLOWED, &false).unwrap();
            asking.join().unwrap()
        });
        assert_eq!(asked, refused);
        assert!(post.names(REQUEST).is_empty());
    }

    #[test]
    fn a_request_is_taken_once_and_its_answer_reaches_the_worker() {
        let place = opened();
        let post = &place.post;
        for said in [Ok(()), Err(Reason::NoService)] {
            let asked = std::thread::scope(|scope| {
                let asking = scope.spawn(|| {
                    let asked = Request {
                        now: true,
                        ..request("a1")
                    };
                    post.ask_within(&asked, LONG)
                });
                let taken = loop {
                    if let Some(taken) = post.take() {
                        break taken;
                    }
                    assert!(!asking.is_finished());
                    std::thread::yield_now();
                };
                assert_eq!((taken.id.as_str(), taken.now), ("a1", true));
                assert_eq!(post.take(), None);
                post.answer("a1", said);
                asking.join().unwrap()
            });
            assert_eq!(asked, said);
            assert!(post.names(ANSWER).is_empty());
        }
    }

    #[test]
    fn without_a_supervisor_the_worker_takes_its_request_back() {
        let place = opened();
        let said = place.post.ask_within(&request("a1"), Duration::ZERO);
        assert_eq!(said, Err(Reason::NoSupervisor));
        assert_eq!(place.post.take(), None, "nobody finds it tomorrow");
    }

    #[test]
    fn what_is_no_request_of_a_worker_is_dropped() {
        let place = opened();
        let post = &place.post;
        let late = PATIENCE.as_secs() as i64 + 1;
        let kept = |at: i64| {
            leave(post, "a1", &order("a1", 1_000));
            post.take_at(at)
        };
        assert_eq!(kept(1_000), Some(request("a1")));
        assert_eq!(kept(1_000 + late), None, "yesterday's");
        assert_eq!(kept(1_000 - late), None, "tomorrow's");
        for (name, text) in [
            ("a2", order("a1", now())),
            ("a1", order("a1", now()).replace("0.8.0", "latest")),
            ("a1", order("a1", now()).replace("}", r#","package":"x"}"#)),
            ("a 1", order("a 1", now())),
            ("a1", "{".into()),
        ] {
            let path = leave(post, name, &text);
            assert_eq!(post.take(), None, "{text}");
            assert!(!path.exists(), "it is gone all the same");
        }
        let path = leave(post, "a1", &order("a1", now()));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(post.take(), None, "others may have written it");
        // A link to a file that would do.
        let elsewhere = post.path().join("elsewhere");
        files::write_private(&elsewhere, &order("a1", now())).unwrap();
        symlink(&elsewhere, &path).unwrap();
        assert_eq!(post.take(), None);
        assert!(elsewhere.exists() && std::fs::symlink_metadata(&path).is_err());
        // In a folder others may write to, nothing counts.
        leave(post, "a1", &order("a1", now()));
        std::fs::set_permissions(post.path(), std::fs::Permissions::from_mode(0o770)).unwrap();
        assert_eq!(post.take(), None);
        assert!(!post.allows() && post.machine().is_none());
    }

    #[test]
    fn the_supervisors_status_says_which_targets_answer() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().canonicalize().unwrap();
        let file = folder.join("workers.json");
        files::write_private(&file, &serde_json::json!({"state": folder}).to_string()).unwrap();
        let slot = |baseline: &str, state: &str, hub: &str| serde_json::json!({"baseline": baseline, "state": state, "hub": hub});
        let target = |id: &str, stopped: bool, learned: bool| serde_json::json!({"baseline": id, "stopped": stopped, "learned": learned});
        let status = serde_json::json!({"pid": 7,
            "targets": [target("a@1", false, false), target("b@1", false, false),
                target("c@1", true, false), target("d@1", false, false),
                target("e@1", false, true)],
            "slots": [slot("a@1", "ready", "connected"), slot("b@1", "ready", "refused"),
                slot("d@1", "retiring", "connected"), slot("e@1", "ready", "connected")]});
        files::write_private(&folder.join("status.json"), &status.to_string()).unwrap();
        let installed = |file: &str| Installed {
            arguments: ["worker", "run", file, "--json"].map(str::to_owned).into(),
            ..Installed::default()
        };
        let found = targets(&installed(file.to_str().unwrap()), 7).unwrap();
        assert_eq!(found.connected, 3);
        assert!(!found.held);
        assert_eq!(found.answering, ["a@1"]);
        assert_eq!(found.stopped, ["c@1"]);
        assert_eq!(targets(&installed(file.to_str().unwrap()), 8), None);
        assert_eq!(targets(&installed("/nowhere/workers.json"), 7), None);
    }
}
