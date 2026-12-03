#!/bin/bash
# The live check of Tether for iPhone and iPad: the app on a real device, over Wi-Fi, controlling
# a simulator on this Mac through tether-remote-host. It runs LiveMirrorTests three times, each
# with a fresh pairing: the code typed into the app after the Mac was found over Bonjour, the code
# and this Mac's address handed to the app, and the pairing link opened on the device from here.
#
#   export TETHER_DEVELOPMENT_TEAM=<your Apple developer team ID>
#   Scripts/live-check-ios.sh "<device name or identifier>" [<TetherTest-* simulator udid>]
#
# Keep the device unlocked and on the same Wi-Fi as this Mac for the whole run (about ten
# minutes once built); a locked device stops the UI test. The first run on a device asks to allow
# local network access for Tether: the test taps Allow on that prompt and nothing else.
#
# Without a simulator argument it uses (or creates) the iPhone 17 simulator "TetherTest-Live".
# The simulator is booted inside Scripts/with-simulator.sh and every build goes through
# Scripts/heavy.sh, so it waits for other work on this Mac.
#
# Logs, the simulator pictures and the host's --verbose log go to a new folder under the system
# temporary directory (printed at the end). They contain the device's and this Mac's names and
# addresses: read them, do not commit them. The TETHER-STATS lines are summed up at the end.
#
#   TETHER_LIVE_TAP        a point on the simulator's screen (0…1,0…1) to tap; default the Settings
#                          icon of an iPhone 17 Home Screen
#   TETHER_LIVE_ASPECT     the simulator's width over height (default iPhone 17)
#   TETHER_LIVE_UNLOCK_WAIT  seconds to wait for the device to be unlocked per test (default 120)
#   TETHER_LIVE_TESTS      the tests to run, space separated (default all three)
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"
derived="${TETHER_IOS_DERIVED_DATA:-$HOME/Library/Caches/dev.tether.ios}"
simname="TetherTest-Live"
simtype="com.apple.CoreSimulator.SimDeviceType.iPhone-17"

if [ "${1:-}" = "--session" ]; then
    # Runs inside the simulator slot: arguments are device, simulator name, output folder.
    device="$2"; simname="$3"; out="$4"
    host="$(cd "$root/Packages/TetherRemote" && swift build --show-bin-path)/tether-remote-host"
    simtool="$derived/tether-sim-build/debug/tether-sim"
    xctestrun="$(ls "$derived"/Build/Products/*.xctestrun | head -1)"
    tap="${TETHER_LIVE_TAP:-0.846,0.497}"
    unlock_wait="${TETHER_LIVE_UNLOCK_WAIT:-120}"

    locked() {
        xcrun devicectl device info lockState --device "$device" --json-output "$out/lock.json" >/dev/null 2>&1 || return 0
        /usr/bin/python3 -I -c "import json,sys; sys.exit(0 if json.load(open(sys.argv[1]))['result']['passcodeRequired'] else 1)" "$out/lock.json"
    }
    # Gives xcodebuild a terminal, so its output (and the test's marker lines) arrive as they happen.
    # Not pty.spawn: on macOS its copy loop never returns once the command has exited and standard
    # input has ended, which left a finished run holding the simulator slot.
    with_terminal() {
        /usr/bin/python3 -I -c '
import os, pty, sys
pid, master = pty.fork()
if pid == 0:
    os.execvp(sys.argv[1], sys.argv[1:])
while True:
    try:
        data = os.read(master, 65536)
    except OSError:
        break
    if not data:
        break
    os.write(1, data)
sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))' "$@"
    }

    for name in ${TETHER_LIVE_TESTS:-testPairByTypingTheCode testPairWithLaunchArguments testPairByLink}; do
        echo "==> $name"
        log="$out/$name"
        rm -f "$log.code"
        "$host" --only "$simname" --pair --code-file "$log.code" --verbose --name TetherTest-Host \
            --state-dir "$out/host-state" > "$log.host.log" 2>&1 &
        host_pid=$!
        watcher=""
        cleanup() { kill "$host_pid" $watcher 2>/dev/null || true; wait 2>/dev/null || true; }
        for _ in $(seq 1 60); do
            [ -s "$log.code" ] && grep -q "running port" "$log.host.log" && break
            sleep 1
        done
        code="$(cat "$log.code")"
        port="$(grep -o 'running port=[0-9]*' "$log.host.log" | head -1 | cut -d= -f2)"
        uri="$(grep -o 'uri=[^ ]*' "$log.host.log" | head -1 | cut -d= -f2-)"

        waited=0
        while locked && [ "$waited" -lt "$unlock_wait" ]; do
            [ "$waited" -eq 0 ] && echo "The device is locked. Unlock it; waiting up to $unlock_wait s."
            sleep 5; waited=$((waited + 5))
        done
        if locked; then
            echo "The device stayed locked: $name not run." >&2
            cleanup
            continue
        fi

        # What the simulator shows after the test's tap, taken with the project's own tool.
        if [ -x "$simtool" ]; then
            ( while true; do
                  foreground="$("$simtool" foreground "$simname" 2>&1 | head -1)"
                  echo "$(date +%s) $foreground" >> "$log.foreground.log"
                  case "$foreground" in
                      *Preferences*) [ -f "$log.after-tap.png" ] || "$simtool" screenshot "$simname" "$log.after-tap.png" >/dev/null 2>&1 ;;
                  esac
                  sleep 1
              done ) &
            watcher=$!
        fi

        export TEST_RUNNER_TETHER_DEVICE="$simname" TEST_RUNNER_TETHER_TAP="$tap"
        [ -n "${TETHER_LIVE_ASPECT:-}" ] && export TEST_RUNNER_TETHER_ASPECT="$TETHER_LIVE_ASPECT"
        unset TEST_RUNNER_TETHER_HOST TEST_RUNNER_TETHER_CODE TEST_RUNNER_TETHER_LINK_WAIT
        case "$name" in
            testPairWithLaunchArguments)
                export TEST_RUNNER_TETHER_CODE="$code" TEST_RUNNER_TETHER_HOST="$(ipconfig getifaddr en0):$port" ;;
            testPairByLink)
                export TEST_RUNNER_TETHER_LINK_WAIT=1
                ( for _ in $(seq 1 300); do grep -q TETHER-LINK-WAIT "$log.test.log" 2>/dev/null && break; sleep 1; done
                  xcrun devicectl device process openURL --device "$device" "$uri" > "$log.openurl.log" 2>&1 ) &
                ;;
            *) export TEST_RUNNER_TETHER_CODE="$code" ;;
        esac
        rm -rf "$log.xcresult"
        # Without "never", a failed run collects a sysdiagnose, which asks for this Mac's password
        # on the terminal and waits ten minutes for an answer nobody gives.
        with_terminal xcodebuild test-without-building -xctestrun "$xctestrun" \
            -destination "platform=iOS,name=$device" -only-testing:"TetherMobileUITests/LiveMirrorTests/$name" \
            -collect-test-diagnostics never \
            -resultBundlePath "$log.xcresult" > "$log.test.log" 2>&1 || true
        cleanup
        grep -E "TETHER-|Test Case.*(passed|failed)|error:" "$log.test.log" | tr -d '\r' || true
        if grep -q "Timed out while enabling automation mode" "$log.test.log"; then
            echo "The device did not let the UI test start (\"Timed out while enabling automation mode\")." >&2
            echo "Keep it unlocked, and either turn on Settings › Developer › Enable UI Automation or enter" >&2
            echo "the passcode when the device asks as a test starts. The remaining tests were not run." >&2
            break
        fi
    done
    exit 0
