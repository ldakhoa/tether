use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tether_core::tools::{Tool, reach};
use tokio_util::sync::CancellationToken;

use crate::{
    Globals, devices as sidebar, render,
    session::{Connector, Mode, Session},
};

use super::Bindings;
use super::format::{Flow, Step};
use super::live::FrameResult;
use super::record::Recording;
use super::report::{Case, Evidence, HUB_VARIABLES, Problem};
use tether_core::flow;
use tether_core::flow::selector::Snapshot;
use tether_hub_link::launch_defaults;

mod fleet;
pub(super) use fleet::run_fleet;
pub(super) use fleet::supervise_at_interval;
pub(super) use fleet::{Held, Waited, refused_as, with_device};
pub use fleet::{external, external_with_progress, while_held};

#[cfg(test)]
mod motion_tests;
#[cfg(test)]
mod network_tests;
#[cfg(test)]
#[path = "runner/search/tests.rs"]
mod search_tests;

struct Local {
    session: Session,
    device: sidebar::Row,
    /// Opens another session to bring the device back online, where a cancelled replay closed
    /// this one.
    again: Option<Connector>,
    /// Whether this run took the device offline.
    cut: bool,
}

/// How often, and how far apart, an emulator is read until its radios followed airplane mode.
const NETWORK_READS: usize = 40;
const NETWORK_PAUSE: Duration = Duration::from_millis(250);
/// Said before any step of a flow that takes a local device offline.
const LOCAL_NETWORK: &str = "network steps need a booted Android emulator whose airplane mode Tether can set and which is off now. For an iPhone or iPad simulator run the flow on a fleet device whose Mac allows offline tests. No steps ran.";
const LOCAL_NOT_OFFLINE: &str =
    "the emulator did not confirm that it is offline; Wi-Fi may stay on in airplane mode";
const LOCAL_NOT_ONLINE: &str =
    "the emulator did not confirm that it is online again; turn airplane mode off on it";
const LOCAL_INTERRUPTED: &str = "the emulator came back online in the middle of the flow, so what the flow saw does not count as offline";
/// Why the flows after one that left its device offline do not run on it.
const LEFT_OFFLINE: &str = "The device may still be offline after an earlier flow. No steps ran.";

trait Driver {
    const CAN_BATCH: bool;
    /// Whether the end of the hold brings the device back online by itself.
    const HOLD_ENDS_OFFLINE: bool;

    /// Takes the device off the network or brings it back, and reads it back.
    fn network(&mut self, _offline: bool) -> Result<(), Problem> {
        Err(Problem::environment(flow::NETWORK_UNSUPPORTED))
    }

    fn issue_receipt(&mut self, _binding: &str) -> Option<String> {
        None
    }

    fn connection_loss(&self) -> Option<&'static str> {
        None
    }

    fn perform(&mut self, tool: Tool, args: Value, private: bool) -> Result<Value, Problem>;

    /// Whether this device takes launch variables: an iOS simulator does, an Android emulator
    /// does not.
    fn takes_launch_environment(&self) -> bool {
        true
    }

    fn activity(&mut self, _: usize, _: &Step, _: Option<bool>) -> Result<(), Problem> {
        Ok(())
    }

    /// What the hub said it added to the launch that just failed. The app may have started with
    /// it all the same.
    fn refused_launch_note(&mut self) -> Option<String> {
        None
    }

    /// Ends everything this device shares with others. No step follows.
    fn withhold(&mut self) {}
}

struct Runner<'a, Control = Local> {
    watch: Option<super::live::Watch>,
    driver: Control,
    within: Duration,
    private: bool,
    typing: Option<&'static str>,
    cancelled: Option<&'a CancellationToken>,
    secrets: &'a Bindings,
    launches: Launches,
    /// Whether the flow took the device offline and has not brought it back.
    offline: bool,
    /// Whether the device may still be offline after its flow, so that no other one runs on it.
    stranded: bool,
}

/// The launch defaults of the flow being run, the apps whose variables a device went without,
/// and what the hub last said it added to a launch.
#[derive(Default)]
struct Launches {
    defaults: Option<std::sync::Arc<super::launch_defaults::Applied>>,
    noted: Vec<String>,
    hub: Option<String>,
    /// Cancelled when an app got variables of the hub in a run that did not begin private. All
    /// devices of the run and its [`Recording`] share it: none of them sends anything of the
    /// run after that but its outcome.
    exposed: CancellationToken,
}

