//! The browser page the hub serves under `/h/<id>/`: the built page `tether serve --web-root`
//! takes (`make standalone-web` writes it to `build/standalone/web/`), read into memory once
//! when the hub starts.
//!
//! The hub serves its own copy so that nothing a Mac sends is ever run by a browser on the hub's
//! origin: from a Mac the hub passes only data (see `crate::http`). A request finds a file by an
//! exact match in a map, so no path from a request ever reaches the file system.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use flate2::Compression;
use flate2::write::GzEncoder;

/// The most the page's files may hold together, compressed copies included. The built page is
/// a few MiB; anything near this is not the page.
pub const MAX_TOTAL_BYTES: u64 = 128 << 20;
/// The most files the page may have.
pub const MAX_FILES: usize = 4096;
/// The folder whose files have a content hash in their names, so they can be kept long.
const HASHED_FOLDER: &str = "assets/";

/// The compressed copies a build writes beside a file, by the `Content-Encoding` each stands
/// for, in order of preference. The same as the Mac's page server (`WebClientServer`).
const PRECOMPRESSED: [(&str, &str); 2] = [("br", ".br"), ("gzip", ".gz")];

/// Content types by extension, never guessed from a file's bytes. The same table as the Mac's
/// page server (`WebClientServer.contentTypes`).
fn content_type(path: &str) -> &'static str {
    let extension = path
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// One encoding of a file.
pub struct Variant {
    /// The `Content-Encoding`, or None for the file itself.
    pub encoding: Option<&'static str>,
    pub body: Bytes,
    /// A strong validator: a hash of the bytes, quoted.
    pub etag: String,
}

/// One file of the page.
pub struct PageFile {
    pub content_type: &'static str,
    /// Whether the file's name changes with its content, so it may be kept for long.
    pub immutable: bool,
    /// The file itself first, then its compressed copies in order of preference.
    variants: Vec<Variant>,
}

impl PageFile {
    /// A file built into the hub, which keeps its name across versions and so is revalidated.
    /// `compress` adds a gzip copy.
    pub(crate) fn built_in(
        body: &'static [u8],
        content_type: &'static str,
        compress: bool,
    ) -> Self {
        let mut variants = vec![Variant {
            encoding: None,
            body: Bytes::from_static(body),
            etag: etag(body, ""),
        }];
        if compress {
            let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
            // Writing to memory does not fail; if it did, the file would go out as it is.
            if let Ok(compressed) = encoder.write_all(body).and_then(|()| encoder.finish()) {
                variants.push(Variant {
                    encoding: Some("gzip"),
                    etag: etag(&compressed, "-gzip"),
                    body: compressed.into(),
                });
            }
        }
        Self {
            content_type,
            immutable: false,
            variants,
        }
    }

    /// The variant to send for a request's `Accept-Encoding`.
    pub fn choose(&self, accept_encoding: &[&str]) -> &Variant {
        let accepted = accepted_encodings(accept_encoding);
        self.variants[1..]
            .iter()
            .find(|variant| {
                variant
                    .encoding
                    .is_some_and(|name| accepted.iter().any(|a| a == name || a == "*"))
            })
            .unwrap_or(&self.variants[0])
    }

    /// Whether the file has compressed copies, so caches must keep answers apart by encoding.
    pub fn varies(&self) -> bool {
        self.variants.len() > 1
    }
}

/// The codings a request's `Accept-Encoding` values allow, lowercased: each listed one whose `q`
/// is not zero. The same reading as the Mac's page server's.
fn accepted_encodings(values: &[&str]) -> Vec<String> {
    let mut accepted = Vec::new();
    for item in values.iter().flat_map(|value| value.split(',')) {
        let mut parts = item.split(';').map(|part| part.trim().to_ascii_lowercase());
        let Some(name) = parts.next().filter(|name| !name.is_empty()) else {
            continue;
        };
        let refused = parts.any(|parameter| {
            parameter
                .strip_prefix("q=")
                .is_some_and(|q| q.parse::<f64>().is_ok_and(|q| q <= 0.0))
        });
        if !refused {
            accepted.push(name);
        }
    }
    accepted
}

/// Whether a request's `Accept-Encoding` names gzip with a `q` that is not zero.
pub(crate) fn accepts_gzip(headers: &http::HeaderMap) -> bool {
    let values: Vec<&str> = headers
        .get_all(http::header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect();
    accepted_encodings(&values)
        .iter()
        .any(|name| name == "gzip")
}

/// The page, read from its folder.
pub struct WebPage {
    root: PathBuf,
    files: HashMap<String, PageFile>,
    bytes: u64,
}

impl std::fmt::Debug for WebPage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("WebPage")
            .field("root", &self.root)
            .field("files", &self.files.len())
            .field("bytes", &self.bytes)
            .finish()
    }
}

