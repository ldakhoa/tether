use crate::http_client::HttpClient;
use rustix::fs::{Mode, OFlags, open};
use serde_json::{Map, Value};
use std::fmt::Write;
use std::path::Path;

pub fn upload(client: &HttpClient, path: &Path, fields: &[(&str, &str)]) -> Result<Value, String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("invalid build file name")?;
    let lower = name.to_ascii_lowercase();
    if name.len() > 512
        || name.contains(['"', '\\'])
        || name.chars().any(char::is_control)
        || ![".apk", ".app.zip", ".tar.gz", ".tgz"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
    {
        return Err("choose a .apk, .app.zip, .tar.gz or .tgz file with a safe file name".into());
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
    let bytes = client.upload_build(file, info.len(), prefix, &boundary)?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(|item| {
            ["id", "app_id"]
                .iter()
                .all(|key| item[key].as_i64().is_some_and(|id| id > 0))
        })
        .ok_or_else(|| "invalid build response; check the library before uploading again".into())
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

pub fn list(
    client: &HttpClient,
    collection: &str,
    filters: &Map<String, Value>,
) -> Result<Value, String> {
    let path = match collection {
        "devices" => {
            let filter = tether_hub_link::device_filter::DeviceFilter::parse(filters)?;
            let mut path = "/api/v1/devices".to_owned();
            if !filters.is_empty() {
                let mut query = form_urlencoded::Serializer::new(String::new());
                for (key, value) in filters {
                    query.append_pair(key, value.as_str().ok_or("Invalid device filter.")?);
                }
                path.push('?');
                path.push_str(&query.finish());
            }
            // Older hubs ignore query strings. Never silently broaden a selection.
            let mut result = page(client, &path)?;
            if let Some(items) = result["items"].as_array_mut() {
                items.retain(|row| filter.matches(row));
            }
            return Ok(result);
        }
        "builds" | "runs" => page_path(collection, filters)?,
        _ => return Err("unknown collection or filter".into()),
    };
    page(client, &path)
}

pub(crate) fn page(client: &HttpClient, path: &str) -> Result<Value, String> {
    let bytes = client.get_hub(path, "application/json", 2 * 1024 * 1024)?;
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(|value| {
            value["items"]
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_object))
        })
        .ok_or_else(|| "Invalid fleet report.".into())
}
