use std::future::ready;
use std::io::Write;

use rawzip::{ZipArchiveWriter, path::EntryPath};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};

use super::*;
use crate::uploads::RATE_WINDOW;

const LINK: &str = "https://builds.example.com/Notes.app?signature=a%2Bb&n=2";

#[test]
fn accepts_downloads_and_checks_every_destination() {
    let uri = address(LINK).unwrap();
    assert_eq!(archive_name(&uri), "build.app.zip");
    for (path, name) in [
        ("Notes.zip", "build.app.zip"),
        ("Notes.app.zip", "build.app.zip"),
        ("notes.APK?app=1", "build.apk"),
        ("release.tar.gz", "build.tgz"),
        ("Device.IPA", "build.ipa"),
    ] {
        let next = redirect(&uri, &format!("/{path}")).unwrap();
        assert_eq!(next.host(), uri.host());
        assert_eq!(archive_name(&next), name);
        assert!(!next.to_string().contains("signature"));
    }
    for value in [
        "http://builds.example.com/app.zip",
        "https://user@builds.example.com/app",
        "https://builds.example.com:8080/app",
        "https://builds.example.com/Notes.app/",
        "https://builds.example.com/x#here",
        "https://127.0.0.1/app",
        "https://[::1]/app",
        "https://localhost/app",
        "https://mac.local/app",
        "https://private.internal/app",
        "//other.example.com/p",
        "https://bad label.example.com/p",
        "file:///tmp/file",
        "",
    ] {
        assert!(address(value).is_err(), "{value}");
        assert!(redirect(&uri, value).is_err(), "{value}");
    }
    assert!(address(&format!("{LINK}{}", "a".repeat(8192))).is_err());
}

fn package() -> Vec<u8> {
    let plist = br#"<?xml version="1.0"?><plist version="1.0"><dict>
        <key>CFBundleExecutable</key><string>Program</string>
        <key>CFBundleIdentifier</key><string>org.example.notes</string>
        <key>CFBundleShortVersionString</key><string>2.4</string>
        <key>CFBundleVersion</key><string>42</string></dict></plist>"#;
    let mut archive = ZipArchiveWriter::new(Vec::new());
    for (name, data) in [
        ("Notes.app/Info.plist", &plist[..]),
        ("Notes.app/Program", b"code"),
    ] {
        let (mut entry, options) = archive
            .new_file(EntryPath::verbatim(name.as_bytes()))
            .unix_permissions(0o755)
            .start()
            .unwrap();
        let mut writer = options.wrap(&mut entry);
        writer.write_all(data).unwrap();
        let (_, descriptor) = writer.finish().unwrap();
        entry.finish(descriptor).unwrap();
    }
    archive.finish().unwrap()
}

async fn read_head(server: &mut DuplexStream) -> Vec<u8> {
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        headers.push(server.read_u8().await.unwrap());
    }
    headers
}

// No sockets or live downloads. Record exactly what a file host would receive.
fn answer(head: &str, data: &[u8]) -> (DuplexStream, tokio::task::JoinHandle<String>) {
    let (client, mut server) = duplex(16384);
    let bytes = [head.as_bytes(), b"\r\n\r\n", data].concat();
    let sent = tokio::spawn(async move {
        let headers = read_head(&mut server).await;
        server.write_all(&bytes).await.unwrap();
        String::from_utf8(headers).unwrap()
    });
    (client, sent)
}

