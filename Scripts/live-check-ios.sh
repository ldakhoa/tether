#!/bin/bash
# The live check of Tether for iPhone and iPad: the app on a device, over Wi-Fi, controlling a
# simulator on this Mac through tether-remote-host.
#
#   export TETHER_DEVELOPMENT_TEAM=<your Apple developer team ID>
#   Scripts/live-check-ios.sh "<device name or identifier>" [<served TetherTest-* simulator udid>]
#   Scripts/live-check-ios.sh --simulator <TetherTest-* udid> [<served TetherTest-* udid>]
#   Scripts/live-check-ios.sh --ui-tests "<device name or identifier>" [<served udid>]
#
# DEFAULT: the app checks itself. The script builds and installs the app (Scripts/install-ios-app.sh),
# serves a simulator with tether-remote-host, and launches the app with `devicectl device process
# launch --console` and the launch argument -TetherSelfCheck. The app pairs, opens the simulator,
# taps, swipes, presses Home, reconnects with only what it stored, prints one TETHER-CHECK line per
# step and ends its own process (iOS/Sources/SelfCheck.swift). The script shows those lines as they
# arrive and checks the rest from this Mac: after the app's tap, `tether-sim foreground` must report
# com.apple.Preferences within a few seconds, and after Home it must report no app. It runs twice:
# once with the Mac's address given to the app, once with the Mac found over Bonjour only. Before
# each run it puts the served simulator in a known state (Home pressed twice: the first Home Screen
# page, no app open; Settings closed).
#
# What the default path needs on the device: unlocked, its screen on, and Tether left in front for
# the minute a run takes (iOS suspends an app that is not in front; the app then says so and the
# check fails), on the same Wi-Fi as this Mac, and, on the first launch of Tether, a person to tap
# Allow on the "find devices on your local network" prompt (this Mac cannot do that; until then the
# check says so and fails). It needs no Developer Mode switch beyond what installing a development
# build needs, and no UI Automation.
#
# --ui-tests runs the XCUITest path instead (iOS/UITests/LiveMirrorTests.swift): the code typed into
# the app, the address handed over, and the pairing link opened from here. That path needs on the
# phone: Developer Mode; Settings > Developer > Enable UI Automation (without it iOS asks for the
# passcode as the test starts and gives up after a minute: "Timed out while enabling automation
# mode"); and the device unlocked and awake for the whole run. This Mac can neither read nor set
# that switch.
#
# --simulator <udid> uses a TetherTest-* simulator as the "device" (the app is built for the
# Simulator and launched with `simctl launch --console`), so the whole path runs without a phone.
#
# --wrong-code gives the app a wrong pairing code on purpose, to see the check fail cleanly: the app
# prints `pair failed`, this script exits non-zero, nothing is left running.
#
# Without a served-simulator argument it uses (or creates) the iPhone 17 simulator
# "TetherTest-Live". Simulators are booted inside Scripts/with-simulator.sh and every build goes
# through Scripts/heavy.sh, so the script waits for other work on this Mac.
#
# Logs, the simulator pictures and the host's --verbose log go to a new folder under the system
# temporary directory (printed at the end). They contain the device's and this Mac's names and
# addresses: read them, do not commit them. The script itself prints no device name.
#
#   TETHER_LIVE_TAP        a point on the simulator's screen (0…1,0…1) to tap; default the Settings
#                          icon of an iPhone 17 Home Screen
#   TETHER_LIVE_ASPECT     (--ui-tests) the simulator's width over height (default iPhone 17)
#   TETHER_LIVE_UNLOCK_WAIT  seconds to wait for the device to be unlocked per run (default 120)
#   TETHER_LIVE_CHECK_TIMEOUT  seconds one self-check run may take in all (default 240)
#   TETHER_LIVE_CHECK_SILENCE  seconds without a new line from the app before the run is given up
#                          (default 75, longer than any step's own timeout)
#   TETHER_LIVE_TESTS      (--ui-tests) the tests to run, space separated (default all three)
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"
derived="${TETHER_IOS_DERIVED_DATA:-$HOME/Library/Caches/dev.tether.ios}"
simname="TetherTest-Live"
simtype="com.apple.CoreSimulator.SimDeviceType.iPhone-17"
bundle_id="${TETHER_IOS_BUNDLE_PREFIX:-dev.tether}.Tether.ios"
host_name="TetherTest-Host"

