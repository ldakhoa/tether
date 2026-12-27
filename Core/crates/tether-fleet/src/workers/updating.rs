//! The supervisor's half of updating this machine when an administrator of the hub asks.
//!
//! A worker leaves the hub's request in a private folder of the state folder (see
//! [`tether_update::supervised`]). It is carried out here, beside the loop, only while the
//! workers file says `hub_updates`: the updater of the same installation is asked to update
//! itself, with the version the hub named and nothing else, and decides about the rest. That
//! process stops this supervisor, exchanges the installation and starts the next one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;

use serde_json::{Value, json};
use tether_hub_link::UpdateOptions;
use tether_service::Kind;
use tether_service::manager::{Live, belongs_to};
use tether_update::supervised::Post;
use tether_update::{Reason, Request, Version, launch};

use super::config::WorkersFile;
use super::paths;

type Begin = dyn Fn(&Request) -> Result<(), Reason> + Send + Sync;

/// Something for the supervisor's log: an event, its sentence and its fields.
pub type Line = (&'static str, String, Value);

/// The updates of one supervisor.
pub struct Updating {
    post: Post,
    begin: Arc<Begin>,
    job: Option<(Version, JoinHandle<Result<(), Reason>>)>,
    /// The folder could not be used; said once.
    refused: bool,
}

impl Updating {
    /// Opens the folder, which gives the machine its id the first time. What was asked of an
    /// earlier supervisor is forgotten.
    pub fn new(file: &WorkersFile) -> Self {
        Self::with(file, Arc::new(begin))
    }

    fn with(file: &WorkersFile, begin: Arc<Begin>) -> Self {
        let post = Post::at(paths::updates(file));
        // Without the folder the workers name no machine, and the pass says why nothing comes.
        let _ = post.open(|| uuid::Uuid::new_v4().to_string());
        Self {
            post,
            begin,
            job: None,
            refused: false,
        }
    }

    /// One pass. `allowed` is what the workers file on the disk says now, and `draining` whether
    /// this supervisor is about to end anyway.
    pub fn pass(&mut self, allowed: bool, draining: bool) -> Vec<Line> {
        let mut said = Vec::new();
        if let Some((version, job)) = self.job.take_if(|(_, job)| job.is_finished()) {
            said.push(match job.join().unwrap_or(Err(Reason::StateUnusable)) {
                Ok(()) => (
                    "update_started",
                    format!("Tether updates itself to {version}, as the hub asked."),
                    json!({"version": version}),
                ),
                Err(reason) => (
                    "update_refused",
                    format!("The hub asked for Tether {version}. {reason}"),
                    json!({"version": version, "reason": reason}),
                ),
            });
        }
        if !self.post.allow(allowed) {
            if !std::mem::replace(&mut self.refused, true) {
                said.push((
                    "updates_unavailable",
                    "The folder for updates cannot be used or is not private, so the hub cannot \
                     update this machine."
                        .into(),
                    json!({}),
                ));
            }
            return said;
        }
        self.refused = false;
        if !allowed || self.job.is_some() {
            return said;
        }
        if let Some(request) = self.post.take() {
            if draining {
                // Somebody stops the workers: an update would start them again.
                self.post.answer(&request.id, Err(Reason::ServiceDown));
                return said;
            }
            let (post, begin) = (self.post.clone(), self.begin.clone());
            let version = request.version;
            let job = std::thread::spawn(move || {
                let result = begin(&request);
                post.answer(&request.id, result);
                result
            });
            self.job = Some((version, job));
        }
        said
    }

    /// Waits for a request that is being passed on, so that its worker hears the answer.
    pub fn finish(&mut self) {
        self.post.allow(false);
        if let Some((_, job)) = self.job.take() {
            let _ = job.join();
        }
    }
}

/// Linux updates the running `tether-fleet` itself. Never choose a different program
/// just because someone installed it beside the executable.
pub fn program() -> Option<PathBuf> {
    let own = std::env::current_exe().ok()?.canonicalize().ok()?;
    if cfg!(target_os = "linux") {
        return own.ends_with("tether-fleet").then_some(own);
    }
    Some(own.with_file_name("tether")).filter(|program| program.is_file())
}

fn begin(request: &Request) -> Result<(), Reason> {
    let program = program().ok_or(Reason::UnknownInstall)?;
    // The updater restarts services. A supervisor in a terminal would go on with programs that
    // were exchanged under it.
    if !is_a_service(&program) {
        return Err(Reason::NoService);
    }
    launch::pass_on(&program, request)
}

/// Whether this process is an installed workers service, or the child of one.
fn is_a_service(program: &Path) -> bool {
    let variable = |name: &str| std::env::var(name).ok();
    let Ok(context) = crate::doctor::service::context(&Live, program, &variable) else {
        return false;
    };
    let manager = context.manager();
    context.installed(Kind::Workers).iter().any(|service| {
        manager
            .query(&context.id(service))
            .running()
            .is_some_and(|pid| belongs_to(&Live, std::process::id(), pid))
    })
}

/// Whether an update that does not wait for agents (`--now`) is what stops this supervisor.
pub fn at_once() -> bool {
    UpdateOptions::of_this_program(false).is_some_and(|here| {
        let state = here.folder.state().ok().flatten();
        state.is_some_and(|state| state.now && !state.finished())
            && here.folder.is_locked()
            && here.folder.concerns(&here.own)
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use super::*;

    /// A supervisor's file in `root`, and an updater that says `answer` and remembers what it
    /// was asked.
    fn supervisor(
        root: &Path,
        answer: Result<(), Reason>,
    ) -> (Updating, Post, Arc<Mutex<Vec<Request>>>) {
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let file: WorkersFile = serde_json::from_value(json!({"version": 1,
            "hub": "https://hub.example.com", "pool": root.join("pool"), "state": root,
            "tokens": root.join("tokens"), "hub_updates": true,
            "targets": [{"baseline": "phone@1", "ready": 1}]}))
        .unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let heard = asked.clone();
        let begin = move |request: &Request| {
            heard.lock().unwrap().push(request.clone());
            answer
        };
        let updating = Updating::with(&file, Arc::new(begin));
        (updating, Post::at(paths::updates(&file)), asked)
    }

    fn request(id: &str) -> Request {
        Request {
            id: id.into(),
            version: Version::parse("0.8.0").unwrap(),
            now: false,
        }
    }

    /// Asks as a worker does, while the supervisor makes its passes, and what it logged.
    fn ask(
        updating: &mut Updating,
        post: &Post,
        draining: bool,
    ) -> (Result<(), Reason>, Vec<&'static str>) {
        let post = post.clone();
        let worker = std::thread::spawn(move || post.ask(&request("a1")));
        let mut events = Vec::new();
        let until = Instant::now() + Duration::from_secs(60);
        while !worker.is_finished() || updating.job.is_some() {
            assert!(Instant::now() < until, "no answer");
            let said = updating.pass(true, draining);
            events.extend(said.iter().map(|(event, ..)| *event));
            std::thread::sleep(Duration::from_millis(10));
        }
        (worker.join().unwrap(), events)
    }

    #[test]
    fn a_request_reaches_the_updater_once_and_only_while_the_file_allows_it() {
        let root = tempfile::tempdir().unwrap();
        let (mut updating, post, asked) = supervisor(root.path(), Ok(()));
        let id = post.machine().unwrap();
        assert!(updating.pass(false, false).is_empty());
        assert_eq!(post.ask(&request("a1")), Err(Reason::UpdatedByItsMachine));
        assert!(updating.pass(true, false).is_empty());
        let (said, events) = ask(&mut updating, &post, false);
        assert_eq!((said, &events[..]), (Ok(()), &["update_started"][..]));
        assert_eq!(*asked.lock().unwrap(), [request("a1")]);
        // The next supervisor of the same state folder speaks for the same machine.
        updating.finish();
        assert!(!post.allows());
        let (_next, post, _) = supervisor(root.path(), Ok(()));
        assert_eq!(post.machine(), Some(id));
    }

    #[test]
    fn a_refusal_is_told_and_a_supervisor_that_ends_starts_nothing() {
        let root = tempfile::tempdir().unwrap();
        let (mut updating, post, asked) = supervisor(root.path(), Err(Reason::Busy));
        updating.pass(true, false);
        let (said, events) = ask(&mut updating, &post, false);
        assert_eq!(said, Err(Reason::Busy));
        assert_eq!(events, ["update_refused"]);
        let (said, events) = ask(&mut updating, &post, true);
        assert_eq!(said, Err(Reason::ServiceDown));
        assert!(events.is_empty());
        assert_eq!(asked.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_folder_others_may_write_to_is_said_once_and_takes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let (mut updating, post, asked) = supervisor(root.path(), Ok(()));
        std::fs::set_permissions(post.path(), std::fs::Permissions::from_mode(0o770)).unwrap();
        let events: Vec<_> = (updating.pass(true, false).iter())
            .map(|(event, ..)| *event)
            .collect();
        assert_eq!(events, ["updates_unavailable"]);
        assert!(updating.pass(true, false).is_empty());
        assert!(asked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_supervisor_in_a_terminal_is_no_service() {
        assert!(!is_a_service(&std::env::current_exe().unwrap()));
    }
}
