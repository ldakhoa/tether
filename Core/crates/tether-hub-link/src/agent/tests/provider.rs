//! A non-Mac test adapter. No SDK, network credentials or local device access.
use super::*;
use crate::{DeviceSummary, HostActions, MemberRef, watch::FrameSize};

const SECRET: &str = "synthetic-provider-credential";

#[derive(Default)]
struct Pool {
    next: AtomicUsize,
    owner: AtomicUsize,
    renewals: AtomicUsize,
    disposed: AtomicUsize,
    started: Notify,
    stopped: Notify,
}

struct Provider(Arc<Pool>);

struct Reservation {
    pool: Arc<Pool>,
    id: usize,
    credential: &'static str,
}

#[async_trait::async_trait]
impl HostActions for Provider {
    fn allows_agents(&self) -> bool {
        true
    }
    fn agents_only(&self) -> bool {
        true
    }

    async fn start_pairing(&self, _: &str, _: Option<MemberRef>) -> Result<String, String> {
        Err("Automation only".into())
    }

    async fn devices(&self) -> Vec<DeviceSummary> {
        vec![DeviceSummary {
            id: "slot".into(),
            name: "QA".into(),
            platform: "Android".into(),
            kind: "emulator".into(),
            model: Some("Test".into()),
            os_version: Some("15".into()),
            state: "shutdown".into(),
            session: None,
            start: None,
            unavailable_reason: None,
            service_tier: None,
        }]
    }

    fn agent(&self, device: String, _: FrameSize) -> Option<Arc<dyn DeviceAgent>> {
        if device != "slot" {
            return None;
        }
        Some(Arc::new(Reservation {
            pool: self.0.clone(),
            id: self.0.next.fetch_add(1, Ordering::SeqCst) + 1,
            credential: SECRET,
        }))
    }
}

#[async_trait::async_trait]
impl DeviceAgent for Reservation {
    async fn claim(&self) -> Result<(), ClaimError> {
        self.pool
            .owner
            .compare_exchange(0, self.id, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| ClaimError::Waiting(Admission::Capacity))?;
        // Model asynchronous preparation before Ready.
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(self.credential, SECRET);
        Ok(())
    }

    async fn renew(&self) -> bool {
        self.pool.renewals.fetch_add(1, Ordering::SeqCst);
        self.pool.owner.load(Ordering::SeqCst) == self.id
    }

    async fn call(&self, request: Request, cancel: CancellationToken) -> Reply {
        if request.tool != "query_ui_tree" || !request.arguments.is_empty() {
            return Reply::Failed {
                message: "Unsupported operation".into(),
            };
        }
        // The provider work outlives the future awaiting its result.
        let pool = self.pool.clone();
        tokio::spawn(async move {
            pool.started.notify_one();
            cancel.cancelled().await;
            pool.stopped.notify_one();
        });
        std::future::pending().await
    }

    async fn frame(&self) -> Option<Vec<u8>> {
        None
    }

    async fn install(&self, _: &build::Staged, _: CancellationToken) -> Reply {
        Reply::Failed {
            message: "Unsupported operation".into(),
        }
    }

    async fn release(&self) {
        if self
            .pool
            .owner
            .compare_exchange(self.id, 0, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            self.pool.disposed.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn provider_reserves_prepares_renews_and_cancels_outliving_work() {
    let pool = Arc::new(Pool::default());
    let provider: Arc<dyn HostActions> = Arc::new(Provider(pool.clone()));
    assert!(provider.allows_agents() && provider.agents_only());
    let inventory = provider.devices().await;
    assert!(!serde_json::to_string(&inventory).unwrap().contains(SECRET));
    let size = FrameSize::negotiated(None);
    assert!(provider.agent("unknown".into(), size).is_none());
    let open = || {
        let (client, host) = duplex(4096);
        let agent = provider.agent(inventory[0].id.clone(), size).unwrap();
        tokio::spawn(serve(host, agent, false));
        client
    };
    let start = Instant::now();
    let mut client = open();
    assert!(matches!(reply(&mut client).await, Reply::Ready));
    assert_eq!(start.elapsed(), Duration::from_secs(1));
    let mut other = open();
    assert!(matches!(
        reply(&mut other).await,
        Reply::Waiting {
            reason: Admission::Capacity
        }
    ));
    advance(Duration::from_secs(3)).await;
    tokio::task::yield_now().await;
    assert_eq!(pool.renewals.load(Ordering::SeqCst), 1);
    assert_eq!(pool.owner.load(Ordering::SeqCst), 1);
    request(&mut client, "tap").await;
    assert!(
        matches!(reply(&mut client).await, Reply::Failed { message } if message == "Unsupported operation")
    );
    request(&mut client, "query_ui_tree").await;
    pool.started.notified().await;
    drop(client);
    timeout(Duration::from_secs(1), pool.stopped.notified())
        .await
        .unwrap();
    tokio::task::yield_now().await;
    assert_eq!(pool.owner.load(Ordering::SeqCst), 0);
    assert_eq!(pool.disposed.load(Ordering::SeqCst), 1);
}
