use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Semaphore, SemaphorePermit};

use super::{Reply, receive, send};

pub const LIMIT: u64 = 500 * 1024 * 1024;
static TRANSFERS: Semaphore = Semaphore::const_new(2);

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Ios,
    Android,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Build {
    pub id: i64,
    pub platform: Platform,
    pub bytes: u64,
}

pub struct Staged {
    path: PathBuf,
    _directory: tempfile::TempDir,
    _permit: SemaphorePermit<'static>,
}

impl Staged {
    pub fn path(&self) -> &Path {
        &self.path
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

pub(super) async fn stage(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    id: i64,
) -> io::Result<Staged> {
    let permit = TRANSFERS.try_acquire().map_err(io::Error::other)?;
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
    Ok(Staged {
        path,
        _directory: directory,
        _permit: permit,
    })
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
                let file = staged.unwrap();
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
