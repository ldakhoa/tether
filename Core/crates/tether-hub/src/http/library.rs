use std::io::{Read, Write};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use futures_util::{Stream, StreamExt, TryStreamExt};
use http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode, header};
use http_body_util::{BodyExt, Limited, StreamBody};
use hyper::body::{Frame, Incoming};
use multer::{Constraints, Multipart, SizeLimit};
use serde_json::{Value, json};
use tempfile::{NamedTempFile, TempPath};
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;

use tether_hub_link::refusal::Code;

use super::{
    Body, Shared, attachment, bearer, error, header_text, json_response, member, read_json, refuse,
    same_origin, secure,
};
use crate::accounts::{Role, Team};
use crate::library::{self, Actor, Asset, Error, Result, denied, id, invalid, missing, setting};
use crate::runs;

mod import;
mod video;

const MIB: u64 = 1024 * 1024;
const FORM_BYTES: u64 = 64 * 1024;
/// How often a download made with a token checks that the token still works. A session ends its
/// downloads the moment it ends; a token has nothing to cancel, so this bounds how much more of a
/// file a deleted or expired token receives.
const TOKEN_CHECK: Duration = Duration::from_secs(1);

pub(super) fn build_limit() -> u64 {
    setting("TETHER_MAX_BUILD_BYTES", 500 * MIB)
}

/// What the files in an uploaded build may add up to once unpacked.
pub(super) fn unpacked_build_limit(shared: &Shared) -> u64 {
    shared
        .limits()
        .build_unpacked_max
        .unwrap_or_else(build_limit)
}

fn recording_upload_limit() -> u64 {
    setting("TETHER_MAX_RECORDING_BYTES", 2048 * MIB)
}

/// The size at which the page is to save a recording: the `recording-limit` setting, kept a
/// little under what the hub takes of an upload, so that the last frames of a recording that
/// reached it still fit.
pub(super) fn recording_limit(shared: &Shared) -> u64 {
    offered_recording_bytes(shared.limits().recording_limit, recording_upload_limit())
}

fn offered_recording_bytes(limit_mib: u64, upload: u64) -> u64 {
    let room = (upload / 32).min(32 * MIB);
    limit_mib.saturating_mul(MIB).min(upload - room)
}

pub(super) fn authenticate(
    shared: &Shared,
    method: &Method,
    route: &str,
    headers: &HeaderMap,
) -> Result<Actor> {
    Ok(authenticate_with_team(shared, method, route, headers)?.0)
}

// Use the same roster for access control and the review's bylines.
fn authenticate_with_team(
    shared: &Shared,
    method: &Method,
    route: &str,
    headers: &HeaderMap,
) -> Result<(Actor, Team)> {
    let reading = *method == Method::GET;
    let webhooks = route.split('/').next() == Some("webhooks");
    let team;
    let actor = if headers.contains_key(header::AUTHORIZATION) {
        shared.refresh();
        team = shared.fleet().team;
        let token = bearer(headers).ok_or_else(unauthorized)?;
        let (key, token_id) = team.api_key(token, false).ok_or_else(unauthorized)?;
        if headers.contains_key(header::ORIGIN) && !same_origin(shared, headers) {
            return Err(denied());
        }
        let writable = webhooks
            || (*method == Method::POST
                && (matches!(route, "apps" | "builds" | "comments" | "runs")
                    || route.starts_with("runs/")));
        if (!reading || webhooks) && (!writable || team.api_key(token, true).is_none()) {
            return Err(denied());
        }
        team.actor(key).map(|mut actor| {
            actor.token_id = Some(token_id.to_owned());
            actor
        })
    } else {
        if !reading && !same_origin(shared, headers) {
            return Err(denied());
        }
        let user = member(shared, headers).ok_or_else(unauthorized)?;
        team = shared.fleet().team;
        team.actor(&user.key)
    }
    .ok_or_else(unauthorized)?;
    if route == "settings" && (actor.token_id.is_some() || (!reading && actor.role != Role::Admin))
    {
        return Err(denied());
    }
    if (!reading || webhooks)
        && actor.role == Role::Viewer
        && !matches!(route.split('/').next(), Some("comments" | "recordings"))
    {
        return Err(denied());
    }
    Ok((actor, team))
}

fn unauthorized() -> Error {
    Error(
        StatusCode::UNAUTHORIZED,
        "Sign in to use the build library.".into(),
    )
}

/// Resolves when whoever sent `headers` can no longer read the library: their session ended,
/// they were removed, or their token was deleted or expired.
pub(super) type Revoked = Pin<Box<dyn Future<Output = ()> + Send>>;

pub(super) fn revoked(shared: &Arc<Shared>, headers: &HeaderMap) -> Result<Revoked> {
    if headers.contains_key(header::AUTHORIZATION) {
        let hash = crate::secrets::hash(bearer(headers).ok_or_else(unauthorized)?);
        let shared = shared.clone();
        return Ok(Box::pin(async move {
            let mut check = tokio::time::interval(TOKEN_CHECK);
            loop {
                // Read `hub.json` again if it changed, so that a token taken out of it by another
                // process ends its downloads at this check, not at the hub's next reading.
                shared.refresh();
                if !shared.allows_api_key(&hash) {
                    return;
                }
                check.tick().await;
            }
        }));
    }
    let user = member(shared, headers).ok_or_else(unauthorized)?;
    Ok(Box::pin(user.cancel.cancelled_owned()))
}

