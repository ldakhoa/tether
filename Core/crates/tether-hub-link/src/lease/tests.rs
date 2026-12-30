use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::task::JoinSet;
use tokio_util::compat::TokioAsyncReadCompatExt;
use tokio_util::sync::CancellationToken;

use super::data::{self, DataReader, DataWriter, Size};
use super::scope::{Delivery, LeaseConfig, Registry, SLOT_WAIT};
use super::server::{self, Channel, LeaseDevice, Outcome};
use super::store::Store;
use super::*;
use crate::agent::{ClaimError, DeviceAgent, Reply, Request, build};

mod adb_services;
mod bounds;
mod builds;
mod command_runs;
mod interruption;
mod ports_rules;
mod restart;

const GIB: u64 = 1024 * 1024 * 1024;

fn plenty() -> store::FreeSpace {
    Arc::new(|_: &Path| Ok(u64::MAX / 4))
}

struct Fixture {
    _folder: Option<tempfile::TempDir>,
    _markers: tempfile::TempDir,
    store: Arc<Store>,
    opener: mux::Opener,
    cancel: CancellationToken,
    served: tokio::task::JoinHandle<()>,
    installs: Arc<std::sync::atomic::AtomicU64>,
    activity: activity::Activity,
}

async fn fixture(
    device: Option<Arc<dyn LeaseDevice>>,
    allow: Vec<Feature>,
    stall: Duration,
) -> Fixture {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::new(folder.path().join("lease"), plenty());
    let mut fixture = fixture_with(store, device, allow, stall).await;
    fixture._folder = Some(folder);
    fixture
}

async fn fixture_with(
    store: Arc<Store>,
    device: Option<Arc<dyn LeaseDevice>>,
    allow: Vec<Feature>,
    stall: Duration,
) -> Fixture {
    fixture_serving(store, device, allow, stall, drop).await
}

/// As [`fixture_with`], with `arrived` taking the streams the Mac opens.
async fn fixture_serving(
    store: Arc<Store>,
    device: Option<Arc<dyn LeaseDevice>>,
    allow: Vec<Feature>,
    stall: Duration,
    arrived: impl FnMut(mux::Stream) + Send + 'static,
) -> Fixture {
    let ports = device.as_ref().and_then(|device| device.ports());
    let adb = device.as_ref().and_then(|device| device.adb());
    let activity = activity::Activity::default();
    let (mac, client) = tokio::io::duplex(1 << 20);
    let cancel = CancellationToken::new();
    let installs = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let markers = tempfile::tempdir().unwrap();
    let channel = Arc::new(Channel {
        store: store.clone(),
        device,
        allow,
        pool_ports: None,
        cancel: cancel.clone(),
        stall,
        operations: tokio_util::task::TaskTracker::new(),
        working: Duration::from_millis(50),
        installs: installs.clone(),
        on_device: Default::default(),
        markers: markers::HoldMarkers::begin(&markers.path().join("hold"), "device").unwrap(),
        ports: ports.map(|device| ports::Ports::new(device, activity.clone(), None)),
        adb: adb.map(|device| adb::Services::new(device, activity.clone())),
        activity: activity.clone(),
        transfers: Arc::new(tokio::sync::Semaphore::new(MAX_STREAMS)),
    });
    let served = tokio::spawn(async move {
        let mut tasks = JoinSet::new();
        server::serve(mac, channel, &mut tasks).await;
        while tasks.join_next().await.is_some() {}
    });
    let (opener, drive) = mux::client(client.compat(), arrived);
    tokio::spawn(drive);
    Fixture {
        _folder: None,
        _markers: markers,
        store,
        opener,
        cancel,
        served,
        installs,
        activity,
    }
}

async fn ask(opener: &mux::Opener, head: Head) -> (mux::Stream, Answer) {
    let mut stream = opener.open().await.unwrap();
    data::send_head(&mut stream, &head).await.unwrap();
    let answer = data::receive_head(&mut stream, Duration::from_secs(5))
        .await
        .unwrap();
    (stream, answer)
}

async fn put(
    opener: &mux::Opener,
    name: &str,
    kind: EntryKind,
    bytes: &[u8],
    replace: bool,
) -> Answer {
    let head = Head::Put {
        name: name.into(),
        kind,
        size: bytes.len() as u64,
        replace,
    };
    let (mut stream, answer) = ask(opener, head).await;
    if answer.code != Code::Ready {
        return answer;
    }
    let mut writer = DataWriter::new(&mut stream);
    writer.write(bytes).await.unwrap();
    writer.finish().await.unwrap();
    data::receive_head(&mut stream, Duration::from_secs(5))
        .await
        .unwrap()
}

async fn get(
    opener: &mux::Opener,
    name: &str,
    offset: u64,
    length: Option<u64>,
) -> Result<Vec<u8>, Code> {
    let (mut stream, answer) = ask(
        opener,
        Head::Get {
            name: name.into(),
            offset,
            length,
        },
    )
    .await;
    if answer.code != Code::Ok {
        return Err(answer.code);
    }
    let size = answer
        .size
        .map_or(Size::AtMost(MAX_ENTRY_BYTES), Size::Exactly);
    let mut reader = DataReader::new(&mut stream, size, Duration::from_secs(5));
    let mut bytes = Vec::new();
    while let Some(chunk) = reader.next().await.map_err(|error| error.code())? {
        bytes.extend(chunk);
    }
    Ok(bytes)
}

fn files() -> Vec<Feature> {
    vec![Feature::Files]
}

#[tokio::test]
async fn files_go_in_come_back_by_range_and_leave() {
    let fixture = fixture(None, files(), STALL).await;
    let bytes: Vec<u8> = (0..200_000u32).map(|n| n as u8).collect();
    let stored = put(&fixture.opener, "log.txt", EntryKind::File, &bytes, false).await;
    assert_eq!(stored.code, Code::Ok);
    assert_eq!(stored.size, Some(200_000));
    assert_eq!(
        get(&fixture.opener, "log.txt", 0, None).await.unwrap(),
        bytes
    );
    assert_eq!(
        get(&fixture.opener, "LOG.txt", 1000, Some(10))
            .await
            .unwrap(),
        bytes[1000..1010]
    );
    assert_eq!(
        get(&fixture.opener, "log.txt", 300_000, None).await,
        Err(Code::InvalidRequest)
    );
    let (_, listed) = ask(&fixture.opener, Head::List {}).await;
    assert_eq!(listed.entries.unwrap().len(), 1);
    assert_eq!(listed.used, Some(200_000));
    // A second entry whose name differs only in case is the same entry on the Mac's volume.
    let again = put(&fixture.opener, "LOG.TXT", EntryKind::File, b"x", false).await;
    assert_eq!(again.code, Code::Exists);
    let replaced = put(&fixture.opener, "LOG.TXT", EntryKind::File, b"x", true).await;
    assert_eq!(replaced.code, Code::Ok);
    assert_eq!(
        get(&fixture.opener, "log.txt", 0, None).await.unwrap(),
        b"x"
    );
    let (_, deleted) = ask(
        &fixture.opener,
        Head::Delete {
            name: "log.txt".into(),
        },
    )
    .await;
    assert_eq!(deleted.code, Code::Ok);
    assert_eq!(
        get(&fixture.opener, "log.txt", 0, None).await,
        Err(Code::NotFound)
    );
    fixture.cancel.cancel();
    fixture.served.await.unwrap();
}

#[tokio::test]
async fn names_that_hide_or_climb_are_refused() {
    let fixture = fixture(None, files(), STALL).await;
    let answer = put(&fixture.opener, "../x", EntryKind::File, b"x", true).await;
    assert_eq!(answer.code, Code::InvalidName);
    assert_eq!(fixture.store.list().0.len(), 0);
}

