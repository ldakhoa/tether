//! What stops this worker from outside: Control-C, SIGTERM, a closed terminal and the end of the
//! program that started it. SIGUSR1 only asks for a device nobody has taken yet.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rustix::process::{Pid, getppid};
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::watch;

#[derive(Clone)]
pub struct Stops {
    stopped: watch::Receiver<bool>,
    releases: Arc<AtomicUsize>,
}

/// The other end, for whoever decides that the worker stops.
pub struct Stopper {
    stopped: watch::Sender<bool>,
    releases: Arc<AtomicUsize>,
}

impl Stopper {
    pub fn new() -> (Self, Stops) {
        let releases = Arc::new(AtomicUsize::new(0));
        let (sender, stopped) = watch::channel(false);
        let stops = Stops {
            stopped,
            releases: releases.clone(),
        };
        (
            Self {
                stopped: sender,
                releases,
            },
            stops,
        )
    }

    pub fn stop(&self) {
        self.stopped.send_replace(true);
    }

    pub fn ask_for_release(&self) {
        self.releases.fetch_add(1, Ordering::SeqCst);
    }
}

impl Stops {
    pub fn requested(&self) -> bool {
        *self.stopped.borrow()
    }

    /// Returns once the worker has to stop, at once when it had to already.
    pub async fn wait(&mut self) {
        if self.stopped.wait_for(|stopped| *stopped).await.is_err() {
            // Nobody can ask any more.
            std::future::pending::<()>().await;
        }
    }

    /// How many times a supervisor has asked for the device so far.
    pub fn releases(&self) -> usize {
        self.releases.load(Ordering::SeqCst)
    }
}

/// Whether whoever started this process had it ignore `number`, as `nohup` does with SIGHUP.
fn ignored(number: libc::c_int) -> bool {
    let mut now = std::mem::MaybeUninit::<libc::sigaction>::zeroed();
    // SAFETY: with no new action the call only writes the present one into `now`, for which all
    // zeroes is a valid value too.
    unsafe {
        libc::sigaction(number, std::ptr::null(), now.as_mut_ptr()) == 0
            && now.assume_init().sa_sigaction == libc::SIG_IGN
    }
}

async fn next(signal: &mut Option<Signal>) {
    match signal {
        Some(signal) => {
            signal.recv().await;
        }
        None => std::future::pending().await,
    }
}

/// Listens from now on. With `parent`, the worker also stops once that process, which started it,
/// is gone.
pub fn listen(parent: Option<i32>) -> Result<Stops, String> {
    let take = |kind| signal(kind).map_err(|_| "Cannot listen for signals.".to_string());
    let mut interrupt = take(SignalKind::interrupt())?;
    let mut terminate = take(SignalKind::terminate())?;
    let mut release = take(SignalKind::user_defined1())?;
    let mut hangup = if ignored(libc::SIGHUP) {
        None
    } else {
        Some(take(SignalKind::hangup())?)
    };
    let (stopper, stops) = Stopper::new();
    let orphaned = move || parent.is_some_and(|parent| Pid::as_raw(getppid()) != parent);
    tokio::spawn(async move {
        let mut second = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _ = interrupt.recv() => stopper.stop(),
                _ = terminate.recv() => stopper.stop(),
                () = next(&mut hangup) => stopper.stop(),
                _ = release.recv() => stopper.ask_for_release(),
                _ = second.tick() => if orphaned() { stopper.stop() },
            }
        }
    });
    Ok(stops)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_stop_is_seen_by_whoever_asks_later_and_a_release_is_counted() {
        let (stopper, stops) = Stopper::new();
        assert!(!stops.requested());
        stopper.ask_for_release();
        stopper.ask_for_release();
        assert_eq!(stops.releases(), 2);
        assert!(!stops.requested());
        stopper.stop();
        stops.clone().wait().await;
        drop(stopper);
        stops.clone().wait().await;
        assert!(stops.requested());
    }

    #[tokio::test(start_paused = true)]
    async fn a_worker_whose_starter_is_gone_stops() {
        // Not the parent of this process.
        let mut stops = listen(Some(i32::MAX)).unwrap();
        stops.wait().await;
        let stops = listen(Some(Pid::as_raw(getppid()))).unwrap();
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert!(!stops.requested());
    }
}
