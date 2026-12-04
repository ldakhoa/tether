//! The app actions as they cross the boundary: a status bar override as a record of raw values.
//!
//! Enum-like fields travel as the text `tether_core::app_actions` and Swift's `TetherCore`
//! (`PrivacyService`, `DataNetwork`, ...) both use for them, so neither side maps dozens of
//! cases. Swift's tests check that every value the core can send is one Swift reads.

use tether_core::app_actions::{
    BatteryState, CellularMode, DataNetwork, StatusBarOverride, WifiMode,
};

/// `TetherCore.StatusBarOverride`: only the fields that are `Some` are overridden.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiStatusBarOverride {
    pub time: Option<String>,
    pub data_network: Option<String>,
    pub wifi_mode: Option<String>,
    pub wifi_bars: Option<u8>,
    pub cellular_mode: Option<String>,
    pub cellular_bars: Option<u8>,
    pub operator_name: Option<String>,
    pub battery_state: Option<String>,
    pub battery_level: Option<u8>,
}

impl From<&StatusBarOverride> for FfiStatusBarOverride {
    fn from(value: &StatusBarOverride) -> Self {
        Self {
            time: value.time.clone(),
            data_network: value.data_network.map(|v| v.as_str().to_owned()),
            wifi_mode: value.wifi_mode.map(|v| v.as_str().to_owned()),
            wifi_bars: value.wifi_bars,
            cellular_mode: value.cellular_mode.map(|v| v.as_str().to_owned()),
            cellular_bars: value.cellular_bars,
            operator_name: value.operator_name.clone(),
            battery_state: value.battery_state.map(|v| v.as_str().to_owned()),
            battery_level: value.battery_level,
        }
    }
}

impl From<FfiStatusBarOverride> for StatusBarOverride {
    /// A raw value the core does not know becomes `None`; the core only ever sends its own.
    fn from(value: FfiStatusBarOverride) -> Self {
        Self {
            time: value.time,
            data_network: value
                .data_network
                .as_deref()
                .and_then(DataNetwork::from_name),
            wifi_mode: value.wifi_mode.as_deref().and_then(WifiMode::from_name),
            wifi_bars: value.wifi_bars,
            cellular_mode: value
                .cellular_mode
                .as_deref()
                .and_then(CellularMode::from_name),
            cellular_bars: value.cellular_bars,
            operator_name: value.operator_name,
            battery_state: value
                .battery_state
                .as_deref()
                .and_then(BatteryState::from_name),
            battery_level: value.battery_level,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_bar_survives_the_crossing() {
        let bar = StatusBarOverride::clean();
        let crossed: StatusBarOverride = FfiStatusBarOverride::from(&bar).into();
        assert_eq!(crossed, bar);
        let every = StatusBarOverride {
            time: Some("1:23".into()),
            data_network: Some(DataNetwork::FiveGUwb),
            wifi_mode: Some(WifiMode::Searching),
            wifi_bars: Some(2),
            cellular_mode: Some(CellularMode::NotSupported),
            cellular_bars: Some(4),
            operator_name: Some("Tether".into()),
            battery_state: Some(BatteryState::Charging),
            battery_level: Some(7),
        };
        assert_eq!(
            StatusBarOverride::from(FfiStatusBarOverride::from(&every)),
            every
        );
    }
}
