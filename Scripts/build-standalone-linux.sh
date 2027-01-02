#!/usr/bin/env bash
# Build the three standalone programs. No SDK, emulator, simulator or window required.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ $(uname -sm) == "Linux x86_64" ]] || { echo "Requires x86-64 Linux." >&2; exit 1; }
jobs=${JOBS:-4}
[[ $jobs =~ ^[1-8]$ ]] || { echo "Use JOBS=1 through 8." >&2; exit 1; }
out=${1:-"$PWD/build/standalone-linux"}
profile=${PROFILE:-release}
case $profile in
    dev) folder=debug ;;
    release) folder=release ;;
    *) echo "Use PROFILE=dev or release." >&2; exit 1 ;;
esac
target=${CARGO_TARGET_DIR:-"$PWD/Core/target"}
cargo build --manifest-path Core/Cargo.toml --locked --profile "$profile" --target-dir "$target" \
    -j "$jobs" -p tether-cli -p tether-linux-host -p tether-mcp --bins
mkdir -p "$out/bin"
for program in tether tether-linux-daemon tether-mcp; do
    install -m 0755 "$target/$folder/$program" "$out/bin/$program"
done
install -m 0644 LICENSE "$out/LICENSE"
install -m 0644 docs/standalone.md "$out/standalone.md"

if [[ ${WITH_WEB:-0} == 1 ]]; then
    page=Packages/TetherRemote/Web
    assets=Packages/TetherRemote/Sources/TetherRemoteHost/Web
    cargo build --manifest-path Core/Cargo.toml --locked --target-dir "$target" -j "$jobs" \
        --target wasm32-unknown-unknown --profile wasm-release -p tether-remote-wasm -p tether-h264-wasm
    for module in tether_remote_wasm tether_h264_wasm; do
        wasm-bindgen --target web --remove-name-section --remove-producers-section --out-dir "$page/src/pkg" \
            "$target/wasm32-unknown-unknown/wasm-release/$module.wasm"
    done
    (cd "$page" && pnpm install --frozen-lockfile && pnpm run build:remote)
    mkdir -p "$out/web"
    cp -R "$assets/index.html" "$assets/assets" "$assets/THIRD-PARTY-LICENSES.txt" "$out/web/"
fi
