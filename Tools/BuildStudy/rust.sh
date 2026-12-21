#!/bin/bash
# Run Cargo in Bazel's execution directory. Only declared products leave this action.
set -euo pipefail
: "${TETHER_RUST_TOOLCHAIN:?Use Tools/BuildStudy/workspace.py to identify Rust and Xcode}"
export PATH="$CARGO_HOME/bin:/usr/bin:/bin:/usr/sbin:/sbin"
export CARGO_NET_OFFLINE=true CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
export MACOSX_DEPLOYMENT_TARGET=26.0
export RUSTFLAGS="--remap-path-prefix=$PWD=. --remap-path-prefix=$CARGO_HOME=/cargo --remap-path-prefix=$RUSTUP_HOME=/rustup"
out="$PWD/$1"
mkdir -p "$out"
scratch=$(mktemp -d "${TMPDIR:-/tmp}/tether-rust.XXXXXX")
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR="$scratch/target"
cd Core
case "$2" in
    native)
        cargo build --frozen --workspace -j 3
        bin="$CARGO_TARGET_DIR/debug"
        for binary in tether tether-mcp tether-hub tether-fleet uniffi-bindgen-swift; do
            cp "$bin/$binary" "$out/"
        done
        bindings() {
            local lib="$bin/lib$1.a"
            cp "$lib" "$out/"
            "$bin/uniffi-bindgen-swift" --swift-sources "$lib" "$out"
            "$bin/uniffi-bindgen-swift" --headers "$lib" "$out"
        }
        bindings tether_ffi
        bindings tether_remote_ffi
        ;;
    wasm)
        cargo build --frozen -j 3 --target wasm32-unknown-unknown -p tether-remote-wasm -p tether-h264-wasm
        cp "$CARGO_TARGET_DIR"/wasm32-unknown-unknown/debug/tether_{remote,h264}_wasm.wasm "$out/"
        ;;
    *) exit 64 ;;
esac
