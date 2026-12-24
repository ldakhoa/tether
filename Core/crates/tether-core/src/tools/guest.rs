//! What a fleet hold may do inside its own simulator or emulator, beyond the taps and app starts
//! every pinned connection has, and the question a person answers before commands run in an
//! emulator's shell.

use std::time::Duration;

use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use super::call::ToolCall;
use super::catalog::Tool;
use super::settings::SettingsCall;
use super::{ToolFailure, ToolOutput, ToolSession};
use crate::device::with_cancellation;

/// The action a hold's shell commands are asked, recorded and allowed (`--allow run_in_guest`)
/// as. It is no tool of the catalogue: only a fleet hold can ask for it.
pub const RUN_IN_GUEST: &str = "run_in_guest";

/// Whether a session made with [`super::ToolSession::with_guest_steps`] may run the call. The
/// fleet circuit checks the arguments first, and records what has to be put back.
pub(super) fn is_step(tool: Tool, call: &ToolCall) -> bool {
    match tool {
        // Folding is a request of its own.
        Tool::SetDeviceSetting => matches!(call, ToolCall::Settings(SettingsCall::Set(_))),
        Tool::ListApps
        | Tool::GetForegroundApp
        | Tool::UninstallApp
        | Tool::SetAppPermission
        | Tool::ListAppPermissions
        | Tool::GetUserDefaults
        | Tool::SetUserDefault
        | Tool::DeleteUserDefault
        | Tool::GetDeviceSettings
        | Tool::SetDeviceLanguage
        | Tool::SetTimeZone
        | Tool::SetLocation
        | Tool::ClearLocation
        | Tool::PlayRoute
        | Tool::SetStatusBar
        | Tool::ClearStatusBar
        | Tool::ResetKeychain
        | Tool::SimulateMemoryWarning
        | Tool::SimulateBiometric
        | Tool::SendPushNotification
        | Tool::IncomingCall
        | Tool::IncomingSms
        | Tool::ListCrashReports
        | Tool::ReadCrashReport
        | Tool::ReadLogs => true,
        _ => false,
    }
}

/// Runs one changing step on `session`, made for this call alone, and stays with it to its end.
/// `cancel` withdraws the question while a person at the Mac is still asked, for at most `limit`.
/// Once the step went to the device it is never given up: whoever puts the device back has to
/// know that nothing of the step still arrives there.
pub async fn run_to_its_end(
    session: ToolSession,
    limit: Duration,
    tool: &str,
    arguments: &Map<String, Value>,
    cancel: CancellationToken,
) -> Result<ToolOutput, ToolFailure> {
    let session = session.asks_within(limit);
    let stop = CancellationToken::new();
    let mut call = std::pin::pin!(with_cancellation(
        stop.clone(),
        session.call(tool, arguments)
    ));
    tokio::select! {
        biased;
        result = &mut call => return result,
        () = session.reaches_device() => {}
        // Both look at the same task, so the call cannot reach the device in between.
        () = cancel.cancelled() => stop.cancel(),
    }
    call.await
}

#[cfg(test)]
mod tests;
