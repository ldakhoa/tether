//! What a held virtual device does for its lease: reach its ports ([`crate::ports`]) and an
//! emulator's adb ([`crate::adb`]), copy a file into or out of an app's data folder, add a photo
//! or video, install a build. The files and the build go through the Mac's own tools with the
//! hold's session, so the Mac's approval questions apply as they do to any agent: a declined or
//! unanswered question is reported as such, never bypassed.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use tether_core::device_holds::DeviceHolds;
use tether_core::host::AgentClient;
use tether_core::terminal::NOBODY_HERE_PREFIX;
use tether_core::tools::lease_operation::{
    ANDROID_COPY_LIMIT, APP_FILE_TOO_LARGE, APP_NOT_ON_DEVICE, APP_PATH_IS_FOLDER,
    APP_PATH_THROUGH_FILE, DeviceEnd, LeaseFile, NO_APP_FILE, NOBODY_ANSWERED_PREFIX,
    SANDBOX_MEDIA, device_end,
};
use tether_core::tools::remote::{INSTALL_NOBODY_TO_ASK, RemoteTools};
use tether_core::tools::{ToolFailure, ToolHost, ToolOutput, ToolSession};
use tether_hub_link::lease::adb::AdbDevice;
use tether_hub_link::lease::commands::CommandDevice;
use tether_hub_link::lease::ports::PortDevice;
use tether_hub_link::lease::screen::ScreenDevice;
use tether_hub_link::lease::server::{End, LeaseDevice, Outcome};
use tether_hub_link::lease::{Code, DeviceOperation};
use tokio_util::sync::CancellationToken;

use crate::adb::{AdbHost, HeldAdb};
use crate::egress::Egress;
use crate::guest::Guest;
use crate::ports::{DevicePorts, HeldPorts};

/// The device side of one hold's lease files.
pub(crate) struct LeaseFiles {
    pub(crate) tools: Arc<ToolHost>,
    pub(crate) client: AgentClient,
    pub(crate) device: String,
    pub(crate) lease: Arc<dyn DeviceHolds>,
    /// What the Mac knows of its devices' ports, when its owner lets agents use them.
    pub(crate) ports: Option<Arc<dyn DevicePorts>>,
    /// How the machine reaches its emulators' adb, when its owner lets agents use it.
    pub(crate) adb: Option<Arc<dyn AdbHost>>,
    /// The hold's steps inside the device.
    pub(crate) guest: Option<Arc<Guest>>,
    /// The shell of a held emulator.
    pub(crate) commands: Option<Arc<dyn CommandDevice>>,
    /// The live picture and touches, when the Mac's owner lets agents use them.
    pub(crate) screen: Option<Arc<dyn ScreenDevice>>,
}

/// What a tool's result means for a lease operation. Only codes leave the Mac.
pub(crate) fn code(result: Result<ToolOutput, ToolFailure>) -> Code {
    match result {
        Ok(output) if !output.is_error => Code::Ok,
        Err(ToolFailure::Denied(_)) => Code::Declined,
        Err(ToolFailure::Cancelled) => Code::Ended,
        Err(ToolFailure::Failed(message)) => match message.as_str() {
            INSTALL_NOBODY_TO_ASK => Code::NeedsApproval,
            NO_APP_FILE => Code::NoAppFile,
            APP_NOT_ON_DEVICE => Code::UnknownApp,
            APP_PATH_IS_FOLDER => Code::NotAFile,
            APP_PATH_THROUGH_FILE => Code::NotAFolder,
            APP_FILE_TOO_LARGE => Code::TooLarge,
            ANDROID_COPY_LIMIT => Code::DeviceLimit,
            SANDBOX_MEDIA => Code::SandboxMedia,
            message
                if message.starts_with(NOBODY_HERE_PREFIX)
                    || message.starts_with(NOBODY_ANSWERED_PREFIX) =>
            {
                Code::NeedsApproval
            }
            _ => Code::DeviceFailed,
        },
        _ => Code::DeviceFailed,
    }
}

/// The outcome of an install or a media import, which may outlast its call.
fn outcome(code: Code, end: DeviceEnd) -> Outcome {
    let end = link_end(end);
    Outcome { code, end }
}

