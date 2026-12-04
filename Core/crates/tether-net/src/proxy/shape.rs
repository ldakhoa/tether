//! The device's side of a proxy connection, with the device's bandwidth limits applied.
//!
//! Wrapping the socket the device connected with, rather than any one protocol, means the limit
//! covers every byte the device sends or receives through the proxy: plain HTTP, TLS that the
//! proxy decrypts, pass-through tunnels and WebSockets alike.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::Sleep;

use crate::conditions::{ConnShape, Direction, Shaper};

/// A client connection that waits for the device's shared bandwidth before moving bytes.
pub(crate) struct Shaped<T: Socket> {
    inner: T,
    shaper: Arc<Shaper>,
    conn: Arc<ConnShape>,
    read_sleep: Option<Pin<Box<Sleep>>>,
    write_sleep: Option<Pin<Box<Sleep>>>,
    scratch: Vec<u8>,
}

/// What a shaped connection needs from its socket besides I/O: a way to reset it.
pub(crate) trait Socket: AsyncRead + AsyncWrite + Unpin {
    /// Makes closing the socket send a reset instead of a normal close.
    fn reset_on_close(&self);
}

impl Socket for TcpStream {
    fn reset_on_close(&self) {
        let _ = socket2::SockRef::from(self).set_linger(Some(Duration::ZERO));
    }
}

impl<T: Socket> Shaped<T> {
    pub fn new(inner: T, shaper: Arc<Shaper>, conn: Arc<ConnShape>) -> Self {
        Self {
            inner,
            shaper,
            conn,
            read_sleep: None,
            write_sleep: None,
            scratch: Vec::new(),
        }
    }
}

impl<T: Socket> Drop for Shaped<T> {
    fn drop(&mut self) {
        if self.conn.wants_reset() {
            self.inner.reset_on_close();
        }
        self.conn.close();
    }
}

impl<T: Socket> AsyncRead for Shaped<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let Some(bucket) = this.shaper.limit(&this.conn, Direction::Up) else {
            this.read_sleep = None;
            return Pin::new(&mut this.inner).poll_read(cx, buf);
        };
        ready!(bucket.poll_ready(cx, &mut this.read_sleep));
        let n = bucket.chunk().min(buf.remaining());
        if n == buf.remaining() {
            let before = buf.filled().len();
            ready!(Pin::new(&mut this.inner).poll_read(cx, buf))?;
            bucket.charge(buf.filled().len() - before);
            return Poll::Ready(Ok(()));
        }
        // Read no more than the chunk, through a buffer of that size.
        this.scratch.resize(n, 0);
        let mut limited = ReadBuf::new(&mut this.scratch[..n]);
        ready!(Pin::new(&mut this.inner).poll_read(cx, &mut limited))?;
        let got = limited.filled().len();
        buf.put_slice(&this.scratch[..got]);
        bucket.charge(got);
        Poll::Ready(Ok(()))
    }
}

