#!/bin/bash
# Builds the Rust remote-control protocol (Core/crates/tether-remote-ffi) for the Mac host, the
# iOS and iPadOS app, and the iOS Simulator, and the Swift bindings that Packages/TetherRemote wraps.
#
#   Scripts/build-remote-core.sh            release build
#   Scripts/build-remote-core.sh --debug    debug build, faster to compile
#
# Produces (gitignored, rebuilt only when their inputs changed):
#   Packages/TetherRemote/Frameworks/TetherRemoteRust.xcframework       static libraries + C header
#   Packages/TetherRemote/Sources/TetherRemoteFFI/TetherRemoteFFI.swift  generated UniFFI bindings
#
# Needs rustup's toolchain (~/.cargo/bin) with the aarch64-apple-darwin, aarch64-apple-ios and
# aarch64-apple-ios-sim targets, and Xcode.
set -euo pipefail

# shellcheck source=lib/rust-bindings.sh
source "$(dirname "$0")/lib/rust-bindings.sh"

TARGETS=(aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim)
PACKAGE="$ROOT/Packages/TetherRemote"
CRATE="tether-remote-ffi"
RUST_MODULE="TetherRemoteRust"
SWIFT_MODULE="TetherRemoteFFI"
STAMP_NAME="remote-bindings"
# The headers sit in a folder named after the module: an app that also links TetherAgent's
# XCFramework would otherwise get two `include/module.modulemap` files and fail to build.
HEADERS_SUBDIR="TetherRemoteRust"

rust_setup "${1:-}"
rust_build -p tether-remote-ffi
update_bindings