/// How the device's work ended, for the hold that waits for it.
pub(crate) fn link_end(end: DeviceEnd) -> End {
    match end {
        DeviceEnd::Known => End::Known,
        DeviceEnd::Stopped => End::Stopped,
        DeviceEnd::TimedOut => End::TimedOut,
    }
}

fn text(path: &Path) -> Option<Value> {
    path.to_str().map(|path| Value::String(path.to_owned()))
}

/// The entry name of the hold's file at `path`, for the Mac's question.
fn entry_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl LeaseFiles {
    /// Run `tool` once on the held device, in a session made for this one call: it may use the
    /// hold's `file` and nothing else, and asks the person at the Mac as for any agent. The
    /// cancel reaches the tool, which stops where it can; the hold waits for it to end.
    async fn call(
        &self,
        tool: &str,
        arguments: Value,
        file: LeaseFile,
        cancel: CancellationToken,
    ) -> Outcome {
        let Value::Object(mut arguments) = arguments else {
            return Code::Internal.into();
        };
        arguments.insert("device".into(), Value::String(self.device.clone()));
        let session = ToolSession::new(self.tools.clone(), self.client.clone())
            .pin_virtual_device(self.device.clone(), self.lease.clone());
        if session
            .allow_lease_operation(tool, &arguments, file)
            .is_err()
        {
            return Code::Internal.into();
        }
        let call = session.call(tool, &arguments);
        let result = tether_core::device::with_cancellation(cancel.clone(), call).await;
        let end = device_end(&session, &result, cancel.is_cancelled());
        outcome(code(result), end)
    }

    async fn file_call(
        &self,
        tool: &str,
        arguments: Map<String, Value>,
        path: PathBuf,
        name: String,
        limit: Option<u64>,
        cancel: CancellationToken,
    ) -> Outcome {
        let file = LeaseFile { name, path, limit };
        self.call(tool, Value::Object(arguments), file, cancel)
            .await
    }
}

#[async_trait]
impl LeaseDevice for LeaseFiles {
    fn ports(&self) -> Option<Arc<dyn PortDevice>> {
        let ports = self.ports.clone()?;
        let egress = (self.guest.clone()).map(|hold| Egress::new(hold, ports.clone()));
        let held = HeldPorts::new(self.tools.clone(), ports, self.device.clone(), egress);
        Some(Arc::new(held))
    }

    fn commands(&self) -> Option<Arc<dyn CommandDevice>> {
        self.commands.clone()
    }

    fn screen(&self) -> Option<Arc<dyn ScreenDevice>> {
        self.screen.clone()
    }

    fn adb(&self) -> Option<Arc<dyn AdbDevice>> {
        let held = HeldAdb::new(self.guest.clone()?, self.adb.clone()?);
        Some(Arc::new(held))
    }

