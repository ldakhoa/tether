//! Who has the worker's one device: nobody yet, one agent, or nobody any more. A worker gives its
//! device once. The first claim and every way of giving up an unused device decide under one lock,
//! so a claim that won keeps its device, and one that lost learns so at once.
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use tether_android_host::host::HostState;
use tether_android_host::{AndroidHost, ContainerHost};
use tether_core::device_holds::DeviceHolds;
use tether_device_agent::{
    AgentHost, HoldAnswer, HoldRequest, HoldRestore, StartAnswer, VideoAnswer, VideoRequest,
};
use tether_hub_link::admission::overload;
use tether_hub_link::capacity::START_SECONDS;
use tether_hub_link::protocol::{HOLDER_AGENT, LoadReport, SESSION_HELD, SessionSummary};
use tether_hub_link::system::HostSystem;
use tokio::sync::watch;

const NOT_HELD: &str = "This agent no longer holds the device.";
const HELD: &str = "Another agent holds this device.";
const NOT_READY: &str = "The Mac could not confirm this worker is ready. Check its device, free \
     disk space and memory, or try another device.";
const NEEDS_HOLD: &str = "The agent needs control of this virtual device.";
const STATE_CHANGED: &str = "The device state changed before the start.";
const NOT_AVAILABLE: &str = "Local device unavailable.";
/// The shared agent knows this refusal by how it begins.
const NO_RESTART: &str = "Only a simulator can be restarted this way; shut the Android emulator \
     down and start it again. Nothing was restarted.";
const ANOTHER_START: &str = "Another device is waiting or starting on the Mac.";
const LOW_MEMORY: &str = "The Mac is critically low on memory.";
const HIGH_LOAD: &str = "The Mac is above its load limit.";
/// Memory use at which nothing starts, whatever the limits say.
const CRITICAL_MEMORY: f64 = 95.0;

/// What a hold asks about the device itself.
pub trait Guest: Send + Sync {
    /// It runs, in the process this worker started.
    fn runs(&self, id: &str) -> bool;
    /// It is shut down and can start.
    fn is_off(&self, id: &str) -> bool;
    /// A process this worker started actually exited. Missing inventory alone is not evidence.
    fn crashed(&self, _id: &str) -> bool {
        false
    }
    /// Revoke pending input synchronously when the hold expires.
    fn end_access(&self) {}
    fn restart_refusal(&self) -> &'static str {
        NO_RESTART
    }
}

impl Guest for AndroidHost {
    fn runs(&self, id: &str) -> bool {
        self.verify_running(id).is_ok()
    }

    fn is_off(&self, id: &str) -> bool {
        matches!(self.state(), HostState::Prepared { id: off } if off == id)
    }

    fn crashed(&self, id: &str) -> bool {
        AndroidHost::crashed(self, id)
    }
}

impl Guest for ContainerHost {
    fn runs(&self, id: &str) -> bool {
        ContainerHost::runs(self, id)
    }

    fn is_off(&self, id: &str) -> bool {
        ContainerHost::is_off(self, id) && !ContainerHost::crashed(self, id)
    }

    fn crashed(&self, id: &str) -> bool {
        ContainerHost::crashed(self, id)
    }
}

/// The limits a hold follows. The hub sets the first two for its whole fleet once it is there.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// How long a hold lasts after its agent was last heard of.
    pub grace: Duration,
    /// Above this share of processor or memory use the device is not given to anyone.
    pub load_limit: Option<u32>,
    /// The same for memory alone. Only this machine's operator sets it.
    pub memory_limit: Option<u32>,
    /// The longest one hold may last, however busy its agent is.
    pub max_lease: Option<Duration>,
}

/// Where the device stands, for whoever waits for a change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    /// An agent took the device, now or before.
    pub claimed: bool,
    /// Nobody gets the device any more.
    pub over: bool,
    /// The held device's process ended unexpectedly.
    pub crashed: bool,
}

struct Hold {
    owner: String,
    /// Public inventory reports identify this hold independently of its owner's key.
    session: uuid::Uuid,
    began: Instant,
    /// In seconds since 1970.
    since: i64,
    renewed: Instant,
}

enum Stage {
    Free { until: Option<Instant> },
    Held(Hold),
    Over,
}

struct Start {
    owner: String,
    lapses: Instant,
}

struct State {
    stage: Stage,
    rules: Rules,
    start: Option<Start>,
}

