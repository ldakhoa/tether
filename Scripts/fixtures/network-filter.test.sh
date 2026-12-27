#!/bin/bash
# Run on Linux or macOS without a developer account, a signing identity or a network.
set -euo pipefail

cd "$(dirname "$0")/../.."
root=$(mktemp -d)
trap 'rm -rf "${root:?}"' EXIT
root=$(cd "$root" && pwd)
mkdir "$root/Scripts" "$root/bin"
sed 's|/usr/libexec/PlistBuddy|PlistBuddy|' Scripts/build-network-filter.sh >"$root/Scripts/build.sh"
cp Scripts/check-network-filter-profile.py "$root/Scripts/"
cd "$root"
touch bin/TetherNetwork bin/TetherFilterService
cat >Scripts/heavy.sh <<'LOCK'
#!/bin/bash
export fixture_lock=held
exec "$@"
LOCK
cat >bin/mock <<'MOCK'
#!/bin/bash
set -eu
tool=${0##*/}
if [[ $tool != swift && -n ${fixture_lock:-} ]]; then exit 1; fi
case $tool in
    swift)
        [[ $fixture_lock == held ]] || exit 1
        if [[ ${!#} == --show-bin-path ]]; then echo "$PWD/bin"; fi ;;
    PlistBuddy | strip) ;;
    plutil)
        if [[ $1 == -extract ]]; then
            [[ $2 == status && $3 == raw && $4 == -expect && $5 == string ]] || exit 1
            if [[ $case_name == malformed ]]; then exit 1; fi
            sed -n 's/^{"status":"\([A-Za-z]*\)"}$/\1/p' "${!#}"
        fi ;;
    security)
        [[ $1 == cms && $2 == -D && $3 == -i && $4 == */Contents/embedded.provisionprofile ]] || exit 1
        cat "$4"
        if [[ $case_name == decode ]]; then exit 1; fi ;;
    codesign)
        echo private-marker >&2
        case ${!#} in
            *.systemextension) id=dev.tether.Tether.Network.Filter; name=TetherFilterService ;;
            *.app) id=dev.tether.Tether.Network; name=TetherNetwork ;;
            *) exit 1 ;;
        esac
        echo "$1 $name" >>calls
        if [[ $1 == --force ]]; then
            [[ $2 == --timestamp && $3 == --options && $4 == runtime && $5 == --sign && $6 == mock &&
               $7 == --entitlements && $8 == */"$name".entitlements && -s "$9/Contents/embedded.provisionprofile" &&
               $case_name != signing ]] || exit 1
        else
            [[ $1 == --verify && $2 == --strict && $3 == *"identifier \"$id\"" &&
               $3 == *"subject.OU] = \"$TETHER_DEVELOPMENT_TEAM\""* && $case_name != verify ]] || exit 1
            if [[ $case_name == signature && $4 == */check/* ]]; then exit 1; fi
        fi ;;
    ditto)
        # Model an archive as an independent tree, so stapling cannot change the original ZIP.
        if [[ $1 == -c ]]; then
            [[ $2 == -k && $3 == --sequesterRsrc && $4 == --keepParent ]] || exit 1
            if [[ $case_name == pack && $6 == */candidate.zip ]]; then exit 1; fi
            mkdir "$6"
            cp -R "$5" "$6/"
        else
            [[ $1 == -x && $2 == -k && $case_name != extract ]] || exit 1
            cp -R "$3" "$4"
        fi ;;
    xcrun)
        echo "$2" >>calls
        echo private-marker >&2
        [[ $case_name != "$2" ]] || exit 1
        case "$1 $2" in
            'notarytool submit')
                [[ -d "$3/Tether Network.app" && $4 == --keychain-profile && $5 == mock &&
                   $6 == --wait && $7 == --output-format && $8 == json ]] || exit 1
                case $case_name in
                    rejected) echo '{"status":"Invalid"}' ;;
                    pending) echo '{"status":"Pending"}' ;;
                    malformed) echo '{}' ;;
                    *) echo '{"status":"Accepted"}' ;;
                esac ;;
            'stapler staple') touch "$3/ticket" ;;
            'stapler validate') [[ $3 == */check/* && -f "$3/ticket" ]] || exit 1 ;;
            *) exit 1 ;;
        esac ;;
    spctl)
        echo assess >>calls
        [[ $1 == --assess && $2 == --type && $3 == execute && $4 == */check/* &&
           $case_name != assess && -f "$4/ticket" ]] || exit 1 ;;
    *) exit 1 ;;
esac
MOCK
chmod +x bin/mock Scripts/heavy.sh
for tool in swift PlistBuddy strip plutil security codesign ditto xcrun spctl; do ln -s mock "bin/$tool"; done
# Restrict the packaging script to the mocks, Python and these filesystem utilities.
for tool in dirname mkdir mktemp install cp mv rm sed touch cat python3; do ln -s "$(command -v "$tool")" "bin/$tool"; done
export TETHER_FILTER_BUILD=2 TETHER_SIGN_IDENTITY=mock TETHER_NOTARY_PROFILE=mock
TETHER_DEVELOPMENT_TEAM=$(printf '%010d' 0)
export TETHER_DEVELOPMENT_TEAM
export TETHER_FILTER_APP_PROFILE=app.profile TETHER_FILTER_SERVICE_PROFILE=service.profile
python3 -I - <<'PY'
import datetime
import os
import plistlib
from pathlib import Path

team = os.environ["TETHER_DEVELOPMENT_TEAM"]
manager = "dev.tether.Tether.Network"
service = f"{manager}.Filter"
profile = {
    "TeamIdentifier": [team],
    "ExpirationDate": datetime.datetime(2099, 1, 1),
    "Entitlements": {
        "com.apple.developer.networking.networkextension": ["content-filter-provider-systemextension"],
        "com.apple.security.application-groups": [f"{team}.{service}"],
        "com.apple.application-identifier": f"{team}.{service}",
    },
}


def save(name):
    Path(name + ".profile").write_bytes(plistlib.dumps(profile))


save("service")
rights = profile["Entitlements"]
rights["com.apple.application-identifier"] = f"{team}.{manager}"
save("missing-install")
rights["com.apple.developer.system-extension.install"] = True
save("app")
profile["TeamIdentifier"] = ["another"]
save("wrong-team")
profile["TeamIdentifier"] = [team]
profile["ProvisionedDevices"] = ["local-test"]
save("device-restricted")
del profile["ProvisionedDevices"]
rights["com.apple.security.get-task-allow"] = True
save("development")
del rights["com.apple.security.get-task-allow"]
profile["ExpirationDate"] = datetime.datetime(2000, 1, 1)
save("expired")
profile["ExpirationDate"] = datetime.datetime(2099, 1, 1)
rights["com.apple.security.application-groups"] = ["unrelated"]
save("wrong-group")
del rights["com.apple.security.application-groups"]
rights["com.apple.developer.networking.networkextension"] = []
save("missing-filter")
PY

export case_name
run() {
    : >calls
    PATH="$root/bin" /bin/bash Scripts/build.sh "$@" >log 2>&1
}
fail() { echo "Network filter test failed in $case_name ($1)." >&2; exit 1; }
refuse() {
    if run "$@"; then fail 'unexpected success'; fi
    [[ ! -s calls ]] || fail 'unexpected signing or submission'
}

case_name=arguments
refuse
refuse --sign --sign-and-notarize
TETHER_NOTARY_PROFILE="" refuse --sign-and-notarize
TETHER_FILTER_BUILD="" refuse --sign-and-notarize
TETHER_FILTER_BUILD=0 refuse --sign-and-notarize
TETHER_SIGN_IDENTITY=- refuse --sign-and-notarize
TETHER_FILTER_SERVICE_PROFILE=missing refuse --sign-and-notarize
[[ ! -e build ]] || fail 'unexpected build'
case_name=normal
TETHER_SIGN_IDENTITY="" TETHER_NOTARY_PROFILE="" run --stage-only
[[ ! -s calls ]] || fail 'signed during staging'
signed=$'--force TetherFilterService\n--force TetherNetwork\n--verify TetherFilterService\n--verify TetherNetwork'
TETHER_FILTER_BUILD="" TETHER_NOTARY_PROFILE="" run --sign
[[ $(cat calls) == "$signed" ]] || fail 'signing order'
rm -rf build
for case_name in service missing-install wrong-group missing-filter expired wrong-team device-restricted development; do
    TETHER_FILTER_APP_PROFILE="$case_name.profile" refuse --sign-and-notarize
    grep -q 'app profile check' log || fail 'missing profile error'
done
case_name=decode
refuse --sign-and-notarize
grep -q "app profile check" log || fail "accepted CMS decode error"
case_name=swapped
TETHER_FILTER_SERVICE_PROFILE=app.profile refuse --sign-and-notarize
grep -q 'extension profile check' log || fail 'missing extension profile error'
for case_name in signing verify submit rejected pending malformed staple pack extract signature validate assess; do
    if run --sign-and-notarize; then fail 'unexpected success'; fi
    grep -q 'failed during' log || fail 'missing stage error'
    if grep -q private-marker log; then fail 'sensitive diagnostics'; fi
    [[ -z $(ls -A build/network-filter) ]] || fail 'partial output'
    case $case_name in
        signing | verify) if grep -q submit calls; then fail 'submitted after error'; fi ;;
        submit | rejected | pending | malformed) [[ $(tail -1 calls) == submit ]] || fail 'stapled without acceptance' ;;
    esac
done
case_name=accepted
run --sign-and-notarize
[[ $(cat calls) == "$signed"$'\nsubmit\nstaple\n--verify TetherFilterService\n--verify TetherNetwork\nvalidate\nassess' ]] || fail 'release order'
archive=$(cat log)
[[ $archive == build/network-filter/package.*/'Tether Network.zip' && -f "$archive/Tether Network.app/ticket" ]] || fail 'archive'
[[ $(ls -A "${archive%/*}") == 'Tether Network.zip' ]] || fail 'unexpected files'
echo 'Network filter mocks passed.'
