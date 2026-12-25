//! A file or a build named by a web address, fetched by this machine. The hub and the Mac never
//! fetch anything: what arrives here is kept in a private temporary file and sent the way a local
//! file is.
//!
//! An address is `https` only and carries no user name or password, and so is every address it
//! redirects to. Its name is resolved here, every address it resolves to is checked, and the
//! connection goes to one of the checked addresses, again after each redirect. So a download never
//! goes through a forward proxy, which would resolve the name itself. No sentence this
//! module answers with repeats the address, which may hold a secret in its query.

use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use tether_hub_link::lease::{MAX_APK_BYTES, MAX_ENTRY_BYTES};
use tether_hub_link::refusal::Code;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;

/// The most redirects one download follows.
pub const MAX_REDIRECTS: usize = 5;
/// The longest a whole download takes, redirects included.
pub const TIME_LIMIT: Duration = Duration::from_secs(10 * 60);
/// The longest one connection takes to open, and to shake hands.
const CONNECT_LIMIT: Duration = Duration::from_secs(20);
/// The longest a server may send nothing.
const STALL_LIMIT: Duration = Duration::from_secs(30);
/// The longest address accepted, and the longest one redirected to.
pub const MAX_ADDRESS: usize = 8 * 1024;

/// What a download may do.
pub struct Rules {
    /// Whether an address that is not public (loopback, private, link-local and the like) may be
    /// fetched from.
    pub private: bool,
    /// Which addresses are public. [`Rules::entry`] sets the only rule there is; a test with
    /// nothing but loopback servers sets its own.
    pub public: fn(IpAddr) -> bool,
    /// The most bytes the file may hold.
    pub limit: u64,
    pub time: Duration,
    /// Verifies servers. `None` verifies with the operating system's trust.
    pub tls: Option<TlsConnector>,
}

impl Rules {
    /// A file for the lease of a held device.
    pub fn entry(private: bool) -> Self {
        Self {
            private,
            public,
            limit: MAX_ENTRY_BYTES,
            time: TIME_LIMIT,
            tls: None,
        }
    }

    /// An `.apk` to install.
    pub fn apk(private: bool) -> Self {
        Self {
            limit: MAX_APK_BYTES,
            ..Self::entry(private)
        }
    }
}

/// Why nothing was fetched. Each sentence names no address.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    #[error("Give an https address with no user name or password in it. Nothing was fetched.")]
    Address,
    #[error("A SHA-256 is 64 hexadecimal digits. Nothing was fetched.")]
    Digest,
    #[error(
        "The address leads to this machine or a private network, which is fetched only with --allow-private-downloads. Nothing was fetched."
    )]
    Private,
    #[error("The server's name could not be resolved. Nothing was fetched.")]
    Unresolved,
    #[error("Could not connect to the server. Nothing was fetched.")]
    Unreachable,
    #[error("The server's certificate could not be verified. Nothing was fetched.")]
    Certificate,
    #[error("The server answered with status {0}. Nothing was fetched.")]
    Status(u16),
    #[error("The server redirected more than {MAX_REDIRECTS} times. Nothing was fetched.")]
    Redirects,
    #[error("The server redirected to an address that is not https. Nothing was fetched.")]
    Redirected,
    #[error("The file is larger than {0} bytes, the most that may be sent. Nothing was sent.")]
    TooLarge(u64),
    #[error("The download did not finish. Nothing was sent.")]
    Incomplete,
    #[error("The download took too long. Nothing was sent.")]
    Slow,
    #[error("The file is not the one the SHA-256 names. Nothing was sent.")]
    Mismatch,
    #[error("The file could not be written to a temporary file on this machine. Nothing was sent.")]
    Local,
    #[error("Cancelled while downloading. Nothing was sent.")]
    Cancelled,
}

impl Problem {
    /// The refusal code a caller decides by.
    pub fn code(&self) -> Code {
        match self {
            Self::Cancelled => Code::Cancelled,
            _ => Code::Usage,
        }
    }
}

