use std::fs;

use flate2::write::GzEncoder;
use rawzip::path::EntryPath;
use tar::EntryType;

use super::*;

const LIMIT: u64 = 1024 * 1024;
const MANIFEST: &[u8] = br#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="org.example.sample" android:versionName="2.1" android:versionCode="42"><application android:label="Tea &amp; Coffee"/></manifest>"#;
const PLIST: &[u8] = br#"<?xml version="1.0"?><plist version="1.0"><dict>
    <key>CFBundleExecutable</key><string>Program</string>
    <key>CFBundleDisplayName</key><string>Demo</string>
    <key>CFBundleIdentifier</key><string>org.example.demo</string>
    <key>CFBundleShortVersionString</key><string>2.3.4</string>
    <key>CFBundleVersion</key><integer>53</integer>
</dict></plist>"#;

fn ingest(
    bytes: &[u8],
    name: &str,
    limit: u64,
) -> std::result::Result<(Metadata, Vec<u8>), String> {
    ingest_unpacked(bytes, name, limit, limit)
}

fn ingest_unpacked(
    bytes: &[u8],
    name: &str,
    limit: u64,
    unpacked: u64,
) -> std::result::Result<(Metadata, Vec<u8>), String> {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("input");
    let output = temp.path().join("output");
    fs::write(&input, bytes).unwrap();
    File::create(&output).unwrap();
    let metadata = prepare(&input, name, &output, limit, unpacked)?;
    Ok((metadata, fs::read(output).unwrap()))
}

fn zip(files: &[(&str, u32, &[u8])]) -> Vec<u8> {
    zip_at(files, None)
}

fn zip_at(files: &[(&str, u32, &[u8])], modified: Option<i64>) -> Vec<u8> {
    let mut archive = ZipArchiveWriter::new(Vec::new());
    for &(name, mode, data) in files {
        if name.ends_with('/') {
            archive
                .new_dir(name)
                .unix_permissions(mode)
                .create()
                .unwrap();
        } else {
            let mut file = archive
                .new_file(EntryPath::verbatim(name.as_bytes()))
                .unix_permissions(mode);
            if let Some(time) = modified {
                file = file.last_modified(rawzip::time::UtcDateTime::from_unix(time));
            }
            let (mut entry, config) = file.start().unwrap();
            let mut writer = config.wrap(&mut entry);
            writer.write_all(data).unwrap();
            let (_, descriptor) = writer.finish().unwrap();
            entry.finish(descriptor).unwrap();
        }
    }
    archive.finish().unwrap()
}

fn tarball(files: &[(&str, EntryType, &[u8])]) -> Vec<u8> {
    let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for &(name, kind, data) in files {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(kind);
        header.set_mode(0o755);
        header.set_size(data.len() as u64);
        archive.append_data(&mut header, name, data).unwrap();
    }
    archive.into_inner().unwrap().finish().unwrap()
}

