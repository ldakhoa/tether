//! The adb services of the running emulator, for an agent whose lease has adb. The caller decides
//! which services pass; the worker's own adb server carries them, through the session's
//! [`crate::gate::Gate`], so each ends with the session and none reaches a later emulator.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::sync::oneshot;
use tokio::time::timeout;

use crate::HostError;
use crate::adb::Adb;

/// How long the daemon may take to open a service.
const OPEN_LIMIT: Duration = Duration::from_secs(10);
/// How long a service may go on once its caller ended its side.
const LINGER: Duration = Duration::from_secs(10);
/// What is kept of a service that its caller does not read, before the daemon has to wait.
const BUFFER: usize = 64 * 1024;

/// What a device says of itself, as an adb server lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceAbout {
    pub product: String,
    pub model: String,
    pub device: String,
    /// The features of its adb daemon that the worker's adb server can use.
    pub features: Vec<String>,
}

/// The adb services of one session's device.
#[derive(Debug, Clone)]
pub struct DeviceServices {
    /// Passes the session's gate.
    adb: Adb,
    serial: String,
}

impl DeviceServices {
    pub(crate) fn new(adb: Adb, serial: String) -> Self {
        Self { adb, serial }
    }

    pub async fn about(&self) -> Result<DeviceAbout, HostError> {
        let features = format!("host-serial:{}:features", self.serial);
        let features = self.adb.host(&features).await?;
        let names = "getprop ro.product.name; getprop ro.product.model; getprop ro.product.device";
        let names = self.adb.shell(&self.serial, names, OPEN_LIMIT).await?;
        let names = names.output();
        let mut names = names.lines().map(|name| name.trim().to_owned());
        let mut name = || names.next().unwrap_or_default();
        Ok(DeviceAbout {
            product: name(),
            model: name(),
            device: name(),
            features: features
                .split(',')
                .map(|feature| feature.trim().to_owned())
                .collect(),
        })
    }

    /// Open `service` on the device. It ends when either side does, and when the session ends.
    pub async fn open(&self, service: &str) -> Result<DuplexStream, HostError> {
        let (mut theirs, ours) = tokio::io::duplex(BUFFER);
        let (opened, opening) = oneshot::channel();
        let (this, service) = (self.clone(), service.to_owned());
        tokio::spawn(async move {
            let mut opened = Some(opened);
            let carried = this
                .adb
                .gated_run(async {
                    let opens = this.adb.open(&this.serial, &service);
                    let mut stream = timeout(OPEN_LIMIT, opens)
                        .await
                        .map_err(|_| HostError::TimedOut("the device's adb daemon".into()))??;
                    if opened
                        .take()
                        .is_some_and(|opened| opened.send(Ok(())).is_ok())
                    {
                        carry(&mut theirs, &mut stream, LINGER).await;
                    }
                    Ok(())
                })
                .await;
            if let (Err(error), Some(opened)) = (carried, opened) {
                let _ = opened.send(Err(error));
            }
        });
        opening.await.map_err(|_| HostError::Ended)??;
        Ok(ours)
    }
}

/// Copy both ways until the device ends the service, or for `linger` after the caller ended it.
/// The adb server takes the end of the caller's side for the end of the service, once it has
/// passed on what came before.
async fn carry(
    caller: &mut (impl AsyncRead + AsyncWrite + Unpin),
    device: &mut (impl AsyncRead + AsyncWrite + Unpin),
    linger: Duration,
) {
    let (mut from_caller, mut to_caller) = tokio::io::split(caller);
    let (mut from_device, mut to_device) = tokio::io::split(device);
    let send = async {
        let _ = tokio::io::copy(&mut from_caller, &mut to_device).await;
        let _ = to_device.shutdown().await;
        tokio::time::sleep(linger).await;
    };
    tokio::select! {
        () = send => {}
        _ = tokio::io::copy(&mut from_device, &mut to_caller) => {}
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;
    use tokio::net::UnixListener;

    use super::*;
    use crate::fake_adb::{FakeAdb, Reply};
    use crate::gate::Gate;

    const SERIAL: &str = "emulator-5601";
    /// Long enough for the busiest machine: a test that waits this long has failed.
    const PATIENCE: Duration = Duration::from_secs(60);

    #[tokio::test]
    async fn a_service_gives_what_the_device_sent_and_ends() {
        let fake = FakeAdb::start(|command| Reply::ok(format!("ran {command}"))).await;
        let services = DeviceServices::new(fake.adb(), SERIAL.into());
        let mut service = services.open("exec:id").await.unwrap();
        let mut text = String::new();
        timeout(PATIENCE, service.read_to_string(&mut text))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(text, "ran id");
        assert_eq!(fake.commands(), ["id"]);
    }

    /// An adb server that opens every service and then only waits.
    fn silent(folder: &std::path::Path) -> Adb {
        let socket = folder.join("adb.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        tokio::spawn(async move {
            let mut open = Vec::new();
            while let Ok((mut stream, _)) = listener.accept().await {
                for _ in 0..2 {
                    let mut length = [0u8; 4];
                    stream.read_exact(&mut length).await.unwrap();
                    let length = std::str::from_utf8(&length).unwrap();
                    let mut body = vec![0; usize::from_str_radix(length, 16).unwrap()];
                    stream.read_exact(&mut body).await.unwrap();
                    stream.write_all(b"OKAY").await.unwrap();
                }
                open.push(stream);
            }
        });
        Adb::new(socket)
    }

    #[tokio::test]
    async fn a_service_ends_with_the_session() {
        let folder = tempfile::tempdir().unwrap();
        let gate = Gate::new(None);
        let adb = silent(folder.path()).gated(gate.clone());
        let services = DeviceServices::new(adb, SERIAL.into());
        let mut service = services.open("shell:logcat").await.unwrap();
        gate.cut();
        let read = timeout(PATIENCE, service.read_u8()).await.unwrap();
        assert!(read.is_err(), "the service ended");
        assert!(matches!(
            services.open("shell:id").await,
            Err(HostError::Ended)
        ));
    }

    #[tokio::test]
    async fn a_refused_service_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let services = DeviceServices::new(Adb::new(folder.path().join("none")), SERIAL.into());
        assert!(matches!(
            services.open("shell:id").await,
            Err(HostError::Adb(_))
        ));
    }
}
