use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tether_hub_link::lease::markers::HoldMarkers;
use tether_hub_link::lease::server::{self, Channel, LeaseDevice, Outcome};
use tether_hub_link::lease::store::Store;
use tether_hub_link::lease::{DeviceOperation, Feature, MAX_STREAMS};
use tokio_util::compat::TokioAsyncReadCompatExt;
use tokio_util::sync::CancellationToken;

use super::*;

thread_local! {
    /// Makes the last step of a folder `get` fail.
    pub(super) static FAIL_RENAME: Cell<bool> = const { Cell::new(false) };
    /// Makes putting a replaced folder back fail as well.
    pub(super) static FAIL_PUT_BACK: Cell<bool> = const { Cell::new(false) };
}

/// A device whose operations take `takes`.
struct Slow {
    takes: Duration,
    finished: AtomicBool,
}

#[async_trait::async_trait]
impl LeaseDevice for Slow {
    async fn run(&self, _operation: DeviceOperation, _cancel: CancellationToken) -> Outcome {
        tokio::time::sleep(self.takes).await;
        self.finished.store(true, Ordering::SeqCst);
        Code::Ok.into()
    }
}

/// A channel to a Mac serving `folder`, whose device takes `takes` per operation.
fn mac(folder: &Path, takes: Duration) -> (LeaseChannel, Arc<Slow>) {
    let device = Arc::new(Slow {
        takes,
        finished: AtomicBool::new(false),
    });
    let channel = Arc::new(Channel {
        store: Store::new(folder.join("lease"), Arc::new(|_: &Path| Ok(u64::MAX / 4))),
        device: Some(device.clone()),
        allow: vec![Feature::Files],
        pool_ports: None,
        cancel: CancellationToken::new(),
        stall: Duration::from_secs(5),
        operations: Default::default(),
        working: Duration::from_millis(50),
        installs: Default::default(),
        on_device: Default::default(),
        markers: HoldMarkers::begin(&folder.join("lease"), "device").unwrap(),
        ports: None,
        adb: None,
        activity: Default::default(),
        transfers: Arc::new(tokio::sync::Semaphore::new(MAX_STREAMS)),
    });
    let (mac, client) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        let mut tasks = tokio::task::JoinSet::new();
        server::serve(mac, channel, &mut tasks).await;
        while tasks.join_next().await.is_some() {}
    });
    (LeaseChannel::on(client, vec![Feature::Files]), device)
}

#[tokio::test]
async fn an_operation_may_outlast_the_stall_while_the_mac_says_it_works() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("a.txt");
    std::fs::write(&file, b"x").unwrap();
    let (channel, device) = mac(folder.path(), Duration::from_millis(600));
    channel.put(&file, "a.txt", false).await.unwrap();
    // Start virtual time after the file transfer. Test the heartbeat and deadline
    // with the in-memory channel, independently of scheduling delays on the runner.
    tokio::time::pause();
    let channel = channel.with_limits(Duration::from_millis(200), Duration::from_secs(5));
    channel
        .push_app("a.txt", "dev.tether.Lakeside", "Documents/a.txt")
        .await
        .unwrap();
    assert!(device.finished.load(Ordering::SeqCst));
}

#[tokio::test]
async fn an_operation_past_its_limit_is_unknown() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("a.txt");
    std::fs::write(&file, b"x").unwrap();
    let (channel, _device) = mac(folder.path(), Duration::from_secs(60));
    channel.put(&file, "a.txt", false).await.unwrap();
    // Start virtual time after the file transfer. Test the heartbeat and deadline
    // with the in-memory channel, independently of scheduling delays on the runner.
    tokio::time::pause();
    let channel = channel.with_limits(Duration::from_millis(200), Duration::from_millis(400));
    assert!(matches!(
        channel.add_media("a.txt").await,
        Err(ChannelError::Unknown)
    ));
}

