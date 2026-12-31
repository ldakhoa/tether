use std::fs::File;
use std::io::{Read, Seek, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Instant;

use base64::{Engine, engine::general_purpose::STANDARD};
use http::StatusCode;
use serde_json::{Value, json};
use tether_hub_link::agent::{Reply, Request, VIDEO_BYTES, VIDEO_CHUNK};
use tokio_util::sync::CancellationToken;

use crate::http_client::{
    HttpClient, UploadGuard,
    VideoUploadError::{self, StorageFull, Transfer},
};

pub(crate) fn decode_chunk(encoded: &str, bytes: u64, seq: u64) -> Option<Vec<u8>> {
    if !(8..=VIDEO_BYTES).contains(&bytes) || seq >= bytes.div_ceil(VIDEO_CHUNK) {
        return None;
    }
    let length = VIDEO_CHUNK.min(bytes - seq * VIDEO_CHUNK) as usize;
    if encoded.len() != length.div_ceil(3) * 4 {
        return None;
    }
    let data = STANDARD.decode(encoded).ok()?;
    (data.len() == length && (seq != 0 || &data[4..8] == b"ftyp")).then_some(data)
}

#[derive(Clone)]
pub(super) struct Publisher {
    sender: mpsc::SyncSender<(Clip, UploadGuard)>,
    warned: Arc<AtomicBool>,
    guard: UploadGuard,
}

pub(super) struct Uploads {
    pub publisher: Publisher,
    done: mpsc::Receiver<()>,
}

pub(super) struct Clip {
    index: usize,
    file: File,
    bytes: u64,
    limited: bool,
    meta: Value,
}

pub(super) fn warning(error: VideoUploadError) -> &'static str {
    match error {
        StorageFull => {
            "The hub ran out of video storage. Check the disk reserve and team limit in Settings."
        }
        Transfer => "Check Mac video support, the connection and hub storage.",
    }
}

fn warn(warned: &AtomicBool, error: VideoUploadError) {
    if !warned.swap(true, Ordering::Relaxed) {
        diagnostic!(
            "one or more flow videos could not be shared. {}",
            warning(error)
        );
    }
}

impl Uploads {
    /// An interruption or a change in sharing stops the current clip and drops waiting clips.
    pub fn start(
        origin: &str,
        token: Option<&str>,
        run: String,
        guard: UploadGuard,
    ) -> Option<Self> {
        let client = HttpClient::hub(origin, "--hub", token).ok()?;
        let (sender, queue) = mpsc::sync_channel::<(Clip, UploadGuard)>(16);
        let (finished, done) = mpsc::channel();
        let warned = Arc::new(AtomicBool::new(false));
        let publisher = Publisher {
            sender,
            warned: warned.clone(),
            guard,
        };
        std::thread::Builder::new()
            .spawn(move || {
                for (clip, guard) in queue {
                    // A different worker may still have a valid hold.
                    if guard.stopped() {
                        continue;
                    }
                    if let Err(error) = clip.upload(&client, &run, &guard)
                        && !guard.stopped()
                    {
                        warn(&warned, error);
                    }
                }
                let _ = finished.send(());
            })
            .ok()?;
        Some(Self { publisher, done })
    }

    pub fn finish(self, deadline: Instant, cancelled: bool) {
        drop(self.publisher.sender);
        if cancelled
            || self
                .done
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .is_err()
        {
            self.publisher.guard.run.cancel();
            if !cancelled {
                warn(&self.publisher.warned, Transfer);
            }
        }
    }
}

impl Clip {
    pub(super) fn publish(
        mut self,
        client: &HttpClient,
        run: &str,
        index: usize,
        guard: &UploadGuard,
    ) -> Result<(), VideoUploadError> {
        self.index = index;
        self.upload(client, run, guard)
    }

