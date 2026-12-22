//! The ports of a held simulator or emulator. The core decides who may reach what
//! (`tether_hub_link::lease::ports`); Swift answers the two questions it needs this Mac for:
//! which processes belong to a simulator, and how to sign in to an emulator's adb daemon.

use std::sync::Arc;

use async_trait::async_trait;
use tether_core::model::DeviceKind;
use tether_core::tools::ToolHost;
use tether_hub_link::lease::Code;
use tether_hub_link::lease::ports::broker::{Family, Socket, SocketOwner};
use tether_hub_link::lease::ports::emulator::{AdbLogin, Emulator};
use tether_hub_link::lease::ports::simulator::Simulator;
use tether_hub_link::lease::ports::{Arrivals, PortDevice};
use tether_hub_link::lease::scope::Io;
use tokio::sync::OnceCell;

/// A TCP socket on this Mac's loopback interface, as the process that owns it sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiLoopbackSocket {
    /// Whether it is on `::1` rather than `127.0.0.1`.
    pub ipv6: bool,
    pub local_port: u16,
    /// The port at the other end, or none for a socket that listens.
    pub remote_port: Option<u16>,
}

/// What this Mac knows about the ports of its virtual devices. Implemented in Swift
/// (`DevicePorts` in `Packages/TetherHost`).
#[uniffi::export(with_foreign)]
#[async_trait]
pub trait FfiDevicePorts: Send + Sync {
    /// Whether a process of simulator `device` has `socket` now. False when that is unknown.
    async fn simulator_owns(&self, device: String, socket: FfiLoopbackSocket) -> bool;

    /// Whether Tether or another tool of this Mac needs loopback port `port`, also while nothing
    /// listens on it. Answers at once.
    fn reserves_port(&self, port: u16) -> bool;

    /// The loopback port the adb daemon of emulator `device` answers on, while it runs.
    async fn adb_port(&self, device: String) -> Option<u16>;

    /// `token` signed with this Mac's adb key.
    async fn adb_sign(&self, token: Vec<u8>) -> Option<Vec<u8>>;
}

struct Device {
    ports: Arc<dyn FfiDevicePorts>,
    id: String,
}

#[async_trait]
impl SocketOwner for Device {
    async fn owns(&self, socket: Socket) -> bool {
        let socket = FfiLoopbackSocket {
            ipv6: socket.family == Family::V6,
            local_port: socket.local,
            remote_port: socket.remote,
        };
        self.ports.simulator_owns(self.id.clone(), socket).await
    }

    fn reserves(&self, port: u16) -> bool {
        self.ports.reserves_port(port)
    }
}

#[async_trait]
impl AdbLogin for Device {
    async fn port(&self) -> Option<u16> {
        self.ports.adb_port(self.id.clone()).await
    }

    async fn sign(&self, token: Vec<u8>) -> Option<Vec<u8>> {
        self.ports.adb_sign(token).await
    }
}

/// The ports of one held device, whose kind is read when a rule is first asked for.
pub(super) struct HeldPorts {
    tools: Arc<ToolHost>,
    device: Arc<Device>,
    /// None once the hold ended before a rule was asked for.
    way: OnceCell<Option<Arc<dyn PortDevice>>>,
}

impl HeldPorts {
    pub(super) fn new(tools: Arc<ToolHost>, ports: Arc<dyn FfiDevicePorts>, id: String) -> Self {
        Self {
            tools,
            device: Arc::new(Device { ports, id }),
            way: OnceCell::new(),
        }
    }

    async fn way(&self) -> Result<&Arc<dyn PortDevice>, Code> {
        let find = || async {
            let devices = self.tools.registry.devices(false).await;
            let held = devices.iter().find(|device| device.id == self.device.id);
            let way: Arc<dyn PortDevice> = match held.ok_or(Code::DeviceFailed)?.kind {
                DeviceKind::Simulator => Arc::new(Simulator::new(self.device.clone())),
                DeviceKind::Emulator => Arc::new(Emulator::new(self.device.clone())),
                DeviceKind::Physical => return Err(Code::Unsupported),
            };
            Ok(Some(way))
        };
        let way = self.way.get_or_try_init(find).await?;
        way.as_ref().ok_or(Code::Ended)
    }
}

#[async_trait]
impl PortDevice for HeldPorts {
    async fn reverse(&self, port: u16, arrivals: Arrivals) -> Result<(), Code> {
        self.way().await?.reverse(port, arrivals).await
    }

    async fn end_reverse(&self, port: u16) -> Result<(), Code> {
        match self.way.get() {
            Some(Some(way)) => way.end_reverse(port).await,
            _ => Ok(()),
        }
    }

    async fn check_forward(&self, port: u16) -> Result<(), Code> {
        self.way().await?.check_forward(port).await
    }

