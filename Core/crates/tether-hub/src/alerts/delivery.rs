//! Sends the queued alerts with the retries, lifetime, timeout, signature and address checks of
//! review webhooks. Each destination has a sender of its own that sends one message at a time, so
//! a slow or dead destination holds up no other. The senders hold the database only to claim or
//! remove a message, never while they wait for a destination.

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use bytes::Bytes;
use http::{Request, header};
use http_body_util::Full;
use rusqlite::{Connection, OptionalExtension, params};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, lookup_host};
use tokio::time::{sleep, timeout};
use tokio_rustls::TlsConnector;

use super::{Channel, Config, Destination};
use crate::fleet::{Shared, now};
use crate::journal::{Detail, Event};
use crate::public_https::allowed;
use crate::webhooks::{LIFETIME, Outcome, RETRIES, TIMEOUT, exchange, signature};

/// A connection to a destination.
pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Stream for T {}

pub(crate) type Pending<'a, T> = Pin<Box<dyn Future<Output = io::Result<T>> + Send + 'a>>;

/// How the hub finds and reaches a destination: the Internet over TLS, or in tests a fake on
/// loopback.
pub(crate) trait Network: Send + Sync {
    fn resolve<'a>(&'a self, host: &'a str) -> Pending<'a, Vec<SocketAddr>>;
    fn connect<'a>(
        &'a self,
        host: &'a str,
        addresses: Vec<SocketAddr>,
    ) -> Pending<'a, Box<dyn Stream>>;
}

/// The Internet: DNS, then TLS checked against the system's roots.
pub(crate) struct Internet {
    tls: TlsConnector,
}

impl Internet {
    pub(crate) fn new() -> Result<Self, rustls::Error> {
        Ok(Self {
            tls: crate::public_https::connector()?,
        })
    }
}

impl Network for Internet {
    fn resolve<'a>(&'a self, host: &'a str) -> Pending<'a, Vec<SocketAddr>> {
        Box::pin(async move {
            Ok(lookup_host((format!("{host}.").as_str(), 443))
                .await?
                .collect())
        })
    }

    fn connect<'a>(
        &'a self,
        host: &'a str,
        addresses: Vec<SocketAddr>,
    ) -> Pending<'a, Box<dyn Stream>> {
        Box::pin(async move {
            let name = ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
            let socket = TcpStream::connect(addresses.as_slice()).await?;
            let stream = self.tls.connect(name, socket).await?;
            Ok(Box::new(stream) as Box<dyn Stream>)
        })
    }
}

/// What became of one attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    Delivered,
    /// Try again later: no answer, a timeout, or a server error.
    Retry,
    /// The destination turned it away, or answered with a redirect, which is not followed.
    Rejected,
    /// The destination is on a private address and is not marked `"private": true`.
    Private,
}

impl Sent {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Sent::Delivered => "delivered",
            Sent::Retry => "retries-exhausted",
            Sent::Rejected => "rejected",
            Sent::Private => "private-address",
        }
    }
}

/// Sends `body` to `destination` once, within [`TIMEOUT`].
pub(crate) async fn send(
    network: &dyn Network,
    destination: &Destination,
    id: &str,
    body: &[u8],
    time: i64,
) -> Sent {
    timeout(TIMEOUT, attempt(network, destination, id, body, time))
        .await
        .unwrap_or(Sent::Retry)
}

async fn attempt(
    network: &dyn Network,
    destination: &Destination,
    id: &str,
    body: &[u8],
    time: i64,
) -> Sent {
    let Some((host, path)) = crate::webhooks::destination(&destination.url) else {
        return Sent::Rejected;
    };
    let addresses = match network.resolve(host).await {
        Ok(addresses) if !addresses.is_empty() => addresses,
        _ => return Sent::Retry,
    };
    if !allowed(destination.private, &addresses) {
        return Sent::Private;
    }
    let Ok(stream) = network.connect(host, addresses).await else {
        return Sent::Retry;
    };
    let mut builder = Request::post(path)
        .header(header::HOST, host)
        .header(header::CONTENT_TYPE, "application/json")
        .header("X-Tether-Delivery", id)
        .header("X-Tether-Timestamp", time);
    if let (Channel::Webhook, Some(secret)) = (destination.channel, &destination.secret) {
        builder = builder.header("X-Tether-Signature", signature(secret, time, body));
    }
    let Ok(request) = builder.body(Full::new(Bytes::copy_from_slice(body))) else {
        return Sent::Rejected;
    };
    match exchange(stream, request).await {
        Some(Outcome::Delivered) => Sent::Delivered,
        Some(Outcome::Discard) => Sent::Rejected,
        Some(Outcome::Retry) | None => Sent::Retry,
    }
}

