//! What a hub may do with a device it holds, on the machine that has the device.
//!
//! The hub's requests arrive as a [`tether_hub_link::agent::DeviceAgent`]. [`open`] answers them
//! through Tether's own tools, with a session that can use one device for one hold, and lets
//! only fixed sentences leave the machine. Everything here is the same for each kind of machine;
//! what differs is behind two traits: [`AgentHost`], the sessions that decide who holds a device
//! and when it may start, and [`DevicePorts`], what the machine knows of its devices' ports. The
//! Mac implements them in Swift through `tether-ffi`, a Linux machine in `tether-fleet`.

mod agent;
mod capabilities;
mod commands;
mod guest;
mod host;
mod lease_files;
mod package;
mod ports;
mod restore;

pub use agent::{Opening, open};
pub use capabilities::device_capabilities;
pub use host::{AgentHost, HoldAnswer, HoldRequest, StartAnswer, VideoAnswer, VideoRequest};
pub use ports::DevicePorts;
pub use restore::{HoldRestore, take_leftovers};
