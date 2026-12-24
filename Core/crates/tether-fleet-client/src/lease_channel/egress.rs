//! The HTTP proxy a held emulator's web traffic goes through, on this machine.
//!
//! The emulator's system proxy leads to a reversed port, and each connection that arrives there
//! is one conversation with this proxy. Nothing listens on this machine for it, so no other
//! program here can use it. It takes `CONNECT`, which every HTTPS request uses and whose bytes it
//! passes on unread, and plain `http://` requests.
//!
//! A connection carries one plain request and is closed after the answer. The next request of the
//! same app may be for another host, and only a new connection is checked again.
//!
//! What the app sends is untrusted. A request whose end two readers could see in different places
//! is refused, and so is anything this proxy does not know. Where a request may go is decided by
//! the [`Way`] alone; the app hears only that it was refused.

use std::io;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use super::hosts::{Host, destination_or};

/// The largest head of a request or an answer.
const MAX_HEAD: usize = 64 * 1024;
/// The most header fields one has.
const MAX_FIELDS: usize = 200;
/// How long the head of a request may take to arrive.
const HEAD_LIMIT: Duration = Duration::from_secs(30);
const PIECE: usize = 16 * 1024;

const BAD_REQUEST: &str = "400 Bad Request";
pub(super) const FORBIDDEN: &str = "403 Forbidden";
pub(super) const BAD_GATEWAY: &str = "502 Bad Gateway";

/// Why a request went nowhere.
#[derive(Debug)]
pub(super) struct Refused {
    /// All the app hears.
    pub status: &'static str,
    /// What the holder reads. It names the host, so it stays on this machine.
    pub note: String,
}

/// Where the proxy's connections go.
#[async_trait::async_trait]
pub(super) trait Way: Send + Sync {
    async fn connect(&self, host: &Host, port: u16) -> Result<TcpStream, Refused>;
}

/// Serve one connection of an app, and say what to note when it went nowhere.
pub(super) async fn serve<S>(app: &mut S, way: &dyn Way) -> Result<(), String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let read = tokio::time::timeout(HEAD_LIMIT, read_head(app)).await;
    let (head, rest) = match read {
        Ok(Ok(Some(read))) => read,
        // It hung up, or said nothing: apps open connections ahead of need.
        Ok(Err(_)) | Err(_) => return Ok(()),
        Ok(Ok(None)) => return refuse(app, malformed()).await,
    };
    let Some(request) = Request::read(&head) else {
        return refuse(app, malformed()).await;
    };
    let mut server = match way.connect(&request.host, request.port).await {
        Ok(server) => server,
        Err(refused) => return refuse(app, refused).await,
    };
    // Whoever ends the conversation, there is nothing left to say about it.
    let _ = match request.kind {
        Kind::Tunnel => tunnel(app, &mut server, &rest).await,
        Kind::Upgrade(head) => upgrade(app, &mut server, &head, &rest).await,
        Kind::Plain(head, body) => exchange(app, &mut server, &head, rest, body).await,
    };
    Ok(())
}

fn malformed() -> Refused {
    Refused {
        status: BAD_REQUEST,
        note: "An app sent the proxy a request it does not take. It takes CONNECT and plain http:// requests.".into(),
    }
}

async fn refuse<S>(app: &mut S, refused: Refused) -> Result<(), String>
where
    S: AsyncWrite + Unpin + Send,
{
    const TEXT: &str = "Not reached through the computer that holds this device.\n";
    let answer = format!(
        "HTTP/1.1 {}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{TEXT}",
        refused.status,
        TEXT.len()
    );
    if app.write_all(answer.as_bytes()).await.is_ok() {
        let _ = app.shutdown().await;
    }
    Err(refused.note)
}

