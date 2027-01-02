pub(super) mod junit;
pub use junit::import_junit;

use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use http::StatusCode;
use serde_json::{Value, json};
use tether_hub_link::refusal::Code;
use tokio_util::sync::CancellationToken;

use super::{Case, Flow};
use crate::devices::Row;
use crate::http_client::{HttpClient, SCREENSHOT_LIMIT, UploadGuard};
use crate::problem::Problem;
use crate::remote_connect::RemoteUrl;
use crate::render;
use crate::session::exit;
use crate::spec::Parsed;

const RUNS: &str = "/api/v1/runs";
const CI_FIELDS: [(&str, &str, usize); 3] = [
    ("ci-provider", "provider", 50),
    ("ci-branch", "branch", 500),
    ("ci-commit", "commit", 100),
];

#[derive(Default)]
pub struct Recording {
    pub(super) release_unconfirmed: bool,
    pub(super) signals: Option<super::fleet::Signals>,
    pub live: Option<super::live::Config>,
    pub ci: bool,
    automatic: bool,
    share_live: bool,
    run: Option<Run>,
    failed: bool,
    reporting: Option<Reporting>,
    share_selectors: bool,
    share_screenshots: bool,
    videos: Option<super::video::Uploads>,
    upload_stop: CancellationToken,
    /// Cancelled when an app got variables of the hub in a run that did not begin private. What
    /// is reported from then on is what a private run reports.
    pub(super) exposed: CancellationToken,
}

/// What became of the hub's record of a run that was meant to be recorded. Written to the JSON
/// report as a fixed word, so a CI script can act on it without reading any private text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reporting {
    Recorded,
    /// The run exists on the hub, but a later report did not reach it.
    Incomplete,
    /// The hub did not accept the run token (HTTP 401).
    TokenRefused,
    /// The run token may not record runs (HTTP 403).
    TokenNotAllowed,
    /// The hub could not be reached, its certificate was not accepted, or it failed.
    Failed,
    /// More flows than the hub records in one run.
    Skipped,
}

impl Reporting {
    fn after(error: &Problem) -> Self {
        match error.status {
            Some(401) => Self::TokenRefused,
            Some(403) => Self::TokenNotAllowed,
            _ => Self::Failed,
        }
    }

    pub(super) fn code(self) -> &'static str {
        match self {
            Self::Recorded => "recorded",
            Self::Incomplete => "incomplete",
            Self::TokenRefused => "token_refused",
            Self::TokenNotAllowed => "token_not_allowed",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }

    /// One sentence for the summary and the terminal: what happened and what to do. Names no
    /// origin, run or file.
    pub(super) fn sentence(self, automatic: bool) -> &'static str {
        match (self, automatic) {
            (Self::Recorded, _) => "The hub recorded this run.",
            (Self::Incomplete, _) => {
                "The hub's record of this run is incomplete: a report did not reach it. The results here are complete."
            }
            (Self::TokenRefused, true) => {
                "The hub did not record this run: it did not accept TETHER_HUB_RUN_TOKEN (wrong, expired or revoked). Create a Build write token in the hub's Settings ▸ Tokens."
            }
            (Self::TokenNotAllowed, true) => {
                "The hub did not record this run: TETHER_HUB_RUN_TOKEN may not record runs. Use a Build write token from the hub's Settings ▸ Tokens."
            }
            (Self::TokenRefused, false) => {
                "The hub did not record this run: it did not accept the token (wrong, expired or revoked). Create a Build write token in the hub's Settings ▸ Tokens."
            }
            (Self::TokenNotAllowed, false) => {
                "The hub did not record this run: the token may not record runs. Use a Build write token from the hub's Settings ▸ Tokens."
            }
            (Self::Failed, _) => {
                "The hub did not record this run: it could not be reached, its certificate was not accepted, or it failed. Check with tether-fleet doctor hub --hub <origin>."
            }
            (Self::Skipped, _) => {
                "The hub did not record this run: it records up to 500 flows in one run."
            }
        }
    }
}

