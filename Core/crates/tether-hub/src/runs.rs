use http::StatusCode;
use rusqlite::{Connection, Row, params};
use serde_json::{Value, json};
use tether_hub_link::agent::services::ServiceTier;
use tether_hub_link::selector_patch::{plain, valid};

use crate::library::{Actor, Error, Result, denied, id, invalid, missing, require_build};

pub mod video;

// This bounds report freshness only. Expiry never releases a device or
// asserts that remote work, shutdown or cleanup has completed.
const REPORT_TTL: i64 = 180;

pub(crate) fn expire_reports(database: &Connection, now: i64) -> rusqlite::Result<()> {
    database.execute(
        "UPDATE flow_runs SET status='aborted',finished_at=?1,finished_by='hub',
         failure_kind='environment',message='Runner heartbeat expired. Device cleanup is unconfirmed.'
         WHERE status='running' AND report_deadline<=?1",
        [now],
    )?;
    Ok(())
}

pub fn prune(database: &Connection, now: i64) -> rusqlite::Result<()> {
    expire_reports(database, now)?;
    database.execute("UPDATE flow_runs SET status='aborted',finished_at=?1,finished_by='hub',failure_kind='environment',message='The runner stopped reporting.' WHERE status='running' AND updated_at<=?2", [now,now-86400])?;
    database.execute(
        "DELETE FROM flow_runs WHERE build_id IS NULL AND finished_at<=?1",
        [now - 7 * 86400],
    )?;
    video::prune(database, now)?;
    Ok(())
}

fn text(fields: &Value, key: &str, max: usize) -> Option<String> {
    fields[key]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .chars()
                .filter(|character| *character != '\0')
                .take(max)
                .collect()
        })
}

fn required(fields: &Value, key: &str, max: usize) -> Result<String> {
    text(fields, key, max)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(format!("Missing {key}.")))
}

fn duration(fields: &Value) -> Result<i64> {
    fields["durationMs"]
        .as_i64()
        .filter(|value| *value >= 0)
        .ok_or_else(|| invalid("Use a nonnegative duration in milliseconds."))
}

fn json_column(row: &Row, name: &str) -> rusqlite::Result<Value> {
    let Some(value) = row.get::<_, Option<String>>(name)? else {
        return Ok(Value::Null);
    };
    serde_json::from_str(&value).map_err(|_| rusqlite::Error::InvalidQuery)
}

fn ci_info(fields: &Value) -> Result<Option<String>> {
    let ci = &fields["ci"];
    if ci.is_null() {
        return Ok(None);
    }
    if !ci.is_object() {
        return Err(invalid("Expected a CI metadata object."));
    }
    let link = text(ci, "jobUrl", 2048);
    if let Some(url) = &link {
        let uri = url
            .parse::<http::Uri>()
            .map_err(|_| invalid("Invalid CI URL."))?;
        if !matches!(uri.scheme_str(), Some("https" | "http"))
            || uri.host().is_none()
            || uri
                .authority()
                .is_some_and(|authority| authority.as_str().contains('@'))
            || url.contains('\\')
        {
            return Err(invalid(
                "Use an HTTP or HTTPS job address without credentials.",
            ));
        }
    }
    Ok(Some(json!({"provider":text(ci,"provider",50),"branch":text(ci,"branch",500),"commit":text(ci,"commit",100),"jobUrl":link}).to_string()))
}

fn writer(actor: &Actor) -> String {
    match &actor.token_id {
        Some(token) => format!("token:{}:{token}", actor.id),
        None => actor.id.clone(),
    }
}

pub fn create(database: &Connection, actor: &Actor, fields: &Value, now: i64) -> Result<Value> {
    let client = required(fields, "client", 201)?;
    if client.chars().count() > 200 {
        return Err(invalid("Choose a shorter client name."));
    }
    let flows = fields["flows"]
        .as_array()
        .filter(|items| (1..=500).contains(&items.len()))
        .ok_or_else(|| invalid("Include 1 to 500 flows."))?;
    let deferred = fields["deferredCases"] == true;
    if deferred
        && (flows.len() != 1
            || flows[0]["name"] != "External command"
            || !flows[0]["file"].is_null())
    {
        return Err(invalid("Deferred cases require a single external command."));
    }
    if deferred && !flows[0]["result"].is_null() {
        return Err(invalid("Deferred cases have no result yet."));
    }
    let build_id = fields
        .get("buildId")
        .filter(|value| !value.is_null())
        .map(id)
        .transpose()?;
    if let Some(build_id) = build_id {
        require_build(database, build_id)?;
    }
    let run = uuid::Uuid::new_v4().to_string();
    let tier = fields
        .get("serviceTier")
        .filter(|value| !value.is_null())
        .map(ServiceTier::parse)
        .transpose()
        .map_err(|_| invalid("Invalid service tier or feature list."))?
        .map(|profile| json!(profile).to_string());
    database.execute("INSERT INTO flow_runs(id,build_id,owner,author,client,ci,reset_requested,created_at,updated_at,service_tier) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8,?9)",
        params![run,build_id,writer(actor),actor.name,client,ci_info(fields)?,fields["resetRequested"]==true,now,tier])?;
    let mut insert = database
        .prepare("INSERT INTO flow_cases(run_id,idx,name,file,result) VALUES(?1,?2,?3,?4,?5)")?;
    for (index, flow) in flows.iter().enumerate() {
        insert.execute(params![
            run,
            index as i64,
            required(flow, "name", 500)?,
            text(flow, "file", 500),
            deferred.then_some(r#"{"deferredCases":true}"#)
        ])?;
    }
    let mut response = json!({"id":run});
    if deferred {
        response["deferredCases"] = json!(true);
    }
    if fields["heartbeat"] == true {
        database.execute(
            "UPDATE flow_runs SET report_deadline=?2 WHERE id=?1",
            params![run, now + REPORT_TTL],
        )?;
        response["heartbeat"] = json!(true);
    }
    if store_results(database, &run, flows)? {
        response["resultsStored"] = json!(true);
    }
    Ok(response)
}

/// Stores the results that came with a list of flows as if each had been posted on its own, with
/// the same checks in the same order. Returns whether there were any.
fn store_results(database: &Connection, run: &str, flows: &[Value]) -> Result<bool> {
    let mut stored = false;
    for (index, flow) in flows.iter().enumerate() {
        let fields = &flow["result"];
        if fields.is_null() {
            continue;
        }
        if !fields.is_object() {
            return Err(invalid("Expected a passed, failed or skipped result."));
        }
        crate::unkept::check_run(database, run, &["flows", &index.to_string()], fields)?;
        result(database, run, index as i64, fields)?;
        stored = true;
    }
    Ok(stored)
}

/// Expand the single running command only once. The HTTP handler wraps the entire
/// request in a transaction, including validation of the final case.
/// Returns whether results came with the list.
fn cases(database: &Connection, run: &str, fields: &Value) -> Result<bool> {
    let flows = fields["flows"]
        .as_array()
        .filter(|rows| (1..=500).contains(&rows.len()))
        .ok_or_else(|| invalid("Include 1 to 500 test cases."))?;
    let changed = database.execute(
        "UPDATE flow_cases SET name=?2,result=NULL,status='pending',started_at=NULL
        WHERE run_id=?1 AND idx=0 AND status='running'
        AND json_extract(result,'$.deferredCases')=1",
        params![run, required(&flows[0], "name", 500)?],
    )?;
    if changed != 1 {
        return Err(Error(
            StatusCode::CONFLICT,
            "This run is not waiting for test cases.".into(),
        ));
    }
    let mut insert=database.prepare("INSERT INTO flow_cases(run_id,idx,name,device) SELECT run_id,?2,?3,device FROM flow_cases WHERE run_id=?1 AND idx=0")?;
    for (index, flow) in flows.iter().enumerate().skip(1) {
        insert.execute(params![run, index as i64, required(flow, "name", 500)?])?;
    }
    store_results(database, run, flows)
}

fn device(fields: &Value) -> Value {
    json!({"sessionId":text(fields,"sessionId",200),"deviceId":text(fields,"deviceId",200),"deviceName":text(fields,"deviceName",200),"platform":text(fields,"platform",50)})
}

fn outcome(fields: &Value) -> Result<&str> {
    match fields["status"].as_str() {
        Some(status @ ("passed" | "failed" | "skipped")) => Ok(status),
        _ => Err(invalid("Expected a passed, failed or skipped result.")),
    }
}

fn selector_value(yaml: &str) -> Option<Value> {
    let mut reader = serde_json::Deserializer::from_str(yaml);
    let value = tether_hub_link::selector_patch::deserialize_value(&mut reader).ok()?;
    reader.end().ok()?;
    Some(value)
}

fn selector_patch(step: &Value, index: usize, yaml: &str) -> Option<Value> {
    let action = step["name"].as_str()?;
    if step["status"] != "failed"
        || step
            .get("index")
            .is_some_and(|sent| sent.as_u64() != Some(index as u64))
    {
        return None;
    }
    let path = step["selectorPath"].as_str()?;
    let value = selector_value(yaml)?;
    if !valid(
        action,
        index,
        path,
        &value,
        step.get("sourceSha256").is_some(),
    ) {
        return None;
    }
    let mut patch = json!([{"op":"replace","path":path,"value":value}]);
    if let Some(source) = step.get("sourceSha256") {
        // An invalid revision must not silently become an unversioned patch.
        let digest = source.as_str()?;
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        patch[0]["sourceSha256"] = source.clone();
    }
    Some(patch)
}

/// The plain names among `names` that `value` has, or None without any. The rest is dropped.
fn named(value: &Value, names: &[&str]) -> Option<Value> {
    let kept: serde_json::Map<String, Value> = names
        .iter()
        .filter_map(|name| {
            let text = value[*name].as_str().filter(|text| plain(text))?;
            Some(((*name).to_owned(), json!(text)))
        })
        .collect();
    (!kept.is_empty()).then_some(Value::Object(kept))
}

fn failed_checks(step: &Value, index: usize) -> Option<Value> {
    let items = step["expectations"]
        .as_array()
        .filter(|items| (1..=64).contains(&items.len()))?;
    if step["index"] != index
        || step["status"] != "failed"
        || step["effect"] != "failed"
        || !matches!(
            step["name"].as_str()?,
            "tap" | "double_tap" | "long_press" | "pinch"
        )
    {
        return None;
    }
    let before = items[0]["before"].as_bool()?;
    let mut result = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        let group = item["group"]
            .as_str()
            .filter(|value| matches!(*value, "appear" | "gone"))?;
        let entry = item["entry"]
            .as_u64()
            .filter(|value| (1..=64).contains(value))?;
        if !seen.insert((group, entry)) || item["before"] != before {
            return None;
        }
        let mut check = json!({"group":group,"entry":entry,"before":before,"numeric":item["numeric"].as_bool()?});
        // The flow file's line, from a client that knows it. An older client sends none.
        if let Some(line) = item["line"]
            .as_u64()
            .filter(|line| (1..=1_000_000).contains(line))
        {
            check["line"] = json!(line);
        }
        // What the check asks for, from a runner that may share it.
        if let Some(expected) = named(&item["expected"], &["id", "text", "role"]) {
            check["expected"] = expected;
        }
        result.push(check);
    }
    Some(Value::Array(result))
}

