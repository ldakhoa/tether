#!/bin/bash
# Live check of the view probe against a real app on a simulator.
#
# Builds the probe, the fixture app and the tether-viewprobe tool, creates a simulator named
# TetherTest-ViewProbe, and in one Scripts/with-simulator.sh session:
#
#   1. launches the fixture without the probe and checks nothing was loaded or served;
#   2. launches it with the probe on its UIKit screen, prints the hierarchy, a view's details and
#      constraints, and writes layer images, group images (a layer with its sublayers) and a
#      screenshot;
#   3. sends it to the background and brings it back;
#   4. launches it again on its SwiftUI screen and checks it got a fresh socket;
#   5. turns on the simulator's application accessibility and reads SwiftUI's elements;
#
# and checks that the secure fields' text never appears in anything the probe sent. Then it
# deletes the simulator. Headless: it never opens Simulator.app, never posts input events and
# never touches the pasteboard. The output folder is printed at the end and kept.
#
#   Packages/TetherViewProbe/Fixture/live-check.sh
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
package="$(cd "$here/.." && pwd)"
root="$(cd "$here/../../.." && pwd)"
heavy="$root/Scripts/heavy.sh"
name="TetherTest-ViewProbe"
bundle="dev.tether.ViewProbeFixture"
derived="$here/.build/DerivedData"
app="$derived/Build/Products/Debug-iphonesimulator/ViewProbeFixture.app"
library="$package/Probe/build/TetherViewProbe.dylib"
uikit_secret="fixture-secret-7731"
swiftui_secret="swiftui-secret-4420"