type Load = Box<dyn Fn() -> Option<LoadReport> + Send + Sync>;
type Ready = Box<dyn Fn() -> bool + Send + Sync>;

pub struct Holds {
    device: String,
    system: HostSystem,
    guest: Arc<dyn Guest>,
    /// The latest reading, or none when there is no fresh one.
    load: Load,
    /// Whether this worker may still take work: its place in the pool, the disk, the memory.
    ready: Ready,
    state: Mutex<State>,
    standing: watch::Sender<Standing>,
}

/// What a worker's holds are made of.
pub struct Parts {
    pub device: String,
    pub system: HostSystem,
    pub guest: Arc<dyn Guest>,
    pub load: Load,
    pub ready: Ready,
    pub rules: Rules,
    /// How long the device waits for its first agent; none waits for ever.
    pub idle: Option<Duration>,
}

impl Holds {
    pub fn new(parts: Parts) -> Arc<Self> {
        Arc::new(Self {
            device: parts.device,
            system: parts.system,
            guest: parts.guest,
            load: parts.load,
            ready: parts.ready,
            state: Mutex::new(State {
                stage: Stage::Free {
                    until: parts.idle.map(|idle| Instant::now() + idle),
                },
                rules: parts.rules,
                start: None,
            }),
            standing: watch::Sender::new(Standing::default()),
        })
    }

    /// Changes when an agent takes the device and when the device is given up.
    pub fn standing(&self) -> watch::Receiver<Standing> {
        self.standing.subscribe()
    }

    pub fn set_grace(&self, grace: Duration) {
        self.lock(Instant::now()).rules.grace = grace;
    }

    pub fn set_load_limit(&self, limit: Option<u32>) {
        self.lock(Instant::now()).rules.load_limit = limit;
    }

    /// Ends a hold that ran out, and gives up a device nobody took in time.
    pub fn tick(&self, now: Instant) {
        drop(self.lock(now));
    }

    /// Gives up the device unless an agent has it, or had it. True when nobody can get it any
    /// more because of this call.
    pub fn retire_unused(&self) -> bool {
        let mut state = self.lock(Instant::now());
        if !matches!(state.stage, Stage::Free { .. }) {
            return false;
        }
        self.finish(&mut state, false);
        true
    }

    /// Ends whatever hold there is: this worker stops.
    pub fn end(&self) {
        let mut state = self.lock(Instant::now());
        self.finish(&mut state, false);
    }

    /// The hold as the hub lists it.
    pub fn session(&self) -> Option<SessionSummary> {
        match &self.lock(Instant::now()).stage {
            Stage::Held(hold) => Some(SessionSummary {
                installation: None,
                installation_event: None,
                id: Some(hold.session.to_string()),
                state: SESSION_HELD.into(),
                holder: HOLDER_AGENT.into(),
                member: None,
                since: hold.since,
                until: None,
            }),
            _ => None,
        }
    }

    pub fn starting(&self) -> bool {
        self.lock(Instant::now()).start.is_some()
    }

