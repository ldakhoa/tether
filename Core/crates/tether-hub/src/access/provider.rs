//! The calls the hub makes to a DNS provider for one name: find its zone, then list, create,
//! change and delete records. Every failure is one of the sentences below. What the provider
//! answered is never printed, and the token is only ever in the request's own header.
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderValue, Method, Request, StatusCode, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

use super::dns::Provider;

pub(super) const RIGHTS: &str =
    "The DNS provider refused the token. It needs the right to read and edit this zone's records.";
pub(super) const ZONE: &str =
    "The DNS token sees no zone that holds this name. Check the public origin, token and team.";
pub(super) const LIMITED: &str =
    "The DNS provider is limiting requests. Wait a few minutes and run the command again.";
pub(super) const REFUSED: &str = "The DNS provider refused the request.";
pub(super) const UNREACHABLE: &str =
    "The DNS provider did not answer in time. Run the command again to see what it has now.";
pub(super) const UNREADABLE: &str = "The DNS provider's answer could not be read.";
const TOO_MANY: &str = "The DNS provider lists too many records to check. Nothing was changed.";

/// Seconds a resolver may keep the address, so that a changed one is seen within minutes.
const TTL: u32 = 300;
const ANSWER_LIMIT: usize = 2 * 1024 * 1024;
const PAGES: usize = 50;

/// Whether the provider certainly made no change when it answered a change with `problem`.
pub(super) fn certain(problem: &str) -> bool {
    [RIGHTS, LIMITED, REFUSED].contains(&problem)
}

/// Where the provider is reached. Only tests use anything but `live`.
#[derive(Clone)]
pub(super) struct Reach {
    pub(super) address: Option<SocketAddr>,
    pub(super) tls: Option<TlsConnector>,
    pub(super) limit: Duration,
    /// Where a trial makes its folder.
    pub(super) temporary: PathBuf,
}

impl Reach {
    pub(super) fn live() -> Self {
        Self {
            address: None,
            tls: None,
            limit: Duration::from_secs(15),
            temporary: std::env::temp_dir(),
        }
    }
}

pub(super) struct Client {
    pub(super) kind: Provider,
    pub(super) token: String,
    /// Cloudflare: a second token that may only look up zones.
    pub(super) zone_token: Option<String>,
    pub(super) team: Option<String>,
    tls: TlsConnector,
    reach: Reach,
}

pub(super) struct Zone {
    id: String,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Record {
    pub(super) id: String,
    pub(super) kind: String,
    pub(super) value: String,
    pub(super) proxied: bool,
    pub(super) comment: String,
}

impl Record {
    pub(super) fn address(&self) -> Option<IpAddr> {
        matches!(self.kind.as_str(), "A" | "AAAA")
            .then(|| self.value.parse().ok())
            .flatten()
    }
}

pub(super) fn kind(address: IpAddr) -> &'static str {
    if address.is_ipv4() { "A" } else { "AAAA" }
}

/// An id is put into a request's path, so accept only what the providers use.
fn id(value: &Value) -> Result<String, &'static str> {
    value
        .as_str()
        .filter(|id| (1..=128).contains(&id.len()))
        .filter(|id| {
            id.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
        .map(str::to_owned)
        .ok_or(UNREADABLE)
}

fn text(value: &Value) -> Result<String, &'static str> {
    value.as_str().map(str::to_owned).ok_or(UNREADABLE)
}

/// `name` and its parents down to two labels, the longest first.
fn candidates(name: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(name), |rest| rest.split_once('.').map(|(_, up)| up))
        .take_while(|rest| rest.contains('.'))
}

