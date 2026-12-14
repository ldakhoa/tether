#!/bin/bash
# Films Tether at work on Lakeside: the Debug build of Tether, live (not the demo), mirrors a
# simulator running Lakeside while an agent, here the `tether` command, drives it. Each scene is
# filmed from Tether's window and cut to a short loop (an MP4 and a WebP still of the same size).
# The agent scene is also cut to agent-sign-in.webp, the recording in the agent section of
# Tether's README.
#
#   SCENE=agent     an iPhone 17, the inspector on the Agent tab: the agent reads the sign-in
#                   screen, fills Email and Password, taps Sign in and waits for Lakeside Cabin.
#   SCENE=requests  an iPhone 17, the inspector on the Network tab, capture on and server.py
#                   rejecting iOS: the agent taps Reserve, "Booking failed" shows and the list
#                   shows POST /bookings 422.
#   SCENE=layers    an iPhone 17 and the View Inspector window on the listing: the layers turn from
#                   2D to 3D, the canvas zooms in and out, and they turn back to 2D.
#   SCENE=hinge     an iPhone Duo, the inspector hidden: open on the inner display's two panes,
#                   closed to the cover display, and opening again.
#   SCENE=themes    an iPhone 17 with Lakeside on screen: Tether goes from its dark look to
#                   Dracula, then Nord, then light. Settings ▸ Appearance is open beside the window
#                   (it is not filmed) and its theme buttons are pressed through Accessibility.
#   SCENE=all       every scene, the iPhone ones on one simulator and hinge on a second.
#
#   Tools/LakesideDemo/record.sh                                  # rehearse: no film, no clips
#   SCENE=all OUT=~/Desktop/clips Tools/LakesideDemo/record.sh    # film and cut every clip
#   SCENE=hinge OUT=/tmp/clips TETHER_APP=/path/Tether.app Tools/LakesideDemo/record.sh
#
# What it does:
#   1. Builds Lakeside, compiles this folder's window-helper.swift,
#      film-window.swift and film-helper.swift, and builds the Debug app (into a private derived
#      data folder) unless TETHER_APP names one already built.
#   2. Creates the simulators it needs (TetherTest-LakesideFilm, an iPhone 17 on the newest iOS
#      26; TetherTest-LakesideFilmDuo, an iPhone Duo on the newest runtime that offers it) and
#      boots each through Scripts/with-simulator.sh. Inside, it renames the simulator to "Test
#      iPhone" or "Test iPhone Duo" (the window's title shows it), installs Lakeside and pins the
#      status bar to 9:41.
#   3. For each scene: opens Lakeside in the state the scene starts from, starts the Debug app on
#      a socket of the run's own (/tmp/tether-film-<pid>.sock) with the simulator selected, a
#      1200x760 window, the device sidebar hidden (it would list every simulator on this Mac) and
#      the scene's inspector tab or window, waits until it is ready without a tool call, films
#      the window (film-window.swift, screenshots taken through ScreenCaptureKit) while it drives
#      the scene, and quits the app.
#   4. With OUT set, cuts each film to its clip: 1600x1014, 30 fps, H.264 (yuv420p, +faststart),
#      no sound, under about 2.5 MB, its last half second fading into its first frame so it loops,
#      and writes <scene>.mp4 and <scene>.webp (the frame that shows the scene best) to OUT.
#      The agent scene also writes agent-sign-in.webp there: the whole scene at the speed it
#      happened, as an animated WebP (1500x950, 15 frames a second, under about 1.6 MB), which
#      a README on GitHub plays where it would not play a film.
#   5. Puts the Debug app's preferences back as they were (unless another copy of the Debug app is
#      running, which shares them), stops server.py and deletes the simulators.
#
# Tether's own prompts never show: the app starts with -AskBeforeRiskyActions NO for the run (a
# launch argument, so the saved setting is not changed). Nothing posts mouse or keyboard events
# or brings a window to the front; the View Inspector's and Settings' controls are pressed with
# Accessibility actions, so the process running this needs Accessibility and Screen Recording
# permission. The film is made of screenshots rather than a capture stream, because macOS draws a
# sharing badge over a window's traffic lights for as long as a stream films it.
#
# Environment:
#   SCENE=<scene>|all     which scenes: one, a comma-separated list or all (default agent)
#   OUT=<folder>          film, and write the finished clips here (without it, a rehearsal: the
#                         scenes are driven but not filmed)
#   KEEP_FILMS=1          keep the uncut films (in $WORK/films)
#   TETHER_APP=<path>     a Debug Tether.app already built; skips building it
#   WORK=<folder>         builds, films and logs (default: under $TMPDIR)
#   DERIVED=<folder>      derived data folder for the Debug build (default: $WORK/derived)
#   PORT=<port>           server.py's port for the requests scene (default 8787)
#   EMAIL, PASSWORD       what the agent types in the agent scene (Lakeside's test account)
#
# Requires: Xcode with an iOS 26 runtime (and iOS 27.1 for hinge), ffmpeg with libx264, cwebp and
# img2webp (Homebrew's ffmpeg and webp), and the Rust core and bindings built when the app is
# built here.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
debug_bundle_id="dev.tether.Tether.debug"
app_bundle_id="com.example.LakesideDemo"

