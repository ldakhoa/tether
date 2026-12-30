#!/bin/bash
# Builds, signs, notarizes and publishes Tether Nightly on this Mac every evening.
#
#   Scripts/nightly-mac.sh install             run at 22:00 local time each day (launchd)
#   Scripts/nightly-mac.sh run                 cut a Nightly from main now
#   Scripts/nightly-mac.sh run --no-publish    build and sign it, but publish nothing
#   Scripts/nightly-mac.sh uninstall           stop the daily run
#
# The repository is public, so the signing Mac is not registered as a GitHub Actions runner: a
# pull request from a fork could ask to run on it. This Mac fetches main itself instead, and only
# main is ever built.
#
# A run does nothing when main has no commit since the last Nightly. It works in a clone of its
# own, so uncommitted work in other checkouts neither ends up in a Nightly nor gets touched.
#
# Needs what Scripts/release-mac.sh needs, and `gh` signed in with write access to the
# repository. With several Developer ID certificates, set TETHER_SIGN_IDENTITY when installing;
# it, TETHER_NOTARY_PROFILE and TETHER_NOTARY_KEYCHAIN are kept in the launchd job. The last one
# lets a run notarize while the screen is locked (see Scripts/release-mac.sh). Installing copies
# this script, so install again after changing it. The Mac has to be on, logged in and able to stay awake. When it
# is asleep at 22:00, launchd starts the run once it wakes.
set -euo pipefail

REPOSITORY="ldakhoa/tether"
LABEL="dev.tether.nightly-build"
HOUR=22
HOME_FOLDER="$HOME/Library/Application Support/$LABEL"
CHECKOUT="$HOME_FOLDER/checkout"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
LOG="$HOME/Library/Logs/$LABEL.log"

# launchd starts with none of the folders that a terminal adds.
export PATH="/opt/homebrew/bin:/usr/local/bin:$HOME/.cargo/bin:$HOME/.local/share/mise/shims:$PATH"

usage() {
    echo "usage: Scripts/nightly-mac.sh install | run [--no-publish] | uninstall" >&2
    exit 64
}

run() {
    local publish=1
    case "${1:-}" in
        "") ;;
        --no-publish) publish=0 ;;
        *) usage ;;
    esac
    trap 'status=$?; [ "$status" -eq 0 ] || failed "$status"' EXIT
    echo "==> $(date '+%Y-%m-%d %H:%M:%S %z')"
    local tool
    for tool in git gh python3 cargo node tuist xcodebuild; do
        command -v "$tool" >/dev/null || { echo "error: $tool is not in $PATH" >&2; exit 1; }
    done

    if [ ! -d "$CHECKOUT/.git" ]; then
        mkdir -p "$HOME_FOLDER"
        git clone --quiet "https://github.com/$REPOSITORY.git" "$CHECKOUT"
    fi
    cd "$CHECKOUT"
    git fetch --quiet origin main
    git checkout --quiet --force --detach FETCH_HEAD

    GITHUB_SHA="$(git rev-parse HEAD)"
    GITHUB_OUTPUT="$(mktemp "${TMPDIR:-/tmp}/tether-nightly.XXXXXX")"
    export GITHUB_REPOSITORY="$REPOSITORY" GITHUB_SHA GITHUB_OUTPUT
    python3 -B Scripts/ci/versions.py check
    python3 -B Scripts/ci/nightly.py plan
    TETHER_NIGHTLY_BUILD="$(sed -n 's/^build=//p' "$GITHUB_OUTPUT")"
    rm -f "$GITHUB_OUTPUT"
    [ -n "$TETHER_NIGHTLY_BUILD" ] || return 0
    export TETHER_NIGHTLY_BUILD

    rm -rf build/nightly
    make bindings generate RUST_FAST=
    make release ARGS=--nightly
    test -s build/nightly/appcast.xml
    if [ "$publish" -eq 0 ]; then
        echo "Built Nightly $TETHER_NIGHTLY_BUILD in $CHECKOUT/build/nightly. Nothing was published."
        return 0
    fi
    python3 -B Scripts/ci/nightly.py publish
}

failed() {
    echo "Nightly failed with status $1."
    osascript -e "display notification \"See ~/Library/Logs/$LABEL.log\" with title \"Tether Nightly was not published\"" \
        >/dev/null 2>&1 || true
}

add_variable() {
    [ -z "${!1:-}" ] || plutil -insert "EnvironmentVariables.$1" -string "${!1}" "$PLIST"
}

install() {
    gh api "repos/$REPOSITORY" --jq .permissions.push | grep -qx true \
        || { echo "error: sign in with \`gh auth login\` as an account that can write to $REPOSITORY" >&2; exit 1; }
    mkdir -p "$HOME_FOLDER" "$(dirname "$PLIST")" "$(dirname "$LOG")"
    cp "$0" "$HOME_FOLDER/nightly-mac.sh"

    plutil -create xml1 "$PLIST"
    plutil -insert Label -string "$LABEL" "$PLIST"
    # caffeinate keeps an idle Mac awake until the run ends.
    plutil -insert ProgramArguments -json '["/usr/bin/caffeinate", "-is", "/bin/bash"]' "$PLIST"
    plutil -insert ProgramArguments.3 -string "$HOME_FOLDER/nightly-mac.sh" "$PLIST"
    plutil -insert ProgramArguments.4 -string run "$PLIST"
    plutil -insert StartCalendarInterval -json "{\"Hour\": $HOUR, \"Minute\": 0}" "$PLIST"
    plutil -insert StandardOutPath -string "$LOG" "$PLIST"
    plutil -insert StandardErrorPath -string "$LOG" "$PLIST"
    plutil -insert EnvironmentVariables -json '{}' "$PLIST"
    add_variable TETHER_SIGN_IDENTITY
    add_variable TETHER_NOTARY_PROFILE
    add_variable TETHER_NOTARY_KEYCHAIN

    launchctl bootout "gui/$UID/$LABEL" 2>/dev/null || true
    launchctl bootstrap "gui/$UID" "$PLIST"
    echo "Tether Nightly runs at $HOUR:00 each day. Log: $LOG"
}

uninstall() {
    launchctl bootout "gui/$UID/$LABEL" 2>/dev/null || true
    rm -f "$PLIST"
    echo "The daily run is off. $HOME_FOLDER still holds its clone."
}

case "${1:-}" in
    run) shift; run "$@" ;;
    install) install ;;
    uninstall) uninstall ;;
    *) usage ;;
esac
