//! `tether`: see the library for the details.

use tether_fleet_client::token::{self, Given};
use tether_hub_link::reader_gone;

fn main() {
    let hub_token = Given::from_environment();
    let run_token = std::env::var("TETHER_HUB_RUN_TOKEN").ok();
    unsafe {
        std::env::remove_var(token::VARIABLE);
        std::env::remove_var(token::FILE_VARIABLE);
        std::env::remove_var("TETHER_HUB_RUN_TOKEN");
        std::env::remove_var(tether_hub_link::administration::TOKEN_VARIABLE);
        std::env::remove_var(tether_hub_link::administration::TOKEN_FILE_VARIABLE);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = reader_gone::run(|| {
        tether_cli::run_with_hub_tokens(&args, &hub_token, run_token.as_deref())
    });
    std::process::exit(code.unwrap_or(reader_gone::STATUS.into()));
}
