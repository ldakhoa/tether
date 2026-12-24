//! The multiplexer inside a lease channel: yamux, with a bounded number of streams and a bounded
//! receive window, so one channel holds at most a fixed amount of memory on each side.
//!
//! The client opens the streams for its requests and the connections it forwards; the Mac opens
//! one for each connection the device makes to a reversed port. Both sides run the same driver.

use std::io;
use std::task::Poll;

use futures_util::io::{AsyncRead as FuturesRead, AsyncWrite as FuturesWrite};
use tokio::sync::{mpsc, oneshot};
use tokio_util::compat::{Compat, FuturesAsyncReadCompatExt};

use super::{MAX_ADB_SERVICES, MAX_CONNECTIONS, MAX_RULES, MAX_STREAMS};

/// A stream inside the channel, as Tokio reads and writes it.
pub type Stream = Compat<yamux::Stream>;

/// What each stream may buffer before its sender waits.
pub const STREAM_WINDOW: usize = 256 * 1024;

/// The most streams the multiplexer itself takes, which ends the channel at one more. Files,
/// connections, rules and adb services each have their own lower bound, and refuse one stream; the
/// rest is for streams that one side has ended and the other has not dropped yet.
pub const ALL_STREAMS: usize = MAX_STREAMS + MAX_RULES + 3 * MAX_CONNECTIONS + 2 * MAX_ADB_SERVICES;

/// The channel's settings: [`ALL_STREAMS`] streams, and a connection window that gives each of
/// them its full stream window.
pub fn config() -> yamux::Config {
    let mut config = yamux::Config::default();
    config.set_max_num_streams(ALL_STREAMS);
    config.set_max_connection_receive_window(Some(ALL_STREAMS * STREAM_WINDOW));
    config
}

type Open = oneshot::Sender<io::Result<Stream>>;

/// Opens streams while the channel's driver runs.
#[derive(Clone)]
pub struct Opener {
    requests: mpsc::Sender<Open>,
}

impl Opener {
    /// A new stream, or an error once the channel ended.
    pub async fn open(&self) -> io::Result<Stream> {
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(reply)
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        answer
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?
    }
}

/// The Mac's side of a channel on `socket`: hands each stream the client opens to `serve`. Run
/// the returned future (it ends with the channel); the opener asks it for streams.
pub fn server<T>(socket: T, serve: impl FnMut(Stream)) -> (Opener, impl Future<Output = ()>)
where
    T: FuturesRead + FuturesWrite + Unpin,
{
    drive(socket, yamux::Mode::Server, serve)
}

/// Serve the streams a client opens on `socket` until the channel ends, opening none.
pub async fn accept<T>(socket: T, serve: impl FnMut(Stream))
where
    T: FuturesRead + FuturesWrite + Unpin,
{
    let (_opener, drive) = server(socket, serve);
    drive.await;
}

/// The client's side of a channel on `socket`, as [`server`]: `serve` takes the streams the Mac
/// opens. The channel ends when every opener is dropped.
pub fn client<T>(
    socket: T,
    serve: impl FnMut(Stream) + Send + 'static,
) -> (Opener, impl Future<Output = ()> + Send)
where
    T: FuturesRead + FuturesWrite + Unpin + Send + 'static,
{
    drive(socket, yamux::Mode::Client, serve)
}

/// [`client`] over a Tokio byte stream, such as a WebSocket's, that takes no stream of the
/// Mac's.
pub fn client_over<T>(socket: T) -> (Opener, impl Future<Output = ()> + Send)
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    use tokio_util::compat::TokioAsyncReadCompatExt;
    client(socket.compat(), drop)
}

fn drive<T, S>(socket: T, mode: yamux::Mode, mut serve: S) -> (Opener, impl Future<Output = ()>)
where
    T: FuturesRead + FuturesWrite + Unpin,
    S: FnMut(Stream),
{
    let (requests, mut pending) = mpsc::channel::<Open>(MAX_STREAMS);
    let mut connection = yamux::Connection::new(socket, config(), mode);
    let drive = async move {
        let mut waiting: Option<Open> = None;
        let mut closing = false;
        std::future::poll_fn(|cx| {
            loop {
                if closing {
                    return connection.poll_close(cx).map(|_| ());
                }
                // Asking for inbound streams is what drives the connection.
                match connection.poll_next_inbound(cx) {
                    Poll::Ready(Some(Ok(stream))) => {
                        serve(stream.compat());
                        continue;
                    }
                    Poll::Ready(_) => return Poll::Ready(()),
                    Poll::Pending => {}
                }
                if waiting.is_none() {
                    match pending.poll_recv(cx) {
                        Poll::Ready(Some(open)) => waiting = Some(open),
                        Poll::Ready(None) => {
                            closing = true;
                            continue;
                        }
                        Poll::Pending => return Poll::Pending,
                    }
                }
                match connection.poll_new_outbound(cx) {
                    Poll::Ready(result) => {
                        let open = waiting.take().expect("set above");
                        let _ = open.send(
                            result
                                .map(FuturesAsyncReadCompatExt::compat)
                                .map_err(io::Error::other),
                        );
                    }
                    Poll::Pending => return Poll::Pending,
                }
            }
        })
        .await;
    };
    (Opener { requests }, drive)
}
