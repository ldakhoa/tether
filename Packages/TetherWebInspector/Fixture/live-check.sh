#!/bin/bash
# Live check of TetherWebInspector against a simulator's web inspector service.
#
# Builds the fixture app and tether-webinspector, creates a simulator named TetherTest-Web, and in
# one Scripts/with-simulator.sh session: serves the fixture pages on 127.0.0.1 and opens one in
# Safari, launches the fixture app (once with a non-inspectable web view, then inspectable), and
# runs tether-webinspector against both: listing, JavaScript, selectors and rectangles (compared
# with a screenshot), console messages and navigation. Then it deletes the simulator. Headless: it
# never opens Simulator.app and never touches a pasteboard.
#
# On iOS 26.3 simulators a page's web content process sometimes crashes in JavaScriptCore (see
# PROTOCOL.md); the check reopens a page that does not answer and repeats the step, and says so.
#
#   Packages/TetherWebInspector/Fixture/live-check.sh [--record <dir>]
#   TETHER_WEB_RUNTIME=iOS-27-0 TETHER_WEB_DEVICE=iPhone-17-Pro Packages/TetherWebInspector/Fixture/live-check.sh
#
# --record writes every raw message of the session to <dir>/<step>/ (for test fixtures).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
package="$(cd "$here/.." && pwd)"
root="$(cd "$package/../.." && pwd)"
heavy="$root/Scripts/heavy.sh"
name="TetherTest-Web"
bundle="dev.tether.WebFixture"
derived="$here/.build/DerivedData"
app="$derived/Build/Products/Debug-iphonesimulator/WebFixture.app"
tool="$package/.build/debug/tether-webinspector"

# The session, inside the simulator slot, with the simulator booted.
if [ "${1:-}" = "--session" ]; then
    record="${2:-}"
    udid="$TETHER_SIM_UDIDS"
    work="$(mktemp -d)"
    server=""
    cleanup() {
        if [ -n "$server" ]; then kill "$server" 2>/dev/null || true; fi
        rm -rf "$work"
    }
    trap cleanup EXIT

    step() { echo; echo "==> $*"; }
    # Runs tether-webinspector, recording into <record>/<label> when asked.
    wi() {
        local label="$1"
        shift
        if [ -n "$record" ]; then
            "$tool" "$@" --udid "$udid" --record "$record/$label"
        else
            "$tool" "$@" --udid "$udid"
        fi
    }
    # The page under test and how to reopen it (a new web content process), set per part.
    page=""
    reopen=""
    reopen_safari() { xcrun simctl openurl "$udid" "$base/index.html"; }
    reopen_app() { xcrun simctl launch --terminate-running-process "$udid" "$bundle" >/dev/null; }
    # Waits until the page answers; reopens it when it does not.
    answering() {
        for attempt in 1 2 3; do
            if "$tool" eval 'document.readyState' --page "$page" --udid "$udid" --timeout 3 2>/dev/null \
                | grep -q 'result string: complete'; then
                return 0
            fi
            echo "(the page did not answer; reopening it, attempt $attempt)" >&2
            "$reopen" >/dev/null
            sleep 4
        done
        return 1
    }
    # Runs a page step; when it fails (see the crash in PROTOCOL.md), reopens the page and repeats
    # it, up to twice, saying so.
    again() {
        for attempt in 1 2; do
            if wi "$@"; then return 0; fi
            echo "(the step failed; reopening the page and repeating it, attempt $attempt)" >&2
            "$reopen" >/dev/null
            sleep 4
            answering
        done
        wi "$@"
    }
    # Prints a string the page evaluates to, with the same retries.
    value() {
        for attempt in 1 2 3; do
            if out="$("$tool" eval "$1" --page "$page" --udid "$udid")"; then
                sed -n 's/^result string: //p' <<<"$out"
                return 0
            fi
            echo "(the page did not answer; reopening it, attempt $attempt)" >&2
            "$reopen" >/dev/null
            sleep 4
            answering
        done
        return 1
    }
    # Screenshot in points: the device is 3x.
    red_box() {
        xcrun simctl io "$udid" screenshot --type=png "$work/shot.png" >/dev/null 2>&1
        python3 -I "$here/find-red-box.py" "$work/shot.png" 3
    }

    port="$(python3 -I -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')"
    python3 -I -m http.server "$port" --bind 127.0.0.1 --directory "$here/Resources" >/dev/null 2>&1 &
    server=$!
    sleep 1
    base="http://127.0.0.1:$port"

    xcrun simctl install "$udid" "$app"

    step "Nothing running with web content"
    wi empty list || true

    step "The fixture app with a web view that is not inspectable"
    xcrun simctl launch "$udid" "$bundle" -notInspectable >/dev/null
    sleep 3
    wi not-inspectable list || true
    sleep 2
    echo "screenshot (the page is drawn) $(red_box)"
    xcrun simctl terminate "$udid" "$bundle" || true

    step "Safari showing a local page"
    page=safari
    reopen=reopen_safari
    xcrun simctl openurl "$udid" "$base/index.html"
    for _ in $(seq 1 30); do
        if "$tool" list --udid "$udid" 2>/dev/null | grep -q "127.0.0.1:$port/index.html"; then break; fi
        sleep 1
    done
    answering
    wi safari-list list
    again safari-eval eval 'document.title + " | " + navigator.userAgent.includes("Safari") + " | " + (2 + 3)' --page safari
    again safari-throw eval 'nope.missing' --page safari
    again safari-query query '.note' --page safari
    again safari-rect rect '#target' --page safari --full-width --top 62
    echo "screenshot $(red_box)"
    again safari-console console --page safari --seconds 1 --trigger 'console.log("hello from safari"); console.error("an error", 42)'
    again safari-navigate navigate "$base/second.html" --page safari
    again safari-back navigate "$base/index.html" --page safari

    step "The fixture app, inspectable"
    page="$bundle"
    reopen=reopen_app
    xcrun simctl launch "$udid" "$bundle" >/dev/null
    sleep 3
    answering
    wi app-list list
    again app-eval eval '[document.title, location.protocol, window.tetherWebViewFrame].join(" | ")' --page "$bundle"
    again app-dom dom --depth 3 --page "$bundle"
    again app-query query '#target' --html --page "$bundle"
    frame="$(value 'window.tetherWebViewFrame.join(",")')"
    again app-rect rect '#target' --page "$bundle" --frame "$frame"
    echo "screenshot $(red_box)"
    again app-console console --page "$bundle" --seconds 1 --trigger 'document.getElementById("target").click()'
    second="$(value 'location.href.replace("index.html", "second.html")')"
    again app-navigate navigate "$second" --page "$bundle"
    again app-console-2 console --page "$bundle" --seconds 0.5
    again app-reload reload --page "$bundle"
    wi app-missing query '#nothing-here' --page "$bundle"
    wi app-missing-rect rect '#nothing-here' --page "$bundle" || true
    exit
