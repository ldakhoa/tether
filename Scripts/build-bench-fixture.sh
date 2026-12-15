#!/bin/bash
# Builds a separate copy of the probe fixture for Scripts/bench-web.sh touch. Does not boot,
# install or launch anything. Run under Scripts/heavy.sh with the test simulator's UDID.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
probe="$root/Packages/TetherViewProbe"
fixture="$probe/Fixture"
derived="$fixture/.build/BenchDerived"
app="$fixture/.build/Bench/ViewProbeFixture.app"
library="$probe/Probe/build/TetherViewProbe.dylib"
udid="${1:?usage: Scripts/build-bench-fixture.sh <test-simulator-udid>}"

"$root/Scripts/build-view-probe.sh"
swift build --package-path "$probe" -j 8 --product tether-viewprobe
(cd "$fixture" && tuist generate --no-open)
xcodebuild -jobs 8 -quiet -project "$fixture/ViewProbeFixture.xcodeproj" -scheme ViewProbeFixture \
    -configuration Debug -sdk iphonesimulator -destination "generic/platform=iOS Simulator" \
    -derivedDataPath "$derived" SWIFT_TREAT_WARNINGS_AS_ERRORS=YES build
tool="$(swift build --package-path "$probe" --show-bin-path)/tether-viewprobe"
folder="$("$tool" env --udid "$udid" --bundle dev.tether.ViewProbeFixture --library "$library" | sed -n 's/^TETHER_VIEWPROBE_DIR=//p')"
test -n "$folder"
mkdir -p "$(dirname "$app")"
ditto "$derived/Build/Products/Debug-iphonesimulator/ViewProbeFixture.app" "$app"
cp "$library" "$app/"
printf %s "$folder" > "$app/BenchmarkDirectory.txt"
codesign --force --sign - "$app"
echo "$app"
