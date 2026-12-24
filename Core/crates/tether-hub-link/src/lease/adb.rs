//! adb of a held emulator: its services, one stream of the channel each.
//!
//! The client's own `adb` talks to an endpoint of the client library, which speaks the protocol
//! of an adb server and knows one device. What the tools then ask of the device arrives here as
//! [`Head::Adb`] with the name adb gives the service (`shell,v2,raw:ls`, `sync:`), and the raw
//! bytes of the service follow the answer.
//!
//! Only the services [`Service::parse`] knows reach the device. The list keeps the client inside
//! it: a service that would open an address of the Mac for the device (`reverse:`), one of
//! another host for the client (`tcp:<port>:<host>`), or restart or reconfigure the daemon the
//! hold depends on (`reboot:`, `tcpip:`, `usb:`, `root:`) does not pass, and neither does
//! anything unknown. A `tcp:` port goes the way of the hold's port rules, with their checks and
//! only where the hold has ports.
//!
//! It is not a fence inside the device. A shell can change settings, accounts and apps, leave
//! processes running, become root on an image that allows it, and reach whatever an app on the
//! device reaches. Nothing undoes that afterwards, so Tether offers adb only on a device made for
//! one hold and deleted after it (the hub's `lease_allowed` and the Mac both check).
//!
//! adb has no half close: a client that ends its side ends the service, once what it sent is
//! delivered ([`relay`]).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::Semaphore;
use tokio::time::Instant;

use super::activity::Activity;
use super::port_list::PortList;
use super::ports::{Ports, answered};
use super::scope::Io;
use super::server::DEVICE_BUSY;
use super::{
    AdbAbout, Answer, Code, Head, MAX_ADB_SERVICE, MAX_ADB_SERVICES, NO_PORTS, OPERATION_LIMIT, mux,
};

/// The way to the adb daemon of one held device, for one hold.
#[async_trait::async_trait]
pub trait AdbDevice: Send + Sync + 'static {
    /// What the daemon says about its device when a connection opens.
    async fn about(&self) -> Result<AdbAbout, Code>;

    /// Whether `service`, one that [`Service::parse`] let through, may open now. A refusal
    /// reaches nothing on the device.
    async fn admit(&self, _service: &str) -> Result<(), Code> {
        Ok(())
    }

    /// Open `service`, which [`Self::admit`] let through.
    async fn open(&self, service: &str) -> Result<Box<dyn Io>, Code>;

    /// End every service. None opens afterwards.
    async fn close(&self);
}

/// The features of a daemon an adb client may use here. A daemon's list names more, which change
/// how the client talks to its server or need a service that does not pass.
const FEATURES: [&str; 12] = [
    "shell_v2",
    "cmd",
    "stat_v2",
    "ls_v2",
    "fixed_push_mkdir",
    "fixed_push_symlink_timestamp",
    "abb",
    "abb_exec",
    "sendrecv_v2",
    "sendrecv_v2_brotli",
    "sendrecv_v2_lz4",
    "sendrecv_v2_zstd",
];

/// The longest product, model or device name kept.
const MAX_NAME: usize = 64;

impl AdbAbout {
    /// What a daemon's greeting says: `device::ro.product.name=…;ro.product.model=…;features=…`.
    pub fn from_banner(banner: &[u8]) -> Self {
        let text = String::from_utf8_lossy(banner);
        let properties = text.trim_end_matches('\0').splitn(3, ':').nth(2);
        let mut about = Self::default();
        for (key, value) in properties
            .unwrap_or_default()
            .split(';')
            .filter_map(|property| property.split_once('='))
        {
            match key {
                "ro.product.name" => about.product = value.into(),
                "ro.product.model" => about.model = value.into(),
                "ro.product.device" => about.device = value.into(),
                "features" => about.features = value.split(',').map(Into::into).collect(),
                _ => {}
            }
        }
        about.clean()
    }

