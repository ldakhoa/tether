mod comparison;
mod fleet;
mod format;
mod import;
mod launch_defaults;
mod live;
mod patch;
mod record;
pub mod replay;
mod report;
mod runner;
mod schema;
pub(crate) mod video;

pub(crate) use live::watch_url;
pub use record::import_junit;
pub(crate) use runner::while_held;
pub use runner::{external, external_with_progress};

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
pub const MODEL: Opt = Opt::value(
    "model",
    "model",
    "Exact reported Fleet model, or its key, such as apple/iphone-17-pro.",
);
pub const MIN_OS: Opt = Opt::value("min-os", "version", "Inclusive numeric minimum OS version.");
pub const MAX_OS: Opt = Opt::value("max-os", "version", "Inclusive numeric maximum OS version.");
pub const CAPABILITIES: Opt = Opt::value(
    "capabilities",
    "names",
    "Comma-separated required Mac features.",
);
pub const TAG: Opt = Opt::value(
    "tag",
    "names",
    "Comma-separated tags the device must carry, all of them.",
);
pub const POOL: Opt = Opt::value(
    "pool",
    "name",
    "Only devices on the Macs the hub's operator put in this group.",
);

pub const META: Opt = Opt::value(
    "meta",
    "key=value",
    "Tell the hub's admission program this about the request. Repeatable, at most 16.",
);

/// The pairs of `--meta`, checked.
pub fn meta(parsed: &Parsed) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    tether_hub_link::metadata::pairs(parsed.values(META.long).iter().map(String::as_str))
        .map_err(String::from)
}

