#!/bin/bash
# One build and one machine. Each check creates a new pool and boots a fresh device.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
out="${CHECK_OUT:-build/fleet-live-screen}"
mkdir -p "$out"
for round in 1 2; do
    for profile in phone phone-live; do
        echo "Round $round, $profile"
        dir="$out/$round-$profile"
        mkdir "$dir"
        CHECK_SCROLL=1 CHECK_PROFILE="$profile" CHECK_OUT="$dir" node "$here/check.mjs"
    done
done
