#!/bin/bash
# Run with Scripts/heavy.sh Scripts/test-cargo-target.sh. Use tiny offline crates
# with identical names and versions, both written before Cargo builds either one.
set -euo pipefail
scripts="$(cd "$(dirname "$0")" && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR="$scratch/shared target"
# These copies have no Scripts/trim-cargo-cache.py, and this test has no use for it.
export TETHER_HEAVY_FREE_GB=0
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

# Clippy brings its own compiler wrapper. A checkout with a finding must not pass because another
# one, written later and linted first, has none.
echo 'fn main() { let x = 1; let y = x.clone(); println!("{y}"); }' > "$scratch/b/Core/src/main.rs"
echo 'fn main() { println!("a"); }' > "$scratch/a/Core/src/main.rs"
lint() {
    (cd "$scratch/$1/Core" && ../Scripts/heavy.sh cargo clippy --quiet --offline -j 2 -- -D warnings)
}
lint a
if lint b 2>"$scratch/findings"; then
    echo "Clippy passed a checkout with a finding" >&2
    exit 1
fi
grep -q clone_on_copy "$scratch/findings" || { cat "$scratch/findings" >&2; exit 1; }
lint a