/// A response body that sends `file` until `revoked` resolves, then fails, so that the
/// connection closes short of the length the response stated and the client cannot take what it
/// has for the whole file.
pub(super) fn until_revoked<S>(file: S, revoked: Revoked) -> Body
where
    S: Stream<Item = std::io::Result<Bytes>> + Send + Unpin + 'static,
{
    let chunks = futures_util::stream::unfold(Some((file, revoked)), |state| async move {
        let (mut file, mut revoked) = state?;
        tokio::select! {
            biased;
            () = &mut revoked => Some((
                Err(std::io::Error::other("the reader lost access to the library")),
                None,
            )),
            chunk = file.next() => chunk.map(|chunk| (chunk, Some((file, revoked)))),
        }
    });
    StreamBody::new(chunks.map_ok(Frame::data)).boxed_unsync()
}

pub(super) async fn handle(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    route: &str,
) -> Response<Body> {
    // Kept for a refusal, to tell a token without the scope from a person without the role.
    let token = bearer(request.headers()).map(str::to_owned);
    match execute(shared.clone(), request, route).await {
        Ok(response) => response,
        Err(Error(StatusCode::FORBIDDEN, message))
            if token.is_some_and(|token| {
                let team = shared.fleet().team;
                team.api_key(&token, false).is_some() && team.api_key(&token, true).is_none()
            }) =>
        {
            refuse(
                &shared,
                StatusCode::FORBIDDEN,
                Code::WrongScope,
                &message,
                None,
            )
        }
        Err(Error(StatusCode::INSUFFICIENT_STORAGE, message)) if message == DISK_RESERVE => refuse(
            &shared,
            StatusCode::INSUFFICIENT_STORAGE,
            Code::DiskReserve,
            &message,
            None,
        ),
        Err(failure) => failed(&shared, &failure),
    }
}

/// The answer to a refused request, with the code its sentence has.
pub(super) fn failed(shared: &Shared, Error(status, message): &Error) -> Response<Body> {
    match crate::unkept::code_of(message) {
        Some(code) => refuse(shared, *status, code, message, None),
        None => error(shared, *status, message),
    }
}

fn unavailable() -> Error {
    Error(
        StatusCode::SERVICE_UNAVAILABLE,
        "The hub is busy. Try again in a moment.".into(),
    )
}

/// How many seconds a request the hub had no turn for is told to wait before it is sent again.
const RETRY_AFTER: u64 = 2;

/// The answer to a request that got no turn: an upload, or the first download of a build, which
/// waits for a turn to read builds. The hub has done nothing with it, so a client may send it
/// again as it is, after `Retry-After`. The hub's own mark tells this answer from the
/// 503 of a reverse proxy, which may have passed the request on; no other answer carries it.
fn busy(shared: &Shared) -> Response<Body> {
    use tether_hub_link::health::{HUB_BUSY, HUB_HEADER};
    let Error(status, message) = unavailable();
    let mut response = refuse(shared, status, Code::HubBusy, &message, Some(RETRY_AFTER));
    let headers = response.headers_mut();
    headers.insert(HUB_HEADER, HeaderValue::from_static(HUB_BUSY));
    response
}

