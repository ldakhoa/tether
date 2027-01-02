use crate::http_client::HttpClient;
use crate::problem::Problem;
use rustix::fs::{Mode, OFlags, open};
use serde_json::{Map, Value};
use std::fmt::Write;
use std::path::Path;
use tether_hub_link::baseline::report::keep_newest;
use tether_hub_link::builder::{self, Action, Job, State};
use tether_hub_link::creation;
use tether_hub_link::refusal::Code;

/// An answer that is not in the form the hub sends.
fn unreadable(sentence: &'static str) -> Problem {
    Problem::new(Code::ConnectionLost, sentence)
}

pub fn builder_identity(client: &HttpClient, worker: bool) -> Result<String, Problem> {
    let status = token_status(client)?;
    if !crate::choosing::names(&status, builder::FEATURE) {
        return Err(Problem::new(
            Code::HubTooOld,
            "Update the Fleet hub to a version with the ios-builder feature.",
        ));
    }
    if worker {
        if status["scope"] != "library changes" {
            return Err(Problem::new(
                Code::WrongScope,
                "Use a dedicated Build write token on the Mac.",
            ));
        }
    } else if status["kind"] != "device" {
        return Err(Problem::new(
            Code::WrongScope,
            "Use a Device control token to request a build.",
        ));
    }
    Ok(status["id"]
        .as_str()
        .filter(|s| builder::token_id(s))
        .ok_or("The hub did not identify this token.")?
        .into())
}

fn build_call(client: &HttpClient, action: &Action) -> Result<Value, Problem> {
    action.validate()?;
    let body = serde_json::to_vec(action).map_err(|_| "Cannot encode the build request.")?;
    let bytes = client.post_hub(builder::PATH, body, http::StatusCode::OK)
        .map_err(|problem| match problem.status {
            Some(404) if matches!(action, Action::Check { .. }) => problem.with_message(
                "No matching builder. Check the project address, the account and the Fleet hub version.",
            ),
            Some(404) => problem.with_message("No matching build request. Check the ID, token and hub version."),
            Some(409) => problem.with_message("The request already ended or this ID belongs to another request. Check the original status."),
            _ => problem,
        })?;
    serde_json::from_slice(&bytes).map_err(|_| unreadable("Invalid answer to the build request."))
}

pub fn builder_access(
    client: &HttpClient,
    project: &str,
    commit: Option<String>,
) -> Result<builder::Access, Problem> {
    let invalid = || unreadable("Invalid answer to the project check.");
    let value = build_call(
        client,
        &Action::Check {
            project: project.into(),
            commit,
        },
    )?;
    let access: builder::Access = serde_json::from_value(value).map_err(|_| invalid())?;
    if access.project != project || !builder::token_id(&access.agent_id) {
        return Err(invalid());
    }
    Ok(access)
}

/// Shared by the CLI and MCP. Do not let an unexpected answer select an
/// artifact, change the project or make a second claim on a lost reply.
pub fn builder(client: &HttpClient, action: &Action) -> Result<Option<Job>, Problem> {
    let invalid = || unreadable("Invalid answer to the build request.");
    let value = build_call(client, action)?;
    let value = value.get("job").ok_or_else(invalid)?;
    if matches!(action, Action::Next { .. }) && value.is_null() {
        return Ok(None);
    }
    let job: Job = serde_json::from_value(value.clone()).map_err(|_| invalid())?;
    let matches = match action {
        Action::Check { .. } => false,
        Action::Request {
            id,
            project,
            commit,
        } => job.id == *id && job.project == *project && job.commit == *commit,
        Action::Next {
            project,
            busy,
            commit,
            ..
        } => {
            !busy
                && commit.as_ref().is_none_or(|sha| sha == &job.commit)
                && job.state == State::Building
                && builder::project_parts(&job.project).is_some_and(|(name, _)| name == project)
        }
        Action::Status { id, project } | Action::Cancel { id, project } => {
            job.id == *id
                && project.as_ref().is_none_or(|p| p == &job.project)
                && (!matches!(action, Action::Cancel { .. })
                    || job.state == State::failed(builder::Failure::Cancelled))
        }
        Action::Pulse { id, .. } => job.id == *id && job.state != State::Queued,
        Action::Fail {
            id, reason, errors, ..
        } => {
            job.id == *id
                && matches!(&job.state, State::Failed{reason:r,errors:e} if r==reason && e==errors)
        }
    };
    if !matches || !job.valid() {
        return Err(invalid());
    }
    Ok(Some(job))
}

