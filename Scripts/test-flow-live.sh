#!/bin/bash
set -euo pipefail

cd "$(dirname "$0")/.."
jobs="${JOBS:-6}"
if [[ $# != 1 || ! $jobs =~ ^[1-8]$ || ${TETHER_HEAVY_HELD:-0} == 1 || ${TETHER_SIM_HELD:-0} == 1 ]]; then
    echo 'Use make test-flow-ios, test-flow-keyboard, test-flow-flutter, test-flow-flutter-android, test-flow-react-native, test-flow-react-native-android, test-flow-services, test-flow-android, test-android-network or test-android-display outside a build or device session.' >&2
    exit 64
fi
package=Packages/TetherAgent
expected=1
export TETHER_ISOLATED_TEST_DEVICES=1
case "$1" in
    ios|ios-frame|services|keyboard|flutter|react-native)
        platform=ios
        suite=TouchReachLiveTests
        if [[ $1 == flutter || $1 == react-native ]]; then
            suite=FrameworkFieldTests
            package=Packages/TetherSimulator
        elif [[ $1 == services ]]; then
            suite=SimulatorServiceTierLiveTests
            package=Packages/TetherSimulator
        elif [[ $1 == keyboard ]]; then
            suite=SimulatorReplayKeyboardLiveTests
            package=Packages/TetherSimulator
            expected=3
        fi
        version="${FLOW_IOS:-26-3}"
        if [[ ! $version =~ ^[0-9]{2}-[0-9]+$ ]]; then
            echo 'Set FLOW_IOS to an installed runtime version, e.g. 26-3.' >&2
            exit 64
        fi
        ;;
    android|flutter-android|react-native-android|android-frame|display|network)
        platform=android
        suite=AndroidScrollLiveTests
        if [[ $1 == flutter-android || $1 == react-native-android ]]; then
            package=Packages/TetherAndroid
            suite=AndroidFrameworkFieldTests
        elif [[ $1 == network ]]; then
            package=Packages/TetherDaemon
            suite=AndroidNetworkReplayLiveTests
        elif [[ $1 == display ]]; then
            package=Packages/TetherAndroid
            suite=AndroidDisplayLiveTests
            expected=2
        fi
        version="${FLOW_ANDROID_API:-35}"
        if [[ ! $version =~ ^[0-9]{2}$ ]]; then
            echo 'Set FLOW_ANDROID_API to a two-digit API level, e.g. 35.' >&2
            exit 64
        fi
        ;;
    *) echo 'Expected ios, services, keyboard, flutter, flutter-android, react-native, react-native-android, android, network, display, ios-frame or android-frame.' >&2; exit 64 ;;
esac

export TETHER_REACH_LIVE_CLI="$PWD/Core/build/tether"
if [[ $1 == keyboard ]]; then
    Scripts/heavy.sh Scripts/build-view-probe.sh
    export TETHER_SIMULATOR_TEXT_APPS=dev.tether.a11yfixture
    export TETHER_SIMULATOR_WEB_TEXT_APPS=dev.tether.webfixture
    export TETHER_VIEWPROBE_LIBRARY="$PWD/Packages/TetherViewProbe/Probe/build/TetherViewProbe.dylib"
fi
if [[ $1 != *-frame && $package == Packages/TetherAgent && ! -x $TETHER_REACH_LIVE_CLI ]]; then
    echo 'Run make bindings first.' >&2
    exit 66
fi
if [[ $platform == android ]]; then
    Scripts/heavy.sh Scripts/build-android-agent.sh
    Scripts/heavy.sh swift build --package-path Packages/TetherAndroid -j "$jobs" --product tether-android
fi
if [[ $1 == *-frame ]]; then
    for binary in build/standalone/bin/{tether,tether-daemon} build/fleet/bin/tether-fleet; do
        [[ -x $binary ]] || { echo 'Run make standalone-cli fleet-cli first.' >&2; exit 66; }
    done
else
    Scripts/heavy.sh swift build --build-tests --package-path "$package" -j "$jobs" -Xswiftc -warnings-as-errors
fi

scratch="$(mktemp -d -t tether-live-flow)"
simulator=''
cleanup() {
    if [[ -n $simulator ]]; then xcrun simctl delete "$simulator"; fi
    rm -rf "$scratch"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
name="TetherTest-Flow-$(uuidgen | cut -c1-12)"
test_command=(Scripts/heavy.sh swift test --package-path "$package" --skip-build -j "$jobs"
    --filter "$suite" --xunit-output "$scratch/results.xml")
if [[ $1 == *-frame ]]; then
    export TETHER_LIVE_FRAME="${1%-frame}" TETHER_FRAME_NAME="$name"
    test_command=(Scripts/heavy.sh node --test --test-name-pattern='^live device sends'
        --test-reporter=spec --test-reporter-destination=stdout
        --test-reporter=junit --test-reporter-destination="$scratch/results.xml" Scripts/test-flow-fleet.mjs)
fi
case "$1" in
    react-native|react-native-android)
        JOBS="$jobs" Scripts/heavy.sh bash Scripts/fixtures/react-native/build.sh "$scratch" "$platform"
        ios_app="$scratch/dd/Build/Products/Release-iphonesimulator/HelloWorld.app"
        android_app="$scratch/package/template/android/app/build/outputs/apk/release/app-release.apk"
        ;;
    flutter|flutter-android)
        FLUTTER_SUPPRESS_ANALYTICS=true Scripts/heavy.sh bash Scripts/fixtures/flutter/build.sh "$scratch" "$platform"
        ios_app="$scratch/sample/build/ios/iphonesimulator/Runner.app"
        android_app="$scratch/sample/build/app/outputs/flutter-apk/app-debug.apk"
        ;;
