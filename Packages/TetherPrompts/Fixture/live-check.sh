#!/bin/bash
# Live check of TetherPrompts against an iOS simulator.
#
# Builds the fixture app, tether-prompts and tether-sim, creates a simulator named
# TetherTest-Prompts (iPhone 17, iOS 26.3), and in one Scripts/with-simulator.sh session: raises
# each permission prompt the simulator shows, app alerts, an action sheet and the "Open in"
# prompt; reads the tree with `tether-sim ui --json`; recognises it with `tether-prompts`;
# answers it (accept on some, dismiss on others, a label or a role on the rest) by tapping the
# button `tether-prompts answer` names; and checks that the prompt went away and that the
# fixture's label for that permission shows the answer. Then it deletes the simulator. Headless:
# it never opens Simulator.app and never touches a pasteboard.
#
#   Packages/TetherPrompts/Fixture/live-check.sh [--record <dir>]
#
# --record saves each tree with a prompt (and the screens without one) to <dir>, scrubbed, as
# test fixtures. Prints one "PASS" or "FAIL" line per check and exits non-zero on any failure.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
package="$(cd "$here/.." && pwd)"
root="$(cd "$package/../.." && pwd)"
heavy="$root/Scripts/heavy.sh"
name="TetherTest-Prompts"
bundle="dev.tether.PromptsFixture"
derived="$here/.build/DerivedData"
app="$derived/Build/Products/Debug-iphonesimulator/PromptsFixture.app"
prompts="$package/.build/debug/tether-prompts"
sim="$root/Packages/TetherSimulator/.build/debug/tether-sim"

