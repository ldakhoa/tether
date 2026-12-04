//! The device language and region and an app's files as they cross the boundary.
//!
//! A container is a `group`: `None` is the app's data container, a name is that app group's
//! container. Paths inside a container are relative and already checked by the core; the Swift
//! side checks them again against the real location of the file.

use tether_core::app_files::{AppContainer, AppFileEntry, FileKind};
use tether_core::locale::{DeviceLocale, LocaleChange};

/// `TetherCore.DeviceLocale`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDeviceLocale {
    /// A language code such as `fr` or `zh-Hans`.
    pub language: String,
    /// A region code such as `FR`; `None` when the device has none.
    pub region: Option<String>,
}

impl From<DeviceLocale> for FfiDeviceLocale {
    fn from(value: DeviceLocale) -> Self {
        Self {
            language: value.language,
            region: value.region,
        }
    }
}

impl From<&DeviceLocale> for FfiDeviceLocale {
    fn from(value: &DeviceLocale) -> Self {
        value.clone().into()
    }
}

impl From<FfiDeviceLocale> for DeviceLocale {
    fn from(value: FfiDeviceLocale) -> Self {
        DeviceLocale::new(value.language, value.region)
    }
}

/// `TetherCore.LocaleChange`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLocaleChange {
    /// What the device restarted to show the change ("the home screen").
    pub restarted: Vec<String>,
    /// Whether apps that are already running switch by themselves.
    pub running_apps_follow: bool,
}

impl From<FfiLocaleChange> for LocaleChange {
    fn from(value: FfiLocaleChange) -> Self {
        Self {
            restarted: value.restarted,
            running_apps_follow: value.running_apps_follow,
        }
    }
}

impl From<LocaleChange> for FfiLocaleChange {
    fn from(value: LocaleChange) -> Self {
        Self {
            restarted: value.restarted,
            running_apps_follow: value.running_apps_follow,
        }
    }
}

/// `TetherCore.AppFileEntry`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiAppFileEntry {
    pub name: String,
    /// "file", "folder", "link" or "other".
    pub kind: String,
    pub size: u64,
    /// Seconds since 1970.
    pub modified: Option<i64>,
}

impl From<AppFileEntry> for FfiAppFileEntry {
    fn from(value: AppFileEntry) -> Self {
        Self {
            name: value.name,
            kind: value.kind.as_str().to_owned(),
            size: value.size,
            modified: value.modified,
        }
    }
}

impl From<FfiAppFileEntry> for AppFileEntry {
    fn from(value: FfiAppFileEntry) -> Self {
        Self {
            name: value.name,
            kind: FileKind::from_name(&value.kind),
            size: value.size,
            modified: value.modified,
        }
    }
}

/// The `group` argument for a container.
pub fn group_of(container: &AppContainer) -> Option<String> {
    match container {
        AppContainer::Data => None,
        AppContainer::Group(group) => Some(group.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip() {
        let locale = DeviceLocale::new("fr", Some("FR".into()));
        assert_eq!(DeviceLocale::from(FfiDeviceLocale::from(&locale)), locale);
        let entry = AppFileEntry {
            name: "a.txt".into(),
            kind: FileKind::Link,
            size: 3,
            modified: Some(9),
        };
        assert_eq!(
            AppFileEntry::from(FfiAppFileEntry::from(entry.clone())),
            entry
        );
        let change = LocaleChange {
            restarted: vec!["the home screen".into()],
            running_apps_follow: true,
        };
        assert_eq!(
            LocaleChange::from(FfiLocaleChange::from(change.clone())),
            change
        );
    }

    #[test]
    fn a_container_is_a_group_or_nothing() {
        assert_eq!(group_of(&AppContainer::Data), None);
        assert_eq!(
            group_of(&AppContainer::Group("group.x".into())).as_deref(),
            Some("group.x")
        );
        assert_eq!(AppContainer::from_group(None), AppContainer::Data);
    }
}