pub(super) fn screen(result: Option<&Value>) -> Result<(Vec<u8>, &'static str), &'static str> {
    let image = result
        .and_then(|result| render::blocks(result, "image").next())
        .ok_or("not-taken")?;
    let data = image["data"].as_str().ok_or("not-image")?;
    if data.len() > SCREENSHOT_LIMIT.div_ceil(3) * 4 {
        return Err("too-large");
    }
    let bytes = STANDARD.decode(data).map_err(|_| "not-image")?;
    if bytes.len() > SCREENSHOT_LIMIT {
        return Err("too-large");
    }
    let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else {
        return Err("not-image");
    };
    Ok((bytes, mime))
}

struct Run {
    client: Arc<HttpClient>,
    // Disconnecting the channel ends the reporting thread, including on errors.
    heartbeat: Option<mpsc::Sender<()>>,
    id: String,
    private: bool,
    /// The hub took the results that were sent with the list of flows.
    results_stored: bool,
}

pub(super) fn label(text: &str) -> bool {
    !text.trim().is_empty()
        && text.len() <= 500
        && text
            .chars()
            .all(|letter| letter.is_alphanumeric() || " ._-".contains(letter))
}

fn description(index: usize, flow: &Flow, private: bool) -> Value {
    let mut entry = json!({"name": format!("Flow {}", index + 1)});
    if !private {
        if let Some(file) = Path::new(&flow.file)
            .file_name()
            .and_then(|file| file.to_str())
            .filter(|file| label(file))
        {
            entry["file"] = json!(file);
            entry["name"] = json!(file);
        }
        if label(&flow.name) {
            entry["name"] = json!(flow.name);
        }
    }
    entry
}

/// The report of a flow that does not run.
fn skipped(case: &Case) -> Value {
    json!({
        "status": case.status, "durationMs": case.duration_ms, "steps": [],
        "skipReason": case.skip_reason,
    })
}

/// Takes the results out of a list of flows. Returns whether there were any.
fn drop_results(body: &mut Value) -> bool {
    let mut dropped = false;
    for flow in body["flows"].as_array_mut().into_iter().flatten() {
        dropped |= (flow.as_object_mut()).is_some_and(|flow| flow.remove("result").is_some());
    }
    dropped
}

/// The largest list of flows that is sent with its results. A request has ten seconds to arrive
/// whole, also over a slow link, so this is well below what the hub takes.
const LISTED_RESULTS_LIMIT: usize = 256 * 1024;

/// A list of flows as it is sent: without the results when they make it large. Each is then posted
/// on its own.
fn fitted(mut body: Value) -> Value {
    if body.to_string().len() > LISTED_RESULTS_LIMIT {
        drop_results(&mut body);
    }
    body
}

pub(super) fn filter_build(
    parsed: &Parsed,
    token: Option<&str>,
    flows: &mut [Flow],
) -> Result<(), String> {
    let (Some(raw), Some(value)) = (parsed.value("record-hub"), parsed.value("build-id")) else {
        return Ok(());
    };
    if parsed.positionals[0] != "run"
        || parsed.values("record-hub").len() != 1
        || !flows.iter().any(|flow| {
            !flow.skip && (flow.app_id.is_some() || flow.clear_targets().next().is_some())
        })
    {
        return Ok(());
    }
    let id = value
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or("--build-id needs a positive integer")?;
    let client = HttpClient::hub(raw, "--record-hub", token)?;
    let data = client
        .get_hub(
            &format!("/api/v1/builds/{id}"),
            "application/json",
            1024 * 1024,
        )
        .map_err(|error| format!("cannot verify build {id}: {error}"))?;
    let build: Value = serde_json::from_slice(&data).map_err(|_| "invalid build metadata")?;
    let bundle = build["bundle_id"]
        .as_str()
        .filter(|bundle| build["id"] == id && tether_core::tools::call::exact_app_id(bundle))
        .ok_or("cannot verify the build's app ID")?;
    for (index, flow) in flows.iter_mut().enumerate() {
        if !flow.skip && !flow.matches_app(bundle) {
            flow.skip = true;
            diagnostic!("skipped flow {}: app does not match build {id}", index + 1);
        }
    }
    Ok(())
}

pub(super) fn metadata(parsed: &Parsed) -> Result<Value, String> {
    let client = if crate::command_name() == "tether-fleet" {
        "tether-fleet"
    } else {
        "tether-cli"
    };
    let mut body = json!({"client": format!("{client}/{}", env!("CARGO_PKG_VERSION"))});
    if let Some(value) = parsed.value("build-id").or_else(|| parsed.value("build")) {
        let id = value
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or("--build-id needs a positive integer")?;
        body["buildId"] = json!(id);
    }
    for (option, key, limit) in CI_FIELDS {
        if let Some(value) = parsed.value(option) {
            if value.is_empty()
                || value.len() > limit
                || value.starts_with(['/', '.'])
                || value.contains("..")
                || !value.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric()
                        || b"-_.".contains(&byte)
                        || (key == "branch" && byte == b'/')
                })
            {
                return Err(format!(
                    "invalid --{option}; use a short, public CI identifier"
                ));
            }
            body["ci"][key] = json!(value);
        }
    }
    if let Some(raw) = parsed.value("ci-job-url") {
        let url = RemoteUrl::parse(raw)
            .ok()
            .filter(|url| url.tls() && raw.len() <= 2048)
            .ok_or(
                "--ci-job-url needs a public HTTPS URL without credentials, query or fragment",
            )?;
        body["ci"]["jobUrl"] = json!(url.url());
    }
    Ok(body)
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn incomplete_report(code: i32, interruption: Option<&str>) -> Value {
    const INCOMPLETE: &str = "The Fleet report is incomplete.";
    let message = match interruption {
        Some(reason) => format!("{reason} {INCOMPLETE}"),
        None => INCOMPLETE.to_owned(),
    };
    json!({
        "status":"aborted","exitCode":code,"failureKind":"environment","errorMessage":message
    })
}

