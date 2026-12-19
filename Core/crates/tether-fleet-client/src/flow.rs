mod fleet;
mod format;
mod import;
mod live;
mod patch;
mod record;
pub mod replay;
mod report;
mod runner;
pub(crate) mod video;

pub(crate) use live::watch_url;
pub use record::import_junit;
pub use runner::external;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use crate::Globals;
use crate::spec::{Opt, Parsed};
use format::{Flow, Step};
use record::Recording;
use report::{Case, Problem};

pub(crate) fn save_draft(
    name: &str,
    yaml: String,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<(String, usize), &'static str> {
    let flow = Flow::parse("draft.yaml", &yaml, &Bindings::new())
        .map_err(|_| "Invalid flow. Check version, variables, steps and selectors with flow check before saving.")?;
    if cancel.is_cancelled() {
        return Err("Save cancelled.");
    }
    let path = import::save_draft(name, yaml)?;
    Ok((path, flow.steps.len()))
}

pub const KIND: Opt = Opt::value("kind", "kind", "Fleet simulator or emulator.");
pub const MODEL: Opt = Opt::value("model", "model", "Exact reported Fleet model.");
pub const MIN_OS: Opt = Opt::value("min-os", "version", "Inclusive numeric minimum OS version.");
pub const MAX_OS: Opt = Opt::value("max-os", "version", "Inclusive numeric maximum OS version.");
pub const CAPABILITIES: Opt = Opt::value(
    "capabilities",
    "names",
    "Comma-separated required Mac features.",
);

