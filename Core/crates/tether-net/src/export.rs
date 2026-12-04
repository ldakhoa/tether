//! Exports of recorded requests: HAR 1.2 files and `curl` commands.

use std::time::SystemTime;

use base64::Engine as _;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};

use crate::decode::decode;
use crate::model::{Header, Request, RequestState};
use crate::store::{Capture, Recorded};

/// The recorded requests as a HAR 1.2 document.
pub(crate) fn har(recorded: &[Recorded], decode_limit: usize) -> Vec<u8> {
    let entries: Vec<Value> = recorded
        .iter()
        .map(|r| har_entry(r, decode_limit))
        .collect();
    let doc = json!({
        "log": {
            "version": "1.2",
            "creator": { "name": "Tether", "version": env!("CARGO_PKG_VERSION") },
            "entries": entries,
        }
    });
    serde_json::to_vec_pretty(&doc).unwrap_or_default()
}

fn har_entry(recorded: &Recorded, decode_limit: usize) -> Value {
    let r = &recorded.request;
    let version = r.http_version.clone().unwrap_or_else(|| "HTTP/1.1".into());
    let ms = |from: SystemTime, to: Option<SystemTime>| -> f64 {
        to.and_then(|to| to.duration_since(from).ok())
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(-1.0)
    };
    let wait = ms(r.started_at, r.responded_at);
    let receive = r
        .responded_at
        .map(|responded| ms(responded, r.finished_at))
        .unwrap_or(-1.0);
    let total = ms(r.started_at, r.finished_at).max(0.0);

    let mut request = json!({
        "method": r.method,
        "url": r.url,
        "httpVersion": version,
        "cookies": [],
        "headers": har_headers(&r.request_headers),
        "queryString": query_string(&r.url),
        "headersSize": -1,
        "bodySize": r.request_body_size,
    });
    if r.request_body_size > 0 {
        let mime = r.request_header("content-type").unwrap_or("");
        let (text, encoding) = body_text(
            &recorded.request_body,
            r.request_header("content-encoding"),
            decode_limit,
        );
        let mut post = json!({ "mimeType": mime, "text": text });
        if let Some(encoding) = encoding {
            post["encoding"] = json!(encoding);
        }
        request["postData"] = post;
    }

    let (text, encoding) = body_text(
        &recorded.response_body,
        r.response_header("content-encoding"),
        decode_limit,
    );
    let mut content = json!({
        "size": r.response_body_size,
        "mimeType": r.response_header("content-type").unwrap_or(""),
    });
    if !text.is_empty() {
        content["text"] = json!(text);
    }
    if let Some(encoding) = encoding {
        content["encoding"] = json!(encoding);
    }
    let status = r.status.unwrap_or(0);
    let response = json!({
        "status": status,
        "statusText": http::StatusCode::from_u16(status)
            .ok()
            .and_then(|s| s.canonical_reason())
            .unwrap_or(""),
        "httpVersion": version,
        "cookies": [],
        "headers": har_headers(&r.response_headers),
        "content": content,
        "redirectURL": r.response_header("location").unwrap_or(""),
        "headersSize": -1,
        "bodySize": if r.status.is_some() { r.response_body_size as i64 } else { -1 },
    });

    let mut entry = json!({
        "startedDateTime": iso8601(r.started_at),
        "time": total,
        "request": request,
        "response": response,
        "cache": {},
        "timings": { "send": 0, "wait": wait.max(0.0), "receive": receive },
        "_id": r.id,
        "_kind": r.kind.as_str(),
    });
    if let RequestState::Failed(reason) = &r.state {
        entry["_error"] = json!(reason);
    }
    if let Some(conditions) = &r.conditions {
        entry["comment"] = json!(format!("Network conditions applied: {conditions}"));
        entry["_networkConditions"] = json!(conditions);
    }
    if recorded.response_body.truncated || recorded.request_body.truncated {
        entry["_truncated"] = json!(true);
    }
    if recorded.response_body.dropped || recorded.request_body.dropped {
        entry["_bodyDropped"] = json!(true);
    }
    entry
}

fn har_headers(headers: &[Header]) -> Vec<Value> {
    headers
        .iter()
        .map(|h| json!({ "name": h.name, "value": h.value }))
        .collect()
}

