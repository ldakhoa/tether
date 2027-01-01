//! What a build for a lab phone says about itself, read from the file this machine is about to
//! install. The hub checked the build too, but the apps a phone keeps between holds are this
//! machine's to protect, so the app ID is not taken from the hub.
//!
//! An iOS build also has its provisioning profile read, for one question: would the phone take
//! it? Nothing else in the profile is looked at, and nothing from it leaves this module.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;
use std::time::SystemTime;

use flate2::read::DeflateDecoder;
use plist::stream::{Event, Reader};
use rawzip::{CompressionMethod, RECOMMENDED_BUFFER_SIZE, ZipArchive};
use tether_core::lab::LabPlatform;
use tether_core::tools::call::exact_app_id;
use tether_hub_link::agent::{
    BUILD_FOR_OTHER_PLATFORM, BUILD_FOR_SIMULATORS, BUILD_UNREADABLE, PROFILE_EXPIRED,
    PROFILE_UNREADABLE, PROFILE_WITHOUT_PHONE,
};

/// The most entries a build may have. The hub's own limit is the same.
const MAX_ENTRIES: usize = 100_000;
/// The most an Info.plist or an AndroidManifest.xml may unpack to.
const MAX_MANIFEST: u64 = 4 * 1024 * 1024;
const MAX_PROFILE: u64 = 4 * 1024 * 1024;
/// How deep a property list may nest, and how much of one is read.
const MAX_DEPTH: usize = 64;
const MAX_EVENTS: usize = 500_000;
const MAX_TEXT: usize = 16 * 1024 * 1024;

/// The ID of the app in the build at `path`, for the phone with the hardware ID `hardware`.
/// Otherwise the fixed sentence that says why the phone does not take the build.
pub(crate) fn app_for(
    path: &Path,
    platform: LabPlatform,
    hardware: &str,
    now: SystemTime,
) -> Result<String, &'static str> {
    let extension = path.extension().and_then(|extension| extension.to_str());
    let app = match (extension, platform) {
        (Some("ipa"), LabPlatform::Ios) => ios(path, hardware, now)?,
        (Some("apk"), LabPlatform::Android) => android(path)?,
        _ => return Err(BUILD_FOR_OTHER_PLATFORM),
    };
    if !exact_app_id(&app) {
        return Err(BUILD_UNREADABLE);
    }
    Ok(app)
}

/// Verify an unpacked simulator app, before asking to install it.
pub fn simulator_app_id(path: &Path) -> Option<String> {
    if path.extension()? != "app" {
        return None;
    }
    let info = path.join("Info.plist");
    if info.metadata().ok()?.len() > MAX_MANIFEST {
        return None;
    }
    let mut fields = fields(
        &std::fs::read(info).ok()?,
        &[
            "CFBundleIdentifier",
            "CFBundleSupportedPlatforms",
            "CFBundleExecutable",
        ],
    )?;
    let Field::Text(id) = fields.remove("CFBundleIdentifier")? else {
        return None;
    };
    let Field::Texts(platforms) = fields.remove("CFBundleSupportedPlatforms")? else {
        return None;
    };
    let Field::Text(binary) = fields.remove("CFBundleExecutable")? else {
        return None;
    };
    (exact_app_id(&id)
        && platforms == ["iPhoneSimulator"]
        && Path::new(&binary).file_name()? == binary.as_str()
        && path.join(binary).is_file())
    .then_some(id)
}

fn android(path: &Path) -> Result<String, &'static str> {
    let found = entries(path, |name| {
        (name == "AndroidManifest.xml").then_some(MAX_MANIFEST)
    })
    .ok_or(BUILD_UNREADABLE)?;
    let [(_, manifest)] = found.as_slice() else {
        return Err(BUILD_UNREADABLE);
    };
    tether_hub_link::axml::package(manifest).ok_or(BUILD_UNREADABLE)
}

