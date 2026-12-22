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

use crate::lease::activity::{Activity, REPORT_INTERVAL};
use crate::protocol::MAX_CIRCUIT_CHUNK;

/// The text message that says a hold is active, on the circuit of its lease channel. It is the
/// only text message a circuit carries, and only from the Mac to the hub.
const ACTIVE: &str = "active";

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
    /// The activity this end tells the peer of, and when it last did.
    reports: Option<(Activity, Option<tokio::time::Instant>)>,
    /// The activity the peer's reports count for.
    heeds: Option<Activity>,
    #[cfg(debug_assertions)]
    wire: Option<WireTrace>,
}

#[cfg(debug_assertions)]
#[derive(Default)]
struct Payloads {
    count: u64,
    max_bytes: usize,
}

#[cfg(debug_assertions)]
impl Payloads {
    fn record(&mut self, bytes: usize) {
        self.count += 1;
        self.max_bytes = self.max_bytes.max(bytes);
    }
}

#[cfg(debug_assertions)]
#[derive(Default)]
struct WireTrace {
    leg: &'static str,
    received: Payloads,
    submitted: Payloads,
}

#[cfg(debug_assertions)]
impl WireTrace {
    fn report(&self, mut out: impl io::Write) -> io::Result<()> {
        writeln!(
            out,
            "Fleet wire {} received {} {} submitted {} {}",
            self.leg,
            self.received.count,
            self.received.max_bytes,
            self.submitted.count,
            self.submitted.max_bytes,
        )
    }
}

