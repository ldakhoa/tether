#!/bin/sh
set -eu

launcher="$(/usr/bin/readlink -f "$0")"
bin="${launcher%/*}/bin"
# The stdio MCP helper agents start: installed as `tether-mcp`, or `npx @tether-cli/tether
# tether-mcp`, which is how MCP clients that install servers from npm run it.
if [ "${0##*/}" = tether-mcp ]; then
    exec "$bin/tether-mcp" "$@"
fi
if [ "${1:-}" = tether-mcp ]; then
    shift
    exec "$bin/tether-mcp" "$@"
fi
if [ "$#" -eq 0 ]; then
    set -- serve
fi
exec "$bin/tether" "$@"
