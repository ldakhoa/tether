//! The end of a lease, as every request to its device sees it.
//!
//! A session and the clients it hands out (adb, gRPC, console) share one gate. Each request
//! runs through it; once the lease ends no new request passes, the host waits a bounded time for
//! those under way, and then cuts the ones that are left, before it stops the emulator. The gate
//! also knows the emulator's process: when that ends by itself, nothing passes either. A session
//! can therefore never reach another emulator, even one that has the same ports and serial.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::{Notify, watch};

use crate::HostError;
use crate::process::ProcessIdentity;

#[derive(Debug)]
pub struct Gate {
    ended: AtomicBool,
    calls: AtomicUsize,
    idle: Notify,
    /// The lease is over: a stream stops at once, a request may still finish.
    over: watch::Sender<bool>,
    cut: watch::Sender<bool>,
    /// The emulator the requests are meant for.
    owner: Option<ProcessIdentity>,
}

/// One request under way; dropping it lets the gate know.
#[derive(Debug)]
struct Pass(Arc<Gate>);

impl Drop for Pass {
    fn drop(&mut self) {
        if self.0.calls.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.idle.notify_waiters();
        }
    }
}

impl Gate {
    /// A gate for the emulator that runs as `owner`; `None` asks for no process.
    pub fn new(owner: Option<ProcessIdentity>) -> Arc<Self> {
        Arc::new(Self {
            ended: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
            idle: Notify::new(),
            over: watch::Sender::new(false),
            cut: watch::Sender::new(false),
            owner,
        })
    }

    fn enter(self: &Arc<Self>) -> Result<Pass, HostError> {
        // Counted before the check, so `end` followed by `drained` never misses a request that
        // passed the check. Both sides write one flag and read the other, hence `SeqCst`.
        self.calls.fetch_add(1, Ordering::SeqCst);
        let pass = Pass(self.clone());
        if self.ended.load(Ordering::SeqCst) {
            return Err(HostError::Ended);
        }
        if self.owner.as_ref().is_some_and(|owner| !owner.is_alive()) {
            return Err(HostError::Gone);
        }
        Ok(pass)
    }

    /// Runs one request, unless the lease has ended or the emulator is gone. A request still
    /// running when the gate is cut stops there and gives [`HostError::Ended`].
    pub async fn run<T>(
        self: &Arc<Self>,
        work: impl Future<Output = Result<T, HostError>>,
    ) -> Result<T, HostError> {
        let _pass = self.enter()?;
        let mut cut = self.cut.subscribe();
        tokio::select! {
            biased;
            _ = cut.wait_for(|cut| *cut) => Err(HostError::Ended),
            result = work => result,
        }
    }

    /// Runs work that never ends by itself, such as a stream of pictures. It stops as soon as the
    /// lease ends, so that a release does not wait for it.
    pub async fn stream<T>(
        self: &Arc<Self>,
        work: impl Future<Output = Result<T, HostError>>,
    ) -> Result<T, HostError> {
        let mut over = self.over.subscribe();
        let _pass = self.enter()?;
        tokio::select! {
            biased;
            _ = over.wait_for(|over| *over) => Err(HostError::Ended),
            result = work => result,
        }
    }

    pub fn is_ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    /// Lets nothing through any more.
    pub fn end(&self) {
        self.ended.store(true, Ordering::SeqCst);
        self.over.send_replace(true);
    }

    /// Ends the lease for requests under way too: each stops where it waits.
    pub fn cut(&self) {
        self.end();
        self.cut.send_replace(true);
    }

    /// Waits until no request is under way, at most `limit`. Whether that happened.
    pub async fn drained(&self, limit: Duration) -> bool {
        let wait = async {
            loop {
                let idle = self.idle.notified();
                if self.calls.load(Ordering::SeqCst) == 0 {
                    return;
                }
                idle.await;
            }
        };
        tokio::time::timeout(limit, wait).await.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn nothing_passes_after_the_end_and_the_host_waits_for_what_did() {
        let gate = Gate::new(None);
        let pass = gate.enter().unwrap();
        gate.end();
        assert!(matches!(gate.enter(), Err(HostError::Ended)));
        assert!(!gate.drained(Duration::from_millis(50)).await);
        let waiter = tokio::spawn({
            let gate = gate.clone();
            async move { gate.drained(Duration::from_secs(5)).await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        drop(pass);
        assert!(waiter.await.unwrap());
    }

    #[tokio::test]
    async fn a_request_that_outlasts_the_wait_is_cut() {
        let gate = Gate::new(None);
        let request = tokio::spawn({
            let gate = gate.clone();
            async move {
                gate.run(std::future::pending::<Result<(), HostError>>())
                    .await
            }
        });
        while gate.calls.load(Ordering::Acquire) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        gate.end();
        assert!(!gate.drained(Duration::from_millis(50)).await);
        gate.cut();
        assert!(gate.drained(Duration::from_secs(5)).await);
        assert!(matches!(request.await.unwrap(), Err(HostError::Ended)));
    }

    #[tokio::test]
    async fn a_stream_ends_with_the_lease_and_a_release_does_not_wait_for_it() {
        let gate = Gate::new(None);
        let (running, mut runs) = watch::channel(false);
        let stream = tokio::spawn({
            let gate = gate.clone();
            async move {
                gate.stream(async {
                    running.send_replace(true);
                    std::future::pending::<Result<(), HostError>>().await
                })
                .await
            }
        });
        let started = runs.wait_for(|running| *running);
        tokio::time::timeout(Duration::from_secs(20), started)
            .await
            .unwrap()
            .unwrap();
        gate.end();
        assert!(gate.drained(Duration::from_secs(20)).await);
        assert!(matches!(stream.await.unwrap(), Err(HostError::Ended)));
        let late = gate.stream(async { Ok(()) }).await;
        assert!(matches!(late, Err(HostError::Ended)));
    }

    #[tokio::test]
    async fn nothing_passes_once_the_emulator_is_gone() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        // Its command line is there a moment after the process.
        let started = std::time::Instant::now();
        let owner = loop {
            if let Some(owner) = ProcessIdentity::of(child.id() as i32) {
                break owner;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "no process");
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let gate = Gate::new(Some(owner));
        gate.run(async { Ok(()) }).await.unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        let mut sent = false;
        let result = gate
            .run(async {
                sent = true;
                Ok(())
            })
            .await;
        assert!(matches!(result, Err(HostError::Gone)));
        assert!(!sent);
    }
}
