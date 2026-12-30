use std::io::Read;
use std::path::{Component, Path};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    InitializeResult, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig,
    Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler};
use rustix::fs::{CWD, Mode, OFlags, openat};
use serde_json::{Map, Value, json};
use tether_core::tools::Tool as LocalTool;
use tether_hub_link::agent::{
    CAPTURE_READY, FLOW_NETWORK, MAX_REQUEST, NETWORK_CONTROL_READY, NETWORK_INTERRUPTED,
    NETWORK_LED_HERE, NETWORK_NOT_OFFLINE, NETWORK_NOT_ONLINE, NETWORK_OFFLINE, NETWORK_ONLINE,
    NETWORK_READY, NETWORK_TOO_OLD, NETWORK_UNAVAILABLE, PREPARE_CAPTURE, PREPARE_NETWORK, Request,
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use super::{Bindings, Flow, live, runner};
use crate::session::Connector;

pub(crate) mod capture;

#[cfg(test)]
mod evidence;
#[cfg(test)]
mod switch;

pub(crate) const MAX_SOURCE: usize = 1024 * 1024;
const INVALID_PATH: &str = "Choose a readable .yaml or .yml file below the working directory, without links or parent paths.";

struct Replay {
    connect: Connector,
    device: String,
    permit: Arc<Semaphore>,
    sharing: Option<Arc<Sharing>>,
}

struct Sharing {
    config: live::Config,
    prepared: Mutex<Option<Invitation>>,
}

struct Invitation {
    id: String,
    watch: live::Watch,
    created: Instant,
}

impl Sharing {
    fn prepare(&self) -> Result<CallToolResult, String> {
        let mut pending = self.prepared.lock().unwrap();
        drop(pending.take());
        let (watch, url) = self
            .config
            .connect(0)
            .ok_or("Cannot start a watch on this hub.")?;
        let id = uuid::Uuid::new_v4().to_string();
        let response = json!({"watchUrl":url,"watchId":id,"expiresInSeconds":120});
        *pending = Some(Invitation {
            id,
            watch,
            created: Instant::now(),
        });
        Ok(CallToolResult::success(vec![ContentBlock::text(
            response.to_string(),
        )]))
    }

    fn claim(&self, id: &str) -> Result<live::Watch, String> {
        let mut pending = self.prepared.lock().unwrap();
        let reservation = pending
            .take_if(|invitation| invitation.id == id)
            .filter(|invitation| {
                invitation.created.elapsed() < Duration::from_secs(120)
                    && invitation.watch.connected()
            })
            .ok_or(
                "Unknown or expired watch. Ask for a new watch link before running this flow.",
            )?;
        Ok(reservation.watch)
    }
}

pub(crate) enum Source {
    File(String),
    Inline(String),
}

pub(crate) fn source(name: &str, mut arguments: Map<String, Value>) -> Result<Source, McpError> {
    if name == "run_flow" && arguments.len() == 1 {
        if let Some(Value::String(yaml)) = arguments.remove("yaml")
            && yaml.len() <= MAX_SOURCE
        {
            return Ok(Source::Inline(yaml));
        }
        if let Some(Value::String(path)) = arguments.remove("path")
            && path.len() <= 4096
        {
            return Ok(Source::File(path));
        }
    }
    Err(McpError::invalid_params(
        "Use run_flow with exactly one YAML path or inline yaml (up to 1 MiB).",
        None,
    ))
}

fn read_file(path: &Path) -> Result<String, &'static str> {
    if !matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("yaml" | "yml")
    ) {
        return Err(INVALID_PATH);
    }
    let mut directory = None;
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        if part == Component::CurDir {
            continue;
        }
        let Component::Normal(name) = part else {
            return Err(INVALID_PATH);
        };
        let mut flags = OFlags::CLOEXEC | OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        if parts.peek().is_some() {
            flags |= OFlags::DIRECTORY;
        }
        let descriptor = match &directory {
            Some(parent) => openat(parent, name, flags, Mode::empty()),
            None => openat(CWD, name, flags, Mode::empty()),
        }
        .map_err(|_| INVALID_PATH)?;
        directory = Some(descriptor);
    }
    let file = std::fs::File::from(directory.ok_or(INVALID_PATH)?);
    let metadata = file.metadata().map_err(|_| INVALID_PATH)?;
    if !metadata.is_file() || metadata.len() > MAX_SOURCE as u64 {
        return Err(INVALID_PATH);
    }
    let mut text = String::new();
    file.take(MAX_SOURCE as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| INVALID_PATH)?;
    Ok(text)
}

fn reviewed_flow(source: Source) -> Result<Flow, String> {
    reviewed_steps(source, |_| {})
}

fn reviewed_steps(source: Source, observe: impl FnMut(&Value)) -> Result<Flow, String> {
    let (name, yaml) = match source {
        Source::Inline(text) => ("inline.yaml".to_owned(), text),
        Source::File(path) => {
            let text = read_file(Path::new(&path))?;
            (path, text)
        }
    };
    let flow =
        Flow::parse_observed(&name, &yaml, &Bindings::new(), None, observe).map_err(|_| {
            format!(
                "Invalid flow. Validate the file with {} flow check.",
                crate::command_name()
            )
        })?;
    if flow.steps.iter().any(|step| step.secret().is_some()) {
        return Err(format!(
            "run_flow does not read secrets. Use {} flow run with explicit --secret permissions.",
            crate::command_name()
        ));
    }
    Ok(flow)
}

fn execute(
    source: Source,
    connect: Connector,
    device: String,
    cancel: CancellationToken,
    watch: Option<live::Watch>,
) -> Result<CallToolResult, String> {
    let flow = reviewed_flow(source)?;
    if cancel.is_cancelled() {
        return Err("Replay cancelled.".into());
    }
    let case = runner::replay(&flow, &device, &connect, &cancel, watch)?;
    Ok(result(case))
}

fn result(case: super::Case) -> CallToolResult {
    let content = vec![ContentBlock::text(json!(case).to_string())];
    if case.problem.is_some() {
        CallToolResult::error(content)
    } else {
        CallToolResult::success(content)
    }
}

pub(super) fn fleet_request(tool: LocalTool, args: Value) -> Option<Request> {
    let Value::Object(mut arguments) = args else {
        return None;
    };
    let name = match tool {
        LocalTool::DescribeUi => {
            arguments.retain(|key, _| key == "reach");
            "query_ui_tree"
        }
        LocalTool::LongPress => {
            let duration = arguments.remove("duration_ms").unwrap_or(json!(800));
            arguments.insert("holdMs".into(), duration);
            "tap"
        }
        LocalTool::SetDeviceSetting if arguments.remove("setting")? == "posture" => "fold",
        LocalTool::Screenshot
        | LocalTool::Tap
        | LocalTool::DoubleTap
        | LocalTool::Pinch
        | LocalTool::Rotate
        | LocalTool::Scroll
        | LocalTool::Settle
        | LocalTool::GoBack
        | LocalTool::Swipe
        | LocalTool::TypeText
        | LocalTool::PressKey
        | LocalTool::PressButton
        | LocalTool::ClearAppData
        | LocalTool::OpenUrl
        | LocalTool::TerminateApp
        | LocalTool::LaunchApp => tool.name(),
        _ => return None,
    };
    let request = Request {
        tool: name.to_owned(),
        arguments,
    };
    request.operation()?;
    (serde_json::to_vec(&request).ok()?.len() <= MAX_REQUEST).then_some(request)
}

