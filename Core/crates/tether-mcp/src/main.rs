//! `tether-mcp`: stdio ↔ Tether's MCP socket. See the library for the details.

fn main() {
    let context = tether_mcp::Context::live();
    std::process::exit(tether_mcp::run(&context));
}
