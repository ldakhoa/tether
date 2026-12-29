#!/bin/bash
# Builds the Mac app for release, packs it into a signed, notarized disk image, signs that image
# as an update and writes the update feed (appcast.xml) for it.
#
#   Scripts/release-mac.sh                    build, sign, notarize, staple, sign the update
#   Scripts/release-mac.sh --nightly          package Tether Nightly in build/nightly with its own feed
#   Scripts/release-mac.sh --skip-notarize    build and sign only, to check the packaging;
#                                             Gatekeeper refuses that image on other Macs
#   Scripts/release-mac.sh --sign-only <app>  re-sign an already built Tether.app in place
#                                             (pass a copy), inside out, and verify it; nothing
#                                             else. With TETHER_SIGN_IDENTITY=- it signs ad hoc,
#                                             to check the signing order without a certificate.
#   Scripts/release-mac.sh --sparkle-tools    print the folder holding Sparkle's tools
#                                             (generate_keys, sign_update), for the steps below
#
# Produces, in build/release/:
#   - Tether-<version>.dmg, where <version> is the app's CFBundleShortVersionString (set in
#     Project.swift). The image holds Tether.app and a link to /Applications. The app is Apple
#     silicon only, because the Rust core is built for arm64.
#   - appcast.xml, the update feed with this version in it, signed for the updater.
# and prints the `gh release create` command that publishes both, and the command that writes the
# Homebrew cask (Tools/tether-distribution/update-cask.sh). It never publishes anything.
#
# Needs, once per Mac:
#   - the generated workspace: Scripts/build-core.sh, Scripts/build-remote-core.sh, `tuist generate`
#   - a "Developer ID Application" certificate in the keychain. With several, name one in
#     TETHER_SIGN_IDENTITY (its SHA-1 from `security find-identity -v -p codesigning`).
#   - notarytool credentials saved in the keychain under the profile "tether-notary"
#     (another name: TETHER_NOTARY_PROFILE). Save them with
#         xcrun notarytool store-credentials tether-notary --apple-id <Apple ID> --team-id <team>
#     which asks for an app-specific password from account.apple.com. macOS refuses to read them
#     there while the screen is locked. To notarize then too, add
#     `--keychain ~/Library/Keychains/login.keychain-db` and name that file in
#     TETHER_NOTARY_KEYCHAIN.
#
# App updates (Sparkle 2). The app reads its feed from TETHER_UPDATE_FEED_URL in Project.swift
# (built from `repositoryURL` there). Stable uses the latest release and Nightly uses the
# appcast.xml attached to the fixed nightly prerelease. Updates are
# signed with an EdDSA key; the app holds the public half (TETHER_UPDATE_PUBLIC_KEY in
# Project.swift) and, while that is empty, does not update at all. Once per project:
#   1. Make the key pair on the Mac that makes releases:
#          "$(Scripts/release-mac.sh --sparkle-tools)/generate_keys"
#      It keeps the private key in your login keychain and prints the public key. The private
#      key never goes into the repository. Keep a copy somewhere safe and offline
#      (`generate_keys -x <file>` exports it, `generate_keys -f <file>` imports it on another
#      Mac): without it, Tether as installed can never be updated again.
#   2. Put the public key in Project.swift as TETHER_UPDATE_PUBLIC_KEY, run `tuist generate`
#      and commit it. It is public; only the private key must stay secret.
#   3. The stable feed follows the latest release, so mark each stable release latest (not a
#      draft or pre-release). While the repository is private the app cannot read it: automatic
#      checks fail quietly and Check for Updates… says it could not check.
# Nightly automation supplies TETHER_NIGHTLY_BUILD. The Stable promotion workflow
# increments stableBuild in Versions.json and syncs Project.swift before packaging.
# Sparkle compares CFBundleVersion, so that build number must grow every time.
# To sign with a private key from a file instead of the keychain, set
# TETHER_SPARKLE_KEY_FILE.
#
# The project builds with ad hoc signing and no hardened runtime, so anyone can build it without
# a team. This script signs the built app again: every Mach-O file inside it, then the nested
# bundles (Sparkle's Autoupdate, Updater.app and XPC services, then its framework), then the app,
# with the hardened runtime, a secure timestamp and App/Tether.entitlements. The app is notarized
# and stapled before the image is made, and the image after, so both open on a Mac that is
# offline.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/build/release"
CONFIGURATION=Release
build_settings=()
PRODUCT=Tether
FEED_SUFFIX="/releases/latest/download/appcast.xml"
ENTITLEMENTS="$ROOT/App/Tether.entitlements"
PROFILE="${TETHER_NOTARY_PROFILE:-tether-notary}"
credentials=(--keychain-profile "$PROFILE")
[[ -z "${TETHER_NOTARY_KEYCHAIN:-}" ]] || credentials+=(--keychain "$TETHER_NOTARY_KEYCHAIN")
NOTARIZE=1
SIGN_ONLY=""
SPARKLE_TOOLS=0

