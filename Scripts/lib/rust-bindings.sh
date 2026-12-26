# Shared by Scripts/build-core.sh and Scripts/build-remote-core.sh, which source it: builds Rust
# crates of the Core workspace for Apple targets and turns one of them, a UniFFI crate, into an
# XCFramework and a Swift bindings file inside a Swift package.
#
# A script sources this file and calls these functions in this order:
#
#   rust_setup "${1:-}"              profile (`--debug` or release), toolchain and environment
#   rust_build <cargo package flags> builds for every target in TARGETS, and the bindings generator
#   update_bindings                  XCFramework and Swift file, when a library changed
#
# with these variables set first:
#
#   TARGETS         Rust targets to build; the XCFramework gets one slice for each
#   PACKAGE         folder of the Swift package that receives the XCFramework and the Swift file
#   CRATE           the UniFFI crate, a folder of Core/crates
#   RUST_MODULE     name of the XCFramework and of the C module in it
#   SWIFT_MODULE    name of the package's target that holds the generated Swift file
#   STAMP_NAME      Core/build/<STAMP_NAME>.<profile>.stamp records the last generation
#   HEADERS_SUBDIR  folder for the headers inside each slice's Headers; empty for none
#
# With TETHER_RUST_FAST=1 a release build stays optimized but skips whole-program optimization,
# which takes most of the build after every change. `make` and the Xcode projects' Debug builds set
# it. What people install is built without it.
#
# Not for running on its own. Written for the bash 3.2 that macOS ships.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
CORE="$ROOT/Core"
# Finished helpers and the stamps of generated bindings.
BUILD_DIR="$CORE/build"

# Xcode's pre-build phase and standalone's native and web steps normally call
# the build scripts again. Only CI supplies a fingerprint for a prepared tree.
use_ci_bindings() {
    if [[ -n "${TETHER_CI_BINDINGS:-}" ]]; then
        if [[ -n "${1:-}" || "$MAC_ARCH" != arm64 ]]; then
            echo "Prepared bindings require an arm64 Release build." >&2
            exit 64
        fi
        cd "$ROOT" || exit 1
        exec python3 -B Scripts/ci/bindings.py verify
    fi
}

MAC_ARCH="${TETHER_MAC_ARCH:-$(uname -m)}"
case "$MAC_ARCH" in
    arm64) MAC_TARGET=aarch64-apple-darwin; SIM_TARGET=aarch64-apple-ios-sim ;;
    x86_64) MAC_TARGET=x86_64-apple-darwin; SIM_TARGET=x86_64-apple-ios ;;
    *) echo 'Unsupported Mac architecture. Use arm64 or x86_64.' >&2; exit 64 ;;
esac

# Reads the script's first argument and prepares the environment cargo builds in.
rust_setup() {
    # shellcheck source=cargo-target.sh
    source "$ROOT/Scripts/lib/cargo-target.sh"
    PROFILE="release"
    CARGO_PROFILE_FLAG="--release"
    if [[ "${1:-}" == "--debug" ]]; then
        PROFILE="debug"
        CARGO_PROFILE_FLAG=""
    elif [[ "${TETHER_RUST_FAST:-}" == 1 ]]; then
        export CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-off}"
        export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-16}"
    fi

    export PATH="$HOME/.cargo/bin:$PATH"
    # Match the Swift packages' platforms so the linker sees one deployment target per slice.
    export MACOSX_DEPLOYMENT_TARGET="26.0"
    if [[ " ${TARGETS[*]} " == *-apple-ios* ]]; then
        export IPHONEOS_DEPLOYMENT_TARGET="26.0"
    fi

    # Keep this Mac's folders out of the binaries: panic messages and debug information name
    # source files by path, and those would otherwise start with the builder's home folder.
    RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME/.cargo=/cargo"
    RUSTFLAGS="$RUSTFLAGS --remap-path-prefix=$HOME/.rustup=/rustup"
    export RUSTFLAGS

    command -v cargo >/dev/null || { echo "error: cargo not found; install Rust with rustup." >&2; exit 1; }
    mkdir -p "$BUILD_DIR"
}

# Where cargo leaves a product (a library or an executable) built for a target.
rust_product() {  # <target> <file name>
    echo "$CARGO_TARGET_DIR/$1/$PROFILE/$2"
}