/// Read a head up to its empty line, and what came with it. None when it is too long.
async fn read_head(
    from: &mut (impl AsyncRead + Unpin + Send),
) -> io::Result<Option<(Vec<u8>, Vec<u8>)>> {
    const END: &[u8] = b"\r\n\r\n";
    let mut read = Vec::new();
    let mut piece = [0; 4096];
    loop {
        let count = from.read(&mut piece).await?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let seen = read.len().saturating_sub(END.len() - 1);
        read.extend_from_slice(&piece[..count]);
        let end = read[seen..].windows(END.len()).position(|four| four == END);
        if let Some(end) = end {
            let rest = read.split_off(seen + end + END.len());
            return Ok((read.len() <= MAX_HEAD).then_some((read, rest)));
        }
        if read.len() > MAX_HEAD {
            return Ok(None);
        }
    }
}

type Field<'a> = (&'a str, &'a [u8]);

/// The first line and the fields of `head`, which ends with an empty line. None for one that
/// another reader could take apart differently.
fn lines(head: &[u8]) -> Option<(&str, Vec<Field<'_>>)> {
    let mut rest = head.strip_suffix(b"\r\n\r\n")?;
    let mut lines = Vec::new();
    loop {
        let (line, after) = match rest.windows(2).position(|two| two == b"\r\n") {
            Some(end) => (&rest[..end], Some(&rest[end + 2..])),
            None => (rest, None),
        };
        if line.iter().any(|byte| matches!(byte, b'\r' | b'\n' | 0)) || lines.len() > MAX_FIELDS {
            return None;
        }
        lines.push(line);
        match after {
            Some(after) => rest = after,
            None => break,
        }
    }
    let mut lines = lines.into_iter();
    let first = std::str::from_utf8(lines.next()?).ok()?;
    let fields = lines.map(|line| {
        let colon = line.iter().position(|byte| *byte == b':')?;
        let name = std::str::from_utf8(&line[..colon]).ok()?;
        is_token(name).then(|| (name, line[colon + 1..].trim_ascii()))
    });
    Some((first, fields.collect::<Option<_>>()?))
}

/// Whether `text` is a token of HTTP, such as a method or a field's name.
fn is_token(text: &str) -> bool {
    let special = b"!#$%&'*+-.^_`|~";
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || special.contains(&byte))
}

/// The items of every field called `name`, in lower case.
fn items(fields: &[Field<'_>], name: &str) -> Vec<String> {
    fields
        .iter()
        .filter(|(field, _)| field.eq_ignore_ascii_case(name))
        .flat_map(|(_, value)| value.split(|byte| *byte == b','))
        .map(|item| String::from_utf8_lossy(item.trim_ascii()).to_ascii_lowercase())
        .filter(|item| !item.is_empty())
        .collect()
}

/// Whether field `name` is about one connection and not the message. `listed` is what the
/// message's own `Connection` fields name.
fn is_of_the_connection(name: &str, listed: &[String]) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-connection"
            | "proxy-authorization"
            | "proxy-authenticate"
            | "upgrade"
    ) || (listed.contains(&name)
        && !matches!(name.as_str(), "transfer-encoding" | "content-length"))
}

fn push_field(head: &mut Vec<u8>, name: &str, value: &[u8]) {
    head.extend_from_slice(name.as_bytes());
    head.extend_from_slice(b": ");
    head.extend_from_slice(value);
    head.extend_from_slice(b"\r\n");
}

/// What an app asked for, and the head its server gets.
struct Request {
    host: Host,
    port: u16,
    kind: Kind,
}

enum Kind {
    Tunnel,
    /// A request to go on with another protocol, such as a web socket without TLS.
    Upgrade(Vec<u8>),
    Plain(Vec<u8>, Body),
}

impl Request {
    fn read(head: &[u8]) -> Option<Self> {
        let (first, fields) = lines(head)?;
        let mut parts = first.split(' ');
        let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some()
            || !is_token(method)
            || !matches!(version, "HTTP/1.1" | "HTTP/1.0")
            || !target.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return None;
        }
        if method == "CONNECT" {
            let (host, port) = destination_or(target, None)?;
            let kind = Kind::Tunnel;
            return Some(Self { host, port, kind });
        }
        let (scheme, rest) = target.split_at_checked("http://".len())?;
        if !scheme.eq_ignore_ascii_case("http://") {
            return None;
        }
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(end);
        let path = path.split('#').next().unwrap_or_default();
        let (host, port) = destination_or(authority, Some(80))?;
        let slash = if path.starts_with('/') { "" } else { "/" };

