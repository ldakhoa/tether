//! Interrupt an upload during the free-space check or after the Mac took some bytes.

use futures_util::FutureExt;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::Notify;

use super::*;

pub(super) async fn upload_without_reading_the_answer(opener: &mux::Opener) {
    let head = Head::Put {
        name: "lost.bin".into(),
        kind: EntryKind::File,
        size: 4,
        replace: false,
    };
    let (mut stream, ready) = ask(opener, head).await;
    assert_eq!(ready.code, Code::Ready);
    let mut writer = DataWriter::new(&mut stream);
    writer.write(b"done").await.unwrap();
    writer.finish().await.unwrap();
    // Lose the reply after the server starts sending it, before the client has an answer.
    let mut reply = BufReader::with_capacity(1, stream);
    let first = tokio::time::timeout(Duration::from_secs(5), reply.fill_buf())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.len(), 1);
    drop(reply);
    // Check the result through a separate stream. Never send the write again.
    assert_eq!(get(opener, "lost.bin", 0, None).await.unwrap(), b"done");
}

fn upload(replace: bool) -> Head {
    Head::Put {
        name: "result.bin".into(),
        kind: EntryKind::File,
        size: MAX_CHUNK as u64 + 1,
        replace,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_ending_during_the_disk_check_leaves_nothing_for_its_successor() {
    let folder = tempfile::tempdir().unwrap();
    let config = LeaseConfig {
        folder: folder.path().to_owned(),
        features: files(),
        ports: None,
        keep_free: MIN_FREE_BYTES,
    };
    let checking = Arc::new(Notify::new());
    let started = checking.clone();
    let (resume, wait) = std::sync::mpsc::channel();
    let wait = Mutex::new(wait);
    let free = Arc::new(move |_: &Path| {
        started.notify_one();
        wait.lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(15))
            .unwrap();
        Ok(u64::MAX / 4)
    });
    let registry = Registry::open_with(&config, free, STALL).unwrap();
    let inner = Arc::new(Agent::default());
    *inner.watch.lock().unwrap() = Some(registry.session_folder().to_owned());
    let agent = registry
        .wrap("first".into(), "device".into(), inner.clone())
        .unwrap();
    agent.claim().await.unwrap();
    let (opener, _drive) = deliver(&registry, "first").await;
    let mut stream = opener.open().await.unwrap();
    data::send_head(&mut stream, &upload(false)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), checking.notified())
        .await
        .unwrap();
    // Start release while the check is still in progress. Do not let it return until then.
    let mut release = agent.release();
    assert!(release.as_mut().now_or_never().is_none());
    assert!(!inner.released.load(Ordering::SeqCst));
    resume.send(()).unwrap();
    release.await;
    assert_eq!(*inner.folder_gone_at_release.lock().unwrap(), Some(true));
    assert!(opener.open().await.is_err() || ask_fails(&opener).await);
    assert!(!registry.is_quarantined("device"));

    let next = registry
        .wrap("second".into(), "device".into(), Arc::new(Agent::default()))
        .unwrap();
    next.claim().await.unwrap();
    let (next_opener, _next_drive) = deliver(&registry, "second").await;
    assert_eq!(
        get(&next_opener, "result.bin", 0, None).await,
        Err(Code::NotFound)
    );
    next.release().await;
}

#[tokio::test]
async fn a_lost_stream_discards_its_partial_replacement_and_releases_the_name() {
    let fixture = fixture(None, files(), STALL).await;
    let opener = &fixture.opener;
    let save = async |bytes: &[u8]| {
        assert_eq!(
            put(opener, "result.bin", EntryKind::File, bytes, true)
                .await
                .code,
            Code::Ok
        );
    };
    save(b"old").await;
    let (mut stream, ready) = ask(opener, upload(true)).await;
    assert_eq!(ready.code, Code::Ready);
    stream.write_u32(MAX_CHUNK as u32).await.unwrap();
    stream.write_all(&vec![1; MAX_CHUNK]).await.unwrap();
    stream.flush().await.unwrap();
    let folder = fixture._folder.as_ref().unwrap().path().join("lease");
    assert!(
        until(Duration::from_secs(5), || {
            std::fs::read_dir(folder.join(".staging"))
                .unwrap()
                .any(|entry| entry.unwrap().metadata().unwrap().len() == MAX_CHUNK as u64)
        })
        .await
    );
    assert_eq!(get(opener, "result.bin", 0, None).await, Err(Code::Busy));
    drop(stream);
    assert_staging_empty(&fixture).await;
    assert_eq!(get(opener, "result.bin", 0, None).await.unwrap(), b"old");
    save(b"fresh").await;
    assert_eq!(get(opener, "result.bin", 0, None).await.unwrap(), b"fresh");
}