    fn upload(
        mut self,
        client: &HttpClient,
        run: &str,
        guard: &UploadGuard,
    ) -> Result<(), VideoUploadError> {
        let path = format!("/api/v1/runs/{run}/flows/{}/video", self.index);
        let ack = |result: bytes::Bytes, sequence: Option<u64>| {
            let response: Value = serde_json::from_slice(&result).map_err(|_| Transfer)?;
            (response["ok"] == true && sequence.is_none_or(|next| response["nextSeq"] == next))
                .then_some(())
                .ok_or(Transfer)
        };
        ack(
            client
                .post_hub_until(
                    &format!("{path}/open"),
                    self.meta.to_string().into_bytes(),
                    StatusCode::CREATED,
                    Some(guard),
                )
                .map_err(|_| Transfer)?,
            Some(0),
        )?;
        let mut next = 0;
        let transfer = (|| {
            while self.bytes > 0 {
                if guard.stopped() {
                    return Err(Transfer);
                }
                let length = self.bytes.min(VIDEO_CHUNK);
                let mut bytes = vec![0; length as usize];
                self.file.read_exact(&mut bytes).map_err(|_| Transfer)?;
                ack(
                    client.post_video_chunk(
                        &format!("{path}/chunks/{next}"),
                        next,
                        bytes,
                        guard,
                    )?,
                    Some(next + 1),
                )?;
                next += 1;
                self.bytes -= length;
            }
            Ok(())
        })();
        // A 507 closes the clip on the hub. Do not replace that reason with "truncated".
        if transfer == Err(StorageFull) {
            return transfer;
        }
        let reason = if guard.stopped() {
            "cancelled"
        } else if transfer.is_err() {
            "truncated"
        } else if self.limited {
            "size-limit"
        } else {
            "done"
        };
        let end = json!({"lastSeq":next as i64 - 1,"reason":reason});
        ack(
            client
                .post_hub(
                    &format!("{path}/end"),
                    end.to_string().into_bytes(),
                    StatusCode::OK,
                )
                .map_err(|_| Transfer)?,
            None,
        )?;
        transfer
    }
}

pub(super) struct Capture {
    start: Instant,
    steps: Vec<u64>,
    gestures: Vec<Value>,
    file: File,
}

impl Capture {
    pub fn new(file: File) -> Self {
        Self {
            start: Instant::now(),
            steps: Vec::new(),
            gestures: Vec::new(),
            file,
        }
    }

    pub fn elapsed(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    pub fn step(&mut self) {
        if self.steps.len() < 1500 {
            self.steps.push(self.elapsed());
        }
    }

    pub fn gesture(&mut self, request: &Request, reply: &Reply, time: u64) {
        let Reply::Gesture {
            point,
            end,
            pinch_radii,
            ..
        } = reply
        else {
            return;
        };
        if self.gestures.len() >= 128
            || !matches!(
                request.tool.as_str(),
                "tap" | "double_tap" | "pinch" | "scroll" | "swipe"
            )
        {
            return;
        }
        let finish = end.unwrap_or(*point);
        if !point
            .iter()
            .chain(&finish)
            .all(|value| (0.0..=1.0).contains(value))
        {
            return;
        }
        let mut paths = vec![[point[0], point[1], finish[0], finish[1]]];
        let default_duration = match request.tool.as_str() {
            "pinch" => {
                let Some([start, finish]) = *pinch_radii else {
                    return;
                };
                if ![start, finish]
                    .iter()
                    .all(|radius| (0.0..=1.0).contains(radius))
                {
                    return;
                }
                paths = [-1.0, 1.0]
                    .map(|side| {
                        [
                            (point[0] + side * start).clamp(0.0, 1.0),
                            point[1],
                            (point[0] + side * finish).clamp(0.0, 1.0),
                            point[1],
                        ]
                    })
                    .to_vec();
                500
            }
            "double_tap" => 40,
            _ if end.is_some() => 300,
            _ => 0,
        };
        let duration = request
            .arguments
            .get("holdMs")
            .or_else(|| request.arguments.get("duration_ms"))
            .and_then(Value::as_u64)
            .unwrap_or(default_duration)
            .min(60_000);
        let mark = |at| json!({"startMs":at, "durationMs":duration,"paths":paths});
        self.gestures.push(mark(time));
        if request.tool == "double_tap" && self.gestures.len() < 128 {
            self.gestures.push(mark(time.saturating_add(120)));
        }
    }

    fn metadata(self) -> (File, Value) {
        let mut meta = json!({"formatVersion":1,"codec":"h264","flowStartMs":0,"stepStartsMs":self.steps,"gestures":self.gestures});
        while meta.to_string().len() > 16 * 1024 {
            let key = if meta["gestures"].as_array().unwrap().is_empty() {
                "stepStartsMs"
            } else {
                "gestures"
            };
            let list = meta[key].as_array_mut().unwrap();
            list.truncate(list.len() * 3 / 4);
        }
        (self.file, meta)
    }

    pub fn collect(
        self,
        publisher: &Publisher,
        index: usize,
        bytes: u64,
        limited: bool,
        mut fetch: impl FnMut(u64) -> Option<String>,
    ) -> Option<()> {
        let clip = self.stage(index, bytes, limited, |seq| {
            if publisher.guard.stopped() {
                return None;
            }
            fetch(seq)
        })?;
        if publisher.guard.stopped() {
            return None;
        }
        publisher
            .sender
            .try_send((clip, publisher.guard.clone()))
            .ok()
    }

    pub(super) fn stage(
        mut self,
        index: usize,
        bytes: u64,
        limited: bool,
        mut fetch: impl FnMut(u64) -> Option<String>,
    ) -> Option<Clip> {
        if !(8..=VIDEO_BYTES).contains(&bytes) {
            return None;
        }
        for seq in 0..bytes.div_ceil(VIDEO_CHUNK) {
            let data = decode_chunk(&fetch(seq)?, bytes, seq)?;
            self.file.write_all(&data).ok()?;
        }
        self.file.rewind().ok()?;
        let (file, meta) = self.metadata();
        Some(Clip {
            index,
            file,
            bytes,
            limited,
            meta,
        })
    }
}

impl Publisher {
    pub fn for_hold(&self, lost_hold: &CancellationToken) -> Self {
        let mut publisher = self.clone();
        publisher.guard.lost_hold = lost_hold.clone();
        publisher
    }