#[cfg(debug_assertions)]
impl<S> Drop for WsByteStream<S> {
    fn drop(&mut self) {
        if let Some(trace) = &self.wire {
            let _ = trace.report(io::stderr().lock());
        }
    }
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
            reports: None,
            heeds: None,
            #[cfg(debug_assertions)]
            wire: None,
        }
    }

    /// Tell the peer of `activity` beside the bytes: with the next write after there was some,
    /// and at most every [`REPORT_INTERVAL`].
    pub fn reporting(mut self, activity: Activity) -> Self {
        self.reports = Some((activity, None));
        self
    }

    /// Count what the peer reports ([`Self::reporting`]) for `activity`.
    pub fn heeding(mut self, activity: Activity) -> Self {
        self.heeds = Some(activity);
        self
    }

    /// Debug fixture only. Count nonempty binary WebSocket messages after
    /// chunking, before stream reads split them. An accepted submission is
    /// not an acknowledgement. Emit only fixed labels and sizes at teardown.
    #[cfg(debug_assertions)]
    pub fn trace_agent_pair(mcp: &mut Self, mac: &mut Self) {
        mcp.wire = Some(WireTrace {
            leg: "mcp",
            ..WireTrace::default()
        });
        mac.wire = Some(WireTrace {
            leg: "mac",
            ..WireTrace::default()
        });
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
                    // The protocol config rejects this before assembly.
                    // Custom sockets must obey the same stream contract.
                    if data.len() > MAX_CIRCUIT_CHUNK {
                        this.read_ended = true;
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "a circuit message exceeds the chunk limit",
                        )));
                    }
                    if data.is_empty() {
                        this.read_ended = true;
                    } else {
                        #[cfg(debug_assertions)]
                        if let Some(trace) = &mut this.wire {
                            trace.received.record(data.len());
                        }
                        this.pending = data;
                    }
                }
                Some(Ok(Message::Close(_))) | None => this.read_ended = true,
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                Some(Ok(Message::Text(text)))
                    if this.heeds.is_some() && text.as_str() == ACTIVE =>
                {
                    if let Some(activity) = &this.heeds {
                        activity.touch();
                    }
                }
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
        if let Some((activity, reported)) = &mut this.reports
            && let Some(last) = activity.last()
            && reported.is_none_or(|reported| last >= reported + REPORT_INTERVAL)
        {
            ready!(socket.as_mut().poll_ready(cx)).map_err(io_error)?;
            socket
                .as_mut()
                .start_send(Message::text(ACTIVE))
                .map_err(io_error)?;
            *reported = Some(last);
        }
        ready!(socket.as_mut().poll_ready(cx)).map_err(io_error)?;
        let count = buf.len().min(MAX_CIRCUIT_CHUNK);
        socket
            .as_mut()
            .start_send(Message::Binary(Bytes::copy_from_slice(&buf[..count])))
            .map_err(io_error)?;
        #[cfg(debug_assertions)]
        if let Some(trace) = &mut this.wire {
            trace.submitted.record(count);
        }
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
    async fn wire_size_circuit_caps_frames_and_complete_messages_in_both_directions() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::{
            error::CapacityError,
            protocol::frame::{
                Frame,
                coding::{Data, OpCode},
            },
        };
        let limit = MAX_CIRCUIT_CHUNK;
        let config = Some(crate::protocol::websocket_config());
        for (sender, receiver) in [(Role::Client, Role::Server), (Role::Server, Role::Client)] {
            for extra in [0, 1] {
                let (tx, rx) = tokio::io::duplex(limit + 64);
                let mut peer = WebSocketStream::from_raw_socket(tx, sender, None).await;
                let mut socket = WebSocketStream::from_raw_socket(rx, receiver, config).await;
                peer.send(Message::binary(vec![1; limit])).await.unwrap();
                assert_eq!(socket.next().await.unwrap().unwrap().len(), limit);
                for (opcode, size, last) in [
                    (Data::Binary, limit - 1, false),
                    (Data::Continue, 1 + extra, true),
                ] {
                    let frame = Frame::message(vec![1; size], OpCode::Data(opcode), last);
                    peer.send(Message::Frame(frame)).await.unwrap();
                }
                let message = socket.next().await.unwrap();
                if extra == 0 {
                    assert_eq!(message.unwrap().len(), limit);
                } else {
                    assert!(matches!(message,
                        Err(WsError::Capacity(CapacityError::MessageTooLong { size, max_size }))
                            if size == limit + 1 && max_size == limit
                    ));
                }
            }

            // A header alone must be enough. A peer that sends no body cannot
            // force the receiver to wait for, or allocate, an oversized frame.
            let (mut peer, rx) = tokio::io::duplex(14);
            let mut socket = WebSocketStream::from_raw_socket(rx, receiver, config).await;
            let masked = matches!(sender, Role::Client);
            peer.write_all(&[0x82, if masked { 0xff } else { 0x7f }])
                .await
                .unwrap();
            peer.write_u64((limit + 1) as u64).await.unwrap();
            if masked {
                peer.write_all(&[0; 4]).await.unwrap()
            }
            let reply =
                tokio::time::timeout(std::time::Duration::from_secs(1), socket.next()).await;
            assert!(matches!(reply,
                Ok(Some(Err(WsError::Capacity(CapacityError::MessageTooLong { size, max_size }))))
                    if size == limit + 1 && max_size == limit
            ));
        }
    }

    #[tokio::test]
    async fn wire_size_circuit_refuses_an_oversized_message_even_on_a_custom_socket() {
        use futures_util::SinkExt;
        let (tx, rx) = tokio::io::duplex(MAX_CIRCUIT_CHUNK + 64);
        let mut peer = WebSocketStream::from_raw_socket(tx, Role::Client, None).await;
        let mut stream =
            WsByteStream::new(WebSocketStream::from_raw_socket(rx, Role::Server, None).await);
        peer.send(Message::binary(vec![1; MAX_CIRCUIT_CHUNK + 1]))
            .await
            .unwrap();
        let mut out = [0; 1];
        assert_eq!(
            stream.read(&mut out).await.unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(out, [0]);
    }

    #[cfg(debug_assertions)]
    #[tokio::test]
    async fn wire_counts_chunks_once_across_partial_reads_and_half_close() {
        let (mut mcp, mut mac) = pair().await;
        assert!(mcp.wire.is_none() && mac.wire.is_none());
        WsByteStream::trace_agent_pair(&mut mcp, &mut mac);
        let payload = vec![42; MAX_CIRCUIT_CHUNK + 7];
        let request = async {
            mcp.write_all(&payload).await.unwrap();
            mcp.shutdown().await.unwrap();
            assert!(mcp.write_all(b"closed").await.is_err());
            let mut reply = Vec::new();
            mcp.read_to_end(&mut reply).await.unwrap();
            assert_eq!(reply, b"ack");
        };
        let respond = async {
            assert_eq!(mac.read_u8().await.unwrap(), 42);
            let mut rest = Vec::new();
            mac.read_to_end(&mut rest).await.unwrap();
            assert_eq!(rest, payload[1..]);
            mac.write_all(b"ack").await.unwrap();
            mac.shutdown().await.unwrap();
        };
        tokio::join!(request, respond);
        let mut output = Vec::new();
        mcp.wire.take().unwrap().report(&mut output).unwrap();
        mac.wire.take().unwrap().report(&mut output).unwrap();
        assert_eq!(
            output,
            b"Fleet wire mcp received 1 3 submitted 2 65536\nFleet wire mac received 2 65536 submitted 1 3\n"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn activity_travels_beside_the_bytes_and_only_where_it_is_expected() {
        let (a, b) = pair().await;
        let (busy, seen) = (Activity::default(), Activity::default());
        let (mut mac, mut hub) = (a.reporting(busy.clone()), b.heeding(seen.clone()));
        let mut byte = [0];
        // Bytes alone say nothing.
        mac.write_all(b"1").await.unwrap();
        hub.read_exact(&mut byte).await.unwrap();
        assert!(seen.last().is_none());
        busy.touch();
        mac.write_all(b"2").await.unwrap();
        hub.read_exact(&mut byte).await.unwrap();
        assert_eq!(&byte, b"2");
        let first = seen.last().expect("the hub heard of it");
        // No more often than the interval, whatever moves.
        tokio::time::advance(REPORT_INTERVAL / 2).await;
        busy.touch();
        mac.write_all(b"3").await.unwrap();
        hub.read_exact(&mut byte).await.unwrap();
        assert_eq!(seen.last(), Some(first));
        tokio::time::advance(REPORT_INTERVAL).await;
        busy.touch();
        mac.write_all(b"4").await.unwrap();
        hub.read_exact(&mut byte).await.unwrap();
        assert!(seen.last() > Some(first));
        // Any other circuit still refuses a text message.
        let (a, mut plain) = pair().await;
        let mut mac = a.reporting(busy);
        mac.write_all(b"5").await.unwrap();
        assert_eq!(
            plain.read(&mut byte).await.unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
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
