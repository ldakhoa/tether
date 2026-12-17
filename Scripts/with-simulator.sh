#!/bin/bash
# Boots test simulators, runs one command against them, and shuts them down again. A machine-wide
# slot is held for the whole time, so agents and terminals working in this checkout never boot
# more simulators than the Mac has memory for.
#
#   Scripts/with-simulator.sh [--shared] <udid>[,<udid>...] command [arguments...]
#
# A session runs alone unless it says --shared. Two shared sessions may run side by side
# (TETHER_SIM_SLOTS changes how many), each on devices of its own: use it for checks that pass or
# fail. Leave it out for anything that measures time, which a second simulator would disturb.
#
#   Scripts/with-simulator.sh "$UDID" swift test --filter LiveTests
#   Scripts/with-simulator.sh "$PHONE,$TARGET" ./my-session.sh
#   Scripts/with-simulator.sh --shared "$UDID" ./my-check.sh
#
# The command gets the list in TETHER_SIM_UDIDS. Put a longer session in a script and pass that.
# Keep sessions short and do not idle inside one: everyone else waits for the slot.
#
# Only devices whose name starts with "TetherTest-" are accepted, so a person's own simulators are
# never booted or shut down by this script. When a session starts and when it ends, every booted
# "TetherTest-" device that no other session holds is shut down, which also clears what a killed
# session left behind.
#
# Build first with Scripts/heavy.sh, then run here. Do not call this from inside heavy.sh: the
# two locks are always taken in the order simulator slot, then heavy.
set -euo pipefail

prefix="TetherTest-"

usage() {
    echo "usage: Scripts/with-simulator.sh [--shared] <udid>[,<udid>...] command [arguments...]" >&2
    exit 64
}

here="$(cd "$(dirname "$0")" && pwd)"

inside=0
if [ "${1:-}" = "--inside-slot" ]; then
    inside=1
    shift
fi
shared=0
if [ "${1:-}" = "--shared" ]; then
    shared=1
    shift
fi

[ "$#" -ge 2 ] || usage
devices="$1"
shift

if [ "$inside" -eq 0 ]; then
    if [ "${TETHER_HEAVY_HELD:-}" = "1" ]; then
        echo "with-simulator.sh must not run inside heavy.sh. Build first, then run the session." >&2
        exit 64
    fi
    if [ "${TETHER_SIM_HELD:-}" = "1" ]; then
        echo "Already inside a simulator session. Name every device in one call instead of nesting." >&2
        exit 64
    fi
    export TETHER_SIM_HELD=1
    if [ "$shared" -eq 1 ]; then
        exec /usr/bin/python3 -I "$here/lib/simulator-slot.py" shared "$devices" \
            "$here/with-simulator.sh" --inside-slot --shared "$devices" "$@"
    fi
    exec /usr/bin/python3 -I "$here/lib/simulator-slot.py" alone \
        "$here/with-simulator.sh" --inside-slot "$devices" "$@"
fi

# Prints "udid<TAB>state<TAB>name" for every simulator.
all_devices() {
    xcrun simctl list devices -j | /usr/bin/python3 -I -c '
import json, sys
for runtime in json.load(sys.stdin)["devices"].values():
    for device in runtime:
        print(device["udid"], device["state"], device["name"], sep="\t")'
}

# Shuts down one device unless another session holds it. The session's own devices are locked by
# the process that started this script, so they are named separately.
shutdown_device() {
    case ",$devices," in
        *",$1,"*) xcrun simctl shutdown "$1" >/dev/null 2>&1 || true ;;
        *)
            /usr/bin/lockf -k -s -t 0 "${TETHER_SIM_LOCK:-/tmp/tether-simulator.lock}.$1" \
                xcrun simctl shutdown "$1" >/dev/null 2>&1 || true
            ;;
    esac
}

shutdown_test_devices() {
    all_devices | while IFS=$'\t' read -r udid state name; do
        case "$name" in
            "$prefix"*)
                if [ "$state" != "Shutdown" ]; then
                    shutdown_device "$udid"
                fi
                ;;
        esac
    done
}

IFS=',' read -r -a wanted <<< "$devices"
listing="$(all_devices)"
for udid in "${wanted[@]}"; do
    name="$(printf '%s\n' "$listing" | awk -F'\t' -v u="$udid" '$1 == u { print $3 }')"
    if [ -z "$name" ]; then
        echo "No simulator with the identifier $udid." >&2
        exit 66
    fi
    case "$name" in
        "$prefix"*) ;;
        *)
            echo "\"$name\" is not a test device. Create one whose name starts with $prefix and use that." >&2
            exit 65
            ;;
    esac
done

trap shutdown_test_devices EXIT
trap 'exit 143' TERM
trap 'exit 130' INT

shutdown_test_devices
# A booting simulator needs a few gigabytes, so wait for memory pressure to ease first: up to
# five minutes while macOS reports a warning (heavy.sh does the waiting).
for udid in "${wanted[@]}"; do
    TETHER_HEAVY_WAIT_LEVEL="${TETHER_SIM_WAIT_LEVEL:-2}" TETHER_HEAVY_WAIT_SECONDS="${TETHER_SIM_WAIT_SECONDS:-300}" \
        "$here/heavy.sh" xcrun simctl bootstatus "$udid" -b >/dev/null
done

export TETHER_SIM_UDIDS="$devices"
"$@"
