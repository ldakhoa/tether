//! Reading what is on the screen: Tether's on-device reader (a dex file run with
//! `app_process`, about 0.2 s a read) when the worker has it, `uiautomator dump` (about 2 s)
//! otherwise or when the reader fails. A port of the Swift `AndroidHierarchyReader` without its
//! warm channel: each read starts the reader, asks once and lets it go.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tether_core::model::{DeviceError, UiElement};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep, timeout};

use crate::HostError;
use crate::adb::Adb;
use crate::tree::{Geometry, tree, xml_in_output};

pub const REMOTE_DEX: &str = "/data/local/tmp/tether-agent.dex";
pub const REMOTE_HASH: &str = "/data/local/tmp/tether-agent.sha256";
/// The largest hierarchy the reader may send, as in the Swift client.
const MAX_HIERARCHY: usize = 4 * 1024 * 1024;
const DEX_FILE: &str = "TetherAndroidAgent.dex";
/// How long a read waits for the reader before it to let go of UiAutomation. The reader ends by
/// itself within 4 s when nothing reaches it any more.
const RELEASE_LIMIT: Duration = Duration::from_secs(6);
/// How long Android may take to say who holds UiAutomation. It answers at once when idle, and takes
/// seconds while the machine starts another emulator.
const ANSWER_LIMIT: Duration = Duration::from_secs(10);

/// Where the on-device reader is on this machine: `TETHER_ANDROID_AGENT_DEX`, else beside the
/// running program. `None` means every read uses `uiautomator`.
pub fn locate_dex() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("TETHER_ANDROID_AGENT_DEX").map(PathBuf::from) {
        return path.is_file().then_some(path);
    }
    let beside = std::env::current_exe().ok()?.parent()?.join(DEX_FILE);
    beside.is_file().then_some(beside)
}

/// Runs a command and fails with "Failed {operation}: …" when it does not succeed.
pub async fn check(
    adb: &Adb,
    serial: &str,
    command: &str,
    limit: Duration,
    operation: &str,
) -> Result<String, DeviceError> {
    let output = adb.shell(serial, command, limit).await?;
    if !output.succeeded() {
        return Err(DeviceError::OperationFailed(format!(
            "Failed {operation}: {}",
            output.failure_message()
        )));
    }
    Ok(output.output())
}

/// The on-device helper: its file and whether this session has put it on the device.
#[derive(Debug)]
pub struct Agent {
    dex: Option<PathBuf>,
    installed: AtomicBool,
    warned: AtomicBool,
    last: Mutex<LastRead>,
}

/// What this session's last read may have left on the device: Android allows one UiAutomation
/// client, and lists it until its process has gone.
#[derive(Debug, Default)]
enum LastRead {
    /// It was seen to be gone, or there was none.
    #[default]
    Gone,
    /// It was started, and nothing says yet that it is gone.
    Started,
    /// It answered and was told to quit; the stream ends with its process.
    Quitting(UnixStream),
}

impl Agent {
    pub fn new(dex: Option<PathBuf>) -> Self {
        Self {
            dex,
            installed: AtomicBool::new(false),
            warned: AtomicBool::new(false),
            last: Mutex::default(),
        }
    }

    pub fn available(&self) -> bool {
        self.dex.is_some()
    }

    /// Copies the helper to the device unless the same file is there already.
    pub async fn deploy(&self, adb: &Adb, serial: &str) -> Result<(), HostError> {
        let Some(dex) = &self.dex else {
            return Err(HostError::Device(DeviceError::Unsupported(
                "this without Tether's Android helper".into(),
            )));
        };
        if self.installed.load(Ordering::Acquire) {
            return Ok(());
        }
        deploy(adb, serial, dex).await?;
        self.installed.store(true, Ordering::Release);
        Ok(())
    }

    /// Looks at the device again before the next use: the file is where the lease's programs can
    /// delete it.
    pub fn forget(&self) {
        self.installed.store(false, Ordering::Release);
    }