#[derive(Clone, Copy)]
pub struct Options<'a> {
    pub retries: usize,
    pub within: Duration,
    pub private: bool,
    /// The typing choice of this run, sent with each `type_text`. None keeps the default.
    pub typing: Option<&'static str>,
    pub secrets: &'a Bindings,
    pub artifacts: &'a Path,
    pub devices: &'a [String],
    /// Every file runs on every local device, so each result names its own.
    pub each_device: bool,
    pub exact_devices: bool,
    /// Ends a run on local devices early. A fleet has its own.
    pub stop: Option<&'a CancellationToken>,
}

pub fn execute(
    flows: &[Flow],
    cases: &mut [Case],
    globals: &Globals,
    options: Options<'_>,
    recording: &mut Recording,
) {
    let selected = flows.iter().filter(|flow| !flow.skip).count();
    let clearing = flows
        .iter()
        .any(|flow| !flow.skip && flow.clear_targets().next().is_some());
    let network = (flows.iter()).any(|flow| !flow.skip && flow.has_network_steps());
    let comparing = cases.iter().any(|case| case.compared);
    let runners = match Runner::open(globals, &options, selected, clearing, network, comparing) {
        Ok(runners) => runners,
        Err(message) => {
            for (index, case) in cases.iter_mut().enumerate() {
                if case.status != "skipped" {
                    case.fail(Problem::environment(message.clone()));
                }
                recording.result(index, case, None, None);
            }
            return;
        }
    };
    let mut queues: Vec<_> = runners
        .into_iter()
        .map(|runner| (runner, Vec::new()))
        .collect();
    let names: Vec<String> = queues
        .iter()
        .map(|(runner, _)| {
            let device = &runner.driver.device;
            let shared = |(other, _): &&(Runner<'_>, _)| other.driver.device.name == device.name;
            if queues.iter().filter(shared).count() > 1 {
                format!("{} ({})", device.name, device.id)
            } else {
                device.name.clone()
            }
        })
        .collect();
    for (index, case) in cases.iter_mut().enumerate() {
        let slot = index % queues.len();
        let driver = &mut queues[slot].0.driver;
        if case.comparison.is_some() {
            case.device = Some(names[slot].clone());
        }
        if let Err(message) = super::comparison::bind(case, &driver.device, driver.session.as_mut())
        {
            case.fail(Problem::environment(message));
            recording.result(index, case, None, None);
            return;
        }
    }
    let mut slot = 0;
    for (index, (flow, case)) in flows.iter().zip(cases).enumerate() {
        queues[slot].1.push((index, flow, case));
        if options.each_device || !flow.skip {
            slot = (slot + 1) % queues.len();
        }
    }
    let live = recording.live.take();
    let parallel = queues.len() > 1;
    let recording = Mutex::new(recording);
    std::thread::scope(|scope| {
        for (slot, (mut runner, queue)) in queues.into_iter().enumerate() {
            let recording = &recording;
            let config = live.as_ref();
            scope.spawn(move || {
                if let Some(config) = config {
                    if runner
                        .driver
                        .session
                        .require(Tool::WatchFrame.name())
                        .is_ok()
                    {
                        runner.watch = config.start(slot, &runner.driver.device, parallel);
                    } else {
                        diagnostic!("the server does not support live frames");
                    }
                }
                for (index, flow, case) in queue {
                    let refused = if runner.stranded {
                        Some(LEFT_OFFLINE)
                    } else if options.stop.is_some_and(CancellationToken::is_cancelled) {
                        Some("Replay cancelled.")
                    } else {
                        None
                    };
                    if let Some(reason) = refused.filter(|_| !flow.skip) {
                        case.fail(Problem::environment(reason));
                    }
                    if flow.skip || refused.is_some() {
                        recording.lock().unwrap().result(index, case, None, None);
                        continue;
                    }
                    let share = {
                        let mut report = recording.lock().unwrap();
                        report.start(index, slot, &runner.driver.device);
                        report.capture_screen()
                    };
                    let screenshot = runner.run_flow(index, flow, case, options, share);
                    recording.lock().unwrap().result(
                        index,
                        case,
                        Some(&runner.driver.device),
                        screenshot.as_ref(),
                    );
                }
            });
        }
    });
}

pub(super) fn replay(
    flow: &Flow,
    id: &str,
    connect: &Connector,
    cancelled: &CancellationToken,
    watch: Option<super::live::Watch>,
) -> Result<Case, String> {
    let mut session =
        connect(Mode::Replay).map_err(|_| "Cannot connect to the local device server.")?;
    let socket = session
        .hang_up_handle()
        .ok_or("Cannot monitor the device connection.")?;
    let cancel = cancelled.clone();
    let shutdown = tokio::spawn(async move {
        cancel.cancelled().await;
        let _ = socket.shutdown(std::net::Shutdown::Both);
    });
    let result = (|| {
        let devices = Runner::devices(&mut session)?;
        let device = Runner::select(&devices, Some(id))?;
        if device.id != id || !matches!(device.kind.as_str(), "simulator" | "emulator") {
            return Err("Use the exact ID of a booted simulator or emulator.".into());
        }
        if flow.clear_targets().next().is_some() {
            session
                .require(Tool::ClearAppData.name())
                .map_err(|failure| failure.message)?;
        }
        let watch = watch.map(|watch| watch.for_platform(&device.platform));
        let mut driver = Local {
            session,
            device,
            again: Some(connect.clone()),
            cut: false,
        };
        if flow.has_network_steps() {
            driver.check_network()?;
        }
        Ok(replay_with(
            flow,
            driver,
            cancelled,
            watch,
            &Bindings::new(),
        ))
    })();
    shutdown.abort();
    result
}

fn replay_with(
    flow: &Flow,
    driver: impl Driver,
    cancelled: &CancellationToken,
    watch: Option<super::live::Watch>,
    secrets: &Bindings,
) -> Case {
    let mut runner = Runner {
        watch,
        driver,
        within: Duration::from_secs(crate::defaults::WITHIN_SECONDS),
        private: true,
        typing: None,
        cancelled: Some(cancelled),
        secrets,
        launches: Launches::default(),
        offline: false,
        stranded: false,
    };
    let mut case = Case::new(flow);
    runner.run_steps(0, flow, &mut case);
    runner.finish_network(&mut case);
    case
}

pub(super) enum Dispatch<'step> {
    Operation(Tool, Value),
    /// Whether the device should be offline.
    Network(bool),
    Activity(usize, &'step Step, Option<bool>),
}

pub(super) fn connected(
    flow: &Flow,
    cancelled: &CancellationToken,
    secrets: &Bindings,
    call: impl FnMut(Dispatch<'_>) -> Result<String, Problem>,
) -> Case {
    struct Connected<Call>(Call);
    impl<Call: FnMut(Dispatch<'_>) -> Result<String, Problem>> Driver for Connected<Call> {
        const CAN_BATCH: bool = false;
        const HOLD_ENDS_OFFLINE: bool = true;

        fn network(&mut self, offline: bool) -> Result<(), Problem> {
            (self.0)(Dispatch::Network(offline)).map(|_| ())
        }

        fn perform(&mut self, tool: Tool, args: Value, _: bool) -> Result<Value, Problem> {
            let text = (self.0)(Dispatch::Operation(tool, args))?;
            Ok(json!({"content":[{"type":"text","text":text}]}))
        }

        fn activity(
            &mut self,
            number: usize,
            step: &Step,
            outcome: Option<bool>,
        ) -> Result<(), Problem> {
            (self.0)(Dispatch::Activity(number, step, outcome)).map(|_| ())
        }
    }
    replay_with(flow, Connected(call), cancelled, None, secrets)
}

impl<Control: Driver> Runner<'_, Control> {
    fn share_frame(&mut self, force: bool) {
        while let Some(args) = self
            .watch
            .as_ref()
            .and_then(|watch| watch.frame_request(force))
        {
            let result = self.call(Tool::WatchFrame, args);
            match result
                .ok()
                .and_then(|result| self.watch.as_mut()?.frame(&result))
            {
                Some(FrameResult::Sent) => return,
                Some(FrameResult::RetrySmaller) => continue,
                None => {
                    self.watch = None;
                    diagnostic!("stopped live sharing because a device frame was unavailable");
                }
            }
        }
    }

    fn run_steps(&mut self, index: usize, flow: &Flow, case: &mut Case) {
        if self.launches.exposed.is_cancelled() {
            self.withhold();
        }
        self.share_frame(true);
        self.launches.defaults.clone_from(&flow.launch_defaults);
        let start = Instant::now();
        case.status = "passed";
        for (number, step) in flow.steps.iter().enumerate() {
            if self.launches.exposed.is_cancelled() {
                self.withhold();
                case.fail(Problem::environment(HUB_VARIABLES));
                break;
            }
            if let Err(problem) = self.driver.activity(number, step, None) {
                case.fail(problem);
                break;
            }
            if let Some(watch) = &mut self.watch {
                watch.begin(index, number, step);
            }
            let step_start = Instant::now();
            let mut evidence = Evidence::default();
            let outcome = flow::Runner {
                within: self.within,
                private: self.private,
                driver: self,
            }
            .perform(step, step.viewport.or(flow.viewport), &mut evidence);
            if outcome.is_err() && evidence.message.is_none() {
                evidence.message = if outcome
                    .as_ref()
                    .is_err_and(|problem| problem.message.ends_with(HUB_VARIABLES))
                {
                    Some(HUB_VARIABLES)
                } else {
                    self.driver.connection_loss()
                };
            }
            if outcome.is_err()
                && let Some(lines) = flow.expect_lines.get(number)
            {
                super::report::locate_failed_checks(&mut evidence, lines);
            }
            case.record(&step.name, step_start.elapsed(), outcome.is_ok(), evidence);
            if let Some(note) = self.launches.hub.take() {
                case.note_step(note);
            }
            if self.launches.exposed.is_cancelled() {
                self.withhold();
            }
            let reported = self.driver.activity(number, step, Some(outcome.is_ok()));
            if let Some(watch) = &mut self.watch {
                watch.finish(step, outcome.is_ok());
                if outcome
                    .as_ref()
                    .is_err_and(|problem| problem.kind != "product")
                {
                    self.watch = None;
                } else {
                    self.share_frame(true);
                }
            }
            if let Err(mut problem) = outcome.and(reported) {
                if !problem.suggestions.is_empty()
                    && let super::format::Action::Touch { args, .. } = &step.action
                    && flow.selector_sources.len() == flow.steps.len()
                    && let Some(source) = &flow.selector_sources[number]
                {
                    case.selector_path = Some(source.path(number));
                    for replacement in &mut problem.suggestions {
                        source.keep_options(replacement, args);
                    }
                }
                case.fail(problem);
                break;
            }
        }
        case.duration_ms = start.elapsed().as_millis();
    }

    /// Brings back a device that the flow left offline: at its end, after a failure and in a
    /// cancelled run.
    fn finish_network(&mut self, case: &mut Case) {
        let cancelled = self.cancelled.is_some_and(CancellationToken::is_cancelled);
        let hold_ended = cancelled || self.driver.connection_loss().is_some();
        if !std::mem::take(&mut self.offline) || (Control::HOLD_ENDS_OFFLINE && hold_ended) {
            return;
        }
        if let Err(problem) = self.driver.network(false) {
            // The first answer may say that the device was online all along, so ask again before
            // giving it up.
            self.stranded = self.driver.network(false).is_err();
            case.fail_after(problem);
        }
    }

    fn run_flow(
        &mut self,
        index: usize,
        flow: &Flow,
        case: &mut Case,
        options: Options<'_>,
        share: bool,
    ) -> Option<Value> {
        let first = self.attempt(index, flow, case, options.artifacts, share);
        for number in 1..=options.retries {
            if case.last_outcome() != "product"
                || self.stranded
                || self.launches.exposed.is_cancelled()
                || self.driver.connection_loss().is_some()
                || self.cancelled.is_some_and(CancellationToken::is_cancelled)
            {
                break;
            }
            let mut retry = Case::new(flow);
            retry.device.clone_from(&case.device);
            let folder = options.artifacts.join(format!("retry-{number}"));
            self.attempt(index, flow, &mut retry, &folder, false);
            case.add_retry(&retry);
        }
        first
    }

    fn attempt(
        &mut self,
        index: usize,
        flow: &Flow,
        case: &mut Case,
        artifacts: &Path,
        share: bool,
    ) -> Option<Value> {
        self.run_steps(index, flow, case);
        let capture = match &case.problem {
            Some(problem) => problem.kind == "product",
            None => share,
        };
        let screenshot = if capture && !self.private && !self.launches.exposed.is_cancelled() {
            match self.call(Tool::Screenshot, json!({"format":"png"})) {
                Ok(image) => Some(image),
                Err(_) => {
                    if self.driver.connection_loss().is_some() {
                        case.screenshot_missed = Some("connection-lost");
                        diagnostic!("Fleet connection lost before the screenshot was received.");
                    }
                    None
                }
            }
        } else {
            None
        };
        self.finish_network(case);
        case.complete_steps(flow);
        if case
            .problem
            .as_ref()
            .is_some_and(|failure| failure.kind == "product")
            && let Some(target) = &mut case.comparison
        {
            target.issue(|binding| self.driver.issue_receipt(binding));
        }
        if case.problem.is_some() {
            case.save_failure(artifacts, index, screenshot.as_ref());
        }
        screenshot
    }
}

impl<'a> Runner<'a> {
    fn devices(session: &mut Session) -> Result<Vec<sidebar::Row>, String> {
        session
            .require("list_devices")
            .map_err(|failure| failure.message)?;
        let result = session
            .call("list_devices", Default::default())
            .map_err(|failure| failure.message)?;
        if result["isError"] == true {
            return Err("could not list devices".into());
        }
        Ok(sidebar::parse(&render::texts(&result).join("\n")))
    }

    fn open(
        globals: &Globals,
        run: &Options<'a>,
        selected: usize,
        clearing: bool,
        network: bool,
        comparing: bool,
    ) -> Result<Vec<Self>, String> {
        let connect = globals.local.as_ref().ok_or("Fleet runs require a hub.")?;
        let mut session = connect(Mode::First).map_err(|failure| failure.message)?;
        let registrations = if comparing {
            Some(session.registrations().map_err(|failure| failure.message)?)
        } else {
            None
        };
        let devices = Self::devices(&mut session)?;
        let requested = if run.devices.is_empty() {
            vec![globals.device.as_deref()]
        } else {
            run.devices
                .iter()
                .map(|device| Some(device.as_str()))
                .collect()
        };
        let mut targets = Vec::new();
        for query in requested {
            let device = Self::select(&devices, query)?;
            if run.exact_devices
                && (query != Some(device.id.as_str())
                    || !matches!(device.kind.as_str(), "simulator" | "emulator"))
            {
                return Err("Choose the exact booted simulator or emulator IDs.".into());
            }
            if clearing
                && (query != Some(device.id.as_str())
                    || !matches!(device.kind.as_str(), "simulator" | "emulator"))
            {
                return Err(
                    "clear_state requires --device with an exact booted simulator or emulator ID"
                        .into(),
                );
            }
            if targets
                .iter()
                .any(|other: &sidebar::Row| other.id.to_lowercase() == device.id.to_lowercase())
            {
                return Err("each --device must select a different booted device".into());
            }
            targets.push(device);
        }
        let instance = session.instance().map(str::to_owned);
        if comparing && instance.is_none() {
            return Err("Update the local host to compare exact devices.".into());
        }
        let mut first = Some(session);
        targets
            .into_iter()
            .take(selected)
            .map(|device| {
                let mut session = match first.take() {
                    Some(session) => session,
                    None => connect(Mode::Additional).map_err(|failure| failure.message)?,
                };
                if (comparing || run.devices.len() > 1)
                    && (instance.as_deref() != session.instance()
                        || Self::select(&Self::devices(&mut session)?, Some(&device.id))? != device)
                {
                    return Err("Host or device changed before starting. No steps ran.".into());
                }
                if let Some(registrations) = &registrations {
                    let expected = registrations
                        .get(&device.id)
                        .ok_or("Cannot verify this device. No steps ran.")?;
                    session
                        .pin(&device.id, expected)
                        .map_err(|error| error.message)?;
                }
                if clearing {
                    session
                        .require(Tool::ClearAppData.name())
                        .map_err(|failure| failure.message)?;
                }
                let mut driver = Local {
                    session,
                    device,
                    again: None,
                    cut: false,
                };
                if network {
                    driver.check_network()?;
                }
                Ok(Self {
                    watch: None,
                    driver,
                    within: run.within,
                    private: run.private,
                    typing: run.typing,
                    cancelled: run.stop,
                    secrets: run.secrets,
                    launches: Launches::default(),
                    offline: false,
                    stranded: false,
                })
            })
            .collect()
    }

    fn select(devices: &[sidebar::Row], query: Option<&str>) -> Result<sidebar::Row, String> {
        let requested = query.map(|query| query.trim().to_lowercase());
        if let Some(query) = &requested
            && (query.is_empty()
                || devices
                    .iter()
                    .filter(|device| device.id.to_lowercase() == *query)
                    .count()
                    > 1)
        {
            return Err("Use a nonempty, unique device ID.".into());
        }
        let by_id = requested.as_ref().and_then(|query| {
            devices
                .iter()
                .find(|device| device.id.to_lowercase() == *query)
        });
        let mut matches = devices.iter().filter(|device| {
            device.is_booted()
                && match by_id {
                    Some(found) => device.id == found.id,
                    None => requested
                        .as_ref()
                        .is_none_or(|query| device.name.to_lowercase() == *query),
                }
        });
        let device = matches
            .next()
            .ok_or("no matching booted device; check `tether devices`")?;
        if matches.next().is_some() {
            return Err("multiple booted devices match; pass --device with an id".into());
        }
        Ok(device.clone())
    }
}

impl Local {
    /// Whether the emulator is in airplane mode, and whether that takes it off the network.
    /// Nothing where Tether cannot tell or cannot set it.
    fn airplane_mode(&mut self) -> Option<(bool, bool)> {
        let result = (self)
            .perform(Tool::GetDeviceSettings, json!({"format":"json"}), true)
            .ok()?;
        let state: Value = serde_json::from_str(&render::texts(&result).join("\n")).ok()?;
        let setting = &state["settings"]["airplane_mode"];
        let on = match setting["value"].as_str() {
            Some("on") => true,
            Some("off") => false,
            _ => return None,
        };
        let wifi = state["wifiOnInAirplaneMode"].as_bool()?;
        (setting["supported"] == true).then_some((on, on && !wifi))
    }

    /// Refuses a device that cannot be taken offline and back with proof, before any step.
    fn check_network(&mut self) -> Result<(), String> {
        for tool in [Tool::GetDeviceSettings, Tool::SetDeviceSetting] {
            self.session
                .require(tool.name())
                .map_err(|failure| failure.message)?;
        }
        let ready = self.device.kind == "emulator"
            && self.device.is_booted()
            && self.airplane_mode() == Some((false, false));
        ready.then_some(()).ok_or_else(|| LOCAL_NETWORK.into())
    }

    fn set_network(&mut self, offline: bool) -> Result<(), Problem> {
        let failure = if offline {
            LOCAL_NOT_OFFLINE
        } else {
            LOCAL_NOT_ONLINE
        };
        let setting = json!({"setting":"airplane_mode","value":offline});
        self.perform(Tool::SetDeviceSetting, setting, false)?;
        for _ in 0..NETWORK_READS {
            if self.airplane_mode() == Some((offline, offline)) {
                return Ok(());
            }
            std::thread::sleep(NETWORK_PAUSE);
        }
        Err(Problem::environment(failure))
    }
}

impl Driver for Local {
    fn issue_receipt(&mut self, binding: &str) -> Option<String> {
        self.session.receipt(binding, None)
    }

    const CAN_BATCH: bool = true;
    const HOLD_ENDS_OFFLINE: bool = false;

    fn network(&mut self, offline: bool) -> Result<(), Problem> {
        let mut before = self.airplane_mode();
        if before.is_none()
            && !offline
            && let Some(session) = (self.again.as_ref()).and_then(|again| again(Mode::Replay).ok())
        {
            self.session = session;
            before = self.airplane_mode();
        }
        let ours = std::mem::take(&mut self.cut);
        self.set_network(offline)?;
        // Read before the change: someone may have ended airplane mode in the middle of the flow.
        if ours && before != Some((true, true)) {
            return Err(Problem::environment(LOCAL_INTERRUPTED));
        }
        self.cut = offline;
        Ok(())
    }

    fn takes_launch_environment(&self) -> bool {
        !self.device.platform.eq_ignore_ascii_case("android")
    }

    fn perform(&mut self, tool: Tool, mut args: Value, private: bool) -> Result<Value, Problem> {
        let name = tool.name();
        self.session
            .require(name)
            .map_err(|failure| Problem::environment(failure.message))?;
        args["device"] = json!(self.device.id);
        let reference = args["ref"].as_str().map(str::to_owned);
        let details = |message: &str| {
            if private || tool == Tool::TypeText {
                format!("{name} failed; device details withheld for private input")
            } else {
                format!("{name}: {message}")
            }
        };
        let result = self
            .session
            .call(name, std::mem::take(args.as_object_mut().unwrap()))
            .map_err(|failure| Problem::environment(details(&failure.message)))?;
        if result["isError"] == true {
            let text = render::texts(&result).join("\n");
            if let Some(reason) = flow::paste_warning(name, &text) {
                return Err(Problem::environment(reason));
            }
            if let Some(reason) = reach::target_refusal(&text, reference.as_deref()) {
                return Err(Problem::before_touch(reason));
            }
            if tool == Tool::WaitFor
                && text.starts_with("Timed out after ")
                && text.contains("waiting for the element")
            {
                return Err(Problem::product("wait_for did not reach its condition"));
            }
            if text.starts_with("stale_ref:") || text.starts_with("offscreen:") {
                return Err(Problem::product(
                    "the element changed or moved out of reach before the touch",
                ));
            }
            return Err(Problem::environment(details(&text)));
        }
        if !result["content"].is_array() {
            return Err(Problem::environment(format!("invalid {name} response")));
        }
        Ok(result)
    }
}

impl<Control: Driver> Runner<'_, Control> {
    fn call(&mut self, tool: Tool, args: Value) -> Result<Value, Problem> {
        if self.cancelled.is_some_and(CancellationToken::is_cancelled) {
            return Err(Problem::environment("Replay cancelled."));
        }
        let mut args = args;
        if tool == Tool::TypeText
            && let Some(typing) = self.typing
        {
            args["typing"] = json!(typing);
        }
        if tool == Tool::LaunchApp
            && let Some(defaults) = &self.launches.defaults
        {
            let left_out = defaults.merge(&mut args, self.driver.takes_launch_environment());
            if !left_out.is_empty()
                && let Some(app) = args["bundle_id"].as_str()
                && !self.launches.noted.iter().any(|noted| noted == app)
            {
                diagnostic!(
                    "{app}: the launch defaults set {} for an iOS simulator only; this device \
                     got the arguments without them",
                    left_out.join(", ")
                );
                self.launches.noted.push(app.to_owned());
            }
        }
        let result = self.driver.perform(tool, args, self.private);
        if tool == Tool::LaunchApp {
            // The names a hub added from its own launch defaults belong in the run's record.
            self.launches.hub = match &result {
                Ok(result) => render::texts(result)
                    .iter()
                    .find_map(|text| launch_defaults::note_in(text))
                    .map(str::to_owned),
                Err(_) => self.driver.refused_launch_note(),
            };
            let variables =
                (self.launches.hub.as_deref()).is_some_and(launch_defaults::names_variables);
            if variables && !self.private {
                self.withhold();
                return Err(Problem::environment(match result {
                    Ok(_) => HUB_VARIABLES.to_owned(),
                    Err(problem) => format!("{} {HUB_VARIABLES}", problem.message),
                }));
            }
        }
        result
    }

    /// Ends what the run shares, on this device now and on the others before their next step.
    fn withhold(&mut self) {
        self.launches.exposed.cancel();
        self.private = true;
        self.watch = None;
        self.driver.withhold();
    }
}

impl<Control: Driver> flow::Driver for Runner<'_, Control> {
    const CAN_BATCH: bool = Control::CAN_BATCH;
    fn send(&mut self, tool: Tool, args: Value) -> Result<String, Problem> {
        let result = self.call(tool, args)?;
        Ok(render::texts(&result).join("\n"))
    }
    fn cancelled(&self) -> bool {
        self.cancelled.is_some_and(CancellationToken::is_cancelled)
    }
    fn network(&mut self, offline: bool) -> Result<(), Problem> {
        // An answer that says no may still come from a device that is offline.
        self.offline |= offline;
        self.driver.network(offline)?;
        self.offline = offline;
        Ok(())
    }
    fn secret(&self, name: &str) -> Option<&str> {
        self.secrets.get(name).map(String::as_str)
    }
    fn before_read(&mut self) {
        self.share_frame(false);
    }
    fn touched(&mut self, snapshot: &Snapshot, point: &Value) {
        if let Some(watch) = &mut self.watch {
            watch.touch(snapshot, point);
        }
    }
    fn scrolled(&mut self, args: &Value) {
        if let Some(watch) = &mut self.watch {
            watch.scroll(args);
        }
    }
}
