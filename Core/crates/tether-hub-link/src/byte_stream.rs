//! A circuit's WebSocket as a byte stream, so that ordinary byte-stream code (an HTTP client, a
//! TCP splice) can run over it unchanged.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};

use bytes::{Buf, Bytes};
use futures_util::{Sink, Stream};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use crate::protocol::MAX_CIRCUIT_CHUNK;

/// The bytes of a circuit, read from and written to its WebSocket (see [`crate::protocol`]):
/// each write becomes one binary message of at most [`MAX_CIRCUIT_CHUNK`] bytes and is sent at
/// once; shutting down writing sends the empty message that ends this direction; reading returns
/// the bytes of binary messages in order and ends at the peer's empty message or close frame.
///
/// Nothing is buffered beyond one message each way: a write waits while the WebSocket cannot
/// take more, and nothing is read from the WebSocket until the reader asks, so a slow reader at
/// either end holds the other end back through TCP.
pub struct WsByteStream<S> {
    socket: WebSocketStream<S>,
    /// What is left of the last binary message read.
    pending: Bytes,
    read_ended: bool,
    write_ended: bool,
}

impl<S> WsByteStream<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    pub fn new(socket: WebSocketStream<S>) -> Self {
        Self {
            socket,
            pending: Bytes::new(),
            read_ended: false,
            write_ended: false,
        }
    }

    /// Ends the WebSocket with a close frame. Errors are ignored: the circuit is over either way.
    pub async fn close(mut self) {
        let _ = self.socket.close(None).await;
    }
}

fn io_error(error: WsError) -> io::Error {
    match error {
        WsError::Io(error) => error,
        WsError::ConnectionClosed | WsError::AlreadyClosed => {
            io::Error::new(io::ErrorKind::BrokenPipe, "the circuit is closed")
        }
        other => io::Error::other(other),
    }
}

impl<S> AsyncRead for WsByteStream<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        loop {
            if !this.pending.is_empty() {
                let count = this.pending.len().min(buf.remaining());
                buf.put_slice(&this.pending[..count]);
                this.pending.advance(count);
                return Poll::Ready(Ok(()));
            }
            if this.read_ended {
                return Poll::Ready(Ok(()));
            }
            match ready!(Pin::new(&mut this.socket).poll_next(cx)) {
                Some(Ok(Message::Binary(data))) => {
                    if data.is_empty() {
                        this.read_ended = true;
                    } else {
                        this.pending = data;
                    }
                }
                Some(Ok(Message::Close(_))) | None => this.read_ended = true,
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                Some(Ok(Message::Text(_))) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "a circuit carries binary messages only",
                    )));
                }
                // A peer that went away without a close frame ends the stream like a reset.
                Some(Err(error)) => return Poll::Ready(Err(io_error(error))),
            }
        }
    }
}

impl<S> AsyncWrite for WsByteStream<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        if this.write_ended {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "writing on this circuit has ended",
            )));
        }
        if buf.is_empty() {
            // An empty message would end the stream; there is nothing to send.
            return Poll::Ready(Ok(0));
        }
        let mut socket = Pin::new(&mut this.socket);
        ready!(socket.as_mut().poll_ready(cx)).map_err(io_error)?;
        let count = buf.len().min(MAX_CIRCUIT_CHUNK);
        socket
            .as_mut()
            .start_send(Message::Binary(Bytes::copy_from_slice(&buf[..count])))
            .map_err(io_error)?;
        // Send it now rather than when the caller flushes: this carries live video and touches.
        // If the socket is busy, the next poll_ready or poll_flush finishes the write.
        if let Poll::Ready(Err(error)) = socket.poll_flush(cx) {
            return Poll::Ready(Err(io_error(error)));
        }
        Poll::Ready(Ok(count))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx).map_err(io_error)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let mut socket = Pin::new(&mut this.socket);
        if !this.write_ended {
            ready!(socket.as_mut().poll_ready(cx)).map_err(io_error)?;
            socket
                .as_mut()
                .start_send(Message::Binary(Bytes::new()))
                .map_err(io_error)?;
            this.write_ended = true;
        }
        socket.poll_flush(cx).map_err(io_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_tungstenite::tungstenite::protocol::Role;

    async fn pair() -> (
        WsByteStream<tokio::io::DuplexStream>,
        WsByteStream<tokio::io::DuplexStream>,
    ) {
        let (a, b) = tokio::io::duplex(64 * 1024);
        let config = Some(crate::protocol::websocket_config());
        let a = WebSocketStream::from_raw_socket(a, Role::Client, config).await;
        let b = WebSocketStream::from_raw_socket(b, Role::Server, config).await;
        (WsByteStream::new(a), WsByteStream::new(b))
    }

    #[tokio::test]
    async fn carries_bytes_and_half_closes_each_way() {
        let (mut a, mut b) = pair().await;
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let sent = data.clone();
        let writer = tokio::spawn(async move {
            a.write_all(&sent).await.unwrap();
            a.shutdown().await.unwrap();
            // Writing has ended, reading has not.
            let mut reply = Vec::new();
            a.read_to_end(&mut reply).await.unwrap();
            reply
        });
        let mut received = Vec::new();
        b.read_to_end(&mut received).await.unwrap();
        assert_eq!(received, data);
        b.write_all(b"done").await.unwrap();
        b.shutdown().await.unwrap();
        assert_eq!(writer.await.unwrap(), b"done");
    }
}
