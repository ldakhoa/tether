#!/bin/bash
# Boots one test Android emulator without a window, runs one command against it, and stops the
# emulator again. It holds the same machine-wide slot as Scripts/with-simulator.sh for the whole
# time, so agents and terminals working in this checkout never run an emulator next to a set of
# booted simulators: both need gigabytes, and together they run the Mac out of memory.
#
#   Scripts/with-emulator.sh <avd> command [arguments...]
#   Scripts/with-emulator.sh --no-boot <avd> command [arguments...]
#
#   Scripts/with-emulator.sh TetherTest-Android swift test --filter AndroidLiveTests
#   Scripts/with-emulator.sh TetherTest-Android ./my-session.sh
#
# The command gets:
#   TETHER_EMULATOR_AVD           the AVD name
#   TETHER_EMULATOR_SERIAL        emulator-<console port>, the adb serial
#   TETHER_EMULATOR_CONSOLE_PORT  the console port (the adb port is one higher)
#   TETHER_EMULATOR_GRPC_PORT     the gRPC control port
#   TETHER_EMULATOR_PID           the emulator's process id (not set with --no-boot)
#
# With --no-boot the slot is held and the ports are chosen, but the command boots the emulator
# itself (to test booting); whatever emulator then runs that AVD is stopped when the command ends.
#
# Requires Node.js for checking SDK announcements. Only the named AVD can be cleaned up.
# Only AVDs whose name starts with "TetherTest-" are accepted, so a person's own emulators are
# never started or stopped here. The emulator runs with -no-window (it never shows a window),
# -no-snapshot (a cold boot that saves nothing), -grpc-use-token (its gRPC port listens on every
# interface; the console token keeps others out) and on a console port from 5600 up that nothing
# else listens on. When the command ends, also on Ctrl-C or an error, the emulator is stopped:
# by its console, then SIGTERM, then SIGKILL, always by the process id this script started or
# found running the test AVD; never by a name pattern.
#
# Build first with Scripts/heavy.sh, then run here. Do not call this from inside heavy.sh: the
# two locks are always taken in the order simulator slot, then heavy. Keep sessions short and do
# not idle inside one: everyone else waits for the slot.
set -euo pipefail

prefix="TetherTest-"

usage() {
    echo "usage: Scripts/with-emulator.sh [--no-boot] <avd> command [arguments...]" >&2
    exit 64
}

here="$(cd "$(dirname "$0")" && pwd)"

inside=0
if [ "${1:-}" = "--inside-slot" ]; then
    inside=1
    shift
fi
boot=1
if [ "${1:-}" = "--no-boot" ]; then
    boot=0
    shift
fi

[ "$#" -ge 2 ] || usage
avd="$1"
shift

case "$avd" in
    "$prefix"*) ;;
    *)
        echo "\"$avd\" is not a test emulator. Create an AVD whose name starts with $prefix and use that." >&2
        exit 65
        ;;
esac

if [ "$inside" -eq 0 ]; then
    if [ "${TETHER_HEAVY_HELD:-}" = "1" ]; then
        echo "with-emulator.sh must not run inside heavy.sh. Build first, then run the session." >&2
        exit 64
    fi
    if [ "${TETHER_SIM_HELD:-}" = "1" ]; then
        echo "Already inside a simulator or emulator session. Do not nest sessions." >&2
        exit 64
    fi
    export TETHER_SIM_HELD=1
    flags=()
    [ "$boot" -eq 1 ] || flags+=("--no-boot")
    exec /usr/bin/python3 -I "$here/lib/simulator-slot.py" alone \
        "$here/with-emulator.sh" --inside-slot ${flags[@]+"${flags[@]}"} "$avd" "$@"
fi

# The Android SDK: ANDROID_HOME, then ANDROID_SDK_ROOT, then the standard folder.
sdk=""
for candidate in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "$HOME/Library/Android/sdk"; do
    if [ -n "$candidate" ] && [ -x "$candidate/emulator/emulator" ]; then
        sdk="$candidate"
        break
    fi
done
if [ -z "$sdk" ]; then
    echo "No Android SDK with an emulator found (ANDROID_HOME, ANDROID_SDK_ROOT, ~/Library/Android/sdk)." >&2
    exit 69
fi
emulator="$sdk/emulator/emulator"

