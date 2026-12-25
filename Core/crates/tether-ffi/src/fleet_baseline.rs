//! The baseline a disposable worker starts from, for Swift: `tether_hub_link::baseline` behind an
//! exported object. The worker opens it once, by its pin, and keeps it for its whole life, so the
//! version cannot be removed while a device made from it exists.

use std::path::Path;
use std::sync::Arc;

use tether_hub_link::baseline::{self, Held};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiFleetBaselineError {
    /// The baseline cannot be opened or copied; the message says why.
    #[error("{message}")]
    Refused { message: String },
}

fn refused(message: &str) -> FfiFleetBaselineError {
    FfiFleetBaselineError::Refused {
        message: message.to_owned(),
    }
}

/// What a worker needs to know about its baseline.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFleetBaselineInfo {
    /// `name@version`.
    pub id: String,
    /// The device type and runtime, or profile and system image, joined by `@`.
    pub spec: String,
    /// The ID the saved device had. None for a recipe.
    pub source: Option<String>,
}

/// How a copy of a saved device went.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFleetBaselineCopy {
    pub bytes: u64,
    /// False when the volume could not clone and every byte was copied.
    pub cloned: bool,
    pub ms: u64,
    /// The entries created directly in the destination.
    pub names: Vec<String>,
}

#[derive(uniffi::Object)]
pub struct FfiFleetBaseline {
    held: Held,
}

#[uniffi::export]
impl FfiFleetBaseline {
    /// Opens the baseline `pin` (`name@version#digest`) of the worker pool at `pool` and keeps it
    /// from being removed. The digest must match what is stored.
    #[uniffi::constructor]
    pub fn open(pool: String, pin: String) -> Result<Arc<Self>, FfiFleetBaselineError> {
        if !pin.contains('#') {
            return Err(refused("Name a baseline with its digest."));
        }
        let held = baseline::hold(Path::new(&pool), &pin).map_err(refused)?;
        if held.baseline.container().is_some() {
            return Err(refused(
                "This baseline is a container, which only the workers of a Linux machine start.",
            ));
        }
        Ok(Arc::new(Self { held }))
    }

    pub fn info(&self) -> FfiFleetBaselineInfo {
        let one = &self.held.baseline;
        FfiFleetBaselineInfo {
            id: one.id().to_owned(),
            spec: one.spec().to_owned(),
            source: one.image().map(|image| image.source.clone()),
        }
    }

    /// Copies the saved device's files into the private folder `to`, which is new with `create`.
    /// Every file is checked against the record while it is copied, and on an error nothing of
    /// the copy stays. Blocks until it is done.
    pub fn copy_to(
        &self,
        to: String,
        create: bool,
    ) -> Result<FfiFleetBaselineCopy, FfiFleetBaselineError> {
        let copied = self.held.copy_to(Path::new(&to), create).map_err(refused)?;
        Ok(FfiFleetBaselineCopy {
            bytes: copied.bytes,
            cloned: copied.cloned,
            ms: copied.ms,
            names: copied.names,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use tether_hub_link::baseline::{Baseline, Platform};

    #[test]
    fn a_worker_opens_exactly_the_pinned_baseline_and_keeps_it() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(root.path().join("1"))
            .unwrap();
        let spec = "pixel-9@system-images/android-36/google_apis/arm64-v8a/";
        let recipe = Baseline::create(root.path(), "phone@1", Platform::Android, spec).unwrap();
        let pool = root.path().to_string_lossy().into_owned();
        assert!(FfiFleetBaseline::open(pool.clone(), "phone@1".into()).is_err());
        let wrong = format!("phone@1#{}", "0".repeat(64));
        assert!(FfiFleetBaseline::open(pool.clone(), wrong).is_err());
        let open = FfiFleetBaseline::open(pool, recipe.pin()).unwrap();
        assert_eq!(open.info().spec, spec);
        assert_eq!(open.info().source, None);
        // A recipe holds no device to copy.
        let to = root.path().join("1/copy").to_string_lossy().into_owned();
        assert!(open.copy_to(to, true).is_err());
        assert!(baseline::remove(root.path(), "phone@1", None, true).is_err());
        drop(open);
        assert!(baseline::remove(root.path(), "phone@1", None, true).is_ok());

        let container = format!("phone@container/android@sha256:{}", "0".repeat(64));
        let pin = Baseline::create(root.path(), "box@1", Platform::Android, &container)
            .unwrap()
            .pin();
        let pool = root.path().to_string_lossy().into_owned();
        assert!(FfiFleetBaseline::open(pool, pin).is_err());
    }
}
