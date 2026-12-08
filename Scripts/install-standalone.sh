#!/bin/bash
# Install a built standalone distribution under a user-writable prefix.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
source="$root/build/standalone"
prefix="$HOME/.local"
usage() { echo 'usage: Scripts/install-standalone.sh [--prefix <path>] [--from <standalone directory>]'; }

while (( $# )); do
    option="$1"
    shift
    case "$option" in
        --prefix|--from)
            if (( $# == 0 )) || [[ -z "$1" || "$1" == -* ]]; then usage >&2; exit 64; fi
            if [[ "$option" == --prefix ]]; then prefix="$1"; else source="$1"; fi
            shift
            ;;
        --help|-h) usage; exit 0 ;;
        *) usage >&2; exit 64 ;;
    esac
done

commands=(tether tether-mcp)
for name in "${commands[@]}" tether-daemon; do
    if [[ ! -x "$source/bin/$name" || ! -f "$source/bin/$name" ]]; then
        echo "Missing $source/bin/$name. Run make standalone-cli or pass --from with a built distribution." >&2
        exit 1
    fi
done

mkdir -p "$prefix"
prefix="$(cd "$prefix" && pwd -P)"
data="$prefix/share/tether"
mkdir -p "$prefix/bin" "$data"
for name in "${commands[@]}"; do
    entry="$prefix/bin/$name"
    if [[ -e "$entry" || -L "$entry" ]] && [[ "$(readlink "$entry" || true)" != "$data/bin/$name" ]]; then
        echo "$entry is already installed. Choose another --prefix to keep that command in place." >&2
        exit 1
    fi
done

stage="$(mktemp -d "$data/.install.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
ditto "$source/bin" "$stage/bin"
if [[ -e "$data/bin" || -L "$data/bin" ]]; then mv "$data/bin" "$stage/previous"; fi
if ! mv "$stage/bin" "$data/bin"; then
    if [[ -e "$stage/previous" || -L "$stage/previous" ]]; then
        mv "$stage/previous" "$data/bin" || { trap - EXIT; echo "Previous install is in $stage/previous." >&2; }
    fi
    exit 1
fi
for name in "${commands[@]}"; do
    entry="$prefix/bin/$name"
    if [[ ! -L "$entry" ]]; then ln -s "$data/bin/$name" "$entry"; fi
done

printf 'Installed tether and tether-mcp in %s/bin\n' "$prefix"
