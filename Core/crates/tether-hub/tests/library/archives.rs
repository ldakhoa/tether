//! Small app uploads shared by the hub and gateway integration tests.

use std::io::Write;

use rawzip::ZipArchiveWriter;

pub const FORM: &str = "multipart/form-data; boundary=TestBoundary";

/// Small synthetic simulator archive for testing metadata and transfer.
pub fn simulator_bundle() -> Vec<u8> {
    ios_archive("", 7, false)
}

pub fn ios_archive(folder: &str, platform: u32, signed: bool) -> Vec<u8> {
    let plist = br#"<?xml version="1.0"?><plist version="1.0"><dict>
      <key>CFBundleIdentifier</key><string>com.example.notes</string>
      <key>CFBundleExecutable</key><string>Notes</string>
      <key>MinimumOSVersion</key><string>18.0</string></dict></plist>"#;
    let program: Vec<u8> = [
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
        16 << 16,
        0,
        0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let mut archive = ZipArchiveWriter::new(Vec::new());
    let mut files = vec![
        ("Notes.app/Info.plist", 0o644, plist.as_slice()),
        ("Notes.app/Notes", 0o755, program.as_slice()),
    ];
    if signed {
        files.push(("Notes.app/embedded.mobileprovision", 0o644, b"profile"));
    }
    for (name, mode, bytes) in files {
        let (mut entry, config) = archive
            .new_file(format!("{folder}{name}"))
            .unix_permissions(mode)
            .start()
            .unwrap();
        let mut writer = config.wrap(&mut entry);
        writer.write_all(bytes).unwrap();
        let (_, description) = writer.finish().unwrap();
        entry.finish(description).unwrap();
    }
    archive.finish().unwrap()
}

pub fn multipart(name: &str, bytes: &[u8], fields: &[(&str, &str)]) -> Vec<u8> {
    let mut data = format!("--TestBoundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n").into_bytes();
    data.extend_from_slice(bytes);
    for (key, value) in fields {
        write!(
            data,
            "\r\n--TestBoundary\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}"
        )
        .unwrap();
    }
    data.extend_from_slice(b"\r\n--TestBoundary--\r\n");
    data
}