    /// Types `text` (any Unicode) into the focused field by putting it on the clipboard and
    /// pasting, through the helper.
    pub async fn paste_text(&self, adb: &Adb, serial: &str, text: &str) -> Result<(), DeviceError> {
        self.deploy(adb, serial).await?;
        let encoded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, text);
        check(
            adb,
            serial,
            &format!(
                "CLASSPATH={REMOTE_DEX} app_process / dev.tether.agent.Main --paste-text {}",
                crate::parse::shell_quoted(&encoded)
            ),
            Duration::from_secs(10),
            "typing Unicode text",
        )
        .await
        .map(drop)
    }

    /// The UI tree: the helper first, `uiautomator` when there is none or it fails.
    pub async fn tree(
        &self,
        adb: &Adb,
        serial: &str,
        geometry: Geometry,
    ) -> Result<UiElement, DeviceError> {
        let mut last = self.last.lock().await;
        if self.dex.is_some() {
            check_availability(adb, serial, &mut last, RELEASE_LIMIT).await?;
            match self.read_with_agent(adb, serial, &mut last).await {
                Ok(xml) => match tree(&xml, geometry) {
                    Ok(root) if !root.children.is_empty() => return Ok(root),
                    Ok(_) => self.fell_back("Empty Android hierarchy."),
                    Err(error) => self.fell_back(&error.to_string()),
                },
                Err(error) => {
                    self.installed.store(false, Ordering::Release);
                    self.fell_back(&error.to_string());
                }
            }
            check_availability(adb, serial, &mut last, RELEASE_LIMIT).await?;
        }
        *last = LastRead::Started;
        let (xml, rotation) = dump(adb, serial).await?;
        let mut current = geometry;
        current.orientation = crate::parse::orientation(i64::from(rotation));
        tree(&xml, current)
    }

    fn fell_back(&self, reason: &str) {
        if !self.warned.swap(true, Ordering::AcqRel) {
            eprintln!(
                "warning: The on-device Android UI reader failed ({reason}); reading the screen with uiautomator dump instead, which takes about 2 s. It is tried again on the next read."
            );
        }
    }

    async fn read_with_agent(
        &self,
        adb: &Adb,
        serial: &str,
        last: &mut LastRead,
    ) -> Result<String, HostError> {
        self.deploy(adb, serial).await?;
        // Until it has answered: a read that fails or is given up leaves its process behind.
        *last = LastRead::Started;
        let command =
            format!("exec:CLASSPATH={REMOTE_DEX} app_process / dev.tether.agent.HierarchyReader");
        let work = async {
            let mut stream = adb.open(serial, &command).await?;
            stream.write_all(b"R").await?;
            let mut length = [0u8; 4];
            stream.read_exact(&mut length).await.map_err(|_| {
                HostError::Device(DeviceError::OperationFailed(
                    "Android UI reader disconnected.".into(),
                ))
            })?;
            let length = u32::from_be_bytes(length) as usize;
            if !(1..=MAX_HIERARCHY).contains(&length) {
                return Err(HostError::Device(DeviceError::OperationFailed(
                    "Invalid Android hierarchy size.".into(),
                )));
            }
            let mut xml = vec![0u8; length];
            stream.read_exact(&mut xml).await?;
            if stream.write_all(b"Q").await.is_ok() {
                *last = LastRead::Quitting(stream);
            }
            Ok(String::from_utf8_lossy(&xml).into_owned())
        };
        adb.gated_run(async {
            timeout(Duration::from_secs(15), work)
                .await
                .map_err(|_| HostError::TimedOut("reading the Android UI".into()))?
        })
        .await
    }
}

/// Refuses while another tool holds Android's UiAutomation, which allows one client. This
/// session's own last read is not another tool: its end is waited for first.
async fn check_availability(
    adb: &Adb,
    serial: &str,
    last: &mut LastRead,
    limit: Duration,
) -> Result<(), DeviceError> {
    let deadline = Instant::now() + limit;
    let own = !matches!(last, LastRead::Gone);
    if let LastRead::Quitting(stream) = last {
        let mut rest = [0u8; 64];
        let _ = timeout(limit, async {
            while stream.read(&mut rest).await.is_ok_and(|read| read > 0) {}
        })
        .await;
        *last = LastRead::Started;
    }
    loop {
        let output = adb
            .shell(
                serial,
                "dumpsys accessibility | grep -i -m1 '^ *Ui *Automation\\['",
                ANSWER_LIMIT,
            )
            .await?;
        if output.output().trim().is_empty() {
            *last = LastRead::Gone;
            return Ok(());
        }
        if !own || Instant::now() >= deadline {
            // Whatever is still there now is not the last read.
            *last = LastRead::Gone;
            return Err(DeviceError::OperationFailed(
                "Another tool is using Android UiAutomation. Retry when it finishes.".into(),
            ));
        }
        sleep(Duration::from_millis(100)).await;
    }
}

