//! `save_baseline`: the holder of a disposable device asks to keep it as a version other tokens
//! of its pool can book.
//!
//! The hub decides who may ask and that nothing of its own is on the device. The Mac decides the
//! name and does the work, which goes on after the hold: its pool reports the end with the id the
//! hub gave the save ([`crate::saves`]), and the booking's receipt says it in `baseline`.

use tether_hub_link::agent::{
    self, MAX_REPLY, MAX_REQUEST, NOTHING_KEPT, Reply, SAVE_LAUNCH_DEFAULTS, receive, send,
};
use tether_hub_link::protocol::HostEvent;

use super::*;

const NAME_ONLY: &str = "baseline_save_refused: Name the new version as name@number, such as shop@1, and nothing else. Nothing was saved, and the hold goes on.";
const NO_BOOKING: &str = "baseline_save_refused: Only whoever booked a device can save it, not somebody it was handed to, and not a hold without a booking. Nothing was saved, and the hold goes on.";
const NOT_RECORDED: &str = "baseline_save_refused: The hub could not record the save. Nothing was saved, and the hold goes on.";
/// How long the Mac may take to say that the hold is over, once the save began.
const RELEASE_ANSWER: Duration = Duration::from_secs(8);

impl Bookings {
    /// Check the result after processing the batch, before an event id can be recorded.
    pub(crate) fn journal_reports(&self, mut events: Vec<HostEvent>) -> Vec<HostEvent> {
        events.retain(|event| self.saves.agrees(event));
        events
    }
}

/// Asks the Mac to save the held device. `Ok` with its answer when the save began: the hold is
/// over then. `Err` with a refusal: nothing was saved, and the hold goes on. An error leaves the
/// outcome open, and the receipt says `saving` until the pool reports the end.
pub(in crate::http::devices) async fn save(
    shared: &Arc<Shared>,
    booking: Option<&Measurements>,
    lease: &crate::fleet::AgentLease<'_>,
    defaults_sent: bool,
    mut request: agent::Request,
    host: &mut Circuit,
) -> io::Result<Result<Reply, Reply>> {
    let refused = |sentence: &str| {
        Ok(Err(Reply::Failed {
            message: sentence.into(),
        }))
    };
    let name = (request.arguments.get("name").and_then(Value::as_str)).map(str::to_owned);
    // The client gives the name alone. The hub adds its own id.
    let Some(name) = name.filter(|_| request.arguments.len() == 1 && request.operation().is_some())
    else {
        return refused(NAME_ONLY);
    };
    if lease.keep_nothing {
        return refused(NOTHING_KEPT);
    }
    let Some(booking) = booking.filter(|booking| booking.guest.is_none()) else {
        return refused(NO_BOOKING);
    };
    if let Err(sentence) = lease.saves_baselines() {
        return refused(sentence);
    }
    if defaults_sent {
        return refused(SAVE_LAUNCH_DEFAULTS);
    }
    let Some(id) = begin(shared, &booking.key, name).await else {
        return refused(NOT_RECORDED);
    };
    request.arguments.insert("save".into(), json!(id));
    let limit = request.host_reply_limit(START_SECONDS);
    agent::with_deadline(
        Duration::from_secs(5),
        send(&mut *host, &request, MAX_REQUEST),
    )
    .await??;
    let answer: Reply = agent::with_deadline(limit, receive(&mut *host, MAX_REPLY)).await??;
    match answer {
        Reply::Done { .. } => {}
        Reply::Failed { .. } => {
            undo(shared, &booking.key, id).await;
            return Ok(Err(answer));
        }
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }
    // The Mac ends the hold by itself. Without its word the device counts as not yet released.
    if lease.begin_release()
        && let Ok(Ok(Reply::Released)) =
            agent::with_deadline(RELEASE_ANSWER, receive(&mut *host, MAX_REQUEST)).await
    {
        lease.confirm_release();
    }
    Ok(Ok(answer))
}

