#!/bin/bash
# Builds the Mac app for release and packs it into a signed, notarized disk image.
#
#   Scripts/release-mac.sh                    build, sign, notarize, staple
#   Scripts/release-mac.sh --skip-notarize    build and sign only, to check the packaging;
#                                             Gatekeeper refuses that image on other Macs
#
# Produces build/release/Tether-<version>.dmg, where <version> is the app's
# CFBundleShortVersionString (set in Project.swift). The image holds Tether.app and a link to
# /Applications. The app is Apple silicon only, because the Rust core is built for arm64.
#
# Needs, once per Mac:
#   - the generated workspace: Scripts/build-core.sh, Scripts/build-remote-core.sh, `tuist generate`
#   - a "Developer ID Application" certificate in the keychain. With several, name one in
#     TETHER_SIGN_IDENTITY (its SHA-1 from `security find-identity -v -p codesigning`).
#   - notarytool credentials saved in the keychain under the profile "tether-notary"
#     (another name: TETHER_NOTARY_PROFILE). Save them with
#         xcrun notarytool store-credentials tether-notary --apple-id <Apple ID> --team-id <team>
#     which asks for an app-specific password from account.apple.com.
#
# The project builds with ad hoc signing and no hardened runtime, so anyone can build it without
# a team. This script signs the built app again: every Mach-O file inside it, then the app, with
# the hardened runtime, a secure timestamp and App/Tether.entitlements. The app is notarized and
# stapled before the image is made, and the image after, so both open on a Mac that is offline.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/build/release"
ENTITLEMENTS="$ROOT/App/Tether.entitlements"
PROFILE="${TETHER_NOTARY_PROFILE:-tether-notary}"
NOTARIZE=1

for argument in "$@"; do
    case "$argument" in
        --skip-notarize) NOTARIZE=0 ;;
        *) echo "usage: Scripts/release-mac.sh [--skip-notarize]" >&2; exit 64 ;;
    esac
done

fail() { echo "error: $*" >&2; exit 1; }

# --- Checks that can fail, before the long build -------------------------------------------

IDENTITY="${TETHER_SIGN_IDENTITY:-}"
if [[ -z "$IDENTITY" ]]; then
    identities="$(security find-identity -v -p codesigning | awk '/Developer ID Application/ { print $2 }')"
    count="$(printf '%s' "$identities" | grep -c . || true)"
    [[ "$count" -ge 1 ]] || fail "no Developer ID Application certificate in the keychain."
    [[ "$count" -eq 1 ]] || fail "several Developer ID Application certificates; set TETHER_SIGN_IDENTITY to one SHA-1."
    IDENTITY="$identities"
fi

if [[ "$NOTARIZE" -eq 1 ]] && ! xcrun notarytool history --keychain-profile "$PROFILE" >/dev/null 2>&1; then
    fail "notarytool cannot use the keychain profile \"$PROFILE\". Save it once with:
    xcrun notarytool store-credentials $PROFILE --apple-id <Apple ID> --team-id <team>
or run with --skip-notarize to build and sign only."
fi

[[ -d "$ROOT/Tether.xcworkspace" ]] || fail "Tether.xcworkspace is missing; run tuist generate first."

# --- Build ------------------------------------------------------------------------------------

mkdir -p "$OUT"
echo "==> xcodebuild (Release, arm64)"
if ! "$ROOT/Scripts/heavy.sh" xcodebuild -jobs 8 \
    -workspace "$ROOT/Tether.xcworkspace" -scheme Tether -configuration Release \
    -destination 'platform=macOS,arch=arm64' -derivedDataPath "$OUT/DerivedData" \
    ARCHS=arm64 ONLY_ACTIVE_ARCH=NO build >"$OUT/xcodebuild.log" 2>&1; then
    tail -n 40 "$OUT/xcodebuild.log" >&2
    fail "the build failed; the whole log is in $OUT/xcodebuild.log"
fi

STAGE="$OUT/stage"
APP="$STAGE/Tether.app"
rm -rf "$STAGE"
mkdir -p "$STAGE"
ditto "$OUT/DerivedData/Build/Products/Release/Tether.app" "$APP"
VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist")"
DMG="$OUT/Tether-$VERSION.dmg"

# --- Sign -------------------------------------------------------------------------------------

sign() { codesign --force --timestamp --options runtime --sign "$IDENTITY" "$@"; }

echo "==> codesign"
# Inside out: loose Mach-O files (the tether-mcp helper, libraries in resources), deepest first,
# then nested bundles, then the app, whose signature seals all of them.
while IFS= read -r file; do
    if file -b "$file" | grep -q 'Mach-O'; then
        sign "$file"
    fi
done < <(find "$APP/Contents" -type f ! -path "$APP/Contents/MacOS/Tether" \
    | awk '{ print length($0) "\t" $0 }' | sort -rn | cut -f2-)
while IFS= read -r bundle; do
    sign "$bundle"
done < <(find "$APP/Contents" -depth -type d \( -name '*.framework' -o -name '*.xpc' -o -name '*.app' \))
sign --entitlements "$ENTITLEMENTS" "$APP"
codesign --verify --deep --strict "$APP"

# --- Notarize ---------------------------------------------------------------------------------

# Sends one file to Apple, waits for the answer and stops with Apple's log when it is not accepted.
notarize() {
    local file="$1" result="$OUT/notary.json" id status
    echo "==> notarytool submit $(basename "$file")"
    xcrun notarytool submit "$file" --keychain-profile "$PROFILE" --wait --output-format json >"$result" \
        || { cat "$result" >&2; fail "notarytool could not submit $(basename "$file")."; }
    id="$(plutil -extract id raw -o - "$result")"
    status="$(plutil -extract status raw -o - "$result")"
    if [[ "$status" != "Accepted" ]]; then
        xcrun notarytool log "$id" --keychain-profile "$PROFILE" >&2 || true
        fail "Apple answered \"$status\" for $(basename "$file") (submission $id)."
    fi
}

if [[ "$NOTARIZE" -eq 1 ]]; then
    ditto -c -k --keepParent "$APP" "$OUT/Tether.zip"
    notarize "$OUT/Tether.zip"
    rm -f "$OUT/Tether.zip"
    xcrun stapler staple "$APP"
fi

# --- Disk image -------------------------------------------------------------------------------

echo "==> $(basename "$DMG")"
ln -s /Applications "$STAGE/Applications"
rm -f "$DMG"
hdiutil create -quiet -volname "Tether" -srcfolder "$STAGE" -format UDZO "$DMG"
codesign --force --timestamp --sign "$IDENTITY" "$DMG"

if [[ "$NOTARIZE" -eq 1 ]]; then
    notarize "$DMG"
    xcrun stapler staple "$DMG"
    spctl --assess --type open --context context:primary-signature --verbose=2 "$DMG"
    spctl --assess --type execute --verbose=2 "$APP"
else
    echo "warning: not notarized; Gatekeeper refuses this image on other Macs." >&2
fi

echo "$DMG"
shasum -a 256 "$DMG"