# The session, inside the simulator slot, with the simulator booted.
if [ "${1:-}" = "--session" ]; then
    udid="$TETHER_SIM_UDIDS"
    out="$TETHER_VIEWPROBE_OUT"
    tool="$TETHER_VIEWPROBE_TOOL"
    failures=0
    pass() { echo "PASS  $*"; }
    fail() { echo "FAIL  $*"; failures=$((failures + 1)); }
    probe() { "$tool" "$1" --udid "$udid" --bundle "$bundle" "${@:2}"; }
    launch() { xcrun simctl launch "$@" | awk '{print $NF}'; }
    wait_for() {  # wait_for <path>: up to 15 s
        for _ in $(seq 1 60); do [ -e "$1" ] && return 0; sleep 0.25; done
        return 1
    }

    xcrun simctl install "$udid" "$app"
    folder="$("$tool" env --udid "$udid" --bundle "$bundle" --library "$library" | sed -n 's/^TETHER_VIEWPROBE_DIR=//p')"
    echo "==> Socket folder: $folder ($(stat -f '%Lp' "$folder"))"

    echo "==> 1. Launch without the probe"
    pid="$(launch "$udid" "$bundle")"
    sleep 3
    if [ -e "$folder/$pid.sock" ]; then fail "a socket appeared without the probe"; else pass "no socket without the probe"; fi
    if lsof -p "$pid" 2>/dev/null | grep -q TetherViewProbe.dylib; then fail "the probe was loaded"; else pass "the probe library is not loaded"; fi
    if message="$(probe hierarchy 2>&1)"; then
        fail "hierarchy answered without the probe"
    else
        pass "hierarchy without the probe says: $message"
    fi
    xcrun simctl terminate "$udid" "$bundle"

    echo "==> 2. Launch with the probe (UIKit screen)"
    environment=()
    while IFS= read -r line; do environment+=("$line"); done < <("$tool" env --udid "$udid" --bundle "$bundle" --library "$library" --simctl)
    printf '    %s\n' "${environment[@]}"
    first="$(env "${environment[@]}" xcrun simctl launch --terminate-running-process "$udid" "$bundle" | awk '{print $NF}')"
    if wait_for "$folder/$first.sock"; then pass "socket $first.sock appeared"; else fail "no socket for pid $first"; fi
    if lsof -p "$first" 2>/dev/null | grep -q TetherViewProbe.dylib; then pass "the probe library is loaded"; else fail "the probe library is not loaded"; fi
    echo "    socket mode $(stat -f '%Lp' "$folder/$first.sock"), info $(cat "$folder/$first.json")"
    sleep 2  # let the first screen appear and scroll
    "$tool" apps --udid "$udid" | tee "$out/apps.txt"
    grep -q "pid $first  active" "$out/apps.txt" && pass "listed as active" || fail "not listed as active"
    probe hierarchy > "$out/hierarchy-uikit.txt" && pass "hierarchy ($(wc -l < "$out/hierarchy-uikit.txt") lines)" || fail "hierarchy"
    probe raw --method hierarchy > "$out/hierarchy-uikit.json" || fail "raw hierarchy"
    for target in fixture.cardLabel fixture.card fixture.stack fixture.scroll fixture.password fixture.title; do
        probe details --accessibility-id "$target" > "$out/details-$target.txt" && pass "details of $target" || fail "details of $target"
    done
    password_id="$(grep -o '#[0-9]*' <(grep 'fixture.password' "$out/hierarchy-uikit.txt") | head -1 | tr -d '#' || true)"
    probe raw --method details --id "$password_id" > "$out/details-password.json" || fail "raw details of the password field"
    probe layer-image --accessibility-id fixture.card --out "$out/layer-card.png" && pass "layer image of the card" || fail "layer image"
    probe layer-image --accessibility-id fixture.title --out "$out/layer-title.png" || fail "layer image of the title"
    # Group images: the card with everything in it, and the stack that holds the password field
    # (whose typed text must not be drawn; look at the PNG to check).
    if probe layer-image --accessibility-id fixture.card --sublayers --out "$out/group-card.png" | tee "$out/group-card.txt" \
        && grep -q "with sublayers" "$out/group-card.txt"; then
        pass "group image of the card"
    else
        fail "group image of the card"
    fi
    probe layer-image --accessibility-id fixture.stack --sublayers --out "$out/group-stack.png" || fail "group image of the stack"
    probe layer-image --accessibility-id fixture.password --sublayers --out "$out/group-password.png" || fail "group image of the password field"
    probe screenshot --out "$out/screenshot-uikit.png" && pass "screenshot" || fail "screenshot"

    echo "==> 3. Background and back"
    xcrun simctl launch "$udid" com.apple.Preferences >/dev/null
    sleep 1
    probe hierarchy > "$out/hierarchy-background.txt" 2>&1 && pass "hierarchy just after going to the background: $(head -1 "$out/hierarchy-background.txt")" \
        || echo "INFO  just after going to the background: $(cat "$out/hierarchy-background.txt")"
    sleep 15
    if probe hierarchy > "$out/hierarchy-suspended.txt" 2>&1; then
        echo "INFO  15 s in the background, it still answers: $(head -1 "$out/hierarchy-suspended.txt")"
    else
        echo "INFO  15 s in the background: $(cat "$out/hierarchy-suspended.txt")"
    fi
    "$tool" apps --udid "$udid"
    # The client gave up on the suspended app above; its hello is still waiting in the socket. The
    # app must survive answering it once resumed (writing to a closed socket must not kill it).
    again="$(launch "$udid" "$bundle")"  # an app already running is brought to the front
    sleep 2
    [ "$again" = "$first" ] && pass "same process brought back ($again)" || echo "INFO  relaunch gave pid $again (was $first)"
    probe hierarchy > "$out/hierarchy-back.txt" 2>&1 && pass "hierarchy after coming back: $(head -1 "$out/hierarchy-back.txt")" || fail "hierarchy after coming back: $(cat "$out/hierarchy-back.txt")"
    xcrun simctl terminate "$udid" com.apple.Preferences >/dev/null 2>&1 || true

    echo "==> 4. Second launch with the probe (SwiftUI screen)"
    second="$(env "${environment[@]}" xcrun simctl launch --terminate-running-process "$udid" "$bundle" -FixtureTab swiftui | awk '{print $NF}')"
    if wait_for "$folder/$second.sock"; then pass "fresh socket $second.sock"; else fail "no socket for pid $second"; fi
    sleep 2
    "$tool" apps --udid "$udid" | tee "$out/apps-second.txt"
    if [ -e "$folder/$first.sock" ]; then fail "the first launch's socket is still there"; else pass "the first launch's socket was cleaned up"; fi
    probe hierarchy > "$out/hierarchy-swiftui.txt" && pass "SwiftUI hierarchy ($(wc -l < "$out/hierarchy-swiftui.txt") lines)" || fail "SwiftUI hierarchy"
    probe raw --method hierarchy > "$out/hierarchy-swiftui.json" || fail "raw SwiftUI hierarchy"
    probe screenshot --out "$out/screenshot-swiftui.png" || fail "SwiftUI screenshot"
    hosting_id="$(grep -m1 'SwiftUI hostingView' "$out/hierarchy-swiftui.txt" | grep -o '#[0-9]*' | head -1 | tr -d '#' || true)"
    if [ -n "$hosting_id" ]; then
        probe layer-image --id "$hosting_id" --out "$out/layer-swiftui-hosting.png" || true
    fi
    elements="$(grep -c 'accessibility element' "$out/hierarchy-swiftui.txt" || true)"
    echo "INFO  SwiftUI accessibility elements with accessibility off: $elements"
    xcrun simctl terminate "$udid" "$bundle"

    echo "==> 5. SwiftUI with the simulator's application accessibility on"
    # SwiftUI builds its accessibility elements only for an assistive client. This simulator
    # setting (the one Accessibility Inspector relies on) turns them on for every app.
    xcrun simctl spawn "$udid" defaults write com.apple.Accessibility ApplicationAccessibilityEnabled -bool true
    third="$(env "${environment[@]}" xcrun simctl launch --terminate-running-process "$udid" "$bundle" -FixtureTab swiftui | awk '{print $NF}')"
    wait_for "$folder/$third.sock" || fail "no socket for pid $third"
    sleep 2
    probe hierarchy > "$out/hierarchy-swiftui-accessibility.txt" || fail "SwiftUI hierarchy with accessibility on"
    probe raw --method hierarchy > "$out/hierarchy-swiftui-accessibility.json" || fail "raw SwiftUI hierarchy with accessibility on"
    elements="$(grep -c 'accessibility element' "$out/hierarchy-swiftui-accessibility.txt" || true)"
    if grep -q 'accessibility element.*\[swiftui.title\]' "$out/hierarchy-swiftui-accessibility.txt"; then
        pass "SwiftUI accessibility elements with accessibility on: $elements, swiftui.title among them"
    else
        fail "no element for swiftui.title with accessibility on ($elements elements)"
    fi
    # SwiftUI hands a field's accessibility identifier to its UIKit text field only while
    # accessibility is on, so the secure SwiftUI field is found by identifier only here.
    if probe details --accessibility-id swiftui.password > "$out/details-swiftui.password.txt" 2>&1 \
        && grep -q "Secure Entry: true" "$out/details-swiftui.password.txt"; then
        pass "details of swiftui.password (secure entry)"
    else
        fail "details of swiftui.password: $(head -3 "$out/details-swiftui.password.txt")"
    fi
    xcrun simctl terminate "$udid" "$bundle"

    echo "==> Secure text"
    if grep -rq -e "$uikit_secret" -e "$swiftui_secret" "$out"; then
        fail "a secure field's text appears in the probe's output"
        grep -rl -e "$uikit_secret" -e "$swiftui_secret" "$out"
    else
        pass "no secure field's text anywhere in the output"
    fi
    echo "==> $failures failure(s)"
    exit "$failures"
