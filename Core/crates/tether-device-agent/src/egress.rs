//! The system proxy of a held Android emulator, for as long as its web traffic goes through the
//! client that holds it (`Head::Egress`).
//!
//! Only on an emulator that Tether deletes when the hold ends: one that stays has apps of its
//! owner in it, whose traffic no client is to see, and a setting left behind would cut them off.
//! The setting is Android's own global `http_proxy`. Apps that ask the system for a proxy follow
//! it at once. It outlives a restart of the emulator, which ends the port rule it names, so what
//! was set here is remembered until it is confirmed to be gone.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use async_trait::async_trait;
use tether_hub_link::lease::Code;
use tether_hub_link::lease::commands::{Command, Output};
use tether_hub_link::lease::ports::emulator::shell::Shell;
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

use crate::guest::Guest;
use crate::ports::{Device, DevicePorts};

/// How long one look at the setting, or one change of it, may take.
const LIMIT: Duration = Duration::from_secs(10);
/// The most of what `settings` prints that is read. A longer value is someone else's.
const LONGEST: usize = 1024;

/// The guest's `settings` command.
#[async_trait]
trait Settings: Send + Sync {
    /// Runs `settings` with `words` and gives what it prints, without the space around it.
    async fn run(&self, words: &[&str]) -> Result<String, Code>;
}

#[async_trait]
impl Settings for Shell {
    async fn run(&self, words: &[&str]) -> Result<String, Code> {
        let command = Command {
            words: std::iter::once("settings")
                .chain(words.iter().copied())
                .map(str::to_owned)
                .collect(),
            input: Vec::new(),
            limit: LIMIT,
        };
        let cancel = CancellationToken::new();
        let running = self.start(command, &cancel).await?;
        let (output, mut printed) = mpsc::channel(4);
        let read = async {
            let mut text = Vec::new();
            while let Some(piece) = printed.recv().await {
                if let Output::Stdout(bytes) = piece {
                    let room = LONGEST.saturating_sub(text.len());
                    text.extend(&bytes[..bytes.len().min(room)]);
                }
            }
            text
        };
        let finish = async move { running.finish(&output, &cancel).await };
        let (status, text) = tokio::join!(finish, read);
        if status? != 0 {
            return Err(Code::DeviceFailed);
        }
        Ok(String::from_utf8_lossy(&text).trim().to_owned())
    }
}

/// The proxy setting of one hold's emulator.
pub(crate) struct Egress {
    hold: Arc<Guest>,
    proxy: Proxy,
}

struct Proxy {
    settings: Box<dyn Settings>,
    /// The value this hold set and has not seen gone.
    own: Mutex<Option<String>>,
}

impl Egress {
    pub(crate) fn new(hold: Arc<Guest>, ports: Arc<dyn DevicePorts>) -> Self {
        let id = hold.device.clone();
        Self {
            proxy: Proxy::new(Box::new(Shell::new(Arc::new(Device { ports, id })))),
            hold,
        }
    }

    /// Whether the held device may have one. The hub offers no other device for egress, and this
    /// does not rely on it.
    pub(crate) async fn check(&self) -> Result<(), Code> {
        if !self.hold.is_on_and_held().await {
            return Err(Code::DeviceFailed);
        }
        self.hold.disposable_emulator().await.map(drop)
    }

    pub(crate) async fn set(&self, port: u16) -> Result<(), Code> {
        self.check().await?;
        // Said before the guest hears it: a flow counts on it.
        self.hold.led_away.store(true, Ordering::SeqCst);
        // A save looks at `led_away` after it said that it began, so one of the two gives way.
        let set = if self.hold.saving.load(Ordering::SeqCst) {
            Err(Code::DeviceFailed)
        } else {
            self.proxy.set(port).await
        };
        self.note().await;
        set
    }

    pub(crate) async fn clear(&self) -> Result<(), Code> {
        let clear = self.proxy.clear().await;
        self.note().await;
        clear
    }

    /// Tells the hold whether its proxy may still be set.
    async fn note(&self) {
        let own = self.proxy.own.lock().await;
        self.hold.led_away.store(own.is_some(), Ordering::SeqCst);
    }
}

/// Whether `value`, as `settings get` prints it, means that no proxy is set. `:0` is how Android
/// itself writes that.
fn is_none(value: &str) -> bool {
    matches!(value, "" | "null" | ":0")
}

impl Proxy {
    fn new(settings: Box<dyn Settings>) -> Self {
        Self {
            settings,
            own: Mutex::default(),
        }
    }

    async fn read(&self) -> Result<String, Code> {
        self.settings.run(&["get", "global", "http_proxy"]).await
    }

    async fn put(&self, value: &str) -> Result<(), Code> {
        let words = ["put", "global", "http_proxy", value];
        self.settings.run(&words).await.map(drop)
    }

    /// Never replaces a proxy that someone else set.
    async fn set(&self, port: u16) -> Result<(), Code> {
        let mut own = self.own.lock().await;
        let now = self.read().await?;
        if !is_none(&now) && own.as_ref() != Some(&now) {
            return Err(Code::ProxyInUse);
        }
        let value = format!("127.0.0.1:{port}");
        // Remembered before the guest hears it: an answer that is lost says nothing.
        *own = Some(value.clone());
        let set = match self.put(&value).await {
            Ok(()) => self.read().await,
            Err(code) => Err(code),
        };
        let code = match set {
            Ok(now) if now == value => return Ok(()),
            Ok(_) => Code::DeviceFailed,
            Err(code) => code,
        };
        match self.take_back(&mut own).await {
            Ok(()) => Err(code),
            Err(left) => Err(left),
        }
    }

    async fn clear(&self) -> Result<(), Code> {
        self.take_back(&mut *self.own.lock().await).await
    }

    async fn take_back(&self, own: &mut Option<String>) -> Result<(), Code> {
        let Some(value) = own.as_ref() else {
            return Ok(());
        };
        let left = |_| Code::ProxyLeft;
        if self.read().await.map_err(left)? == *value {
            // Android acts on `:0` at once, and on a deleted value only when it starts.
            self.put(":0").await.map_err(left)?;
            let words = ["delete", "global", "http_proxy"];
            self.settings.run(&words).await.map_err(left)?;
            if self.read().await.map_err(left)? == *value {
                return Err(Code::ProxyLeft);
            }
        }
        *own = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