/// Line ranges of the flow file to delete to accept a failed check. At most 16, each from a
/// first line to a later or equal last line.
fn remove_lines(step: &Value) -> Option<Value> {
    let ranges = step["removeLines"]
        .as_array()
        .filter(|items| (1..=16).contains(&items.len()))?;
    let mut result = Vec::new();
    for range in ranges {
        let pair = range.as_array().filter(|pair| pair.len() == 2)?;
        let (first, last) = (pair[0].as_u64()?, pair[1].as_u64()?);
        if !(1..=1_000_000).contains(&first) || last < first || last > 1_000_000 {
            return None;
        }
        result.push(json!([first, last]));
    }
    Some(Value::Array(result))
}

/// Keep the runner's explicit switch result only with the matching step and
/// receipt. Never infer a press from success or a missing acknowledgement.
fn switch_outcome(step: &Value, index: usize) -> Option<&str> {
    let change = step["stateChange"].as_str()?;
    if !matches!(step["name"].as_str()?, "turn_on" | "turn_off")
        || step
            .get("index")
            .is_some_and(|sent| sent.as_u64() != Some(index as u64))
    {
        return None;
    }
    let reach = &step["reach"];
    let effect = &step["effect"];
    let consistent = match (step["status"].as_str()?, change) {
        ("passed", "already_satisfied") | ("failed", "refused") => {
            reach.is_null() && effect.is_null()
        }
        ("passed", "changed") => reach == "verified" && effect == "confirmed",
        ("failed", "failed") => reach == "verified" && effect == "failed",
        ("failed", "uncertain") => (reach.is_null() || reach == "verified") && effect.is_null(),
        _ => false,
    };
    consistent.then_some(change)
}

fn steps(fields: &Value) -> Result<Vec<Value>> {
    let rows = fields["steps"]
        .as_array()
        .filter(|items| items.len() <= 10_000)
        .ok_or_else(|| invalid("Report up to 10,000 steps per flow."))?;
    let mut results = Vec::with_capacity(rows.len());
    for (index, step) in rows.iter().enumerate() {
        let suggestions = step["suggestions"]
            .as_array()
            .into_iter()
            .flatten()
            .take(3)
            .filter_map(|item| {
                let yaml = text(item, "yaml", 2048)?;
                let mut suggestion = json!({"yaml":yaml});
                if let Some(element) = named(&item["element"], &["id", "label", "role"]) {
                    suggestion["element"] = element;
                }
                if fields["status"] == "failed"
                    && fields["failureKind"] == "product"
                    && index + 1 == rows.len()
                    && item["yaml"] == yaml
                    && let Some(patch) = selector_patch(step, index, &yaml)
                {
                    suggestion["patch"] = patch;
                }
                Some(suggestion)
            })
            .collect::<Vec<_>>();
        let mut row = json!({"index":step["index"].as_u64().unwrap_or(index as u64),"name":required(step,"name",500)?,"status":outcome(step)?,
            "durationMs":duration(step)?,"message":text(step,"message",4000),"reach":text(step,"reach",50),"reachNote":text(step,"reachNote",500),
            "effect":text(step,"effect",50),"suggestions":suggestions});
        if (fields["status"] == "failed"
            || (fields["status"] == "passed" && step["status"] == "passed"))
            && let Some(change) = switch_outcome(step, index)
        {
            row["stateChange"] = json!(change);
        }
        if index + 1 == rows.len()
            && fields["status"] == "failed"
            && fields["failureKind"] == "product"
            && let Some(checks) = failed_checks(step, index)
        {
            row["expectations"] = checks;
            if let Some(lines) = remove_lines(step) {
                row["removeLines"] = lines;
            }
        }
        results.push(row);
    }
    Ok(results)
}

fn retries(fields: &Value, result: &mut Value) -> Result<()> {
    let Some(raw) = fields.get("attempts") else {
        return Ok(());
    };
    let invalid_history =
        || invalid("Expected two to four attempts starting with a product failure.");
    let attempts = raw
        .as_array()
        .filter(|items| (2..=4).contains(&items.len()))
        .ok_or_else(invalid_history)?;
    if fields["status"] != "failed" || fields["failureKind"] != "product" {
        return Err(invalid_history());
    }
    let mut total = 0i64;
    let mut history = Vec::new();
    for (index, attempt) in attempts.iter().enumerate() {
        let outcome = match attempt["outcome"].as_str() {
            Some("product") => "product",
            Some(last @ ("passed" | "environment")) if index + 1 == attempts.len() => last,
            _ => return Err(invalid_history()),
        };
        let steps = attempt["steps"]
            .as_u64()
            .filter(|count| *count <= 10_000 && (*count > 0 || outcome == "environment"))
            .ok_or_else(invalid_history)?;
        if index == 0 && steps != result["steps"].as_array().unwrap().len() as u64 {
            return Err(invalid_history());
        }
        let elapsed = duration(attempt)?;
        total = total.checked_add(elapsed).ok_or_else(invalid_history)?;
        history.push(json!({"outcome":outcome,"durationMs":elapsed,"steps":steps}));
    }
    if total != duration(fields)? {
        return Err(invalid_history());
    }
    result["flaky"] = json!(attempts.last().unwrap()["outcome"] == "passed");
    result["attempts"] = Value::Array(history);
    Ok(())
}

