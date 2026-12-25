#!/usr/bin/env bash
# Run as the account of the workers: the check of a Linux machine's workers, with the programs that
# another job built and one emulator. Leaves its logs in ~/out.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
export ANDROID_HOME=$HOME/android-sdk
export CHECK_BUILT=$root/built CHECK_OUT=$HOME/out CHECK_SLOTS=${CHECK_SLOTS:-1}
export PATH=$CHECK_BUILT:$PATH
mkdir -p "$CHECK_OUT"
export GITHUB_STEP_SUMMARY=$CHECK_OUT/summary.md
# The user manager may still be starting when the distribution has just been started.
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
for _ in {1..30}; do systemctl --user show-environment > /dev/null 2>&1 && break; sleep 1; done
"$here/../fleet-linux-worker/run.sh" account && exit
status=$?
# What the workers and the emulator said when the first step failed, already without tokens.
first=$(find "$CHECK_OUT/account" -maxdepth 1 -name 'failed-*' -printf '%T@ %p\n' | sort -n | head -n 1 | cut -d' ' -f2-)
if [[ -n $first ]]; then
  while IFS= read -r file; do
    echo "::group::${file#"$CHECK_OUT/"}"
    tail -n 60 "$file" | cut -c1-600
    echo '::endgroup::'
  done < <(find "$first" -type f -size +0 ! -name '*.png' | sort)
fi
exit "$status"