    async fn run(&self, operation: DeviceOperation, cancel: CancellationToken) -> Outcome {
        match operation {
            DeviceOperation::PushAppFile { app, path, source } => {
                let Some(text) = text(&source) else {
                    return Code::Internal.into();
                };
                let arguments = Map::from_iter([
                    ("bundle_id".to_owned(), json!(app)),
                    ("path".to_owned(), json!(path)),
                    ("source".to_owned(), text),
                ]);
                let name = entry_name(&source);
                // Tether itself copies to and from an app, so the copy ends with the call.
                self.file_call("write_app_file", arguments, source, name, None, cancel)
                    .await
                    .code
                    .into()
            }
            DeviceOperation::PullAppFile {
                app,
                path,
                name,
                destination,
                limit,
            } => {
                let Some(text) = text(&destination) else {
                    return Code::Internal.into();
                };
                let arguments = Map::from_iter([
                    ("bundle_id".to_owned(), json!(app)),
                    ("path".to_owned(), json!(path)),
                    ("destination".to_owned(), text),
                ]);
                // The tool refuses a file larger than `limit` and never copies past it.
                self.file_call(
                    "read_app_file",
                    arguments,
                    destination,
                    name,
                    Some(limit),
                    cancel,
                )
                .await
                .code
                .into()
            }
            DeviceOperation::AddMedia { file } => {
                let Some(text) = text(&file) else {
                    return Code::Internal.into();
                };
                let arguments = Map::from_iter([("paths".to_owned(), json!([text]))]);
                let name = entry_name(&file);
                self.file_call("add_media", arguments, file, name, None, cancel)
                    .await
            }
            DeviceOperation::Install { bundle } => {
                let Some(bundle) = bundle.to_str() else {
                    return Code::Internal.into();
                };
                let (result, end) = RemoteTools::new(self.tools.clone())
                    .install_lease_build(
                        self.client.clone(),
                        &self.device,
                        self.lease.clone(),
                        bundle,
                        cancel,
                    )
                    .await;
                outcome(code(result), end)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use tether_core::app_files::AppContainer;
    use tether_core::device::{DeviceBackend, DeviceRegistry, DeviceSession};
    use tether_core::host::{ApprovalDecision, ApprovalProvider, ApprovalRequest, NoObserver};
    use tether_core::model::{
        DeviceDescriptor, DeviceError, DeviceKind, DevicePlatform, DeviceResult,
    };
    use tether_core::testing::{FakeBackend, FakeEvent, FakeSession};
    use tether_core::tools::HostPaths;
    use tether_core::tools::lease_operation::ANDROID_COPY_BYTES;

    const ID: &str = "FAKE-IPHONE";
    const APP: &str = "com.example.lakeside";

    /// The hold on the fake iPhone, which ends when told to.
    struct Hold {
        phone: Arc<FakeSession>,
        ended: AtomicBool,
    }

    #[async_trait]
    impl DeviceHolds for Hold {
        async fn agent_call(&self, id: &str) -> Result<(), String> {
            assert_eq!(id, ID);
            if self.ended.load(Ordering::SeqCst) {
                Err("The hold ended.".into())
            } else {
                Ok(())
            }
        }
        async fn release(&self, _: &str) -> bool {
            false
        }
    }

    #[async_trait]
    impl DeviceBackend for Hold {
        async fn devices(&self, _: bool) -> DeviceResult<Vec<DeviceDescriptor>> {
            Ok(vec![self.phone.device()])
        }
        async fn open_session(&self, id: &str) -> DeviceResult<Arc<dyn DeviceSession>> {
            assert_eq!(id, ID);
            Ok(self.phone.clone())
        }
    }

    /// Answers every question the same way and keeps each one.
    /// None leaves the question open.
    struct Asked(Option<ApprovalDecision>, Mutex<Vec<ApprovalRequest>>);

    #[async_trait]
    impl ApprovalProvider for Asked {
        async fn decide(&self, request: ApprovalRequest) -> ApprovalDecision {
            self.1.lock().unwrap().push(request);
            match self.0 {
                Some(decision) => decision,
                None => std::future::pending().await,
            }
        }
    }

    struct Mac {
        files: tempfile::TempDir,
        caches: tempfile::TempDir,
        phone: Arc<FakeSession>,
        hold: Arc<Hold>,
        asked: Arc<Asked>,
        device: Arc<dyn LeaseDevice>,
    }

    fn mac(decision: ApprovalDecision) -> Mac {
        mac_with(FakeBackend::new().fake_session(ID).unwrap(), Some(decision))
    }

    fn mac_with(phone: Arc<FakeSession>, decision: Option<ApprovalDecision>) -> Mac {
        let mut apps = tether_core::testing::sample_apps();
        let mut app = apps[0].clone();
        app.bundle_id = APP.into();
        apps.push(app);
        phone.set_apps(apps);
        let hold = Arc::new(Hold {
            phone: phone.clone(),
            ended: AtomicBool::new(false),
        });
        let asked = Arc::new(Asked(decision, Mutex::default()));
        let caches = tempfile::tempdir().unwrap();
        let mut host = ToolHost::new(
            DeviceRegistry::new(vec![hold.clone()]),
            asked.clone(),
            Arc::new(NoObserver),
        );
        host.paths = HostPaths {
            caches: caches.path().to_owned(),
            ..HostPaths::for_home(caches.path().to_owned())
        };
        let device = Arc::new(LeaseFiles {
            tools: Arc::new(host),
            client: AgentClient::new("Fleet"),
            device: ID.into(),
            lease: hold.clone(),
            ports: None,
            adb: None,
            guest: None,
            commands: None,
            screen: None,
        });
        Mac {
            files: tempfile::tempdir().unwrap(),
            caches,
            phone,
            hold,
            asked,
            device,
        }
    }

    impl Mac {
        fn entry(&self, name: &str, data: &[u8]) -> PathBuf {
            let path = self.files.path().join(name);
            std::fs::write(&path, data).unwrap();
            path
        }

        async fn push(&self, source: PathBuf) -> Code {
            let operation = DeviceOperation::PushAppFile {
                app: APP.into(),
                path: "Documents/notes.txt".into(),
                source,
            };
            self.device
                .run(operation, CancellationToken::new())
                .await
                .code
        }

        async fn pull(&self, limit: u64) -> (Code, PathBuf) {
            let destination = self.files.path().join(".staging-pulled");
            let operation = DeviceOperation::PullAppFile {
                app: APP.into(),
                path: "Documents/notes.txt".into(),
                name: "pulled.txt".into(),
                destination: destination.clone(),
                limit,
            };
            let outcome = self.device.run(operation, CancellationToken::new()).await;
            (outcome.code, destination)
        }

        async fn add_media(&self, file: PathBuf) -> Code {
            self.device
                .run(DeviceOperation::AddMedia { file }, CancellationToken::new())
                .await
                .code
        }

        async fn install(&self, cancel: CancellationToken) -> Outcome {
            let bundle = self.files.path().join("Lakeside.app");
            std::fs::create_dir_all(&bundle).unwrap();
            self.device
                .run(DeviceOperation::Install { bundle }, cancel)
                .await
        }

        fn questions(&self) -> Vec<ApprovalRequest> {
            self.asked.1.lock().unwrap().clone()
        }

        fn written(&self) -> usize {
            self.phone
                .events()
                .iter()
                .filter(|event| matches!(event, FakeEvent::AppFileWritten(..)))
                .count()
        }

        fn media(&self) -> Vec<FakeEvent> {
            self.phone
                .events()
                .into_iter()
                .filter(|event| matches!(event, FakeEvent::MediaAdded(..)))
                .collect()
        }
    }

    #[tokio::test]
    async fn every_operation_reaches_the_device_and_asks_once_by_the_entry_name() {
        let mac = mac(ApprovalDecision::AllowOnce);
        mac.phone
            .add_app_file(APP, &AppContainer::Data, "Documents/notes.txt", b"old");

        // Push replaces the app's file and keeps no copy of the old one on the Mac.
        let source = mac.entry("notes.txt", b"new notes");
        assert_eq!(mac.push(source.clone()).await, Code::Ok);
        assert_eq!(mac.written(), 1);
        let questions = mac.questions();
        assert_eq!(questions.len(), 1);
        // The push asks as a plain write, so a Mac's `--allow write_app_file` covers it.
        assert_eq!(questions[0].action_key, "write_app_file");
        assert!(!questions[0].asked_every_time);
        let question = format!(
            "{} {}",
            questions[0].title,
            questions[0].detail.clone().unwrap_or_default()
        );
        assert!(
            question.contains("“notes.txt” from this hold's files"),
            "{question}"
        );
        let folder = mac.files.path().display().to_string();
        assert!(!question.contains(&folder), "{question}");
        assert!(
            std::fs::read_dir(mac.caches.path())
                .unwrap()
                .next()
                .is_none(),
            "a lease write left something in the Mac's caches"
        );

        // Pull copies the file the push wrote into the hold's folder.
        let (code, pulled) = mac.pull(1024).await;
        assert_eq!(code, Code::Ok);
        assert_eq!(std::fs::read(&pulled).unwrap(), b"new notes");

        // Add media hands the device the hold's file.
        let photo = mac.entry("photo.jpg", b"jpeg");
        assert_eq!(mac.add_media(photo).await, Code::Ok);
        assert_eq!(mac.media(), [FakeEvent::MediaAdded(vec![4])]);

        // Neither the pull nor the media asked; the push asked once.
        assert_eq!(mac.questions().len(), 1);
    }

    #[tokio::test]
    async fn a_declined_push_changes_nothing() {
        let mac = mac(ApprovalDecision::Deny);
        mac.phone
            .add_app_file(APP, &AppContainer::Data, "Documents/notes.txt", b"old");
        let source = mac.entry("notes.txt", b"new notes");
        assert_eq!(mac.push(source).await, Code::Declined);
        assert_eq!(mac.questions().len(), 1);
        assert_eq!(mac.written(), 0);
        let (code, pulled) = mac.pull(1024).await;
        assert_eq!(code, Code::Ok);
        assert_eq!(std::fs::read(pulled).unwrap(), b"old");
    }

    #[tokio::test]
    async fn a_pull_names_a_missing_file_and_one_too_large() {
        let mac = mac(ApprovalDecision::AllowOnce);
        let (code, pulled) = mac.pull(1024).await;
        assert_eq!(code, Code::NoAppFile);
        assert!(!pulled.exists());
        mac.phone.add_app_file(
            APP,
            &AppContainer::Data,
            "Documents/notes.txt",
            b"0123456789",
        );
        let (code, pulled) = mac.pull(9).await;
        assert_eq!(code, Code::TooLarge);
        assert!(!pulled.exists());
        assert_eq!(mac.pull(10).await.0, Code::Ok);
    }

    #[tokio::test]
    async fn a_path_of_the_wrong_kind_and_an_unknown_app_have_their_own_codes() {
        let mac = mac(ApprovalDecision::AllowOnce);
        mac.phone
            .add_app_file(APP, &AppContainer::Data, "Documents/notes.txt", b"old");
        let pull = |app: &str, path: &str| {
            let destination = mac.files.path().join(".staging-kind");
            DeviceOperation::PullAppFile {
                app: app.into(),
                path: path.into(),
                name: "pulled.txt".into(),
                destination,
                limit: 1024,
            }
        };
        let push = |app: &str, path: &str| DeviceOperation::PushAppFile {
            app: app.into(),
            path: path.into(),
            source: mac.entry("new.txt", b"new"),
        };
        for (operation, expected) in [
            (pull(APP, "Documents"), Code::NotAFile),
            (push(APP, "Documents"), Code::NotAFile),
            (pull(APP, "Documents/notes.txt/more"), Code::NotAFolder),
            (
                pull("com.example.absent", "Documents/notes.txt"),
                Code::UnknownApp,
            ),
        ] {
            let code = mac
                .device
                .run(operation, CancellationToken::new())
                .await
                .code;
            assert_eq!(code, expected);
        }
        assert_eq!(mac.written(), 0);
    }

    #[tokio::test]
    async fn nothing_works_once_the_hold_ended() {
        let mac = mac(ApprovalDecision::AllowOnce);
        mac.phone
            .add_app_file(APP, &AppContainer::Data, "Documents/notes.txt", b"old");
        mac.hold.ended.store(true, Ordering::SeqCst);
        let source = mac.entry("notes.txt", b"new notes");
        assert_ne!(mac.push(source).await, Code::Ok);
        let (code, pulled) = mac.pull(1024).await;
        assert_ne!(code, Code::Ok);
        assert!(!pulled.exists());
        let photo = mac.entry("photo.jpg", b"jpeg");
        assert_ne!(mac.add_media(photo).await, Code::Ok);
        assert_eq!(mac.written(), 0);
        assert!(mac.media().is_empty());
        assert!(mac.questions().is_empty());
    }

    #[tokio::test]
    async fn a_sandboxed_simulator_refuses_media_before_import() {
        use tether_core::model::Capabilities;
        let original = FakeBackend::new().fake_session(ID).unwrap();
        let phone = FakeSession::new(original.device())
            .with_capabilities(original.capabilities() | Capabilities::SANDBOXED);
        let mac = mac_with(Arc::new(phone), Some(ApprovalDecision::AllowOnce));
        let photo = mac.entry("photo.jpg", b"jpeg");
        let answer = mac.add_media(photo).await;
        assert_eq!(answer, Code::SandboxMedia);
        assert_eq!(answer.sentence(), SANDBOX_MEDIA);
        assert!(mac.media().is_empty());
        assert!(mac.questions().is_empty());
    }

    #[tokio::test]
    async fn media_too_large_for_an_emulator_never_reaches_it() {
        let mut emulator = FakeBackend::new().fake_session(ID).unwrap().device();
        emulator.platform = DevicePlatform::Android;
        emulator.kind = DeviceKind::Emulator;
        let backend = FakeBackend::with_devices("fake", vec![emulator]);
        let phone = backend.fake_session(ID).unwrap();
        let mac = mac_with(phone, Some(ApprovalDecision::AllowOnce));
        let clip = |name: &str, size: u64| {
            let path = mac.files.path().join(name);
            std::fs::File::create(&path).unwrap().set_len(size).unwrap();
            path
        };
        let large = clip("large.mp4", ANDROID_COPY_BYTES + 1);
        assert_eq!(mac.add_media(large).await, Code::DeviceLimit);
        assert!(mac.media().is_empty());
        let fits = clip("fits.mp4", ANDROID_COPY_BYTES);
        assert_eq!(mac.add_media(fits).await, Code::Ok);
        assert_eq!(
            mac.media(),
            [FakeEvent::MediaAdded(vec![ANDROID_COPY_BYTES])]
        );
    }

    #[tokio::test]
    async fn an_install_says_whether_its_end_is_known() {
        let mac = mac(ApprovalDecision::AllowOnce);
        let outcome = mac.install(CancellationToken::new()).await;
        assert_eq!((outcome.code, outcome.end), (Code::Ok, End::Known));
        // The device refused the app: that is an end too.
        let refused = DeviceError::OperationFailed("not signed".into());
        mac.phone.set_install_failure(Some(refused));
        let outcome = mac.install(CancellationToken::new()).await;
        assert_eq!(
            (outcome.code, outcome.end),
            (Code::DeviceFailed, End::Known)
        );
        // The tool that installs stopped waiting; the device may go on.
        let late = DeviceError::TimedOut("the install".into());
        mac.phone.set_install_failure(Some(late));
        let outcome = mac.install(CancellationToken::new()).await;
        assert_eq!(
            (outcome.code, outcome.end),
            (Code::DeviceFailed, End::TimedOut)
        );
    }

    #[tokio::test]
    async fn an_operation_cancelled_at_its_question_never_reached_the_device() {
        let mac = mac_with(FakeBackend::new().fake_session(ID).unwrap(), None);
        let cancel = CancellationToken::new();
        let asked = async {
            while mac.questions().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            cancel.cancel();
        };
        let (outcome, ()) = tokio::join!(mac.install(cancel.clone()), asked);
        assert_ne!(outcome.code, Code::Ok);
        assert_eq!(outcome.end, End::Known);
        assert!(mac.phone.events().is_empty());
    }

    #[test]
    fn only_codes_leave_the_mac() {
        assert_eq!(
            code(Err(ToolFailure::Denied("private".into()))),
            Code::Declined
        );
        assert_eq!(
            code(Err(ToolFailure::Failed(INSTALL_NOBODY_TO_ASK.into()))),
            Code::NeedsApproval
        );
        assert_eq!(
            code(Err(ToolFailure::Failed(format!(
                "{NOBODY_HERE_PREFIX}approve the request to write a file: nobody is watching."
            )))),
            Code::NeedsApproval
        );
        assert_eq!(
            code(Err(ToolFailure::Failed(format!(
                "{NOBODY_ANSWERED_PREFIX}write a file within 2 minutes, so it did not run."
            )))),
            Code::NeedsApproval
        );
        assert_eq!(
            code(Err(ToolFailure::Failed(NO_APP_FILE.into()))),
            Code::NoAppFile
        );
        assert_eq!(
            code(Err(ToolFailure::Failed(ANDROID_COPY_LIMIT.into()))),
            Code::DeviceLimit
        );
        assert_eq!(
            code(Err(ToolFailure::Failed("/Users/someone/secret".into()))),
            Code::DeviceFailed
        );
        assert_eq!(code(Err(ToolFailure::Cancelled)), Code::Ended);
    }
}