: "${SCENE:=agent}"
: "${WORK:=${TMPDIR:-/tmp}/tether-lakeside-film}"
: "${DERIVED:=$WORK/derived}"
: "${PORT:=8787}"
: "${EMAIL:=sam@example.com}"
: "${PASSWORD:=lakeside42}"
export SCENE WORK DERIVED PORT EMAIL PASSWORD OUT="${OUT:-}" KEEP_FILMS="${KEEP_FILMS:-}"

say() { printf '\033[1m==> %s\033[0m\n' "$*"; }
tool() {
    local path
    for path in "/opt/homebrew/bin/$1" "/usr/local/bin/$1"; do [ -x "$path" ] && { echo "$path"; return; }; done
    command -v "$1" || { echo "$1 is needed (brew install ${2:-$1})." >&2; exit 1; }
}

# MARK: - Inside the simulator session

if [ "${1:-}" = "--session" ]; then
    shift
    udid="$TETHER_SIM_UDIDS"
    display_name="$1"
    shift
    cli="$TETHER_APP/Contents/Helpers/tether"
    helper="$WORK/helper"
    film_helper="$WORK/film-helper"
    ffmpeg="$(tool ffmpeg)"
    prefs_backup="$WORK/debug-preferences.plist"
    # A short socket path under /tmp: the Agent tab shows it, so it is filmed.
    socket="/tmp/tether-film-$$.sock"
    tether_pid=""
    capture_pid=""
    server_pid=""
    mkdir -p "$WORK/films"

    tc() { TETHER_BUNDLE_ID="$debug_bundle_id" "$cli" --socket "$socket" "$@"; }
    t() { tc --no-launch --device "$udid" "$@"; }
    # Shows the command as the agent's step, then runs it.
    step() {
        printf '\033[36m$ tether %s\033[0m\n' "$*"
        t "$@"
    }
    # Writes "<name> <seconds since the film began>" to the scene's timeline.
    mark() {
        [ -n "${film_zero:-}" ] || return 0
        awk -v now="$("$film_helper" now)" -v zero="$film_zero" -v name="$1" \
            'BEGIN { printf "%s %.3f\n", name, now - zero }' >>"$timeline"
    }
    debug_pids() {
        lsappinfo find bundleid="$debug_bundle_id" | tr ' ' '\n' | grep '^ASN' | while read -r asn; do
            lsappinfo info -only pid "$asn" | sed -n 's/.*pid = \([0-9]*\).*/\1/p'
        done
    }
    lakeside() { xcrun simctl launch --terminate-running-process "$udid" "$app_bundle_id" "$@" >/dev/null; }

    quit_tether() {
        [ -n "$tether_pid" ] && kill -0 "$tether_pid" 2>/dev/null || { tether_pid=""; return 0; }
        # Quit as Tether ▸ Quit does; if it is still there after a few seconds, end it.
        tc app quit >/dev/null 2>&1 &
        local quit_pid=$!
        disown "$quit_pid"
        for _ in $(seq 1 25); do kill -0 "$tether_pid" 2>/dev/null || break; sleep 0.2; done
        kill "$quit_pid" 2>/dev/null || true
        kill -0 "$tether_pid" 2>/dev/null && kill "$tether_pid"
        for _ in $(seq 1 25); do kill -0 "$tether_pid" 2>/dev/null || break; sleep 0.2; done
        tether_pid=""
    }
    finish() {
        set +e
        [ -n "$capture_pid" ] && kill -0 "$capture_pid" 2>/dev/null && wait "$capture_pid"
        quit_tether
        [ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null
        if [ -f "$prefs_backup" ]; then
            if [ -n "$(debug_pids)" ]; then
                echo "Another Tether Debug is running and shares the preferences, so they were left as they are."
            else
                echo "Tether Debug preferences put back: $("$helper" prefs-restore "$debug_bundle_id" "$prefs_backup")"
            fi
        fi
        xcrun simctl status_bar "$udid" clear >/dev/null 2>&1
    }
    trap finish EXIT

    if xcrun simctl list devices | grep -F "    $display_name (" | grep -vq "$udid"; then
        echo "Another simulator is already called \"$display_name\"." >&2
        exit 1
    fi
    xcrun simctl rename "$udid" "$display_name"
    xcrun simctl install "$udid" "$WORK/ios/LakesideDemo.app"
    xcrun simctl status_bar "$udid" override --time 9:41 --batteryState charged --batteryLevel 100 \
        --cellularMode active --cellularBars 4 --wifiBars 3 --dataNetwork wifi
    xcrun simctl ui "$udid" appearance light
    rm -f "$prefs_backup"
    "$helper" prefs-save "$debug_bundle_id" "$prefs_backup"

    # Starts the Debug app for one scene and waits, without a tool call (each would show in the
    # Agent tab and raise the "is using this device" banner), until its server is on and it has
    # selected the simulator. Sets tether_pid and window_id (the main window).
    start_tether() {
        rm -f "$socket" "$socket.state"
        # Launch arguments land in the argument domain: they win over the saved preferences for
        # this run without changing them. The device canvas stays closed: left open at the last
        # quit, it would come back with its own devices and take the selection. Times and numbers
        # are written the English way, whatever this Mac's formats are.
        TETHER_MCP_SOCKET="$socket" "$TETHER_APP/Contents/MacOS/Tether" \
            -DemoSelect "$display_name" -DemoWindowSize 1200x760 -DemoSidebar hidden \
            -SidebarGroups simulators -SidebarFilter "" -DeviceCanvasShown NO \
            -MCPServerEnabled YES -RemoteControlEnabled NO -StopSimulatorsOnQuit NO \
            -AskBeforeRiskyActions NO -ApplePersistenceIgnoreState YES -AppleLocale en_US \
            "$@" >"$WORK/tether-$scene.log" 2>&1 &
        tether_pid=$!
        disown "$tether_pid"
        local ready=0
        for _ in $(seq 1 120); do
            kill -0 "$tether_pid" 2>/dev/null || { echo "Tether Debug quit; see $WORK/tether-$scene.log" >&2; return 1; }
            if [ -S "$socket" ] && grep -q "\"pid\":$tether_pid,.*\"server\":\"on\"" "$socket.state" 2>/dev/null \
                && [ "$(defaults read "$debug_bundle_id" SidebarSelection 2>/dev/null)" = "$udid" ]; then
                ready=1
                break
            fi
            sleep 0.5
        done
        if [ "$ready" != 1 ]; then
            # Say what it did instead: which device its window shows and which it lists.
            echo "Tether Debug did not select $display_name ($udid) in time." >&2
            echo "  selected: $(defaults read "$debug_bundle_id" SidebarSelection 2>/dev/null || echo nothing)" >&2
            echo "  server: $(cat "$socket.state" 2>/dev/null || echo "no state file")" >&2
            echo "  lists: $(tc --no-launch --timeout 20 devices list 2>&1 | grep -F "$udid" || echo "no such device")" >&2
            return 1
        fi
        window_id=""
        for _ in $(seq 1 40); do
            window_id="$("$helper" window-id "$tether_pid" 2>/dev/null | cut -d' ' -f1)" && [ -n "$window_id" ] && break
            sleep 0.25
        done
        [ -n "$window_id" ] || { echo "Tether Debug has no window." >&2; return 1; }
        # Let the mirror connect and its first frames arrive.
        sleep 6
    }

    # The id of Tether's window other than the main one (the View Inspector), once it is open.
    other_window() {
        local line
        for _ in $(seq 1 80); do
            line="$("$film_helper" windows "$tether_pid" | awk -v main="$window_id" '$1 != main { print $1; exit }' || true)"
            [ -n "$line" ] && { echo "$line"; return 0; }
            sleep 0.25
        done
        return 1
    }

    # Films window $1 for $2 seconds in the background, when OUT is set.
    film() {
        film_zero=""
        [ -n "$OUT" ] || return 0
        raw="$WORK/films/$scene.mov"
        timeline="$WORK/films/$scene.timeline"
        rm -f "$raw" "$timeline"
        "$WORK/film-window" "$1" "$2" "$raw" >/dev/null &
        capture_pid=$!
        film_zero="$("$film_helper" wait-file "$raw" 30)"
        sleep 0.5
    }
    film_done() {
        [ -n "$capture_pid" ] || return 0
        wait "$capture_pid" || { echo "Filming $scene failed." >&2; capture_pid=""; return 1; }
        capture_pid=""
    }
    at() { awk -v name="$1" '$1 == name { print $2; exit }' "$timeline"; }
    # The time of mark $1 in the film, plus $2 seconds.
    tm() { awk -v v="$(at "$1")" -v o="${2:-0}" 'BEGIN { printf "%.3f", v + o }'; }

    # Cuts the film from <from> to <to> into the clip, with the still taken at <still> (all in
    # seconds of the film). A span longer than 7.8 s plays faster, evenly, so the clip stays under
    # 8 s (it says so). The clip's last half second fades into its first frame, so it loops
    # without a jump.
    cut_clip() {
        [ -n "$OUT" ] || return 0
        local from="$1" to="$2" still="$3" fade=0.5 crf=22 clip="$OUT/$scene.mp4" speed length offset
        speed="$(awk -v a="$from" -v b="$to" 'BEGIN { s = (b - a) / 7.8; printf "%.4f", (s > 1 ? s : 1) }')"
        length="$(awk -v a="$from" -v b="$to" -v s="$speed" -v f="$fade" 'BEGIN { printf "%.3f", (b - a) / s - f }')"
        offset="$(awk -v l="$length" -v f="$fade" 'BEGIN { printf "%.3f", l - f }')"
        mkdir -p "$OUT"
        local chain="[0:v]setpts=(PTS-STARTPTS)/$speed,fps=30,scale=1600:1014:flags=lanczos,setsar=1,split[a][b];"
        chain+="[a]trim=start=$fade:duration=$length,setpts=PTS-STARTPTS[body];"
        chain+="[b]trim=start=0:duration=$fade,setpts=PTS-STARTPTS[head];"
        chain+="[body][head]xfade=transition=fade:duration=$fade:offset=$offset,format=yuv420p[v]"
        while :; do
            "$ffmpeg" -v error -y -ss "$from" -t "$(awk -v a="$from" -v b="$to" 'BEGIN { print b - a + 0.3 }')" -i "$raw" \
                -filter_complex "$chain" -map "[v]" -an -c:v libx264 -preset slow -crf "$crf" \
                -profile:v high -pix_fmt yuv420p -r 30 -movflags +faststart "$clip"
            [ "$(stat -f %z "$clip")" -le 2500000 ] || [ "$crf" -ge 34 ] && break
            crf=$((crf + 2))
        done
        "$ffmpeg" -v error -y -i "$clip" -frames:v 1 -update 1 -vf "select='gte(t,$(awk -v x="$still" -v a="$from" -v s="$speed" -v f="$fade" -v l="$length" \
            'BEGIN { t = (x - a) / s - f; if (t < 0) t = 0; if (t > l - 0.6) t = l - 0.6; printf "%.3f", t }'))'" \
            "$WORK/films/$scene-still.png"
        "$(tool cwebp webp)" -quiet -q 82 -m 6 "$WORK/films/$scene-still.png" -o "$OUT/$scene.webp"
        echo "$clip: $(stat -f %z "$clip") bytes, ${length}s at ${speed}x (crf $crf); $OUT/$scene.webp: $(stat -f %z "$OUT/$scene.webp") bytes"
        [ -n "$KEEP_FILMS" ] || rm -f "$raw"
    }

    # Cuts the film from <from> to <to> (seconds of the film) into $OUT/<name>.webp, an animated
    # WebP that plays the scene at the speed it happened and starts again: 1500x950, 15 frames a
    # second, its last frame held for two seconds. Lowers the quality until the file is under
    # about 1.6 MB. Run before cut_clip, which deletes the film.
    cut_recording() {
        [ -n "$OUT" ] || return 0
        local from="$1" to="$2" picture="$OUT/$3.webp" frames="$WORK/films/$scene-frames" quality=75
        local img2webp frame last arguments
        img2webp="$(tool img2webp webp)"
        rm -rf "$frames"
        mkdir -p "$frames" "$OUT"
        "$ffmpeg" -v error -y -ss "$from" -t "$(awk -v a="$from" -v b="$to" 'BEGIN { print b - a }')" -i "$raw" \
            -vf "fps=15,scale=1500:950:flags=lanczos" "$frames/%04d.png"
        last="$(ls "$frames" | tail -n 1)"
        [ -n "$last" ] || { echo "No frames for $picture." >&2; return 1; }
        while :; do
            # A frame's options hold for the frames after it, so only the last one names its own.
            arguments=(-loop 0 -kmax 30 -lossy -q "$quality" -m 6 -d 67)
            for frame in "$frames"/*.png; do
                [ "$frame" != "$frames/$last" ] || arguments+=(-d 2000)
                arguments+=("$frame")
            done
            "$img2webp" "${arguments[@]}" -o "$picture" >/dev/null
            [ "$(stat -f %z "$picture")" -le 1600000 ] || [ "$quality" -le 35 ] && break
            quality=$((quality - 10))
        done
        rm -rf "$frames"
        echo "$picture: $(stat -f %z "$picture") bytes (quality $quality)"
    }

    # MARK: Scenes

    scene_agent() {
        lakeside -LakesideSignedIn NO
        start_tether -DemoInspector shown -DemoInspectorTab agent -DemoAppearance dark -DemoTheme system
        film "$window_id" 24
        mark start
        step elements --interactive >/dev/null
        sleep 0.6
        step fill "Email=$EMAIL" "Password=$PASSWORD"
        sleep 0.4
        step tap "Sign in"
        step wait-for "Lakeside Cabin" --within 10
        mark listing
        sleep 2.5
        film_done
        [ -z "$OUT" ] || cut_recording "$(tm start -0.3)" "$(tm listing 2.2)" agent-sign-in
        [ -z "$OUT" ] || cut_clip "$(tm start -0.3)" "$(tm listing 1.6)" "$(tm listing 1)"
    }

    scene_requests() {
        "$(command -v python3)" "$here/server.py" --port "$PORT" --reject ios >"$WORK/server.log" 2>&1 &
        server_pid=$!
        start_tether -DemoInspector shown -DemoInspectorTab network -DemoAppearance dark -DemoTheme system
        # On an iOS simulator the tab opens on App Metrics; the captured requests are under Proxy.
        "$film_helper" press "$tether_pid" "$display_name" AXRadioButton Proxy --within 10 >/dev/null
        # Capture first, then Lakeside, so its requests go through the proxy. Waits out the "is
        # using this device" banner these calls raise.
        t network start >/dev/null
        t network clear >/dev/null 2>&1 || true
        t launch "$app_bundle_id" --restart -- -LakesideSignedIn YES -LakesideServer "http://127.0.0.1:$PORT" >/dev/null
        t wait-for --id reserve --within 15 >/dev/null
        sleep 5
        film "$window_id" 20
        mark start
        step tap Reserve
        step wait-for "Booking failed" --within 10
        mark failed
        sleep 1
        step network requests --method POST
        mark listed
        sleep 3
        film_done
        t network stop >/dev/null || true
        kill "$server_pid" 2>/dev/null || true
        server_pid=""
        [ -z "$OUT" ] || cut_clip "$(tm start -0.6)" "$(tm listed 2)" "$(tm listed 1)"
    }

    scene_layers() {
        lakeside -LakesideSignedIn YES
        start_tether -DemoInspector hidden -DemoAppearance dark -DemoTheme system -DemoOpenViewInspector YES
        local views
        views="$(other_window)" || { echo "The View Inspector did not open." >&2; return 1; }
        # Reading a live app's views takes a relaunch, which starts Lakeside signed out. The window
        # is titled View Inspector until it shows an app, then by the app's name.
        "$film_helper" press "$tether_pid" "" AXButton "Relaunch to Inspect" --within 20 >/dev/null
        t wait-for --id email --within 30 >/dev/null
        t fill "#email=$EMAIL" "#password=$PASSWORD" --submit >/dev/null
        t wait-for --id listing_title --within 15 >/dev/null
        sleep 1
        "$film_helper" press "$tether_pid" Lakeside AXRadioButton 2D >/dev/null
        "$film_helper" press "$tether_pid" Lakeside AXButton Reload >/dev/null
        sleep 5
        film "$views" 16
        mark start
        "$film_helper" press "$tether_pid" Lakeside AXRadioButton 3D
        sleep 1.6
        "$film_helper" slide "$tether_pid" Lakeside Zoom -0.69 -0.35 1.2
        sleep 1.2
        "$film_helper" slide "$tether_pid" Lakeside Zoom -0.35 -0.69 1
        sleep 0.4
        "$film_helper" press "$tether_pid" Lakeside AXRadioButton 2D
        mark flat
        sleep 1.5
        film_done
        [ -z "$OUT" ] || cut_clip "$(tm start -0.5)" "$(tm flat 1.6)" "$(tm start 2.2)"
    }

    scene_hinge() {
        lakeside -LakesideSignedIn YES
        start_tether -DemoInspector hidden -DemoAppearance dark -DemoTheme system
        # A session whose input service did not answer at start has no hinge control; a reconnect
        # brings it back.
        if ! t fold open >/dev/null 2>&1; then
            t mirror reconnect >/dev/null
            sleep 4
            t fold open >/dev/null
        fi
        sleep 5
        film "$window_id" 14
        mark start
        sleep 1.6
        step fold closed | sed -n 's/^hinge_angle: /  hinge_angle: /p'
        mark closed
        sleep 1.8
        # Opening blanks the inner display for about two seconds while the simulator switches
        # displays; the clip ends as it begins to, fading into its first frame (the open device).
        mark opening
        step fold open | sed -n 's/^hinge_angle: /  hinge_angle: /p'
        sleep 1
        film_done
        [ -z "$OUT" ] || cut_clip "$(tm start -0.2)" "$(tm opening 0.8)" "$(tm start 0.6)"
    }

    scene_themes() {
        lakeside -LakesideSignedIn YES
        # Settings ▸ Appearance's own controls, pressed through Accessibility: launch arguments
        # (-DemoAppearance, or the theme store's keys) would hold the look where they set it. The
        # choices are saved preferences, put back when the run ends.
        start_tether -DemoInspector shown -DemoInspectorTab settings -DemoOpenSettings YES \
            -DemoSettingsTab appearance
        "$film_helper" press "$tether_pid" Appearance AXButton System --within 20 >/dev/null
        "$film_helper" press "$tether_pid" Appearance AXRadioButton Dark >/dev/null
        sleep 2
        film "$window_id" 15
        mark start
        sleep 0.5
        "$film_helper" press "$tether_pid" Appearance AXButton Dracula
        mark dracula
        sleep 1.6
        "$film_helper" press "$tether_pid" Appearance AXButton Nord
        mark nord
        sleep 1.6
        # Dracula and Nord are dark only and ignore the Light choice, so System comes first.
        "$film_helper" press "$tether_pid" Appearance AXButton System
        "$film_helper" press "$tether_pid" Appearance AXRadioButton Light
        mark light
        sleep 1.8
        film_done
        [ -z "$OUT" ] || cut_clip "$(tm start)" "$(tm light 1.6)" "$(tm dracula 0.9)"
    }

    # Runs one scene in a subshell, where set -e stops it at the first failing step (in an `if` or
    # `until` condition it would not), and the subshell's own exit trap quits what it started.
    run_scene() {
        trap 'set +e; [ -n "$capture_pid" ] && kill "$capture_pid" 2>/dev/null; quit_tether
              [ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null' EXIT
        "scene_$1"
    }
    failed=()
    for scene in "$@"; do
        say "Scene $scene on $display_name"
        for attempt in 1 2; do
            set +e
            (set -e; run_scene "$scene")
            status=$?
            set -e
            [ "$status" = 0 ] && break
            if [ "$attempt" = 2 ]; then
                echo "Scene $scene failed twice." >&2
                failed+=("$scene")
                break
            fi
            say "Trying $scene again"
            sleep 3
        done
    done
    [ ${#failed[@]} = 0 ] || { echo "Not filmed: ${failed[*]}" >&2; exit 1; }
    exit 0
fi
# Bash abandons a compound command on some errors and goes on with the next; a session must never
# go on into the part below.
[ "${1:-}" = "--session" ] && exit 1

# MARK: - Outside: build, create the simulators, run the sessions, delete them

phone_scenes=()
duo_scenes=()
for name in $(echo "${SCENE/all/agent,requests,layers,themes,hinge}" | tr ',' ' '); do
    case "$name" in
        hinge) duo_scenes+=(hinge) ;;
        agent | requests | layers | themes) phone_scenes+=("$name") ;;
        *) echo "SCENE is agent, requests, layers, hinge, themes, a list of them (agent,hinge) or all." >&2; exit 64 ;;
    esac
done
if [ -n "${OUT:-}" ]; then
    tool ffmpeg >/dev/null
    tool cwebp webp >/dev/null
    tool img2webp webp >/dev/null
    "$(tool ffmpeg)" -hide_banner -encoders 2>/dev/null | grep -q libx264 || { echo "ffmpeg needs libx264." >&2; exit 1; }
    mkdir -p "$OUT"
    OUT="$(cd "$OUT" && pwd)"
    export OUT
fi

mkdir -p "$WORK"
say "Building Lakeside and the helpers"
"$repo/Scripts/heavy.sh" "$here/build-ios.sh" "$WORK/ios" >/dev/null
xcrun swiftc -O -o "$WORK/helper" "$repo/Tools/LakesideDemo/window-helper.swift"
xcrun swiftc -O -parse-as-library -o "$WORK/film-window" "$here/film-window.swift"
xcrun swiftc -O -o "$WORK/film-helper" "$here/film-helper.swift"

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

# The newest iOS runtime that offers the device type (and starts with the prefix).
runtime_for() {
    xcrun simctl list runtimes -j | /usr/bin/python3 -I -c '
import json, sys
device_type, prefix = sys.argv[1], sys.argv[2]
runtimes = [r for r in json.load(sys.stdin)["runtimes"]
            if r["isAvailable"] and r["platform"] == "iOS" and r["version"].startswith(prefix)
            and any(d["identifier"] == device_type for d in r.get("supportedDeviceTypes", []))]
runtimes.sort(key=lambda r: [int(p) for p in r["version"].split(".")])
print(runtimes[-1]["identifier"] if runtimes else "")' "$1" "$2"
}

created=()
delete_simulators() {
    local udid
    for udid in ${created[@]+"${created[@]}"}; do
        say "Deleting simulator $udid"
        xcrun simctl shutdown "$udid" >/dev/null 2>&1 || true
        xcrun simctl delete "$udid" || true
    done
}
trap delete_simulators EXIT

# film <name> <device type> <runtime prefix> <display name> <scene>...
film_on() {
    local name="$1" device_type="$2" prefix="$3" display_name="$4" runtime udid
    shift 4
    runtime="$(runtime_for "$device_type" "$prefix")"
    [ -n "$runtime" ] || { echo "No installed iOS runtime can run ${device_type##*.}${prefix:+ on iOS $prefix}." >&2; exit 1; }
    say "Creating $name (${device_type##*.}, ${runtime##*.})"
    udid="$(xcrun simctl create "$name" "$device_type" "$runtime")"
    created+=("$udid")
    say "Booting it (waits for the shared simulator slot)"
    "$repo/Scripts/with-simulator.sh" "$udid" "$here/record.sh" --session "$display_name" "$@" || status=1
}
status=0

[ ${#phone_scenes[@]} -gt 0 ] && film_on TetherTest-LakesideFilm \
    com.apple.CoreSimulator.SimDeviceType.iPhone-17 "26." "Test iPhone" "${phone_scenes[@]}"
[ ${#duo_scenes[@]} -gt 0 ] && film_on TetherTest-LakesideFilmDuo \
    com.apple.CoreSimulator.SimDeviceType.iPhone-Duo "" "Test iPhone Duo" "${duo_scenes[@]}"
[ -z "${OUT:-}" ] || say "Clips are in $OUT"
exit "$status"