/// The fixed sentence a refusal from the hub or the Mac stands for, for a failure that is worth
/// more than "the operation failed". Nothing else a Mac or hub says is passed on.
pub(crate) fn known_refusal(tool: &str, message: &str) -> Option<&'static str> {
    use tether_hub_link::agent::{
        APP_CONTROL_DECLINED, APP_CONTROL_FILE_URL, APP_CONTROL_HOLD_ENDED, APP_CONTROL_NOBODY,
        APP_CONTROL_NOT_ALLOWED, APP_CONTROL_NOT_INSTALLED, APP_REMOVAL_NOBODY, DEVICE_STOPPED,
        LAUNCH_NOT_INSTALLED, REINSTALL_FAILED, REINSTALL_NOT_POSSIBLE, TYPING_CHOICE_TOO_OLD,
    };
    use tether_hub_link::protocol::{APP_CONTROL_FLOW_REFUSED, APP_CONTROL_STEP_REFUSED};
    tether_core::tools::reach::refusal(message)
        .or_else(|| tether_core::flow::paste_warning(tool, message))
        .or_else(|| {
            [
                APP_CONTROL_FLOW_REFUSED,
                APP_CONTROL_STEP_REFUSED,
                APP_CONTROL_DECLINED,
                APP_CONTROL_NOBODY,
                APP_CONTROL_NOT_ALLOWED,
                APP_CONTROL_HOLD_ENDED,
                APP_CONTROL_FILE_URL,
                APP_CONTROL_NOT_INSTALLED,
                APP_REMOVAL_NOBODY,
                REINSTALL_NOT_POSSIBLE,
                REINSTALL_FAILED,
                LAUNCH_NOT_INSTALLED,
                TYPING_CHOICE_TOO_OLD,
                DEVICE_STOPPED,
                NETWORK_TOO_OLD,
                NETWORK_UNAVAILABLE,
                NETWORK_LED_HERE,
                NETWORK_NOT_OFFLINE,
                NETWORK_NOT_ONLINE,
                NETWORK_INTERRUPTED,
            ]
            .into_iter()
            .find(|sentence| message == *sentence)
        })
}

/// What a held device is asked for a flow's `network` steps: a check without a state.
pub(super) fn network_request(offline: Option<bool>) -> Request {
    let mut arguments = Map::new();
    if let Some(offline) = offline {
        arguments.insert("offline".into(), json!(offline));
    }
    Request {
        tool: FLOW_NETWORK.into(),
        arguments,
    }
}

/// Whether the Mac confirmed what [`network_request`] asked, else the sentence for the person.
/// Only a sentence this client knows is passed on.
pub(super) fn network_confirmed(
    offline: Option<bool>,
    answer: Result<&str, &str>,
) -> Result<(), &'static str> {
    let (expected, failure) = match offline {
        None => (NETWORK_CONTROL_READY, NETWORK_UNAVAILABLE),
        Some(true) => (NETWORK_OFFLINE, NETWORK_NOT_OFFLINE),
        Some(false) => (NETWORK_ONLINE, NETWORK_NOT_ONLINE),
    };
    match answer {
        Ok(text) if text == expected => Ok(()),
        Ok(_) => Err(failure),
        Err(CONNECTION_LOST) => Err(CONNECTION_LOST),
        Err(message) => Err(known_refusal(FLOW_NETWORK, message).unwrap_or(failure)),
    }
}

/// What to tell the person when the check before a flow's first step did not pass. The hub's own
/// sentence about a Mac that is too old is kept. A hub that does not know the steps refuses
/// them as an unknown build, so a flow that needs them says which side may be too old.
pub(crate) fn check_refusal(reason: Option<&str>, named_steps: &[&str]) -> String {
    let too_old = [
        tether_hub_link::protocol::APP_CONTROL_FLOW_REFUSED,
        NETWORK_TOO_OLD,
    ];
    if let Some(sentence) = too_old.into_iter().find(|known| reason == Some(*known)) {
        return sentence.into();
    }
    if named_steps.is_empty() {
        return "Cannot verify the build, app or host support. No steps ran.".into();
    }
    format!(
        "Cannot verify the build, app or host support. This flow uses {}, which the hub and the Mac must both be new enough for. Update them, or remove those steps. No steps ran.",
        named_steps.join(", ")
    )
}

#[derive(Default)]
pub(crate) struct FleetPolicy {
    pub build_id: Option<i64>,
    pub clear_state: bool,
    pub require_installation: bool,
}

pub(super) fn validate_fleet(flow: &super::Flow, secrets: &super::Bindings) -> Result<(), String> {
    use super::format::Action;
    for (index, step) in flow.steps.iter().enumerate() {
        if let Action::Call {
            tool: LocalTool::OpenUrl,
            args,
            ..
        } = &step.action
            && args["url"]
                .as_str()
                .is_some_and(tether_hub_link::agent::is_file_url)
        {
            return Err(format!(
                "Step {}: {} No steps ran.",
                index + 1,
                tether_hub_link::agent::APP_CONTROL_FILE_URL
            ));
        }
        let supported = match &step.action {
            Action::Assert(_)
            | Action::SetChecked(_)
            | Action::Swipe(_)
            | Action::Network { .. } => true,
            Action::Call {
                tool,
                args,
                secret: Some(name),
            } => secrets.get(name).is_some_and(|value| {
                let mut args = args.clone();
                args["text"] = json!(value);
                fleet_request(*tool, args).is_some()
            }),
            Action::Call { tool, args, .. } | Action::Touch { tool, args, .. } => {
                fleet_request(*tool, args.clone()).is_some()
            }
            Action::Scroll { args, .. } => fleet_request(LocalTool::Scroll, args.clone()).is_some(),
        };
        if !supported {
            return Err(format!(
                "Step {} is not supported on a fleet connection. No steps ran.",
                index + 1
            ));
        }
    }
    Ok(())
}

/// Start from the same one-app clear as verification. Resolving the
/// disposable target is read-only. The host must still confirm the exact
/// installed archive before preparation and approve the clear itself.
pub(crate) fn reset_capture(
    build: i64,
    cancel: &CancellationToken,
    watch: Option<usize>,
    mut call: impl FnMut(Request) -> Result<String, &'static str>,
) -> Result<CallToolResult, String> {
    let app = disposable_build(build, cancel, &mut call)?;
    connected(
        Source::Inline(json!({"app_id":app,"steps":["clear_state"]}).to_string()),
        cancel,
        watch,
        FleetPolicy {
            build_id: Some(build),
            clear_state: true,
            require_installation: true,
        },
        call,
    )
}

fn disposable_build(
    build: i64,
    cancel: &CancellationToken,
    call: &mut Exchange<'_>,
) -> Result<String, &'static str> {
    if cancel.is_cancelled() {
        return Err("Capture cancelled.");
    }
    match call(Request {
        tool: "resolve_flow_build".into(),
        arguments: Map::from_iter([
            ("buildId".into(), json!(build)),
            ("requireDisposable".into(), Value::Bool(true)),
        ]),
    }) {
        Ok(app) if tether_hub_link::agent::exact_app_id(&app) => Ok(app),
        Err(CONNECTION_LOST) => Err(CONNECTION_LOST),
        _ => Err(
            "Check the disposable profile, held session and library build. Use boot_device first if shut down. No reset attempted.",
        ),
    }
}

pub(crate) fn connected(
    source: Source,
    cancel: &CancellationToken,
    watch: Option<usize>,
    policy: FleetPolicy,
    mut call: impl FnMut(Request) -> Result<String, &'static str>,
) -> Result<CallToolResult, String> {
    let flow = reviewed_flow(source)?;
    run_connected(
        &flow,
        &Bindings::new(),
        cancel,
        watch,
        policy,
        &mut call,
        |_, _, _| Ok(()),
    )
    .map(result)
}

type Exchange<'call> = dyn FnMut(Request) -> Result<String, &'static str> + 'call;

pub(crate) const CONNECTION_LOST: &str = "The device connection ended. Call connect_device again and check the device state before repeating any input.";

pub(super) const NETWORK_FAILURE: &str = "Cannot confirm the device network. Check airplane mode, the hold and Mac host version. No steps ran.";
const CAPTURE_FAILURE: &str = "Cannot prepare capture. Check the simulator keyboard, emulator airplane mode, hold and Mac host version. No steps ran.";

