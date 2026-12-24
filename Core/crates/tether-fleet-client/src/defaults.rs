//! What the fleet commands use when an option is left out. `--help` names these numbers, and
//! tests hold its text to them.

/// `flow run --within`, and the deadline of a flow's selectors.
pub const WITHIN_SECONDS: u64 = 10;
/// `flow run --admission-timeout`.
pub const ADMISSION_SECONDS: u64 = 600;
/// `flow run --retries`.
pub const RETRIES: usize = 0;
/// `flow import --agent-timeout`.
pub const AGENT_SECONDS: u64 = 60;
/// `flow import --minutes`, for one test of `--finish-with`.
pub const FINISH_MINUTES: u64 = 20;
/// Where `flow import` writes.
pub const FLOWS_FOLDER: &str = ".tether/flows";
/// Where `flow run` writes failure details.
pub const ARTIFACTS_FOLDER: &str = ".tether/artifacts";
/// `run --command-timeout`.
pub const COMMAND_SECONDS: u64 = 3600;
/// `device connect --wait`.
pub const BUSY_WAIT_SECONDS: u64 = 0;
/// `device connect --lease-seconds`, when the hub has no default length of its own.
pub const LEASE_SECONDS: u64 = 600;
/// `device save-baseline --wait`. A device gets ten minutes to become quiet and shut down.
pub const SAVE_SECONDS: u64 = 1200;
