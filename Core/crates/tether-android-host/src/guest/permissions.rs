//! The runtime permissions of one installed app: reading what was decided, and forgetting it.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde_json::{Value, json};
use tether_core::app_actions::PrivacyService;
use tether_core::model::{DeviceError, DeviceResult};

use crate::parse::shell_quoted;
use crate::reader::check;
use crate::session::{AndroidSession, android_permissions};

/// What Android recorded for one runtime permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    pub granted: bool,
    /// Refused by someone, as opposed to never asked for.
    pub refused: bool,
}

/// Decisions by the name of the Android permission.
pub type Decisions = BTreeMap<String, Decision>;

/// The runtime permissions of the device's first user in `dumpsys package` output, or `None` when
/// it does not describe the app. Permissions an app gets with its installation are listed in a
/// section of their own, which does not count here.
pub fn decisions(package: &str, text: &str) -> Option<Decisions> {
    let this = format!("Package [{package}]");
    let mut found = None;
    let (mut in_package, mut first_user, mut in_runtime) = (false, false, false);
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line.starts_with("Package [") {
            in_package = line.starts_with(&this);
            (first_user, in_runtime) = (false, false);
            if in_package {
                found.get_or_insert_with(Decisions::new);
            }
        } else if line.starts_with("Hidden system packages:") {
            // What updates replaced, under the same names.
            break;
        } else if !in_package {
            continue;
        } else if let Some(user) = user_of(line) {
            (first_user, in_runtime) = (user == "0", false);
        } else if line == "runtime permissions:" {
            in_runtime = first_user;
        } else if in_runtime {
            let Some((name, decision)) = decision_in(line) else {
                in_runtime = false;
                continue;
            };
            found
                .get_or_insert_with(Decisions::new)
                .insert(name.to_owned(), decision);
        }
    }
    found
}

/// The number in `User 0: …`.
fn user_of(line: &str) -> Option<&str> {
    let (number, _) = line.strip_prefix("User ")?.split_once(':')?;
    (!number.is_empty() && number.bytes().all(|c| c.is_ascii_digit())).then_some(number)
}

/// `android.permission.CAMERA: granted=false, flags=[ USER_SET|USER_FIXED]`
fn decision_in(line: &str) -> Option<(&str, Decision)> {
    let (name, rest) = line.split_once(": granted=")?;
    let named = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'.';
    if name.is_empty() || !name.bytes().all(named) {
        return None;
    }
    let (granted, flags) = match rest.strip_prefix("true") {
        Some(flags) => (true, flags),
        None => (false, rest.strip_prefix("false")?),
    };
    let refused = !granted
        && flags
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|flag| matches!(flag, "USER_SET" | "USER_FIXED"));
    Some((name, Decision { granted, refused }))
}

/// The decisions by the names Tether has for them. A service nobody decided on is left out, and
/// one that was granted in part only reads `partial`. Only what can be granted again under the
/// same name is told: a service whose permissions belong to another one as well is left to that
/// one.
pub fn entries(package: &str, decided: &Decisions, api_level: u32) -> Vec<Value> {
    let mut services = vec![
        PrivacyService::Location,
        PrivacyService::Contacts,
        PrivacyService::Calendar,
        PrivacyService::Photos,
        PrivacyService::Microphone,
        PrivacyService::Camera,
        PrivacyService::Motion,
        PrivacyService::Notifications,
    ];
    if api_level >= 33 {
        services.push(PrivacyService::MediaLibrary);
    }
    let entry = |service: PrivacyService, authorization: &str| json!({"bundle_id": package, "service": service.as_str(), "authorization": authorization});
    let mut entries: Vec<Value> = services
        .into_iter()
        .filter_map(|service| {
            let decisions: Vec<Decision> = android_permissions(service, api_level)?
                .into_iter()
                .filter_map(|name| decided.get(name).copied())
                .collect();
            let granted = decisions.iter().filter(|one| one.granted).count();
            let authorization = if granted > 0 && granted == decisions.len() {
                "granted"
            } else if granted > 0 {
                "partial"
            } else if decisions.iter().any(|one| one.refused) {
                "denied"
            } else {
                return None;
            };
            Some(entry(service, authorization))
        })
        .collect();
    if decided
        .get("android.permission.ACCESS_BACKGROUND_LOCATION")
        .is_some_and(|decision| decision.granted)
    {
        entries.push(entry(PrivacyService::LocationAlways, "granted"));
    }
    entries
}

