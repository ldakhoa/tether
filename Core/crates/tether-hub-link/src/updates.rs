//! Updates of Tether itself over the link. The work is done by `tether update`, a process of its
//! own ([`tether_update`]), because it restarts this one. The link passes a hub's request on to
//! it, tells the hub what the update folder says, and tells the updater, through a note in that
//! folder, whether the hub is connected and keeps this Mac's devices back.
//!
//! A worker of a supervisor reports the same, and starts nothing itself: it leaves the request
//! with its supervisor ([`tether_update::supervised`]), which updates the machine once.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tether_service::{Home, Identity, Platform};
use tether_update::state::{Folder, LinkNote, now};
use tether_update::supervised::Post;
use tether_update::{Noted, Progress, Reason, Refused, Report, Request, launch, valid_id};
use tokio::sync::{Mutex, Notify, Semaphore, mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::connector::LinkStatus;
use crate::protocol::HostMessage;

/// How often the link looks at the update folder.
const LOOK_INTERVAL: Duration = Duration::from_secs(2);
/// How often a running update is reported without a change: each answer says how many devices
/// agents still hold.
const REPEAT_INTERVAL: Duration = Duration::from_secs(5);

/// What the link needs to know about the installation it runs from.
#[derive(Clone, Debug)]
pub struct UpdateOptions {
    /// Whether a hub may ask for an update (`tether serve --hub-updates`).
    pub allowed: bool,
    pub folder: Folder,
    /// This process's program: an update of another installation is none of this link's.
    pub own: PathBuf,
    /// The `tether` of the same installation, which starts an update.
    pub program: PathBuf,
    /// For a worker, the folder it shares with its supervisor, which then decides instead of
    /// `allowed`.
    pub supervisor: Option<Post>,
}

impl UpdateOptions {
    /// For the installation this process runs from. None without a home folder.
    pub fn of_this_program(allowed: bool) -> Option<Self> {
        let variable = |name: &str| std::env::var(name).ok();
        let started_as = std::env::current_exe().ok()?;
        let identity = Identity::for_program(&started_as, variable);
        let own = started_as.canonicalize().unwrap_or(started_as);
        Some(Self {
            allowed,
            folder: Folder::of(
                &Home::from_environment(variable)?,
                &identity,
                Platform::current(),
            ),
            program: own.with_file_name("tether"),
            own,
            supervisor: None,
        })
    }

    /// For a worker whose supervisor named their folder in its environment
    /// ([`tether_update::supervised::VARIABLE`]). None for every other process.
    pub fn of_this_worker() -> Option<Self> {
        Post::of_this_worker().and_then(Self::of_a_worker)
    }

    /// For a worker that shares `supervisor` with its supervisor.
    pub fn of_a_worker(supervisor: Post) -> Option<Self> {
        Some(Self {
            supervisor: Some(supervisor),
            ..Self::of_this_program(false)?
        })
    }
}

/// What the link itself knows, beside what the folder says.
struct Known {
    refused: Option<Refused>,
    /// What the hub said last.
    noted: Option<Noted>,
    connected: bool,
    since: i64,
    /// Whether the update held the Mac's devices back at the last look.
    pausing: bool,
    /// Whether this process's note is in the folder.
    written: bool,
}

pub(crate) struct Updates {
    options: UpdateOptions,
    /// Whether the hub of the present connection knows about updates.
    pauses: AtomicBool,
    known: Mutex<Known>,
    latest: watch::Sender<Report>,
    look: Notify,
    asking: Arc<Semaphore>,
}

impl Updates {
    pub fn new(options: UpdateOptions) -> Arc<Self> {
        let report = Report {
            allowed: options.allowed,
            ..Report::default()
        };
        Arc::new(Self {
            options,
            pauses: AtomicBool::new(false),
            known: Mutex::new(Known {
                refused: None,
                noted: None,
                connected: false,
                since: now(),
                pausing: false,
                written: false,
            }),
            latest: watch::channel(report).0,
            look: Notify::new(),
            asking: Arc::new(Semaphore::new(1)),
        })
    }

    /// Looks at the folder until `cancel`, and takes this process's note away then.
    pub async fn run(
        self: Arc<Self>,
        status: watch::Receiver<LinkStatus>,
        cancel: CancellationToken,
    ) {
        loop {
            let connected = matches!(*status.borrow(), LinkStatus::Connected { .. });
            self.refresh(Some(connected)).await;
            tokio::select! {
                () = cancel.cancelled() => break,
                () = tokio::time::sleep(LOOK_INTERVAL) => {}
                () = self.look.notified() => {}
            }
        }
        let folder = self.options.folder.clone();
        let _ = tokio::task::spawn_blocking(move || folder.remove_link(std::process::id())).await;
    }

    /// Reads the folder, writes what the updater waits for and has a change reported.
    async fn refresh(&self, connected: Option<bool>) {
        let mut known = self.known.lock().await;
        if let Some(connected) = connected
            && connected != known.connected
        {
            known.connected = connected;
            known.since = now();
        }
        let UpdateOptions {
            allowed,
            folder,
            own,
            supervisor,
            ..
        } = self.options.clone();
        let mut note = LinkNote {
            pid: std::process::id(),
            connected: known.connected,
            since: known.since,
            pauses: self.pauses.load(Ordering::Relaxed),
            noted: known.noted.clone(),
            worker: supervisor.is_some(),
        };
        let (was_pausing, written) = (known.pausing, known.written);
        let looked = tokio::task::spawn_blocking(move || {
            let mut update = folder.progress().filter(|_| folder.concerns(&own));
            let pausing = update.as_ref().is_some_and(Progress::pauses);
            if pausing && !was_pausing {
                // An answer from before says nothing about the devices given out since.
                note.noted = None;
            }
            let running = update
                .as_ref()
                .is_some_and(|update| update.outcome.is_none());
            if running {
                let _ = folder.write_link(&note);
            } else if written {
                folder.remove_link(note.pid);
            }
            if let Some(update) = &mut update
                && !running
                && !update.noted
                && note
                    .noted
                    .as_ref()
                    .is_some_and(|noted| noted.id == update.id && noted.holds.is_none())
            {
                update.noted = folder.note(&update.id).is_ok();
            }
            let report = Report {
                allowed: supervisor.as_ref().map_or(allowed, Post::allows),
                newest: folder.newest(),
                update,
                refused: None,
                machine: supervisor.as_ref().and_then(Post::machine),
            };
            (report, note.noted, pausing, running)
        })
        .await;
        let Ok((report, noted, pausing, running)) = looked else {
            return;
        };
        known.noted = noted;
        known.pausing = pausing;
        known.written = running;
        let report = Report {
            refused: known.refused.clone(),
            ..report
        };
        self.latest.send_if_modified(|latest| {
            let changed = *latest != report;
            *latest = report;
            changed
        });
    }

    /// Whether an update holds this Mac's devices back now. The hello says so, because the hub
    /// could give one out before the first report.
    pub async fn holds_back(&self) -> bool {
        self.refresh(None).await;
        self.latest
            .borrow()
            .update
            .as_ref()
            .is_some_and(Progress::pauses)
    }

    /// Whether the hub that just welcomed this Mac takes reports.
    pub fn welcomed(&self, pauses: bool) {
        self.pauses.store(pauses, Ordering::Relaxed);
        self.look.notify_one();
    }

    /// Sends the report now, after each change and every few seconds while an update runs, until
    /// the connection ends.
    pub fn reporter(
        &self,
        outgoing: mpsc::Sender<HostMessage>,
    ) -> impl Future<Output = ()> + use<> {
        let mut latest = self.latest.subscribe();
        async move {
            loop {
                let report = latest.borrow_and_update().clone();
                let running = report.running().is_some();
                if outgoing.send(HostMessage::Updates(report)).await.is_err() {
                    return;
                }
                let wait = if running {
                    REPEAT_INTERVAL
                } else {
                    Duration::MAX
                };
                if let Ok(Err(_)) = tokio::time::timeout(wait, latest.changed()).await {
                    return;
                }
            }
        }
    }

    /// Takes a request from the hub. Returns at once; the report says what came of it.
    pub fn take(self: &Arc<Self>, request: Request) {
        if !valid_id(&request.id) {
            return;
        }
        let this = Arc::clone(self);
        let turn = Arc::clone(&self.asking).try_acquire_owned();
        tokio::spawn(async move {
            let id = request.id.clone();
            let refused = match turn {
                _ if this.options.supervisor.is_none() && !this.options.allowed => {
                    Some(Reason::UpdatesOff)
                }
                Err(_) => Some(Reason::Busy),
                Ok(turn) => {
                    let options = this.options.clone();
                    let asked = tokio::task::spawn_blocking(move || {
                        let answer = match &options.supervisor {
                            Some(supervisor) => supervisor.ask(&request),
                            None => launch::pass_on(&options.program, &request),
                        };
                        drop(turn);
                        answer
                    });
                    asked.await.unwrap_or(Err(Reason::StateUnusable)).err()
                }
            };
            if let Some(reason) = refused {
                this.known.lock().await.refused = Some(Refused { id, reason });
            }
            this.look.notify_one();
        });
    }

    /// Takes the hub's answer to a report.
    pub async fn noted(&self, noted: Noted) {
        if valid_id(&noted.id) {
            self.known.lock().await.noted = Some(noted);
            self.look.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// The programs of an npm package under `prefix` in `root`.
    fn bin(root: &std::path::Path, prefix: &str) -> PathBuf {
        root.join(prefix)
            .join("lib/node_modules/@tether-cli/tether/bin")
    }

    fn package(prefix: PathBuf) -> serde_json::Value {
        serde_json::json!({"method": "npm", "manager": prefix.join("bin/npm"), "prefix": prefix})
    }

    fn options(root: &std::path::Path, allowed: bool) -> UpdateOptions {
        let own = bin(root, "").join("tether-daemon");
        UpdateOptions {
            allowed,
            folder: Folder::at(root.join("Update")),
            program: own.with_file_name("tether"),
            own,
            supervisor: None,
        }
    }

    /// A folder with an update at `stage`, as the updater writes it, and the lock it holds.
    fn update(
        root: &std::path::Path,
        change: impl FnOnce(&mut serde_json::Value),
    ) -> tether_update::state::Lock {
        let folder = Folder::at(root.join("Update"));
        folder.open().unwrap();
        let mut state = serde_json::json!({
            "format": 1, "id": "a1", "by_hub": true, "from": "0.7.0", "to": "0.8.0",
            "stage": "waiting", "started_at": 5, "now": false,
            "package": package(root.to_path_buf()),
            "services": [],
        });
        change(&mut state);
        std::fs::write(folder.path().join("state.json"), state.to_string()).unwrap();
        std::fs::set_permissions(
            folder.path().join("state.json"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        folder.lock().unwrap().unwrap()
    }

    fn notes(root: &std::path::Path) -> Vec<LinkNote> {
        Folder::at(root.join("Update")).links(&|_| true)
    }

    #[tokio::test]
    async fn the_updater_hears_what_the_hub_said_and_only_about_this_pause() {
        let place = tempfile::tempdir().unwrap();
        let root = place.path().canonicalize().unwrap();
        let updates = Updates::new(options(&root, false));
        // Nothing runs: the link leaves nothing behind.
        assert!(!updates.holds_back().await);
        assert!(!root.join("Update").exists());

        let lock = update(&root, |state| state["stage"] = "copying".into());
        updates.welcomed(true);
        updates.refresh(Some(true)).await;
        assert!(!updates.holds_back().await, "copying disturbs nobody");
        let early = Noted {
            id: "a1".into(),
            holds: Some(0),
        };
        updates.noted(early.clone()).await;
        drop(lock);

        let lock = update(&root, |_| {});
        assert!(updates.holds_back().await);
        let [note] = &notes(&root)[..] else {
            panic!("one note")
        };
        assert!(note.connected && note.pauses);
        assert_eq!(note.noted, None, "said before the pause began");
        updates.noted(early.clone()).await;
        updates.refresh(None).await;
        assert_eq!(notes(&root)[0].noted, Some(early));
        assert_eq!(notes(&root)[0].pid, std::process::id());
        drop(lock);

        // It ended. The hub's word about the pause does not count as having heard of the end.
        let _lock = update(&root, |state| {
            state["outcome"] = "failed".into();
            state["reason"] = "install_failed".into();
        });
        updates.refresh(None).await;
        assert!(notes(&root).is_empty());
        let told = |updates: &Updates| updates.latest.borrow().update.clone().unwrap();
        assert!(!told(&updates).noted);
        let heard = Noted {
            id: "a1".into(),
            holds: None,
        };
        updates.noted(heard).await;
        updates.refresh(None).await;
        assert!(told(&updates).noted);
        // Also after a restart of this process.
        let updates = Updates::new(options(&root, false));
        updates.refresh(None).await;
        assert!(told(&updates).noted);
    }

    #[tokio::test]
    async fn an_update_of_another_installation_is_not_reported() {
        let place = tempfile::tempdir().unwrap();
        let root = place.path().canonicalize().unwrap();
        let _lock = update(&root, |state| {
            state["package"] = package(root.join("other"));
        });
        let updates = Updates::new(options(&root, true));
        assert!(!updates.holds_back().await);
        assert_eq!(updates.latest.borrow().update, None);
        assert!(updates.latest.borrow().allowed);
    }

    #[tokio::test]
    async fn a_mac_that_does_not_allow_it_starts_nothing_for_the_hub() {
        let place = tempfile::tempdir().unwrap();
        let root = place.path().canonicalize().unwrap();
        let bin = bin(&root, "");
        std::fs::create_dir_all(&bin).unwrap();
        let script = "#!/bin/sh\necho ran >> \"$(dirname \"$0\")/ran\"\n\
                      echo '{\"refused\":\"no_service\"}'\n";
        std::fs::write(bin.join("tether"), script).unwrap();
        std::fs::set_permissions(bin.join("tether"), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        for (allowed, reason) in [(false, Reason::UpdatesOff), (true, Reason::NoService)] {
            let updates = Updates::new(options(&root, allowed));
            let mut latest = updates.latest.subscribe();
            let cancel = CancellationToken::new();
            let (_status, status) = watch::channel(LinkStatus::Connecting);
            let looking = tokio::spawn(Arc::clone(&updates).run(status, cancel.clone()));
            for id in ["../a1", "a1"] {
                updates.take(Request {
                    id: id.into(),
                    version: tether_update::Version::parse("0.8.0").unwrap(),
                    now: false,
                });
            }
            let answered = latest.wait_for(|report| report.refused.is_some());
            let report = tokio::time::timeout(Duration::from_secs(60), answered)
                .await
                .expect("an answer in time")
                .unwrap()
                .clone();
            let id = "a1".to_owned();
            assert_eq!(report.refused, Some(Refused { id, reason }));
            assert_eq!(bin.join("ran").exists(), allowed);
            cancel.cancel();
            looking.await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_worker_names_its_machine_and_leaves_the_request_with_the_supervisor() {
        let place = tempfile::tempdir().unwrap();
        let root = place.path().canonicalize().unwrap();
        let supervisor = Post::at(root.join("supervisor"));
        supervisor.open(|| "machine-1".into()).unwrap();
        let updates = Updates::new(UpdateOptions {
            supervisor: Some(supervisor.clone()),
            ..options(&root, false)
        });
        let ask = |id: &str| {
            updates.take(Request {
                id: id.into(),
                version: tether_update::Version::parse("0.8.0").unwrap(),
                now: false,
            });
        };
        let mut latest = updates.latest.subscribe();
        let cancel = CancellationToken::new();
        let (_status, status) = watch::channel(LinkStatus::Connecting);
        let looking = tokio::spawn(Arc::clone(&updates).run(status, cancel.clone()));
        let mut hear = async |id: &str| {
            let about = |report: &Report| {
                let refused = report.refused.as_ref();
                report.machine.is_some() && refused.is_some_and(|refused| refused.id == id)
            };
            tokio::time::timeout(Duration::from_secs(60), latest.wait_for(about))
                .await
                .expect("an answer in time")
                .unwrap()
                .clone()
        };

        ask("a1");
        let report = hear("a1").await;
        assert_eq!(report.machine.as_deref(), Some("machine-1"));
        assert!(!report.allowed);
        assert_eq!(
            report.refused.unwrap().reason,
            Reason::UpdatedByItsMachine,
            "its supervisor does not allow it"
        );

        assert!(supervisor.allow(true));
        ask("a2");
        let taken = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                if let Some(taken) = supervisor.take() {
                    return taken;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the request in time");
        assert_eq!(taken.id, "a2");
        supervisor.answer("a2", Err(Reason::NoService));
        let report = hear("a2").await;
        assert!(report.allowed);
        assert_eq!(report.refused.unwrap().reason, Reason::NoService);
        cancel.cancel();
        looking.await.unwrap();
    }
}
