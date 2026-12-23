//! Server-sent events: who listens and how many may, sending them what is new, and letting go of
//! whoever does not read. A stream only ever looks at what the hub keeps anyway, so nothing that
//! happens waits for a listener.
use std::collections::HashMap;
use std::sync::Mutex;

use http_body_util::StreamBody;
use hyper::body::Frame;
use tokio::sync::mpsc;

use super::*;

/// How often a stream looks for something new, and asks whether its listener may still see it.
const TICK: Duration = Duration::from_secs(1);
/// So many ticks without an event, and a comment shows that the connection still works.
pub(super) const QUIET_TICKS: u32 = 15;
/// How long a listener may leave its events unread before the hub closes the connection.
const UNREAD: Duration = Duration::from_secs(30);

/// How many listen. The lock is a leaf.
#[derive(Clone, Default)]
pub(crate) struct Listeners(Arc<Mutex<Counts>>);

#[derive(Default)]
struct Counts {
    all: usize,
    /// The same listeners by the names they count under.
    named: HashMap<String, usize>,
}

impl Listeners {
    /// Counts one more under each of `names`, unless one of them has as many as it may or there
    /// are `all` in all.
    pub(super) fn admit(&self, names: &[(String, usize)], all: usize) -> Option<Listening> {
        let mut counts = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let full = |(name, most): &(String, usize)| {
            (counts.named.get(name)).is_some_and(|count| count >= most)
        };
        if counts.all >= all || names.iter().any(full) {
            return None;
        }
        counts.all += 1;
        for (name, _) in names {
            *counts.named.entry(name.clone()).or_default() += 1;
        }
        let names = names.iter().map(|(name, _)| name.clone()).collect();
        Some(Listening(self.clone(), names))
    }
}

/// One listener, counted while it lives.
pub(super) struct Listening(Listeners, Vec<String>);

impl Drop for Listening {
    fn drop(&mut self) {
        let mut counts = (self.0.0).lock().unwrap_or_else(|e| e.into_inner());
        counts.all -= 1;
        for name in &self.1 {
            if let Some(count) = counts.named.get_mut(name) {
                *count -= 1;
                if *count == 0 {
                    counts.named.remove(name);
                }
            }
        }
    }
}

/// `Last-Event-ID`: None without one, an error when there are several or it is no plain text.
pub(super) fn last_event(headers: &HeaderMap) -> Result<Option<&str>, ()> {
    let mut values = headers.get_all("last-event-id").iter();
    match (values.next(), values.next()) {
        (None, _) => Ok(None),
        (Some(value), None) => value.to_str().map(Some).map_err(|_| ()),
        _ => Err(()),
    }
}

/// Where a stream is written, a few chunks ahead of its listener at most.
pub(super) struct Sender {
    shared: Arc<Shared>,
    chunks: mpsc::Sender<Bytes>,
}

/// A stream and the answer that carries it.
pub(super) fn open(shared: &Arc<Shared>) -> (Sender, Response<Body>) {
    let (chunks, receiver) = mpsc::channel::<Bytes>(2);
    let body = futures_util::stream::unfold(receiver, |mut receiver| async move {
        let chunk = receiver.recv().await?;
        Some((Ok::<_, std::io::Error>(Frame::data(chunk)), receiver))
    });
    let mut response = Response::new(StreamBody::new(body).boxed_unsync());
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    // A proxy in front of the hub that collects answers would hold the events back.
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    let sender = Sender {
        shared: shared.clone(),
        chunks,
    };
    (sender, secure(shared, response))
}

impl Sender {
    /// Whether the listener took `text` in time. False ends the stream.
    pub(super) async fn send(&self, text: String) -> bool {
        tokio::select! {
            () = self.shared.shutdown.cancelled() => false,
            sent = self.chunks.send_timeout(text.into(), UNREAD) => sent.is_ok(),
        }
    }

    /// Waits until it is time to look again. False when the hub stops or the listener left.
    pub(super) async fn tick(&self) -> bool {
        tokio::select! {
            () = self.shared.shutdown.cancelled() => false,
            () = self.chunks.closed() => false,
            () = tokio::time::sleep(TICK) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_name_and_all_of_them_have_a_limit_and_whoever_leaves_makes_room() {
        let listeners = Listeners::default();
        let admit = |name: &str, group: &str| {
            listeners.admit(&[(name.to_owned(), 2), (group.to_owned(), 3)], 4)
        };
        let first = admit("a", "one").unwrap();
        let _second = admit("a", "one").unwrap();
        assert!(admit("a", "one").is_none(), "two of one name");
        let _third = admit("b", "one").unwrap();
        assert!(admit("c", "one").is_none(), "three of one group");
        let _other = admit("c", "two").unwrap();
        assert!(admit("d", "two").is_none(), "four in all");
        drop(first);
        let again = admit("d", "two");
        assert!(again.is_some());
        drop(again);
        let counts = listeners.0.lock().unwrap();
        assert_eq!(
            (counts.all, counts.named.len()),
            (3, 5),
            "nobody left behind"
        );
    }
}
