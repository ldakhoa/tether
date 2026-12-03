#!/bin/bash
# Launches the demo app in the background, lets it render one window to a PNG (with a JSON of
# pane widths and toolbar overflow beside it), and waits for it to quit. Never touches the
# pointer or the keyboard, never activates the app, and quits only the instance it started.
#
#   App/Scripts/snapshot.sh <Tether.app> <out.png> [launch arguments...]
#
# Example:
#   App/Scripts/snapshot.sh "$APP" /tmp/main.png -DemoWindowSize 900x700 -DemoAppearance dark
#
# Set TETHER_SCREENCAPTURE=1 to also try `screencapture -l` on the window while it is still up
# (works only while the screen is unlocked); that image is written to <out>-screen.png.
set -euo pipefail

app="$1"; out="$2"; shift 2
mkdir -p "$(dirname "$out")"
rm -f "$out" "$out.json" "${out%.png}-screen.png"
token="snapshot-$$-$RANDOM"

open -g -n "$app" --args --demo -DemoSnapshot "$out" -DemoSnapshotToken "$token" "$@"

pid=""
for _ in $(seq 1 50); do
    pid="$(pgrep -f -- "-DemoSnapshotToken $token" || true)"
    [ -n "$pid" ] && break
    sleep 0.2
done
if [ -z "$pid" ]; then
    echo "snapshot.sh: the app did not start" >&2
    exit 1
fi

captured=0
for _ in $(seq 1 150); do
    if ! kill -0 "$pid" 2>/dev/null; then break; fi
    if [ "$captured" = 0 ] && [ -f "$out.json" ] && [ "${TETHER_SCREENCAPTURE:-0}" = 1 ]; then
        captured=1
        number="$(/usr/bin/python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["windowNumber"])' "$out.json")"
        screencapture -x -o -l "$number" "${out%.png}-screen.png" 2>/dev/null || echo "snapshot.sh: screencapture failed (screen locked?)" >&2
    fi
    sleep 0.2
done
if kill -0 "$pid" 2>/dev/null; then
    echo "snapshot.sh: the app did not quit; stopping pid $pid" >&2
    kill "$pid" 2>/dev/null || true
    sleep 1
    kill -9 "$pid" 2>/dev/null || true
fi
[ -f "$out" ] || { echo "snapshot.sh: no image written" >&2; exit 1; }
echo "$out"
