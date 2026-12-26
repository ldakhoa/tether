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
# A command that has to wait says which command it waits for, from which checkout, for how long
# that has been running and how many others wait, so that whoever started it can do something
# else in the meantime.
#
# A command that is already inside the lock runs directly, so scripts may call this freely.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=lib/cargo-target.sh
source "$here/lib/cargo-target.sh"

lock="${TETHER_HEAVY_LOCK:-/tmp/tether-heavy.lock}"
# Who holds the lock: process, start time, checkout and command, a line each. Of the
# arguments only the subcommand of cargo, swift and make is kept, because the rest can hold anything.
holder="${TETHER_HEAVY_LOCK:-$HOME/Library/Caches/tether/heavy}.holder"

# Says on standard error what this command is about to wait for, if the lock is taken.
announce_wait() {
    local pid="" started="" checkout="" command="" others
    if /usr/bin/lockf -k -s -t 0 "$lock" true 2>/dev/null; then return; fi
    { read -r pid && read -r started && read -r checkout && read -r command; } 2>/dev/null <"$holder" || true
    # The holder is one of them. It may be gone by now, and then there may be none.
    others=$(($({ pgrep -f "^/usr/bin/lockf -k (-t 0 )?$lock " || true; } | wc -l) - 1))
    # A checkout with an older copy of this script does not say that it holds the lock.
    if [[ -n $command && $pid =~ ^[0-9]+$ && $started =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null; then
        echo "heavy.sh: waiting for \`$command\` in $checkout, running for $((($(date +%s) - started) / 60)) min." >&2
    else
        echo "heavy.sh: waiting for another build or test run." >&2
    fi
    if [ "$others" -gt 0 ]; then echo "heavy.sh: $others more in line." >&2; fi
}

if [ "${1:-}" = "--inside-lock" ]; then
    shift
    # This process becomes the command, so its number stays right until the lock is free again.
    { mkdir -p "$(dirname "$holder")" && printf '%s\n' "$$" "$(date +%s)" "$(basename "$(dirname "$here")")" \
        "${1##*/}$([[ ${1##*/} =~ ^(cargo|swift|make)$ && ${2:-} =~ ^[a-z][a-z-]*$ ]] && echo " $2")" >"$holder"; } 2>/dev/null || true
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

if [ "${#options[@]}" -eq 1 ]; then announce_wait; fi
export TETHER_HEAVY_HELD=1 TETHER_SHARED_TARGET
exec /usr/bin/lockf "${options[@]}" "$lock" "$here/heavy.sh" --inside-lock "$@"
