#!/bin/bash
# Live check of TetherLookin and the lookin_* tools against a real LookinServer.
#
# Builds the fixture app and the TetherAgent tests, creates a simulator named TetherTest-Lookin,
# and in one Scripts/with-simulator.sh session installs and launches the app and runs the opt-in
# "Lookin live" test in Packages/TetherAgent against it. Then it deletes the simulator. Headless:
# it never opens Simulator.app and never touches the pasteboard.
#
#   Packages/TetherLookin/Fixture/live-check.sh
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
heavy="$root/Scripts/heavy.sh"
name="TetherTest-Lookin"
bundle="dev.tether.LookinFixture"
derived="$here/.build/DerivedData"
app="$derived/Build/Products/Debug-iphonesimulator/LookinFixture.app"

# The session, inside the simulator slot, with the simulator booted.
if [ "${1:-}" = "--session" ]; then
    udid="$TETHER_SIM_UDIDS"
    xcrun simctl install "$udid" "$app"
    pid="$(xcrun simctl launch "$udid" "$bundle" | awk '{print $NF}')"
    echo "==> Launched $bundle, pid $pid"
    for _ in $(seq 1 60); do
        if lsof -nP -a -p "$pid" -iTCP -sTCP:LISTEN 2>/dev/null | grep -q LISTEN; then break; fi
        sleep 0.5
    done
    lsof -nP -a -p "$pid" -iTCP -sTCP:LISTEN | tail -n +2
    echo "==> Running the live test"
    cd "$root/Packages/TetherAgent"
    TETHER_LOOKIN_LIVE_UDID="$udid" TETHER_LOOKIN_LIVE_BUNDLE_ID="$bundle" \
        "$heavy" swift test -j 8 --skip-build --filter LookinLiveTests
    exit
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

echo "==> Building the fixture app"
(cd "$here" && tuist generate --no-open >/dev/null)
"$heavy" xcodebuild -jobs 8 -quiet -project "$here/LookinFixture.xcodeproj" -scheme LookinFixture \
    -configuration Debug -sdk iphonesimulator -destination "generic/platform=iOS Simulator" \
    -derivedDataPath "$derived" build

echo "==> Building the TetherAgent tests"
(cd "$root/Packages/TetherAgent" && "$heavy" swift build -j 8 --build-tests >/dev/null)

udid="$(xcrun simctl create "$name" "$devicetype" "$runtime")"
trap 'echo "==> Deleting $name ($udid)"; xcrun simctl delete "$udid"' EXIT
echo "==> Session on $name ($udid), $devicetype, $runtime"
"$root/Scripts/with-simulator.sh" "$udid" "$here/live-check.sh" --session
