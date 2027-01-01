//! Files a person drops on the page: photos and videos for the device's library, and apps. They
//! come in pieces over the connection and wait in a private folder that goes with them.
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tempfile::TempDir;
use tether_core::model::{DeviceDescriptor, DevicePlatform};
use tether_core::tools::ToolFailure;
use tether_remote::messages::{ErrorCode, ReplyResult};

use crate::client::Client;
use crate::{lock, map, tools};

const MAX_MEDIA: u32 = 25 * 1024 * 1024;
const MAX_APP: u32 = 512 * 1024 * 1024;
const MAX_PIECE: usize = 256 * 1024;
/// The longest part of a file's name that is kept, its extension aside.
const MAX_STEM: usize = 100;
/// The time an install may take, the question to the person at the host included.
const INSTALL: Duration = Duration::from_secs(15 * 60);
const IMAGES: [&str; 10] = [
    "png", "jpg", "jpeg", "heic", "heif", "tif", "tiff", "gif", "bmp", "webp",
];
const VIDEOS: [&str; 3] = ["mov", "mp4", "m4v"];

/// Where a piece belongs, how long the whole file is, and the piece.
pub(crate) type Piece = (u32, u32, Vec<u8>);

/// A file that arrives in order, or not at all.
struct Incoming {
    device_id: String,
    /// The name or extension the browser gave, which every piece repeats.
    sent_as: String,
    total: u32,
    written: u32,
    folder: TempDir,
    path: PathBuf,
    file: File,
}

impl Incoming {
    fn new(
        client: &Client,
        device_id: &str,
        sent_as: &str,
        kept_as: &str,
        total: u32,
    ) -> Result<Self, String> {
        let kept = || {
            let folder = tempfile::Builder::new()
                .prefix("upload-")
                .tempdir_in(&client.server.options.scratch)?;
            let path = folder.path().join(kept_as);
            let file = File::create_new(&path)?;
            Ok::<_, std::io::Error>((folder, path, file))
        };
        let (folder, path, file) =
            kept().map_err(|error| format!("The file could not be kept here: {error}."))?;
        Ok(Self {
            device_id: device_id.into(),
            sent_as: sent_as.into(),
            total,
            written: 0,
            folder,
            path,
            file,
        })
    }

    /// Adds a piece, and says whether the file is complete.
    fn append(
        &mut self,
        device_id: &str,
        sent_as: &str,
        (offset, total, data): &Piece,
    ) -> Result<bool, String> {
        let length = data.len();
        let fits = device_id == self.device_id
            && sent_as == self.sent_as
            && *total == self.total
            && *offset == self.written
            && (1..=MAX_PIECE).contains(&length)
            && length <= (self.total - self.written) as usize;
        if !fits {
            return Err("The upload arrived out of order or exceeded its declared size.".into());
        }
        self.file
            .write_all(data)
            .map_err(|error| format!("The file could not be kept here: {error}."))?;
        self.written += length as u32;
        Ok(self.written == self.total)
    }
}

pub(crate) struct MediaUpload(Incoming);

pub(crate) struct AppUpload(Incoming);

impl Client {
    pub async fn take_media(
        self: &Arc<Self>,
        request_id: u32,
        device_id: String,
        extension: String,
        piece: Piece,
    ) {
        let mut upload = self.media.lock().await;
        let result = self.media_piece(&mut upload, &device_id, &extension, &piece);
        let complete = match result {
            Ok(false) => return self.link.reply(request_id, ReplyResult::Done),
            Ok(true) => upload.take(),
            Err(message) => {
                *upload = None;
                return self
                    .link
                    .reply(request_id, map::failed(ErrorCode::Failed, message));
            }
        };
        let client = self.clone();
        tokio::spawn(async move {
            let Some(MediaUpload(file)) = complete else {
                return;
            };
            let result = async {
                let session = client.session(&device_id).await?;
                let path = file.path.to_string_lossy().into_owned();
                session.add_media(&[path]).await
            };
            let result = result.await;
            drop(file.folder);
            client.link.reply(request_id, map::done(result));
        });
    }

    fn media_piece(
        &self,
        upload: &mut Option<MediaUpload>,
        device_id: &str,
        extension: &str,
        piece: &Piece,
    ) -> Result<bool, String> {
        if !self.streams_device(device_id) {
            return Err("Open a simulator mirror before importing media.".into());
        }
        if piece.0 == 0 {
            if !(1..=MAX_MEDIA).contains(&piece.1) {
                return Err("Media must be between 1 byte and 25 MiB.".into());
            }
            if !is_media(extension, &piece.2) {
                return Err("Only supported image and video files can be imported.".into());
            }
            let name = format!("Media.{extension}");
            let file = Incoming::new(self, device_id, extension, &name, piece.1)?;
            *upload = Some(MediaUpload(file));
        }
        let MediaUpload(file) = upload.as_mut().ok_or("Start the media upload again.")?;
        file.append(device_id, extension, piece)
    }