    pub fn no_keyframe(&self, index: usize, file: File) {
        if self.guard.stopped() {
            return;
        }
        let clip = Clip {
            index,
            file,
            bytes: 0,
            limited: false,
            meta: json!({"formatVersion":1,"notRecorded":"no-keyframe"}),
        };
        let _ = self.sender.try_send((clip, self.guard.clone()));
        self.failed();
    }

    pub fn failed(&self) {
        if !self.guard.stopped() {
            warn(&self.warned, Transfer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture() -> Capture {
        Capture::new(tempfile::tempfile().unwrap())
    }

    fn channel() -> (Publisher, mpsc::Receiver<(Clip, UploadGuard)>) {
        let (sender, receiver) = mpsc::sync_channel(1);
        (
            Publisher {
                sender,
                warned: Arc::default(),
                guard: UploadGuard::default(),
            },
            receiver,
        )
    }

    #[test]
    fn incomplete_invalid_and_oversized_movies_never_reach_the_uploader() {
        let (publisher, receiver) = channel();
        for size in [0, 7, VIDEO_BYTES + 1, u64::MAX] {
            assert!(
                capture()
                    .collect(&publisher, 0, size, false, |_| panic!())
                    .is_none()
            );
        }
        for data in [
            None,
            Some("?".repeat(12)),
            Some(STANDARD.encode(b"abcdftyp!")),
            Some(STANDARD.encode(b"abcdefgh")),
        ] {
            assert!(
                capture()
                    .collect(&publisher, 0, 8, false, |_| data.clone())
                    .is_none()
            );
        }
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn a_late_video_read_cannot_queue_a_clip_or_request_the_next_chunk() {
        for bytes in [8, VIDEO_CHUNK + 1] {
            let (publisher, receiver) = channel();
            let mut data = vec![0; bytes.min(VIDEO_CHUNK) as usize];
            data[4..8].copy_from_slice(b"ftyp");
            let queued = capture().collect(&publisher, 0, bytes, false, |seq| {
                assert_eq!(seq, 0);
                if bytes == 8 {
                    publisher.guard.run.cancel();
                } else {
                    publisher.guard.withheld.cancel();
                }
                Some(STANDARD.encode(&data))
            });
            assert!(queued.is_none());
            publisher.no_keyframe(1, tempfile::tempfile().unwrap());
            assert!(receiver.try_recv().is_err());
        }
    }

    #[test]
    fn multi_chunk_video_preserves_order_and_drops_overflow_instead_of_waiting() {
        let (publisher, receiver) = channel();
        let mut movie = vec![0; VIDEO_CHUNK as usize];
        movie[4..8].copy_from_slice(b"ftyp");
        movie.extend_from_slice(b"tail");
        let mut requested = Vec::new();
        capture()
            .collect(&publisher, 3, movie.len() as u64, true, |seq| {
                requested.push(seq);
                Some(STANDARD.encode(movie.chunks(VIDEO_CHUNK as usize).nth(seq as usize)?))
            })
            .unwrap();
        assert_eq!(requested, [0, 1]);
        assert!(
            capture()
                .collect(&publisher, 4, 8, false, |_| Some(
                    STANDARD.encode(&movie[..8])
                ))
                .is_none()
        );
        let (mut clip, _) = receiver.try_recv().unwrap();
        assert_eq!(clip.index, 3);
        assert!(clip.limited);
        let mut collected = Vec::new();
        clip.file.read_to_end(&mut collected).unwrap();
        assert_eq!(collected, movie);
        assert!(receiver.try_recv().is_err());
    }

    fn gesture(
        tool: &str,
        point: [f64; 2],
        end: Option<[f64; 2]>,
        radii: Option<[f64; 2]>,
    ) -> (Request, Reply) {
        let arguments = json!({"label":"private-value"})
            .as_object()
            .unwrap()
            .clone();
        (
            Request {
                tool: tool.into(),
                arguments,
            },
            Reply::Gesture {
                point,
                end,
                pinch_radii: radii,
                verified: None,
            },
        )
    }

    #[test]
    fn only_delivered_gestures_are_marked_with_bounded_coordinates_and_no_arguments() {
        let mut clip = capture();
        let point = [0.5, 0.25];
        let (mut tap, receipt) = gesture("tap", point, None, None);
        clip.gesture(
            &tap,
            &Reply::Failed {
                message: "private-value".into(),
            },
            0,
        );
        tap.arguments.insert("holdMs".into(), json!(800));
        clip.gesture(&tap, &receipt, 10);
        for (request, reply) in [
            gesture("swipe", point, Some([0.75, 0.5]), None),
            gesture("pinch", point, None, Some([0.125, 0.25])),
            gesture("double_tap", point, None, None),
            gesture("swipe", point, Some([-0.5, 0.5]), None),
            gesture("tap", [f64::NAN, 0.0], None, None),
            gesture("pinch", point, None, Some([0.1, 1.1])),
            gesture("type_text", point, None, None),
        ] {
            clip.gesture(&request, &reply, 900);
        }
        let (_, meta) = clip.metadata();
        assert!(!meta.to_string().contains("private-value"));
        let marks = meta["gestures"].as_array().unwrap();
        assert_eq!(marks.len(), 5);
        assert_eq!(marks[0]["durationMs"], 800);
        assert_eq!(marks[1]["paths"], json!([[0.5, 0.25, 0.75, 0.5]]));
        assert_eq!(marks[2]["durationMs"], 500);
        assert_eq!(
            marks[2]["paths"],
            json!([[0.375, 0.25, 0.25, 0.25], [0.625, 0.25, 0.75, 0.25]])
        );
        assert_eq!(marks[3]["startMs"], 900);
        assert_eq!(marks[4]["startMs"], 1020);
    }

    #[test]
    fn long_flows_keep_the_first_steps_within_the_open_request_limit() {
        let mut clip = capture();
        let (tap, receipt) = gesture("tap", [0.31917345678, 0.782349163], None, None);
        for number in 0..2000 {
            clip.step();
            clip.gesture(&tap, &receipt, number);
        }
        assert_eq!(clip.steps.len(), 1500);
        assert_eq!(clip.gestures.len(), 128);
        let (_, meta) = clip.metadata();
        assert!(meta.to_string().len() <= 16 * 1024);
        assert_eq!(meta["stepStartsMs"].as_array().unwrap().len(), 1500);
        assert_eq!(meta["gestures"][0]["startMs"], 0);
    }
}
