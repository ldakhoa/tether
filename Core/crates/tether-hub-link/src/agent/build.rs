use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Semaphore, SemaphorePermit};
use tokio::time::timeout;

use super::{Reply, receive, send};
use crate::lease::server::End;

pub const LIMIT: u64 = 500 * 1024 * 1024;
/// How many copies of builds this Mac keeps at a time, for all its held devices together. Each
/// takes up to [`LIMIT`] on the disk until its install is over.
const COPIES: usize = 8;
/// How long a build waits for another one's copy to be deleted.
const COPY_WAIT: Duration = Duration::from_secs(20);
/// A build that found no room. The hold goes on.
pub const TOO_MANY_BUILDS: &str = "This Mac is installing other builds right now. Nothing was sent to the device. Try again later.";

/// The room for those copies.
#[cfg(not(test))]
fn copies() -> &'static Semaphore {
    static ROOM: Semaphore = Semaphore::const_new(COPIES);
    &ROOM
}

/// Each test has the room of a Mac of its own.
#[cfg(test)]
pub(super) fn copies() -> &'static Semaphore {
    thread_local!(static ROOM: &'static Semaphore = Box::leak(Box::new(Semaphore::new(COPIES))));
    ROOM.with(|room| *room)
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Ios,
    Android,
}

impl Platform {
    pub fn for_device(kind: &str, platform: &str) -> Option<Self> {
        match (kind, platform) {
            ("simulator", "iOS" | "iPadOS") => Some(Self::Ios),
            ("emulator", "android" | "Android") => Some(Self::Android),
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Build {
    pub id: i64,
    pub platform: Platform,
    pub bytes: u64,
}

pub fn sha256_hex(bytes: &[u8; 32]) -> String {
    use std::fmt::Write;
    let mut output = String::with_capacity(64);
    for byte in bytes {
        write!(output, "{byte:02x}").unwrap();
    }
    output
}

/// A build the hub sent, in a folder of its own that is deleted with the last clone.
#[derive(Clone)]
pub struct Staged {
    pub(super) receipt: String,
    file: Arc<StagedFile>,
}

struct StagedFile {
    path: PathBuf,
    /// How the device's work with the build ended ([`Staged::ended`]).
    end: Mutex<End>,
    _directory: tempfile::TempDir,
    _permit: SemaphorePermit<'static>,
}

impl Staged {
    pub fn path(&self) -> &Path {
        &self.file.path
    }

    /// Say whether the device may still work with this build once the agent answered: the Mac's
    /// tools hand an install to a service that can outlast them. An agent that says nothing
    /// answers only when the device is done.
    pub fn ended(&self, end: End) {
        *self.file.end.lock().unwrap_or_else(PoisonError::into_inner) = end;
    }

    pub(crate) fn end(&self) -> End {
        *self.file.end.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub async fn transfer(
    from: &mut (impl AsyncRead + Unpin),
    to: &mut (impl AsyncWrite + Unpin),
    bytes: u64,
) -> io::Result<[u8; 32]> {
    let mut remaining = bytes;
    let mut digest = Context::new(&SHA256);
    let mut buffer = vec![0; 64 * 1024];
    while remaining > 0 {
        let size = remaining.min(buffer.len() as u64) as usize;
        from.read_exact(&mut buffer[..size]).await?;
        digest.update(&buffer[..size]);
        to.write_all(&buffer[..size]).await?;
        remaining -= size as u64;
    }
    to.flush().await?;
    Ok(digest.finish().as_ref().try_into().unwrap())
}

/// Takes the build from the hub, or none when the Mac keeps too many already. Then the hub has not
/// been asked for a byte and waits for the answer to its request.
pub(super) async fn stage(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    id: i64,
) -> io::Result<Option<Staged>> {
    let permit = tokio::select! {
        biased;
        // The hub sends nothing until it is asked for the build, so this is the end of the hold.
        _ = stream.read_u8() => return Err(ErrorKind::ConnectionAborted.into()),
        permit = timeout(COPY_WAIT, copies().acquire()) => permit,
    };
    let Ok(permit) = permit else {
        return Ok(None);
    };
    let permit = permit.map_err(io::Error::other)?;
    send(stream, &Reply::ReceiveBuild, 1024).await?;
    let build: Build = receive(stream, 1024).await?;
    if build.id != id || !(1..=LIMIT).contains(&build.bytes) {
        return Err(ErrorKind::InvalidData.into());
    }
    let extension = match build.platform {
        Platform::Ios => "ipa",
        Platform::Android => "apk",
    };
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let directory = builder.tempdir()?;
    let path = directory.path().join(format!("build-{id}.{extension}"));
    let mut output = tokio::fs::File::create_new(&path).await?;
    let digest = transfer(stream, &mut output, build.bytes).await?;
    let mut expected = [0; 32];
    stream.read_exact(&mut expected).await?;
    if digest != expected {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(Some(Staged {
        receipt: format!("{id}:{}", sha256_hex(&digest)),
        file: Arc::new(StagedFile {
            path,
            end: Mutex::new(End::Known),
            _directory: directory,
            _permit: permit,
        }),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn staging_requires_exact_id_length_and_digest_and_removes_the_copy() {
        let contents = vec![123; 150_000];
        for (id, bytes, corrupt) in [
            (2, 1, false),
            (1, 0, false),
            (1, LIMIT + 1, false),
            (1, 150_001, false),
            (1, 150_000, true),
            (1, 150_000, false),
        ] {
            let (mut mac, mut hub) = tokio::io::duplex(4096);
            let publisher = async {
                assert!(matches!(
                    receive(&mut hub, 1024).await.unwrap(),
                    Reply::ReceiveBuild
                ));
                send(
                    &mut hub,
                    &Build {
                        id,
                        bytes,
                        platform: Platform::Ios,
                    },
                    1024,
                )
                .await
                .unwrap();
                if id == 1 && (1..=LIMIT).contains(&bytes) {
                    let mut digest =
                        transfer(&mut contents.as_slice(), &mut hub, contents.len() as u64)
                            .await
                            .unwrap();
                    if corrupt {
                        digest[0] ^= 1;
                    }
                    hub.write_all(&digest).await.unwrap();
                }
                hub.shutdown().await.unwrap();
            };
            let (staged, ()) = tokio::join!(stage(&mut mac, 1), publisher);
            if id == 1 && bytes == contents.len() as u64 && !corrupt {
                let file = staged.unwrap().unwrap();
                let path = file.path().to_owned();
                assert_eq!(path.file_name().unwrap(), "build-1.ipa");
                assert_eq!(std::fs::read(&path).unwrap(), contents);
                drop(file);
                assert!(!path.exists());
            } else {
                assert!(staged.is_err());
            }
        }
    }
}