#[tokio::test]
async fn follows_a_redirect_and_validates_the_download_like_a_file() {
    let temp = tempfile::tempdir().unwrap();
    let zip = package();
    let (first, before) = answer(
        "HTTP/1.1 302 Found\r\nLocation: https://cdn.example.com/Notes.zip",
        &[],
    );
    let (second, after) = answer(
        &format!("HTTP/1.1 200 OK\r\nContent-Length: {}", zip.len()),
        &zip,
    );
    let mut servers = [("builds.example.com", first), ("cdn.example.com", second)].into_iter();
    let upload = fetch(
        address(LINK).unwrap(),
        temp.path(),
        1024 * 1024,
        0,
        RATE_WINDOW,
        |host| {
            let (expected, stream) = servers.next().unwrap();
            assert_eq!(host, expected);
            ready(Ok(stream))
        },
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(&upload.path).unwrap(), zip);
    let (_path, asset) = upload
        .prepare("builds", temp.path(), 1024 * 1024, 0)
        .unwrap();
    let meta = asset.build.unwrap();
    assert_eq!(meta.platform, "ios");
    assert_eq!(meta.bundle_id.as_deref(), Some("org.example.notes"));
    let first = before.await.unwrap().to_ascii_lowercase();
    let second = after.await.unwrap().to_ascii_lowercase();
    assert!(first.starts_with("get /notes.app?signature=a%2bb&n=2 http/1.1\r\n"));
    assert!(second.starts_with("get /notes.zip http/1.1\r\n"));
    assert!(second.contains("host: cdn.example.com"));
    assert!(!second.contains("signature"));
    for head in [first, second] {
        assert!(
            !["authorization:", "cookie:", "referer:"]
                .iter()
                .any(|key| head.contains(key))
        );
    }
}

#[tokio::test]
async fn rejects_bad_servers_and_removes_partial_files() {
    let temp = tempfile::tempdir().unwrap();
    for (head, body, status) in [
        ("200 OK\r\nContent-Length: 9", "123456789", 413),
        (
            "200 OK\r\nTransfer-Encoding: chunked",
            "4\r\n1234\r\n5\r\n56789\r\n0\r\n\r\n",
            413,
        ),
        (
            "200 OK\r\nContent-Type: text/html; charset=UTF-8",
            "<html>",
            400,
        ),
        ("200 OK\r\nContent-Length: 8", "half", 400),
        ("200 OK\r\nContent-Length: 0", "", 400),
        ("206 Partial Content", "123", 400),
        ("403 Forbidden", "signature", 400),
        (
            "302 Found\r\nLocation: http://cdn.example.com/app.zip",
            "",
            400,
        ),
    ] {
        let (socket, sent) = answer(&format!("HTTP/1.1 {head}"), body.as_bytes());
        let mut one = Some(socket);
        let result = fetch(
            address(LINK).unwrap(),
            temp.path(),
            8,
            0,
            RATE_WINDOW,
            |_| ready(Ok(one.take().unwrap())),
        )
        .await;
        let err = result.err().expect("expected a rejection");
        assert_eq!(err.0.as_u16(), status, "{head}");
        assert!(!err.1.contains("signature"));
        sent.await.unwrap();
        assert_eq!(temp.path().read_dir().unwrap().count(), 0);
    }
}

#[tokio::test]
async fn limits_redirects_and_drops_the_connection_on_cancellation() {
    let temp = tempfile::tempdir().unwrap();
    let mut hops = 0;
    let result = fetch(
        address(LINK).unwrap(),
        temp.path(),
        8,
        0,
        RATE_WINDOW,
        |_| {
            hops += 1;
            ready(Ok(answer(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: /again",
                &[],
            )
            .0))
        },
    )
    .await;
    assert!(result.is_err());
    assert_eq!(hops, MAX_REDIRECTS + 1);

    let (client, mut server) = duplex(4096);
    let mut one = Some(client);
    {
        let loading = fetch(
            address(LINK).unwrap(),
            temp.path(),
            8,
            0,
            RATE_WINDOW,
            |_| ready(Ok(one.take().unwrap())),
        );
        tokio::pin!(loading);
        tokio::select! {
            result = &mut loading => panic!("incomplete transfer ended early: {:?}", result.err()),
            () = async {
                read_head(&mut server).await;
                server.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\npart").await.unwrap();
                while temp.path().read_dir().unwrap().count() == 0 {
                    tokio::task::yield_now().await;
                }
            } => {},
            () = tokio::time::sleep(Duration::from_secs(2)) => panic!("download did not start"),
        }
    }
    assert_eq!(temp.path().read_dir().unwrap().count(), 0);
    timeout(Duration::from_secs(2), server.read_to_end(&mut Vec::new()))
        .await
        .unwrap()
        .unwrap();
}
