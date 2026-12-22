//! Small stills of devices for the fleet page, from Macs started with `--screen-previews`.
//!
//! The hub asks a Mac only while someone looks, at most once per device in [`EVERY`] however many
//! look, and keeps the last still of each device in memory alone. A still belongs to the hold it
//! was taken under: it is forgotten when a person takes the device, when the hold changes in any
//! other way, when the Mac goes and after [`KEPT_FOR`]. One that arrives after such a change is
//! thrown away.

use super::*;
use tokio::sync::watch;

/// How often a Mac is asked for a still of one device at most.
pub(crate) const EVERY: Duration = Duration::from_secs(10);
/// How old a still may be and still be shown.
pub(crate) const KEPT_FOR: Duration = Duration::from_secs(60);
/// How many devices the hub keeps a still of. With `preview::LIMIT` this keeps the stills of the
/// whole fleet within 16 MiB.
pub(crate) const KEPT: usize = 256;
/// The Mac gives itself 15 seconds.
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug)]
pub(crate) struct Picture {
    pub(crate) jpeg: bytes::Bytes,
    pub(crate) etag: String,
    taken: tokio::time::Instant,
}

/// Why there is no still to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoPreview {
    /// The fleet has no such Mac, or the Mac no such device.
    Unknown,
    /// The Mac takes agents alone.
    AutomationOnly,
    /// Not now: never says whether the Mac is older, away or refused, or the device is held.
    NotNow,
    /// As many stills are under way as the hub asks for at once.
    Busy,
    SignedOut,
}

/// What a still was taken under: the Mac's connection, and the agent's hold if there was one.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Under {
    connection: u64,
    agent: Option<(Option<String>, i64)>,
}

struct Entry {
    under: Under,
    asked: tokio::time::Instant,
    /// Raised by everything that makes a still under way worthless, also when the device is back
    /// to the same hold by the time it arrives.
    change: u64,
    /// Open while a still is under way; whoever waits hears it close.
    waiting: Option<watch::Receiver<()>>,
    picture: Option<Arc<Picture>>,
}

impl Entry {
    fn under_way(&self) -> bool {
        self.waiting
            .as_ref()
            .is_some_and(|waiting| waiting.has_changed().is_ok())
    }

    fn fresh(&self) -> Option<&Arc<Picture>> {
        self.picture
            .as_ref()
            .filter(|picture| picture.taken.elapsed() < KEPT_FOR)
    }

    fn forget(&mut self) {
        self.picture = None;
        self.change += 1;
    }
}

/// The stills kept now. A leaf lock: taken while holding the hosts, and nothing is taken under it.
#[derive(Default)]
pub(crate) struct Previews(Mutex<HashMap<(String, String), Entry>>);

impl Previews {
    /// Forgets the stills of `host`'s devices whose hold is no longer the one they were taken
    /// under.
    fn settle(&self, id: &str, now: impl Fn(&str) -> Option<Under>) {
        for ((host, device), entry) in lock(&self.0).iter_mut() {
            if host == id && now(device).as_ref() != Some(&entry.under) {
                entry.forget();
            }
        }
    }

    pub(super) fn sweep(&self) {
        lock(&self.0).retain(|_, entry| {
            if entry.fresh().is_none() {
                entry.picture = None;
            }
            entry.picture.is_some() || entry.under_way() || entry.asked.elapsed() < EVERY
        });
    }

    #[cfg(test)]
    pub(super) fn kept(&self) -> (usize, usize) {
        let entries = lock(&self.0);
        let pictures = entries.values().filter_map(|entry| entry.picture.as_ref());
        (
            entries.len(),
            pictures.map(|picture| picture.jpeg.len()).sum(),
        )
    }
}

/// What a caller does next.
enum Next {
    Show(Arc<Picture>),
    Wait(watch::Receiver<()>),
}