    pub async fn take_app(
        self: &Arc<Self>,
        request_id: u32,
        device_id: String,
        file_name: String,
        piece: Piece,
    ) {
        let mut upload = self.app.lock().await;
        let result = self
            .app_piece(&mut upload, &device_id, &file_name, &piece)
            .await;
        let complete = match result {
            Ok(false) => return self.link.reply(request_id, ReplyResult::Done),
            Ok(true) => upload.take(),
            Err(message) => {
                *upload = None;
                return self
                    .link
                    .reply(request_id, map::failed(ErrorCode::Failed, message));
            }
        };
        let withdrawn = self.revoked.child_token();
        lock(&self.installing).insert(device_id.clone(), withdrawn.clone());
        let client = self.clone();
        tokio::spawn(async move {
            let Some(AppUpload(file)) = complete else {
                return;
            };
            let path = file.path.to_string_lossy();
            let result = tools::runner(&client.server)
                .install_uploaded_app(client.who(), &device_id, &path, INSTALL, withdrawn)
                .await;
            lock(&client.installing).remove(&device_id);
            let result = match result {
                Ok(output) if !output.is_error => ReplyResult::Done,
                Ok(output) => map::failed(ErrorCode::Failed, output.joined_text()),
                Err(ToolFailure::Cancelled) => {
                    map::failed(ErrorCode::Failed, "The install was cancelled.")
                }
                Err(failure) => map::failed(ErrorCode::Failed, failure.to_string()),
            };
            drop(file.folder);
            client.link.reply(request_id, result);
        });
    }

    async fn app_piece(
        &self,
        upload: &mut Option<AppUpload>,
        device_id: &str,
        file_name: &str,
        piece: &Piece,
    ) -> Result<bool, String> {
        if !lock(&self.installing).is_empty() {
            return Err("Wait for the current app installation to finish.".into());
        }
        if piece.0 == 0 {
            let device = self.server.host.registry.exact_device(device_id).await;
            let device = device
                .filter(DeviceDescriptor::is_booted)
                .ok_or("Start the device before installing an app on it.")?;
            let wanted = match device.platform {
                DevicePlatform::Android => "apk",
                _ => "ipa",
            };
            let kept = kept_name(file_name, wanted)
                .ok_or_else(|| format!("Choose an .{wanted} file for {}.", device.name))?;
            if !(1..=MAX_APP).contains(&piece.1) {
                return Err("An app file must be between 1 byte and 512 MB.".into());
            }
            // Both formats are ZIP archives.
            if !piece.2.starts_with(b"PK\x03\x04") {
                return Err(format!(
                    "{kept} is not an app package: it is not a ZIP archive."
                ));
            }
            let file = Incoming::new(self, device_id, file_name, &kept, piece.1)?;
            *upload = Some(AppUpload(file));
        }
        let AppUpload(file) = upload.as_mut().ok_or("Start the app upload again.")?;
        file.append(device_id, file_name, piece)
    }

    /// Gives up an upload, or withdraws the question about installing it. An install that has
    /// started finishes, and its request then says so.
    pub async fn cancel_app(&self, device_id: &str) {
        let mut upload = self.app.lock().await;
        if upload
            .as_ref()
            .is_some_and(|upload| upload.0.device_id == device_id)
        {
            *upload = None;
        }
        if let Some(installing) = lock(&self.installing).get(device_id) {
            installing.cancel();
        }
    }
}

/// Whether the start of a file is what its extension says: an image by its signature, a video by
/// the typed atom its container begins with.
fn is_media(extension: &str, start: &[u8]) -> bool {
    let box_type = start.get(4..8).unwrap_or_default();
    if VIDEOS.contains(&extension) {
        return [b"ftyp", b"moov", b"mdat", b"wide", b"free"]
            .iter()
            .any(|known| box_type == *known);
    }
    IMAGES.contains(&extension)
        && ([
            &b"\x89PNG\r\n\x1a\n"[..],
            b"\xff\xd8\xff",
            b"GIF8",
            b"BM",
            b"II*\0",
            b"MM\0*",
        ]
        .iter()
        .any(|signature| start.starts_with(signature))
            || (start.starts_with(b"RIFF") && start.get(8..12) == Some(b"WEBP"))
            || box_type == b"ftyp")
}

/// The name an app file is kept and asked about under: what the browser sent without folders,
/// without characters that could disguise it, and short. `None` for another kind of file.
fn kept_name(sent: &str, wanted: &str) -> Option<String> {
    let last = sent.rsplit(['/', '\\']).next()?;
    let visible: String = last
        .chars()
        .filter(|c| !c.is_control() && !is_invisible(*c))
        .map(|c| if ":*?[]".contains(c) { '-' } else { c })
        .collect();
    let (stem, extension) = visible.rsplit_once('.')?;
    if !extension.eq_ignore_ascii_case(wanted) {
        return None;
    }
    let stem = stem.trim_start_matches(|c: char| c == '.' || c.is_whitespace());
    let stem = &stem[..stem.floor_char_boundary(MAX_STEM)];
    let stem = if stem.is_empty() { "App" } else { stem };
    Some(format!("{stem}.{wanted}"))
}

/// Characters that take no room but change how the text around them reads.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}'
        | '\u{e000}'..='\u{f8ff}')
}
