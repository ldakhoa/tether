#!/bin/bash
# Builds Lakeside for the iOS Simulator without an Xcode project: swiftc compiles the sources in
# iOS/Sources and Shared, and the script assembles the .app from iOS/Info.plist, the translations
# and app icon in iOS/Resources, the two photos and the House rules page. Signed ad hoc, which is
# all the simulator needs. The Tuist project beside it (Project.swift, scheme Lakeside) builds the same
# app from the same files.
#
#   Tools/LakesideDemo/build-ios.sh [output folder]
#
# Prints the path of the .app. The output folder defaults to Tools/LakesideDemo/build/ios, which
# Tools/LakesideDemo/.gitignore keeps out of the repository.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
output="${1:-$here/build/ios}"
deployment="26.0"
bundle_id="com.example.LakesideDemo"
name="LakesideDemo"

mkdir -p "$output"
app="$output/$name.app"
rm -rf "$app"
mkdir -p "$app"

sdk="$(xcrun --sdk iphonesimulator --show-sdk-path)"
arch="$(uname -m)"
sources=()
while IFS= read -r source; do sources+=("$source"); done < <(find "$here/iOS/Sources" "$here/Shared" -name '*.swift' | sort)

# The simulator's Keychain takes items only from an app whose signature carries an application
# identifier, as Xcode's simulator builds do; it is embedded in the binary, where the simulator
# looks for it.
entitlements="$output/$name.entitlements"
cat > "$entitlements" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>application-identifier</key>
    <string>$bundle_id</string>
    <key>keychain-access-groups</key>
    <array>
        <string>$bundle_id</string>
    </array>
</dict>
</plist>
PLIST

xcrun --sdk iphonesimulator swiftc \
    -target "$arch-apple-ios$deployment-simulator" \
    -sdk "$sdk" \
    -module-name "$name" \
    -parse-as-library \
    -swift-version 6 \
    -warnings-as-errors \
    -O \
    -Xlinker -sectcreate -Xlinker __TEXT -Xlinker __entitlements -Xlinker "$entitlements" \
    -o "$app/$name" \
    "${sources[@]}"

cp "$here/Assets/cabin.webp" "$here/Assets/lake.webp" "$here/Assets/house-rules.html" "$app/"
# en.lproj and ja.lproj: the Japanese texts and both languages' permission reasons.
cp -R "$here/iOS/Resources/"*.lproj "$app/"

# iOS/Info.plist uses Xcode's build settings; fill them in as Xcode would.
sed -e "s/\$(EXECUTABLE_NAME)/$name/g" \
    -e "s/\$(PRODUCT_BUNDLE_IDENTIFIER)/$bundle_id/g" \
    -e "s/\$(MARKETING_VERSION)/1.0/g" \
    -e "s/\$(CURRENT_PROJECT_VERSION)/1/g" \
    "$here/iOS/Info.plist" > "$app/Info.plist"
# The app icon, which also heads the reminder's banner. actool returns the Info.plist keys that
# name it.
xcrun actool "$here/iOS/Resources/Assets.xcassets" \
    --compile "$app" \
    --platform iphonesimulator \
    --minimum-deployment-target "$deployment" \
    --target-device iphone --target-device ipad \
    --app-icon AppIcon \
    --output-partial-info-plist "$output/assets.plist" >/dev/null
/usr/libexec/PlistBuddy -c "Merge $output/assets.plist" "$app/Info.plist" >/dev/null
/usr/libexec/PlistBuddy \
    -c "Add :MinimumOSVersion string $deployment" \
    -c "Add :CFBundleSupportedPlatforms array" \
    -c "Add :CFBundleSupportedPlatforms:0 string iPhoneSimulator" \
    -c "Add :UIDeviceFamily array" \
    -c "Add :UIDeviceFamily:0 integer 1" \
    -c "Add :UIDeviceFamily:1 integer 2" \
    "$app/Info.plist" >/dev/null
printf 'APPL????' > "$app/PkgInfo"

codesign --force --sign - --timestamp=none "$app" >/dev/null 2>&1
echo "$app"