#[tokio::test]
async fn a_folder_that_cannot_be_put_in_place_leaves_the_old_one() {
    let folder = tempfile::tempdir().unwrap();
    let sent = folder.path().join("sent");
    std::fs::create_dir(&sent).unwrap();
    std::fs::write(sent.join("new.txt"), b"new").unwrap();
    let (channel, _device) = mac(folder.path(), Duration::ZERO);
    channel.put(&sent, "folder", false).await.unwrap();
    let mine = folder.path().join("mine");
    std::fs::create_dir(&mine).unwrap();
    std::fs::write(mine.join("old.txt"), b"old").unwrap();
    FAIL_RENAME.with(|fail| fail.set(true));
    let result = channel.get("folder", &mine, 0, None, true).await;
    FAIL_RENAME.with(|fail| fail.set(false));
    assert!(matches!(result, Err(ChannelError::Local(_))));
    assert_eq!(std::fs::read(mine.join("old.txt")).unwrap(), b"old");
    assert!(!mine.join("new.txt").exists());
    // Nothing of the attempt is left beside it.
    let names: Vec<_> = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(
        names
            .iter()
            .all(|name| !name.to_string_lossy().starts_with(".tether-"))
    );
    // Without the failure the new folder takes its place.
    channel.get("folder", &mine, 0, None, true).await.unwrap();
    assert_eq!(std::fs::read(mine.join("new.txt")).unwrap(), b"new");
    assert!(!mine.join("old.txt").exists());
}

#[tokio::test]
async fn a_replaced_folder_that_cannot_go_back_is_kept_and_named() {
    let folder = tempfile::tempdir().unwrap();
    let sent = folder.path().join("sent");
    std::fs::create_dir(&sent).unwrap();
    std::fs::write(sent.join("new.txt"), b"new").unwrap();
    let (channel, _device) = mac(folder.path(), Duration::ZERO);
    channel.put(&sent, "folder", false).await.unwrap();
    let mine = folder.path().join("mine");
    std::fs::create_dir(&mine).unwrap();
    std::fs::write(mine.join("old.txt"), b"old").unwrap();
    FAIL_RENAME.with(|fail| fail.set(true));
    FAIL_PUT_BACK.with(|fail| fail.set(true));
    let result = channel.get("folder", &mine, 0, None, true).await;
    FAIL_RENAME.with(|fail| fail.set(false));
    FAIL_PUT_BACK.with(|fail| fail.set(false));
    let Err(ChannelError::Local(message)) = result else {
        panic!("the get fails on this machine");
    };
    assert!(!mine.exists());
    // The old folder is where the message says, whole.
    let kept = folder
        .path()
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".tether-")
        })
        .expect("the temporary folder is kept")
        .join("replaced");
    assert!(message.contains(&kept.display().to_string()));
    assert_eq!(std::fs::read(kept.join("old.txt")).unwrap(), b"old");
}

#[tokio::test]
async fn a_put_refused_halfway_reports_the_refusal() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("big.bin");
    std::fs::write(&file, vec![1_u8; 4 * 1024 * 1024]).unwrap();
    let (mac, client) = tokio::io::duplex(1 << 20);
    // A Mac that takes the head and a little data, then refuses and stops reading.
    tokio::spawn(async move {
        let mut streams = Vec::new();
        mux::accept(mac.compat(), |mut stream| {
            let task = tokio::spawn(async move {
                let _: Head = data::receive_head(&mut stream, Duration::from_secs(5))
                    .await
                    .unwrap();
                data::send_head(&mut stream, &Answer::from(Code::Ready))
                    .await
                    .unwrap();
                let mut start = [0_u8; 16];
                stream.read_exact(&mut start).await.unwrap();
                data::send_head(&mut stream, &Answer::from(Code::VolumeFull))
                    .await
                    .unwrap();
                std::future::pending::<()>().await;
            });
            streams.push(task);
        })
        .await;
    });
    let channel = LeaseChannel::on(client, vec![Feature::Files])
        .with_limits(Duration::from_millis(300), Duration::from_secs(5));
    match channel.put(&file, "big.bin", false).await {
        Err(ChannelError::Answered { code, .. }) => assert_eq!(code, Code::VolumeFull),
        other => panic!("expected the refusal, got {other:?}"),
    }
}

