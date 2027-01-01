//! Reads a running simulator's pictures out of shared memory, as x86sim's documentation describes
//! its frame ring (`docs/protocols/SIMFB.md`): a file with a header, and a few slots that the
//! simulator fills in turn. A reader copies the newest slot and then checks that it was not
//! written meanwhile.
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tether_core::model::{DeviceError, DeviceResult};

use crate::failure;

const MAGIC: u32 = u32::from_le_bytes(*b"SFBR");
/// Where the slots begin.
const HEADER: usize = 4096;
/// The header has room for this many slot records.
const MAX_SLOTS: u32 = 4;
const MAX_FILE: u64 = 1 << 30;

// Places in the header.
const SEQUENCE: usize = 32;
const LATEST: usize = 40;
const WANTED_UNTIL: usize = 48;
const HELD_BACK: usize = 56;
const SLOTS: usize = 64;
const SLOT: usize = 32;

/// How long one reading keeps the simulator copying every picture out.
const WANTED: Duration = Duration::from_secs(3);
/// How long the simulator may take to hand out a picture it held back while nobody read.
const HELD_BACK_LIMIT: Duration = Duration::from_millis(250);
/// How often a waiting reader looks whether the simulator started again with a new file.
const LOOK: Duration = Duration::from_millis(250);
/// How long a simulator may be without a picture before its reader gives up.
const NO_PICTURE: Duration = Duration::from_secs(10);

/// One picture of the display, in the panel's own orientation.
pub struct Frame {
    /// Grows with every picture, also over a restart of the simulator. Never 0.
    pub sequence: u64,
    /// How long ago it was shown.
    pub age: Duration,
    pub width: u32,
    pub height: u32,
    /// Bytes from one row to the next.
    pub stride: u32,
    /// Blue, green, red and one unused byte for each pixel.
    pub rows: Vec<u8>,
}

/// The pictures of one simulator.
pub struct Ring {
    path: PathBuf,
    mapped: Mutex<(u16, Option<Arc<Mapped>>)>,
}

impl Ring {
    /// The ring of the phone in `folder`, if it says where that is.
    pub fn of(folder: &Path) -> Option<Self> {
        let settings = std::fs::read_to_string(folder.join("sim.env")).ok()?;
        let path = settings
            .lines()
            .find_map(|line| line.strip_prefix("SIMFB_RING="))?
            .trim();
        // The simulator writes the path as it sees it, with this computer's files in a volume.
        let path = path.strip_prefix("/Volumes/SystemRoot").unwrap_or(path);
        path.starts_with('/').then(|| Self {
            path: path.into(),
            mapped: Mutex::default(),
        })
    }

