//! `tether`: see the library for the details.

fn main() {
    let hub_token = std::env::var("TETHER_HUB_API_TOKEN").ok();
    let run_token = std::env::var("TETHER_HUB_RUN_TOKEN").ok();
    unsafe {
        std::env::remove_var("TETHER_HUB_API_TOKEN");
        std::env::remove_var("TETHER_HUB_RUN_TOKEN");
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(tether_cli::run_with_hub_tokens(
        &args,
        hub_token.as_deref(),
        run_token.as_deref(),
    ));
}
