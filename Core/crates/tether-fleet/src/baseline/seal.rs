//! Sealing the device of a private state folder as a version. A person's `baseline save` and the
//! supervisor, for somebody who holds a device through the hub, both end here.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tether_fleet_client::worker::image::{self, Facts, Step};
use tether_fleet_client::worker::installed::Installed;
use tether_fleet_client::worker::save::reason;
use tether_fleet_client::worker::{Baseline, EXISTS, Platform, report};

use crate::workers::recover::{self, EMULATORS, Guest, Guests, SIMULATORS, Storage};

/// How a guest is looked at and ended before its files are sealed. Tests replace it.
pub trait Machine: Guests {
    /// True when the simulator in this private set is anything but shut down.
    fn simulator_runs(&self, set: &Path, udid: &str) -> Result<bool, String>;
    fn shut_down_simulator(&self, set: &Path, udid: &str) -> Result<(), String>;
    /// The build of the baseline's runtime or system image, as installed now.
    fn build_of(&self, baseline: &Baseline) -> Option<String>;
    /// Only a private preparation requires proof of the Android disk and its package revision.
    fn prepared_android_build(&self, _: &Baseline) -> Option<String> {
        None
    }
}

impl Machine for recover::System {
    fn simulator_runs(&self, set: &Path, udid: &str) -> Result<bool, String> {
        let unknown = || "macOS did not say whether the simulator is shut down.".to_owned();
        let (done, text) = crate::probe::read(
            crate::probe::command("/usr/bin/xcrun")
                .args(["simctl", "--set"])
                .arg(set)
                .args(["list", "-j", "devices"]),
            Duration::from_secs(60),
            1 << 20,
        )
        .ok_or_else(unknown)?;
        let list = serde_json::from_str::<Value>(&text).map_err(|_| unknown())?;
        let state = list["devices"]
            .as_object()
            .into_iter()
            .flat_map(|runtimes| runtimes.values())
            .filter_map(Value::as_array)
            .flatten()
            .find(|device| {
                device["udid"]
                    .as_str()
                    .is_some_and(|id| id.eq_ignore_ascii_case(udid))
            })
            .and_then(|device| device["state"].as_str());
        match state {
            Some(state) if done => Ok(state != "Shutdown"),
            _ => Err(unknown()),
        }
    }

    fn shut_down_simulator(&self, set: &Path, udid: &str) -> Result<(), String> {
        let done = crate::probe::read(
            crate::probe::command("/usr/bin/xcrun")
                .args(["simctl", "--set"])
                .arg(set)
                .args(["shutdown", udid]),
            Duration::from_secs(120),
            1 << 16,
        );
        match done {
            Some((true, _)) => Ok(()),
            _ => Err("macOS did not shut the simulator down.".into()),
        }
    }

    fn build_of(&self, baseline: &Baseline) -> Option<String> {
        Installed::read(report::android_sdk()).build_of(baseline)
    }

    fn prepared_android_build(&self, baseline: &Baseline) -> Option<String> {
        Installed::from_parts(None, report::android_sdk()).preparation_build(baseline)
    }
}

/// Why a device was not sealed: the word for a program and the sentence for a person.
#[derive(Debug, PartialEq, Eq)]
pub struct Refused {
    pub code: &'static str,
    pub sentence: String,
}

fn refused(code: &'static str, sentence: impl Into<String>) -> Refused {
    let sentence = sentence.into();
    Refused { code, sentence }
}

/// The device whose worker or preparation ended without deleting it.
pub struct Stopped<'a> {
    /// The state folder it is in.
    pub state: &'a Path,
    pub storage: &'a Storage,
    /// The installed build recorded at preparation, when known.
    pub expected_build: Option<&'a str>,
    /// The process that ran it said that an emulator was shut down in order.
    pub whole: bool,
    /// What that process said about the guest becoming quiet.
    pub quiet: bool,
}

/// The folder of a device in a state folder.
pub fn device_files(state: &Path, platform: Platform, device: &str) -> PathBuf {
    match platform {
        Platform::Ios => state.join(SIMULATORS).join(device),
        Platform::Android => state.join(EMULATORS).join(format!("{device}.avd")),
    }
}

/// Makes sure that the device is off and seals its files as the version `id`, of the same kind as
/// `like`. After an error there is no such version, and the device is as it was.
pub fn seal(
    pool: &Path,
    id: &str,
    like: &Baseline,
    stopped: &Stopped<'_>,
    machine: &dyn Machine,
    step: &mut dyn FnMut(Step) -> Result<(), &'static str>,
) -> Result<Baseline, Refused> {
    let not_shut_down = |sentence: String| refused(reason::NOT_SHUT_DOWN, sentence);
    let device = match (&stopped.storage.guest, like.platform()) {
        (Guest::Simulator(udid), Platform::Ios) => {
            let set = stopped.state.join(SIMULATORS);
            if machine.simulator_runs(&set, udid).map_err(not_shut_down)? {
                // Its process was killed. A shutdown now is as complete as any other.
                machine
                    .shut_down_simulator(&set, udid)
                    .map_err(not_shut_down)?;
                if machine.simulator_runs(&set, udid).map_err(not_shut_down)? {
                    return Err(not_shut_down("The simulator did not shut down.".into()));
                }
            }
            udid
        }
        (
            Guest::Emulator {
                name,
                ini: true,
                avd: true,
                pid: None,
            },
            Platform::Android,
        ) => {
            // An emulator that was not told to write its disks may have lost the last of it.
            if !stopped.whole {
                return Err(not_shut_down("The emulator ended without shutting down in order, so its files may not be complete. Discard this preparation and start again.".into()));
            }
            name
        }
        (Guest::Emulator { pid: Some(_), .. }, _) => {
            return Err(not_shut_down("The emulator still runs.".into()));
        }
        _ => {
            return Err(refused(
                reason::MISMATCH,
                "The preparation no longer has its device. Discard it and start again.",
            ));
        }
    };
    let build = machine.build_of(like).ok_or_else(|| {
        refused(
            reason::RUNTIME_GONE,
            "The runtime or system image of this device is not installed any more.",
        )
    })?;
    const CHANGED: &str = "The installed runtime or system image changed. Prepare a new device.";
    if stopped
        .expected_build
        .is_some_and(|expected| expected != build)
        || like.image().is_some_and(|source| source.build != build)
    {
        return Err(refused(reason::RUNTIME_GONE, CHANGED));
    }
    let facts = Facts {
        source: device.clone(),
        build: build.clone(),
        // Workers and preparations start the full set of services.
        tier: None,
        quiet: stopped.quiet,
        tether: env!("CARGO_PKG_VERSION").to_owned(),
    };
    let files = device_files(stopped.state, like.platform(), device);
    // Copying a guest can take minutes. Ask simctl again after writing the copy, before
    // taking the pool's publication lock. Older preparations have only the save-time build.
    let mut checked = |stage| {
        step(stage)?;
        if stage == Step::Written
            && like.platform() == Platform::Ios
            && machine.build_of(like).as_ref() != Some(&build)
        {
            return Err(CHANGED);
        }
        Ok(())
    };
    image::seal_with(pool, id, like, &files, facts, true, &mut checked).map_err(|sentence| {
        let code = match sentence {
            CHANGED => reason::RUNTIME_GONE,
            EXISTS => reason::NAME_TAKEN,
            image::NO_ROOM => reason::NO_ROOM,
            _ => reason::NOT_SEALED,
        };
        refused(code, sentence)
    })
}