impl<T: Socket> AsyncWrite for Shaped<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let Some(bucket) = this.shaper.limit(&this.conn, Direction::Down) else {
            this.write_sleep = None;
            return Pin::new(&mut this.inner).poll_write(cx, buf);
        };
        ready!(bucket.poll_ready(cx, &mut this.write_sleep));
        let n = bucket.chunk().min(buf.len());
        let written = ready!(Pin::new(&mut this.inner).poll_write(cx, &buf[..n]))?;
        bucket.charge(written);
        Poll::Ready(Ok(written))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(Pin::new(&mut this.inner).poll_flush(cx))?;
        // Writes wait for the bandwidth limit, so everything handed over has now reached the
        // device's socket.
        this.conn.flushed();
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conditions::Conditions;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
    use tokio::time::Instant;
    use tokio_util::sync::CancellationToken;

    impl Socket for DuplexStream {
        fn reset_on_close(&self) {}
    }

    fn limited(down: Option<u32>, up: Option<u32>, hosts: &[&str]) -> Arc<Shaper> {
        let shaper = Arc::new(Shaper::new(1));
        shaper.set(Some(Conditions {
            label: "Test".into(),
            download_kbps: down,
            upload_kbps: up,
            hosts: hosts.iter().map(|h| (*h).to_owned()).collect(),
            ..Default::default()
        }));
        shaper
    }

    fn conn(host: Option<&str>) -> Arc<ConnShape> {
        let conn = Arc::new(ConnShape::new(CancellationToken::new()));
        if let Some(host) = host {
            conn.set_host(host);
        }
        conn
    }

    /// Sends `len` bytes from the proxy side to the device and returns how long they took to
    /// arrive.
    async fn download(shaper: Arc<Shaper>, conn: Arc<ConnShape>, len: usize) -> Duration {
        let (proxy_side, mut device) = tokio::io::duplex(256 * 1024);
        let mut shaped = Shaped::new(proxy_side, shaper, conn);
        let start = Instant::now();
        let writer = tokio::spawn(async move {
            shaped.write_all(&vec![7u8; len]).await.unwrap();
            shaped.shutdown().await.unwrap();
        });
        let mut got = Vec::new();
        device.read_to_end(&mut got).await.unwrap();
        writer.await.unwrap();
        assert_eq!(got.len(), len);
        start.elapsed()
    }

    #[tokio::test(start_paused = true)]
    async fn a_megabyte_at_one_megabit_takes_eight_seconds() {
        let took = download(limited(Some(1000), None, &[]), conn(None), 1_000_000).await;
        assert!(
            took >= Duration::from_millis(7_950) && took <= Duration::from_millis(8_020),
            "{took:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn the_last_byte_is_flushed_when_the_device_has_it() {
        let (proxy_side, mut device) = tokio::io::duplex(2 * 1024 * 1024);
        let conn = conn(None);
        let mut shaped = Shaped::new(
            proxy_side,
            limited(Some(1000), None, &[]),
            Arc::clone(&conn),
        );
        let start = Instant::now();
        let (tx, rx) = tokio::sync::oneshot::channel();
        // Registered when the whole body is handed over, before any of it is written.
        conn.on_flushed(move |flushed| {
            let _ = tx.send((flushed, start.elapsed()));
        });
        let writer = tokio::spawn(async move {
            shaped.write_all(&vec![7u8; 1_000_000]).await.unwrap();
            shaped.flush().await.unwrap();
            shaped
        });
        let (flushed, at) = rx.await.unwrap();
        assert!(flushed);
        assert!(
            at >= Duration::from_millis(7_950) && at <= Duration::from_millis(8_020),
            "{at:?}"
        );
        drop(writer.await.unwrap());
        let mut got = Vec::new();
        device.read_to_end(&mut got).await.unwrap();
        assert_eq!(got.len(), 1_000_000);
    }

    #[tokio::test(start_paused = true)]
    async fn closing_before_the_flush_tells_the_waiter() {
        let (proxy_side, _device) = tokio::io::duplex(1024);
        let conn = conn(None);
        let shaped = Shaped::new(
            proxy_side,
            limited(Some(1000), None, &[]),
            Arc::clone(&conn),
        );
        let (tx, rx) = tokio::sync::oneshot::channel();
        conn.on_flushed(move |flushed| {
            let _ = tx.send(flushed);
        });
        drop(shaped);
        assert!(!rx.await.unwrap());
        // A waiter that arrives after the close is told at once.
        let (tx, rx) = tokio::sync::oneshot::channel();
        conn.on_flushed(move |flushed| {
            let _ = tx.send(flushed);
        });
        assert!(!rx.await.unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn uploads_are_limited_on_their_own() {
        let shaper = limited(None, Some(800), &[]); // 100 000 bytes per second
        let (proxy_side, mut device) = tokio::io::duplex(256 * 1024);
        let mut shaped = Shaped::new(proxy_side, Arc::clone(&shaper), conn(None));
        let start = Instant::now();
        let sender = tokio::spawn(async move {
            device.write_all(&vec![1u8; 200_000]).await.unwrap();
            device.shutdown().await.unwrap();
            device
        });
        let mut got = Vec::new();
        shaped.read_to_end(&mut got).await.unwrap();
        let took = start.elapsed();
        assert_eq!(got.len(), 200_000);
        assert!(
            took >= Duration::from_millis(1_950) && took <= Duration::from_millis(2_020),
            "{took:?}"
        );
        // Downloads have no limit here.
        drop(sender.await.unwrap());
        let took = download(shaper, conn(None), 1_000_000).await;
        assert!(took < Duration::from_millis(5), "{took:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn connections_share_the_device_limit() {
        let shaper = limited(Some(1000), None, &[]);
        let start = Instant::now();
        let a = tokio::spawn(download(Arc::clone(&shaper), conn(None), 500_000));
        let b = tokio::spawn(download(Arc::clone(&shaper), conn(None), 500_000));
        a.await.unwrap();
        b.await.unwrap();
        // Two halves of a megabyte over one megabit link: eight seconds, not four.
        let took = start.elapsed();
        assert!(
            took >= Duration::from_millis(7_950) && took <= Duration::from_millis(8_050),
            "{took:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn hosts_outside_the_pattern_are_not_limited() {
        let shaper = limited(Some(100), Some(100), &["*.slow.test"]);
        let took = download(Arc::clone(&shaper), conn(Some("fast.test")), 1_000_000).await;
        assert!(took < Duration::from_millis(5), "{took:?}");
        // Before a connection names its host, only conditions for every host apply.
        let took = download(Arc::clone(&shaper), conn(None), 1_000_000).await;
        assert!(took < Duration::from_millis(5), "{took:?}");
        let took = download(shaper, conn(Some("api.slow.test")), 12_500).await;
        assert!(took >= Duration::from_millis(950), "{took:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn lifting_the_limit_frees_a_transfer_in_flight() {
        let shaper = limited(Some(80), None, &[]); // 10 000 bytes per second
        let task = tokio::spawn(download(Arc::clone(&shaper), conn(None), 1_000_000));
        tokio::time::sleep(Duration::from_secs(1)).await;
        shaper.set(None);
        let took = task.await.unwrap();
        assert!(took < Duration::from_millis(1_100), "{took:?}");
    }
}