fi

record=""
if [ "${1:-}" = "--record" ]; then
    record="$(mkdir -p "$2" && cd "$2" && pwd)"
fi

if xcrun simctl list devices | grep -q "$name ("; then
    echo "A simulator named $name already exists; delete it first." >&2
    exit 1
fi

# Override with TETHER_WEB_RUNTIME / TETHER_WEB_DEVICE (simctl identifiers), e.g. iOS-27-0 and
# iPhone-17-Pro to avoid the iOS 26.3 crash.
runtime="com.apple.CoreSimulator.SimRuntime.${TETHER_WEB_RUNTIME:-iOS-26-3}"
devicetype="com.apple.CoreSimulator.SimDeviceType.${TETHER_WEB_DEVICE:-iPhone-17}"

echo "==> Building the fixture app"
(cd "$here" && tuist generate --no-open >/dev/null)
# The generated workspace is not ignored by git and holds absolute paths; the build uses the project.
rm -rf "$here/WebFixture.xcworkspace"
"$heavy" xcodebuild -jobs 8 -quiet -project "$here/WebFixture.xcodeproj" -scheme WebFixture \
    -configuration Debug -sdk iphonesimulator -destination "generic/platform=iOS Simulator" \
    -derivedDataPath "$derived" build

echo "==> Building tether-webinspector"
(cd "$package" && "$heavy" swift build -j 8 --product tether-webinspector >/dev/null)

udid="$(xcrun simctl create "$name" "$devicetype" "$runtime")"
trap 'echo "==> Deleting $name ($udid)"; xcrun simctl delete "$udid"' EXIT
echo "==> Session on $name ($udid), $devicetype, $runtime"
"$root/Scripts/with-simulator.sh" "$udid" "$here/live-check.sh" --session "$record"
