use super::*;
use flate2::Compression;
use flate2::write::GzEncoder;
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::os::unix::fs::symlink;
use std::time::Duration;

const VERSION: &str = "1.2.3";
const SCRIPT: &[u8] = b"#!/bin/sh\necho tether-fleet 1.2.3\n";
const ARM_SCRIPT: &[u8] = b"#!/bin/sh\n# arm64\necho tether-fleet 1.2.3\n";
const ARCHES: [&str; 2] = ["x86_64", "aarch64"];

fn archive(items: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for &(path, kind, bytes) in items {
        let mut header = tar::Header::new_ustar();
        header.set_path(path).unwrap();
        header.set_entry_type(kind);
        if kind.is_symlink() {
            header.set_link_name("../web").unwrap();
        }
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append(&header, bytes).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

/// The key the tests' releases are signed with. The real one never leaves its keychain.
fn key() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap()
}

pub(super) fn public_key() -> Vec<u8> {
    key().public_key().as_ref().to_vec()
}

/// What `SHA256SUMS.sig` holds for `list`.
fn signature(list: &str) -> String {
    format!("{}\n", STANDARD.encode(key().sign(list.as_bytes())))
}

fn assets() -> (String, Vec<u8>) {
    use tar::EntryType::Regular;
    let bytes = archive(&[
        ("LICENSE", Regular, b"license"),
        ("bin/tether-fleet", Regular, b"launcher"),
        ("web/dashboard/ui.js", Regular, b"dashboard"),
        ("x64/bin", tar::EntryType::Directory, b""),
        ("x64/RUST-NOTICES.txt", Regular, b"notices"),
        ("x64/web", tar::EntryType::Symlink, b""),
        ("x64/bin/tether-hub", Regular, b"hub"),
        ("x64/bin/tether-fleet", Regular, SCRIPT),
        ("arm64/bin/tether-fleet", Regular, ARM_SCRIPT),
    ]);
    let hash = format!("{:x}", Sha256::digest(&bytes));
    let sums = format!("{hash}  tether-1.2.3-linux.tar.gz\n");
    (sums, bytes)
}

/// Exercise the release workflow's actual tar layout and size limits on both native runners.
#[test]
#[ignore = "requires TETHER_LINUX_RELEASE pointing to the assembled release directory"]
fn stage_the_assembled_linux_release() {
    let dir = PathBuf::from(std::env::var_os("TETHER_LINUX_RELEASE").unwrap());
    let version = Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
    let archive = format!("tether-{version}-linux.tar.gz");
    let temp = tempfile::tempdir().unwrap();
    let folder = Folder::at(temp.path().join("updates"));
    folder.open().unwrap();
    // CI assembles the archive before release signing. Sign its actual
    // checksum list in memory with the same test key as the other fixtures.
    let sums = fs::read_to_string(dir.join(format!("{archive}.sha256"))).unwrap();
    let proof = signature(&sums);
    let fetch = |url: &str, limit: usize| {
        let name = url.rsplit('/').next()?;
        let bytes = match name {
            SUMS => sums.as_bytes().to_vec(),
            SIGNATURE => proof.as_bytes().to_vec(),
            _ => {
                assert_eq!(name, archive);
                fs::read(dir.join(name)).unwrap()
            }
        };
        assert!(bytes.len() <= limit);
        Some(bytes)
    };
    assert_eq!(newest(&fetch), Ok(version));
    stage(&folder, version, std::env::consts::ARCH, &fetch).unwrap();
}

#[test]
fn the_same_release_stages_only_the_native_worker() {
    let temp = tempfile::tempdir().unwrap();
    let folder = Folder::at(temp.path().join("updates"));
    folder.open().unwrap();
    let (list, archive) = assets();
    let version = Version::parse(VERSION).unwrap();
    let destination = temp.path().join("tether-fleet");
    let other = temp.path().join("tether");
    fs::write(&other, "unrelated").unwrap();
    for arch in ARCHES {
        let fetch = |url: &str, limit| {
            let base = "https://github.com/ldakhoa/tether/releases/download/v1.2.3";
            if url == format!("{base}/SHA256SUMS") {
                assert_eq!(limit, LIST_BYTES);
                Some(list.as_bytes().to_vec())
            } else if url == format!("{base}/SHA256SUMS.sig") {
                assert_eq!(limit, SIGNATURE_BYTES);
                Some(signature(&list).into_bytes())
            } else {
                assert_eq!(url, format!("{base}/tether-1.2.3-linux.tar.gz"));
                assert_eq!(limit, ARCHIVE_BYTES);
                Some(archive.clone())
            }
        };
        fs::write(&destination, b"old").unwrap();
        let digest = stage(&folder, version, arch, &fetch).unwrap();
        assert_eq!(fs::read(&destination).unwrap(), b"old");
        install(&folder, &destination, digest).unwrap();
        assert_eq!(
            fs::read(&destination).unwrap(),
            if arch == "aarch64" {
                ARM_SCRIPT
            } else {
                SCRIPT
            }
        );
        assert_eq!(
            fs::metadata(&destination).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(fs::read(&other).unwrap(), b"unrelated");
        assert!(!staged(&folder).exists());
    }
    assert_eq!(
        stage(&folder, version, "other", &|_, _| panic!()),
        Err(Reason::UnknownInstall)
    );
    assert_eq!(
        newest(&|url, _| {
            let latest = "https://github.com/ldakhoa/tether/releases/latest/download";
            if url == format!("{latest}/SHA256SUMS.sig") {
                return Some(signature(&list).into_bytes());
            }
            assert_eq!(url, format!("{latest}/SHA256SUMS"));
            Some(list.as_bytes().to_vec())
        }),
        Ok(version)
    );
}

#[test]
fn bad_releases_and_damage_during_drain_leave_the_installed_program_alone() {
    let temp = tempfile::tempdir().unwrap();
    let folder = Folder::at(temp.path().join("updates"));
    folder.open().unwrap();
    let (list, archive) = assets();
    let version = Version::parse(VERSION).unwrap();
    let destination = temp.path().join("tether-fleet");
    fs::write(&destination, "old").unwrap();
    let attempt = |sums: &str, bytes: &[u8]| {
        stage(&folder, version, ARCHES[0], &|url, _| {
            Some(if url.ends_with("/SHA256SUMS") {
                sums.as_bytes().to_vec()
            } else if url.ends_with("/SHA256SUMS.sig") {
                signature(sums).into_bytes()
            } else {
                bytes.to_vec()
            })
        })
    };
    let invalid = Err(Reason::InvalidRelease);
    assert_eq!(attempt(&list, b"damaged"), invalid);
    assert_eq!(attempt(&list.replace(VERSION, "1.2.4"), &archive), invalid);
    assert_eq!(attempt(&list.repeat(2), &archive), invalid);
    let wrong_program = self::archive(&[(
        "x64/bin/tether-fleet",
        tar::EntryType::Regular,
        b"#!/bin/sh\necho other-program 1.2.3\n",
    )]);
    let wrong_hash = format!("{:x}", Sha256::digest(&wrong_program));
    assert_eq!(
        attempt(&list.replace(&list[..64], &wrong_hash), &wrong_program),
        invalid
    );
    assert_eq!(
        attempt(&list.replace("-linux.", "-darwin."), &archive),
        Err(Reason::VersionUnavailable)
    );
    assert_eq!(attempt("no checksum", &archive), invalid);
    assert_eq!(
        stage(&folder, version, ARCHES[0], &|_, _| None),
        Err(Reason::ReleaseUnavailable)
    );
    assert!(!staged(&folder).exists());
    let digest = attempt(&list, &archive).unwrap();
    fs::write(staged(&folder), "changed").unwrap();
    assert_eq!(
        install(&folder, &destination, digest),
        Err(Reason::InvalidRelease)
    );
    fs::remove_file(staged(&folder)).unwrap();
    symlink(&destination, staged(&folder)).unwrap();
    assert_eq!(
        install(&folder, &destination, digest),
        Err(Reason::InvalidRelease)
    );
    assert_eq!(fs::read(&destination).unwrap(), b"old");
}

#[test]
fn a_release_is_installed_only_with_the_release_keys_signature_of_its_checksums() {
    let temp = tempfile::tempdir().unwrap();
    let folder = Folder::at(temp.path().join("updates"));
    folder.open().unwrap();
    let (list, archive) = assets();
    let version = Version::parse(VERSION).unwrap();
    // What `SHA256SUMS.sig` holds, or None for a release that has none.
    let attempt = |sums: &str, signature: Option<&[u8]>| {
        let fetch = |url: &str, _| {
            if url.ends_with("/SHA256SUMS") {
                Some(sums.as_bytes().to_vec())
            } else if url.ends_with("/SHA256SUMS.sig") {
                signature.map(<[u8]>::to_vec)
            } else {
                Some(archive.clone())
            }
        };
        (
            stage(&folder, version, ARCHES[0], &fetch).map(|_| ()),
            newest(&fetch).map(|_| ()),
        )
    };
    let right = signature(&list);
    assert_eq!(attempt(&list, Some(right.as_bytes())), (Ok(()), Ok(())));
    assert_eq!(
        attempt(&list, Some(right.trim_end().as_bytes())),
        (Ok(()), Ok(()))
    );
    let _ = fs::remove_file(staged(&folder));

    // A release that has no signature yet is not there to install.
    let missing = Err(Reason::ReleaseUnavailable);
    assert_eq!(attempt(&list, None), (missing, missing));

    // Whoever can replace the release's files can make checksums that match their archive,
    // but not the signature of those checksums.
    let invalid = Err(Reason::InvalidRelease);
    let theirs = self::archive(&[("bin/tether-fleet", tar::EntryType::Regular, SCRIPT)]);
    let changed = list.replace(&list[..64], &format!("{:x}", Sha256::digest(&theirs)));
    let other_key = Ed25519KeyPair::from_seed_unchecked(&[8; 32]).unwrap();
    let other = STANDARD.encode(other_key.sign(list.as_bytes()));
    for (sums, signature) in [
        (changed.as_str(), right.as_bytes()),
        (list.as_str(), other.as_bytes()),
        (list.as_str(), b"".as_slice()),
        (list.as_str(), b"not base64".as_slice()),
        (list.as_str(), &right.as_bytes()[..40]),
        (list.as_str(), format!(" {right}").as_bytes()),
    ] {
        assert_eq!(
            attempt(sums, Some(signature)),
            (invalid, invalid),
            "{}",
            String::from_utf8_lossy(signature)
        );
    }
    assert!(!staged(&folder).exists());
}

#[test]
fn the_release_key_is_the_one_the_mac_app_checks_its_updates_against() {
    let project = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../Project.swift");
    let project = fs::read_to_string(project).unwrap();
    assert!(
        project.contains(&format!("\"TETHER_UPDATE_PUBLIC_KEY\": \"{PUBLIC_KEY}\"")),
        "PUBLIC_KEY in release.rs and TETHER_UPDATE_PUBLIC_KEY in Project.swift differ"
    );
    assert_eq!(STANDARD.decode(PUBLIC_KEY).unwrap().len(), 32);
}

#[test]
fn only_one_regular_executable_can_come_out_of_the_archive() {
    use tar::EntryType::{Link, Regular, Symlink};
    let binary = ("x64/bin/tether-fleet", Regular, SCRIPT);
    for items in [
        vec![],
        vec![("bin/tether-fleet", Regular, SCRIPT)],
        vec![("arm64/bin/tether-fleet", Regular, ARM_SCRIPT)],
        vec![binary, binary],
        vec![binary, ("bin/other", Regular, SCRIPT)],
        vec![("x64/bin/tether-fleet", Symlink, b"")],
        vec![("x64/bin/tether-fleet", Link, b"")],
        vec![("x64/bin/tether-fleet", Regular, b"")],
    ] {
        assert_eq!(program(&archive(&items), "x64/bin/tether-fleet"), None);
    }
}

use crate::package::Package;
use crate::state::{LinkNote, now};
use crate::worker::{Ask, Limits, Machine};
use crate::{Noted, Outcome, Stage, launch};
use serde_json::json;
use tether_service::manager::{Live, Ran, System, fake::Fake};
use tether_service::ops::{self, Context, Sign};
use tether_service::unit::{self, Unit};
use tether_service::{Home, Identity, Kind, Platform, Service, files};

fn executable(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    replace(path, bytes).unwrap();
}

#[test]
fn the_user_install_covers_no_other_program_and_refuses_links_and_writable_directories() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let program = home.join(".local/bin/tether-fleet");
    executable(&program, SCRIPT);
    let curl = home.join("usr/bin/curl");
    assert_eq!(Package::linux(&program, &home), Err(Reason::ManagerMissing));
    executable(&curl, SCRIPT);
    fs::set_permissions(&curl, fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(Package::linux(&program, &home), Err(Reason::NotOwned));
    fs::set_permissions(&curl, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(curl.parent().unwrap(), fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(Package::linux(&program, &home), Err(Reason::NotOwned));
    fs::set_permissions(curl.parent().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
    let package = Package::linux(&program, &home).unwrap();
    assert_eq!(package.manager, curl);
    assert!(package.holds(&program));
    assert!(!package.holds(&program.with_file_name("tether")));
    assert!(!package.holds(&home.join(".local/state")));
    assert_eq!(
        Package::linux(&home.join("checkout/bin/tether-fleet"), &home),
        Err(Reason::UnknownInstall)
    );
    let bin = program.parent().unwrap();
    fs::set_permissions(bin, fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(Package::linux(&program, &home), Err(Reason::NotOwned));
    fs::set_permissions(bin, fs::Permissions::from_mode(0o700)).unwrap();
    let other = home.join("elsewhere");
    fs::rename(&program, &other).unwrap();
    symlink(other, &program).unwrap();
    assert_eq!(Package::linux(&program, &home), Err(Reason::NotOwned));
}

/// What the supervisor and the hub say on one pass. The last answer continues.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    Held,
    Free,
    MissingLink,
    MissingStatus,
    Connecting,
}

/// Real update state and archives, a stand-in for systemd and the supervisor's reports.
struct Linux {
    manager: Fake,
    folder: Folder,
    state: PathBuf,
    replies: Vec<Reply>,
    reconnects: bool,
}

impl Linux {
    fn status(&self, pid: u32, held: bool) {
        let restarting = self
            .folder
            .state()
            .unwrap()
            .is_some_and(|state| state.progress.stage == Stage::Restarting);
        let report = json!({
            "pid": pid,
            "targets": [{"baseline": "phone@1"}],
            "slots": [{"baseline":"phone@1", "state": if held { "held" } else { "ready" },
                "hub": if self.reconnects || !restarting { "connected" } else { "failed" }}]
        });
        files::write_private(&self.state, &report.to_string()).unwrap();
    }
}

impl System for Linux {
    fn run(&self, program: &str, words: &[String]) -> Ran {
        if words == ["--version"] {
            return Live.run(program, words);
        }
        self.manager.run(program, words)
    }

    // real-time: the fake manager advances its clock without waiting.
    fn sleep(&self, time: Duration) {
        // real-time: the same simulated clock drives the worker reports.
        self.manager.sleep(time);
        let id = Service::new(Kind::Workers, None).unit_name(&Identity::release());
        if let Some(pid) = self.manager.job(&id).and_then(|job| job.pid) {
            self.status(pid, false);
            if self.folder.state().unwrap().unwrap().progress.stage != Stage::Waiting {
                return;
            }
            let seconds = self.manager.slept.lock().unwrap().as_secs();
            let index = (seconds.saturating_sub(1) as usize).min(self.replies.len() - 1);
            let reply = self.replies[index];
            match reply {
                Reply::MissingLink => {
                    self.folder.remove_link(pid);
                    return;
                }
                Reply::MissingStatus => fs::remove_file(&self.state).unwrap(),
                _ => {}
            }
            self.folder
                .write_link(&LinkNote {
                    pid,
                    connected: true,
                    since: now(),
                    pauses: true,
                    worker: true,
                    noted: (reply != Reply::Connecting).then(|| Noted {
                        id: "a1".to_owned(),
                        holds: Some(u64::from(reply == Reply::Held)),
                    }),
                })
                .unwrap();
        }
    }

    fn uid(&self) -> u32 {
        self.manager.uid()
    }
    fn alive(&self, pid: u32) -> bool {
        self.manager.alive(pid)
    }
}

#[test]
fn a_hub_update_waits_for_the_hold_and_rolls_back_when_the_device_does_not_reconnect() {
    use Reply::*;
    for (replies, reconnects, failure) in [
        (&[Free][..], true, None),
        (&[MissingLink], true, Some(Reason::CannotPause)),
        (&[Held], true, Some(Reason::HoldsRemain)),
        (&[Free], false, Some(Reason::NotJoined)),
        // One agent holds its device longer than the pause timeout. Its single-use
        // worker exits before the next poll. The replacement needs its own reply.
        (&[Held, Held, Held, MissingLink, Free], true, None),
        (
            &[
                Held,
                Held,
                Held,
                MissingLink,
                MissingLink,
                Connecting,
                Connecting,
                Free,
            ],
            true,
            None,
        ),
        (&[Held, Held, Held, MissingStatus, Free], true, None),
        (
            &[Held, Held, Held, MissingLink],
            true,
            Some(Reason::CannotPause),
        ),
        (
            &[Held, Held, Held, Connecting],
            true,
            Some(Reason::CannotPause),
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let program = root.join(".local/bin/tether-fleet");
        executable(&program, b"#!/bin/sh\necho tether-fleet 1.2.2\n");
        let home = Home {
            home: root.clone(),
            config_home: None,
            state_home: None,
        };
        let platform = Platform::Systemd;
        let identity = Identity::release();
        let folder = Folder::of(&home, &identity, platform);
        folder.open().unwrap();
        let _lock = folder.lock().unwrap().unwrap();
        let system = Linux {
            manager: Fake::new(),
            folder: folder.clone(),
            state: root.join("status.json"),
            replies: replies.to_vec(),
            reconnects,
        };
        let context = Context {
            home,
            platform,
            identity,
            system: &system,
            user: "someone".into(),
            command: "tether-fleet service".into(),
        };
        let service = Service::new(Kind::Workers, None);
        let workers = root.join("workers.json");
        let configure =
            |file: serde_json::Value| files::write_private(&workers, &file.to_string()).unwrap();
        let path = context.unit_path(&service);
        let id = context.id(&service);
        let unit = Unit {
            label: id.trim_end_matches(".service").into(),
            kind: Kind::Workers,
            program: program.clone(),
            environment: vec![],
            working_directory: root.clone(),
            arguments: vec![
                "worker".into(),
                "run".into(),
                workers.to_str().unwrap().into(),
            ],
        };
        files::private_folder(path.parent().unwrap()).unwrap();
        files::write_private(&path, &unit::render(platform, &unit).unwrap()).unwrap();
        context.manager().load(&id, &path).unwrap();
        let original = context.manager().query(&id).running().unwrap();
        system.status(original, true);
        let machine = Machine {
            context: &context,
            folder: &folder,
            in_container: false,
            variable: &|name| (name == "HOME").then(|| root.to_string_lossy().into_owned()),
            sign: &|_, _| Ok(Sign::steady()),
            limits: Limits {
                holds: Duration::from_secs(9),
                pause: Duration::from_secs(2),
                answer: Duration::from_secs(10),
                steady: Duration::from_secs(1),
                workers: Duration::from_secs(3),
            },
        };
        let ask = Ask {
            version: Version::parse(VERSION),
            by_hub: Some("a1".into()),
            ..Ask::default()
        };
        // The command must name the exact release over HTTPS and ignore curl configuration.
        let curl = root.join("usr/bin/curl");
        executable(&curl, br#"#!/bin/sh
test "$1" = --disable || exit 2
while [ "$#" -gt 1 ]; do
  if [ "$1" = --max-time ]; then timeout=$2; fi
  shift
done
url=$1
case "$url" in
  https://github.com/ldakhoa/tether/releases/download/v1.2.3/SHA256SUMS) test "$timeout" = 55 && cat SHA256SUMS ;;
  https://github.com/ldakhoa/tether/releases/download/v1.2.3/SHA256SUMS.sig) test "$timeout" = 55 && cat SHA256SUMS.sig ;;
  https://github.com/ldakhoa/tether/releases/download/v1.2.3/tether-1.2.3-linux.tar.gz) test "$timeout" = 600 && cat archive ;;
  *) exit 2 ;;
esac
"#);
        configure(json!({"state": root}));
        assert_eq!(
            machine.plan(&program, &ask, "a1".into()),
            Err((Reason::UpdatedByItsMachine, None))
        );
        assert!(
            machine
                .plan(&program, &Ask::default(), "local".into())
                .is_ok()
        );
        configure(json!({"state": root, "hub_updates": true, "daemon": program}));
        assert_eq!(
            machine.plan(&program, &ask, "a1".into()),
            Err((Reason::UnknownInstall, None))
        );
        configure(json!({"state": root, "hub_updates": true}));
        let state = machine.plan(&program, &ask, "a1".into()).unwrap();
        assert_eq!(state.package.manager, curl);
        let (sums, archive) = assets();
        fs::write(folder.path().join("SHA256SUMS.sig"), signature(&sums)).unwrap();
        fs::write(folder.path().join("SHA256SUMS"), sums).unwrap();
        fs::write(folder.path().join("archive"), archive).unwrap();
        folder.write_state(&state).unwrap();
        let run = |path: &Path| {
            let mut state = folder.state().unwrap().unwrap();
            if state.progress.stage == Stage::Waiting {
                assert_eq!(path, state.copy.as_ref().unwrap().join("bin/tether-fleet"));
                assert!(!path.parent().unwrap().join("curl").exists());
            }
            machine.run(&mut state);
            Ok(())
        };
        launch::guard(&folder, &program, &run, &|_| {
            panic!("updater did not finish")
        });
        let state = folder.state().unwrap().unwrap();
        assert_eq!(state.progress.reason, failure, "{replies:?}: {state:?}");
        assert!(!staged(&folder).exists());
        let running = ops::unchanged(&context, &service).unwrap().program;
        let pid = context.manager().query(&id).running().unwrap();
        assert_eq!(
            pid == original,
            matches!(failure, Some(Reason::CannotPause | Reason::HoldsRemain))
        );
        if failure == Some(Reason::CannotPause) {
            let quiet_from = replies.iter().take_while(|reply| **reply == Held).count() as u64;
            let expected = if quiet_from == 0 {
                2
            } else {
                quiet_from + 1 + 2
            };
            assert_eq!(
                system.manager.slept.lock().unwrap().as_secs(),
                expected,
                "{replies:?}"
            );
        }
        if failure.is_some() {
            assert_eq!(state.progress.outcome, Some(Outcome::Failed));
            assert_eq!(machine.version_at(&running), Version::parse("1.2.2"));
            if failure == Some(Reason::NotJoined) {
                assert_ne!(running, program);
                assert_eq!(machine.version_at(&program), ask.version);
                let retry = machine.plan(&running, &ask, "a2".into()).unwrap();
                assert_eq!(retry.progress.from, Version::parse("1.2.2").unwrap());
                assert_eq!(retry.package.program("tether-fleet"), program);
            } else {
                assert_eq!(running, program);
            }
        } else {
            assert_eq!(state.progress.outcome, Some(Outcome::Updated));
            assert_eq!(running, program);
            assert_eq!(machine.version_at(&running), ask.version);
        }
    }
}
