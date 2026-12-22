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
use tokio::time::{Instant, timeout};

use crate::HostError;
use crate::adb::Adb;
use crate::tree::{Geometry, tree, xml_in_output};

pub const REMOTE_DEX: &str = "/data/local/tmp/tether-agent.dex";
pub const REMOTE_HASH: &str = "/data/local/tmp/tether-agent.sha256";
/// The largest hierarchy the reader may send, as in the Swift client.
const MAX_HIERARCHY: usize = 4 * 1024 * 1024;
const DEX_FILE: &str = "TetherAndroidAgent.dex";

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
}

impl Agent {
    pub fn new(dex: Option<PathBuf>) -> Self {
        Self {
            dex,
            installed: AtomicBool::new(false),
            warned: AtomicBool::new(false),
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
        if self.dex.is_some() {
            check_availability(adb, serial).await?;
            match self.read_with_agent(adb, serial).await {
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
            check_availability(adb, serial).await?;
        }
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

    async fn read_with_agent(&self, adb: &Adb, serial: &str) -> Result<String, HostError> {
        self.deploy(adb, serial).await?;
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
            let _ = stream.write_all(b"Q").await;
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

/// Refuses while another tool holds Android's UiAutomation, which allows one client.
async fn check_availability(adb: &Adb, serial: &str) -> Result<(), DeviceError> {
    let output = adb
        .shell(
            serial,
            "dumpsys accessibility | grep -i -m1 '^ *Ui *Automation\\['",
            Duration::from_secs(2),
        )
        .await?;
    if !output.output().trim().is_empty() {
        return Err(DeviceError::OperationFailed(
            "Another tool is using Android UiAutomation. Retry when it finishes.".into(),
        ));
    }
    Ok(())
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
                    "dumpsys window displays | grep mCurrentRotation; uiautomator dump {path} >/dev/null && cat {path}; rm -f {path}"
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
