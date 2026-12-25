use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, header};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use hyper::body::Incoming;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::time::timeout;
use tokio_util::io::ReaderStream;

use super::{Revoked, authenticate, busy, multipart, revoked, unavailable, until_revoked};
use crate::http::{
    Body, DOWNLOAD_POLICY, Shared, attachment, full, header_text, json_response, secure,
};
use crate::library::{self, Actor, Error, Result, invalid, missing};
use crate::runs::video::{self, Chunk, Disk, Download, Target};

const META_LIMIT: usize = 16 * 1024;

pub(super) async fn settings(
    shared: Arc<Shared>,
    request: Request<Incoming>,
) -> Result<Response<Body>> {
    let method = request.method().clone();
    let headers = request.headers().clone();
    let folder = library::folder(&shared.history);
    let fields = match method {
        Method::GET => None,
        Method::PATCH
            if header_text(&headers, &header::CONTENT_TYPE)
                .is_some_and(|value| value.starts_with("multipart/")) =>
        {
            let keep = shared.limits().min_free_disk;
            let input = timeout(
                Duration::from_secs(10),
                multipart(request, &folder, 0, keep, shared.uploads.window()),
            )
            .await
            .map_err(|_| invalid("Incomplete settings form."))??;
            Some(input.fields)
        }
        Method::PATCH if crate::http::other_type(&request) => {
            return Err(Error(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                crate::http::NOT_JSON.into(),
            ));
        }
        Method::PATCH => Some(
            crate::http::read_json(request)
                .await
                .ok_or_else(|| invalid("Send a settings object."))?,
        ),
        _ => return Err(missing()),
    };
    let worker = shared.clone();
    let value = tokio::task::spawn_blocking(move || -> Result<Value> {
        authenticate(&worker, &method, "settings", &headers)?;
        if let Some(fields) = fields {
            let mut database = worker.history.database();
            let transaction = database.transaction()?;
            let reply = video::configure(&transaction, &fields, crate::fleet::now())?;
            transaction.commit()?;
            library::discard(&database, &folder)?;
            Ok(reply)
        } else {
            let disk = Disk::inspect(worker.history.path())?.keeping(worker.limits().min_free_disk);
            let mut reply = video::settings(&worker.history.database(), disk)?;
            reply["team_name"] = json!(worker.fleet().team.workspace());
            Ok(reply)
        }
    })
    .await
    .map_err(|_| unavailable())??;
    Ok(json_response(&shared, StatusCode::OK, value))
}