esac
if [[ $suite == AndroidFrameworkFieldTests ]]; then
    export TETHER_ANDROID_FIELD_FIXTURE="$android_app"
    test -f "$TETHER_ANDROID_FIELD_FIXTURE"
elif [[ $suite == FrameworkFieldTests ]]; then
    Scripts/heavy.sh Scripts/build-view-probe.sh
    export TETHER_FIELD_FRAMEWORK="$1"
    export TETHER_FIELD_FIXTURE="$ios_app"
    test -d "$TETHER_FIELD_FIXTURE"
    export TETHER_SIMULATOR_TEXT_APPS=dev.tether.fieldtest
    export TETHER_SIMULATOR_WEB_TEXT_APPS=''
    export TETHER_VIEWPROBE_LIBRARY="$PWD/Packages/TetherViewProbe/Probe/build/TetherViewProbe.dylib"
fi
if [[ $platform == ios ]]; then
    model=iPhone-17
    if [[ $1 == services ]]; then
        name="TetherTest-Services-$(uuidgen | cut -c1-12)"
        if [[ $version == 18-* ]]; then model=iPhone-16; fi
    fi
    simulator="$(xcrun simctl create "$name" "com.apple.CoreSimulator.SimDeviceType.$model" "com.apple.CoreSimulator.SimRuntime.iOS-$version")"
    if [[ $1 == services ]]; then
        TETHER_SIM_TESTS=1 TETHER_SIM_SERVICE_TESTS=1 TETHER_SIM_UDID="$simulator" Scripts/with-simulator.sh "$simulator" "${test_command[@]}"
    elif [[ $1 == keyboard || $suite == FrameworkFieldTests ]]; then
        TETHER_SIM_TESTS=1 TETHER_SIM_KEYBOARD_TESTS=1 TETHER_SIM_UDID="$simulator" Scripts/with-simulator.sh "$simulator" "${test_command[@]}"
    else
        TETHER_REACH_LIVE_UDID="$simulator" Scripts/with-simulator.sh "$simulator" "${test_command[@]}"
    fi
else
    for file in "$HOME/Library/Caches/TemporaryItems/avd/running"/pid_*.ini "${TMPDIR:-/tmp}/avd/running"/pid_*.ini; do
        [[ -f $file ]] || continue
        pid="${file##*/pid_}"
        pid="${pid%.ini}"
        if [[ $pid =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null && { [[ $1 == network ]] || grep -q '^avd.name=TetherTest-' "$file"; }; then
            echo 'Another emulator is already running.' >&2
            exit 1
        fi
    done
    export ANDROID_AVD_HOME="$scratch/avd"
    mkdir "$ANDROID_AVD_HOME"
    Scripts/heavy.sh Packages/TetherAndroid/.build/debug/tether-android create "$name" phone "system-images/android-$version/google_apis/arm64-v8a/"
    if [[ $suite == AndroidFrameworkFieldTests ]]; then
        sed -i '' 's/^hw\.keyboard=yes$/hw.keyboard=no/' "$ANDROID_AVD_HOME/$name.avd/config.ini"
        Scripts/with-emulator.sh "$name" "${test_command[@]}"
    elif [[ $1 == network ]]; then
        TETHER_NETWORK_LIVE_ANDROID=1 Scripts/with-emulator.sh "$name" "${test_command[@]}"
    elif [[ $1 == display ]]; then
        TETHER_ANDROID_DISPLAY_LIVE_TESTS=1 Scripts/with-emulator.sh "$name" "${test_command[@]}"
    else
        if [[ $version == 35 ]]; then
            sed -i '' 's/^hw\.keyboard=yes$/hw.keyboard=no/' "$ANDROID_AVD_HOME/$name.avd/config.ini"
        fi
        TETHER_SCROLL_LIVE_ANDROID=1 Scripts/with-emulator.sh "$name" "${test_command[@]}"
    fi
fi
if [[ $1 == *-frame ]]; then
    completed="$(xmllint --xpath "count(//testcase[starts-with(@name, 'live device sends') and not(skipped or failure or error)])" "$scratch/results.xml")"
    [[ $completed == 1 ]] || { echo 'Expected one completed live frame test.' >&2; exit 1; }
    exit 0
fi
for report in "$scratch"/results*.xml; do
    [[ -f $report ]] || continue
    if [[ $(xmllint --xpath "count(//testcase[contains(@classname, '.$suite') and not(skipped or failure or error)])" "$report") == "$expected" ]]; then
        exit 0
    fi
done
echo "Expected $expected completed test(s) in $suite; check the device and test filter." >&2
exit 1
