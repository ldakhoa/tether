//! What one hold may take of the Mac, and what it may put into a question to its owner.

use std::sync::atomic::AtomicU64;

use super::super::store::Reserved;
use super::*;

/// A volume whose free space a test changes.
fn volume(free: u64) -> (Arc<AtomicU64>, store::FreeSpace) {
    let bytes = Arc::new(AtomicU64::new(free));
    let read = bytes.clone();
    (
        bytes,
        Arc::new(move |_: &Path| Ok(read.load(Ordering::SeqCst))),
    )
}

fn device(answer: Code) -> Arc<Device> {
    Arc::new(Device {
        answer,
        pulled: Vec::new(),
        seen: Mutex::default(),
    })
}

/// An entry that counts as `size` bytes, without writing them.
async fn entry(store: &Arc<Store>, name: &str, size: u64) {
    let room = store.reserve(name, EntryKind::File, size, false).unwrap();
    std::fs::write(room.path(), b"x").unwrap();
    room.commit(size).await.unwrap();
}

fn add(name: &str) -> Head {
    Head::AddMedia { name: name.into() }
}

#[tokio::test]
async fn text_that_could_change_the_question_never_reaches_the_device() {
    let device = device(Code::Ok);
    let fixture = fixture(Some(device.clone()), files(), STALL).await;
    let stored = put(&fixture.opener, "a.txt", EntryKind::File, b"x", false).await;
    assert_eq!(stored.code, Code::Ok);
    const APP: &str = "dev.tether.Lakeside";
    const PATH: &str = "Documents/a.txt";
    let mut cases = Vec::new();
    for bad in [
        "\u{1b}[2K",
        "\n",
        "\r",
        "\u{9b}2K",
        "\u{2028}",
        "\u{2029}",
        "\u{202e}",
        "\u{2066}",
        "\u{200f}",
    ] {
        cases.push((format!("{APP}{bad}"), PATH.to_owned()));
        cases.push((APP.to_owned(), format!("{PATH}{bad}")));
    }
    cases.push(("Lakeside".into(), PATH.into()));
    cases.push(("dev.tether.Lakeside, a game".into(), PATH.into()));
    cases.push((APP.into(), String::new()));
    cases.push((APP.into(), "a".repeat(1025)));
    for (app, path) in cases {
        let push = Head::PushApp {
            name: "a.txt".into(),
            app: app.clone(),
            path: path.clone(),
        };
        let pull = Head::PullApp {
            app: app.clone(),
            path: path.clone(),
            name: "b.txt".into(),
            replace: false,
        };
        for head in [push, pull] {
            let (_, answer) = ask(&fixture.opener, head).await;
            assert_eq!(answer.code, Code::InvalidRequest, "{app:?} {path:?}");
        }
    }
    assert!(device.seen.lock().unwrap().is_empty());
    // Any other name a file has is fine.
    let push = Head::PushApp {
        name: "a.txt".into(),
        app: APP.into(),
        path: "Documents/Ảnh hồ 📷 (1).txt".into(),
    };
    assert_eq!(ask(&fixture.opener, push).await.1.code, Code::Ok);
}

#[tokio::test]
async fn ended_streams_do_not_pile_up_on_a_channel() {
    let folder = tempfile::tempdir().unwrap();
    let (mac, client) = tokio::io::duplex(1 << 20);
    let channel = Arc::new(Channel {
        store: Store::new(folder.path().join("lease"), plenty()),
        device: None,
        allow: files(),
        pool_ports: None,
        cancel: CancellationToken::new(),
        stall: STALL,
        operations: tokio_util::task::TaskTracker::new(),
        working: WORKING_INTERVAL,
        installs: Default::default(),
        on_device: Default::default(),
        markers: markers::HoldMarkers::begin(&folder.path().join("hold"), "device").unwrap(),
        ports: None,
        adb: None,
        activity: Default::default(),
        transfers: Arc::new(tokio::sync::Semaphore::new(MAX_STREAMS)),
    });
    let cancel = channel.cancel.clone();
    let served = tokio::spawn(async move {
        let mut tasks = JoinSet::new();
        server::serve(mac, channel, &mut tasks).await;
        tasks.len()
    });
    let (opener, drive) = mux::client(client.compat(), drop);
    let drive = tokio::spawn(drive);
    for _ in 0..5_000 {
        let (_, answer) = ask(&opener, Head::List {}).await;
        assert_eq!(answer.code, Code::Ok);
    }
    cancel.cancel();
    let kept = served.await.unwrap();
    assert!(kept <= MAX_STREAMS, "{kept} tasks kept");
    drive.abort();
}

