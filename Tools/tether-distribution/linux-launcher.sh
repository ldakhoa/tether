#!/bin/sh
# Installed as both bin/tether-hub and bin/tether-fleet. Follow links from PATH.
set -eu
launcher=$(readlink -f "$0")
machine=$(uname -m)
case "$machine" in
  x86_64|amd64) arch=x64 ;;
  aarch64|arm64) arch=arm64 ;;
  *) echo "Tether requires x64 or ARM64 Linux (found $machine)." >&2; exit 1 ;;
esac
exec "${launcher%/*}/../$arch/bin/${launcher##*/}" "$@"