fn query_string(url: &str) -> Vec<Value> {
    let Some((_, query)) = url.split_once('?') else {
        return Vec::new();
    };
    let query = query.split('#').next().unwrap_or("");
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            json!({ "name": percent_decode(name), "value": percent_decode(value) })
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi << 4 | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// A body as HAR text: UTF-8 as is, anything else in base64.
fn body_text(
    capture: &Capture,
    encoding: Option<&str>,
    decode_limit: usize,
) -> (String, Option<&'static str>) {
    let (data, _) = decode(&capture.data, encoding, decode_limit);
    match String::from_utf8(data) {
        Ok(text) => (text, None),
        Err(e) => (
            base64::engine::general_purpose::STANDARD.encode(e.as_bytes()),
            Some("base64"),
        ),
    }
}

fn iso8601(time: SystemTime) -> String {
    DateTime::<Utc>::from(time).to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Headers `curl` sets itself or that only made sense on the original connection.
const CURL_SKIP: &[&str] = &[
    "content-length",
    "transfer-encoding",
    "connection",
    "proxy-connection",
    "keep-alive",
    "upgrade",
];

/// A `curl` command that repeats the request: method, URL, headers and a text body. A body that
/// is binary, or was cut at the capture limit, is left out with a comment saying so.
pub(crate) fn curl(recorded: &Recorded) -> String {
    let r: &Request = &recorded.request;
    let mut lines = Vec::new();
    let mut comment = None;
    let mut command = String::from("curl");
    match r.method.as_str() {
        "GET" => {}
        "HEAD" => command.push_str(" --head"),
        other => {
            command.push_str(" -X ");
            command.push_str(&shell_quote(other));
        }
    }
    command.push(' ');
    command.push_str(&shell_quote(&r.url));
    if r.http_version.as_deref() == Some("HTTP/2") {
        command.push_str(" --http2");
    }
    lines.push(command);
    for h in &r.request_headers {
        if CURL_SKIP.contains(&h.name.to_ascii_lowercase().as_str()) || h.name.starts_with(':') {
            continue;
        }
        lines.push(format!(
            "-H {}",
            shell_quote(&format!("{}: {}", h.name, h.value))
        ));
    }
    if r.request_body_size > 0 {
        let body = &recorded.request_body;
        match std::str::from_utf8(&body.data) {
            Ok(text) if !body.truncated && !body.dropped => {
                lines.push(format!("--data-binary {}", shell_quote(text)));
            }
            _ => {
                let why = if body.dropped {
                    "was dropped to keep the capture within its memory limit"
                } else if body.truncated {
                    "was larger than the capture limit"
                } else {
                    "is binary"
                };
                comment = Some(format!(
                    "# The request body ({} bytes) {why} and is left out.",
                    r.request_body_size
                ));
            }
        }
    }
    let command = lines.join(" \\\n  ");
    match comment {
        Some(comment) => format!("{comment}\n{command}"),
        None => command,
    }
}

/// Quotes a string for a POSIX shell.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::RequestKind;

    fn recorded(method: &str, body: &[u8]) -> Recorded {
        Recorded {
            request: Request {
                id: 7,
                device_id: "d".into(),
                kind: RequestKind::Http,
                state: RequestState::Completed,
                method: method.into(),
                url: "https://api.example.com/v1/items?page=2&q=a%20b".into(),
                host: "api.example.com".into(),
                http_version: Some("HTTP/1.1".into()),
                request_headers: vec![
                    Header::new("host", "api.example.com"),
                    Header::new("content-type", "application/json"),
                    Header::new("x-note", "it's"),
                    Header::new("content-length", body.len().to_string()),
                ],
                request_body_size: body.len() as u64,
                status: Some(200),
                response_headers: vec![Header::new("content-type", "text/plain")],
                response_body_size: 2,
                started_at: SystemTime::now(),
                responded_at: Some(SystemTime::now()),
                finished_at: Some(SystemTime::now()),
                conditions: None,
            },
            request_body: Capture {
                data: body.to_vec(),
                truncated: false,
                dropped: false,
            },
            response_body: Capture {
                data: b"ok".to_vec(),
                truncated: false,
                dropped: false,
            },
        }
    }

    #[test]
    fn curl_quotes_headers_and_text_bodies() {
        let cmd = curl(&recorded("POST", br#"{"a":"it's"}"#));
        assert_eq!(
            cmd,
            "curl -X 'POST' 'https://api.example.com/v1/items?page=2&q=a%20b' \\\n  \
             -H 'host: api.example.com' \\\n  \
             -H 'content-type: application/json' \\\n  \
             -H 'x-note: it'\\''s' \\\n  \
             --data-binary '{\"a\":\"it'\\''s\"}'"
        );
    }

    #[test]
    fn curl_leaves_out_binary_bodies() {
        let cmd = curl(&recorded("PUT", &[0xff, 0x00, 0xfe]));
        assert!(cmd.starts_with("# The request body (3 bytes) is binary and is left out.\ncurl"));
        assert!(!cmd.contains("--data-binary"));
        let get = curl(&recorded("GET", b""));
        assert!(get.starts_with("curl 'https://"));
    }

    #[test]
    fn har_entry_has_the_fields() {
        let doc: Value = serde_json::from_slice(&har(&[recorded("POST", b"{}")], 1 << 20)).unwrap();
        let entry = &doc["log"]["entries"][0];
        assert_eq!(doc["log"]["version"], "1.2");
        assert_eq!(entry["request"]["method"], "POST");
        assert_eq!(entry["request"]["postData"]["text"], "{}");
        assert_eq!(entry["request"]["queryString"][1]["value"], "a b");
        assert_eq!(entry["response"]["status"], 200);
        assert_eq!(entry["response"]["statusText"], "OK");
        assert_eq!(entry["response"]["content"]["text"], "ok");
        assert_eq!(entry["_kind"], "http");
    }
}