# The session, inside the simulator slot, with the simulator booted.
if [ "${1:-}" = "--session" ]; then
    record="${2:-}"
    udid="$TETHER_SIM_UDIDS"
    work="$(mktemp -d)"
    trap 'rm -rf "$work"' EXIT
    failures=0

    step() { echo; echo "==> $*"; }
    pass() { echo "PASS $*"; }
    fail() { echo "FAIL $*"; failures=$((failures + 1)); }

    # Reads the tree into $work/tree.json; retries a failed read.
    tree() {
        for _ in 1 2 3; do
            if "$sim" ui "$udid" --json >"$work/tree.json" 2>/dev/null; then return 0; fi
            sleep 1
        done
        echo "(the tree could not be read)" >&2
        echo '{"role":"Unknown","frame":[[0,0],[0,0]],"isEnabled":true,"traits":[],"children":[]}' >"$work/tree.json"
    }
    # Saves the last tree as a fixture: no UDIDs or paths are in a tree; the clock is fixed.
    keep() {
        [ -n "$record" ] || return 0
        python3 -I -c '
import json, re, sys
tree = json.load(open(sys.argv[1]))
def scrub(node):
    for key in ("label", "value", "identifier"):
        if isinstance(node.get(key), str):
            node[key] = re.sub(r"^\d{1,2}:\d{2}( [AP]M)?$", "9:41 AM", node[key])
    for child in node.get("children", []):
        scrub(child)
scrub(tree)
json.dump(tree, open(sys.argv[2], "w"), indent=1, sort_keys=True)
' "$work/tree.json" "$record/$1.json"
    }
    # Waits until a prompt shows; prints what tether-prompts recognises.
    wait_prompt() {
        for _ in $(seq 1 12); do
            tree
            if "$prompts" recognize "$work/tree.json" >"$work/recognized.txt" 2>/dev/null; then return 0; fi
            sleep 1
        done
        return 1
    }
    # Waits until no prompt shows, or a different one (by title).
    wait_gone() {
        local before
        before="$(grep '^title ' "$work/recognized.txt" || true)"
        for _ in $(seq 1 10); do
            sleep 1
            tree
            if ! "$prompts" recognize "$work/tree.json" >"$work/after.txt" 2>/dev/null; then return 0; fi
            if [ "$(grep '^title ' "$work/after.txt" || true)" != "$before" ]; then
                cp "$work/after.txt" "$work/recognized.txt"
                return 2
            fi
        done
        return 1
    }
    # Taps the button an answer picks; prints the button line.
    answer() {
        local choice="$1"
        "$prompts" answer "$choice" "$work/tree.json" >"$work/answer.txt"
        # shellcheck disable=SC2046
        "$sim" tap "$udid" $(sed -n 's/^tap //p' "$work/answer.txt")
        sed -n 's/^button \([a-zA-Z]*\) \("[^"]*"\).*/\1 \2/p' "$work/answer.txt"
    }
    # The fixture's label with this accessibility identifier, read from a fresh tree.
    label() {
        for _ in $(seq 1 6); do
            tree
            if out="$("$prompts" element "$1" "$work/tree.json" 2>/dev/null)"; then
                echo "${out#* * }"
                return 0
            fi
            sleep 1
        done
        echo "(no $1)"
    }
    # One round: trigger, recognise (expecting the kind line), answer, check the label.
    #   round <fixture name> <request> <expected "prompt …" line> <choice> <expected label>
    round() {
        local fixture="$1" request="$2" kind="$3" choice="$4" expected="$5"
        step "$fixture: $choice"
        xcrun simctl launch --terminate-running-process "$udid" "$bundle" -request "$request" >/dev/null
        if ! wait_prompt; then fail "$fixture: no prompt showed"; return; fi
        keep "$fixture"
        local seen
        seen="$(head -1 "$work/recognized.txt")"
        sed 's/^/    /' "$work/recognized.txt"
        if [ "$seen" = "$kind" ]; then pass "$fixture recognised: $seen"; else fail "$fixture recognised as \"$seen\", expected \"$kind\""; fi
        local stage=1
        while true; do
            local tapped
            if ! tapped="$(answer "$choice")"; then fail "$fixture: no button for $choice"; return; fi
            echo "    tapped $tapped"
            local status=0
            wait_gone || status=$?
            if [ "$status" -eq 0 ]; then
                pass "$fixture answered ($choice → $tapped) and the prompt went away"
                break
            elif [ "$status" -eq 2 ] && [ "$stage" -lt 3 ]; then
                stage=$((stage + 1))
                keep "$fixture-step$stage"
                echo "    next step: $(grep '^title ' "$work/recognized.txt")"
                sed 's/^/    /' "$work/recognized.txt" | grep '^    \(prompt\|button\)'
            else
                fail "$fixture: the prompt is still on screen after $choice"
                return
            fi
        done
        local now
        now="$(label "status-$request")"
        if [ "$now" = "$expected" ]; then pass "$fixture label: $now"; else fail "$fixture label is \"$now\", expected \"$expected\""; fi
    }
    # An app alert or sheet: press the fixture's button, recognise, answer, check the label.
    alert_round() {
        local fixture="$1" request="$2" kind="$3" choice="$4" expected="$5"
        step "$fixture: $choice"
        tree
        # shellcheck disable=SC2046
        "$sim" tap "$udid" $("$prompts" element "request-$request" "$work/tree.json" | cut -d' ' -f1-2)
        if ! wait_prompt; then fail "$fixture: no alert showed"; return; fi
        keep "$fixture"
        sed 's/^/    /' "$work/recognized.txt"
        local seen
        seen="$(head -1 "$work/recognized.txt")"
        if [ "$seen" = "$kind" ]; then pass "$fixture recognised: $seen"; else fail "$fixture recognised as \"$seen\", expected \"$kind\""; fi
        local tapped status=0
        tapped="$(answer "$choice")" || { fail "$fixture: no button for $choice"; return; }
        echo "    tapped $tapped"
        wait_gone || status=$?
        if [ "$status" -eq 0 ]; then pass "$fixture answered ($choice → $tapped) and the alert went away"; else fail "$fixture: still on screen"; fi
        local now
        now="$(label status-appAlert)"
        if [ "$now" = "$expected" ]; then pass "$fixture label: $now"; else fail "$fixture label is \"$now\", expected \"$expected\""; fi
    }
    # The tree must show no prompt.
    no_prompt() {
        tree
        keep "$1"
        if "$prompts" recognize "$work/tree.json" >"$work/recognized.txt" 2>/dev/null; then
            fail "$1: recognised \"$(head -1 "$work/recognized.txt")\" where there is no prompt"
        else
            pass "$1: no prompt reported"
        fi
    }

    step "Screens without a prompt"
    sleep 3
    no_prompt none-home
    xcrun simctl install "$udid" "$app"
    xcrun simctl privacy "$udid" reset all "$bundle"
    xcrun simctl launch "$udid" "$bundle" >/dev/null
    sleep 3
    no_prompt none-app

    # Notifications are not reset by simctl privacy; this is the only round for them.
    round notifications notifications "prompt permission notifications" accept "notifications: authorized"
    round camera camera "prompt permission camera" accept "camera: authorized"
    round microphone microphone "prompt permission microphone" dismiss "microphone: denied"
    round photos-add-only photosAdd "prompt permission photosAddOnly" dismiss "photosAdd: denied"
    round photos photos "prompt permission photos" accept "photos: authorized"
    round contacts contacts "prompt permission contacts" accept "contacts: authorized"
    round calendars calendars "prompt permission calendars" dismiss "calendars: denied"
    round reminders reminders "prompt permission reminders" accept "reminders: authorized"
    round tracking tracking "prompt permission tracking" dismiss "tracking: denied"
    round speech speech "prompt permission speechRecognition" accept "speech: authorized"
    round media-library mediaLibrary "prompt permission mediaLibrary" dismiss "mediaLibrary: denied"
    round location location "prompt permission location" accept "location: whenInUse"
    xcrun simctl privacy "$udid" reset all "$bundle"
    round location-once location "prompt permission location" allowOnce "location: whenInUse"
    xcrun simctl privacy "$udid" reset all "$bundle"
    round location-denied location "prompt permission location" dismiss "location: denied"

    step "Prompts the simulator does not show"
    for request in bluetooth localNetwork; do
        xcrun simctl launch --terminate-running-process "$udid" "$bundle" -request "$request" >/dev/null
        sleep 4
        tree
        if "$prompts" recognize "$work/tree.json" >/dev/null 2>&1; then
            fail "$request: a prompt showed; add a round for it"
        else
            pass "$request: no prompt on the simulator ($(label "status-$request"))"
        fi
    done

    step "App alerts and an action sheet"
    xcrun simctl launch --terminate-running-process "$udid" "$bundle" >/dev/null
    sleep 3
    alert_round app-alert-two-buttons alert2 "prompt appAlert" accept "appAlert: Delete"
    alert_round app-alert-three-buttons alert3 "prompt appAlert" "Don't Save" "appAlert: Don't Save"
    alert_round app-alert-three-buttons-dismiss alert3 "prompt appAlert" dismiss "appAlert: Cancel"
    alert_round app-action-sheet sheet "prompt appActionSheet" Email "appAlert: Email"
    # Tapping outside a confirmation dialog runs its Cancel action, so the label changes to Cancel.
    alert_round app-action-sheet-dismiss sheet "prompt appActionSheet" dismiss "appAlert: Cancel"

    step "Open in"
    # iOS asks until the link has been opened once, so the dismissal comes first.
    xcrun simctl openurl "$udid" "tetherprompts://live-check/cancelled" &
    opener=$!
    if wait_prompt; then
        keep open-in-app
        sed 's/^/    /' "$work/recognized.txt"
        [ "$(head -1 "$work/recognized.txt")" = "prompt openInApp" ] && pass "open-in recognised" || fail "open-in recognised as $(head -1 "$work/recognized.txt")"
        echo "    tapped $(answer dismiss)"
        wait_gone && pass "open-in dismissed and went away" || fail "open-in still on screen after dismiss"
        now="$(label status-openedURL)"
        [ "$now" = "openedURL: none" ] && pass "open-in dismissed, the app did not get the link: $now" || fail "open-in label is \"$now\""
    else
        fail "no Open in prompt showed"
    fi
    wait "$opener" || true
    xcrun simctl openurl "$udid" "tetherprompts://live-check/open" &
    opener=$!
    if wait_prompt; then
        echo "    tapped $(answer accept)"
        wait_gone && pass "open-in accepted and went away" || fail "open-in still on screen"
        now="$(label status-openedURL)"
        [ "$now" = "openedURL: tetherprompts://live-check/open" ] && pass "open-in label: $now" || fail "open-in label is \"$now\""
    else
        fail "no second Open in prompt showed"
    fi
    wait "$opener" || true

    step "Face ID"
    # Enrols Face ID the way Simulator's Features menu does, by posting BiometricKit's
    # notification inside the simulator; "pearl.match" is a matching face.
    xcrun simctl spawn "$udid" notifyutil -s com.apple.BiometricKit.enrollmentChanged 1
    xcrun simctl spawn "$udid" notifyutil -p com.apple.BiometricKit.enrollmentChanged
    sleep 1
    xcrun simctl launch --terminate-running-process "$udid" "$bundle" -request faceID >/dev/null
    sleep 4
    tree
    keep face-id-scan
    if "$prompts" recognize "$work/tree.json" >"$work/recognized.txt" 2>/dev/null; then
        sed 's/^/    /' "$work/recognized.txt"
        pass "face-id scan recognised: $(head -1 "$work/recognized.txt")"
    else
        echo "NOTE the Face ID scan is not in the simulator's accessibility tree; nothing to recognise"
    fi
    # The scan's HUD hides the app's labels under it, so the state is read after the match.
    xcrun simctl spawn "$udid" notifyutil -p com.apple.BiometricKit_Sim.pearl.match
    sleep 2
    now="$(label status-faceID)"
    [ "$now" = "faceID: succeeded" ] && pass "face-id matched: $now" || fail "face-id label is \"$now\" after a match"

    xcrun simctl terminate "$udid" "$bundle" || true
    echo
    if [ "$failures" -eq 0 ]; then echo "All checks passed."; else echo "$failures checks failed."; fi
    exit "$failures"
