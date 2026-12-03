#!/bin/bash
# Photographs the demo's main window at a ladder of widths, one launch per width, to check how
# the panes and the title bar respond to resizing. Uses App/Scripts/snapshot.sh, so nothing
# touches the pointer or the keyboard.
#
#   App/Scripts/resize-ladder.sh <Tether.app> <output folder> [extra launch arguments...]
#
# Each width writes <width>.png (rendered in process), <width>.png.json (pane widths, toolbar
# items that overflowed) and, while the screen is unlocked, <width>-screen.png from
# `screencapture -l`, which shows materials and the toolbar exactly as on screen.
set -euo pipefail
app="$1"; out="$2"; shift 2
here="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$out"
for width in ${TETHER_LADDER:-1400 1100 900 760 640 560 1}; do
    TETHER_SCREENCAPTURE="${TETHER_SCREENCAPTURE:-1}" "$here/snapshot.sh" "$app" "$out/$width.png" \
        -DemoWindowSize "${width}x800" "$@" >/dev/null
    /usr/bin/python3 - "$out/$width.png.json" "$width" <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
panes = " | ".join(" ".join(f"{p['width']:.0f}{'(hidden)' if p['hidden'] else ''}" for p in split) for split in m["splitViews"])
print(f"asked {sys.argv[2]:>5}: window {m['width']:.0f}x{m['height']:.0f} (min {m['minWidth']:.0f})  panes [{panes}]  overflow: {', '.join(m['overflowed']) or '-'}")
PY
done