fn decimal(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn number(value: &str) -> Option<i64> {
    i64::try_from(decimal(value)?).ok()
}

enum Write {
    Open,
    Finish,
    Chunk {
        seq: i64,
        start_ms: i64,
        keyframe: bool,
    },
}

impl Write {
    fn parse(path: &[&str], headers: &HeaderMap) -> Result<Self> {
        match path {
            ["open"] => Ok(Self::Open),
            ["end"] => Ok(Self::Finish),
            ["chunks", index] => {
                let seq = number(index)
                    .filter(|seq| *seq <= video::MAX_SEQ)
                    .ok_or_else(|| invalid("Invalid video sequence number."))?;
                let start_ms = header_text(headers, &HeaderName::from_static("x-start-ms"))
                    .and_then(number)
                    .ok_or_else(|| invalid("Provide one non-negative X-Start-Ms header."))?;
                let keyframe =
                    header_text(headers, &HeaderName::from_static("x-keyframe")) == Some("1");
                Ok(Self::Chunk {
                    seq,
                    start_ms,
                    keyframe,
                })
            }
            _ => Err(missing()),
        }
    }
}

pub(super) async fn handle(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    actor: Actor,
    run: &str,
    number_text: &str,
    tail: &[&str],
) -> Result<Response<Body>> {
    let target = Target {
        run: run.into(),
        index: number(number_text).ok_or_else(missing)?,
    };
    let worker = shared.clone();
    let folder = library::folder(&worker.history);
    if request.method() == Method::GET {
        return match tail {
            ["index"] => {
                let index = tokio::task::spawn_blocking(move || {
                    target.index(&worker.history.database(), crate::fleet::now())
                })
                .await
                .map_err(|_| unavailable())??;
                Ok(json_response(&shared, StatusCode::OK, index))
            }
            [] => {
                let video = tokio::task::spawn_blocking(move || {
                    target.download(&worker.history.database(), &folder, crate::fleet::now())
                })
                .await
                .map_err(|_| unavailable())??;
                let revoked = revoked(&shared, request.headers())?;
                stream(&shared, request.headers(), video, revoked).await
            }
            _ => Err(missing()),
        };
    }
    if request.method() != Method::POST {
        return Err(missing());
    }
    // Asked again before anything is written: the upload may outlast the start of a hold.
    let step: Vec<String> = ["flows", number_text, "video"]
        .iter()
        .chain(tail)
        .map(|part| (*part).to_owned())
        .collect();
    let run = run.to_owned();
    let kept = move |database: &rusqlite::Connection| {
        let step: Vec<&str> = step.iter().map(String::as_str).collect();
        crate::unkept::check_run(database, &run, &step, &Value::Null)
    };
    {
        let database = shared.history.database();
        target.authorize(&database, &actor, crate::fleet::now())?;
        kept(&database)?;
    }
    let (parts, body) = request.into_parts();
    let write = Write::parse(tail, &parts.headers)?;
    let chunk = matches!(write, Write::Chunk { .. });
    let limit = if chunk { video::MAX_CHUNK } else { META_LIMIT };
    let Some(permit) = shared.uploads.turn(&actor).await else {
        return Ok(busy(&shared));
    };
    let body = timeout(Duration::from_secs(30), Limited::new(body, limit).collect())
        .await
        .map_err(|_| {
            Error(
                StatusCode::REQUEST_TIMEOUT,
                "Video upload timed out.".into(),
            )
        })?;
    let data = match body {
        Ok(body) => body.to_bytes(),
        Err(error) if error.is::<LengthLimitError>() => {
            let message = if chunk {
                json!({"reason":"chunk-too-large","error":"Video chunks are limited to 8 MiB."})
            } else {
                json!({"error":"Video metadata is limited to 16 KiB."})
            };
            return Ok(json_response(
                &shared,
                StatusCode::PAYLOAD_TOO_LARGE,
                message,
            ));
        }
        Err(_) => return Err(invalid("Incomplete video upload.")),
    };
    let (status, value) = tokio::task::spawn_blocking(move || -> Result<_> {
        let _permit = permit;
        let actor = authenticate(&worker, &parts.method, "runs", &parts.headers)?;
        let mut database = worker.history.database();
        let now = crate::fleet::now();
        kept(&database)?;
        if let Write::Chunk {
            seq,
            start_ms,
            keyframe,
        } = write
        {
            let chunk = Chunk {
                seq,
                start_ms,
                keyframe,
                data: &data,
            };
            return target.append(&mut database, &actor, &folder, chunk, now, || {
                Disk::inspect(worker.history.path())
                    .map(|disk| disk.keeping(worker.limits().min_free_disk))
            });
        }
        let fields = serde_json::from_slice::<Value>(&data)
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| invalid("Send a video metadata object."))?;
        let transaction = database.transaction()?;
        let response = if matches!(write, Write::Open) {
            target.open(&transaction, &actor, &fields, now)?
        } else {
            (
                StatusCode::OK,
                target.finish(&transaction, &actor, &fields, now)?,
            )
        };
        transaction.commit()?;
        Ok(response)
    })
    .await
    .map_err(|_| unavailable())??;
    Ok(json_response(&shared, status, value))
}

fn range(headers: &HeaderMap, size: u64) -> Option<(u64, u64)> {
    let value = header_text(headers, &header::RANGE)?;
    let (unit, value) = value.split_once('=')?;
    if size == 0 || !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (start, end) = value.split_once('-')?;
    if start.is_empty() {
        let length = decimal(end)?.min(size);
        return (length > 0).then_some((size - length, length));
    }
    let start = decimal(start)?;
    let end = if end.is_empty() {
        size - 1
    } else {
        decimal(end)?.min(size - 1)
    };
    if start > end {
        return None;
    }
    Some((start, end - start + 1))
}

async fn stream(
    shared: &Shared,
    headers: &HeaderMap,
    video: Download,
    revoked: Revoked,
) -> Result<Response<Body>> {
    let size = video.length;
    let partial = headers.contains_key(header::RANGE);
    let (start, length) = if partial {
        let Some(bounds) = range(headers, size) else {
            let mut response = Response::new(full(Bytes::new()));
            *response.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
            response.headers_mut().insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{size}")).unwrap(),
            );
            return Ok(secure(shared, response));
        };
        bounds
    } else {
        (0, size)
    };
    let body = if let Some(file) = video.file {
        let mut file = tokio::fs::File::from_std(file);
        if start > 0 {
            file.seek(std::io::SeekFrom::Start(start)).await?;
        }
        until_revoked(
            ReaderStream::with_capacity(file.take(length), 64 * 1024),
            revoked,
        )
    } else {
        full(Bytes::new())
    };
    let mut response = Response::new(body);
    if partial {
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
        response.headers_mut().insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{}/{size}", start + length - 1)).unwrap(),
        );
    }
    let headers = response.headers_mut();
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(
        header::CONTENT_DISPOSITION,
        attachment(Some("flow-video.bin")),
    );
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(DOWNLOAD_POLICY),
    );
    headers.insert(header::CONTENT_LENGTH, length.into());
    if let Some(etag) = video.etag {
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, max-age=3600"),
        );
        headers.insert(header::ETAG, HeaderValue::from_str(&etag).unwrap());
    }
    Ok(secure(shared, response))
}
