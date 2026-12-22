//! Headers a company's access proxy in front of the hub asks programs to send, such as a service
//! token's id and secret, so that a Mac or a command-line client can pass the proxy without a
//! person signing in.
//!
//! They come from one private JSON file, an object of at most [`MAX_HEADERS`] names and values:
//!
//! ```json
//! { "X-Access-Client-Id": "…", "X-Access-Client-Secret": "…" }
//! ```
//!
//! A Mac reads it from `--hub-headers` or [`HUB_VARIABLE`], a fleet client from
//! [`FLEET_VARIABLE`]. The headers go with every request and WebSocket to the hub's origin and to
//! no other. The hub itself ignores them. Their values never appear in arguments, logs or
//! errors: [`ServiceHeaders`] shows only the names when printed.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use http::StatusCode;
use http::header::{HeaderMap, HeaderName, HeaderValue, LOCATION};

use crate::operator_file::{self, Refused};

/// The variable that names a joining Mac's headers file.
pub const HUB_VARIABLE: &str = "TETHER_HUB_HEADERS_FILE";
/// The variable that names the headers file of `tether-fleet`, its MCP server and the flow and
/// run commands.
pub const FLEET_VARIABLE: &str = "TETHER_FLEET_HEADERS_FILE";
/// The most headers a file may hold.
pub const MAX_HEADERS: usize = 8;
/// The longest value.
pub const MAX_VALUE: usize = 4096;
const MAX_FILE: u64 = 64 * 1024;

/// The service headers to send to the hub; empty when there are none.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ServiceHeaders(Arc<Vec<(HeaderName, HeaderValue)>>);

impl fmt::Debug for ServiceHeaders {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.names()).finish()
    }
}

