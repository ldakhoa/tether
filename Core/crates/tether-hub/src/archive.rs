use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, Write};
use std::path::Path;

use flate2::Compression;
use flate2::bufread::GzDecoder;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use rawzip::extra_fields::ExtraFieldId;
use rawzip::time::{UtcDateTime, ZipDateTimeKind};
use rawzip::{CompressionMethod, RECOMMENDED_BUFFER_SIZE, ZipArchive, ZipArchiveWriter};
use unicode_normalization::UnicodeNormalization;

mod android;
mod ios;
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(crate) struct Metadata {
    pub platform: &'static str,
    pub name: Option<String>,
    pub bundle_id: Option<String>,
    pub process_name: Option<String>,
    pub version: Option<String>,
    pub number: Option<String>,
    /// The ABI folders of an APK's native libraries, comma separated. Empty for an APK
    /// without native code, and `None` for an iOS build.
    pub abis: Option<String>,
    /// What an iOS build runs on: `simulator` or `device`. `None` for an APK, which serves both.
    pub target: Option<&'static str>,
    /// The oldest iOS version an iOS build runs on, when it names one.
    pub minimum_os: Option<String>,
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const MAX_ENTRIES: usize = 100_000;
const MAX_PATH_BYTES: usize = 16 * 1024 * 1024;
const MAX_MANIFEST: u64 = 4 * 1024 * 1024;
const MAX_RESOURCES: u64 = 8 * 1024 * 1024;
const BAD_PATH: &str = "The archive contains an unsafe path.";
const BAD_TYPE: &str = "The archive contains a link or special file.";
const TOO_LARGE: &str = "The archive unpacks beyond the build size limit.";
const APP_ROOT: &str = "The archive must contain one .app folder at the top level.";
const PAYLOAD: &str = "The .ipa must contain one .app folder inside Payload.";
const BUNDLE: &str = "An .aab cannot be installed. Upload the APK instead.";
const BAD_NAME: &str =
    "Upload an iOS app in a .zip, .tar.gz or .tgz, a signed .ipa, or an Android .apk.";
/// What only a signed build for real devices carries at the top of its `.app` folder.
const PROFILE: &str = "embedded.mobileprovision";

/// Checks the uploaded build at `source` and writes the file the hub keeps to `output`. `limit`
/// bounds the upload and the stored file, `unpacked` what the entries of the archive may add up to.
pub(crate) fn prepare(
    source: &Path,
    filename: &str,
    output: &Path,
    limit: u64,
    unpacked: u64,
) -> std::result::Result<Metadata, String> {
    prepare_file(source, filename, output, limit, unpacked).map_err(|err| err.to_string())
}

fn prepare_file(
    source: &Path,
    filename: &str,
    output: &Path,
    limit: u64,
    unpacked: u64,
) -> Result<Metadata> {
    let filename = filename.to_ascii_lowercase();
    let apk = filename.ends_with(".apk");
    let tar = filename.ends_with(".tgz") || filename.ends_with(".tar.gz");
    let packaged = filename.ends_with(".ipa");
    if filename.ends_with(".aab") {
        return Err(BUNDLE.into());
    }
    if !apk && !tar && !packaged && !filename.ends_with(".zip") {
        return Err(BAD_NAME.into());
    }
    let mut source = File::open(source)?;
    let size = source.metadata()?.len();
    if size == 0 || size > limit {
        return Err("The uploaded build is empty or exceeds the build size limit.".into());
    }
    let mut output = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(output)?;
    if output.metadata()?.len() != 0 {
        return Err("The build destination is not empty.".into());
    }
    let mut contents = Contents {
        ipa: if apk {
            None
        } else {
            Some(ZipArchiveWriter::new(BufWriter::new(LimitedWriter {
                file: output.try_clone()?,
                remaining: limit,
            })))
        },
        packaged,
        profile: false,
        app: None,
        manifest: Vec::new(),
        resources: Vec::new(),
        paths: BTreeMap::new(),
        path_bytes: 0,
        remaining: unpacked,
    };
    if tar {
        read_tar(source.try_clone()?, &mut contents)?;
    } else {
        read_zip(source.try_clone()?, &mut contents)?;
    }
    let metadata = if let Some(ipa) = contents.ipa {
        let app = contents
            .app
            .ok_or(if packaged { PAYLOAD } else { APP_ROOT })?;
        ipa.finish()?.flush()?;
        ios::metadata(&contents.manifest, &app, contents.profile, output)?
    } else {
        let mut metadata = android::metadata(&contents.manifest, &contents.resources)?;
        metadata.abis = Some(abis(&contents.paths));
        source.rewind()?;
        if io::copy(&mut source.take(size), &mut output)? != size {
            return Err("The APK is incomplete.".into());
        }
        metadata
    };
    if [&metadata.name, &metadata.bundle_id]
        .into_iter()
        .flatten()
        .any(|value| value.len() > 1024)
    {
        return Err("The app name or bundle identifier is too long.".into());
    }
    if let Some(bundle_id) = &metadata.bundle_id
        && bundle_id.split('.').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
    {
        return Err("The build has an invalid app identifier.".into());
    }
    for value in [&metadata.version, &metadata.number].into_iter().flatten() {
        if value.chars().count() > 100 {
            return Err("Version and build number must each be at most 100 characters.".into());
        }
    }
    Ok(metadata)
}

/// The names between `lib/` and a shared library, which is how Android picks what to install.
fn abis(paths: &BTreeMap<String, bool>) -> String {
    let found: std::collections::BTreeSet<&str> = paths
        .iter()
        .filter(|(_, directory)| !**directory)
        .filter_map(|(path, _)| {
            let (abi, library) = path.strip_prefix("lib/")?.split_once('/')?;
            let plain = abi.len() <= 32
                && abi
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'));
            (plain && !library.contains('/') && library.ends_with(".so")).then_some(abi)
        })
        .take(16)
        .collect();
    found.into_iter().collect::<Vec<_>>().join(",")
}

fn text(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty() && !value.chars().any(char::is_control)).then(|| value.to_owned())
}

