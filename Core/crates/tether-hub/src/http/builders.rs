//! Short, authenticated calls for a personal Mac. The database serializes
//! pickup, cancellation and completion, including the upload transaction.
use std::sync::Arc;

use http::{Request, Response, StatusCode, header};
use hyper::body::Incoming;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use tether_hub_link::builder::{
    self, Access, Action, Availability, BUILD_SECONDS, Failure, Job, QUEUE_SECONDS, State, Upload,
};

use super::{Body, Shared, bearer, error, json_response, not_json, read_typed_json};
use crate::accounts::Team;
use crate::library::{Error, Result, denied, invalid, missing};
use crate::secrets;

const STALE: i64 = 90;
const KEEP: i64 = 86_400;

fn conflict() -> Error {
    Error(
        StatusCode::CONFLICT,
        "The request ID is in use or the request has already ended.".into(),
    )
}

pub(super) async fn handle(shared: Arc<Shared>, request: Request<Incoming>) -> Response<Body> {
    let headers = request.headers();
    let Some(token) = bearer(headers) else {
        return error(&shared, StatusCode::UNAUTHORIZED, "Use a Fleet API token.");
    };
    if headers.contains_key(header::ORIGIN) || headers.contains_key(header::COOKIE) {
        return error(
            &shared,
            StatusCode::FORBIDDEN,
            "Use a token without a browser session.",
        );
    }
    let hash = secrets::hash(token);
    shared.refresh();
    if !shared.allows_api_key(&hash) {
        return error(
            &shared,
            StatusCode::UNAUTHORIZED,
            "Use a current Fleet API token.",
        );
    }
    if let Some(refusal) = not_json(&shared, &request) {
        return refusal;
    }
    let Some(action) = read_typed_json::<Action>(request, 4096).await else {
        return error(
            &shared,
            StatusCode::BAD_REQUEST,
            "Check the build request fields.",
        );
    };
    if let Err(reason) = action.validate() {
        return error(&shared, StatusCode::BAD_REQUEST, reason);
    }
    let worker = shared.clone();
    let result = tokio::task::spawn_blocking(move || execute(&worker, action, &hash)).await;
    match result {
        Ok(Ok(reply)) => json_response(&shared, StatusCode::OK, reply),
        Ok(Err(Error(status, message))) => error(&shared, status, &message),
        Err(_) => error(
            &shared,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not answer the build request.",
        ),
    }
}

fn execute(shared: &Shared, action: Action, hash: &str) -> Result<Value> {
    let mut db = shared.history.database();
    shared.refresh();
    let team = &shared.fleet().team;
    let (key, id) = team.api_key_hash(hash, false).ok_or_else(denied)?;
    if matches!(
        action,
        Action::Check { .. }
            | Action::Request { .. }
            | Action::Status { .. }
            | Action::Cancel { .. }
    ) {
        if team.device_key(hash).is_none() {
            return Err(denied());
        }
    } else if !team.owns_builder(key, id) {
        return Err(denied());
    }
    let tx = db.transaction()?;
    let queue = Queue::new(&tx, team, key, id, crate::fleet::now())?;
    let reply = match action {
        Action::Check { project, commit } => json!(queue.access(project, commit)?),
        action => json!({"job":queue.apply(action)?}),
    };
    tx.commit()?;
    Ok(reply)
}

struct Queue<'a> {
    db: &'a Connection,
    team: &'a Team,
    key: &'a str,
    token: &'a str,
    owner: String,
    now: i64,
}

struct Record {
    agent: String,
    claim: Option<String>,
    job: Job,
}

impl<'a> Queue<'a> {
    fn new(
        db: &'a Connection,
        team: &'a Team,
        key: &'a str,
        token: &'a str,
        now: i64,
    ) -> Result<Self> {
        let owner = team.actor(key).ok_or_else(denied)?.id;
        Ok(Self {
            db,
            team,
            key,
            token,
            owner,
            now,
        })
    }

