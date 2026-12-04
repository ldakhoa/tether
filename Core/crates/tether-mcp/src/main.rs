//! `tether-mcp`: stdio ↔ Tether's MCP socket. See the library for the details.

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let headless = match tether_mcp::parse_arguments(&arguments) {
        Ok(headless) => headless,
        Err(message) => {
            eprintln!("tether-mcp: {message}");
            std::process::exit(2);
        }
    };
    let context = tether_mcp::Context::live_with(headless);
    std::process::exit(tether_mcp::run(&context));
}
