#!/bin/bash
# Retakes App/Screenshots from the demo (demo devices only), one background launch per shot,
# through App/Scripts/snapshot.sh: nothing touches the pointer or the keyboard. The screen must
# be unlocked, because the shots come from `screencapture -l`, which shows the window's
# materials and title bar as they are on screen.
#
#   App/Scripts/screenshots.sh <Tether.app> [output folder, default App/Screenshots]
#
# Shots are scaled to 1x and written as PNGs.
set -euo pipefail
app="$1"
here="$(cd "$(dirname "$0")" && pwd)"
out="${2:-$here/../Screenshots}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"

size="-DemoWindowSize 1200x760"

shot() {
    local name="$1"; shift
    TETHER_SCREENCAPTURE=1 "$here/snapshot.sh" "$app" "$work/$name.png" "$@" >/dev/null
    local source="$work/$name-screen.png"
    if [[ ! -f "$source" ]]; then
        echo "no screen capture for $name (is the screen locked?)" >&2
        return 1
    fi
    # Half the pixels of a Retina capture: 1x.
    local width
    width=$(sips -g pixelWidth "$source" | awk '/pixelWidth/ {print $2}')
    sips --resampleWidth $((width / 2)) "$source" --out "$out/$name.png" >/dev/null
    echo "$out/$name.png"
}

# Main window, dark and light.
shot main-dark $size -DemoAppearance dark -DemoInspectorTab info
shot main-light $size -DemoAppearance light -DemoInspectorTab info
# Each inspector tab (info is above).
for tab in settings apps reports network build agent; do
    shot "inspector-$tab-dark" $size -DemoAppearance dark -DemoInspectorTab "$tab"
done
# Settings, each tab.
for tab in general appearance capture mcp; do
    shot "settings-$tab" -DemoAppearance dark -DemoOpenSettings YES -DemoSnapshotWindow settings -DemoSettingsTab "$tab"
done
# The compact window.
shot compact-dark -DemoAppearance dark -DemoCompact YES
# Two themes besides System.
shot theme-nord $size -DemoTheme nord
shot theme-dracula $size -DemoTheme dracula
# Three widths from the resize ladder.
for width in 900 640 543; do
    shot "width-$width" -DemoWindowSize "${width}x760" -DemoAppearance dark
done
du -sh "$out"