async fn execute(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    route: &str,
) -> Result<Response<Body>> {
    let method = request.method().clone();
    let headers = request.headers().clone();
    let actor = authenticate(&shared, &method, route, &headers)?;
    if route == "settings" {
        return video::settings(shared, request).await;
    }
    if route.starts_with("runs/")
        && let ["runs", run, "flows", number, "video", tail @ ..] =
            route.split('/').collect::<Vec<_>>().as_slice()
    {
        return video::handle(shared, request, actor, run, number, tail).await;
    }
    if method == Method::POST
        && route.starts_with("runs/")
        && let ["runs", run, "flows", number, "screenshot"] =
            route.split('/').collect::<Vec<_>>().as_slice()
    {
        let index = number.parse().map_err(|_| missing())?;
        runs::screenshot_target(&shared.history.database(), &actor, run, index)?;
        return upload_screenshot(shared, request, &actor, (*run).to_owned(), index).await;
    }
    let query = Value::Object(
        form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
            .map(|(key, value)| (key.into_owned(), Value::String(value.into_owned())))
            .collect(),
    );
    let limit = match (method.as_str(), route) {
        ("POST", "builds") => Some(build_limit()),
        ("POST", "comments")
            if header_text(&headers, &header::CONTENT_TYPE)
                .is_some_and(|kind| kind.starts_with("multipart/")) =>
        {
            Some(setting("TETHER_MAX_COMMENT_BYTES", 5 * MIB))
        }
        ("POST", "recordings/upload") => Some(recording_upload_limit()),
        _ => None,
    };
    let folder = library::folder(&shared.history);
    let mut permit = None;
    let input = if let Some(limit) = limit {
        let Some(turn) = shared.uploads.turn(&actor).await else {
            return Ok(busy(&shared));
        };
        permit = Some(turn);
        tokio::time::timeout(
            crate::uploads::UPLOAD_TIME,
            async {
                let keep = shared.limits().min_free_disk;
                let window = shared.uploads.window();
                let mut input = multipart(request, &folder, limit, keep, window).await?;
                if route == "builds" && let Some(url) = input.fields.as_object_mut().and_then(|fields| fields.remove("url")) {
                    if input.upload.is_some() {
                        return Err(invalid("Choose either a build file or a URL."));
                    }
                    // A pending transfer ends on revocation just like a download.
                    let cancel = revoked(&shared, &headers)?;
                    input.upload = Some(tokio::select! {
                        biased;
                        () = cancel => return Err(unauthorized()),
                        result = import::download(url.as_str().unwrap_or_default(), &folder, limit, keep, window) => result?,
                    });
                }
                Ok::<_, Error>(input)
            },
        )
        .await
        .map_err(|_| {
            Error(
                StatusCode::REQUEST_TIMEOUT,
                "The upload took too long.".into(),
            )
        })??
    } else {
        if super::other_type(&request) {
            return Err(Error(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                super::NOT_JSON.into(),
            ));
        }
        let fields = if method == "POST"
            && matches!(
                route.split('/').collect::<Vec<_>>().as_slice(),
                ["runs", _, "flows", _]
            ) {
            super::read_json_limit(request, 4 * MIB as usize).await
        } else if route == "runs" || route.starts_with("runs/") {
            super::read_json_limit(request, MIB as usize).await
        } else {
            read_json(request).await
        }
        .filter(Value::is_object)
        .ok_or_else(|| invalid("Send a JSON object."))?;
        Input {
            fields,
            upload: None,
        }
    };
    if method == Method::GET && route == "runs" {
        return list_runs(&shared, headers, query).await;
    }
    // Files go out only to GET requests; each ends when its reader loses access.
    let revoked = if method == Method::GET {
        Some(revoked(&shared, &headers)?)
    } else {
        None
    };
    let worker = shared.clone();
    let route = route.to_owned();
    let limits = shared.limits();
    let (reply, unhashed) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let prepared = input
            .upload
            .map(|upload| {
                let unpacked = limits.build_unpacked_max.unwrap_or(upload.limit);
                upload.prepare(&route, &folder, unpacked, limits.min_free_disk)
            })
            .transpose()?;
        // Pin the final package, including any repackaging, before publishing
        // it. Hash outside the database transaction and recheck membership.
        let archive_digest = prepared
            .as_ref()
            .filter(|(_, asset)| asset.build.is_some())
            .map(|(file, _)| package_digest(file))
            .transpose()?;
        // A slow upload, package inspection or another writer can outlive a
        // membership. Authorize again immediately before the transaction.
        let mut database = worker.history.database();
        let (actor, team) = authenticate_with_team(&worker, &method, &route, &headers)?;
        // A recording can name the device session it was made in: only its holder's own.
        if method == Method::POST
            && route == "recordings/upload"
            && let Some(session) = query.get("sessionId")
            && !team.member_id_of(&actor.id).is_some_and(|member| {
                worker.member_held(&member, session.as_str().unwrap_or_default())
            })
        {
            return Err(Error(
                StatusCode::FORBIDDEN,
                "You do not hold this device session, and did not in the last hour.".into(),
            ));
        }
        let transaction = database.transaction()?;
        let request = Operation {
            method,
            route,
            query,
            fields: input.fields,
            actor,
            now: crate::fleet::now(),
        };
        let mut reply = request.apply(
            &transaction,
            prepared.as_ref().map(|(_, asset)| asset),
            &team,
        )?;
        let mut saved = None;
        if let Some((file, asset)) = prepared {
            if let Some(ref digest) = archive_digest
                && transaction.execute(
                    "UPDATE builds SET archive_sha256=?1 WHERE file=?2",
                    rusqlite::params![digest, asset.file],
                )? != 1
            {
                return Err(unavailable());
            }
            if let Some(record) = request.fields.get("builder") {
                let (Some(digest), Reply::Json(_, build)) = (archive_digest.as_deref(), &reply)
                else {
                    return Err(invalid(
                        "Use the builder record only with a simulator build.",
                    ));
                };
                super::builders::complete(&transaction, &team, &headers, record, build, digest)?;
            }
            let path = folder.join(asset.file);
            file.persist_noclobber(&path)
                .map_err(|failure| failure.error)?;
            saved = Some(path);
        }
        if let Err(error) = transaction.commit() {
            if let Some(path) = saved {
                let _ = std::fs::remove_file(path);
            }
            return Err(error.into());
        }
        // The first download of a build also works out its checksum, in one of its reader's
        // turns to read builds. The turn is waited for outside this blocking task, below.
        if let Reply::File(asset) = &reply
            && request.route.starts_with("builds/")
            && database.query_row(
                "SELECT package_sha256 IS NULL FROM builds WHERE file=?1",
                [&asset.file],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Ok((reply, Some(request.actor.id)));
        }
        if let Some(run) = request.route.strip_prefix("runs/") {
            if request.method == Method::GET
                && !run.contains('/')
                && let Reply::Json(_, detail) = &mut reply
                && detail["status"] == "running"
            {
                worker.watches.describe(run, detail);
            } else if request.method == Method::POST
                && let Some(id) = run.strip_suffix("/finish")
            {
                worker.watches.finish(id);
            } else if request.method == Method::POST
                && let Some(id) = run.strip_suffix("/device")
                && request.fields.get("watchId").is_some()
                && let Some(token) = bearer(&headers)
                && let Reply::Json(_, response) = &mut reply
            {
                response["watchLinked"] = json!(
                    worker
                        .watches
                        .link_device(
                            &worker.fleet().team,
                            crate::secrets::hash(token),
                            id,
                            &request.fields
                        )
                        .is_some()
                );
            }
        }
        if request.method == Method::DELETE
            || (request.method == Method::POST
                && request.route.starts_with("runs/")
                && request.route.contains("/flows/"))
        {
            library::discard(&database, &folder)?;
        }
        Ok::<_, Error>((reply, None))
    })
    .await
    .map_err(|_| unavailable())??;
    if let (Reply::File(asset), Some(reader)) = (&reply, unhashed) {
        // Waiting here holds no thread of the blocking pool, and an answer of `busy` means the
        // hub has stored nothing and sent nothing for this request.
        let Some(turn) = shared
            .build_reads
            .take(&reader, crate::fleet::BUILD_READ_WAIT)
            .await
        else {
            return Ok(busy(&shared));
        };
        let worker = shared.clone();
        let file = asset.file.clone();
        tokio::task::spawn_blocking(move || {
            let _turn = turn;
            let digest = package_digest(&library::folder(&worker.history).join(&file))?;
            if !library::remember_package(&worker.history.database(), &file, &digest, true)? {
                return Err(invalid("The build file has changed."));
            }
            Ok::<_, Error>(())
        })
        .await
        .map_err(|_| unavailable())??;
    }
    match reply {
        Reply::Build(detail, file) => {
            // Check the selected build after the transaction, without reading its contents.
            let path = library::folder(&shared.history).join(file);
            let available = tokio::fs::symlink_metadata(path)
                .await
                .is_ok_and(|info| info.is_file());
            let mut response = json_response(&shared, StatusCode::OK, detail);
            if !available {
                response
                    .headers_mut()
                    .insert("tether-build-file", HeaderValue::from_static("unavailable"));
            }
            Ok(response)
        }
        Reply::Json(status, value) => Ok(json_response(&shared, status, value)),
        Reply::File(asset) => stream(&shared, asset, revoked.ok_or_else(missing)?).await,
    }
}

