//! Small I/O adapters: replaying sniffed bytes, counting bytes, and splicing two connections.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// A connection whose first bytes were already read; they are read again first.
pub(crate) struct Rewind<T> {
    prefix: Vec<u8>,
    offset: usize,
    inner: T,
}

impl<T> Rewind<T> {
    pub fn new(prefix: Vec<u8>, inner: T) -> Self {
        Self {
            prefix,
            offset: 0,
            inner,
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Rewind<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.offset < this.prefix.len() {
            let rest = &this.prefix[this.offset..];
            let n = rest.len().min(buf.remaining());
            buf.put_slice(&rest[..n]);
            this.offset += n;
            if this.offset == this.prefix.len() {
                this.prefix = Vec::new();
                this.offset = 0;
            }
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Rewind<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

/// A connection that counts the bytes read from it.
pub(crate) struct Counted<T> {
    inner: T,
    read: Arc<AtomicU64>,
}

impl<T> Counted<T> {
    pub fn new(inner: T) -> (Self, Arc<AtomicU64>) {
        let read = Arc::new(AtomicU64::new(0));
        (
            Self {
                inner,
                read: Arc::clone(&read),
            },
            read,
        )
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Counted<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let before = buf.filled().len();
        let result = Pin::new(&mut this.inner).poll_read(cx, buf);
        let added = buf.filled().len().saturating_sub(before);
        this.read.fetch_add(added as u64, Ordering::Relaxed);
        result
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Counted<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

/// Copies both ways until both sides are done (or one fails) and returns the bytes read from
/// `client` and from `server`, however it ended.
pub(crate) async fn splice<A, B>(client: A, server: B) -> (u64, u64)
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    let (mut client, up) = Counted::new(client);
    let (mut server, down) = Counted::new(server);
    let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
    (up.load(Ordering::Relaxed), down.load(Ordering::Relaxed))
}

/// What the first bytes of a tunnel look like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sniffed {
    Tls,
    Http,
    Other,
}

/// Classifies the first bytes of a tunnel, or None when more are needed.
pub(crate) fn classify(buf: &[u8]) -> Option<Sniffed> {
    const LONGEST_METHOD: usize = 24;
    let first = *buf.first()?;
    if first == 0x16 {
        return Some(Sniffed::Tls);
    }
    if !first.is_ascii_uppercase() {
        return Some(Sniffed::Other);
    }
    for &b in buf.iter().take(LONGEST_METHOD) {
        if b == b' ' {
            return Some(Sniffed::Http);
        }
        if !(b.is_ascii_uppercase() || b == b'-' || b == b'_') {
            return Some(Sniffed::Other);
        }
    }
    (buf.len() >= LONGEST_METHOD).then_some(Sniffed::Other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn classifies_first_bytes() {
        assert_eq!(classify(&[]), None);
        assert_eq!(classify(&[0x16, 0x03, 0x01]), Some(Sniffed::Tls));
        assert_eq!(classify(b"GET / HTTP/1.1\r\n"), Some(Sniffed::Http));
        assert_eq!(classify(b"OPTIONS * HTTP/1.1"), Some(Sniffed::Http));
        assert_eq!(classify(b"PO"), None);
        assert_eq!(classify(b"SSH-2.0-OpenSSH"), Some(Sniffed::Other));
        assert_eq!(classify(b"\x00\x01"), Some(Sniffed::Other));
        assert_eq!(classify(b" GET"), Some(Sniffed::Other));
        assert_eq!(classify(&[b'A'; 30]), Some(Sniffed::Other));
    }

    #[tokio::test]
    async fn rewind_replays_then_reads_on() {
        let (mut a, b) = tokio::io::duplex(64);
        a.write_all(b" world").await.unwrap();
        drop(a);
        let mut r = Rewind::new(b"hello".to_vec(), b);
        let mut out = String::new();
        r.read_to_string(&mut out).await.unwrap();
        assert_eq!(out, "hello world");
    }

    #[tokio::test]
    async fn splice_counts_both_ways() {
        let (client, mut client_far) = tokio::io::duplex(64);
        let (server, mut server_far) = tokio::io::duplex(64);
        let task = tokio::spawn(splice(client, server));
        client_far.write_all(b"ping!").await.unwrap();
        let mut buf = [0u8; 5];
        server_far.read_exact(&mut buf).await.unwrap();
        server_far.write_all(b"pong").await.unwrap();
        let mut buf = [0u8; 4];
        client_far.read_exact(&mut buf).await.unwrap();
        drop(client_far);
        drop(server_far);
        assert_eq!(task.await.unwrap(), (5, 4));
    }
}
