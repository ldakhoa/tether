use std::io::{self, ErrorKind};
use std::pin::Pin;
use std::task::{Context, Poll};
use tether_hub_link::agent::{MAX_REPLY, Reply};
use tether_hub_link::protocol::MAX_CIRCUIT_CHUNK;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Only the outer, fully decoded command reply tells us its result. Never inspect
/// the command output for success, or turn a control message into an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReplyResult {
    Done,
    Success,
    Failed,
    Unknown,
}

impl ReplyResult {
    pub(super) fn of(reply: &Reply) -> Self {
        match reply {
            Reply::Done { .. } => Self::Done,
            Reply::Gesture { .. }
            | Reply::Image { .. }
            | Reply::FlowVideo { .. }
            | Reply::VideoChunk { .. } => Self::Success,
            Reply::Failed { .. } => Self::Failed,
            _ => Self::Unknown,
        }
    }
}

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
        observe: bool,
    ) -> io::Result<ReplyResult> {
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
        self.flush().await?;
        // Reuse the existing relay buffer. A streamed body can be much larger,
        // and neither its first nor its last chunk is evidence of a result.
        if observe
            && size as usize == buffer.len()
            && let Ok(reply) = serde_json::from_slice(&buffer)
        {
            return Ok(ReplyResult::of(&reply));
        }
        Ok(ReplyResult::Unknown)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use tether_hub_link::agent::build;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn reply_observation_needs_a_complete_typed_reply_and_a_successful_write() {
        use super::ReplyResult::{Done, Failed, Success, Unknown};
        let mut forwarded = Vec::new();
        for (body, expected) in [
            (r#"{"status":"done","text":"failed"}"#, Done),
            (
                r#"{"status":"image","mime":"image/png","data":"image"}"#,
                Success,
            ),
            (r#"{"message":"done","status":"failed"}"#, Failed),
            (r#"{"status":"done"}"#, Unknown),
            (r#"{"status":"done","text":"ok","extra":1}"#, Unknown),
            (
                r#"{"status":"failed","status":"done","text":"ok"}"#,
                Unknown,
            ),
            (r#"{"status":"new","nested":{"status":"done"}}"#, Unknown),
            (r#"{"status":"done","text":"cut"#, Unknown),
            (r#"{"status":"ready"}"#, Unknown),
            (r#"{"status":"released"}"#, Unknown),
        ] {
            forwarded.clear();
            let result = super::Writer::new(&mut forwarded, || true)
                .forward_reply(&mut body.as_bytes(), body.len() as u32, true)
                .await
                .unwrap();
            assert_eq!(result, expected);
            assert_eq!(&forwarded[4..], body.as_bytes());
        }
        let large = serde_json::to_vec(&super::Reply::Done {
            text: "x".repeat(super::MAX_CIRCUIT_CHUNK),
        })
        .unwrap();
        let mut writer = super::Writer::new(&mut forwarded, || true);
        let size = large.len() as u32;
        assert_eq!(
            writer
                .forward_reply(&mut large.as_slice(), size, true)
                .await
                .unwrap(),
            Unknown
        );
        assert!(
            writer
                .forward_reply(&mut large.as_slice(), size + 1, true)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn revoked_writes_cannot_resume_a_build_or_device_reply() {
        for reply in [false, true] {
            let permitted = Cell::new(true);
            let (mut sender, mut receiver) = tokio::io::duplex(16);
            let transfer = async {
                let bytes = [42; 128];
                let mut writer = super::Writer::new(&mut sender, || permitted.get());
                let result = if reply {
                    writer
                        .forward_reply(&mut bytes.as_slice(), 128, true)
                        .await
                        .map(|_| ())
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