        let listed = items(&fields, "connection");
        let wanted = items(&fields, "upgrade");
        let body = Body::read(&fields, version)?;
        // One with a body goes as a plain request, which an upgrade always may.
        let upgrades =
            body.is_over() && listed.iter().any(|item| item == "upgrade") && !wanted.is_empty();
        let mut out = format!("{method} {slash}{path} {version}\r\n").into_bytes();
        // The host that was checked, whatever the app's own field says.
        push_field(&mut out, "Host", authority.as_bytes());
        for (name, value) in &fields {
            // What the app lists beside an upgrade belongs to the upgrade.
            let listed: &[String] = if upgrades { &[] } else { &listed };
            if !name.eq_ignore_ascii_case("host") && !is_of_the_connection(name, listed) {
                push_field(&mut out, name, value);
            }
        }
        let kind = if upgrades {
            let mut listed = listed;
            listed.retain(|item| !matches!(item.as_str(), "keep-alive" | "close"));
            push_field(&mut out, "Upgrade", wanted.join(", ").as_bytes());
            push_field(&mut out, "Connection", listed.join(", ").as_bytes());
            out.extend_from_slice(b"\r\n");
            Kind::Upgrade(out)
        } else {
            push_field(&mut out, "Connection", b"close");
            out.extend_from_slice(b"\r\n");
            Kind::Plain(out, body)
        };
        Some(Self { host, port, kind })
    }
}

/// Where the body of a request ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Body {
    Over,
    /// So many more bytes.
    Bytes(u64),
    /// In the size of a chunk, with the digits read so far and whether they are over.
    Size {
        value: u64,
        digits: u8,
        over: bool,
    },
    /// Before the line feed that ends the size of a chunk.
    SizeEnd(u64),
    Chunk(u64),
    /// Before the carriage return, then the line feed, after a chunk.
    ChunkEnd(u8),
    /// At the start of a line after the last chunk, or inside one.
    Trailer {
        start: bool,
    },
    /// Before the last line feed.
    LastEnd,
}