if [ "${1:-}" = "--session" ]; then
    # Runs inside the simulator slot: arguments are the mode (self-check or ui-tests), the device
    # (a name or identifier, or a simulator udid), the served simulator's name and the output folder.
    mode="$2"; device="$3"; simname="$4"; out="$5"
    host="$(cd "$root/Packages/TetherRemote" && swift build --show-bin-path)/tether-remote-host"
    simtool="$derived/tether-sim-build/debug/tether-sim"
    tap="${TETHER_LIVE_TAP:-0.846,0.497}"
    unlock_wait="${TETHER_LIVE_UNLOCK_WAIT:-120}"
    check_timeout="${TETHER_LIVE_CHECK_TIMEOUT:-240}"
    check_silence="${TETHER_LIVE_CHECK_SILENCE:-75}"
    client_is_simulator="${TETHER_LIVE_CLIENT_SIMULATOR:-0}"

    locked() {
        [ "$client_is_simulator" = "1" ] && return 1
        xcrun devicectl device info lockState --device "$device" --json-output "$out/lock.json" >/dev/null 2>&1 || return 0
        /usr/bin/python3 -I -c "import json,sys; sys.exit(0 if json.load(open(sys.argv[1]))['result']['passcodeRequired'] else 1)" "$out/lock.json"
    }
    # Gives a command a terminal, so its output arrives as it happens (xcodebuild's test markers, the
    # app's console). Not pty.spawn: on macOS its copy loop never returns once the command has exited
    # and standard input has ended, which left a finished run holding the simulator slot. On SIGTERM
    # it stops the command it started and nothing else: SIGTERM first, SIGKILL three seconds later.
    terminal_py='
import os, pty, signal, sys
pid, master = pty.fork()
if pid == 0:
    os.execvp(sys.argv[1], sys.argv[1:])
def stop(signum, frame):
    try:
        os.kill(pid, signal.SIGTERM)
    except OSError:
        pass
    signal.alarm(3)
def force(signum, frame):
    try:
        os.kill(pid, signal.SIGKILL)
    except OSError:
        pass
signal.signal(signal.SIGTERM, stop)
signal.signal(signal.SIGALRM, force)
while True:
    try:
        data = os.read(master, 65536)
    except OSError:
        break
    if not data:
        break
    os.write(1, data)