pub fn upload(client: &HttpClient, path: &Path, fields: &[(&str, &str)]) -> Result<Value, Problem> {
    upload_cancellable(
        client,
        path,
        fields,
        &tokio_util::sync::CancellationToken::new(),
    )
}

pub fn upload_cancellable(
    client: &HttpClient,
    path: &Path,
    fields: &[(&str, &str)],
    stop: &tokio_util::sync::CancellationToken,
) -> Result<Value, Problem> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("invalid build file name")?;
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".aab") {
        return Err("an .aab cannot be installed; upload the APK instead".into());
    }
    if name.len() > 512
        || name.contains(['"', '\\'])
        || name.chars().any(char::is_control)
        || ![".apk", ".zip", ".tar.gz", ".tgz", ".ipa"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
    {
        return Err("choose a .apk, .zip, .tar.gz, .tgz or .ipa file with a safe file name".into());
    }
    let file = std::fs::File::from(
        open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| "cannot open the build file (links are not allowed)")?,
    );
    let info = file.metadata().map_err(|_| "cannot read the build file")?;
    if !info.is_file() || !(1..=tether_hub_link::agent::build::LIMIT).contains(&info.len()) {
        return Err("use a nonempty regular file up to 500 MiB".into());
    }
    let boundary = format!("tether-{}", uuid::Uuid::new_v4().simple());
    let mut prefix = String::new();
    let mut seen = std::collections::HashSet::new();
    for &(key, value) in fields {
        let valid = match key {
            "builder" => serde_json::from_str::<builder::Upload>(value).is_ok_and(|u| u.valid()),
            "app_id" => value.parse::<i64>().is_ok_and(|number| number > 0),
            "status" => matches!(value, "Backlog" | "In Progress" | "Done" | "Rejected"),
            "version_name" | "build_number" | "label" => {
                value.chars().count() <= 100 && !value.chars().any(char::is_control)
            }
            "comment" => value.chars().count() <= 10_000 && !value.contains('\0'),
            _ => false,
        };
        if !valid || value.trim().is_empty() || !seen.insert(key) {
            return Err("invalid or repeated build field".into());
        }
        write!(
            prefix,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n"
        )
        .unwrap();
    }
    write!(prefix, "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").unwrap();
    let bytes = client.upload_build(file, info.len(), prefix, &boundary, stop)?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(|item| {
            ["id", "app_id"]
                .iter()
                .all(|key| item[key].as_i64().is_some_and(|id| id > 0))
        })
        .ok_or_else(|| {
            unreadable("invalid build response; check the library before uploading again")
        })
}

/// The baselines of the disposable workers this token may use.
pub fn baselines(client: &HttpClient) -> Result<Value, Problem> {
    page(client, "/api/v1/baselines").map_err(|error| {
        if error.status == Some(404) {
            let text = error.to_string();
            let text = text.trim_end_matches('.');
            let text = format!("{text}. A hub from before saved devices has no list of baselines.");
            error.with_message(text)
        } else {
            error
        }
    })
}

/// The devices that do not exist yet and that Macs of this token's pools could make.
pub fn catalog(client: &HttpClient, filters: &Map<String, Value>) -> Result<Value, Problem> {
    if client.asks_for_real_devices() {
        return Err("A catalog lists only virtual devices. Use devices list --physical.".into());
    }
    tether_hub_link::device_filter::DeviceFilter::catalog(filters.clone())?;
    page(client, &device_path("/api/v1/catalog", filters)?).map_err(|problem| {
        if problem.status == Some(404) {
            Problem::new(
                Code::HubTooOld,
                "This hub has no catalog of devices to make yet. Update it.",
            )
        } else {
            problem
        }
    })
}