/// A message claimed for sending.
pub(crate) struct Claimed {
    id: i64,
    /// The delivery id, the same for every attempt.
    pub(crate) delivery: String,
    body: Vec<u8>,
    pub(crate) attempts: usize,
}

/// Removes the messages for `destination` past their lifetime, returning how many, then claims
/// the next one due and sets when it is tried again.
pub(crate) fn claim(
    database: &mut Connection,
    destination: &str,
    time: i64,
) -> rusqlite::Result<(usize, Option<Claimed>)> {
    let transaction = database.transaction()?;
    let expired = transaction.execute(
        "DELETE FROM alert_deliveries WHERE destination=?1 AND occurred_at<=?2",
        params![destination, time - LIFETIME],
    )?;
    let claimed = transaction
        .query_row(
            "SELECT id,delivery,body,attempts FROM alert_deliveries
             WHERE destination=?1 AND next_at<=?2 ORDER BY next_at,id LIMIT 1",
            params![destination, time],
            |row| {
                Ok(Claimed {
                    id: row.get(0)?,
                    delivery: row.get(1)?,
                    body: row.get(2)?,
                    attempts: usize::try_from(row.get::<_, i64>(3)?).unwrap_or(usize::MAX),
                })
            },
        )
        .optional()?;
    if let Some(claimed) = &claimed {
        let delay = RETRIES.get(claimed.attempts).copied().unwrap_or(LIFETIME);
        transaction.execute(
            "UPDATE alert_deliveries SET attempts=attempts+1,next_at=?2 WHERE id=?1",
            params![claimed.id, time + delay],
        )?;
    }
    transaction.commit()?;
    Ok((expired, claimed))
}

/// Notes that the alerts for destination `name` were given up, as `alert.failed`.
pub(crate) fn failed(shared: &Shared, name: &str, code: &str) {
    shared.notices.events.record_detail(
        Event::AlertFailed,
        None,
        Detail::default().label(name).reason(code),
    );
    crate::log_open(
        crate::LogLevel::Error,
        &format!("an alert to {name} could not be delivered ({code})"),
    );
}

/// Counts the changes the senders should look at: `alerts.json` was loaded (0 means not yet) or a
/// message was queued. A sender otherwise sleeps until its next retry is due.
pub(crate) type Wake = tokio::sync::watch::Receiver<u64>;

/// The longest a sender sleeps without a wake: it looks at its queue again then, in case a wake
/// was missed.
const POLL: Duration = Duration::from_secs(60);

/// When the next message for `destination` is due, if one is queued.
pub(crate) fn next_due(database: &Connection, destination: &str) -> rusqlite::Result<Option<i64>> {
    database.query_row(
        "SELECT MIN(next_at) FROM alert_deliveries WHERE destination=?1",
        [destination],
        |row| row.get(0),
    )
}

/// Waits for a wake or `limit`, whichever is first.
async fn rest(wake: &mut Wake, limit: Duration) {
    tokio::select! {
        changed = wake.changed() => {
            // Nobody can wake the sender any more: fall back to looking now and then.
            if changed.is_err() {
                sleep(limit).await;
            }
        }
        () = sleep(limit) => {}
    }
}

