//! Only the Mac can supply the build recipe and choose which agent may ask
//! for it. Holding the compiler slot never requires a device connection.
use super::*;
use std::sync::mpsc;
use tether_fleet_client::http_client::HttpClient;
use tether_fleet_client::library;
use tether_hub_link::builder::{Action, Job, State, Upload};
use tether_hub_link::refusal::Code;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[cfg(test)]
mod tests;

use super::super::{ask, transient};

struct Work<'a> {
    client: &'a HttpClient,
    job: Job,
    claim: String,
    settings: &'a Settings,
    share_errors: bool,
}

impl Work<'_> {
    fn pulse(&self) -> Result<Job, Problem> {
        let reply = ask(
            self.client,
            &Action::Pulse {
                id: self.job.id.clone(),
                claim: self.claim.clone(),
            },
        )?;
        if reply.commit != self.job.commit || reply.project != self.job.project {
            return Err("The hub changed the build request. Stopping.".into());
        }
        Ok(reply)
    }

    /// The hub permits 90 s between pulses. Reserve time for the usual
    /// 15 s interval and a last in-flight request before the lease expires.
    fn confirmed(&self, interrupted: impl Fn() -> bool) -> Result<State, Failure> {
        let until = Instant::now() + Duration::from_secs(55);
        loop {
            if interrupted() {
                return Err(Failure::Cancelled);
            }
            match self.pulse() {
                Ok(reply) => return Ok(reply.state),
                Err(error) if transient(&error) && Instant::now() < until => {
                    for _ in 0..10 {
                        if interrupted() {
                            return Err(Failure::Cancelled);
                        }
                        thread::sleep(Duration::from_millis(200));
                    }
                }
                Err(error) => {
                    eprintln!("Could not confirm request {}. {error}", self.job.id);
                    return Err(if matches!(error.status, Some(401 | 403)) {
                        Failure::Revoked
                    } else {
                        Failure::Timeout
                    });
                }
            }
        }
    }

    fn allowed(&self, stop: &Cancel) -> Result<(), Failure> {
        match self.confirmed(|| stop.is_set())? {
            State::Building => Ok(()),
            State::Failed { reason, .. } => Err(reason),
            _ => Err(Failure::Cancelled),
        }
    }

    fn perform(
        &self,
        stop: &Cancel,
        upload_stop: &CancellationToken,
        errors: &mut Vec<String>,
    ) -> Result<i64, Failure> {
        let temp = folder().map_err(|_| Failure::Capacity)?;
        self.allowed(stop)?;
        let product = compile(
            self.settings,
            temp.path(),
            &self.job.commit,
            stop,
            errors,
            // Keep the remaining 11 minutes for streaming and confirmation.
            Duration::from_secs(builder::BUILD_SECONDS - 11 * 60),
            || self.allowed(stop),
        )?
        .ok_or(Failure::Package)?;
        let proof = Upload {
            id: self.job.id.clone(),
            claim: self.claim.clone(),
            commit: self.job.commit.clone(),
            xcode: product.xcode,
            scheme: product.scheme,
        };
        self.upload(&proof, &product.archive, stop, upload_stop)
    }

    fn upload(
        &self,
        proof: &Upload,
        archive: &Path,
        stop: &Cancel,
        upload_stop: &CancellationToken,
    ) -> Result<i64, Failure> {
        let record = json!(proof).to_string();
        let mut retries = 0;
        let sent = loop {
            self.allowed(stop)?;
            let result = library::upload_cancellable(
                self.client,
                archive,
                &[("label", &self.job.commit), ("builder", &record)],
                upload_stop,
            );
            if let Err(error) = &result {
                if retries < 3
                    && error.status == Some(503)
                    && error.is(Code::HubBusy)
                    && let Some(seconds) = error.refusal.retry_after
                {
                    retries += 1;
                    pause(stop, seconds.min(10));
                    continue;
                }
                eprintln!("Upload for request {}. {error}", self.job.id);
            }
            break result;
        };
        // A committed upload and the job are one transaction. Always inspect
        // that job after an ambiguous reply, even if the operator interrupted.
        let confirmed = if stop.is_set() {
            self.pulse().map_err(|_| Failure::Upload)?.state
        } else {
            self.confirmed(|| stop.is_set())?
        };
        match confirmed {
            State::Ready {
                build,
                scheme,
                xcode,
                bundle,
                ..
            } if scheme == proof.scheme
                && xcode == proof.xcode
                && sent.as_ref().map_or(true, |item| {
                    item["id"] == build
                        && item["bundle_id"] == bundle
                        && item["target"] == "simulator"
                }) =>
            {
                Ok(build)
            }
            State::Failed { reason, .. } => Err(reason),
            _ => Err(Failure::Upload),
        }
    }

    fn run(&self, shutdown: &Cancel) -> Result<i32, Problem> {
        let stop = Cancel::default();
        let mut errors = vec![];
        let outcome = thread::scope(|scope| {
            let (done, wait) = mpsc::channel::<()>();
            let cancel = stop.clone();
            let uploads = CancellationToken::new();
            let upload_stop = uploads.clone();
            let monitor = scope.spawn(move || {
                let mut next = Instant::now() + Duration::from_secs(15);
                while let Err(mpsc::RecvTimeoutError::Timeout) =
                    wait.recv_timeout(Duration::from_millis(200))
                {
                    let reason = if shutdown.is_set() {
                        Failure::Cancelled
                    } else if Instant::now() < next {
                        continue;
                    } else {
                        let state = self.confirmed(|| {
                            shutdown.is_set()
                                || matches!(wait.try_recv(), Err(mpsc::TryRecvError::Disconnected))
                        });
                        if matches!(wait.try_recv(), Err(mpsc::TryRecvError::Disconnected)) {
                            return None;
                        }
                        match state {
                            Ok(State::Building) => {
                                next = Instant::now() + Duration::from_secs(15);
                                continue;
                            }
                            Ok(State::Ready { .. }) => return None,
                            Ok(State::Failed { reason, .. }) | Err(reason) => reason,
                            Ok(State::Queued) => Failure::Timeout,
                        }
                    };
                    cancel.set();
                    upload_stop.cancel();
                    return Some(reason);
                }
                None
            });
            let result = self.perform(&stop, &uploads, &mut errors);
            drop(done);
            let stopped = monitor.join().expect("builder heartbeat");
            match (result, stopped) {
                (Err(_), Some(reason)) => Err(reason),
                (result, _) => result,
            }
        });
        match outcome {
            Ok(id) => {
                eprintln!("Uploaded simulator build {id} for {}.", self.job.commit);
                Ok(exit::OK)
            }
            Err(reason) => {
                eprintln!("{}", failure(reason, &errors));
                if !self.share_errors || reason != Failure::Compile {
                    errors.clear();
                } else {
                    errors.retain(|line| compiler_error(line));
                }
                let fail = Action::Fail {
                    id: self.job.id.clone(),
                    claim: self.claim.clone(),
                    reason,
                    errors,
                };
                // A cancelled request or a completed upload may have won
                // the race. A replay must never change a terminal result.
                let mut attempts = 0;
                loop {
                    match ask(self.client, &fail) {
                        Ok(_) => break,
                        Err(e) if transient(&e) && attempts < 2 && !shutdown.is_set() => {
                            attempts += 1;
                            pause(shutdown, 2);
                        }
                        Err(e) if e.status == Some(409) => {
                            if let State::Ready { build, .. } = self.pulse()?.state {
                                eprintln!("The hub confirmed build {build}.");
                                return Ok(exit::OK);
                            }
                            break;
                        }
                        Err(e) => return Err(e),
                    }
                }
                Ok(if reason == Failure::Compile {
                    exit::FAILED
                } else {
                    exit::USAGE
                })
            }
        }
    }
}

