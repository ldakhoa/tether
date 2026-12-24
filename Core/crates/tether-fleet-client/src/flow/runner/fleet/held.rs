//! One device held for work that decides its next step from what the last one did. It is booked,
//! checked and given its build the way `run_fleet` does it for a flow file.
use std::pin::pin;

use super::external::fault;
use super::*;
use crate::flow::Bindings;
use crate::problem::Problem as Refused;
use tether_hub_link::refusal::Code;

/// How often a held device is read while nothing else is asked of it. A Mac may end an idle hold
/// after 30 seconds.
const KEEP: Duration = Duration::from_secs(12);

const NO_DEVICE: &str = "No available fleet device remained for this work.";

pub(in crate::flow) struct Held<'a> {
    runner: Runner<'a, Device>,
}

pub(in crate::flow) enum Waited<Output> {
    Ready(Output),
    /// The deadline passed first.
    Late,
    /// The person interrupted the command.
    Stopped,
    /// The connection to the device ended.
    Lost,
}

/// A sentence as a refusal with its code. One without a code of its own is a failure of the work
/// here, not wrong usage.
pub(in crate::flow) fn refused(message: &str) -> Refused {
    let problem = fault(message);
    if problem.is(Code::ActionFailed) {
        problem.with_exit(exit::FAILED)
    } else {
        problem
    }
}

/// Books one device, runs `work` on it and releases it. The second part of the result is whether
/// the Mac confirmed the release. Dropping the device, on a panic too, releases it as well.
pub(in crate::flow) fn with_device<Output>(
    fleet: &Fleet,
    within: Duration,
    typing: Option<&'static str>,
    secrets: &Bindings,
    clean: bool,
    work: impl FnOnce(&mut Held<'_>) -> Output,
) -> Result<(Output, bool), Refused> {
    let queued_at = fleet.queue_seconds.map(|_| Instant::now());
    let mut devices = if queued_at.is_some() {
        discover(fleet, 1, queued_at).map_err(|message| refused(&message))?
    } else {
        fleet.devices(1)?
    };
    if devices.is_empty() {
        return Err(Refused::new(Code::DeviceBusy, NO_DEVICE));
    }
    let assigned = devices.iter().map(|device| device.row.id.clone()).collect();
    if fleet.queue_seconds.is_some() {
        group_queued(&mut devices, 1);
    }
    let alternates = Alternates {
        release_unconfirmed: Arc::default(),
        queued_at,
        assigned: Mutex::new(assigned),
        initial: Mutex::new(devices.split_off(1).into()),
    };
    let mut selection = devices.remove(0);
    let drained = CancellationToken::new();
    let mut device = Device::hold(
        fleet,
        &mut selection,
        Some(&alternates),
        "Device",
        &drained,
        |_| Ok(()),
        || {},
    )
    .map_err(refused)?
    .ok_or_else(|| Refused::new(Code::DeviceBusy, NO_DEVICE))?;
    device.prepare(fleet, &drained).map_err(refused)?;
    device.takes_environment = !selection.row.platform.eq_ignore_ascii_case("android");
    if selection.row.is_emulator() || clean {
        replay::prepare_device(
            &fleet.stop,
            &mut |request| match device.exchange(&request)? {
                Reply::Done { text } => Ok(text),
                _ => Err(replay::NETWORK_FAILURE),
            },
            clean,
        )
        .map_err(refused)?;
    }
    let mut held = Held {
        runner: Runner {
            driver: device,
            watch: None,
            within,
            private: true,
            typing,
            cancelled: Some(&fleet.stop),
            secrets,
            launches: Launches::default(),
            offline: false,
            stranded: false,
        },
    };
    let output = work(&mut held);
    let released = !held.lost() && held.runner.driver.release().is_ok();
    Ok((output, released))
}

impl Held<'_> {
    pub fn run(&mut self, flow: &Flow) -> Case {
        let mut case = Case::new(flow);
        self.runner.run_steps(0, flow, &mut case);
        self.runner.finish_network(&mut case);
        case
    }

    /// The elements on the screen, as `query_ui_tree` gives them.
    pub fn screen(&mut self) -> Option<String> {
        match self
            .runner
            .driver
            .exchange(&request("query_ui_tree", json!({})))
        {
            Ok(Reply::Done { text }) => Some(text),
            _ => None,
        }
    }

    pub fn lost(&self) -> bool {
        self.runner.driver.connection.is_none()
    }

    /// Waits for `future` on the device's own runtime and keeps the hold alive meanwhile.
    pub fn wait<Output>(
        &mut self,
        deadline: std::time::Instant,
        future: impl Future<Output = Output>,
    ) -> Waited<Output> {
        let deadline = Instant::from_std(deadline);
        let mut future = pin!(future);
        loop {
            let device = &self.runner.driver;
            let waited = device.runtime.block_on(async {
                tokio::select! {
                    biased;
                    _ = device.stop.cancelled() => Some(Waited::Stopped),
                    output = &mut future => Some(Waited::Ready(output)),
                    _ = sleep_until(deadline) => Some(Waited::Late),
                    _ = tokio::time::sleep(KEEP) => None,
                }
            });
            if let Some(waited) = waited {
                return waited;
            }
            // Any answer keeps the hold, also one that says the screen cannot be read now.
            self.screen();
            if self.runner.driver.stop.is_cancelled() {
                return Waited::Stopped;
            }
            if self.lost() {
                return Waited::Lost;
            }
        }
    }
}
