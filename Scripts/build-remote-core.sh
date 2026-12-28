#!/bin/bash
# Builds the Rust remote-control protocol (Core/crates/tether-remote-ffi) for the Mac host, the
# iOS and iPadOS app, and the iOS Simulator, and the Swift bindings that Packages/TetherRemote wraps;
# the same protocol as WebAssembly (Core/crates/tether-remote-wasm) for the browser client the host
# serves; and that client itself, built with Vite from Packages/TetherRemote/Web.
#
#   Scripts/build-remote-core.sh            release build
#   Scripts/build-remote-core.sh --debug    debug build of the Swift side, faster to compile (the
#                                           WebAssembly is always built for size)
#   Scripts/build-remote-core.sh --native-only [--debug]  Swift bindings without Node or WebAssembly
#   Scripts/build-remote-core.sh --web-only               Browser assets without Apple builds
#
# Produces (gitignored, rebuilt only when their inputs changed):
#   Packages/TetherRemote/Frameworks/TetherRemoteRust.xcframework       static libraries + C header
#   Packages/TetherRemote/Sources/TetherRemoteFFI/TetherRemoteFFI.swift  generated UniFFI bindings
#   Packages/TetherRemote/Web/src/pkg/                                  the WebAssembly module and
#                                                                       its JavaScript glue, which
#                                                                       the page imports
#   Packages/TetherRemote/Web/node_modules/ and Fleet/Web/node_modules/  browser dependencies
#   Packages/TetherRemote/Sources/TetherRemoteHost/Web/                 the built page, which the
#                                                                       package bundles and serves
#
# Needs rustup's toolchain (~/.cargo/bin) with the Mac, iOS, iOS Simulator and
# wasm32-unknown-unknown targets, the wasm-bindgen command-line tool at
# the version of the wasm-bindgen crate tether-remote-wasm pins, Node.js at the version Vite needs
# (on PATH, or Homebrew's), pnpm and Xcode.
set -euo pipefail

# shellcheck source=lib/rust-bindings.sh
source "$(dirname "$0")/lib/rust-bindings.sh"

TARGETS=("$MAC_TARGET" aarch64-apple-ios "$SIM_TARGET")
PACKAGE="$ROOT/Packages/TetherRemote"
CRATE="tether-remote-ffi"
RUST_MODULE="TetherRemoteRust"
SWIFT_MODULE="TetherRemoteFFI"
STAMP_NAME="remote-bindings"
# Keep the module map separate from the TetherAgent XCFramework's module map.
HEADERS_SUBDIR="TetherRemoteRust"

mode=all
profile_flag=
for option in "$@"; do
    case "$option" in
        --native-only|--web-only)
            [[ "$mode" == all ]] || { echo 'Choose one build mode.' >&2; exit 64; }
            mode="$option"
            ;;
        --debug) profile_flag=--debug ;;
        *) echo "Unknown option: $option" >&2; exit 64 ;;
    esac
done
use_ci_bindings "$profile_flag"
rust_setup "$profile_flag"

WEB_OUT="$PACKAGE/Sources/TetherRemoteHost/Web"
if [[ "$mode" != --web-only ]]; then
    rust_build -p tether-remote-ffi
    # UniFFI configuration can change the bindings without changing the libraries.
    stamp="$BUILD_DIR/$STAMP_NAME.$PROFILE.stamp"
    if [[ -f "$stamp" && ! "$stamp" -nt "$CORE/crates/$CRATE/uniffi.toml" ]]; then
        rm -f "$stamp"
    fi
    update_bindings
fi

if [[ "$mode" == --native-only ]]; then
    # SwiftPM copies this resource directory when building the host. It can be empty for the CLI.
    mkdir -p "$WEB_OUT"
    exit 0
fi

# The build also runs TypeScript tooling directly. Keep this in step with "engines" in
# Packages/TetherRemote/Web/package.json.
NODE_REQUIREMENT="22.18.0 or later"
node_is_new_enough() {
    "$1" -e '
        const [major, minor] = process.versions.node.split(".").map(Number);
        process.exit((major === 22 && minor >= 18) || major > 22 ? 0 : 1);
    ' 2>/dev/null
}
NODE=""
for candidate in "$(command -v node || true)" /opt/homebrew/bin/node /usr/local/bin/node "$HOME/.volta/bin/node"; do
    if [[ -n "$candidate" && -x "$candidate" ]] && node_is_new_enough "$candidate"; then
        NODE="$candidate"
        break
    fi
done
if [[ -z "$NODE" ]]; then
    echo "error: building the browser client needs Node.js $NODE_REQUIREMENT; none was found on PATH or in Homebrew's folders. Install it (brew install node) or put one on PATH." >&2
    exit 1
fi
NODE_DIR="$(dirname "$NODE")"
if ! PATH="$NODE_DIR:$PATH" command -v pnpm >/dev/null; then
    echo "error: building the browser client needs pnpm on PATH (brew install pnpm)." >&2
    exit 1
fi
WASM_TARGET="wasm32-unknown-unknown"
# The command-line tool must match the crate exactly: wasm-bindgen refuses modules built by
# another version.
WASM_BINDGEN_VERSION="$(sed -n 's/^wasm-bindgen = "=\(.*\)"$/\1/p' "$CORE/crates/tether-remote-wasm/Cargo.toml")"
WASM_BINDGEN_INSTALL="cargo install wasm-bindgen-cli --version $WASM_BINDGEN_VERSION --locked"
if ! command -v wasm-bindgen >/dev/null; then
    echo "error: wasm-bindgen not found; run: $WASM_BINDGEN_INSTALL" >&2
    exit 1