pub(super) fn prepare_device(
    cancel: &CancellationToken,
    call: &mut Exchange<'_>,
    clean: bool,
) -> Result<(), &'static str> {
    let (tool, expected, failure) = if clean {
        (PREPARE_CAPTURE, CAPTURE_READY, CAPTURE_FAILURE)
    } else {
        (PREPARE_NETWORK, NETWORK_READY, NETWORK_FAILURE)
    };
    if cancel.is_cancelled() {
        return Err("Replay cancelled.");
    }
    let reply = call(Request {
        tool: tool.into(),
        arguments: Map::new(),
    });
    if cancel.is_cancelled() {
        return Err("Replay cancelled.");
    }
    match reply {
        Ok(value) if value == expected => Ok(()),
        Err(CONNECTION_LOST) => Err(CONNECTION_LOST),
        _ => Err(failure),
    }
}

fn run_connected(
    flow: &Flow,
    secrets: &Bindings,
    cancel: &CancellationToken,
    watch: Option<usize>,
    policy: FleetPolicy,
    call: &mut Exchange<'_>,
    mut observe: impl FnMut(usize, Option<bool>, &mut Exchange<'_>) -> Result<(), super::Problem>,
) -> Result<super::Case, String> {
    validate_fleet(flow, secrets)?;
    let target = flow.clear_targets().next();
    if target.is_some() && !policy.clear_state {
        return Err("Clearing app data requires --allow-clear-state. No steps ran.".into());
    }
    let app_control = flow.app_control_steps();
    let network = flow.has_network_steps();
    if target.is_some()
        || policy.build_id.is_some()
        || flow.has_launch_variables()
        || !app_control.is_empty()
        || network
    {
        if cancel.is_cancelled() {
            return Err("Replay cancelled.".into());
        }
        let mut arguments = Map::new();
        if !app_control.is_empty() {
            arguments.insert("appControl".into(), json!(true));
        }
        if network {
            arguments.insert("network".into(), json!(true));
        }
        if flow.has_launch_variables() {
            arguments.insert("requiresIos".into(), json!(true));
        }
        let verify = policy.require_installation || (target.is_some() && policy.build_id.is_some());
        if verify {
            arguments.insert("requireInstalled".into(), json!(true));
        }
        if let Some(id) = policy.build_id {
            arguments.insert("buildId".into(), json!(id));
            if let Some(app) = flow.app_id.as_deref().or(target) {
                if !flow.matches_app(app) {
                    return Err("Multiple app targets cannot match one build. No steps ran.".into());
                }
                arguments.insert("bundle_id".into(), json!(app));
            }
        }
        let check = call(Request {
            tool: "check_flow".into(),
            arguments,
        });
        if matches!(check, Err(CONNECTION_LOST)) {
            return Err(CONNECTION_LOST.into());
        }
        if check == Err(NETWORK_TOO_OLD) {
            return Err(NETWORK_TOO_OLD.into());
        }
        if verify && check.as_deref() != Ok("build-ready") {
            return Err("Cannot confirm this installation. Install the chosen build on this hold and check the host version before verifying. No reset attempted.".into());
        }
        if !verify && !matches!(check.as_deref(), Ok("flow-ready")) {
            let mut named = app_control;
            named.extend(network.then_some("network"));
            return Err(check_refusal(check.err(), &named));
        }
    }
    prepare_device(cancel, call, target.is_some())?;
    if network {
        let answer = call(network_request(None));
        network_confirmed(None, answer.as_deref().map_err(|reason| *reason))?;
    }
    let case = runner::connected(flow, cancel, secrets, |dispatch| {
        let request = match dispatch {
            runner::Dispatch::Operation(tool, args) => fleet_request(tool, args)
                .ok_or_else(|| super::Problem::environment("Unsupported fleet operation."))?,
            runner::Dispatch::Network(offline) => {
                let answer = call(network_request(Some(offline)));
                network_confirmed(Some(offline), answer.as_deref().map_err(|reason| *reason))
                    .map_err(super::Problem::environment)?;
                return Ok(String::new());
            }
            runner::Dispatch::Activity(number, step, outcome) => {
                if let Err(reason) = observe(number, outcome, call) {
                    if let Some(group) = watch
                        && outcome.is_some()
                    {
                        let mut event = live::step_event(group, number, step);
                        live::finish_event(&mut event, step, false);
                        call(Request {
                            tool: tether_hub_link::agent::ACTIVITY.into(),
                            arguments: event.as_object().unwrap().clone(),
                        })
                        .map_err(super::Problem::environment)?;
                    }
                    return Err(reason);
                }
                let Some(group) = watch else {
                    return Ok(String::new());
                };
                let mut event = live::step_event(group, number, step);
                if let Some(passed) = outcome {
                    live::finish_event(&mut event, step, passed);
                }
                Request {
                    tool: tether_hub_link::agent::ACTIVITY.into(),
                    arguments: event.as_object().unwrap().clone(),
                }
            }
        };
        call(request).map_err(|message| {
            if let Some(reason) = tether_core::tools::reach::refusal(message) {
                super::Problem::before_touch(reason)
            } else {
                super::Problem::environment(message)
            }
        })
    });
    Ok(case)
}

impl ServerHandler for Replay {
    fn get_info(&self) -> ServerConfig {
        let watch = if self.sharing.is_some() {
            " Only with explicit permission, use prepare_watch before a replay, give the user the watchUrl and include the returned watchId with run_flow. The hub and signed-in teammates can see the unredacted screen."
        } else {
            ""
        };
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("tether-replay", env!("CARGO_PKG_VERSION")))
            .with_instructions(format!("Run only reviewed flows on the operator-selected virtual device. This changes device state. Never include secrets. Explicit clear_state permanently clears one app's data with approval every time. No device-wide reset, installation or saved screenshots. Inspect effects, not just delivered input.{watch}"))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let mut schema = json!({"type":"object","additionalProperties":false,
            "properties":{
                "yaml":{"type":"string","maxLength":MAX_SOURCE,"description":"Inline flow YAML, up to 1 MiB."},
                "path":{"type":"string","maxLength":4096,"description":"Relative .yaml or .yml file below the working directory. No symlinks."}},
            "oneOf":[{"required":["yaml"]},{"required":["path"]}]});
        if self.sharing.is_some() {
            schema["properties"]["watchId"] = json!({"type":"string","format":"uuid","description":"Share this replay only, using an ID from prepare_watch. Omit to keep the screen private."});
        }
        let tool = Tool::new("run_flow", "Execute one reviewed flow with normal holds and approvals. Pass path or yaml, never both. Does not accept secrets or device overrides.", Arc::new(schema.as_object().unwrap().clone()))
            .with_annotations(ToolAnnotations::with_title("Replay Flow").read_only(false).destructive(true).idempotent(false).open_world(true));
        let mut tools = vec![tool];
        if self.sharing.is_some() {
            let empty = json!({"type":"object","properties":{},"additionalProperties":false});
            tools.push(Tool::new("prepare_watch", "Prepare a one-use watchUrl for a signed-in teammate. Replaces any unused link. Pass the separate watchId to run_flow within two minutes to share the unredacted screen. Ask first.", Arc::new(empty.as_object().unwrap().clone()))
                .with_annotations(ToolAnnotations::with_title("Prepare Live View").read_only(false).destructive(false).idempotent(false).open_world(true)));
        }
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        mut call: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let sharing = self.sharing.clone();
        let prepare = sharing.is_some()
            && call.name == "prepare_watch"
            && call.arguments.as_ref().is_none_or(|args| args.is_empty());
        let watch_id = if sharing.is_some() && call.name == "run_flow" {
            call.arguments
                .as_mut()
                .and_then(|args| args.remove("watchId"))
                .map(|value| {
                    value
                        .as_str()
                        .and_then(|text| uuid::Uuid::parse_str(text).ok())
                        .map(|id| id.to_string())
                        .ok_or_else(|| {
                            McpError::invalid_params("Pass the watchId from prepare_watch.", None)
                        })
                })
                .transpose()?
        } else {
            None
        };
        let input = if prepare {
            None
        } else {
            Some(source(&call.name, call.arguments.unwrap_or_default())?)
        };
        let permit = self
            .permit
            .clone()
            .try_acquire_owned()
            .map_err(|_| McpError::internal_error("A flow is already running.", None))?;
        let device = self.device.clone();
        let connect = self.connect.clone();
        let cancelled = context.ct.child_token();
        let _stop = cancelled.clone().drop_guard();
        let work = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let Some(input) = input else {
                return sharing.as_ref().ok_or("Live sharing is off.")?.prepare();
            };
            let watch = watch_id
                .map(|id| sharing.as_ref().ok_or("Live sharing is off.")?.claim(&id))
                .transpose()?;
            execute(input, connect, device, cancelled, watch)
        });
        let result = match tokio::time::timeout(Duration::from_secs(600), work).await {
            Ok(Ok(Ok(result))) => result,
            Ok(Ok(Err(message))) => CallToolResult::error(vec![ContentBlock::text(message)]),
            Ok(Err(_)) => return Err(McpError::internal_error("Replay stopped.", None)),
            Err(_) => {
                CallToolResult::error(vec![ContentBlock::text("Replay exceeded ten minutes.")])
            }
        };
        Ok(CallToolResponse::Complete(result))
    }
}

