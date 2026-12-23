//! A booking that names no single device: one of a few the caller chose, or any that is what the
//! caller asks for. It stands in line for every device that fits, takes the first that is free
//! and never holds two. One that allows it takes the slot of a Mac that makes the device instead,
//! when no device that exists is free ([`super::preparing`]). What the caller asked for, the
//! token's rules and the operator's program are all checked again on the device it got, before
//! anybody hears of it.
use super::preparing::{Opening, Slot};
use super::*;
use crate::fleet::{AgentLease, Rank, WaitGroup};
use std::collections::HashSet;
use std::future::poll_fn;
use std::pin::Pin;
use std::task::Poll;

/// The most devices one booking stands in line for, the warmest first.
const MAX_PLACES: usize = 256;
/// How often a waiting booking looks at the fleet again: a second, and up to
/// [`SLOWEST_LOOK`] while many bookings do.
const LOOK: Duration = Duration::from_secs(1);
const SLOWEST_LOOK: u32 = 5;
/// So many waiting bookings of this kind make each of them look a second later.
const LOOKS_PER_SECOND: usize = 64;

/// The ids of the Macs and devices a booking stood in line for. A ticket and a lease borrow them,
/// and the devices a booking waits for change, so names are only ever added.
#[derive(Default)]
pub(super) struct Names {
    kept: [OnceLock<(String, String)>; 32],
    more: OnceLock<Box<Names>>,
}

impl Names {
    pub(super) fn keep<'a>(&'a self, host: &str, device: &str) -> (&'a str, &'a str) {
        let mut names = self;
        loop {
            for slot in &names.kept {
                let kept = slot.get_or_init(|| (host.to_owned(), device.to_owned()));
                if kept.0 == host && kept.1 == device {
                    return (&kept.0, &kept.1);
                }
            }
            names = names.more.get_or_init(Box::default);
        }
    }
}

/// A device the caller named, and what became of it.
struct Named {
    candidate: Candidate,
    /// Set while its Mac or its platform is away.
    away: Option<AwayDevice>,
    gone: bool,
}

/// What fits at one moment.
#[derive(Default)]
struct Look {
    targets: Vec<Target>,
    /// Why nothing fits, while `targets` is empty.
    none: Option<Code>,
}

/// The devices a booking may get, as the fleet is now.
pub(super) struct Choice {
    /// None for a booking that names its candidates.
    criteria: Option<choice::Wanted>,
    /// The name of a baseline asked for without a version, which means its newest one.
    newest: bool,
    named: Vec<Named>,
    /// The devices the operator's program did not give this booking.
    refused: HashSet<String>,
    /// The Macs whose slot the program did not give it.
    refused_slots: HashSet<String>,
    /// What Macs could make for this booking, one device for each Mac: only for a booking that
    /// allows it.
    openings: Vec<Opening>,
    /// Whether its account held as many devices as it may when it last asked for a slot.
    at_limit: bool,
    asking: Arc<Asking>,
    seen: Look,
}

