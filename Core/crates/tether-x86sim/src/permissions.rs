//! What apps may do: the answers a phone keeps to its permission prompts.
//!
//! The launcher changes the services that `simctl privacy` knows. Limited photo access, speech
//! recognition, Face ID and tracking are records of the same kind in the phone's permission
//! database, which its system reads on every request, so those are written there. The choices
//! about notifications are kept by another part of the system, which reads them when it starts:
//! they can be listed here and not changed.
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use tether_core::app_actions::{PermissionChange, PrivacyService};
use tether_core::model::{DeviceError, DeviceResult};

use crate::control::Control;
use crate::failure;

const DATABASE: &str = "Library/TCC/TCC.db";
const NOTIFICATIONS: &str = "Library/BulletinBoard/VersionedSectionInfo.plist";
/// Where the location service keeps its choices, newest place first.
const LOCATION: [&str; 3] = [
    "var/root/Library/Caches/locationd/clients.plist",
    "Library/Caches/locationd/clients.plist",
    "Library/locationd/clients.plist",
];

/// The services of the permission database and what Tether calls them.
const SERVICES: [(&str, &str); 14] = [
    ("kTCCServiceCamera", "camera"),
    ("kTCCServiceMicrophone", "microphone"),
    ("kTCCServicePhotos", "photos"),
    ("kTCCServicePhotosAdd", "photos-add"),
    ("kTCCServiceAddressBook", "contacts"),
    ("kTCCServiceCalendar", "calendar"),
    ("kTCCServiceReminders", "reminders"),
    ("kTCCServiceMotion", "motion"),
    ("kTCCServiceMediaLibrary", "media-library"),
    ("kTCCServiceSiri", "siri"),
    ("kTCCServiceSpeechRecognition", "speech"),
    ("kTCCServiceFaceID", "face-id"),
    ("kTCCServiceUserTracking", "user-tracking"),
    ("kTCCServiceWillow", "home-kit"),
];