fi

if xcrun simctl list devices | grep -q "$name ("; then
    echo "A simulator named $name already exists; delete it first." >&2
    exit 1
fi

# The newest iOS runtime that can run an iPhone 17 Pro, else the newest with any iPhone.
read -r runtime devicetype < <(xcrun simctl list runtimes -j | python3 -I -c '
import json, sys
ios = [r for r in json.load(sys.stdin)["runtimes"] if r["isAvailable"] and r["platform"] == "iOS"]
ios.sort(key=lambda r: [int(p) for p in r["version"].split(".")], reverse=True)
want = "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro"
for r in ios:
    if any(d["identifier"] == want for d in r.get("supportedDeviceTypes", [])):
        print(r["identifier"], want); sys.exit()
for r in ios:
    phones = [d["identifier"] for d in r.get("supportedDeviceTypes", []) if d.get("productFamily") == "iPhone"]
    if phones:
        print(r["identifier"], phones[-1]); sys.exit()
sys.exit("No iOS simulator runtime is installed.")')

echo "==> Building the probe"
"$heavy" "$root/Scripts/build-view-probe.sh"

echo "==> Building the fixture app"
(cd "$here" && tuist generate --no-open >/dev/null)
"$heavy" xcodebuild -jobs 8 -quiet -project "$here/ViewProbeFixture.xcodeproj" -scheme ViewProbeFixture \
    -configuration Debug -sdk iphonesimulator -destination "generic/platform=iOS Simulator" \
    -derivedDataPath "$derived" SWIFT_TREAT_WARNINGS_AS_ERRORS=YES build

echo "==> Building tether-viewprobe"
(cd "$package" && "$heavy" swift build -j 8 --product tether-viewprobe >/dev/null)
tool="$(cd "$package" && swift build --show-bin-path)/tether-viewprobe"

out="$(mktemp -d "${TMPDIR:-/tmp}/tether-viewprobe-live.XXXXXX")"
udid="$(xcrun simctl create "$name" "$devicetype" "$runtime")"
trap 'echo "==> Deleting $name ($udid)"; xcrun simctl delete "$udid"' EXIT
echo "==> Session on $name ($udid), $devicetype, $runtime"
status=0
TETHER_VIEWPROBE_OUT="$out" TETHER_VIEWPROBE_TOOL="$tool" \
    "$root/Scripts/with-simulator.sh" "$udid" "$here/live-check.sh" --session || status=$?
echo "==> Output in $out"
exit "$status"
