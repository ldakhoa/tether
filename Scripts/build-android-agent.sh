#!/bin/bash
# Builds the on-device Android mirroring and input agent (TetherAndroidAgent.dex) that Tether
# runs over adb on physical Android devices (and emulators without gRPC) for 60 fps H.264
# mirroring and multi-touch input.
#
#   Scripts/build-android-agent.sh                 build when a source changed
#   Scripts/build-android-agent.sh --force         build anyway
#   Scripts/build-android-agent.sh --optional      exit 0 if JDK or Android SDK is not installed
#
# Produces (gitignored):
#   Packages/TetherAndroid/Agent/build/TetherAndroidAgent.dex
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
AGENT="$ROOT/Packages/TetherAndroid/Agent"
sources=("$AGENT"/src/dev/tether/agent/*.java)
OUTPUT_DIR="$AGENT/build"
OUTPUT="$OUTPUT_DIR/TetherAndroidAgent.dex"

force=0
optional=0
for arg in "$@"; do
    case "$arg" in
        --force) force=1 ;;
        --optional) optional=1 ;;
    esac
done

inputs=("${sources[@]}" "$0")
if [[ "$force" == 0 && -f "$OUTPUT" ]]; then
    stale=0
    for input in "${inputs[@]}"; do
        if [[ "$input" -nt "$OUTPUT" ]]; then stale=1; fi
    done
    if [[ "$stale" == 0 ]]; then
        exit 0
    fi
fi

# Find an Android SDK with platforms/android-* and build-tools/*/d8.
sdk=""
for candidate in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "$HOME/Library/Android/sdk"; do
    if [[ -n "$candidate" && -d "$candidate/platforms" && -d "$candidate/build-tools" ]]; then
        sdk="$candidate"
        break
    fi
done

android_jar=""
d8_bin=""
if [[ -n "$sdk" ]]; then
    android_jar="$(ls -1 "$sdk"/platforms/android-*/android.jar 2>/dev/null | sort -V | tail -n 1 || true)"
    d8_bin="$(ls -1 "$sdk"/build-tools/*/d8 2>/dev/null | sort -V | tail -n 1 || true)"
fi

# Find an arm64/runnable javac + java.
java_home=""
for candidate in \
    "${JAVA_HOME:-}" \
    /opt/homebrew/opt/openjdk@17 \
    /opt/homebrew/opt/openjdk@21 \
    /opt/homebrew/opt/openjdk \
    /opt/homebrew/opt/openjdk@11 \
    /Library/Java/JavaVirtualMachines/*/Contents/Home; do
    if [[ -n "$candidate" && -x "$candidate/bin/javac" ]] && "$candidate/bin/javac" -version >/dev/null 2>&1; then
        java_home="$candidate"
        break
    fi
done

if [[ -z "$android_jar" || -z "$d8_bin" || -z "$java_home" ]]; then
    if [[ "$optional" == 1 ]]; then
        echo "note: skipping TetherAndroidAgent.dex (Android SDK or JDK not available on this Mac)" >&2
        exit 0
    fi
    echo "error: building TetherAndroidAgent.dex needs an Android SDK (platforms + build-tools) and a working JDK." >&2
    exit 1
fi

classes="$OUTPUT_DIR/classes"
rm -rf "$classes"
mkdir -p "$classes" "$OUTPUT_DIR"

echo "==> TetherAndroidAgent.dex (Android API $(basename "$(dirname "$android_jar")"))"
JAVA_HOME="$java_home" "$java_home/bin/javac" \
    --release 8 \
    -Xlint:all,-deprecation \
    -cp "$android_jar" \
    -d "$classes" \
    "${sources[@]}"

JAVA_HOME="$java_home" "$d8_bin" \
    --min-api 26 \
    --lib "$android_jar" \
    --output "$OUTPUT_DIR" \
    "$classes"/dev/tether/agent/*.class

mv -f "$OUTPUT_DIR/classes.dex" "$OUTPUT"
rm -rf "$classes"
