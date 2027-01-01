//! Movies the page may save. A download cannot carry the connection's keys, so the browser is
//! told a random name over its encrypted connection, which is good for one download.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::lock;

pub(crate) const PREFIX: &str = "/downloads/";
/// How long a name stays good.
const LIFETIME: Duration = Duration::from_secs(15 * 60);
/// Offering one more forgets the oldest.
const KEPT: usize = 32;

#[derive(Default)]
pub(crate) struct Downloads {
    offered: Mutex<Vec<(String, PathBuf, Instant)>>,
    /// Which browser started the recording that runs on a device.
    recording: Mutex<HashMap<String, String>>,
}

impl Downloads {
    /// Notes that `client` started a recording.
    pub fn started(&self, device_id: &str, client: &str) {
        lock(&self.recording).insert(device_id.into(), client.into());
    }

    /// The answer to `client` for a recording that ended with `answer`. Only the browser that
    /// started it is offered the movie. Nobody is told where it is.
    pub fn stopped(&self, device_id: &str, client: &str, answer: &str) -> String {
        let answer: Value = serde_json::from_str(answer).unwrap_or_default();
        let message = answer["message"].as_str().unwrap_or("Saved the recording.");
        let own = lock(&self.recording).remove(device_id).as_deref() == Some(client);
        let offer = answer["file"]
            .as_str()
            .filter(|_| own)
            .and_then(|file| self.offer(Path::new(file)));
        match offer {
            Some(download) => json!({"message": message, "download": download}),
            None => json!({
                "message": format!("{} on this computer.", message.trim_end_matches('.')),
            }),
        }
        .to_string()
    }

    fn offer(&self, file: &Path) -> Option<Value> {
        let size = file.metadata().ok().filter(|file| file.is_file())?.len();
        let (one, other) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        let random = [one.into_bytes(), other.into_bytes()].concat();
        let name = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random);
        let mut offered = lock(&self.offered);
        offered.retain(|(_, _, at)| at.elapsed() < LIFETIME);
        if offered.len() >= KEPT {
            offered.remove(0);
        }
        offered.push((name.clone(), file.to_owned(), Instant::now()));
        Some(json!({
            "path": format!("{}{name}", &PREFIX[1..]),
            "name": file.file_name()?.to_string_lossy(),
            "size": size,
            "type": "video/mp4",
        }))
    }

    /// The file offered under `name`, which is then no longer on offer.
    pub fn claim(&self, name: &str) -> Option<PathBuf> {
        let mut offered = lock(&self.offered);
        let index = offered.iter().position(|(known, _, _)| known == name)?;
        let (_, file, at) = offered.remove(index);
        (at.elapsed() < LIFETIME).then_some(file)
    }
}
