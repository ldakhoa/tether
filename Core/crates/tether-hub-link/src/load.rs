//! How busy a machine is, for the hub: processor and memory use of the whole machine.
//!
//! A [`LoadSource`] reads the machine's counters as they stand; a [`LoadMeter`] turns two
//! readings into a [`LoadReport`]. [`SystemLoad`] is the real source on macOS and Linux (and reads
//! nothing elsewhere); tests give the connector a source of their own.
//!
//! **Processor use** is the share of processor time spent on anything but idling between two
//! readings, all cores together being 100%: user, system and low-priority (nice) time over all
//! time, from the kernel's tick counters (`HOST_CPU_LOAD_INFO`).
//!
//! **Memory use** says whether the Mac is short of memory. It counts what cannot be given back
//! without cost: memory apps hold (anonymous pages, less what apps marked purgeable), memory the
//! system has wired down, and the space the compressor takes. File cache and purgeable memory do
//! not count: the system drops them the moment something needs the room. This is the figure
//! Activity Monitor shows as Memory Used (App Memory, Wired Memory and Compressed), out of the
//! memory the Mac has (`hw.memsize`). Near 100% the Mac is compressing and swapping, and
//! everything on it slows down.
//!
//! **On Linux** both come from `/proc`. Processor use counts everything in the first line of
//! `/proc/stat` but idling and waiting for a disk; time a virtual machine's host took away counts
//! as used, because nobody here can have it. Memory use is what `/proc/meminfo` does not call
//! available (`MemTotal` less `MemAvailable`), so file cache does not count there either.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

use crate::protocol::{LOAD_INTERVAL, LoadReport};

/// How recent a reading must be for a Mac to act on it: a Mac with no reading this recent takes
/// new sessions as if it were idle, rather than refuse people because it cannot tell.
pub const LOAD_FRESH_FOR: Duration = Duration::from_secs(3 * LOAD_INTERVAL.as_secs());

/// The machine's counters at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counters {
    /// Processor ticks spent on anything but idling, all cores, since the Mac started.
    pub busy_ticks: u64,
    /// All processor ticks, all cores, since the Mac started.
    pub total_ticks: u64,
    /// Memory in use now, as the module documentation defines it.
    pub memory_used_bytes: u64,
    /// The memory the Mac has.
    pub memory_total_bytes: u64,
}

/// Reads the machine's counters. Called every few seconds from an async task: it must return at
/// once.
pub trait LoadSource: Send + Sync + 'static {
    /// The counters now, or None when they cannot be read here.
    fn counters(&self) -> Option<Counters>;
}

/// Turns readings of a [`LoadSource`] into reports: processor use is averaged between one
/// reading and the next.
pub struct LoadMeter {
    source: Arc<dyn LoadSource>,
    previous: Option<Counters>,
}

impl LoadMeter {
    /// A meter that takes its first reading now, so the first report covers the time from now.
    pub fn new(source: Arc<dyn LoadSource>) -> Self {
        let previous = source.counters();
        Self { source, previous }
    }

    /// The load since the last reading, or None when the counters cannot be read or no time has
    /// passed between the readings. macOS repeats its last answer to an ordinary process that
    /// asks for its statistics more than a few times a second; such a reading counts no time
    /// and reports nothing.
    pub fn read(&mut self, starting_device: bool) -> Option<LoadReport> {
        let now = self.source.counters()?;
        let previous = self.previous.replace(now)?;
        let total = now.total_ticks.checked_sub(previous.total_ticks)?;
        let busy = now
            .busy_ticks
            .saturating_sub(previous.busy_ticks)
            .min(total);
        if total == 0 || now.memory_total_bytes == 0 {
            return None;
        }
        let memory_used = now.memory_used_bytes.min(now.memory_total_bytes);
        Some(LoadReport {
            cpu_percent: busy as f64 * 100.0 / total as f64,
            memory_percent: memory_used as f64 * 100.0 / now.memory_total_bytes as f64,
            memory_total_bytes: now.memory_total_bytes,
            starting_device,
        })
    }
}

/// One reading of a [`LoadWatch`]: the load over the interval before `at`. `starting_device` is
/// always false here; whoever reports it says whether a device was starting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub report: LoadReport,
    pub at: Instant,
}

