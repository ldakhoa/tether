//! Small synthetic files the calls upload.

use std::io::Write;

use base64::{Engine, engine::general_purpose::STANDARD};
use rawzip::{CompressionMethod, ZipArchiveWriter};

pub fn png() -> Vec<u8> {
    STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap()
}

/// Files the hub tells apart by their first bytes; nothing decodes them.
pub fn jpeg() -> Vec<u8> {
    b"\xff\xd8\xfftest-data\xff\xd9".to_vec()
}

pub fn webp() -> Vec<u8> {
    b"RIFF\x10\0\0\0WEBPVP8 test".to_vec()
}

pub fn mp4() -> Vec<u8> {
    b"\0\0\0\x18ftypisom\0\0\0\0".to_vec()
}

/// A tiny Android package: a manifest and one native library.
pub fn apk() -> Vec<u8> {
    let mut archive = ZipArchiveWriter::new(Vec::new());
    let (mut entry, config) = archive
        .new_file("AndroidManifest.xml")
        .compression_method(CompressionMethod::STORE)
        .start()
        .unwrap();
    let mut writer = config.wrap(&mut entry);
    writer.write_all(br#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="com.example.notes" android:versionCode="9" android:versionName="1.2"><application android:label="Notes"/></manifest>"#).unwrap();
    let (_, description) = writer.finish().unwrap();
    entry.finish(description).unwrap();
    let (mut entry, config) = archive
        .new_file("lib/arm64-v8a/libnotes.so")
        .compression_method(CompressionMethod::STORE)
        .start()
        .unwrap();
    let mut writer = config.wrap(&mut entry);
    writer.write_all(b"\x7fELF").unwrap();
    let (_, description) = writer.finish().unwrap();
    entry.finish(description).unwrap();
    archive.finish().unwrap()
}

/// A multipart body with one file part named `file` and the other fields.
pub fn multipart(name: &str, bytes: &[u8], fields: &[(&str, String)]) -> Vec<u8> {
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

pub const FORM: &str = "multipart/form-data; boundary=TestBoundary";
