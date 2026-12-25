//! The record of every device's requests: one ring buffer per device, captured bodies, and the
//! event streams subscribers read.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::model::{BodyPart, Event, Request};

/// Body progress for one request is published at most this often.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// A device's events: a snapshot first, then every change in order.
pub struct EventStream {
    rx: mpsc::UnboundedReceiver<Event>,
}

impl EventStream {
    /// The next event, or None once the engine is gone.
    pub async fn next(&mut self) -> Option<Event> {
        self.rx.recv().await
    }

    /// The next event if one is waiting.
    pub fn try_next(&mut self) -> Option<Event> {
        self.rx.try_recv().ok()
    }
}

/// A body captured as it streamed past. A clone shares the bytes, and what arrives later does not
/// reach it.
#[derive(Clone, Default)]
pub(crate) struct Capture {
    pub data: Arc<Vec<u8>>,
    pub truncated: bool,
    /// True when the body was dropped to keep the device within its total body budget; `data`
    /// is then empty and stays so.
    pub dropped: bool,
}

impl Capture {
    /// Gives up the kept bytes and keeps no more. Returns how many bytes were freed.
    fn drop_data(&mut self) -> usize {
        let freed = self.data.len();
        self.data = Arc::default();
        self.dropped = true;
        freed
    }
}

struct Entry {
    request: Request,
    request_body: Capture,
    response_body: Capture,
    last_progress: Option<Instant>,
    progress_scheduled: bool,
}

impl Entry {
    fn body_bytes(&self) -> usize {
        self.request_body.data.len() + self.response_body.data.len()
    }
}

#[derive(Default)]
struct DeviceLog {
    order: VecDeque<u64>,
    entries: HashMap<u64, Entry>,
    subscribers: Vec<mpsc::UnboundedSender<Event>>,
    /// Bytes of body kept for all of the device's requests.
    body_bytes: usize,
    /// Every request up to this id has had its bodies dropped (ids only grow, and bodies are
    /// dropped oldest first, so the dropped ones are always a prefix of `order`).
    dropped_through: u64,
}

impl DeviceLog {
    /// Drops the bodies of the oldest requests until the device keeps at most `budget` bytes.
    fn enforce_budget(&mut self, budget: usize) {
        if self.body_bytes <= budget {
            return;
        }
        let first = self.order.partition_point(|&id| id <= self.dropped_through);
        for &id in self.order.range(first..) {
            if self.body_bytes <= budget {
                break;
            }
            if let Some(entry) = self.entries.get_mut(&id) {
                let freed = entry.request_body.drop_data() + entry.response_body.drop_data();
                self.body_bytes = self.body_bytes.saturating_sub(freed);
            }
            self.dropped_through = id;
        }
    }

    fn emit(&mut self, event: Event) {
        self.subscribers.retain(|s| s.send(event.clone()).is_ok());
    }

    fn snapshot(&self) -> Vec<Request> {
        self.order
            .iter()
            .filter_map(|id| self.entries.get(id).map(|e| e.request.clone()))
            .collect()
    }
}

#[derive(Default)]
struct State {
    next_id: u64,
    devices: HashMap<String, DeviceLog>,
    /// Which device each recorded request belongs to.
    owners: HashMap<u64, String>,
}

/// Everything recorded, shared by the engine and every connection.
pub(crate) struct Store {
    state: Mutex<State>,
    max_requests: usize,
    max_body: usize,
    /// Bytes of body kept per device, across all its requests.
    max_total_body: usize,
}

/// A recorded request with its bodies as they were when it was read, for exports.
pub(crate) struct Recorded {
    pub request: Request,
    pub request_body: Capture,
    pub response_body: Capture,
}

