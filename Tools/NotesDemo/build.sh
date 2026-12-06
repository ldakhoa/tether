#!/bin/bash
# Builds Notes Demo, the made-up iOS app the landing page's video drives, for the iOS Simulator,
# without an Xcode project: swiftc compiles the one source file and the script assembles the .app.
#
#   Tools/NotesDemo/build.sh [output folder]
#
# Prints the path of the .app. The output folder defaults to a fresh folder under $TMPDIR; it must
# be outside the repository (or in an ignored folder). The app is signed ad hoc, which is all the
# simulator needs.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
output="${1:-$(mktemp -d "${TMPDIR:-/tmp}/notes-demo.XXXXXX")}"
deployment="26.0"
bundle_id="com.example.NotesDemo"

mkdir -p "$output"
app="$output/NotesDemo.app"
rm -rf "$app"
mkdir -p "$app"

sdk="$(xcrun --sdk iphonesimulator --show-sdk-path)"
arch="$(uname -m)"

xcrun --sdk iphonesimulator swiftc \
    -target "$arch-apple-ios$deployment-simulator" \
    -sdk "$sdk" \
    -parse-as-library \
    -swift-version 6 \
    -O \
    -o "$app/NotesDemo" \
    "$here/NotesDemo.swift"

cat > "$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleDisplayName</key>
    <string>Notes Demo</string>
    <key>CFBundleExecutable</key>
    <string>NotesDemo</string>
    <key>CFBundleIdentifier</key>
    <string>$bundle_id</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>NotesDemo</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>1.0</string>
    <key>CFBundleSupportedPlatforms</key>
    <array>
        <string>iPhoneSimulator</string>
    </array>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSRequiresIPhoneOS</key>
    <true/>
    <key>MinimumOSVersion</key>
    <string>$deployment</string>
    <key>UIApplicationSceneManifest</key>
    <dict>
        <key>UIApplicationSupportsMultipleScenes</key>
        <false/>
    </dict>
    <key>UIDeviceFamily</key>
    <array>
        <integer>1</integer>
        <integer>2</integer>
    </array>
    <key>UILaunchScreen</key>
    <dict/>
    <key>UISupportedInterfaceOrientations</key>
    <array>
        <string>UIInterfaceOrientationPortrait</string>
        <string>UIInterfaceOrientationLandscapeLeft</string>
        <string>UIInterfaceOrientationLandscapeRight</string>
    </array>
    <key>UIUserInterfaceStyle</key>
    <string>Light</string>
</dict>
</plist>
PLIST
printf 'APPL????' > "$app/PkgInfo"

codesign --force --sign - --timestamp=none "$app" >/dev/null 2>&1
echo "$app"