#[tokio::test]
async fn a_lease_without_files_is_refused() {
    let fixture = fixture(None, vec![Feature::Ports], STALL).await;
    let (_, answer) = ask(&fixture.opener, Head::List {}).await;
    assert_eq!(answer.code, Code::NotAllowed);
}

#[tokio::test]
async fn data_that_does_not_match_its_checksum_is_dropped() {
    let fixture = fixture(None, files(), STALL).await;
    let head = Head::Put {
        name: "a.bin".into(),
        kind: EntryKind::File,
        size: 4,
        replace: false,
    };
    let (mut stream, answer) = ask(&fixture.opener, head).await;
    assert_eq!(answer.code, Code::Ready);
    stream.write_u32(4).await.unwrap();
    stream.write_all(b"abcd").await.unwrap();
    stream.write_u32(0).await.unwrap();
    stream.write_all(&[0; 32]).await.unwrap();
    stream.flush().await.unwrap();
    let answer: Answer = data::receive_head(&mut stream, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(answer.code, Code::ChecksumMismatch);
    assert_eq!(
        get(&fixture.opener, "a.bin", 0, None).await,
        Err(Code::NotFound)
    );
    assert_staging_empty(&fixture).await;
}

async fn assert_staging_empty(fixture: &Fixture) {
    let staging = fixture
        ._folder
        .as_ref()
        .unwrap()
        .path()
        .join("lease/.staging");
    // The reservation removes its staging copy on a blocking task.
    assert!(
        until(Duration::from_secs(5), || {
            std::fs::read_dir(&staging).unwrap().next().is_none()
        })
        .await
    );
}

#[tokio::test]
async fn a_stalled_transfer_ends() {
    let fixture = fixture(None, files(), Duration::from_millis(200)).await;
    let head = Head::Put {
        name: "slow.bin".into(),
        kind: EntryKind::File,
        size: 10,
        replace: false,
    };
    let (mut stream, answer) = ask(&fixture.opener, head).await;
    assert_eq!(answer.code, Code::Ready);
    stream.write_u32(2).await.unwrap();
    stream.write_all(b"ab").await.unwrap();
    stream.flush().await.unwrap();
    let answer: Answer = data::receive_head(&mut stream, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(answer.code, Code::Stalled);
    let (entries, used) = fixture.store.list();
    assert!(entries.is_empty());
    assert_eq!(used, 0);
}

#[tokio::test]
async fn more_data_than_declared_is_refused() {
    let fixture = fixture(None, files(), STALL).await;
    let head = Head::Put {
        name: "a.bin".into(),
        kind: EntryKind::File,
        size: 2,
        replace: false,
    };
    let (mut stream, _) = ask(&fixture.opener, head).await;
    let mut writer = DataWriter::new(&mut stream);
    writer.write(b"abc").await.unwrap();
    writer.finish().await.unwrap();
    let answer: Answer = data::receive_head(&mut stream, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(answer.code, Code::InvalidRequest);
}

#[tokio::test]
async fn the_store_keeps_every_limit() {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::new(folder.path().join("lease"), plenty());
    assert_eq!(
        store
            .reserve("big", EntryKind::File, MAX_ENTRY_BYTES + 1, false)
            .err(),
        Some(Code::TooLarge)
    );
    let first = store.reserve("a", EntryKind::File, 2 * GIB, false).unwrap();
    let second = store.reserve("b", EntryKind::File, 2 * GIB, false).unwrap();
    assert_eq!(
        store.reserve("c", EntryKind::File, 1, false).err(),
        Some(Code::LeaseFull)
    );
    // An entry in progress is busy.
    assert_eq!(
        store.reserve("A", EntryKind::File, 0, true).err(),
        Some(Code::Busy)
    );
    drop((first, second));
    let mut held = Vec::new();
    for index in 0..MAX_ENTRIES {
        held.push(
            store
                .reserve(&format!("e{index}"), EntryKind::File, 0, false)
                .unwrap(),
        );
    }
    assert_eq!(
        store.reserve("one-more", EntryKind::File, 0, false).err(),
        Some(Code::TooManyEntries)
    );
    drop(held);
    // A measured entry is checked when it lands.
    let pulled = store.reserve("pulled", EntryKind::File, 0, false).unwrap();
    std::fs::write(pulled.path(), b"x").unwrap();
    assert_eq!(
        pulled.commit(MAX_ENTRY_BYTES + 1).await.err(),
        Some(Code::TooLarge)
    );
}

#[tokio::test]
async fn a_write_that_would_leave_too_little_free_space_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let free: store::FreeSpace = Arc::new(|_: &Path| Ok(5 * GIB));
    let store = Store::new(folder.path().join("lease"), free);
    assert_eq!(
        store.reserve("a", EntryKind::File, 2 * GIB, false).err(),
        Some(Code::VolumeFull)
    );
    let small = store
        .reserve("b", EntryKind::File, 512 * 1024 * 1024, false)
        .unwrap();
    // What transfers in progress will take counts too.
    assert_eq!(
        store
            .reserve("c", EntryKind::File, 600 * 1024 * 1024, false)
            .err(),
        Some(Code::VolumeFull)
    );
    drop(small);
}

#[tokio::test]
async fn the_lease_folder_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = fixture(None, files(), STALL).await;
    assert_eq!(
        put(&fixture.opener, "a", EntryKind::File, b"x", false)
            .await
            .code,
        Code::Ok
    );
    let (_, path, _hold) = fixture.store.read("a").unwrap();
    let folder = path.parent().unwrap();
    assert_eq!(
        std::fs::metadata(folder).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

// MARK: Folders

/// A raw tar member, whatever its name, for archives the `tar` crate would not write.
fn member(archive: &mut Vec<u8>, name: &str, kind: tar::EntryType, link: &str, body: &[u8]) {
    let mut header = tar::Header::new_ustar();
    {
        let raw = header.as_old_mut();
        raw.name[..name.len()].copy_from_slice(name.as_bytes());
        raw.linkname[..link.len()].copy_from_slice(link.as_bytes());
    }
    header.set_entry_type(kind);
    header.set_size(body.len() as u64);
    header.set_mode(0o755);
    header.set_cksum();
    archive.extend_from_slice(header.as_bytes());
    archive.extend_from_slice(body);
    let padding = (512 - body.len() % 512) % 512;
    archive.extend(std::iter::repeat_n(0, padding));
}

fn finish(mut archive: Vec<u8>) -> Vec<u8> {
    archive.extend([0; 1024]);
    archive
}

fn good_folder() -> Vec<u8> {
    use tar::EntryType as T;
    let mut archive = Vec::new();
    member(&mut archive, "./", T::Directory, "", b"");
    member(&mut archive, "Lakeside.app/", T::Directory, "", b"");
    member(
        &mut archive,
        "Lakeside.app/Lakeside",
        T::Regular,
        "",
        b"binary",
    );
    member(
        &mut archive,
        "Lakeside.app/Info.plist",
        T::Regular,
        "",
        b"plist",
    );
    member(
        &mut archive,
        "Lakeside.app/Frameworks/A/B",
        T::Regular,
        "",
        b"deep",
    );
    member(
        &mut archive,
        "Lakeside.app/Current",
        T::Symlink,
        "Frameworks/A",
        b"",
    );
    member(
        &mut archive,
        "Lakeside.app/Frameworks/Up",
        T::Symlink,
        "../Info.plist",
        b"",
    );
    finish(archive)
}

#[tokio::test]
async fn folders_unpack_safely_and_come_back_whole() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = fixture(None, files(), STALL).await;
    let answer = put(
        &fixture.opener,
        "Lakeside.app",
        EntryKind::Folder,
        &good_folder(),
        false,
    )
    .await;
    assert_eq!(answer.code, Code::Ok, "{answer:?}");
    assert_eq!(answer.size, Some(6 + 5 + 4));
    let (_, root, _hold) = fixture.store.read("Lakeside.app").unwrap();
    let binary = root.join("Lakeside.app/Lakeside");
    assert_eq!(std::fs::read(&binary).unwrap(), b"binary");
    assert_eq!(
        std::fs::metadata(&binary).unwrap().permissions().mode() & 0o7777,
        0o700
    );
    assert_eq!(
        std::fs::read_link(root.join("Lakeside.app/Current")).unwrap(),
        Path::new("Frameworks/A")
    );
    let packed = get(&fixture.opener, "Lakeside.app", 0, None).await.unwrap();
    let back = tempfile::tempdir().unwrap();
    let unpacked = archive::unpack(
        packed.as_slice(),
        &back.path().join("copy"),
        MAX_ENTRY_BYTES,
    )
    .unwrap();
    assert_eq!(unpacked.bytes, 15);
    assert_eq!(
        std::fs::read(back.path().join("copy/Lakeside.app/Frameworks/A/B")).unwrap(),
        b"deep"
    );
}

#[test]
fn every_forbidden_member_refuses_the_archive() {
    use tar::EntryType as T;
    /// A member: its path, its type and where a link points.
    type Member<'a> = (&'a str, T, &'a str);
    let cases: Vec<(&str, Vec<Member>)> = vec![
        ("absolute path", vec![("/etc/x", T::Regular, "")]),
        ("parent folder", vec![("../x", T::Regular, "")]),
        ("parent inside", vec![("a/../../x", T::Regular, "")]),
        (
            "hard link",
            vec![("a", T::Regular, ""), ("b", T::Link, "a")],
        ),
        ("character device", vec![("tty", T::Char, "")]),
        ("block device", vec![("disk", T::Block, "")]),
        ("pipe", vec![("pipe", T::Fifo, "")]),
        ("absolute link", vec![("l", T::Symlink, "/etc")]),
        ("link that climbs", vec![("d/l", T::Symlink, "../../x")]),
        (
            "member through a link",
            vec![
                ("d/", T::Directory, ""),
                ("l", T::Symlink, "d"),
                ("l/x", T::Regular, ""),
            ],
        ),
        (
            "duplicate file",
            vec![("a", T::Regular, ""), ("a", T::Regular, "")],
        ),
        (
            "file over folder",
            vec![("a/", T::Directory, ""), ("a", T::Regular, "")],
        ),
        (
            "duplicate folder",
            vec![("a/", T::Directory, ""), ("a/", T::Directory, "")],
        ),
        (
            "file as folder",
            vec![("a", T::Regular, ""), ("a/b", T::Regular, "")],
        ),
    ];
    for (label, members) in cases {
        let mut archive = Vec::new();
        for (name, kind, link) in members {
            member(&mut archive, name, kind, link, b"");
        }
        let folder = tempfile::tempdir().unwrap();
        let result = archive::unpack(
            finish(archive).as_slice(),
            &folder.path().join("x"),
            1 << 20,
        );
        let refused = matches!(result, Err(archive::ArchiveError::Forbidden));
        assert!(refused, "{label}: {result:?}");
        assert!(!folder.path().join("etc").exists() && !folder.path().join("x/../x").is_file());
    }
}

#[test]
fn a_link_cannot_climb_from_where_another_link_points() {
    use tar::EntryType as T;
    // `up` climbs to the root from `a/b`; `M` would climb once more from there, outside.
    let up = ("a/b/up", T::Symlink, "../..");
    let escape = ("M", T::Symlink, "a/b/up/..");
    for members in [
        vec![("a/b/", T::Directory, ""), up, escape],
        vec![escape, ("a/b/", T::Directory, ""), up],
    ] {
        let mut archive = Vec::new();
        for (name, kind, link) in members {
            member(&mut archive, name, kind, link, b"");
        }
        let folder = tempfile::tempdir().unwrap();
        let result = archive::unpack(
            finish(archive).as_slice(),
            &folder.path().join("x"),
            1 << 20,
        );
        assert!(
            matches!(result, Err(archive::ArchiveError::Forbidden)),
            "{result:?}"
        );
    }
    // Climbing at the start stays allowed.
    let mut archive = Vec::new();
    member(&mut archive, "a/b/up", T::Symlink, "../../c/./d", b"");
    let folder = tempfile::tempdir().unwrap();
    let result = archive::unpack(
        finish(archive).as_slice(),
        &folder.path().join("x"),
        1 << 20,
    );
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn a_member_header_is_read_only_up_to_its_limit() {
    use tar::EntryType as T;
    let huge = vec![b'a'; 4 << 20];
    for kind in [T::GNULongName, T::XHeader, T::GNULongLink] {
        let mut archive = Vec::new();
        member(&mut archive, "././@LongLink", kind, "", &huge);
        member(&mut archive, "a", T::Regular, "", b"x");
        let archive = finish(archive);
        let mut source = std::io::Cursor::new(archive.as_slice());
        let folder = tempfile::tempdir().unwrap();
        let result = archive::unpack(&mut source, &folder.path().join("x"), 1 << 20);
        assert!(
            matches!(result, Err(archive::ArchiveError::Forbidden)),
            "{kind:?}: {result:?}"
        );
        assert!(
            source.position() <= archive::MAX_HEADER + 512,
            "{kind:?}: read {} bytes",
            source.position()
        );
    }
    // A file's own data is not a header: a large file still unpacks.
    let mut archive = Vec::new();
    member(&mut archive, "big", T::Regular, "", &huge[..1 << 20]);
    let folder = tempfile::tempdir().unwrap();
    let result = archive::unpack(
        finish(archive).as_slice(),
        &folder.path().join("x"),
        2 << 20,
    );
    assert_eq!(result.unwrap().bytes, 1 << 20);
}

#[test]
fn archives_are_bounded() {
    use tar::EntryType as T;
    let mut archive = Vec::new();
    member(&mut archive, "a", T::Regular, "", &[1; 600]);
    let folder = tempfile::tempdir().unwrap();
    let result = archive::unpack(finish(archive).as_slice(), &folder.path().join("x"), 599);
    assert!(matches!(result, Err(archive::ArchiveError::TooLarge)));
    let mut archive = Vec::new();
    for index in 0..=MAX_MEMBERS {
        member(&mut archive, &format!("f{index}"), T::Regular, "", b"");
    }
    let result = archive::unpack(
        finish(archive).as_slice(),
        &folder.path().join("y"),
        1 << 20,
    );
    assert!(matches!(result, Err(archive::ArchiveError::TooManyMembers)));
    let deep = vec!["d"; archive::MAX_DEPTH + 1].join("/");
    // A ustar name holds 100 bytes; a deeper path needs a long name the crate reads the same way.
    let mut long = Vec::new();
    let mut builder = tar::Builder::new(&mut long);
    let mut header = tar::Header::new_gnu();
    header.set_size(0);
    header.set_entry_type(T::Regular);
    builder
        .append_data(&mut header, &deep, std::io::empty())
        .unwrap();
    builder.finish().unwrap();
    drop(builder);
    let result = archive::unpack(long.as_slice(), &folder.path().join("z"), 1 << 20);
    assert!(matches!(result, Err(archive::ArchiveError::Forbidden)));
}

#[tokio::test]
async fn a_bad_folder_leaves_nothing_behind() {
    let fixture = fixture(None, files(), STALL).await;
    let mut archive = Vec::new();
    member(&mut archive, "a", tar::EntryType::Regular, "", b"x");
    member(&mut archive, "../escape", tar::EntryType::Regular, "", b"x");
    let answer = put(
        &fixture.opener,
        "bad",
        EntryKind::Folder,
        &finish(archive),
        false,
    )
    .await;
    assert_eq!(answer.code, Code::BadArchive);
    assert_eq!(fixture.store.list().0.len(), 0);
}

// MARK: Device operations

struct Device {
    answer: Code,
    pulled: Vec<u8>,
    seen: Mutex<Vec<DeviceOperation>>,
}

#[async_trait::async_trait]
impl LeaseDevice for Device {
    async fn run(&self, operation: DeviceOperation, _cancel: CancellationToken) -> Outcome {
        let mut answer = self.answer;
        if let DeviceOperation::PullAppFile {
            destination, limit, ..
        } = &operation
        {
            // Like a real backend, it stops at the limit.
            let body = &self.pulled[..self.pulled.len().min(*limit as usize)];
            std::fs::write(destination, body).unwrap();
            if self.pulled.len() as u64 > *limit {
                answer = Code::TooLarge;
            }
        }
        self.seen.lock().unwrap().push(operation);
        answer.into()
    }
}

#[tokio::test]
async fn device_operations_use_entries_and_pass_refusals_on() {
    let device = Arc::new(Device {
        answer: Code::NeedsApproval,
        pulled: b"pulled".to_vec(),
        seen: Mutex::default(),
    });
    let fixture = fixture(Some(device.clone()), files(), STALL).await;
    assert_eq!(
        put(&fixture.opener, "a.txt", EntryKind::File, b"x", false)
            .await
            .code,
        Code::Ok
    );
    let push = Head::PushApp {
        name: "a.txt".into(),
        app: "dev.tether.Lakeside".into(),
        path: "Documents/a.txt".into(),
    };
    let (_, answer) = ask(&fixture.opener, push).await;
    assert_eq!(answer.code, Code::NeedsApproval);
    assert!(!answer.message.contains("a.txt"));
    let (_, answer) = ask(
        &fixture.opener,
        Head::Install {
            name: "a.txt".into(),
        },
    )
    .await;
    assert_eq!(answer.code, Code::InvalidRequest);
    let (_, answer) = ask(
        &fixture.opener,
        Head::Install {
            name: "missing.apk".into(),
        },
    )
    .await;
    assert_eq!(answer.code, Code::NotFound);
    assert_eq!(device.seen.lock().unwrap().len(), 1);
    // A pulled file lands as an entry only once the device said it is done.
    let pull = Head::PullApp {
        app: "dev.tether.Lakeside".into(),
        path: "Documents/b.txt".into(),
        name: "b.txt".into(),
        replace: false,
    };
    let (_, answer) = ask(&fixture.opener, pull).await;
    assert_eq!(answer.code, Code::NeedsApproval);
    assert_eq!(
        get(&fixture.opener, "b.txt", 0, None).await,
        Err(Code::NotFound)
    );
}

#[tokio::test]
async fn a_pulled_file_cannot_take_more_room_than_was_left() {
    // The volume has 10 bytes above its reserve; the app's file has 20.
    let folder = tempfile::tempdir().unwrap();
    let free: store::FreeSpace = Arc::new(|_: &Path| Ok(MIN_FREE_BYTES + 10));
    let store = Store::new(folder.path().join("lease"), free);
    let device = Arc::new(Device {
        answer: Code::Ok,
        pulled: vec![7; 20],
        seen: Mutex::default(),
    });
    let fixture = fixture_with(store, Some(device.clone()), files(), STALL).await;
    let pull = |name: &str| Head::PullApp {
        app: "dev.tether.Lakeside".into(),
        path: "Documents/big".into(),
        name: name.into(),
        replace: false,
    };
    let (_, answer) = ask(&fixture.opener, pull("big")).await;
    // The limit it met is the volume's free space, and the answer says so.
    assert_eq!(answer.code, Code::VolumeFull, "{answer:?}");
    assert_eq!(fixture.store.list(), (Vec::new(), 0));
    let seen = device.seen.lock().unwrap().clone();
    assert!(
        matches!(&seen[..], [DeviceOperation::PullAppFile { limit: 10, .. }]),
        "{seen:?}"
    );
    // While a pull holds the room, nothing else can take it.
    let held = fixture
        .store
        .reserve_up_to("held", EntryKind::File, false)
        .unwrap();
    assert_eq!(held.size(), 10);
    assert_eq!(
        fixture
            .store
            .reserve("other", EntryKind::File, 1, false)
            .err(),
        Some(Code::VolumeFull)
    );
    assert_eq!(
        fixture
            .store
            .reserve_up_to("other", EntryKind::File, false)
            .err(),
        Some(Code::VolumeFull)
    );
    drop(held);
    // A file that fits lands with its measured size.
    let small = Arc::new(Device {
        answer: Code::Ok,
        pulled: vec![7; 4],
        seen: Mutex::default(),
    });
    let fixture = fixture_with(fixture.store.clone(), Some(small), files(), STALL).await;
    let (_, answer) = ask(&fixture.opener, pull("small")).await;
    assert_eq!((answer.code, answer.size), (Code::Ok, Some(4)));
}

#[tokio::test]
async fn only_a_file_can_be_added_as_media() {
    let device = Arc::new(Device {
        answer: Code::Ok,
        pulled: Vec::new(),
        seen: Mutex::default(),
    });
    let fixture = fixture(Some(device.clone()), files(), STALL).await;
    let answer = put(
        &fixture.opener,
        "Lakeside.app",
        EntryKind::Folder,
        &good_folder(),
        false,
    )
    .await;
    assert_eq!(answer.code, Code::Ok);
    let (_, answer) = ask(
        &fixture.opener,
        Head::AddMedia {
            name: "Lakeside.app".into(),
        },
    )
    .await;
    assert_eq!(answer.code, Code::NotAFile);
    // A part of a folder is no file either.
    assert_eq!(
        get(&fixture.opener, "Lakeside.app", 1, None).await,
        Err(Code::NotAFile)
    );
    // A file named like a folder build.
    let stored = put(&fixture.opener, "Other.app", EntryKind::File, b"x", false).await;
    assert_eq!(stored.code, Code::Ok);
    let (_, answer) = ask(
        &fixture.opener,
        Head::Install {
            name: "Other.app".into(),
        },
    )
    .await;
    assert_eq!(answer.code, Code::NotAFolder);
    assert!(device.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_read_and_a_delete_cannot_interleave() {
    let fixture = fixture(None, files(), STALL).await;
    assert_eq!(
        put(&fixture.opener, "a.txt", EntryKind::File, b"x", false)
            .await
            .code,
        Code::Ok
    );
    // A delete that tries to run between the lookup and the mark finds the store locked.
    let store = fixture.store.clone();
    let deleted = Arc::new(AtomicBool::new(false));
    let flag = deleted.clone();
    store::tests_hook::set_after_lookup(Some(Box::new(move |store| {
        if store::tests_hook::delete_if_unlocked(store, "a.txt") {
            flag.store(true, Ordering::SeqCst);
        }
    })));
    let read = store.read("a.txt");
    store::tests_hook::set_after_lookup(None);
    assert!(read.is_ok());
    assert!(
        !deleted.load(Ordering::SeqCst),
        "the entry was deleted mid-read"
    );
    assert_eq!(store.delete("a.txt").await, Err(Code::Busy));
    drop(read);
    assert_eq!(store.delete("a.txt").await, Ok(()));
}

#[test]
fn a_grant_from_a_newer_hub_keeps_the_features_it_knows() {
    let grant: Grant =
        serde_json::from_str(r#"{"key":"k","allow":["files","teleport","adb"]}"#).unwrap();
    assert_eq!(grant.allow, vec![Feature::Files, Feature::Adb]);
    let message: crate::protocol::HubMessage = serde_json::from_value(serde_json::json!({
        "type": "open_lease_channel",
        "circuit": "c",
        "agent_circuit": "a",
        "allow": ["ports", "teleport"],
    }))
    .unwrap();
    assert!(matches!(
        message,
        crate::protocol::HubMessage::OpenLeaseChannel { allow, .. } if allow == vec![Feature::Ports]
    ));
}

#[tokio::test]
async fn a_physical_device_does_nothing_for_a_lease() {
    let fixture = fixture(None, files(), STALL).await;
    assert_eq!(
        put(&fixture.opener, "a.txt", EntryKind::File, b"x", false)
            .await
            .code,
        Code::Ok
    );
    let (_, answer) = ask(
        &fixture.opener,
        Head::AddMedia {
            name: "a.txt".into(),
        },
    )
    .await;
    assert_eq!(answer.code, Code::Unsupported);
}

// MARK: Scope

#[derive(Default)]
struct Agent {
    released: AtomicBool,
    folder_gone_at_release: Mutex<Option<bool>>,
    watch: Mutex<Option<std::path::PathBuf>>,
    device: Option<Arc<dyn LeaseDevice>>,
    watching_off: bool,
    /// Whether it refuses every call.
    refuses: bool,
}

#[async_trait::async_trait]
impl DeviceAgent for Agent {
    fn allows_watching(&self) -> bool {
        !self.watching_off
    }
    fn start_seconds(&self) -> u64 {
        660
    }
    async fn claim(&self) -> Result<(), ClaimError> {
        Ok(())
    }
    async fn renew(&self) -> bool {
        true
    }
    async fn frame(&self) -> Option<Vec<u8>> {
        None
    }
    async fn call(&self, _request: Request, _cancel: CancellationToken) -> Reply {
        if self.refuses {
            return Reply::Failed {
                message: "Refused.".into(),
            };
        }
        Reply::Done {
            text: "Done.".into(),
        }
    }
    async fn install(&self, _build: &build::Staged, _cancel: CancellationToken) -> Reply {
        Reply::Done {
            text: "Done.".into(),
        }
    }
    async fn release(&self) {
        let gone = self
            .watch
            .lock()
            .unwrap()
            .as_ref()
            .map(|folder| std::fs::read_dir(folder).unwrap().count() == 1);
        *self.folder_gone_at_release.lock().unwrap() = gone;
        self.released.store(true, Ordering::SeqCst);
    }
    fn lease_device(&self) -> Option<Arc<dyn LeaseDevice>> {
        self.device.clone()
    }
}

/// A device whose operations wait until they are let go.
#[derive(Default)]
struct Gate {
    calls: std::sync::atomic::AtomicUsize,
    open: tokio::sync::Notify,
}

#[async_trait::async_trait]
impl LeaseDevice for Gate {
    async fn run(&self, _operation: DeviceOperation, _cancel: CancellationToken) -> Outcome {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.open.notified().await;
        Code::Ok.into()
    }
}

/// A device whose operations take `takes` whatever the cancel says, or never end.
struct Stubborn {
    takes: Option<Duration>,
    cancelled: AtomicBool,
    finished: AtomicBool,
}

#[async_trait::async_trait]
impl LeaseDevice for Stubborn {
    async fn run(&self, _operation: DeviceOperation, cancel: CancellationToken) -> Outcome {
        match self.takes {
            Some(takes) => tokio::time::sleep(takes).await,
            None => std::future::pending().await,
        }
        self.cancelled
            .store(cancel.is_cancelled(), Ordering::SeqCst);
        self.finished.store(true, Ordering::SeqCst);
        Code::Ok.into()
    }
}

/// The hold's next slot, once it has one.
async fn next_slot(registry: &Registry, circuit: &str) -> tokio::sync::oneshot::Sender<Delivery> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(slot) = registry.take_slot(circuit) {
                return slot;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the hold takes a new channel")
}

#[tokio::test]
async fn a_lost_channel_is_replaced_only_once_everything_on_it_ended() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let gate = Arc::new(Gate::default());
    let inner = Arc::new(Agent {
        device: Some(gate.clone()),
        ..Agent::default()
    });
    let agent = registry
        .wrap("circuit".into(), "device".into(), inner.clone())
        .unwrap();
    agent.claim().await.unwrap();
    // A slot taken by a connector that then could not dial leaves the hold free.
    drop(registry.take_slot("circuit").unwrap());
    let (opener, drive) = {
        let (mac, client) = tokio::io::duplex(1 << 20);
        next_slot(&registry, "circuit")
            .await
            .send(Delivery {
                socket: Box::new(mac),
                allow: vec![Feature::Files],
                pool_ports: None,
                permit: None,
            })
            .ok()
            .unwrap();
        let (opener, drive) = mux::client(client.compat(), drop);
        (opener, tokio::spawn(drive))
    };
    assert_eq!(
        put(&opener, "a.txt", EntryKind::File, b"x", false)
            .await
            .code,
        Code::Ok
    );
    // A device operation is under way when the client's connection drops.
    let mut push = opener.open().await.unwrap();
    data::send_head(
        &mut push,
        &Head::PushApp {
            name: "a.txt".into(),
            app: "dev.tether.Lakeside".into(),
            path: "Documents/a.txt".into(),
        },
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while gate.calls.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    drive.abort();
    drop((push, opener));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        registry.take_slot("circuit").is_none(),
        "a second channel while the first one's operation runs"
    );
    gate.open.notify_one();
    let (mac, client) = tokio::io::duplex(1 << 20);
    next_slot(&registry, "circuit")
        .await
        .send(Delivery {
            socket: Box::new(mac),
            allow: vec![Feature::Files],
            pool_ports: None,
            permit: None,
        })
        .ok()
        .unwrap();
    let (opener, drive) = mux::client(client.compat(), drop);
    let _drive = tokio::spawn(drive);
    // The files are still there, and nothing ran again.
    let (_, answer) = ask(&opener, Head::List {}).await;
    assert_eq!(answer.entries.unwrap().len(), 1);
    assert_eq!(gate.calls.load(Ordering::SeqCst), 1);
    assert!(registry.take_slot("circuit").is_none());
    agent.release().await;
    assert!(registry.take_slot("circuit").is_none());
}

/// Why the registry reports `device` as unavailable, if it does.
fn unavailable_reason(registry: &Registry, device: &str) -> Option<String> {
    reason_in_state(registry, device, "booted")
}

/// As [`unavailable_reason`], for a device that says it is in `state`.
fn reason_in_state(registry: &Registry, device: &str, state: &str) -> Option<String> {
    let mut row = row(device, state);
    registry.mark(&mut row);
    row.unavailable_reason
}

fn row(device: &str, state: &str) -> crate::protocol::DeviceSummary {
    crate::protocol::DeviceSummary {
        id: device.into(),
        name: "Test iPhone".into(),
        kind: "simulator".into(),
        platform: "ios".into(),
        os_version: None,
        service_tier: None,
        worker_image: None,
        capabilities: Default::default(),
        state: state.into(),
        session: None,
        start: None,
        model: None,
        unavailable_reason: None,
        lab: None,
        tags: Vec::new(),
        traits: Default::default(),
    }
}

/// Wait up to `limit` for `done`.
async fn until(limit: Duration, done: impl Fn() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + limit;
    while tokio::time::Instant::now() < deadline {
        if done() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    done()
}

fn registry(folder: &Path) -> Arc<Registry> {
    let config = LeaseConfig {
        folder: folder.to_owned(),
        features: vec![Feature::Files],
        ports: None,
        keep_free: MIN_FREE_BYTES,
    };
    Registry::open_with(&config, plenty(), STALL).unwrap()
}

/// As [`registry`], which gives a hold's cleanup only a moment before it quarantines the device.
fn hasty_registry(folder: &Path) -> Arc<Registry> {
    let mut registry = registry(folder);
    Arc::get_mut(&mut registry).unwrap().cleanup_limit = Duration::from_millis(100);
    registry
}

async fn deliver(registry: &Registry, circuit: &str) -> (mux::Opener, tokio::task::JoinHandle<()>) {
    let (mac, client) = tokio::io::duplex(1 << 20);
    let slot = registry
        .take_slot(circuit)
        .expect("a slot for a claimed hold");
    slot.send(Delivery {
        socket: Box::new(mac),
        allow: registry.narrow(&[Feature::Files, Feature::Adb]),
        pool_ports: None,
        permit: None,
    })
    .ok()
    .unwrap();
    let (opener, drive) = mux::client(client.compat(), drop);
    (opener, tokio::spawn(drive))
}

/// The wrapped agent answers for its Mac: a default here would open the live view of a Mac whose
/// owner turned it off.
#[tokio::test]
async fn a_tracked_hold_keeps_what_the_mac_says_about_watching_and_starts() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    for watching_off in [false, true] {
        let inner = Arc::new(Agent {
            watching_off,
            ..Agent::default()
        });
        let agent = registry
            .wrap("circuit".into(), "device".into(), inner)
            .unwrap();
        assert_eq!(agent.allows_watching(), !watching_off);
        assert_eq!(agent.start_seconds(), 660);
    }
}

#[tokio::test]
async fn files_are_deleted_before_the_device_is_released() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let inner = Arc::new(Agent::default());
    *inner.watch.lock().unwrap() = Some(registry.session_folder().to_owned());
    let agent = registry
        .wrap("circuit".into(), "device".into(), inner.clone())
        .unwrap();
    assert!(
        registry.take_slot("circuit").is_none(),
        "no slot before the claim"
    );
    agent.claim().await.unwrap();
    let (opener, _drive) = deliver(&registry, "circuit").await;
    // One channel per hold.
    assert!(registry.take_slot("circuit").is_none());
    assert_eq!(
        put(&opener, "a.txt", EntryKind::File, b"x", false)
            .await
            .code,
        Code::Ok
    );
    // The release must also collect an entry that committed before its answer was lost.
    interruption::upload_without_reading_the_answer(&opener).await;
    // A transfer in progress when the hold ends.
    let (mut stream, answer) = ask(
        &opener,
        Head::Put {
            name: "b.txt".into(),
            kind: EntryKind::File,
            size: 100,
            replace: false,
        },
    )
    .await;
    assert_eq!(answer.code, Code::Ready);
    stream.write_u32(1).await.unwrap();
    stream.write_all(b"a").await.unwrap();
    stream.flush().await.unwrap();
    agent.release().await;
    assert!(inner.released.load(Ordering::SeqCst));
    // Only the lock file was left in the session folder when the device went.
    assert_eq!(*inner.folder_gone_at_release.lock().unwrap(), Some(true));
    assert!(!registry.is_quarantined("device"));
    // The channel is gone with the hold.
    assert!(opener.open().await.is_err() || ask_fails(&opener).await);
}

async fn ask_fails(opener: &mux::Opener) -> bool {
    let Ok(mut stream) = opener.open().await else {
        return true;
    };
    data::send_head(&mut stream, &Head::List {}).await.is_err()
        || data::receive_head::<Answer>(&mut stream, Duration::from_secs(2))
            .await
            .is_err()
}

#[tokio::test(start_paused = true)]
async fn a_failed_cleanup_quarantines_the_device() {
    let _obeying = tether_scratch::obey_permissions();
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let inner = Arc::new(Agent::default());
    let agent = registry
        .wrap("circuit".into(), "device".into(), inner.clone())
        .unwrap();
    agent.claim().await.unwrap();
    let (opener, _drive) = deliver(&registry, "circuit").await;
    let mut archive = Vec::new();
    member(&mut archive, "d/f", tar::EntryType::Regular, "", b"x");
    assert_eq!(
        put(&opener, "stuck", EntryKind::Folder, &finish(archive), false)
            .await
            .code,
        Code::Ok
    );
    // Something outside Tether's control keeps the folder from being emptied.
    let lease = std::fs::read_dir(registry.session_folder())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_dir())
        .unwrap();
    let locked = lease.join("stuck/d");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
    agent.release().await;
    assert!(inner.released.load(Ordering::SeqCst));
    assert!(registry.is_quarantined("device"));
    let mut row = crate::protocol::DeviceSummary {
        id: "device".into(),
        name: "Test iPhone".into(),
        kind: "simulator".into(),
        platform: "ios".into(),
        os_version: None,
        service_tier: None,
        worker_image: None,
        capabilities: Default::default(),
        state: "booted".into(),
        session: None,
        start: None,
        model: None,
        unavailable_reason: None,
        lab: None,
        tags: Vec::new(),
        traits: Default::default(),
    };
    registry.mark(&mut row);
    assert_eq!(row.state, "unavailable");
    assert_eq!(row.unavailable_reason.as_deref(), Some(QUARANTINED));
    assert!(
        registry
            .wrap("next".into(), "device".into(), Arc::new(Agent::default()))
            .is_none()
    );
    // Once the cause is gone, a later try deletes the files and lifts the quarantine.
    let changed = Arc::new(tokio::sync::Notify::new());
    registry.notify_on_change(&changed);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        until(Duration::from_secs(10), || !registry
            .is_quarantined("device"))
        .await
    );
    tokio::time::timeout(Duration::from_secs(1), changed.notified())
        .await
        .expect("the hub hears that the device is back");
    assert!(!lease.exists());
    assert!(
        registry
            .wrap("next".into(), "device".into(), Arc::new(Agent::default()))
            .is_some()
    );
}

#[tokio::test]
async fn leftovers_of_a_crashed_run_are_removed_and_a_live_run_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let crashed = folder.path().join("0123");
    std::fs::create_dir_all(crashed.join("lease")).unwrap();
    std::fs::write(crashed.join("lease/a.txt"), b"x").unwrap();
    std::fs::write(crashed.join(".lock"), b"").unwrap();
    let live = registry(folder.path());
    let again = registry(folder.path());
    assert!(!crashed.exists());
    assert!(live.session_folder().exists());
    assert!(again.session_folder().exists());
    drop(live);
    let third = registry(folder.path());
    // Two live session folders and the lease folder's own lock file.
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 3);
    drop((again, third));
}

