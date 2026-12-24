//! What a Mac answers to a restart with a build. They are fixed sentences: a hub that added
//! launch defaults to the restart passes these on and no other text of the Mac's.

pub const DONE: &str = "Restarted with the build: installed again, app data cleared, launched.";
pub const FAILED: &str = "The restart with the build failed. Check the device state.";
pub const NOT_STAGED: &str = "The Mac could not stage this build.";
pub const CANCELLED: &str = "Cancelled. Nothing was restarted.";
pub const NOT_READY: &str = "The device cannot restart with this build now. Check that it is running. Nothing was restarted.";
pub const SIMULATORS_ONLY: &str = "This Mac restarts only simulators for agents; shut the Android emulator down and start it again. Nothing was restarted.";
pub const ENDED_BEFORE_RESTART: &str = "The hold ended before the restart. Nothing was restarted.";
pub const ENDED_AFTER_RESTART: &str =
    "The hold ended after the restart. The build was not installed again.";
pub const ENDED_AFTER_INSTALL: &str =
    "The hold ended after the install. The app's data was not cleared.";
pub const ENDED_AFTER_CLEAR: &str =
    "The hold ended after the app's data was cleared. The app was not launched.";
pub const RESTART_STEP_FAILED: &str =
    "The restart step failed. Check the device state. The build was not installed again.";
pub const INSTALL_STEP_FAILED: &str = "The install step failed after the restart. The device is running; the app's data was not cleared.";
pub const CLEAR_STEP_FAILED: &str =
    "The clear step failed after the install. The app was not launched.";
pub const LAUNCH_STEP_FAILED: &str =
    "The launch step failed. The build is installed again and the app's data is cleared.";

/// Ends the refusal of a restart whose work never started on the Mac.
pub(crate) const NOTHING_RESTARTED: &str = " Nothing was restarted.";

/// Whether `message` is one of the sentences a Mac answers to a restart with a build, or one of
/// those with a code.
pub fn known(message: &str) -> bool {
    let never_started = message
        .strip_suffix(NOTHING_RESTARTED)
        .is_some_and(|reason| {
            matches!(
                reason,
                crate::lease::server::DEVICE_BUSY | crate::lease::scope::NO_BUILD_MARKER
            )
        });
    never_started
        || crate::refusal::Code::of_sentence(message).is_some()
        || [
            FAILED,
            NOT_STAGED,
            CANCELLED,
            NOT_READY,
            SIMULATORS_ONLY,
            ENDED_BEFORE_RESTART,
            ENDED_AFTER_RESTART,
            ENDED_AFTER_INSTALL,
            ENDED_AFTER_CLEAR,
            RESTART_STEP_FAILED,
            INSTALL_STEP_FAILED,
            CLEAR_STEP_FAILED,
            LAUNCH_STEP_FAILED,
            super::INSUFFICIENT_DISK,
            super::RESTART_NOT_INSTALLED,
            super::RESTART_OTHER_BYTES,
            super::RESTART_UNSUPPORTED,
            super::RESTART_NEEDS_APPROVAL,
            super::RESTART_UNANSWERED,
            super::RESTART_DECLINED,
            super::RESTART_NO_TURN,
            super::UNSUPPORTED,
            super::build::TOO_MANY_BUILDS,
        ]
        .contains(&message)
}