fn macho(platform: u32, minimum: u32) -> Vec<u8> {
    [
        0xfeedfacf,
        0x0100000c,
        0,
        2,
        1,
        24,
        0,
        0,
        0x32,
        24,
        platform,
        minimum << 16,
        0,
        0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect()
}

fn universal(platform: u32) -> Vec<u8> {
    let mut bytes: Vec<u8> = [
        0xcafebabe, 2, 0x0100000c, 0, 104, 56, 0, 0x01000007, 0, 48, 56, 0,
    ]
    .into_iter()
    .flat_map(u32::to_be_bytes)
    .collect();
    bytes.extend(macho(7, 16));
    bytes.extend(macho(platform, 16));
    bytes
}

fn bundle(executable: &[u8]) -> Vec<u8> {
    zip(&[
        ("Demo.app/", 0o040755, b""),
        ("Demo.app/Program", 0o107755, executable),
        ("Demo.app/Info.plist", 0o100644, PLIST),
        ("__MACOSX/._Demo.app", 0o644, b"ignored"),
    ])
}

#[test]
fn same_size_simulator_rebuilds_keep_distinct_file_times() {
    for (bytes, seconds) in [(b"before", 1_800_000_000), (b"after!", 1_800_000_010)] {
        let input = zip_at(
            &[
                ("Demo.app/Program", 0o100755, bytes),
                ("Demo.app/Info.plist", 0o100644, PLIST),
            ],
            Some(seconds),
        );
        let (_, output) = ingest(&input, "Demo.app.zip", LIMIT).unwrap();
        let archive = ZipArchive::from_slice(&output).unwrap();
        let mut entries = archive.entries();
        let program = entries.next_entry().unwrap().unwrap();
        assert_eq!(program.file_path().as_bytes(), b"Payload/Demo.app/Program");
        let expected = rawzip::time::UtcDateTime::from_unix(seconds);
        let actual = program.last_modified();
        assert_eq!(
            (actual.year(), actual.minute(), actual.second()),
            (expected.year(), expected.minute(), expected.second())
        );
    }
}

#[test]
fn repacks_only_the_simulator_bundle_and_keeps_execute_bits() {
    let executable = universal(7);
    let (metadata, output) = ingest(&bundle(&executable), "Demo.APP.ZIP", LIMIT).unwrap();
    assert_eq!(metadata.platform, "ios");
    assert_eq!(metadata.bundle_id.as_deref(), Some("org.example.demo"));
    assert_eq!(metadata.name.as_deref(), Some("Demo"));
    assert_eq!(metadata.process_name.as_deref(), Some("Program"));
    assert_eq!(metadata.version.as_deref(), Some("2.3.4"));
    assert_eq!(metadata.number.as_deref(), Some("53"));
    let archive = ZipArchive::from_slice(&output).unwrap();
    let mut entries = archive.entries();
    let directory = entries.next_entry().unwrap().unwrap();
    assert_eq!(directory.file_path().as_bytes(), b"Payload/Demo.app/");
    let program = entries.next_entry().unwrap().unwrap();
    assert_eq!(program.file_path().as_bytes(), b"Payload/Demo.app/Program");
    assert_eq!(program.external_attributes() >> 16, 0o100755);
    let data = archive.get_entry(program.wayfinder()).unwrap();
    let mut actual = Vec::new();
    DeflateDecoder::new(data.data())
        .read_to_end(&mut actual)
        .unwrap();
    assert_eq!(actual, executable);
    assert_eq!(
        entries
            .next_entry()
            .unwrap()
            .unwrap()
            .file_path()
            .as_bytes(),
        b"Payload/Demo.app/Info.plist"
    );
    assert!(entries.next_entry().unwrap().is_none());
}

#[test]
fn tells_simulator_and_device_builds_apart_and_refuses_unsigned_and_mixed_ones() {
    let upload = |executable: &[u8], signed: bool| {
        let bytes = if signed {
            signed_bundle("", executable)
        } else {
            bundle(executable)
        };
        ingest(&bytes, "Demo.app.zip", LIMIT).map(|(metadata, _)| metadata.target)
    };
    assert!(
        upload(&macho(2, 12), false)
            .unwrap_err()
            .contains("no provisioning profile")
    );
    assert_eq!(upload(&macho(2, 12), true), Ok(Some("device")));
    for signed in [false, true] {
        let mixed = upload(&universal(2), signed).unwrap_err();
        assert!(mixed.contains("mixes simulator and device"), "{mixed}");
        // A simulator build stays one, whatever else its folder holds.
        assert_eq!(upload(&macho(7, 16), signed), Ok(Some("simulator")));
    }
    // A slice that does not say what it is for: the profile does.
    for executable in [macho(2, 11), b"unknown format".to_vec()] {
        assert_eq!(upload(&executable, false), Ok(Some("simulator")));
        assert_eq!(upload(&executable, true), Ok(Some("device")));
    }
    let other = upload(&macho(3, 16), true).unwrap_err();
    assert!(other.contains("not built for iOS"), "{other}");
    let mut malformed = universal(7);
    malformed[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(ingest(&bundle(&malformed), "Demo.app.zip", LIMIT).is_err());
}

/// The files of a build signed for real devices, below `folder`.
fn signed_bundle(folder: &str, executable: &[u8]) -> Vec<u8> {
    let plist = std::str::from_utf8(PLIST).unwrap().replace(
        "</dict>",
        "<key>MinimumOSVersion</key><string>17.4</string></dict>",
    );
    let at = |name: &str| format!("{folder}Demo.app/{name}");
    zip(&[
        (&at("Program"), 0o100755, executable),
        (&at("Info.plist"), 0o100644, plist.as_bytes()),
        (&at("embedded.mobileprovision"), 0o100644, b"a profile"),
        (
            &at("_CodeSignature/CodeResources"),
            0o100644,
            b"a signature",
        ),
    ])
}

#[test]
fn an_ipa_keeps_its_app_and_every_signed_byte_and_drops_the_rest() {
    let executable = macho(2, 17);
    let signed = signed_bundle("Payload/", &executable);
    let (metadata, output) = ingest(&signed, "Demo.IPA", LIMIT).unwrap();
    assert_eq!(metadata.target, Some("device"));
    assert_eq!(metadata.minimum_os.as_deref(), Some("17.4"));
    assert_eq!(metadata.bundle_id.as_deref(), Some("org.example.demo"));
    // The same app as an .app.zip is stored as the same file.
    let (_, zipped) = ingest(&signed_bundle("", &executable), "Demo.app.zip", LIMIT).unwrap();
    assert_eq!(output, zipped);
    let archive = ZipArchive::from_slice(&output).unwrap();
    let mut entries = archive.entries();
    let mut stored = Vec::new();
    while let Some(entry) = entries.next_entry().unwrap() {
        let path = String::from_utf8(entry.file_path().as_bytes().to_vec()).unwrap();
        let mut bytes = Vec::new();
        DeflateDecoder::new(archive.get_entry(entry.wayfinder()).unwrap().data())
            .read_to_end(&mut bytes)
            .unwrap();
        stored.push((path, bytes));
    }
    assert_eq!(stored[0], ("Payload/Demo.app/Program".into(), executable));
    assert_eq!(stored[2].1, b"a profile");
    assert_eq!(stored[3].1, b"a signature");
    let mut kept = 0;
    for (name, extra) in [
        ("Symbols/1.symbols", true),
        ("SwiftSupport/iphoneos/libswiftCore.dylib", true),
        ("Payload/Other.app/Program", false),
        ("Payload/../outside", false),
    ] {
        let archive = zip(&[
            ("Payload/Demo.app/Info.plist", 0o644, PLIST),
            ("Payload/Demo.app/Program", 0o755, b"program"),
            (
                "Payload/Demo.app/embedded.mobileprovision",
                0o644,
                b"a profile",
            ),
            (name, 0o644, b"beside the app"),
        ]);
        let result = ingest(&archive, "Demo.ipa", LIMIT);
        assert_eq!(result.is_ok(), extra, "{name}");
        if let Ok((_, output)) = result {
            assert_eq!(ZipArchive::from_slice(&output).unwrap().entries_hint(), 3);
            kept += 1;
        }
    }
    assert_eq!(kept, 2);
}

#[test]
fn an_ipa_has_the_limits_of_the_other_builds() {
    let signed = signed_bundle("Payload/", &macho(2, 17));
    assert!(ingest(&signed, "Demo.ipa", signed.len() as u64 - 1).is_err());
    assert_eq!(
        ingest_unpacked(&signed, "Demo.ipa", LIMIT, 256).unwrap_err(),
        TOO_LARGE
    );
    // No app inside Payload, and an app that is not inside it.
    for folder in ["Payload/nested/", "", "payload/"] {
        let error = ingest(&signed_bundle(folder, &macho(2, 17)), "Demo.ipa", LIMIT).unwrap_err();
        assert_eq!(error, PAYLOAD, "{folder}");
    }
}

#[test]
fn a_minimum_version_is_kept_only_when_it_is_one() {
    for (value, kept) in [
        ("17.4", true),
        ("26", true),
        ("16.4.1", true),
        ("17.4.1.2", false),
        ("seventeen", false),
        ("17.", false),
        ("99999.1", false),
    ] {
        let plist = std::str::from_utf8(PLIST).unwrap().replace(
            "</dict>",
            &format!("<key>MinimumOSVersion</key><string>{value}</string></dict>"),
        );
        let bytes = zip(&[
            ("Demo.app/Info.plist", 0o644, plist.as_bytes()),
            ("Demo.app/Program", 0o755, b"code"),
        ]);
        let (metadata, _) = ingest(&bytes, "Demo.app.zip", LIMIT).unwrap();
        assert_eq!(metadata.minimum_os.is_some(), kept, "{value}");
    }
}

#[test]
fn accepts_binary_plists_and_both_compressed_tar_extensions() {
    let mut binary = Vec::new();
    plist::Value::from_reader_xml(PLIST)
        .unwrap()
        .to_writer_binary(&mut binary)
        .unwrap();
    let tar = tarball(&[
        ("Demo.app/Info.plist", EntryType::Regular, &binary),
        ("Demo.app/Program", EntryType::Regular, &macho(7, 14)),
        (
            &format!("Demo.app/{}", "a".repeat(128)),
            EntryType::Regular,
            b"asset",
        ),
    ]);
    for name in ["Demo.tar.gz", "Demo.tgz"] {
        let (metadata, bytes) = ingest(&tar, name, LIMIT).unwrap();
        assert_eq!(metadata.bundle_id.as_deref(), Some("org.example.demo"));
        assert!(bytes.starts_with(b"PK\x03\x04"));
    }
    assert!(ingest(&tar[..tar.len() - 1], "Demo.tgz", LIMIT).is_err());
}

#[test]
fn rejects_tar_links_duplicate_entries_and_excessive_expansion() {
    for kind in [
        EntryType::Symlink,
        EntryType::Link,
        EntryType::Fifo,
        EntryType::Regular,
    ] {
        let tar = tarball(&[
            ("Demo.app/Info.plist", EntryType::Regular, PLIST),
            ("Demo.app/Program", EntryType::Regular, b"code"),
            ("Demo.app/Program", kind, b""),
        ]);
        let reason = ingest(&tar, "Demo.tgz", LIMIT).unwrap_err();
        assert!(reason.contains(if kind.is_file() { "duplicate" } else { "link" }));
    }
    let tar = tarball(&[("Demo.app/Program", EntryType::Regular, &[0; 128 * 1024])]);
    assert_eq!(ingest(&tar, "Demo.tgz", 4096).unwrap_err(), TOO_LARGE);
}

#[test]
fn what_an_archive_unpacks_to_has_a_bound_of_its_own() {
    // Contents that compress to almost nothing: the upload is small, what it unpacks to is not.
    let manifest = ("AndroidManifest.xml", 0o644, MANIFEST);
    let mut compressed = ZipArchiveWriter::new(Vec::new());
    for (name, mode, mut data) in [manifest, ("asset", 0o644, &[0; 256 * 1024][..])] {
        write_file(&mut compressed, name, mode, None, &mut data).unwrap();
    }
    let apk = compressed.finish().unwrap();
    let limit = 64 * 1024;
    assert!((apk.len() as u64) < limit);
    assert_eq!(
        ingest_unpacked(&apk, "Test.apk", limit, limit).unwrap_err(),
        TOO_LARGE
    );
    // A higher bound for the contents than for the upload lets it in; a lower one still holds.
    assert!(ingest_unpacked(&apk, "Test.apk", limit, LIMIT).is_ok());
    assert_eq!(
        ingest_unpacked(&apk, "Test.apk", LIMIT, 128 * 1024).unwrap_err(),
        TOO_LARGE
    );
}

#[test]
fn rejects_misplaced_and_ambiguous_apps_and_unsafe_zip_paths() {
    let named = |folder: &str| {
        zip(&[
            (&format!("{folder}/Info.plist"), 0o644, PLIST),
            (&format!("{folder}/Program"), 0o755, b"program"),
        ])
    };
    assert_eq!(
        ingest(&named("nested/Demo.app"), "Demo.app.zip", LIMIT).unwrap_err(),
        APP_ROOT
    );
    let bytes = named("Demo.app");
    assert!(ingest(&bytes, "demo-build.zip", LIMIT).is_ok());
    for name in ["Demo.ipa", "Demo.aab", "Demo.app.zip.exe", "Demo.apk"] {
        assert!(ingest(&bytes, name, LIMIT).is_err());
    }
    for name in [
        "/absolute",
        "\\server",
        "C:/drive",
        "Demo.app/../outside",
        "Demo.app/./file",
        "Demo.app//file",
        "Demo.app/Info.plist",
        "Demo.app/INFO.PLIST",
        "./Demo.app/Program",
        "Demo.app/Program/child",
        "Other.app/data",
    ] {
        let bytes = zip(&[
            ("Demo.app/Info.plist", 0o644, PLIST),
            ("Demo.app/Program", 0o755, b"code"),
            (name, 0o644, b"unsafe"),
        ]);
        assert!(ingest(&bytes, "Demo.app.zip", LIMIT).is_err(), "{name}");
    }
}

#[test]
fn reads_compiled_android_manifest_without_changing_the_signed_apk() {
    let bytes = include_bytes!(
        "../../../../../Packages/TetherAndroid/Tests/TetherAndroidTests/Fixtures/TetherTestApp.apk"
    );
    let (metadata, output) = ingest(bytes, "Test.apk", LIMIT).unwrap();
    assert_eq!(output, bytes);
    assert_eq!(metadata.platform, "android");
    assert_eq!(metadata.bundle_id.as_deref(), Some("dev.tether.testapp"));
    assert_eq!(metadata.process_name.as_deref(), Some("dev.tether.testapp"));
    assert_eq!(metadata.name.as_deref(), Some("Tether Test"));
    assert_eq!(metadata.version.as_deref(), Some("1.0"));
    assert_eq!(metadata.number.as_deref(), Some("1"));
    assert!(ingest(bytes, "Test.apk", bytes.len() as u64 - 1).is_err());
}

#[test]
fn log_process_uses_the_application_not_a_nested_component() {
    for (process, expected) in [
        (":client", Some("org.example.sample:client")),
        ("org.example.shared", Some("org.example.shared")),
        ("invalid name", None),
    ] {
        let manifest = format!(
            r#"<manifest package="org.example.sample"><application android:process="{process}"><service android:process=":nested"/></application></manifest>"#
        );
        let metadata = android::metadata(manifest.as_bytes(), &[]).unwrap();
        assert_eq!(metadata.process_name.as_deref(), expected);
    }
}

#[test]
fn checks_apk_manifest_and_archive_integrity() {
    let manifest = ("AndroidManifest.xml", 0o644, MANIFEST);
    let mut apk = zip(&[manifest, ("classes.dex", 0o644, b"example")]);
    let (metadata, output) = ingest(&apk, "Test.apk", LIMIT).unwrap();
    assert_eq!(output, apk);
    assert_eq!(metadata.name.as_deref(), Some("Tea & Coffee"));
    assert_eq!(metadata.bundle_id.as_deref(), Some("org.example.sample"));
    assert_eq!(metadata.version.as_deref(), Some("2.1"));
    assert_eq!(metadata.number.as_deref(), Some("42"));
    apk[30] = b'X';
    assert!(ingest(&apk, "Test.apk", LIMIT).is_err());
    for bad in [
        manifest,
        ("lib/link", 0o120777, b"classes.dex"),
        ("../escape", 0o644, b"file"),
    ] {
        assert!(ingest(&zip(&[manifest, bad]), "Test.apk", LIMIT).is_err());
    }
    for invalid in [
        b"\x03\0\0\0\0\0\0\0".as_slice(),
        b"<resources/>",
        b"not a manifest",
    ] {
        let apk = zip(&[("AndroidManifest.xml", 0o644, invalid)]);
        assert!(ingest(&apk, "Test.apk", LIMIT).is_err());
    }
}

#[test]
fn limits_metadata_and_verifies_declared_sizes_and_checksums() {
    for length in [100, 101, 2048] {
        let manifest = format!(
            r#"<manifest android:versionName="{}"/>"#,
            "a".repeat(length)
        );
        let apk = zip(&[("AndroidManifest.xml", 0o644, manifest.as_bytes())]);
        assert_eq!(ingest(&apk, "Test.apk", LIMIT).is_ok(), length == 100);
    }
    let mut compressed = ZipArchiveWriter::new(Vec::new());
    write_file(
        &mut compressed,
        "AndroidManifest.xml",
        0o644,
        None,
        &mut &MANIFEST[..],
    )
    .unwrap();
    write_file(
        &mut compressed,
        "asset",
        0o644,
        None,
        &mut &[0; 32 * 1024][..],
    )
    .unwrap();
    let mut apk = compressed.finish().unwrap();
    assert_eq!(ingest(&apk, "Test.apk", 4096).unwrap_err(), TOO_LARGE);
    let archive = ZipArchive::from_slice(&apk).unwrap();
    let mut entries = archive.entries();
    entries.next_entry().unwrap();
    let offset = entries
        .next_entry()
        .unwrap()
        .unwrap()
        .central_directory_offset() as usize;
    apk[offset + 24..offset + 28].copy_from_slice(&1u32.to_le_bytes());
    assert!(ingest(&apk, "Test.apk", 4096).is_err());
    apk[offset + 24..offset + 28].copy_from_slice(&32768u32.to_le_bytes());
    apk[offset + 16] ^= 1;
    assert!(ingest(&apk, "Test.apk", LIMIT).is_err());
}

#[test]
fn rejects_unsafe_plists_and_missing_declared_executables() {
    let deep = format!(
        "<plist><dict><key>extra</key>{}{}</dict></plist>",
        "<array>".repeat(128),
        "</array>".repeat(128)
    );
    let missing = std::str::from_utf8(PLIST)
        .unwrap()
        .replace("Program", "missing");
    for plist in [deep.as_bytes(), missing.as_bytes(), b"not a plist"] {
        let bytes = zip(&[
            ("Demo.app/Info.plist", 0o644, plist),
            ("Demo.app/Program", 0o755, b"code"),
        ]);
        assert!(ingest(&bytes, "Demo.app.zip", LIMIT).is_err());
    }
}

#[test]
fn names_what_is_wrong_with_an_upload_of_another_kind() {
    for (name, expected) in [
        ("App.AAB", "Upload the APK instead"),
        ("App.zip", "not a ZIP archive"),
        ("App.rar", "Upload an iOS app in a .zip"),
        ("App.ipa", "not a ZIP archive"),
    ] {
        let error = ingest(b"anything", name, LIMIT).unwrap_err();
        assert!(error.contains(expected), "{name}: {error}");
    }
    let empty = zip(&[("readme.txt", 0o644, b"nothing")]);
    assert_eq!(ingest(&empty, "Test.app.zip", LIMIT).unwrap_err(), APP_ROOT);
}

#[test]
fn reads_the_abis_of_an_apk_from_its_native_libraries() {
    let manifest = ("AndroidManifest.xml", 0o644, MANIFEST);
    let apk = zip(&[
        manifest,
        ("lib/x86_64/libsample.so", 0o755, b"library"),
        ("lib/armeabi-v7a/libsample.so", 0o755, b"library"),
        ("lib/armeabi-v7a/libother.so", 0o755, b"library"),
        ("lib/notes.txt", 0o644, b"not a library"),
        ("assets/lib/arm64-v8a/libsample.so", 0o644, b"not loaded"),
    ]);
    let (metadata, _) = ingest(&apk, "Test.apk", LIMIT).unwrap();
    assert_eq!(metadata.abis.as_deref(), Some("armeabi-v7a,x86_64"));
    let (metadata, _) = ingest(&zip(&[manifest]), "Test.apk", LIMIT).unwrap();
    assert_eq!(metadata.abis.as_deref(), Some(""));
}
