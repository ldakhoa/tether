#!/bin/bash
# Sets up and plays the landing page's videos: the Debug build of Tether, live (not the demo),
# mirrors a simulator while an agent, here the `tether` command, drives Notes Demo. With RECORD
# set it also films Tether's window. Three scenes:
#
#   SCENE=notes (default)  an iPhone 17: the agent reads the screen, fills Email and Password,
#                          taps Sign In and waits for the notes list.
#   SCENE=duo              an iPhone Duo: closed, partly open, the hinge swept from 130° to 90°
#                          and up to 160°, flat open, a note opened on the inner screen, closed.
#   SCENE=loop             an iPhone 17: the agent edits a copy of Notes Demo, builds and runs it
#                          with Build & Run (Tether asks first; the prompt is answered with
#                          Accessibility actions), reads "0 Notes" off the screen, fixes the bug,
#                          builds again and waits for the right count. See loop-scene.sh; it also
#                          writes $WORK/loop-timeline.json for compose.sh, which makes the GIF.
#
#   Tools/NotesDemo/record.sh                       # rehearse: build, set up, drive, clean up
#   RECORD=~/Desktop/tether-hero.mov Tools/NotesDemo/record.sh
#   SCENE=duo RECORD=~/Desktop/tether-duo.mov Tools/NotesDemo/record.sh
#   SCENE=loop WORK=/tmp/tether-loop RECORD=/tmp/tether-loop/loop.mov Tools/NotesDemo/record.sh
#   Tools/NotesDemo/compose.sh /tmp/tether-loop ~/Desktop/tether-loop.gif   # then the GIF
#
# What it does:
#   1. Builds Notes Demo and the Debug app (into a private derived data folder, so it never
#      touches anyone's Derived/), unless TETHER_APP names an app already built.
#   2. Creates a simulator (notes: TetherTest-NotesDemo, iPhone 17, newest iOS 26; duo:
#      TetherTest-Duo, iPhone Duo, newest runtime that offers it, iOS 27.1 here; loop:
#      TetherTest-NotesLoop, as for notes) and boots it through Scripts/with-simulator.sh,
#      installs and opens Notes Demo (signed in already for the duo and loop scenes), and pins
#      the status bar to 9:41. The loop scene then writes and builds its Xcode project.
#   3. Starts that Debug app with launch arguments: the simulator selected, a 1200x760 window
#      (900x760 for loop), dark appearance, the MCP server on for this run, the sidebar showing
#      simulators only (so no real device's name is filmed), and the inspector on the Agent tab
#      (notes, loop) or closed so the device is large (duo).
#      Its MCP server listens on a socket of this run's own (/tmp/tether-demo-<pid>.sock), so it can run beside
#      another copy of the Debug app and never meets the release app.
#   4. Drives the app through the Debug app's own `tether` command, pointed at that socket and
#      told never to start Tether.
#      Screenshots of the steps that matter go to $WORK.
#   5. Quits the Debug app, puts its preferences back as they were (unless another copy of the
#      Debug app is running, which shares them), and deletes the simulator.
#
# Recording: with RECORD=<file.mov>, record-window.swift films the window with ScreenCaptureKit
# while step 4 runs, without the pointer and even while other windows cover it. The Terminal
# running this needs Screen Recording permission. While a window is filmed, macOS draws a sharing
# badge where its traffic lights are. The window id is also printed, for capturing with
# something else.
#
# Environment:
#   RECORD=<file.mov>     film the window to this file
#   SCENE=notes|duo|loop  which scene (default notes; loop-scene.sh lists the loop's settings)
#   RECORD_SECONDS=<s>    length of the film (default 32 for notes, 34 for duo, 48 for loop; the
#                         script prints how long the scene took, so a slower Mac can raise it)
#   RECORD_MODE=window|screencapture|rect  window: ScreenCaptureKit (default); screencapture:
#                         `screencapture -v -l <id>`, which films the pointer too; rect: `-R` with
#                         the window's frame (the window must be uncovered)
#   TETHER_APP=<path>     a Debug Tether.app already built; skips building it
#   DERIVED=<folder>      derived data folder for the Debug build (default: under $TMPDIR)
#   WORK=<folder>         where Notes Demo, the screenshot and logs go (default: under $TMPDIR)
#   ACTIVATE=1            bring Tether's window to the front once it is up (off by default, so a
#                         rehearsal on a shared Mac never takes the screen)
#   WINDOW_SIZE=<w>x<h>   the window's size in points (default 1200x760; 900x760 for loop)
#   SIDEBAR=shown|hidden  the device sidebar (default hidden: it would list every simulator on
#                         this Mac; shown, it lists simulators only)
#   DISPLAY_NAME=<name>   what the simulator is called while it is filmed (default "Test iPhone"
#                         or "Test iPhone Duo"); it must not be the name of another simulator
#   INSPECTOR=shown|hidden  the inspector (default shown on the Agent tab for notes, hidden for duo)
#   SETTLE_SECONDS=<s>    pause once Tether is up, before the scene (default 6)
#   EMAIL, PASSWORD       what the agent types in the notes scene (made-up defaults)
#   TETHER_ARGS           more launch arguments for Tether, split at spaces (for example
#                         "-DemoSnapshot /tmp/w.png -DemoSnapshotDelay 15" renders the window
#                         from inside the app 15 s after launch, then quits it)
#
# Requires: Xcode with the iOS 26 (notes) or iOS 27.1 (duo) simulator runtime, and the Rust core
# and bindings built (Scripts/build-core.sh, Scripts/build-remote-core.sh) when the app is built
# here.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
debug_bundle_id="dev.tether.Tether.debug"
app_bundle_id="com.example.NotesDemo"