/// The list of runs. A filter that few runs match reads the whole history, and the page asks again
/// every few seconds, so this reads beside the connection that bookings and results are written
/// through.
async fn list_runs(
    shared: &Arc<Shared>,
    headers: HeaderMap,
    query: Value,
) -> Result<Response<Body>> {
    let turn = shared.history.turn().await;
    let worker = shared.clone();
    let page = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        let database = worker.history.reader();
        // The wait for the turn can outlive a membership or a token. Authorize again with the
        // connection in hand, so that nothing waits between this and the query.
        authenticate(&worker, &Method::GET, "runs", &headers)?;
        runs::list(&database, &query)
    })
    .await
    .map_err(|_| unavailable())??;
    Ok(json_response(shared, StatusCode::OK, page))
}

enum Reply {
    Build(Value, String),
    Json(StatusCode, Value),
    File(library::Download),
}

struct Operation {
    method: Method,
    route: String,
    query: Value,
    fields: Value,
    actor: Actor,
    now: i64,
}

impl Operation {
    fn apply(
        &self,
        database: &rusqlite::Connection,
        asset: Option<&Asset>,
        team: &Team,
    ) -> Result<Reply> {
        let Self {
            method,
            route,
            query,
            fields,
            actor,
            now,
        } = self;
        let parts = route.split('/').collect::<Vec<_>>();
        // Pictures are for signed-in members, as their own routes are; no token sees one.
        let pictures = match actor.token_id {
            None => team.author_pictures(),
            Some(_) => Default::default(),
        };
        let item = || id(&json!(parts.get(1)));
        let file = || asset.ok_or_else(|| invalid("Choose a file to upload."));
        let mut status = StatusCode::OK;
        let value = match (method.as_str(), parts.as_slice()) {
            ("GET", ["webhooks"]) => crate::webhooks::list(database)?,
            ("POST", ["webhooks"]) => {
                status = StatusCode::CREATED;
                crate::webhooks::save(database, None, fields, *now)?
            }
            ("PATCH", ["webhooks", _]) => {
                crate::webhooks::save(database, Some(item()?), fields, *now)?
            }
            ("DELETE", ["webhooks", _]) => crate::webhooks::remove(database, item()?)?,
            ("GET", ["runs", run]) => crate::runs::detail(database, run)?,
            ("GET", ["runs", run, "flows", index, "screenshot"]) => {
                return Ok(Reply::File(runs::screenshot(database, run, index)?));
            }
            ("POST", ["runs"]) => {
                status = StatusCode::CREATED;
                crate::runs::create(database, actor, fields, *now)?
            }
            ("POST", ["runs", run, path @ ..]) => {
                crate::runs::update(database, actor, run, path, fields, *now)?
            }
            ("GET", ["apps"]) => library::apps(database)?,
            ("POST", ["apps"]) => {
                status = StatusCode::CREATED;
                library::add_app(database, fields, *now)?
            }
            ("PATCH", ["apps", _]) => library::rename(database, item()?, fields)?,
            ("DELETE", ["apps", _]) => library::remove(database, item()?)?,
            ("POST", ["apps", _, "merge"]) => library::rearrange(
                database,
                id(&fields["fromAppId"])?,
                Some(item()?),
                fields,
                *now,
            )?,
            ("POST", ["apps", _, "split"]) => {
                library::rearrange(database, item()?, None, fields, *now)?
            }
            ("GET", ["builds"]) => library::builds(database, query, &team.contributors())?,
            ("GET", ["builds", _]) => {
                let (build, file) =
                    library::build_and_file(database, item()?, &team.contributors())?;
                return Ok(Reply::Build(build, file));
            }
            ("GET", ["builds", _, "preview"]) => {
                library::preview(database, item()?, *now, &team.contributors(), &pictures)?
            }
            ("GET", ["builds", _, "deletion-preview"]) => {
                // Match the signed-in roles allowed to manage a build, even on a read.
                if actor.token_id.is_some() || actor.role == Role::Viewer {
                    return Err(denied());
                }
                library::deletion_preview(database, item()?, &team.contributors())?
            }
            ("POST", ["builds"]) => {
                status = StatusCode::CREATED;
                library::add_build(database, actor, fields, file()?, *now, &team.contributors())?
            }
            ("PATCH", ["builds", _]) => {
                library::edit(database, item()?, fields, *now, &team.contributors())?
            }
            ("DELETE", ["builds", _]) => library::remove_build(database, item()?)?,
            ("POST" | "DELETE", ["builds", _, "schedule-deletion"]) => {
                library::schedule(database, item()?, method == Method::POST, *now)?
            }
            ("GET", ["comments"]) => library::comments(
                database,
                actor,
                id(&query["build_id"])?,
                &team.contributors(),
                &pictures,
            )?,
            ("POST", ["comments"]) => {
                status = StatusCode::CREATED;
                let mut comment = library::add_comment(
                    database,
                    actor,
                    id(&fields["build_id"])?,
                    fields["body"].as_str().unwrap_or(""),
                    asset,
                    *now,
                    &team.contributors(),
                )?;
                library::with_picture(&mut comment, Some(&actor.id), &pictures);
                comment
            }
            ("DELETE", ["comments", _]) => library::remove_comment(database, actor, item()?)?,
            ("GET", ["recordings"]) => library::recordings(
                database,
                query.get("buildId").map(id).transpose()?,
                *now,
                &team.contributors(),
            )?,
            ("POST", ["recordings", "upload"]) => {
                status = StatusCode::CREATED;
                let session = query["sessionId"].as_str();
                library::add_recording(
                    database,
                    actor,
                    id(&query["buildId"])?,
                    session,
                    file()?,
                    *now,
                )?
            }
            ("GET", ["builds", _, "file"] | ["comments", _, "image"] | ["recordings", _]) => {
                return Ok(Reply::File(library::download(
                    database,
                    parts[0],
                    item()?,
                    *now,
                )?));
            }
            _ => return Err(missing()),
        };
        Ok(Reply::Json(status, value))
    }
}

