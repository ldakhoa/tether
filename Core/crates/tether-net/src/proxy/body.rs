//! Bodies as they pass through the proxy: forwarded chunk by chunk and recorded on the way.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::SystemTime;

use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use http_body_util::{BodyExt, Empty, Full};
use hyper::body::Incoming;

use crate::conditions::ConnShape;
use crate::model::{BodyPart, RequestState};
use crate::store::Store;

pub(crate) type BoxError = Box<dyn std::error::Error + Send + Sync>;
/// The body type every proxied request and response uses.
pub(crate) type ProxyBody = http_body_util::combinators::BoxBody<Bytes, BoxError>;

pub(crate) fn full(bytes: impl Into<Bytes>) -> ProxyBody {
    Full::new(bytes.into()).map_err(|e| match e {}).boxed()
}

pub(crate) fn empty() -> ProxyBody {
    Empty::new().map_err(|e| match e {}).boxed()
}

/// A body from one side of the proxy on its way to the other. Each chunk is passed on as it
/// arrives and also handed to the store. When it is the response body, its end finishes the
/// request: completed when it ends cleanly, failed when either side breaks off.
///
/// A response that ends cleanly is finished when the device has received its last byte, not
/// when the server has sent it: the connection to the device may be throttled, and the request's
/// timings should show how long the device waited.
pub(crate) struct RecordingBody {
    inner: Incoming,
    store: Arc<Store>,
    id: u64,
    part: BodyPart,
    /// The device's connection, for a response body.
    client: Option<Arc<ConnShape>>,
    done: bool,
}

impl RecordingBody {
    pub fn new(inner: Incoming, store: Arc<Store>, id: u64, part: BodyPart) -> Self {
        Self {
            inner,
            store,
            id,
            part,
            client: None,
            done: false,
        }
    }

    /// A response body that finishes its request once `client` has flushed it to the device.
    pub fn response(inner: Incoming, store: Arc<Store>, id: u64, client: Arc<ConnShape>) -> Self {
        let mut body = Self::new(inner, store, id, BodyPart::Response);
        body.client = Some(client);
        body
    }

    pub fn boxed(self) -> ProxyBody {
        BodyExt::map_err(self, |e| Box::new(e) as BoxError).boxed()
    }

    fn finish(&mut self, failure: Option<&str>) {
        if self.done {
            return;
        }
        self.done = true;
        if self.part != BodyPart::Response {
            return;
        }
        if let (None, Some(client)) = (failure, &self.client) {
            // The body is out of the server but may still be on its way to the device.
            let store = Arc::clone(&self.store);
            let id = self.id;
            client.on_flushed(move |flushed| {
                if flushed {
                    finish_request(&store, id, RequestState::Completed);
                } else {
                    finish_request(
                        &store,
                        id,
                        RequestState::Failed(
                            "The device closed the connection before the response finished."
                                .to_owned(),
                        ),
                    );
                }
            });
            return;
        }
        let state = match failure {
            None => RequestState::Completed,
            Some(reason) => RequestState::Failed(reason.to_owned()),
        };
        finish_request(&self.store, self.id, state);
    }
}

fn finish_request(store: &Store, id: u64, state: RequestState) {
    store.update(id, |r| {
        if !r.state.is_finished() {
            r.state = state;
            r.finished_at = Some(SystemTime::now());
        }
    });
}

impl Body for RecordingBody {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, hyper::Error>>> {
        let this = self.get_mut();
        match ready!(Pin::new(&mut this.inner).poll_frame(cx)) {
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref()
                    && !data.is_empty()
                {
                    this.store.append_body(this.id, this.part, data);
                }
                Poll::Ready(Some(Ok(frame)))
            }
            Some(Err(e)) => {
                this.finish(Some(
                    "The server closed the connection before the response finished.",
                ));
                Poll::Ready(Some(Err(e)))
            }
            None => {
                this.finish(None);
                Poll::Ready(None)
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for RecordingBody {
    fn drop(&mut self) {
        if self.inner.is_end_stream() {
            self.finish(None);
        } else {
            self.finish(Some("The connection closed before the response finished."));
        }
    }
}