: "${SCENE:=notes}"
case "$SCENE" in
    notes)
        device_name="TetherTest-NotesDemo"
        : "${DISPLAY_NAME:=Test iPhone}"
        device_type="com.apple.CoreSimulator.SimDeviceType.iPhone-17"
        runtime_prefix="26."
        : "${RECORD_SECONDS:=32}"
        : "${INSPECTOR:=shown}"
        ;;
    duo)
        device_name="TetherTest-Duo"
        : "${DISPLAY_NAME:=Test iPhone Duo}"
        device_type="com.apple.CoreSimulator.SimDeviceType.iPhone-Duo"
        runtime_prefix=""
        : "${RECORD_SECONDS:=34}"
        : "${INSPECTOR:=hidden}"
        ;;
    loop)
        device_name="TetherTest-NotesLoop"
        : "${DISPLAY_NAME:=Test iPhone}"
        device_type="com.apple.CoreSimulator.SimDeviceType.iPhone-17"
        runtime_prefix="26."
        : "${RECORD_SECONDS:=48}"
        : "${INSPECTOR:=shown}"
        : "${WINDOW_SIZE:=900x760}"
        ;;
    *) echo "SCENE is notes, duo or loop." >&2; exit 64 ;;
esac

: "${WORK:=${TMPDIR:-/tmp}/tether-notes-demo}"
: "${DERIVED:=$WORK/derived}"
: "${RECORD_MODE:=window}"
: "${SIDEBAR:=hidden}"
: "${EMAIL:=hello@example.com}"
: "${PASSWORD:=sunflower42}"
export DISPLAY_NAME SCENE WORK DERIVED RECORD_SECONDS RECORD_MODE SIDEBAR INSPECTOR EMAIL PASSWORD

say() { printf '\033[1m==> %s\033[0m\n' "$*"; }

# MARK: - Inside the simulator session (step 3 to 5)

