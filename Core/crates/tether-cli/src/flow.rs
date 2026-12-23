use crate::spec::{Action, Cmd, Group, Plan};
pub use tether_fleet_client::flow::{replay, run};

pub const COMMAND: Cmd = Cmd {
    name: "flow",
    group: Group::Touch,
    summary: "Import, check or run YAML flows.",
    usage: "schema | check|run <file.yaml>… [options] | import --from maestro|xcuitest|espresso|appium <file-or-folder>… [options]",
    options: tether_fleet_client::flow::OPTIONS,
    max_positionals: usize::MAX,
    notes: "schema prints the JSON Schema of a flow file, with every step name and its accepted spellings. import converts local files without running them. Review .tether/import reports: only complete flows are written. With --finish-with, an agent you choose writes the missing steps on a fleet device, and a flow is written only after its replay passed. check validates files offline, without reading secrets. run checks all files before holding a device. Repeat --device for up to six local MCP devices or use --hub with --parallel for up to 16 virtual devices. --json prints the report. Protocol tracing is disabled. Exit 1 means an import gap or a product failure, 2 a setup, device or required reporting error. Automatic fleet reporting is best effort. SIGINT and SIGTERM during fleet execution exit 130 and 143. See docs/flows.md.",
    example: "tether flow check smoke.yaml\n  tether flow run smoke.yaml --device 'Test iPhone' --junit results.xml",
    build: |parsed| {
        tether_fleet_client::flow::validate(parsed)?;
        Ok(Plan::of(Action::Flow))
    },
};