impl Store {
    pub fn new(max_requests: usize, max_body: usize, max_total_body: usize) -> Self {
        Self {
            state: Mutex::new(State {
                next_id: 1,
                ..State::default()
            }),
            max_requests: max_requests.max(1),
            max_body,
            max_total_body,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Records a new request for its device and returns its id. `request.id` is ignored.
    pub fn insert(&self, mut request: Request) -> u64 {
        let mut state = self.lock();
        let id = state.next_id;
        state.next_id += 1;
        request.id = id;
        let device = request.device_id.clone();
        state.owners.insert(id, device.clone());
        let log = state.devices.entry(device).or_default();
        log.order.push_back(id);
        log.entries.insert(
            id,
            Entry {
                request: request.clone(),
                request_body: Capture::default(),
                response_body: Capture::default(),
                last_progress: None,
                progress_scheduled: false,
            },
        );
        log.emit(Event::Request(request));
        let mut evicted = Vec::new();
        while log.order.len() > self.max_requests {
            if let Some(old) = log.order.pop_front() {
                if let Some(entry) = log.entries.remove(&old) {
                    log.body_bytes = log.body_bytes.saturating_sub(entry.body_bytes());
                }
                evicted.push(old);
            }
        }
        if !evicted.is_empty() {
            log.emit(Event::Removed(evicted.clone()));
            for old in evicted {
                state.owners.remove(&old);
            }
        }
        id
    }

    /// Changes a request and tells subscribers. Does nothing once the request is gone.
    pub fn update(&self, id: u64, change: impl FnOnce(&mut Request)) {
        let mut state = self.lock();
        let Some(device) = state.owners.get(&id).cloned() else {
            return;
        };
        let Some(log) = state.devices.get_mut(&device) else {
            return;
        };
        let Some(entry) = log.entries.get_mut(&id) else {
            return;
        };
        change(&mut entry.request);
        entry.last_progress = Some(Instant::now());
        entry.progress_scheduled = false;
        let request = entry.request.clone();
        log.emit(Event::Request(request));
    }

    /// Counts and keeps (up to the limit) a chunk of body. Subscribers hear about the new size
    /// a few times a second at most.
    pub fn append_body(self: &Arc<Self>, id: u64, part: BodyPart, chunk: &[u8]) {
        let mut state = self.lock();
        let Some(device) = state.owners.get(&id).cloned() else {
            return;
        };
        let Some(log) = state.devices.get_mut(&device) else {
            return;
        };
        let Some(entry) = log.entries.get_mut(&id) else {
            return;
        };
        let (capture, size) = match part {
            BodyPart::Request => (
                &mut entry.request_body,
                &mut entry.request.request_body_size,
            ),
            BodyPart::Response => (
                &mut entry.response_body,
                &mut entry.request.response_body_size,
            ),
        };
        *size += chunk.len() as u64;
        let mut kept = 0;
        if !capture.dropped {
            let room = self.max_body.saturating_sub(capture.data.len());
            if chunk.len() > room {
                capture.truncated = true;
            }
            kept = chunk.len().min(room);
            Arc::make_mut(&mut capture.data).extend_from_slice(&chunk[..kept]);
        }
        if kept > 0 {
            log.body_bytes += kept;
            log.enforce_budget(self.max_total_body);
        }
        let Some(entry) = log.entries.get_mut(&id) else {
            return;
        };

        let now = Instant::now();
        let due = entry
            .last_progress
            .is_none_or(|last| now.duration_since(last) >= PROGRESS_INTERVAL);
        if due {
            entry.last_progress = Some(now);
            entry.progress_scheduled = false;
            let request = entry.request.clone();
            log.emit(Event::Request(request));
        } else if !entry.progress_scheduled {
            entry.progress_scheduled = true;
            let wait = entry
                .last_progress
                .map(|last| PROGRESS_INTERVAL.saturating_sub(now.duration_since(last)))
                .unwrap_or_default();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let store = Arc::clone(self);
                handle.spawn(async move {
                    tokio::time::sleep(wait).await;
                    store.flush_progress(id);
                });
            }
        }
    }

    fn flush_progress(&self, id: u64) {
        let mut state = self.lock();
        let Some(device) = state.owners.get(&id).cloned() else {
            return;
        };
        let Some(log) = state.devices.get_mut(&device) else {
            return;
        };
        let Some(entry) = log.entries.get_mut(&id) else {
            return;
        };
        if !entry.progress_scheduled {
            return;
        }
        entry.progress_scheduled = false;
        entry.last_progress = Some(Instant::now());
        let request = entry.request.clone();
        log.emit(Event::Request(request));
    }

    pub fn get(&self, id: u64) -> Option<Request> {
        let state = self.lock();
        let device = state.owners.get(&id)?;
        Some(state.devices.get(device)?.entries.get(&id)?.request.clone())
    }

    /// A request with its captured bodies.
    pub fn recorded(&self, id: u64) -> Option<Recorded> {
        let state = self.lock();
        let device = state.owners.get(&id)?;
        let entry = state.devices.get(device)?.entries.get(&id)?;
        Some(Recorded {
            request: entry.request.clone(),
            request_body: entry.request_body.clone(),
            response_body: entry.response_body.clone(),
        })
    }

    /// The device's requests with their bodies, oldest first; with `ids`, only those. The bytes
    /// are shared with the store, and later changes to the record do not show in the result.
    pub fn recorded_for_device(&self, device: &str, ids: Option<&[u64]>) -> Vec<Recorded> {
        let state = self.lock();
        let Some(log) = state.devices.get(device) else {
            return Vec::new();
        };
        log.order
            .iter()
            .filter(|id| ids.is_none_or(|wanted| wanted.contains(id)))
            .filter_map(|id| log.entries.get(id))
            .map(|entry| Recorded {
                request: entry.request.clone(),
                request_body: entry.request_body.clone(),
                response_body: entry.response_body.clone(),
            })
            .collect()
    }

    pub fn snapshot(&self, device: &str) -> Vec<Request> {
        let state = self.lock();
        state
            .devices
            .get(device)
            .map(DeviceLog::snapshot)
            .unwrap_or_default()
    }

    /// Shows `read` the device's requests, oldest first, without copying them. Everything that
    /// is recorded waits meanwhile, so `read` picks what it needs and returns.
    pub fn read<T>(&self, device: &str, read: impl FnOnce(&[&Request]) -> T) -> T {
        let state = self.lock();
        let requests: Vec<&Request> = state
            .devices
            .get(device)
            .into_iter()
            .flat_map(|log| log.order.iter().filter_map(|id| log.entries.get(id)))
            .map(|entry| &entry.request)
            .collect();
        read(&requests)
    }

    /// A snapshot and every later change, taken together so nothing falls between them.
    pub fn subscribe(&self, device: &str) -> EventStream {
        let mut state = self.lock();
        let log = state.devices.entry(device.to_owned()).or_default();
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = tx.send(Event::Snapshot(log.snapshot()));
        log.subscribers.push(tx);
        EventStream { rx }
    }

    /// Forgets the device's requests and sends subscribers an empty snapshot.
    pub fn clear(&self, device: &str) {
        let mut state = self.lock();
        let Some(log) = state.devices.get_mut(device) else {
            return;
        };
        let ids: Vec<u64> = log.order.drain(..).collect();
        log.entries.clear();
        log.body_bytes = 0;
        log.emit(Event::Snapshot(Vec::new()));
        for id in ids {
            state.owners.remove(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{RequestKind, RequestState};
    use std::time::SystemTime;

    fn request(device: &str) -> Request {
        Request {
            id: 0,
            device_id: device.to_owned(),
            kind: RequestKind::Http,
            state: RequestState::Pending,
            method: "GET".into(),
            url: "http://example.com/".into(),
            host: "example.com".into(),
            http_version: Some("HTTP/1.1".into()),
            request_headers: Vec::new(),
            request_body_size: 0,
            status: None,
            response_headers: Vec::new(),
            response_body_size: 0,
            started_at: SystemTime::now(),
            responded_at: None,
            finished_at: None,
            conditions: None,
        }
    }

    #[test]
    fn ids_increase_across_devices() {
        let store = Store::new(10, 100, usize::MAX);
        let a = store.insert(request("a"));
        let b = store.insert(request("b"));
        let c = store.insert(request("a"));
        assert!(a < b && b < c);
        assert_eq!(store.snapshot("a").len(), 2);
        assert_eq!(store.snapshot("b").len(), 1);
    }

    #[test]
    fn a_read_sees_what_a_snapshot_copies() {
        let store = Store::new(3, 100, usize::MAX);
        for device in ["a", "b", "a", "a", "b", "a"] {
            store.insert(request(device));
        }
        for (device, kept) in [("a", vec![3, 4, 6]), ("b", vec![2, 5]), ("c", vec![])] {
            let copied = store.snapshot(device);
            assert_eq!(copied.iter().map(|r| r.id).collect::<Vec<_>>(), kept);
            assert!(store.read(device, |requests| requests.iter().copied().eq(&copied)));
        }
    }

    #[test]
    fn eviction_sends_removed_and_forgets_bodies() {
        let store = Arc::new(Store::new(2, 100, usize::MAX));
        let mut events = store.subscribe("d");
        assert_eq!(events.try_next(), Some(Event::Snapshot(Vec::new())));
        let first = store.insert(request("d"));
        store.append_body(first, BodyPart::Response, b"hello");
        store.insert(request("d"));
        store.insert(request("d"));
        let mut removed = None;
        while let Some(event) = events.try_next() {
            if let Event::Removed(ids) = event {
                removed = Some(ids);
            }
        }
        assert_eq!(removed, Some(vec![first]));
        assert!(store.get(first).is_none());
        assert!(store.recorded(first).is_none());
        assert_eq!(store.snapshot("d").len(), 2);
    }

    #[test]
    fn bodies_are_truncated_at_the_limit_but_sizes_count_everything() {
        let store = Arc::new(Store::new(10, 4, usize::MAX));
        let id = store.insert(request("d"));
        store.append_body(id, BodyPart::Response, b"abc");
        store.append_body(id, BodyPart::Response, b"defg");
        let recorded = store.recorded(id).unwrap();
        assert_eq!(*recorded.response_body.data, b"abcd");
        assert!(recorded.response_body.truncated);
        assert_eq!(recorded.request.response_body_size, 7);
    }

    fn kept(store: &Store, id: u64) -> (usize, usize, bool) {
        let r = store.recorded(id).unwrap();
        (
            r.request_body.data.len(),
            r.response_body.data.len(),
            r.response_body.dropped,
        )
    }

    fn body_bytes(store: &Store, device: &str) -> usize {
        store.lock().devices[device].body_bytes
    }

    #[test]
    fn the_total_budget_drops_the_oldest_bodies_first() {
        let store = Arc::new(Store::new(10, 100, 10));
        let a = store.insert(request("d"));
        let b = store.insert(request("d"));
        let c = store.insert(request("d"));
        let other = store.insert(request("e"));
        store.append_body(a, BodyPart::Request, b"aa");
        store.append_body(a, BodyPart::Response, b"aaa");
        store.append_body(b, BodyPart::Response, b"bbbb");
        store.append_body(other, BodyPart::Response, b"0123456789");
        assert_eq!(body_bytes(&store, "d"), 9);
        // 9 + 4 > 10: the oldest request's bodies go, both of them; the record stays.
        store.append_body(c, BodyPart::Response, b"cccc");
        assert_eq!(kept(&store, a), (0, 0, true));
        assert!(store.recorded(a).unwrap().request_body.dropped);
        assert_eq!(kept(&store, b), (0, 4, false));
        assert_eq!(kept(&store, c), (0, 4, false));
        assert_eq!(body_bytes(&store, "d"), 8);
        assert_eq!(store.get(a).unwrap().response_body_size, 3);
        // Another device's bodies are its own budget.
        assert_eq!(kept(&store, other), (0, 10, false));
        // A dropped body keeps counting its size but keeps no more bytes.
        store.append_body(a, BodyPart::Response, b"more");
        assert_eq!(kept(&store, a), (0, 0, true));
        assert_eq!(store.get(a).unwrap().response_body_size, 7);
        assert_eq!(body_bytes(&store, "d"), 8);
        // Next over the budget is the next oldest.
        store.append_body(c, BodyPart::Request, b"xxx");
        assert_eq!(kept(&store, b), (0, 0, true));
        assert_eq!(kept(&store, c), (3, 4, false));
        assert_eq!(body_bytes(&store, "d"), 7);
    }

    #[test]
    fn eviction_and_clear_release_their_share_of_the_budget() {
        let store = Arc::new(Store::new(2, 100, 10));
        let a = store.insert(request("d"));
        store.append_body(a, BodyPart::Response, b"aaaaaa");
        let b = store.insert(request("d"));
        store.append_body(b, BodyPart::Response, b"bbb");
        assert_eq!(body_bytes(&store, "d"), 9);
        // Evicting `a` frees its 6 bytes, so `b` keeps its body when it grows.
        let c = store.insert(request("d"));
        assert!(store.get(a).is_none());
        assert_eq!(body_bytes(&store, "d"), 3);
        store.append_body(c, BodyPart::Response, b"ccccccc");
        assert_eq!(kept(&store, b), (0, 3, false));
        assert_eq!(body_bytes(&store, "d"), 10);
        store.clear("d");
        assert_eq!(body_bytes(&store, "d"), 0);
        let d = store.insert(request("d"));
        store.append_body(d, BodyPart::Response, b"dddddddddd");
        assert_eq!(kept(&store, d), (0, 10, false));
    }

    #[test]
    fn what_an_export_reads_shares_the_bytes_and_stays_as_it_was() {
        let store = Arc::new(Store::new(10, 100, 10));
        let a = store.insert(request("d"));
        let b = store.insert(request("d"));
        store.append_body(a, BodyPart::Response, b"aaaa");
        store.append_body(b, BodyPart::Response, b"bbbb");
        let read = store.recorded_for_device("d", None);
        assert!(
            read.iter()
                .all(|r| Arc::strong_count(&r.response_body.data) == 2)
        );
        // One body grows, which drops the other to keep within the budget; then all are cleared.
        store.append_body(b, BodyPart::Response, b"BBBB");
        store.update(a, |r| r.status = Some(500));
        assert_eq!(kept(&store, a), (0, 0, true));
        assert_eq!(kept(&store, b), (0, 8, false));
        store.clear("d");
        store.insert(request("d"));
        assert_eq!(
            read.iter().map(|r| r.request.id).collect::<Vec<_>>(),
            [a, b]
        );
        assert_eq!(*read[0].response_body.data, b"aaaa");
        assert!(!read[0].response_body.dropped);
        assert_eq!(read[0].request.status, None);
        assert_eq!(*read[1].response_body.data, b"bbbb");
    }

    #[test]
    fn clear_sends_an_empty_snapshot() {
        let store = Store::new(10, 10, usize::MAX);
        let id = store.insert(request("d"));
        let mut events = store.subscribe("d");
        assert!(matches!(events.try_next(), Some(Event::Snapshot(v)) if v.len() == 1));
        store.clear("d");
        assert_eq!(events.try_next(), Some(Event::Snapshot(Vec::new())));
        assert!(store.get(id).is_none());
        store.update(id, |r| r.status = Some(200));
        assert_eq!(events.try_next(), None);
    }
}