impl LiveHost {
    /// What a still of `device` would be taken under now, or none when it may not be pictured:
    /// the Mac does not offer stills or takes agents alone, or the device is off, starting,
    /// unavailable, real, held by a person or just being let go. A Mac says who holds a device
    /// only when it keeps sessions, so without them nothing is pictured.
    fn preview_under(&self, device: &str) -> Option<Under> {
        if !self.screen_previews || self.browser_disabled || self.cancel.is_cancelled() {
            return None;
        }
        let mut rows = self.devices.iter().filter(|row| row.id == device);
        let row = rows.next()?;
        if rows.next().is_some()
            || !matches!(row.kind.as_str(), "simulator" | "emulator")
            || row.lab.is_some()
            || row.state != "booted"
            || row.start.is_some()
            || row.unavailable_reason.is_some()
            || matches!(
                self.agent_leases.get(device),
                Some(AgentSlot::Releasing { .. })
            )
        {
            return None;
        }
        let agent = match &row.session {
            None => None,
            Some(session) if session.holder == HOLDER_AGENT => {
                Some((session.id.clone(), session.since))
            }
            Some(_) => return None,
        };
        Some(Under {
            connection: self.connection,
            agent,
        })
    }

    /// Whether the fleet page may ask for a still of `device` now.
    pub(super) fn offers_preview(&self, device: &str) -> bool {
        self.preview_under(device).is_some()
    }
}

impl Shared {
    /// Forgets the stills a new report from this Mac outdates. Called with the hosts locked.
    pub(super) fn settle_previews(&self, id: &str, host: Option<&LiveHost>) {
        self.previews.settle(id, |device| {
            host.and_then(|host| host.preview_under(device))
        });
    }

    /// A still of `device` on Mac `id` for `member`: the one kept, or a new one from the Mac.
    pub(crate) async fn screen_preview(
        self: &Arc<Self>,
        id: &str,
        device: &str,
        member: &Member,
    ) -> Result<Arc<Picture>, NoPreview> {
        if !self.fleet().hosts.iter().any(|record| record.id == id) {
            return Err(NoPreview::Unknown);
        }
        let mut waiting = match self.next_preview(id, device, true)? {
            Next::Show(picture) => return Ok(picture),
            Next::Wait(waiting) => waiting,
        };
        // It closes when the still is there or will not come.
        let ended = tokio::select! {
            () = member.cancel.cancelled() => true,
            _ = waiting.changed() => member.cancel.is_cancelled(),
        };
        if ended {
            return Err(NoPreview::SignedOut);
        }
        // Checked again as the answer leaves: a person can have taken the device meanwhile.
        match self.next_preview(id, device, false)? {
            Next::Show(picture) => Ok(picture),
            Next::Wait(_) => Err(NoPreview::NotNow),
        }
    }

