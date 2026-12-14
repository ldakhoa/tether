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

pub mod devices;
pub mod fleet_mcp;
pub mod flow;
pub mod http_client;
pub mod library;
pub mod remote_connect;
pub mod render;
pub mod session;
pub mod spec;

#[derive(Default)]
pub struct Globals {
    pub device: Option<String>,
    pub json: bool,
    pub local: Option<session::Connector>,
}
