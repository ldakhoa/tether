//! The link between a Tether Mac and a fleet hub.
//!
//! A fleet hub (the `tether-hub` crate) is a server a team opens at one address. Each Mac dials
//! out to it, so the Mac needs no inbound port, and the hub shows each Mac's own browser page
//! under `/h/<id>/`. This crate holds what both sides share, the wire protocol
//! ([`protocol`]) and a WebSocket seen as a byte stream ([`WsByteStream`]), and the Mac's side,
//! the [`Connector`], which a program that serves Tether's page (the Mac app, `tether serve`)
//! runs with its own [`HostActions`].
//!
//! The connector only ever connects circuits to the one loopback page address it was given, and
//! it never reads what passes through them: the browser and the Mac speak Tether's encrypted
//! remote protocol end to end, so the hub forwards ciphertext for the stream and input.

pub mod administration;
pub mod admission;
pub mod agent;
pub mod agent_label;
pub mod axml;
pub mod baseline;
pub mod builder;
pub mod byte_stream;
pub mod capacity;
pub mod choice;
pub mod cli_login;
pub mod client;
pub mod components;
pub mod connector;
pub mod creation;
pub mod device_events;
pub mod device_filter;
pub mod device_traits;
pub mod dial;
pub mod forward_proxy;
pub mod health;
pub mod lab;
pub mod launch_defaults;
pub mod lease;
pub mod load;
pub mod mac;
pub mod mac_join;
pub mod machine;
pub mod memory;
pub mod metadata;
pub mod names;
pub mod operator_file;
pub mod outbox;
pub mod preview;
pub mod protocol;
pub mod reader_gone;
pub mod refusal;
pub mod selector_patch;
pub mod service_headers;
pub mod sessions;
pub mod settings;
pub mod since;
pub mod spool;
pub mod system;
pub mod tls;
pub mod updates;
pub mod watch;

pub use byte_stream::WsByteStream;
pub use components::ComponentOptions;
pub use connector::{
    ConfigError, Connector, ConnectorConfig, HostActions, LinkStatus, MAX_RETRY_DELAY,
    REJECTED_RETRY_DELAY,
};
pub use dial::{AddressError, HubAddress};
pub use load::{Counters, LoadMeter, LoadSource, SystemLoad};
pub use protocol::{
    DeviceSummary, HostMessage, HubMessage, LoadReport, MemberRef, PROTOCOL_VERSION, SessionSummary,
};
pub use service_headers::ServiceHeaders;
pub use updates::UpdateOptions;