struct Input {
    fields: Value,
    upload: Option<Upload>,
}

struct Upload {
    path: TempPath,
    name: String,
    limit: u64,
}

fn too_large() -> Error {
    Error(
        StatusCode::PAYLOAD_TOO_LARGE,
        "This upload exceeds the hub’s size limit.".into(),
    )
}

impl From<multer::Error> for Error {
    fn from(error: multer::Error) -> Self {
        match error {
            multer::Error::FieldSizeExceeded { .. } | multer::Error::StreamSizeExceeded { .. } => {
                too_large()
            }
            multer::Error::StreamReadFailed(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::TimedOut) =>
            {
                Error(
                    StatusCode::REQUEST_TIMEOUT,
                    "The upload is too slow.".into(),
                )
            }
            _ => invalid("The upload is incomplete or malformed."),
        }
    }
}

/// The sentence of an upload refused for the disk reserve, which also tells its refusal code.
const DISK_RESERVE: &str = "The hub needs more free space for this upload.";

/// Refuses an upload of `bytes` that would leave less than `keep` (the `min-free-disk` setting)
/// free on the disk `folder` is on.
fn check_space(folder: &Path, bytes: u64, keep: u64) -> Result<()> {
    let space = rustix::fs::statvfs(folder).map_err(std::io::Error::from)?;
    if space.f_bavail.saturating_mul(space.f_frsize) < bytes.saturating_add(keep) {
        return Err(Error(StatusCode::INSUFFICIENT_STORAGE, DISK_RESERVE.into()));
    }
    Ok(())
}

fn prepare_screenshot(
    folder: &Path,
    bytes: bytes::Bytes,
    keep: u64,
) -> Result<(NamedTempFile, &'static str)> {
    let Some(mime) = tether_hub_link::agent::screenshot_mime(&bytes) else {
        return Err(Error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Send a PNG or JPEG screenshot.".into(),
        ));
    };
    std::fs::create_dir_all(folder)?;
    check_space(folder, bytes.len() as u64, keep)?;
    let mut file = NamedTempFile::new_in(folder)?;
    file.write_all(&bytes)?;
    Ok((file, mime))
}

async fn upload_screenshot(
    shared: Arc<Shared>,
    request: Request<Incoming>,
    actor: &Actor,
    run: String,
    index: i64,
) -> Result<Response<Body>> {
    let Some(permit) = shared.uploads.turn(actor).await else {
        return Ok(busy(&shared));
    };
    let (parts, body) = request.into_parts();
    let body = tokio::time::timeout(
        Duration::from_secs(30),
        Limited::new(body, 5 * MIB as usize).collect(),
    )
    .await
    .map_err(|_| {
        Error(
            StatusCode::REQUEST_TIMEOUT,
            "The upload took too long.".into(),
        )
    })?
    .map_err(|failure| {
        if failure.is::<http_body_util::LengthLimitError>() {
            too_large()
        } else {
            invalid("Incomplete screenshot.")
        }
    });
    let worker = shared.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let folder = library::folder(&worker.history);
        let keep = worker.limits().min_free_disk;
        let prepared = body.and_then(|body| prepare_screenshot(&folder, body.to_bytes(), keep));
        let actor = authenticate(&worker, &parts.method, "runs", &parts.headers)?;
        let mut database = worker.history.database();
        let transaction = database.transaction()?;
        runs::screenshot_target(&transaction, &actor, &run, index)?;
        let name = crate::secrets::random_secret();
        let path = folder.join(&name);
        let saved = prepared.and_then(|(file, mime)| {
            file.persist_noclobber(&path)
                .map_err(|failure| failure.error)?;
            Ok(mime)
        });
        let mime = match saved {
            Ok(mime) => mime,
            Err(error) => {
                runs::missed_screenshot(&transaction, &run, index, error.0)?;
                transaction.commit()?;
                return Err(error);
            }
        };
        if let Err(error) =
            runs::store_screenshot(&transaction, &run, index, &name, mime, crate::fleet::now())
                .and_then(|()| transaction.commit().map_err(Error::from))
        {
            let _ = std::fs::remove_file(path);
            return Err(error);
        }
        library::discard(&database, &folder)?;
        Ok(())
    })
    .await
    .map_err(|_| unavailable())??;
    Ok(json_response(&shared, StatusCode::OK, json!({"ok":true})))
}