impl Run {
    /// Creates the run on the hub, or says why it could not, with the hub's refusal when it
    /// refused the token.
    fn create(
        client: HttpClient,
        mut body: Value,
        private: bool,
    ) -> Result<Self, (Reporting, String)> {
        body["heartbeat"] = json!(true);
        body = fitted(body);
        let send = |body: &Value| {
            client.post_hub(RUNS, body.to_string().into_bytes(), StatusCode::CREATED)
        };
        let bytes = match send(&body) {
            // The hub cannot tell yet which device the results are about. It may once a flow
            // has started, so they are posted one by one.
            Err(error) if error.is(Code::NothingKept) && drop_results(&mut body) => send(&body),
            sent => sent,
        }
        .map_err(|error| (Reporting::after(&error), error.into()))?;
        let failed = |message: &str| (Reporting::Failed, message.to_owned());
        let response: Value =
            serde_json::from_slice(&bytes).map_err(|_| failed("invalid JSON response"))?;
        let id = response["id"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or_else(|| failed("invalid run id"))?;
        let mut run = Self {
            client: Arc::new(client),
            heartbeat: None,
            id: id.to_owned(),
            private,
            results_stored: response["resultsStored"] == true,
        };
        if body["deferredCases"] == true && response["deferredCases"] != true {
            return Err(failed(&run.abort(
                "Update the Fleet hub to report test cases from a running command.",
                None,
            )));
        }
        if response["heartbeat"] == true {
            run.start_heartbeat(Duration::from_secs(30))
                .map_err(|_| failed(&run.abort("Could not start Fleet run reporting.", None)))?;
        }
        Ok(run)
    }

    fn start_heartbeat(&mut self, period: Duration) -> std::io::Result<()> {
        let (stop, receive) = mpsc::channel();
        let client = Arc::clone(&self.client);
        let path = format!("{RUNS}/{}/heartbeat", self.id);
        std::thread::Builder::new()
            .name("fleet-run-heartbeat".into())
            .spawn(move || {
                // Heartbeats carry no action or result. A transient loss may
                // recover on the next tick. The hub rejects expired reports.
                while let Err(mpsc::RecvTimeoutError::Timeout) = receive.recv_timeout(period) {
                    let _ = client.post_hub(&path, b"{}".to_vec(), StatusCode::OK);
                }
            })?;
        self.heartbeat = Some(stop);
        Ok(())
    }

    fn abort(&self, message: &str, command: Option<&junit::CommandResult<'_>>) -> String {
        // Only the runner's fixed interruption and cleanup details belong in Runs.
        // Keep the publication error local, even when a case has a shared message.
        let code = command.map_or(exit::USAGE, junit::CommandResult::abort_code);
        let interruption = command.and_then(|cmd| cmd.interruption.as_deref());
        let closed = self
            .post("finish", incomplete_report(code, interruption))
            .is_ok();
        let state = if closed {
            "aborted"
        } else {
            "could not be closed"
        };
        format!("Run {} {state}: {message}", self.id)
    }

    /// Replaces the external command with its test cases and, if the hub takes them, results.
    fn cases(&mut self, flows: Value, guard: &UploadGuard) -> Result<(), String> {
        let response = self.post_until("cases", fitted(json!({"flows": flows})), Some(guard))?;
        self.results_stored = response["resultsStored"] == true;
        Ok(())
    }

    fn post(&self, suffix: &str, body: Value) -> Result<Value, String> {
        self.post_until(suffix, body, None)
    }

    fn post_until(
        &self,
        suffix: &str,
        body: Value,
        guard: Option<&UploadGuard>,
    ) -> Result<Value, String> {
        let path = format!("{RUNS}/{}/{suffix}", self.id);
        let bytes = self.client.post_hub_until(
            &path,
            body.to_string().into_bytes(),
            StatusCode::OK,
            guard,
        )?;
        Self::acknowledge(&bytes)
    }

    fn result(&self, index: usize, body: Value) -> Result<(), String> {
        self.result_until(index, body, None)
    }

    fn result_until(
        &self,
        index: usize,
        body: Value,
        guard: Option<&UploadGuard>,
    ) -> Result<(), String> {
        let path = format!("{RUNS}/{}/flows/{index}", self.id);
        let bytes = body.to_string().into_bytes();
        if bytes.len() > 4 * 1024 * 1024 {
            return Err("flow result exceeds 4 MiB".into());
        }
        let response =
            self.client
                .post_hub_bytes(&path, bytes, "application/json", StatusCode::OK, guard)?;
        Self::acknowledge(&response).map(drop)
    }

    fn upload(
        &self,
        index: usize,
        image: Vec<u8>,
        mime: &'static str,
        guard: &UploadGuard,
        still_held: impl FnMut() -> bool,
    ) -> Result<(), String> {
        let path = format!("{RUNS}/{}/flows/{index}/screenshot", self.id);
        let bytes = self.client.post_hub_bytes_while(
            &path,
            image,
            mime,
            StatusCode::OK,
            Some(guard),
            still_held,
        )?;
        Self::acknowledge(&bytes).map(drop)
    }

    fn acknowledge(bytes: &[u8]) -> Result<Value, String> {
        let response: Value = serde_json::from_slice(bytes).map_err(|_| "invalid JSON response")?;
        if response["ok"] != true {
            return Err("missing acknowledgement".into());
        }
        if response["watchLinked"] == false {
            diagnostic!(
                "live view not linked to the run; check that both tokens belong to the same member"
            );
        }
        Ok(response)
    }

    fn device(&self, body: &mut Value, device: &Row) {
        if !self.private && label(&device.id) {
            body["deviceId"] = json!(device.id);
        }
    }
}

impl Recording {
    pub(super) fn run_id(&self) -> Option<&str> {
        self.run.as_ref().map(|run| run.id.as_str())
    }