impl Body {
    fn read(fields: &[Field<'_>], version: &str) -> Option<Self> {
        let lengths = items(fields, "content-length");
        let codings = items(fields, "transfer-encoding");
        let has = |name: &str| {
            fields
                .iter()
                .any(|(field, _)| field.eq_ignore_ascii_case(name))
        };
        if has("transfer-encoding") {
            // Both together are how one request is made to look like two.
            let chunked = codings.len() == 1 && codings[0] == "chunked";
            return (chunked && !has("content-length") && version == "HTTP/1.1").then_some(SIZE);
        }
        if !has("content-length") {
            return Some(Self::Over);
        }
        let first = lengths.first()?;
        if !first.bytes().all(|byte| byte.is_ascii_digit())
            || lengths.iter().any(|one| one != first)
        {
            return None;
        }
        Some(match first.parse().ok()? {
            0 => Self::Over,
            length => Self::Bytes(length),
        })
    }

    fn is_over(self) -> bool {
        self == Self::Over
    }

    /// How many of `bytes` belong to the body. None once it is not one.
    fn take(&mut self, bytes: &[u8]) -> Option<usize> {
        let mut at = 0;
        while at < bytes.len() && !self.is_over() {
            if let Self::Bytes(left) | Self::Chunk(left) = *self {
                let step = usize::try_from(left)
                    .unwrap_or(usize::MAX)
                    .min(bytes.len() - at);
                at += step;
                let left = left - step as u64;
                *self = match *self {
                    Self::Bytes(_) if left == 0 => Self::Over,
                    Self::Bytes(_) => Self::Bytes(left),
                    _ if left == 0 => Self::ChunkEnd(b'\r'),
                    _ => Self::Chunk(left),
                };
                continue;
            }
            let byte = bytes[at];
            at += 1;
            *self = match (*self, byte) {
                (Self::Size { value, digits, .. }, b'\r') if digits > 0 => Self::SizeEnd(value),
                (
                    Self::Size {
                        value,
                        digits,
                        over: false,
                    },
                    byte,
                ) if byte.is_ascii_hexdigit() => {
                    if digits == 15 {
                        return None;
                    }
                    let digit = (byte as char).to_digit(16)?;
                    Self::Size {
                        value: value * 16 + u64::from(digit),
                        digits: digits + 1,
                        over: false,
                    }
                }
                // An extension of the chunk, which is passed on.
                (
                    Self::Size {
                        value,
                        digits,
                        over,
                    },
                    byte,
                ) if digits > 0
                    && byte != b'\n'
                    && (over || matches!(byte, b';' | b' ' | b'\t')) =>
                {
                    Self::Size {
                        value,
                        digits,
                        over: true,
                    }
                }
                (Self::SizeEnd(0), b'\n') => Self::Trailer { start: true },
                (Self::SizeEnd(size), b'\n') => Self::Chunk(size),
                (Self::ChunkEnd(b'\r'), b'\r') => Self::ChunkEnd(b'\n'),
                (Self::ChunkEnd(b'\n'), b'\n') => SIZE,
                (Self::Trailer { start: true }, b'\r') => Self::LastEnd,
                (Self::Trailer { .. }, b'\n') => Self::Trailer { start: true },
                (Self::Trailer { .. }, _) => Self::Trailer { start: false },
                (Self::LastEnd, b'\n') => Self::Over,
                _ => return None,
            };
        }
        Some(at)
    }
}

/// Before the size of a chunk.
const SIZE: Body = Body::Size {
    value: 0,
    digits: 0,
    over: false,
};

async fn tunnel<S>(app: &mut S, server: &mut TcpStream, rest: &[u8]) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    app.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await?;
    app.flush().await?;
    server.write_all(rest).await?;
    tokio::io::copy_bidirectional(app, server).await.map(drop)
}

/// The head of a server's answer.
enum Answer {
    /// One of the heads before the real one, such as `100 Continue`.
    Before,
    /// The server goes on with the protocol the app asked for.
    Switched,
    /// The answer, as the app gets it.
    Last(Vec<u8>),
}

impl Answer {
    fn read(head: &[u8]) -> Option<Self> {
        let (first, fields) = lines(head)?;
        let (version, rest) = first.split_once(' ')?;
        let status = rest.split(' ').next()?;
        if !matches!(version, "HTTP/1.1" | "HTTP/1.0")
            || status.len() != 3
            || !status.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        match status {
            "101" => return Some(Self::Switched),
            status if status.starts_with('1') => return Some(Self::Before),
            _ => {}
        }
        let listed = items(&fields, "connection");
        let mut out = format!("{first}\r\n").into_bytes();
        for (name, value) in &fields {
            if !is_of_the_connection(name, &listed) {
                push_field(&mut out, name, value);
            }
        }
        push_field(&mut out, "Connection", b"close");
        out.extend_from_slice(b"\r\n");
        Some(Self::Last(out))
    }
}