/// How a service is changed.
enum Way {
    /// By the launcher, under this name.
    Launcher(&'static str),
    /// In the database: the service, and the value and version of a grant.
    Database(&'static str, i64, i64),
}

fn way(service: PrivacyService) -> Option<Way> {
    Some(match service {
        PrivacyService::All => Way::Launcher("all"),
        PrivacyService::Calendar => Way::Launcher("calendar"),
        PrivacyService::ContactsLimited => Way::Launcher("contacts-limited"),
        PrivacyService::Contacts => Way::Launcher("contacts"),
        PrivacyService::Location => Way::Launcher("location"),
        PrivacyService::LocationAlways => Way::Launcher("location-always"),
        PrivacyService::PhotosAdd => Way::Launcher("photos-add"),
        PrivacyService::Photos => Way::Launcher("photos"),
        PrivacyService::MediaLibrary => Way::Launcher("media-library"),
        PrivacyService::Microphone => Way::Launcher("microphone"),
        PrivacyService::Motion => Way::Launcher("motion"),
        PrivacyService::Reminders => Way::Launcher("reminders"),
        PrivacyService::Siri => Way::Launcher("siri"),
        PrivacyService::Camera => Way::Launcher("camera"),
        PrivacyService::HomeKit => Way::Launcher("homekit"),
        PrivacyService::PhotosLimited => Way::Database("kTCCServicePhotos", 3, 2),
        PrivacyService::Speech => Way::Database("kTCCServiceSpeechRecognition", 2, 1),
        PrivacyService::FaceId => Way::Database("kTCCServiceFaceID", 2, 1),
        PrivacyService::UserTracking => Way::Database("kTCCServiceUserTracking", 2, 1),
        PrivacyService::Notifications | PrivacyService::NotificationsCritical => return None,
    })
}

impl Control {
    pub(crate) async fn change_permission(
        &self,
        change: PermissionChange,
        service: PrivacyService,
        app: Option<&str>,
    ) -> DeviceResult<()> {
        let way = way(service).ok_or_else(|| {
            DeviceError::Unsupported("changing notification permissions on Linux".into())
        })?;
        match way {
            Way::Launcher(name) => {
                let mut args = vec!["privacy", change.as_str(), name];
                args.extend(app);
                self.run(&args, 60).await?;
                if service == PrivacyService::All && change == PermissionChange::Reset {
                    // The launcher forgets the services it knows, and these are the others.
                    self.change_database(move |database| forget(database, None, app))?;
                }
                Ok(())
            }
            Way::Database(service, granted, version) => self.change_database(move |database| {
                let value = match change {
                    PermissionChange::Grant => granted,
                    PermissionChange::Revoke => 0,
                    PermissionChange::Reset => return forget(database, Some(service), app),
                };
                record(database, service, app.unwrap_or_default(), value, version)
            }),
        }
    }

    fn change_database(
        &self,
        change: impl FnOnce(&Connection) -> rusqlite::Result<()>,
    ) -> DeviceResult<()> {
        let file = self.data(DATABASE);
        if !file.exists() {
            return Err(failure(
                "The simulator has no permission database yet. It makes one when it first starts.",
            ));
        }
        open(&file, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .and_then(|database| change(&database))
            .map_err(|error| refused("update", &error))
    }

    pub(crate) fn permissions(&self, app: Option<&str>) -> DeviceResult<Value> {
        let database = self.data(DATABASE);
        let asked = if database.exists() {
            open(&database, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .and_then(|database| answers(&database, app))
                .map_err(|error| refused("read", &error))?
        } else {
            vec![]
        };
        let location = LOCATION.iter().map(|file| self.data(file));
        let location = location.into_iter().find(|file| file.exists());
        let mut entries = asked;
        if let Ok(saved) = plist::Value::from_file(self.data(NOTIFICATIONS)) {
            entries.extend(notifications(&saved, app));
        }
        if let Some(Ok(saved)) = location.map(plist::Value::from_file) {
            entries.extend(locations(&saved, app));
        }
        Ok(json!({"entries": entries}))
    }
}

fn refused(what: &str, error: &rusqlite::Error) -> DeviceError {
    DeviceError::OperationFailed(format!(
        "Could not {what} the simulator's permission database: {error}."
    ))
}

fn open(file: &Path, flags: OpenFlags) -> rusqlite::Result<Connection> {
    let database = Connection::open_with_flags(file, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    database.busy_timeout(Duration::from_secs(5))?;
    Ok(database)
}

fn forget(database: &Connection, service: Option<&str>, app: Option<&str>) -> rusqlite::Result<()> {
    database
        .execute(
            "DELETE FROM access WHERE client_type = 0
             AND (?1 IS NULL OR service = ?1) AND (?2 IS NULL OR client = ?2)",
            params![service, app],
        )
        .map(drop)
}

/// A simulator takes an app's bundle identifier (`client_type` 0) without a signature to match.
fn record(
    database: &Connection,
    service: &str,
    app: &str,
    value: i64,
    version: i64,
) -> rusqlite::Result<()> {
    database
        .execute(
            "INSERT INTO access (service, client, client_type, auth_value, auth_reason,
                                 auth_version, indirect_object_identifier, last_modified)
             VALUES (?1, ?2, 0, ?3, 2, ?4, 'UNUSED', unixepoch())
             ON CONFLICT (service, client, client_type, indirect_object_identifier) DO UPDATE SET
                auth_value = excluded.auth_value, auth_reason = excluded.auth_reason,
                auth_version = excluded.auth_version, last_modified = excluded.last_modified",
            params![service, app, value, version],
        )
        .map(drop)
}

/// One recorded decision, in the words of `list_app_permissions`.
fn entry(app: &str, service: &str, authorization: &str) -> Value {
    json!({"bundle_id": app, "service": service, "authorization": authorization})
}

/// "granted" or "denied".
fn decided(allowed: bool) -> &'static str {
    if allowed { "granted" } else { "denied" }
}

fn answers(database: &Connection, app: Option<&str>) -> rusqlite::Result<Vec<Value>> {
    let mut query = database.prepare(
        "SELECT client, service, auth_value, auth_version FROM access
         WHERE client_type = 0 AND (?1 IS NULL OR client = ?1)
         AND indirect_object_identifier = 'UNUSED' ORDER BY client, service",
    )?;
    let rows = query.query_map([app], |row| {
        let service: String = row.get(1)?;
        let known = SERVICES.iter().find(|(name, _)| *name == service);
        Ok(known.map(|(_, name)| (*name, row.get(0), row.get(2), row.get(3))))
    })?;
    let mut answers = vec![];
    for row in rows {
        if let Some((service, app, value, version)) = row? {
            let (app, value, version): (String, i64, i64) = (app?, value?, version?);
            let authorization = match value {
                0 => "denied",
                2 => "granted",
                3 => "limited",
                _ => "unknown",
            };
            let mut answer = entry(&app, service, authorization);
            answer["auth_value"] = value.into();
            answer["auth_version"] = version.into();
            answers.push(answer);
        }
    }
    Ok(answers)
}

/// The entry of an app is named after it: `icom.example.notes:`.
fn locations(saved: &plist::Value, app: Option<&str>) -> Vec<Value> {
    let entries: BTreeMap<_, _> = saved.as_dictionary().into_iter().flatten().collect();
    entries
        .into_iter()
        .filter_map(|(key, saved)| {
            let client = key.strip_prefix('i')?.strip_suffix(':')?;
            if client.is_empty() || app.is_some_and(|app| app != client) {
                return None;
            }
            let number = |key: &str| saved.as_dictionary()?.get(key)?.as_signed_integer();
            Some(
                match (number("Authorization"), number("AuthorizationStatus")) {
                    (Some(1), _) | (None, Some(1 | 2)) => entry(client, "location", "denied"),
                    // While the app is in use.
                    (Some(2), _) | (None, Some(4)) => entry(client, "location", "granted"),
                    (Some(4), _) | (None, Some(3)) => entry(client, "location-always", "granted"),
                    _ => return None,
                },
            )
        })
        .collect()
}

fn notifications(saved: &plist::Value, app: Option<&str>) -> Vec<Value> {
    let saved = unarchived(saved);
    let Some(all) = saved.as_dictionary() else {
        return vec![];
    };
    let sections = all.get("sectionInfo").and_then(plist::Value::as_dictionary);
    let sections: BTreeMap<_, _> = sections.unwrap_or(all).iter().collect();
    sections
        .into_iter()
        .filter(|(name, _)| app.is_none_or(|app| app == name.as_str()))
        .filter_map(|(name, section)| {
            // A section is often an archive of its own.
            let inner = section
                .as_data()
                .and_then(|data| plist::Value::from_reader(std::io::Cursor::new(data)).ok());
            let section = unarchived(inner.as_ref().unwrap_or(section));
            let section = section.as_dictionary()?;
            let settings = section
                .get("sectionInfoSettings")
                .and_then(plist::Value::as_dictionary)
                .unwrap_or(section);
            let number = |key: &str| settings.get(key)?.as_signed_integer();
            let switch = |key: &str| settings.get(key)?.as_boolean();
            let allowed = match number("authorizationStatus") {
                Some(status) if status != 0 => status >= 2,
                _ => switch("allowsNotifications")?,
            };
            let critical =
                number("criticalAlertSetting") == Some(2) || switch("critical") == Some(true);
            Some([
                entry(name, "notifications", decided(allowed)),
                entry(name, "notifications-critical", decided(allowed && critical)),
            ])
        })
        .flatten()
        .collect()
}

/// What a keyed archive holds, as plain values. Any other property list is returned as it is.
fn unarchived(archive: &plist::Value) -> plist::Value {
    let top = || {
        let root = archive.as_dictionary()?;
        if root.get("$archiver")?.as_string()? != "NSKeyedArchiver" {
            return None;
        }
        let objects = root.get("$objects")?.as_array()?;
        let top = root.get("$top")?.as_dictionary()?.get("root")?;
        resolved(top, objects, 0)
    };
    top().unwrap_or_else(|| archive.clone())
}

/// `value` with the objects it refers to in place of the references, as far down as an honest
/// archive goes.
fn resolved(value: &plist::Value, objects: &[plist::Value], depth: usize) -> Option<plist::Value> {
    if depth > 8 {
        return None;
    }
    let inner = |value: &plist::Value| resolved(value, objects, depth + 1);
    match value {
        plist::Value::Uid(at) => inner(objects.get(usize::try_from(at.get()).ok()?)?),
        plist::Value::Dictionary(entries) => {
            let list = |key: &str| entries.get(key).and_then(plist::Value::as_array);
            if let (Some(keys), Some(values)) = (list("NS.keys"), list("NS.objects")) {
                let pairs = keys.iter().zip(values);
                let pairs = pairs
                    .filter_map(|(key, value)| Some((inner(key)?.into_string()?, inner(value)?)));
                return Some(plist::Value::Dictionary(pairs.collect()));
            }
            if let Some(data) = entries.get("NS.data") {
                return Some(data.clone());
            }
            let plain = entries.iter().filter(|(key, _)| !key.starts_with('$'));
            let plain = plain.filter_map(|(key, value)| Some((key.clone(), inner(value)?)));
            Some(plist::Value::Dictionary(plain.collect()))
        }
        other => Some(other.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::Launcher;
    use plist::{Dictionary, Uid, Value as Plist};

    const NOTES: &str = "com.example.notes";

    fn dictionary<const N: usize>(entries: [(&str, Plist); N]) -> Plist {
        let entries = entries.map(|(key, value)| (key.to_owned(), value));
        Plist::Dictionary(entries.into_iter().collect::<Dictionary>())
    }

    fn phone() -> (tempfile::TempDir, Control) {
        let folder = tempfile::tempdir().unwrap();
        let control = Control::new(
            &Launcher::new("x86sim".into(), folder.path().into()),
            folder.path(),
        );
        let file = control.data(DATABASE);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        Connection::open(file)
            .unwrap()
            .execute_batch(
                "CREATE TABLE access (service TEXT, client TEXT, client_type INTEGER,
                    auth_value INTEGER, auth_reason INTEGER, auth_version INTEGER,
                    indirect_object_identifier TEXT DEFAULT 'UNUSED', last_modified INTEGER,
                    PRIMARY KEY (service, client, client_type, indirect_object_identifier));
                 INSERT INTO access VALUES ('kTCCServiceCamera', 'com.example.notes', 0, 2, 2, 1,
                    'UNUSED', 0), ('kTCCServiceUnknown', 'com.example.notes', 0, 2, 2, 1, 'UNUSED', 0);",
            )
            .unwrap();
        (folder, control)
    }

    #[tokio::test]
    async fn choices_the_launcher_does_not_know_are_kept_in_the_database() {
        let (_folder, control) = phone();
        let camera = json!({
            "bundle_id": NOTES, "service": "camera", "authorization": "granted", "auth_value": 2, "auth_version": 1,
        });
        assert_eq!(
            control.permissions(None).unwrap()["entries"],
            json!([camera])
        );

        let change = |change, service| control.change_permission(change, service, Some(NOTES));
        change(PermissionChange::Grant, PrivacyService::PhotosLimited)
            .await
            .unwrap();
        change(PermissionChange::Revoke, PrivacyService::Speech)
            .await
            .unwrap();
        let photos = json!({
            "bundle_id": NOTES, "service": "photos", "authorization": "limited", "auth_value": 3, "auth_version": 2,
        });
        let speech = json!({
            "bundle_id": NOTES, "service": "speech", "authorization": "denied", "auth_value": 0, "auth_version": 1,
        });
        let listed = control.permissions(Some(NOTES)).unwrap();
        assert_eq!(listed["entries"], json!([camera, photos, speech]));
        change(PermissionChange::Reset, PrivacyService::Speech)
            .await
            .unwrap();
        let listed = control.permissions(Some(NOTES)).unwrap();
        assert_eq!(listed["entries"], json!([camera, photos]));
        assert_eq!(
            control.permissions(Some("other")).unwrap()["entries"],
            json!([])
        );

        let notifications = change(PermissionChange::Grant, PrivacyService::Notifications).await;
        assert!(matches!(notifications, Err(DeviceError::Unsupported(_))));
    }

    #[test]
    fn location_choices_are_read_in_both_numberings() {
        let choice = |key, number: i64| dictionary([(key, number.into())]);
        let saved = dictionary([
            ("icom.example.notes:", choice("Authorization", 4)),
            ("icom.example.old:", choice("AuthorizationStatus", 4)),
            ("icom.example.asks:", choice("Authorization", 0)),
            ("system", choice("Authorization", 4)),
        ]);
        let listed = locations(&saved, None);
        assert_eq!(
            listed,
            [
                entry(NOTES, "location-always", "granted"),
                entry("com.example.old", "location", "granted"),
            ]
        );
        assert_eq!(locations(&saved, Some(NOTES)).len(), 1);
    }

    #[test]
    fn notification_choices_are_read_from_an_archive_in_an_archive() {
        let uid = |at| Plist::Uid(Uid::new(at));
        let archive = |objects: Vec<Plist>| {
            dictionary([
                ("$archiver", "NSKeyedArchiver".into()),
                ("$top", dictionary([("root", uid(1))])),
                ("$objects", Plist::Array(objects)),
            ])
        };
        let section = archive(vec![
            "$null".into(),
            dictionary([("sectionID", uid(2)), ("sectionInfoSettings", uid(3))]),
            NOTES.into(),
            dictionary([
                ("authorizationStatus", 2.into()),
                ("criticalAlertSetting", 2.into()),
            ]),
        ]);
        let mut bytes = vec![];
        section.to_writer_binary(&mut bytes).unwrap();
        let saved = dictionary([(
            "sectionInfo",
            dictionary([
                (NOTES, Plist::Data(bytes)),
                (
                    "com.example.quiet",
                    dictionary([("allowsNotifications", false.into())]),
                ),
                ("com.example.new", dictionary([])),
            ]),
        )]);
        let expected = [
            entry(NOTES, "notifications", "granted"),
            entry(NOTES, "notifications-critical", "granted"),
            entry("com.example.quiet", "notifications", "denied"),
            entry("com.example.quiet", "notifications-critical", "denied"),
        ];
        assert_eq!(notifications(&saved, None), expected);

        let keyed = archive(vec![
            "$null".into(),
            dictionary([
                ("NS.keys", Plist::Array(vec![uid(2)])),
                ("NS.objects", Plist::Array(vec![uid(3)])),
            ]),
            "sectionInfo".into(),
            dictionary([
                ("NS.keys", Plist::Array(vec![uid(4)])),
                ("NS.objects", Plist::Array(vec![uid(5)])),
            ]),
            NOTES.into(),
            dictionary([("allowsNotifications", true.into())]),
        ]);
        assert_eq!(
            notifications(&keyed, None),
            [
                entry(NOTES, "notifications", "granted"),
                entry(NOTES, "notifications-critical", "denied"),
            ]
        );
        // An archive that refers to itself ends.
        let circle = archive(vec!["$null".into(), dictionary([("again", uid(1))])]);
        assert_eq!(notifications(&circle, None), Vec::<Value>::new());
    }
}
