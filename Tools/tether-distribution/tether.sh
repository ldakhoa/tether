#!/bin/sh
set -eu

launcher="$(/usr/bin/readlink -f "$0")"
bin="${launcher%/*}/bin"
# The stdio MCP helper agents start (`tether-mcp`) and the remote Fleet client (`tether-fleet`):
# installed under their own names, or named first, as in `npx @tether-cli/tether tether-mcp`,
# which is how MCP clients that install servers from npm run the helper.
case "${0##*/}" in
    tether-mcp | tether-fleet) exec "$bin/${0##*/}" "$@" ;;
esac
case "${1:-}" in
    tether-mcp | tether-fleet)
        helper="$1"
        shift
        exec "$bin/$helper" "$@"
        ;;
esac
if [ "$#" -eq 0 ]; then
    set -- serve
fi
exec "$bin/tether" "$@"