pub const OPTIONS: &[Opt] = &[
    META,
    crate::caller::AGENT_LABEL,
    KIND,
    MODEL,
    MIN_OS,
    MAX_OS,
    CAPABILITIES,
    TAG,
    POOL,
    crate::choosing::FORM,
    crate::choosing::IMAGE_TAG,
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
    Opt::value(
        "promote-import",
        "source",
        "Run only. Save a verified copy of an unchanged import after a successful single-use Fleet replay.",
    ),
    Opt::value(
        "reviewed-import",
        "checksum",
        "Run only. Approve a reviewed code proposal by report checksum with --promote-import.",
    ),
    Opt::value(
        "repair-agent",
        "executable",
        "Import only. Ask a trusted local executable for a gap-by-gap review. Requires --yes.",
    ),
    Opt::value(
        "agent-timeout",
        "seconds",
        "Import only. Limit each repair request to 1–600 seconds (default 60).",
    ),
    Opt::flag(
        "yes",
        "Import only. Confirm running the explicitly selected repair agent, or --finish-with and what it sends.",
    ),
    Opt::value(
        "finish-with",
        "agent",
        "Import only. Have claude-code, codex, antigravity or your own program (absolute path) write the missing steps on a fleet device. Needs --hub, --build and --yes or a terminal.",
    ),
    Opt::value(
        "minutes",
        "1..60",
        "Import only. Limit the work of --finish-with on each test (default 20).",
    ),
    Opt::flag(
        "accept-dropped",
        "Import only. Publish flows whose dropped assertions you have read, after their replay.",
    ),
    Opt::flag(
        "preview",
        "Import only. Summarize conversions and gaps without writing files.",
    ),
    Opt::flag(
        "resume",
        "Import only. Skip unchanged source and output pairs. Stop on changed files.",
    ),
    Opt::value(
        "limit",
        "1..500",
        "Import only. Write at most this many new reports and associated flows, or with --finish-with give the agent at most this many tests.",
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
        "launch-defaults",
        "file",
        "Run only. Launch arguments and environment for apps, by app ID, added under each flow's own launch. Default: launch-defaults.yaml beside the flows.",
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
        "typing",
        "auto|direct|keys",
        "How type steps enter text. direct needs the Mac's opt-in and works only for the app under test on a simulator; keys types US characters. Default auto.",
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
    crate::token::OPTION,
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
        "rerun-failed",
        "failure.json",
        "Repeat a failed comparison from step one on its exact --device after resetting the fixture.",
    ),
    Opt::flag(
        "after-reset",
        "Confirm that you reset the failed device for --rerun-failed.",
    ),
    Opt::flag(
        "exact-devices",
        "With --each-device, require exact booted simulator or emulator IDs, never names.",
    ),
    Opt::flag(
        "each-device",
        "Run every file on every --device, at the same time, instead of sharing the files out between them. Not with --hub.",
    ),
    Opt::value(
        "service-tier",
        "stock|lean|slim",
        "Choose services for this fleet run (iOS/iPadOS 18.5+, and Android emulators whose Mac offers it). Restarts a running device if its profile differs.",
    ),
    Opt::value(
        "keep",
        "features",
        "Keep features such as push,photos with --service-tier lean or slim.",
    ),
    Opt::value(
        "except",
        "features",
        "Turn off these features too with --service-tier lean or slim, on Macs that can. Not with --keep.",
    ),
    Opt::value(
        "baseline",
        "name[@version]",
        "Only disposable devices that start from this baseline, for a run with --hub; else TETHER_FLEET_BASELINE. A name means its newest version.",
    ),
    crate::choosing::RETENTION,
    Opt::flag(
        "strict-tier",
        "Use only devices that can start with --service-tier lean or slim. Without it, one that has no tiers (iOS before 18.5, an Android emulator whose Mac offers none) runs as it is.",
    ),
    Opt::value(
        "queue-seconds",
        "seconds",
        "Queue each --parallel worker on up to four matching targets for 1 to 3600 seconds within the admission timeout, if the hub allows it.",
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
    Opt::value(
        "reset",
        "what",
        "How a fleet run starts each next flow. device: on another disposable device of the same pool; the last one is let go once the new one is ready. app, or without this option: on the same device, where a flow's clear_state resets only its app.",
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
        "Include suggested selector IDs, labels and roles, and what failed checks asked for, in a hub report without secret steps.",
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
    import::Promotion::validate(parsed)?;
    let mode = parsed.positionals.first().map(String::as_str);
    comparison::validate(parsed, mode)?;
    if mode == Some("schema") {
        let options = OPTIONS
            .iter()
            .any(|option| parsed.has(option.long) || parsed.value(option.long).is_some())
            // `tether` takes --device before it gets here, so it is not one of the options above.
            || parsed.value("device").is_some();
        return if parsed.positionals.len() == 1 && parsed.rest.is_empty() && !options {
            Ok(())
        } else {
            Err("flow schema takes no files or options".into())
        };
    }
    if mode != Some("run") && parsed.value("launch-defaults").is_some() {
        return Err("--launch-defaults requires flow run".into());
    }
    if ["selector-patch", "edit-expect", "write-copy"]
        .iter()
        .any(|name| parsed.value(name).is_some())
    {
        return patch::validate(parsed);
    }
    // The agent works on a device that is booked like one for flow run.
    let finishing = mode == Some("import") && parsed.value("finish-with").is_some();
    if mode != Some("run")
        && !finishing
        && [
            KIND,
            MODEL,
            MIN_OS,
            MAX_OS,
            CAPABILITIES,
            TAG,
            POOL,
            crate::choosing::FORM,
            crate::choosing::IMAGE_TAG,
            META,
            crate::caller::AGENT_LABEL,
        ]
        .iter()
        .any(|field| parsed.value(field.long).is_some())
    {
        return Err("Fleet device filters, --meta and --agent-label require flow run".into());
    }
    report::validate_summary(parsed)?;
    if let Some(count) = parsed.value("retries")
        && (mode != Some("run")
            || parsed.values("retries").len() != 1
            || !matches!(count, "0" | "1" | "2" | "3"))
    {
        return Err("use --retries once with flow run and a number from 0 to 3".into());
    }
    if let Some(typing) = parsed.value("typing")
        && ((mode != Some("run") && !finishing)
            || parsed.values("typing").len() != 1
            || !matches!(typing, "auto" | "direct" | "keys"))
    {
        return Err("use --typing once with flow run, as auto, direct or keys".into());
    }
    if parsed.has("each-device")
        && (mode != Some("run")
            || parsed.value("hub").is_some()
            || parsed.values("device").len() < 2)
    {
        return Err(
            "use --each-device with flow run and two or more --device, without --hub".into(),
        );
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
        if finishing && import::BOOKING.contains(&name) {
            continue;
        }
        if (parsed.has(name) || parsed.value(name).is_some())
            && matches!(
                name,
                "from"
                    | "out"
                    | "env"
                    | "overwrite"
                    | "preview"
                    | "resume"
                    | "limit"
                    | "yes"
                    | "repair-agent"
                    | "agent-timeout"
                    | "finish-with"
                    | "minutes"
                    | "accept-dropped"
            ) != (mode == Some("import"))
        {
            return Err(format!("--{name} does not apply to this flow command"));
        }
    }
    if !finishing && (parsed.value("minutes").is_some() || parsed.has("accept-dropped")) {
        return Err("--minutes and --accept-dropped require --finish-with".into());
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
        .map_or_else(
            || crate::defaults::WITHIN_SECONDS.to_string(),
            str::to_owned,
        )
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
            "TETHER_HUB_API_TOKEN"
                | "TETHER_HUB_API_TOKEN_FILE"
                | "TETHER_HUB_RUN_TOKEN"
                | tether_hub_link::administration::TOKEN_VARIABLE
                | tether_hub_link::administration::TOKEN_FILE_VARIABLE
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
    if parsed.positionals[0] == "schema" {
        return schema::print();
    }
    if parsed.positionals[0] == "import" {
        return import::run(parsed, globals.json, hub_token);
    }
    // A defaults file named among the inputs (a glob or a folder brings it) is not a flow: `run`
    // leaves it out and `check` checks it as launch defaults.
    let (defaults_files, flow_paths): (Vec<&String>, Vec<&String>) = parsed.positionals[1..]
        .iter()
        .partition(|path| launch_defaults::is_defaults_file(path));
    // Files go to the devices in turn, so a file named once per device in a row reaches each.
    let copies = if parsed.has("each-device") {
        parsed.values("device").len()
    } else {
        1
    };
    let paths: Vec<String> = flow_paths
        .into_iter()
        .flat_map(|path| std::iter::repeat_n(path.clone(), copies))
        .collect();
    let paths = &paths[..];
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
    if parsed.positionals[0] == "check" {
        for file in &defaults_files {
            match launch_defaults::LaunchDefaults::read(Path::new(file.as_str())) {
                Ok(_) => diagnostic!("{file} is valid as launch defaults"),
                Err(error) => {
                    let mut case = Case::skipped(file);
                    case.fail(Problem::environment(&error));
                    return report::finish(&[case], globals.json, parsed, Recording::default());
                }
            }
        }
    }
    if paths.is_empty() {
        if parsed.positionals[0] == "check" && !defaults_files.is_empty() {
            return 0;
        }
        // With no flow there is no case to carry the reason, so the defaults file does.
        let cases: Vec<_> = defaults_files
            .iter()
            .take(1)
            .map(|file| {
                let mut case = Case::skipped(file);
                case.fail(Problem::environment(
                    "no flow files: launch-defaults.yaml holds launch defaults, and is never run \
                     as a flow",
                ));
                case
            })
            .collect();
        return report::finish(&cases, globals.json, parsed, Recording::default());
    }
    let (variables, within) = match options(parsed) {
        Ok(options) => options,
        Err(error) => return setup_error(None, error),
    };
    let mut promotion = match import::Promotion::prepare(parsed) {
        Ok(value) => value,
        Err(error) => return setup_error(None, error),
    };
    let mut fleet = match fleet::Fleet::prepare(parsed, hub_token, run_token) {
        Ok(fleet) => fleet,
        Err(error) => return setup_error(None, error.into()),
    };
    let launch = fleet.as_ref().and_then(fleet::Fleet::bundle);
    let mut flows = Vec::new();
    let mut secrets = Bindings::new();
    // Each target must see precisely the same reviewed source, even if the file changes.
    let mut source = String::new();
    for (index, path) in paths.iter().enumerate() {
        let input = match &mut promotion {
            Some(promotion) => promotion.parse(fleet.as_ref()),
            None if copies > 1 => {
                if index % copies == 0 {
                    source = match std::fs::read_to_string(path) {
                        Ok(text) => text,
                        Err(error) => return setup_error(Some(index), error.to_string()),
                    };
                }
                Flow::parse(path, &source, &variables)
            }
            None => Flow::read(path, &variables, launch),
        };
        match input {
            Ok(mut flow) => {
                if parsed.positionals[0] == "check"
                    && let Err(error) =
                        launch_defaults::LaunchDefaults::find(parsed.value("launch-defaults"), path)
                {
                    return setup_error(Some(index), error);
                }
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
    // Defaults join only the flows that run: a flow the tags or the build leave out needs none of
    // the variables they read.
    if parsed.positionals[0] == "run" {
        for (index, flow) in flows.iter_mut().enumerate().filter(|(_, flow)| !flow.skip) {
            let resolved = launch_defaults::LaunchDefaults::find(
                parsed.value("launch-defaults"),
                &paths[index],
            )
            .and_then(|found| {
                found.map_or(Ok(None), |defaults| {
                    defaults.resolve(flow, fleet.is_some(), |name| std::env::var(name).ok())
                })
            });
            match resolved {
                Ok(applied) => flow.launch_defaults = applied,
                Err(error) => return setup_error(Some(index), error),
            }
        }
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
            && let Some(fleet) = &mut fleet
            && let Err(error) = fleet.validate(flow, &secrets)
        {
            return setup_error(Some(index), error);
        }
    }
    let mut cases: Vec<_> = flows
        .iter()
        .map(|flow| {
            let mut case = Case::new(flow);
            if !flow.skip && parsed.positionals[0] == "check" {
                case.assertions = Some(
                    flow.steps
                        .iter()
                        .filter(|step| {
                            matches!(step.action, format::Action::Assert(_))
                                || step.expect.is_some()
                        })
                        .count(),
                );
            }
            if flow.skip && selected(parsed, &flow.tags) {
                case.skip_reason = "build-mismatch";
            }
            case
        })
        .collect();
    // Variables the hub adds are as private as a flow's own.
    let hub_variables = fleet
        .as_ref()
        .is_some_and(|fleet| fleet.gets_hub_variables(&flows));
    let private = hub_variables
        || flows.iter().any(|flow| {
            flow.has_launch_variables()
                || flow
                    .launch_defaults
                    .as_ref()
                    .is_some_and(|defaults| defaults.has_environment())
                || flow.steps.iter().any(|step| step.secret().is_some())
        });
    if let Err(error) = comparison::prepare(parsed, &flows, &mut cases, private) {
        return setup_error(None, error);
    }
    let reporting = if fleet.is_some() {
        // Nothing of a run with retention none reaches the hub.
        run_token.filter(|_| !parsed.has("no-record") && parsed.value("retention").is_none())
    } else {
        hub_token
    };
    // A local run is interrupted at once, except where a device has to come back online first.
    let stop = (fleet.is_none() && parsed.positionals[0] == "run")
        .then(|| {
            flows
                .iter()
                .any(|flow| !flow.skip && flow.has_network_steps())
        })
        .filter(|network| *network)
        .map(|_| tokio_util::sync::CancellationToken::new());
    let listening = match (&fleet, &stop) {
        (Some(fleet), _) => Some(fleet::Signals::listen(fleet)),
        (None, stop) => stop.clone().map(fleet::Signals::for_command),
    };
    let signals = match listening.transpose() {
        Ok(signals) => signals,
        Err(_) => return setup_error(None, "cannot listen for an interruption of the run".into()),
    };
    let tier = fleet.as_ref().and_then(|fleet| fleet.service_tier.as_ref());
    let upload_stop = signals.as_ref().map(|listener| &listener.stop);
    let mut recording = match Recording::begin(
        parsed,
        &flows,
        &cases,
        reporting,
        private,
        tier,
        upload_stop,
    ) {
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
            && parsed.value("retention").is_none()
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
                .unwrap_or(crate::defaults::RETRIES),
            within,
            private,
            typing: match parsed.value("typing") {
                Some("direct") => Some("direct"),
                Some("keys") => Some("keys"),
                _ => None,
            },
            secrets: &secrets,
            artifacts: Path::new(
                parsed
                    .value("artifacts")
                    .unwrap_or(crate::defaults::ARTIFACTS_FOLDER),
            ),
            devices: parsed.values("device"),
            each_device: parsed.has("each-device"),
            exact_devices: parsed.has("exact-devices"),
            stop: stop.as_ref(),
        };
        if let Some(fleet) = fleet {
            runner::run_fleet(&flows, &mut cases, options, fleet, &mut recording);
        } else {
            runner::execute(&flows, &mut cases, globals, options, &mut recording);
        }
    }
    for (case, flow) in cases.iter_mut().zip(&flows) {
        case.complete_steps(flow);
    }
    report::finish_run(&cases, globals.json, parsed, recording, promotion)
}
