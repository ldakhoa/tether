use std::fmt::Write;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{Request, StatusCode, header};
use http_body_util::Full;
use hyper_util::rt::TokioIo;
use ring::hmac;
use rusqlite::{Connection, OptionalExtension, params};
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use serde_json::json;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, lookup_host};
use tokio::time::{sleep, timeout};
use tokio_rustls::TlsConnector;

use crate::fleet::{Shared, now};

#[cfg(test)]
mod tests;

const RETRIES: &[i64] = &[15, 60, 300, 1800, 7200, 21600];
const LIFETIME: i64 = 24 * 60 * 60;
const TIMEOUT: Duration = Duration::from_secs(10);

struct Delivery {
    id: String,
    url: String,
    secret: Option<String>,
    body: Bytes,
    attempts: usize,
}

pub(crate) fn prune(database: &Connection, time: i64) -> rusqlite::Result<()> {
    database.execute(
        "DELETE FROM review_deliveries WHERE occurred_at<=?1 OR attempts>?2",
        params![time - LIFETIME, RETRIES.len() as i64],
    )?;
    Ok(())
}

fn claim(database: &mut Connection, time: i64) -> rusqlite::Result<Option<Delivery>> {
    let transaction = database.transaction()?;
    let delivery = transaction.query_row(
        "SELECT d.delivery,h.url,h.secret,d.attempts,d.occurred_at,d.build_id,d.app_id,d.status
         FROM review_deliveries d JOIN webhooks h ON h.id=d.webhook_id JOIN approved_hooks a ON a.url=h.url
         WHERE h.enabled=1 AND d.next_at<=?1 AND d.occurred_at>?2 AND d.attempts<=?3
         ORDER BY d.next_at,d.id LIMIT 1",
        params![time, time - LIFETIME, RETRIES.len() as i64],
        |row| {
            let id: String = row.get(0)?;
            let body = json!({
                "id": id,
                "event": "build.reviewed",
                "occurred_at": row.get::<_, i64>(4)?,
                "build": {
                    "id": row.get::<_, i64>(5)?,
                    "app_id": row.get::<_, i64>(6)?,
                    "status_label": row.get::<_, String>(7)?,
                },
            });
            Ok(Delivery {
                id,
                url: row.get(1)?,
                secret: row.get(2)?,
                attempts: usize::from(row.get::<_, u16>(3)?),
                body: Bytes::from(body.to_string()),
            })
        },
    ).optional()?;
    if let Some(delivery) = &delivery {
        let delay = RETRIES.get(delivery.attempts).copied().unwrap_or(LIFETIME);
        transaction.execute(
            "UPDATE review_deliveries SET attempts=attempts+1,next_at=?2 WHERE delivery=?1",
            params![delivery.id, time + delay],
        )?;
    }
    transaction.commit()?;
    Ok(delivery)
}

#[derive(PartialEq, Eq)]
enum Outcome {
    Delivered,
    Retry,
    Discard,
}

pub(crate) async fn run(shared: Arc<Shared>, tls: TlsConnector) {
    let work = async {
        loop {
            let reader = shared.clone();
            let claimed =
                tokio::task::spawn_blocking(move || claim(&mut reader.history.database(), now()))
                    .await;
            let delivery = match claimed {
                Ok(Ok(Some(delivery))) => delivery,
                Ok(Ok(None)) => {
                    sleep(Duration::from_secs(1)).await;
                    continue;
                }
                _ => {
                    crate::log("Could not read the review webhook queue.");
                    sleep(Duration::from_secs(30)).await;
                    continue;
                }
            };
            let outcome = timeout(TIMEOUT, post(&tls, &delivery))
                .await
                .ok()
                .flatten()
                .unwrap_or(Outcome::Retry);
            if outcome == Outcome::Retry && delivery.attempts < RETRIES.len() {
                continue;
            }
            if outcome != Outcome::Delivered {
                crate::log("A review webhook could not be delivered; no more retries.");
            }
            let writer = shared.clone();
            let removed = tokio::task::spawn_blocking(move || {
                writer.history.database().execute(
                    "DELETE FROM review_deliveries WHERE delivery=?1",
                    [delivery.id],
                )
            })
            .await;
            if !matches!(removed, Ok(Ok(_))) {
                crate::log("Could not acknowledge a review webhook delivery.");
            }
        }
    };
    tokio::select! {
        () = shared.shutdown.cancelled() => {},
        () = work => {},
    }
}

pub(super) fn connector() -> Result<TlsConnector, rustls::Error> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = rustls_platform_verifier::Verifier::new(provider.clone())?;
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

fn public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => {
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
        IpAddr::V6(ip) => {
            matches!(ip.segments()[0], 0x2000..=0x3fff)
                && !matches!(
                    ip.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..]
                )
        }
    }
}

async fn post(tls: &TlsConnector, delivery: &Delivery) -> Option<Outcome> {
    let (host, path) = super::destination(&delivery.url)?;
    let name = ServerName::try_from(host.to_owned()).ok()?;
    let addresses: Vec<_> = lookup_host((format!("{host}.").as_str(), 443))
        .await
        .ok()?
        .collect();
    if addresses.iter().any(|address| !public(address.ip())) {
        return Some(Outcome::Discard);
    }
    let socket = TcpStream::connect(addresses.as_slice()).await.ok()?;
    let stream = tls.connect(name, socket).await.ok()?;
    exchange(stream, request(delivery, host, path, now()).ok()?).await
}

fn request(
    delivery: &Delivery,
    host: &str,
    path: &str,
    time: i64,
) -> http::Result<Request<Full<Bytes>>> {
    let mut builder = Request::post(path)
        .header(header::HOST, host)
        .header(header::CONTENT_TYPE, "application/json")
        .header("X-Tether-Delivery", &delivery.id)
        .header("X-Tether-Timestamp", time);
    if let Some(secret) = &delivery.secret {
        let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
        let mut signer = hmac::Context::with_key(&key);
        signer.update(format!("{time}.").as_bytes());
        signer.update(&delivery.body);
        let mut signature = String::from("sha256=");
        for byte in signer.sign().as_ref() {
            write!(&mut signature, "{byte:02x}").expect("writing to a string");
        }
        builder = builder.header("X-Tether-Signature", signature);
    }
    builder.body(Full::new(delivery.body.clone()))
}

async fn exchange(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    request: Request<Full<Bytes>>,
) -> Option<Outcome> {
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .ok()?;
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(connection);
    let status = sender.send_request(request).await.ok()?.status();
    Some(if status.is_success() {
        Outcome::Delivered
    } else if status.is_server_error()
        || matches!(
            status,
            StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
        )
    {
        Outcome::Retry
    } else {
        Outcome::Discard
    })
}