    /// The still to show now, or the one to wait for, which is asked for when `ask` and it is
    /// time to.
    fn next_preview(
        self: &Arc<Self>,
        id: &str,
        device: &str,
        ask: bool,
    ) -> Result<Next, NoPreview> {
        let hosts = lock(&self.hosts);
        let host = hosts.get(id).ok_or(NoPreview::NotNow)?;
        if host.browser_disabled {
            return Err(NoPreview::AutomationOnly);
        }
        if !host.devices.iter().any(|row| row.id == device) {
            return Err(NoPreview::Unknown);
        }
        let under = host.preview_under(device).ok_or(NoPreview::NotNow)?;
        let key = (id.to_owned(), device.to_owned());
        let mut entries = lock(&self.previews.0);
        let mut kept = None;
        if let Some(entry) = entries.get_mut(&key) {
            // Normally a report has done this already.
            if entry.under != under {
                entry.forget();
                entry.under = under.clone();
            }
            kept = entry.fresh().cloned();
            if ask && entry.under_way() {
                return Ok(Next::Wait(entry.waiting.clone().expect("under way")));
            }
            if !ask || entry.asked.elapsed() < EVERY {
                return kept.map(Next::Show).ok_or(NoPreview::NotNow);
            }
        } else if !ask {
            return Err(NoPreview::NotNow);
        }
        let under_way = entries
            .iter()
            .filter(|((host, _), entry)| host == id && entry.under_way())
            .count();
        if under_way >= tether_hub_link::preview::AT_ONCE {
            return kept.map(Next::Show).ok_or(NoPreview::Busy);
        }
        if entries.len() >= KEPT && !entries.contains_key(&key) {
            let oldest = entries
                .iter()
                .filter(|(_, entry)| !entry.under_way())
                .min_by_key(|(_, entry)| entry.asked)
                .map(|(key, _)| key.clone())
                .ok_or(NoPreview::Busy)?;
            entries.remove(&oldest);
        }
        let (done, waiting) = watch::channel(());
        let entry = entries.entry(key).or_insert_with(|| Entry {
            under: under.clone(),
            asked: tokio::time::Instant::now(),
            change: 0,
            waiting: None,
            picture: None,
        });
        entry.asked = tokio::time::Instant::now();
        entry.waiting = Some(waiting.clone());
        let change = entry.change;
        // In a task of its own: whoever asked first may leave while others wait.
        let (shared, id, device) = (self.clone(), id.to_owned(), device.to_owned());
        tokio::spawn(async move {
            let answer = shared.fetch_preview(&id, &device, &under).await;
            shared.keep_preview(&id, &device, change, answer);
            drop(done);
        });
        Ok(Next::Wait(waiting))
    }

    /// Asks the Mac. `Ok(None)` is its refusal; an error is no answer at all.
    async fn fetch_preview(
        &self,
        id: &str,
        device: &str,
        under: &Under,
    ) -> Result<Option<Vec<u8>>, String> {
        let request = self.next_number();
        let wait = {
            let mut hosts = lock(&self.hosts);
            let Some(host) = hosts
                .get_mut(id)
                .filter(|host| host.preview_under(device).as_ref() == Some(under))
            else {
                return Ok(None);
            };
            let message = HubMessage::ScreenPreview {
                request,
                device: device.to_owned(),
            };
            let budget = ControlBudget {
                deadline: tokio::time::Instant::now() + TIMEOUT,
                member: CancellationToken::new(),
            };
            self.queue_control(id, host, request, message, budget, |host| {
                &mut host.previews
            })?
        };
        wait.receive().await
    }

    fn keep_preview(
        &self,
        id: &str,
        device: &str,
        change: u64,
        answer: Result<Option<Vec<u8>>, String>,
    ) {
        let hosts = lock(&self.hosts);
        let under = hosts.get(id).and_then(|host| host.preview_under(device));
        let mut entries = lock(&self.previews.0);
        let Some(entry) = entries.get_mut(&(id.to_owned(), device.to_owned())) else {
            return;
        };
        if entry.change != change || under.as_ref() != Some(&entry.under) {
            return;
        }
        match answer {
            Ok(Some(jpeg)) => {
                entry.picture = Some(Arc::new(Picture {
                    etag: crate::webpage::etag(&jpeg, ""),
                    jpeg: jpeg.into(),
                    taken: tokio::time::Instant::now(),
                }));
            }
            // The Mac knows something this hub has not heard yet.
            Ok(None) => entry.forget(),
            Err(_) => {}
        }
    }

    /// Delivers a Mac's answer to preview request `request`.
    pub fn answer_preview(&self, id: &str, connection: u64, request: u64, jpeg: Option<&str>) {
        // Decoded outside the lock; what is no small JPEG counts as a refusal.
        let still = jpeg.and_then(tether_hub_link::preview::decode);
        if let Some(host) = lock(&self.hosts).get_mut(id)
            && host.connection == connection
            && let Some(reply) = host.previews.remove(&request)
        {
            let _ = reply.sender.send(Ok(still));
        }
    }
}