    async fn connect(&self, port: u16) -> Result<Box<dyn Io>, Code> {
        self.way().await?.connect(port).await
    }

    async fn close(&self) -> bool {
        // A request that still runs finds no way to the device after this.
        match self.way.get_or_init(|| async { None }).await {
            Some(way) => way.close().await,
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use tether_core::device::{DeviceRegistry, DeviceSession};
    use tether_core::host::{ApprovalDecision, FixedApprovals, NoObserver};
    use tether_core::model::DevicePlatform;
    use tether_core::testing::FakeBackend;
    use tokio::sync::mpsc;

    use super::*;

    /// A port the Mac needs for itself.
    const RESERVED: u16 = 5037;

    /// Owns no socket, runs no emulator, and keeps what it was asked.
    #[derive(Default)]
    struct Mac(Mutex<Vec<String>>);

    #[async_trait]
    impl FfiDevicePorts for Mac {
        async fn simulator_owns(&self, device: String, socket: FfiLoopbackSocket) -> bool {
            let port = socket.local_port;
            self.0.lock().unwrap().push(format!("{device} owns {port}"));
            false
        }
        fn reserves_port(&self, port: u16) -> bool {
            port == RESERVED
        }
        async fn adb_port(&self, device: String) -> Option<u16> {
            self.0.lock().unwrap().push(format!("{device} adb"));
            None
        }
        async fn adb_sign(&self, _token: Vec<u8>) -> Option<Vec<u8>> {
            None
        }
    }

    fn held(kind: DeviceKind, platform: DevicePlatform) -> (HeldPorts, Arc<Mac>) {
        let mut device = FakeBackend::new()
            .fake_session("FAKE-IPHONE")
            .unwrap()
            .device();
        device.kind = kind;
        device.platform = platform;
        let backend = Arc::new(FakeBackend::with_devices("fake", vec![device]));
        let tools = ToolHost::new(
            DeviceRegistry::new(vec![backend]),
            Arc::new(FixedApprovals(ApprovalDecision::Deny)),
            Arc::new(NoObserver),
        );
        let mac = Arc::new(Mac::default());
        let held = HeldPorts::new(Arc::new(tools), mac.clone(), "FAKE-IPHONE".into());
        (held, mac)
    }

    #[tokio::test]
    async fn each_kind_of_device_has_its_own_way() {
        let (simulator, mac) = held(DeviceKind::Simulator, DevicePlatform::Ios);
        let refused = simulator.connect(8081).await.err();
        assert_eq!(refused, Some(Code::NothingListening));
        let asked = mac.0.lock().unwrap().clone();
        assert_eq!(asked, ["FAKE-IPHONE owns 8081", "FAKE-IPHONE owns 8081"]);
        assert!(simulator.close().await);

        let (emulator, mac) = held(DeviceKind::Emulator, DevicePlatform::Android);
        let refused = emulator.connect(8081).await.err();
        assert_eq!(refused, Some(Code::DeviceFailed));
        assert_eq!(*mac.0.lock().unwrap(), ["FAKE-IPHONE adb"]);
        assert!(emulator.close().await);
    }

    #[tokio::test]
    async fn a_physical_device_has_no_ports() {
        let (phone, mac) = held(DeviceKind::Physical, DevicePlatform::Ios);
        let (arrivals, _arriving) = mpsc::channel(1);
        assert_eq!(phone.reverse(8081, arrivals).await, Err(Code::Unsupported));
        assert_eq!(phone.check_forward(8081).await, Err(Code::Unsupported));
        assert_eq!(phone.connect(8081).await.err(), Some(Code::Unsupported));
        assert_eq!(phone.end_reverse(8081).await, Ok(()));
        assert!(phone.close().await);
        assert!(mac.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_port_the_mac_needs_is_not_reversed_on_a_simulator() {
        let (simulator, _mac) = held(DeviceKind::Simulator, DevicePlatform::Ios);
        let (arrivals, mut arriving) = mpsc::channel(1);
        let refused = simulator.reverse(RESERVED, arrivals).await;
        assert_eq!(refused, Err(Code::PortInUse));
        assert!(arriving.recv().await.is_none(), "nothing waits for apps");
    }

    #[tokio::test]
    async fn a_hold_that_ended_gets_no_ports() {
        for (kind, platform) in [
            (DeviceKind::Simulator, DevicePlatform::Ios),
            (DeviceKind::Emulator, DevicePlatform::Android),
        ] {
            let (device, mac) = held(kind, platform);
            assert!(device.close().await);
            let (arrivals, _arriving) = mpsc::channel(1);
            assert_eq!(device.reverse(8081, arrivals).await, Err(Code::Ended));
            assert_eq!(device.check_forward(8081).await, Err(Code::Ended));
            assert!(mac.0.lock().unwrap().is_empty());
            assert!(device.close().await);
        }
    }
}
