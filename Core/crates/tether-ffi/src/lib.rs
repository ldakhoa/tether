//! UniFFI bindings for `tether-core`. `Scripts/build-core.sh` turns this crate into a static
//! library and Swift sources that `Packages/TetherAgent` wraps; nothing else should use the
//! generated API directly.
//!
//! Shape:
//! - Swift implements the foreign traits in [`hosts`] (devices, people, recorder, observer)
//!   and [`lookin`] (LookinServer view inspection).
//! - Rust exports [`server::FfiAgentServer`], [`build::FfiXcodeBuilder`],
//!   [`build_history::FfiBuildHistory`] and [`crash::summarize_crash_report`].
//! - [`camera`] is the simulator camera's source and report, for `set_camera_feed`.
//! - [`prompts`] is the `get_alert` and `handle_alert` tools' host, implemented in Swift over
//!   `TetherPrompts`.
//! - [`webinspector`] is the web view tools' host, implemented in Swift over `TetherWebInspector`.
//! - [`window`] is Tether's window, for `select_device`, the mirroring tools and
//!   `remove_device_from_list` and `unpair_device`; the app implements it over its own models.
//! - [`app_host`] is Tether's own settings and diagnostics, for `get_tether_settings`,
//!   `set_tether_setting` and `export_diagnostics`; the app implements it over its models.
//! - [`browser_host`] is remote control in a web browser, for `start_browser_pairing`; the app
//!   implements it over its remote control server.
//! - [`device_holds`] is one person per device for agents, implemented by the program serving
//!   remote control over its device sessions.
//! - [`hub_link::FfiHubLink`] is this Mac's link to a fleet hub (`tether-hub-link`), with the
//!   foreign trait the program serving the browser page implements for it.
//! - [`fleet_baseline::FfiFleetBaseline`] is the baseline a disposable fleet device is made from.
//! - [`network`] is the `network_*` tools' host, implemented in Swift over `NetworkCaptureService`.
//! - [`net::FfiNetworkEngine`] is the network capture engine; it runs on a runtime of its own.
//! - [`accessibility`] is the Accessibility tab's audit and VoiceOver navigator, run on the app's
//!   own session.
//! - Async Rust work runs on one private Tokio runtime ([`runtime`]). An exported async method
//!   is not cancelled when its Swift task is (UniFFI cannot do that), so long work that must
//!   stop on cancellation is an operation object with `cancel()`.

pub mod accessibility;
pub mod app_actions;
pub mod app_host;
pub mod browser_host;
pub mod build;
pub mod build_history;
pub mod camera;
pub mod capacity;
pub mod crash;
pub mod device_holds;
pub mod fleet_baseline;
pub mod goal;
pub mod hosts;
pub mod hub_link;
pub mod locale_files;
pub mod lookin;
pub mod net;
pub mod network;
pub mod prompts;
pub mod remote_tools;
pub mod review;
pub mod server;
pub mod settings;
pub mod snapshots;
pub mod types;
pub mod user_defaults;
pub mod webinspector;
pub mod window;

use std::sync::OnceLock;

uniffi::setup_scaffolding!("tether_core_ffi");

/// The runtime every exported future and the server run on.
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("tether-core")
            .enable_all()
            .build()
            .expect("the Tether core runtime starts")
    })
}

/// Runs `future` on [`runtime`] and waits for it from whatever executor polls the result (Swift's).
pub(crate) async fn on_runtime<F>(future: F) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    match runtime().spawn(future).await {
        Ok(output) => output,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(error) => panic!("the Tether core runtime shut down: {error}"),
    }
}
