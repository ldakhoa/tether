//! A probe that reads made-up phones from a JSON file instead of asking `devicectl` and `adb`,
//! so that the `tether lab` commands and a lab host can be run end to end on a Mac where a
//! person's own phone may be plugged in, without touching it.
//!
//! Debug builds only: [`from_environment`] returns None in a release build whatever the
//! environment says, so a shipped `tether` always asks the real tools.
//!
//! The file looks like this; an uninstall removes the app from the file:
//!
//! ```json
//! {
//!   "phones": [{"id": "00000000-0000-0000-0000-00000000A001", "platform": "ios",
//!               "hardware": "00000000-000000000000A001", "connection": "usb",
//!               "model": "iPhone 18", "os": "27.2", "form": "phone", "condition": "ready"}],
//!   "apps": {"00000000-0000-0000-0000-00000000A001": ["com.example.kept"]}
//! }
//! ```
//!
//! `"marks"` may say more about an Android phone, by its ID ([`Marks`]).

use std::collections::BTreeMap;
use std::path::PathBuf;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use super::{Attached, LabPlatform, Marks, PhoneProbe, Scope, Sighting};

/// The variable that names the fixture file.
pub const VARIABLE: &str = "TETHER_LAB_FIXTURE";

#[derive(Debug, Default, Serialize, Deserialize)]
struct Fixture {
    #[serde(default)]
    phones: Vec<Attached>,
    #[serde(default)]
    apps: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    marks: BTreeMap<String, Marks>,
}

pub struct FixtureProbe {
    path: PathBuf,
}

impl FixtureProbe {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    fn read(&self) -> Result<Fixture, String> {
        let data = std::fs::read(&self.path).map_err(|_| "fixture_unreadable".to_owned())?;
        serde_json::from_slice(&data).map_err(|_| "fixture_damaged".to_owned())
    }
}

/// The fixture probe named by `TETHER_LAB_FIXTURE`, in a debug build only.
pub fn from_environment() -> Option<FixtureProbe> {
    if !cfg!(debug_assertions) {
        return None;
    }
    let path = std::env::var_os(VARIABLE).filter(|value| !value.is_empty())?;
    Some(FixtureProbe::new(path))
}

#[async_trait]
impl PhoneProbe for FixtureProbe {
    async fn attached(&self, scope: Scope<'_>) -> Result<Sighting, String> {
        Ok(Sighting {
            phones: self
                .read()?
                .phones
                .into_iter()
                .filter(|phone| scope.includes_phone(phone.platform, &phone.id))
                .collect(),
            answered: vec![LabPlatform::Ios, LabPlatform::Android],
        })
    }

    async fn apps(&self, phone: &Attached) -> Result<Vec<String>, String> {
        Ok(self.read()?.apps.remove(&phone.id).unwrap_or_default())
    }

    async fn marks(&self, phone: &Attached) -> Result<Marks, String> {
        let mut fixture = self.read()?;
        let mut marks = fixture.marks.remove(&phone.id).unwrap_or_default();
        if phone.platform == LabPlatform::Android {
            for app in fixture.apps.remove(&phone.id).unwrap_or_default() {
                marks.installed_at.entry(app).or_insert(1);
            }
        }
        Ok(marks)
    }

    async fn uninstall(&self, phone: &Attached, app: &str) -> Result<(), String> {
        let mut fixture = self.read()?;
        if let Some(apps) = fixture.apps.get_mut(&phone.id) {
            apps.retain(|known| known != app);
        }
        let data = serde_json::to_vec_pretty(&fixture).map_err(|error| error.to_string())?;
        std::fs::write(&self.path, data).map_err(|_| "fixture_unwritable".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_fixture_lists_its_phones_and_forgets_what_is_uninstalled() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("phones.json");
        std::fs::write(
            &path,
            r#"{"phones": [{"id": "PHONE-A", "platform": "ios", "hardware": "HW-A",
                "connection": "usb", "model": "iPhone 18", "os": "27.2", "form": "phone",
                "condition": "locked"}],
                "apps": {"PHONE-A": ["com.example.a", "com.example.b"]}}"#,
        )
        .unwrap();
        let probe = FixtureProbe::new(&path);
        let phones = probe.attached(Scope::All).await.unwrap().phones;
        assert!(
            probe
                .attached(Scope::Only(&[(LabPlatform::Ios, "OTHER".into())]))
                .await
                .unwrap()
                .phones
                .is_empty()
        );
        assert_eq!(phones[0].condition, super::super::Condition::Locked);
        assert!(!phones[0].virtual_device);
        probe.uninstall(&phones[0], "com.example.a").await.unwrap();
        assert_eq!(probe.apps(&phones[0]).await.unwrap(), ["com.example.b"]);
    }
}