pub const OPTIONS: &[Opt] = &[
    KIND,
    MODEL,
    MIN_OS,
    MAX_OS,
    CAPABILITIES,
    Opt::value(
        "selector-patch",
        "file",
        "Check only. Apply one reviewed selector patch to a new YAML copy with --write-copy.",
    ),
    Opt::value(
        "edit-expect",
        "step:group:entry:edit",
        "Check only. Edit one check on a copy, e.g. 2:appear:1:ignore-numbers or 3:gone:2:remove.",
    ),
    Opt::value(
        "write-copy",
        "file",
        "Check only. Save a validated --selector-patch or --edit-expect copy. Never overwrites a file.",
    ),
    Opt::value(
        "from",
        "format",
        "Import only. Use maestro for YAML or xcuitest, espresso or appium for code migration reports.",
    ),
    Opt::value(
        "out",
        "folder",
        "Import only. Write complete flows here (default .tether/flows).",
    ),
    Opt::value(
        "env",
        "NAME=value",
        "Import only. Supply a public source variable. Repeatable.",
    ),
    Opt::flag(
        "overwrite",
        "Import only. Update unedited output from the same source.",
    ),
    Opt::value(
        "var",
        "NAME=value",
        "Override a non-secret flow variable. Repeatable.",
    ),
    Opt::value(
        "secret",
        "NAME",
        "Allow a type step to read this environment variable. Repeatable; never pass its value.",
    ),
    Opt::value(
        "within",
        "seconds",
        "Default selector deadline, 10 seconds (maximum 600).",
    ),
    Opt::value(
        "include-tags",
        "tags",
        "Run files with any of these comma-separated tags.",
    ),
    Opt::value(
        "exclude-tags",
        "tags",
        "Skip files with any of these tags, even if included.",
    ),
    Opt::value(
        "retries",
        "0..3",
        "Replay product failures from step one. Flaky passes still fail CI. Default 0.",
    ),
    Opt::value(
        "artifacts",
        "folder",
        "Failure details and screenshots. Default .tether/artifacts.",
    ),
    Opt::value(
        "junit",
        "path",
        "Write a JUnit XML report, one case per file.",
    ),
    Opt::value(
        "summary",
        "path",
        "Append a Markdown run summary with numbered flows, outcomes and timings. No private hub address.",
    ),
    Opt::value(
        "dashboard-origin",
        "origin",
        "Include an explicitly public HTTPS dashboard link in --summary for recorded runs.",
    ),
    Opt::value(
        "hub",
        "origin",
        "Run on a trusted fleet using a device control TETHER_HUB_API_TOKEN. Optional TETHER_HUB_RUN_TOKEN records the run.",
    ),
    Opt::value(
        "session",
        "id",
        "Choose a fleet device by exact session ID, instead of --device.",
    ),
    Opt::value(
        "build",
        "id",
        "Install this fleet build on each selected device before running.",
    ),
    Opt::flag(
        "no-install",
        "Check the fleet build and launch by app ID without installing it.",
    ),
    Opt::flag(
        "no-record",
        "Do not use TETHER_HUB_RUN_TOKEN for this fleet run.",
    ),
    Opt::value(
        "parallel",
        "count",
        "Distribute files over 1 to 16 free fleet devices. Requires --build or --platform.",
    ),
    Opt::value(
        "service-tier",
        "stock|lean|slim",
        "Choose services for this fleet run (iOS/iPadOS 18.5+). Restarts a running simulator if its profile differs.",
    ),
    Opt::value(
        "keep",
        "features",
        "Keep features such as push,photos with --service-tier lean or slim.",
    ),
    Opt::value(
        "queue-seconds",
        "seconds",
        "Queue each --parallel worker on up to four matching targets for 1 to 300 seconds within the admission timeout.",
    ),
    Opt::value(
        "admission-timeout",
        "seconds",
        "Wait for Mac load or start capacity per fleet device (default 600; 0 for one attempt).",
    ),
    Opt::value(
        "platform",
        "ios|android",
        "Platform for --parallel without a build.",
    ),
    Opt::flag(
        "allow-clear-state",
        "Allow clear_state on fleet devices selected without an exact --session. Each clear still requires Mac approval.",
    ),
    Opt::value(
        "record-hub",
        "origin",
        "Report runs to a trusted HTTPS hub using TETHER_HUB_API_TOKEN. HTTP only on loopback.",
    ),
    Opt::flag(
        "share-selectors",
        "Include suggested selector IDs, labels and roles in a hub report without secret steps.",
    ),
    Opt::flag(
        "share-screenshots",
        "Share final and product failure screens with hub readers. Disabled for secret flows.",
    ),
    Opt::flag(
        "share-video",
        "Save silent videos of fleet flows for hub readers. Needs run reporting. Disabled for secret flows.",
    ),
    Opt::flag(
        "share-live",
        "Let signed-in teammates watch virtual device screens and steps live. Requires a fleet hub. Disabled for secret flows.",
    ),
    Opt::value(
        "build-id",
        "id",
        "Associate the recorded run with a positive hub build id.",
    ),
    Opt::value(
        "ci-provider",
        "name",
        "Public CI provider for the recorded run.",
    ),
    Opt::value("ci-branch", "branch", "Public branch for the recorded run."),
    Opt::value("ci-commit", "commit", "Public commit for the recorded run."),
    Opt::value(
        "ci-job-url",
        "url",
        "Public HTTPS job link, without credentials, query or fragment.",
    ),
];

pub fn validate(parsed: &Parsed) -> Result<(), String> {
    let mode = parsed.positionals.first().map(String::as_str);
    if ["selector-patch", "edit-expect", "write-copy"]
        .iter()
        .any(|name| parsed.value(name).is_some())
    {
        return patch::validate(parsed);
    }
    if mode != Some("run")
        && [KIND, MODEL, MIN_OS, MAX_OS, CAPABILITIES]
            .iter()
            .any(|field| parsed.value(field.long).is_some())
    {
        return Err("Fleet device filters require flow run".into());
    }
    report::validate_summary(parsed)?;
    if let Some(count) = parsed.value("retries")
        && (mode != Some("run")
            || parsed.values("retries").len() != 1
            || !matches!(count, "0" | "1" | "2" | "3"))
    {
        return Err("use --retries once with flow run and a number from 0 to 3".into());
    }
    if parsed.has("share-video") && (mode != Some("run") || parsed.has("no-record")) {
        return Err("--share-video requires flow run with fleet reporting".into());
    }
    if !matches!(mode, Some("run" | "check" | "import"))
        || parsed.positionals.len() < 2
        || !parsed.rest.is_empty()
    {
        return Err("use flow check, run or import followed by one or more inputs".into());
    }
    for option in OPTIONS {
        let name = option.long;
        if (parsed.has(name) || parsed.value(name).is_some())
            && matches!(name, "from" | "out" | "env" | "overwrite") != (mode == Some("import"))
        {
            return Err(format!("--{name} does not apply to this flow command"));
        }
    }
    Ok(())
}

