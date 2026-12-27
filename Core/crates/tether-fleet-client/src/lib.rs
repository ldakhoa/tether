fn command_name() -> &'static str {
    if std::env::args_os()
        .next()
        .is_some_and(|name| std::path::Path::new(&name).ends_with("tether-fleet"))
    {
        "tether-fleet"
    } else {
        "tether"
    }
}

macro_rules! diagnostic {
    ($($message:tt)*) => {
        eprintln!("{}: {}", $crate::command_name(), format_args!($($message)*))
    };
}

pub mod caller;
pub mod choosing;
pub mod defaults;
pub mod devices;
pub mod download;
mod events;
pub mod fleet_mcp;
pub mod flow;
mod fresh;
pub mod hold;
pub mod http_client;
pub mod joining;
pub mod lease_channel;
pub mod library;
pub mod menu;
pub mod problem;
pub mod profile;
pub mod remote_connect;
pub mod render;
pub mod session;
pub mod skill;
pub mod spec;
pub mod steps;
pub mod switches;
pub mod token;
pub mod tty;
/// Baselines of a local worker pool. The daemon reads them too, so they live with the hub link.
pub use tether_hub_link::baseline as worker;

#[derive(Default)]
pub struct Globals {
    pub device: Option<String>,
    pub json: bool,
    pub local: Option<session::Connector>,
}

#[cfg(test)]
mod dialer_rule {
    use std::{fs, path::Path};

    /// Every dialer this crate makes must carry the fleet's service headers, so it is made by
    /// `Dialer::for_fleet`. A plain `Dialer::new(` would reach a hub behind an access proxy
    /// without them. Tests may still use it: code under `#[cfg(test)]` and files named for it.
    #[test]
    fn the_crate_dials_the_hub_only_through_the_fleet_constructor() {
        let mut offenders = Vec::new();
        visit(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut offenders,
        );
        assert!(
            offenders.is_empty(),
            "use Dialer::for_fleet in {offenders:?}"
        );
    }

    fn visit(folder: &Path, offenders: &mut Vec<String>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.file_stem().is_some_and(|name| name == "tests") {
                continue;
            }
            if path.is_dir() {
                visit(&path, offenders);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let text = fs::read_to_string(&path).unwrap();
                let code = text.split("#[cfg(test)]").next().unwrap_or_default();
                if code.contains(concat!("Dialer", "::new(")) {
                    offenders.push(path.display().to_string());
                }
            }
        }
    }
}