/// Why a flow has no screenshot, from what the reporter sent: one of the known reasons, or `true`
/// for one that only says there is none.
fn screenshot_missed(fields: &Value) -> Option<&str> {
    match &fields["screenshotMissed"] {
        Value::Bool(true) => Some("not-taken"),
        value => value.as_str().filter(|reason| {
            matches!(
                *reason,
                "too-large" | "not-image" | "storage-full" | "not-taken" | "connection-lost"
            )
        }),
    }
}

fn result(database: &Connection, run: &str, index: i64, fields: &Value) -> Result<usize> {
    let status = outcome(fields)?;
    if status == "skipped" && completed(database, run, index)? {
        return Err(Error(
            StatusCode::CONFLICT,
            "This flow already has a result.".into(),
        ));
    }
    let missed = screenshot_missed(fields).filter(|_| status != "skipped");
    let mut result = json!({"steps":steps(fields)?,"durationMs":duration(fields)?,"failureKind":text(fields,"failureKind",50),
        "failureMessage":text(fields,"failureMessage",4000),"skipReason":text(fields,"skipReason",100),"screenshotNote":missed});
    retries(fields, &mut result)?;
    if status != "skipped" && fields["videoPending"] == true {
        result["videoPending"] = json!(true);
        if fields["suiteRecording"] == true && result["steps"].as_array().is_some_and(Vec::is_empty)
        {
            result["suiteRecording"] = json!(true);
        }
    }
    let result = result.to_string();
    let existing: i64 = database.query_row(
        "SELECT COALESCE(sum(octet_length(result)),0) FROM flow_cases WHERE run_id=?1 AND idx<>?2",
        params![run, index],
        |row| row.get(0),
    )?;
    if existing + result.len() as i64 > 8 * 1024 * 1024 {
        return Err(Error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "This run’s step reports exceed 8 MB.".into(),
        ));
    }
    let mut reported = device(fields);
    reported
        .as_object_mut()
        .unwrap()
        .retain(|_, value| !value.is_null());
    Ok(database.execute("UPDATE flow_cases SET status=?3,result=?4,screenshot=NULL,screenshot_mime=NULL,device=json_patch(COALESCE(device,'{}'),?5) WHERE run_id=?1 AND idx=?2",
        params![run,index,status,result,reported.to_string()])?)
}

fn finish(database: &Connection, run: &str, fields: &Value, now: i64) -> Result<()> {
    let status = match fields["status"].as_str() {
        Some(status @ ("passed" | "failed" | "aborted")) => status,
        _ => return Err(invalid("Expected a passed, failed or aborted run.")),
    };
    let exit = fields["exitCode"]
        .as_i64()
        .ok_or_else(|| invalid("Report the runner exit code."))?;
    if status == "passed" {
        let incomplete: bool = database.query_row("SELECT EXISTS(SELECT 1 FROM flow_cases WHERE run_id=?1 AND status NOT IN ('passed','skipped'))",[run],|row|row.get(0))?;
        if exit != 0 || incomplete {
            return Err(invalid(
                "A passing run needs all flow results and exit code zero.",
            ));
        }
    }
    let failure = text(fields, "failureKind", 50);
    database.execute("UPDATE flow_runs SET status=?2,exit_code=?3,finished_by='client',finished_at=?4,message=?5,
        failure_kind=CASE WHEN ?2='passed' OR (?2='aborted' AND ?3 IN (130,143)) THEN NULL ELSE COALESCE(?6,(SELECT json_extract(result,'$.failureKind') FROM flow_cases WHERE run_id=?1 AND status='failed' ORDER BY json_extract(result,'$.failureKind')='product' DESC,idx LIMIT 1)) END WHERE id=?1",
        params![run,status,exit,now,text(fields,"errorMessage",4000),failure])?;
    Ok(())
}

pub fn writable(database: &Connection, actor: &Actor, run: &str) -> Result<()> {
    let (owner, running) = database.query_row(
        "SELECT owner,status='running' FROM flow_runs WHERE id=?1",
        [run],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?)),
    )?;
    if owner != actor.id && owner != writer(actor) {
        return Err(denied());
    }
    if !running {
        return Err(Error(
            StatusCode::CONFLICT,
            "This run has already finished.".into(),
        ));
    }
    Ok(())
}

fn completed(database: &Connection, run: &str, index: i64) -> Result<bool> {
    Ok(database.query_row(
        "SELECT status IN ('passed','failed') FROM flow_cases WHERE run_id=?1 AND idx=?2",
        params![run, index],
        |row| row.get(0),
    )?)
}

pub fn screenshot_target(
    database: &Connection,
    actor: &Actor,
    run: &str,
    index: i64,
) -> Result<()> {
    writable(database, actor, run)?;
    let flow = index.to_string();
    let path = ["flows", flow.as_str(), "screenshot"];
    crate::unkept::check_run(database, run, &path, &Value::Null)?;
    if !completed(database, run, index)? {
        return Err(Error(
            StatusCode::CONFLICT,
            "Report a passed or failed flow first.".into(),
        ));
    }
    Ok(())
}

pub fn screenshot(
    database: &Connection,
    run: &str,
    index: &str,
) -> Result<crate::library::Download> {
    let index = index.parse::<i64>().map_err(|_| missing())?;
    let image = database.query_row("SELECT screenshot,screenshot_mime FROM flow_cases WHERE run_id=?1 AND idx=?2 AND screenshot IS NOT NULL",
        params![run,index], |row| Ok(crate::library::Download { file: row.get(0)?, mime: row.get(1)?, name: None }))?;
    if !crate::secrets::well_formed(&image.file)
        || !matches!(image.mime.as_str(), "image/png" | "image/jpeg")
    {
        return Err(missing());
    }
    Ok(image)
}

pub fn store_screenshot(
    database: &Connection,
    run: &str,
    index: i64,
    file: &str,
    mime: &str,
    now: i64,
) -> Result<()> {
    database.execute("UPDATE flow_cases SET screenshot=?3,screenshot_mime=?4,result=json_set(result,'$.screenshotNote',NULL) WHERE run_id=?1 AND idx=?2",
        params![run,index,file,mime])?;
    database.execute(
        "UPDATE flow_runs SET updated_at=?2 WHERE id=?1",
        params![run, now],
    )?;
    Ok(())
}

pub fn missed_screenshot(
    database: &Connection,
    run: &str,
    index: i64,
    status: StatusCode,
) -> Result<()> {
    let note = match status {
        StatusCode::PAYLOAD_TOO_LARGE => "too-large",
        StatusCode::UNSUPPORTED_MEDIA_TYPE => "not-image",
        StatusCode::INSUFFICIENT_STORAGE => "storage-full",
        _ => return Ok(()),
    };
    database.execute("UPDATE flow_cases SET result=json_set(result,'$.screenshotNote',?3) WHERE run_id=?1 AND idx=?2 AND screenshot IS NULL",
        params![run,index,note])?;
    Ok(())
}

