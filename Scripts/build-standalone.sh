#!/bin/bash
# Build independent bin/ (with driver/, the test runner's project) and web/ distributions in
# build/standalone. On Linux bin/ holds the host for Linux, its window and the command-line tools.
set -euo pipefail

cd "$(dirname "$0")/.."
export PATH="/opt/homebrew/bin:$HOME/.cargo/bin:$PATH"
configuration=release
binding_flags=()
mode=all
for option in "$@"; do
    case "$option" in
        --debug) configuration=debug; binding_flags=(--debug) ;;
        --cli-only|--web-only)
            [[ "$mode" == all ]] || { echo 'Choose one build mode.' >&2; exit 64; }
            mode="$option"
            ;;
        *) echo 'usage: Scripts/build-standalone.sh [--debug] [--cli-only | --web-only]' >&2; exit 64 ;;
    esac
done

web_source=Packages/TetherRemote/Web
if [[ "$mode" == --web-only && ! -d "$web_source" ]]; then
    echo "The browser sources are missing from this checkout." >&2
    exit 1
fi

mkdir -p build/standalone
staging="$(mktemp -d "$PWD/build/.standalone.XXXXXX")"
trap 'rm -rf "$staging"' EXIT

if [[ "$mode" != --web-only && "$(uname -s)" == Linux ]]; then
    flags=(--locked -j "${JOBS:-8}")
    if [[ "$configuration" == release ]]; then flags+=(--release); fi
    core_target="${CARGO_TARGET_DIR:-$PWD/Core/target}"
    window_target="${CARGO_TARGET_DIR:-$PWD/Linux/target}"
    (cd Core && cargo build "${flags[@]}" -p tether-cli -p tether-mcp -p tether-linux-host)
    (cd Linux && cargo build "${flags[@]}")
    mkdir "$staging/bin"
    cp "$core_target/$configuration/"{tether,tether-mcp,tether-linux-daemon} \
       "$window_target/$configuration/tether-window" "$staging/bin/"
    if [[ "$configuration" == release ]]; then strip --strip-debug "$staging/bin/"*; fi
elif [[ "$mode" != --web-only ]]; then
    source Scripts/lib/rust-bindings.sh
    Scripts/build-core.sh "${binding_flags[@]+${binding_flags[@]}}"
    # The remote Fleet client, built with the same flags and target as the tools above.
    TARGETS=("$MAC_TARGET")
    rust_setup "${binding_flags[0]:-}"
    rust_build -p tether-fleet
    install_helper "$MAC_TARGET" tether-fleet
    if [[ -d "$web_source" ]]; then
        Scripts/build-remote-core.sh --native-only "${binding_flags[@]+${binding_flags[@]}}"
    fi
    Scripts/build-sim-camera.sh
    Scripts/build-sim-sandbox.sh
    Scripts/build-view-probe.sh
    Scripts/build-duo-angle-watcher.sh
    Scripts/build-android-agent.sh --optional

    jobs="${JOBS:-8}"
    daemon=(swift build --package-path Packages/TetherDaemon --arch "$MAC_ARCH" -c "$configuration" -j "$jobs" -Xswiftc -warnings-as-errors)
    recording=(swift build --package-path Packages/TetherRecording --arch "$MAC_ARCH" -c "$configuration" -j "$jobs")
    "${recording[@]}" --product tether-recording-inspect
    "${daemon[@]}" --product tether-daemon
    daemon_bin="$("${daemon[@]}" --show-bin-path)"
    recording_bin="$("${recording[@]}" --show-bin-path)"

    mkdir "$staging/bin"
    if ! bash Tools/panel-preview/build.sh "$staging/bin/tether-panel-preview"; then
        rm -f "$staging/bin/tether-panel-preview"
        echo 'warning: CoreDevice preview unavailable; using devicectl' >&2
    fi
    cp Core/build/{tether,tether-mcp,tether-fleet} "$daemon_bin/tether-daemon" "$recording_bin/tether-recording-inspect" "$staging/bin/"
    cp Packages/TetherSimulator/SimCamera/build/TetherSimCamera.dylib \
       Packages/TetherSimulator/SimSandbox/build/TetherSimSandbox.dylib \
       Packages/TetherViewProbe/Probe/build/TetherViewProbe.dylib \
       Packages/TetherSimulator/DuoAngleWatcher/build/TetherDuoAngleWatcher "$staging/bin/"
    for helper in tether tether-mcp tether-fleet tether-daemon tether-recording-inspect TetherSimCamera.dylib TetherSimSandbox.dylib TetherViewProbe.dylib TetherDuoAngleWatcher; do
        lipo "$staging/bin/$helper" -verify_arch "$MAC_ARCH" || {
            echo "Missing $MAC_ARCH slice in $helper." >&2
            exit 1
        }
    done
    if [[ "$configuration" == release ]]; then
        # The linker records full object paths in the debug map, even with remapped sources.
        for helper in tether tether-mcp tether-fleet tether-daemon tether-recording-inspect; do
            strip -S "$staging/bin/$helper"
            codesign --force --sign - "$staging/bin/$helper"
        done
    fi
    android_agent=Packages/TetherAndroid/Agent/build/TetherAndroidAgent.dex
    if [[ -f "$android_agent" ]]; then
        cp "$android_agent" "$staging/bin/"
    else
        echo "warning: no $android_agent (needs an Android SDK and a JDK): Android emulator screens will be read with uiautomator, about 2 s a read" >&2
    fi
    for bundle in "$daemon_bin/"*.bundle; do
        name="$(basename "$bundle")"
        if [[ -d "$bundle" && "$name" != TetherRemote_TetherRemoteHost.bundle ]]; then
            ditto "$bundle" "$staging/bin/$name"
        fi
    done

    # The test runner's Xcode project, which tether serve builds (from a copy in its state folder)
    # to control a real iPhone or iPad named to `tether control on`. Laid out as in the package,
    # because the project reaches ../Sources/TetherPhysical/Driver/DriverWire.swift.
    physical=Packages/TetherPhysical
    mkdir -p "$staging/driver/Driver" "$staging/driver/Sources/TetherPhysical/Driver"
    rsync -a --exclude xcuserdata --exclude build --exclude .DS_Store --exclude .gitignore \
        "$physical/Driver/" "$staging/driver/Driver/"
    cp "$physical/Sources/TetherPhysical/Driver/DriverWire.swift" "$staging/driver/Sources/TetherPhysical/Driver/"
fi

if [[ "$mode" != --cli-only && -d "$web_source" ]]; then
    Scripts/build-remote-core.sh --web-only
    cp -R Packages/TetherRemote/Sources/TetherRemoteHost/Web "$staging/web"
fi

# Replace only the parts that were requested and built successfully.
for part in bin driver web; do
    if [[ -d "$staging/$part" ]]; then
        rm -rf "build/standalone/$part"
        mv "$staging/$part" build/standalone/
        echo "Built build/standalone/$part"
    fi
done

cat <<'USAGE'
  build/standalone/bin/tether serve --no-web      # CLI and MCP
  build/standalone/bin/tether serve               # also serve adjacent web/
  build/standalone/bin/tether serve --web-api-only # for a separate web server
USAGE
