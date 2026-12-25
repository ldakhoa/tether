//! One operation on a file a fleet hold keeps on this Mac: copy it into an app, copy an app file
//! into it, or add it to the device's photos.
//!
//! A session pinned to a held device offers none of the app file or media tools to its agent.
//! The Mac itself may run exactly one such call for the hold's files: the session is made for
//! that call ([`super::ToolSession::allow_lease_operation`]), lets it through once, asks the
//! person at the Mac as for any agent, and names the file by its entry name rather than by its
//! folder on this Mac.
//!
//! A lease operation keeps nothing outside the hold's folder: a file it replaces in an app is not
//! copied aside for undo, since that copy would outlive the hold.

use std::path::PathBuf;

/// The file of a hold that a lease operation reads or writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseFile {
    /// The entry's name, which questions and failures show.
    pub name: String,
    /// Where the Mac keeps it.
    pub path: PathBuf,
    /// For a copy out of an app: the most bytes the hold has room for.
    pub limit: Option<u64>,
}

/// Photos refuses imports from a simulator in a sandbox, before it reads any media.
pub const SANDBOX_MEDIA: &str = "Media import is unavailable in the simulator sandbox.";
/// What a pull hears when the app has no such file.
pub const NO_APP_FILE: &str = "The app has no file at that path.";
/// What a copy into or out of an app hears when the device does not list the app.
pub const APP_NOT_ON_DEVICE: &str = "The app is not installed on the device.";
/// What it hears when the app has a folder where a file is needed.
pub const APP_PATH_IS_FOLDER: &str = "The app has a folder at that path, and a file is needed.";
/// What it hears when one of the folders on the way to the path is a file.
pub const APP_PATH_THROUGH_FILE: &str = "A folder on the way to that path is a file.";
/// What a pull hears when the app file is larger than the room left for it.
pub const APP_FILE_TOO_LARGE: &str = "The app file is larger than the room left for it.";
/// How a request that timed out waiting for the person at the Mac starts.
pub const NOBODY_ANSWERED_PREFIX: &str = "Nobody answered the request to ";
/// The most bytes Tether copies into or out of an Android app, or adds to an emulator's photos,
/// in one go: each copy is in memory as a whole.
pub const ANDROID_COPY_BYTES: u64 = 64 * 1024 * 1024;
/// What a copy hears when it is larger than an Android emulator copies.
pub const ANDROID_COPY_LIMIT: &str =
    "Tether copies files of at most 64 MiB to or from an Android emulator.";
/// How the failure of a device call that met its own time limit starts
/// ([`crate::model::DeviceError::TimedOut`]).
const TIMED_OUT_PREFIX: &str = "Timed out waiting for ";

/// Whether an install or a media import may still go on once its call returned. The Mac's tools
/// hand both to a service of the system or of the device, which may finish what the tool no
/// longer waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceEnd {
    /// It is over, or never reached the device.
    Known,
    /// It was cancelled on the device.
    Stopped,
    /// It met its own time limit.
    TimedOut,
}

/// How the one call of `session`, which answered `result`, ended on the device. `cancelled`
/// says that the caller gave up on it.
pub fn device_end(
    session: &super::ToolSession,
    result: &Result<super::ToolOutput, super::ToolFailure>,
    cancelled: bool,
) -> DeviceEnd {
    use super::ToolFailure;
    if !session.reached_device() || session.device_done() {
        return DeviceEnd::Known;
    }
    match result {
        Ok(_) => DeviceEnd::Known,
        Err(ToolFailure::Failed(message)) if message.starts_with(TIMED_OUT_PREFIX) => {
            DeviceEnd::TimedOut
        }
        Err(ToolFailure::Cancelled) => DeviceEnd::Stopped,
        Err(_) if cancelled => DeviceEnd::Stopped,
        Err(_) => DeviceEnd::Known,
    }
}

/// The question's wording for a hold's file: its name, never its folder on this Mac.
pub(super) fn naming(text: &str, file: &LeaseFile) -> String {
    let named = format!("“{}” from this hold's files", file.name);
    let text = text.replace(&file.path.display().to_string(), &named);
    text.replace(
        super::app_files::KEEPS_OLD_FILE,
        super::app_files::REPLACES_OLD_FILE,
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_device_calls_time_limit_is_known_by_its_message() {
        let error = crate::model::DeviceError::TimedOut("the install".into());
        assert!(error.to_string().starts_with(super::TIMED_OUT_PREFIX));
    }
}