    /// The same with names an adb client's list can show, and only the features it may use. Both
    /// sides of a channel do this: the words come from the device.
    pub fn clean(self) -> Self {
        let name = |text: String| -> String {
            text.chars()
                .take(MAX_NAME)
                .map(|c| {
                    if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                        c
                    } else {
                        '_'
                    }
                })
                .collect()
        };
        Self {
            product: name(self.product),
            model: name(self.model),
            device: name(self.device),
            features: FEATURES
                .into_iter()
                .filter(|known| self.features.iter().any(|feature| feature == known))
                .map(Into::into)
                .collect(),
        }
    }
}

/// A service of an adb daemon that a client may open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    /// A program or a copy, which counts as work of the hold while it runs.
    Runs,
    /// A local socket of the device or a debugger's connection, which may stay open unused.
    Connects,
    /// A TCP port on the device, which needs the hold's ports.
    Port(u16),
}

impl Service {
    /// What `name` asks for, or None for a service that does not pass.
    pub fn parse(name: &str) -> Option<Self> {
        if name.len() > MAX_ADB_SERVICE {
            return None;
        }
        match name {
            "sync:" => return Some(Self::Runs),
            // The processes that can be debugged, once or as they come and go.
            "jdwp" | "track-jdwp" => return Some(Self::Connects),
            _ => {}
        }
        let (kind, rest) = name.split_once(':')?;
        // `abb` separates its arguments with NUL. In any other name one would end it early.
        if rest.contains('\0') && !matches!(kind, "abb" | "abb_exec") {
            return None;
        }
        match kind {
            "shell" | "exec" => Some(Self::Runs),
            "abb" | "abb_exec" if !rest.is_empty() => Some(Self::Runs),
            "localabstract" | "localreserved" | "localfilesystem" if !rest.is_empty() => {
                Some(Self::Connects)
            }
            "jdwp" => decimal::<u32>(rest).map(|_| Self::Connects),
            "tcp" => decimal(rest).map(Self::Port),
            _ => kind
                .strip_prefix("shell,")
                .filter(|options| options.split(',').all(shell_option))
                .map(|_| Self::Runs),
        }
    }
}

/// A number in digits alone, so that nothing else in the name, such as a host, passes with it.
fn decimal<T: std::str::FromStr>(text: &str) -> Option<T> {
    text.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| text.parse().ok())?
}

fn shell_option(option: &str) -> bool {
    matches!(option, "v2" | "raw" | "pty")
        || option.strip_prefix("TERM=").is_some_and(|term| {
            term.len() <= MAX_NAME && term.bytes().all(|byte| byte.is_ascii_graphic())
        })
}

/// What a service hears while the hold runs [`MAX_ADB_SERVICES`].
pub const SERVICES_BUSY: &str =
    "This hold runs as many adb commands as it can. Try again when one ends.";

/// What a hold's adb did to its device, and whether it still may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    /// No service ever started.
    None,
    /// One started, so nothing says any more what the device holds.
    Began,
    /// The device is being saved as it is.
    Still,
}

/// The adb services of one hold.
pub struct Services {
    device: Arc<dyn AdbDevice>,
    activity: Activity,
    open: Semaphore,
    state: Mutex<Use>,
}

impl Services {
    pub fn new(device: Arc<dyn AdbDevice>, activity: Activity) -> Arc<Self> {
        Arc::new(Self {
            device,
            activity,
            open: Semaphore::new(MAX_ADB_SERVICES),
            state: Mutex::new(Use::None),
        })
    }

    /// End what still runs. Called once the streams of the hold ended.
    pub async fn close(&self) {
        self.device.close().await;
    }