pub fn update(
    database: &Connection,
    actor: &Actor,
    run: &str,
    path: &[&str],
    fields: &Value,
    now: i64,
) -> Result<Value> {
    writable(database, actor, run)?;
    let deadline: Option<i64> = database.query_row(
        "SELECT report_deadline FROM flow_runs WHERE id=?1",
        [run],
        |row| row.get(0),
    )?;
    if deadline.is_some_and(|end| end <= now) {
        return Err(Error(
            StatusCode::CONFLICT,
            "Runner heartbeat expired.".into(),
        ));
    }
    crate::unkept::check_run(database, run, path, fields)?;
    let mut response = json!({"ok":true});
    match path {
        ["heartbeat"] if deadline.is_some() => {
            database.execute(
                "UPDATE flow_runs SET report_deadline=MAX(report_deadline,?2) WHERE id=?1",
                params![run, now + REPORT_TTL],
            )?;
        }
        ["cases"] => {
            if cases(database, run, fields)? {
                response["resultsStored"] = json!(true);
            }
        }
        ["device"] => {
            let mut data = device(fields);
            data["cold"] = json!(fields["cold"].as_bool());
            let key = data["sessionId"]
                .as_str()
                .or_else(|| data["deviceId"].as_str())
                .unwrap_or("default")
                .to_owned();
            for name in ["done", "failed"] {
                let steps = fields["runReset"][name]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(50)
                    .filter_map(Value::as_str)
                    .map(|step| step.chars().take(500).collect::<String>())
                    .collect::<Vec<_>>();
                data["runReset"][name] = json!(steps);
            }
            database.execute("INSERT INTO flow_devices(run_id,session,device) VALUES(?1,?2,?3) ON CONFLICT(run_id,session) DO UPDATE SET device=excluded.device",params![run,key,data.to_string()])?;
            let total: i64 = database.query_row(
                "SELECT COUNT(*) FROM flow_devices WHERE run_id=?1",
                [run],
                |row| row.get(0),
            )?;
            if total > 64 {
                return Err(invalid("Report up to 64 devices per run."));
            }
        }
        ["flows", number, rest @ ..] => {
            let index = number.parse::<i64>().map_err(|_| missing())?;
            let changed = match rest {
                ["start"] => {
                    required(fields, "sessionId", 200)?;
                    database.execute("UPDATE flow_cases SET status='running',device=?3,started_at=COALESCE(started_at,?4) WHERE run_id=?1 AND idx=?2 AND status IN ('pending','running')",params![run,index,device(fields).to_string(),now])?
                }
                [] => result(database, run, index, fields)?,
                _ => return Err(missing()),
            };
            if changed == 0 {
                return Err(missing());
            }
        }
        ["finish"] => finish(database, run, fields, now)?,
        _ => return Err(missing()),
    }
    database.execute(
        "UPDATE flow_runs SET updated_at=?2 WHERE id=?1",
        params![run, now],
    )?;
    Ok(response)
}

const SELECT: &str = "SELECT r.*,a.name AS app,b.platform,COALESCE(b.version_name,b.file_version) AS version,COALESCE(b.build_number,b.file_number) AS number,
    (SELECT json_array(COUNT(*),COUNT(*) FILTER (WHERE status='passed'),COUNT(*) FILTER (WHERE status='failed'),
        COUNT(*) FILTER (WHERE status='skipped')) FROM flow_cases WHERE run_id=r.id) AS counts,
    (SELECT json_group_object(cause,json_object('count',amount,'first',first_idx)) FROM
        (SELECT CASE WHEN json_extract(result,'$.flaky')=1 THEN 'flaky'
                WHEN json_extract(result,'$.failureKind') IN ('product','environment') THEN json_extract(result,'$.failureKind')
                ELSE 'unknown' END AS cause,COUNT(*) AS amount,MIN(idx) AS first_idx
         FROM flow_cases WHERE run_id=r.id AND status='failed' GROUP BY cause)) AS failure_groups";
const FROM: &str =
    "FROM flow_runs r LEFT JOIN builds b ON b.id=r.build_id LEFT JOIN apps a ON a.id=b.app_id";

fn summary(row: &Row) -> rusqlite::Result<Value> {
    let string = |key: &str| row.get::<_, Option<String>>(key);
    let number = |key: &str| row.get::<_, Option<i64>>(key);
    let ci = json_column(row, "ci")?;
    // Total, passed, failed and skipped flows.
    let counts = json_column(row, "counts")?;
    let groups = json_column(row, "failure_groups")?;
    let flaky = groups["flaky"]["count"].as_i64().unwrap_or_default();
    let build = if let Some(build_id) = number("build_id")? {
        json!({"id":build_id,"appName":string("app")?,"versionName":string("version")?,"buildNumber":string("number")?,"platform":string("platform")?})
    } else {
        Value::Null
    };
    Ok(
        json!({"id":string("id")?,"status":string("status")?,"failureKind":string("failure_kind")?,"errorMessage":string("message")?,
        "createdAt":number("created_at")?,"finishedAt":number("finished_at")?,"createdBy":string("author")?,"finishedBy":string("finished_by")?,"client":string("client")?,
        "exitCode":number("exit_code")?,"isCi":!ci.is_null(),"ci":ci,"build":build,"total":counts[0],"passed":counts[1],
        "failed":counts[2],"flakyCount":flaky,"failureGroups":groups,"skipped":counts[3],"serviceTier":json_column(row, "service_tier")?,"resetRequested":row.get::<_,bool>("reset_requested")?}),
    )
}