#[tokio::test]
async fn an_old_hub_forwarding_the_request_is_told_so() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let agent = registry
        .wrap(
            "circuit".into(),
            "device".into(),
            Arc::new(Agent::default()),
        )
        .unwrap();
    let reply = agent
        .call(
            Request {
                tool: TOOL.into(),
                arguments: Default::default(),
            },
            CancellationToken::new(),
        )
        .await;
    assert!(matches!(reply, Reply::Failed { message } if message == OLD_HUB));
}

#[test]
fn the_wire_shapes_are_stable() {
    let head = Head::Put {
        name: "a".into(),
        kind: EntryKind::Folder,
        size: 3,
        replace: false,
    };
    assert_eq!(
        serde_json::to_string(&head).unwrap(),
        r#"{"op":"put","name":"a","kind":"folder","size":3,"replace":false}"#
    );
    assert!(serde_json::from_str::<Head>(r#"{"op":"list","extra":1}"#).is_err());
    let answer: Answer = serde_json::from_str(r#"{"code":"later_code","message":"x"}"#).unwrap();
    assert_eq!(answer.code, Code::Unknown);
    let message =
        r#"{"type":"open_lease_channel","circuit":"c","agent_circuit":"a","allow":["files"]}"#;
    assert!(matches!(
        serde_json::from_str::<crate::HubMessage>(message).unwrap(),
        crate::HubMessage::OpenLeaseChannel { .. }
    ));
}

/// A hold whose operation on the device is under way, with a device that takes `takes`.
async fn hold_with_operation(
    folder: &Path,
    takes: Option<Duration>,
) -> (
    Arc<Registry>,
    Arc<Agent>,
    Arc<Stubborn>,
    Arc<dyn DeviceAgent>,
    mux::Opener,
) {
    let registry = registry(folder);
    let device = Arc::new(Stubborn {
        takes,
        cancelled: AtomicBool::new(false),
        finished: AtomicBool::new(false),
    });
    let (inner, agent, opener) = start_operation(&registry, device.clone()).await;
    (registry, inner, device, agent, opener)
}

/// A hold of `registry` whose operation on `device` is under way.
async fn start_operation(
    registry: &Arc<Registry>,
    device: Arc<dyn LeaseDevice>,
) -> (Arc<Agent>, Arc<dyn DeviceAgent>, mux::Opener) {
    let inner = Arc::new(Agent {
        device: Some(device),
        ..Agent::default()
    });
    let agent = registry
        .wrap("circuit".into(), "device".into(), inner.clone())
        .unwrap();
    agent.claim().await.unwrap();
    let (opener, drive) = deliver(registry, "circuit").await;
    std::mem::forget(drive);
    assert_eq!(
        put(&opener, "a.txt", EntryKind::File, b"x", false)
            .await
            .code,
        Code::Ok
    );
    let mut push = opener.open().await.unwrap();
    data::send_head(
        &mut push,
        &Head::PushApp {
            name: "a.txt".into(),
            app: "dev.tether.Lakeside".into(),
            path: "Documents/a.txt".into(),
        },
    )
    .await
    .unwrap();
    std::mem::forget(push);
    tokio::time::sleep(Duration::from_millis(100)).await;
    (inner, agent, opener)
}

#[tokio::test(start_paused = true)]
async fn the_hold_waits_for_an_operation_that_outlasts_it() {
    let folder = tempfile::tempdir().unwrap();
    let (registry, inner, device, agent, _opener) =
        hold_with_operation(folder.path(), Some(Duration::from_secs(1))).await;
    agent.release().await;
    // The operation heard the cancel, ended, and only then were the files deleted and the
    // device released.
    assert!(device.finished.load(Ordering::SeqCst));
    assert!(device.cancelled.load(Ordering::SeqCst));
    assert!(inner.released.load(Ordering::SeqCst));
    assert!(!registry.is_quarantined("device"));
}

#[tokio::test(start_paused = true)]
async fn an_operation_that_never_ends_keeps_the_device_from_the_next_holder() {
    let folder = tempfile::tempdir().unwrap();
    let (registry, inner, device, agent, _opener) = hold_with_operation(folder.path(), None).await;
    let started = tokio::time::Instant::now();
    agent.release().await;
    assert!(started.elapsed() < CLEANUP_LIMIT + Duration::from_secs(2));
    assert!(!device.finished.load(Ordering::SeqCst));
    assert!(inner.released.load(Ordering::SeqCst));
    assert!(registry.is_quarantined("device"));
    assert_eq!(
        unavailable_reason(&registry, "device").as_deref(),
        Some(QUARANTINED_RUNNING)
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(registry.is_quarantined("device"));
}

#[tokio::test(start_paused = true)]
async fn a_quarantine_ends_when_the_operation_that_caused_it_ends() {
    let folder = tempfile::tempdir().unwrap();
    let (registry, inner, device, agent, _opener) =
        hold_with_operation(folder.path(), Some(CLEANUP_LIMIT + Duration::from_secs(1))).await;
    let changed = Arc::new(tokio::sync::Notify::new());
    registry.notify_on_change(&changed);
    agent.release().await;
    assert!(inner.released.load(Ordering::SeqCst));
    assert!(!device.finished.load(Ordering::SeqCst));
    assert_eq!(
        unavailable_reason(&registry, "device").as_deref(),
        Some(QUARANTINED_RUNNING)
    );
    tokio::time::timeout(Duration::from_secs(1), changed.notified())
        .await
        .expect("the hub hears of the quarantine");
    assert!(
        until(Duration::from_secs(5), || !registry
            .is_quarantined("device"))
        .await
    );
    assert!(device.finished.load(Ordering::SeqCst));
    tokio::time::timeout(Duration::from_secs(1), changed.notified())
        .await
        .expect("the hub hears that the device is back");
    // The hold's files went before the quarantine was lifted.
    let left: Vec<_> = std::fs::read_dir(registry.session_folder())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, vec![std::ffi::OsString::from(".lock")]);
    assert_eq!(unavailable_reason(&registry, "device"), None);
}

#[test]
fn registries_that_start_together_keep_each_others_folders() {
    let folder = tempfile::tempdir().unwrap();
    let starts: Vec<_> = (0..16)
        .map(|_| {
            let folder = folder.path().to_owned();
            std::thread::spawn(move || registry(&folder))
        })
        .collect();
    let registries: Vec<_> = starts
        .into_iter()
        .map(|start| start.join().unwrap())
        .collect();
    for registry in &registries {
        let session = registry.session_folder();
        assert!(session.is_dir());
        let lock = std::fs::File::open(session.join(".lock")).unwrap();
        assert!(
            rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_err(),
            "every session folder is still locked by its registry"
        );
    }
    // The lease folder's own lock file is not taken for a leftover.
    drop(registries);
    let again = registry(folder.path());
    assert!(folder.path().join(".registry.lock").exists());
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
    drop(again);
}

#[tokio::test]
async fn a_channel_request_waits_for_the_slot_and_not_past_the_hold() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    assert!(registry.wait_slot("unknown").await.is_none());
    let gate = Arc::new(Gate::default());
    let inner = Arc::new(Agent {
        device: Some(gate.clone()),
        ..Agent::default()
    });
    let agent = registry
        .wrap("circuit".into(), "device".into(), inner.clone())
        .unwrap();
    agent.claim().await.unwrap();
    let (opener, drive) = deliver(&registry, "circuit").await;
    assert_eq!(
        put(&opener, "a.txt", EntryKind::File, b"x", false)
            .await
            .code,
        Code::Ok
    );
    let mut push = opener.open().await.unwrap();
    data::send_head(
        &mut push,
        &Head::PushApp {
            name: "a.txt".into(),
            app: "dev.tether.Lakeside".into(),
            path: "Documents/a.txt".into(),
        },
    )
    .await
    .unwrap();
    assert!(
        until(Duration::from_secs(5), || gate.calls.load(Ordering::SeqCst)
            == 1)
        .await
    );
    // The client's channel closes while its operation still runs on the device.
    drive.abort();
    drop((push, opener));
    let waiting = {
        let registry = registry.clone();
        tokio::spawn(async move { registry.wait_slot("circuit").await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!waiting.is_finished(), "no slot while the operation runs");
    gate.open.notify_one();
    let slot = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap();
    assert!(slot.is_some(), "the slot once the operation ended");
    drop(slot);
    // A request waiting when the hold ends gives up at once.
    let (opener, drive) = {
        let (mac, client) = tokio::io::duplex(1 << 20);
        next_slot(&registry, "circuit")
            .await
            .send(Delivery {
                socket: Box::new(mac),
                allow: vec![Feature::Files],
                pool_ports: None,
                permit: None,
            })
            .ok()
            .unwrap();
        let (opener, drive) = mux::client(client.compat(), drop);
        (opener, tokio::spawn(drive))
    };
    let waiting = {
        let registry = registry.clone();
        tokio::spawn(async move { registry.wait_slot("circuit").await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    let started = std::time::Instant::now();
    agent.release().await;
    let slot = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap();
    assert!(slot.is_none());
    assert!(started.elapsed() < SLOT_WAIT);
    drop((opener, drive));
}

#[tokio::test]
async fn a_long_operation_says_it_is_still_working() {
    let device = Arc::new(Stubborn {
        takes: Some(Duration::from_millis(300)),
        cancelled: AtomicBool::new(false),
        finished: AtomicBool::new(false),
    });
    let fixture = fixture(
        Some(device.clone()),
        vec![Feature::Files],
        Duration::from_secs(5),
    )
    .await;
    assert_eq!(
        put(&fixture.opener, "a.txt", EntryKind::File, b"x", false)
            .await
            .code,
        Code::Ok
    );
    let (mut stream, first) = ask(
        &fixture.opener,
        Head::AddMedia {
            name: "a.txt".into(),
        },
    )
    .await;
    assert_eq!(first.code, Code::Working);
    let mut last = first;
    while last.code == Code::Working {
        last = data::receive_head(&mut stream, Duration::from_secs(5))
            .await
            .unwrap();
    }
    assert_eq!(last.code, Code::Ok);
    assert!(device.finished.load(Ordering::SeqCst));
}

async fn until_answered(stream: &mut mux::Stream, mut last: Answer) -> Answer {
    while last.code == Code::Working {
        last = data::receive_head(stream, Duration::from_secs(5))
            .await
            .unwrap();
    }
    last
}

#[tokio::test]
async fn a_second_operation_on_the_device_waits_for_the_first() {
    let gate = Arc::new(Gate::default());
    let fixture = fixture(
        Some(gate.clone()),
        vec![Feature::Files],
        Duration::from_secs(5),
    )
    .await;
    for name in ["a.png", "b.png"] {
        let answer = put(&fixture.opener, name, EntryKind::File, b"x", false).await;
        assert_eq!(answer.code, Code::Ok);
    }
    let add = |name: &str| Head::AddMedia { name: name.into() };
    let (mut first, answer) = ask(&fixture.opener, add("a.png")).await;
    assert_eq!(answer.code, Code::Working);
    let (_, second) = ask(&fixture.opener, add("b.png")).await;
    assert_eq!(second.code, Code::Busy);
    assert_eq!(second.message, server::DEVICE_BUSY);
    gate.open.notify_one();
    assert_eq!(until_answered(&mut first, answer).await.code, Code::Ok);
    let (mut third, answer) = ask(&fixture.opener, add("b.png")).await;
    gate.open.notify_one();
    assert_eq!(until_answered(&mut third, answer).await.code, Code::Ok);
}

#[tokio::test]
async fn an_install_counts_when_it_starts_and_again_when_it_ends() {
    let device = Arc::new(Stubborn {
        takes: Some(Duration::from_millis(300)),
        cancelled: AtomicBool::new(false),
        finished: AtomicBool::new(false),
    });
    let fixture = fixture(Some(device), vec![Feature::Files], Duration::from_secs(5)).await;
    let answer = put(&fixture.opener, "a.apk", EntryKind::File, b"x", false).await;
    assert_eq!(answer.code, Code::Ok);
    let count = || fixture.installs.load(Ordering::SeqCst);
    assert_eq!(count(), 0);
    let (mut stream, answer) = ask(
        &fixture.opener,
        Head::Install {
            name: "a.apk".into(),
        },
    )
    .await;
    assert_eq!(answer.code, Code::Working);
    // A receipt the circuit takes now sees one install; the one that ends later changes it.
    assert_eq!(count(), 1);
    assert_eq!(until_answered(&mut stream, answer).await.code, Code::Ok);
    assert_eq!(count(), 2);
}

// MARK: Races and limits between holds

#[test]
fn a_new_entry_survives_the_slow_delete_of_the_old_one() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().join("lease"), plenty());
        let write = async |bytes: &[u8]| {
            let room = store
                .reserve("a", EntryKind::File, bytes.len() as u64, false)
                .unwrap();
            std::fs::write(room.path(), bytes).unwrap();
            room.commit(bytes.len() as u64).await.unwrap();
        };
        write(b"old").await;
        // The Mac is busy: nothing gets to remove files yet.
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let busy = tokio::task::spawn_blocking(move || wait.recv());
        let deleting = {
            let store = store.clone();
            tokio::spawn(async move { store.delete("a").await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(store.read("a").is_err());
        write(b"new").await;
        go.send(()).unwrap();
        busy.await.unwrap().unwrap();
        deleting.await.unwrap().unwrap();
        let (_, path, _hold) = store.read("a").unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"new");
    });
}

#[tokio::test]
async fn a_folder_of_tiny_files_leaves_the_free_space_too() {
    const MIB: u64 = 1024 * 1024;
    let folder = tempfile::tempdir().unwrap();
    let free: store::FreeSpace = Arc::new(|_: &Path| Ok(MIN_FREE_BYTES + 64 * MIB));
    let store = Store::new(folder.path().join("lease"), free);
    // 20 MiB of archive may hold 20,000 files, each a block of the volume.
    assert_eq!(
        store
            .reserve("many", EntryKind::Folder, 20 * MIB, false)
            .err(),
        Some(Code::VolumeFull)
    );
    drop(
        store
            .reserve("one", EntryKind::File, 20 * MIB, false)
            .unwrap(),
    );
    // A folder in progress keeps that room from others, and gives it back.
    let small = store
        .reserve("small", EntryKind::Folder, MIB, false)
        .unwrap();
    assert_eq!(
        store.reserve("big", EntryKind::File, 56 * MIB, false).err(),
        Some(Code::VolumeFull)
    );
    std::fs::create_dir(small.path()).unwrap();
    small.commit(0).await.unwrap();
    drop(
        store
            .reserve("big", EntryKind::File, 64 * MIB, false)
            .unwrap(),
    );
}

#[tokio::test]
async fn a_hold_asked_for_before_the_quarantine_is_refused_too() {
    let folder = tempfile::tempdir().unwrap();
    let registry = hasty_registry(folder.path());
    let never = Arc::new(Stubborn {
        takes: None,
        cancelled: AtomicBool::new(false),
        finished: AtomicBool::new(false),
    });
    let (_inner, agent, _opener) = start_operation(&registry, never).await;
    // The hub already asked for the next hold when the last one ends.
    let next = registry
        .wrap("next".into(), "device".into(), Arc::new(Agent::default()))
        .unwrap();
    agent.release().await;
    match next.claim().await {
        Err(ClaimError::Refused(reason)) => assert_eq!(reason, QUARANTINED_RUNNING),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(registry.take_slot("next").is_none());
    next.release().await;
    assert!(registry.is_quarantined("device"));
}

#[tokio::test]
async fn a_replaced_link_keeps_the_quarantine() {
    let folder = tempfile::tempdir().unwrap();
    let first = hasty_registry(folder.path());
    let gate = Arc::new(Gate::default());
    let (_inner, agent, _opener) = start_operation(&first, gate.clone()).await;
    // The program starts its next link while the last one still ends its holds.
    let second = registry(folder.path());
    let changed = Arc::new(tokio::sync::Notify::new());
    second.notify_on_change(&changed);
    agent.release().await;
    drop((agent, first));
    assert_eq!(
        unavailable_reason(&second, "device").as_deref(),
        Some(QUARANTINED_RUNNING)
    );
    tokio::time::timeout(Duration::from_secs(1), changed.notified())
        .await
        .expect("the new link's hub hears of the quarantine");
    gate.open.notify_one();
    assert!(
        until(Duration::from_secs(5), || !second.is_quarantined("device")).await,
        "the device comes back on the new link"
    );
    tokio::time::timeout(Duration::from_secs(1), changed.notified())
        .await
        .expect("the new link's hub hears that the device is back");
}

#[tokio::test]
async fn a_hub_that_never_answers_the_dial_gives_the_slot_back() {
    let folder = tempfile::tempdir().unwrap();
    let registry = registry(folder.path());
    let agent = registry
        .wrap(
            "circuit".into(),
            "device".into(),
            Arc::new(Agent::default()),
        )
        .unwrap();
    agent.claim().await.unwrap();
    // It takes the connection and says nothing.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let dialer =
        crate::dial::Dialer::new(crate::dial::HubAddress::parse(&origin).unwrap()).unwrap();
    let dialed = tokio::time::timeout(
        Duration::from_secs(5),
        registry.slot_and_dial(
            "circuit",
            Duration::from_millis(300),
            dialer.open("/circuit", "token"),
        ),
    )
    .await
    .expect("the dial ends at its limit");
    assert!(dialed.is_none());
    assert!(
        tokio::time::timeout(Duration::from_secs(1), registry.wait_slot("circuit"))
            .await
            .expect("the hold takes the next channel at once")
            .is_some()
    );
    agent.release().await;
}
