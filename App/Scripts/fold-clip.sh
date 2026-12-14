#!/bin/bash
# Records the demo's iPhone Duo, showing Lakeside, unfolding and folding in the main window: launches the demo app in
# the background with `-DemoDuo YES -DemoFoldClip`, which writes every frame of the window as a PNG
# at 2x (sRGB, 30 frames a second of the fold) with timing.txt beside them, then quits. Never
# touches the pointer or the keyboard, never activates the app, and quits only the instance it
# started.
#
#   App/Scripts/fold-clip.sh <Tether.app> <out folder> [launch arguments...]
#
# The window is dark and 1200x760 points, as main-dark.png in App/Screenshots. The Duo is drawn
# with Xcode's model of it, read from the Xcode that `xcode-select -p` (or DEVELOPER_DIR) names;
# without one the app gives up and writes error.txt. The screen must be unlocked: the frames are
# the window as the window server composites it. The Agents pane prints the app's path, so run a
# copy at a neutral path such as /private/tmp/tether-shot-app/Tether.app.
#
# App/Screenshots/duo-fold.webp is those frames at 1800 pixels wide, 33 ms each, put together with
# Homebrew's ffmpeg and webp:
#
#   ffmpeg -i <out folder>/frame-%04d.png -vf scale=1800:-1:flags=lanczos <small>/frame-%04d.png
#   img2webp -loop 0 -lossy -q 70 -m 6 -d 33 <small>/frame-*.png -o App/Screenshots/duo-fold.webp
set -euo pipefail

app="$1"; out="$2"; shift 2
mkdir -p "$out"
rm -f "$out"/frame-*.png "$out/timing.txt" "$out/error.txt"
token="foldclip-$$-$RANDOM"

open -g -n "$app" --args --demo -DemoFoldClip "$out" -DemoSnapshotToken "$token" \
    -DemoDuo YES -DemoSelect "iPhone Duo" -DemoWindowSize 1200x760 -DemoAppearance dark \
    -DemoInspectorTab info -AppleShowScrollBars WhenScrolling -DemoTheme system -AppleLocale en_US "$@"

pid=""
for _ in $(seq 1 50); do
    pid="$(pgrep -f -- "-DemoSnapshotToken $token" || true)"
    [ -n "$pid" ] && break
    sleep 0.2
done
if [ -z "$pid" ]; then
    echo "fold-clip.sh: the app did not start" >&2
    exit 1
fi

# Up to ten minutes: each frame waits for the window server before it is captured.
for _ in $(seq 1 3000); do
    if ! kill -0 "$pid" 2>/dev/null; then break; fi
    sleep 0.2
done
if kill -0 "$pid" 2>/dev/null; then
    echo "fold-clip.sh: the app did not quit; stopping pid $pid" >&2
    kill "$pid" 2>/dev/null || true
    sleep 1
    kill -9 "$pid" 2>/dev/null || true
fi
if [ -f "$out/error.txt" ]; then
    echo "fold-clip.sh: $(cat "$out/error.txt")" >&2
    exit 1
fi
[ -f "$out/timing.txt" ] || { echo "fold-clip.sh: no timing.txt written" >&2; exit 1; }
frames=$(find "$out" -maxdepth 1 -name 'frame-*.png' | wc -l | tr -d ' ')
echo "$out: $frames frames"
