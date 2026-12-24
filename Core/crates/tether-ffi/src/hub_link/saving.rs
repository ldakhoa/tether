//! A disposable worker whose owner lets the holder of its device save it
//! ([`tether_hub_link::agent::SAVE_BASELINE`]): the checks that need the pool's files, and the
//! record the worker leaves for its supervisor ([`tether_hub_link::baseline::save`]).

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use tether_hub_link::agent::{
    SAVE_DEVICE_OFF, SAVE_NAME, SAVE_NAME_TAKEN, SAVE_NOT_RECORDED, SAVE_PASTEBOARD,
};
use tether_hub_link::baseline::Baseline;
use tether_hub_link::baseline::save::{Request, Stage, allows, reason};

/// What a worker may save and where it leaves the record of it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiSavingRules {
    /// The names the workers file allows, as [`allows`] reads them.
    pub names: Vec<String>,
    /// The worker's private state folder.
    pub state: String,
    /// The worker's own id, by which the pool knows its slot.
    pub generation: String,
}

/// Whether the worker takes a save.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum FfiSaveAnswer {
    /// The record says so, and the device goes to nobody else from now on.
    Began,
    /// The hold does not stand, or the device does not run.
    NotRunning,
    /// The Simulator app shares the Mac's clipboard with the device.
    PasteboardShared,
    NotRecorded,
}

/// Why a save that began gives up.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum FfiSaveFailure {
    NotQuiet,
    NotShutDown,
    PasteboardShared,
    Interrupted,
}

/// Keeps a held device for its save, implemented in Swift.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiDeviceSaver: Send + Sync {
    /// Checks that `owner` holds the running `device`, records with [`FfiDeviceSave::accept`]
    /// that the save began, and keeps the device on when the hold ends. After any answer but
    /// `Began` nothing changed.
    async fn begin_save(
        &self,
        device: String,
        owner: String,
        save: Arc<FfiDeviceSave>,
    ) -> FfiSaveAnswer;
}

/// One save, from the holder's request to what the supervisor finds.
#[derive(uniffi::Object)]
pub struct FfiDeviceSave {
    state: PathBuf,
    request: Request,
}

impl FfiDeviceSave {
    fn write(&self, stage: Stage, reason: Option<&str>) -> bool {
        Request {
            stage,
            reason: reason.map(str::to_owned),
            ..self.request.clone()
        }
        .write(&self.state)
        .is_ok()
    }
}

#[uniffi::export]
impl FfiDeviceSave {
    /// Records that the save began. False when it could not be written.
    pub fn accept(&self) -> bool {
        self.write(Stage::Accepted, None)
    }

    /// Records that the device was quiet, is shut down and can be sealed.
    pub fn ready(&self) -> bool {
        self.write(Stage::Ready, None)
    }

    /// Records why there is nothing to seal. The caller deletes the device.
    pub fn fail(&self, why: FfiSaveFailure) -> bool {
        let why = match why {
            FfiSaveFailure::NotQuiet => reason::NOT_QUIET,
            FfiSaveFailure::NotShutDown => reason::NOT_SHUT_DOWN,
            FfiSaveFailure::PasteboardShared => reason::PASTEBOARD_SYNC,
            FfiSaveFailure::Interrupted => reason::INTERRUPTED,
        };
        self.write(Stage::Failed, Some(why))
    }
}

/// The saves of one worker.
pub(super) struct Saving {
    rules: FfiSavingRules,
    pool: PathBuf,
    saver: Arc<dyn FfiDeviceSaver>,
}

impl Saving {
    /// None unless the worker's owner allows a name and the worker belongs to a pool.
    pub(super) fn new(
        rules: Option<FfiSavingRules>,
        pool: Option<&str>,
        saver: Option<Arc<dyn FfiDeviceSaver>>,
    ) -> Option<Arc<Self>> {
        let rules = rules.filter(|rules| !rules.names.is_empty())?;
        Some(Arc::new(Self {
            rules,
            pool: pool?.into(),
            saver: saver?,
        }))
    }

