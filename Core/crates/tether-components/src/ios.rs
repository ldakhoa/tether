//! iOS runtimes as CoreSimulator lists them.

use std::path::Path;

use serde_json::Value;

use crate::places::Places;
use crate::run::{Patience, query};
use crate::wire::{Devices, Row, RowState};
use crate::{Component, Platform, Reason, Refusal, Tools};

const LIST_LIMIT: usize = 8 << 20;
/// Runtimes and simulator sets looked at; a Mac has a handful.
const MANY: usize = 200;

/// The identifier CoreSimulator gave a runtime's disk image: a UUID, so never an option or path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ImageId(String);

impl ImageId {
    pub fn parse(text: &str) -> Option<Self> {
        let uuid = text.len() == 36
            && text.bytes().enumerate().all(|(at, byte)| {
                if matches!(at, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            });
        uuid.then(|| Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub(crate) struct Runtime {
    pub id: ImageId,
    pub identity: String,
    pub component: Option<Component>,
    pub deletable: bool,
    pub row: Row,
}

fn listed(tools: &Tools, patience: &Patience<'_>) -> Option<Value> {
    serde_json::from_slice(&query(tools.ios_runtimes(), LIST_LIMIT, patience)?).ok()
}

/// Every iOS runtime, with the devices that use it. A set of simulators that cannot be read
/// makes the whole answer fail: a removal must not guess.
pub(crate) fn runtimes(
    tools: &Tools,
    places: &Places,
    patience: &Patience<'_>,
) -> Result<Vec<Runtime>, Refusal> {
    let list = listed(tools, patience).ok_or(Reason::ToolsMissing)?;
    let list = list.as_object().ok_or(Reason::ToolsMissing)?;
    let mut found = Vec::new();
    let mut runs_from = Vec::new();
    for (key, runtime) in list.iter().take(MANY) {
        let text = |name: &str| runtime[name].as_str().unwrap_or_default();
        if text("platformIdentifier") != "com.apple.platform.iphonesimulator" {
            continue;
        }
        let (Some(id), version) = (ImageId::parse(key), text("version")) else {
            continue;
        };
        let build = text("build");
        runs_from.push((
            text("runtimeIdentifier").to_owned(),
            [text("mountPath"), text("runtimeBundlePath")]
                .into_iter()
                .find(|path| path.len() > 1)
                .map(|path| format!("{}/", path.trim_end_matches('/'))),
        ));
        found.push(Runtime {
            identity: format!("{}:{build}", id.as_str()),
            id,
            component: Component::parse(Platform::Ios, version, None).ok(),
            deletable: runtime["deletable"] != false,
            row: Row {
                platform: Platform::Ios,
                version: version.to_owned(),
                build: Some(build.to_owned()).filter(|build| !build.is_empty()),
                tag: None,
                abi: None,
                size_bytes: runtime["sizeBytes"].as_u64().unwrap_or(0),
                state: if text("state") == "Ready" {
                    RowState::Installed
                } else {
                    RowState::Incomplete
                },
                installed_at: None,
                for_booking: false,
                devices: Devices::default(),
            }
            .checked(),
        });
    }
    if found.is_empty() {
        return Ok(found);
    }
    let own: Vec<&Path> = places
        .simulator_sets
        .iter()
        .map(|set| set.as_path())
        .filter(|set| has_devices(set))
        .collect();
    let others = std::iter::once(None).chain(
        tools
            .simulator_sets
            .iter()
            .map(|set| set.as_path())
            .filter(|set| set.is_dir())
            .map(Some),
    );
    for (set, tether) in others
        .map(|set| (set, false))
        .chain(own.into_iter().map(|set| (Some(set), true)))
        .take(MANY)
    {
        let devices: Value = query(tools.ios_devices(set), LIST_LIMIT, patience)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or(Reason::ToolsMissing)?;
        for (runtime, (identifier, _)) in found.iter_mut().zip(&runs_from) {
            let count = devices["devices"][identifier.as_str()]
                .as_array()
                .map_or(0, Vec::len);
            let count = u32::try_from(count).unwrap_or(u32::MAX);
            let devices = &mut runtime.row.devices;
            let side = if tether {
                &mut devices.tether
            } else {
                &mut devices.others
            };
            *side = side.saturating_add(count);
        }
    }
    // A simulator that runs in a set nobody noted, or for another account, runs its programs
    // from the runtime.
    let programs = query(tools.processes(), LIST_LIMIT, patience).ok_or(Reason::ToolsMissing)?;
    let programs = String::from_utf8_lossy(&programs);
    for (runtime, (_, folder)) in found.iter_mut().zip(&runs_from) {
        let Some(folder) = folder else { continue };
        let running = programs
            .lines()
            .filter(|line| line.starts_with(folder.as_str()) && line.ends_with("/launchd_sim"))
            .count();
        let running = u32::try_from(running).unwrap_or(u32::MAX);
        let devices = &mut runtime.row.devices;
        let known = devices.tether.saturating_add(devices.others);
        devices.others += running.saturating_sub(known);
    }
    Ok(found)
}

/// Whether a set of Tether's own holds any simulator. An empty one is not shown to simctl, which
/// would write files into it.
fn has_devices(set: &Path) -> bool {
    std::fs::read_dir(set).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(ImageId::parse)
                .is_some()
        })
    })
}