/// A refused list or check of devices. The filters were read here with the hub's own code, so a
/// hub that cannot read them is older than the newest of them.
fn older_filters(problem: Problem, filters: &Map<String, Value>) -> Problem {
    let new = ["form", "imageTag", "baseline"]
        .iter()
        .any(|field| filters.contains_key(*field));
    if new && problem.status == Some(400) {
        return Problem::new(
            Code::HubTooOld,
            "This hub cannot choose devices by form, image tag or baseline yet. Update it.",
        );
    }
    problem
}

/// Every app of the library, newest first.
pub fn apps(client: &HttpClient) -> Result<Value, Problem> {
    let bytes = client.get_hub("/api/v1/apps", "application/json", 2 * 1024 * 1024)?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(|value| {
            value
                .as_array()
                .is_some_and(|rows| rows.iter().all(Value::is_object))
        })
        .ok_or_else(|| unreadable("Invalid app list."))
}

/// Adds an app before any build of it exists, so that the first upload of its identifier goes
/// to it.
pub fn add_app(
    client: &HttpClient,
    name: &str,
    bundle_id: &str,
    platform: &str,
) -> Result<Value, Problem> {
    let plain = |text: &str| !text.trim().is_empty() && !text.chars().any(char::is_control);
    if !plain(name)
        || name.chars().count() > 100
        || !plain(bundle_id)
        || bundle_id.chars().count() > 255
        || bundle_id.chars().any(char::is_whitespace)
        || !matches!(platform, "ios" | "android" | "both")
    {
        return Err(
            "Give a name, a bundle ID without spaces and --platform ios, android or both.".into(),
        );
    }
    let body = serde_json::json!({"name":name, "bundle_id_key":bundle_id, "platform":platform});
    let bytes = client
        .post_hub(
            "/api/v1/apps",
            body.to_string().into_bytes(),
            http::StatusCode::CREATED,
        )
        .map_err(|error| match error.status {
            Some(409) => {
                error.with_message("An app already uses that bundle ID. Nothing was added.")
            }
            _ => error,
        })?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(|item| item["id"].as_i64().is_some_and(|id| id > 0))
        .ok_or_else(|| unreadable("invalid app response; list the apps before adding it again"))
}

pub(crate) fn page_path(endpoint: &str, args: &Map<String, Value>) -> Result<String, String> {
    let invalid = || format!("invalid {endpoint} filter or pagination value");
    if args.contains_key("before") && args.contains_key("after") {
        return Err(invalid());
    }
    let mut query = form_urlencoded::Serializer::new(String::new());
    if !args.contains_key("limit") {
        query.append_pair("limit", "10");
    }
    for (key, value) in args {
        let positive = value.as_i64().is_some_and(|number| number > 0);
        let (field, text) = match (endpoint, key.as_str()) {
            (_, "limit") if matches!(value.as_i64(), Some(1..=100)) => ("limit", value.to_string()),
            ("builds", "page") if matches!(value.as_i64(), Some(0..)) => {
                ("page", value.to_string())
            }
            ("builds", "appId") if positive => ("app_id", value.to_string()),
            ("builds", "platform") if matches!(value.as_str(), Some("ios" | "android")) => {
                ("platform", value.as_str().unwrap().to_owned())
            }
            ("builds", "target") if matches!(value.as_str(), Some("simulator" | "device")) => {
                ("target", value.as_str().unwrap().to_owned())
            }
            ("runs", "before" | "after") if positive => (key.as_str(), value.to_string()),
            ("runs", "buildId") if positive => ("build", value.to_string()),
            ("runs", "failureKind" | "flowFailureKind")
                if matches!(value.as_str(), Some("product" | "environment")) =>
            {
                (key.as_str(), value.as_str().unwrap().to_owned())
            }
            ("runs", "ci" | "flaky" | "hasSelectorPatch") if value.is_boolean() => {
                (key.as_str(), if value == true { "1" } else { "0" }.into())
            }
            ("runs", "status")
                if matches!(
                    value.as_str(),
                    Some("running" | "failed" | "passed" | "aborted")
                ) =>
            {
                ("status", value.as_str().unwrap().to_owned())
            }
            ("runs", "flow" | "context") => {
                let term = value
                    .as_str()
                    .map(str::trim)
                    .filter(|text| {
                        !text.is_empty() && text.chars().count() <= 500 && !text.contains('\0')
                    })
                    .ok_or_else(invalid)?;
                (key.as_str(), term.to_owned())
            }
            _ => return Err(invalid()),
        };
        query.append_pair(field, &text);
    }
    Ok(format!("/api/v1/{endpoint}?{}", query.finish()))
}

