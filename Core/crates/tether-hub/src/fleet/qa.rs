//! One explicit browser confirmation follows the selected device through boot.
//! It never contacts a Mac. The browser must still hold the session and obtain
//! ordinary approval on the host for each operation.
use super::{DeviceSummary, LiveHost, Member, Shared, browser::holds, host_current, lock, secrets};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use tether_hub_link::agent::{self, build::Platform};
use tether_hub_link::protocol::{HOLDER_MEMBER, SESSION_HELD};
use tokio::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

const LIMIT: Duration = Duration::from_secs(300);

#[derive(Deserialize)]
pub(crate) struct Request {
    pub member: String,
    pub device: String,
    pub build: i64,
    pub session: Option<String>,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Inspect {},
    Confirm { revision: String, clean: bool },
    Install { confirmation: String },
    Reset { confirmation: String },
}

#[derive(PartialEq, Eq, serde::Serialize)]
pub(crate) struct Build {
    pub id: i64,
    pub file: String,
    pub digest: String,
    pub bundle: Option<String>,
}

pub(crate) enum Answer {
    Ready(Value),
    Pending,
}

#[derive(PartialEq)]
struct Grant {
    id: String,
    since: i64,
}

fn grant(row: &DeviceSummary, member: &str) -> Option<Grant> {
    let session = row.session.as_ref()?;
    let id = session.id.as_ref()?;
    (session.state == SESSION_HELD
        && session.holder == HOLDER_MEMBER
        && !id.is_empty()
        && session.member.as_ref()?.id == member)
        .then(|| Grant {
            id: id.clone(),
            since: session.since,
        })
}

struct Intent {
    at: Instant,
    confirmation_hash: String,
    cookie_hash: String,
    member: String,
    cancel: CancellationToken,
    grant: Option<Grant>,
    build: Build,
    clean: bool,
    phase: Phase,
}

#[derive(PartialEq)]
enum Phase {
    Confirmed,
    Installing,
    Installed,
}

impl Intent {
    fn current(&self) -> bool {
        self.at.elapsed() < LIMIT && !self.cancel.is_cancelled()
    }

    fn observe(&mut self, old: &DeviceSummary, row: &DeviceSummary) -> bool {
        if !self.current()
            || row.unavailable_reason.is_some()
            || !matches!(row.state.as_str(), "booting" | "booted" | "shutdown")
            || (old.state == "booted" && row.state != "booted")
            || (old.state == "booting" && row.state == "shutdown")
        {
            return false;
        }
        if row.session.is_none() {
            return self.grant.is_none();
        }
        let Some(reported) = grant(row, &self.member) else {
            return false;
        };
        if let Some(current) = &self.grant {
            if current != &reported {
                return false;
            }
        } else {
            // Latch the first exact hold. A later hold by the same account
            // is a different grant, even if the device has the same name.
            self.grant = Some(reported);
        }
        if receipt(old) == receipt(row) && event(old) == event(row) {
            return true;
        }
        // A repeated successful install of the same archive has the same
        // digest. Require a new event, and never adopt a second replacement.
        if self.phase != Phase::Installing
            || !receipt(row).is_some_and(|value| value == self.build.receipt())
            || !single_install(event(old), event(row))
        {
            return false;
        }
        self.phase = Phase::Installed;
        true
    }
}

fn receipt(row: &DeviceSummary) -> Option<&str> {
    row.session.as_ref()?.installation.as_deref()
}

fn event(row: &DeviceSummary) -> Option<u64> {
    row.session.as_ref()?.installation_event
}

// Older hosts only report a changed receipt. Once a counter is present,
// any gap, rollback or missing counter could hide another installation.
fn single_install(previous: Option<u64>, current: Option<u64>) -> bool {
    match (previous, current) {
        (None, None) => true,
        (_, None) => false,
        (before, Some(after)) => before.unwrap_or(0).checked_add(1) == Some(after),
    }
}

impl Build {
    pub fn receipt(&self) -> String {
        format!("{}:{}", self.id, self.digest)
    }
}

