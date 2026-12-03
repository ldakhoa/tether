#!/bin/bash
# Runs one heavy command at a time across every agent and terminal working in this checkout,
# at low priority, so the Mac stays usable while several of them build and test.
#
#   Scripts/heavy.sh swift build -j 8
#   Scripts/heavy.sh cargo test -j 8
#   Scripts/heavy.sh xcodebuild -jobs 8 ...
#   Scripts/heavy.sh xcrun simctl bootstatus <udid> -b
#
# Wrap builds, test runs and simulator boots. Do not wrap anything that keeps running (a server,
# the app, a log stream): it would hold the lock and stop everyone else.
#
# A command that is already inside the lock runs directly, so scripts may call this freely.
set -euo pipefail

if [ "$#" -eq 0 ]; then
    echo "usage: Scripts/heavy.sh command [arguments...]" >&2
    exit 64
fi

if [ "${TETHER_HEAVY_HELD:-}" = "1" ]; then
    exec "$@"
fi

lock="${TETHER_HEAVY_LOCK:-/tmp/tether-heavy.lock}"
export TETHER_HEAVY_HELD=1
exec /usr/bin/lockf -k "$lock" nice -n 10 "$@"
