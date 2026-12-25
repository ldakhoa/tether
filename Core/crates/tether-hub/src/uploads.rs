//! Limits on uploads to the hub: how many it receives at once, in all and from each person, and
//! how slowly one may send.

use std::io::{Error, ErrorKind};
use std::time::Duration;

use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use tokio::time::{Instant, timeout};

use crate::library::Actor;
use crate::shares::{Share, Shares};

/// Uploads the hub receives at once. Builds and recordings go to disk as they arrive, but a run's
/// screenshots and video chunks (up to 8 MiB each) are held in memory until complete, so this
/// also bounds that memory.
pub const UPLOADS: usize = 8;
/// Uploads one person may send at once, with all their tokens and browser sessions together.
/// Half of [`UPLOADS`], so that no one holds every upload, and enough for one CI token to run
/// four jobs at once that each send a build, a screenshot or a video chunk.
pub const UPLOADS_EACH: usize = 4;
/// How long an upload waits for its turn when its person, or the hub, is at the limit. Shorter
/// than the 10 seconds the `tether` command gives a screenshot or a video chunk, so that the hub
/// says it is busy before the command gives up, and the command sends it again.
pub const UPLOAD_WAIT: Duration = Duration::from_secs(5);
/// The longest a build, image or recording upload may take. A build of the default 500 MiB limit
/// finishes in this time at about 3.5 Mbit/s.
pub const UPLOAD_TIME: Duration = Duration::from_secs(20 * 60);
/// The least an upload must send, in bytes a second over each [`RATE_WINDOW`], so that a client
/// sending a byte now and then cannot hold a turn for all of [`UPLOAD_TIME`]. About 256 kbit/s, a
/// poor mobile connection.
pub const UPLOAD_RATE: u64 = 32 * 1024;
/// The least any upload must send, in bytes a second over each [`RATE_WINDOW`], or all that is
/// left of it if that is less, however small it is: about 32 kbit/s, slower than any connection
/// that works. Without it, a client could declare a body of a few bytes, send one now and then,
/// and hold a turn for all of [`UPLOAD_TIME`]; with it, a body under one window's worth arrives
/// within a window, and holding a turn longer costs a steady stream of data.
pub const LEAST_RATE: u64 = 4 * 1024;
/// How long the hub averages an upload's rate over. Long enough for a poor mobile or VPN
/// connection to stall and recover.
pub const RATE_WINDOW: Duration = Duration::from_secs(60);

/// The hub's upload turns, and how long it averages an upload's rate over.
pub struct Uploads {
    turns: Shares,
    window: Duration,
}

impl Default for Uploads {
    fn default() -> Self {
        Self::with_window(RATE_WINDOW)
    }
}

impl Uploads {
    /// Upload turns whose rate is averaged over `window` instead of [`RATE_WINDOW`].
    pub fn with_window(window: Duration) -> Self {
        Self {
            turns: Shares::new(UPLOADS_EACH, UPLOADS),
            window,
        }
    }

    /// How long an upload's rate is averaged over.
    pub fn window(&self) -> Duration {
        self.window
    }

    /// Waits up to [`UPLOAD_WAIT`] for a turn for `actor`: first one of its person's turns, then
    /// one of the hub's. `None` means the hub is busy.
    pub async fn turn(&self, actor: &Actor) -> Option<Share> {
        self.turns.take(&actor.id, UPLOAD_WAIT).await
    }

    /// Forgets people with no upload running or waiting.
    pub fn sweep(&self) {
        self.turns.sweep();
    }
}

/// The least an upload of `length` bytes, with `left` of them still to come, must send in the
/// next `window` spent waiting for it: [`UPLOAD_RATE`], or less for a body small enough to
/// finish within [`UPLOAD_TIME`] at a lower steady rate, but never less than [`LEAST_RATE`], and
/// never more than is left. A body sent at a steady rate that fits [`UPLOAD_TIME`], and at
/// [`LEAST_RATE`] or more, is never ended by this floor: it sends `length` × window ÷
/// [`UPLOAD_TIME`] or more in every window, and [`LEAST_RATE`] × window or the rest, and this
/// asks for no more than the larger. For the default limits (a 500 MiB build, a 2 GiB recording)
/// that fit takes 427 KiB/s and 1.7 MiB/s, above [`UPLOAD_RATE`]; a 5 MiB image fits at
/// 4.3 KiB/s, just above [`LEAST_RATE`].
fn least_per_window(length: u64, left: u64, window: Duration) -> u64 {
    let window = window.as_secs().max(1);
    let windows = (UPLOAD_TIME.as_secs() / window).max(1);
    let fits = (UPLOAD_RATE * window).min(length / windows);
    fits.max(LEAST_RATE * window).min(left)
}

