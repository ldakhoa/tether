//! Work in a hold's lease channel keeps the hold from going idle.
//!
//! An agent circuit ends after its idle limit (`lease-idle` on the hub, [`crate::agent::IDLE`]
//! unless set) without a request, on the hub and on the Mac. A client busy copying a large file
//! through its channel sends no requests meanwhile, yet is not idle: the bytes of its transfers
//! and of its operations on the device count, an adb service counts while it runs, for as long as
//! an operation may take, and so does opening or closing a port rule. The traffic of a rule's
//! connections does not, or an app that polls its server would hold the device for ever; nor does
//! a channel that is open but silent. The hold's hard limit, expiry, drain and revocation are
//! unchanged.
//!
//! The hub only forwards the channel's bytes and cannot tell one kind from the other, so the Mac
//! says so on the same circuit ([`crate::WsByteStream::reporting`]).

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::Instant;

/// How often the Mac tells the hub, at most, that a hold is active.
pub(crate) const REPORT_INTERVAL: Duration = Duration::from_secs(5);

/// When a hold last did something through its channel.
#[derive(Clone, Debug)]
pub struct Activity(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    start: Instant,
    /// Nanoseconds after `start`, plus one; zero while nothing moved.
    last: AtomicU64,
}

impl Default for Activity {
    fn default() -> Self {
        Self(Arc::new(Inner {
            start: Instant::now(),
            last: AtomicU64::new(0),
        }))
    }
}

impl Activity {
    /// The hold did something now.
    pub fn touch(&self) {
        let since = Instant::now().saturating_duration_since(self.0.start);
        let nanos = u64::try_from(since.as_nanos()).unwrap_or(u64::MAX - 1);
        self.0.last.fetch_max(nanos + 1, Ordering::Relaxed);
    }

    /// When the hold last did something, if it ever did.
    pub fn last(&self) -> Option<Instant> {
        match self.0.last.load(Ordering::Relaxed) {
            0 => None,
            nanos => Some(self.0.start + Duration::from_nanos(nanos - 1)),
        }
    }

    /// Wrap `io` so that every byte read or written through it counts.
    pub fn count<T>(&self, io: T) -> Counted<T> {
        Counted {
            io,
            activity: self.clone(),
        }
    }
}

/// Wait for `work` until `deadline`. A deadline that passes when `activity` saw bytes in the last
/// `limit` moves to `limit` after them. Work that finishes is returned even at its deadline: the
/// caller checks the deadline it gets back, so a request buffered at the boundary does not
/// restart the budget.
pub async fn until<T>(
    deadline: &mut Instant,
    limit: Duration,
    activity: Option<&Activity>,
    work: impl Future<Output = T>,
) -> io::Result<T> {
    tokio::pin!(work);
    loop {
        match tokio::time::timeout_at(*deadline, work.as_mut()).await {
            Ok(value) => {
                if Instant::now() >= *deadline {
                    extend(deadline, limit, activity);
                }
                return Ok(value);
            }
            Err(_) if extend(deadline, limit, activity) => {}
            Err(_) => return Err(io::ErrorKind::TimedOut.into()),
        }
    }
}

fn extend(deadline: &mut Instant, limit: Duration, activity: Option<&Activity>) -> bool {
    let Some(next) = activity.and_then(Activity::last).map(|last| last + limit) else {
        return false;
    };
    if next <= Instant::now() {
        return false;
    }
    *deadline = next;
    true
}

/// A byte stream whose traffic counts as activity.
pub struct Counted<T> {
    io: T,
    activity: Activity,
}

impl<T: AsyncRead + Unpin> AsyncRead for Counted<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut self.io).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.activity.touch();
        }
        result
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Counted<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.io).poll_write(cx, buf);
        if matches!(result, Poll::Ready(Ok(written)) if written > 0) {
            self.activity.touch();
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn bytes_in_the_channel_keep_the_hold_from_going_idle() {
        let limit = Duration::from_secs(300);
        let activity = Activity::default();
        // Bytes keep moving for 20 minutes, then stop.
        let mover = activity.clone();
        tokio::spawn(async move {
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_secs(60)).await;
                mover.touch();
            }
        });
        let started = Instant::now();
        let mut deadline = started + limit;
        let result = until(
            &mut deadline,
            limit,
            Some(&activity),
            std::future::pending::<()>(),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(Instant::now() - started, Duration::from_secs(20 * 60 + 300));
        // Without bytes, the limit is what it always was.
        let silent = Activity::default();
        let started = Instant::now();
        let mut deadline = started + limit;
        let result = until(
            &mut deadline,
            limit,
            Some(&silent),
            std::future::pending::<()>(),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(Instant::now() - started, limit);
    }

    #[tokio::test(start_paused = true)]
    async fn counted_streams_record_activity() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let activity = Activity::default();
        assert!(activity.last().is_none());
        let (a, mut b) = tokio::io::duplex(64);
        let mut counted = activity.count(a);
        tokio::time::sleep(Duration::from_secs(5)).await;
        counted.write_all(b"x").await.unwrap();
        let written = activity.last().unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
        b.write_all(b"y").await.unwrap();
        let mut byte = [0];
        counted.read_exact(&mut byte).await.unwrap();
        assert!(activity.last().unwrap() > written);
    }
}