pub fn run(device: String, connect: Connector, hub: Option<&str>, token: Option<&str>) -> i32 {
    let sharing = if let Some(origin) = hub {
        let Some(config) = live::Config::new(origin, token, None, false) else {
            diagnostic!(
                "--watch-hub requires a valid HTTPS hub origin (HTTP only on loopback) and TETHER_HUB_API_TOKEN"
            );
            return crate::session::exit::USAGE;
        };
        Some(Arc::new(Sharing {
            config,
            prepared: Mutex::new(None),
        }))
    } else {
        None
    };
    crate::fleet_mcp::serve(
        Replay {
            sharing,
            connect,
            device,
            permit: Arc::new(Semaphore::new(1)),
        },
        MAX_SOURCE * 2,
    )
}

#[cfg(test)]
pub(crate) fn connected_online(
    source: Source,
    cancel: &CancellationToken,
    watch: Option<usize>,
    policy: FleetPolicy,
    mut call: impl FnMut(Request) -> Result<String, &'static str>,
) -> Result<CallToolResult, String> {
    let mut prepared = false;
    connected(source, cancel, watch, policy, |request| {
        if request.tool == PREPARE_NETWORK {
            assert!(request.arguments.is_empty() && !prepared);
            prepared = true;
            return Ok(NETWORK_READY.into());
        }
        assert!(prepared || request.tool == "check_flow");
        call(request)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fleet_reset_needs_opt_in_and_positive_preflight_before_even_the_first_action() {
        let source = || {
            Source::Inline("app_id: com.example.Notes\nsteps: [back, clear_state, launch]".into())
        };
        let cancel = CancellationToken::new();
        let policy = || FleetPolicy {
            clear_state: true,
            build_id: Some(7),
            require_installation: false,
        };
        assert!(
            connected(source(), &cancel, None, FleetPolicy::default(), |_| panic!(
                "not enabled"
            ))
            .is_err()
        );
        for ack in [
            Err("unsupported"),
            Ok("ok"),
            Ok(""),
            Err("mismatched build"),
            Ok("flow-ready"),
        ] {
            let result = connected(source(), &cancel, None, policy(), |request| {
                assert_eq!(request.tool, "check_flow");
                assert_eq!(
                    json!(request.arguments),
                    json!({"buildId":7,"bundle_id":"com.example.Notes","requireInstalled":true})
                );
                ack.map(str::to_owned)
            });
            assert!(result.is_err());
        }
        let mut calls = Vec::new();
        let result = connected(source(), &cancel, None, policy(), |request| {
            calls.push(request.tool.clone());
            match request.tool.as_str() {
                "check_flow" => Ok("build-ready".into()),
                PREPARE_CAPTURE => Ok(CAPTURE_READY.into()),
                "clear_app_data" => {
                    assert_eq!(
                        request.operation().unwrap().1["bundle_id"],
                        "com.example.Notes"
                    );
                    Err("not authorized")
                }
                _ => Ok(String::new()),
            }
        })
        .unwrap();
        assert_eq!(
            calls,
            ["check_flow", PREPARE_CAPTURE, "go_back", "clear_app_data"]
        );
        assert_eq!(result.is_error, Some(true));
    }

    #[test]
    fn launch_variables_require_ios_before_network_or_input_and_stay_out_of_reports() {
        let yaml = "appId: com.example.Notes\nsteps: [back, {launchApp: {env: {APP_MODE: fixture-value}}}]";
        for allowed in [false, true] {
            let mut calls = Vec::new();
            let result = connected(
                Source::Inline(yaml.into()),
                &CancellationToken::new(),
                None,
                FleetPolicy::default(),
                |request| {
                    calls.push(request.tool.clone());
                    match request.tool.as_str() {
                        "check_flow" => {
                            assert_eq!(json!(request.arguments), json!({"requiresIos":true}));
                            if !allowed {
                                return Err("unsupported");
                            }
                            Ok("flow-ready".into())
                        }
                        tether_hub_link::agent::PREPARE_NETWORK => {
                            Ok(tether_hub_link::agent::NETWORK_READY.into())
                        }
                        "go_back" => Ok("Done".into()),
                        "launch_app" => {
                            let (_, args) = request.operation().unwrap();
                            assert_eq!(args["environment"]["APP_MODE"], "fixture-value");
                            assert_eq!(args["terminate_running"], true);
                            Ok("Done".into())
                        }
                        _ => panic!("unexpected call"),
                    }
                },
            );
            if allowed {
                assert_eq!(
                    calls,
                    [
                        "check_flow",
                        tether_hub_link::agent::PREPARE_NETWORK,
                        "go_back",
                        "launch_app"
                    ]
                );
                let report = result.unwrap();
                assert_ne!(report.is_error, Some(true));
                assert!(!json!(report).to_string().contains("fixture-value"));
            } else {
                assert!(result.is_err());
                assert_eq!(calls, ["check_flow"]);
            }
        }
    }

    #[test]
    fn network_preflight_needs_a_positive_reply_and_a_live_request() {
        let source = || Source::Inline("steps: [{type: private-input}]".into());
        for reply in [
            Err("sensitive error"),
            Ok(""),
            Ok("flow-ready"),
            Ok("Done."),
        ] {
            let mut calls = 0;
            let result = connected(
                source(),
                &CancellationToken::new(),
                None,
                FleetPolicy::default(),
                |request| {
                    calls += 1;
                    assert_eq!(request.tool, PREPARE_NETWORK);
                    assert!(request.arguments.is_empty());
                    reply.map(str::to_owned)
                },
            );
            assert_eq!(calls, 1);
            assert_eq!(result.unwrap_err(), NETWORK_FAILURE);
        }
        let cancel = CancellationToken::new();
        let result = connected(source(), &cancel, None, FleetPolicy::default(), |request| {
            assert_eq!(request.tool, PREPARE_NETWORK);
            cancel.cancel();
            Ok(NETWORK_READY.into())
        });
        assert_eq!(result.unwrap_err(), "Replay cancelled.");
        assert!(
            connected(
                source(),
                &cancel,
                None,
                FleetPolicy::default(),
                |_| panic!()
            )
            .is_err()
        );
    }

    #[test]
    fn focused_field_waits_for_formatting_and_never_reports_the_private_values() {
        let field = json!({"ref":"@e1","identifier":"amount","role":"TextField","enabled":true,
            "center":{"x":30,"y":60},"focused":true,"secure":false,"value":"USD 12.00"});
        let replay = |condition: &str, elements: Value, delayed: bool| {
            let yaml = format!("steps: [{{field_value: {{{condition}}}}}]");
            let mut reads = 0;
            let result = connected_online(
                Source::Inline(yaml),
                &CancellationToken::new(),
                Some(1),
                FleetPolicy::default(),
                |request| {
                    if request.tool == tether_hub_link::agent::ACTIVITY {
                        let event = Value::Object(request.arguments);
                        assert!(
                            tether_hub_link::watch::Activity::parse(&event.to_string()).is_some()
                        );
                        assert!(!event.to_string().contains("USD"));
                        return Ok(String::new());
                    }
                    assert_eq!(request.tool, "query_ui_tree");
                    reads += 1;
                    let mut snapshot =
                        json!({"screen":{"width":390,"height":800},"elements":elements});
                    if delayed && reads == 1 {
                        snapshot["elements"][0]["value"] = json!("12");
                    }
                    Ok(snapshot.to_string())
                },
            )
            .unwrap();
            let report = json!(result).to_string();
            assert!(!report.contains("USD") && !report.contains("12.00"));
            if delayed {
                assert!(reads >= 2);
            }
            (result.is_error == Some(true), report)
        };
        assert!(
            !replay(
                "id: amount, equals: 'USD 12.00', within: 1",
                json!([field]),
                true
            )
            .0
        );
        assert!(!replay("contains: '12.00'", json!([field]), false).0);
        for condition in [
            "equals: 'USD 12', within: 0.001",
            "id: wrong, contains: USD, within: 0.001",
        ] {
            let (failed, report) = replay(condition, json!([field]), false);
            assert!(failed && report.contains("product"));
        }
        for (key, value) in [
            ("secure", json!(true)),
            ("secure", Value::Null),
            ("value", Value::Null),
            ("focused", json!(false)),
            ("role", json!("SecureTextField")),
        ] {
            let mut hidden = field.clone();
            hidden[key] = value;
            let (failed, report) = replay("contains: USD, within: 0.001", json!([hidden]), false);
            assert!(failed && report.contains("environment"));
        }
        assert!(replay("contains: USD, within: 0.001", json!([field, field]), false).0);
    }

    #[test]
    fn watch_reports_logical_steps_without_private_arguments_or_extra_query_rows() {
        let source = Source::Inline(
            "steps: [{type: private}, {key: return}, {visible: {label: private, within: 0.1}}]"
                .into(),
        );
        let mut timeline = Vec::new();
        let result = connected_online(
            source,
            &CancellationToken::new(),
            Some(3),
            FleetPolicy::default(),
            |request| {
                if request.tool == tether_hub_link::agent::ACTIVITY {
                    let event = Value::Object(request.arguments);
                    assert!(tether_hub_link::watch::Activity::parse(&event.to_string()).is_some());
                    assert!(!event.to_string().contains("private"));
                    assert!(!event.to_string().contains("return"));
                    assert_eq!(event["flow"], 3);
                    if event["action"] == "type" {
                        assert_eq!(event["characters"], 7);
                    }
                    timeline.push(json!([event["step"], event["action"], event["status"]]));
                    return Ok(String::new());
                }
                match request.tool.as_str() {
                    "type_text" | "press_key" => Ok("Done.".into()),
                    "query_ui_tree" => {
                        Ok(json!({"screen":{"width":390,"height":800},"elements":[]}).to_string())
                    }
                    _ => panic!("unexpected request"),
                }
            },
        )
        .unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(
            json!(timeline),
            json!([
                [1, "type", "running"],
                [1, "type", "passed"],
                [2, "key", "running"],
                [2, "key", "passed"],
                [3, "visible", "running"],
                [3, "visible", "failed"]
            ])
        );
    }

    #[test]
    fn sharing_failure_never_retries_or_advances_input() {
        let source = Source::Inline("steps: [{button: home}, {button: home}]".into());
        let mut inputs = 0;
        let result = connected_online(
            source,
            &CancellationToken::new(),
            Some(1),
            FleetPolicy::default(),
            |request| {
                if request.tool == tether_hub_link::agent::ACTIVITY {
                    if request.arguments["status"] == "passed" {
                        return Err("disconnected");
                    }
                } else {
                    assert_eq!(request.tool, "press_button");
                    inputs += 1;
                }
                Ok(String::new())
            },
        )
        .unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(inputs, 1);
    }

    #[test]
    fn connected_replay_checks_gesture_types_before_the_first_request() {
        for invalid in [
            "{longPressOn: {on: Save, durationMs: 875.0}}",
            "{pinch: {target: Save, scale: 1.25, duration_ms: '875'}}",
            "{pinch: {target: Save, scale: '1.25'}}",
            "{pinch: {target: Save, scale: 1.0}}",
            "{swipe: {from: [0,0], to: [1,1], duration_ms: 875.0}}",
        ] {
            let mut requests = 0;
            let result = connected(
                Source::Inline(format!("steps: [back, {invalid}]")),
                &CancellationToken::new(),
                None,
                FleetPolicy::default(),
                |_| {
                    requests += 1;
                    Err("unexpected request")
                },
            );
            assert!(result.is_err(), "{invalid}");
            assert_eq!(requests, 0, "{invalid}");
        }

        // Connected replay accepts the full tool range. The browser has a
        // shorter limit for its individual steps.
        let mut calls = Vec::new();
        let result = connected_online(
            Source::Inline("steps: [{longPressOn: {on: Save, durationMs: 30001}}, {pinch: {target: Save, scale: 1.5, duration_ms: 875}}]".into()),
            &CancellationToken::new(),
            None,
            FleetPolicy::default(),
            |request| {
                let (tool, args) = request.operation().unwrap();
                if tool == "describe_ui" {
                    return Ok(json!({"screen":{"width":400,"height":800},"elements":[{
                        "ref":"@e1","enabled":true,"center":{"x":80,"y":100},"role":"button","label":"Save"
                    }]}).to_string());
                }
                calls.push((tool, args["duration_ms"].clone()));
                if tool == "pinch" { assert_eq!(args["scale"], 1.5); }
                Ok("Done".into())
            },
        ).unwrap();
        assert_ne!(result.is_error, Some(true));
        assert_eq!(calls, [("long_press", json!(30001)), ("pinch", json!(875))]);
    }

    #[test]
    fn connected_replay_checks_the_whole_plan_before_acting() {
        for action in [
            "{type: {secret: TEST_PASSWORD}}",
            "{open_url: 'file:///etc/hosts'}",
            "{launch: {bundle_id: com.example.app, arguments: [test]}}",
            "{type: {text: hello, submit: true}}",
            "{ime_action: {key: return}}",
            "{key: {key: ime_action, modifiers: [command]}}",
            "{long_press: {target: [0.5,0.5], duration_ms: 60001}}",
            "{fold: invalid}",
        ] {
            let yaml = format!("steps: [{{button: home}}, {action}]");
            let result = connected(
                Source::Inline(yaml),
                &CancellationToken::new(),
                None,
                FleetPolicy::default(),
                |_| panic!("a device action ran before validation"),
            );
            assert!(result.is_err(), "{action}");
        }
    }

    #[test]
    fn links_and_app_ends_are_checked_on_the_hold_before_the_first_step() {
        let yaml =
            "steps: [{button: home}, {open_url: 'example://open'}, {terminate: com.example.Notes}]";
        let mut calls = Vec::new();
        let result = connected(
            Source::Inline(yaml.into()),
            &CancellationToken::new(),
            None,
            FleetPolicy::default(),
            |request| {
                calls.push(request.tool.clone());
                assert_eq!(request.tool, "check_flow");
                assert_eq!(json!(request.arguments), json!({"appControl":true}));
                Err("unsupported")
            },
        );
        let message = result.unwrap_err();
        assert_eq!(calls, ["check_flow"]);
        assert!(
            message.contains("open_url") && message.contains("terminate"),
            "{message}"
        );
        assert!(!message.contains("example://open"), "{message}");
    }

    /// Runs a flow that goes offline and then fails or not. The Mac answers each network request
    /// with `answer`.
    fn offline(
        steps: &str,
        answer: impl Fn(&Value) -> Result<&'static str, &'static str>,
    ) -> (Result<Value, String>, Vec<String>) {
        let mut calls = Vec::new();
        let result = connected(
            Source::Inline(format!("steps: [{steps}]")),
            &CancellationToken::new(),
            None,
            FleetPolicy::default(),
            |request| {
                let arguments = json!(request.arguments);
                calls.push(match request.tool.as_str() {
                    FLOW_NETWORK => format!("{FLOW_NETWORK} {arguments}"),
                    tool => tool.to_owned(),
                });
                match request.tool.as_str() {
                    "check_flow" => {
                        assert_eq!(arguments, json!({"network":true}));
                        Ok("flow-ready".into())
                    }
                    PREPARE_NETWORK => Ok(NETWORK_READY.into()),
                    FLOW_NETWORK => answer(&arguments).map(str::to_owned),
                    "go_back" => Ok("Done.".into()),
                    "press_button" => Err("The device operation failed."),
                    tool => panic!("unexpected {tool}"),
                }
            },
        );
        (result.map(|result| json!(result)), calls)
    }

    fn mac(arguments: &Value) -> Result<&'static str, &'static str> {
        Ok(match arguments.get("offline") {
            None => NETWORK_CONTROL_READY,
            Some(Value::Bool(true)) => NETWORK_OFFLINE,
            _ => NETWORK_ONLINE,
        })
    }

    #[test]
    fn a_flow_goes_offline_after_a_check_and_never_leaves_the_device_there() {
        let check = format!("{FLOW_NETWORK} {{}}");
        let cut = format!("{FLOW_NETWORK} {{\"offline\":true}}");
        let back = format!("{FLOW_NETWORK} {{\"offline\":false}}");
        for (steps, ran, passed) in [
            (
                "{network: offline}, back, {network: online}, back",
                vec![&*cut, "go_back", &*back, "go_back"],
                true,
            ),
            (
                "{network: offline}, back",
                vec![&*cut, "go_back", &*back],
                true,
            ),
            (
                "{network: offline}, {button: home}, back",
                vec![&*cut, "press_button", &*back],
                false,
            ),
        ] {
            let (result, calls) = offline(steps, mac);
            let result = result.unwrap();
            assert_eq!(result["isError"] != true, passed, "{result}");
            assert_eq!(calls[..3], ["check_flow", PREPARE_NETWORK, &*check]);
            assert_eq!(calls[3..], ran, "{steps}");
        }
    }

    #[test]
    fn a_device_that_cannot_go_offline_runs_no_step() {
        for (answer, said) in [
            (Err(NETWORK_UNAVAILABLE), NETWORK_UNAVAILABLE),
            (Err(NETWORK_LED_HERE), NETWORK_LED_HERE),
            (Err("sensitive"), NETWORK_UNAVAILABLE),
            (Ok("Done."), NETWORK_UNAVAILABLE),
            (Err(CONNECTION_LOST), CONNECTION_LOST),
        ] {
            let (result, calls) = offline("back, {network: offline}", |_| answer);
            assert_eq!(result.unwrap_err(), said);
            assert_eq!(calls.len(), 3, "{calls:?}");
        }
        // A Mac or a hub that is too old is named before the device is touched at all.
        for (answer, wants) in [
            (NETWORK_TOO_OLD, NETWORK_TOO_OLD),
            ("sensitive", "This flow uses network"),
        ] {
            let mut calls = 0;
            let result = connected(
                Source::Inline("steps: [back, {network: offline}]".into()),
                &CancellationToken::new(),
                None,
                FleetPolicy::default(),
                |request| {
                    calls += 1;
                    assert_eq!(request.tool, "check_flow");
                    Err(answer)
                },
            );
            let message = result.unwrap_err();
            assert!(message.contains(wants), "{message}");
            assert!(!message.contains("sensitive"));
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn a_network_the_mac_did_not_confirm_fails_the_flow() {
        // Not offline: the next step does not run, and the device is brought back all the same.
        let (result, calls) = offline("{network: offline}, back", |arguments| {
            if arguments["offline"] == true {
                Err(NETWORK_NOT_OFFLINE)
            } else {
                mac(arguments)
            }
        });
        let result = result.unwrap().to_string();
        assert!(result.contains(NETWORK_NOT_OFFLINE), "{result}");
        assert!(!calls.contains(&"go_back".to_owned()));
        assert!(calls.last().unwrap().ends_with("{\"offline\":false}"));

        // Every step passed, but the network had come back by itself.
        let asked = std::cell::Cell::new(0);
        let (result, calls) = offline("{network: offline}, back", |arguments| {
            if arguments["offline"] == false {
                asked.set(asked.get() + 1);
                if asked.get() == 1 {
                    return Err(NETWORK_INTERRUPTED);
                }
            }
            mac(arguments)
        });
        let result = result.unwrap();
        assert_eq!(result["isError"], true);
        assert!(result.to_string().contains(NETWORK_INTERRUPTED), "{result}");
        assert_eq!((asked.get(), calls.len()), (2, 7));
    }

    #[test]
    fn rotation_requires_a_matching_receipt_before_the_next_action() {
        for (turn, response, success) in [
            ("landscape_left", json!("Done."), false),
            ("left", json!({"orientation":"landscape_left"}), false),
            (
                "left",
                json!({"before":"portrait","orientation":"landscape_right"}),
                false,
            ),
            (
                "right",
                json!({"before":"landscape_left","orientation":"portrait"}),
                true,
            ),
            (
                "LANDSCAPE_RIGHT",
                json!({"before":"portrait","orientation":"landscape_right"}),
                true,
            ),
            (
                "landscape_left",
                json!({"before":"portrait","orientation":"landscape_right"}),
                false,
            ),
            (
                "portrait",
                json!({"before":"unknown","orientation":"portrait"}),
                false,
            ),
        ] {
            let mut calls = Vec::new();
            let source = Source::Inline(format!(
                "steps: [{{rotate: {{orientation: {turn}, timeout_ms: 550}}}}, back]"
            ));
            let result = connected_online(
                source,
                &CancellationToken::new(),
                None,
                FleetPolicy::default(),
                |request| {
                    let (tool, args) = request.operation().unwrap();
                    calls.push(tool);
                    if tool == "rotate" {
                        assert_eq!(args["timeout_ms"], 550);
                        return Ok(response.to_string());
                    }
                    Ok("Done.".into())
                },
            )
            .unwrap();
            assert_eq!(result.is_error == Some(true), !success, "{response}");
            if success {
                assert_eq!(calls, ["rotate", "go_back"]);
            } else {
                assert_eq!(calls, ["rotate"]);
                assert!(json!(result).to_string().contains("environment"));
            }
        }
    }

    #[test]
    fn connected_replay_uses_only_scoped_operations_for_gestures_and_posture() {
        let source = Source::Inline(
            r#"
steps:
  - double_tap: {id: title}
  - pinch: {target: {id: title}, scale: 1.6}
  - rotate: landscape_left
  - fold: half_open
  - scroll: {direction: down, until: {label: Ready}}
  - back
"#
            .into(),
        );
        let mut calls = Vec::new();
        let result = connected_online(source, &CancellationToken::new(), None, FleetPolicy::default(), |request| {
            let (tool, args) = request.operation().unwrap();
            if tool == "describe_ui" {
                return Ok(json!({"screen":{"width":390,"height":800},"elements":[{
                    "ref":"e1", "enabled":true,"center":{"x":50,"y":50},"role":"button","identifier":"title",
                    "label":if calls.contains(&"scroll") {"Ready"} else {"Open"}
                }]}).to_string());
            }
            calls.push(tool);
            match tool {
                "double_tap" => assert_eq!(args["ref"], "e1"),
                "pinch" => assert_eq!(json!(args), json!({"x":50.0,"y":50.0,"scale":1.6})),
                "rotate" => {
                    assert_eq!(args["orientation"], "landscape_left");
                    assert_eq!(args["timeout_ms"], 10000);
                    return Ok(json!({"before":"portrait","orientation":"landscape_left"}).to_string());
                }
                "set_device_setting" => assert_eq!(json!(args), json!({"setting":"posture","value":"half_open"})),
                "scroll" => assert_eq!(args["direction"], "down"),
                "settle" => assert_eq!(args["timeout_ms"], 1000),
                "go_back" => assert!(args.is_empty()),
                _ => panic!("unexpected tool: {tool}"),
            }
            Ok("Done.".into())
        }).unwrap();
        assert_ne!(result.is_error, Some(true));
        assert_eq!(
            calls,
            [
                "double_tap",
                "pinch",
                "rotate",
                "set_device_setting",
                "scroll",
                "settle",
                "go_back"
            ]
        );
        for args in [
            json!({"setting":"appearance","value":"dark"}),
            json!({"setting":"hinge_angle","value":100}),
        ] {
            assert!(fleet_request(LocalTool::SetDeviceSetting, args).is_none());
        }
    }

    #[test]
    fn replay_rechecks_a_covered_target_and_passes_refs_to_capable_pinch_hosts() {
        let yaml =
            "steps: [{tap: {id: open, within: 2}}, {pinch: {target: {id: open}, scale: 1.5}}]";
        let mut snapshots = 0;
        let mut touches = 0;
        let result = connected_online(Source::Inline(yaml.into()), &CancellationToken::new(), None, FleetPolicy::default(), |request| {
            let (tool, args) = request.operation().unwrap();
            if tool == "describe_ui" {
                snapshots += 1;
                return Ok(json!({"screen":{"width":300,"height":500},"pinchRef":true,"elements":[{
                    "ref":format!("@e{snapshots}"), "identifier":"open","role":"button","enabled":true,"center":{"x":50,"y":80}
                }]}).to_string());
            }
            assert_eq!(args["ref"], format!("@e{snapshots}"));
            if snapshots == 1 {
                return Err(tether_core::tools::reach::COVERED);
            }
            assert_eq!(tool, if touches == 0 {"tap"} else {"pinch"});
            assert!(!args.contains_key("x"));
            touches += 1;
            Ok(json!({"reach":"verified"}).to_string())
        }).unwrap();
        assert_ne!(result.is_error, Some(true));
        assert_eq!((snapshots, touches), (3, 2));
        assert_eq!(json!(result).to_string().matches("verified").count(), 2);
    }

    #[test]
    fn a_condition_that_became_true_while_covered_prevents_the_retry() {
        let yaml = "steps: [{tap: {id: open, within: 2}, expect: {visible: Ready}}]";
        let mut attempts = 0;
        let result = connected_online(Source::Inline(yaml.into()), &CancellationToken::new(), None, FleetPolicy::default(), |request| {
            match request.tool.as_str() {
                "query_ui_tree" => Ok(json!({"screen":{"width":300,"height":500},"elements":[{
                    "ref":"@e1", "identifier":"open","role":"button","enabled":true,"center":{"x":50,"y":80},
                    "label": if attempts == 0 {"Open"} else {"Ready"}
                }]}).to_string()),
                "tap" => { attempts += 1; Err(tether_core::tools::reach::COVERED) },
                _ => panic!("unexpected call"),
            }
        }).unwrap();
        assert_eq!(result.is_error, Some(true));
        assert!(json!(result).to_string().contains("already true"));
        assert_eq!(attempts, 1);
    }

    #[test]
    fn only_a_definite_pre_dispatch_refusal_can_retry_and_never_past_timeout() {
        for (failure, expected) in [
            ("connection dropped", "environment"),
            (tether_core::tools::reach::COVERED, "product"),
        ] {
            let mut attempts = 0;
            let result = connected_online(Source::Inline("steps: [{tap: {id: open, within: 0.005}}]".into()), &CancellationToken::new(), None, FleetPolicy::default(), |request| {
                match request.tool.as_str() {
                    "query_ui_tree" => Ok(json!({"screen":{"width":300,"height":500},"elements":[{
                        "ref":"@e1", "identifier":"open","role":"button","enabled":true,"center":{"x":50,"y":80}
                    }]}).to_string()),
                    "tap" => { attempts += 1; Err(failure) },
                    _ => panic!("unexpected call"),
                }
            }).unwrap();
            assert_eq!(result.is_error, Some(true));
            assert!(json!(result).to_string().contains(expected));
            assert_eq!(attempts, 1);
        }
    }

    #[test]
    fn interrupted_effect_checks_never_repeat_a_delivered_touch_or_run_the_next_step() {
        for failure in ["disconnect", "invalid", "cancel"] {
            let source =
                Source::Inline("steps: [{tap: Apply, expect: {gone: [{id: Apply}]}}, back]".into());
            let token = CancellationToken::new();
            let mut calls = Vec::new();
            let result = connected_online(source, &token, None, FleetPolicy::default(), |request| {
                let (tool, _) = request.operation().unwrap();
                calls.push(tool);
                match calls.as_slice() {
                    ["describe_ui"] => Ok(json!({"screen":{"width":300,"height":500},"elements":[{
                        "ref":"@e2", "identifier":"Apply","role":"button","enabled":true,"center":{"x":50,"y":80}
                    }]}).to_string()),
                    [_, "tap"] => {
                        if failure == "cancel" { token.cancel(); }
                        Ok(json!({"reach":"verified"}).to_string())
                    }
                    [_, _, "describe_ui"] if failure == "disconnect" => Err("offline"),
                    [_, _, "describe_ui"] if failure == "invalid" => Ok("{}".into()),
                    _ => panic!("unexpected call: {calls:?}"),
                }
            }).unwrap();
            assert_eq!(result.is_error, Some(true));
            assert_eq!(calls.len(), if failure == "cancel" { 2 } else { 3 });
            let report = json!(result).to_string();
            assert!(report.contains("environment") && report.contains("verified"));
            assert!(!report.contains("confirmed"));
        }
    }

    #[test]
    fn visible_checked_reads_one_control_twice_without_sending_input() {
        let replay = |step: &str, screens: &[Value]| {
            let mut reads = 0;
            let result = connected_online(
                Source::Inline(format!("steps: [{{{step}}}]")),
                &CancellationToken::new(),
                None,
                FleetPolicy::default(),
                |request| {
                    assert_eq!(request.tool, "query_ui_tree");
                    let elements = &screens[reads.min(screens.len() - 1)];
                    reads += 1;
                    Ok(
                        json!({"screen":{"width":320,"height":580},"elements":elements})
                            .to_string(),
                    )
                },
            )
            .unwrap();
            let report = json!(result).to_string();
            assert!(!report.contains("Private name"));
            (result.is_error == Some(true), reads, report)
        };
        let mut off = json!({"ref":"@e1","identifier":"sound","label":"Private name","role":"Switch",
            "enabled":true,"center":{"x":50,"y":40},"checked":false});
        let mut on = off.clone();
        on["checked"] = json!(true);
        let mut old = off.clone();
        old.as_object_mut().unwrap().remove("checked");
        old["value"] = json!("0");
        let check = "visible: {id: sound, checked: false}";
        // A default at launch, followed by two readings of the restored state.
        let (failed, reads, report) = replay(
            "assertVisible: {id: sound, checked: true}",
            &[json!([off]), json!([on]), json!([on])],
        );
        assert!(!failed, "{report}");
        assert_eq!(reads, 3);
        let (failed, reads, _) = replay(check, &[json!([off])]);
        assert!(!failed);
        assert_eq!(reads, 2);
        // A single matching observation inside a short deadline is insufficient.
        let (failed, reads, report) = replay(
            "visible: {id: sound, checked: false, within: 0.05}",
            &[json!([off])],
        );
        assert!(failed && report.contains("settle"), "{report}");
        assert_eq!(reads, 1);
        let (failed, _, report) = replay(
            "visible: {id: sound, checked: false, within: 0.5}",
            &[json!([off]), json!([on])],
        );
        assert!(failed && report.contains("product"), "{report}");
        for rows in [json!([old]), json!([off, on])] {
            for step in [
                check,
                "tap: {id: other}, expect: {visible: {id: sound, checked: false}}",
            ] {
                let mut rows = rows.clone();
                rows.as_array_mut()
                    .unwrap()
                    .push(json!({"ref":"@e3","identifier":"other",
                    "role":"Button","enabled":true,"center":{"x":50,"y":200}}));
                let (failed, reads, report) = replay(step, &[rows, json!([off])]);
                assert!(failed && report.contains("environment"), "{report}");
                assert_eq!(reads, 1);
            }
        }
        let (failed, reads, _) = replay("visible: {id: sound}", &[json!([off, on])]);
        assert!(!failed);
        assert_eq!(reads, 1);
        off["ref"] = json!("@e2");
        off["center"]["y"] = json!(120);
        let (failed, reads, _) = replay(
            "visible: {id: sound, index: 1, checked: false}",
            &[json!([on, off])],
        );
        assert!(!failed);
        assert_eq!(reads, 2);
        for item in [&mut off, &mut on] {
            item.as_object_mut().unwrap().remove("identifier");
            item.as_object_mut().unwrap().remove("label");
        }
        let indexed = "visible: {role: switch, index: 1, checked: false}";
        let (failed, _, _) = replay(indexed, &[json!([on, off])]);
        assert!(!failed);
        let (failed, reads, report) = replay(indexed, &[json!([off, on]), json!([on, off])]);
        assert!(failed && report.contains("control changed"), "{report}");
        assert_eq!(reads, 2);
    }

    #[test]
    fn a_checked_expectation_keeps_the_row_chosen_before_the_touch() {
        let yaml = "steps: [{tap: {id: sync}, expect: {assertVisible: {role: switch, index: 0, checked: true}}}]";
        for (already, replaced, expected) in [
            (false, false, (3, 1)),
            (true, false, (1, 0)),
            (false, true, (2, 1)),
        ] {
            let mut reads = 0;
            let mut presses = 0;
            let result = connected_online(
                Source::Inline(yaml.into()), &CancellationToken::new(), None,
                FleetPolicy::default(), |request| {
                    if request.tool == "tap" {
                        presses += 1;
                        return Ok(String::new());
                    }
                    assert_eq!(request.tool, "query_ui_tree");
                    reads += 1;
                    let name = if replaced && presses > 0 { "other" } else { "sound" };
                    Ok(json!({"screen":{"width":320,"height":580},"elements":[
                        {"ref":"@e1","identifier":"sync","enabled":true,"center":{"x":50,"y":40},"role":"Button"},
                        {"ref":"@e2","identifier":name,"enabled":true,"center":{"x":50,"y":90},"role":"Switch","checked":already || presses > 0}
                    ]}).to_string())
                },
            ).unwrap();
            let report = json!(result).to_string();
            assert_eq!((reads, presses), expected, "{report}");
            assert_eq!(
                result.is_error == Some(true),
                already || replaced,
                "{report}"
            );
            let message = if already {
                "already true"
            } else if replaced {
                "control changed"
            } else {
                "confirmed"
            };
            assert!(report.contains(message), "{report}");
        }
    }

    #[test]
    fn expected_effects_must_coexist_on_one_screen_after_a_single_touch() {
        let yaml = r#"
steps:
  - long_press: {target: {id: sound}, duration_ms: 700}
    expect:
      appear: [{id: sound, checked: true, selected: false}, {text: 'Sávéd', role: text}]
      gone: [{text: Pending}, {id: sound, checked: false}]
"#;
        let mut reads = 0;
        let mut presses = 0;
        let result = connected_online(Source::Inline(yaml.into()), &CancellationToken::new(), None, FleetPolicy::default(), |request| {
            let (tool, args) = request.operation().unwrap();
            if tool == "long_press" {
                assert_eq!(reads, 1);
                assert_eq!(args["duration_ms"], 700);
                presses += 1;
                return Ok(String::new());
            }
            assert_eq!(tool, "describe_ui");
            reads += 1;
            assert!(reads <= 5);
            Ok(json!({"screen":{"width":320,"height":580},"elements":[
                {"ref":"@e1","identifier":"sound","enabled":true,"center":{"x":50,"y":40},"role":"Switch","checked": reads != 3, "selected":false},
                {"ref":"@e2","enabled":false,"center":{"x":50,"y":140},"role":"AXStaticText","label":match reads {1 => "Loading", 2 => "Saved", _ => "Sávéd"}},
                {"ref":"@e3","enabled":true,"center":{"x":50,"y":240},"role":"Button","label":if reads == 4 {"Pending"} else {"Sávéd"}}
            ]}).to_string())
        }).unwrap();
        assert_ne!(result.is_error, Some(true));
        assert_eq!((reads, presses), (5, 1));
        let report = json!(result).to_string();
        assert!(report.contains("confirmed"));
        assert!(!report.contains("Sávéd"));
    }

    #[test]
    fn missing_state_on_older_hosts_is_not_an_unchecked_or_unselected_element() {
        for field in ["checked", "selected"] {
            for list in ["appear", "gone"] {
                let yaml = format!(
                    "steps: [{{tap: test, expect: {{{list}: [{{id: test, {field}: false}}]}}}}]"
                );
                let result = connected_online(Source::Inline(yaml), &CancellationToken::new(), None, FleetPolicy::default(), |request| {
                    assert_eq!(request.tool, "query_ui_tree");
                    Ok(json!({"screen":{"width":320,"height":580},"elements":[
                        {"ref":"@e1","identifier":"test","enabled":true,"center":{"x":50,"y":40},"role":"Switch", "value":"0"}
                    ]}).to_string())
                }).unwrap();
                assert_eq!(result.is_error, Some(true));
                let report = json!(result).to_string();
                assert!(report.contains("environment") && report.contains("did not report"));
            }
        }
    }

    #[test]
    fn connected_replay_resolves_refs_and_checks_effects_without_echoing_input() {
        let yaml = "steps: [{tap: {id: title}, expect: {visible: Ready}}, {type: sample-input}, {long_press: {target: [0.3, 0.4], duration_ms: 600}}]";
        let mut calls = Vec::new();
        let result = connected_online(Source::Inline(yaml.into()), &CancellationToken::new(), None, FleetPolicy::default(), |request| {
            let (tool, args) = request.operation().unwrap();
            assert!(!args.contains_key("device"));
            calls.push(tool);
            match tool {
                "describe_ui" => return Ok(json!({"screen":{"width":390,"height":800},"elements":[{
                    "ref":"e1", "enabled":true,"center":{"x":50,"y":50},"role":"button","identifier":"title",
                    "label":if calls.contains(&"tap") {"Ready"} else {"Open"}
                }]}).to_string()),
                "tap" => assert_eq!(args["ref"], "e1"),
                "long_press" => assert_eq!(args["duration_ms"],600),
                "type_text" => assert_eq!(args["text"],"sample-input"),
                _ => panic!("unexpected action"),
            }
            Ok("Done.".into())
        }).unwrap();
        assert_eq!(
            calls,
            [
                "describe_ui",
                "tap",
                "describe_ui",
                "type_text",
                "describe_ui",
                "describe_ui",
                "long_press"
            ]
        );
        let report = json!(result).to_string();
        assert!(report.contains("confirmed"));
        assert!(report.contains("unchecked"));
        assert!(report.contains("delivered"));
        assert!(!report.contains("sample-input"));
    }
}