/// What a booking that chooses got.
pub(super) enum Got<'a> {
    Device(Target, AgentLease<'a>),
    /// A Mac was asked to make the device.
    Slot(Slot<'a>),
}

impl Choice {
    /// Takes the live bookings' lock, so it runs before anything that holds it.
    pub(super) fn new(
        shared: &Shared,
        hash: &str,
        selection: &Selection,
        asking: Arc<Asking>,
    ) -> Self {
        let criteria = selection.criteria.as_ref();
        let named = selection.candidates.iter().flatten().map(|one| Named {
            candidate: one.clone(),
            away: None,
            gone: false,
        });
        let mut choice = Self {
            criteria: criteria.and_then(|criteria| criteria.read().ok()),
            newest: criteria
                .and_then(|criteria| criteria.baseline.as_deref())
                .is_some_and(|baseline| !baseline.contains('@')),
            named: named.collect(),
            refused: HashSet::new(),
            refused_slots: HashSet::new(),
            openings: Vec::new(),
            at_limit: false,
            asking,
            seen: Look::default(),
        };
        choice.look(shared, hash, selection);
        choice
    }

    pub(super) fn targets(&self) -> &[Target] {
        &self.seen.targets
    }

    /// The devices the operator's program hears of when it is first asked: those that fit, and
    /// those that could be made.
    pub(super) fn candidates(&self) -> Vec<admitting::Candidate<'_>> {
        let there = self.targets().iter().map(admitting::Candidate::from);
        there
            .chain(self.openings.iter().map(admitting::Candidate::from))
            .collect()
    }

    /// Why nothing fits now, if nothing does.
    pub(super) fn none(&self) -> Option<Code> {
        self.seen.none
    }

    /// Whether every device the caller named is gone for good.
    pub(super) fn over(&self) -> bool {
        !self.named.is_empty() && self.named.iter().all(|one| one.gone)
    }

    /// Why the booking can only wait for a Mac or a platform to come back, if so.
    pub(super) fn away(&self) -> Option<Code> {
        self.none()
            .filter(|code| matches!(code, Code::HostOffline | Code::PlatformUnavailable))
    }

    /// Why no device of the connected Macs is what the caller asks for, if none is.
    pub(super) fn unmet(&self) -> Option<Code> {
        self.none()
            .filter(|code| matches!(code, Code::Requirements | Code::Unreported))
    }

    /// Reads the fleet again.
    fn look(&mut self, shared: &Shared, hash: &str, selection: &Selection) {
        let real = self.criteria.as_ref().is_some_and(|wanted| wanted.real);
        let rows = visible(shared, hash, real).unwrap_or_default();
        let mut reasons = Vec::new();
        let mut targets = match &self.criteria {
            Some(wanted) => {
                let mut fitting = Vec::new();
                for row in rows {
                    // One that was made for another booking of this token is that booking's.
                    if row.summary["madeForBooking"] == true || !wanted.matches(&row.summary) {
                        continue;
                    }
                    let unmet = explain::evaluate(&row.summary, &wanted.requirements)
                        .unmet()
                        .next()
                        .or_else(|| selection.unmet_by(&row.summary));
                    match unmet {
                        Some(code) => reasons.push(code),
                        None => fitting.push(row),
                    }
                }
                fitting
            }
            None => self.look_for_named(shared, hash, selection, rows, &mut reasons),
        };
        if self.newest {
            let version = |target: &Target| target.summary["baseline"]["version"].as_u64();
            let newest = targets.iter().filter_map(version).max();
            targets.retain(|target| version(target) == newest);
        }
        let excluded = targets.extract_if(.., |target| target.excluded).count() > 0;
        let refused = targets
            .extract_if(.., |target| self.refused.contains(target.session()))
            .count()
            > 0;
        prefer_warm(shared, hash, &mut targets);
        targets.truncate(MAX_PLACES);
        self.openings = match &self.criteria {
            Some(wanted) if selection.creates() => {
                preparing::openings(shared, hash, wanted, selection, &self.refused_slots)
            }
            _ => Vec::new(),
        };
        let none = targets.is_empty().then(|| {
            // Something can be made. Until it is, a slot is what the booking waits for.
            if !self.openings.is_empty() {
                return Code::Held;
            }
            if refused || !self.refused_slots.is_empty() {
                return Code::AdmissionRefused;
            }
            if excluded {
                return Code::MacNotForAgents;
            }
            if let Some(code) = self.missing_mac(shared, hash, selection) {
                return code;
            }
            if reasons.contains(&Code::Unreported) {
                Code::Unreported
            } else {
                Code::Requirements
            }
        });
        self.seen = Look { targets, none };
    }

    /// The devices the caller named that are listed now, in the caller's order.
    fn look_for_named(
        &mut self,
        shared: &Shared,
        hash: &str,
        selection: &Selection,
        mut rows: Vec<Target>,
        reasons: &mut Vec<Code>,
    ) -> Vec<Target> {
        let mut fitting = Vec::new();
        for one in self.named.iter_mut().filter(|one| !one.gone) {
            let session = one.candidate.session_id.as_str();
            let row = rows
                .iter()
                .position(|row| row.session() == session)
                .map(|index| rows.swap_remove(index));
            // A device whose Mac was away is back with another revision, as the same device or
            // as another one.
            if let Some(away) = &one.away {
                match shared.returned(away) {
                    Return::NotYet => continue,
                    Return::Changed => {
                        one.gone = true;
                        continue;
                    }
                    Return::Back => {}
                }
                let Some(row) = &row else { continue };
                one.candidate.revision = row.revision.clone();
                one.away = None;
            }
            match row {
                Some(row) if row.revision == one.candidate.revision => {
                    match selection.unmet_by(&row.summary) {
                        Some(code) => reasons.push(code),
                        None => fitting.push(row),
                    }
                }
                _ => {
                    one.away = shared.away_device(
                        hash,
                        &one.candidate.session_id,
                        Some(&one.candidate.revision),
                    );
                    one.gone = one.away.is_none();
                }
            }
        }
        fitting
    }

    /// Whether a Mac that is away may have what nobody else has: the code to wait with.
    fn missing_mac(&self, shared: &Shared, hash: &str, selection: &Selection) -> Option<Code> {
        let Some(criteria) = &selection.criteria else {
            return self
                .named
                .iter()
                .find_map(|one| one.away.as_ref())
                .map(|away| shared.away_code(&away.host));
        };
        let hosts = shared.agent_hosts(hash);
        if hosts.iter().any(|host| host["state"] == "offline") {
            return Some(Code::HostOffline);
        }
        // A real phone needs no runtime.
        let asked = |name: &Value| {
            criteria.platform.as_deref().is_none_or(|platform| {
                name.as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(platform))
            })
        };
        let lacking =
            |platform: &Value| platform["available"] == false && asked(&platform["platform"]);
        (!selection.real()
            && hosts
                .iter()
                .filter_map(|host| host["platforms"].as_array())
                .flatten()
                .any(lacking))
        .then_some(Code::PlatformUnavailable)
    }

    /// Looks again and takes `device` out of what fits, if it still does.
    fn still(
        &mut self,
        shared: &Shared,
        hash: &str,
        selection: &Selection,
        device: (&str, &str, &str),
    ) -> Option<Target> {
        self.look(shared, hash, selection);
        let targets = &mut self.seen.targets;
        let index = targets
            .iter()
            .position(|target| target.identity() == device)?;
        Some(targets.remove(index))
    }

    /// The booking has `device`, and nobody was told yet: checks everything again for this one
    /// device and asks the operator's program about it. None when the booking has to let it go
    /// and wait on.
    async fn settle(
        &mut self,
        shared: &Shared,
        key: &Key,
        selection: &Selection,
        device: (&str, &str, &str),
    ) -> Result<Option<Target>, End> {
        let Some(target) = self.still(shared, &key.0, selection, device) else {
            return Ok(None);
        };
        let Some(program) = shared.admission_program() else {
            return Ok(Some(target));
        };
        let asking = self.asking.clone();
        let question = admitting::Question {
            request: &key.1,
            kind: admitting::Kind::Booking,
            run: selection.run_id.as_deref(),
            requirements: asking.requirements.clone(),
            candidates: &[(&target).into()],
            device: Some(target.session()),
            metadata: asking.metadata.as_ref(),
        };
        match admitting::decide(shared, &key.0, &program, &question).await {
            Ok(_) => Ok(self.still(shared, &key.0, selection, device)),
            Err(admitting::Stop::Denied(_)) => {
                self.refused.insert(target.session().to_owned());
                self.look(shared, &key.0, selection);
                Ok(None)
            }
            Err(stop) => Err(undecided(&stop)),
        }
    }

    /// Takes the slot of a Mac that makes a device for the booking, once everything was checked as
    /// for a device that is there, and asks the Mac. None when no slot is to be had now; the
    /// reason of the first that refused goes to `why`.
    async fn slot<'a>(
        &mut self,
        shared: &'a Arc<Shared>,
        names: &'a Names,
        key: &Key,
        principal: &str,
        selection: &Selection,
        why: &mut Option<End>,
    ) -> Result<Option<Slot<'a>>, End> {
        self.at_limit = false;
        if self.openings.is_empty() {
            return Ok(None);
        }
        let ahead = preparing::ahead(shared, key);
        for opening in self.openings.clone() {
            let taken = !opening.open || ahead.contains(&opening.host);
            let (host, _) = names.keep(&opening.host, "");
            let emulator = opening.entry.kind() == "emulator";
            let creation = if taken {
                Err(CircuitError::Busy)
            } else {
                shared.reserve_creation(host, emulator, &key.0, principal)
            };
            let creation = match creation {
                Ok(creation) => creation,
                Err(reason) => {
                    self.at_limit |= matches!(reason, CircuitError::AccountFull);
                    why.get_or_insert(match reason {
                        CircuitError::Overloaded => ("busy", Code::HostPressure),
                        CircuitError::Limit(limit) => ("busy", limit.code()),
                        CircuitError::AccountFull => ("busy", Code::AccountFull),
                        _ => ("busy", Code::Held),
                    });
                    continue;
                }
            };
            if let Some(program) = shared.admission_program() {
                let asking = self.asking.clone();
                let question = admitting::Question {
                    request: &key.1,
                    kind: admitting::Kind::Booking,
                    run: selection.run_id.as_deref(),
                    requirements: asking.requirements.clone(),
                    candidates: &[(&opening).into()],
                    device: None,
                    metadata: asking.metadata.as_ref(),
                };
                match admitting::decide(shared, &key.0, &program, &question).await {
                    Ok(_) => {}
                    Err(admitting::Stop::Denied(_)) => {
                        self.openings.retain(|one| one.host != opening.host);
                        self.refused_slots.insert(opening.host);
                        why.get_or_insert(("unavailable", Code::AdmissionRefused));
                        continue;
                    }
                    Err(stop) => return Err(undecided(&stop)),
                }
            }
            // The program may have taken its time: the token's rules, the Mac's offer and the
            // tags are read again, with nothing in between them and the order.
            self.look(shared, &key.0, selection);
            let fits = (self.openings.iter()).any(|now| now.same(&opening));
            if fits
                && creation
                    .ask(&opening.entry, selection.tier().as_ref())
                    .is_ok()
            {
                return Ok(Some(Slot { opening, creation }));
            }
            why.get_or_insert(("busy", Code::Held));
        }
        Ok(None)
    }

    /// Waits for the first device that fits and is free, for the rest of the booking's wait.
    pub(super) async fn wait<'a>(
        mut self,
        shared: &'a Arc<Shared>,
        names: &'a Names,
        key: &Key,
        principal: &str,
        selection: &Selection,
        deadline: Instant,
    ) -> Result<Got<'a>, End> {
        if selection.wait() == 0 {
            return self.at_once(shared, names, key, principal, selection).await;
        }
        let priority = (shared.bookings.live.lock())
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .map_or(0, |entry| entry.priority);
        let mut group = shared.wait_group(principal, deadline, Rank::new(priority));
        let mut places: Vec<(usize, Place)> = Vec::new();
        let mut waits = false;
        // Tags an administrator gives or takes in the hub count at once, not at the next look.
        let mut tags = shared.tags_changed();
        loop {
            let mut changed = self.take_places(names, &mut group, &mut places);
            let mut result = if group.is_empty() {
                None
            } else {
                // One look is enough to take every free place in line, or a free device.
                poll_fn(|cx| {
                    Poll::Ready(match Pin::new(&mut group).poll(cx) {
                        Poll::Ready(result) => Some(result),
                        Poll::Pending => None,
                    })
                })
                .await
            };
            // No device that is there can be had now. The places in line are given up only when
            // a Mac was asked for one.
            if !matches!(result, Some(Ok(_)))
                && Instant::now() < deadline
                && let Some(slot) =
                    (self.slot(shared, names, key, principal, selection, &mut None)).await?
            {
                return Ok(Got::Slot(slot));
            }
            // Every queue is full. A booking that already waits tries again; a new one is told.
            if let Some(Err(CircuitError::Busy)) = &result {
                if !waits {
                    return Err(("busy", full(shared, principal, &places)));
                }
                result = None;
                places.clear();
                changed = true;
            }
            if matches!(&result, Some(Err(reason)) if !matches!(reason, CircuitError::QueueExpired))
            {
                // None of them is there any more. The next look says what is.
                result = None;
                places.clear();
                changed = true;
            }
            if result.is_none() {
                let looks = self.publish(shared, key, &places, changed);
                if !waits {
                    waits = true;
                    if places.is_empty() && !room_to_wait(shared, principal) {
                        return Err(("busy", Code::AccountQueueFull));
                    }
                    if let Some(facts) = booking_facts(shared, key) {
                        let position = places
                            .iter()
                            .filter_map(|(_, place)| {
                                shared.queue_position(&place.host, &place.device, &place.ticket)
                            })
                            .min();
                        crate::operations::bookings::queued(shared, &facts, position, priority);
                    }
                }
                let later = (looks / LOOKS_PER_SECOND) as u32 + 1;
                let next = Instant::now() + LOOK * later.min(SLOWEST_LOOK);
                tokio::select! {
                    biased;
                    ended = &mut group, if !group.is_empty() => result = Some(ended),
                    Ok(()) = tags.changed() => {}
                    () = tokio::time::sleep_until(next.min(deadline)) => {}
                }
            }
            if let Some(Ok((index, lease))) = result {
                let Some((_, place)) = places.iter().find(|(own, _)| *own == index) else {
                    return Err(("unavailable", Code::StaleRevision));
                };
                let device = (&*place.host, &*place.device, &*place.revision);
                if let Some(target) = self.settle(shared, key, selection, device).await? {
                    return Ok(Got::Device(target, lease));
                }
                drop(lease);
            } else {
                if Instant::now() >= deadline {
                    return Err(("expired", Code::QueueExpired));
                }
                self.look(shared, &key.0, selection);
            }
            if self.over() {
                return Err(("unavailable", Code::StaleRevision));
            }
        }
    }

    /// The first free device that fits, without waiting.
    async fn at_once<'a>(
        &mut self,
        shared: &'a Arc<Shared>,
        names: &'a Names,
        key: &Key,
        principal: &str,
        selection: &Selection,
    ) -> Result<Got<'a>, End> {
        let mut first = None;
        for target in std::mem::take(&mut self.seen.targets) {
            let (host, device) = names.keep(&target.host, &target.device);
            match shared.reserve_agent_for(host, device, &target.revision, Some(principal)) {
                Ok(lease) => {
                    let got = self
                        .settle(shared, key, selection, target.identity())
                        .await?;
                    if let Some(target) = got {
                        return Ok(Got::Device(target, lease));
                    }
                    let refused = self.refused.contains(target.session());
                    first.get_or_insert(if refused {
                        ("unavailable", Code::AdmissionRefused)
                    } else {
                        ("unavailable", Code::StaleRevision)
                    });
                }
                Err(reason) => {
                    first.get_or_insert_with(|| unclaimed(shared, &target, principal, reason));
                }
            }
        }
        if let Some(slot) =
            (self.slot(shared, names, key, principal, selection, &mut first)).await?
        {
            return Ok(Got::Slot(slot));
        }
        Err(first.unwrap_or(("unavailable", self.none().unwrap_or(Code::Requirements))))
    }

    /// Gives up the places at devices that no longer fit and takes one at each that is new. The
    /// others are left alone, so the booking keeps its turn there.
    fn take_places<'a: 'p, 'p>(
        &self,
        names: &'a Names,
        group: &mut WaitGroup<'a, 'p>,
        places: &mut Vec<(usize, Place)>,
    ) -> bool {
        let before = places.len();
        places.retain(|(index, place)| {
            let own = (&*place.host, &*place.device, &*place.revision);
            let fits = self.targets().iter().any(|target| target.identity() == own);
            if !fits {
                group.withdraw(*index);
            }
            fits && group.waits_for(*index)
        });
        let mut changed = places.len() != before;
        for target in self.targets() {
            if places
                .iter()
                .any(|(_, place)| place.host == target.host && place.device == target.device)
            {
                continue;
            }
            let ticket = Arc::new(tokio::sync::Notify::new());
            let (host, device) = names.keep(&target.host, &target.device);
            let index = group.append_ticket((host, device, &target.revision), ticket.clone());
            places.push((
                index,
                Place {
                    host: target.host.clone(),
                    device: target.device.clone(),
                    revision: target.revision.clone(),
                    ticket,
                },
            ));
            changed = true;
        }
        changed
    }

    /// Shows in the receipt and to listeners what the booking waits for. Returns how many
    /// bookings look for a device now.
    fn publish(
        &self,
        shared: &Shared,
        key: &Key,
        places: &[(usize, Place)],
        changed: bool,
    ) -> usize {
        let mut entries = (shared.bookings.live)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = entries.get_mut(key) {
            if changed {
                entry.places = places.iter().map(|(_, place)| place.clone()).collect();
            }
            entry.none = self.none();
            // One that may hold no more devices stands in nobody's way.
            entry.openings = (self.openings.iter())
                .filter(|_| !self.at_limit)
                .map(|opening| opening.host.clone())
                .collect();
            entry.note(shared);
        }
        entries
            .values()
            .filter(|entry| entry.choosing && entry.status == "pending")
            .count()
    }
}