    /// The newest picture, as soon as there is a newer one than `after`. 0 asks for the one that
    /// shows now.
    pub async fn next(self: &Arc<Self>, after: u64) -> DeviceResult<Frame> {
        /// Ends the wait when nobody waits for the picture any more.
        struct Given(Arc<AtomicBool>);
        impl Drop for Given {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let given_up = Given(Arc::default());
        let (ring, stop) = (self.clone(), given_up.0.clone());
        tokio::task::spawn_blocking(move || ring.wait(after, &stop))
            .await
            .map_err(|_| failure("Could not read the simulator's screen."))?
    }

    fn wait(&self, after: u64, stop: &AtomicBool) -> DeviceResult<Frame> {
        let started = Instant::now();
        let mut seen_any = false;
        while !stop.load(Ordering::Relaxed) {
            if let Some((generation, mapped)) = self.open() {
                let mark = u64::from(generation) << 48;
                // Of another run of the simulator, every picture is new.
                let after = if after & !0xffff_ffff_ffff == mark {
                    after & 0xffff_ffff_ffff
                } else {
                    0
                };
                if let Some(mut frame) = mapped.newer(after) {
                    frame.sequence |= mark;
                    return Ok(frame);
                }
                seen_any |= mapped.sequence() > 0;
                mapped.sleep(LOOK);
            } else {
                std::thread::sleep(LOOK);
            }
            if !seen_any && started.elapsed() > NO_PICTURE {
                return Err(failure("The simulator shows no picture."));
            }
        }
        Err(DeviceError::Cancelled)
    }

    /// The file the simulator writes now; a restarted simulator makes a new one.
    fn open(&self) -> Option<(u16, Arc<Mapped>)> {
        let mut state = self
            .mapped
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = self.path.metadata().ok();
        let current = state.1.as_ref().filter(|mapped| {
            now.as_ref()
                .is_some_and(|now| (now.dev(), now.ino()) == mapped.file)
        });
        if current.is_none() {
            state.1 = None;
            state.1 = Some(Arc::new(Mapped::new(&self.path)?));
            state.0 = state.0.wrapping_add(1).max(1);
        }
        state.1.clone().map(|mapped| (state.0, mapped))
    }
}

/// The ring's file in this process's memory.
struct Mapped {
    start: *mut u8,
    length: usize,
    file: (u64, u64),
    slots: u32,
    slot_bytes: usize,
    /// The simulator wakes readers; an older one has to be polled.
    wakes: bool,
}

// SAFETY: the mapping stays until the value is dropped. What another process may change meanwhile
// is read as atomics, and the pixels are used only after `newer` checked that they are whole.
unsafe impl Send for Mapped {}
// SAFETY: as above; no method hands out a reference into the mapping but to an atomic.
unsafe impl Sync for Mapped {}

impl Mapped {
    fn new(path: &Path) -> Option<Self> {
        // Readers say in the file that they want pictures, so it is opened for writing too.
        let file: File = OpenOptions::new().read(true).write(true).open(path).ok()?;
        let about = file.metadata().ok()?;
        if !about.is_file() || about.len() > MAX_FILE || about.len() < HEADER as u64 {
            return None;
        }
        let length = about.len() as usize;
        // SAFETY: a new shared mapping of an open file, at an address the system chooses.
        let start = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                length,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if start == libc::MAP_FAILED {
            return None;
        }
        let mut mapped = Self {
            start: start.cast(),
            length,
            file: (about.dev(), about.ino()),
            slots: 0,
            slot_bytes: 0,
            wakes: false,
        };
        let field = |at| mapped.word(at).load(Ordering::Acquire);
        let (magic, version, slots) = (field(0), field(4), field(8));
        let slot_bytes = field(12) as usize;
        let needed = slot_bytes
            .checked_mul(slots as usize)?
            .checked_add(HEADER)?;
        if magic != MAGIC || !(1..=MAX_SLOTS).contains(&slots) || needed > length {
            return None;
        }
        mapped.slots = slots;
        mapped.slot_bytes = slot_bytes;
        mapped.wakes = version >= 2;
        Some(mapped)
    }

    /// A 32-bit field of the header.
    fn word(&self, at: usize) -> &AtomicU32 {
        assert!(at + 4 <= HEADER && at.is_multiple_of(4));
        // SAFETY: inside the mapping, which is at least a header long, and aligned, as a mapping
        // starts on a page. Other processes write these fields as whole words.
        unsafe { AtomicU32::from_ptr(self.start.add(at).cast()) }
    }

    /// A 64-bit field of the header.
    fn long(&self, at: usize) -> &AtomicU64 {
        assert!(at + 8 <= HEADER && at.is_multiple_of(8));
        // SAFETY: as in `word`.
        unsafe { AtomicU64::from_ptr(self.start.add(at).cast()) }
    }

    fn sequence(&self) -> u64 {
        self.long(SEQUENCE).load(Ordering::Acquire)
    }

    /// The newest picture when it is newer than `after`.
    fn newer(&self, after: u64) -> Option<Frame> {
        let now = since_epoch();
        let until = now + WANTED;
        self.long(WANTED_UNTIL)
            .store(until.as_nanos() as u64, Ordering::Release);
        if self.long(HELD_BACK).load(Ordering::Acquire) != 0 {
            self.sleep(HELD_BACK_LIMIT);
        }
        // The simulator writes the other slots first, so a second try is rare.
        for _ in 0..8 {
            if self.sequence() <= after {
                return None;
            }
            if let Some(frame) = self.copy() {
                return (frame.sequence > after).then_some(frame);
            }
        }
        None
    }

