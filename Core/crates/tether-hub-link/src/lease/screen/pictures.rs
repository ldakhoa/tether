//! The pictures on their way to the client, from the thread that encodes them to the socket.
//! Never more than [`MAX_QUEUED`] bytes: what does not fit is dropped, and the stream goes on with
//! the next key picture. A JPEG stream keeps only the newest picture.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

use super::{Code, Codec, Format, MAX_PICTURE, MAX_QUEUED, PICTURE_HEADER, VERSION};

/// The least time between two requests for a key picture.
const KEYFRAME_PAUSE: Duration = Duration::from_secs(1);

pub struct Pictures {
    codec: Codec,
    queue: Mutex<Queue>,
    changed: Notify,
}

#[derive(Default)]
struct Queue {
    items: VecDeque<Item>,
    bytes: usize,
    /// Counts every picture, dropped ones too, so a client sees what is missing.
    sequence: u32,
    /// Pictures are dropped until a key picture comes.
    dropping: bool,
    /// A key picture is to be asked for, once [`KEYFRAME_PAUSE`] allows it.
    wants_keyframe: bool,
    asked: Option<Instant>,
    ended: Option<Code>,
}

enum Item {
    Format(Format),
    Orientation(String),
    Picture(Vec<u8>),
}

/// What the socket does next.
pub(super) enum Next {
    Format(Format),
    Orientation(String),
    Picture(Vec<u8>),
    /// Ask the device for a key picture.
    Keyframe,
    Ended(Code),
}

impl Pictures {
    pub fn new(codec: Codec) -> Self {
        Self {
            codec,
            queue: Mutex::default(),
            changed: Notify::new(),
        }
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The pictures from here on look like `format`.
    pub fn format(&self, format: Format) {
        let mut queue = self.queue();
        // The format includes orientation. Retire the old pictures together
        // with their descriptions, which otherwise collect outside the byte
        // budget when the screen changes size while a write is blocked.
        queue.items.clear();
        queue.bytes = 0;
        queue.dropping = self.codec == Codec::H264;
        queue.items.push_back(Item::Format(format));
        drop(queue);
        self.changed.notify_one();
    }

    /// The device was turned.
    pub fn orientation(&self, orientation: String) {
        let mut queue = self.queue();
        // One that still waits says nothing any more.
        queue
            .items
            .retain(|item| !matches!(item, Item::Orientation(_)));
        queue.items.push_back(Item::Orientation(orientation));
        drop(queue);
        self.changed.notify_one();
    }

    /// A picture taken at `micros`, on a clock that only runs forward.
    pub fn picture(&self, keyframe: bool, micros: u64, data: &[u8]) {
        let mut queue = self.queue();
        let sequence = queue.sequence;
        queue.sequence = sequence.wrapping_add(1);
        let size = PICTURE_HEADER + data.len();
        if self.codec == Codec::Jpeg {
            queue.drop_pictures();
        } else if queue.dropping && !keyframe {
            queue.ask();
            drop(queue);
            self.changed.notify_one();
            return;
        }
        if size > MAX_PICTURE || queue.bytes + size > MAX_QUEUED {
            queue.drop_pictures();
            if size > MAX_PICTURE || !keyframe {
                queue.dropping = true;
                queue.ask();
                drop(queue);
                self.changed.notify_one();
                return;
            }
        }
        queue.dropping = false;
        if keyframe {
            queue.wants_keyframe = false;
        }
        let mut bytes = Vec::with_capacity(size);
        let kind = match self.codec {
            Codec::H264 => 1,
            Codec::Jpeg => 2,
        };
        bytes.extend([VERSION, kind, u8::from(keyframe), 0]);
        bytes.extend(sequence.to_be_bytes());
        bytes.extend(micros.to_be_bytes());
        bytes.extend(data);
        queue.bytes += size;
        queue.items.push_back(Item::Picture(bytes));
        drop(queue);
        self.changed.notify_one();
    }

    /// The device sends no more. What still waits is not sent.
    pub fn end(&self, code: Code) {
        self.queue().ended.get_or_insert(code);
        self.changed.notify_one();
    }

    /// The bytes that wait, for an encoder that slows down.
    pub fn queued_bytes(&self) -> usize {
        self.queue().bytes
    }

    /// The client wants a key picture.
    pub(super) fn ask_keyframe(&self) {
        self.queue().ask();
        self.changed.notify_one();
    }

    /// Waits for one reader. A call that is dropped takes nothing.
    pub(super) async fn next(&self) -> Next {
        loop {
            let due = {
                let mut queue = self.queue();
                if let Some(next) = queue.take() {
                    return next;
                }
                queue.keyframe_due(Instant::now())
            };
            // On a screen that stands still nothing else would wake this for the key picture.
            match due {
                Some(due) => {
                    let _ = tokio::time::timeout_at(due, self.changed.notified()).await;
                }
                None => self.changed.notified().await,
            }
        }
    }
}

impl Queue {
    fn drop_pictures(&mut self) {
        self.items.retain(|item| !matches!(item, Item::Picture(_)));
        self.bytes = 0;
    }

