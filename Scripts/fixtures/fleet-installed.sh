#!/bin/bash
# Dispatch-only check. No developer signing, services, uploads or release steps.
set -euo pipefail
[[ ${GITHUB_ACTIONS:-} == true && ${RUNNER_ENVIRONMENT:-} == github-hosted &&
   ${GITHUB_EVENT_NAME:-} == workflow_dispatch && $(uname -sm) == 'Darwin arm64' ]]
helper="$PWD/Scripts/fixtures/fleet-installed.mjs"
cd candidate
source_dir=$PWD
revision=$(git rev-parse HEAD)
expected=$(node "$helper" revision "$FLEET_INSTALL_SUITE" "$GITHUB_SHA")
test "$revision" = "$expected"
state=$(git status --porcelain)
test -z "$state"
echo "Release source $revision, checks $GITHUB_SHA"
if [[ $FLEET_INSTALL_SUITE == installed-current-27 ]]; then
    # Match the project’s Mac build without changing the runner-wide selection.
    export DEVELOPER_DIR=/Applications/Xcode_27.2.app/Contents/Developer
fi
xcodebuild -version
umask 077
# Keep the Unix sockets well inside macOS's path limit.
work=$(mktemp -d /tmp/tether-installed.XXXXXX)
simulator=''
retire() {
    /usr/bin/python3 -I Scripts/fixtures/flow_simulator.py retire "$name" "$simulator"
    simulator=''
}
cleanup() {
    if [[ -n $simulator ]]; then retire; fi
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
unset DEBUG TETHER_CI_BINDINGS TETHER_RUST_FAST
# Check the installed runtimes before building. The dedicated iOS 27 run
# must stop here if this image cannot provide the exact requested version.
xcrun simctl list runtimes -j | node "$helper" select "$FLEET_INSTALL_SUITE" > "$work/runtimes"
test -s "$work/runtimes"
# On macOS /tmp is a symlink. UniFFI computes relative includes from the
# registry source path to physical template paths. Use the same spelling for
# both, while keeping the shorter paths for the simulator and daemon sockets.
tool_root=$(cd "$work" && pwd -P)
export CARGO_HOME="$tool_root/cargo" RUSTUP_HOME="$tool_root/rustup" npm_config_cache="$tool_root/npm-cache"
tools="$work/tools"
prefix="$work/install"
installed="$prefix/share/tether"
mkdir -p "$work/home" "$work/check/build" "$tools"
rustup toolchain install --no-self-update
rustup target add aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim wasm32-unknown-unknown
version=$(sed -n 's/^wasm-bindgen = "=\(.*\)"$/\1/p' Core/crates/tether-remote-wasm/Cargo.toml)
test -n "$version"
Scripts/heavy.sh cargo install wasm-bindgen-cli --version "=$version" --locked --bin wasm-bindgen -j "$JOBS" --root "$tools"
npm install --prefix "$tools" --ignore-scripts --no-save --no-audit --no-fund pnpm@10.33.0 @agent-browser/cli-darwin-arm64@0.45.1
browser="$tools/node_modules/@agent-browser/cli-darwin-arm64/bin"
test "$(shasum -a 256 "$browser/agent-browser" | awk '{print $1}')" = 2d066f18d715ef7e89eb5bd4026cd2a266e9532c9e1dcd07fe018bdf87183fc7
export PATH="$browser:$tools/bin:$tools/node_modules/.bin:$PATH"
export AGENT_BROWSER_EXECUTABLE_PATH='/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'

make standalone
Scripts/heavy.sh env HOME="$work/home" Scripts/install-standalone.sh --prefix "$prefix"
# install-standalone stages only the CLI distribution. The hub looks for
# the separately built browser assets beside the installed bin directory.
ditto build/standalone/web "$installed/web"
diff -qr build/standalone/bin "$installed/bin"
diff -qr build/standalone/web "$installed/web"
(cd "$installed" && shasum -a 256 bin/{tether,tether-fleet,tether-daemon,TetherViewProbe.dylib} web/dashboard/{ui.css,ui.js})

# The loopback fixture resolves both binary roots against its working directory.
# Require an actual pass for each selected test, even if an opt-in or name changes.
ln -s "$installed" "$work/check/build/standalone"
ln -s "$installed" "$work/check/build/fleet"
# Keep a dashboard failure while still exercising the native input checks.
set +e
(
    set -e
    cd "$work/check"
    test -x "$AGENT_BROWSER_EXECUTABLE_PATH"
    HOME="$work/home" agent-browser --version
    checks=$(node "$helper" browser "$FLEET_INSTALL_SUITE")
    test -n "$checks"
    "$source_dir/Scripts/heavy.sh" env HOME="$work/home" TMPDIR="$work" TETHER_TEST_FLEET_BROWSER=1 \
        node --test --test-name-pattern="^($checks)$" \
        --test-reporter=spec --test-reporter-destination=stdout \
        --test-reporter=junit --test-reporter-destination="$work/browser.xml" "$source_dir/Scripts/test-flow-fleet.mjs"
    IFS='|' read -r -a names <<< "$checks"
    for check in "${names[@]}"; do
        path="//testcase[@name='$check']"
        test "$(xmllint --xpath "count($path) = 1 and not($path[skipped or failure or error])" "$work/browser.xml")" = true
    done
)
failed=$?
set -e

# Reuse the same fixture preparation, lock order, boot checks and
# identity-checked cleanup as keyboard.
defaults write com.apple.iphonesimulator PasteboardAutomaticSync -bool false
test "$(defaults read com.apple.iphonesimulator PasteboardAutomaticSync)" = 0
xcrun simctl runtime dyld_shared_cache update --all
export TETHER_KEYBOARD_FIXTURES="$work/keyboard"
Scripts/heavy.sh swift test --package-path Packages/TetherSimulator -j "$JOBS" --filter KeyboardFixturePreparationTests
test -x "$TETHER_KEYBOARD_FIXTURES/native/TetherA11yFixture.app/TetherA11yFixture"
export TETHER_ISOLATED_TEST_DEVICES=1 TETHER_SIM_KEYBOARD_TESTS=1
while read -r runtime version; do
    echo "Checking installed input on iOS $version ($runtime)"
    name="TetherTest-Flow-$(uuidgen | cut -c1-12)"
    simulator=$(xcrun simctl create "$name" com.apple.CoreSimulator.SimDeviceType.iPhone-17 "$runtime")
    TETHER_SIM_UDID="$simulator" Scripts/with-simulator.sh "$simulator" Scripts/heavy.sh \
        node "$helper" exercise "$work" "$name" "$runtime" </dev/null || failed=1
    retire
done < "$work/runtimes"
exit "$failed"