fi

usage() { echo "usage: Scripts/live-check-ios.sh <device name or identifier> [<TetherTest-* simulator udid>]" >&2; exit 64; }
[ "$#" -ge 1 ] || usage
device="$1"
if [ -z "${TETHER_DEVELOPMENT_TEAM:-}" ]; then
    echo "error: TETHER_DEVELOPMENT_TEAM is not set. Export your Apple developer team ID first." >&2
    exit 1
fi

if [ -n "${2:-}" ]; then
    udid="$2"
    simname="$(xcrun simctl list devices | grep "$udid" | sed -E 's/^ *(.*) \([0-9A-F-]{36}\).*$/\1/')"
else
    udid="$(xcrun simctl list devices | grep "$simname (" | head -1 | grep -oE '[0-9A-F]{8}-([0-9A-F]{4}-){3}[0-9A-F]{12}' || true)"
    if [ -z "$udid" ]; then
        runtime="$(xcrun simctl list runtimes -j | /usr/bin/python3 -I -c '
import json, sys
names = [r["identifier"] for r in json.load(sys.stdin)["runtimes"] if r["isAvailable"] and r["identifier"].split(".")[-1].startswith("iOS-26")]
print(sorted(names)[-1] if names else "")')"
        [ -n "$runtime" ] || { echo "error: no iOS 26 simulator runtime is installed." >&2; exit 1; }
        udid="$(xcrun simctl create "$simname" "$simtype" "$runtime")"
        echo "created $simname"
    fi
fi
case "$simname" in TetherTest-*) ;; *) echo "error: \"$simname\" is not a TetherTest-* simulator." >&2; exit 65 ;; esac

out="$(mktemp -d "${TMPDIR:-/tmp}/tether-live.XXXXXX")"
echo "==> building (logs in $out)"
"$here/heavy.sh" xcodebuild build-for-testing \
    -workspace "$root/iOS/TetherMobile.xcworkspace" -scheme TetherMobile -configuration Debug \
    -destination "platform=iOS,name=$device" -derivedDataPath "$derived" -jobs 8 -allowProvisioningUpdates \
    DEVELOPMENT_TEAM="$TETHER_DEVELOPMENT_TEAM" CODE_SIGN_STYLE=Automatic CODE_SIGN_IDENTITY="Apple Development" \
    > "$out/build.log" 2>&1 || { tail -n 30 "$out/build.log" >&2; echo "error: the build failed" >&2; exit 1; }
(cd "$root/Packages/TetherRemote" && "$here/heavy.sh" swift build -j 8 --product tether-remote-host > "$out/host-build.log" 2>&1)
"$here/heavy.sh" swift build -j 8 --package-path "$root/Packages/TetherSimulator" --scratch-path "$derived/tether-sim-build" \
    --product tether-sim > "$out/sim-tool-build.log" 2>&1 || echo "note: tether-sim did not build; no simulator pictures will be taken"

echo "==> running on the device; keep it unlocked"
"$here/with-simulator.sh" "$udid" "$0" --session "$device" "$simname" "$out" || echo "note: the session ended with an error" >&2
# The UI test runner stays installed after a run; remove it, and leave the Tether app.
runner="${TETHER_IOS_BUNDLE_PREFIX:-dev.tether}.Tether.ios.UITests.xctrunner"
xcrun devicectl device uninstall app --device "$device" "$runner" >/dev/null 2>&1 && echo "removed the test runner from the device" || true
echo "==> logs and pictures: $out"
