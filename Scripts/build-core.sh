#!/bin/bash
# Builds Tether's Rust core for the Mac app and the Swift package that wraps it.
#
#   Scripts/build-core.sh            release build (what the app ships)
#   Scripts/build-core.sh --debug    debug build, faster to compile
#
# Produces (all gitignored, all rebuilt only when their inputs changed):
#   Packages/TetherAgent/Frameworks/TetherCoreRust.xcframework   static libtether_ffi + C header
#   Packages/TetherAgent/Sources/TetherCoreFFI/TetherCoreFFI.swift   generated UniFFI bindings
#   Core/build/tether-mcp                                          the stdio MCP helper
#   Core/build/tether                                              the `tether` command-line tool
#
# Needs rustup's toolchain (~/.cargo/bin) with the Mac's native target, and Xcode.
set -euo pipefail

# shellcheck source=lib/rust-bindings.sh
source "$(dirname "$0")/lib/rust-bindings.sh"

TARGETS=("$MAC_TARGET")
PACKAGE="$ROOT/Packages/TetherAgent"
CRATE="tether-ffi"
RUST_MODULE="TetherCoreRust"
SWIFT_MODULE="TetherCoreFFI"
STAMP_NAME="bindings"
HEADERS_SUBDIR=""

use_ci_bindings "${1:-}"
rust_setup "${1:-}"
rust_build -p tether-ffi -p tether-mcp -p tether-cli
install_helper "${TARGETS[0]}" tether-mcp
install_helper "${TARGETS[0]}" tether
update_bindings
