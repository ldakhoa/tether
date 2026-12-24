//! Listing, installing and removing, with the checks repeated under the platform's lock right
//! before a tool runs.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::ios::ImageId;
use crate::places::{self, Places};
use crate::run::{Ended, Limits, Patience, percent, work};
use crate::store::{Folder, LastResult, Lock, Operation, Owned};
use crate::wire::{Row, RowState};
use crate::{Component, Platform, Reason, Refusal, Tools, android, ios};

/// Free space an installation needs on top of what the Mac keeps free: the download and the
/// unpacked result lie side by side for a while.
const IOS_NEEDS: u64 = 8_000_000_000;
const ANDROID_NEEDS: u64 = 2_000_000_000;
/// A removal does not wait long for its turn: an installation can take hours.
const REMOVAL_WAIT: Duration = Duration::from_secs(10);
const REMOVAL_LIMIT: Duration = Duration::from_secs(60);
/// Once stopped, how long an operation may still take to see and record what its tool did. A
/// removal's tool that needs longer is left alone.
const STOP_GRACE: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_millis(200);
/// CoreSimulator lists a new runtime a little after the download command has ended.
const APPEARS_WITHIN: Duration = Duration::from_secs(60);

/// Stops an operation from another thread.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn set(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Another component's operation runs on this Mac.
    Waiting,
    /// The same component is being installed already; this request takes its result.
    Joined,
    Downloading,
    Installing,
    Removing,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub percent: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Installed,
    AlreadyInstalled,
    Removed,
    /// There was nothing to remove.
    NotInstalled,
    /// A dry run found nothing in the way.
    WouldRemove,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    pub outcome: Outcome,
    /// Whether another request did the work.
    #[serde(default)]
    pub joined: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// Android licenses this installation accepted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub licences: Vec<String>,
}

/// Who allowed Tether to accept an Android license.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LicenceBy {
    /// The person who typed the command, with its option.
    Command,
    /// The Mac's own setting.
    Setting,
}

pub struct Install<'a> {
    /// The most it may take, waiting included.
    pub limit: Duration,
    pub accept_licences: Option<LicenceBy>,
    pub cancel: &'a Cancel,
    /// Whether a booking on the fleet hub needs it, which the record keeps.
    pub for_booking: bool,
}

#[derive(Debug)]
pub struct Manager {
    tools: Tools,
    folder: PathBuf,
}

/// One platform's component as it is now.
struct Found {
    component: Option<Component>,
    identity: String,
    image: Option<(ImageId, bool)>,
    row: Row,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn new_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{}-{time}-{next}", std::process::id())
}

impl Manager {
    /// `folder` is [`crate::state_folder`], or a test's own.
    pub fn new(tools: Tools, folder: PathBuf) -> Self {
        Self { tools, folder }
    }

    fn found(
        &self,
        folder: &Folder,
        platform: Platform,
        patience: &Patience<'_>,
    ) -> Result<Vec<Found>, Refusal> {
        let places = places::read(folder);
        let mut found = self
            .unowned(platform, &places, patience)
            .map_err(|refusal| {
                // A query that was stopped looks like one that failed.
                if patience.is_over() {
                    Reason::Stopped.into()
                } else {
                    refusal
                }
            })?;
        let owned = folder.owned(platform);
        for one in &mut found {
            let Some(key) = one.component.as_ref().map(Component::key) else {
                continue;
            };
            let record = owned
                .iter()
                .find(|record| record.component == key && record.identity == one.identity);
            one.row.installed_at = record.map(|record| record.installed_at);
            one.row.for_booking = record.is_some_and(|record| record.for_booking);
        }
        Ok(found)
    }

    fn unowned(
        &self,
        platform: Platform,
        places: &Places,
        patience: &Patience<'_>,
    ) -> Result<Vec<Found>, Refusal> {
        Ok(match platform {
            Platform::Ios => ios::runtimes(&self.tools, places, patience)?
                .into_iter()
                .map(|runtime| Found {
                    component: runtime.component,
                    identity: runtime.identity,
                    image: Some((runtime.id, runtime.deletable)),
                    row: runtime.row,
                })
                .collect(),
            Platform::Android => android::images(&self.tools, places)?
                .into_iter()
                .map(|image| Found {
                    component: image.component,
                    identity: image.identity,
                    image: None,
                    row: image.row,
                })
                .collect(),
        })
    }

    /// What is installed for a platform.
    pub fn list(&self, platform: Platform, cancel: &Cancel) -> Result<Vec<Row>, Refusal> {
        let folder = Folder::open(&self.folder)?;
        let found = self.found(&folder, platform, &Patience::new(cancel, Duration::ZERO))?;
        Ok(found.into_iter().map(|one| one.row).collect())
    }

