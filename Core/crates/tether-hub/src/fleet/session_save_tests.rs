use super::*;

#[test]
fn logs_when_sign_ins_cannot_be_saved_and_when_they_can_again() {
    let folder = tempfile::tempdir().unwrap();
    let shared = Shared::new(
        StateDir::open(folder.path()).unwrap(),
        History::open(folder.path(), now()).unwrap(),
        OriginPolicy::new(None),
        HashSet::new(),
        None,
        FleetRules::default(),
    )
    .unwrap();
    let sign_in = || shared.open_session("key".into(), Duration::from_secs(3600), 10);

    let (_, lines) = crate::capture_log(|| {
        let _full = crate::store::fail_writes(libc::ENOSPC);
        // The sign-in itself works; only saving it fails, once logged and then left out.
        let cookie = sign_in();
        assert!(lock(&shared.sessions).contains_key(&secrets::hash(&cookie)));
        sign_in();
    });
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    assert!(
        line.starts_with("could not save the members' sessions:"),
        "{line}"
    );
    assert!(line.contains("sessions.json"), "{line}");
    assert!(
        line.contains(&folder.path().display().to_string()),
        "{line}"
    );
    assert!(line.contains("full"), "{line}");
    assert!(line.contains("sign in again after a restart"), "{line}");

    let (_, lines) = crate::capture_log(sign_in);
    assert_eq!(
        lines,
        ["saved the members' sessions again: sign-ins from now on survive a restart"]
    );
    let (_, lines) = crate::capture_log(sign_in);
    assert!(lines.is_empty(), "{lines:?}");
}

#[test]
fn saves_unsaved_sign_ins_once_the_folder_takes_writes_again() {
    let folder = tempfile::tempdir().unwrap();
    let shared = Shared::new(
        StateDir::open(folder.path()).unwrap(),
        History::open(folder.path(), now()).unwrap(),
        OriginPolicy::new(None),
        HashSet::new(),
        None,
        FleetRules::default(),
    )
    .unwrap();
    let saved = || {
        StateDir::open_to_read(folder.path())
            .unwrap()
            .load_sessions()
            .unwrap()
            .len()
    };
    let (_, lines) = crate::capture_log(|| {
        let _full = crate::store::fail_writes(libc::ENOSPC);
        shared.open_session("key".into(), Duration::from_secs(3600), 10);
        // Still full: the hub does not try again at every tick.
        shared.sweep();
    });
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(saved(), 0);

    // Space is back, and nobody signs in or out: the hub saves by itself once its wait is over.
    let (_, lines) = crate::capture_log(|| shared.sweep());
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(saved(), 0);
    shared.sessions_retry_at.store(now(), Ordering::Relaxed);
    let (_, lines) = crate::capture_log(|| shared.sweep());
    assert_eq!(
        lines,
        ["saved the members' sessions again: sign-ins from now on survive a restart"]
    );
    assert_eq!(saved(), 1);
    let (_, lines) = crate::capture_log(|| shared.sweep());
    assert!(lines.is_empty(), "{lines:?}");
}
