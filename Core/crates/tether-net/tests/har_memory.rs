//! An export must not hold the whole document, or a second copy of the capture, in memory. This
//! test has a file of its own because it counts what the whole process allocates.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use common::*;
use http::Request as HttpRequest;
use tether_net::RequestState;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counting;

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(live, Relaxed);
        // SAFETY: the caller keeps the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        // SAFETY: the caller keeps the contract of `dealloc`.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[tokio::test]
async fn an_export_holds_one_request_at_a_time() {
    const BODY: usize = 256 * 1024;
    const REQUESTS: usize = 40;
    let pki = pki("har-memory");
    let h = harness("har-memory", &pki, |_| {}).await;
    let origin = http_origin().await;
    let mut client = proxy_client(h.port).await;
    for _ in 0..REQUESTS {
        // Not text, so the document holds it in base64. /echo sends it back.
        let req = HttpRequest::builder()
            .method("POST")
            .uri(format!("http://{origin}/echo"))
            .header("host", origin.to_string())
            .body(full(vec![0xff; BODY]))
            .unwrap();
        body_bytes(client.send_request(req).await.unwrap()).await;
    }
    h.wait_for("the last request", |r| {
        r.state == RequestState::Completed && r.id as usize == REQUESTS
    })
    .await;

    let file = h.dir.join("export.har");
    let before = LIVE.load(Relaxed);
    assert!(before > REQUESTS * BODY * 2);
    PEAK.store(before, Relaxed);
    let count = h.engine.export_har(&h.device, None, &file).unwrap();
    let extra = PEAK.load(Relaxed) - before;
    assert_eq!(count, REQUESTS);
    assert!(std::fs::metadata(&file).unwrap().len() as usize > REQUESTS * BODY * 2);
    // One request: its two bodies as they are and in base64, with room to spare. Every request
    // at once would be forty times that.
    assert!(extra < 8 * BODY, "the export needed {extra} bytes");
}
