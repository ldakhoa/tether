//! Exports of recorded requests: HAR 1.2 files and `curl` commands.

use std::fs::File;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::time::SystemTime;

use base64::Engine as _;
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};

use crate::decode::decode;
use crate::model::{Header, Request, RequestState};
use crate::store::{Capture, Recorded};

/// Writes the recorded requests to `out` as a HAR 1.2 document and returns how many there are.
/// Only one request is decoded and encoded at a time, and each is let go once written: a capture
/// can hold hundreds of megabytes of bodies.
pub(crate) fn write_har(
    recorded: Vec<Recorded>,
    decode_limit: usize,
    out: &mut impl Write,
) -> io::Result<usize> {
    let frame = serde_json::to_string_pretty(&json!({
        "log": {
            "version": "1.2",
            "creator": { "name": "Tether", "version": env!("CARGO_PKG_VERSION") },
            "entries": [],
        }
    }))?;
    let (before, after) = frame.split_once("[]").unwrap_or((&frame, ""));
    let count = recorded.len();
    out.write_all(before.as_bytes())?;
    out.write_all(b"[")?;
    let mut out = Indented {
        out,
        indent: b"      ",
    };
    for (i, recorded) in recorded.into_iter().enumerate() {
        out.write_all(if i == 0 { b"\n" } else { b",\n" })?;
        serde_json::to_writer_pretty(&mut out, &har_entry(&recorded, decode_limit))?;
    }
    let out = out.out;
    if count > 0 {
        out.write_all(b"\n    ")?;
    }
    out.write_all(b"]")?;
    out.write_all(after.as_bytes())?;
    Ok(count)
}

/// Passes on what is written, with `indent` after every line break. JSON has line breaks only
/// between its tokens (in a string they are escaped), so this moves a document to the right
/// without changing it.
struct Indented<'a, W> {
    out: &'a mut W,
    indent: &'static [u8],
}

