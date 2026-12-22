# Source from heavy.sh and the Apple builds that can also run directly in CI.
# GitHub Actions caches Core/target. Keep relative overrides valid across cd.
TETHER_SHARED_TARGET="$HOME/Library/Caches/tether/cargo-target"
if [[ -z "${CARGO_TARGET_DIR:-}" ]]; then
    if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
        CARGO_TARGET_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/Core/target"
    else
        CARGO_TARGET_DIR="$TETHER_SHARED_TARGET"
    fi
elif [[ "$CARGO_TARGET_DIR" != /* ]]; then
    CARGO_TARGET_DIR="$PWD/$CARGO_TARGET_DIR"
fi
export CARGO_TARGET_DIR
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-8}"

# A shared target alone can make Cargo treat a different checkout's older
# sources as fresh. Give workspace crates a checkout-specific compiler wrapper.
tether_lib="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
export RUSTC_WORKSPACE_WRAPPER="$tether_lib/workspace-rustc.sh"
# Clippy replaces that wrapper with its own, so `cargo clippy` starts through cargo/cargo-clippy.
[[ "$PATH" == "$tether_lib/cargo:"* ]] || export PATH="$tether_lib/cargo:$PATH"