/// Whether the hub or the connection itself uses header `name` (lowercase), so that a file may
/// not set it.
fn reserved(name: &str) -> bool {
    matches!(
        name,
        "authorization"
            | "cookie"
            | "host"
            | "origin"
            | "connection"
            | "upgrade"
            | "transfer-encoding"
            | "te"
            | "trailer"
            | "keep-alive"
            | "forwarded"
            | "x-real-ip"
            | "via"
            | "proxy-authorization"
    ) || [
        "content-",
        "sec-",
        "x-forwarded-",
        "x-tether-",
        "tether-",
        "proxy-",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

impl ServiceHeaders {
    /// Reads `{"Name": "value", …}`.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let object: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(bytes)
            .map_err(|_| {
                "The headers file must be a JSON object of header names and values.".to_owned()
            })?;
        if object.len() > MAX_HEADERS {
            return Err(format!(
                "The headers file may hold at most {MAX_HEADERS} headers."
            ));
        }
        let mut headers = Vec::new();
        for (name, value) in object {
            let lower = name.to_ascii_lowercase();
            let header = HeaderName::from_bytes(lower.as_bytes())
                .ok()
                .filter(|_| !reserved(&lower))
                .ok_or_else(|| {
                    format!(
                        "The headers file cannot set “{}”: give only the access proxy's own headers.",
                        name.escape_default()
                    )
                })?;
            // Values are visible ASCII and spaces only; never shown, even when refused.
            let value = value
                .as_str()
                .filter(|text| {
                    !text.is_empty()
                        && text.len() <= MAX_VALUE
                        && text.bytes().all(|byte| byte == b' ' || byte.is_ascii_graphic())
                })
                .and_then(|text| HeaderValue::from_str(text).ok())
                .ok_or_else(|| {
                    format!(
                        "The value of {header} in the headers file must be plain text of 1 to {MAX_VALUE} characters."
                    )
                })?;
            let mut value = value;
            value.set_sensitive(true);
            headers.push((header, value));
        }
        Ok(Self(Arc::new(headers)))
    }

    /// Reads the file at `path`: absolute, a regular file and no link, that belongs to this
    /// program's user (or root) and is closed to everyone else.
    pub fn read(path: &Path) -> Result<Self, String> {
        let shown = path.display();
        if !path.is_absolute() {
            return Err(format!(
                "Give the headers file as an absolute path, not {shown}."
            ));
        }
        let bytes = operator_file::read(path, true, MAX_FILE).map_err(|why| match why {
            Refused::Unreadable => format!("Cannot read the headers file {shown}."),
            Refused::Kind => {
                format!("The headers file {shown} must be a file of at most 64 KiB, not a link.")
            }
            Refused::Owner => {
                format!("The headers file {shown} belongs to another account: make it your own.")
            }
            Refused::Open => format!(
                "The headers file {shown} holds secrets: make it readable by you alone (chmod 600)."
            ),
        })?;
        Self::parse(&bytes).map_err(|why| format!("{why} ({shown})"))
    }

    /// Reads the file `variable` names, if it names one.
    pub fn from_variable(variable: &str) -> Result<Self, String> {
        match std::env::var_os(variable) {
            Some(path) if !path.is_empty() => {
                Self::read(Path::new(&path)).map_err(|why| format!("{variable}: {why}"))
            }
            _ => Ok(Self::default()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The header names, for `doctor` and logs.
    pub fn names(&self) -> Vec<&str> {
        self.0.iter().map(|(name, _)| name.as_str()).collect()
    }

    /// Adds the headers to `headers`, in place of any of the same names.
    pub fn apply(&self, headers: &mut HeaderMap) {
        for (name, value) in self.0.iter() {
            headers.insert(name.clone(), value.clone());
        }
    }

    /// Adds the headers to a request being built.
    pub fn apply_to(&self, mut builder: http::request::Builder) -> http::request::Builder {
        if let Some(headers) = builder.headers_mut() {
            self.apply(headers);
        }
        builder
    }
}

/// The host of `host[:port]` or `[address]:port`.
fn host_of(authority: &str) -> &str {
    match authority.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    }
}

/// The explicit port of `host:port` or `[address]:port`, if any.
fn port_of(authority: &str) -> Option<&str> {
    match authority.strip_prefix('[') {
        Some(rest) => rest.split_once("]:").map(|(_, port)| port),
        None => authority.split_once(':').map(|(_, port)| port),
    }
}

/// The port an authority reaches over `scheme`: its own, or the scheme's default when it names
/// none, so `https://host:443` and `https://host` are one origin, as for a browser's `URL`.
/// `None` for a port that is not a number or a scheme other than HTTP and HTTPS.
fn effective_port(authority: &str, scheme: &str) -> Option<u16> {
    match port_of(authority) {
        Some(port) => port.parse().ok(),
        None if scheme.eq_ignore_ascii_case("https") => Some(443),
        None if scheme.eq_ignore_ascii_case("http") => Some(80),
        None => None,
    }
}

/// Where a `Location` points, seen from the request's `authority`.
#[derive(Debug, PartialEq, Eq)]
enum Target<'a> {
    /// Another host.
    OtherHost,
    /// The hub's host on another port: another origin of the same machine.
    OtherPort,
    /// The hub's own host and port, with this path (without query), relative or absolute.
    Path(&'a str),
}

/// `secure` says whether the request went over HTTPS. A `scheme://host/…` location names its own
/// scheme; `//host/…` keeps the request's.
fn target_of<'a>(location: &'a str, secure: bool, authority: &str) -> Target<'a> {
    let path_of = |rest: &'a str| rest.split(['?', '#']).next().unwrap_or_default();
    let ours = if secure { "https" } else { "http" };
    // `scheme://host/…` and `//host/…` name a host; anything else is on the hub's host.
    let (scheme, named) = match location.split_once("://") {
        Some((scheme, rest)) => (scheme, rest),
        None => match location.strip_prefix("//") {
            Some(rest) => (ours, rest),
            None => return Target::Path(path_of(location)),
        },
    };
    let end = named.find(['/', '?', '#']).unwrap_or(named.len());
    let target = named[..end].rsplit('@').next().unwrap_or_default();
    if !host_of(target).eq_ignore_ascii_case(host_of(authority)) {
        return Target::OtherHost;
    }
    match (
        effective_port(target, scheme),
        effective_port(authority, ours),
    ) {
        (Some(theirs), Some(own)) if theirs == own => Target::Path(path_of(&named[end..])),
        _ => Target::OtherPort,
    }
}

/// Whether an answer to the request for `path` on the hub at `authority` (over HTTPS when
/// `secure`) comes from an access proxy asking for a sign-in rather than from the hub:
///
/// - a redirect without the hub's mark to another host, or to another path on the hub's own host
///   and port (the hub's API and link routes never redirect); a redirect to the same path on
///   another scheme, or anywhere on another port of the hub's host, is not one: it says to use
///   the final origin;
/// - a page (`text/html`) without the hub's mark, with status 2xx, 401, 403 or 407.
///
/// Anything else, such as a proxy's own error page for 404, 413 or 502 to 504, is the answer it
/// was before. Such an answer is never followed.
pub fn asks_for_sign_in(
    status: StatusCode,
    headers: &HeaderMap,
    secure: bool,
    authority: &str,
    path: &str,
) -> bool {
    if headers.contains_key(crate::health::HUB_HEADER) {
        return false;
    }
    if status.is_redirection() {
        let Some(location) = headers.get(LOCATION).and_then(|value| value.to_str().ok()) else {
            return false;
        };
        let asked = path.split(['?', '#']).next().unwrap_or_default();
        return match target_of(location.trim(), secure, authority) {
            Target::OtherHost => true,
            Target::OtherPort => false,
            Target::Path(target) => target != asked,
        };
    }
    let page = headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .is_some_and(|kind| {
            kind.trim_start()
                .to_ascii_lowercase()
                .starts_with("text/html")
        });
    page && (status.is_success()
        || matches!(
            status,
            StatusCode::UNAUTHORIZED
                | StatusCode::FORBIDDEN
                | StatusCode::PROXY_AUTHENTICATION_REQUIRED
        ))
}

/// A headers file read again when it changes, so that a replaced service token takes effect
/// without a restart. A file that can no longer be used keeps the last good headers, and
/// [`HeaderFile::problem`] says why.
#[derive(Debug, Default)]
pub struct HeaderFile {
    path: Option<PathBuf>,
    state: Mutex<FileState>,
}

#[derive(Debug, Default)]
struct FileState {
    good: ServiceHeaders,
    seen: Option<Fingerprint>,
    problem: Option<String>,
}

/// What changes when a file is replaced, rewritten or made private. The mode stands beside the
/// change time, which on Linux moves in steps of some milliseconds.
type Fingerprint = (u64, i64, i64, u64, u32);

fn fingerprint(path: &Path) -> std::io::Result<Fingerprint> {
    let metadata = std::fs::symlink_metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((
            metadata.ino(),
            metadata.ctime(),
            metadata.ctime_nsec(),
            metadata.len(),
            metadata.mode(),
        ))
    }
    #[cfg(not(unix))]
    {
        let modified = metadata
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Ok((
            0,
            modified.as_secs() as i64,
            modified.subsec_nanos() as i64,
            metadata.len(),
            0,
        ))
    }
}