async fn bad_answer(app: &mut (impl AsyncWrite + Unpin + Send)) -> io::Result<()> {
    app.write_all(
        format!("HTTP/1.1 {BAD_GATEWAY}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    )
    .await?;
    app.shutdown().await
}

/// What follows the head of an answer.
#[derive(PartialEq, Eq)]
enum After {
    /// Nothing: there was no answer, and the app was told so.
    Nothing,
    /// The rest of the answer, until the server closes.
    Rest,
    /// The protocol an upgrade asked for, both ways.
    Protocol,
}

/// Pass the head of the server's answer on, with what came right behind it.
async fn answer(
    server: &mut (impl AsyncRead + Unpin + Send),
    app: &mut (impl AsyncWrite + Unpin + Send),
    upgrade: bool,
) -> io::Result<After> {
    let mut came = Vec::new();
    loop {
        let read = read_head(&mut AsyncReadExt::chain(came.as_slice(), &mut *server)).await;
        let Ok(Some((head, rest))) = read else {
            bad_answer(app).await?;
            return Ok(After::Nothing);
        };
        match Answer::read(&head) {
            Some(Answer::Before) => {
                app.write_all(&head).await?;
                app.flush().await?;
                came = rest;
            }
            Some(Answer::Switched) if upgrade => {
                app.write_all(&head).await?;
                app.write_all(&rest).await?;
                app.flush().await?;
                return Ok(After::Protocol);
            }
            Some(Answer::Last(head)) => {
                app.write_all(&head).await?;
                app.write_all(&rest).await?;
                app.flush().await?;
                return Ok(After::Rest);
            }
            Some(Answer::Switched) | None => {
                bad_answer(app).await?;
                return Ok(After::Nothing);
            }
        }
    }
}

/// Pass on what the server sends until it closes.
async fn rest_of(
    server: &mut (impl AsyncRead + Unpin + Send),
    app: &mut (impl AsyncWrite + Unpin + Send),
) -> io::Result<()> {
    tokio::io::copy(server, app).await?;
    app.shutdown().await
}

/// Return once the app hung up. What it sends until then belongs to no request.
async fn hung_up(app: &mut (impl AsyncRead + Unpin + Send)) {
    let mut piece = vec![0; PIECE];
    while matches!(app.read(&mut piece).await, Ok(1..)) {}
}

async fn upgrade<S>(app: &mut S, server: &mut TcpStream, head: &[u8], rest: &[u8]) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    server.write_all(head).await?;
    let (mut from_server, mut to_server) = server.split();
    match answer(&mut from_server, app, true).await? {
        After::Nothing => Ok(()),
        After::Protocol => {
            to_server.write_all(rest).await?;
            tokio::io::copy_bidirectional(app, server).await.map(drop)
        }
        After::Rest => {
            let (mut from_app, mut to_app) = tokio::io::split(app);
            tokio::select! {
                ended = rest_of(&mut from_server, &mut to_app) => ended,
                () = hung_up(&mut from_app) => Ok(()),
            }
        }
    }
}

/// One request and its answer.
async fn exchange<S>(
    app: &mut S,
    server: &mut TcpStream,
    head: &[u8],
    rest: Vec<u8>,
    body: Body,
) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    let (mut from_app, mut to_app) = tokio::io::split(app);
    let (mut from_server, mut to_server) = server.split();
    to_server.write_all(head).await?;
    let answered = async {
        match answer(&mut from_server, &mut to_app, false).await? {
            After::Rest => rest_of(&mut from_server, &mut to_app).await,
            After::Nothing | After::Protocol => Ok(()),
        }
    };
    tokio::select! {
        // A server may answer before it read the whole request.
        answered = answered => answered,
        () = send_body(&mut from_app, &mut to_server, rest, body) => Ok(()),
    }
}

/// Send exactly the body, and return once the app hung up.
async fn send_body(
    app: &mut (impl AsyncRead + Unpin + Send),
    server: &mut (impl AsyncWrite + Unpin + Send),
    mut came: Vec<u8>,
    mut body: Body,
) {
    let mut piece = vec![0; PIECE];
    while !body.is_over() {
        let Some(count) = body.take(&came) else {
            return;
        };
        if server.write_all(&came[..count]).await.is_err() {
            // The server had enough of it; what it answered is still on its way.
            std::future::pending::<()>().await;
        }
        if body.is_over() {
            break;
        }
        match app.read(&mut piece).await {
            Ok(0) | Err(_) => return,
            Ok(count) => came = piece[..count].to_vec(),
        }
    }
    hung_up(app).await;
}

#[cfg(test)]
mod tests;