/// Sends the queue of destination `name`, one message at a time, while `alerts.json` lists it. It
/// reads the queue when woken or when a retry is due, and writes only to claim or remove a
/// message.
async fn sender(
    shared: Arc<Shared>,
    config: Arc<RwLock<Config>>,
    network: Arc<dyn Network>,
    name: String,
    mut wake: Wake,
) {
    // Whether the queue could not be read, so that the log says so once per failure.
    let mut unreadable = false;
    loop {
        let Some(destination) = config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .named(&name)
            .cloned()
        else {
            return;
        };
        wake.mark_unchanged();
        let reader = shared.clone();
        let key = name.clone();
        let due =
            tokio::task::spawn_blocking(move || next_due(&reader.history.database(), &key)).await;
        let due = match due {
            Ok(Ok(due)) => due,
            _ => {
                if !unreadable {
                    crate::log_open(crate::LogLevel::Error, "could not read the alert queue");
                }
                unreadable = true;
                sleep(Duration::from_secs(30)).await;
                continue;
            }
        };
        let time = now();
        match due {
            None => {
                rest(&mut wake, POLL).await;
                continue;
            }
            Some(due) if due > time => {
                let wait = Duration::from_secs(u64::try_from(due - time).unwrap_or(1));
                rest(&mut wake, wait.min(POLL)).await;
                continue;
            }
            Some(_) => {}
        }
        let writer = shared.clone();
        let key = name.clone();
        let claimed =
            tokio::task::spawn_blocking(move || claim(&mut writer.history.database(), &key, time))
                .await;
        let claimed = match claimed {
            Ok(Ok((expired, claimed))) => {
                unreadable = false;
                if expired > 0 {
                    failed(&shared, &name, Sent::Retry.code());
                }
                claimed
            }
            _ => {
                if !unreadable {
                    crate::log_open(crate::LogLevel::Error, "could not read the alert queue");
                }
                unreadable = true;
                sleep(Duration::from_secs(30)).await;
                continue;
            }
        };
        let Some(claimed) = claimed else { continue };
        let sent = send(
            network.as_ref(),
            &destination,
            &claimed.delivery,
            &claimed.body,
            now(),
        )
        .await;
        if sent == Sent::Retry && claimed.attempts < RETRIES.len() {
            continue;
        }
        if sent == Sent::Delivered {
            shared.watch().delivered(&name);
        } else {
            failed(&shared, &name, sent.code());
        }
        let writer = shared.clone();
        let removed = tokio::task::spawn_blocking(move || {
            writer
                .history
                .database()
                .execute("DELETE FROM alert_deliveries WHERE id=?1", [claimed.id])
        })
        .await;
        if !matches!(removed, Ok(Ok(_))) {
            crate::log_open(
                crate::LogLevel::Error,
                "could not remove a sent alert from the queue",
            );
        }
    }
}

/// Drops the queued messages of destinations not in `names`, if there are any. Reads first, so
/// that a hub with nothing to drop writes nothing.
fn drop_others(database: &Connection, names: &[String]) -> rusqlite::Result<usize> {
    let marks = vec!["?"; names.len()].join(",");
    let others: i64 = database.query_row(
        &format!("SELECT COUNT(*) FROM alert_deliveries WHERE destination NOT IN ({marks})"),
        rusqlite::params_from_iter(names.iter()),
        |row| row.get(0),
    )?;
    if others == 0 {
        return Ok(0);
    }
    database.execute(
        &format!("DELETE FROM alert_deliveries WHERE destination NOT IN ({marks})"),
        rusqlite::params_from_iter(names.iter()),
    )
}

/// Keeps one sender running for each destination in `alerts.json` until the hub stops, and drops
/// the messages of destinations taken out of it. It acts only when woken: once `alerts.json` has
/// been loaded, and after each change.
pub(crate) async fn run(
    shared: Arc<Shared>,
    config: Arc<RwLock<Config>>,
    network: Arc<dyn Network>,
    mut wake: Wake,
) {
    let mut senders: std::collections::HashMap<String, tokio::task::JoinHandle<()>> =
        std::collections::HashMap::new();
    let mut known: Option<Vec<String>> = None;
    let work = async {
        loop {
            let loaded = *wake.borrow_and_update() > 0;
            let names: Vec<String> = config
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .destinations
                .iter()
                .map(|destination| destination.name.clone())
                .collect();
            if loaded && known.as_ref() != Some(&names) {
                senders.retain(|name, task| {
                    let keep = names.contains(name) && !task.is_finished();
                    if !keep {
                        task.abort();
                    }
                    keep
                });
                for name in &names {
                    senders.entry(name.clone()).or_insert_with(|| {
                        tokio::spawn(sender(
                            shared.clone(),
                            config.clone(),
                            network.clone(),
                            name.clone(),
                            wake.clone(),
                        ))
                    });
                }
                // A destination taken out of alerts.json gets nothing more.
                let writer = shared.clone();
                let list = names.clone();
                let dropped = tokio::task::spawn_blocking(move || {
                    drop_others(&writer.history.database(), &list)
                })
                .await;
                if !matches!(dropped, Ok(Ok(_))) {
                    crate::log_open(
                        crate::LogLevel::Error,
                        "could not drop the alerts of removed destinations",
                    );
                }
                known = Some(names);
            }
            if wake.changed().await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = shared.shutdown.cancelled() => {},
        () = work => {},
    }
    for task in senders.values() {
        task.abort();
    }
}
