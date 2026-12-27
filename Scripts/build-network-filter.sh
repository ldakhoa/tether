#!/bin/bash
set -euo pipefail

cd "$(dirname "$0")/.."
if [[ $# != 1 || ( $1 != --stage-only && $1 != --sign && $1 != --sign-and-notarize ) ]]; then
    echo 'usage: Scripts/build-network-filter.sh --stage-only | --sign | --sign-and-notarize' >&2
    exit 64
fi
umask 077
version="${TETHER_FILTER_BUILD:-1}"
[[ $version =~ ^[1-9][0-9]{0,8}$ ]] || { echo 'Expected a positive numeric TETHER_FILTER_BUILD (up to 9 digits).' >&2; exit 64; }
if [[ $1 == --sign-and-notarize ]]; then
    : "${TETHER_NOTARY_PROFILE:?Set TETHER_NOTARY_PROFILE}" "${TETHER_FILTER_BUILD:?Set TETHER_FILTER_BUILD}"
fi
team=UNSIGNED
if [[ $1 != --stage-only ]]; then
    team="${TETHER_DEVELOPMENT_TEAM:?Set TETHER_DEVELOPMENT_TEAM}"
    [[ $team =~ ^[A-Z0-9]{10}$ ]] || { echo 'Invalid development team.' >&2; exit 64; }
    [[ ${TETHER_SIGN_IDENTITY:?Set TETHER_SIGN_IDENTITY} != - ]] || { echo 'Developer ID signing is required.' >&2; exit 64; }
    [[ -f ${TETHER_FILTER_APP_PROFILE:?Set TETHER_FILTER_APP_PROFILE} && -f ${TETHER_FILTER_SERVICE_PROFILE:?Set TETHER_FILTER_SERVICE_PROFILE} ]] || {
        echo 'Supply both Developer ID provisioning profiles.' >&2; exit 64;
    }
fi

manager=dev.tether.Tether.Network
provider=$manager.Filter
service=$team.$provider
# Hold the shared build lock only for Swift. A notary submission can wait for a long time.
bin=$(Scripts/heavy.sh /bin/bash -ec '
    swift build "$@" >&2
    swift build "$@" --show-bin-path
' build --package-path Packages/TetherNetworkFilter -j 6 -c release -Xswiftc -warnings-as-errors)
mkdir -p build/network-filter
output="$(mktemp -d "$PWD/build/network-filter/package.XXXXXX")"
trap 'rm -rf "${output:?}"' EXIT
# The staging directory is private. Preserve normal app permissions for other users after installation.
umask 022
app="$output/Tether Network.app"
extension="$app/Contents/Library/SystemExtensions/$provider.systemextension"

bundle() {
    local directory=$1 identifier=$2 binary=$3 kind=$4
    local info="$directory/Contents/Info.plist" rights="$output/$binary.entitlements"
    mkdir -p "$directory/Contents/MacOS"
    install -m 755 "$bin/$binary" "$directory/Contents/MacOS/$binary"
    # Swift's release builds carry the local paths of the object files.
    strip -S "$directory/Contents/MacOS/$binary"
    plutil -create xml1 "$info"
    plutil -insert CFBundleIdentifier -string "$identifier" "$info"
    plutil -insert CFBundleName -string 'Tether Network' "$info"
    plutil -insert CFBundleExecutable -string "$binary" "$info"
    plutil -insert CFBundlePackageType -string "$kind" "$info"
    plutil -insert CFBundleVersion -string "$version" "$info"
    plutil -insert CFBundleShortVersionString -string "1.0.$version" "$info"
    plutil -insert LSMinimumSystemVersion -string '26.0' "$info"
    plutil -insert NSSystemExtensionUsageDescription -string 'Tether can block new connections from a selected simulator during an offline test.' "$info"
    plutil -create xml1 "$rights"
    local buddy=/usr/libexec/PlistBuddy
    "$buddy" -c "Add :com.apple.application-identifier string $team.$identifier" "$rights"
    "$buddy" -c "Add :com.apple.developer.team-identifier string $team" "$rights"
    "$buddy" -c 'Add :com.apple.developer.networking.networkextension array' "$rights"
    "$buddy" -c 'Add :com.apple.developer.networking.networkextension:0 string content-filter-provider-systemextension' "$rights"
    "$buddy" -c 'Add :com.apple.security.application-groups array' "$rights"
    "$buddy" -c "Add :com.apple.security.application-groups:0 string $service" "$rights"
    if [[ $kind == SYSX ]]; then
        plutil -insert NetworkExtension -xml '<dict/>' "$info"
        plutil -insert NetworkExtension.NEMachServiceName -string "$service" "$info"
        plutil -insert NetworkExtension.NEProviderClasses -xml '<dict/>' "$info"
        "$buddy" -c 'Add :NetworkExtension:NEProviderClasses:com.apple.networkextension.filter-data string TetherSimulatorFilter' "$info"
    else
        "$buddy" -c 'Add :com.apple.developer.system-extension.install bool true' "$rights"
    fi
    plutil -lint -s "$info" "$rights"
}

bundle "$app" "$manager" TetherNetwork APPL
bundle "$extension" "$provider" TetherFilterService SYSX

verify() {
    local requirement="anchor apple generic and certificate leaf[subject.OU] = \"$team\" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"
    codesign --verify --strict -R="$requirement and identifier \"$provider\"" \
        "$1/Contents/Library/SystemExtensions/$provider.systemextension"
    codesign --verify --strict -R="$requirement and identifier \"$manager\"" "$1"
}

embed_profile() {
    local profile="$1/Contents/embedded.provisionprofile"
    install -m 644 "$2" "$profile"
    security cms -D -i "$profile" | python3 -I Scripts/check-network-filter-profile.py "$team" "$3" "$provider"
}

sign_app() {
    phase='app profile check'
    embed_profile "$app" "$TETHER_FILTER_APP_PROFILE" "$manager"
    phase='extension profile check'
    embed_profile "$extension" "$TETHER_FILTER_SERVICE_PROFILE" "$provider"
    phase=signing
    sign=(codesign --force --timestamp --options runtime --sign "$TETHER_SIGN_IDENTITY")
    "${sign[@]}" --entitlements "$output/TetherFilterService.entitlements" "$extension"
    "${sign[@]}" --entitlements "$output/TetherNetwork.entitlements" "$app"

    phase='signature verification'
    verify "$app"
}

notarize() {
    phase='submission packaging'
    pack=(ditto -c -k --sequesterRsrc --keepParent)
    "${pack[@]}" "$app" "$output/submit.zip"
    phase='notary submission'
    xcrun notarytool submit "$output/submit.zip" --keychain-profile "$TETHER_NOTARY_PROFILE" \
        --wait --output-format json >"$output/result.json"
    phase='notary acceptance'
    status=$(plutil -extract status raw -expect string -o - "$output/result.json") || return 1
    # macOS Bash 3.2 can continue after a failed [[ ... ]] even with errexit.
    [[ $status == Accepted ]] || return 1
    phase=stapling
    xcrun stapler staple "$app"
    phase='release packaging'
    "${pack[@]}" "$app" "$output/candidate.zip"
    ditto -x -k "$output/candidate.zip" "$output/check"
    checked="$output/check/Tether Network.app"
    phase='archive signature verification'
    verify "$checked"
    phase='ticket validation'
    xcrun stapler validate "$checked"
    phase='Gatekeeper assessment'
    spctl --assess --type execute "$checked"
    phase='release export'
    rm -rf "$output/check" "$app" "$output/submit.zip" "$output/result.json" "$output"/*.entitlements
    mv "$output/candidate.zip" "$output/Tether Network.zip"
}

if [[ $1 == --stage-only ]]; then
    echo 'Staging only. Do not install this build.'
else
    # Keep tool diagnostics containing identities and submission details private.
    exec 3>&2
    phase=signing
    trap 'echo "Network filter failed during $phase." >&3; rm -rf "${output:?}"' EXIT
    sign_app >/dev/null 2>&1
    if [[ $1 == --sign-and-notarize ]]; then
        notarize >/dev/null 2>&1
        trap - EXIT
        echo "build/network-filter/${output##*/}/Tether Network.zip"
        exit 0
    fi
    echo 'Signed; notarize and staple the app before distribution.'
fi
trap - EXIT
echo "$app"