type Bindings = BTreeMap<String, String>;

fn selected(parsed: &Parsed, tags: &[String]) -> bool {
    let matches = |option| {
        parsed
            .values(option)
            .iter()
            .flat_map(|list| list.split(','))
            .any(|item| tags.iter().any(|tag| tag == item.trim()))
    };
    !matches("exclude-tags")
        && (parsed.values("include-tags").is_empty() || matches("include-tags"))
}

fn options(parsed: &Parsed) -> Result<(Bindings, Duration), String> {
    if parsed.values("device").len() > 6 {
        return Err("flow run accepts at most six devices".into());
    }
    if parsed.value("hub").is_some()
        && parsed.value("timeout").is_some()
        && parsed.value("within").is_some()
    {
        return Err("choose --within or --timeout, not both".into());
    }
    let within = parsed
        .value("within")
        .or_else(|| parsed.value("hub").and_then(|_| parsed.value("timeout")))
        .unwrap_or("10")
        .parse()
        .map_err(|_| "--within needs a number of seconds")?;
    let within = format::duration(within)?;
    let mut variables = Bindings::new();
    for pair in parsed.values("var") {
        let (name, value) = pair.split_once('=').ok_or("use --var NAME=value")?;
        format::validate_name(name)?;
        variables.insert(name.into(), value.into());
    }
    for name in parsed.values("secret") {
        format::validate_name(name)?;
        if matches!(
            name.as_str(),
            "TETHER_HUB_API_TOKEN" | "TETHER_HUB_RUN_TOKEN"
        ) {
            return Err(format!("{name} is reserved for fleet access"));
        }
    }
    Ok((variables, within))
}

fn read_secrets(flow: &Flow, parsed: &Parsed, secrets: &mut Bindings) -> Result<(), String> {
    if !flow.skip && parsed.positionals[0] == "run" {
        for name in flow.steps.iter().filter_map(Step::secret) {
            if !parsed.values("secret").iter().any(|key| key == name) {
                return Err(format!("pass --secret {name} to allow this input"));
            }
            let value = std::env::var(name)
                .ok()
                .filter(|text| !text.is_empty())
                .ok_or_else(|| format!("missing or empty environment variable {name}"))?;
            secrets.insert(name.into(), value);
        }
    }
    Ok(())
}

