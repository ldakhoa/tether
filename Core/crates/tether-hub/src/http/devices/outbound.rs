use std::io::{self, ErrorKind};
use std::pin::Pin;
use std::task::{Context, Poll};
use tether_hub_link::agent::MAX_REPLY;
use tether_hub_link::protocol::MAX_CIRCUIT_CHUNK;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// A file lookup or a blocked socket can outlive the permission check at
/// request receipt. Check each write, including retries of a partial chunk.
/// Bytes already accepted by the transport cannot be recalled.
pub(super) struct Writer<'a, W, F> {
    stream: &'a mut W,
    permitted: F,
}

impl<'a, W, F> Writer<'a, W, F> {
    pub(super) fn new(stream: &'a mut W, permitted: F) -> Self {
        Self { stream, permitted }
    }
}

impl<W: AsyncWrite + Unpin, F: Fn() -> bool + Unpin> AsyncWrite for Writer<'_, W, F> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        if !(self.permitted)() {
            return Poll::Ready(Err(ErrorKind::PermissionDenied.into()));
        }
        Pin::new(&mut *self.stream).poll_write(cx, data)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if !(self.permitted)() {
            return Poll::Ready(Err(ErrorKind::PermissionDenied.into()));
        }
        Pin::new(&mut *self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.stream).poll_shutdown(cx)
    }
}

impl<W: AsyncWrite + Unpin, F: Fn() -> bool + Unpin> Writer<'_, W, F> {
    pub(super) async fn forward_reply(
        &mut self,
        host: &mut (impl AsyncRead + Unpin),
        size: u32,
    ) -> io::Result<()> {
        if !(1..=MAX_REPLY).contains(&(size as usize)) {
            return Err(ErrorKind::InvalidData.into());
        }
        self.write_u32(size).await?;
        let mut remaining = size as usize;
        let mut buffer = vec![0; remaining.min(MAX_CIRCUIT_CHUNK)];
        while remaining > 0 {
            let count = remaining.min(buffer.len());
            host.read_exact(&mut buffer[..count]).await?;
            self.write_all(&buffer[..count]).await?;
            remaining -= count;
        }
        self.flush().await
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use tether_hub_link::agent::build;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn revoked_writes_cannot_resume_a_build_or_device_reply() {
        for reply in [false, true] {
            let permitted = Cell::new(true);
            let (mut sender, mut receiver) = tokio::io::duplex(16);
            let transfer = async {
                let bytes = [42; 128];
                let mut writer = super::Writer::new(&mut sender, || permitted.get());
                let result = if reply {
                    writer.forward_reply(&mut bytes.as_slice(), 128).await
                } else {
                    build::transfer(&mut bytes.as_slice(), &mut writer, 128)
                        .await
                        .map(|_| ())
                };
                drop(sender);
                result
            };
            let read = async {
                let mut prefix = [0; 16];
                receiver.read_exact(&mut prefix).await.unwrap();
                if reply {
                    assert_eq!(&prefix[..4], &128u32.to_be_bytes());
                    assert_eq!(prefix[4..], [42; 12]);
                } else {
                    assert_eq!(prefix, [42; 16]);
                }
                permitted.set(false);
                receiver.read_to_end(&mut Vec::new()).await.unwrap()
            };
            let (result, remaining) = tokio::join!(biased; transfer, read);
            assert_eq!(remaining, 0);
            assert_eq!(
                result.unwrap_err().kind(),
                std::io::ErrorKind::PermissionDenied
            );
        }
    }
}
