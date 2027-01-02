//! Exercise the standalone CLI and MCP entry point with a synthetic device.
#[path = "fixtures/client_exercises.rs"]
mod exercises;

#[test]
fn device_commands_and_stdio_profiles_use_only_the_authorized_operations() {
    exercises::run(env!("CARGO_BIN_EXE_tether-fleet"));
}