usage() {
    echo "usage: Scripts/release-mac.sh [--nightly] [--skip-notarize | --sign-only <Tether.app> | --sparkle-tools]" >&2
    exit 64
}

while [[ "$#" -gt 0 ]]; do
    case "$1" in
        --nightly)
            CONFIGURATION=Nightly
            if [[ -n "${TETHER_NIGHTLY_BUILD:-}" ]]; then
                [[ "$TETHER_NIGHTLY_BUILD" =~ ^[1-9][0-9]*$ ]] || usage
                build_settings+=("CURRENT_PROJECT_VERSION=$TETHER_NIGHTLY_BUILD")
            fi
            PRODUCT="Tether Nightly"
            OUT="$ROOT/build/nightly"
            FEED_SUFFIX="/releases/download/nightly/appcast.xml"
            ;;
        --skip-notarize) NOTARIZE=0 ;;
        --sign-only) [[ "$#" -ge 2 ]] || usage; SIGN_ONLY="$2"; shift ;;
        --sparkle-tools) SPARKLE_TOOLS=1 ;;
        *) usage ;;
    esac
    shift
done

fail() { echo "error: $*" >&2; exit 1; }

# Sparkle's command-line tools come with its Swift package, in the artifacts of whichever build
# resolved it. Resolves the packages into the release build's folder if no build has yet.
sparkle_tools() {
    local found
    found="$(find "$OUT/DerivedData/SourcePackages/artifacts" -type f -name sign_update -path '*/bin/*' 2>/dev/null | head -n 1 || true)"
    if [[ -z "$found" ]]; then
        [[ -d "$ROOT/Tether.xcworkspace" ]] || fail "Tether.xcworkspace is missing; run tuist generate first."
        "$ROOT/Scripts/heavy.sh" xcodebuild -resolvePackageDependencies -workspace "$ROOT/Tether.xcworkspace" \
            -scheme Tether -derivedDataPath "$OUT/DerivedData" >/dev/null
        found="$(find "$OUT/DerivedData/SourcePackages/artifacts" -type f -name sign_update -path '*/bin/*' | head -n 1 || true)"
    fi
    [[ -n "$found" ]] || fail "Sparkle's sign_update is not in the package artifacts under $OUT/DerivedData."
    dirname "$found"
}

if [[ "$SPARKLE_TOOLS" -eq 1 ]]; then
    mkdir -p "$OUT"
    sparkle_tools
    exit 0
fi

# --- Checks that can fail, before the long build -------------------------------------------

IDENTITY="${TETHER_SIGN_IDENTITY:-}"
if [[ -z "$IDENTITY" ]]; then
    identities="$(security find-identity -v -p codesigning | awk '/Developer ID Application/ { print $2 }')"
    count="$(printf '%s' "$identities" | grep -c . || true)"
    [[ "$count" -ge 1 ]] || fail "no Developer ID Application certificate in the keychain."
    [[ "$count" -eq 1 ]] || fail "several Developer ID Application certificates; set TETHER_SIGN_IDENTITY to one SHA-1."
    IDENTITY="$identities"