if [[ ${TETHER_ISOLATED_TEST_DEVICES:-0} == 1 ]]; then
    if [[ -z ${ANDROID_AVD_HOME:-} || ${ANDROID_AVD_HOME} != /* ]]; then
        echo "Isolated Android runs require an absolute ANDROID_AVD_HOME." >&2
        exit 64
    fi
fi

avd_home="${ANDROID_AVD_HOME:-${ANDROID_EMULATOR_HOME:-$HOME/.android}/avd}"
if [ ! -f "$avd_home/$avd.ini" ]; then
    echo "No AVD named $avd in $avd_home. Create it first (tether-android create)." >&2
    exit 66
fi

# Every running emulator writes pid_<pid>.ini here, with its AVD name and ports.
discovery_dirs=("$HOME/Library/Caches/TemporaryItems/avd/running" "${TMPDIR:-/tmp}/avd/running")

# Read-only executable inventory (PID and comm only; no arguments or environment).
process_inventory() {
    /bin/ps -axww -o pid=,comm= 2>/dev/null
}

# Verify SDK announcements and executable inventory with the same rules as the
# boot receipt. Isolated runs require an empty process and announcement slot
# before launch and private avd.dir under ANDROID_AVD_HOME at cleanup; browser
# boot loss binds strictly to the recorded receipt PID.
running_emulators() {
    local mode="$1" inventory=""
    shift
    case "$mode" in
        --require-empty)
            inventory="$(process_inventory 2>/dev/null)" || {
                echo "Could not confirm an isolated Android test device." >&2
                return 1
            }
            printf '%s' "$inventory" | node "$here/fixtures/android-announcement.mjs" \
                --require-empty "$avd" "${discovery_dirs[@]}"
            ;;
        --selected-isolated)
            inventory="$(process_inventory 2>/dev/null)" || {
                echo "Could not confirm an isolated Android test device." >&2
                return 1
            }
            printf '%s' "$inventory" | node "$here/fixtures/android-announcement.mjs" \
                --selected-isolated "$avd" "$avd_home" "${discovery_dirs[@]}"
            ;;
        --browser-boot-pid)
            inventory="$(process_inventory 2>/dev/null)" || {
                echo "Could not confirm an isolated Android test device." >&2
                return 1
            }
            printf '%s' "$inventory" | node "$here/fixtures/android-announcement.mjs" \
                --browser-boot-pid "$avd" "$avd_home" "$avd_home/browser-boot-loss.json" "${discovery_dirs[@]}" "$@"
            ;;
        --selected)
            node "$here/fixtures/android-announcement.mjs" \
                --selected "$avd" "${discovery_dirs[@]}"
            ;;
        *)
            return 1
            ;;
    esac
}

if [[ ${TETHER_ISOLATED_TEST_DEVICES:-0} == 1 ]]; then
    slot="$(running_emulators --require-empty)" || {
        echo "Could not confirm an isolated Android test device." >&2
        exit 1
    }
    [[ "$slot" == empty ]] || {
        echo "Could not confirm an isolated Android test device." >&2
        exit 1
    }
fi

port_in_use() {
    /usr/bin/nc -z -G 1 127.0.0.1 "$1" >/dev/null 2>&1
}

console_kill() {
    local token=""
    [ -f "$HOME/.emulator_console_auth_token" ] && token="$(cat "$HOME/.emulator_console_auth_token")"
    {
        [ -n "$token" ] && printf 'auth %s\r\n' "$token"
        printf 'kill\r\n'
        sleep 1
    } | /usr/bin/nc -G 2 127.0.0.1 "$1" >/dev/null 2>&1 || true
}

# Stops one emulator process: politely, then by force. Only ever called with a PID that this
# script started or found running a "TetherTest-" AVD.
stop_pid() {
    local pid="$1" waited=0
    kill -0 "$pid" 2>/dev/null || return 0
    kill -TERM "$pid" 2>/dev/null || true
    while kill -0 "$pid" 2>/dev/null && [ "$waited" -lt 20 ]; do
        sleep 1
        waited=$((waited + 1))
    done
    if kill -0 "$pid" 2>/dev/null; then
        kill -KILL "$pid" 2>/dev/null || true
    fi
}

stop_browser_boot_pid() {
    local pid="$1" waited=0 confirmed=""
    [[ $pid =~ ^[1-9][0-9]*$ && ${#pid} -le 10 && $pid -gt 1 && $pid -le 2147483647 ]] || return 1
    kill -0 "$pid" 2>/dev/null || return 0
    kill -TERM "$pid" 2>/dev/null || true
    while kill -0 "$pid" 2>/dev/null && [ "$waited" -lt 20 ]; do
        sleep 1
        waited=$((waited + 1))
    done
    if kill -0 "$pid" 2>/dev/null; then
        confirmed="$(running_emulators --browser-boot-pid "$pid")" || return 1
        [[ -n "$confirmed" ]] || return 0
        [[ "$confirmed" == "$pid" ]] || return 1
        if kill -0 "$pid" 2>/dev/null; then
            kill -KILL "$pid" 2>/dev/null || true
        fi
    fi
}

stop_test_emulators() {
    local pid
    if [[ ${TETHER_ISOLATED_TEST_DEVICES:-0} == 1 && ${boot:-1} == 0 && ${TETHER_TEST_BROWSER_BOOT_LOSS:-0} == 1 ]]; then
        pid="$(running_emulators --browser-boot-pid)" || return 1
        if [[ -n "$pid" ]]; then
            stop_browser_boot_pid "$pid" || return 1
        fi
        return 0
    fi
    if [[ ${TETHER_ISOLATED_TEST_DEVICES:-0} == 1 ]]; then
        pid="$(running_emulators --selected-isolated)" || return 1
    else
        pid="$(running_emulators --selected)" || return 1
    fi
    if [[ -n "$pid" ]]; then
        stop_pid "$pid"
    fi
}

started_pid=""
port=""
cleanup_armed=1
if [[ ${TETHER_ISOLATED_TEST_DEVICES:-0} == 1 ]]; then
    cleanup_armed=0
fi
cleanup() {
    if [[ ${TETHER_ISOLATED_TEST_DEVICES:-0} == 1 && ${cleanup_armed:-1} == 0 ]]; then
        return 0
    fi
    if [ -n "$port" ] && [ -n "$started_pid" ] && kill -0 "$started_pid" 2>/dev/null; then
        console_kill "$port"
        local waited=0
        while kill -0 "$started_pid" 2>/dev/null && [ "$waited" -lt 15 ]; do
            sleep 1
            waited=$((waited + 1))
        done
    fi
    if [ -n "$started_pid" ]; then
        stop_pid "$started_pid"
    elif [[ ${TETHER_ISOLATED_TEST_DEVICES:-0} != 1 && -n $port && $boot == 0 ]] && port_in_use "$port"; then
        # The command booted on the port chosen for it, which was free when the session began.
        console_kill "$port"
        sleep 3
    fi
    stop_test_emulators
}

trap cleanup EXIT
trap 'exit 143' TERM
trap 'exit 130' INT

# Never stop anything between the isolated admission check and launch.
if [[ ${TETHER_ISOLATED_TEST_DEVICES:-0} != 1 ]]; then
    stop_test_emulators
fi

# A console port pair (console, adb) from 5600 up that nothing listens on, and a gRPC port.
for candidate in $(seq 5600 2 5680); do
    if ! port_in_use "$candidate" && ! port_in_use "$((candidate + 1))"; then
        port="$candidate"
        break
    fi
done
[ -n "$port" ] || { echo "No free emulator console port between 5600 and 5680." >&2; exit 69; }
grpc_port=""
for candidate in $(seq $((port + 3000)) $((port + 3100))); do
    if ! port_in_use "$candidate"; then
        grpc_port="$candidate"
        break
    fi
done
[ -n "$grpc_port" ] || { echo "No free gRPC port near $((port + 3000))." >&2; exit 69; }

export TETHER_EMULATOR_AVD="$avd"
export TETHER_EMULATOR_SERIAL="emulator-$port"
export TETHER_EMULATOR_CONSOLE_PORT="$port"
export TETHER_EMULATOR_GRPC_PORT="$grpc_port"

if [ "$boot" -eq 1 ]; then
    # An emulator needs a few gigabytes: wait up to five minutes while macOS reports memory
    # pressure at warning or above.
    level="${TETHER_SIM_WAIT_LEVEL:-2}"
    limit="${TETHER_SIM_WAIT_SECONDS:-300}"
    waited=0
    while [ "$(sysctl -n kern.memorystatus_vm_pressure_level 2>/dev/null || echo 1)" -ge "$level" ] \
        && [ "$waited" -lt "$limit" ]; do
        [ "$waited" -eq 0 ] && echo "with-emulator.sh: the Mac is short of memory; waiting up to ${limit} s." >&2
        sleep 5
        waited=$((waited + 5))
    done

    if [[ ${TETHER_ISOLATED_TEST_DEVICES:-0} == 1 ]]; then
        slot="$(running_emulators --require-empty)" || {
            echo "Could not confirm an isolated Android test device." >&2
            exit 1
        }
        [[ "$slot" == empty ]] || {
            echo "Could not confirm an isolated Android test device." >&2
            exit 1
        }
    fi

    cleanup_armed=1
    log="${TMPDIR:-/tmp}/tether-emulator-$port.log"
    nice -n 5 "$emulator" -avd "$avd" -no-window -no-audio -no-boot-anim -no-snapshot \
        -port "$port" -grpc "$grpc_port" -grpc-use-token </dev/null >"$log" 2>&1 &
    started_pid=$!
    export TETHER_EMULATOR_PID="$started_pid"

    # Wait for the console to answer; the command waits for Android itself.
    waited=0
    until port_in_use "$port"; do
        if ! kill -0 "$started_pid" 2>/dev/null; then
            echo "The emulator exited while starting. Its output:" >&2
            tail -20 "$log" >&2
            exit 70
        fi
        if [ "$waited" -ge 120 ]; then
            echo "The emulator's console did not open within 120 s." >&2
            exit 70
        fi
        sleep 1
        waited=$((waited + 1))
    done
    echo "with-emulator.sh: $avd is starting as $TETHER_EMULATOR_SERIAL (pid $started_pid, gRPC $grpc_port)." >&2
fi

cleanup_armed=1
"$@"