/// Whether a relative path is one a request names as it is: only characters a browser leaves
/// unencoded in a path, so the exact match needs no decoding.
fn plain_name(path: &str) -> bool {
    !path.is_empty()
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/".contains(&byte))
}

pub(crate) fn etag(body: &[u8], suffix: &str) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, body);
    let hash = URL_SAFE_NO_PAD.encode(&digest.as_ref()[..16]);
    format!("\"{hash}{suffix}\"")
}

impl WebPage {
    /// Reads the page in `root`: its regular files, skipping hidden ones, and following a
    /// symbolic link only to a file inside the folder.
    pub fn load(root: &Path) -> Result<Self, String> {
        let shown = root.display();
        let root = fs::canonicalize(root)
            .map_err(|error| format!("Could not open the page folder {shown}: {error}"))?;
        let mut found: Vec<(String, PathBuf)> = Vec::new();
        let mut folders = vec![(root.clone(), String::new())];
        while let Some((folder, prefix)) = folders.pop() {
            let entries = fs::read_dir(&folder)
                .map_err(|error| format!("Could not read {}: {error}", folder.display()))?;
            for entry in entries {
                let entry = entry.map_err(|error| format!("Could not read {shown}: {error}"))?;
                let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let relative = format!("{prefix}{name}");
                let path = entry.path();
                let kind = entry
                    .file_type()
                    .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
                if kind.is_dir() {
                    folders.push((path, format!("{relative}/")));
                } else if kind.is_file() {
                    found.push((relative, path));
                } else if kind.is_symlink() {
                    // Only to a regular file that stays inside the folder; never a folder.
                    if let Ok(target) = fs::canonicalize(&path)
                        && target.starts_with(&root)
                        && fs::metadata(&target).is_ok_and(|metadata| metadata.is_file())
                    {
                        found.push((relative, target));
                    }
                }
                if found.len() > MAX_FILES * 2 {
                    return Err(format!(
                        "The page folder {shown} holds more than {MAX_FILES} files; is it the built browser page?"
                    ));
                }
            }
        }

        let mut bytes = 0u64;
        let mut read = HashMap::new();
        for (relative, path) in found {
            if !plain_name(&relative) {
                continue;
            }
            let too_large = || {
                format!(
                    "The page folder {shown} holds more than {} MiB; is it the built browser page?",
                    MAX_TOTAL_BYTES >> 20
                )
            };
            let could_not_read =
                |error: io::Error| format!("Could not read {}: {error}", path.display());
            // The size first, so a huge file is refused without being read; then no more than
            // what is left is read, in case the file grows in between.
            let left = MAX_TOTAL_BYTES - bytes;
            let size = fs::metadata(&path).map_err(could_not_read)?.len();
            if size > left {
                return Err(too_large());
            }
            let file = fs::File::open(&path).map_err(could_not_read)?;
            let mut body = Vec::with_capacity(size as usize);
            file.take(left + 1)
                .read_to_end(&mut body)
                .map_err(could_not_read)?;
            bytes += body.len() as u64;
            if bytes > MAX_TOTAL_BYTES {
                return Err(too_large());
            }
            read.insert(relative, Bytes::from(body));
        }

        let mut files = HashMap::new();
        for (relative, body) in &read {
            if PRECOMPRESSED
                .iter()
                .any(|(_, suffix)| relative.ends_with(suffix))
                && PRECOMPRESSED.iter().any(|(_, suffix)| {
                    relative
                        .strip_suffix(suffix)
                        .is_some_and(|plain| read.contains_key(plain))
                })
            {
                // A compressed copy: served as its file's variant, not on its own.
                continue;
            }
            let mut variants = vec![Variant {
                encoding: None,
                body: body.clone(),
                etag: etag(body, ""),
            }];
            for (encoding, suffix) in PRECOMPRESSED {
                if let Some(compressed) = read.get(&format!("{relative}{suffix}")) {
                    variants.push(Variant {
                        encoding: Some(encoding),
                        body: compressed.clone(),
                        etag: etag(compressed, &format!("-{encoding}")),
                    });
                }
            }
            files.insert(
                relative.clone(),
                PageFile {
                    content_type: content_type(relative),
                    immutable: relative.starts_with(HASHED_FOLDER),
                    variants,
                },
            );
        }
        if files.len() > MAX_FILES {
            return Err(format!(
                "The page folder {shown} holds more than {MAX_FILES} files; is it the built browser page?"
            ));
        }
        if !files.contains_key("index.html") {
            return Err(format!(
                "The page folder {shown} has no built index.html. Build the page with `make standalone-web` and give its folder, build/standalone/web."
            ));
        }
        Ok(Self { root, files, bytes })
    }

