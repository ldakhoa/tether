#!/bin/bash
# Cargo hashes this wrapper's absolute path into workspace artifacts. Keep
# checkout-specific remapping here so dependencies get identical RUSTFLAGS.
set -eu
root="$(cd "$(dirname "$0")/../.." && pwd)"
exec "$@" "--remap-path-prefix=$root=." "--remap-path-prefix=$CARGO_TARGET_DIR=./Core/target"
