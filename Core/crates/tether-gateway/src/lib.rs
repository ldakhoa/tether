//! A server that stands in front of a fleet hub and answers a device tool in the remote protocol
//! the tool already speaks, so that whoever uses the tool needs nothing of Tether's.
//!
//! It lists devices, reads a screen and takes screenshots through the hub's own HTTP API, and
//! holds a device to open apps, tap and type, always with the caller's own device token. A device
//! goes back when its session is closed or has been quiet for a while. Everything else is refused
//! before anything is sent to the hub.

mod act;
mod answer;
mod commands;
mod hold;
mod hub;
mod screen;
mod server;
mod sessions;

pub use hub::Hub;
pub use server::{Gateway, StartError};