fi

record=""
if [ "${1:-}" = "--record" ]; then
    record="$(mkdir -p "$2" && cd "$2" && pwd)"
fi

if xcrun simctl list devices | grep -q "$name ("; then
    echo "A simulator named $name already exists; delete it first." >&2
    exit 1
fi

echo "==> Building the fixture app"
(cd "$here" && tuist generate --no-open >/dev/null)
# The generated workspace holds absolute paths; the build uses the project.
rm -rf "$here/PromptsFixture.xcworkspace"
"$heavy" xcodebuild -jobs 8 -quiet -project "$here/PromptsFixture.xcodeproj" -scheme PromptsFixture \
    -configuration Debug -sdk iphonesimulator -destination "generic/platform=iOS Simulator" \
    -derivedDataPath "$derived" build

echo "==> Building tether-prompts and tether-sim"
(cd "$package" && "$heavy" swift build -j 8 --product tether-prompts >/dev/null)
(cd "$root/Packages/TetherSimulator" && "$heavy" swift build -j 8 --product tether-sim >/dev/null)

udid="$(xcrun simctl create "$name" com.apple.CoreSimulator.SimDeviceType.iPhone-17 com.apple.CoreSimulator.SimRuntime.iOS-26-3)"
trap 'echo "==> Deleting $name ($udid)"; xcrun simctl delete "$udid"' EXIT
echo "==> Session on $name ($udid)"
"$root/Scripts/with-simulator.sh" "$udid" "$here/live-check.sh" --session "$record"