/// The query of [`list`]. It holds no text from the request, only the numbers of the parameters,
/// and names all of them whatever the filters.
fn list_sql(by_build: bool, by_status: bool, after: bool) -> String {
    // Only the hub can add a patch, on the last failed step. Inspect the stored
    // suggestions so older reports work without indexing selector text or returning it.
    // Older hubs could accept repeated keys or round a wait. Each decoded field
    // must occur once on each side before pagination. A selector is flat except
    // for its single 'at' pair, whose indices are integers rather than field names.
    // Two positive filters must match one flow. A negative excludes any match in scope.
    let order = if after { "ASC" } else { "DESC" };
    // SQLite uses an index for a plain comparison only. With both filters the unary plus leaves
    // the status out of that choice: one build usually has fewer runs than one status.
    let build = if by_build {
        "r.build_id=?4"
    } else {
        "(?4 IS NULL OR r.build_id=?4)"
    };
    let status = match (by_status, by_build) {
        (false, _) => "(?5 IS NULL OR r.status=?5)",
        (true, false) => "r.status=?5",
        (true, true) => "+r.status=?5",
    };
    format!("{SELECT},
        CASE WHEN ?12 IS NOT NULL THEN (
            SELECT json_object('flow',idx,'step',json_array_length(result,'$.steps')-1)
            FROM flow_cases WHERE run_id=r.id
            AND status='failed' AND (?6 IS NULL OR instr(lower(name),lower(?6))>0)
            AND (?11 IS NULL OR json_extract(result,'$.failureKind')=?11)
            AND (?12=0 OR ?8 IS NOT 1 OR json_extract(result,'$.flaky')=1)
            AND EXISTS(SELECT 1 FROM json_each(result,'$.steps[#-1].suggestions') AS suggestion
                WHERE json_extract(suggestion.value,'$.patch[0].op')='replace'
                AND CASE WHEN json_valid(json_extract(suggestion.value,'$.yaml')) THEN
                    NOT EXISTS(
                        SELECT 1 FROM (
                            SELECT key,type,atom,0 AS side
                            FROM json_tree(json_extract(suggestion.value,'$.yaml'))
                            WHERE parent IS NOT NULL
                            UNION ALL
                            SELECT key,type,atom,1
                            FROM json_tree(suggestion.value,'$.patch[0].value')
                            WHERE parent IS NOT NULL
                        ) GROUP BY key,type,atom HAVING count(*)<>2 OR sum(side)<>1)
                ELSE 0 END)
            ORDER BY idx LIMIT 1) END AS patch_target
        {FROM} WHERE (?1 IS NULL OR r.seq<?1) AND (?2 IS NULL OR r.seq>?2) AND (?3 IS NULL OR (r.ci IS NOT NULL)=?3)
        AND {build} AND {status}
        AND ((?6 IS NULL AND ?11 IS NULL) OR EXISTS(SELECT 1 FROM flow_cases WHERE run_id=r.id
            AND (?6 IS NULL OR instr(lower(name),lower(?6))>0)
            AND (?11 IS NULL OR (status='failed' AND json_extract(result,'$.failureKind')=?11))))
        AND (?7 IS NULL OR r.failure_kind=?7)
        AND (?8 IS NULL OR ?8=EXISTS(SELECT 1 FROM flow_cases WHERE run_id=r.id
            AND status='failed' AND (?6 IS NULL OR instr(lower(name),lower(?6))>0)
            AND (?11 IS NULL OR json_extract(result,'$.failureKind')=?11)
            AND json_extract(result,'$.flaky')=1))
        AND (?12 IS NULL OR ?12=(patch_target IS NOT NULL))
        AND (?9 IS NULL OR instr(lower(r.id),lower(?9))>0 OR instr(lower(r.author),lower(?9))>0
            OR instr(lower(a.name),lower(?9))>0 OR instr(lower(json_extract(r.ci,'$.branch')),lower(?9))>0
            OR instr(lower(json_extract(r.ci,'$.commit')),lower(?9))>0)
        ORDER BY r.seq {order} LIMIT ?10")
}

pub fn list(database: &Connection, query: &Value) -> Result<Value> {
    let limit = query["limit"]
        .as_str()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(crate::RUN_PAGE_SIZE)
        .clamp(1, 100);
    let before = query.get("before").map(id).transpose()?;
    let after = query.get("after").map(id).transpose()?;
    if before.is_some() && after.is_some() {
        return Err(invalid("Choose one page direction."));
    }
    let ci = match query["ci"].as_str() {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    };
    let build_id = query.get("build").map(id).transpose()?;
    let kind = |field: &str| match query[field].as_str() {
        None | Some("") => Ok(None),
        Some(kind @ ("product" | "environment")) => Ok(Some(kind)),
        _ => Err(invalid(
            "Choose product or environment as the failure cause.",
        )),
    };
    let failure = kind("failureKind")?;
    let flow_failure = kind("flowFailureKind")?;
    let flaky = match query.get("flaky").and_then(Value::as_str) {
        None | Some("") => None,
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => return Err(invalid("Choose 1 or 0 for flaky.")),
    };
    let patch = match query["hasSelectorPatch"].as_str() {
        None | Some("") => None,
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => return Err(invalid("Choose 1 or 0 for hasSelectorPatch.")),
    };
    let context = query["context"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if context.is_some_and(|value| value.contains('\0') || value.chars().count() > 500) {
        return Err(invalid("Enter up to 500 characters to find a run."));
    }
    let status = text(query, "status", 50);
    let sql = list_sql(build_id.is_some(), status.is_some(), after.is_some());
    let mut results = database
        .prepare(&sql)?
        .query_map(
            params![
                before,
                after,
                ci,
                build_id,
                status,
                text(query, "flow", 500),
                failure,
                flaky,
                context,
                limit + 1,
                flow_failure,
                patch
            ],
            |row| {
                let mut item = summary(row)?;
                if patch == Some(true) {
                    item["selectorPatchTarget"] = json_column(row, "patch_target")?;
                }
                Ok((row.get::<_, i64>("seq")?, item))
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = results.len() > limit as usize;
    results.truncate(limit as usize);
    if after.is_some() {
        results.reverse();
    }
    let next = results
        .last()
        .filter(|_| after.is_some() || more)
        .map(|entry| entry.0);
    let previous = results
        .first()
        .filter(|_| before.is_some() || (after.is_some() && more))
        .map(|entry| entry.0);
    Ok(
        json!({"items":results.into_iter().map(|entry|entry.1).collect::<Vec<_>>(),"nextCursor":next,"prevCursor":previous}),
    )
}

/// Old hubs could drop a duplicate field or round a wait in a replacement.
/// Keep its original text for review, without changing the recorded result.
fn check_stored_selectors(result: &mut Value) {
    // Only the final step could have received a patch.
    let Some(suggestions) = result
        .get_mut("steps")
        .and_then(Value::as_array_mut)
        .and_then(|steps| steps.last_mut())
        .and_then(|step| step.get_mut("suggestions"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for suggestion in suggestions {
        if suggestion.get("patch").is_some()
            && suggestion["yaml"]
                .as_str()
                .and_then(selector_value)
                .as_ref()
                != Some(&suggestion["patch"][0]["value"])
            && let Some(fields) = suggestion.as_object_mut()
        {
            fields.remove("patch");
        }
    }
}

pub fn detail(database: &Connection, run: &str) -> Result<Value> {
    let mut data = database.query_row(&format!("{SELECT} {FROM} WHERE r.id=?1"), [run], summary)?;
    let running = data["status"] == "running";
    let closed = video::implicit_end(
        data["finishedAt"].as_i64(),
        data["finishedBy"] == "hub",
        crate::fleet::now(),
    );
    let flows = database
        .prepare("SELECT c.*,v.file IS NULL AS evicted,v.bytes,v.reason,json_extract(v.meta,'$.notRecorded') AS not_recorded
            FROM flow_cases c LEFT JOIN flow_videos v USING(run_id,idx) WHERE c.run_id=?1 ORDER BY c.idx")?
        .query_map([run], |row| {
            let mut result = json_column(row, "result")?;
            check_stored_selectors(&mut result);
            let mut status = row.get::<_, String>("status")?;
            if !running && matches!(status.as_str(), "pending" | "running") {
                status = "not-run".into();
            }
            result["idx"] = json!(row.get::<_, i64>("idx")?);
            result["name"] = json!(row.get::<_, String>("name")?);
            result["file"] = json!(row.get::<_, Option<String>>("file")?);
            result["startedAt"] = json!(row.get::<_, Option<i64>>("started_at")?);
            result["device"] = json_column(row, "device")?;
            result["hasScreenshot"] = json!(row.get::<_, Option<String>>("screenshot")?.is_some());
            let pending = result.as_object_mut().and_then(|fields| fields.remove("videoPending")) == Some(Value::Bool(true));
            result["video"] = video::summary(row, closed, pending)?;
            result["status"] = json!(status);
            Ok(result)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let devices = database
        .prepare("SELECT device FROM flow_devices WHERE run_id=?1 ORDER BY session")?
        .query_map([run], |row| json_column(row, "device"))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    data["deviceReset"] = json!({"requested":data["resetRequested"],"devices":devices});
    data["flows"] = Value::Array(flows);
    Ok(data)
}

#[cfg(test)]
mod reporting_tests {
    use super::*;
    use crate::{accounts::Role, history::History};

    #[test]
    fn ambiguous_selector_suggestions_stay_copy_only() {
        let report = |yaml: &str| {
            let row = json!({
                "index":0, "name":"tap", "status":"failed", "durationMs":1,
                "selectorPath":"/steps/0/tap", "sourceSha256":"ab".repeat(32),
                "suggestions":[{"yaml":yaml}]
            });
            steps(&json!({"status":"failed", "failureKind":"product", "steps":[row]}))
                .unwrap()[0]["suggestions"][0].clone()
        };
        let valid = report(r#"{"\u0069d":"save","at":[0,1]}"#);
        assert_eq!(valid["patch"][0]["value"], json!({"id":"save","at":[0,1]}));
        for yaml in [
            r#"{"id":"first","id":"save"}"#,
            r#"{"id":"first","\u0069d":"save"}"#,
            r#"{"id":"save","at":[1,0],"a\u0074":[0,1]}"#,
            r#"{"id":"save"} {"id":"other"}"#,
        ] {
            assert_eq!(report(yaml), json!({"yaml":yaml}));
        }
    }

    #[test]
    fn historical_duplicate_selector_fields_stay_copy_only_in_details_and_filters() {
        let scratch = tempfile::tempdir().unwrap();
        let now = 1_800_000_000;
        let history = History::open(scratch.path(), now).unwrap();
        let db = history.database();
        let owner = Actor {
            id: "qa".into(),
            token_id: None,
            name: "QA".into(),
            role: Role::Qa,
        };
        let body = json!({"client":"test","flows":[{"name":"Login"},{"name":"Buy"}]});
        let run = create(&db, &owner, &body, now).unwrap()["id"].clone();
        let run = run.as_str().unwrap();
        let report = |index: i64, yaml: &str, value: Value| {
            let result = json!({"failureKind":"product","status":"failed","steps":[{
                "name":"tap","status":"failed","index":0,"suggestions":[{
                    "yaml":yaml,"patch":[{"op":"replace","path":"/steps/0/tap","value":value}]
                }]
            }]});
            db.execute(
                "UPDATE flow_cases SET status='failed', result=?1 WHERE run_id=?2 AND idx=?3",
                params![result.to_string(), run, index],
            )
            .unwrap();
        };
        let duplicate = r#"{"id":"other","\u0069d":"save"}"#;
        // Old hubs took the last copy of a repeated field when creating a patch.
        report(0, duplicate, json!({"id":"save"}));
        let stored = detail(&db, run).unwrap();
        let first = &stored["flows"][0]["steps"][0]["suggestions"][0];
        assert_eq!(first, &json!({"yaml":duplicate}));
        let matching =
            |flag: &str| list(&db, &json!({"hasSelectorPatch":flag})).unwrap()["items"].clone();
        assert_eq!(matching("1"), json!([]));
        assert_eq!(matching("0")[0]["id"], run);

        // An older parser could round a wait while making a patch and keep the
        // original suggestion beside it. The detail then has no patch to offer.
        let original = r#"{"within":0.9259259259259259,"id":"save"}"#;
        report(1, original, json!({"id":"save","within":0.925925925925926}));
        let stored = detail(&db, run).unwrap();
        let copy = &stored["flows"][1]["steps"][0]["suggestions"][0];
        assert_eq!(copy, &json!({"yaml":original}));
        assert_eq!(matching("1"), json!([]));
        assert_eq!(matching("0")[0]["id"], run);

        report(1, original, json!({"id":"save","within":25.0 / 27.0}));
        assert_eq!(matching("1")[0]["selectorPatchTarget"]["flow"], 1);
        report(1, r#"{"\u0069d":"save"}"#, json!({"id":"save"}));
        assert_eq!(
            matching("1")[0]["selectorPatchTarget"],
            json!({"flow":1,"step":0})
        );
        assert_eq!(matching("0"), json!([]));
        let stored = detail(&db, run).unwrap();
        let second = &stored["flows"][1]["steps"][0]["suggestions"][0];
        assert_eq!(second["patch"][0]["value"], json!({"id":"save"}));
        // Reading a historical run must not rewrite its evidence.
        let unchanged: String = db
            .query_row(
                "SELECT result FROM flow_cases WHERE run_id=?1 AND idx=0",
                [run],
                |row| row.get(0),
            )
            .unwrap();
        assert!(serde_json::from_str::<Value>(&unchanged).unwrap()["steps"][0]["suggestions"][0]["patch"].is_array());
    }

    #[test]
    fn selector_patch_round_trips_the_suggested_fractions_in_run_details() {
        let fraction = 25.0 / 27.0;
        let value = json!({"id":"save","at":[fraction,1],"timeout":fraction});
        let row = json!({
            "index":0, "name":"tap", "status":"failed", "durationMs":1,
            "selectorPath":"/steps/0/tapOn", "sourceSha256":"ab".repeat(32),
            "suggestions":[{"yaml":value.to_string()}]
        });
        let report =
            steps(&json!({"status":"failed","failureKind":"product","steps":[row]})).unwrap();
        let stored = json!({"steps":report}).to_string();
        let mut result: Value = serde_json::from_str(&stored).unwrap();
        check_stored_selectors(&mut result);
        let suggestion = &result["steps"][0]["suggestions"][0];
        assert_eq!(suggestion["yaml"], value.to_string());
        assert_eq!(suggestion["patch"][0]["value"], value);
    }

    #[test]
    fn selector_repairs_match_the_reported_action_and_keep_touch_options_bounded() {
        let digest = "ab".repeat(32);
        let step = json!({
            "index":0,"name":"long_press","status":"failed","durationMs":1,
            "selectorPath":"/steps/0/longPressOn/on","sourceSha256":digest
        });
        let value = json!({"id":"save","at":[0,1],"timeout":3});
        let yaml = value.to_string();
        let patch = selector_patch(&step, 0, &yaml).unwrap();
        assert_eq!(
            patch,
            json!([{"op":"replace","path":step["selectorPath"],"sourceSha256":digest,"value":value}])
        );
        for path in [
            "/steps/0/tapOn/on",
            "/steps/0/longPressOn/on/at",
            "/steps/0/longPressOn/on/target",
            "/steps/00/longPressOn/on",
        ] {
            let mut bad = step.clone();
            bad["selectorPath"] = json!(path);
            assert!(selector_patch(&bad, 0, &yaml).is_none());
        }
        for bad in [
            json!({"id":"save","at":[0,1,0]}),
            json!({"id":"save","at":[0,1.1]}),
            json!({"id":"save","at":[0,"1"]}),
            json!({"id":"save","timeout":601}),
            json!({"id":"save","timeout":1,"within":1}),
            json!({"id":"save","checked":true}),
            json!({"id":"save","at":[0,1],"expect":{}}),
        ] {
            assert!(selector_patch(&step, 0, &bad.to_string()).is_none());
        }
        let mut pinch = step.clone();
        pinch["name"] = json!("pinch");
        pinch["selectorPath"] = json!("/steps/0/pinch/target");
        assert!(selector_patch(&pinch, 0, &yaml).is_none());
    }

    #[test]
    fn switch_outcomes_survive_reporting_and_a_late_result_cannot_replace_them() {
        let scratch = tempfile::tempdir().unwrap();
        let now = 1_800_000_000;
        let history = History::open(scratch.path(), now).unwrap();
        let db = history.database();
        let owner = Actor {
            id: "qa".into(),
            token_id: None,
            name: "QA".into(),
            role: Role::Qa,
        };
        let cases = [
            ("already_satisfied", "passed", None, None),
            ("changed", "passed", Some("verified"), Some("confirmed")),
            ("refused", "failed", None, None),
            ("failed", "failed", Some("verified"), Some("failed")),
            ("uncertain", "failed", None, None),
            ("uncertain", "failed", Some("verified"), None),
        ];
        let flows = vec![json!({"name":"Setting"}); cases.len()];
        let run = create(&db, &owner, &json!({"client":"test","flows":flows}), now).unwrap();
        let id = run["id"].as_str().unwrap();
        for (index, (change, status, reach, effect)) in cases.iter().enumerate() {
            let name = if index % 2 == 0 {
                "turn_off"
            } else {
                "turn_on"
            };
            let report = json!({"status":status,"durationMs":1,"steps":[
                {"name":name,"status":status,"durationMs":1,"stateChange":change,"reach":reach,"effect":effect}
            ]});
            update(
                &db,
                &owner,
                id,
                &["flows", &index.to_string()],
                &report,
                now,
            )
            .unwrap();
        }
        update(
            &db,
            &owner,
            id,
            &["finish"],
            &json!({"status":"aborted","exitCode":130}),
            now,
        )
        .unwrap();
        let late = json!({"status":"passed","durationMs":1,"steps":[]});
        assert!(matches!(
            update(&db, &owner, id, &["flows", "0"], &late, now),
            Err(Error(StatusCode::CONFLICT, _))
        ));
        let run = detail(&db, id).unwrap();
        assert_eq!(run["exitCode"], 130);
        for (index, (change, status, _, _)) in cases.into_iter().enumerate() {
            let step = &run["flows"][index]["steps"][0];
            assert_eq!(step["stateChange"], change);
            assert_eq!(step["status"], status);
        }
    }

    #[test]
    fn switch_outcomes_never_infer_or_coerce_missing_unrelated_or_conflicting_evidence() {
        let old = json!({"name":"turn_off","status":"passed","durationMs":1,"reach":"verified","effect":"confirmed"});
        let report = |step: &Value| {
            steps(&json!({"status":"passed","steps":[step]}))
                .unwrap()
                .remove(0)
        };
        let legacy = report(&old);
        assert!(legacy.get("stateChange").is_none());
        for change in [
            json!("private text"),
            json!(" changed "),
            json!({"changed":true}),
            json!(true),
            Value::Null,
        ] {
            let mut bad = old.clone();
            bad["stateChange"] = change;
            assert_eq!(report(&bad), legacy);
        }
        for (field, value) in [
            ("name", json!("tap")),
            ("index", json!(1)),
            ("status", json!("failed")),
            ("effect", json!("failed")),
            ("reach", json!("unchecked")),
            ("stateChange", json!("already_satisfied")),
            ("stateChange", json!("uncertain")),
        ] {
            let mut bad = old.clone();
            bad["stateChange"] = json!("changed");
            bad[field] = value;
            assert!(report(&bad).get("stateChange").is_none(), "{field}");
        }
    }

    #[test]
    fn a_failed_check_keeps_its_file_lines_within_limits_and_an_older_report_needs_none() {
        let check = json!({"group":"appear","entry":1,"before":false,"numeric":false});
        let mut step = json!({
            "index":0,"name":"tap","status":"failed","effect":"failed","durationMs":1,
            "expectations":[check], "removeLines":[[4, 6], [9, 9]],
        });
        step["expectations"][0]["line"] = json!(5);
        let report = |step: &Value| {
            steps(&json!({"status":"failed","failureKind":"product","steps":[step]}))
                .unwrap()
                .remove(0)
        };
        let row = report(&step);
        assert_eq!(row["expectations"][0]["line"], 5);
        assert_eq!(row["removeLines"], json!([[4, 6], [9, 9]]));

        for lines in [
            json!([[6, 4]]),
            json!([[0, 4]]),
            json!([[1, 1_000_001]]),
            json!([[1, 2, 3]]),
            Value::Array(vec![json!([1, 1]); 17]),
            json!([["1", "2"]]),
        ] {
            let mut bad = step.clone();
            bad["removeLines"] = lines;
            let row = report(&bad);
            assert!(row.get("removeLines").is_none(), "{row}");
            assert!(row.get("expectations").is_some());
        }
        step["expectations"][0]["line"] = json!(0);
        assert!(report(&step)["expectations"][0].get("line").is_none());

        let old = json!({
            "index":0,"name":"tap","status":"failed","effect":"failed","durationMs":1,
            "expectations":[check],
        });
        let row = report(&old);
        assert_eq!(row["expectations"], json!([check]));
        assert!(row.get("removeLines").is_none());
    }

    #[test]
    fn a_report_keeps_plain_names_of_the_element_and_the_check_and_nothing_else() {
        let step = json!({
            "index":0,"name":"tap","status":"failed","effect":"failed","durationMs":1,
            "suggestions":[
                {"yaml":"{\"id\":\"save\"}","element":{"id":"save","label":"Save","role":"Button","value":"typed"}},
                {"yaml":"{\"id\":\"other\"}","element":{"label":"a".repeat(129),"role":"two\nlines"}},
                {"yaml":"{\"id\":\"old\"}"},
            ],
            "expectations":[
                {"group":"appear","entry":1,"before":false,"numeric":false,"expected":{"text":"Saved","role":"text","found":"typed"}},
                {"group":"appear","entry":2,"before":false,"numeric":false,"expected":{"text":"${NAME}"}},
                {"group":"gone","entry":1,"before":false,"numeric":false,"expected":"Saved"},
            ],
        });
        let row = steps(&json!({"status":"failed","failureKind":"product","steps":[step]}))
            .unwrap()
            .remove(0);
        assert_eq!(
            row["suggestions"][0]["element"],
            json!({"id":"save","label":"Save","role":"Button"})
        );
        assert_eq!(
            row["expectations"][0]["expected"],
            json!({"text":"Saved","role":"text"})
        );
        for bare in [
            &row["suggestions"][1],
            &row["suggestions"][2],
            &row["expectations"][1],
            &row["expectations"][2],
        ] {
            assert!(bare.get("element").is_none() && bare.get("expected").is_none());
        }
    }

    #[test]
    fn a_report_that_only_says_there_is_no_screenshot_records_not_taken() {
        for (sent, kept) in [
            (json!(true), Some("not-taken")),
            (json!("connection-lost"), Some("connection-lost")),
            (json!(false), None),
            (json!("because"), None),
            (json!(1), None),
            (Value::Null, None),
        ] {
            let fields = json!({"screenshotMissed": sent});
            assert_eq!(screenshot_missed(&fields), kept, "{sent}");
        }
    }

    #[test]
    fn results_in_a_list_count_towards_the_limit_of_the_run() {
        let scratch = tempfile::tempdir().unwrap();
        let now = 1_800_000_000;
        let owner = Actor {
            id: "qa".into(),
            token_id: None,
            name: "QA".into(),
            role: Role::Qa,
        };
        let history = History::open(scratch.path(), now).unwrap();
        let mut db = history.database();
        let step =
            json!({"name":"tap","status":"passed","durationMs":1,"message":"x".repeat(1000)});
        let result = json!({"status":"passed","durationMs":1,"steps":vec![step; 5000]});
        let flow = json!({"name":"Login","result":result});
        for (flows, stored) in [(vec![flow.clone()], true), (vec![flow; 2], false)] {
            let request = db.transaction().unwrap();
            let body = json!({"client":"test","flows":flows});
            match create(&request, &owner, &body, now) {
                Ok(response) => assert!(stored && response["resultsStored"] == true),
                Err(Error(status, _)) => {
                    assert!(!stored);
                    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
                }
            }
        }
    }

    #[test]
    fn the_list_and_a_run_count_its_flows_by_status() {
        let scratch = tempfile::tempdir().unwrap();
        let now = 1_800_000_000;
        let history = History::open(scratch.path(), now).unwrap();
        let db = history.database();
        let actor = Actor {
            id: "qa".into(),
            token_id: None,
            name: "QA".into(),
            role: Role::Qa,
        };
        let flows: Vec<_> = (0..7)
            .map(|n| json!({"name":format!("Flow {n}")}))
            .collect();
        let body = json!({"client":"test","flows":flows});
        let empty = create(&db, &actor, &body, now).unwrap()["id"].clone();
        let empty = empty.as_str().unwrap();
        db.execute("DELETE FROM flow_cases WHERE run_id=?1", [empty])
            .unwrap();
        let run = create(&db, &actor, &body, now).unwrap()["id"].clone();
        let run = run.as_str().unwrap();
        // Three passed, two failed, one skipped and, below, one running.
        for (index, status) in ["passed", "passed", "passed", "failed", "failed", "skipped"]
            .iter()
            .enumerate()
        {
            let fields = json!({"status":status,"durationMs":1,"steps":[]});
            let path = ["flows", &index.to_string()];
            update(&db, &actor, run, &path, &fields, now).unwrap();
        }
        let start = json!({"sessionId":"session"});
        update(&db, &actor, run, &["flows", "6", "start"], &start, now).unwrap();
        let more = json!({"client":"test","flows":[{"name":"Waiting"}]});
        let waiting = create(&db, &actor, &more, now).unwrap()["id"].clone();
        let waiting = waiting.as_str().unwrap();

        let page = list(&db, &json!({})).unwrap();
        for (id, expected) in [
            (run, [7, 3, 2, 1]),
            (waiting, [1, 0, 0, 0]),
            (empty, [0, 0, 0, 0]),
        ] {
            let listed = page["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == id)
                .unwrap();
            for data in [listed, &detail(&db, id).unwrap()] {
                let counts = ["total", "passed", "failed", "skipped"].map(|key| data[key].as_i64());
                assert_eq!(counts, expected.map(Some), "{data}");
            }
        }
    }

    /// Thirty runs, numbered from 1, that alternate between two builds and take three statuses in
    /// turn.
    fn runs_of_two_builds(db: &Connection) {
        db.execute_batch(
            "INSERT INTO apps(id,name,created_at) VALUES(1,'Lakeside',0);
             INSERT INTO builds(id,app_id,platform,uploader,uploaded_at,file,bytes)
             VALUES(1,1,'ios','QA',0,'one',1),(2,1,'ios','QA',0,'two',1);",
        )
        .unwrap();
        for seq in 1..=30_i64 {
            let status = ["passed", "failed", "aborted"][(seq % 3) as usize];
            db.execute(
                "INSERT INTO flow_runs(seq,id,build_id,owner,author,client,reset_requested,status,
                 created_at,updated_at) VALUES(?1,?2,?3,'qa','QA','test',0,?4,1,1)",
                params![seq, format!("run-{seq}"), seq % 2 + 1, status],
            )
            .unwrap();
        }
    }

    #[test]
    fn runs_of_a_build_or_status_keep_their_order_and_cursors_in_both_directions() {
        let scratch = tempfile::tempdir().unwrap();
        let history = History::open(scratch.path(), 1_800_000_000).unwrap();
        let db = history.database();
        runs_of_two_builds(&db);
        // Build 1 has the even runs, and every third run passed.
        type Matches = fn(i64) -> bool;
        let filters: [(Value, Matches, usize); 3] = [
            (json!({"build":"1"}), |seq| seq % 2 == 0, 15),
            (json!({"status":"passed"}), |seq| seq % 3 == 0, 10),
            (
                json!({"build":"1","status":"passed"}),
                |seq| seq % 6 == 0,
                5,
            ),
        ];
        for (filter, matches, amount) in filters {
            let expected: Vec<i64> = (1..=30).rev().filter(|seq| matches(*seq)).collect();
            assert_eq!(expected.len(), amount);
            let pages: Vec<&[i64]> = expected.chunks(2).collect();
            let read = |direction: &str, cursor: &Value| {
                let mut query = filter.clone();
                query["limit"] = json!("2");
                if !cursor.is_null() {
                    query[direction] = json!(cursor.to_string());
                }
                list(&db, &query).unwrap()
            };
            let ids = |page: &[i64]| -> Vec<String> {
                page.iter().map(|seq| format!("run-{seq}")).collect()
            };
            let listed = |page: &Value| -> Vec<String> {
                let items = page["items"].as_array().unwrap().iter();
                items
                    .map(|item| item["id"].as_str().unwrap().to_owned())
                    .collect()
            };
            let mut cursor = Value::Null;
            for (index, page) in pages.iter().enumerate() {
                let answer = read("before", &cursor);
                assert_eq!(listed(&answer), ids(page), "{filter}");
                let next = (index + 1 < pages.len()).then_some(page[page.len() - 1]);
                let previous = (index > 0).then_some(page[0]);
                assert_eq!(answer["nextCursor"], json!(next), "{filter}");
                assert_eq!(answer["prevCursor"], json!(previous), "{filter}");
                cursor = answer["nextCursor"].clone();
            }
            let mut cursor = json!(pages[pages.len() - 1][0]);
            for (index, page) in pages.iter().enumerate().rev().skip(1) {
                let answer = read("after", &cursor);
                assert_eq!(listed(&answer), ids(page), "{filter}");
                let previous = (index > 0).then_some(page[0]);
                assert_eq!(
                    answer["nextCursor"],
                    json!(page[page.len() - 1]),
                    "{filter}"
                );
                assert_eq!(answer["prevCursor"], json!(previous), "{filter}");
                cursor = answer["prevCursor"].clone();
            }
        }
    }

    #[test]
    fn a_build_or_status_filter_reads_its_index_in_the_order_of_the_list() {
        let scratch = tempfile::tempdir().unwrap();
        let history = History::open(scratch.path(), 1_800_000_000).unwrap();
        let db = history.database();
        for (by_build, by_status, index) in [
            (true, false, "flow_runs_by_build (build_id=?)"),
            (true, true, "flow_runs_by_build (build_id=?)"),
            (false, true, "flow_runs_by_status (status=?)"),
        ] {
            for after in [false, true] {
                let sql = list_sql(by_build, by_status, after);
                let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
                // The steps of the list itself: those of the queries inside it have a parent.
                let steps: Vec<String> = statement
                    .raw_query()
                    .mapped(|row| Ok((row.get::<_, i64>("parent")?, row.get("detail")?)))
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .unwrap()
                    .into_iter()
                    .filter_map(|(parent, detail)| (parent == 0).then_some(detail))
                    .collect();
                assert_eq!(steps[0], format!("SEARCH r USING INDEX {index}"));
                assert!(
                    steps.iter().all(|step| !step.contains("TEMP B-TREE")),
                    "{steps:?}"
                );
            }
        }
    }

    #[test]
    fn the_step_report_limit_counts_bytes_rather_than_characters() {
        let scratch = tempfile::tempdir().unwrap();
        let now = 1_800_000_000;
        let history = History::open(scratch.path(), now).unwrap();
        let db = history.database();
        let actor = Actor {
            id: "qa".into(),
            token_id: None,
            name: "QA".into(),
            role: Role::Qa,
        };
        let body = json!({"client":"test","flows":[{"name":"Large"},{"name":"Next"}]});
        let run = create(&db, &actor, &body, now).unwrap()["id"].clone();
        let run = run.as_str().unwrap();
        let report = json!({"status":"passed","durationMs":1,"steps":[]});
        let store = |text: String| {
            db.execute(
                "UPDATE flow_cases SET result=?2 WHERE run_id=?1 AND idx=0",
                params![run, text],
            )
            .unwrap();
        };
        // Half as many characters as the limit, and more bytes than it.
        store("é".repeat(4 * 1024 * 1024 + 1));
        let error = update(&db, &actor, run, &["flows", "1"], &report, now).unwrap_err();
        assert_eq!(error.0, StatusCode::PAYLOAD_TOO_LARGE);
        store("é".repeat(4 * 1024 * 1024 - 1024));
        update(&db, &actor, run, &["flows", "1"], &report, now).unwrap();
    }

    #[test]
    fn heartbeat_is_negotiated_owner_bound_and_survives_restart() {
        let scratch = tempfile::tempdir().unwrap();
        let now = 1_800_000_000;
        let owner = Actor {
            id: "qa".into(),
            token_id: Some("reporter".into()),
            name: "QA".into(),
            role: Role::Qa,
        };
        let history = History::open(scratch.path(), now).unwrap();
        let db = history.database();
        let mut body = json!({"client":"test","flows":[{"name":"Login"}]});
        let legacy = create(&db, &owner, &body, now).unwrap();
        assert!(legacy.get("heartbeat").is_none());
        let old = legacy["id"].as_str().unwrap();
        let beat = &["heartbeat"][..];
        assert!(update(&db, &owner, old, beat, &json!({}), now).is_err());
        body["heartbeat"] = json!(true);
        let response = create(&db, &owner, &body, now).unwrap();
        assert_eq!(response["heartbeat"], true);
        let run = response["id"].as_str().unwrap();
        let other = Actor {
            token_id: Some("different".into()),
            id: owner.id.clone(),
            name: owner.name.clone(),
            role: Role::Qa,
        };
        assert!(update(&db, &other, run, beat, &json!({}), now + 1).is_err());
        update(&db, &owner, run, beat, &json!({}), now + 30).unwrap();
        let end = now + 30 + REPORT_TTL;
        expire_reports(&db, end - 1).unwrap();
        assert_eq!(detail(&db, run).unwrap()["status"], "running");
        assert!(update(&db, &owner, run, beat, &json!({}), end).is_err());
        assert!(
            update(
                &db,
                &owner,
                run,
                &["finish"],
                &json!({"status":"passed","exitCode":0}),
                end
            )
            .is_err()
        );
        drop(db);
        drop(history);
        let history = History::open(scratch.path(), end).unwrap();
        let db = history.database();
        let report = detail(&db, run).unwrap();
        assert_eq!(report["status"], "aborted");
        assert_eq!(report["failureKind"], "environment");
        assert_eq!(report["finishedBy"], "hub");
        assert!(
            report["errorMessage"]
                .as_str()
                .unwrap()
                .contains("cleanup is unconfirmed")
        );
        assert!(update(&db, &owner, run, beat, &json!({}), end + 1).is_err());
        assert_eq!(detail(&db, old).unwrap()["status"], "running");
        prune(&db, now + 86400).unwrap();
        assert_eq!(detail(&db, old).unwrap()["status"], "aborted");
    }
}
