#!/bin/bash
set -euo pipefail

cd "$(dirname "$0")/.."
if [[ $# != 1 || ( $1 != --stage-only && $1 != --sign ) ]]; then
    echo 'usage: Scripts/build-network-filter.sh --stage-only | --sign' >&2
    exit 64
fi
if [[ ${TETHER_HEAVY_HELD:-} != 1 ]]; then
    exec Scripts/heavy.sh Scripts/build-network-filter.sh "$@"
fi
umask 077
version="${TETHER_FILTER_BUILD:-1}"
[[ $version =~ ^[1-9][0-9]{0,8}$ ]] || { echo 'Expected a positive numeric TETHER_FILTER_BUILD (up to 9 digits).' >&2; exit 64; }
team=UNSIGNED
if [[ $1 == --sign ]]; then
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
build=(swift build --package-path Packages/TetherNetworkFilter -j 6 -c release -Xswiftc -warnings-as-errors)
"${build[@]}"
bin="$("${build[@]}" --show-bin-path)"
mkdir -p build/network-filter
output="$(mktemp -d "$PWD/build/network-filter/package.XXXXXX")"
trap 'rm -rf "$output"' EXIT
app="$output/Tether Network.app"
extension="$app/Contents/Library/SystemExtensions/$provider.systemextension"

bundle() {
    local directory=$1 identifier=$2 binary=$3 kind=$4
    local info="$directory/Contents/Info.plist" rights="$output/$binary.entitlements"
    mkdir -p "$directory/Contents/MacOS"
    install -m 755 "$bin/$binary" "$directory/Contents/MacOS/$binary"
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
    plutil -lint "$info" "$rights"
}

bundle "$app" "$manager" TetherNetwork APPL
bundle "$extension" "$provider" TetherFilterService SYSX
if [[ $1 == --sign ]]; then
    cp "$TETHER_FILTER_APP_PROFILE" "$app/Contents/embedded.provisionprofile"
    cp "$TETHER_FILTER_SERVICE_PROFILE" "$extension/Contents/embedded.provisionprofile"
    sign=(codesign --force --timestamp --options runtime --sign "$TETHER_SIGN_IDENTITY")
    "${sign[@]}" --entitlements "$output/TetherFilterService.entitlements" "$extension"
    "${sign[@]}" --entitlements "$output/TetherNetwork.entitlements" "$app"
    for item in "$extension" "$app"; do
        codesign --verify --strict --verbose=2 -R="anchor apple generic and certificate leaf[subject.OU] = \"$team\" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists" "$item"
    done
    echo 'Signed; notarize and staple the app before distribution.'
else
    echo 'Staging only. Do not install this build.'
fi
trap - EXIT
echo "$app"
