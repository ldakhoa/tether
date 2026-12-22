use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tether_core::tools::{Tool, reach};
use tokio_util::sync::CancellationToken;

use crate::{
    Globals, devices as sidebar, render,
    session::{Mode, Session},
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
pub use fleet::external;
pub(super) use fleet::run_fleet;
pub(super) use fleet::supervise_at_interval;
pub(super) use fleet::{Held, Waited, refused_as, with_device};

#[cfg(test)]
mod motion_tests;
#[cfg(test)]
#[path = "runner/search/tests.rs"]
mod search_tests;

struct Local {
    session: Session,
    device: sidebar::Row,
}

trait Driver {
    const CAN_BATCH: bool;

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
    let runners = match Runner::open(globals, &options, selected, clearing) {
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
    let mut slot = 0;
    for (index, (flow, case)) in flows.iter().zip(cases).enumerate() {
        queues[slot].1.push((index, flow, case));
        if !flow.skip {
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
                    if flow.skip {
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
    connect: &crate::session::Connector,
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
        Ok(replay_with(
            flow,
            Local { session, device },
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
    };
    let mut case = Case::new(flow);
    runner.run_steps(0, flow, &mut case);
    case
}

pub(super) enum Dispatch<'step> {
    Operation(Tool, Value),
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
            if let Err(problem) = outcome.and(reported) {
                if !problem.suggestions.is_empty()
                    && let super::format::Action::Touch { nested, .. } = &step.action
                {
                    let target = if *nested { "/target" } else { "" };
                    case.selector_path = Some(format!("/steps/{number}/{}{target}", step.name));
                }
                case.fail(problem);
                break;
            }
        }
        case.duration_ms = start.elapsed().as_millis();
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
    ) -> Result<Vec<Self>, String> {
        let connect = globals.local.as_ref().ok_or("Fleet runs require a hub.")?;
        let mut session = connect(Mode::First).map_err(|failure| failure.message)?;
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
        let mut first = Some(session);
        targets
            .into_iter()
            .take(selected)
            .map(|device| {
                let session = match first.take() {
                    Some(session) => session,
                    None => connect(Mode::Additional).map_err(|failure| failure.message)?,
                };
                if clearing {
                    session
                        .require(Tool::ClearAppData.name())
                        .map_err(|failure| failure.message)?;
                }
                Ok(Self {
                    watch: None,
                    driver: Local { session, device },
                    within: run.within,
                    private: run.private,
                    typing: run.typing,
                    cancelled: None,
                    secrets: run.secrets,
                    launches: Launches::default(),
                })
            })
            .collect()
    }

    fn select(devices: &[sidebar::Row], query: Option<&str>) -> Result<sidebar::Row, String> {
        let requested = query.map(|query| query.trim().to_lowercase());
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

impl Driver for Local {
    const CAN_BATCH: bool = true;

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