if [ "${1:-}" = "--session" ]; then
    udid="$TETHER_SIM_UDIDS"
    tether_app="$TETHER_APP"
    cli="$tether_app/Contents/Helpers/tether"
    helper="$WORK/helper"
    prefs_backup="$WORK/debug-preferences.plist"
    # A short socket path under /tmp: the Agent tab shows it, so it is filmed.
    socket="/tmp/tether-demo-$$.sock"
    tether_pid=""
    capture_pid=""

    # The Debug app's own `tether`, aimed at this run's socket, never starting any Tether.
    tc() {
        TETHER_BUNDLE_ID="$debug_bundle_id" "$cli" --socket "$socket" "$@"
    }
    t() {
        tc --no-launch --device "$udid" "$@"
    }
    # Process ids of every running copy of the Debug app.
    debug_pids() {
        lsappinfo find bundleid="$debug_bundle_id" | tr ' ' '\n' | grep '^ASN' | while read -r asn; do
            lsappinfo info -only pid "$asn" | sed -n 's/.*pid = \([0-9]*\).*/\1/p'
        done
    }
    # Shows the command as the agent's step, then runs it.
    step() {
        printf '\033[36m$ tether %s\033[0m\n' "$*"
        t "$@"
    }

    finish() {
        set +e
        if [ -n "$capture_pid" ] && kill -0 "$capture_pid" 2>/dev/null; then
            wait "$capture_pid"
        fi
        if [ -n "$tether_pid" ] && kill -0 "$tether_pid" 2>/dev/null; then
            say "Quitting Tether Debug"
            # Quit as Tether ▸ Quit does (`tether app quit` addresses the copy serving this socket);
            # if it is still there after a few seconds, end it. Nothing it would tidy on quit is in
            # use here: remote control is off, nothing captures traffic, no simulator is temporary.
            tc app quit >/dev/null 2>&1 &
            quit_pid=$!
            disown "$quit_pid"
            for _ in $(seq 1 25); do kill -0 "$tether_pid" 2>/dev/null || break; sleep 0.2; done
            kill "$quit_pid" 2>/dev/null
            kill -0 "$tether_pid" 2>/dev/null && kill "$tether_pid"
            for _ in $(seq 1 25); do kill -0 "$tether_pid" 2>/dev/null || break; sleep 0.2; done
        fi
        if [ -f "$prefs_backup" ]; then
            if [ -n "$(debug_pids | grep -vx "$tether_pid")" ]; then
                echo "Another Tether Debug is running and shares the preferences, so they were left as they are."
            else
                echo "Tether Debug preferences put back: $("$helper" prefs-restore "$debug_bundle_id" "$prefs_backup")"
            fi
        fi
        declare -F loop_finish >/dev/null && loop_finish
        xcrun simctl status_bar "$udid" clear >/dev/null 2>&1
    }
    rm -f "$prefs_backup"
    rm -f "$socket" "$socket.state"
    trap finish EXIT

    say "Installing Notes Demo"
    # Scripts/with-simulator.sh wants a "TetherTest-" name to boot the device; once booted it is
    # renamed to something that reads well in the window's title. It is deleted by UDID at the end.
    if xcrun simctl list devices | grep -F "    $DISPLAY_NAME (" | grep -vq "$udid"; then
        echo "Another simulator is already called \"$DISPLAY_NAME\"; set DISPLAY_NAME to a free name." >&2
        exit 1
    fi
    xcrun simctl rename "$udid" "$DISPLAY_NAME"
    xcrun simctl install "$udid" "$WORK/NotesDemo.app"
    xcrun simctl status_bar "$udid" override --time 9:41 --batteryState charged --batteryLevel 100 \
        --cellularMode active --cellularBars 4 --wifiBars 3 --dataNetwork wifi
    launch_args=()
    [ "$SCENE" != "notes" ] && launch_args=(-SignedIn YES)
    xcrun simctl launch "$udid" "$app_bundle_id" ${launch_args[@]+"${launch_args[@]}"} >/dev/null

    if [ ${#socket} -ge 100 ]; then
        echo "The socket path $socket is too long for a Unix socket; set WORK to a shorter folder." >&2
        exit 1
    fi
    rm -f "$socket"
    "$helper" prefs-save "$debug_bundle_id" "$prefs_backup"
    if [ "$SCENE" = "loop" ]; then
        . "$here/loop-scene.sh"
        loop_prepare
    fi
    say "Starting Tether Debug"
    sidebar_args=(-SidebarGroups simulators -SidebarFilter "")
    [ "$SIDEBAR" = "hidden" ] && sidebar_args+=(-DemoSidebar hidden)
    if [ "$INSPECTOR" = "hidden" ]; then
        inspector_args=(-DemoInspector hidden)
    else
        inspector_args=(-DemoInspector shown -DemoInspectorTab agent)
    fi
    # Launch arguments land in the argument domain: they win over the saved preferences for this
    # run without changing them. Remote control stays off and quitting never shuts simulators
    # down (both are settings a contributor may have on), and -ApplePersistenceIgnoreState keeps
    # windows from an earlier run (Settings, device windows) closed.
    TETHER_MCP_SOCKET="$socket" "$tether_app/Contents/MacOS/Tether" \
        -DemoSelect "$DISPLAY_NAME" \
        -DemoWindowSize "${WINDOW_SIZE:-1200x760}" \
        -DemoAppearance dark \
        "${inspector_args[@]}" \
        -MCPServerEnabled YES \
        -RemoteControlEnabled NO \
        -StopSimulatorsOnQuit NO \
        "${sidebar_args[@]}" \
        -ApplePersistenceIgnoreState YES \
        ${TETHER_ARGS:-} \
        >"$WORK/tether.log" 2>&1 &
    tether_pid=$!
    disown "$tether_pid"

    # Ready, without a single tool call (each would show in the Agent tab's activity and raise the
    # "is using this device" banner before the scene starts): the server is on, Tether has
    # selected the simulator (it saves the selection), and Notes Demo runs on it.
    ready=0
    for _ in $(seq 1 120); do
        kill -0 "$tether_pid" 2>/dev/null || { echo "Tether Debug quit; see $WORK/tether.log" >&2; exit 1; }
        if [ -S "$socket" ] && grep -q "\"pid\":$tether_pid,.*\"server\":\"on\"" "$socket.state" 2>/dev/null \
            && [ "$(defaults read "$debug_bundle_id" SidebarSelection 2>/dev/null)" = "$udid" ]; then
            ready=1
            break
        fi
        sleep 0.5
    done
    [ "$ready" = 1 ] || { echo "Tether Debug did not select $DISPLAY_NAME in time." >&2; exit 1; }
    for attempt in $(seq 1 20); do
        if xcrun simctl spawn "$udid" launchctl list 2>/dev/null | grep -q "UIKitApplication:$app_bundle_id"; then break; fi
        # A simulator that has only just booted may have dropped the first launch.
        [ $((attempt % 6)) -eq 0 ] && xcrun simctl launch "$udid" "$app_bundle_id" ${launch_args[@]+"${launch_args[@]}"} >/dev/null 2>&1
        sleep 0.5
    done

    window=""
    for _ in $(seq 1 40); do
        window="$("$helper" window-id "$tether_pid" 2>/dev/null)" && break
        sleep 0.25
    done
    [ -n "$window" ] || { echo "Tether Debug has no window." >&2; exit 1; }
    read -r window_id wx wy ww wh <<<"$window"
    echo "Tether window: id $window_id, frame ${wx},${wy} ${ww}x${wh} points (pid $tether_pid)"

    if [ "${ACTIVATE:-0}" = "1" ]; then
        osascript -e "tell application id \"$debug_bundle_id\" to activate" >/dev/null 2>&1 || true
    fi
    # Let the mirror connect and its first frames arrive.
    sleep "${SETTLE_SECONDS:-6}"
    # The duo scene starts closed (a fresh iPhone Duo may boot open); wait out the "is using this
    # device" banner that call raises (it stays four seconds after an agent's last call).
    if [ "$SCENE" = "duo" ]; then t fold closed >/dev/null; sleep 5; fi

    if [ -n "${RECORD:-}" ]; then
        say "Recording ${RECORD_SECONDS} s to $RECORD"
        case "$RECORD_MODE" in
            # ScreenCaptureKit, without the pointer, even while other windows cover Tether's.
            window) "$WORK/record-window" "$window_id" "$RECORD_SECONDS" "$RECORD" & ;;
            screencapture) screencapture -x -v -V "$RECORD_SECONDS" -o -l "$window_id" "$RECORD" & ;;
            rect) screencapture -x -v -V "$RECORD_SECONDS" -R "$wx,$wy,$ww,$wh" "$RECORD" & ;;
        esac
        capture_pid=$!
        sleep 1.5
    fi

    scene_start=$SECONDS
    case "$SCENE" in
        notes)
            say "Driving Notes Demo as an agent"
            step elements --interactive
            sleep 1.2
            step fill "Email=$EMAIL" "Password=$PASSWORD"
            sleep 0.8
            step tap "Sign In"
            step wait-for "Groceries" --within 10
            sleep 1.2
            step screenshot -o "$WORK/notes.png"
            sleep 3
            ;;
        duo)
            say "Folding the iPhone Duo"
            sleep 1
            step fold half-open
            sleep 1.2
            # Sweep the hinge down to 90° and up to 160°. Tether eases every move as Device Hub
            # does, so steps of 20° to 25° read as one slow, smooth sweep.
            for angle in 110 90; do step fold "$angle" | sed -n 's/^hinge_angle: /  hinge_angle: /p'; done
            sleep 0.8
            for angle in 125 160; do step fold "$angle" | sed -n 's/^hinge_angle: /  hinge_angle: /p'; done
            sleep 0.8
            step fold open
            sleep 1.2
            step tap "Trip ideas"
            step wait-for "Lisbon in spring" --within 5
            step screenshot -o "$WORK/duo-note.png"
            sleep 0.5
            step fold closed
            sleep 2.5
            step screenshot -o "$WORK/duo-closed.png"
            ;;
        loop) loop_run ;;
    esac
    echo "The scene took $((SECONDS - scene_start)) s (RECORD_SECONDS is $RECORD_SECONDS, from 1.5 s before it)."

    if [ -n "$capture_pid" ]; then
        say "Waiting for the recording to finish"
        wait "$capture_pid" && echo "Saved $RECORD"
        capture_pid=""
    fi
    exit 0