/// Writes the save down, so that its end finds the booking however this request ends.
async fn begin(shared: &Arc<Shared>, key: &Key, name: String) -> Option<String> {
    let (hub, request) = (shared.clone(), request_hash(key));
    let id = tokio::task::spawn_blocking(move || {
        (hub.bookings.saves).begin(&hub.history, &request, &name, now())
    })
    .await
    .ok()?
    .ok()?;
    set(shared, key, Some(id.clone()));
    Some(id)
}

/// The Mac refused: the booking never asked.
async fn undo(shared: &Arc<Shared>, key: &Key, id: String) {
    set(shared, key, None);
    let hub = shared.clone();
    // If deletion fails, a restart can find this row beside a later save.
    // Saves::shown_of uses the pool's answer to identify the save that began.
    let _ =
        tokio::task::spawn_blocking(move || hub.bookings.saves.refused(&hub.history, &id)).await;
}

fn set(shared: &Shared, key: &Key, save: Option<String>) {
    let mut entries = (shared.bookings.live.lock()).unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = entries.get_mut(key) {
        entry.saving = save;
    }
}

/// An answer may be acknowledged only once the receipt survives a hub restart.
/// A report without new answers needs no database turn or blocking task.
pub(crate) async fn saves_ended(shared: &Arc<Shared>, events: &[HostEvent]) -> bool {
    let at = now();
    let answers: Vec<_> = events
        .iter()
        .filter_map(|event| shared.bookings.saves.answer(event, at))
        .collect();
    if answers.is_empty() {
        return true;
    }
    let hub = shared.clone();
    match tokio::task::spawn_blocking(move || hub.bookings.saves.write(&hub.history, answers)).await
    {
        Ok(Ok(())) => true,
        Ok(Err(_)) | Err(_) => {
            crate::log_error("Could not store how the save of a device ended.");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::FleetRules;
    use crate::history::History;
    use crate::origin::OriginPolicy;
    use crate::saves::Saves;
    use crate::store::StateDir;
    use tether_hub_link::baseline::save::reason;
    use tether_hub_link::protocol::{HostEventKind, More};

    fn hub() -> (tempfile::TempDir, Arc<Shared>) {
        let folder = tempfile::tempdir().unwrap();
        let shared = Shared::new(
            StateDir::open(folder.path()).unwrap(),
            History::open(folder.path(), now()).unwrap(),
            OriginPolicy::new(None),
            Default::default(),
            None,
            FleetRules::default(),
        )
        .unwrap();
        (folder, Arc::new(shared))
    }

    fn answer(id: &str, version: &str, reason: &str) -> HostEvent {
        HostEvent {
            reason: Some(reason.to_owned()),
            more: Some(Box::new(More {
                baseline: Some(version.to_owned()),
                save: Some(id.to_owned()),
                digest: (reason == "saved").then(|| "ab".repeat(32)),
                ..More::default()
            })),
            ..HostEvent::new(HostEventKind::BaselineSaveEnded, now())
        }
    }

    #[tokio::test]
    async fn save_receipts_wait_for_storage_and_retry_the_whole_report() {
        let (_folder, hub) = hub();
        let db = &hub.history;
        let saves = &hub.bookings.saves;
        let first = saves.begin(db, "first", "shop@1", now()).unwrap();
        let second = saves.begin(db, "second", "shop@2", now()).unwrap();
        let batch = [
            answer(&first, "shop@1", "saved"),
            answer(&second, "shop@2", reason::NO_ROOM),
        ];
        let fail = "CREATE TEMP TRIGGER refuse_end BEFORE UPDATE ON baseline_saves
                    WHEN OLD.request='second' BEGIN SELECT RAISE(ABORT, 'write failed'); END;";
        db.database().execute_batch(fail).unwrap();
        assert!(!saves_ended(&hub, &batch).await);
        let reloaded = Saves::load(&db.database(), now()).unwrap();
        for id in [&first, &second] {
            assert_eq!(saves.shown(id, now()).unwrap()["state"], "saving");
            assert_eq!(reloaded.shown(id, now()), saves.shown(id, now()));
        }
        db.database()
            .execute_batch("DROP TRIGGER refuse_end")
            .unwrap();
        // A statement can complete without writing a row. That must not
        // confirm an outstanding answer or allow the first write to commit.
        db.database()
            .execute_batch(
                "CREATE TEMP TRIGGER ignore_end BEFORE UPDATE ON baseline_saves
             WHEN OLD.request='second' BEGIN SELECT RAISE(IGNORE); END;",
            )
            .unwrap();
        assert!(!saves_ended(&hub, &batch).await);
        let after_ignore = Saves::load(&db.database(), now()).unwrap();
        for id in [&first, &second] {
            assert_eq!(saves.shown(id, now()).unwrap()["state"], "saving");
            assert_eq!(after_ignore.shown(id, now()), saves.shown(id, now()));
        }
        db.database()
            .execute_batch("DROP TRIGGER ignore_end")
            .unwrap();

        assert!(saves_ended(&hub, &batch).await);
        assert_eq!(
            saves.shown(&first, now()).unwrap()["digest"],
            "ab".repeat(32)
        );
        assert_eq!(
            saves.shown(&second, now()).unwrap()["reason"],
            reason::NO_ROOM
        );

        // Even a contradictory late answer needs no further write.
        db.database().execute_batch(fail).unwrap();
        assert!(saves_ended(&hub, &batch).await);
        assert!(saves_ended(&hub, &[answer(&second, "shop@2", "saved")]).await);
        let reloaded = Saves::load(&db.database(), now()).unwrap();
        for id in [&first, &second] {
            assert_eq!(saves.shown(id, now()), reloaded.shown(id, now()));
        }
        assert_eq!(reloaded.shown(&second, now()).unwrap()["state"], "failed");
    }

    #[tokio::test]
    async fn save_receipts_ignore_refused_expired_and_malformed_reports() {
        let (_folder, hub) = hub();
        let db = &hub.history;
        let saves = &hub.bookings.saves;
        let refused = saves.begin(db, "r", "shop@1", now()).unwrap();
        saves.refused(db, &refused).unwrap();
        let open = saves.begin(db, "one", "shop@1", now()).unwrap();
        let old = saves.begin(db, "old", "shop@2", now() - 86_401).unwrap();
        let mut malformed = answer(&open, "shop@1", "saved");
        malformed.more.as_mut().unwrap().digest = None;
        db.database().execute_batch("PRAGMA query_only=ON").unwrap();
        let ignored = [
            answer("unknown", "shop@1", "saved"),
            answer(&refused, "shop@1", "saved"),
            answer(&old, "shop@2", "saved"),
            answer(&open, "shop@2", "saved"),
            malformed,
        ];
        assert!(saves_ended(&hub, &ignored).await);
        assert_eq!(saves.shown(&refused, now()), None);
        assert_eq!(saves.shown(&open, now()).unwrap()["state"], "saving");
        db.database()
            .execute_batch("PRAGMA query_only=OFF")
            .unwrap();
        assert!(saves_ended(&hub, &[answer(&open, "shop@1", "saved")]).await);
        assert_eq!(saves.shown(&open, now()).unwrap()["state"], "saved");
    }

    #[tokio::test]
    async fn save_receipts_keep_one_durable_outcome_for_concurrent_reports() {
        let (_folder, hub) = hub();
        let db = &hub.history;
        let saves = &hub.bookings.saves;
        let id = saves.begin(db, "one", "shop@1", now()).unwrap();
        let saved = [answer(&id, "shop@1", "saved")];
        let failed = [answer(&id, "shop@1", reason::NO_ROOM)];
        let (a, b) = tokio::join!(saves_ended(&hub, &saved), saves_ended(&hub, &failed));
        assert!(a && b);
        let found = saves.shown(&id, now()).unwrap();
        assert!(found["state"] == "failed" || found["state"] == "saved");
        assert!(saves_ended(&hub, &failed).await);
        assert!(saves_ended(&hub, &saved).await);
        assert_eq!(saves.shown(&id, now()).unwrap(), found);
        let reloaded = Saves::load(&db.database(), now()).unwrap();
        assert_eq!(reloaded.shown(&id, now()).unwrap(), found);
    }
}