fi

# Ad hoc ("-") signatures cannot be timestamped or notarized; they only check the signing order.
if [[ "$IDENTITY" == "-" ]]; then
    TIMESTAMP="--timestamp=none"
    [[ -n "$SIGN_ONLY" || "$NOTARIZE" -eq 0 ]] || fail "an ad hoc identity cannot be notarized; add --skip-notarize."
else
    TIMESTAMP="--timestamp"
fi

sign() { codesign --force "$TIMESTAMP" --options runtime --sign "$IDENTITY" "$@"; }

# Signs an app inside out and verifies it.
sign_app() {
    local app="$1" file relative bundle
    # Loose Mach-O files first (the tether-mcp helper, libraries in resources, Sparkle's
    # Autoupdate), deepest first. A nested bundle's main executable is left to its bundle's
    # signature, which keeps the bundle's entitlements.
    while IFS= read -r file; do
        relative="${file#"$app/Contents/"}"
        case "$relative" in
            *.app/Contents/MacOS/* | *.xpc/Contents/MacOS/*) continue ;;
        esac
        if file -b "$file" | grep -q 'Mach-O'; then
            sign "$file"
        fi
    done < <(find "$app/Contents" -type f ! -path "$app/Contents/MacOS/Tether" \
        | awk '{ print length($0) "\t" $0 }' | sort -rn | cut -f2-)
    # Then nested bundles, children before their parents (`find -depth`): Sparkle's XPC services
    # and Updater.app before Sparkle.framework. Each keeps the entitlements it was built with,
    # as Sparkle's Downloader service needs.
    while IFS= read -r bundle; do
        sign --preserve-metadata=entitlements "$bundle"
    done < <(find "$app/Contents" -depth -type d \( -name '*.framework' -o -name '*.xpc' -o -name '*.app' \))
    # Last the app, whose signature seals all of them.
    sign --entitlements "$ENTITLEMENTS" "$app"
    codesign --verify --deep --strict "$app"
}

if [[ -n "$SIGN_ONLY" ]]; then
    [[ -d "$SIGN_ONLY/Contents" ]] || fail "$SIGN_ONLY is not an app bundle."
    SIGN_ONLY="$(cd "$SIGN_ONLY" && pwd)"
    echo "==> codesign $(basename "$SIGN_ONLY")"
    sign_app "$SIGN_ONLY"
    echo "signed and verified: $SIGN_ONLY"
    exit 0
fi

if [[ "$NOTARIZE" -eq 1 ]] && ! answer="$(xcrun notarytool history "${credentials[@]}" 2>&1)"; then
    echo "$answer" >&2
    fail "notarytool cannot use the keychain profile \"$PROFILE\". If the screen is locked, see
TETHER_NOTARY_KEYCHAIN at the top of this script. If the profile was never saved, save it with:
    xcrun notarytool store-credentials $PROFILE --apple-id <Apple ID> --team-id <team>
or run with --skip-notarize to build and sign only."
fi

[[ -d "$ROOT/Tether.xcworkspace" ]] || fail "Tether.xcworkspace is missing; run tuist generate first."

# --- Build ------------------------------------------------------------------------------------

mkdir -p "$OUT"
# Xcode links the Rust libraries that exist when its build starts, and those may come from a
# development build without whole-program optimization.
echo "==> Rust libraries"
env -u TETHER_RUST_FAST "$ROOT/Scripts/heavy.sh" "$ROOT/Scripts/build-core.sh"
env -u TETHER_RUST_FAST "$ROOT/Scripts/heavy.sh" "$ROOT/Scripts/build-remote-core.sh" --native-only
echo "==> xcodebuild ($CONFIGURATION, arm64)"
if ! "$ROOT/Scripts/heavy.sh" xcodebuild -jobs 8 \
    -workspace "$ROOT/Tether.xcworkspace" -scheme Tether -configuration "$CONFIGURATION" \
    -destination 'platform=macOS,arch=arm64' -derivedDataPath "$OUT/DerivedData" \
    ARCHS=arm64 ONLY_ACTIVE_ARCH=NO ${build_settings[@]+"${build_settings[@]}"} build >"$OUT/xcodebuild.log" 2>&1; then
    tail -n 40 "$OUT/xcodebuild.log" >&2
    fail "the build failed; the whole log is in $OUT/xcodebuild.log"
fi

STAGE="$OUT/stage"
APP="$STAGE/$PRODUCT.app"
rm -rf "$STAGE"
mkdir -p "$STAGE"
ditto "$OUT/DerivedData/Build/Products/$CONFIGURATION/$PRODUCT.app" "$APP"
# Without the Android agent the app reads emulator screens with uiautomator, about 2 s a read, and
# mirrors real Android devices by screenshots: never ship that by accident.
[[ -s "$APP/Contents/Resources/TetherAndroidAgent.dex" ]] \
    || fail "the app has no TetherAndroidAgent.dex; install an Android SDK and a JDK, then run Scripts/build-android-agent.sh"
# Remove local object paths from the app and the helpers copied in after linking.
strip -S "$APP/Contents/MacOS/Tether" "$APP/Contents/MacOS/tether-mcp" \
    "$APP/Contents/Helpers/tether" "$APP/Contents/Helpers/tether-recording-inspect"
node "$ROOT/Tools/tether-distribution/rust-notices.mjs" "$ROOT/Core/Cargo.toml" > "$APP/Contents/Resources/RUST-NOTICES.txt"
plist() { /usr/libexec/PlistBuddy -c "Print :$1" "$APP/Contents/Info.plist" 2>/dev/null || true; }
VERSION="$(plist CFBundleShortVersionString)"
BUILD="$(plist CFBundleVersion)"
DMG="$OUT/Tether-$VERSION.dmg"
TAG="v$VERSION"
if [[ "$CONFIGURATION" == Nightly ]]; then
    [[ "$BUILD" == "${TETHER_NIGHTLY_BUILD:-$BUILD}" ]] || fail "Nightly build number mismatch"
    TAG=nightly
    DMG="$OUT/Tether-$VERSION-nightly.$BUILD.dmg"
fi
FEED_URL="$(plist SUFeedURL)"
[[ "$FEED_URL" == https://*"$FEED_SUFFIX" ]] || fail "Unexpected $CONFIGURATION update feed: $FEED_URL"
[[ "$(plist CFBundleDisplayName)" == "$PRODUCT" ]] || fail "Unexpected $CONFIGURATION app name"

# --- Sign -------------------------------------------------------------------------------------

echo "==> codesign"
sign_app "$APP"

# --- Notarize ---------------------------------------------------------------------------------

# Sends one file to Apple, waits for the answer and stops with Apple's log when it is not accepted.
notarize() {
    local file="$1" result="$OUT/notary.json" id status
    echo "==> notarytool submit $(basename "$file")"
    xcrun notarytool submit "$file" "${credentials[@]}" --wait --output-format json >"$result" \
        || { cat "$result" >&2; fail "notarytool could not submit $(basename "$file")."; }
    id="$(plutil -extract id raw -o - "$result")"
    status="$(plutil -extract status raw -o - "$result")"
    if [[ "$status" != "Accepted" ]]; then
        xcrun notarytool log "$id" "${credentials[@]}" >&2 || true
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
hdiutil create -quiet -volname "$PRODUCT" -srcfolder "$STAGE" -format ULMO "$DMG"
codesign --force "$TIMESTAMP" --sign "$IDENTITY" "$DMG"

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

# --- Update feed ------------------------------------------------------------------------------

# The notarized, stapled image is the update: the updater downloads it, checks its EdDSA
# signature against the app's public key and installs the app inside it.
PUBLIC_KEY="$(plist SUPublicEDKey)"
APPCAST="$OUT/appcast.xml"

if [[ "$IDENTITY" == "-" ]]; then
    echo "Ad hoc build: skipping update signing and publication instructions."
    exit 0
elif [[ -z "$PUBLIC_KEY" ]]; then
    echo "warning: TETHER_UPDATE_PUBLIC_KEY is empty in Project.swift, so this build never updates;" >&2
    echo "         no appcast.xml was written. The header of this script has the one-time steps." >&2
    rm -f "$APPCAST"
    APPCAST=""
else
    RELEASES="${FEED_URL%"$FEED_SUFFIX"}/releases"
    DOWNLOAD_URL="$RELEASES/download/$TAG/$(basename "$DMG")"
    echo "==> sign_update $(basename "$DMG")"
    SPARKLE_BIN="$(sparkle_tools)"
    key_args=()
    if [[ -n "${TETHER_SPARKLE_KEY_FILE:-}" ]]; then key_args=(--ed-key-file "$TETHER_SPARKLE_KEY_FILE"); fi
    # Prints the enclosure's attributes: sparkle:edSignature="…" length="…"
    ATTRIBUTES="$("$SPARKLE_BIN/sign_update" ${key_args[@]+"${key_args[@]}"} "$DMG")" \
        || fail "sign_update could not sign $(basename "$DMG"); is the private key in the keychain (or TETHER_SPARKLE_KEY_FILE)?"
    [[ "$ATTRIBUTES" == *'sparkle:edSignature="'*'length="'* ]] || fail "sign_update printed something unexpected: $ATTRIBUTES"
    MINIMUM="$(plist LSMinimumSystemVersion)"
    PUB_DATE="$(LC_ALL=C date -u '+%a, %d %b %Y %H:%M:%S +0000')"
    # Only the newest version: the updater offers the newest item it may install.
    cat >"$APPCAST" <<XML
<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
    <channel>
        <title>$PRODUCT</title>
        <link>$RELEASES</link>
        <item>
            <title>$PRODUCT $VERSION</title>
            <pubDate>$PUB_DATE</pubDate>
            <sparkle:version>$BUILD</sparkle:version>
            <sparkle:shortVersionString>$VERSION</sparkle:shortVersionString>
            <sparkle:minimumSystemVersion>${MINIMUM:-26.0}</sparkle:minimumSystemVersion>
            <sparkle:fullReleaseNotesLink>$RELEASES/tag/$TAG</sparkle:fullReleaseNotesLink>
            <enclosure url="$DOWNLOAD_URL" type="application/octet-stream" $ATTRIBUTES/>
        </item>
    </channel>
</rss>
XML
    xmllint --noout "$APPCAST"
    echo "$APPCAST ($PRODUCT $VERSION, build $BUILD)"
fi

# --- Publishing (printed, never run) ----------------------------------------------------------

echo
if [[ "$NOTARIZE" -eq 0 ]]; then
    echo "Not notarized: do not publish this image. A notarized run prints the same command."
fi
if [[ "$CONFIGURATION" == Nightly ]]; then
    echo "Nightly assets belong on the nightly prerelease only. Keep the stable release marked latest."
    exit 0
fi
echo "To publish, check the image, then run:"
printf '    gh release create %q %q' "$TAG" "$DMG"
if [[ -n "$APPCAST" ]]; then printf ' %q' "$APPCAST"; fi
printf ' --title %q --latest --generate-notes\n' "Tether $VERSION"
echo "Then write the Homebrew cask into a clone of the tap and commit it there with the formula:"
printf '    Tools/tether-distribution/update-cask.sh %q %q <tap clone>\n' "$VERSION" "$DMG"
