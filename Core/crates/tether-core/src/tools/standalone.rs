//! The tools that need Tether.app. Every other tool works on the standalone host too
//! (`tether-daemon`, which `tether serve` runs). That host has no window, none of the app's
//! settings, no one watching to hand over to and no network recorder.
//!
//! A new tool works there, or is listed here with the reason. `tests/standalone.rs` holds this
//! list to what a server without those parts refuses, and `Packages/TetherDaemon` to what the
//! daemon really offers.

use super::Tool;

/// How the standalone host turns a tool down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// `tools/list` leaves it out.
    NotListed,
    /// It is listed, and a call to it says why it cannot work.
    WhenCalled,
}

const WINDOW: &str = "It changes what Tether's window shows.";
const NETWORK: &str = "The standalone host does not record network traffic.";
const APP: &str = "It reads or changes Tether.app itself.";

pub const NOT_STANDALONE: &[(Tool, Refusal, &str)] = &[
    (Tool::SelectDevice, Refusal::NotListed, WINDOW),
    (Tool::StartMirroring, Refusal::NotListed, WINDOW),
    (Tool::StopMirroring, Refusal::NotListed, WINDOW),
    (Tool::ReconnectMirroring, Refusal::NotListed, WINDOW),
    (Tool::RemoveDeviceFromList, Refusal::NotListed, WINDOW),
    (
        Tool::UnpairDevice,
        Refusal::NotListed,
        "It needs the person's answer in Tether's window every time.",
    ),
    (
        Tool::OpenWebInspector,
        Refusal::WhenCalled,
        "It opens a Web Inspector window for the person.",
    ),
    (
        Tool::RequestUser,
        Refusal::WhenCalled,
        "No one is watching to hand over to.",
    ),
    (Tool::GetTetherSettings, Refusal::NotListed, APP),
    (Tool::SetTetherSetting, Refusal::NotListed, APP),
    (Tool::ExportDiagnostics, Refusal::NotListed, APP),
    (Tool::NetworkStart, Refusal::NotListed, NETWORK),
    (Tool::NetworkStop, Refusal::NotListed, NETWORK),
    (Tool::NetworkStatus, Refusal::NotListed, NETWORK),
    (Tool::NetworkRequests, Refusal::NotListed, NETWORK),
    (Tool::NetworkRequest, Refusal::NotListed, NETWORK),
    (Tool::NetworkClear, Refusal::NotListed, NETWORK),
    (Tool::NetworkExportHar, Refusal::NotListed, NETWORK),
    (Tool::NetworkSetConditions, Refusal::NotListed, NETWORK),
];
