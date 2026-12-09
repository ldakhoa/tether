#!/bin/bash
# Build independent bin/ and web/ distributions in build/standalone.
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

if [[ "$mode" != --web-only ]]; then
    Scripts/build-core.sh "${binding_flags[@]+${binding_flags[@]}}"
    if [[ -d "$web_source" ]]; then
        Scripts/build-remote-core.sh --native-only "${binding_flags[@]+${binding_flags[@]}}"
    fi
    Scripts/build-sim-camera.sh
    Scripts/build-duo-angle-watcher.sh
    Scripts/build-android-agent.sh --optional

    jobs="${JOBS:-8}"
    daemon=(swift build --package-path Packages/TetherDaemon -c "$configuration" -j "$jobs" -Xswiftc -warnings-as-errors)
    recording=(swift build --package-path Packages/TetherRecording -c "$configuration" -j "$jobs")
    "${recording[@]}" --product tether-recording-inspect
    "${daemon[@]}" --product tether-daemon
    daemon_bin="$("${daemon[@]}" --show-bin-path)"
    recording_bin="$("${recording[@]}" --show-bin-path)"

    mkdir "$staging/bin"
    cp Core/build/{tether,tether-mcp} "$daemon_bin/tether-daemon" "$recording_bin/tether-recording-inspect" "$staging/bin/"
    cp Packages/TetherSimulator/SimCamera/build/TetherSimCamera.dylib \
       Packages/TetherSimulator/DuoAngleWatcher/build/TetherDuoAngleWatcher "$staging/bin/"
    android_agent=Packages/TetherAndroid/Agent/build/TetherAndroidAgent.dex
    if [[ -f "$android_agent" ]]; then
        cp "$android_agent" "$staging/bin/"
    fi
    for bundle in "$daemon_bin/"*.bundle; do
        name="$(basename "$bundle")"
        if [[ -d "$bundle" && "$name" != TetherRemote_TetherRemoteHost.bundle ]]; then
            ditto "$bundle" "$staging/bin/$name"
        fi
    done
fi

if [[ "$mode" != --cli-only && -d "$web_source" ]]; then
    Scripts/build-remote-core.sh --web-only
    ditto Packages/TetherRemote/Sources/TetherRemoteHost/Web "$staging/web"
fi

# Replace only the parts that were requested and built successfully.
for part in bin web; do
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
