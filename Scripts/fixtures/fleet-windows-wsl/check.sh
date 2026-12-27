#!/usr/bin/env bash
# Run as the account of the workers: the check of a Linux machine's workers, with the programs that
# another job built and one emulator. Leaves its logs in ~/out.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
export ANDROID_HOME=$HOME/android-sdk
export CHECK_BUILT=$root/built CHECK_OUT=$HOME/out CHECK_SLOTS=${CHECK_SLOTS:-1}
# Exercise a full 1280-pixel display under nested virtualisation.
export CHECK_PROFILE=small-phone
export PATH=$CHECK_BUILT:$PATH
mkdir -p "$CHECK_OUT"
export GITHUB_STEP_SUMMARY=$CHECK_OUT/summary.md
# The user manager may still be starting when the distribution has just been started.
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
for _ in {1..30}; do systemctl --user show-environment > /dev/null 2>&1 && break; sleep 1; done
if [[ ${1:-} == screen ]]; then
    export CHECK_HUB=$CHECK_BUILT/tether-hub CHECK_FLEET=$CHECK_BUILT/tether-fleet
    export CHECK_DEX=$CHECK_BUILT/agent.dex CHECK_OUT=$HOME/out/screen
    if [[ ${CHECK_AOSP:-} == 1 ]]; then export CHECK_OUT=$HOME/out/stock; fi
    exec node "$here/../fleet-live-screen/check.mjs"
fi
# On these nested guests Android sometimes shows a system alert over the
# CI form at first boot. Exercise the jobs on stock Android and keep
# the screen check on the Google APIs image.
export CHECK_AOSP=1
exec "$here/../fleet-linux-worker/run.sh" account
