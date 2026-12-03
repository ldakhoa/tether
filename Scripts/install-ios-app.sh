#!/bin/bash
# Builds Tether for iPhone and iPad, signs it for your team, and installs it on one device.
#
#   export TETHER_DEVELOPMENT_TEAM=<your Apple developer team ID>
#   Scripts/install-ios-app.sh "<device name or identifier>"
#   Scripts/install-ios-app.sh "<device name or identifier>" --launch
#
# The device is whatever `xcrun devicectl list devices` shows: a name, a CoreDevice identifier or
# a hardware UDID. It must be paired with this Mac, have Developer Mode on, and be unlocked.
#
# Signing is automatic with -allowProvisioningUpdates, set on the xcodebuild command line, so no
# team identifier is written into the project. Environment:
#
#   TETHER_DEVELOPMENT_TEAM   required: the team that signs the app.
#   TETHER_IOS_BUNDLE_PREFIX  optional: the bundle identifier prefix (default dev.tether). Use one
#                             your team can register when dev.tether.Tether.ios is not yours; the
#                             app becomes <prefix>.Tether.ios. A team with a wildcard profile
#                             accepts any prefix.
#   TETHER_IOS_DERIVED_DATA   optional: where the build goes (default ~/Library/Caches/dev.tether.ios).
#
# It builds through Scripts/heavy.sh, so it waits for other builds on this Mac. Generate the
# project first on a clean checkout (Scripts/build-remote-core.sh, then tuist generate --path iOS);
# the script does both when the project is missing.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/.." && pwd)"

usage() {
    echo "usage: Scripts/install-ios-app.sh <device name or identifier> [--launch]" >&2
    exit 64
}

[ "$#" -ge 1 ] || usage
device="$1"
shift
launch=0
for argument in "$@"; do
    case "$argument" in
        --launch) launch=1 ;;
        *) usage ;;
    esac
done

if [ -z "${TETHER_DEVELOPMENT_TEAM:-}" ]; then
    echo "error: TETHER_DEVELOPMENT_TEAM is not set." >&2
    echo "Export your Apple developer team ID (the ten-character one shown in Xcode › Settings › Accounts," >&2
    echo "or in the Membership page of developer.apple.com), then run this again:" >&2
    echo "    export TETHER_DEVELOPMENT_TEAM=<team ID>" >&2
    exit 1
fi

prefix="${TETHER_IOS_BUNDLE_PREFIX:-dev.tether}"
bundle_id="$prefix.Tether.ios"
derived="${TETHER_IOS_DERIVED_DATA:-$HOME/Library/Caches/dev.tether.ios}"

if [ ! -d "$root/iOS/TetherMobile.xcworkspace" ]; then
    echo "==> generating the Xcode project"
    "$here/heavy.sh" "$here/build-remote-core.sh"
    (cd "$root" && tuist generate --path iOS --no-open)
fi

echo "==> building Tether for iPhone and iPad (bundle identifier $bundle_id)"
# Overrides on the command line beat the project's ad hoc settings (CODE_SIGN_IDENTITY "-",
# manual signing, no team), which exist so the Simulator build needs no account.
"$here/heavy.sh" xcodebuild \
    -workspace "$root/iOS/TetherMobile.xcworkspace" \
    -scheme TetherMobile \
    -configuration Debug \
    -destination "generic/platform=iOS" \
    -derivedDataPath "$derived" \
    -jobs 8 \
    -allowProvisioningUpdates \
    DEVELOPMENT_TEAM="$TETHER_DEVELOPMENT_TEAM" \
    CODE_SIGN_STYLE=Automatic \
    CODE_SIGN_IDENTITY="Apple Development" \
    TETHER_IOS_BUNDLE_PREFIX="$prefix" \
    build

app="$derived/Build/Products/Debug-iphoneos/Tether.app"
if [ ! -d "$app" ]; then
    echo "error: the build did not produce $app" >&2
    exit 1
fi

echo "==> installing on the device"
xcrun devicectl device install app --device "$device" "$app"

if [ "$launch" -eq 1 ]; then
    echo "==> launching"
    xcrun devicectl device process launch --device "$device" "$bundle_id"
fi
echo "==> done. $bundle_id is installed."