struct Slot {
    revision: String,
    intent: Option<Intent>,
}

#[derive(Default)]
pub(super) struct Slots(HashMap<String, Slot>);

impl Slots {
    pub(super) fn remove(&mut self, device: &str) {
        self.0.remove(device);
    }

    // Bounded by the live inventory. Discard state on disappearance, replacement
    // and takeover, even when there was no browser request during the change.
    pub(super) fn observe(&mut self, previous: &[DeviceSummary], current: &[DeviceSummary]) {
        if self.0.is_empty() {
            return;
        }
        let before: HashMap<_, _> = previous.iter().map(|r| (&r.id, r)).collect();
        let after: HashMap<_, _> = current.iter().map(|r| (&r.id, r)).collect();
        self.0.retain(|device, slot| {
            let (Some(old), Some(row)) = (before.get(device), after.get(device)) else {
                return false;
            };
            if old.model != row.model
                || old.platform != row.platform
                || old.kind != row.kind
                || old.os_version != row.os_version
                || old.name != row.name
                || old.worker_image != row.worker_image
            {
                return false;
            }
            if old != row {
                slot.revision = secrets::random_secret();
                if slot.intent.as_mut().is_some_and(|i| !i.observe(old, row)) {
                    slot.intent = None;
                }
            }
            true
        });
    }
}

impl LiveHost {
    fn qa_row(&self, device: &str) -> Option<(&DeviceSummary, Platform)> {
        if !self.requires_session_id {
            return None;
        }
        let row = self.browser_device(device)?;
        let platform = Platform::for_device(&row.kind, &row.platform)?;
        Some((row, platform))
    }
}

impl Shared {
    pub(crate) fn qa_platform(&self, id: &str, device: &str) -> Option<Platform> {
        Some(lock(&self.hosts).get(id)?.qa_row(device)?.1)
    }