sys.exit(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]))'
    with_terminal() { /usr/bin/python3 -I -c "$terminal_py" "$@"; }

    # Stops one process this script started, and waits for it.
    stop_pid() {
        local pid="${1:-}"
        [ -n "$pid" ] || return 0
        kill "$pid" 2>/dev/null || true
        for _ in 1 2 3 4 5 6 7 8 9 10; do kill -0 "$pid" 2>/dev/null || break; sleep 0.5; done
        kill -9 "$pid" 2>/dev/null || true
        wait "$pid" 2>/dev/null || true
    }

    # Starts the host for the served simulator with a fresh pairing code; sets host_pid, code, port, uri.
    start_host() {
        local log="$1" state="$2"
        rm -f "$log.code"
        "$host" --only "$simname" --pair --code-file "$log.code" --verbose --name "$host_name" \
            --state-dir "$state" > "$log.host.log" 2>&1 &
        host_pid=$!
        for _ in $(seq 1 60); do
            [ -s "$log.code" ] && grep -q "running port" "$log.host.log" && break
            sleep 1
        done
        code="$(cat "$log.code")"
        port="$(grep -o 'running port=[0-9]*' "$log.host.log" | head -1 | cut -d= -f2)"
        uri="$(grep -o 'uri=[^ ]*' "$log.host.log" | head -1 | cut -d= -f2-)"
    }

    wait_unlocked() {
        local waited=0
        while locked && [ "$waited" -lt "$unlock_wait" ]; do
            [ "$waited" -eq 0 ] && echo "The device is locked. Unlock it; waiting up to $unlock_wait s."
            sleep 5; waited=$((waited + 5))
        done
        if locked; then
            echo "The device stayed locked: not run." >&2
            return 1
        fi
    }

    # What the simulator shows, taken with the project's own tool, once a second into $1.foreground.log
    # (epoch seconds, then the tool's line), and a picture the first time Settings is in front.
    start_watcher() {
        local log="$1"
        watcher=""
        [ -x "$simtool" ] || return 0
        ( while true; do
              foreground="$("$simtool" foreground "$simname" 2>&1 | head -1)"
              echo "$(date +%s) $foreground" >> "$log.foreground.log"
              case "$foreground" in
                  *Preferences*) # a moment after it comes to the front, so the picture is not the launch screen
                                 [ -f "$log.after-tap.png" ] || { sleep 3; "$simtool" screenshot "$simname" "$log.after-tap.png" >/dev/null 2>&1; } ;;
              esac
              sleep 0.5
          done ) &
        watcher=$!
    }

    if [ "$mode" = "ui-tests" ]; then
        xctestrun="$(ls "$derived"/Build/Products/*.xctestrun | head -1)"
        for name in ${TETHER_LIVE_TESTS:-testPairByTypingTheCode testPairWithLaunchArguments testPairByLink}; do
            echo "==> $name"
            log="$out/$name"
            start_host "$log" "$out/host-state"
            watcher=""
            cleanup() { stop_pid "$host_pid"; stop_pid "$watcher"; }
            wait_unlocked || { cleanup; continue; }
            start_watcher "$log"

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

    # ---- The self-check ---------------------------------------------------------------------------

    if [ "$client_is_simulator" = "1" ]; then
        app="$derived/Build/Products/Debug-iphonesimulator/Tether.app"
        xcrun simctl install "$device" "$app"
    fi

    # Puts the served simulator in a known state: no app in front, the first Home Screen page. Home
    # twice brings the first page from wherever a person's finger left it. Fails when an app is still
    # in front afterwards.
    reset_served() {
        local log="$1" attempt foreground
        "$simtool" terminate "$simname" com.apple.Preferences >/dev/null 2>&1 || true
        for attempt in 1 2 3; do
            "$simtool" button "$simname" home >/dev/null 2>&1 || true
            sleep 1
            "$simtool" button "$simname" home >/dev/null 2>&1 || true
            sleep 2
            foreground="$("$simtool" foreground "$simname" 2>&1 | head -1)"
            case "$foreground" in
                none*)
                    "$simtool" screenshot "$simname" "$log.before.png" >/dev/null 2>&1 || true
                    return 0 ;;
            esac
        done
        echo "The served simulator could not be put on its Home Screen (it reports: $foreground)." >&2
        return 1
    }

    # Waits up to $2 seconds for the watcher's latest report to match the pattern $1.
    foreground_matches() {
        local log="$3" pattern="$1" limit="$2" waited=0
        while [ "$waited" -lt "$((limit * 2))" ]; do
            last="$(tail -n 1 "$log.foreground.log" 2>/dev/null | cut -d' ' -f2- || true)"
            case "$last" in $pattern) return 0 ;; esac
            sleep 0.5; waited=$((waited + 1))
        done
        return 1
    }

    check_status=0
    for form in address bonjour; do
        echo "==> self-check, Mac found by $([ "$form" = address ] && echo "its address" || echo "Bonjour only")"
        log="$out/selfcheck-$form"
        : > "$log.app.log"; : > "$log.foreground.log"
        start_host "$log" "$out/host-state-$form"
        watcher=""; launcher=""
        cleanup() { stop_pid "$launcher"; stop_pid "$watcher"; stop_pid "$host_pid"; }
        trap cleanup EXIT INT TERM

        wait_unlocked || { cleanup; check_status=1; continue; }
        if ! reset_served "$log"; then cleanup; check_status=1; continue; fi
        start_watcher "$log"

        pair_code="$code"
        if [ "${TETHER_LIVE_WRONG_CODE:-0}" = "1" ]; then
            pair_code="000000"; [ "$code" = "000000" ] && pair_code="111111"
            echo "(a wrong pairing code is given on purpose)"
        fi
        app_args=(-TetherSelfCheck -TetherResetPairings -TetherDevice "$simname" -TetherPairCode "$pair_code" -TetherSelfCheckTap "$tap")
        if [ "$form" = address ]; then
            if [ "$client_is_simulator" = "1" ]; then address="127.0.0.1:$port"; else address="$(ipconfig getifaddr en0):$port"; fi
            app_args+=(-TetherHost "$address")
        else
            app_args+=(-TetherSelfCheckMac "$host_name")
        fi
        # Started without the shell function, so that $! is the terminal wrapper itself: stopping a
        # backgrounded function stops only its subshell and would leave the console launch running.
        if [ "$client_is_simulator" = "1" ]; then
            /usr/bin/python3 -I -c "$terminal_py" xcrun simctl launch --console --terminate-running-process \
                "$device" "$bundle_id" "${app_args[@]}" > "$log.app.log" 2>&1 < /dev/null &
        else
            /usr/bin/python3 -I -c "$terminal_py" xcrun devicectl device process launch --console --terminate-existing \
                --device "$device" "$bundle_id" -- "${app_args[@]}" > "$log.app.log" 2>&1 < /dev/null &
        fi
        launcher=$!

        started=$(date +%s); shown=0; tap_result=""; home_result=""; done_at=""; note=""; last_line_at=$started
        foreground_after_tap=""; foreground_after_home=""
        while kill -0 "$launcher" 2>/dev/null; do
            now=$(date +%s)
            tr -d '\r' < "$log.app.log" | grep '^TETHER-CHECK' > "$log.lines" || true
            total=$(wc -l < "$log.lines" | tr -d ' ')
            if [ "$total" -gt "$shown" ]; then
                sed -n "$((shown + 1)),${total}p" "$log.lines" | sed 's/^/    /'
                shown=$total; last_line_at=$now
            fi
            if [ -z "$tap_result" ] && grep -q '^TETHER-CHECK tap ok' "$log.lines"; then
                if foreground_matches '*com.apple.Preferences*' 8 "$log"; then tap_result=ok; else tap_result=failed; fi
                foreground_after_tap="$last"
                echo "    [mac] after the tap, tether-sim foreground: $foreground_after_tap"
            fi
            if [ -z "$home_result" ] && grep -q '^TETHER-CHECK home ok' "$log.lines"; then
                if foreground_matches 'none*' 8 "$log"; then home_result=ok; else home_result=failed; fi
                foreground_after_home="$last"
                echo "    [mac] after Home, tether-sim foreground: $foreground_after_home"
            fi
            if [ -z "$done_at" ] && grep -q '^TETHER-CHECK done' "$log.lines"; then done_at=$now; fi
            # The console launch may not return when the app ends or the device locks: do not depend on it.
            if [ -n "$done_at" ] && [ "$((now - done_at))" -ge 20 ]; then
                note="the console launch did not return 20 s after the app's last line; stopped it"
                break
            fi
            if [ "$((now - started))" -ge "$check_timeout" ]; then
                note="no end after $check_timeout s; stopped the launch"
                break
            fi
            # Every step has its own timeout, so an app that is running always prints within a
            # minute. Silence means iOS has suspended it.
            if [ -z "$done_at" ] && [ "$((now - last_line_at))" -ge "$check_silence" ]; then
                note="the app printed nothing for $check_silence s, so iOS has probably suspended it (the device locked, its screen turned off, or Tether is no longer in front); stopped the launch"
                break
            fi
            sleep 0.5
        done
        stop_pid "$launcher"; launcher=""
        tr -d '\r' < "$log.app.log" | grep '^TETHER-CHECK' > "$log.lines" || true
        total=$(wc -l < "$log.lines" | tr -d ' ')
        [ "$total" -gt "$shown" ] && sed -n "$((shown + 1)),${total}p" "$log.lines" | sed 's/^/    /'
        stop_pid "$watcher"; watcher=""
        stop_pid "$host_pid"; host_pid=""
        trap - EXIT INT TERM
        [ -n "$note" ] && echo "    note: $note"

        # What the host saw from the app.
        echo "    host log (input from the app):"
        { grep -E "pairing: paired|input: button" "$log.host.log"
          grep "input: touches" "$log.host.log" | head -2
          echo "input: $(grep -c 'input: touches' "$log.host.log") touch messages in all"; } | sed 's/^/      /' || true

        problem=""
        if ! grep -q '^TETHER-CHECK done' "$log.lines"; then
            if [ "$total" -eq 0 ]; then
                problem="the app printed no TETHER-CHECK line (it may not have started, the device may have locked, or the console was not bridged; see $log.app.log)"
            else
                problem="the app's self-check did not finish"
            fi
        elif ! grep -q '^TETHER-CHECK done passed' "$log.lines"; then
            problem="the app's self-check failed: $(grep ' failed' "$log.lines" | head -1 | sed 's/^TETHER-CHECK //')"
        fi
        if [ -z "$problem" ] && [ "$tap_result" != ok ]; then
            problem="the app reported its tap, but tether-sim foreground did not report com.apple.Preferences within 8 s (it reported: ${foreground_after_tap:-nothing})"
        fi
        if [ -z "$problem" ] && [ "$home_result" != ok ]; then
            problem="the app pressed Home, but tether-sim foreground still reported an app after 8 s (it reported: ${foreground_after_home:-nothing})"
        fi
        if [ -n "$problem" ]; then
            echo "FAILED ($form): $problem" >&2
            check_status=1
            # Not in front, or silent: the next run would only open the app on the device again for
            # the same result. A person has to wake the device first.
            if grep -q '^TETHER-CHECK foreground failed' "$log.lines" || ! grep -q '^TETHER-CHECK done' "$log.lines"; then
                echo "Wake and unlock the device, leave Tether in front, and run this again. The remaining run was skipped." >&2
                break
            fi
        else
            echo "PASSED ($form): Settings opened after the tap, no app after Home, reconnected without a code"
        fi
    done
    exit "$check_status"