/// Readings of one [`LoadSource`], taken every interval by a task of its own and shared by
/// everything on the Mac that needs them: the link reports them to the hub, and the Mac's device
/// sessions decide with the same readings whether it takes a new session. The task stops when
/// the watch is dropped.
pub struct LoadWatch {
    latest: watch::Receiver<Option<Reading>>,
    task: tokio::task::AbortHandle,
}

impl LoadWatch {
    /// Starts reading `source` every `interval`, on the current Tokio runtime. The first reading
    /// comes one interval from now.
    pub fn start(source: Arc<dyn LoadSource>, interval: Duration) -> Arc<Self> {
        let (sender, latest) = watch::channel(None);
        let interval = interval.max(Duration::from_millis(10));
        let task = tokio::spawn(async move {
            let mut meter = LoadMeter::new(source);
            let mut ticker = tokio::time::interval(interval);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticker.reset();
            loop {
                ticker.tick().await;
                if let Some(report) = meter.read(false) {
                    sender.send_replace(Some(Reading {
                        report,
                        at: Instant::now(),
                    }));
                }
            }
        });
        Arc::new(Self {
            latest,
            task: task.abort_handle(),
        })
    }

    /// The latest reading, when it is no older than `max_age`.
    pub fn latest(&self, max_age: Duration) -> Option<Reading> {
        (*self.latest.borrow()).filter(|reading| reading.at.elapsed() <= max_age)
    }
}

impl Drop for LoadWatch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl std::fmt::Debug for LoadWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadWatch")
            .field("latest", &*self.latest.borrow())
            .finish()
    }
}

/// The machine this process runs on. On macOS and Linux it reads the kernel's counters; elsewhere
/// it reads nothing, and the link then sends no load.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemLoad;

impl SystemLoad {
    pub fn shared() -> Arc<dyn LoadSource> {
        Arc::new(Self)
    }
}

#[cfg(target_os = "macos")]
impl LoadSource for SystemLoad {
    fn counters(&self) -> Option<Counters> {
        macos::counters()
    }
}

