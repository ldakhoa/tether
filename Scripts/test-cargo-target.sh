#!/bin/bash
# Run with Scripts/heavy.sh Scripts/test-cargo-target.sh. Use tiny offline crates
# with identical names and versions, both written before Cargo builds either one.
set -euo pipefail
scripts="$(cd "$(dirname "$0")" && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR="$scratch/shared target"
for tree in a b; do
    mkdir -p "$scratch/$tree/Scripts" "$scratch/$tree/Core/src"
    cp -R "$scripts/lib" "$scratch/$tree/Scripts/"
    cp "$scripts/heavy.sh" "$scratch/$tree/Scripts/"
    printf '[package]\nname="probe"\nversion="0.1.0"\nedition="2021"\n' > "$scratch/$tree/Core/Cargo.toml"
    echo "fn main() { println!(\"$tree\"); }" > "$scratch/$tree/Core/src/main.rs"
done
for tree in a b a; do
    result="$(cd "$scratch/$tree/Core" && ../Scripts/heavy.sh cargo run --quiet --offline -j 2)"
    [[ "$result" == "$tree" ]] || { echo "Expected $tree, got $result" >&2; exit 1; }
done