fi

usage() {
    cat >&2 <<EOF
usage: Scripts/live-check-ios.sh [--ui-tests] [--wrong-code] <device name or identifier> [<served TetherTest-* udid>]
       Scripts/live-check-ios.sh --simulator <TetherTest-* udid> [--wrong-code] [<served TetherTest-* udid>]
EOF
    exit 64
}

mode="self-check"; client_udid=""; wrong_code=0; positional=()
while [ "$#" -gt 0 ]; do
    case "$1" in
        --ui-tests) mode="ui-tests"; shift ;;
        --wrong-code) wrong_code=1; shift ;;
        --simulator) [ "$#" -ge 2 ] || usage; client_udid="$2"; shift 2 ;;
        --*) usage ;;
        *) positional+=("$1"); shift ;;
    esac
done
if [ -n "$client_udid" ]; then
    [ "$mode" = "ui-tests" ] && { echo "error: --ui-tests needs a real device; the simulator form runs the app's self-check." >&2; exit 64; }
    device="$client_udid"
    served="${positional[0]:-}"
else
    [ "${#positional[@]}" -ge 1 ] || usage
    device="${positional[0]}"
    served="${positional[1]:-}"
    if [ -z "${TETHER_DEVELOPMENT_TEAM:-}" ]; then
        echo "error: TETHER_DEVELOPMENT_TEAM is not set. Export your Apple developer team ID first." >&2
        exit 1
    fi