pub(in crate::builder) fn serve(
    name: &str,
    parsed: &Parsed,
    connect: impl FnOnce() -> Result<HttpClient, Problem>,
) -> Result<i32, Problem> {
    if !builder::valid_name(name) {
        return Err(
            "Use a project name of up to 48 letters, digits, dots, dashes or underscores.".into(),
        );
    }
    let agent = parsed
        .value("allow-agent")
        .filter(|id| builder::token_id(id))
        .ok_or("Choose one agent with --allow-agent and the public ID from builder check.")?;
    let revision = match (parsed.value("commit"), parsed.has("trust-branch")) {
        (Some(_), false) => Some(approved(parsed)?),
        (None, true) => None,
        _ => {
            let message = "Approve one revision with --commit SHA. Use --trust-branch only \
                           on a dedicated account where every writer is trusted.";
            return Err(message.into());
        }
    };
    let settings = Settings::read(parsed)?;
    if !cfg!(target_os = "macos") {
        return Err("Run builder serve on the Mac with Xcode.".into());
    }
    let client = connect()?;
    let address = format!("{name}@{}", library::builder_identity(&client, true)?);
    let shutdown = crate::component::cancel_on_signals();
    eprintln!("Project address: {address}");
    eprintln!(
        "Accepting {} from {} for agent {agent}. Press Control-C to stop.",
        revision.unwrap_or("future tips"),
        settings.branch
    );
    let deadline = Instant::now() + Duration::from_secs(builder::QUEUE_SECONDS);
    let mut claim = Uuid::new_v4().simple().to_string();
    let mut delay = 2;
    let mut uncertain = false;
    while !shutdown.is_set() {
        let expired = revision.is_some() && Instant::now() >= deadline;
        if expired && !uncertain {
            return Err("No matching request arrived in ten minutes.".into());
        }
        let turn = wait_for_slot(
            shutdown,
            if uncertain {
                Duration::from_secs(11)
            } else {
                Duration::from_millis(300)
            },
        )?;
        if expired && turn.is_none() {
            return Err("Could not recover the final pickup before the deadline. Check the agent's original request.".into());
        }
        if shutdown.is_set() {
            break;
        }
        let next = Action::Next {
            project: name.into(),
            agent: agent.into(),
            claim: claim.clone(),
            commit: revision.map(str::to_owned),
            busy: turn.is_none(),
            recover: uncertain && turn.is_some(),
        };
        let result = library::builder(&client, &next);
        match result {
            Ok(Some(job)) => {
                if turn.is_none() || job.project != address {
                    return Err("A different Mac was selected. No build started.".into());
                }
                if revision.is_some_and(|approved| approved != job.commit) {
                    ask(
                        &client,
                        &Action::Fail {
                            id: job.id,
                            claim: claim.clone(),
                            reason: Failure::Revision,
                            errors: vec![],
                        },
                    )?;
                    return Err(Failure::Revision.message().into());
                }
                eprintln!("Building {} for request {}.", job.commit, job.id);
                let work = Work {
                    client: &client,
                    job,
                    claim: claim.clone(),
                    settings: &settings,
                    share_errors: parsed.has("share-errors"),
                };
                let result = work.run(shutdown);
                if revision.is_some() {
                    return result;
                }
                if let Err(e) = result {
                    eprintln!("Could not confirm the build result. {e}");
                }
            }
            Err(e) if e.status == Some(409) => {
                if revision.is_some() {
                    return Err(e.with_message(
                        "The previous pickup already ended. Check the agent's original request \
                         before approving another.",
                    ));
                }
                eprintln!("The previous pickup has ended. Waiting for the next request.");
            }
            Err(e) if transient(&e) && !expired => {
                uncertain |= turn.is_some();
                drop(turn);
                eprintln!("Cannot poll the hub. Trying the same claim in {delay} seconds. {e}");
                pause(shutdown, delay);
                delay = (delay * 2).min(30);
                continue;
            }
            Err(e) => return Err(e),
            Ok(None) => {}
        }
        if turn.is_some() {
            uncertain = false;
            claim = Uuid::new_v4().simple().to_string();
        }
        drop(turn);
        delay = 2;
        pause(shutdown, delay);
    }
    Ok(exit::OK)
}