impl Client {
    pub(super) fn new(
        kind: Provider,
        token: String,
        zone_token: Option<String>,
        team: Option<String>,
        reach: &Reach,
    ) -> Result<Self, &'static str> {
        let tls = match &reach.tls {
            Some(tls) => tls.clone(),
            None => crate::public_https::connector()
                .map_err(|_| "Cannot read this machine's trusted certificates.")?,
        };
        Ok(Self {
            kind,
            token,
            zone_token,
            team,
            tls,
            reach: reach.clone(),
        })
    }

    fn host(&self) -> &'static str {
        match self.kind {
            Provider::Cloudflare => "api.cloudflare.com",
            Provider::Vercel => "api.vercel.com",
        }
    }

    async fn exchange(&self, request: Request<Full<Bytes>>) -> Option<(StatusCode, Bytes)> {
        let socket = match self.reach.address {
            Some(address) => TcpStream::connect(address).await,
            None => TcpStream::connect((self.host(), 443)).await,
        }
        .ok()?;
        let name = ServerName::try_from(self.host()).ok()?;
        let stream = self.tls.connect(name, socket).await.ok()?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .ok()?;
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(connection);
        let answer = sender.send_request(request).await.ok()?;
        let status = answer.status();
        let body = Limited::new(answer.into_body(), ANSWER_LIMIT)
            .collect()
            .await
            .ok()?;
        Some((status, body.to_bytes()))
    }

    /// One request. `Ok(None)` is an answer of "not found".
    async fn call(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        token: &str,
        body: Option<Value>,
    ) -> Result<Option<Value>, &'static str> {
        let mut pairs = form_urlencoded::Serializer::new(String::new());
        pairs.extend_pairs(query);
        if let Some(team) = &self.team {
            pairs.append_pair("teamId", team);
        }
        let query = pairs.finish();
        let mark = if query.is_empty() { "" } else { "?" };
        let mut bearer = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| REFUSED)?;
        bearer.set_sensitive(true);
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{path}{mark}{query}"))
            .header(header::HOST, self.host())
            .header(header::USER_AGENT, "tether-hub")
            .header(header::ACCEPT, "application/json")
            .header(header::AUTHORIZATION, bearer);
        if body.is_some() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        let body = body.map(|value| value.to_string()).unwrap_or_default();
        let request = request.body(Full::from(body)).map_err(|_| REFUSED)?;
        let (status, bytes) = timeout(self.reach.limit, self.exchange(request))
            .await
            .ok()
            .flatten()
            .ok_or(UNREACHABLE)?;
        match status {
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(RIGHTS),
            StatusCode::TOO_MANY_REQUESTS => Err(LIMITED),
            status if status.is_success() => {
                if bytes.is_empty() {
                    return Ok(Some(Value::Null));
                }
                serde_json::from_slice(&bytes)
                    .map(Some)
                    .map_err(|_| UNREADABLE)
            }
            status if status.is_client_error() => Err(REFUSED),
            _ => Err(UNREACHABLE),
        }
    }

    /// The zone closest to `name` that the token can see.
    pub(super) async fn zone(&self, name: &str) -> Result<Zone, &'static str> {
        let mut refused = false;
        for candidate in candidates(name) {
            match self.kind {
                Provider::Cloudflare => {
                    let token = self.zone_token.as_ref().unwrap_or(&self.token);
                    let query = [("name", candidate)];
                    let answer = self
                        .call(Method::GET, "/client/v4/zones", &query, token, None)
                        .await?
                        .ok_or(REFUSED)?;
                    let rows = answer["result"].as_array().ok_or(UNREADABLE)?;
                    if let Some(row) = rows
                        .iter()
                        .find(|row| row["name"].as_str().is_some_and(|n| same(n, candidate)))
                    {
                        return Ok(Zone {
                            id: id(&row["id"])?,
                            name: candidate.to_owned(),
                        });
                    }
                }
                Provider::Vercel => {
                    let path = format!("/v5/domains/{candidate}/records");
                    let query = [("limit", "1")];
                    match self
                        .call(Method::GET, &path, &query, &self.token, None)
                        .await
                    {
                        Ok(Some(_)) => {
                            return Ok(Zone {
                                id: candidate.to_owned(),
                                name: candidate.to_owned(),
                            });
                        }
                        Ok(None) => {}
                        // Also the answer for a parent domain that belongs to someone else.
                        Err(RIGHTS) => refused = true,
                        Err(problem) => return Err(problem),
                    }
                }
            }
        }
        Err(if refused { RIGHTS } else { ZONE })
    }

    /// Every record at exactly `name`, of any type.
    pub(super) async fn records(
        &self,
        zone: &Zone,
        name: &str,
    ) -> Result<Vec<Record>, &'static str> {
        match self.kind {
            Provider::Cloudflare => self.cloudflare_records(zone, name).await,
            Provider::Vercel => self.vercel_records(zone, name).await,
        }
    }

    async fn cloudflare_records(
        &self,
        zone: &Zone,
        name: &str,
    ) -> Result<Vec<Record>, &'static str> {
        let path = format!("/client/v4/zones/{}/dns_records", zone.id);
        let mut found = Vec::new();
        for page in 1..=PAGES {
            let number = page.to_string();
            let query = [
                ("name", name),
                ("per_page", "100"),
                ("page", number.as_str()),
            ];
            let answer = self
                .call(Method::GET, &path, &query, &self.token, None)
                .await?
                .ok_or(REFUSED)?;
            for row in answer["result"].as_array().ok_or(UNREADABLE)? {
                if !same(row["name"].as_str().ok_or(UNREADABLE)?, name) {
                    return Err(UNREADABLE);
                }
                found.push(Record {
                    id: id(&row["id"])?,
                    kind: text(&row["type"])?,
                    value: text(&row["content"])?,
                    proxied: row["proxied"].as_bool().unwrap_or(false),
                    comment: row["comment"].as_str().unwrap_or_default().to_owned(),
                });
            }
            let pages = answer["result_info"]["total_pages"]
                .as_u64()
                .ok_or(UNREADABLE)?;
            if page as u64 >= pages {
                return Ok(found);
            }
        }
        Err(TOO_MANY)
    }

    /// Vercel lists a whole zone, a page at a time, the newest records first.
    async fn vercel_records(&self, zone: &Zone, name: &str) -> Result<Vec<Record>, &'static str> {
        let path = format!("/v5/domains/{}/records", zone.id);
        let relative = zone.relative(name);
        let mut found: Vec<Record> = Vec::new();
        let mut until = None::<String>;
        for _ in 0..PAGES {
            let mut query = vec![("limit", "100")];
            if let Some(until) = &until {
                query.push(("until", until.as_str()));
            }
            let answer = self
                .call(Method::GET, &path, &query, &self.token, None)
                .await?
                .ok_or(REFUSED)?;
            for row in answer["records"].as_array().ok_or(UNREADABLE)? {
                let owner = row["name"].as_str().ok_or(UNREADABLE)?;
                let id = id(&row["id"])?;
                if !owner.eq_ignore_ascii_case(relative) || found.iter().any(|r| r.id == id) {
                    continue;
                }
                found.push(Record {
                    id,
                    kind: text(&row["type"])?,
                    value: text(&row["value"])?,
                    proxied: false,
                    comment: row["comment"].as_str().unwrap_or_default().to_owned(),
                });
            }
            match &answer["pagination"]["next"] {
                Value::Null => return Ok(found),
                next => until = Some(next.as_u64().ok_or(UNREADABLE)?.to_string()),
            }
        }
        Err(TOO_MANY)
    }

    fn body(&self, zone: &Zone, name: &str, address: IpAddr, comment: &str) -> Value {
        let (kind, value) = (kind(address), address.to_string());
        match self.kind {
            Provider::Cloudflare => json!({"type":kind,"name":name,"content":value,"ttl":TTL,
                "proxied":false,"comment":comment}),
            Provider::Vercel => json!({"type":kind,"name":zone.relative(name),"value":value,
                "ttl":TTL,"comment":comment}),
        }
    }

    /// Creates the address record and returns its id.
    pub(super) async fn create(
        &self,
        zone: &Zone,
        name: &str,
        address: IpAddr,
        comment: &str,
    ) -> Result<String, &'static str> {
        let body = Some(self.body(zone, name, address, comment));
        let path = match self.kind {
            Provider::Cloudflare => format!("/client/v4/zones/{}/dns_records", zone.id),
            Provider::Vercel => format!("/v2/domains/{}/records", zone.id),
        };
        let answer = self
            .call(Method::POST, &path, &[], &self.token, body)
            .await?
            .ok_or(REFUSED)?;
        id(match self.kind {
            Provider::Cloudflare => &answer["result"]["id"],
            Provider::Vercel => &answer["uid"],
        })
    }

    pub(super) async fn change(
        &self,
        zone: &Zone,
        record: &str,
        name: &str,
        address: IpAddr,
        comment: &str,
    ) -> Result<(), &'static str> {
        let body = Some(self.body(zone, name, address, comment));
        let path = match self.kind {
            Provider::Cloudflare => format!("/client/v4/zones/{}/dns_records/{record}", zone.id),
            Provider::Vercel => format!("/v1/domains/records/{record}"),
        };
        self.call(Method::PATCH, &path, &[], &self.token, body)
            .await?
            .map(drop)
            .ok_or(REFUSED)
    }

    /// Deletes a record. One that is gone already counts as deleted.
    pub(super) async fn delete(&self, zone: &Zone, record: &str) -> Result<(), &'static str> {
        let path = match self.kind {
            Provider::Cloudflare => format!("/client/v4/zones/{}/dns_records/{record}", zone.id),
            Provider::Vercel => format!("/v2/domains/{}/records/{record}", zone.id),
        };
        self.call(Method::DELETE, &path, &[], &self.token, None)
            .await
            .map(drop)
    }
}

/// Providers may show an international name in its own script, although it was asked for in ASCII.
fn same(shown: &str, asked: &str) -> bool {
    shown.eq_ignore_ascii_case(asked) || !shown.is_ascii()
}

impl Zone {
    pub(super) fn is_apex(&self, name: &str) -> bool {
        self.name == name
    }

    /// `name` without the zone; empty for the zone itself.
    fn relative<'a>(&self, name: &'a str) -> &'a str {
        name.strip_suffix(&self.name)
            .map_or(name, |rest| rest.trim_end_matches('.'))
    }
}