fi

if [ -n "$served" ]; then
    udid="$served"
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

slot_devices="$udid"
if [ -n "$client_udid" ]; then
    client_name="$(xcrun simctl list devices | grep "$client_udid" | sed -E 's/^ *(.*) \([0-9A-F-]{36}\).*$/\1/')"
    case "$client_name" in TetherTest-*) ;; *) echo "error: the --simulator device is not a TetherTest-* simulator." >&2; exit 65 ;; esac
    [ "$client_udid" != "$udid" ] || { echo "error: the app's simulator and the served simulator must differ." >&2; exit 64; }
    slot_devices="$udid,$client_udid"
fi

out="$(mktemp -d "${TMPDIR:-/tmp}/tether-live.XXXXXX")"
echo "==> building (logs in $out)"
if [ "$mode" = "ui-tests" ]; then
    "$here/heavy.sh" xcodebuild build-for-testing \
        -workspace "$root/iOS/TetherMobile.xcworkspace" -scheme TetherMobile -configuration Debug \
        -destination "platform=iOS,name=$device" -derivedDataPath "$derived" -jobs 8 -allowProvisioningUpdates \
        DEVELOPMENT_TEAM="$TETHER_DEVELOPMENT_TEAM" CODE_SIGN_STYLE=Automatic CODE_SIGN_IDENTITY="Apple Development" \
        > "$out/build.log" 2>&1 || { tail -n 30 "$out/build.log" >&2; echo "error: the build failed" >&2; exit 1; }