/// An upload's body of `length` bytes that fails with [`ErrorKind::TimedOut`] when it sends less
/// than its floor ([`least_per_window`]) in a `window`. Only the time spent waiting for the
/// client counts, not time the hub spends storing what arrived.
pub fn rate_limited<S, E>(
    body: S,
    length: u64,
    window: Duration,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send
where
    S: Stream<Item = Result<Bytes, E>> + Send + Unpin,
    E: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    futures_util::stream::unfold(
        Some((body, Duration::ZERO, 0u64, length)),
        move |state| async move {
            // Time spent waiting in this window, bytes received in it, and bytes left before it.
            let (mut body, mut waited, mut received, mut left) = state?;
            loop {
                let started = Instant::now();
                let next = timeout(window.saturating_sub(waited), body.next()).await;
                waited += started.elapsed();
                if let Ok(Some(Ok(chunk))) = &next {
                    received += chunk.len() as u64;
                }
                if waited >= window {
                    if received < least_per_window(length, left, window) {
                        let slow = Error::new(ErrorKind::TimedOut, "the upload is too slow");
                        return Some((Err(slow), None));
                    }
                    left = left.saturating_sub(received);
                    (waited, received) = (Duration::ZERO, 0);
                }
                match next {
                    Err(_) => continue,
                    Ok(None) => return None,
                    Ok(Some(chunk)) => {
                        let chunk = chunk.map_err(Error::other);
                        return Some((chunk, Some((body, waited, received, left))));
                    }
                }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use futures_util::FutureExt;

    use super::*;
    use crate::accounts::Role;

    fn actor(id: &str, token: Option<&str>) -> Actor {
        Actor {
            id: id.into(),
            token_id: token.map(str::to_owned),
            name: id.into(),
            role: Role::Developer,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_person_and_their_tokens_wait_for_their_own_turns_while_others_go_ahead() {
        let uploads = Uploads::default();
        let person = actor("person-a", None);
        let mut held = Vec::new();
        for _ in 0..UPLOADS_EACH {
            held.push(uploads.turn(&person).now_or_never().flatten().unwrap());
        }
        let mut waiting = Box::pin(uploads.turn(&person));
        assert!((&mut waiting).now_or_never().is_none());
        // The person's tokens draw on the same turns; someone else has turns of their own.
        let started = Instant::now();
        assert!(
            uploads
                .turn(&actor("person-a", Some("token-1")))
                .await
                .is_none()
        );
        assert_eq!(started.elapsed(), UPLOAD_WAIT, "the wait is bounded");
        assert!(uploads.turn(&actor("person-b", None)).await.is_some());

        held.pop();
        assert!(waiting.await.is_some());
    }

    /// One CI token runs four jobs, each sending a build, a screenshot or a video chunk at once.
    #[tokio::test(start_paused = true)]
    async fn one_token_runs_four_uploads_at_once() {
        let uploads = Uploads::default();
        let token = actor("person-a", Some("ci"));
        let held = (0..4)
            .map(|_| uploads.turn(&token).now_or_never().flatten())
            .collect::<Option<Vec<_>>>();
        assert!(
            held.is_some(),
            "a token got fewer than four uploads at once"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_hub_limit_holds_across_people() {
        let uploads = Uploads::default();
        let held = (0..UPLOADS)
            .map(|index| {
                let holder = actor(&format!("person-{}", index / UPLOADS_EACH), None);
                uploads.turn(&holder).now_or_never().flatten().unwrap()
            })
            .collect::<Vec<_>>();
        let started = Instant::now();
        assert!(uploads.turn(&actor("late", None)).await.is_none());
        assert_eq!(started.elapsed(), UPLOAD_WAIT);
        drop(held);
        assert!(uploads.turn(&actor("late", None)).await.is_some());
    }

    fn pieces(
        count: usize,
        size: usize,
        every: Duration,
    ) -> impl Stream<Item = Result<Bytes, Infallible>> + Unpin {
        Box::pin(
            futures_util::stream::iter(0..count).then(move |_| async move {
                tokio::time::sleep(every).await;
                Ok(Bytes::from(vec![0; size]))
            }),
        )
    }

    async fn receive(body: impl Stream<Item = std::io::Result<Bytes>>) -> Option<ErrorKind> {
        let received = body.collect::<Vec<_>>().await;
        received
            .into_iter()
            .find_map(|piece| piece.err().map(|error| error.kind()))
    }

    /// A large upload must keep up the floor; one that sends a little now and then, as an idle
    /// limit would allow, ends within two windows and frees its turn.
    #[tokio::test(start_paused = true)]
    async fn a_trickling_upload_ends_and_a_steady_one_goes_on() {
        let length = 500 * 1024 * 1024;
        let trickle = pieces(10, 1024, RATE_WINDOW / 2);
        assert_eq!(
            receive(rate_limited(trickle, length, RATE_WINDOW)).await,
            Some(ErrorKind::TimedOut)
        );
        let stalled = futures_util::stream::once(async { Ok::<_, Infallible>(Bytes::new()) })
            .chain(futures_util::stream::pending());
        let started = Instant::now();
        assert_eq!(
            receive(rate_limited(Box::pin(stalled), length, RATE_WINDOW)).await,
            Some(ErrorKind::TimedOut)
        );
        assert_eq!(started.elapsed(), RATE_WINDOW);

        // The floor, a little faster than once a second, for three windows.
        let steady = pieces(3 * 60, UPLOAD_RATE as usize, Duration::from_millis(999));
        assert_eq!(
            receive(rate_limited(steady, length, RATE_WINDOW)).await,
            None
        );
    }

    /// Any body that would finish within the upload time limit at a steady rate of at least
    /// [`LEAST_RATE`] is never ended by the floor, and a small one may take up to a window.
    #[tokio::test(start_paused = true)]
    async fn a_body_that_fits_the_time_limit_is_never_too_slow() {
        let seconds = UPLOAD_TIME.as_secs() as usize;
        let least = LEAST_RATE as usize;
        for size in [least, least + 1024, 5 * least] {
            // `size` bytes a little faster than once a second, ending just within the limit.
            let length = (size * seconds) as u64;
            let body = pieces(seconds, size, Duration::from_millis(999));
            assert_eq!(
                receive(rate_limited(body, length, RATE_WINDOW)).await,
                None,
                "{size} B/s"
            );
        }
        // Bodies under a window's worth at the least rate, sent within a window however slowly.
        let window = RATE_WINDOW.as_secs() as usize;
        for size in [1, 100, least, (least * window) / 59] {
            let length = (size * 59) as u64;
            let body = pieces(59, size, Duration::from_millis(999));
            assert_eq!(
                receive(rate_limited(body, length, RATE_WINDOW)).await,
                None,
                "{length} B"
            );
        }
        // A small body sent in one piece after nearly a window.
        let late = pieces(1, 10, RATE_WINDOW - Duration::from_secs(1));
        assert_eq!(receive(rate_limited(late, 10, RATE_WINDOW)).await, None);
    }

    /// A small body cannot hold a turn by sending a byte now and then: whatever its size, an
    /// upload sends [`LEAST_RATE`] or the rest of it in each window, so one of a few bytes arrives
    /// within a window or ends there.
    #[tokio::test(start_paused = true)]
    async fn a_small_body_cannot_trickle() {
        let started = Instant::now();
        let trickle = pieces(20, 1, RATE_WINDOW / 2);
        assert_eq!(
            receive(rate_limited(trickle, 20, RATE_WINDOW)).await,
            Some(ErrorKind::TimedOut)
        );
        assert_eq!(started.elapsed(), RATE_WINDOW);
        // A mebibyte at half the least rate would fit the time limit, but not the least rate.
        let half = pieces(512, LEAST_RATE as usize / 2, Duration::from_millis(999));
        assert_eq!(
            receive(rate_limited(half, 1024 * 1024, RATE_WINDOW)).await,
            Some(ErrorKind::TimedOut)
        );
    }

    /// One person may make any number of tokens; together they must not take every upload turn
    /// from the rest of the team. Turns asked for beyond the person's share wait in line.
    #[tokio::test(start_paused = true)]
    async fn one_person_with_many_tokens_cannot_take_every_upload() {
        let uploads = Uploads::default();
        let holders = (0..UPLOADS / UPLOADS_EACH)
            .map(|token| actor("person-a", Some(&format!("token-{token}"))))
            .collect::<Vec<_>>();
        let mut held = Vec::new();
        let mut waiting = Vec::new();
        for holder in &holders {
            for _ in 0..UPLOADS_EACH {
                let mut turn = Box::pin(uploads.turn(holder));
                match (&mut turn).now_or_never() {
                    Some(turn) => held.push(turn.unwrap()),
                    None => waiting.push(turn),
                }
            }
        }
        assert_eq!(held.len(), UPLOADS_EACH);
        assert!(
            uploads.turn(&actor("person-b", None)).await.is_some(),
            "{} tokens of one person hold every upload turn",
            UPLOADS / UPLOADS_EACH
        );
    }
}
