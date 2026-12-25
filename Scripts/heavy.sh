#!/bin/bash
# Runs one heavy command at a time across every agent and terminal working in this checkout,
# at low priority, so the Mac stays usable while several of them build and test.
#
#   Scripts/heavy.sh swift build -j 8
#   Scripts/heavy.sh cargo test -j 8
#   Scripts/heavy.sh xcodebuild -jobs 8 ...
#   Scripts/heavy.sh --try make test-core    # optional check, exit 75 if the Mac is busy
#
# Wrap builds and test runs. Do not wrap anything that keeps running (a server, the app, a log
# stream): it would hold the lock and stop everyone else. Simulators are booted through
# Scripts/with-simulator.sh, which calls this script for the boot.
#
# Before the command starts, the script waits while macOS reports memory pressure at or above
# TETHER_HEAVY_WAIT_LEVEL (2 is warning, 4 is critical; the default is 4), for at most
# TETHER_HEAVY_WAIT_SECONDS (default 600), then runs the command anyway.
#
# When less than TETHER_HEAVY_FREE_GB (default 30, 0 for never) is free on the disk, the script
# first makes room in the Cargo cache that the checkouts share (Scripts/trim-cargo-cache.py).
#
# A command that is already inside the lock runs directly, so scripts may call this freely.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=lib/cargo-target.sh
source "$here/lib/cargo-target.sh"

if [ "${1:-}" = "--inside-lock" ]; then
    shift
    level="${TETHER_HEAVY_WAIT_LEVEL:-4}"
    limit="${TETHER_HEAVY_WAIT_SECONDS:-600}"
    waited=0
    while [ "$(sysctl -n kern.memorystatus_vm_pressure_level 2>/dev/null || echo 1)" -ge "$level" ] \
        && [ "$waited" -lt "$limit" ]; do
        if [ "$waited" -eq 0 ]; then
            echo "heavy.sh: the Mac is short of memory; waiting up to ${limit} s before starting." >&2
        fi
        sleep 5
        waited=$((waited + 5))
    done
    if [ "$(df -g "$HOME" | awk 'END { print $4 }')" -lt "${TETHER_HEAVY_FREE_GB:-30}" ]; then
        nice -n 10 "$here/trim-cargo-cache.py" --automatic >&2 || true
    fi
    # Hosted Fleet tests run the hub, daemon and lease monitor under this
    # lock. Inherit runner priority so a busy guest does not get a ten-point
    # advantage over the processes responsible for enforcing its lease.
    if [[ ${TETHER_HEAVY_INHERIT_PRIORITY:-0} == 1 && ${GITHUB_ACTIONS:-} == true &&
          ${RUNNER_ENVIRONMENT:-} == github-hosted ]]; then
        echo "heavy.sh: inheriting GitHub runner priority inside the lock." >&2
        exec "$@"
    fi
    exec nice -n 10 "$@"
fi

options=(-k)
if [[ ${1:-} == --try ]]; then
    shift
    options+=(-t 0)
fi

if [ "$#" -eq 0 ]; then
    echo "usage: Scripts/heavy.sh [--try] command [arguments...]" >&2
    exit 64
fi

if [[ "${1##*/}" == cargo && "${2:-}" == clean && "${CARGO_TARGET_DIR%/}" == "$TETHER_SHARED_TARGET" ]]; then
    echo "Refusing to clean the shared Tether Cargo cache." >&2
    exit 64
fi

if [ "${TETHER_HEAVY_HELD:-}" = "1" ]; then
    exec "$@"
fi

export TETHER_HEAVY_HELD=1 TETHER_SHARED_TARGET
exec /usr/bin/lockf "${options[@]}" "${TETHER_HEAVY_LOCK:-/tmp/tether-heavy.lock}" "$here/heavy.sh" --inside-lock "$@"