    /// How much space is missing for `needs` bytes on top of what the Mac keeps free.
    fn missing(&self, platform: Platform, floor: u64, needs: u64) -> Result<Option<u64>, Refusal> {
        let disk = match platform {
            Platform::Ios => Some(&self.tools.ios_disk),
            Platform::Android => self.tools.sdk_root.as_ref(),
        };
        let free = disk
            .and_then(|disk| (self.tools.free)(disk))
            .ok_or(Reason::ToolsMissing)?;
        let missing = floor.saturating_add(needs).saturating_sub(free);
        Ok((missing > 0).then_some(missing))
    }

    /// Checks what an installation needs before it waits or runs.
    fn tools_ready(&self, component: &Component) -> Result<(), Refusal> {
        let command = match component.platform() {
            Platform::Ios => self
                .tools
                .ios_runtimes()
                .and(self.tools.download_ios(component)),
            Platform::Android => self.tools.install_android(component),
        };
        command.map(drop).ok_or(Reason::ToolsMissing.into())
    }

    /// Installs a component, or takes the result of the installation of it that runs already.
    pub fn install(
        &self,
        component: &Component,
        id: Option<&str>,
        options: &Install<'_>,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Done, Refusal> {
        let deadline = Instant::now() + options.limit;
        let platform = component.platform();
        let key = component.key();
        self.tools_ready(component)?;
        let folder = Folder::open(&self.folder)?;
        let mut joined: Option<String> = None;
        let mut told = None;
        let lock = loop {
            if let Some(lock) = Lock::try_take(&folder, platform.as_str())? {
                break lock;
            }
            let running = folder.operation(platform);
            joined = running
                .filter(|running| running.install && running.component == key)
                .map(|running| running.id)
                .or(joined);
            let phase = if joined.is_some() {
                Phase::Joined
            } else {
                Phase::Waiting
            };
            if told.replace(phase) != Some(phase) {
                progress(Progress {
                    phase,
                    percent: None,
                });
            }
            if options.cancel.is_set() {
                return Err(Reason::Stopped.into());
            }
            if Instant::now() >= deadline {
                return Err(match joined {
                    Some(_) => Refusal::from(Reason::InstallTimeout)
                        .after_start()
                        .after_joining(),
                    None => Reason::ComponentBusy.into(),
                });
            }
            std::thread::sleep(POLL);
        };
        if let Some(joined) = joined
            && let Some(last) = folder.last_result(platform)
            && last.id == joined
        {
            match (last.done, last.refusal) {
                (Some(done), _) => {
                    return Ok(Done {
                        joined: true,
                        licences: Vec::new(),
                        ..done
                    });
                }
                // Ended for a reason of the other request, not of the component: try here.
                (None, Some(refusal))
                    if matches!(refusal.reason, Reason::Stopped | Reason::InstallTimeout)
                        || (refusal.reason == Reason::LicenceNotAccepted
                            && options.accept_licences.is_some()) => {}
                (None, Some(refusal)) => return Err(refusal.after_joining()),
                (None, None) => (),
            }
        }
        // From here nobody else in this account installs or removes on this platform. What an
        // interrupted operation left is not Tether's.
        folder.set_operation(platform, None)?;
        let patience = Patience::new(options.cancel, Duration::ZERO);
        let before = self.found(&folder, platform, &patience)?;
        if let Some(there) = before.iter().find(|one| one.is(component)) {
            return Ok(Done {
                outcome: Outcome::AlreadyInstalled,
                joined: false,
                size_bytes: Some(there.row.size_bytes),
                build: there.row.build.clone(),
                licences: Vec::new(),
            });
        }
        let floor = places::read(&folder).floor;
        let needs = match platform {
            Platform::Ios => IOS_NEEDS,
            Platform::Android => ANDROID_NEEDS,
        };
        if let Some(missing) = self.missing(platform, floor, needs)? {
            return Err(disk_refusal(missing));
        }
        if options.cancel.is_set() {
            return Err(Reason::Stopped.into());
        }
        let operation = Operation {
            id: id.map_or_else(new_id, str::to_owned),
            component: key,
            install: true,
            started: now(),
        };
        folder.set_operation(platform, Some(&operation))?;
        let known: Vec<String> = before.into_iter().map(|one| one.identity).collect();
        let result = self
            .run_installer(
                &folder, &lock, component, &known, floor, deadline, options, progress,
            )
            .map_err(Refusal::after_start);
        let last = LastResult {
            id: operation.id,
            done: result.as_ref().ok().cloned(),
            refusal: result.as_ref().err().cloned(),
        };
        let _ = folder.set_last_result(platform, &last);
        let _ = folder.set_operation(platform, None);
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn run_installer(
        &self,
        folder: &Folder,
        lock: &Lock,
        component: &Component,
        known: &[String],
        floor: u64,
        deadline: Instant,
        options: &Install<'_>,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Done, Refusal> {
        let platform = component.platform();
        let (command, accept) = match platform {
            Platform::Ios => (self.tools.download_ios(component), None),
            Platform::Android => (
                self.tools.install_android(component),
                options.accept_licences,
            ),
        };
        let low = || matches!(self.missing(platform, floor, 0), Ok(Some(_)));
        let shown = RefCell::new(Progress {
            phase: Phase::Downloading,
            percent: None,
        });
        progress(*shown.borrow());
        let (ended, output) = work(
            command,
            lock.as_fd(),
            accept.is_some(),
            &Limits {
                deadline,
                patience: &Patience::new(options.cancel, Duration::ZERO),
                leave: false,
                disk_low: &low,
            },
            |text| {
                let Some(percent) = percent(text) else { return };
                let phase = if text.contains("Unzip") || text.contains("Install") {
                    Phase::Installing
                } else {
                    Phase::Downloading
                };
                let new = Progress {
                    phase,
                    percent: Some(percent),
                };
                if shown.replace(new) != new {
                    progress(new);
                }
            },
        );
        folder.write_log(
            platform,
            &format!("install {} at {}: {ended:?}", component.key(), now()),
            &output,
        );
        let text = String::from_utf8_lossy(&output);
        let licences = match platform {
            Platform::Ios => Vec::new(),
            Platform::Android => android::licences(&text),
        };
        if let Some(by) = accept {
            for licence in &licences {
                let by = match by {
                    LicenceBy::Command => "the command's option",
                    LicenceBy::Setting => "this Mac's setting",
                };
                folder.note_licence(&format!(
                    "{} {licence} accepted for {} by {by}",
                    now(),
                    component.key()
                ));
            }
        }
        match ended {
            Ended::Exited(true) => (),
            Ended::Exited(false) => {
                let lower = text.to_lowercase();
                let missing = self.missing(platform, floor, 0)?;
                return Err(if missing.is_some() || lower.contains("no space left") {
                    disk_refusal(missing.unwrap_or(0))
                } else if accept.is_none() && !licences.is_empty() {
                    licence_refusal(licences)
                } else if no_such_component(&lower) {
                    Reason::ComponentUnknown.into()
                } else {
                    Reason::InstallFailed.into()
                });
            }
            Ended::TimedOut => return Err(Reason::InstallTimeout.into()),
            Ended::Cancelled | Ended::Left => return Err(Reason::Stopped.into()),
            Ended::DiskLow => {
                return Err(disk_refusal(self.missing(platform, floor, 0)?.unwrap_or(0)));
            }
            Ended::NotStarted => return Err(Reason::ToolsMissing.into()),
        }
        // The tool says it is done; only the component itself counts.
        let appears = Instant::now() + APPEARS_WITHIN;
        let patience = Patience::new(options.cancel, STOP_GRACE);
        let there = loop {
            let found = self.found(folder, platform, &patience)?;
            if let Some(there) = found.into_iter().find(|one| one.is(component)) {
                break there;
            }
            if platform == Platform::Android {
                return Err(if accept.is_none() && !licences.is_empty() {
                    licence_refusal(licences)
                } else if no_such_component(&text.to_lowercase()) {
                    Reason::ComponentUnknown.into()
                } else {
                    Reason::InstallFailed.into()
                });
            }
            progress(Progress {
                phase: Phase::Installing,
                percent: None,
            });
            if options.cancel.is_set() {
                return Err(Reason::Stopped.into());
            }
            if Instant::now() >= deadline {
                return Err(Reason::InstallTimeout.into());
            }
            if Instant::now() >= appears {
                return Err(Reason::InstallFailed.into());
            }
            std::thread::sleep(POLL);
        };
        // One that was there before this run is not this run's.
        if !known.contains(&there.identity) {
            let owned = Owned {
                component: component.key(),
                identity: there.identity,
                installed_at: now(),
                for_booking: options.for_booking,
            };
            folder.set_owned(platform, component, Some(owned))?;
        }
        Ok(Done {
            outcome: Outcome::Installed,
            joined: false,
            size_bytes: Some(there.row.size_bytes),
            build: there.row.build,
            licences,
        })
    }

    /// Removes a component Tether installed and nothing uses. A dry run makes every check and
    /// stops there.
    ///
    /// Stopped before its tool ran, it changes nothing. Stopped later, it waits a few seconds and
    /// then leaves the tool alone, which keeps the platform's turn until it has ended.
    pub fn remove(
        &self,
        component: &Component,
        id: Option<&str>,
        dry_run: bool,
        cancel: &Cancel,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Done, Refusal> {
        let platform = component.platform();
        self.tools_ready(component)?;
        let folder = Folder::open(&self.folder)?;
        let deadline = Instant::now() + REMOVAL_WAIT;
        let lock = loop {
            if let Some(lock) = Lock::try_take(&folder, platform.as_str())? {
                break lock;
            }
            if cancel.is_set() {
                return Err(Reason::Stopped.into());
            }
            if dry_run || Instant::now() >= deadline {
                return Err(Reason::ComponentBusy.into());
            }
            std::thread::sleep(POLL);
        };
        let done = |outcome, row: Option<Row>| Done {
            outcome,
            joined: false,
            size_bytes: row.as_ref().map(|row| row.size_bytes),
            build: row.and_then(|row| row.build),
            licences: Vec::new(),
        };
        if !dry_run {
            // What an interrupted operation left.
            folder.set_operation(platform, None)?;
        }
        let found = self.found(&folder, platform, &Patience::new(cancel, Duration::ZERO))?;
        let mut same = found
            .into_iter()
            .filter(|one| one.component.as_ref() == Some(component));
        let Some(there) = same.next() else {
            return Ok(done(Outcome::NotInstalled, None));
        };
        // Two images of one version share their devices; Tether never made that situation.
        let deletable = there.image.as_ref().is_none_or(|(_, deletable)| *deletable);
        if there.row.installed_at.is_none() || !deletable || same.next().is_some() {
            return Err(Reason::ComponentNotOwned.into());
        }
        let devices = there.row.devices.total();
        if devices > 0 {
            let mut refusal = Refusal::from(Reason::ComponentInUse);
            refusal.devices = Some(devices);
            return Err(refusal);
        }
        if dry_run {
            return Ok(done(Outcome::WouldRemove, Some(there.row)));
        }
        if cancel.is_set() {
            return Err(Reason::Stopped.into());
        }
        progress(Progress {
            phase: Phase::Removing,
            percent: None,
        });
        folder.set_operation(
            platform,
            Some(&Operation {
                id: id.map_or_else(new_id, str::to_owned),
                component: component.key(),
                install: false,
                started: now(),
            }),
        )?;
        let command = match &there.image {
            Some((image, _)) => self.tools.delete_ios(image),
            None => self.tools.uninstall_android(component),
        };
        let patience = Patience::new(cancel, STOP_GRACE);
        let deadline = Instant::now() + REMOVAL_LIMIT;
        let (ended, output) = work(
            command,
            lock.as_fd(),
            false,
            &Limits {
                deadline,
                patience: &patience,
                leave: true,
                disk_low: &|| false,
            },
            |_| (),
        );
        folder.write_log(
            platform,
            &format!("remove {} at {}: {ended:?}", component.key(), now()),
            &output,
        );
        if ended == Ended::Left {
            // The operation goes on without Tether, so its file and its turn stay. Whoever gets
            // the turn next clears the file and looks at what is there.
            lock.leave_to_tool();
            return Err(Refusal::from(Reason::Stopped).after_start());
        }
        let result = if ended == Ended::Exited(true) {
            self.wait_until_gone(&folder, platform, &there.identity, deadline, &patience)
        } else {
            Err(Reason::RemoveFailed.into())
        };
        let result = result.map_err(Refusal::after_start).map(|()| {
            // It is gone, whether or not the record can be written: a record left behind names
            // an identity nothing else gets.
            let _ = folder.set_owned(platform, component, None);
            done(Outcome::Removed, Some(there.row))
        });
        let _ = folder.set_operation(platform, None);
        result
    }

    /// CoreSimulator deletes in the background, after its command has ended.
    fn wait_until_gone(
        &self,
        folder: &Folder,
        platform: Platform,
        identity: &str,
        deadline: Instant,
        patience: &Patience<'_>,
    ) -> Result<(), Refusal> {
        loop {
            let found = self.found(folder, platform, patience)?;
            if !found.iter().any(|one| one.identity == identity) {
                return Ok(());
            }
            if platform == Platform::Android || Instant::now() >= deadline {
                return Err(Reason::RemoveFailed.into());
            }
            if patience.is_over() {
                return Err(Reason::Stopped.into());
            }
            std::thread::sleep(POLL);
        }
    }
}

impl Found {
    /// Whether this is the component, installed and usable.
    fn is(&self, component: &Component) -> bool {
        self.component.as_ref() == Some(component) && self.row.state == RowState::Installed
    }
}

fn disk_refusal(missing: u64) -> Refusal {
    let mut refusal = Refusal::from(Reason::InsufficientDisk);
    refusal.missing_bytes = Some(missing).filter(|bytes| *bytes > 0);
    refusal
}

fn licence_refusal(licences: Vec<String>) -> Refusal {
    let mut refusal = Refusal::from(Reason::LicenceNotAccepted);
    refusal.licence = licences.into_iter().next();
    refusal
}

/// The tools' words for a version that does not exist.
fn no_such_component(output: &str) -> bool {
    ["failed to find package", "is not available for download"]
        .iter()
        .any(|words| output.contains(words))
}
