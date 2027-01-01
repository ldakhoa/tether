//! Recording a simulator's screen to a movie. x86sim's own recorder does the work.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use serde::Deserialize;
use tether_core::host::RecordingService;
use tether_core::model::{DeviceResult, Recording};

use crate::control::Control;
use crate::failure;
use crate::launcher::path_text;
use crate::local::LocalSimulators;

/// x86sim ends a recording by itself after this long. Nobody watches a longer one.
const LONGEST: Duration = Duration::from_secs(3600);

pub struct Recordings {
    simulators: Arc<LocalSimulators>,
    /// Where a movie goes that nobody named a file for.
    folder: PathBuf,
}

/// The recorder's answer to each of its commands.
#[derive(Deserialize)]
struct Answer {
    recording: bool,
    path: Option<PathBuf>,
}

impl Recordings {
    pub fn new(simulators: Arc<LocalSimulators>, folder: PathBuf) -> Self {
        Self { simulators, folder }
    }

    async fn ask(&self, id: &str, action: &[&str], seconds: u64) -> DeviceResult<Answer> {
        let device = self.simulators.find(id, false).await?;
        let control = Control::new(&self.simulators.launcher, &device.path);
        let mut command = vec!["record"];
        command.extend_from_slice(action);
        let answer = control.read(&command, seconds).await?;
        serde_json::from_slice(&answer).map_err(|_| failure("x86sim's recorder gave no answer."))
    }

    async fn start(&self, id: &str, path: Option<PathBuf>) -> DeviceResult<PathBuf> {
        let name = self.simulators.find(id, false).await?.name;
        let path = path.unwrap_or_else(|| unused(&self.folder, &file_name(&name)));
        if let Some(folder) = path.parent() {
            tokio::fs::create_dir_all(folder)
                .await
                .map_err(|_| failure("The folder for the recording cannot be made."))?;
        }
        let longest = LONGEST.as_secs().to_string();
        let start = ["start", path_text(&path)?, "--max", &longest];
        let answer = self.ask(id, &start, 60).await?;
        Ok(answer.path.unwrap_or(path))
    }
}

/// "Work 2027-01-02 at 14.05.09.mp4".
fn file_name(device: &str) -> String {
    let device = device.replace(['/', '\0'], "-");
    let now = chrono::Local::now().format("%Y-%m-%d at %H.%M.%S");
    format!("{} {now}.mp4", device.trim_start_matches(['.', '-']))
}

/// `name` in `folder`, with a number when that is taken.
fn unused(folder: &Path, name: &str) -> PathBuf {
    let base = name.trim_end_matches(".mp4");
    let mut path = folder.join(name);
    let mut count = 2;
    while path.symlink_metadata().is_ok() {
        path = folder.join(format!("{base} {count}.mp4"));
        count += 1;
    }
    path
}

#[async_trait]
impl RecordingService for Recordings {
    async fn start_recording(
        &self,
        device_id: &str,
        path: Option<PathBuf>,
    ) -> Result<Recording, String> {
        let started_at = SystemTime::now();
        let path = self.start(device_id, path).await;
        Ok(Recording {
            device_id: device_id.into(),
            path: path.map_err(said)?.display().to_string(),
            started_at,
        })
    }

    async fn recording_status(&self, device_id: &str) -> Result<bool, String> {
        let answer = self.ask(device_id, &["status"], 30).await;
        answer.map(|answer| answer.recording).map_err(said)
    }

    async fn stop_recording(&self, device_id: &str) -> Result<PathBuf, String> {
        // The recorder writes the end of the movie first.
        let answer = self.ask(device_id, &["stop"], 90).await.map_err(said)?;
        answer
            .path
            .ok_or_else(|| "x86sim did not say where the recording is.".into())
    }
}

fn said(error: tether_core::model::DeviceError) -> String {
    error.to_string()
}