/// Puts `dex` on the device unless its hash file says the same file is there.
pub async fn deploy(adb: &Adb, serial: &str, dex: &Path) -> Result<(), HostError> {
    let data = tokio::fs::read(dex).await?;
    let hash: String = Sha256::digest(&data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let existing = adb
        .shell(
            serial,
            &format!("cat {REMOTE_HASH} 2>/dev/null"),
            Duration::from_secs(5),
        )
        .await
        .map(|output| output.output().trim().to_owned())
        .unwrap_or_default();
    if existing == hash {
        let present = adb
            .shell(
                serial,
                &format!("[ -s {REMOTE_DEX} ] && echo ok"),
                Duration::from_secs(5),
            )
            .await
            .is_ok_and(|output| output.output().contains("ok"));
        if present {
            return Ok(());
        }
    }
    let staging = format!("{REMOTE_DEX}.tmp");
    adb.exec_with_input(
        serial,
        &format!(
            "sh -c 'head -c {} > {staging} && chmod 644 {staging} && mv -f {staging} {REMOTE_DEX} && printf %s {hash} > {REMOTE_HASH}'",
            data.len()
        ),
        Some(std::io::Cursor::new(data)),
        Duration::from_secs(30),
        64 * 1024,
    )
    .await?;
    Ok(())
}

/// `uiautomator dump`, tried three times while Android says its window has no root yet.
pub async fn dump(adb: &Adb, serial: &str) -> Result<(String, u8), DeviceError> {
    let deadline = Instant::now() + Duration::from_secs(30);
    for attempt in 0..3 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(DeviceError::TimedOut(
                "the Android accessibility tree".into(),
            ));
        }
        let path = format!(
            "/data/local/tmp/tether-ui-{}.xml",
            uuid::Uuid::new_v4().hyphenated()
        );
        let output = adb
            .shell(
                serial,
                &format!(
                    "{}; uiautomator dump {path} >/dev/null && cat {path}; rm -f {path}",
                    crate::parse::ROTATIONS
                ),
                remaining,
            )
            .await?;
        let text = output.output();
        if let Some(xml) = xml_in_output(&text) {
            return Ok((
                xml.to_owned(),
                crate::parse::display_rotation(&text).unwrap_or(0),
            ));
        }
        if !output.error_text().contains("null root node") || attempt == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    Err(DeviceError::OperationFailed(
        "uiautomator could not read the screen. Wait for the Android window to settle and try again.".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_adb::{FakeAdb, Reply};
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    const LISTED: &str = "    Ui Automation[eventTypes=TYPES_ALL_MASK]\n";

    /// A device whose UiAutomation is listed for the first `busy` questions.
    async fn device(busy: usize) -> (FakeAdb, Arc<AtomicUsize>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let fake = FakeAdb::start(move |command| {
            assert!(command.contains("dumpsys accessibility"), "{command}");
            let turn = count.fetch_add(1, Ordering::SeqCst);
            Reply::ok(if turn < busy { LISTED } else { "" })
        })
        .await;
        (fake, asked)
    }

    #[tokio::test]
    async fn a_read_waits_for_the_one_before_it_to_let_go() {
        let (fake, asked) = device(3).await;
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        let mut last = LastRead::Quitting(ours);
        let questions = asked.clone();
        let ending = tokio::spawn(async move {
            sleep(Duration::from_millis(200)).await;
            // Nothing is asked while the last reader's process still runs.
            assert_eq!(questions.load(Ordering::SeqCst), 0);
            theirs.shutdown().await.unwrap();
        });
        check_availability(&fake.adb(), "emulator-5600", &mut last, RELEASE_LIMIT)
            .await
            .unwrap();
        ending.await.unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 4);
        assert!(matches!(last, LastRead::Gone));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_busy_machine_may_take_seconds_to_answer() {
        let fake = FakeAdb::start(|_| {
            // The timers of the test have to go on meanwhile.
            tokio::task::block_in_place(|| std::thread::sleep(Duration::from_millis(2500)));
            Reply::ok("")
        })
        .await;
        check_availability(
            &fake.adb(),
            "emulator-5600",
            &mut LastRead::Gone,
            RELEASE_LIMIT,
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn another_tool_is_refused_at_once() {
        let (fake, asked) = device(usize::MAX).await;
        let error = check_availability(
            &fake.adb(),
            "emulator-5600",
            &mut LastRead::Gone,
            RELEASE_LIMIT,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("Another tool"), "{error}");
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_tool_that_took_over_from_the_last_read_is_refused_in_the_end() {
        let (fake, asked) = device(usize::MAX).await;
        let mut last = LastRead::Started;
        let limit = Duration::from_millis(300);
        let error = check_availability(&fake.adb(), "emulator-5600", &mut last, limit)
            .await
            .unwrap_err();
        assert!(asked.load(Ordering::SeqCst) > 1);
        assert!(error.to_string().contains("Another tool"), "{error}");
        assert!(matches!(last, LastRead::Gone));
    }
}