    pub(crate) fn start_qa(
        &self,
        member: &Member,
        cookie: &str,
        id: &str,
        input: Request,
        checked: Checked,
    ) -> Option<Answer> {
        let registry = lock(&self.registry);
        let fleet = &registry.fleet;
        if member.cancel.is_cancelled()
            || member.id != input.member
            || fleet.team.actor(&member.key).is_none()
        {
            return None;
        }
        let mut hosts = lock(&self.hosts);
        let host = hosts.get_mut(id)?;
        if !host_current(fleet, id, &host.token_hash) {
            return None;
        }
        let (row, platform) = host.qa_row(&input.device)?;
        let Checked {
            build,
            downloaded,
            platform: expected,
        } = checked;
        if platform != expected || input.build != build.id {
            return None;
        }
        let row = row.clone();
        let mac = fleet
            .team
            .mac_token_ids()
            .find(|(hash, _)| *hash == host.token_hash)
            .map(|(_, key)| key);
        let same = receipt(&row).is_some_and(|value| value == build.receipt());
        let can_clean = (!same || event(&row).is_some())
            && self.pools.disposable_qa(mac, id, &row)
            && build.bundle.as_deref().is_some_and(agent::exact_app_id);
        let installed = downloaded && same;
        let boot = row.state == "shutdown";
        let cookie_hash = secrets::hash(cookie);
        if matches!(input.action, Action::Inspect {} | Action::Confirm { .. }) {
            if (!boot && row.state != "booted")
                || row.start.is_some()
                || match &input.session {
                    None => row.session.is_some(),
                    Some(link) => !holds(&row, member, link),
                }
            {
                return None;
            }
            // The Mac may report a different local computer name. Display
            // the same registered name as the Fleet picker, and invalidate
            // review if that name changes before confirmation.
            let name = &fleet.hosts.iter().find(|record| record.id == id)?.name;
            let slot = host.qa.0.entry(input.device).or_insert_with(|| Slot {
                revision: secrets::random_secret(),
                intent: None,
            });
            let revision = secrets::hash(
                &serde_json::to_string(&(
                    &slot.revision,
                    &cookie_hash,
                    &member.id,
                    name,
                    &row,
                    &build,
                    can_clean,
                    installed,
                ))
                .ok()?,
            );
            let Action::Confirm {
                revision: given,
                clean,
            } = input.action
            else {
                return Some(Answer::Ready(json!({"revision":revision,"boot":boot,
                    "hostName":name,"deviceName":row.name,
                    "canClean":can_clean,"installed":installed})));
            };
            if given != revision || (clean && !can_clean) {
                return None;
            }
            let confirmation = secrets::random_secret();
            slot.revision = secrets::random_secret();
            slot.intent = Some(Intent {
                at: Instant::now(),
                cookie_hash,
                member: member.id.clone(),
                confirmation_hash: secrets::hash(&confirmation),
                cancel: member.cancel.clone(),
                grant: grant(&row, &member.id),
                build,
                clean,
                phase: Phase::Confirmed,
            });
            return Some(Answer::Ready(
                json!({"confirmation":confirmation,"boot":boot}),
            ));
        }
        let (confirmation, reset) = match input.action {
            Action::Install { confirmation } => (confirmation, false),
            Action::Reset { confirmation } => (confirmation, true),
            _ => return None,
        };
        let link = input.session.filter(|s| !s.is_empty())?;
        let slot = host.qa.0.get_mut(&input.device)?;
        let pending = slot.intent.as_mut()?;
        if !pending.current()
            || pending.cookie_hash != cookie_hash
            || pending.member != member.id
            || pending.confirmation_hash != secrets::hash(&confirmation)
            || pending.build != build
            || (pending.phase != Phase::Confirmed) != reset
            || (reset && (!pending.clean || !self.pools.disposable_qa(mac, id, &row)))
        {
            return None;
        }
        if pending.grant.is_none() && row.session.is_none() && !reset {
            return Some(Answer::Pending);
        }
        if !holds(&row, member, &link) || grant(&row, &member.id) != pending.grant {
            return None;
        }
        if row.state != "booted"
            || row.start.is_some()
            || (reset && (!installed || pending.phase != Phase::Installed))
        {
            return Some(Answer::Pending);
        }
        // Consume under the same lock as the final ownership check. A lost
        // response is deliberately not recoverable as a second dispatch.
        let result = if reset {
            json!({"bundleId":build.bundle})
        } else {
            pending.phase = Phase::Installing;
            json!({"bundleId":build.bundle,"clean":pending.clean,"sha256":build.digest})
        };
        if reset || !pending.clean {
            slot.intent = None;
        }
        Some(Answer::Ready(result))
    }
}

pub(crate) struct Checked {
    pub build: Build,
    pub downloaded: bool,
    pub platform: Platform,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_start_needs_one_new_install_not_a_missing_or_skipped_event() {
        assert!(single_install(None, None));
        assert!(single_install(None, Some(1)));
        assert!(single_install(Some(1), Some(2)));
        for (before, after) in [
            (None, Some(0)),
            (None, Some(2)),
            (Some(2), None),
            (Some(2), Some(1)),
            (Some(2), Some(2)),
            (Some(2), Some(4)),
            (Some(u64::MAX), Some(0)),
        ] {
            assert!(!single_install(before, after));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn progress_cannot_extend_a_confirmation_or_keep_it_after_sign_out() {
        let intent = || Intent {
            at: Instant::now(),
            confirmation_hash: "once".into(),
            cookie_hash: "browser".into(),
            member: "tester".into(),
            cancel: CancellationToken::new(),
            grant: None,
            build: Build {
                id: 1,
                file: "a.apk".into(),
                digest: "digest".into(),
                bundle: None,
            },
            clean: true,
            phase: Phase::Confirmed,
        };
        let mut pending = intent();
        tokio::time::advance(Duration::from_secs(299)).await;
        pending.phase = Phase::Installing;
        assert!(pending.current());
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(!pending.current());
        let another = intent();
        assert!(another.current());
        another.cancel.cancel();
        assert!(!another.current());
    }
}