fi
# Bash abandons a compound command on some errors (a bad arithmetic expression, for one) and goes
# on with the next; a session must never go on into the part below.
[ "${1:-}" = "--session" ] && exit 1

# MARK: - Outside: build, create the simulator, run the session, delete it


mkdir -p "$WORK"
say "Building Notes Demo"
"$repo/Scripts/heavy.sh" "$here/build.sh" "$WORK" >/dev/null
xcrun swiftc -O -o "$WORK/helper" "$here/helper.swift"
xcrun swiftc -O -parse-as-library -o "$WORK/record-window" "$here/record-window.swift"
[ "$SCENE" = "loop" ] && xcrun swiftc -O -o "$WORK/loop-helper" "$here/loop-helper.swift"

if [ -z "${TETHER_APP:-}" ]; then
    say "Building Tether Debug into $DERIVED"
    (
        cd "$repo"
        Scripts/heavy.sh tuist generate --no-open
        Scripts/heavy.sh xcodebuild -jobs 8 -workspace Tether.xcworkspace -scheme Tether \
            -configuration Debug -destination platform=macOS -derivedDataPath "$DERIVED" build -quiet
    ) >"$WORK/build.log" 2>&1 || { echo "The build failed; see $WORK/build.log" >&2; exit 1; }
    TETHER_APP="$DERIVED/Build/Products/Debug/Tether.app"