/// Fetch `address` into a private temporary file, which is deleted when the result is dropped.
/// With `sha256`, the file's digest must be that one.
pub async fn fetch(
    address: &str,
    sha256: Option<&str>,
    rules: &Rules,
    cancel: &CancellationToken,
) -> Result<tempfile::NamedTempFile, Problem> {
    check(address, sha256)?;
    let target = Target::parse(address).ok_or(Problem::Address)?;
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(Problem::Cancelled),
        result = tokio::time::timeout(rules.time, follow(target, sha256, rules)) => {
            result.unwrap_or(Err(Problem::Slow))
        }
    }
}

/// Whether `address` and `sha256` are ones [`fetch`] would try, so that a caller can refuse them
/// before it does anything else.
pub fn check(address: &str, sha256: Option<&str>) -> Result<(), Problem> {
    Target::parse(address).ok_or(Problem::Address)?;
    if sha256.is_some_and(|digest| {
        digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    }) {
        return Err(Problem::Digest);
    }
    Ok(())
}

/// One address to ask.
struct Target {
    host: String,
    port: u16,
    /// The `Host` header.
    authority: String,
    path: String,
}

impl Target {
    fn parse(address: &str) -> Option<Self> {
        if address.len() > MAX_ADDRESS {
            return None;
        }
        // A fragment is the reader's own and is never sent.
        let address = address.split('#').next()?;
        let uri: http::Uri = address.parse().ok()?;
        if uri.scheme_str() != Some("https") {
            return None;
        }
        let authority = uri.authority()?;
        if authority.as_str().contains('@') {
            return None;
        }
        let host = authority
            .host()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        if host.is_empty() {
            return None;
        }
        Some(Self {
            host,
            port: authority.port_u16().unwrap_or(443),
            authority: authority.as_str().to_owned(),
            path: uri
                .path_and_query()
                .map_or("/", |path| path.as_str())
                .to_owned(),
        })
    }

    /// The address a redirect names: a full one, one that keeps the scheme (`//host/path`), or
    /// one on this server.
    fn redirected(&self, location: &str) -> Result<Self, Problem> {
        let full = match location.strip_prefix('/') {
            Some(rest) if rest.starts_with('/') => format!("https:{location}"),
            Some(_) => format!("https://{}{location}", self.authority),
            None => location.to_owned(),
        };
        Self::parse(&full).ok_or(Problem::Redirected)
    }
}

async fn follow(
    mut target: Target,
    sha256: Option<&str>,
    rules: &Rules,
) -> Result<tempfile::NamedTempFile, Problem> {
    let tls = match &rules.tls {
        Some(connector) => connector.clone(),
        None => tether_hub_link::tls::connector().map_err(|_| Problem::Certificate)?,
    };
    for _ in 0..=MAX_REDIRECTS {
        let response = ask(&target, &tls, rules).await?;
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = response
                .headers()
                .get(http::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or(Problem::Status(status))?;
            target = target.redirected(location)?;
            continue;
        }
        if status != 200 {
            return Err(Problem::Status(status));
        }
        return save(response, sha256, rules.limit).await;
    }
    Err(Problem::Redirects)
}

/// The addresses of `target`, every one of which `rules` allow to connect to.
async fn resolve(target: &Target, rules: &Rules) -> Result<Vec<SocketAddr>, Problem> {
    let addresses: Vec<_> = tokio::time::timeout(
        CONNECT_LIMIT,
        tokio::net::lookup_host((target.host.as_str(), target.port)),
    )
    .await
    .map_err(|_| Problem::Unresolved)?
    .map_err(|_| Problem::Unresolved)?
    .collect();
    if addresses.is_empty() {
        return Err(Problem::Unresolved);
    }
    // One private address among public ones refuses the name: which of them answers must not
    // decide whether it was allowed.
    if !rules.private && !addresses.iter().all(|address| (rules.public)(address.ip())) {
        return Err(Problem::Private);
    }
    Ok(addresses)
}

