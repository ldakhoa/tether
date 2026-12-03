//! `tether`: see the library for the details.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(tether_cli::run(&args));
}