    pub fn begin(
        parsed: &Parsed,
        flows: &[Flow],
        cases: &[Case],
        token: Option<&str>,
        private: bool,
        tier: Option<&tether_hub_link::agent::services::ServiceTier>,
        upload_stop: Option<&CancellationToken>,
    ) -> Result<Self, String> {
        let fleet = parsed.value("hub");
        let ci = parsed.value("summary").is_some()
            || parsed.value("ci-job-url").is_some()
            || CI_FIELDS
                .iter()
                .any(|(name, _, _)| parsed.value(name).is_some())
            || ["CI", "JENKINS_URL", "TF_BUILD"]
                .iter()
                .any(|key| std::env::var_os(key).is_some());
        let Some(raw) = parsed
            .value("record-hub")
            .or(fleet.filter(|_| token.is_some()))
        else {
            for flag in [
                "share-selectors",
                "share-screenshots",
                "share-live",
                "share-video",
            ] {
                if flag == "share-live" && fleet.is_some() {
                    continue;
                }
                if parsed.has(flag) {
                    return Err(format!(
                        "--{flag} requires --record-hub or fleet reporting with TETHER_HUB_RUN_TOKEN"
                    ));
                }
            }
            if parsed.value("build-id").is_some()
                || parsed.value("ci-job-url").is_some()
                || CI_FIELDS
                    .iter()
                    .any(|(name, _, _)| parsed.value(name).is_some())
            {
                return Err(
                    "--build-id requires --record-hub; CI fields require run reporting".into(),
                );
            }
            return Ok(Self {
                ci,
                ..Self::default()
            });
        };
        if fleet.is_none()
            && (parsed.positionals[0] != "run" || parsed.values("record-hub").len() != 1)
        {
            return Err("pass --record-hub once, with flow run only".into());
        }
        if flows.len() > 500 {
            if fleet.is_some() {
                diagnostic!("skipped automatic reporting; the hub accepts up to 500 flows");
                return Ok(Self {
                    ci,
                    automatic: true,
                    reporting: Some(Reporting::Skipped),
                    ..Self::default()
                });
            }
            return Err("--record-hub accepts up to 500 flows".into());
        }
        let client = if fleet.is_some() {
            HttpClient::hub(raw, "--hub", token).map_err(|_| "invalid TETHER_HUB_RUN_TOKEN")?
        } else {
            HttpClient::hub(raw, "--record-hub", token)?
        };
        let mut body = metadata(parsed)?;
        if let Some(tier) = tier {
            body["serviceTier"] = json!(tier);
        }
        body["flows"] = (flows.iter().zip(cases).enumerate())
            .map(|(index, (flow, case))| {
                let mut entry = description(index, flow, private);
                if case.status == "skipped" {
                    entry["result"] = skipped(case);
                }
                entry
            })
            .collect();
        let mut recording = Self {
            ci,
            automatic: fleet.is_some(),
            share_live: fleet.is_some() && parsed.has("share-live") && !private,
            share_selectors: parsed.has("share-selectors") && !private,
            share_screenshots: parsed.has("share-screenshots") && !private,
            upload_stop: upload_stop
                .map(CancellationToken::child_token)
                .unwrap_or_default(),
            ..Self::default()
        };
        match Run::create(client, body, private) {
            Ok(run) => {
                if fleet.is_some() && parsed.has("share-video") {
                    if private {
                        diagnostic!("video sharing disabled because a flow uses secrets");
                    } else {
                        recording.videos = super::video::Uploads::start(
                            raw,
                            token,
                            run.id.clone(),
                            recording.upload_guard(),
                        );
                        if recording.videos.is_none() {
                            diagnostic!("could not start flow video uploads");
                        }
                    }
                }
                if fleet.is_none() && parsed.has("share-live") {
                    if private {
                        diagnostic!("live sharing disabled because a flow uses secrets");
                    } else {
                        recording.live = super::live::Config::new(raw, token, Some(&run.id), ci);
                        recording.share_live = recording.live.is_some();
                        if recording.live.is_none() {
                            diagnostic!("could not initialize live sharing");
                        }
                    }
                }
                if ci {
                    diagnostic!("fleet run {}", run.id);
                } else {
                    diagnostic!("fleet run {}/?run={}#runs", run.client.hub_origin(), run.id);
                }
                recording.run = Some(run);
                recording.reporting = Some(Reporting::Recorded);
            }
            Err((reporting, message)) => {
                recording.error("create run", message);
                recording.reporting = Some(reporting);
            }
        }
        Ok(recording)
    }