    fn copy(&self) -> Option<Frame> {
        let slot = self.word(LATEST).load(Ordering::Acquire);
        if slot >= self.slots {
            return None;
        }
        let record = SLOTS + SLOT * slot as usize;
        let sequence = self.long(record).load(Ordering::Acquire);
        let shown = Duration::from_nanos(self.long(record + 8).load(Ordering::Relaxed));
        let side = |at| self.word(record + at).load(Ordering::Relaxed);
        let (width, height, stride) = (side(16), side(20), side(24));
        let bytes = (stride as usize).checked_mul(height as usize)?;
        if sequence == 0
            || width == 0
            || height == 0
            || (stride as usize) < width as usize * 4
            || bytes > self.slot_bytes
        {
            return None;
        }
        let from = HEADER + slot as usize * self.slot_bytes;
        debug_assert!(from + bytes <= self.length);
        let mut rows = Vec::<u8>::with_capacity(bytes);
        // SAFETY: the slot lies inside the mapping, as `new` checked, and the vector has room for
        // it. The simulator may write it meanwhile; the check below then throws the copy away.
        unsafe {
            std::ptr::copy_nonoverlapping(self.start.add(from), rows.as_mut_ptr(), bytes);
            rows.set_len(bytes);
        }
        fence(Ordering::Acquire);
        (self.long(record).load(Ordering::Relaxed) == sequence).then(|| Frame {
            sequence,
            age: since_epoch().saturating_sub(shown),
            width,
            height,
            stride,
            rows,
        })
    }

    /// Waits for the next picture, at most `limit`.
    fn sleep(&self, limit: Duration) {
        let seen = self.sequence();
        if !self.wakes {
            let until = Instant::now() + limit;
            while self.sequence() == seen && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(4));
            }
            return;
        }
        woken(self.word(SEQUENCE), seen as u32, limit);
    }
}

/// Sleeps while `word` is `seen` until the simulator wakes its readers, at most `limit`. It may
/// return early, which only means another look.
#[cfg(target_os = "linux")]
fn woken(word: &AtomicU32, seen: u32, limit: Duration) {
    let wait = libc::timespec {
        tv_sec: limit.as_secs() as _,
        tv_nsec: limit.subsec_nanos() as _,
    };
    // SAFETY: the word and the time outlive the call.
    unsafe {
        libc::syscall(
            libc::SYS_futex,
            word.as_ptr(),
            libc::FUTEX_WAIT,
            seen,
            &raw const wait,
        );
    }
}

/// No x86sim runs here. Fleet, which shares this crate, is built for the Mac too.
#[cfg(not(target_os = "linux"))]
fn woken(_: &AtomicU32, _: u32, limit: Duration) {
    std::thread::sleep(limit.min(Duration::from_millis(4)));
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: the mapping `new` made, which nothing uses any more.
        unsafe { libc::munmap(self.start.cast(), self.length) };
    }
}