fn device_path(base: &str, filters: &Map<String, Value>) -> Result<String, String> {
    let mut path = base.to_owned();
    if !filters.is_empty() {
        let mut query = form_urlencoded::Serializer::new(String::new());
        for (key, value) in filters {
            query.append_pair(key, value.as_str().ok_or("Invalid device filter.")?);
        }
        path.push('?');
        path.push_str(&query.finish());
    }
    Ok(path)
}

pub(crate) fn check_explain(filters: &Map<String, Value>) -> Result<(), &'static str> {
    let mut fields = filters.clone();
    tether_hub_link::device_filter::Requirements::take(&mut fields)?;
    if let Some(build) = fields.remove("buildId")
        && build_id(&build).is_none()
    {
        return Err("Use only a positive buildId from list_builds.");
    }
    let session = fields.remove("sessionId");
    let revision = fields.remove("revision");
    if (revision.is_some() && session.is_none())
        || session.iter().chain(&revision).any(|id| {
            !id.as_str()
                .is_some_and(crate::fleet_mcp::devices::valid_session)
        })
    {
        return Err("Check the session ID and revision.");
    }
    tether_hub_link::device_filter::DeviceFilter::parse(&fields)?;
    Ok(())
}

/// A build ID as an MCP client writes it, a number, or as a command line has it.
fn build_id(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|id| *id > 0)
}

pub fn explain(client: &HttpClient, filters: &Map<String, Value>) -> Result<Value, Problem> {
    check_explain(filters)?;
    let mut fields = filters.clone();
    let build = fields.get("buildId").and_then(build_id);
    if let Some(id) = build {
        fields.insert("buildId".into(), Value::String(id.to_string()));
    }
    let path = device_path("/api/v1/devices/explain", &fields)?;
    let result = page(client, &path).map_err(|problem| {
        let problem = older_filters(problem, filters);
        match (build, problem.status) {
            // The other fields are checked above, so a hub from before `buildId` refuses that.
            (Some(_), Some(400)) => Problem::new(
                Code::HubTooOld,
                "This hub cannot check a build against its devices yet. Update it.",
            ),
            (Some(id), Some(404)) => {
                problem.with_message(format!("The hub's library has no build {id}."))
            }
            _ => problem,
        }
    })?;
    check_phones(client, &result)?;
    if !matches!(
        result["status"].as_str(),
        Some("ready" | "busy" | "incompatible" | "unknown")
    ) || !result["advice"].is_string()
    {
        return Err(unreadable("Invalid device readiness report."));
    }
    Ok(result)
}

/// What the hub says about this client's own token (`GET /api/v1/token`).
pub fn token_status(client: &HttpClient) -> Result<Value, Problem> {
    let bytes = client
        .get_hub("/api/v1/token", "application/json", 2 * 1024 * 1024)
        .map_err(|problem| {
            if problem.status == Some(404) {
                Problem::new(
                    Code::HubTooOld,
                    format!(
                        "This hub cannot describe a token. Update it to a version newer than {}.",
                        tether_hub_link::client::LAST_HUB_WITHOUT_CODES
                    ),
                )
            } else {
                problem
            }
        })?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(|status| status["kind"].is_string() && status["scope"].is_string())
        .ok_or_else(|| unreadable("Invalid token report."))
}

pub fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.chars().filter(|ch| !ch.is_control()).collect(),
        Value::Number(number) => number.to_string(),
        _ => "-".into(),
    }
}

pub fn moment(value: &Value) -> Option<String> {
    let at = chrono::DateTime::from_timestamp(value.as_i64()?, 0)?;
    Some(at.format("%Y-%m-%d %H:%M UTC").to_string())
}