    fn error(&mut self, action: &str, message: String) {
        diagnostic!("hub reporting failed ({action}): {message}");
        self.failed = true;
        if self.reporting == Some(Reporting::Recorded) {
            self.reporting = Some(Reporting::Incomplete);
        }
    }

    pub(super) fn automatic(&self) -> bool {
        self.automatic
    }

    fn signal_code(&self) -> Option<i32> {
        self.signals.as_ref().and_then(super::fleet::Signals::code)
    }

    fn active(&self) -> Option<&Run> {
        self.run
            .as_ref()
            .filter(|_| !self.failed && self.signal_code().is_none())
    }

    /// Whether the hub gets the outcome of this run only, without names of devices, selectors,
    /// expectations, pictures or videos.
    fn private(&self) -> bool {
        self.exposed.is_cancelled() || self.run.as_ref().is_none_or(|run| run.private)
    }

    fn upload_guard(&self) -> UploadGuard {
        UploadGuard {
            run: self.upload_stop.clone(),
            withheld: self.exposed.clone(),
            ..Default::default()
        }
    }

    pub fn device(&mut self, slot: usize, device: &Row, watch_id: Option<&str>) {
        let Some(run) = self.active() else {
            return;
        };
        let private = self.private();
        let mut body = json!({"sessionId":format!("{}-{slot}",run.id), "platform":device.platform, "cold":device.is_shut_down()});
        if !private {
            run.device(&mut body, device);
        }
        if let Some(id) = watch_id.filter(|_| self.share_live && !private) {
            body["watchId"] = json!(id);
        }
        if !private && label(&device.name) && device.name.len() <= 200 {
            body["deviceName"] = json!(device.name);
        }
        if let Err(message) = run.post("device", body) {
            self.error("report device", message);
        }
    }

