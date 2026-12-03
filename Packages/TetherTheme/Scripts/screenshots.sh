#!/bin/bash
# Captures the demo's settings pane and mock window under several themes into Screenshots/.
# The demo never activates or comes to the front; windows are captured by id with `screencapture -l`.
#
#   Packages/TetherTheme/Scripts/screenshots.sh [name view theme appearance [extra args...]]
#
# With no arguments it captures the standard set below.
set -euo pipefail
package="$(cd "$(dirname "$0")/.." && pwd)"
cd "$package"
swift build --product tether-theme-demo >/dev/null
demo="$(swift build --show-bin-path)/tether-theme-demo"
mkdir -p Screenshots

capture() {
    local name="$1" view="$2" theme="$3" appearance="$4"
    shift 4
    local out
    out="$(mktemp)"
    "$demo" --view "$view" --theme "$theme" --appearance "$appearance" "$@" >"$out" 2>/dev/null &
    local pid=$!
    local id=""
    for _ in $(seq 1 50); do
        id="$(sed -n 's/^WINDOW_ID=//p' "$out")"
        [ -n "$id" ] && break
        sleep 0.2
    done
    if [ -n "$id" ]; then
        sleep 0.4
        screencapture -x -o -l "$id" "Screenshots/$name.png"
        echo "Screenshots/$name.png"
    else
        echo "no window for $name" >&2
    fi
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    rm -f "$out"
}

if [ $# -ge 4 ]; then
    capture "$@"
    exit 0
fi

capture settings-light settings system light
capture settings-dark settings system dark
capture settings-narrow-dark settings rose-pine-moon dark --width 400
capture window-system-light window system light
capture window-rose-pine-main window rose-pine dark
capture window-rose-pine-moon window rose-pine-moon dark
capture window-rose-pine-dawn window rose-pine light
capture window-dracula window dracula dark
capture window-tokyo-night window tokyo-night dark
capture window-vercel-dark window vercel dark
capture window-solarized-light window solarized light
capture window-github-light window github light
capture window-catppuccin-light window catppuccin light
