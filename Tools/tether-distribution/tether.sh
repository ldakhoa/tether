#!/bin/sh
set -eu

launcher="$(/usr/bin/readlink -f "$0")"
if [ "$#" -eq 0 ]; then
    set -- serve
fi
exec "${launcher%/*}/bin/tether" "$@"
