#!/bin/bash
# Measures how smoothly the browser page shows a device's video: starts the demo host with moving
# pictures and a headless Chrome, runs the scenarios and prints the report. See
# Packages/TetherRemote/Web/README.md ("Measuring the stream").
#
#   Scripts/bench-web.sh                       build, run, print the report, save it under .reference/bench/
#   Scripts/bench-web.sh --out report.json     save it there
#   Scripts/bench-web.sh --help                every option
#   Scripts/bench-web.sh --build-only          build the page and the host, then stop
#   Scripts/bench-web.sh --standalone          measure the standalone daemon (tether-daemon --demo)
#   Scripts/bench-web.sh touch --simulator <udid> --seconds 600
#                                              measure browser input through to H.264 pixels
#                                              with the crypto fixture open (see the Web README)
#   Scripts/with-simulator.sh <udid> Scripts/heavy.sh --alone Scripts/bench-web.sh --simulator <udid>
#                                              measure a TetherTest- simulator instead of the demo host
#
# Needs a Node.js that runs TypeScript directly (22.18 or later; the page's tooling needs the
# same): the first of PATH's, Homebrew's and Volta's that is new enough, as
# Scripts/build-remote-core.sh finds one for Vite. Chrome is taken from TETHER_BENCH_CHROME, else
# /Applications/Google Chrome.app. Nothing is shown on screen.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

node_is_new_enough() {
    "$1" -e '
        const [major, minor] = process.versions.node.split(".").map(Number);
        process.exit((major === 22 && minor >= 18) || major > 22 ? 0 : 1);
    ' 2>/dev/null
}
NODE=""
for candidate in "$(command -v node || true)" /opt/homebrew/bin/node /usr/local/bin/node "$HOME/.volta/bin/node"; do
    if [[ -n "$candidate" && -x "$candidate" ]] && node_is_new_enough "$candidate"; then
        NODE="$candidate"
        break
    fi
done
if [[ -z "$NODE" ]]; then
    echo "error: the benchmark runs TypeScript with Node.js 22.18 or later; none was found on PATH or in Homebrew's folders. Install it (brew install node) or put one on PATH." >&2
    exit 1
fi

cd "$ROOT"
exec "$NODE" Packages/TetherRemote/Web/scripts/bench.ts "$@"
