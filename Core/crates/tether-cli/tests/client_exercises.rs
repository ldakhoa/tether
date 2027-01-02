//! Exercise the main CLI’s Fleet MCP entry point with the same device as the standalone client.
#[path = "../../tether-fleet/tests/fixtures/client_exercises.rs"]
mod exercises;

#[test]
fn fleet_stdio_profiles_use_only_the_authorized_operations() {
    exercises::run(env!("CARGO_BIN_EXE_tether"));
}