impl<W: Write> Write for Indented<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // `contains` is much faster on a long body than splitting it.
        if !buf.contains(&b'\n') {
            self.out.write_all(buf)?;
            return Ok(buf.len());
        }
        for line in buf.split_inclusive(|&b| b == b'\n') {
            self.out.write_all(line)?;
            if line.ends_with(b"\n") {
                self.out.write_all(self.indent)?;
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// A file that takes no more once its last name is removed. Removing the file is how a caller
/// that no longer wants an export stops it.
pub(crate) struct WhileNamed {
    file: File,
    /// Some file systems do not count names, and always say 0.
    counts_names: bool,
}

impl WhileNamed {
    /// Creates the file at `path`, or empties the one there.
    pub fn create(path: &Path) -> io::Result<Self> {
        let file = File::create(path)?;
        let counts_names = file.metadata().is_ok_and(|m| m.nlink() > 0);
        Ok(Self { file, counts_names })
    }
}

impl Write for WhileNamed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.counts_names && self.file.metadata().is_ok_and(|m| m.nlink() == 0) {
            return Err(io::ErrorKind::NotFound.into());
        }
        self.file.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// The bodies are moved from level to level: `json!` copies a value it is given.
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
        let mut post = json!({ "mimeType": mime });
        post["text"] = Value::String(text);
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
        content["text"] = Value::String(text);
    }
    if let Some(encoding) = encoding {
        content["encoding"] = json!(encoding);
    }
    let status = r.status.unwrap_or(0);
    let mut response = json!({
        "status": status,
        "statusText": http::StatusCode::from_u16(status)
            .ok()
            .and_then(|s| s.canonical_reason())
            .unwrap_or(""),
        "httpVersion": version,
        "cookies": [],
        "headers": har_headers(&r.response_headers),
        "redirectURL": r.response_header("location").unwrap_or(""),
        "headersSize": -1,
        "bodySize": if r.status.is_some() { r.response_body_size as i64 } else { -1 },
    });
    response["content"] = content;

    let mut entry = json!({
        "startedDateTime": iso8601(r.started_at),
        "time": total,
        "cache": {},
        "timings": { "send": 0, "wait": wait.max(0.0), "receive": receive },
        "_id": r.id,
        "_kind": r.kind.as_str(),
    });
    entry["request"] = request;
    entry["response"] = response;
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
    use std::time::Duration;

    fn recorded(method: &str, body: &[u8]) -> Recorded {
        let started = SystemTime::now();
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
                started_at: started,
                responded_at: Some(started + Duration::from_millis(250)),
                finished_at: Some(started + Duration::from_millis(750)),
                conditions: None,
            },
            request_body: Capture {
                data: body.to_vec().into(),
                truncated: false,
                dropped: false,
            },
            response_body: Capture {
                data: b"ok".to_vec().into(),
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

    const LIMIT: usize = 1 << 20;

    fn har(recorded: Vec<Recorded>) -> Vec<u8> {
        let mut out = Vec::new();
        let count = recorded.len();
        assert_eq!(write_har(recorded, LIMIT, &mut out).unwrap(), count);
        out
    }

    /// Requests of every shape an entry can take.
    fn varied() -> Vec<Recorded> {
        let gzip = |data: &[u8]| {
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            e.write_all(data).unwrap();
            e.finish().unwrap()
        };
        let mut binary = recorded("PUT", &[0xff, 0x00, 0xfe, b'\n']);
        binary.request.conditions = Some("3G".into());
        binary.response_body.truncated = true;
        let mut packed = recorded("GET", b"");
        packed.request.response_headers = vec![
            Header::new("content-encoding", "gzip"),
            Header::new("location", "/next"),
        ];
        packed.response_body.data =
            gzip("line one\nline \"two\"\r\n\t\u{1F600}[]{}".as_bytes()).into();
        let mut bomb = recorded("GET", b"");
        bomb.request.response_headers = vec![Header::new("content-encoding", "gzip")];
        bomb.response_body.data = gzip(&vec![b'a'; LIMIT + 10]).into();
        let mut pending = recorded("GET", b"");
        pending.request.request_headers.clear();
        pending.request.response_headers.clear();
        pending.request.url = "http://example.com".into();
        pending.request.http_version = None;
        pending.request.status = None;
        pending.request.responded_at = None;
        pending.request.finished_at = None;
        pending.request.state = RequestState::Failed("The server\nclosed it.".into());
        pending.response_body = Capture::default();
        let mut dropped = recorded("POST", b"gone");
        dropped.request_body = Capture {
            dropped: true,
            ..Capture::default()
        };
        vec![
            recorded("POST", b"{}"),
            binary,
            packed,
            bomb,
            pending,
            dropped,
        ]
    }

    #[test]
    fn har_written_in_pieces_is_the_whole_document() {
        for count in [0, 1, 6] {
            let requests: Vec<Recorded> = varied().into_iter().take(count).collect();
            let entries: Vec<Value> = requests.iter().map(|r| har_entry(r, LIMIT)).collect();
            assert_eq!(entries.len(), count);
            let whole = serde_json::to_string_pretty(&json!({
                "log": {
                    "version": "1.2",
                    "creator": { "name": "Tether", "version": env!("CARGO_PKG_VERSION") },
                    "entries": entries,
                }
            }))
            .unwrap();
            assert!(har(requests) == whole.as_bytes(), "{count} requests");
        }
    }

    #[test]
    fn har_entry_is_laid_out_as_ever() {
        let mut r = recorded("PUT", &[0xff, 0x00, 0xfe]);
        r.request.url = "http://example.com/a?b=c".into();
        r.request.request_headers = vec![Header::new("content-type", "image/png")];
        r.request.started_at = SystemTime::UNIX_EPOCH;
        r.request.responded_at = Some(SystemTime::UNIX_EPOCH + Duration::from_millis(250));
        r.request.finished_at = Some(SystemTime::UNIX_EPOCH + Duration::from_millis(750));
        assert_eq!(
            serde_json::to_string(&har_entry(&r, LIMIT)).unwrap(),
            concat!(
                r#"{"_id":7,"_kind":"http","cache":{},"#,
                r#""request":{"bodySize":3,"cookies":[],"#,
                r#""headers":[{"name":"content-type","value":"image/png"}],"headersSize":-1,"#,
                r#""httpVersion":"HTTP/1.1","method":"PUT","#,
                r#""postData":{"encoding":"base64","mimeType":"image/png","text":"/wD+"},"#,
                r#""queryString":[{"name":"b","value":"c"}],"url":"http://example.com/a?b=c"},"#,
                r#""response":{"bodySize":2,"#,
                r#""content":{"mimeType":"text/plain","size":2,"text":"ok"},"cookies":[],"#,
                r#""headers":[{"name":"content-type","value":"text/plain"}],"headersSize":-1,"#,
                r#""httpVersion":"HTTP/1.1","redirectURL":"","status":200,"statusText":"OK"},"#,
                r#""startedDateTime":"1970-01-01T00:00:00.000Z","time":750.0,"#,
                r#""timings":{"receive":500.0,"send":0,"wait":250.0}}"#,
            )
        );
    }

    /// Takes `room` bytes, then has no more space.
    struct SmallDisk {
        room: usize,
    }

    impl Write for SmallDisk {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.room == 0 {
                return Err(io::ErrorKind::StorageFull.into());
            }
            let taken = buf.len().min(self.room);
            self.room -= taken;
            Ok(taken)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_full_disk_fails_the_export_wherever_it_happens() {
        let length = har(vec![recorded("POST", b"{}"), recorded("PUT", b"x")]).len();
        for room in [0, 20, 200, length / 2, length - 1] {
            let requests = vec![recorded("POST", b"{}"), recorded("PUT", b"x")];
            let error = write_har(requests, LIMIT, &mut SmallDisk { room }).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::StorageFull, "{room}");
        }
    }

    #[test]
    fn removing_the_file_stops_the_export() {
        let path = std::env::temp_dir().join(format!("tether-net-named-{}", std::process::id()));
        let mut file = WhileNamed::create(&path).unwrap();
        file.write_all(b"a").unwrap();
        std::fs::remove_file(&path).unwrap();
        let error = file.write_all(b"b").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn har_entry_has_the_fields() {
        let doc: Value = serde_json::from_slice(&har(vec![recorded("POST", b"{}")])).unwrap();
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