struct LimitedWriter {
    file: File,
    remaining: u64,
}

impl Write for LimitedWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() as u64 > self.remaining {
            return Err(io::Error::other(
                "The packaged app exceeds the build size limit.",
            ));
        }
        let written = self.file.write(data)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

struct Contents {
    ipa: Option<ZipArchiveWriter<BufWriter<LimitedWriter>>>,
    /// The upload is an `.ipa` already, so its app is inside `Payload`.
    packaged: bool,
    /// The app holds a provisioning profile. The hub never reads what is in it.
    profile: bool,
    app: Option<String>,
    manifest: Vec<u8>,
    resources: Vec<u8>,
    paths: BTreeMap<String, bool>,
    path_bytes: usize,
    remaining: u64,
}

impl Contents {
    fn register(&mut self, path: &str, directory: bool) -> Result<()> {
        if path.len() > 4096
            || path.split('/').count() > 128
            || path.contains(['\\', ':'])
            || path.chars().any(char::is_control)
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(BAD_PATH.into());
        }
        self.path_bytes += path.len();
        if self.paths.len() >= MAX_ENTRIES || self.path_bytes > MAX_PATH_BYTES {
            return Err("The archive contains too many entries or path names.".into());
        }
        let key = if self.ipa.is_some() {
            path.nfc().flat_map(char::to_lowercase).collect()
        } else {
            path.to_owned()
        };
        let child = format!("{key}/");
        if key
            .match_indices('/')
            .any(|(end, _)| self.paths.get(&key[..end]) == Some(&false))
            || (!directory
                && self
                    .paths
                    .range(child.clone()..)
                    .next()
                    .is_some_and(|(name, _)| name.starts_with(&child)))
            || self.paths.insert(key, directory).is_some()
        {
            return Err("The archive contains duplicate or conflicting paths.".into());
        }
        Ok(())
    }

    fn entry(
        &mut self,
        path: &[u8],
        directory: bool,
        mode: u32,
        size: u64,
        modified: Option<UtcDateTime>,
        data: &mut dyn Read,
    ) -> Result<()> {
        self.remaining = self.remaining.checked_sub(size).ok_or(TOO_LARGE)?;
        if directory && size != 0 {
            return Err("An archive directory contains file data.".into());
        }
        let path = std::str::from_utf8(path).map_err(|_| BAD_PATH)?;
        let path = if directory {
            path.strip_suffix('/').unwrap_or(path)
        } else {
            path
        };
        let path = if self.ipa.is_some() {
            path.strip_prefix("./").unwrap_or(path)
        } else {
            path
        };
        if self.ipa.is_some() && directory && path == "." {
            return discard(data, size);
        }
        self.register(path, directory)?;
        let Some(ipa) = self.ipa.as_mut() else {
            if !directory && path == "AndroidManifest.xml" {
                self.manifest = read_small(data, size, MAX_MANIFEST)?;
                return Ok(());
            }
            if !directory && path == "resources.arsc" && size <= MAX_RESOURCES {
                self.resources = read_small(data, size, MAX_RESOURCES)?;
                return Ok(());
            }
            return discard(data, size);
        };
        let app_root = if self.packaged { PAYLOAD } else { APP_ROOT };
        let path = if self.packaged {
            // An .ipa may hold symbols and support files beside the app. Nothing installs them.
            match path.strip_prefix("Payload/") {
                Some(path) => path,
                None => return discard(data, size),
            }
        } else {
            path
        };
        let (root, relative) = path.split_once('/').unwrap_or((path, ""));
        if !root.ends_with(".app") || root.starts_with("._") {
            return discard(data, size);
        }
        if root == ".app"
            || root.contains(['*', '?', '[', ']'])
            || (!directory && relative.is_empty())
        {
            return Err(app_root.into());
        }
        if self.app.get_or_insert_with(|| root.to_owned()) != root {
            return Err(app_root.into());
        }
        let name = format!("Payload/{path}");
        if directory {
            ipa.new_dir(format!("{name}/"))
                .unix_permissions(0o040755)
                .create()?;
            return discard(data, size);
        }
        self.profile |= relative == PROFILE && size != 0;
        if relative == "Info.plist" {
            self.manifest = read_small(data, size, MAX_MANIFEST)?;
            write_file(ipa, &name, mode, modified, &mut self.manifest.as_slice())?;
        } else if write_file(ipa, &name, mode, modified, data)? != size {
            return Err("An archive file has the wrong size.".into());
        }
        Ok(())
    }
}