    /// The state with everything ended that ran out by `now`, so that no caller sees a hold a
    /// timer has not got to yet.
    fn lock(&self, now: Instant) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state
            .start
            .as_ref()
            .is_some_and(|start| now >= start.lapses)
        {
            state.start = None;
        }
        let rules = state.rules;
        let ended = match &state.stage {
            Stage::Free { until } => until.is_some_and(|until| now >= until),
            Stage::Held(hold) => {
                now >= hold.renewed + rules.grace
                    || rules.max_lease.is_some_and(|most| now >= hold.began + most)
            }
            Stage::Over => false,
        };
        // Keep the same decision for renewal, start, verification and the worker's clock.
        // A replacement that comes into view later cannot inherit this hold.
        let crashed = matches!(state.stage, Stage::Held(_)) && self.guest.crashed(&self.device);
        if ended || crashed {
            self.finish(&mut state, crashed);
        }
        state
    }

    fn finish(&self, state: &mut State, crashed: bool) {
        if matches!(state.stage, Stage::Over) {
            return;
        }
        self.guest.end_access();
        state.stage = Stage::Over;
        state.start = None;
        self.standing.send_modify(|standing| {
            standing.over = true;
            standing.crashed = crashed;
        });
    }

    fn refused(&self, sentence: &str) -> HoldAnswer {
        HoldAnswer::Refused {
            message: self.system.says(sentence).into_owned(),
        }
    }

    /// Whether the machine is over a limit. Without a reading there is nothing to refuse for.
    fn overloaded(&self, state: &State) -> bool {
        let Some(report) = (self.load)() else {
            return false;
        };
        let report = LoadReport {
            starting_device: state.start.is_some(),
            ..report
        };
        state
            .rules
            .load_limit
            .is_some_and(|limit| overload(&report, limit).any())
            || state
                .rules
                .memory_limit
                .is_some_and(|limit| overload(&report, limit).memory)
    }

    fn claim(&self, owner: &str) -> HoldAnswer {
        match &mut *self.lock(Instant::now()) {
            State {
                stage: Stage::Held(hold),
                ..
            } => {
                if hold.owner != owner {
                    return self.refused(HELD);
                }
                hold.renewed = Instant::now();
                return HoldAnswer::Granted;
            }
            State {
                stage: Stage::Over, ..
            } => return self.refused(NOT_HELD),
            state => {
                if self.overloaded(state) {
                    return HoldAnswer::Load;
                }
            }
        }
        // It reads folders, so not under the lock: a drain or another claim may win meanwhile,
        // and the state is looked at again.
        let ready = (self.ready)();
        let mut state = self.lock(Instant::now());
        match &state.stage {
            Stage::Free { .. } => {}
            Stage::Held(_) => return self.refused(HELD),
            Stage::Over => return self.refused(NOT_HELD),
        }
        if !ready || self.guest.crashed(&self.device) {
            return self.refused(NOT_READY);
        }
        let now = Instant::now();
        state.stage = Stage::Held(Hold {
            owner: owner.to_owned(),
            session: uuid::Uuid::new_v4(),
            began: now,
            since: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |time| time.as_secs() as i64),
            renewed: now,
        });
        self.standing
            .send_modify(|standing| standing.claimed = true);
        HoldAnswer::Granted
    }

    /// Keeps `owner`'s hold going; false when it has none.
    fn renew(state: &mut State, owner: &str) -> bool {
        match &mut state.stage {
            Stage::Held(hold) if hold.owner == owner => {
                hold.renewed = Instant::now();
                true
            }
            _ => false,
        }
    }

    /// Why the device may not start for `owner` now.
    fn start_problem(&self, state: &mut State, owner: &str) -> Option<HoldAnswer> {
        if !Self::renew(state, owner) {
            return Some(self.refused(NEEDS_HOLD));
        }
        if state.start.is_some() {
            return Some(HoldAnswer::AnotherStarting);
        }
        if (self.load)().is_some_and(|load| load.memory_percent >= CRITICAL_MEMORY) {
            return Some(HoldAnswer::LowMemory);
        }
        if self.overloaded(state) {
            return Some(HoldAnswer::Load);
        }
        if !self.guest.is_off(&self.device) {
            return Some(self.refused(STATE_CHANGED));
        }
        None
    }

    fn begin(&self, owner: &str) -> HoldAnswer {
        let now = Instant::now();
        let mut state = self.lock(now);
        if let Some(problem) = self.start_problem(&mut state, owner) {
            return problem;
        }
        state.start = Some(Start {
            owner: owner.to_owned(),
            lapses: now + Duration::from_secs(START_SECONDS),
        });
        HoldAnswer::Granted
    }

    fn sentence(&self, answer: HoldAnswer) -> Option<String> {
        let sentence = match answer {
            HoldAnswer::Granted => return None,
            HoldAnswer::Refused { message } => return Some(message),
            HoldAnswer::Load => HIGH_LOAD,
            HoldAnswer::LowMemory => LOW_MEMORY,
            _ => ANOTHER_START,
        };
        Some(self.system.says(sentence).into_owned())
    }

    fn answer(&self, device: &str, owner: &str, request: HoldRequest) -> HoldAnswer {
        if device != self.device {
            return self.refused(NOT_HELD);
        }
        let renew = || Self::renew(&mut self.lock(Instant::now()), owner);
        let verified = |as_expected: bool| {
            if as_expected && renew() {
                HoldAnswer::Granted
            } else {
                self.refused(NOT_AVAILABLE)
            }
        };
        match request {
            HoldRequest::Claim => self.claim(owner),
            HoldRequest::Renew if renew() => HoldAnswer::Granted,
            HoldRequest::Renew => self.refused(NOT_HELD),
            HoldRequest::BeginFlowStart => self.begin(owner),
            HoldRequest::BeginFlowRestart => self.refused(self.guest.restart_refusal()),
            HoldRequest::VerifyBooted => verified(self.guest.runs(&self.device)),
            HoldRequest::VerifyShutdown => verified(self.guest.is_off(&self.device)),
        }
    }
}

