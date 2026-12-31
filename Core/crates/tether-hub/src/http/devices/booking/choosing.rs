//! A booking that names no single device: one of a few the caller chose, or any that is what the
//! caller asks for. It stands in line for every device that fits, takes the first that is free
//! and never holds two. One that allows it takes the slot of a Mac that makes the device instead,
//! when no device that exists is free ([`super::preparing`]). What the caller asked for, the
//! token's rules and the operator's program are all checked again on the device it got, before
//! anybody hears of it.
use super::downloads::{Offer, Switch};
use super::installing::{Installing, Site};
use super::preparing::{Opening, Slot};
use super::*;
use crate::fleet::{AgentLease, Rank, WaitGroup};
use std::collections::HashSet;
use std::future::poll_fn;
use std::pin::Pin;
use std::task::Poll;
use tether_hub_link::names::{Model, Unfound};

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
    /// Whether some Mac offers what the caller asks for, though perhaps not to this booking.
    offered: bool,
}

/// The devices a booking may get, as the fleet is now.
pub(super) struct Choice {
    /// None for a booking that names its candidates.
    criteria: Option<choice::Wanted>,
    /// The baseline asked for. A name alone means its newest version.
    baseline: Option<String>,
    named: Vec<Named>,
    /// The devices the operator's program did not give this booking.
    refused: HashSet<String>,
    /// The Macs whose slot the program did not give it.
    refused_slots: HashSet<String>,
    /// What Macs could make for this booking, one device for each Mac: only for a booking that
    /// allows it.
    openings: Vec<Opening>,
    /// The Macs that could make it with a system more, while nothing else would do: only for a
    /// booking that allows the download.
    sites: Vec<Site>,
    /// Who does not allow that download, when nobody's Mac may do it.
    switched_off: Option<Switch>,
    installing: Installing,
    /// The kinds this account cannot take now, even on a worker that makes either kind.
    capped: HashSet<&'static str>,
    /// Why no model or system is what the request names, while none is.
    unfound: Option<Unfound>,
    /// Until when that is no reason to refuse it: the booking follows one from before the hub
    /// started, and the Macs are still coming back.
    settles: Option<Instant>,
    /// When it last looked at the fleet.
    looked: Instant,
    /// Its place among those that wait, once it does. It keeps it when it comes back in line.
    rank: Option<Rank>,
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
            baseline: criteria.and_then(|criteria| criteria.baseline.clone()),
            named: named.collect(),
            refused: HashSet::new(),
            refused_slots: HashSet::new(),
            openings: Vec::new(),
            sites: Vec::new(),
            switched_off: None,
            installing: Installing::default(),
            capped: HashSet::new(),
            unfound: None,
            settles: None,
            looked: Instant::now(),
            rank: None,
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
        let loadable = self.sites.iter().map(|site| &site.opening);
        there
            .chain((self.openings.iter().chain(loadable)).map(admitting::Candidate::from))
            .collect()
    }

    /// Why nothing fits now, if nothing does.
    pub(super) fn none(&self) -> Option<Code> {
        self.seen.none
    }

    /// Whether some Mac offers a device of the kind the caller asks for, or could make one.
    pub(super) fn offered(&self) -> bool {
        self.seen.offered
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

    /// Why nothing can be what the request names, with a word on the Macs that nobody can ask now.
    pub(super) fn unfound(&self, shared: &Shared, hash: &str) -> Option<(Code, String)> {
        let unfound = self.unfound.as_ref().filter(|_| !self.loads())?;
        let mut sentence = unfound.sentence();
        if (shared.agent_hosts(hash).iter()).any(|host| host["state"] == "offline") {
            sentence.push_str(" A Mac that is not connected now may have it.");
        }
        Some((unfound.code(), sentence))
    }

    /// Whether a Mac may install what the booking lacks, or does.
    pub(super) fn loads(&self) -> bool {
        !self.sites.is_empty() || self.installing.waits()
    }

    /// Who would have to allow the download that is the only way to the device.
    pub(super) fn switched_off(&self) -> Option<Switch> {
        self.switched_off
            .filter(|_| self.unfound.is_some() || self.none() == Some(Code::InstallsOff))
    }

    /// The booking takes the turn of one from before the hub started: nothing is refused for what
    /// is missing before the Macs had time to come back.
    pub(super) fn settles(&mut self, at: Instant) {
        self.settles = Some(at);
    }

    pub(super) fn wanted(&self) -> Option<&choice::Wanted> {
        self.criteria.as_ref()
    }

    /// Finds the models the request names among all there are for the token, once. What there
    /// would be with a system of `offers` counts for a download alone.
    fn find(
        &mut self,
        selection: &Selection,
        rows: &[Target],
        makers: &[catalog::Maker],
        offers: &[Offer],
    ) {
        let names = (self.criteria.as_mut()).and_then(|wanted| wanted.names.as_mut());
        let Some(names) = names.filter(|names| !names.found()) else {
            return;
        };
        let listed = rows.iter().filter_map(|row| Model::of(&row.summary));
        let made = (makers.iter())
            .flat_map(|maker| &maker.catalog.report.entries)
            .map(Model::from);
        let mut all: Vec<_> = listed.chain(made).collect();
        let platform = (selection.criteria.as_ref()).and_then(|asked| asked.platform.as_deref());
        // With nothing to compare with, the plainer reasons say more.
        let unfound = names.find(&all, platform).err();
        let nothing = all.is_empty();
        // A worker can recognize a model even if only other models have systems
        // installed. Without consent use this only to explain the refusal, never
        // to add an installation site or a booking target.
        if (nothing || matches!(unfound, Some(Unfound::Model(_))))
            && selection.creates()
            && let Some(asked) = &selection.criteria
            && !asked.allow_download
            && asked.os.is_some()
        {
            let components = asked.components();
            let possible: Vec<_> = makers
                .iter()
                .flat_map(|maker| {
                    components
                        .iter()
                        .flat_map(|system| maker.catalog.report.with(system))
                })
                .collect();
            let models: Vec<_> = possible.iter().map(Model::from).collect();
            if !models.is_empty() && names.clone().find(&models, platform).is_ok() {
                self.unfound = Some(Unfound::System(Vec::new()));
                return;
            }
        }
        if unfound.is_some() && !offers.is_empty() {
            let more = offers
                .iter()
                .flat_map(|one| &one.maker.catalog.report.entries);
            all.extend(more.map(Model::from));
            // What is not found among those either is refused as without them.
            let _ = names.find(&all, platform);
        }
        self.unfound = unfound.filter(|_| !nothing);
    }

    /// With the newest system asked for: leaves of what fits only what runs the newest there is.
    fn keep_newest(
        &mut self,
        shared: &Shared,
        selection: &Selection,
        targets: &mut Vec<Target>,
        makers: &[catalog::Maker],
    ) {
        let names = (self.criteria.as_mut()).and_then(|wanted| wanted.names.as_mut());
        let Some(names) = names.filter(|names| names.wants_newest()) else {
            return;
        };
        for model in targets.iter().filter_map(|one| Model::of(&one.summary)) {
            names.saw(&model);
        }
        for opening in &self.openings {
            names.saw(&(&opening.entry).into());
        }
        targets.retain(|target| names.fits_row(&target.summary));
        if !(self.openings.iter()).all(|opening| names.fits(&(&opening.entry).into())) {
            // A Mac whose first device that fits is too old may have a newer one of another kind.
            self.openings = self.makes(shared, selection, makers);
        }
    }

    /// What Macs could make for the booking.
    fn makes(
        &self,
        shared: &Shared,
        selection: &Selection,
        makers: &[catalog::Maker],
    ) -> Vec<Opening> {
        match &self.criteria {
            Some(wanted) if selection.creates() => preparing::openings(
                shared,
                makers,
                wanted,
                selection,
                &self.refused_slots,
                &self.capped,
            ),
            _ => Vec::new(),
        }
    }

    /// The Macs that would make the device with a system of `offers`, and if none may install it,
    /// who is the first in the way.
    fn loadable(
        &self,
        shared: &Shared,
        selection: &Selection,
        offers: &[Offer],
    ) -> (Vec<Site>, Option<Switch>) {
        let mut sites = Vec::new();
        let mut off = None;
        for offer in offers {
            let maker = std::slice::from_ref(&offer.maker);
            let Some(opening) = self.makes(shared, selection, maker).pop() else {
                continue;
            };
            match &offer.installer {
                Ok(mac) => sites.push(Site {
                    opening,
                    component: offer.component.clone(),
                    mac: mac.clone(),
                }),
                // The one that is asked last: of its Mac everybody before said yes.
                Err(switch) => off = off.max(Some(*switch)),
            }
        }
        // As for a device that is made now: an open slot first, and one Mac of a request that can
        // mean two systems is asked for iOS.
        sites.sort_by_key(|site| !site.opening.open);
        let off = off.filter(|_| sites.is_empty());
        (sites, off)
    }

    /// Reads the fleet again.
    fn look(&mut self, shared: &Shared, hash: &str, selection: &Selection) {
        if selection.creates() {
            self.capped = shared.capped_kinds(hash);
        }
        self.look_with(shared, hash, selection, None);
    }

    /// Reads the fleet again. `granted` is a device the booking has already: if it fits, it is
    /// among the targets even when more devices fit than the booking stands in line for.
    fn look_with(
        &mut self,
        shared: &Shared,
        hash: &str,
        selection: &Selection,
        granted: Option<(&str, &str, &str)>,
    ) {
        self.looked = Instant::now();
        let real = self.criteria.as_ref().is_some_and(|wanted| wanted.real);
        let rows = visible(shared, hash, real).unwrap_or_default();
        let named = (self.criteria.as_ref()).is_some_and(|wanted| wanted.names.is_some());
        let makers = if (named && !real) || selection.creates() {
            catalog::makers(shared, hash).unwrap_or_default()
        } else {
            Vec::new()
        };
        let components = (selection.criteria.as_ref())
            .filter(|criteria| criteria.allow_download)
            .map(choice::Match::components)
            .unwrap_or_default();
        let offers = downloads::offers(shared, &makers, &components);
        self.find(selection, &rows, &makers, &offers);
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
        if let Some(wanted) = &self.baseline {
            keep_newest(&mut targets, wanted, |target| &target.summary["baseline"]);
        }
        let mut offered = !targets.is_empty();
        let excluded = targets.extract_if(.., |target| target.excluded).count() > 0;
        let refused = targets
            .extract_if(.., |target| self.refused.contains(target.session()))
            .count()
            > 0;
        self.openings = self.makes(shared, selection, &makers);
        self.keep_newest(shared, selection, &mut targets, &makers);
        prefer_warm(shared, hash, &mut targets);
        shorten(&mut targets, |target| Some(target.identity()) == granted);
        (self.sites, self.switched_off) = (Vec::new(), None);
        if !targets.is_empty() || !self.openings.is_empty() {
            self.unfound = None;
        } else if !refused && self.refused_slots.is_empty() {
            (self.sites, self.switched_off) = self.loadable(shared, selection, &offers);
        }
        offered |= !self.openings.is_empty() || !self.refused_slots.is_empty();
        let none = targets.is_empty().then(|| {
            // Something can be made. Until it is, a slot is what the booking waits for, or room on
            // the Macs that have one.
            if !self.openings.is_empty() {
                if self
                    .openings
                    .iter()
                    .all(|one| self.capped.contains(one.entry.kind()))
                {
                    return Code::AccountFull;
                }
                let mut short = (self.openings.iter())
                    .map(|opening| shared.bookings.shorts.of(opening))
                    .collect::<Option<Vec<_>>>()
                    .unwrap_or_default();
                return short.pop().unwrap_or(Code::Held);
            }
            if self.installing.waits() {
                return Code::ComponentInstalling;
            }
            if !self.sites.is_empty() {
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
            if self.switched_off.is_some() {
                return Code::InstallsOff;
            }
            if reasons.contains(&Code::Unreported) {
                Code::Unreported
            } else {
                Code::Requirements
            }
        });
        self.seen = Look {
            targets,
            none,
            offered,
        };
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
            let row = if let Some(away) = &one.away {
                match returning_target(shared, away, || row) {
                    Ok(None) => continue,
                    Err(_) => {
                        one.gone = true;
                        continue;
                    }
                    Ok(Some(target)) => {
                        one.candidate.revision = target.revision.clone();
                        one.away = None;
                        Some(target)
                    }
                }
            } else {
                row
            };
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
        self.look_with(shared, hash, selection, Some(device));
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
        leave_slot_line(shared, key);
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
        if self.openings.is_empty() || unattended(shared, key) {
            return Ok(None);
        }
        let ahead = preparing::ahead(shared, key, &self.openings);
        for opening in self.openings.clone() {
            if let Some(code) = shared.bookings.shorts.of(&opening) {
                why.get_or_insert(("busy", code));
                continue;
            }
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
                    if matches!(reason, CircuitError::AccountFull) {
                        self.capped = shared.capped_kinds(&key.0);
                    }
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
                leave_slot_line(shared, key);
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
            // Keep the kind chosen before the grant. The reservation itself may have
            // filled the account's last place for it.
            self.look_with(shared, &key.0, selection, None);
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

    /// Has a Mac install the system the booking lacks when nothing else would do, or sees how far
    /// that is.
    fn load(&mut self, shared: &Shared, key: &Key, principal: &str) -> Result<(), End> {
        let waited = self.installing.waits();
        if waited || !self.sites.is_empty() {
            if let Err(end) = self.installing.step(shared, key, principal, &self.sites) {
                let mut entries = (shared.bookings.live)
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(download) =
                    (entries.get_mut(key)).and_then(|entry| entry.download.as_mut())
                {
                    download["state"] = "failed".into();
                }
                return Err(end);
            }
            self.seen.none = Some(if self.installing.waits() {
                Code::ComponentInstalling
            } else {
                Code::Held
            });
        }
        if self.installing.waits()
            && !waited
            && let Some(facts) = booking_facts(shared, key)
        {
            crate::operations::bookings::waits_for_install(shared, &facts);
        }
        let shown = self.installing.shown(shared);
        let mut entries = (shared.bookings.live)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = entries.get_mut(key) {
            if entry.places.is_empty() {
                entry.none = self.none();
            }
            entry.download = shown;
            entry.note(shared);
        }
        Ok(())
    }

    /// Waits for the first device that fits and is free, for the rest of the booking's wait. A
    /// booking whose slot was on a Mac without room waits again, from where it stood.
    pub(super) async fn wait<'a>(
        &mut self,
        shared: &'a Arc<Shared>,
        names: &'a Names,
        key: &Key,
        principal: &str,
        selection: &Selection,
        deadline: Instant,
    ) -> Result<Got<'a>, End> {
        let mut waits = self.rank.is_some();
        if waits {
            self.look(shared, &key.0, selection);
        }
        let (priority, turn) = (shared.bookings.live.lock())
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .map_or((0, 0), |entry| (entry.priority, entry.turn));
        // The hub just started, and somebody who was in line before is about to be back.
        while shared.bookings.turns.earlier(turn) {
            if selection.wait() == 0 {
                return Err(("busy", Code::Queued));
            }
            if Instant::now() >= deadline {
                return Err(("expired", Code::QueueExpired));
            }
            tokio::time::sleep(LOOK / 4).await;
            self.look(shared, &key.0, selection);
            // A Mac that joined since admission may turn out to offer something else.
            if selection.until_my_turn && selection.creates() {
                let mut entries = (shared.bookings.live)
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = entries.get_mut(key) {
                    self.note_openings(entry);
                }
            }
        }
        if selection.wait() == 0 {
            return self.at_once(shared, names, key, principal, selection).await;
        }
        let rank = *(self.rank).get_or_insert_with(|| turns::rank(priority, turn));
        let mut group = shared.wait_group(principal, deadline, rank);
        let mut places: Vec<(usize, Place)> = Vec::new();
        // Tags an administrator gives or takes in the hub count at once, not at the next look.
        let mut tags = shared.tags_changed();
        let mut lost = Lost::default();
        loop {
            let mut pause = None;
            // A device or slot can be granted on this very look, without another
            // call to load. Settle the download before publishing or taking either.
            if self.installing.waits() && (!self.targets().is_empty() || !self.openings.is_empty())
            {
                self.installing.over(shared, &self.openings);
                let download = self.installing.shown(shared);
                let mut entries = shared
                    .bookings
                    .live
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = entries.get_mut(key) {
                    entry.download = download;
                }
            }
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
                if selection.downloads() {
                    self.load(shared, key, principal)?;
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
                let refused = self.refused.len();
                if let Some(target) = self.settle(shared, key, selection, device).await? {
                    return Ok(Got::Device(target, lease));
                }
                drop(lease);
                // One the program refused is never asked about again, so that comes to an end.
                if self.refused.len() == refused {
                    pause = lost.again();
                }
            } else {
                if Instant::now() >= deadline {
                    return Err(("expired", Code::QueueExpired));
                }
                self.look(shared, &key.0, selection);
            }
            if self.over() {
                return Err(("unavailable", Code::StaleRevision));
            }
            // The Macs had their time to come back, and none has what the request names.
            if self.settles.is_some_and(|at| Instant::now() >= at) {
                self.settles = None;
                let missing = (self.unfound.as_ref()).map(Unfound::code);
                let missing = missing.filter(|_| !self.loads());
                if let Some(code) = missing.or_else(|| self.unmet()) {
                    return Err(("unavailable", code));
                }
            }
            if let Some(until) = pause {
                tokio::time::sleep_until(until.min(deadline)).await;
                self.look(shared, &key.0, selection);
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

    /// Keep our turn only for slots where both the account and worker have room for this kind.
    pub(super) fn note_openings(&self, entry: &mut Entry) {
        entry.openings = (self.openings.iter())
            .filter(|opening| !self.capped.contains(opening.entry.kind()) && !opening.full)
            .map(|opening| opening.host.clone())
            .collect();
        let named =
            (self.criteria.as_ref()).is_some_and(|wanted| wanted.names.is_some() && !wanted.real);
        entry.looked = (named || entry.selection.creates()).then_some(self.looked);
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
        let line = entries.get(key).and_then(|own| {
            let eligible = || {
                self.openings
                    .iter()
                    .filter(|opening| !self.capped.contains(opening.entry.kind()))
            };
            let shares = |entry: &Entry| eligible().any(|opening| entry.wants_slot(opening));
            let ahead = (entries.values())
                .filter(|entry| entry.status == "pending" && entry.before(own) && shares(entry));
            eligible().next().map(|_| ahead.count() + 1)
        });
        if let Some(entry) = entries.get_mut(key) {
            if changed {
                entry.places = places.iter().map(|(_, place)| place.clone()).collect();
            }
            entry.none = self.none();
            entry.line = line;
            self.note_openings(entry);
            entry.note(shared);
        }
        entries
            .values()
            .filter(|entry| entry.choosing && entry.status == "pending")
            .count()
    }
}

/// Leaves the first [`MAX_PLACES`] of `targets`, and among them the one that is `granted`, wherever
/// it stood. A device the booking has is busy, so it comes after all that are free.
fn shorten<T>(targets: &mut Vec<T>, granted: impl Fn(&T) -> bool) {
    if targets.len() <= MAX_PLACES {
        return;
    }
    if let Some(index) = targets[MAX_PLACES..].iter().position(granted) {
        targets.swap(MAX_PLACES - 1, MAX_PLACES + index);
    }
    targets.truncate(MAX_PLACES);
}

/// The devices a booking got and had to let go because they did not fit any more.
#[derive(Default)]
struct Lost {
    /// From when on the next one costs no wait.
    calm: Option<Instant>,
}

impl Lost {
    /// Notes one more, and says until when the booking waits before it asks for another device.
    /// It goes on at once after a single one. Should every device it gets be lost, it asks no more
    /// often than it looks at the fleet while it waits.
    fn again(&mut self) -> Option<Instant> {
        let now = Instant::now();
        let until = self.calm.filter(|calm| *calm > now);
        self.calm = Some(until.unwrap_or(now) + LOOK);
        until
    }
}

/// While the program decides on a device or slot already reserved for this booking,
/// leave the other slots free. If it has to wait again, publish restores its place.
fn leave_slot_line(shared: &Shared, key: &Key) {
    let mut entries = (shared.bookings.live)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = entries.get_mut(key) {
        entry.openings.clear();
        entry.looked = None;
        if entry.line.take().is_some() {
            entry.note(shared);
        }
    }
}

/// Whether nobody asked lately about the booking `key` ([`Entry::unattended`]).
pub(super) fn unattended(shared: &Shared, key: &Key) -> bool {
    (shared.bookings.live.lock())
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .is_some_and(Entry::unattended)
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

    #[tokio::test]
    async fn returning_candidates_must_match_the_checked_inventory() {
        use crate::fleet::lab_tests::{connect_with_id, lab_features, lab_hub, row};

        let hub = lab_hub(None);
        let shared = &hub.shared;
        let listed = || visible(shared, &hub.hash, false).unwrap();
        let mut devices: Vec<_> = ["same", "mixed", "replaced"]
            .map(|id| row(id, "simulator", None))
            .into();
        let (_first, connection) = connect_with_id(&hub, lab_features(), devices.clone());
        let candidates = listed()
            .into_iter()
            .map(|target| Candidate {
                session_id: target.session().to_owned(),
                revision: target.revision,
            })
            .collect();
        let selection = Selection {
            candidates: Some(candidates),
            wait_seconds: Some(30),
            lease_seconds: Some(60),
            ..Default::default()
        };
        shared.disconnect_host(&hub.mac, connection);
        let asking = Arc::new(Asking {
            owner: None,
            requirements: selection.told(None),
            metadata: None,
        });
        let mut choice = Choice::new(shared, &hub.hash, &selection, asking);
        assert!(choice.named.iter().all(|one| one.away.is_some()));

        // Two other devices use the same IDs on reconnect. One switches back
        // between reading the list and checking which candidates returned.
        let original = devices[1].clone();
        devices[1].name = "Other".into();
        devices[2].name = "Replacement".into();
        let (_second, connection) = connect_with_id(&hub, lab_features(), devices.clone());
        let stale = listed();
        devices[1] = original;
        shared.set_devices(&hub.mac, connection, devices);

        let fit = choice.look_for_named(shared, &hub.hash, &selection, stale, &mut Vec::new());
        assert_eq!(fit.len(), 1);
        assert_eq!(fit[0].device, "same");
        assert_eq!(choice.named.iter().filter(|one| one.gone).count(), 1);
        choice.look(shared, &hub.hash, &selection);
        let ids: HashSet<_> = choice
            .targets()
            .iter()
            .map(|target| target.device.as_str())
            .collect();
        assert_eq!(ids, HashSet::from(["same", "mixed"]));
    }

    #[test]
    fn a_long_list_keeps_the_first_and_the_granted_one() {
        let kept = |count: usize, granted: usize| {
            let mut all: Vec<_> = (0..count).collect();
            shorten(&mut all, |one| *one == granted);
            all
        };
        let first = |count: usize| (0..count).collect::<Vec<_>>();
        for count in [0, 5, MAX_PLACES - 1, MAX_PLACES] {
            assert_eq!(kept(count, count.saturating_sub(1)), first(count));
        }
        for count in [MAX_PLACES + 1, 1000] {
            // One that is among the first, and one that does not fit any more.
            assert_eq!(kept(count, 7), first(MAX_PLACES));
            assert_eq!(kept(count, count), first(MAX_PLACES));
            for granted in [MAX_PLACES, count - 1] {
                let mut expected = first(MAX_PLACES - 1);
                expected.push(granted);
                assert_eq!(kept(count, granted), expected);
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_booking_that_keeps_losing_devices_asks_as_often_as_one_that_waits() {
        let mut lost = Lost::default();
        assert_eq!(lost.again(), None, "the first costs no wait");
        let started = Instant::now();
        let mut asked = 0;
        while started.elapsed() < LOOK * 60 {
            if let Some(until) = lost.again() {
                tokio::time::sleep_until(until).await;
            }
            asked += 1;
        }
        assert_eq!(asked, 60);
        tokio::time::advance(LOOK).await;
        assert_eq!(lost.again(), None, "nor does one after a while");
    }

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
