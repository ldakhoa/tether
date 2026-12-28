//! Tether's own settings and diagnostics: the foreign trait the app implements for
//! `get_tether_settings`, `set_tether_setting` and `export_diagnostics` (and the standalone host
//! for `set_up_device_control` and `remove_device_control`), its records, and the adapter that
//! makes it a `tether-core` `AppHost`.
//!
//! Rust owns which settings exist and which an agent may change (`tether_core::app_host`); the
//! app applies a change on the models Settings uses and writes the diagnostics zip.

use std::sync::Arc;

use async_trait::async_trait;
use tether_core::app_host::{AppHost, DiagnosticsExport, DiagnosticsSection, SettingReading};

/// One setting's current value: `"true"`, `"false"` or the word a choice holds.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSettingReading {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDiagnosticsSection {
    pub title: String,
    /// `collected`, `partly collected`, `failed` or `not collected`.
    pub status: String,
    pub files: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDiagnosticsExport {
    /// The zip that was written.
    pub path: String,
    pub bytes: u64,
    pub sections: Vec<FfiDiagnosticsSection>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiAppError {
    /// The app could not do it; the message says why, for the agent.
    #[error("{message}")]
    Refused { message: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiAppError {
    fn from(error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Refused {
            message: format!("Tether's settings failed unexpectedly: {}", error.reason),
        }
    }
}

/// Tether's settings and diagnostics, implemented in Swift by `AppAdapter` over the app's
/// `AgentAppControl`.
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiAppHost: Send + Sync {
    /// The current value of every setting an agent may change that this host offers. A setting
    /// left out is not offered here: it is neither listed nor changed.
    async fn read_settings(&self) -> Result<Vec<FfiSettingReading>, FfiAppError>;

    /// Changes one of those settings; `value` is `"true"`, `"false"` or a choice's word. Answers
    /// with one sentence on what happened.
    async fn change_setting(&self, key: String, value: String) -> Result<String, FfiAppError>;

    /// Whether this host writes a diagnostics zip; when it does not, `export_diagnostics` is
    /// not offered. Asked when the server decides what to list, so it must not wait.
    fn exports_diagnostics(&self) -> bool;

    /// Writes the scrubbed diagnostics zip into `folder`, which exists, and says what it holds.
    /// Opens no window and no Finder.
    async fn export_diagnostics(&self, folder: String)
    -> Result<FfiDiagnosticsExport, FfiAppError>;

    /// Whether this host sets up control of a real iPhone or iPad for an agent
    /// (`set_up_device_control`, `remove_device_control`). Asked when the server decides what to
    /// list, so it must not wait.
    fn offers_device_control(&self) -> bool;

    /// Builds, signs and installs the test runner on the device and starts it; `team` and
    /// `bundle_prefix` are nil for the ones used last. Answers with a sentence.
    async fn set_up_device_control(
        &self,
        device_id: String,
        team: Option<String>,
        bundle_prefix: Option<String>,
    ) -> Result<String, FfiAppError>;

    /// Removes control. Returns a diagnostic only if the runner could not be uninstalled.
    async fn remove_device_control(&self, device_id: String)
    -> Result<Option<String>, FfiAppError>;
}

pub struct AppHostAdapter(pub Arc<dyn FfiAppHost>);

fn message(error: FfiAppError) -> String {
    match error {
        FfiAppError::Refused { message } => message,
    }
}

#[async_trait]
impl AppHost for AppHostAdapter {
    async fn read_settings(&self) -> Result<Vec<SettingReading>, String> {
        let readings = self.0.read_settings().await.map_err(message)?;
        Ok(readings
            .into_iter()
            .map(|r| SettingReading {
                key: r.key,
                value: r.value,
            })
            .collect())
    }

    async fn change_setting(&self, key: &str, value: &str) -> Result<String, String> {
        self.0
            .change_setting(key.to_owned(), value.to_owned())
            .await
            .map_err(message)
    }

    fn exports_diagnostics(&self) -> bool {
        self.0.exports_diagnostics()
    }

    async fn export_diagnostics(&self, folder: &str) -> Result<DiagnosticsExport, String> {
        let export = self
            .0
            .export_diagnostics(folder.to_owned())
            .await
            .map_err(message)?;
        Ok(DiagnosticsExport {
            path: export.path,
            bytes: export.bytes,
            sections: export
                .sections
                .into_iter()
                .map(|s| DiagnosticsSection {
                    title: s.title,
                    status: s.status,
                    files: s.files,
                })
                .collect(),
        })
    }

    fn offers_device_control(&self) -> bool {
        self.0.offers_device_control()
    }

    async fn set_up_device_control(
        &self,
        device_id: &str,
        team: Option<&str>,
        bundle_prefix: Option<&str>,
    ) -> Result<String, String> {
        self.0
            .set_up_device_control(
                device_id.to_owned(),
                team.map(str::to_owned),
                bundle_prefix.map(str::to_owned),
            )
            .await
            .map_err(message)
    }

    async fn remove_device_control(&self, device_id: &str) -> Result<Option<String>, String> {
        self.0
            .remove_device_control(device_id.to_owned())
            .await
            .map_err(message)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct Recorder {
        changes: Mutex<Vec<(String, String)>>,
        folders: Mutex<Vec<String>>,
        refuses: bool,
    }

    #[async_trait]
    impl FfiAppHost for Recorder {
        async fn read_settings(&self) -> Result<Vec<FfiSettingReading>, FfiAppError> {
            if self.refuses {
                return Err(FfiAppError::Refused {
                    message: "Still starting.".into(),
                });
            }
            Ok(vec![FfiSettingReading {
                key: "appearance".into(),
                value: "dark".into(),
            }])
        }

        async fn change_setting(&self, key: String, value: String) -> Result<String, FfiAppError> {
            if self.refuses {
                return Err(FfiAppError::Refused {
                    message: "Still starting.".into(),
                });
            }
            self.changes.lock().unwrap().push((key.clone(), value));
            Ok(format!("Changed {key}."))
        }

        fn exports_diagnostics(&self) -> bool {
            !self.refuses
        }

        fn offers_device_control(&self) -> bool {
            !self.refuses
        }

        async fn set_up_device_control(
            &self,
            device_id: String,
            team: Option<String>,
            _bundle_prefix: Option<String>,
        ) -> Result<String, FfiAppError> {
            if self.refuses {
                return Err(FfiAppError::Refused {
                    message: "Still starting.".into(),
                });
            }
            Ok(format!(
                "Set up {device_id} with {}.",
                team.unwrap_or_default()
            ))
        }

        async fn remove_device_control(
            &self,
            device_id: String,
        ) -> Result<Option<String>, FfiAppError> {
            Ok(Some(format!("Could not uninstall on {device_id}.")))
        }

        async fn export_diagnostics(
            &self,
            folder: String,
        ) -> Result<FfiDiagnosticsExport, FfiAppError> {
            if self.refuses {
                return Err(FfiAppError::Refused {
                    message: "Still starting.".into(),
                });
            }
            self.folders.lock().unwrap().push(folder.clone());
            Ok(FfiDiagnosticsExport {
                path: format!("{folder}/d.zip"),
                bytes: 10,
                sections: vec![FfiDiagnosticsSection {
                    title: "System".into(),
                    status: "collected".into(),
                    files: 3,
                }],
            })
        }
    }

    #[tokio::test]
    async fn readings_changes_and_exports_reach_the_host_and_come_back() {
        let recorder = Arc::new(Recorder::default());
        let adapter = AppHostAdapter(recorder.clone());
        assert_eq!(
            adapter.read_settings().await.unwrap(),
            [SettingReading {
                key: "appearance".into(),
                value: "dark".into()
            }]
        );
        assert_eq!(
            adapter.change_setting("show_touches", "false").await,
            Ok("Changed show_touches.".to_owned())
        );
        assert_eq!(
            *recorder.changes.lock().unwrap(),
            [("show_touches".to_owned(), "false".to_owned())]
        );
        let export = adapter.export_diagnostics("/scratch").await.unwrap();
        assert_eq!(export.path, "/scratch/d.zip");
        assert_eq!(export.bytes, 10);
        assert_eq!(
            export.sections,
            [DiagnosticsSection {
                title: "System".into(),
                status: "collected".into(),
                files: 3
            }]
        );
        assert_eq!(*recorder.folders.lock().unwrap(), ["/scratch"]);
        assert!(adapter.exports_diagnostics());
        assert!(adapter.offers_device_control());
        assert_eq!(
            adapter
                .set_up_device_control("A", Some("TEAM123456"), None)
                .await,
            Ok("Set up A with TEAM123456.".to_owned())
        );
        assert_eq!(
            adapter.remove_device_control("A").await,
            Ok(Some("Could not uninstall on A.".to_owned()))
        );
    }

    #[tokio::test]
    async fn a_refusal_is_the_message() {
        let adapter = AppHostAdapter(Arc::new(Recorder {
            refuses: true,
            ..Recorder::default()
        }));
        assert_eq!(
            adapter.read_settings().await,
            Err("Still starting.".to_owned())
        );
        assert_eq!(
            adapter.change_setting("appearance", "dark").await,
            Err("Still starting.".to_owned())
        );
        assert_eq!(
            adapter.export_diagnostics("/x").await,
            Err("Still starting.".to_owned())
        );
        // What the host says about diagnostics passes through.
        assert!(!adapter.exports_diagnostics());
    }
}
