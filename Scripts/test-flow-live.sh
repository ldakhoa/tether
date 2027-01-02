#!/bin/bash
set -euo pipefail

cd "$(dirname "$0")/.."
jobs="${JOBS:-6}"
if [[ $# != 1 || ! $jobs =~ ^[1-8]$ || ${TETHER_HEAVY_HELD:-0} == 1 || ${TETHER_SIM_HELD:-0} == 1 ]]; then
    echo 'Use make test-flow-ios, test-flow-keyboard, test-flow-flutter, test-flow-flutter-android, test-flow-react-native, test-flow-react-native-android, test-flow-services, test-flow-android, test-android-clipboard, test-android-network or test-android-display outside a build or device session.' >&2
    exit 64
fi
package=Packages/TetherAgent
expected=1
export TETHER_ISOLATED_TEST_DEVICES=1
case "$1" in
    ios|ios-frame|ios-suite|ios-private-suite|ios-import-suite|services|keyboard|flutter|react-native)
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
    android|flutter-android|react-native-android|android-frame|android-suite|display|network|android-clipboard|android-pressure|android-idle)
        platform=android
        suite=AndroidScrollLiveTests
        if [[ $1 == flutter-android || $1 == react-native-android ]]; then
            package=Packages/TetherAndroid
            suite=AndroidFrameworkFieldTests
        elif [[ $1 == android-idle ]]; then
            package=Packages/TetherAndroid
            suite=DedicatedEmulatorLiveTests
        elif [[ $1 == android-clipboard ]]; then
            package=Packages/TetherDaemon
            suite=FleetClipboardLiveTests
        elif [[ $1 == android-pressure ]]; then
            package=Packages/TetherDaemon
            suite=FleetPressureLiveTests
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
    *) echo 'Expected ios, services, keyboard, flutter, flutter-android, react-native, react-native-android, android, network, display, android-clipboard, android-pressure, android-idle, ios-frame, android-frame, ios-private-suite, ios-import-suite, ios-suite or android-suite.' >&2; exit 64 ;;
esac

export TETHER_REACH_LIVE_CLI="$PWD/Core/build/tether"
if [[ $1 == keyboard ]]; then
    Scripts/heavy.sh Scripts/build-view-probe.sh
    export TETHER_SIMULATOR_TEXT_APPS=dev.tether.a11yfixture
    export TETHER_SIMULATOR_WEB_TEXT_APPS=dev.tether.webfixture
    export TETHER_VIEWPROBE_LIBRARY="$PWD/Packages/TetherViewProbe/Probe/build/TetherViewProbe.dylib"
fi
if [[ $1 != *-frame && $1 != *-suite && $package == Packages/TetherAgent && ! -x $TETHER_REACH_LIVE_CLI ]]; then
    echo 'Run make bindings first.' >&2
    exit 66
fi
if [[ $platform == android ]]; then
    Scripts/heavy.sh Scripts/build-android-agent.sh
    Scripts/heavy.sh swift build --package-path Packages/TetherAndroid -j "$jobs" --product tether-android
fi
if [[ $1 == *-frame || $1 == *-suite ]]; then
    for binary in build/standalone/bin/{tether,tether-daemon} build/fleet/bin/tether-fleet; do
        [[ -x $binary ]] || { echo 'Run make standalone-cli fleet-cli first.' >&2; exit 66; }
    done
else
    Scripts/heavy.sh swift build --build-tests --package-path "$package" -j "$jobs" -Xswiftc -warnings-as-errors
fi

# Distinguish CPU contention from VM paging on the disposable macOS runner.
# Compare cumulative counters outside the timed test. No device or process data.
report_fleet_runner_memory() {
    if [[ $platform != ios || ${GITHUB_ACTIONS:-} != true || ${RUNNER_ENVIRONMENT:-} != github-hosted ||
          ${TETHER_HEAVY_INHERIT_PRIORITY:-} != 1 ]]; then
        return 0
    fi
    echo "Fleet VM memory $1"
    /usr/sbin/sysctl hw.memsize kern.memorystatus_vm_pressure_level vm.swapusage 2>/dev/null ||
        echo 'Memory pressure counters unavailable.'
    /usr/bin/vm_stat 2>/dev/null | /usr/bin/awk '/^Mach Virtual Memory Statistics:|^(Pageouts|Swapins|Swapouts|Pages occupied by compressor):/' ||
        echo 'Paging counters unavailable.'
}

