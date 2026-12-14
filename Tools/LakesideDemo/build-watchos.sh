#!/bin/bash
# Builds Lakeside for Apple Watch, an independent watch app, for the watchOS Simulator without an
# Xcode project: swiftc compiles the sources in Watch/Sources and Shared, and the script assembles
# the .app from Watch/Info.plist and Watch/Resources (the Japanese texts and the cabin photo).
# Signed ad hoc, which is all the simulator needs. The Tuist project beside it (Project.swift,
# scheme Lakeside Watch) builds the same app.
#
#   Tools/LakesideDemo/build-watchos.sh [output folder]
#
# Prints the path of the .app. The output folder defaults to Tools/LakesideDemo/build/watchos,
# which Tools/LakesideDemo/.gitignore keeps out of the repository.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
output="${1:-$here/build/watchos}"
# The oldest watchOS this Xcode builds for, so the app also runs on older watch simulators.
deployment="10.0"
bundle_id="com.example.LakesideDemo.watchkitapp"
name="LakesideWatch"

mkdir -p "$output"
app="$output/$name.app"
rm -rf "$app"
mkdir -p "$app"

sdk="$(xcrun --sdk watchsimulator --show-sdk-path)"
arch="$(uname -m)"
sources=()
while IFS= read -r source; do sources+=("$source"); done < <(find "$here/Watch/Sources" "$here/Shared" -name '*.swift' | sort)

xcrun --sdk watchsimulator swiftc \
    -target "$arch-apple-watchos$deployment-simulator" \
    -sdk "$sdk" \
    -module-name "$name" \
    -parse-as-library \
    -swift-version 6 \
    -warnings-as-errors \
    -O \
    -o "$app/$name" \
    "${sources[@]}"

cp -R "$here/Watch/Resources/"* "$app/"

# Watch/Info.plist uses Xcode's build settings; fill them in as Xcode would.
sed -e "s/\$(EXECUTABLE_NAME)/$name/g" \
    -e "s/\$(PRODUCT_BUNDLE_IDENTIFIER)/$bundle_id/g" \
    -e "s/\$(MARKETING_VERSION)/1.0/g" \
    -e "s/\$(CURRENT_PROJECT_VERSION)/1/g" \
    "$here/Watch/Info.plist" > "$app/Info.plist"
/usr/libexec/PlistBuddy \
    -c "Add :MinimumOSVersion string $deployment" \
    -c "Add :CFBundleSupportedPlatforms array" \
    -c "Add :CFBundleSupportedPlatforms:0 string WatchSimulator" \
    -c "Add :UIDeviceFamily array" \
    -c "Add :UIDeviceFamily:0 integer 4" \
    "$app/Info.plist" >/dev/null
printf 'APPL????' > "$app/PkgInfo"

codesign --force --sign - --timestamp=none "$app" >/dev/null 2>&1
echo "$app"