fn ios(path: &Path, hardware: &str, now: SystemTime) -> Result<String, &'static str> {
    // Names that differ only in case are one file where the app is unpacked, so they count too.
    let found = entries(path, |name| {
        let name = name.to_ascii_lowercase();
        let (app, file) = name.strip_prefix("payload/")?.split_once('/')?;
        match file {
            _ if !app.ends_with(".app") => None,
            "info.plist" => Some(MAX_MANIFEST),
            "embedded.mobileprovision" => Some(MAX_PROFILE),
            _ => None,
        }
    })
    .ok_or(BUILD_UNREADABLE)?;
    let named = |file: &str| {
        found
            .iter()
            .filter(|(name, _)| {
                name.rsplit('/')
                    .next()
                    .is_some_and(|last| last.eq_ignore_ascii_case(file))
            })
            .collect::<Vec<_>>()
    };
    let infos = named("Info.plist");
    let [(info_name, info)] = infos.as_slice() else {
        return Err(BUILD_UNREADABLE);
    };
    let root = info_name
        .strip_suffix("Info.plist")
        .filter(|root| root.starts_with("Payload/"))
        .ok_or(BUILD_UNREADABLE)?;
    let Some(Field::Text(app)) =
        fields(info, &["CFBundleIdentifier"]).and_then(|mut all| all.remove("CFBundleIdentifier"))
    else {
        return Err(BUILD_UNREADABLE);
    };
    let profiles = named("embedded.mobileprovision");
    let profile = match profiles.as_slice() {
        [] => return Err(BUILD_FOR_SIMULATORS),
        [(name, profile)] if *name == format!("{root}embedded.mobileprovision") => profile,
        _ => return Err(PROFILE_UNREADABLE),
    };
    takes_phone(profile, hardware, now)?;
    Ok(app)
}

/// Whether a provisioning profile still counts at `now` and is for the phone `hardware`.
fn takes_phone(profile: &[u8], hardware: &str, now: SystemTime) -> Result<(), &'static str> {
    const EXPIRES: &str = "ExpirationDate";
    const EVERY: &str = "ProvisionsAllDevices";
    const DEVICES: &str = "ProvisionedDevices";
    // A signed message around a property list in XML. The phone checks the signature; here a
    // forged profile would only bring the phone's own refusal later.
    let find =
        |bytes: &[u8], text: &[u8]| bytes.windows(text.len()).position(|window| window == text);
    let list = find(profile, b"<?xml").and_then(|start| {
        let end = find(&profile[start..], b"</plist>")? + b"</plist>".len();
        fields(&profile[start..start + end], &[EXPIRES, EVERY, DEVICES])
    });
    let list = list.ok_or(PROFILE_UNREADABLE)?;
    let Some(Field::Time(expires)) = list.get(EXPIRES) else {
        return Err(PROFILE_UNREADABLE);
    };
    if *expires <= now {
        return Err(PROFILE_EXPIRED);
    }
    let named = match list.get(DEVICES) {
        Some(Field::Texts(devices)) => devices
            .iter()
            .any(|device| device.eq_ignore_ascii_case(hardware)),
        _ => false,
    };
    if named || matches!(list.get(EVERY), Some(Field::Flag(true))) {
        Ok(())
    } else {
        Err(PROFILE_WITHOUT_PHONE)
    }
}

/// The entries of the archive that `limit` names a size for, each at most that long. None when
/// the archive cannot be read whole, or has a path that could name one of them in another way.
fn entries(path: &Path, limit: impl Fn(&str) -> Option<u64>) -> Option<Vec<(String, Vec<u8>)>> {
    let mut buffer = vec![0; RECOMMENDED_BUFFER_SIZE];
    let archive = ZipArchive::from_file(File::open(path).ok()?, &mut buffer).ok()?;
    let mut found = Vec::new();
    let mut seen = 0;
    let mut entries = archive.entries(&mut buffer);
    while let Some(header) = entries.next_entry().ok()? {
        seen += 1;
        if seen > MAX_ENTRIES {
            return None;
        }
        let path = header.file_path();
        let name = std::str::from_utf8(path.as_bytes()).ok()?;
        let plain = name.strip_suffix('/').unwrap_or(name);
        if plain.contains('\\') || plain.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return None;
        }
        let Some(limit) = limit(name) else {
            continue;
        };
        let entry = archive.get_entry(header.wayfinder()).ok()?;
        let mut bytes = Vec::new();
        let read = match header.compression_method() {
            CompressionMethod::STORE => entry
                .verifying_reader(entry.reader())
                .take(limit + 1)
                .read_to_end(&mut bytes),
            CompressionMethod::DEFLATE => entry
                .verifying_reader(DeflateDecoder::new(entry.reader()))
                .take(limit + 1)
                .read_to_end(&mut bytes),
            _ => return None,
        };
        read.ok()?;
        // A few copies of one name are refused by the caller; many would only use memory.
        if bytes.len() as u64 > limit || found.len() >= 4 {
            return None;
        }
        found.push((name.to_owned(), bytes));
    }
    Some(found)
}