/// Both file uploads and fetched builds use the same byte and free-space limits.
async fn receive(
    chunks: impl Stream<Item = Result<Bytes>>,
    name: String,
    folder: &Path,
    limit: u64,
    keep: u64,
) -> Result<Upload> {
    tokio::pin!(chunks);
    let (file, path) = NamedTempFile::new_in(folder)?.into_parts();
    let mut file = tokio::fs::File::from_std(file);
    let mut bytes = 0;
    let mut checkpoint = 0;
    while let Some(chunk) = chunks.try_next().await? {
        bytes += chunk.len() as u64;
        if bytes > limit {
            return Err(too_large());
        }
        if bytes >= checkpoint {
            check_space(folder, chunk.len() as u64, keep)?;
            checkpoint = bytes + 8 * MIB;
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    if bytes == 0 {
        return Err(invalid("That file is empty."));
    }
    Ok(Upload { path, name, limit })
}

async fn multipart(
    request: Request<Incoming>,
    folder: &Path,
    limit: u64,
    keep: u64,
    window: Duration,
) -> Result<Input> {
    let boundary = multer::parse_boundary(
        header_text(request.headers(), &header::CONTENT_TYPE).unwrap_or(""),
    )?;
    if boundary.len() > 70 {
        return Err(invalid("Invalid upload boundary."));
    }
    let total = limit.saturating_add(FORM_BYTES);
    let length = header_text(request.headers(), &header::CONTENT_LENGTH)
        .and_then(|length| length.parse::<u64>().ok())
        .unwrap_or(0);
    if length > total {
        return Err(too_large());
    }
    tokio::fs::create_dir_all(folder).await?;
    check_space(folder, length, keep)?;
    let constraints = Constraints::new().size_limit(SizeLimit::new().whole_stream(total));
    let mut parts = Multipart::with_constraints(
        crate::uploads::rate_limited(
            request.into_body().into_data_stream(),
            if length > 0 { length } else { total },
            window,
        ),
        boundary,
        constraints,
    );
    let mut fields = json!({});
    let mut remaining = FORM_BYTES as usize;
    let mut upload = None;
    while let Some(mut field) = parts.next_field().await? {
        if field.index() >= 16 {
            return Err(invalid("Too many upload fields."));
        }
        if let Some(name) = field.file_name().map(str::to_owned) {
            if upload.is_some() || name.len() > 512 {
                return Err(invalid("Choose a single file with a shorter name."));
            }
            upload = Some(receive(field.map_err(Error::from), name, folder, limit, keep).await?);
        } else {
            let key = field
                .name()
                .ok_or_else(|| invalid("Missing field name."))?
                .to_owned();
            if key.len() > 64 || fields.get(&key).is_some() {
                return Err(invalid("Invalid or repeated upload field."));
            }
            let mut value = Vec::new();
            while let Some(chunk) = field.chunk().await? {
                remaining = remaining.checked_sub(chunk.len()).ok_or_else(too_large)?;
                value.extend_from_slice(&chunk);
            }
            fields[key] =
                Value::String(String::from_utf8(value).map_err(|_| invalid("Use UTF-8 text."))?);
        }
    }
    Ok(Input { fields, upload })
}

impl Upload {
    /// `unpacked` is what an archive may unpack to, `keep` what the disk must keep free.
    fn prepare(
        self,
        route: &str,
        folder: &Path,
        unpacked: u64,
        keep: u64,
    ) -> Result<(TempPath, Asset)> {
        let mut path = self.path;
        let mut build = None;
        let mime = if route == "builds" {
            check_space(folder, path.metadata()?.len(), keep)?;
            let output = NamedTempFile::new_in(folder)?.into_temp_path();
            build = Some(
                crate::archive::prepare(&path, &self.name, &output, self.limit, unpacked)
                    .map_err(invalid)?,
            );
            path = output;
            "application/octet-stream"
        } else {
            let mut signature = [0; 12];
            std::fs::File::open(&path)?
                .read_exact(&mut signature)
                .map_err(|_| invalid("The file is incomplete."))?;
            match route {
                "comments" if signature.starts_with(b"\x89PNG\r\n\x1a\n") => "image/png",
                "comments" if signature.starts_with(b"\xff\xd8\xff") => "image/jpeg",
                "comments" if signature.starts_with(b"RIFF") && &signature[8..] == b"WEBP" => {
                    "image/webp"
                }
                "comments" => return Err(invalid("Attach a PNG, JPEG or WebP image.")),
                "recordings/upload" if signature.starts_with(b"\x1a\x45\xdf\xa3") => "video/webm",
                "recordings/upload" if &signature[4..8] == b"ftyp" => "video/mp4",
                _ => return Err(invalid("Choose an MP4 or WebM recording.")),
            }
        };
        let bytes = path.metadata()?.len();
        if bytes > self.limit {
            return Err(too_large());
        }
        Ok((
            path,
            Asset {
                file: crate::secrets::random_secret(),
                bytes: i64::try_from(bytes).map_err(|_| too_large())?,
                mime,
                build,
            },
        ))
    }
}

pub(super) fn package_digest(path: &Path) -> std::io::Result<String> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(digest
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

async fn stream(
    shared: &Shared,
    asset: library::Download,
    revoked: Revoked,
) -> Result<Response<Body>> {
    let file = tokio::fs::File::open(library::folder(&shared.history).join(asset.file))
        .await
        .map_err(|_| missing())?;
    let length = file.metadata().await?.len();
    let file = ReaderStream::with_capacity(file, 64 * 1024);
    let mut response = Response::new(until_revoked(file, revoked));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_LENGTH, length.into());
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&asset.mime).map_err(|_| missing())?,
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(super::DOWNLOAD_POLICY),
    );
    if let Some(name) = asset.name {
        headers.insert(header::CONTENT_DISPOSITION, attachment(Some(&name)));
    }
    Ok(secure(shared, response))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::accounts::{self, Action, Client, Reply};
    use crate::fleet::FleetRules;
    use crate::history::History;
    use crate::origin::OriginPolicy;
    use crate::store::StateDir;

    fn hub(folder: &Path) -> Arc<Shared> {
        Arc::new(
            Shared::new(
                StateDir::open(folder).unwrap(),
                History::open(folder, crate::fleet::now()).unwrap(),
                OriginPolicy::new(None),
                HashSet::new(),
                None,
                FleetRules::default(),
            )
            .unwrap(),
        )
    }

    fn change(shared: &Shared, cookie: &str, action: Action) -> Value {
        match accounts::apply(shared, action, Some(cookie), false, Client::Unknown) {
            Ok(Reply::Changed(value)) => value,
            _ => panic!("the change was refused"),
        }
    }

    /// A token that another process takes out of `hub.json`, such as a second hub on the same
    /// folder, ends its downloads at the next token check, a second later at most.
    #[tokio::test(start_paused = true)]
    async fn a_token_removed_from_the_fleet_file_ends_its_downloads_within_a_second() {
        let folder = tempfile::tempdir().unwrap();
        let state = StateDir::open(folder.path()).unwrap();
        let key = accounts::initialize(
            &state,
            "Test Admin",
            "admin@example.com",
            "correct horse battery staple",
        )
        .unwrap();
        let reader = hub(folder.path());
        let cookie = reader.open_session(key.clone(), accounts::LIFETIME, 4);
        let action = Action::Token {
            name: "Downloads".into(),
            days: None,
            host: false,
            write: false,
            devices: false,
            operations: false,
        };
        let token = change(&reader, &cookie, action)["token"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut headers = HeaderMap::new();
        let bearer = HeaderValue::from_str(&format!("Bearer {token}")).unwrap();
        headers.insert(header::AUTHORIZATION, bearer);
        let mut revoked = revoked(&reader, &headers).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(3), &mut revoked)
                .await
                .is_err(),
            "a working token counted as revoked"
        );

        let other = hub(folder.path());
        let cookie = other.open_session(key.clone(), accounts::LIFETIME, 4);
        let id = other.fleet().team.settings(&key).unwrap()["tokens"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        change(&other, &cookie, Action::Revoke { id });

        assert!(
            tokio::time::timeout(TOKEN_CHECK + Duration::from_millis(100), &mut revoked)
                .await
                .is_ok(),
            "a download went on after its token left hub.json"
        );
    }

    /// Sends `GET` for `route` with `token` through the hub's own handler, over a real HTTP/1
    /// connection, and returns the answer and its body.
    async fn get(shared: &Arc<Shared>, route: &str, token: &str) -> (Response<()>, Bytes) {
        get_as(
            shared,
            route,
            header::AUTHORIZATION,
            format!("Bearer {token}"),
        )
        .await
    }

    /// [`get`] for whoever the header `name` identifies: a token, or the cookie of a session.
    async fn get_as(
        shared: &Arc<Shared>,
        route: &str,
        name: header::HeaderName,
        value: String,
    ) -> (Response<()>, Bytes) {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let shared = shared.clone();
        let route = route.to_owned();
        let service = hyper::service::service_fn(move |request| {
            let shared = shared.clone();
            let route = route.clone();
            async move { Ok::<_, std::convert::Infallible>(handle(shared, request, &route).await) }
        });
        tokio::spawn(
            hyper::server::conn::http1::Builder::new()
                .serve_connection(hyper_util::rt::TokioIo::new(server), service),
        );
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(client))
                .await
                .unwrap();
        tokio::spawn(connection);
        let request = Request::get("/")
            .header(header::HOST, "hub.example.com")
            .header(name, value)
            .body(http_body_util::Empty::<Bytes>::new())
            .unwrap();
        let (head, body) = sender.send_request(request).await.unwrap().into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        (Response::from_parts(head, ()), body)
    }

    const STORED_NAME: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";

    fn stored_build(folder: &Path) -> (Arc<Shared>, String, Vec<u8>) {
        let state = StateDir::open(folder).unwrap();
        let key = accounts::initialize(
            &state,
            "Test Admin",
            "admin@example.com",
            "correct horse battery staple",
        )
        .unwrap();
        let shared = hub(folder);
        let cookie = shared.open_session(key, accounts::LIFETIME, 4);
        let action = Action::Token {
            name: "Downloads".into(),
            days: None,
            host: false,
            write: false,
            devices: false,
            operations: false,
        };
        let token = change(&shared, &cookie, action)["token"]
            .as_str()
            .unwrap()
            .to_owned();
        let package = b"a stored build".repeat(1000);
        let library = library::folder(&shared.history);
        std::fs::create_dir_all(&library).unwrap();
        // Stored files are named like the hub's own secrets: 43 URL-safe characters.
        let name = STORED_NAME;
        std::fs::write(library.join(name), &package).unwrap();
        shared
            .history
            .database()
            .execute_batch(&format!(
                "INSERT INTO apps(name, created_at) VALUES ('Lakeside', 0);
                 INSERT INTO builds(app_id, platform, uploader, uploaded_at, file, bytes)
                 VALUES (1, 'android', 'Test Admin', 0, '{name}', {});",
                package.len()
            ))
            .unwrap();
        (shared, token, package)
    }

    #[tokio::test]
    async fn a_review_reports_a_missing_file_without_exposing_its_storage_name() {
        let folder = tempfile::tempdir().unwrap();
        let (shared, token, _) = stored_build(folder.path());
        let library = library::folder(&shared.history);
        let name = STORED_NAME;
        // A review and its comments remain readable when the archive goes missing.
        for available in [true, false] {
            if !available {
                std::fs::remove_file(library.join(name)).unwrap();
            }
            let (answer, body) = get(&shared, "builds/1", &token).await;
            assert_eq!(answer.status(), StatusCode::OK);
            let review: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(
                answer.headers().get("tether-build-file"),
                (!available)
                    .then(|| HeaderValue::from_static("unavailable"))
                    .as_ref()
            );
            assert_eq!(review["id"], 1);
            assert!(!review.to_string().contains(name));
        }
    }

    /// The first download of a build waits for a turn to read builds without holding a thread
    /// of the blocking pool, so other requests go on meanwhile; if no turn comes it gets the
    /// hub's own `busy` answer with nothing done, and the same request works once a turn is free.
    #[test]
    fn a_download_waiting_for_a_turn_holds_no_thread_and_is_answered_busy() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let folder = tempfile::tempdir().unwrap();
            let (shared, token, package) = stored_build(folder.path());
            let digest = || {
                shared
                    .history
                    .database()
                    .query_row("SELECT package_sha256 FROM builds WHERE id=1", [], |row| {
                        row.get::<_, Option<String>>(0)
                    })
                    .unwrap()
            };

            // Two other people hold every turn the hub has to read builds.
            let held = (0..crate::fleet::BUILD_READS_EACH)
                .flat_map(|_| ["someone-1", "someone-2"])
                .map(|person| shared.build_reads.try_take(person).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(held.len(), crate::fleet::BUILD_READS);
            let waiting = tokio::spawn({
                let shared = shared.clone();
                let token = token.clone();
                async move { get(&shared, "builds/1/file", &token).await }
            });
            tokio::time::sleep(Duration::from_millis(300)).await;
            let started = std::time::Instant::now();
            let (listing, _) = get(&shared, "builds", &token).await;
            assert_eq!(listing.status(), StatusCode::OK);
            assert!(
                started.elapsed() < Duration::from_millis(2500),
                "a listing waited {:?} behind a download that waited for a turn",
                started.elapsed()
            );

            let (refused, _) = waiting.await.unwrap();
            assert_eq!(refused.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(refused.headers()[header::RETRY_AFTER], "2");
            assert_eq!(
                refused.headers()[tether_hub_link::health::HUB_HEADER],
                tether_hub_link::health::HUB_BUSY
            );
            assert_eq!(digest(), None, "a busy answer stored a checksum");

            drop(held);
            let (answer, body) = get(&shared, "builds/1/file", &token).await;
            assert_eq!(answer.status(), StatusCode::OK);
            assert_eq!(body, package);
            let expected = ring::digest::digest(&ring::digest::SHA256, &package);
            let expected = expected
                .as_ref()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            assert_eq!(digest(), Some(expected));
        });
    }

    fn add_run(shared: &Shared) {
        (shared.history.database())
            .execute_batch(
                "INSERT INTO flow_runs(id,owner,author,client,reset_requested,created_at,updated_at)
                 VALUES('run-1','qa','QA','test',0,1,1);",
            )
            .unwrap();
    }

    #[tokio::test]
    async fn the_list_of_runs_answers_while_the_main_connection_is_in_use() {
        let folder = tempfile::tempdir().unwrap();
        let (shared, token, _) = stored_build(folder.path());
        add_run(&shared);
        let (locked, in_use) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let writer = std::thread::spawn({
            let shared = shared.clone();
            move || {
                let _database = shared.history.database();
                locked.send(()).unwrap();
                let _ = released.recv();
            }
        });
        in_use.await.unwrap();
        let answer =
            tokio::time::timeout(Duration::from_secs(5), get(&shared, "runs", &token)).await;
        drop(release);
        writer.join().unwrap();
        let (answer, body) = answer.expect("the list waited for the main connection");
        assert_eq!(answer.status(), StatusCode::OK);
        let page: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(page["items"][0]["id"], "run-1");
    }

    /// The clock is paused, so it moves on only once the request has gone as far as it can.
    #[tokio::test(start_paused = true)]
    async fn a_list_of_runs_waiting_for_its_turn_ends_with_the_token_or_member_that_asked() {
        let folder = tempfile::tempdir().unwrap();
        let (shared, token, _) = stored_build(folder.path());
        add_run(&shared);
        let mut team = serde_json::to_value(&shared.fleet().team).unwrap();
        let admin = team["people"][0]["key"].as_str().unwrap().to_owned();
        let id = team["people"][0]["tokens"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        // A second member, who is removed below.
        let mut second = team["people"][0].clone();
        for (field, value) in [
            ("id", "second"),
            ("key", "second-key"),
            ("name", "Bea"),
            ("email", "bea@example.com"),
        ] {
            second[field] = value.into();
        }
        second["tokens"] = json!([]);
        team["people"].as_array_mut().unwrap().push(second);
        shared
            .state
            .update(|fleet| {
                fleet.team = serde_json::from_value(team).unwrap();
                Ok::<_, accounts::Error>(())
            })
            .unwrap();
        shared.refresh();
        let admin = shared.open_session(admin, accounts::LIFETIME, 4);
        let member = shared.open_session("second-key".into(), accounts::LIFETIME, 4);
        let cookie = format!("{}={member}", shared.policy.cookie_name());
        for (name, value, removal) in [
            (
                header::AUTHORIZATION,
                format!("Bearer {token}"),
                Action::Revoke { id },
            ),
            (
                header::COOKIE,
                cookie,
                Action::Remove {
                    id: "second".into(),
                },
            ),
        ] {
            let (answer, _) = get_as(&shared, "runs", name.clone(), value.clone()).await;
            assert_eq!(answer.status(), StatusCode::OK);
            let held = shared.history.turn().await;
            let waiting = tokio::spawn({
                let shared = shared.clone();
                async move { get_as(&shared, "runs", name, value).await }
            });
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(!waiting.is_finished(), "the list did not wait for its turn");
            change(&shared, &admin, removal);
            drop(held);
            let (answer, body) = waiting.await.unwrap();
            assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
            assert!(!String::from_utf8_lossy(&body).contains("run-1"));
        }
    }
}