fi
export TETHER_APP
[ "$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$TETHER_APP/Contents/Info.plist")" = "$debug_bundle_id" ] \
    || { echo "$TETHER_APP is not a Debug build of Tether." >&2; exit 1; }

# The newest iOS runtime that offers the device type (and, for notes, is iOS 26).
runtime="$(xcrun simctl list runtimes -j | /usr/bin/python3 -I -c '
import json, sys
device_type, prefix = sys.argv[1], sys.argv[2]
runtimes = [r for r in json.load(sys.stdin)["runtimes"]
            if r["isAvailable"] and r["platform"] == "iOS" and r["version"].startswith(prefix)
            and any(d["identifier"] == device_type for d in r.get("supportedDeviceTypes", []))]
runtimes.sort(key=lambda r: [int(p) for p in r["version"].split(".")])
print(runtimes[-1]["identifier"] if runtimes else "")' "$device_type" "$runtime_prefix")"
[ -n "$runtime" ] || { echo "No installed iOS runtime can run ${device_type##*.}${runtime_prefix:+ on iOS $runtime_prefix}." >&2; exit 1; }

say "Creating $device_name (${device_type##*.}, ${runtime##*.})"
udid="$(xcrun simctl create "$device_name" "$device_type" "$runtime")"
delete_simulator() {
    say "Deleting $device_name"
    xcrun simctl shutdown "$udid" >/dev/null 2>&1 || true
    xcrun simctl delete "$udid" || true
}
trap delete_simulator EXIT

say "Booting it (waits for the shared simulator slot)"
"$repo/Scripts/with-simulator.sh" "$udid" "$here/record.sh" --session