/// The hub's agents use the device through their hold.
#[async_trait]
impl AgentHost for Holds {
    async fn access(&self, device: String, owner: String, request: HoldRequest) -> HoldAnswer {
        self.answer(&device, &owner, request)
    }

    /// There is one device here, so a start never waits behind another one.
    async fn begin_start(&self, device: String, owner: String) -> StartAnswer {
        match self.sentence(self.answer(&device, &owner, HoldRequest::BeginFlowStart)) {
            None => StartAnswer::Go { note: None },
            Some(sentence) => StartAnswer::Refused { sentence },
        }
    }

    async fn start_refusal(&self, device: String, owner: String, restart: bool) -> Option<String> {
        if device != self.device {
            return self.sentence(self.refused(NOT_HELD));
        }
        if restart {
            return self.sentence(self.refused(self.guest.restart_refusal()));
        }
        let mut state = self.lock(Instant::now());
        let problem = self.start_problem(&mut state, &owner)?;
        self.sentence(problem)
    }

    async fn end_start(&self, _device: String, owner: String) {
        let mut state = self.lock(Instant::now());
        if state
            .start
            .as_ref()
            .is_some_and(|start| start.owner == owner)
        {
            state.start = None;
        }
    }

    async fn release(&self, device: String, owner: String) {
        let mut state = self.lock(Instant::now());
        // Also called for an agent whose claim was refused: that one ends nobody's hold.
        if device == self.device && matches!(&state.stage, Stage::Held(hold) if hold.owner == owner)
        {
            self.finish(&mut state, false);
        }
    }

    /// The device is deleted when its hold ends, so a step inside it leaves nothing to put back.
    fn single_use(&self) -> bool {
        true
    }

    /// The promise holds without running `restore`: the device is deleted when its hold ends, so
    /// nobody else ever gets it with a finger down. Only its holder is promised anything.
    async fn restore_after_hold(&self, device: String, owner: String, _: HoldRestore) -> bool {
        let state = self.lock(Instant::now());
        device == self.device && matches!(&state.stage, Stage::Held(hold) if hold.owner == owner)
    }

    async fn flow_video(&self, _: String, _: String, _: VideoRequest) -> VideoAnswer {
        VideoAnswer::Unavailable
    }
}

/// Every agent here comes through the hub and brings its hold. A call without one has no device.
pub struct NoLocalAgents;

#[async_trait]
impl DeviceHolds for NoLocalAgents {
    async fn agent_call(&self, _: &str) -> Result<(), String> {
        Err("This worker serves its device through its fleet hub only.".into())
    }

