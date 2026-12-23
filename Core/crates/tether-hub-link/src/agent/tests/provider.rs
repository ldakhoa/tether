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
    cleanup_attempted: Notify,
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
            worker_image: None,
            service_tier: None,
            capabilities: Default::default(),
            lab: None,
            tags: Vec::new(),
            traits: Default::default(),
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
        self.pool.cleanup_attempted.notify_one();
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

#[tokio::test(start_paused = true)]
async fn provider_replacement_survives_old_circuit_cancellation_and_cleanup() {
    let pool = Arc::new(Pool::default());
    let provider = Provider(pool.clone());
    let open = || {
        let (client, host) = duplex(4096);
        let agent = provider
            .agent("slot".into(), FrameSize::negotiated(None))
            .unwrap();
        (client, tokio::spawn(serve(host, agent, false)))
    };
    let (mut old, old_task) = open();
    assert!(matches!(reply(&mut old).await, Reply::Ready));
    request(&mut old, "query_ui_tree").await;
    pool.started.notified().await;

    // The provider expires the old owner and replaces its resource while
    // the connector is still waiting for a private read on the old circuit.
    assert_eq!(pool.owner.swap(0, Ordering::SeqCst), 1);
    let (mut fresh, fresh_task) = open();
    assert!(matches!(reply(&mut fresh).await, Reply::Ready));
    assert!(!old_task.is_finished());
    assert_eq!(pool.owner.load(Ordering::SeqCst), 2);

    advance(Duration::from_secs(2)).await;
    timeout(Duration::from_millis(100), old_task)
        .await
        .unwrap()
        .unwrap();
    timeout(Duration::from_millis(100), pool.stopped.notified())
        .await
        .unwrap();
    timeout(
        Duration::from_millis(100),
        pool.cleanup_attempted.notified(),
    )
    .await
    .unwrap();
    assert!(old.read_u8().await.is_err());
    assert_eq!(pool.owner.load(Ordering::SeqCst), 2);
    assert_eq!(pool.disposed.load(Ordering::SeqCst), 0);
    request(&mut fresh, "disconnect_device").await;
    assert!(matches!(reply(&mut fresh).await, Reply::Released));
    fresh_task.await.unwrap();
    assert_eq!(pool.owner.load(Ordering::SeqCst), 0);
    assert_eq!(pool.disposed.load(Ordering::SeqCst), 1);
}
