#!/bin/bash
# Retakes App/Screenshots from the demo, whose made-up devices all show Lakeside (the sample app in
# Tools/LakesideDemo, pictured in App/DemoScreens), one background launch per shot, through
# App/Scripts/snapshot.sh: nothing touches the pointer or the keyboard. The screen must
# be unlocked, because the shots come from `screencapture -l`, which shows the window's
# materials and title bar as they are on screen.
#
#   App/Scripts/screenshots.sh <Tether.app> [output folder, default App/Screenshots]
#
# Shots are written as sRGB PNGs at 2x, two pixels to a point, which is what a Retina screen
# captures. Set TETHER_SHOT_SCALE=1 for 1x. A screen that captures fewer pixels than that fails
# the shot.
# The Agents pane prints the app's path, so run a copy at a neutral path such as
# /private/tmp/tether-shot-app/Tether.app rather than one under a home folder.
set -euo pipefail
app="$1"
here="$(cd "$(dirname "$0")" && pwd)"
out="${2:-$here/../Screenshots}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"

size="-DemoWindowSize 1200x760"
scale="${TETHER_SHOT_SCALE:-2}"
srgb="/System/Library/ColorSync/Profiles/sRGB Profile.icc"

shot() {
    local name="$1"; shift
    # Scroll bars only while scrolling, whatever this Mac is set to: with a mouse plugged in they
    # stay on screen and take room from the content. A launch argument, so nothing is saved.
    # The default theme unless the shot names one, whatever theme the Debug app has saved, and
    # English number and date formats, whatever this Mac's region; launch arguments again.
    local theme=(-DemoTheme system)
    [[ " $* " == *" -DemoTheme "* ]] && theme=()
    TETHER_SCREENCAPTURE=1 "$here/snapshot.sh" "$app" "$work/$name.png" \
        -AppleShowScrollBars WhenScrolling -AppleLocale en_US ${theme[@]+"${theme[@]}"} "$@" >/dev/null
    local source="$work/$name-screen.png"
    if [[ ! -f "$source" ]]; then
        echo "no screen capture for $name (is the screen locked?)" >&2
        return 1
    fi
    # A capture records the scale it was taken at as its resolution: 72 dpi is one pixel to a
    # point, 144 dpi two.
    local dpi width
    dpi=$(sips -g dpiWidth "$source" | awk '/dpiWidth/ {print int($2 + 0.5)}')
    width=$(sips -g pixelWidth "$source" | awk '/pixelWidth/ {print $2}')
    if ((dpi < 72 * scale)); then
        echo "$name was captured at $dpi dpi, too few pixels for ${scale}x" >&2
        return 1
    fi
    # A capture also carries the colour profile of the display it was taken on, which names that
    # display. The published image is converted to sRGB, so it looks the same and says nothing
    # about the screen.
    local convert=(--matchTo "$srgb")
    if ((dpi > 72 * scale)); then
        convert+=(-s dpiWidth $((72 * scale)) -s dpiHeight $((72 * scale))
            --resampleWidth $((width * 72 * scale / dpi)))
    fi
    sips "${convert[@]}" "$source" --out "$out/$name.png" >/dev/null
    echo "$out/$name.png"
}

# Main window, dark and light.
shot main-dark $size -DemoAppearance dark -DemoInspectorTab info
shot main-light $size -DemoAppearance light -DemoInspectorTab info
# Each inspector tab (info is above).
for tab in settings apps reports network build actions accessibility agent; do
    shot "inspector-$tab-dark" $size -DemoAppearance dark -DemoInspectorTab "$tab" -DemoNetworkMode proxy
done
# Settings: each pane in dark, one in light, the search narrowed to one pane, and pairing.
settings="-DemoOpenSettings YES -DemoSnapshotWindow settings"
# The Settings window restores the sidebar width it was last saved with on this Mac. Each launch
# is handed the width the app starts with instead, as a launch argument: nothing is saved.
sidebar=("-NSSplitView Subview Frames com_apple_SwiftUI_Settings_window, SidebarNavigationSplitView"
    '("0, 0, 224, 620, NO, NO", "224, 0, 676, 620, NO, NO")')
for pane in general appearance simulators capture agents; do
    shot "settings-$pane" -DemoAppearance dark $settings "${sidebar[@]}" -DemoSettingsTab "$pane"
done
shot settings-remote -DemoAppearance dark $settings "${sidebar[@]}" -DemoSettingsTab remote -DemoRemote on
shot settings-general-light -DemoAppearance light $settings "${sidebar[@]}" -DemoSettingsTab general
shot settings-search -DemoAppearance dark $settings "${sidebar[@]}" -DemoSettingsSearch "screenshot"
shot settings-pairing -DemoAppearance dark -DemoOpenSettings YES "${sidebar[@]}" -DemoSettingsTab remote \
    -DemoRemote pairing -DemoSnapshotWindow sheet -DemoSnapshotDelay 4
# The device canvas: four demo devices of different kinds side by side, the watch selected.
shot canvas-dark $size -DemoAppearance dark -DemoCanvas YES
shot canvas-light $size -DemoAppearance light -DemoCanvas YES
# The compact window.
shot compact-dark -DemoAppearance dark -DemoCompact YES
# Two themes besides System.
shot theme-nord $size -DemoTheme nord
shot theme-dracula $size -DemoTheme dracula
# The View Inspector on the demo's made-up screen, in 3D with a button selected.
views="-DemoOpenViewInspector YES -DemoSnapshotWindow views"
shot view-inspector-dark $size -DemoAppearance dark $views
shot view-inspector-light $size -DemoAppearance light $views
# Three widths from the resize ladder.
for width in 900 640 592; do
    shot "width-$width" -DemoWindowSize "${width}x760" -DemoAppearance dark
done
du -sh "$out"