/// How a booking ends when the operator's program could not decide on it.
fn undecided(stop: &admitting::Stop) -> End {
    match stop {
        admitting::Stop::Denied(_) => ("unavailable", Code::AdmissionRefused),
        admitting::Stop::Failed => ("unavailable", Code::AdmissionUnavailable),
        admitting::Stop::Busy => ("unavailable", Code::HubBusy),
        admitting::Stop::Stopping => ("ended", Code::HoldEnded),
    }
}

/// Why no queue has room for the booking, from the first Mac that says so.
fn full(shared: &Shared, principal: &str, places: &[(usize, Place)]) -> Code {
    places
        .iter()
        .flat_map(|(_, place)| {
            shared.blockers(
                &place.host,
                &place.device,
                &place.revision,
                Some(principal),
                None,
            )
        })
        .find(|code| matches!(code, Code::QueueFull | Code::AccountQueueFull))
        .unwrap_or(Code::QueueFull)
}

/// Whether an account may have one more booking that stands in no line: there is no queue to
/// count it, so the account's limit for one Mac's queue applies to all of them.
fn room_to_wait(shared: &Shared, principal: &str) -> bool {
    let limit = shared.limits().queue_per_account;
    let entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    entries
        .values()
        .filter(|entry| entry.choosing && entry.status == "pending" && entry.places.is_empty())
        .filter(|entry| entry.principal == principal)
        .count()
        <= limit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_where_they_are_while_more_are_added() {
        let names = Names::default();
        let (host, device) = names.keep("mac", "phone");
        for number in 0..100 {
            let id = number.to_string();
            assert_eq!(names.keep("mac", &id), ("mac", id.as_str()));
        }
        assert_eq!((host, device), ("mac", "phone"));
        let again = names.keep("mac", "phone");
        assert!(std::ptr::eq(host, again.0) && std::ptr::eq(device, again.1));
    }
}