    pub fn start(&mut self, index: usize, slot: usize, device: &Row) {
        let Some(run) = self.active() else {
            return;
        };
        let mut body = json!({"sessionId":format!("{}-{slot}", run.id)});
        let private = self.private();
        if self.share_live && !private && label(&device.name) && device.name.len() <= 200 {
            body["deviceName"] = json!(device.name);
        }
        if !private {
            run.device(&mut body, device);
        }
        if let Err(message) = run.post(&format!("flows/{index}/start"), body) {
            self.error("start flow", message);
        }
    }

    pub(super) fn video(&self, lost_hold: &CancellationToken) -> Option<super::video::Publisher> {
        self.active()
            .filter(|_| !self.private() && !lost_hold.is_cancelled())?;
        self.videos
            .as_ref()
            .map(|videos| videos.publisher.for_hold(lost_hold))
    }

    pub fn capture_screen(&self) -> bool {
        self.share_screenshots && !self.private() && self.active().is_some()
    }

    pub fn result(
        &mut self,
        index: usize,
        case: &Case,
        device: Option<&Row>,
        screenshot: Option<&Value>,
    ) {
        self.result_while_held(index, case, device, screenshot, || true);
    }

    pub(super) fn result_while_held(
        &mut self,
        index: usize,
        case: &Case,
        device: Option<&Row>,
        screenshot: Option<&Value>,
        still_held: impl FnMut() -> bool,
    ) {
        let Some(run) = self.active() else {
            return;
        };
        if case.status == "skipped" {
            if !run.results_stored
                && let Err(message) = run.result(index, skipped(case))
            {
                self.error("report flow", message);
            }
            return;
        }
        let private = self.private();
        let reached = case.reached_steps();
        let steps: Vec<_> = reached.iter().enumerate().map(|(index, step)| {
            let mut entry = json!({"index":index, "name":step.name, "status":step.status, "durationMs":step.duration_ms});
            // Even a receipt would distinguish an unchanged private switch from a press.
            let switch = matches!(step.name.as_str(), "turn_on" | "turn_off");
            if private && switch {
                return entry;
            }
            if let Some(reach) = step.evidence.reach {
                entry["reach"] = json!(reach);
                if reach == "unchecked" {
                    entry["reachNote"] = json!("The device did not verify which element received the touch.");
                }
            }
            if switch
                && let Some(change @ ("already_satisfied" | "changed" | "refused" | "failed" | "uncertain")) = step.evidence.state_change
            {
                entry["stateChange"] = json!(change);
            }
            if let Some(effect) = step.evidence.effect {
                entry["effect"] = json!(effect);
            }
            if let Some(message) = step.evidence.message {
                entry["message"] = json!(message);
            } else if let Some(note) = &step.note {
                entry["message"] = json!(note);
            }
            if !private && !step.evidence.expectations.is_empty() {
                let mut checks = step.evidence.expectations.clone();
                if self.share_selectors {
                    for (check, expected) in checks.iter_mut().zip(&step.evidence.expected) {
                        if !expected.is_null() {
                            check["expected"] = expected.clone();
                        }
                    }
                }
                entry["expectations"] = json!(checks);
                if !step.evidence.remove_lines.is_empty() {
                    entry["removeLines"] = json!(step.evidence.remove_lines);
                }
            }
            entry
        }).collect();
        let mut body = json!({"status":case.status, "durationMs":case.duration_ms, "steps":steps});
        if !case.attempts.is_empty() {
            body["attempts"] = case.attempts.iter().map(|attempt| json!({
                "outcome":attempt.outcome,"durationMs":attempt.duration_ms,"steps":attempt.steps
            })).collect();
        }
        if case.video_pending {
            body["videoPending"] = json!(true);
        }
        if let Some(device) = device {
            if !private {
                run.device(&mut body, device);
            }
            if matches!(
                device.platform.as_str(),
                "iOS" | "iPadOS" | "watchOS" | "tvOS" | "visionOS" | "android"
            ) {
                body["platform"] = json!(device.platform);
            }
        }
        if let Some(problem) = &case.problem {
            body["failureKind"] = json!(problem.kind);
            if self.share_selectors
                && !private
                && !problem.suggestions.is_empty()
                && let Some(step) = body["steps"]
                    .as_array_mut()
                    .and_then(|steps| steps.last_mut())
                && step["status"] == "failed"
            {
                if let Some(path) = &case.selector_path {
                    step["selectorPath"] = json!(path);
                    step["sourceSha256"] = json!(case.source_sha256);
                }
                step["suggestions"] = problem
                    .suggestions
                    .iter()
                    .enumerate()
                    .map(|(number, selector)| {
                        let mut suggestion = json!({"yaml": selector.to_string()});
                        if let Some(element) = problem.elements.get(number) {
                            suggestion["element"] = element.clone();
                        }
                        suggestion
                    })
                    .collect();
            }
            body["failureMessage"] = match case.failed_step() {
                Some((number, step)) => json!(format!("Step {number} ({}) failed", step.name)),
                None if reached.is_empty() => json!("Device setup failed"),
                None => json!("Flow interrupted"),
            };
        }
        let share = self.capture_screen()
            && (case.status == "passed"
                || case
                    .problem
                    .as_ref()
                    .is_some_and(|problem| problem.kind == "product"));
        let image = if share {
            match screen(screenshot) {
                Ok(image) => Some(image),
                Err(note) => {
                    body["screenshotMissed"] = json!(case.screenshot_missed.unwrap_or(note));
                    None
                }
            }
        } else {
            None
        };
        // A busy hub may ask us to send the result again. Do not resubmit
        // details such as shared selectors once the run becomes private.
        let guard = self.upload_guard();
        if let Err(message) = run.result_until(index, body, (!private).then_some(&guard)) {
            self.error("report flow", message);
        } else if let Some((bytes, mime)) = image
            // Sharing can end while the hub acknowledges the result.
            && self.capture_screen()
            && let Err(message) = run.upload(index, bytes, mime, &guard, still_held)
            && !guard.stopped()
        {
            diagnostic!("screenshot not shared for flow {}: {message}", index + 1);
        }
    }

