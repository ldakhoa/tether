//! Whether a person used a device after an agent last looked at it.
//!
//! A tap at `x` and `y` names a place, not an element, so nothing about it can be checked against
//! the live screen. When a person and an agent share a device, the person can open another page
//! between the agent's look and its tap, and the tap would land on whatever is there now. Input a
//! person sends is counted, a look remembers the count, and a tap by coordinates is refused once
//! the two differ. Refs and selectors find their element again and need none of this.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use super::Tool;
use super::call::{ParsedCall, ToolCall};
use super::webview::WebCall;
use crate::device::DeviceSession;

/// A number for each device, by its id.
#[derive(Default)]
struct Counts(Mutex<HashMap<String, u64>>);

impl Counts {
    fn locked(&self) -> MutexGuard<'_, HashMap<String, u64>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn get(&self, device_id: &str) -> Option<u64> {
        self.locked().get(device_id).copied()
    }
}

/// The input count each device had when an agent last read its screen.
#[derive(Default)]
pub(super) struct Looks(Counts);

impl Looks {
    pub(super) fn at(&self, device_id: &str) -> Option<u64> {
        self.0.get(device_id)
    }

    pub(super) fn note(&self, device_id: &str, count: u64) {
        self.0.locked().insert(device_id.to_owned(), count);
    }
}

/// What people did on each device, as far as this host knows.
#[derive(Default)]
pub(crate) struct PersonInput {
    /// Tools a person ran themselves, from a paired browser. Their touches and keys never pass
    /// through the core: the session counts those.
    tools: Counts,
    /// The last look any agent took. It stands in for a connection that has taken none, such as
    /// a `tether tap` after a `tether screenshot`, each its own connection.
    pub(super) looks: Looks,
}

impl PersonInput {
    /// A person's own call is about to reach the device.
    pub(super) fn note_tool(&self, tool: Tool, device_id: &str) {
        if changes_screen(tool) {
            *self.tools.locked().entry(device_id.to_owned()).or_default() += 1;
        }
    }

    /// Everything a person did on the session's device so far.
    pub(super) fn count(&self, session: &dyn DeviceSession) -> u64 {
        let tools = self.tools.get(&session.device().id).unwrap_or_default();
        session.person_input_count().saturating_add(tools)
    }
}

/// Whether a person's own use of the tool can put something else under a finger.
fn changes_screen(tool: Tool) -> bool {
    matches!(
        tool,
        Tool::Tap
            | Tool::DoubleTap
            | Tool::LongPress
            | Tool::Swipe
            | Tool::Drag
            | Tool::Pinch
            | Tool::Gesture
            | Tool::Scroll
            | Tool::SetSlider
            | Tool::SetPickerValue
            | Tool::TypeText
            | Tool::Fill
            | Tool::PressKey
            | Tool::PressButton
            | Tool::SystemAction
            | Tool::HandleAlert
            | Tool::GoBack
            | Tool::Rotate
            | Tool::LaunchApp
            | Tool::TerminateApp
            | Tool::OpenUrl
            | Tool::RotateCrown
            | Tool::PasteText
            | Tool::SplitView
            | Tool::FoldTimeline
            | Tool::HideKeyboard
            | Tool::ToggleKeyboard
            | Tool::SimulateBiometric
            | Tool::SendPushNotification
            | Tool::IncomingCall
            | Tool::IncomingSms
            | Tool::SetDeviceSetting
            | Tool::SetDeviceLanguage
            | Tool::SetAppPermission
            | Tool::ClearAppData
            | Tool::UninstallApp
            | Tool::BootDevice
            | Tool::ShutdownDevice
            | Tool::RestartDevice
            | Tool::EraseDevice
            | Tool::EraseSimulator
            | Tool::WipeEmulatorData
    )
}

/// Whether the call's result shows its caller where things are on the screen now.
pub(super) fn shows_places(parsed: &ParsedCall) -> bool {
    if parsed
        .observation
        .as_ref()
        .is_some_and(|request| request.snapshot || request.diff)
    {
        return true;
    }
    match &parsed.call {
        ToolCall::Screenshot { .. } | ToolCall::SaveScreenshot { .. } | ToolCall::Settle(_) => true,
        ToolCall::WaitFor { screen, .. } => screen.is_some(),
        ToolCall::DescribeUi {
            keyboard_only,
            reach,
            ..
        } => !keyboard_only && reach.is_none(),
        ToolCall::Tap { settle, .. }
        | ToolCall::DoubleTap { settle, .. }
        | ToolCall::LongPress { settle, .. } => settle.is_some(),
        // Its answer is the point to tap.
        ToolCall::Web(WebCall::Element { .. }) => true,
        _ => false,
    }
}

/// Refuses a tap at a place whose screen its caller has not seen since a person changed it.
pub(super) const USED_SINCE: &str = "screen_changed: Someone used the device after you last read its screen, so something else may be at that point now. Nothing was sent. Take a new screenshot or call describe_ui, then tap a ref, a label or the new coordinates.";