#[cfg(target_os = "linux")]
impl LoadSource for SystemLoad {
    fn counters(&self) -> Option<Counters> {
        // Files the kernel makes on the spot: reading them never waits for a disk.
        let (busy_ticks, total_ticks) =
            linux_processor(&std::fs::read_to_string("/proc/stat").ok()?)?;
        let (memory_used_bytes, memory_total_bytes) =
            linux_memory(&std::fs::read_to_string("/proc/meminfo").ok()?)?;
        Some(Counters {
            busy_ticks,
            total_ticks,
            memory_used_bytes,
            memory_total_bytes,
        })
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
impl LoadSource for SystemLoad {
    fn counters(&self) -> Option<Counters> {
        None
    }
}

/// Busy and total ticks of all processors, from the text of `/proc/stat`.
#[cfg(any(target_os = "linux", test))]
fn linux_processor(stat: &str) -> Option<(u64, u64)> {
    let ticks = stat
        .lines()
        .find_map(|line| line.strip_prefix("cpu "))?
        .split_whitespace()
        // user, nice, system, idle, iowait, irq, softirq, steal. What follows, the time of
        // guests, is part of the user time already.
        .take(8)
        .map(|field| field.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    let idle = ticks
        .get(3)?
        .saturating_add(ticks.get(4).copied().unwrap_or(0));
    let total = ticks
        .iter()
        .fold(0u64, |sum, tick| sum.saturating_add(*tick));
    Some((total.saturating_sub(idle), total))
}

/// Used and total memory in bytes, from the text of a Linux machine's `/proc/meminfo`.
pub fn linux_memory(meminfo: &str) -> Option<(u64, u64)> {
    let kilobytes = |label: &str| {
        meminfo
            .lines()
            .find_map(|line| line.strip_prefix(label)?.strip_prefix(':'))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
    };
    let total = kilobytes("MemTotal").filter(|total| *total > 0)?;
    let used = total.saturating_sub(kilobytes("MemAvailable")?);
    Some((used.saturating_mul(1024), total.saturating_mul(1024)))
}

/// All the memory this machine has, in bytes; `None` where it cannot be read.
pub fn physical_memory() -> Option<u64> {
    #[cfg(target_os = "macos")]
    return macos::total_memory();
    #[cfg(target_os = "linux")]
    return linux_memory(&std::fs::read_to_string("/proc/meminfo").ok()?).map(|(_, total)| total);
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    None
}

#[cfg(target_os = "macos")]
mod macos {
    use std::sync::OnceLock;

    use super::Counters;

    // Declared here: the libc crate deprecates its own declarations of the Mach calls in favour
    // of another crate, for this one function.
    unsafe extern "C" {
        fn mach_host_self() -> libc::mach_port_t;
    }

    /// The host port, asked for once: every call of `mach_host_self` adds a reference to it.
    fn host() -> libc::mach_port_t {
        static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();
        // SAFETY: takes no arguments and returns this task's send right to the host port.
        *HOST.get_or_init(|| unsafe { mach_host_self() })
    }

    pub fn counters() -> Option<Counters> {
        let (busy_ticks, total_ticks) = processor_ticks()?;
        let (memory_used_bytes, memory_total_bytes) = memory()?;
        Some(Counters {
            busy_ticks,
            total_ticks,
            memory_used_bytes,
            memory_total_bytes,
        })
    }

    fn processor_ticks() -> Option<(u64, u64)> {
        let mut info = libc::host_cpu_load_info {
            cpu_ticks: [0; libc::CPU_STATE_MAX as usize],
        };
        let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
        // SAFETY: `info` is a `host_cpu_load_info` and `count` its size in integers, as the
        // flavor asks; the kernel writes no more than `count` integers.
        let result = unsafe {
            libc::host_statistics(
                host(),
                libc::HOST_CPU_LOAD_INFO,
                (&raw mut info).cast(),
                &mut count,
            )
        };
        if result != libc::KERN_SUCCESS {
            return None;
        }
        let tick = |state: libc::c_int| u64::from(info.cpu_ticks[state as usize]);
        let busy =
            tick(libc::CPU_STATE_USER) + tick(libc::CPU_STATE_SYSTEM) + tick(libc::CPU_STATE_NICE);
        Some((busy, busy + tick(libc::CPU_STATE_IDLE)))
    }

    fn memory() -> Option<(u64, u64)> {
        // SAFETY: an all-zero `vm_statistics64` is a valid value of the plain C struct.
        let mut info: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: `info` is a `vm_statistics64` and `count` its size in integers; the kernel
        // writes no more than `count` integers and says how many it wrote.
        let result = unsafe {
            libc::host_statistics64(
                host(),
                libc::HOST_VM_INFO64,
                (&raw mut info).cast(),
                &mut count,
            )
        };
        if result != libc::KERN_SUCCESS {
            return None;
        }
        // SAFETY: a constant the system sets before any code runs.
        let page = unsafe { libc::vm_page_size } as u64;
        let app =
            u64::from(info.internal_page_count).saturating_sub(u64::from(info.purgeable_count));
        let used =
            (app + u64::from(info.wire_count) + u64::from(info.compressor_page_count)) * page;
        Some((used, total_memory()?))
    }

    pub fn total_memory() -> Option<u64> {
        let mut total: u64 = 0;
        let mut size = std::mem::size_of::<u64>();
        // SAFETY: `hw.memsize` is a 64-bit integer; `total` has room for one and `size` says so.
        let result = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                (&raw mut total).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        (result == 0 && total > 0).then_some(total)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Counters a test sets.
    struct Scripted(Mutex<Vec<Counters>>);

    impl LoadSource for Scripted {
        fn counters(&self) -> Option<Counters> {
            let mut readings = self.0.lock().unwrap();
            (!readings.is_empty()).then(|| readings.remove(0))
        }
    }

    fn counters(busy: u64, total: u64, used: u64) -> Counters {
        Counters {
            busy_ticks: busy,
            total_ticks: total,
            memory_used_bytes: used,
            memory_total_bytes: 1000,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_watch_keeps_the_latest_reading_while_it_is_recent() {
        let source = Scripted(Mutex::new(vec![
            counters(0, 1000, 500),
            counters(500, 2000, 700),
        ]));
        let watch = LoadWatch::start(Arc::new(source), Duration::from_secs(5));
        assert_eq!(watch.latest(LOAD_FRESH_FOR), None);
        tokio::time::sleep(Duration::from_millis(5100)).await;
        let reading = watch
            .latest(LOAD_FRESH_FOR)
            .expect("a reading after one interval");
        assert_eq!(reading.report.cpu_percent, 50.0);
        assert_eq!(reading.report.memory_percent, 70.0);
        // The source has nothing more: the reading grows old and stops counting.
        tokio::time::sleep(LOAD_FRESH_FOR).await;
        assert_eq!(watch.latest(LOAD_FRESH_FOR), None);
        assert!(watch.latest(Duration::from_secs(60)).is_some());
    }

    #[test]
    fn averages_processor_use_between_readings() {
        let source = Scripted(Mutex::new(vec![
            counters(100, 1000, 500),
            counters(400, 2000, 600),
            counters(400, 3000, 900),
        ]));
        let mut meter = LoadMeter::new(Arc::new(source));
        let first = meter.read(false).unwrap();
        assert_eq!(first.cpu_percent, 30.0);
        assert_eq!(first.memory_percent, 60.0);
        assert_eq!(first.memory_total_bytes, 1000);
        assert!(!first.starting_device);
        let second = meter.read(true).unwrap();
        assert_eq!((second.cpu_percent, second.memory_percent), (0.0, 90.0));
        assert!(second.starting_device);
        // Nothing more to read.
        assert_eq!(meter.read(false), None);
    }

    #[test]
    fn reports_nothing_without_time_or_counters_that_make_sense() {
        let source = Scripted(Mutex::new(vec![
            counters(100, 1000, 500),
            // No time passed.
            counters(100, 1000, 500),
            // The counters went back (the source restarted): skipped, then measured from there.
            counters(50, 500, 500),
            counters(150, 600, 2000),
        ]));
        let mut meter = LoadMeter::new(Arc::new(source));
        assert_eq!(meter.read(false), None);
        assert_eq!(meter.read(false), None);
        let report = meter.read(false).unwrap();
        assert_eq!(report.cpu_percent, 100.0);
        // More in use than the Mac has is read as all of it.
        assert_eq!(report.memory_percent, 100.0);
    }

    #[test]
    fn a_meter_without_counters_reports_nothing() {
        struct Nothing;
        impl LoadSource for Nothing {
            fn counters(&self) -> Option<Counters> {
                None
            }
        }
        assert_eq!(LoadMeter::new(Arc::new(Nothing)).read(false), None);
    }

    #[test]
    fn reads_what_a_linux_machine_says_about_itself() {
        let stat = "cpu  100 20 30 700 50 4 6 10 90 5\ncpu0 1 1 1 1 1 1 1 1 0 0\nbtime 1\n";
        // Idling and waiting for a disk are not work; guests are in the user time already.
        assert_eq!(linux_processor(stat), Some((170, 920)));
        assert_eq!(linux_processor("cpu  1 2 x 4\n"), None);
        assert_eq!(linux_processor("intr 5\n"), None);
        let memory = "MemTotal:        8000 kB\nMemFree:  100 kB\nMemAvailable:    6000 kB\n";
        assert_eq!(linux_memory(memory), Some((2000 * 1024, 8000 * 1024)));
        assert_eq!(linux_memory("MemTotal: 8000 kB\n"), None);
    }

    /// Reads this machine once, only to check the numbers are in range.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn reads_this_machine() {
        let counters = SystemLoad.counters().expect("the counters of this machine");
        assert!(counters.total_ticks > 0 && counters.busy_ticks <= counters.total_ticks);
        assert!(counters.memory_total_bytes >= 1 << 30, "{counters:?}");
        assert!(counters.memory_used_bytes > 0);
        assert!(
            counters.memory_used_bytes <= counters.memory_total_bytes,
            "{counters:?}"
        );
        // The kernel answers an ordinary process's statistics calls a few times a second and
        // repeats its last answer to the rest, so the readings are a second apart, as the link's
        // are (every five seconds).
        let second = std::time::Duration::from_millis(1100);
        std::thread::sleep(second);
        let mut meter = LoadMeter::new(SystemLoad::shared());
        std::thread::sleep(second);
        let report = meter.read(false).expect("a report");
        assert!((0.0..=100.0).contains(&report.cpu_percent), "{report:?}");
        assert!(
            report.memory_percent > 0.0 && report.memory_percent <= 100.0,
            "{report:?}"
        );
    }
}