report_fleet_runner_memory before
scratch="$(mktemp -d -t tether-live-flow)"
simulator=''
preserve_accounting=0
cleanup() {
    if [[ -n $simulator ]]; then
        /usr/bin/python3 -I Scripts/fixtures/flow_simulator.py retire "$name" "$simulator" || exit 1
    fi
    if [[ $preserve_accounting == 1 ]]; then
        echo 'Android browser boot-loss cleanup unconfirmed; retaining scratch accounting.' >&2
    else
        rm -rf "$scratch"
    fi
    report_fleet_runner_memory after
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
name="TetherTest-Flow-$(uuidgen | cut -c1-12)"
if [[ $1 == keyboard ]]; then
    export TETHER_KEYBOARD_FIXTURES="$scratch/keyboard"
    Scripts/heavy.sh swift test --package-path "$package" --skip-build -j "$jobs" --filter KeyboardFixturePreparationTests
    for kind in native web; do
        test -x "$TETHER_KEYBOARD_FIXTURES/$kind/TetherA11yFixture.app/TetherA11yFixture"
    done
fi
test_command=(Scripts/heavy.sh swift test --package-path "$package" --skip-build -j "$jobs"
    --filter "$suite" --xunit-output "$scratch/results.xml")
if [[ $1 == *-frame || $1 == *-suite ]]; then
    export TETHER_LIVE_FRAME="$platform" TETHER_FRAME_NAME="$name" TETHER_FRAME_MODE="${1#*-}"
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
if [[ $1 == ios-private-suite || $1 == ios-import-suite ]]; then
    # Fleet creates these simulators in its own set. Hold the same machine-wide
    # slot as with-simulator.sh without creating or booting a default device.
    export FLOW_IOS="$version" TETHER_SIM_HELD=1
    # Match with-simulator.sh's memory wait once before starting the private suite.
    TETHER_HEAVY_WAIT_LEVEL="${TETHER_SIM_WAIT_LEVEL:-2}" TETHER_HEAVY_WAIT_SECONDS="${TETHER_SIM_WAIT_SECONDS:-300}" \
        /usr/bin/lockf -k "${TETHER_SIM_LOCK:-/tmp/tether-simulator.lock}" "${test_command[@]}"
elif [[ $platform == ios ]]; then
    model=iPhone-17
    if [[ $1 == services ]]; then
        name="TetherTest-Services-$(uuidgen | cut -c1-12)"
        if [[ $version == 18-* ]]; then model=iPhone-16; fi
    fi
    created="$(xcrun simctl create "$name" "com.apple.CoreSimulator.SimDeviceType.$model" "com.apple.CoreSimulator.SimRuntime.iOS-$version")"
    simulator="$created"
    if [[ $1 == services ]]; then
        TETHER_SIM_TESTS=1 TETHER_SIM_SERVICE_TESTS=1 TETHER_SIM_UDID="$simulator" Scripts/with-simulator.sh "$simulator" "${test_command[@]}"
    elif [[ $1 == keyboard || $suite == FrameworkFieldTests ]]; then
        if [[ $1 == keyboard ]]; then
            runner=local
            unset TETHER_SIM_CHECK_KEYBOARD_START
            if [[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted ]]; then
                runner=hosted
                expected=4
                export TETHER_SIM_CHECK_KEYBOARD_START=1
            fi
            test_command=(Scripts/heavy.sh /bin/bash -ec '
                node Scripts/fixtures/keyboard-ready.mjs "$1" "$2"
                shift 2
                exec "$@"
            ' keyboard "$name" "$runner" "${test_command[@]:1}")
        fi
        TETHER_SIM_TESTS=1 TETHER_SIM_KEYBOARD_TESTS=1 TETHER_SIM_UDID="$simulator" Scripts/with-simulator.sh "$simulator" "${test_command[@]}"
    else
        TETHER_REACH_LIVE_UDID="$simulator" Scripts/with-simulator.sh "$simulator" "${test_command[@]}"
    fi
else
    export ANDROID_AVD_HOME="$scratch/avd"
    mkdir "$ANDROID_AVD_HOME"
    if [[ $1 == android-idle ]]; then name="TetherTest-Fleet-CI-$(uuidgen)"; fi
    Scripts/heavy.sh Packages/TetherAndroid/.build/debug/tether-android create "$name" phone "system-images/android-$version/google_apis/arm64-v8a/"
    if [[ $1 == android-suite ]]; then
        export ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
        if [[ ${TETHER_TEST_BROWSER_BOOT_LOSS:-0} == 1 ]]; then
            preserve_accounting=1
        fi
        Scripts/with-emulator.sh --no-boot "$name" "${test_command[@]}"
        if [[ ${TETHER_TEST_SHARED_COMMAND_LOSS:-0} == 1 ]]; then
            node --input-type=module <<'NODE'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { gone } from './Scripts/fixtures/fleet-host-loss.mjs'
const pid = Number(readFileSync(join(process.env.ANDROID_AVD_HOME, 'command-loss.pid'), 'utf8'))
assert.ok(Number.isSafeInteger(pid) && pid > 1)
assert.ok(gone(pid), 'shared test emulator still running after wrapper cleanup')
console.log('Verified original emulator process exit after test wrapper cleanup.')
NODE
        elif [[ ${TETHER_TEST_BROWSER_BOOT_LOSS:-0} == 1 ]]; then
            node Scripts/fixtures/android-boot-receipt.mjs verify "$ANDROID_AVD_HOME/browser-boot-loss.json" "$name"
        fi
    elif [[ $1 == android-idle ]]; then
        TETHER_TEST_OWNED_AVD=1 Scripts/with-emulator.sh --no-boot "$name" "${test_command[@]}"
    elif [[ $suite == AndroidFrameworkFieldTests ]]; then
        sed -i '' 's/^hw\.keyboard=yes$/hw.keyboard=no/' "$ANDROID_AVD_HOME/$name.avd/config.ini"
        Scripts/with-emulator.sh "$name" "${test_command[@]}"
    elif [[ $1 == android-clipboard ]]; then
        TETHER_TEST_FLEET_CLIPBOARD="system-images/android-$version/google_apis/arm64-v8a/" \
            Scripts/with-emulator.sh --no-boot "$name" "${test_command[@]}"
    elif [[ $1 == android-pressure ]]; then
        TETHER_TEST_FLEET_PRESSURE="system-images/android-$version/google_apis/arm64-v8a/" \
            Scripts/with-emulator.sh --no-boot "$name" "${test_command[@]}"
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
if [[ $1 == *-frame || $1 == *-suite ]]; then
    node --input-type=module -e '
        import { verifyLiveReport } from "./Scripts/fixtures/live-report.mjs"
        verifyLiveReport(process.env, process.argv[1])
    ' "$scratch/results.xml"
    if [[ ${TETHER_TEST_BROWSER_BOOT_LOSS:-0} == 1 ]]; then
        preserve_accounting=0
    fi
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