    /// None when the save began, otherwise the sentence to refuse with.
    pub(super) async fn begin(
        &self,
        device: String,
        owner: String,
        name: String,
        save: String,
    ) -> Option<&'static str> {
        if !allows(&self.rules.names, &name) {
            return Some(SAVE_NAME);
        }
        // The supervisor finds out for certain when it publishes the version.
        if Baseline::load(&self.pool, &name).is_ok() {
            return Some(SAVE_NAME_TAKEN);
        }
        let request = Arc::new(FfiDeviceSave {
            state: PathBuf::from(&self.rules.state),
            request: Request {
                version: 1,
                name,
                save,
                device: device.clone(),
                generation: self.rules.generation.clone(),
                stage: Stage::Accepted,
                reason: None,
            },
        });
        match self.saver.begin_save(device, owner, request).await {
            FfiSaveAnswer::Began => None,
            FfiSaveAnswer::NotRunning => Some(SAVE_DEVICE_OFF),
            FfiSaveAnswer::PasteboardShared => Some(SAVE_PASTEBOARD),
            FfiSaveAnswer::NotRecorded => Some(SAVE_NOT_RECORDED),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;

    use tether_hub_link::baseline::Platform;
    use tether_hub_link::baseline::save::FILE;

    use super::*;

    /// Answers `0`, and records the start of a save when it says that one began.
    struct Worker(FfiSaveAnswer, Mutex<Option<Arc<FfiDeviceSave>>>);

    #[async_trait]
    impl FfiDeviceSaver for Worker {
        async fn begin_save(
            &self,
            _: String,
            _: String,
            save: Arc<FfiDeviceSave>,
        ) -> FfiSaveAnswer {
            if self.0 == FfiSaveAnswer::Began {
                assert!(save.accept());
            }
            *self.1.lock().unwrap() = Some(save);
            self.0
        }
    }

    struct Fixture {
        root: tempfile::TempDir,
        worker: Arc<Worker>,
        saving: Arc<Saving>,
    }

    fn fixture(answer: FfiSaveAnswer) -> Fixture {
        let root = tempfile::tempdir().unwrap();
        for folder in ["pool", "pool/1", "state"] {
            let folder = root.path().join(folder);
            std::fs::create_dir(&folder).unwrap();
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let path = |folder: &str| root.path().join(folder).to_str().unwrap().to_owned();
        let worker = Arc::new(Worker(answer, Mutex::default()));
        let rules = FfiSavingRules {
            names: vec!["shop".into()],
            state: path("state"),
            generation: "00000000-0000-0000-0000-00000000B001".into(),
        };
        let saving = Saving::new(Some(rules), Some(&path("pool")), Some(worker.clone())).unwrap();
        Fixture {
            root,
            worker,
            saving,
        }
    }

    impl Fixture {
        async fn begin(&self, name: &str) -> Option<&'static str> {
            let device = "00000000-0000-0000-0000-00000000A001".to_owned();
            self.saving
                .begin(device, "hold".into(), name.into(), "5f2a".into())
                .await
        }

        fn left(&self) -> Option<Request> {
            let file = self.root.path().join("state").join(FILE);
            Request::parse(&std::fs::read(file).ok()?)
        }
    }

    #[tokio::test]
    async fn a_save_leaves_its_stage_for_the_supervisor() {
        let fixture = fixture(FfiSaveAnswer::Began);
        assert_eq!(fixture.begin("shop@1").await, None);
        let left = fixture.left().unwrap();
        assert_eq!(
            (left.name.as_str(), left.stage),
            ("shop@1", Stage::Accepted)
        );
        let save = fixture.worker.1.lock().unwrap().clone().unwrap();
        assert!(save.ready());
        assert_eq!(fixture.left().unwrap().stage, Stage::Ready);
        assert!(save.fail(FfiSaveFailure::NotQuiet));
        let left = fixture.left().unwrap();
        assert_eq!(left.stage, Stage::Failed);
        assert_eq!(left.reason.as_deref(), Some(reason::NOT_QUIET));
    }

    #[tokio::test]
    async fn a_name_nobody_allowed_or_that_exists_reaches_no_device() {
        let fixture = fixture(FfiSaveAnswer::Began);
        assert_eq!(fixture.begin("till@1").await, Some(SAVE_NAME));
        let spec = "pixel-9@system-images/android-36/google_apis/arm64-v8a/";
        Baseline::create(
            &fixture.root.path().join("pool"),
            "shop@1",
            Platform::Android,
            spec,
        )
        .unwrap();
        assert_eq!(fixture.begin("shop@1").await, Some(SAVE_NAME_TAKEN));
        assert!(fixture.worker.1.lock().unwrap().is_none());
        assert_eq!(fixture.left(), None);
        // The next version of the same name is another one.
        assert_eq!(fixture.begin("shop@2").await, None);
    }

    #[tokio::test]
    async fn every_other_answer_of_the_worker_is_a_refusal_that_leaves_nothing() {
        for (answer, sentence) in [
            (FfiSaveAnswer::NotRunning, SAVE_DEVICE_OFF),
            (FfiSaveAnswer::PasteboardShared, SAVE_PASTEBOARD),
            (FfiSaveAnswer::NotRecorded, SAVE_NOT_RECORDED),
        ] {
            let fixture = fixture(answer);
            assert_eq!(fixture.begin("shop@1").await, Some(sentence));
            assert_eq!(fixture.left(), None);
        }
    }

    #[test]
    fn a_worker_without_names_or_a_pool_saves_nothing() {
        let rules = |names: &[&str]| {
            Some(FfiSavingRules {
                names: names.iter().map(|name| (*name).to_owned()).collect(),
                state: "/Users/someone/state".into(),
                generation: "g".into(),
            })
        };
        let worker = || -> Option<Arc<dyn FfiDeviceSaver>> {
            Some(Arc::new(Worker(FfiSaveAnswer::Began, Mutex::default())))
        };
        assert!(Saving::new(rules(&[]), Some("/pool"), worker()).is_none());
        assert!(Saving::new(None, Some("/pool"), worker()).is_none());
        assert!(Saving::new(rules(&["shop"]), None, worker()).is_none());
        assert!(Saving::new(rules(&["shop"]), Some("/pool"), None).is_none());
        assert!(Saving::new(rules(&["shop"]), Some("/pool"), worker()).is_some());
    }
}