elif [ -n "$client_udid" ]; then
    # The Simulator build is ad hoc signed by the project's own settings: no account needed.
    "$here/heavy.sh" xcodebuild build \
        -workspace "$root/iOS/TetherMobile.xcworkspace" -scheme TetherMobile -configuration Debug \
        -destination "generic/platform=iOS Simulator" -derivedDataPath "$derived" -jobs 8 \
        > "$out/build.log" 2>&1 || { tail -n 30 "$out/build.log" >&2; echo "error: the build failed" >&2; exit 1; }
else
    "$here/install-ios-app.sh" "$device" > "$out/build.log" 2>&1 || { tail -n 30 "$out/build.log" >&2; echo "error: building or installing the app failed" >&2; exit 1; }
fi
(cd "$root/Packages/TetherRemote" && "$here/heavy.sh" swift build -j 8 --product tether-remote-host > "$out/host-build.log" 2>&1)
"$here/heavy.sh" swift build -j 8 --package-path "$root/Packages/TetherSimulator" --scratch-path "$derived/tether-sim-build" \
    --product tether-sim > "$out/sim-tool-build.log" 2>&1 || echo "note: tether-sim did not build; no simulator pictures will be taken" >&2
if [ "$mode" = "self-check" ] && [ ! -x "$derived/tether-sim-build/debug/tether-sim" ]; then
    echo "error: the self-check needs tether-sim to reset and look at the served simulator." >&2
    exit 1
fi

echo "==> running; keep the device unlocked"
export TETHER_LIVE_CLIENT_SIMULATOR=$([ -n "$client_udid" ] && echo 1 || echo 0)
export TETHER_LIVE_WRONG_CODE="$wrong_code"
status=0
"$here/with-simulator.sh" "$slot_devices" "$0" --session "$mode" "$device" "$simname" "$out" || status=$?
if [ "$mode" = "ui-tests" ]; then
    # The UI test runner stays installed after a run; remove it, and leave the Tether app.
    runner="${TETHER_IOS_BUNDLE_PREFIX:-dev.tether}.Tether.ios.UITests.xctrunner"
    xcrun devicectl device uninstall app --device "$device" "$runner" >/dev/null 2>&1 && echo "removed the test runner from the device" || true
    status=0
fi
echo "==> logs and pictures: $out"
if [ "$status" -ne 0 ]; then echo "The live check failed." >&2; else echo "The live check passed."; fi
exit "$status"
