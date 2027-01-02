//! What a hub may do with a device it holds, on the machine that has the device.
//!
//! The hub's requests arrive as a [`tether_hub_link::agent::DeviceAgent`]. [`open`] answers them
//! through Tether's own tools, with a session that can use one device for one hold, and lets
//! only fixed sentences leave the machine. Everything here is the same for each kind of machine;
//! what differs is behind four traits: [`AgentHost`], the sessions that decide who holds a device
//! and when it may start, [`DevicePorts`], what the machine knows of its devices' ports,
//! [`AdbHost`], how it reaches the adb daemons of its emulators, and [`DeviceScreens`], its live
//! pictures and touches, which only a Mac offers. The Mac implements them in Swift through
//! `tether-ffi`, a Linux machine in `tether-fleet`.

mod adb;
mod agent;
mod capabilities;
mod commands;
mod egress;
mod guest;
mod host;
mod lease_files;
mod network;
mod package;
mod ports;
mod restore;
mod screen;

pub use adb::{AdbHost, DirectAdb};
pub use agent::{Opening, open};
pub use capabilities::device_capabilities;
pub use host::{
    AgentHost, HoldAnswer, HoldRequest, NetworkRequest, NetworkState, StartAnswer, VideoAnswer,
    VideoRequest,
};
pub use package::simulator_app_id;
pub use ports::DevicePorts;
pub use restore::{HoldRestore, take_leftovers};
pub use screen::DeviceScreens;

/// Read a local APK with the same bounded manifest checks as an agent installation.
pub fn android_package_id(path: &std::path::Path) -> Result<String, &'static str> {
    package::app_for(
        path,
        tether_core::lab::LabPlatform::Android,
        "",
        std::time::SystemTime::now(),
    )
}