pub fn run(
    parsed: &Parsed,
    globals: &Globals,
    hub_token: Option<&str>,
    run_token: Option<&str>,
) -> i32 {
    if parsed.positionals[0] == "import" {
        return import::run(parsed, globals.json);
    }
    let paths = &parsed.positionals[1..];
    let setup_error = |index: Option<usize>, message: String| {
        let mut cases: Vec<_> = paths.iter().map(|path| Case::skipped(path)).collect();
        for (number, case) in cases.iter_mut().enumerate() {
            if index.is_none_or(|failed| failed == number) {
                case.fail(Problem::environment(&message));
            }
        }
        report::finish(&cases, globals.json, parsed, Recording::default())
    };
    if parsed.value("write-copy").is_some() {
        let result = patch::validate(parsed)
            .and_then(|()| options(parsed))
            .and_then(|(variables, _)| patch::save(parsed, &variables));
        return match result {
            Ok(flow) => report::finish(
                &[Case::new(&flow)],
                globals.json,
                parsed,
                Recording::default(),
            ),
            Err(error) => setup_error(None, error),
        };
    }
    if parsed.value("dashboard-origin").is_some()
        && parsed.value("record-hub").is_none()
        && (parsed.value("hub").is_none() || run_token.is_none() || parsed.has("no-record"))
    {
        return setup_error(None, "--dashboard-origin requires run reporting".into());
    }
    let (variables, within) = match options(parsed) {
        Ok(options) => options,
        Err(error) => return setup_error(None, error),
    };
    let fleet = match fleet::Fleet::prepare(parsed, hub_token, run_token) {
        Ok(fleet) => fleet,
        Err(error) => return setup_error(None, error),
    };
    let launch = fleet.as_ref().and_then(fleet::Fleet::bundle);
    let mut flows = Vec::new();
    let mut secrets = Bindings::new();
    for (index, path) in paths.iter().enumerate() {
        match Flow::read(path, &variables, launch) {
            Ok(mut flow) => {
                flow.skip = !selected(parsed, &flow.tags);
                if !flow.skip
                    && let Some(fleet) = &fleet
                {
                    flow.skip = fleet.skip(index, &flow);
                }
                flows.push(flow);
            }
            Err(error) => return setup_error(Some(index), error),
        }
    }
    if let Err(error) = record::filter_build(parsed, hub_token, &mut flows) {
        return setup_error(None, error);
    }
    for (index, flow) in flows.iter().enumerate() {
        if !flow.skip
            && parsed.value("retries").is_some_and(|value| value != "0")
            && flow.clear_targets().next().is_some()
        {
            return setup_error(Some(index), "--retries cannot replay clear_state".into());
        }
        if let Err(error) = read_secrets(flow, parsed, &mut secrets) {
            return setup_error(Some(index), error);
        }
        if !flow.skip
            && let Some(fleet) = &fleet
            && let Err(error) = fleet.validate(flow, &secrets)
        {
            return setup_error(Some(index), error);
        }
    }
    let mut cases: Vec<_> = flows
        .iter()
        .map(|flow| {
            let mut case = Case::new(flow);
            if flow.skip && selected(parsed, &flow.tags) {
                case.skip_reason = "build-mismatch";
            }
            case
        })
        .collect();
    let private = flows
        .iter()
        .flat_map(|flow| &flow.steps)
        .any(|step| step.secret().is_some());
    let reporting = if fleet.is_some() {
        run_token.filter(|_| !parsed.has("no-record"))
    } else {
        hub_token
    };
    let signals = match fleet.as_ref().map(fleet::Signals::listen).transpose() {
        Ok(signals) => signals,
        Err(_) => return setup_error(None, "cannot monitor fleet cancellation".into()),
    };
    let tier = fleet.as_ref().and_then(|fleet| fleet.service_tier.as_ref());
    let mut recording = match Recording::begin(parsed, &flows, reporting, private, tier) {
        Ok(recording) => recording,
        Err(error) => return setup_error(None, error),
    };
    recording.signals = signals;
    if flows.iter().all(|flow| flow.skip) {
        diagnostic!("no flows matched the tag selection and build");
        for (index, case) in cases.iter().enumerate() {
            recording.result(index, case, None, None);
        }
    } else if parsed.positionals[0] == "run" {
        if fleet.is_some()
            && run_token.is_none()
            && !parsed.has("no-record")
            && parsed.value("record-hub").is_none()
        {
            diagnostic!(
                "this run is not recorded on the hub because TETHER_HUB_RUN_TOKEN is not set; \
                 set it to a write token to record runs, or pass --no-record to leave this out"
            );
        }
        let options = runner::Options {
            retries: parsed
                .value("retries")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0),
            within,
            private,
            secrets: &secrets,
            artifacts: Path::new(parsed.value("artifacts").unwrap_or(".tether/artifacts")),
            devices: parsed.values("device"),
        };
        if let Some(fleet) = fleet {
            runner::run_fleet(&flows, &mut cases, options, fleet, &mut recording);
        } else {
            runner::execute(&flows, &mut cases, globals, options, &mut recording);
        }
    }
    report::finish(&cases, globals.json, parsed, recording)
}