#[tokio::test]
async fn a_copy_to_the_device_leaves_the_free_space_too() {
    let folder = tempfile::tempdir().unwrap();
    let (free, read) = volume(100 * GIB);
    let store = Store::new(folder.path().join("lease"), read);
    entry(&store, "a.mov", 2 * GIB).await;
    free.store(5 * GIB, Ordering::SeqCst);
    let device = device(Code::Ok);
    let fixture = fixture_with(store, Some(device.clone()), files(), STALL).await;
    let push = Head::PushApp {
        name: "a.mov".into(),
        app: "dev.tether.Lakeside".into(),
        path: "Documents/a.mov".into(),
    };
    for head in [add("a.mov"), push] {
        let (_, answer) = ask(&fixture.opener, head).await;
        assert_eq!(answer.code, Code::VolumeFull);
    }
    assert!(device.seen.lock().unwrap().is_empty());
    free.store(6 * GIB, Ordering::SeqCst);
    let (_, answer) = ask(&fixture.opener, add("a.mov")).await;
    assert_eq!(answer.code, Code::Ok);
}

#[tokio::test]
async fn one_hold_copies_only_so_much_to_its_device() {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::new(folder.path().join("lease"), plenty());
    entry(&store, "a.mov", 2 * GIB).await;
    // A copy the Mac declined, or never asked about, does not count.
    for refusal in [Code::Declined, Code::SandboxMedia] {
        let fixture = fixture_with(store.clone(), Some(device(refusal)), files(), STALL).await;
        for _ in 0..6 {
            let (_, answer) = ask(&fixture.opener, add("a.mov")).await;
            assert_eq!(answer.code, refusal);
        }
    }
    let copies = device(Code::Ok);
    let fixture = fixture_with(store, Some(copies.clone()), files(), STALL).await;
    for _ in 0..MAX_COPIED_BYTES / (2 * GIB) {
        let (_, answer) = ask(&fixture.opener, add("a.mov")).await;
        assert_eq!(answer.code, Code::Ok);
    }
    let (_, answer) = ask(&fixture.opener, add("a.mov")).await;
    assert_eq!(answer.code, Code::CopyLimit);
    assert_eq!(copies.seen.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn an_apk_too_large_for_memory_is_not_installed() {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::new(folder.path().join("lease"), plenty());
    entry(&store, "large.apk", MAX_APK_BYTES + 1).await;
    entry(&store, "fits.apk", MAX_APK_BYTES).await;
    let device = device(Code::Ok);
    let fixture = fixture_with(store, Some(device.clone()), files(), STALL).await;
    let install = |name: &str| Head::Install { name: name.into() };
    let (_, answer) = ask(&fixture.opener, install("large.apk")).await;
    assert_eq!(answer.code, Code::DeviceLimit);
    assert!(device.seen.lock().unwrap().is_empty());
    let (_, answer) = ask(&fixture.opener, install("fits.apk")).await;
    assert_eq!(answer.code, Code::Ok);
}

#[tokio::test]
async fn holds_share_the_volumes_free_space() {
    let folder = tempfile::tempdir().unwrap();
    let (_, free) = volume(9 * GIB);
    let reserved = Reserved::default();
    let store = |name: &str| {
        let folder = folder.path().join(name);
        Store::sharing(folder, free.clone(), reserved.clone(), 4 * GIB)
    };
    let (first, second) = (store("first"), store("second"));
    let held = [
        first.reserve("a", EntryKind::File, 2 * GIB, false).unwrap(),
        first.reserve("b", EntryKind::File, 2 * GIB, false).unwrap(),
    ];
    let more = || second.reserve("c", EntryKind::File, 2 * GIB, false);
    assert_eq!(more().err(), Some(Code::VolumeFull));
    drop(held);
    assert!(more().is_ok());
}

#[tokio::test]
async fn files_leave_the_space_the_macs_owner_keeps_free() {
    let folder = tempfile::tempdir().unwrap();
    let store = |name: &str, keep_free: u64| {
        let (_, free) = volume(9 * GIB);
        Store::sharing(
            folder.path().join(name),
            free,
            Reserved::default(),
            keep_free,
        )
    };
    let file = |store: &Arc<Store>| store.reserve("a", EntryKind::File, 2 * GIB, false).err();
    assert_eq!(file(&store("little", GIB)), None);
    assert_eq!(file(&store("exactly", 7 * GIB)), None);
    let full = store("much", 8 * GIB);
    assert_eq!(file(&full), Some(Code::VolumeFull));
    assert_eq!(full.copy_room(2 * GIB).err(), Some(Code::VolumeFull));
}

#[test]
fn a_grants_key_stays_out_of_its_debug_text() {
    let grant = Grant {
        key: "private-key".into(),
        allow: files(),
        metro: false,
    };
    let text = format!("{grant:?}");
    assert!(!text.contains("private-key"), "{text}");
    assert!(text.contains("Files"), "{text}");
}

#[test]
fn an_older_grant_allows_manual_ports_without_a_metro_check() {
    let older = serde_json::json!({"key":"test","allow":["ports"]});
    let grant: Grant = serde_json::from_value(older.clone()).unwrap();
    assert_eq!(grant.allow, [Feature::Ports]);
    assert!(!grant.metro);
    assert_eq!(serde_json::to_value(grant).unwrap(), older);
    let newer = serde_json::json!({"key":"test","allow":["ports"],"metro":true});
    let grant: Grant = serde_json::from_value(newer.clone()).unwrap();
    assert!(grant.metro);
    assert_eq!(serde_json::to_value(grant).unwrap(), newer);
}