    /// Count an install that may have happened: a program started through adb can install at any
    /// time, also after its service ended, so once one ran no receipt of the hold stays certain.
    pub fn count_installs(&self, installs: &AtomicU64) {
        if *self.state() == Use::Began {
            installs.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn state(&self) -> MutexGuard<'_, Use> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Let no service start while the device is saved. False when one started already in this
    /// hold: nothing can list what it changed.
    pub fn hold_still(&self) -> bool {
        let mut state = self.state();
        if *state == Use::Began {
            return false;
        }
        *state = Use::Still;
        true
    }

    /// The device was not saved: services may start again.
    pub fn go_on(&self) {
        let mut state = self.state();
        if *state == Use::Still {
            *state = Use::None;
        }
    }

    /// Before a service opens: from here on nothing says what the device has installed. False
    /// while the device is saved.
    fn begin(&self) -> bool {
        let mut state = self.state();
        if *state == Use::Still {
            return false;
        }
        *state = Use::Began;
        true
    }

    /// Serve a stream that began with `head`, one of the adb requests. `ports` are the hold's
    /// when the channel allows them, with those its pool names. Returns the last answer the stream
    /// is still to hear.
    pub(super) async fn serve(
        &self,
        stream: &mut mux::Stream,
        head: Head,
        ports: Option<(&Ports, Option<&PortList>)>,
        stall: Duration,
        working: Duration,
    ) -> Option<Answer> {
        let service = match head {
            Head::Adb { service } => service,
            Head::AdbDevice {} => {
                return Some(match self.device.about().await {
                    Ok(about) => Answer {
                        adb: Some(about.clean()),
                        ..Code::Ok.into()
                    },
                    Err(code) => code.into(),
                });
            }
            _ => return Some(Code::InvalidRequest.into()),
        };
        let runs = match Service::parse(&service) {
            Some(Service::Port(port)) => {
                return match ports {
                    Some((ports, pool)) => ports.open(stream, port, pool, stall).await,
                    None => Some(Answer {
                        message: NO_PORTS.into(),
                        ..Code::NotAllowed.into()
                    }),
                };
            }
            Some(service) => service == Service::Runs,
            None => return Some(Code::AdbService.into()),
        };
        let Ok(_open) = self.open.try_acquire() else {
            return Some(Answer {
                message: SERVICES_BUSY.into(),
                ..Code::Busy.into()
            });
        };
        self.activity.touch();
        if let Err(code) = self.device.admit(&service).await {
            return Some(code.into());
        }
        if !self.begin() {
            return Some(Answer {
                message: DEVICE_BUSY.into(),
                ..Code::Busy.into()
            });
        }
        let mut device = match self.device.open(&service).await {
            Ok(device) => device,
            Err(code) => return Some(code.into()),
        };
        if answered(stream).await {
            tokio::select! {
                () = relay(stream, &mut device, stall) => {}
                () = self.keep_active(working), if runs => {}
            }
        }
        self.activity.touch();
        None
    }

    /// Count a running service as work for as long as an operation on the device may take. One
    /// that goes on, such as a log nobody reads, no longer keeps the hold from going idle.
    async fn keep_active(&self, working: Duration) {
        let until = Instant::now() + OPERATION_LIMIT;
        while Instant::now() < until {
            tokio::time::sleep(working).await;
            self.activity.touch();
        }
        std::future::pending::<()>().await;
    }
}

/// Carry a service between `client` and `device` until the device ends it, and deliver all it
/// sent. When the client ends its side, so does the service once it has the client's last bytes;
/// `linger` is how long that may take.
pub async fn relay(
    client: &mut (impl AsyncRead + AsyncWrite + Unpin),
    device: &mut (impl AsyncRead + AsyncWrite + Unpin),
    linger: Duration,
) {
    let (mut from_client, mut to_client) = tokio::io::split(client);
    let (mut from_device, mut to_device) = tokio::io::split(device);
    let send = async {
        let _ = tokio::io::copy(&mut from_client, &mut to_device).await;
        let _ = tokio::time::timeout(linger, to_device.shutdown()).await;
        tokio::time::sleep(linger).await;
    };
    let receive = async {
        let _ = tokio::io::copy(&mut from_device, &mut to_client).await;
        let _ = tokio::time::timeout(linger, to_client.shutdown()).await;
    };
    tokio::select! {
        () = send => {}
        () = receive => {}
    }
}
