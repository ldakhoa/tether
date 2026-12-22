//! Tether's platform-neutral core.
//!
//! - [`model`], [`device`]: devices, sessions and the gestures built on their primitives.
//! - [`orientation`], [`upright`]: what a turned device looks like to an agent.
//! - [`tools`]: the MCP tools, from argument validation to execution.
//! - [`server`]: the MCP server on a Unix socket, one session per connection.
//! - [`statefile`]: tells the stdio helper whether the server is off or not running.
//! - [`terminal`]: asking the person at the caller's own terminal when the host has nobody to
//!   ask, and failing honestly when there is nobody at all.
//! - [`temporary`]: which agent connection made which temporary simulator, to delete it with the
//!   connection.
//! - [`crash`], [`build`]: crash summaries and Build & Run.
//! - [`build_history`]: every Xcode build on this Mac, for the Build tab and `build_history`.
//! - [`lookin`]: view inspection through LookinServer, for the `lookin_*` tools.
//! - [`prompts`]: the system prompt or app alert on a screen, for `get_alert` and `handle_alert`.
//! - [`webinspector`]: a simulator's web views, for `list_webviews` and the other web tools.
//! - [`network`]: a device's recorded HTTP and HTTPS traffic, for the `network_*` tools.
//! - [`settings`]: device settings and the simulated location.
//! - [`app_actions`]: push notifications, permissions, the status bar, the keychain and launch
//!   overrides, for the app-action tools.
//! - [`camera`]: the simulator camera fed from this Mac, for `set_camera_feed`.
//! - [`user_defaults`]: an app's saved preferences, for the `*_user_default*` tools.
//! - [`locale`]: a device's language and region, for `set_device_language`.
//! - [`app_files`]: files in an app's containers, for the `*_app_file*` tools.
//! - [`app_host`]: Tether's own settings and diagnostics, for `get_tether_settings`,
//!   `set_tether_setting` and `export_diagnostics`.
//! - [`browser_host`]: remote control in a web browser, for `start_browser_pairing`.
//! - [`device_holds`]: one person per device, as agents meet it, and `release_device`.
//! - [`accessibility`]: the accessibility audit and the VoiceOver navigator, for the
//!   Accessibility tab and `accessibility_audit`.

pub mod accessibility;
pub mod activity;
pub mod app_actions;
pub mod app_files;
pub mod app_host;
pub mod ax_refs;
pub mod browser_host;
pub mod build;
pub mod build_history;
pub mod camera;
pub mod crash;
pub mod device;
pub mod device_holds;
pub mod flow;
pub mod goal;
pub mod host;
pub mod identity;
pub mod keyboard;
pub mod lab;
pub mod locale;
pub mod lookin;
pub mod model;
pub mod network;
pub mod orientation;
pub mod prompts;
pub mod review;
pub mod server;
pub mod settings;
pub mod snapshot;
pub mod statefile;
pub mod temporary;
pub mod terminal;
pub mod tools;
pub mod trace;
pub mod ui;
pub mod upright;
pub mod user_defaults;
pub mod webinspector;
pub mod window;

#[cfg(any(test, feature = "testing"))]
pub mod testing;