    /// The file a path below `/h/<id>/` names: the page itself for the folder.
    pub fn file(&self, path: &str) -> Option<&PageFile> {
        let path = if path.is_empty() { "index.html" } else { path };
        self.files.get(path)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn total_bytes(&self) -> u64 {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("tether-hub-webpage-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("assets")).unwrap();
        path
    }

    #[test]
    fn refuses_a_page_too_large_without_reading_it() {
        let root = folder("large");
        fs::write(root.join("index.html"), "<!doctype html>hub").unwrap();
        // Sparse, so it takes no room, and unreadable: refused for its size, not for reading.
        let huge = root.join("assets/huge.bin");
        fs::File::create(&huge)
            .unwrap()
            .set_len(MAX_TOTAL_BYTES + 1)
            .unwrap();
        fs::set_permissions(&huge, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        let error = WebPage::load(&root).unwrap_err();
        assert!(error.contains("holds more than 128 MiB"), "{error}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn reads_the_page_and_its_compressed_copies() {
        let root = folder("read");
        fs::write(root.join("index.html"), "<!doctype html>hub").unwrap();
        fs::write(root.join("index.html.br"), "brotli").unwrap();
        fs::write(root.join("index.html.gz"), "gzip").unwrap();
        fs::write(root.join("assets/index-AbC.js"), "js").unwrap();
        fs::write(root.join("assets/rig@2x-AbC.png"), "png").unwrap();
        fs::write(root.join("assets/lonely.wasm.gz"), "only compressed").unwrap();
        fs::write(root.join(".hidden"), "secret").unwrap();
        fs::write(root.join("with space.txt"), "x").unwrap();
        let outside = folder("outside");
        fs::write(outside.join("secret.txt"), "outside").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("leak.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("leak")).unwrap();
        std::os::unix::fs::symlink(root.join("assets/index-AbC.js"), root.join("alias.js"))
            .unwrap();

        let page = WebPage::load(&root).unwrap();
        let index = page.file("").unwrap();
        assert_eq!(index.content_type, "text/html; charset=utf-8");
        assert!(!index.immutable);
        assert_eq!(index.choose(&[]).body, "<!doctype html>hub");
        assert_eq!(index.choose(&["gzip, br"]).encoding, Some("br"));
        assert_eq!(index.choose(&["gzip"]).body, "gzip");
        assert_eq!(index.choose(&["br;q=0, gzip;q=0.5"]).encoding, Some("gzip"));
        assert_eq!(index.choose(&["*"]).encoding, Some("br"));
        assert_ne!(index.choose(&[]).etag, index.choose(&["br"]).etag);
        assert!(index.varies());
        assert!(page.file("index.html").is_some());
        let script = page.file("assets/index-AbC.js").unwrap();
        assert!(script.immutable);
        assert_eq!(script.content_type, "text/javascript; charset=utf-8");
        // A compressed file without its plain one is a file of its own.
        assert_eq!(
            page.file("assets/lonely.wasm.gz").unwrap().content_type,
            "application/octet-stream"
        );
        assert_eq!(
            page.file("assets/rig@2x-AbC.png").unwrap().content_type,
            "image/png"
        );
        assert!(page.file("index.html.br").is_none());
        assert!(page.file(".hidden").is_none());
        assert!(page.file("with space.txt").is_none());
        assert!(page.file("leak.txt").is_none());
        assert!(page.file("leak/secret.txt").is_none());
        assert_eq!(page.file("alias.js").unwrap().choose(&[]).body, "js");
        assert!(page.file("assets").is_none());
        assert!(page.file("assets/").is_none());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn refuses_a_folder_without_a_built_page() {
        let root = folder("empty");
        assert!(
            WebPage::load(&root)
                .unwrap_err()
                .contains("no built index.html")
        );
        assert!(
            WebPage::load(&root.join("missing"))
                .unwrap_err()
                .contains("Could not open")
        );
        let _ = fs::remove_dir_all(&root);
    }
}