#[tokio::test]
async fn a_lost_attach_circuit_says_the_connection_ended() {
    let (mut circuit, hub) = tokio::io::duplex(1024);
    drop(hub);
    assert!(matches!(
        request_grant(&mut circuit).await,
        Err(ChannelError::ConnectionLost)
    ));
}

#[tokio::test]
async fn an_interrupted_read_says_nothing_changed() {
    let (mac, client) = tokio::io::duplex(1 << 20);
    // A Mac that takes each request and closes the channel without answering.
    tokio::spawn(async move {
        let _ = tokio::time::timeout(
            Duration::from_millis(100),
            mux::accept(mac.compat(), |_stream| {}),
        )
        .await;
    });
    let channel = LeaseChannel::on(client, vec![Feature::Files]);
    assert!(matches!(
        channel.list().await,
        Err(ChannelError::Interrupted)
    ));
}

/// A hub that takes the connection and then says nothing.
async fn silent_hub() -> (tether_hub_link::dial::Dialer, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let accept = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    let dialer = tether_hub_link::dial::Dialer::new(
        tether_hub_link::dial::HubAddress::parse(&origin).unwrap(),
    )
    .unwrap();
    (dialer, accept)
}

fn grant() -> tether_hub_link::lease::Grant {
    serde_json::from_value(serde_json::json!({ "key": "k", "allow": ["files"] })).unwrap()
}

#[tokio::test]
async fn opening_a_channel_ends_at_its_limit_and_at_a_cancel() {
    let (dialer, accept) = silent_hub().await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let started = std::time::Instant::now();
    let result =
        LeaseChannel::open_within(&dialer, "t", &grant(), &cancel, Duration::from_millis(300))
            .await;
    assert!(matches!(result, Err(ChannelError::Refused(_))));
    assert!(started.elapsed() < Duration::from_secs(5));
    let started = std::time::Instant::now();
    let cancelling = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        cancelling.cancel();
    });
    let result = LeaseChannel::open_within(&dialer, "t", &grant(), &cancel, OPEN_LIMIT).await;
    assert!(matches!(result, Ok(None)));
    assert!(started.elapsed() < Duration::from_secs(5));
    accept.abort();
}

#[tokio::test]
async fn a_cancelled_folder_get_leaves_nothing_beside_the_destination() {
    let folder = tempfile::tempdir().unwrap();
    let sent = folder.path().join("sent");
    std::fs::create_dir(&sent).unwrap();
    for index in 0..3000 {
        std::fs::write(sent.join(format!("f{index}")), [1_u8; 100]).unwrap();
    }
    let (channel, _device) = mac(folder.path(), Duration::ZERO);
    channel.put(&sent, "folder", false).await.unwrap();
    let mine = folder.path().join("mine");
    std::fs::create_dir(&mine).unwrap();
    let mut cancelled = 0;
    for round in 0..30 {
        let destination = mine.join("folder");
        let get = channel.get("folder", &destination, 0, None, true);
        if tokio::time::timeout(Duration::from_millis(5 + 4 * round), get)
            .await
            .is_err()
        {
            cancelled += 1;
        }
    }
    assert!(cancelled > 0, "no get was cancelled halfway");
    let left = || {
        std::fs::read_dir(&mine)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "folder")
            .collect::<Vec<_>>()
    };
    // Each unpacker ends by itself and takes its folder with it.
    for _ in 0..100 {
        if left().is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("left behind: {:?}", left());
}

mod adb;
mod commands;
mod ports;