    fn get(&self, id: &str) -> Result<Option<Record>> {
        let row = self
            .db
            .query_row(
                "SELECT agent, project, revision, claim, outcome, deadline, heartbeat
             FROM build_requests WHERE id=?1 AND owner=?2 AND created>?3",
                params![id, self.owner, self.now - KEEP],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, Option<i64>>(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((agent, project, commit, claim, outcome, deadline, heartbeat)) = row else {
            return Ok(None);
        };
        let (_, builder) = builder::project_parts(&project).ok_or_else(missing)?;
        let state = if let Some(saved) = outcome {
            serde_json::from_str(&saved).map_err(|_| missing())?
        } else if !self.team.owns_builder(self.key, builder)
            || self.team.own_device_token(self.key, &agent).is_none()
        {
            State::failed(Failure::Revoked)
        } else if self.now >= deadline || heartbeat.is_some_and(|at| self.now - at >= STALE) {
            State::failed(if claim.is_some() {
                Failure::Timeout
            } else {
                Failure::Offline
            })
        } else if claim.is_some() {
            State::Building
        } else {
            State::Queued
        };
        Ok(Some(Record {
            agent,
            claim,
            job: Job {
                id: id.into(),
                project,
                commit,
                state,
            },
        }))
    }

    fn save(&self, job: &mut Job, state: State) -> Result<()> {
        if !job.state.pending() {
            return if job.state == state {
                Ok(())
            } else {
                Err(conflict())
            };
        }
        self.db.execute(
            "UPDATE build_requests SET outcome=?1 WHERE id=?2 AND outcome IS NULL",
            params![json!(state).to_string(), job.id],
        )?;
        job.state = state;
        Ok(())
    }

    fn claimed(&self, id: &str, claim: &str) -> Result<Job> {
        self.get(id)?
            .filter(|r| {
                r.claim.as_deref() == Some(claim)
                    && builder::project_parts(&r.job.project)
                        .is_some_and(|(_, worker)| worker == self.token)
            })
            .map(|r| r.job)
            .ok_or_else(missing)
    }

    fn access(&self, project: String, commit: Option<String>) -> Result<Access> {
        let (_, worker) = builder::project_parts(&project).ok_or_else(denied)?;
        if !self.team.owns_builder(self.key, worker) {
            return Err(denied());
        }
        let busy: bool = self.db.query_row(
            "SELECT EXISTS (SELECT 1 FROM build_requests WHERE owner=?1 AND project=?2 AND agent=?3
                AND outcome IS NULL AND deadline>?4 AND heartbeat>?5)",
            params![self.owner, project, self.token, self.now, self.now - STALE],
            |row| row.get(0),
        )?;
        let poll: Option<(Option<String>, bool)> = self
            .db
            .query_row(
                "SELECT revision,busy FROM builder_polls WHERE project=?1 AND agent=?2 AND seen>?3",
                params![project, self.token, self.now - 15],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let availability = match poll {
            _ if busy => Availability::Busy,
            None => Availability::NotSeen,
            Some((Some(approved), _)) if commit.is_some_and(|sha| sha != approved) => {
                Availability::OtherRevision
            }
            Some((_, true)) => Availability::Busy,
            Some(_) => Availability::Ready,
        };
        Ok(Access {
            agent_id: self.token.into(),
            project,
            availability,
        })
    }

    fn poll(&self, project: &str, agent: &str, commit: Option<&str>, busy: bool) -> Result<()> {
        self.db
            .execute("DELETE FROM builder_polls WHERE seen<=?1", [self.now - 15])?;
        self.db.execute(
            "INSERT OR REPLACE INTO builder_polls (project,agent,revision,busy,seen)
             SELECT ?1,?2,?3,?4,?5 WHERE (SELECT COUNT(*) FROM builder_polls)<4096
             OR EXISTS (SELECT 1 FROM builder_polls WHERE project=?1 AND agent=?2)",
            params![project, agent, commit, busy, self.now],
        )?;
        Ok(())
    }

    fn apply(&self, action: Action) -> Result<Option<Job>> {
        let now = self.now;
        let job = match action {
            Action::Check { .. } => unreachable!("handled before queue operations"),
            Action::Request {
                id,
                project,
                commit,
            } => {
                if let Some(row) = self.get(&id)? {
                    if row.agent == self.token
                        && row.job.project == project
                        && row.job.commit == commit
                    {
                        return Ok(Some(row.job));
                    }
                    return Err(conflict());
                }
                let (_, worker) = builder::project_parts(&project).ok_or_else(denied)?;
                if !self.team.owns_builder(self.key, worker) {
                    return Err(denied());
                }
                self.db
                    .execute("DELETE FROM build_requests WHERE created<=?1", [now - KEEP])?;
                let (total, mine, pending): (i64, i64, i64) = self.db.query_row(
                    "SELECT COUNT(*), COUNT(*) FILTER (WHERE owner=?1),
                     COUNT(*) FILTER (WHERE owner=?1 AND agent=?2 AND outcome IS NULL AND deadline>?3 AND (heartbeat IS NULL OR heartbeat>?4))
                     FROM build_requests", params![self.owner, self.token, now, now-STALE],
                    |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?)))?;
                if total >= 8192 || mine >= 512 || pending >= 8 {
                    return Err(Error(StatusCode::TOO_MANY_REQUESTS, "Too many recent build requests. Check active requests before starting another.".into()));
                }
                if self.db.execute(
                    "INSERT OR IGNORE INTO build_requests (id,owner,agent,project,revision,created,deadline)
                     VALUES (?1,?2,?3,?4,?5,?6,?7)",
                     params![id,self.owner,self.token,project,commit,now,now+QUEUE_SECONDS as i64])? != 1 {
                    return Err(conflict());
                }
                Job {
                    id,
                    project,
                    commit,
                    state: State::Queued,
                }
            }
            Action::Status {
                ref id,
                ref project,
            }
            | Action::Cancel {
                ref id,
                ref project,
            } => {
                let mut job = self
                    .get(id)?
                    .filter(|r| {
                        r.agent == self.token
                            && project.as_ref().is_none_or(|p| p == &r.job.project)
                    })
                    .ok_or_else(missing)?
                    .job;
                if matches!(action, Action::Cancel { .. }) {
                    self.save(&mut job, State::failed(Failure::Cancelled))?;
                }
                job
            }
            Action::Next {
                project,
                agent,
                claim,
                commit,
                busy,
                recover,
            } => {
                let address = format!("{project}@{}", self.token);
                if self.team.own_device_token(self.key, &agent).is_none() {
                    return Err(denied());
                }
                if busy {
                    self.poll(&address, &agent, commit.as_deref(), true)?;
                    return Ok(None);
                }
                // A lost pickup reply may be recovered with this exact claim,
                // never with a new one or after the original job ended.
                if let Some(id) = self
                    .db
                    .query_row(
                        "SELECT id FROM build_requests WHERE owner=?1 AND project=?2 AND claim=?3",
                        params![self.owner, address, claim],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?
                {
                    let row = self.get(&id)?.ok_or_else(conflict)?;
                    if row.agent != agent
                        || row.job.state != State::Building
                        || commit.as_ref().is_some_and(|sha| sha != &row.job.commit)
                    {
                        return Err(conflict());
                    }
                    return Ok(Some(row.job));
                }
                if recover {
                    return Ok(None);
                }
                let next = self
                    .db
                    .query_row(
                        "SELECT id FROM build_requests WHERE owner=?1 AND project=?2 AND agent=?3
                     AND outcome IS NULL AND deadline>?4 AND claim IS NULL
                     AND (?6 IS NULL OR revision=?6)
                     AND NOT EXISTS (SELECT 1 FROM build_requests WHERE owner=?1 AND project=?2
                        AND outcome IS NULL AND deadline>?4 AND heartbeat>?5)
                     ORDER BY created,rowid LIMIT 1",
                        params![self.owner, address, agent, now, now - STALE, commit],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?;
                let Some(id) = next else {
                    self.poll(&address, &agent, commit.as_deref(), false)?;
                    return Ok(None);
                };
                self.db.execute(
                    "DELETE FROM builder_polls WHERE project=?1 AND agent=?2",
                    params![address, agent],
                )?;
                self.db.execute(
                    "UPDATE build_requests SET claim=?1,heartbeat=?2,deadline=?3 WHERE id=?4",
                    params![claim, now, now + BUILD_SECONDS as i64, id],
                )?;
                self.claimed(&id, &claim)?
            }
            Action::Pulse { id, claim } => {
                let job = self.claimed(&id, &claim)?;
                if job.state == State::Building {
                    self.db.execute(
                        "UPDATE build_requests SET heartbeat=?1 WHERE id=?2",
                        params![now, id],
                    )?;
                }
                job
            }
            Action::Fail {
                id,
                claim,
                reason,
                errors,
            } => {
                let mut job = self.claimed(&id, &claim)?;
                self.save(&mut job, State::Failed { reason, errors })?;
                job
            }
        };
        Ok(Some(job))
    }
}

/// Called inside the library upload transaction, after the archive has been
/// inspected and hashed. An invalid or cancelled request rolls the upload back.
/// An existing library ID or mutable label can never complete a request.
pub(super) fn complete(
    db: &Connection,
    team: &Team,
    headers: &http::HeaderMap,
    raw: &Value,
    build: &Value,
    sha256: &str,
) -> Result<()> {
    let (key, writer) = bearer(headers)
        .and_then(|auth| team.api_key(auth, true))
        .ok_or_else(denied)?;
    if headers.contains_key(header::ORIGIN)
        || headers.contains_key(header::COOKIE)
        || !team.owns_builder(key, writer)
    {
        return Err(denied());
    }
    let upload: Upload = raw
        .as_str()
        .and_then(|s| serde_json::from_str(s).ok())
        .filter(Upload::valid)
        .ok_or_else(|| invalid("Invalid build request record."))?;
    let queue = Queue::new(db, team, key, writer, crate::fleet::now())?;
    let mut job = queue.claimed(&upload.id, &upload.claim)?;
    if job.state != State::Building {
        return Err(conflict());
    }
    if job.commit != upload.commit
        || build["version_label"] != job.commit
        || build["platform"] != "ios"
        || build["target"] != "simulator"
        || !build["status_label"].is_null()
    {
        return Err(invalid(
            "Upload a new iOS simulator build for the requested revision.",
        ));
    }
    let ready = State::Ready {
        build: build["id"].as_i64().ok_or_else(missing)?,
        bundle: build["bundle_id"].as_str().ok_or_else(missing)?.into(),
        sha256: sha256.into(),
        scheme: upload.scheme,
        xcode: upload.xcode,
    };
    queue.save(&mut job, ready)?;
    if !job.valid() {
        return Err(invalid("Invalid simulator build record."));
    }
    Ok(())
}