fn discard(data: &mut dyn Read, size: u64) -> Result<()> {
    if io::copy(data, &mut io::sink())? != size {
        return Err("An archive entry has the wrong size.".into());
    }
    Ok(())
}

fn read_small(data: &mut dyn Read, size: u64, maximum: u64) -> Result<Vec<u8>> {
    if size > maximum {
        return Err("The build metadata is too large.".into());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    if data.take(size + 1).read_to_end(&mut bytes)? as u64 != size {
        return Err("The build metadata has the wrong size.".into());
    }
    Ok(bytes)
}

fn write_file(
    archive: &mut ZipArchiveWriter<impl Write>,
    name: &str,
    mode: u32,
    modified: Option<UtcDateTime>,
    data: &mut dyn Read,
) -> Result<u64> {
    // CoreSimulator can keep an old binary when a replacement has the
    // same size and mtime. Don't flatten all revisions to the ZIP epoch.
    let mut file = archive.new_file(name);
    if let Some(time) = modified.filter(|time| (1980..=2107).contains(&time.year())) {
        file = file.last_modified(time);
    }
    let (mut entry, config) = file
        .unix_permissions(0o100644 | (mode & 0o111))
        .compression_method(CompressionMethod::DEFLATE)
        .start()?;
    let mut writer = config.wrap(DeflateEncoder::new(&mut entry, Compression::fast()));
    let size = io::copy(data, &mut writer)?;
    let (encoder, descriptor) = writer.finish()?;
    encoder.finish()?;
    entry.finish(descriptor)?;
    Ok(size)
}

fn read_zip(mut source: File, contents: &mut Contents) -> Result<()> {
    let size = source.metadata()?.len();
    let mut magic = [0; 4];
    source.read_exact(&mut magic)?;
    if magic != *b"PK\x03\x04" {
        return Err("The build is not a ZIP archive.".into());
    }
    let mut buffer = vec![0; RECOMMENDED_BUFFER_SIZE];
    let mut local_buffer = vec![0; RECOMMENDED_BUFFER_SIZE];
    let archive = ZipArchive::from_file(source, &mut buffer)?;
    if archive.end_offset() != size || archive.entries_hint() > MAX_ENTRIES as u64 {
        return Err("The ZIP directory is inconsistent or too large.".into());
    }
    let mut entries = archive.entries(&mut buffer);
    let mut ranges = BTreeMap::new();
    while let Some(header) = entries.next_entry()? {
        let entry = archive.get_entry(header.wayfinder())?;
        let local = entry.local_header(&mut local_buffer)?;
        for (kind, field) in header.extra_fields().chain(local.extra_fields()) {
            if kind == ExtraFieldId::INFO_ZIP_UNICODE_PATH
                && field.get(5..) != Some(header.file_path().as_bytes())
            {
                return Err(BAD_PATH.into());
            }
            if (kind == ExtraFieldId::UNIX && field.len() > 12) || kind.as_u16() == 0x756e {
                return Err(BAD_TYPE.into());
            }
        }
        if header.flags().is_encrypted()
            || local.file_path() != header.file_path()
            || local.flags() != header.flags()
            || local.compression_method() != header.compression_method()
            || (!header.flags().has_data_descriptor()
                && (local.crc32() != header.crc32()
                    || local.compressed_size_hint() != header.compressed_size_hint()
                    || local.uncompressed_size_hint() != header.uncompressed_size_hint()))
        {
            return Err("The archive contains encrypted or inconsistent ZIP entries.".into());
        }
        let start = header.local_header_offset();
        let (_, end) = entry.compressed_data_range();
        if end > archive.directory_offset()
            || ranges
                .range(..end)
                .next_back()
                .is_some_and(|(_, &previous_end)| previous_end > start)
            || ranges.len() >= MAX_ENTRIES
        {
            return Err("The ZIP archive has overlapping or excessive entries.".into());
        }
        ranges.insert(start, end);
        let mode = header.external_attributes() >> 16;
        if !matches!(mode & 0o170000, 0 | 0o100000 | 0o040000)
            || (mode & 0o170000 == 0o040000 && !header.is_dir())
        {
            return Err(BAD_TYPE.into());
        }
        let mut consume = |data: &mut dyn Read| {
            contents.entry(
                header.file_path().as_bytes(),
                header.is_dir(),
                mode,
                header.uncompressed_size_hint(),
                match header.last_modified() {
                    ZipDateTimeKind::Utc(time) => Some(time),
                    // DOS dates have no zone. Keep the writer's wall time,
                    // independent of which machine is running the hub.
                    ZipDateTimeKind::Local(time) => UtcDateTime::from_components(
                        time.year(),
                        time.month(),
                        time.day(),
                        time.hour(),
                        time.minute(),
                        time.second(),
                        time.nanosecond(),
                    ),
                },
                &mut entry.verifying_reader(data),
            )
        };
        match header.compression_method() {
            CompressionMethod::STORE => consume(&mut entry.reader())?,
            CompressionMethod::DEFLATE => {
                let mut decoder = DeflateDecoder::new(entry.reader());
                consume(&mut decoder)?;
                if decoder.total_in() != header.compressed_size_hint() {
                    return Err("The ZIP archive has an inconsistent compressed size.".into());
                }
            }
            _ => return Err("The archive uses unsupported ZIP compression.".into()),
        }
    }
    if ranges.len() as u64 != archive.entries_hint()
        || ranges.first_key_value().map(|(&start, _)| start) != Some(0)
    {
        return Err("The ZIP directory is inconsistent.".into());
    }
    Ok(())
}

fn read_tar(source: File, contents: &mut Contents) -> Result<()> {
    let decoder = GzDecoder::new(BufReader::new(source));
    let mut stream = decoder.take(contents.remaining.saturating_add(64 * 1024 * 1024));
    let mut archive = tar::Archive::new(&mut stream);
    let mut long_path = None;
    for (index, entry) in archive.entries()?.raw(true).enumerate() {
        if index >= MAX_ENTRIES {
            return Err("The tar archive contains too many entries.".into());
        }
        let mut entry = entry?;
        let size = entry.size();
        let kind = entry.header().entry_type();
        match kind {
            tar::EntryType::GNULongName => {
                let mut name = read_small(&mut entry, size, 4097)?;
                if name.last() == Some(&0) {
                    name.pop();
                }
                if long_path.replace(name).is_some() {
                    return Err(BAD_PATH.into());
                }
            }
            tar::EntryType::XHeader => {
                let bytes = read_small(&mut entry, size, 64 * 1024)?;
                for field in tar::PaxExtensions::new(&bytes) {
                    let field = field?;
                    match field.key()? {
                        "path" => {
                            if long_path.replace(field.value_bytes().to_vec()).is_some() {
                                return Err(BAD_PATH.into());
                            }
                        }
                        "linkpath" | "size" => return Err(BAD_TYPE.into()),
                        _ => (),
                    }
                }
            }
            tar::EntryType::Regular | tar::EntryType::Directory => {
                let path = long_path
                    .take()
                    .unwrap_or_else(|| entry.path_bytes().into_owned());
                contents.entry(
                    &path,
                    kind.is_dir(),
                    entry.header().mode()?,
                    size,
                    entry
                        .header()
                        .mtime()
                        .ok()
                        .and_then(|t| i64::try_from(t).ok())
                        .map(UtcDateTime::from_unix),
                    &mut entry,
                )?;
            }
            _ => return Err(BAD_TYPE.into()),
        }
    }
    let mut padding = [0; 8192];
    loop {
        let read = stream.read(&mut padding)?;
        if read == 0 {
            break;
        }
        if padding[..read].iter().any(|&byte| byte != 0) {
            return Err("The tar archive contains unexpected trailing data.".into());
        }
    }
    if stream.limit() == 0
        || long_path.is_some()
        || stream.into_inner().into_inner().read(&mut padding)? != 0
    {
        return Err("The compressed tar archive is invalid or too large.".into());
    }
    Ok(())
}