/// Letters, digits and underscores in dotted parts that each start with a letter.
fn is_package(name: &str) -> bool {
    name.len() <= 255
        && name.split('.').all(|part| {
            part.starts_with(|c: char| c.is_ascii_alphabetic())
                && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        })
}

impl AndroidSession {
    async fn decisions(&self, package: &str) -> DeviceResult<Decisions> {
        if !is_package(package) {
            return Err(DeviceError::OperationFailed(
                "Give the Android package name of the app.".into(),
            ));
        }
        let text = check(
            self.adb(),
            self.serial(),
            &format!("dumpsys package {}", shell_quoted(package)),
            Duration::from_secs(20),
            &format!("reading the permissions of {package}"),
        )
        .await?;
        decisions(package, &text).ok_or_else(|| {
            DeviceError::OperationFailed(format!("{package} is not installed on this device."))
        })
    }

    pub(crate) async fn app_permissions(&self, package: Option<&str>) -> DeviceResult<Value> {
        let Some(package) = package else {
            return Err(DeviceError::Unsupported(
                "listing the permissions of every app at once on Android".into(),
            ));
        };
        let decided = self.decisions(package).await?;
        Ok(json!({ "entries": entries(package, &decided, self.api_level()) }))
    }

    /// Forgets what was decided about `service` for this app and no other: Android's
    /// `pm reset-permissions` takes no app and would reset every one of them.
    pub(crate) async fn reset_permissions(
        &self,
        service: PrivacyService,
        package: &str,
    ) -> DeviceResult<()> {
        let services = match service {
            PrivacyService::All => PrivacyService::ALL
                .into_iter()
                .filter(|one| *one != PrivacyService::All)
                .collect(),
            one => vec![one],
        };
        let names: BTreeSet<&str> = services
            .into_iter()
            .filter_map(|service| android_permissions(service, self.api_level()))
            .flatten()
            .collect();
        if names.is_empty() {
            return Err(DeviceError::Unsupported(format!(
                "changing the {} permission on Android",
                service.as_str()
            )));
        }
        let app = shell_quoted(package);
        let limit = Duration::from_secs(15);
        for (name, decision) in self.decisions(package).await? {
            if !names.contains(name.as_str()) {
                continue;
            }
            if decision.granted {
                check(
                    self.adb(),
                    self.serial(),
                    &format!("pm revoke {app} {name}"),
                    limit,
                    &format!("resetting permissions for {package}"),
                )
                .await?;
            }
            if decision.granted || decision.refused {
                // Older versions lack the command. The app is refused there until it asks again.
                self.shell(
                    &format!("pm clear-permission-flags {app} {name} user-set user-fixed"),
                    limit,
                )
                .await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tether_core::app_actions::PermissionChange;
    use tether_core::device::DeviceSession;

    use super::*;
    use crate::fake_adb::Reply;
    use crate::session::tests::session_with;

    const DUMP: &str = "Permissions:
  Permission [com.example.lakeside.DYNAMIC] (1a2b3c):
Packages:
  Package [com.example.lakeside.test] (4d5e6f):
    User 0: ceDataInode=1 installed=true
      runtime permissions:
        android.permission.RECORD_AUDIO: granted=true, flags=[ USER_SET]
  Package [com.example.lakeside] (7a8b9c):
    install permissions:
      android.permission.INTERNET: granted=true
    User 0: ceDataInode=2 installed=true hidden=false
      gids=[3003]
      runtime permissions:
        android.permission.ACCESS_FINE_LOCATION: granted=false, flags=[ USER_SET|USER_FIXED]
        android.permission.ACCESS_COARSE_LOCATION: granted=true, flags=[ USER_SET]
        android.permission.POST_NOTIFICATIONS: granted=false, flags=[ USER_SENSITIVE_WHEN_GRANTED]
        android.permission.CAMERA: granted=true, flags=[ USER_SET|USER_SENSITIVE_WHEN_GRANTED]
        android.permission.READ_CONTACTS: granted=false, flags=[ USER_SET]
      disabledComponents:
        com.example.lakeside.Alias
    User 10: ceDataInode=3 installed=true
      runtime permissions:
        android.permission.CAMERA: granted=false, flags=[ USER_SET]
Hidden system packages:
  Package [com.example.lakeside] (0f1e2d):
    User 0: ceDataInode=2 installed=true
      runtime permissions:
        android.permission.READ_CALENDAR: granted=true
";

    #[tokio::test]
    async fn lists_what_was_decided_for_one_app_and_its_first_user() {
        let (session, _adb) = session_with(|_| Reply::ok(DUMP), None, None).await;
        let list = session
            .list_app_permissions(Some("com.example.lakeside"))
            .await
            .unwrap();
        let entry = |service: &str, authorization: &str| json!({"bundle_id": "com.example.lakeside", "service": service, "authorization": authorization});
        // Nobody was asked about notifications yet.
        assert_eq!(
            list,
            json!({"entries": [
                entry("location", "partial"),
                entry("contacts", "denied"),
                entry("camera", "granted"),
            ]})
        );
        let error = session.list_app_permissions(None).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "This device does not support listing the permissions of every app at once on Android."
        );
    }

    #[tokio::test]
    async fn an_app_that_is_not_there_has_no_permissions() {
        let (session, adb) = session_with(
            |_| Reply::ok("Unable to find package: com.example.other"),
            None,
            None,
        )
        .await;
        let error = |package| {
            let session = &session;
            async move {
                let error = session.list_app_permissions(Some(package)).await;
                error.unwrap_err().to_string()
            }
        };
        assert_eq!(
            error("com.example.other").await,
            "com.example.other is not installed on this device."
        );
        for name in ["com.example; reboot", "-a", "", "com..example"] {
            assert_eq!(
                error(name).await,
                "Give the Android package name of the app."
            );
        }
        assert_eq!(adb.commands().len(), 2, "{:?}", adb.commands());
    }

    #[tokio::test]
    async fn resetting_one_app_leaves_the_others_alone() {
        let (session, adb) = session_with(|_| Reply::ok(DUMP), None, None).await;
        let app = "com.example.lakeside";
        session
            .change_permission(PermissionChange::Reset, PrivacyService::All, Some(app))
            .await
            .unwrap();
        let permission = |verb: &str, name: &str, more: &str| {
            format!("pm {verb} '{app}' android.permission.{name}{more}")
        };
        let forget =
            |name: &str| permission("clear-permission-flags", name, " user-set user-fixed");
        assert_eq!(
            adb.commands()[1..],
            [
                format!("dumpsys package '{app}'"),
                permission("revoke", "ACCESS_COARSE_LOCATION", ""),
                forget("ACCESS_COARSE_LOCATION"),
                forget("ACCESS_FINE_LOCATION"),
                permission("revoke", "CAMERA", ""),
                forget("CAMERA"),
                forget("READ_CONTACTS"),
            ]
        );
        let before = adb.commands().len();
        session
            .change_permission(PermissionChange::Reset, PrivacyService::Contacts, Some(app))
            .await
            .unwrap();
        assert_eq!(adb.commands()[before + 1..], [forget("READ_CONTACTS")]);
        let error = session
            .change_permission(PermissionChange::Reset, PrivacyService::Siri, Some(app))
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "This device does not support changing the siri permission on Android."
        );
    }
}