    /// Finishes the hub's record, if any, and returns the exit code with what finally became of
    /// the record: a last report that does not reach the hub leaves it incomplete.
    pub fn finish(mut self, code: i32) -> (i32, Option<Reporting>) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let code = self.signal_code().unwrap_or(code);
        let exit_code = |failed| {
            if failed && code == exit::OK {
                exit::USAGE
            } else {
                code
            }
        };
        if let Some(run) = &self.run {
            let mut body = match exit_code(self.failed) {
                exit::OK => json!({"status":"passed", "exitCode":exit::OK}),
                exit::FAILED => {
                    json!({"status":"failed", "exitCode":exit::FAILED, "failureKind":"product"})
                }
                code @ (130 | 143) => {
                    json!({"status":"aborted", "exitCode":code, "errorMessage":"Cancelled by the runner."})
                }
                code => json!({"status":"aborted", "exitCode":code, "failureKind":"environment"}),
            };
            if self.exposed.is_cancelled() && body["errorMessage"].is_null() {
                body["errorMessage"] = json!(super::report::HUB_VARIABLES);
            }
            if self.release_unconfirmed {
                let message = super::report::RELEASE_WARNING;
                body["errorMessage"] = match body["errorMessage"].as_str() {
                    Some(prior) => json!(format!("{prior} {message}")),
                    None => json!(message),
                };
            }
            if let Err(message) = run.post("finish", body) {
                self.error("finish run", message);
            }
        }
        if let Some(uploads) = self.videos.take() {
            uploads.finish(
                deadline,
                matches!(code, 130 | 143) || self.exposed.is_cancelled(),
            );
        }
        let result = if self.automatic {
            // Reporting is optional here: say so plainly, and leave the flows' result alone.
            if let Some(reporting) = self.reporting.filter(|r| *r != Reporting::Recorded) {
                diagnostic!(
                    "{} The flows' own result is unchanged: {}.",
                    reporting.sentence(true),
                    super::report::outcome(code).to_lowercase()
                );
            }
            code
        } else {
            exit_code(self.failed)
        };
        // A signal can arrive while waiting for /finish or the remaining uploads.
        // Recheck before local promotion without resending the final result.
        (self.signal_code().unwrap_or(result), self.reporting)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    use super::*;