fn since_epoch() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::FileExt;

    const SIZE: (u32, u32) = (4, 2);
    const SLOT_BYTES: u32 = 64;

    /// A phone's folder with a ring of three slots, and what the simulator does to it.
    struct Simulator {
        folder: tempfile::TempDir,
    }

    impl Simulator {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("screen.ring");
            std::fs::write(
                folder.path().join("sim.env"),
                format!("A=1\nSIMFB_RING=/Volumes/SystemRoot{}\n", path.display()),
            )
            .unwrap();
            let simulator = Self { folder };
            simulator.start();
            simulator
        }

        fn start(&self) {
            let fresh = self.folder.path().join("new.ring");
            let file = File::create(&fresh).unwrap();
            file.set_len(HEADER as u64 + u64::from(SLOT_BYTES) * 3)
                .unwrap();
            let header = [MAGIC, 2, 3, SLOT_BYTES, SIZE.0, SIZE.1, SIZE.0 * 4, 0];
            file.write_all_at(&header.map(u32::to_le_bytes).concat(), 0)
                .unwrap();
            std::fs::rename(fresh, self.folder.path().join("screen.ring")).unwrap();
        }

        fn show(&self, sequence: u64, shade: u8) {
            let file = OpenOptions::new()
                .write(true)
                .open(self.folder.path().join("screen.ring"))
                .unwrap();
            let slot = sequence % 3;
            let record = SLOTS as u64 + slot * SLOT as u64;
            let rows = [shade; (SIZE.0 * SIZE.1 * 4) as usize];
            file.write_all_at(&rows, HEADER as u64 + slot * u64::from(SLOT_BYTES))
                .unwrap();
            let now = since_epoch().as_nanos() as u64;
            file.write_all_at(&now.to_le_bytes(), record + 8).unwrap();
            let sides = [SIZE.0, SIZE.1, SIZE.0 * 4, 0]
                .map(u32::to_le_bytes)
                .concat();
            file.write_all_at(&sides, record + 16).unwrap();
            file.write_all_at(&sequence.to_le_bytes(), record).unwrap();
            file.write_all_at(&(slot as u32).to_le_bytes(), LATEST as u64)
                .unwrap();
            file.write_all_at(&sequence.to_le_bytes(), SEQUENCE as u64)
                .unwrap();
        }

        fn ring(&self) -> Arc<Ring> {
            Arc::new(Ring::of(self.folder.path()).unwrap())
        }
    }

    #[tokio::test]
    async fn hands_out_the_newest_picture_and_waits_for_the_next() {
        let simulator = Simulator::new();
        simulator.show(1, 10);
        simulator.show(2, 20);
        let ring = simulator.ring();
        let first = ring.next(0).await.unwrap();
        assert_eq!((first.width, first.height, first.stride), (4, 2, 16));
        assert_eq!(first.rows, [20; 32]);
        assert!(first.age < Duration::from_secs(5));

        let waiting = tokio::spawn({
            let (ring, after) = (ring.clone(), first.sequence);
            async move { ring.next(after).await }
        });
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!waiting.is_finished());
        simulator.show(3, 30);
        let second = waiting.await.unwrap().unwrap();
        assert!(second.sequence > first.sequence);
        assert_eq!(second.rows[0], 30);
    }

    #[tokio::test]
    async fn goes_on_when_the_simulator_starts_again() {
        let simulator = Simulator::new();
        simulator.show(40, 1);
        let ring = simulator.ring();
        let before = ring.next(0).await.unwrap();
        simulator.start();
        simulator.show(1, 2);
        let after = ring.next(before.sequence).await.unwrap();
        assert_eq!(after.rows[0], 2);
        assert!(after.sequence > before.sequence);
    }

    #[test]
    fn asks_the_simulator_for_every_picture_while_it_reads() {
        let simulator = Simulator::new();
        simulator.show(1, 1);
        let (_, mapped) = simulator.ring().open().unwrap();
        mapped.newer(0).unwrap();
        let until = Duration::from_nanos(mapped.long(WANTED_UNTIL).load(Ordering::Relaxed));
        assert!(until > since_epoch() + Duration::from_secs(1));
    }

    #[test]
    fn refuses_a_file_that_is_no_ring_or_says_it_is_larger_than_it_is() {
        let simulator = Simulator::new();
        let path = simulator.folder.path().join("screen.ring");
        for (at, value) in [(0, 1u32), (8, 0), (8, 9), (12, 1 << 30)] {
            simulator.start();
            let file = OpenOptions::new().write(true).open(&path).unwrap();
            file.write_all_at(&value.to_le_bytes(), at).unwrap();
            assert!(simulator.ring().open().is_none(), "{at}");
        }
        std::fs::write(&path, b"SFBR").unwrap();
        assert!(simulator.ring().open().is_none());
    }

    #[test]
    fn leaves_out_a_picture_that_does_not_fit_its_slot() {
        let simulator = Simulator::new();
        simulator.show(1, 1);
        let (_, mapped) = simulator.ring().open().unwrap();
        let record = SLOTS + SLOT;
        mapped.word(record + 20).store(100, Ordering::Relaxed);
        assert!(mapped.newer(0).is_none());
    }
}