/// [`token_status`] for a person.
pub fn describe_token(origin: &str, status: &Value) -> String {
    let mut lines = vec![
        format!(
            "Hub      {origin} (version {})",
            plain(&status["hub"]["version"])
        ),
        format!("Token    {}", plain(&status["label"])),
        format!("Scope    {}", plain(&status["scope"])),
        format!(
            "Expires  {}",
            moment(&status["expiresAt"]).unwrap_or_else(|| "never".into())
        ),
    ];
    if status["kind"] == "device" {
        match status["pools"].as_array().map(Vec::as_slice) {
            None => lines.push("Pools    every Mac that serves agents".into()),
            Some([]) => lines.push("Pools    none: this token may use no Mac".into()),
            Some(pools) => lines.extend(pools.iter().enumerate().map(|(index, pool)| {
                format!(
                    "{}{} ({})",
                    if index == 0 { "Pools    " } else { "         " },
                    plain(&pool["host"]),
                    plain(&pool["mode"])
                )
            })),
        }
    }
    lines.join("\n") + "\n"
}

/// What an explanation says beside its table of devices, for a person: the devices the caller
/// holds, the Macs that are not simply there, and what there is when nothing matched. An older
/// hub sends none of it.
pub fn describe_explanation(report: &Value) -> String {
    let mut lines = Vec::new();
    let account = &report["slots"]["account"];
    let devices = |count| if count == 1 { "device" } else { "devices" };
    if let Some(held) = account["held"].as_u64() {
        lines.push(match account["limit"].as_u64() {
            Some(limit) => format!("Your account holds {held} of {limit} {}.", devices(limit)),
            None => format!(
                "Your account holds {held} {}, without a limit.",
                devices(held)
            ),
        });
    }
    for host in report["hosts"].as_array().into_iter().flatten() {
        let name = plain(&host["host"]);
        match host["state"].as_str() {
            Some("offline") => lines.push(match moment(&host["seenAt"]) {
                Some(seen) => format!("{name} is not connected. Last seen {seen}."),
                None => format!("{name} is not connected."),
            }),
            Some("paused") => lines.push(format!("{name} takes no new agents now.")),
            Some("online") => {
                if host["capacity"] == "full" {
                    lines.push(format!("{name} has no room for another device now."));
                }
                for platform in host["platforms"].as_array().into_iter().flatten() {
                    if platform["available"] == false {
                        let system = match platform["platform"].as_str() {
                            Some("ios") => "iOS".to_owned(),
                            Some("android") => "Android".to_owned(),
                            _ => plain(&platform["platform"]),
                        };
                        lines.push(match moment(&platform["since"]) {
                            Some(since) => format!("{name} cannot run {system} since {since}."),
                            None => format!("{name} cannot run {system}."),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(kinds) = report["available"]
        .as_array()
        .filter(|kinds| !kinds.is_empty())
    {
        lines.push("Available instead:".into());
        lines.extend(kinds.iter().map(|kind| {
            format!(
                "  {} {}, {}",
                plain(&kind["platform"]),
                plain(&kind["osVersion"]),
                plain(&kind["model"])
            )
        }));
    }
    lines.into_iter().map(|line| line + "\n").collect()
}

/// This token's unfinished bookings, and behind them the devices it holds without one, which have
/// `kind: "direct"`.
pub fn active_bookings(client: &HttpClient, run: Option<&str>) -> Result<Value, Problem> {
    let mut path = "/api/v1/bookings/active".to_owned();
    if let Some(run) = run {
        tether_hub_link::dial::booking_timestamp(run)
            .ok_or("Use a run ID from bookings new-id.")?;
        path.push_str("?runId=");
        path.push_str(run);
    }
    Ok(with_direct_holds(booking_report(client, &path)?))
}

/// One list of what the hub sends as two: an older client reads only `items`, and expects a
/// booking ID of each.
fn with_direct_holds(mut report: Value) -> Value {
    let held = report.as_object_mut().and_then(|all| all.remove("direct"));
    if let (Some(items), Some(Value::Array(held))) = (report["items"].as_array_mut(), held) {
        items.extend(held);
    }
    report
}

pub fn booking_stats(client: &HttpClient) -> Result<Value, Problem> {
    booking_report(client, "/api/v1/bookings/stats")
}

/// This token's finished bookings since a duration ago (`24h`, `7d`), from the hub's history,
/// which outlives restarts. A hub without the history refuses the query.
pub fn booking_history(client: &HttpClient, since: &str) -> Result<Value, Problem> {
    // Checked here too, so that only digits and a unit reach the query.
    let plain = since.bytes().all(|b| b.is_ascii_alphanumeric());
    if !plain || since.len() > 8 || tether_hub_link::since::seconds(since).is_none() {
        return Err("Give --since as a duration such as 90m, 24h or 7d.".into());
    }
    let path = format!("/api/v1/bookings/stats?since={since}");
    let bytes = client
        .get_hub(&path, "application/json", 256 * 1024)
        .map_err(|problem| {
            // Such a hub reads the query as a wrong one, and gives no code.
            if problem.status == Some(400) && !problem.refusal.named {
                Problem::new(
                    Code::HubTooOld,
                    "This hub keeps no booking history yet; update it, or leave out --since.",
                )
            } else {
                problem
            }
        })?;
    let report: Value =
        serde_json::from_slice(&bytes).map_err(|_| unreadable("Invalid booking report."))?;
    if !report["grants"].is_u64() {
        return Err(unreadable("Invalid booking report."));
    }
    Ok(report)
}

fn booking_report(client: &HttpClient, path: &str) -> Result<Value, Problem> {
    let bytes = client.get_hub(path, "application/json", 2 * 1024 * 1024)?;
    let report: Value =
        serde_json::from_slice(&bytes).map_err(|_| unreadable("Invalid booking report."))?;
    if !report["items"].is_array() {
        return Err(unreadable("Invalid booking report."));
    }
    Ok(report)
}

pub fn booking_id() -> String {
    format!(
        "{}-{}",
        chrono::Utc::now().timestamp(),
        uuid::Uuid::new_v4()
    )
}

pub(crate) fn booking_wait(value: &Value) -> Result<u64, &'static str> {
    value
        .as_u64()
        .filter(|v| (1..=5).contains(v))
        .ok_or("Wait 1 to 5 seconds for booking status.")
}

/// One HTTP operation. On an uncertain creation response, look up the
/// caller's original ID. Never create a different selection implicitly.
pub fn booking(
    client: &HttpClient,
    action: &str,
    id: &str,
    selection: Value,
) -> Result<Value, Problem> {
    tether_hub_link::dial::booking_timestamp(id).ok_or("Use an ID from bookings new-id.")?;
    if let Some(run) = selection.get("runId") {
        run.as_str()
            .and_then(tether_hub_link::dial::booking_timestamp)
            .ok_or("Use a run ID from bookings new-id.")?;
    }
    let path = format!("/api/v1/bookings/{id}");
    let bytes = match action {
        "create" => client.post_booking(
            &path,
            selection.to_string().into_bytes(),
            http::StatusCode::OK,
            crate::http_client::BOOKING_TIMEOUT,
        )?,
        "renew" => client.post_booking(
            &format!("{path}/renew"),
            selection.to_string().into_bytes(),
            http::StatusCode::OK,
            crate::http_client::RENEWAL_TIMEOUT,
        )?,
        "cancel" | "close-run" => {
            client.post_hub(&format!("{path}/{action}"), vec![], http::StatusCode::OK)?
        }
        "handover" => client.post_hub(
            &format!("{path}/handover"),
            selection.to_string().into_bytes(),
            http::StatusCode::OK,
        )?,
        "revoke-handover" => client.post_hub(
            &format!("{path}/handover/revoke"),
            vec![],
            http::StatusCode::OK,
        )?,
        "status" => {
            let path = match selection.get("waitSeconds") {
                None => path,
                Some(value) => format!("{path}?wait={}", booking_wait(value)?),
            };
            client.get_hub(&path, "application/json", 16384)?
        }
        _ => return Err("Unknown booking operation.".into()),
    };
    let mut receipt: Value =
        serde_json::from_slice(&bytes).map_err(|_| unreadable("Invalid booking receipt."))?;
    if !receipt["status"].is_string() {
        return Err(unreadable("Invalid booking receipt."));
    }
    receipt[if action == "close-run" {
        "runId"
    } else {
        "requestId"
    }] = Value::String(id.to_owned());
    Ok(receipt)
}

/// The exit status that tells why a booking that is over gave no device, or does not any more.
pub fn exit_of_ended(receipt: &Value) -> i32 {
    crate::problem::exit_status(crate::hold::ended_code(receipt))
}

/// Makes the booking `id` and waits up to `wait` seconds until its device is there, for a caller
/// that attaches next. A booking that did not get one, or that nobody wants any more, is
/// cancelled.
pub(crate) fn reserve(
    client: &HttpClient,
    id: &str,
    selection: Option<Value>,
    wait: Option<u64>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value, Problem> {
    let made_here = selection.is_some();
    let result = wait_reserved(client, id, selection, wait, cancelled);
    if result.is_err() && made_here {
        let _ = booking(client, "cancel", id, Value::Null);
    }
    result
}

fn wait_reserved(
    client: &HttpClient,
    id: &str,
    selection: Option<Value>,
    wait: Option<u64>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value, Problem> {
    let mut receipt = match selection {
        None => booking(client, "status", id, Value::Null)?,
        Some(selection) => match booking(client, "create", id, selection) {
            Ok(receipt) => receipt,
            // The reply may be lost: look up the same ID, never make another.
            Err(problem) if problem.status.is_none() => {
                booking(client, "status", id, Value::Null).map_err(|_| problem)?
            }
            Err(problem) => return Err(problem),
        },
    };
    // A booking that named no wait got the hub's, which its receipt says.
    let wait = wait.or(receipt["waitSeconds"].as_u64()).unwrap_or(0);
    let mut deadline = std::time::Instant::now() + std::time::Duration::from_secs(wait + 30);
    let mut preparing = false;
    loop {
        // The wait is over once a Mac makes the device: that has its own limit.
        if let Some(left) = creation::time_left(&receipt).filter(|_| !preparing) {
            preparing = true;
            deadline = std::time::Instant::now() + left;
        }
        if cancelled() {
            return Err(Problem::new(
                Code::Cancelled,
                "Cancelled. No device was held.",
            ));
        }
        match receipt["status"].as_str().unwrap_or_default() {
            "reserved" => return Ok(receipt),
            "pending" | "preparing" if std::time::Instant::now() < deadline => {
                receipt = booking(client, "status", id, serde_json::json!({"waitSeconds":5}))?;
            }
            "preparing" => {
                return Err(Problem::new(
                    Code::CreateTimedOut,
                    Code::CreateTimedOut.meaning(),
                ));
            }
            "pending" => {
                return Err(Problem::new(
                    Code::QueueExpired,
                    "The device was not free in time.",
                ));
            }
            _ => return Err(over(&receipt)),
        }
    }
}

/// Why the booking of `receipt` has no device to attach, for a caller of an MCP tool.
pub(crate) fn over(receipt: &Value) -> Problem {
    match receipt["status"].as_str().unwrap_or_default() {
        "attached" | "attaching" => Problem::new(
            Code::AlreadyAttached,
            "This booking is already attached, and a booking attaches only once.",
        ),
        status => Problem::new(
            crate::hold::ended_code(receipt),
            crate::hold::not_made(receipt).unwrap_or_else(|| {
                crate::hold::booking_ended(status)
                    .replace("Pass --wait SECONDS", "Pass waitSeconds")
            }),
        ),
    }
}

pub fn list(
    client: &HttpClient,
    collection: &str,
    filters: &Map<String, Value>,
) -> Result<Value, Problem> {
    let path = match collection {
        "devices" => {
            let filter = tether_hub_link::device_filter::DeviceFilter::parse(filters)?;
            let path = device_path("/api/v1/devices", filters)?;
            // Older hubs ignore query strings. Never silently broaden a selection.
            let mut result =
                page(client, &path).map_err(|problem| older_filters(problem, filters))?;
            check_phones(client, &result)?;
            if let Some(items) = result["items"].as_array_mut() {
                items.retain(|row| filter.matches(row));
                if let Some(wanted) = filter.baseline() {
                    keep_newest(items, wanted, |row| &row["baseline"]);
                }
            }
            return Ok(result);
        }
        "builds" | "runs" => page_path(collection, filters)?,
        _ => return Err("unknown collection or filter".into()),
    };
    let result = page(client, &path)?;
    check_targets(collection, filters, &result)?;
    Ok(result)
}

/// Fails when the caller asked for lab phones and the hub is from before it lent any: it ignores
/// the request and lists its virtual devices.
fn check_phones(client: &HttpClient, page: &Value) -> Result<(), Problem> {
    let phones = (page["items"].as_array())
        .is_some_and(|rows| rows.iter().all(|row| row["kind"] == "physical"));
    if phones || !client.asks_for_real_devices() {
        return Ok(());
    }
    Err(no_lab_phones())
}

pub(crate) fn no_lab_phones() -> Problem {
    Problem::new(
        Code::HubTooOld,
        "This hub does not lend lab phones. Update the hub.",
    )
}

/// Fails when the caller asked for builds of one target and the hub is from before it told them
/// apart. Such a hub ignores the filter and holds simulator builds and APKs only.
pub(crate) fn check_targets(
    collection: &str,
    filters: &Map<String, Value>,
    result: &Value,
) -> Result<(), Problem> {
    let unaware = |row: &Value| row["platform"] == "ios" && row.get("target").is_none();
    if collection == "builds"
        && filters.get("target").is_some_and(|value| value == "device")
        && result["items"]
            .as_array()
            .is_some_and(|items| items.iter().any(unaware))
    {
        return Err(Problem::new(
            Code::HubTooOld,
            "This hub takes no builds for real devices yet. Update it.",
        ));
    }
    Ok(())
}

pub(crate) fn page(client: &HttpClient, path: &str) -> Result<Value, Problem> {
    let bytes = client.get_hub(path, "application/json", 2 * 1024 * 1024)?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(|value| {
            value["items"]
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_object))
        })
        .ok_or_else(|| unreadable("Invalid fleet report."))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn direct_holds_stand_behind_the_bookings_in_one_list() {
        let booked = json!({"requestId":"b","status":"attached"});
        let held = json!({"kind":"direct","status":"attached"});
        assert_eq!(
            with_direct_holds(json!({"items":[booked],"direct":[held]})),
            json!({"items":[booked, held]})
        );
        // A hub from before the second list.
        assert_eq!(
            with_direct_holds(json!({"items":[booked]})),
            json!({"items":[booked]})
        );
    }

    #[test]
    fn a_token_and_an_explanation_read_as_sentences() {
        let status = json!({
            "kind": "device", "scope": "devices", "label": "CI\u{7}", "expiresAt": 1_800_000_000,
            "pools": [{"host": "Studio", "mode": "shared"}, {"host": "Mini", "mode": "single_use"}],
            "hub": {"version": "1.2.3"},
        });
        assert_eq!(
            describe_token("https://example.com", &status),
            "Hub      https://example.com (version 1.2.3)\nToken    CI\nScope    devices\n\
             Expires  2027-01-15 08:00 UTC\nPools    Studio (shared)\n         Mini (single_use)\n"
        );
        let report = json!({
            "slots": {"account": {"held": 1, "limit": 2}},
            "hosts": [
                {"host": "Studio", "state": "offline", "seenAt": 1_800_000_000},
                {"host": "Mini", "state": "online", "capacity": "full", "platforms": [
                    {"platform": "ios", "available": false, "since": 1_800_000_000},
                    {"platform": "android", "available": null, "since": 1_800_000_000},
                ]},
            ],
            "available": [{"platform": "iOS", "osVersion": "26.0", "model": "Test iPhone"}],
        });
        assert_eq!(
            describe_explanation(&report),
            "Your account holds 1 of 2 devices.\n\
             Studio is not connected. Last seen 2027-01-15 08:00 UTC.\n\
             Mini has no room for another device now.\n\
             Mini cannot run iOS since 2027-01-15 08:00 UTC.\n\
             Available instead:\n  iOS 26.0, Test iPhone\n"
        );
        // An older hub's answer has none of it.
        assert_eq!(describe_explanation(&json!({"items": []})), "");
        for (held, limit, said) in [
            (1, None, "Your account holds 1 device, without a limit."),
            (2, None, "Your account holds 2 devices, without a limit."),
            (1, Some(1), "Your account holds 1 of 1 device."),
        ] {
            let slots = json!({"slots": {"account": {"held": held, "limit": limit}}});
            assert_eq!(describe_explanation(&slots).trim_end(), said);
        }
    }
}