fi
installed_bindgen="$(wasm-bindgen --version | awk '{print $2}')"
if [[ "$installed_bindgen" != "$WASM_BINDGEN_VERSION" ]]; then
    echo "error: wasm-bindgen $installed_bindgen is installed, but tether-remote-wasm needs $WASM_BINDGEN_VERSION; run: $WASM_BINDGEN_INSTALL --force" >&2
    exit 1
fi
if command -v rustup >/dev/null && ! rustup target list --installed | grep -qx "$WASM_TARGET"; then
    echo "error: the $WASM_TARGET target is missing; run: rustup target add $WASM_TARGET" >&2
    exit 1
fi

echo "==> cargo build (wasm-release, $WASM_TARGET)"
cargo build --manifest-path "$CORE/Cargo.toml" --target "$WASM_TARGET" --profile wasm-release -p tether-remote-wasm -p tether-h264-wasm

# The browser client's module and glue, which the page in Web/ imports.
WASM_MODULE="$CARGO_TARGET_DIR/$WASM_TARGET/wasm-release/tether_remote_wasm.wasm"
VIDEO_MODULE="$CARGO_TARGET_DIR/$WASM_TARGET/wasm-release/tether_h264_wasm.wasm"
WEB_PROJECT="$PACKAGE/Web"
WEB_PKG="$WEB_PROJECT/src/pkg"
WEB_STAMP="$BUILD_DIR/remote-web.stamp"
if [[ -f "$WEB_STAMP" && "$WEB_STAMP" -nt "$VIDEO_MODULE" && -f "$WEB_PKG/tether_h264_wasm.js" \
    && -f "$WEB_PKG/tether_h264_wasm.d.ts" && -f "$WEB_PKG/tether_h264_wasm_bg.wasm" \
    && "$WEB_STAMP" -nt "$WASM_MODULE" && -f "$WEB_PKG/tether_remote_wasm.js" \
    && -f "$WEB_PKG/tether_remote_wasm.d.ts" && -f "$WEB_PKG/tether_remote_wasm_bg.wasm" ]]; then
    echo "==> web client module up to date"
else
    echo "==> wasm-bindgen (web)"
    rm -f "$WEB_STAMP"
    rm -rf "$WEB_PKG.tmp"
    # Generate TypeScript declarations alongside the JS glue so the TS web client type-checks against WASM.
    for module in "$WASM_MODULE" "$VIDEO_MODULE"; do
        wasm-bindgen --target web --remove-name-section --remove-producers-section \
            --out-dir "$WEB_PKG.tmp" "$module"
    done
    rm -rf "$WEB_PKG"
    mv "$WEB_PKG.tmp" "$WEB_PKG"
    touch "$WEB_STAMP"
    echo "    $(wc -c < "$WEB_PKG/tether_remote_wasm_bg.wasm" | tr -d ' ') bytes of WebAssembly, $(wc -c < "$WEB_PKG/tether_h264_wasm_bg.wasm" | tr -d ' ') on demand"
fi

# The page, built by Vite into the folder the package bundles. Rebuilt when any file of the
# project (the WebAssembly module above included) is added, removed or changed, or the output is
# missing: the stamp holds a fingerprint of every input's path, size and modification time.
WEB_BUILD_STAMP="$BUILD_DIR/remote-web-page.stamp"
web_fingerprint() {
    (cd "$ROOT" && find Packages/TetherRemote/Web Packages/TetherWebShared Fleet/Web \
        \( -name node_modules -o -path Fleet/Web/dist \) -prune -o -type f ! -name .DS_Store -print0 \
        | LC_ALL=C sort -z | xargs -0 stat -f '%N %z %m' | shasum -a 256 | awk '{print $1}')
}
# Keep a receipt in each installation. Switching branches can change the manifest or
# lockfile without making it newer than node_modules. Check both before reusing the page.
export PATH="$NODE_DIR:$PATH"
for project in "$WEB_PROJECT" "$ROOT/Fleet/Web"; do
    (
        cd "$project"
        installed=node_modules/.tether-install
        inputs="$(shasum -a 256 package.json pnpm-lock.yaml)"
        if [[ ! -x node_modules/.bin/vite || ! -x node_modules/.bin/tsc \
            || ! -f "$installed" || "$(cat "$installed")" != "$inputs" ]]; then
            echo "==> pnpm install --frozen-lockfile (${project#"$ROOT"/})"
            pnpm install --frozen-lockfile
            printf '%s\n' "$inputs" > "$installed"
        fi
    )
done
fingerprint="$(web_fingerprint)"
if [[ -f "$WEB_OUT/index.html" && -s "$WEB_OUT/THIRD-PARTY-LICENSES.txt" \
    && -s "$WEB_OUT/dashboard/ui.js" && -s "$WEB_OUT/dashboard/ui.css" \
    && -s "$WEB_OUT/dashboard/theme.js" && -s "$WEB_OUT/dashboard/selectorReview.js" \
    && -s "$WEB_OUT/dashboard/THIRD-PARTY-LICENSES.txt" \
    && -f "$WEB_BUILD_STAMP" && "$(cat "$WEB_BUILD_STAMP")" == "$fingerprint" ]]; then
    echo "==> web client up to date"
else
    echo "==> vite build (web client, Node $("$NODE" --version))"
    rm -f "$WEB_BUILD_STAMP"
    (cd "$WEB_PROJECT" && pnpm run build)
    echo "$fingerprint" > "$WEB_BUILD_STAMP"
fi
