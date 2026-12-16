use std::io::{self, ErrorKind};
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::AsyncWrite;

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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use tether_hub_link::agent::build;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn revoked_transfer_does_not_resume_after_a_partial_write() {
        let permitted = Cell::new(true);
        let (mut sender, mut receiver) = tokio::io::duplex(16);
        let transfer = async {
            let bytes = [42; 128];
            let result = build::transfer(
                &mut bytes.as_slice(),
                &mut super::Writer::new(&mut sender, || permitted.get()),
                128,
            )
            .await;
            drop(sender);
            result
        };
        let read = async {
            let mut prefix = [0; 16];
            receiver.read_exact(&mut prefix).await.unwrap();
            assert_eq!(prefix, [42; 16]);
            permitted.set(false);
            let mut tail = Vec::new();
            receiver.read_to_end(&mut tail).await.unwrap()
        };
        let (result, remaining) = tokio::join!(biased; transfer, read);
        assert_eq!(remaining, 0);
        assert_eq!(
            result.unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
    }
}
