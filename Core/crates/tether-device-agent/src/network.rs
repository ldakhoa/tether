//! Taking a held device off the network for a flow, and bringing it back
//! ([`tether_hub_link::agent::FLOW_NETWORK`]).
//!
//! An emulator goes into airplane mode, a simulator behind the machine's own filter. Either is
//! read back before the answer, and read again before the device is brought back: what a flow saw
//! counts as offline only when the device still was offline at the end of it. The machine undoes
//! whatever a hold leaves behind: [`crate::restore`] for an emulator that stays, the device
//! sessions for a simulator.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Map, json};
use tether_core::model::DeviceKind;
use tether_core::tools::ToolSession;
use tether_hub_link::agent::{
    NETWORK_CONTROL_READY, NETWORK_INTERRUPTED, NETWORK_LED_HERE, NETWORK_NOT_OFFLINE,
    NETWORK_NOT_ONLINE, NETWORK_OFFLINE, NETWORK_ONLINE, NETWORK_UNAVAILABLE, Reply,
};

use crate::guest::Guest;
use crate::host::{NetworkRequest, NetworkState};

/// How long one check or change may take, with the reads that confirm it.
const LIMIT: Duration = Duration::from_secs(30);

impl Guest {
    /// Checks that the device's network can be cut (`None`), or cuts it or brings it back. A
    /// change ends even when its client goes away, and only then is the device put back.
    pub(crate) async fn network(self: &Arc<Self>, wanted: Option<bool>) -> Reply {
        let hold = self.clone();
        let change = async move { tokio::time::timeout(LIMIT, hold.set_network(wanted)).await };
        let answer = match tokio::spawn(change).await {
            Ok(Ok(answer)) => answer,
            _ => Err(unconfirmed(wanted)),
        };
        match answer {
            Ok(text) => Reply::Done { text: text.into() },
            Err(message) => Reply::Failed {
                message: message.into(),
            },
        }
    }

    async fn set_network(&self, wanted: Option<bool>) -> Result<&'static str, &'static str> {
        let led_away = self.led_away.load(Ordering::SeqCst);
        if led_away && wanted != Some(false) {
            return Err(wanted.map_or(NETWORK_LED_HERE, |_| NETWORK_NOT_OFFLINE));
        }
        let ours = self.offline.swap(false, Ordering::SeqCst);
        if wanted == Some(true) {
            self.may_be_offline.store(true, Ordering::SeqCst);
        }
        let state = self
            .network_state(wanted)
            .await
            .filter(|state| wanted.is_none_or(|offline| state.offline == offline))
            .ok_or(unconfirmed(wanted))?;
        let Some(offline) = wanted else {
            return Ok(NETWORK_CONTROL_READY);
        };
        if !offline {
            self.may_be_offline.store(false, Ordering::SeqCst);
        }
        if ours && (led_away || !state.was_offline) {
            if offline {
                self.network_state(Some(false))
                    .await
                    .filter(|state| !state.offline)
                    .ok_or(NETWORK_NOT_ONLINE)?;
            }
            return Err(NETWORK_INTERRUPTED);
        }
        self.offline.store(offline, Ordering::SeqCst);
        Ok(if offline {
            NETWORK_OFFLINE
        } else {
            NETWORK_ONLINE
        })
    }

    /// The state after `wanted` was done, or nothing where it cannot be read or changed.
    async fn network_state(&self, wanted: Option<bool>) -> Option<NetworkState> {
        if !self.is_on_and_held().await {
            return None;
        }
        let device = self
            .tools
            .registry
            .exact_virtual_device(&self.device)
            .await?;
        if device.kind == DeviceKind::Simulator {
            let request = match wanted {
                None => NetworkRequest::Check,
                Some(true) => NetworkRequest::Offline,
                Some(false) => NetworkRequest::Online,
            };
            let host = &self.host;
            // Nothing puts a simulator back before a flow, so a check wants it online.
            return host
                .simulator_network(self.device.clone(), self.client.id.clone(), request)
                .await
                .filter(|state| wanted.is_some() || !state.offline);
        }
        // A disposable machine's device goes with its hold.
        let _turn = if wanted.is_none() || self.host.single_use() {
            None
        } else {
            let mut turn = self.restore.turn().await?;
            let change = Map::from_iter([
                ("device".to_owned(), json!(self.device)),
                ("setting".to_owned(), json!("airplane_mode")),
                ("value".to_owned(), json!(wanted)),
            ]);
            turn.before("set_device_setting", &change).await.ok()?;
            Some(turn)
        };
        let session = ToolSession::new(self.tools.clone(), self.client.clone())
            .pin_device(self.device.clone(), self.lease.clone(), None)
            .with_guest_steps();
        let (offline, was_offline) = session.flow_offline(wanted).await.ok()?;
        Some(NetworkState {
            was_offline,
            offline,
        })
    }
}

fn unconfirmed(wanted: Option<bool>) -> &'static str {
    match wanted {
        None => NETWORK_UNAVAILABLE,
        Some(true) => NETWORK_NOT_OFFLINE,
        Some(false) => NETWORK_NOT_ONLINE,
    }
}

#[cfg(test)]
mod tests;