    fn ask(&mut self) {
        self.wants_keyframe = true;
    }

    /// When the wanted key picture may be asked for: `now` when none was asked for yet.
    fn keyframe_due(&self, now: Instant) -> Option<Instant> {
        self.wants_keyframe
            .then(|| self.asked.map_or(now, |asked| asked + KEYFRAME_PAUSE))
    }

    fn take(&mut self) -> Option<Next> {
        if let Some(code) = self.ended {
            return Some(Next::Ended(code));
        }
        let now = Instant::now();
        // Opening the screen consumes the first format for the hello. Leave
        // any request for a key picture for the writer that follows it.
        if !matches!(self.items.front(), Some(Item::Format(_)))
            && self.keyframe_due(now).is_some_and(|due| due <= now)
        {
            self.wants_keyframe = false;
            self.asked = Some(now);
            return Some(Next::Keyframe);
        }
        Some(match self.items.pop_front()? {
            Item::Format(format) => Next::Format(format),
            Item::Orientation(orientation) => Next::Orientation(orientation),
            Item::Picture(bytes) => {
                self.bytes -= bytes.len();
                Next::Picture(bytes)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sequence(next: Next) -> u32 {
        match next {
            Next::Picture(bytes) => u32::from_be_bytes(bytes[4..8].try_into().unwrap()),
            _ => panic!("a picture was expected"),
        }
    }

    fn format(codec: Codec, width: u32) -> Format {
        Format {
            codec,
            width,
            height: 400,
            point_width: f64::from(width),
            point_height: 400.0,
            scale: 1.0,
            orientation: "portrait".into(),
        }
    }

    #[tokio::test]
    async fn a_stalled_reader_needs_only_the_format_of_the_remaining_pictures() {
        for codec in [Codec::H264, Codec::Jpeg] {
            let pictures = Pictures::new(codec);
            for width in 100..200 {
                pictures.format(format(codec, width));
                pictures.picture(true, 0, b"key");
                pictures.orientation("landscape_left".into());
            }
            assert_eq!(pictures.queue().items.len(), 3);
            assert_eq!(pictures.queued_bytes(), PICTURE_HEADER + 3);
            assert!(matches!(pictures.next().await, Next::Format(f) if f.width == 199));
            assert_eq!(sequence(pictures.next().await), 99);
            assert!(matches!(pictures.next().await, Next::Orientation(o) if o == "landscape_left"));
        }
    }

    #[tokio::test]
    async fn a_new_format_never_starts_with_a_delta_picture() {
        let pictures = Pictures::new(Codec::H264);
        pictures.format(format(Codec::H264, 200));
        pictures.picture(false, 1, b"delta");
        assert!(matches!(pictures.next().await, Next::Format(_)));
        assert!(matches!(pictures.next().await, Next::Keyframe));
        pictures.picture(true, 2, b"key");
        assert_eq!(sequence(pictures.next().await), 1);
    }

    #[tokio::test]
    async fn a_stalled_reader_at_the_exact_limit_resumes_only_at_a_key_picture() {
        let pictures = Pictures::new(Codec::H264);
        let data = vec![0; MAX_PICTURE - PICTURE_HEADER + 1];
        pictures.picture(true, 0, &data[..MAX_QUEUED - 2 * PICTURE_HEADER - 1]);
        pictures.picture(false, 1, b"x");
        assert_eq!(pictures.queued_bytes(), MAX_QUEUED);
        pictures.picture(false, 2, b"y");
        assert_eq!(pictures.queued_bytes(), 0);
        assert!(matches!(pictures.next().await, Next::Keyframe));
        pictures.picture(true, 3, &data);
        pictures.picture(false, 4, b"delta");
        assert_eq!(pictures.queued_bytes(), 0);
        pictures.picture(true, 5, &data[..data.len() - 1]);
        assert_eq!(pictures.queued_bytes(), MAX_PICTURE);
        assert_eq!(sequence(pictures.next().await), 5);
        assert_eq!(pictures.queued_bytes(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reader_that_stops_costs_bounded_memory_and_goes_on_with_a_key_picture() {
        let pictures = Pictures::new(Codec::H264);
        let part = vec![0; 1024 * 1024];
        pictures.picture(true, 1, &part);
        for micros in 2..100 {
            pictures.picture(false, micros, &part);
            assert!(pictures.queued_bytes() <= MAX_QUEUED);
        }
        // Everything that waited went with the picture that did not fit.
        assert!(matches!(pictures.next().await, Next::Keyframe));
        pictures.picture(false, 100, &part);
        assert_eq!(pictures.queued_bytes(), 0);
        pictures.picture(true, 101, b"key");
        let Next::Picture(bytes) = pictures.next().await else {
            panic!("the key picture comes next");
        };
        assert_eq!(bytes[..4], [VERSION, 1, 1, 0]);
        // The gap says how many are missing.
        assert_eq!(bytes[4..8], 100u32.to_be_bytes());
        assert_eq!(bytes[8..16], 101u64.to_be_bytes());
        assert_eq!(bytes[16..], *b"key");
    }

    #[tokio::test(start_paused = true)]
    async fn a_key_picture_wanted_too_soon_is_asked_for_later_and_not_forgotten() {
        let pictures = Pictures::new(Codec::H264);
        pictures.ask_keyframe();
        assert!(matches!(pictures.next().await, Next::Keyframe));
        let first = Instant::now();
        pictures.picture(true, 1, b"key");
        assert_eq!(sequence(pictures.next().await), 0);
        // The screen stands still from here on: only the wish itself can bring the next one.
        pictures.ask_keyframe();
        assert!(matches!(pictures.next().await, Next::Keyframe));
        assert!(first.elapsed() >= KEYFRAME_PAUSE);
        // One that came by itself meanwhile is as good.
        pictures.ask_keyframe();
        pictures.picture(true, 2, b"key");
        assert_eq!(sequence(pictures.next().await), 1);
        let waits = tokio::time::timeout(2 * KEYFRAME_PAUSE, pictures.next());
        assert!(waits.await.is_err());
    }

    #[tokio::test]
    async fn a_picture_that_is_too_large_is_never_kept() {
        let pictures = Pictures::new(Codec::H264);
        pictures.picture(true, 1, &vec![0; MAX_PICTURE]);
        assert_eq!(pictures.queued_bytes(), 0);
        assert!(matches!(pictures.next().await, Next::Keyframe));
    }

    #[tokio::test]
    async fn a_jpeg_stream_keeps_the_newest_picture_and_the_end_comes_first() {
        let pictures = Pictures::new(Codec::Jpeg);
        for micros in 0..5 {
            pictures.picture(true, micros, b"jpeg");
        }
        assert_eq!(sequence(pictures.next().await), 4);
        pictures.picture(true, 9, b"jpeg");
        pictures.end(Code::ScreenLost);
        assert!(matches!(
            pictures.next().await,
            Next::Ended(Code::ScreenLost)
        ));
    }
}