impl HeaderFile {
    /// No file: no headers.
    pub fn none() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Headers that do not come from a file.
    pub fn fixed(headers: ServiceHeaders) -> Arc<Self> {
        Arc::new(Self {
            path: None,
            state: Mutex::new(FileState {
                good: headers,
                ..FileState::default()
            }),
        })
    }

    /// The file at `path`, which must be usable now.
    pub fn open(path: &Path) -> Result<Arc<Self>, String> {
        let seen = fingerprint(path).ok();
        let good = ServiceHeaders::read(path)?;
        Ok(Arc::new(Self {
            path: Some(path.to_owned()),
            state: Mutex::new(FileState {
                good,
                seen,
                problem: None,
            }),
        }))
    }

    /// The file `variable` names, or no file when it names none.
    pub fn from_variable(variable: &str) -> Result<Arc<Self>, String> {
        match std::env::var_os(variable) {
            Some(path) if !path.is_empty() => {
                Self::open(Path::new(&path)).map_err(|why| format!("{variable}: {why}"))
            }
            _ => Ok(Self::none()),
        }
    }

    /// The headers to send now: the file is read again when it has changed since the last time.
    pub fn current(&self) -> ServiceHeaders {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(path) = &self.path else {
            return state.good.clone();
        };
        match fingerprint(path) {
            Ok(now) if state.seen == Some(now) => {}
            Ok(now) => {
                state.seen = Some(now);
                match ServiceHeaders::read(path) {
                    Ok(headers) => {
                        state.good = headers;
                        state.problem = None;
                    }
                    Err(why) => state.problem = Some(why),
                }
            }
            Err(_) => {
                state.seen = None;
                state.problem = Some(format!("Cannot read the headers file {}.", path.display()));
            }
        }
        state.good.clone()
    }

    /// Why the file's latest contents are not in use, if they are not.
    pub fn problem(&self) -> Option<String> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.problem.clone()
    }

    /// What a program says when a proxy asks for a sign-in, naming `setting` and, if the file
    /// could not be read again, why.
    pub fn sign_in_sentence(&self, setting: &str) -> String {
        let sentence = sign_in_sentence(setting);
        match self.problem() {
            Some(why) => format!("{sentence} The last good headers were sent: {why}"),
            None => sentence,
        }
    }
}

/// The fleet clients' headers file, from [`FLEET_VARIABLE`]: the variable is read once for the
/// process, the file again whenever it changes.
pub fn fleet() -> Result<Arc<HeaderFile>, String> {
    static FLEET: OnceLock<Result<Arc<HeaderFile>, String>> = OnceLock::new();
    FLEET
        .get_or_init(|| HeaderFile::from_variable(FLEET_VARIABLE))
        .clone()
}