    async fn release(&self, _: &str) -> bool {
        false
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

    /// A device that is only ever on or off.
    #[derive(Default)]
    pub struct FakeGuest(pub AtomicBool);

    impl Guest for FakeGuest {
        fn runs(&self, _: &str) -> bool {
            self.0.load(SeqCst)
        }
        fn is_off(&self, _: &str) -> bool {
            !self.0.load(SeqCst)
        }
    }

    fn rules() -> Rules {
        Rules {
            grace: Duration::from_secs(300),
            load_limit: Some(80),
            memory_limit: None,
            max_lease: None,
        }
    }

    fn load(cpu: f64, memory: f64) -> Load {
        Box::new(move || {
            Some(LoadReport {
                cpu_percent: cpu,
                memory_percent: memory,
                memory_total_bytes: 16 << 30,
                starting_device: false,
            })
        })
    }

    pub fn parts() -> Parts {
        Parts {
            device: "d".into(),
            system: HostSystem::LinuxX86,
            guest: Arc::new(FakeGuest::default()),
            load: Box::new(|| None),
            ready: Box::new(|| true),
            rules: rules(),
            idle: None,
        }
    }

    impl Holds {
        pub fn ask(&self, owner: &str, request: HoldRequest) -> HoldAnswer {
            self.answer("d", owner, request)
        }
    }

    fn is_refused(answer: HoldAnswer) -> bool {
        matches!(answer, HoldAnswer::Refused { .. })
    }

    use HoldRequest::{
        BeginFlowRestart, BeginFlowStart, Claim, Renew, VerifyBooted, VerifyShutdown,
    };

    #[tokio::test]
    async fn the_reported_session_identifies_one_hold_without_giving_access() {
        let holds = Holds::new(parts());
        assert!(holds.session().is_none());
        assert_eq!(holds.ask("a", Claim), HoldAnswer::Granted);
        let session = holds.session().unwrap();
        let id = session.id.as_deref().expect("the hub can follow this hold");
        assert_eq!(uuid::Uuid::parse_str(id).unwrap().get_version_num(), 4);
        assert!(is_refused(holds.ask(id, Claim)));
        assert!(is_refused(holds.ask(id, Renew)));
        holds.release("d".into(), id.into()).await;

        // The hub sends its settings again on reconnect.
        holds.set_grace(Duration::from_secs(120));
        assert_eq!(holds.ask("a", Claim), HoldAnswer::Granted);
        assert_eq!(holds.ask("a", Renew), HoldAnswer::Granted);
        assert_eq!(holds.session().as_ref(), Some(&session));
        holds.release("d".into(), "a".into()).await;
        assert!(holds.session().is_none());

        let replacement = Holds::new(parts());
        assert_eq!(replacement.ask("a", Claim), HoldAnswer::Granted);
        assert_ne!(replacement.session().unwrap().id.unwrap(), id);
        replacement.tick(Instant::now() + Duration::from_secs(301));
        assert!(replacement.session().is_none());
    }

    #[tokio::test]
    async fn a_device_is_given_once() {
        let holds = Holds::new(parts());
        let mut seen = holds.standing();
        assert!(is_refused(holds.ask("a", Renew)));
        assert_eq!(holds.ask("a", Claim), HoldAnswer::Granted);
        assert_eq!(holds.ask("a", Claim), HoldAnswer::Granted);
        assert!(is_refused(holds.ask("b", Claim)));
        assert!(is_refused(holds.ask("b", Renew)));
        assert_eq!(holds.session().unwrap().holder, HOLDER_AGENT);
        assert!(!holds.retire_unused(), "a claimed device is not unused");
        // An agent whose claim was refused lets go of nothing.
        holds.release("d".into(), "b".into()).await;
        assert_eq!(holds.ask("a", Renew), HoldAnswer::Granted);
        holds.release("d".into(), "a".into()).await;
        assert!(is_refused(holds.ask("a", Renew)));
        assert!(is_refused(holds.ask("b", Claim)));
        assert_eq!(holds.session(), None);
        seen.wait_for(|standing| standing.over).await.unwrap();
        assert!(seen.borrow().claimed);
    }

    #[test]
    fn a_hold_ends_when_its_agent_is_gone_and_at_the_longest_lease() {
        let holds = Holds::new(parts());
        assert_eq!(holds.ask("a", Claim), HoldAnswer::Granted);
        holds.tick(Instant::now() + Duration::from_secs(200));
        assert!(holds.session().is_some());
        holds.set_grace(Duration::from_secs(60));
        holds.tick(Instant::now() + Duration::from_secs(200));
        assert!(holds.session().is_none());

        let mut long = parts();
        long.rules.max_lease = Some(Duration::from_secs(100));
        let holds = Holds::new(long);
        assert_eq!(holds.ask("a", Claim), HoldAnswer::Granted);
        holds.tick(Instant::now() + Duration::from_secs(101));
        assert!(
            is_refused(holds.ask("a", Renew)),
            "the agent was there all along"
        );
    }

    #[test]
    fn an_unused_device_is_given_up_and_then_nobody_gets_it() {
        let holds = Holds::new(Parts {
            idle: Some(Duration::from_secs(60)),
            ..parts()
        });
        holds.tick(Instant::now() + Duration::from_secs(61));
        assert!(is_refused(holds.ask("a", Claim)));
        assert_eq!(
            *holds.standing().borrow(),
            Standing {
                claimed: false,
                over: true,
                crashed: false
            }
        );

        let holds = Holds::new(parts());
        assert!(holds.retire_unused());
        assert!(!holds.retire_unused());
        assert!(is_refused(holds.ask("a", Claim)));
    }

    #[test]
    fn a_busy_or_changed_machine_gives_no_device() {
        let claim = |load: Load, change: fn(&mut Rules)| {
            let mut parts = Parts { load, ..parts() };
            change(&mut parts.rules);
            Holds::new(parts).ask("a", Claim)
        };
        assert_eq!(claim(load(90.0, 10.0), |_| {}), HoldAnswer::Load);
        assert_eq!(claim(load(10.0, 90.0), |_| {}), HoldAnswer::Load);
        assert_eq!(
            claim(load(90.0, 90.0), |rules| rules.load_limit = None),
            HoldAnswer::Granted
        );
        // The operator's own memory limit stays when the hub has none, and ignores the processor.
        let memory_only = |rules: &mut Rules| {
            rules.load_limit = None;
            rules.memory_limit = Some(70);
        };
        assert_eq!(claim(load(99.0, 60.0), memory_only), HoldAnswer::Granted);
        assert_eq!(claim(load(1.0, 75.0), memory_only), HoldAnswer::Load);

        let HoldAnswer::Refused { message } = Holds::new(Parts {
            ready: Box::new(|| false),
            ..parts()
        })
        .ask("a", Claim) else {
            panic!("a worker that lost its place gave its device away");
        };
        assert!(
            message.starts_with("The machine could not confirm"),
            "{message}"
        );
    }

    #[test]
    fn a_drain_that_wins_against_a_claim_keeps_the_device() {
        // The check of a claim runs without the lock. Here the device is given up in it.
        let holds = Arc::new(std::sync::OnceLock::<Arc<Holds>>::new());
        let inner = holds.clone();
        let made = Holds::new(Parts {
            ready: Box::new(move || inner.get().unwrap().retire_unused()),
            ..parts()
        });
        holds.set(made.clone()).ok().unwrap();
        assert!(is_refused(made.ask("a", Claim)));
        assert!(!made.standing().borrow().claimed);
    }

    #[tokio::test]
    async fn one_start_at_a_time_and_only_for_the_holder() {
        let guest = Arc::new(FakeGuest::default());
        let holds = Holds::new(Parts {
            guest: guest.clone(),
            ..parts()
        });
        assert!(is_refused(holds.ask("a", BeginFlowStart)));
        assert_eq!(holds.ask("a", Claim), HoldAnswer::Granted);
        assert_eq!(holds.ask("a", VerifyShutdown), HoldAnswer::Granted);
        assert!(is_refused(holds.ask("a", VerifyBooted)));
        let owner = || ("d".to_owned(), "a".to_owned());
        let ((device, a), (again, b)) = (owner(), owner());
        assert_eq!(holds.start_refusal(device, a, false).await, None);
        assert_eq!(holds.ask("a", BeginFlowStart), HoldAnswer::Granted);
        assert!(holds.starting());
        assert_eq!(holds.ask("a", BeginFlowStart), HoldAnswer::AnotherStarting);
        assert_eq!(
            holds.begin_start(again, b).await,
            StartAnswer::Refused {
                sentence: "Another device is waiting or starting on the machine.".into()
            }
        );
        holds.end_start("d".into(), "a".into()).await;
        guest.0.store(true, SeqCst);
        assert!(
            is_refused(holds.ask("a", BeginFlowStart)),
            "it runs already"
        );
        assert_eq!(holds.ask("a", VerifyBooted), HoldAnswer::Granted);
        let HoldAnswer::Refused { message } = holds.ask("a", BeginFlowRestart) else {
            panic!("an emulator restarted");
        };
        assert!(message.starts_with("Only a simulator can be restarted this way;"));
    }

    #[test]
    fn a_start_needs_memory_and_a_lost_one_gives_its_turn_back() {
        let holds = Holds::new(Parts {
            load: load(1.0, 96.0),
            rules: Rules {
                load_limit: None,
                ..rules()
            },
            ..parts()
        });
        assert_eq!(holds.ask("a", Claim), HoldAnswer::Granted);
        assert_eq!(holds.ask("a", BeginFlowStart), HoldAnswer::LowMemory);

        let holds = Holds::new(Parts {
            rules: Rules {
                grace: Duration::from_secs(3600),
                ..rules()
            },
            ..parts()
        });
        assert_eq!(holds.ask("a", Claim), HoldAnswer::Granted);
        assert_eq!(holds.ask("a", BeginFlowStart), HoldAnswer::Granted);
        holds.tick(Instant::now() + Duration::from_secs(START_SECONDS + 1));
        assert!(!holds.starting());
    }

    #[test]
    fn another_device_is_nobodys_here() {
        let holds = Holds::new(parts());
        assert!(is_refused(holds.answer("other", "a", Claim)));
        assert!(!holds.standing().borrow().claimed);
    }
}