async fn ask(
    target: &Target,
    tls: &TlsConnector,
    rules: &Rules,
) -> Result<http::Response<hyper::body::Incoming>, Problem> {
    let addresses = resolve(target, rules).await?;
    // The addresses just checked, never the name again: a second look-up could answer otherwise.
    let mut socket = None;
    for address in addresses {
        if let Ok(Ok(stream)) =
            tokio::time::timeout(CONNECT_LIMIT, TcpStream::connect(address)).await
        {
            socket = Some(stream);
            break;
        }
    }
    let socket = socket.ok_or(Problem::Unreachable)?;
    let name = ServerName::try_from(target.host.clone()).map_err(|_| Problem::Address)?;
    let stream = tokio::time::timeout(CONNECT_LIMIT, tls.connect(name, socket))
        .await
        .map_err(|_| Problem::Unreachable)?
        .map_err(|_| Problem::Certificate)?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| Problem::Unreachable)?;
    // Ends with the response, or with the sender when the response is dropped.
    tokio::spawn(connection);
    let request = http::Request::get(&target.path)
        .header(http::header::HOST, &target.authority)
        .header(http::header::USER_AGENT, "tether")
        .header(http::header::ACCEPT, "*/*")
        // The bytes as the file holds them: a digest is of those.
        .header(http::header::ACCEPT_ENCODING, "identity")
        .body(Empty::<Bytes>::new())
        .map_err(|_| Problem::Address)?;
    tokio::time::timeout(STALL_LIMIT, sender.send_request(request))
        .await
        .map_err(|_| Problem::Slow)?
        .map_err(|_| Problem::Incomplete)
}

async fn save(
    response: http::Response<hyper::body::Incoming>,
    sha256: Option<&str>,
    limit: u64,
) -> Result<tempfile::NamedTempFile, Problem> {
    let announced = response
        .headers()
        .get(http::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok()?.parse::<u64>().ok());
    if announced.is_some_and(|size| size > limit) {
        return Err(Problem::TooLarge(limit));
    }
    // Created for this user alone.
    let mut file = tempfile::NamedTempFile::new().map_err(|_| Problem::Local)?;
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut body = response.into_body();
    let mut size = 0u64;
    while let Some(frame) = tokio::time::timeout(STALL_LIMIT, body.frame())
        .await
        .map_err(|_| Problem::Slow)?
    {
        let frame = frame.map_err(|_| Problem::Incomplete)?;
        let Ok(data) = frame.into_data() else {
            continue;
        };
        size += data.len() as u64;
        if size > limit {
            return Err(Problem::TooLarge(limit));
        }
        digest.update(&data);
        write(&mut file, &data).map_err(|_| Problem::Local)?;
    }
    if announced.is_some_and(|announced| announced != size) {
        return Err(Problem::Incomplete);
    }
    if let Some(expected) = sha256 {
        let found: String = digest
            .finish()
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if !found.eq_ignore_ascii_case(expected) {
            return Err(Problem::Mismatch);
        }
    }
    file.flush().map_err(|_| Problem::Local)?;
    Ok(file)
}

/// One chunk of at most a frame, written where it is: a blocking task per chunk would cost more
/// than the write.
fn write(file: &mut tempfile::NamedTempFile, data: &[u8]) -> io::Result<()> {
    file.as_file_mut().write_all(data)
}

/// Whether the address is one that anybody on the internet can be reached at.
fn public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return public_v4(mapped);
            }
            let segments = ip.segments();
            // The well-known prefix a network without IPv4 reaches IPv4 addresses through.
            if segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                let [.., a, b, c, d] = ip.octets();
                return public_v4(Ipv4Addr::new(a, b, c, d));
            }
            matches!(segments[0], 0x2000..=0x3fff)
                && !matches!(
                    segments,
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..]
                )
        }
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_documentation()
        && !matches!(
            ip.octets(),
            [0 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [192, 0, 0, _]
                | [192, 88, 99, _]
                | [198, 18..=19, ..]
        )
}

/// A connector that trusts only `certificate`, for tests with a loopback server.
#[cfg(test)]
pub(crate) fn trusting(certificate: rustls::pki_types::CertificateDer<'static>) -> TlsConnector {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certificate).unwrap();
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    TlsConnector::from(std::sync::Arc::new(config))
}

#[cfg(test)]
pub(crate) mod tests;