/// One value of a property list, of the kinds read here.
enum Field {
    Text(String),
    Texts(Vec<String>),
    Time(SystemTime),
    Flag(bool),
}

/// The values the property list `bytes` has for `wanted` at its top level. Read as a stream, so
/// that neither its depth nor its size decides how much stack or memory this takes. None when
/// the list cannot be read whole or has one of the keys twice.
fn fields(bytes: &[u8], wanted: &[&str]) -> Option<HashMap<String, Field>> {
    let mut found = HashMap::new();
    let mut depth = 0usize;
    let mut key: Option<String> = None;
    // The strings of the array that is read now, when its key is wanted.
    let mut texts: Option<Vec<String>> = None;
    let mut text_left = MAX_TEXT;
    let mut ended = false;
    for (index, event) in Reader::new(Cursor::new(bytes)).enumerate() {
        let event = event.ok()?;
        if index >= MAX_EVENTS || ended {
            return None;
        }
        if let Event::String(text) = &event {
            text_left = text_left.checked_sub(text.len())?;
        }
        if depth == 0 {
            if !matches!(event, Event::StartDictionary(_)) {
                return None;
            }
            depth = 1;
            continue;
        }
        if depth == 1 && key.is_none() {
            match event {
                Event::String(name) => key = Some(name.into_owned()),
                Event::EndCollection => ended = true,
                _ => return None,
            }
            continue;
        }
        let is_wanted = key.as_deref().is_some_and(|key| wanted.contains(&key));
        let value = match event {
            Event::StartArray(_) | Event::StartDictionary(_) => {
                if depth == 1 && is_wanted && matches!(event, Event::StartArray(_)) {
                    texts = Some(Vec::new());
                }
                depth += 1;
                if depth > MAX_DEPTH {
                    return None;
                }
                continue;
            }
            Event::EndCollection => {
                depth -= 1;
                if depth > 1 {
                    continue;
                }
                texts.take().map(Field::Texts)
            }
            Event::String(text) if depth == 2 && texts.is_some() => {
                texts.as_mut()?.push(text.into_owned());
                continue;
            }
            _ if depth > 1 => continue,
            Event::String(text) => Some(Field::Text(text.into_owned())),
            Event::Date(date) => Some(Field::Time(date.into())),
            Event::Boolean(flag) => Some(Field::Flag(flag)),
            _ => None,
        };
        let name = key.take()?;
        if is_wanted
            && let Some(value) = value
            && found.insert(name, value).is_some()
        {
            return None;
        }
    }
    ended.then_some(found)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Write;
    use std::time::Duration;

    use rawzip::ZipArchiveWriter;
    use rawzip::path::EntryPath;

    use super::*;

    pub(crate) const HARDWARE: &str = "00000000-000000000000A001";
    pub(crate) const APP: &str = "com.example.lakeside";

    /// An archive with these entries, stored as they are.
    pub(crate) fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut archive = ZipArchiveWriter::new(Vec::new());
        for (name, data) in entries {
            if name.ends_with('/') {
                archive.new_dir(*name).create().unwrap();
                continue;
            }
            // As it is, so that a test can write a name an archiver would clean up.
            let path = EntryPath::verbatim(name.as_bytes());
            let (mut entry, config) = archive.new_file(path).start().unwrap();
            let mut writer = config.wrap(&mut entry);
            writer.write_all(data).unwrap();
            let (_, descriptor) = writer.finish().unwrap();
            entry.finish(descriptor).unwrap();
        }
        archive.finish().unwrap()
    }

    pub(crate) fn info(app: &str) -> Vec<u8> {
        list(&format!(
            "<key>CFBundleIdentifier</key><string>{app}</string>"
        ))
    }

    fn list(body: &str) -> Vec<u8> {
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>{body}</dict></plist>")
            .into_bytes()
    }

    /// A profile as an app holds it: the list between bytes of the signed message around it.
    pub(crate) fn profile(expires: &str, devices: &str) -> Vec<u8> {
        let body = format!(
            "<key>Name</key><string>Private name</string><key>Entitlements</key><dict><key>ExpirationDate</key><string>not this one</string></dict><key>ExpirationDate</key><date>{expires}</date>{devices}"
        );
        [&b"\x30\x82\x01\x00"[..], &list(&body), b"\x00\x31\x82"].concat()
    }

    pub(crate) fn with_phone(hardware: &str) -> String {
        format!(
            "<key>ProvisionedDevices</key><array><string>other</string><string>{hardware}</string></array>"
        )
    }

    /// An app signed for [`HARDWARE`], valid for a long time.
    pub(crate) fn signed(app: &str) -> Vec<u8> {
        zip(&[
            ("Payload/Lakeside.app/Info.plist", &info(app)),
            (
                "Payload/Lakeside.app/embedded.mobileprovision",
                &profile("2100-01-01T00:00:00Z", &with_phone(HARDWARE)),
            ),
        ])
    }

    fn read(name: &str, bytes: &[u8], platform: LabPlatform) -> Result<String, &'static str> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        // 2026-12-22.
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_897_600);
        app_for(&path, platform, HARDWARE, now)
    }

    fn ipa(profile: &[u8]) -> Result<String, &'static str> {
        let bytes = zip(&[
            ("Payload/", b""),
            ("Payload/Lakeside.app/Info.plist", &info(APP)),
            ("Payload/Lakeside.app/embedded.mobileprovision", profile),
            // An extension has its own files, which say nothing about the app.
            (
                "Payload/Lakeside.app/PlugIns/Widget.appex/Info.plist",
                &info("com.example.lakeside.widget"),
            ),
        ]);
        read("build-1.ipa", &bytes, LabPlatform::Ios)
    }

    #[test]
    fn a_profile_decides_whether_the_phone_takes_an_app() {
        let later = "2027-12-01T00:00:00Z";
        let phone = with_phone(HARDWARE);
        assert_eq!(ipa(&profile(later, &phone)).as_deref(), Ok(APP));
        let lower = with_phone(&HARDWARE.to_lowercase());
        assert_eq!(ipa(&profile(later, &lower)).as_deref(), Ok(APP));
        let every = "<key>ProvisionsAllDevices</key><true/>";
        assert_eq!(ipa(&profile(later, every)).as_deref(), Ok(APP));
        assert_eq!(
            ipa(&profile("2026-12-01T00:00:00Z", &phone)),
            Err(PROFILE_EXPIRED)
        );
        for devices in [
            "",
            "<key>ProvisionsAllDevices</key><false/>",
            "<key>ProvisionedDevices</key><array/>",
            &with_phone("00000000-000000000000A002"),
            // Named, but not among the devices.
            &format!("<key>Note</key><array><string>{HARDWARE}</string></array>"),
            &format!("<key>Note</key><string>{HARDWARE}</string>"),
        ] {
            assert_eq!(
                ipa(&profile(later, devices)),
                Err(PROFILE_WITHOUT_PHONE),
                "{devices}"
            );
        }
    }

    #[test]
    fn a_profile_that_cannot_be_read_is_refused() {
        let deep = format!(
            "<key>a</key>{}{}",
            "<array>".repeat(MAX_DEPTH),
            "</array>".repeat(MAX_DEPTH)
        );
        for profile in [
            b"".to_vec(),
            b"no list".to_vec(),
            b"<?xml version=\"1.0\"?><plist><dict>".to_vec(),
            list("<key>ProvisionsAllDevices</key><true/>"),
            list("<key>ExpirationDate</key><string>2100-01-01T00:00:00Z</string>"),
            profile("2100-01-01T00:00:00Z", &deep),
            profile(
                "2100-01-01T00:00:00Z",
                "<key>ExpirationDate</key><date>2101-01-01T00:00:00Z</date>",
            ),
        ] {
            assert_eq!(ipa(&profile), Err(PROFILE_UNREADABLE));
        }
    }

    #[test]
    fn an_ios_build_has_one_app_with_one_id() {
        let info_name = "Payload/Lakeside.app/Info.plist";
        let profile_name = "Payload/Lakeside.app/embedded.mobileprovision";
        let profile = profile("2100-01-01T00:00:00Z", &with_phone(HARDWARE));
        let (app, kept) = (info(APP), info("com.example.kept"));
        let twice = list(
            "<key>CFBundleIdentifier</key><string>com.example.a</string><key>CFBundleIdentifier</key><string>com.example.b</string>",
        );
        let id = info("lakeside");
        let cases: [&[(&str, &[u8])]; 8] = [
            // No app, two apps, one file under two names, and a path that is one in disguise.
            &[(profile_name, &profile)],
            &[
                (info_name, &app),
                (profile_name, &profile),
                ("Payload/Other.app/Info.plist", &kept),
            ],
            &[
                (info_name, &app),
                (profile_name, &profile),
                ("Payload/Lakeside.app/info.plist", &kept),
            ],
            &[
                (info_name, &app),
                (profile_name, &profile),
                ("Payload/./Lakeside.app/Info.plist", &kept),
            ],
            &[
                (info_name, &app),
                (profile_name, &profile),
                ("Payload//Lakeside.app/Info.plist", &kept),
            ],
            // An ID that is none, two IDs, or no list at all.
            &[(info_name, &id), (profile_name, &profile)],
            &[(info_name, &twice), (profile_name, &profile)],
            &[(info_name, b"nothing"), (profile_name, &profile)],
        ];
        for entries in cases {
            assert_eq!(
                read("build-1.ipa", &zip(entries), LabPlatform::Ios),
                Err(BUILD_UNREADABLE)
            );
        }
        // Without a profile it is for simulators; another app's profile is not this app's.
        assert_eq!(
            read("build-1.ipa", &zip(&[(info_name, &app)]), LabPlatform::Ios),
            Err(BUILD_FOR_SIMULATORS)
        );
        let other = zip(&[
            (info_name, &app),
            ("Payload/Other.app/embedded.mobileprovision", &profile),
        ]);
        assert_eq!(
            read("build-1.ipa", &other, LabPlatform::Ios),
            Err(PROFILE_UNREADABLE)
        );
        assert_eq!(
            read("build-1.ipa", b"not an archive", LabPlatform::Ios),
            Err(BUILD_UNREADABLE)
        );
    }

    #[test]
    fn an_apk_names_its_package_itself() {
        let manifest = tether_hub_link::axml::manifest_for_tests(&["com.example.notes"]);
        let one = zip(&[("AndroidManifest.xml", &manifest)]);
        assert_eq!(
            read("build-1.apk", &one, LabPlatform::Android).as_deref(),
            Ok("com.example.notes")
        );
        let other = tether_hub_link::axml::manifest_for_tests(&["com.example.kept"]);
        for bytes in [
            zip(&[
                ("AndroidManifest.xml", &manifest),
                ("AndroidManifest.xml", &other),
            ]),
            zip(&[("classes.dex", b"dex")]),
            zip(&[(
                "AndroidManifest.xml",
                b"<manifest package='com.example.notes'/>",
            )]),
        ] {
            assert_eq!(
                read("build-1.apk", &bytes, LabPlatform::Android),
                Err(BUILD_UNREADABLE)
            );
        }
        for (name, platform) in [
            ("build-1.apk", LabPlatform::Ios),
            ("build-1.ipa", LabPlatform::Android),
        ] {
            assert_eq!(read(name, &one, platform), Err(BUILD_FOR_OTHER_PLATFORM));
        }
    }
}