    #[test]
    fn incomplete_reports_keep_the_command_interruption_and_release_warning() {
        let reason = "Device ownership check timed out. Device release was not confirmed.";
        for code in [12, 17, 143] {
            assert_eq!(
                incomplete_report(code, Some(reason)),
                json!({
                    "status":"aborted", "exitCode":code, "failureKind":"environment",
                    "errorMessage":format!("{reason} The Fleet report is incomplete.")
                })
            );
        }
        assert_eq!(
            incomplete_report(2, None)["errorMessage"],
            "The Fleet report is incomplete."
        );
    }

    #[test]
    fn reporting_recovers_from_a_missed_tick_and_stops_with_its_run() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let mut run = Run {
            client: Arc::new(HttpClient::hub(&origin, "--hub", Some("report-token")).unwrap()),
            heartbeat: None,
            id: "00000000-0000-4000-8000-00000000a001".into(),
            private: true,
            results_stored: false,
        };
        let client = Arc::downgrade(&run.client);
        let path = format!("POST {RUNS}/{}/heartbeat HTTP/1.1", run.id);
        run.start_heartbeat(Duration::from_millis(20)).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        for status in ["503 Unavailable", "200 OK"] {
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(std::time::Instant::now() < deadline);
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("{error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let headers = reader
                .by_ref()
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .collect::<Vec<_>>();
            assert_eq!(headers[0], path);
            assert!(
                headers
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case("authorization: Bearer report-token"))
            );
            assert!(
                headers
                    .iter()
                    .any(|h| h.eq_ignore_ascii_case("content-length: 2"))
            );
            let mut body = [0; 2];
            reader.read_exact(&mut body).unwrap();
            assert_eq!(&body, b"{}");
            if status == "200 OK" {
                drop(run.heartbeat.take());
            }
            write!(
                socket,
                "HTTP/1.1 {status}\r\nContent-Length: 11\r\n\r\n{{\"ok\":true}}"
            )
            .unwrap();
        }
        drop(run);
        while client.upgrade().is_some() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn ten_thousand_step_reports_use_the_larger_limit_only_on_results() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let run = Run {
            client: Arc::new(HttpClient::hub(&origin, "--hub", Some("report-token")).unwrap()),
            heartbeat: None,
            id: "00000000-0000-4000-8000-00000000a001".into(),
            private: false,
            results_stored: false,
        };
        let steps = (0..10_000).map(|index|json!({"index":index,"name":"long_press","durationMs":1200,"status":"passed","reach":"verified","effect":"observed"})).collect::<Vec<_>>();
        let body = json!({"steps":steps,"durationMs":12000000,"status":"passed"});
        assert!(
            run.post("device", body.clone())
                .unwrap_err()
                .contains("1 MiB")
        );
        assert!(
            run.result(4, json!({"payload":"x".repeat(4*1024*1024)}))
                .unwrap_err()
                .contains("4 MiB")
        );
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut length = 0;
            for line in reader.by_ref().lines() {
                let line = line.unwrap().to_ascii_lowercase();
                if line.is_empty() {
                    break;
                }
                if line.starts_with("post ") {
                    assert!(line.ends_with("/flows/4 http/1.1"));
                }
                if let Some(bytes) = line.strip_prefix("content-length: ") {
                    length = bytes.parse().unwrap();
                }
            }
            assert!(length > 1024 * 1024);
            let mut bytes = vec![0; length];
            reader.read_exact(&mut bytes).unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"ok\":true}")
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        });
        run.result(4, body.clone()).unwrap();
        assert_eq!(server.join().unwrap(), body);
    }

    #[test]
    fn a_large_list_of_flows_is_sent_without_its_results() {
        let list = |message: usize| json!({"flows": [{"name": "a", "result": {"failureMessage": "x".repeat(message)}}]});
        assert_eq!(fitted(list(200 * 1024)), list(200 * 1024));
        assert_eq!(fitted(list(256 * 1024)), json!({"flows": [{"name": "a"}]}));
    }
}