/// What a program says when [`asks_for_sign_in`] holds, naming the setting that fixes it.
pub fn sign_in_sentence(setting: &str) -> String {
    format!(
        "An access proxy in front of the hub asks for a sign-in. Give this program the service headers the proxy takes, in a file named by {setting} (see the hub's docs/fleet-proxy.md)."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_up_to_eight_plain_headers_and_shows_only_their_names() {
        let headers = ServiceHeaders::parse(
            br#"{"X-Access-Client-Id": "id.example", "X-Access-Client-Secret": "s3cret value"}"#,
        )
        .unwrap();
        assert_eq!(
            headers.names(),
            ["x-access-client-id", "x-access-client-secret"]
        );
        let shown = format!("{headers:?}");
        assert!(
            !shown.contains("s3cret") && shown.contains("x-access-client-secret"),
            "{shown}"
        );
        let mut map = HeaderMap::new();
        headers.apply(&mut map);
        assert_eq!(map["x-access-client-secret"], "s3cret value");
        assert!(ServiceHeaders::parse(b"{}").unwrap().is_empty());
    }

    #[test]
    fn refuses_headers_the_hub_or_the_connection_uses_and_values_that_are_not_plain_text() {
        for name in [
            "Authorization",
            "Cookie",
            "Host",
            "Origin",
            "Connection",
            "Upgrade",
            "Content-Type",
            "Content-Length",
            "Transfer-Encoding",
            "Sec-WebSocket-Key",
            "Forwarded",
            "X-Forwarded-For",
            "X-Real-IP",
            "Via",
            "Tether-Queue-Refresh",
            "Proxy-Authorization",
            "Bad Name",
            "",
            "x:y",
        ] {
            let file = serde_json::json!({ name: "value" }).to_string();
            let refused = ServiceHeaders::parse(file.as_bytes()).unwrap_err();
            assert!(refused.contains("cannot set"), "{name}: {refused}");
        }
        for value in [
            serde_json::json!("line\r\nInjected: yes"),
            serde_json::json!("tab\there"),
            serde_json::json!("é"),
            serde_json::json!(""),
            serde_json::json!("x".repeat(MAX_VALUE + 1)),
            serde_json::json!(7),
        ] {
            let file = serde_json::json!({ "X-Access-Client-Secret": value }).to_string();
            let refused = ServiceHeaders::parse(file.as_bytes()).unwrap_err();
            assert!(
                !refused.contains("Injected") && !refused.contains("xxxx"),
                "{refused}"
            );
        }
        let many: serde_json::Map<_, _> = (0..9)
            .map(|n| (format!("X-Header-{n}"), serde_json::json!("v")))
            .collect();
        assert!(
            ServiceHeaders::parse(serde_json::Value::Object(many).to_string().as_bytes()).is_err()
        );
        assert!(ServiceHeaders::parse(b"[]").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn reads_only_a_private_file() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("tether-headers-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("headers.json");
        std::fs::write(&file, br#"{"X-Access-Client-Id": "secret-id"}"#).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let refused = ServiceHeaders::read(&file).unwrap_err();
        assert!(
            refused.contains("chmod 600") && !refused.contains("secret-id"),
            "{refused}"
        );
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            ServiceHeaders::read(&file).unwrap().names(),
            ["x-access-client-id"]
        );
        let link = folder.join("link.json");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        let refused = ServiceHeaders::read(&link).unwrap_err();
        assert!(refused.contains("not a link"), "{refused}");
        assert!(ServiceHeaders::read(Path::new("headers.json")).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn knows_a_sign_in_proxy_by_a_redirect_or_a_sign_in_page_and_nothing_else() {
        let hub = "fleet.example.com";
        let path = "/api/v1/devices?platform=ios";
        let redirect = |location: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(LOCATION, location.parse().unwrap());
            asks_for_sign_in(StatusCode::FOUND, &headers, true, hub, path)
        };
        // Another host, or a sign-in path on the hub's own host.
        assert!(redirect("https://sso.example.com/login?return=/"));
        assert!(redirect("//sso.example.com/login"));
        assert!(redirect("https://fleet.example.com@sso.example.com/"));
        assert!(redirect("/oauth2/sign_in?rd=%2Fapi%2Fv1%2Fdevices"));
        assert!(redirect("https://fleet.example.com/oauth2/start"));
        assert!(redirect("sign_in"));
        // The same path on another scheme or port: use the final origin, as before.
        assert!(!redirect(
            "https://fleet.example.com/api/v1/devices?platform=ios"
        ));
        assert!(!redirect("https://fleet.example.com:8443/api/v1/devices"));
        assert!(!redirect("/api/v1/devices"));
        // Anywhere on another port of the hub's host is another origin, not a sign-in.
        assert!(!redirect("http://fleet.example.com:8080"));
        assert!(!redirect("http://fleet.example.com:8080/elsewhere"));
        assert!(!redirect("http://fleet.example.com/elsewhere"));
        assert!(!redirect("https://fleet.example.com:80/oauth2/sign_in"));
        // A port that is its scheme's default is the hub's own port, however it is written.
        assert!(redirect("https://fleet.example.com:443/oauth2/sign_in"));
        assert!(redirect("//fleet.example.com:443/oauth2/sign_in"));
        assert!(!redirect("//fleet.example.com:80/oauth2/sign_in"));
        let local = |location: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(LOCATION, location.parse().unwrap());
            asks_for_sign_in(
                StatusCode::TEMPORARY_REDIRECT,
                &headers,
                false,
                "[::1]:7000",
                path,
            )
        };
        assert!(!local("http://[::1]:7001/"));
        assert!(local("http://[::1]:7000/login"));
        let mut marked = HeaderMap::new();
        marked.insert(LOCATION, "/elsewhere".parse().unwrap());
        marked.insert(crate::health::HUB_HEADER, "ok".parse().unwrap());
        assert!(!asks_for_sign_in(
            StatusCode::FOUND,
            &marked,
            true,
            hub,
            path
        ));

        let mut page = HeaderMap::new();
        page.insert(
            http::header::CONTENT_TYPE,
            "text/html; charset=utf-8".parse().unwrap(),
        );
        for status in [200, 401, 403, 407] {
            let status = StatusCode::from_u16(status).unwrap();
            assert!(asks_for_sign_in(status, &page, true, hub, path), "{status}");
        }
        // A reverse proxy's own error pages are not a sign-in.
        for status in [404, 413, 500, 502, 503, 504] {
            let status = StatusCode::from_u16(status).unwrap();
            assert!(
                !asks_for_sign_in(status, &page, true, hub, path),
                "{status}"
            );
        }
        page.insert(crate::health::HUB_HEADER, "ok".parse().unwrap());
        assert!(!asks_for_sign_in(StatusCode::OK, &page, true, hub, path));
        assert!(!asks_for_sign_in(
            StatusCode::UNAUTHORIZED,
            &HeaderMap::new(),
            true,
            hub,
            path
        ));
        assert!(sign_in_sentence(HUB_VARIABLE).contains(HUB_VARIABLE));
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_headers_file_is_used_without_a_restart_and_a_broken_one_keeps_the_last() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("tether-rotate-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("headers.json");
        let write = |text: &str, mode: u32| {
            let next = folder.join("next.json");
            std::fs::write(&next, text).unwrap();
            std::fs::set_permissions(&next, std::fs::Permissions::from_mode(mode)).unwrap();
            std::fs::rename(&next, &file).unwrap();
        };
        let value = |headers: ServiceHeaders| {
            let mut map = HeaderMap::new();
            headers.apply(&mut map);
            map["x-access-client-secret"].to_str().unwrap().to_owned()
        };
        write(r#"{"X-Access-Client-Secret": "first"}"#, 0o600);
        let source = HeaderFile::open(&file).unwrap();
        assert_eq!(value(source.current()), "first");
        write(r#"{"X-Access-Client-Secret": "second-token"}"#, 0o600);
        assert_eq!(value(source.current()), "second-token");
        assert!(source.problem().is_none());
        write(
            r#"{"X-Access-Client-Secret": "third-but-readable-by-all"}"#,
            0o644,
        );
        assert_eq!(value(source.current()), "second-token");
        let sentence = source.sign_in_sentence(FLEET_VARIABLE);
        assert!(
            sentence.contains("chmod 600") && sentence.contains("last good"),
            "{sentence}"
        );
        assert!(!sentence.contains("second-token") && !sentence.contains("third"));
        // Made private in place, as the sentence asks, it is used.
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(value(source.current()), "third-but-readable-by-all");
        assert!(source.problem().is_none());
        std::fs::remove_file(&file).unwrap();
        assert_eq!(value(source.current()), "third-but-readable-by-all");
        assert!(source.problem().unwrap().contains("Cannot read"));
        write(r#"{"X-Access-Client-Secret": "fourth"}"#, 0o600);
        assert_eq!(value(source.current()), "fourth");
        assert!(source.problem().is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
