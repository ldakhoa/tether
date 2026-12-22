#!/bin/sh
# Builds OfflineProbe.app for the iOS simulator into the folder given as the only argument.
set -eu
out=${1:?usage: build.sh <output folder>}
here=$(cd "$(dirname "$0")" && pwd)
app="$out/OfflineProbe.app"
objects="$out/OfflineProbe.objects"
rm -rf "$app" "$objects"
mkdir -p "$app" "$objects"
cp "$here/Info.plist" "$app/Info.plist"
sdk=$(xcrun --sdk iphonesimulator --show-sdk-path)
target=arm64-apple-ios17.0-simulator
xcrun --sdk iphonesimulator clang -fobjc-arc -Os -target "$target" -isysroot "$sdk" \
    -c "$here/OfflineProbe.m" -o "$objects/OfflineProbe.o"
xcrun --sdk iphonesimulator swiftc -Osize -swift-version 5 -parse-as-library -module-name OfflineProbe \
    -target "$target" -sdk "$sdk" -emit-object "$here/ProbeSwift.swift" -o "$objects/ProbeSwift.o"
xcrun --sdk iphonesimulator swiftc -target "$target" -sdk "$sdk" \
    -framework UIKit -framework Network -framework SystemConfiguration \
    "$objects/OfflineProbe.o" "$objects/ProbeSwift.o" -o "$app/OfflineProbe"
rm -rf "$objects"
codesign --force --sign - "$app"
echo "$app"