# Builds the packages named by the arguments (`-p <name>`...) for every target, and the
# bindings generator for this Mac.
rust_build() {
    local target installed
    if command -v rustup >/dev/null; then
        installed="$(rustup target list --installed)"
        for target in "${TARGETS[@]}"; do
            if ! grep -qx "$target" <<<"$installed"; then
                echo "error: the $target target is missing; run: rustup target add $target" >&2
                exit 1
            fi
        done
    fi
    for target in "${TARGETS[@]}"; do
        echo "==> cargo build ($PROFILE, $target)"
        # shellcheck disable=SC2086
        cargo build --manifest-path "$CORE/Cargo.toml" --target "$target" $CARGO_PROFILE_FLAG "$@"
    done
    cargo build --manifest-path "$CORE/Cargo.toml" -p uniffi-bindgen-swift --quiet
}

# Copies a built executable to Core/build when it changed, so that the copy's modification time
# means something to Xcode.
install_helper() {  # <target> <name>
    local source
    source="$(rust_product "$1" "$2")"
    if ! cmp -s "$source" "$BUILD_DIR/$2"; then
        echo "==> Core/build/$2"
        cp -f "$source" "$BUILD_DIR/$2.tmp"
        mv -f "$BUILD_DIR/$2.tmp" "$BUILD_DIR/$2"
    fi
}

# Generates the Swift bindings and the XCFramework when a library is newer than what was made
# from it last time, or the profile changed.
update_bindings() {
    local library_name="lib${CRATE//-/_}.a"
    local xcframework="$PACKAGE/Frameworks/$RUST_MODULE.xcframework"
    local swift_file="$PACKAGE/Sources/$SWIFT_MODULE/$SWIFT_MODULE.swift"
    local stamp="$BUILD_DIR/$STAMP_NAME.$PROFILE.stamp"
    local bindgen="$CARGO_TARGET_DIR/debug/uniffi-bindgen-swift"
    local headers="${HEADERS_SUBDIR:+$HEADERS_SUBDIR/}"
    # Cargo keeps the libraries of both kinds of release build and switches between them without
    # giving them a new date, so the stamp says which one the XCFramework holds.
    local contents="${TARGETS[*]} lto=${CARGO_PROFILE_RELEASE_LTO:-}"
    local target up_to_date=1

    # The generator writes the same bindings from any slice; read the first target's library.
    local first_library
    first_library="$(rust_product "${TARGETS[0]}" "$library_name")"

    local slices=("$xcframework"/*/)
    [[ -f "$stamp" && "$(<"$stamp")" == "$contents" && -f "$swift_file" && -f "${slices[0]}Headers/${headers}module.modulemap" ]] || up_to_date=0
    for target in "${TARGETS[@]}"; do
        [[ "$stamp" -nt "$(rust_product "$target" "$library_name")" ]] || up_to_date=0
    done
    if [[ $up_to_date == 1 ]]; then
        echo "==> ${STAMP_NAME//-/ } up to date"
        return
    fi
    rm -f "$BUILD_DIR/$STAMP_NAME".*.stamp

    GENERATED="$(mktemp -d "${TMPDIR:-/tmp}/tether-$STAMP_NAME.XXXXXX")"
    trap 'rm -rf "$GENERATED"' EXIT

    echo "==> Swift bindings"
    mkdir -p "$GENERATED/swift" "$GENERATED/headers/$headers" "$PACKAGE/Frameworks" "$(dirname "$swift_file")"
    (
        cd "$CORE"  # the generator reads cargo metadata to find uniffi.toml
        "$bindgen" --swift-sources "$first_library" "$GENERATED/swift"
        "$bindgen" --headers "$first_library" "$GENERATED/headers/$headers"
        "$bindgen" --modulemap --module-name "$RUST_MODULE" --modulemap-filename module.modulemap \
            "$first_library" "$GENERATED/headers/$headers"
    )
    # The generated file is not ours to lint; keep the warnings it would raise in Swift 6 out of
    # the package's build log by marking it as generated.
    {
        echo "// Generated by Scripts/$(basename "$0") from Core/crates/$CRATE. Do not edit."
        cat "$GENERATED/swift/$SWIFT_MODULE.swift"
    } > "$swift_file.tmp"
    mv -f "$swift_file.tmp" "$swift_file"

    echo "==> $RUST_MODULE.xcframework"
    local arguments=()
    for target in "${TARGETS[@]}"; do
        arguments+=(-library "$(rust_product "$target" "$library_name")" -headers "$GENERATED/headers")
    done
    rm -rf "$xcframework"
    xcodebuild -create-xcframework "${arguments[@]}" -output "$xcframework" >/dev/null
    printf '%s\n' "$contents" > "$stamp"
    echo "==> done"
}
