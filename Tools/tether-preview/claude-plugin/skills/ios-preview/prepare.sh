#!/bin/bash
# Gets everything the ios-preview skill runs on Linux: Tether's source, the Swift toolchain and
# Tether's page. Safe to run again: it keeps what is already there. The last line it prints is
# the folder of the Tether checkout to use.
#
#   prepare.sh
#
# TETHER_PREVIEW_HOME moves the downloaded checkout, and TETHER_PREVIEW_SOURCE names another
# repository to clone.
set -euo pipefail
here="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
manifest="$here/../../.claude-plugin/plugin.json"
preview=Tools/tether-preview/swiftui/build.py

# In a Tether checkout, the skill uses the source next to it.
if ! tether="$(git -C "$here" rev-parse --show-toplevel 2>/dev/null)" || [ ! -f "$tether/$preview" ]; then
    version="$(sed -n 's/^ *"version": "\(.*\)",*$/\1/p' "$manifest")"
    source="${TETHER_PREVIEW_SOURCE:-https://github.com/ldakhoa/tether}"
    tether="${TETHER_PREVIEW_HOME:-$HOME/.cache/tether/preview}/$version"
    if [ ! -f "$tether/$preview" ]; then
        mkdir -p "$(dirname "$tether")"
        work="$(mktemp -d "$tether.XXXXXX")"
        trap 'rm -rf "$work"' EXIT
        # A release is not always out yet when its number is.
        for ref in "v$version" main; do
            rm -rf "$work/tether"
            git -c advice.detachedHead=false clone --quiet --depth 1 --branch "$ref" "$source" "$work/tether" >&2 \
                && [ -f "$work/tether/$preview" ] && break
        done
        [ -f "$work/tether/$preview" ] || { echo "error: $source has no SwiftUI preview" >&2; exit 1; }
        rm -rf "$tether"
        mv "$work/tether" "$tether"
    fi
fi

"$tether/Tools/tether-preview/swiftui/setup-linux.sh" >&2
if command -v pnpm >/dev/null; then
    make -C "$tether" web-preview >&2
else
    pnpm="$(sed -n 's/^ *"packageManager": "\(.*\)",*$/\1/p' "$tether/Packages/TetherRemote/Web/package.json")"
    npm exec --yes "--package=$pnpm" -- make -C "$tether" web-preview >&2
fi
echo "$tether"
