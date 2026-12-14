#!/bin/bash
# Publishes the standalone package that Tools/tether-distribution/package.sh made to the npm
# registry, without a saved npm login.
#
#   Scripts/publish-npm.sh [<archive>]   default: the newest build/release/browser-cli/*.tgz
#   Scripts/publish-npm.sh --save-token  reads a token from standard input into the keychain
#
# The token is an npm granular access token of the account that owns the package's scope, with
# read and write access to the package and "Bypass two-factor authentication" ticked (without
# it every publish fails with EOTP). It is read from NPM_TOKEN, or else from the login keychain,
# where --save-token puts it under the service "tether-npm-token" (another name:
# TETHER_NPM_TOKEN_SERVICE). It never goes into the repository or a file that stays on disk.
# When npm still asks for a one-time password (EOTP), pass the authenticator's current code in
# NPM_OTP.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
service="${TETHER_NPM_TOKEN_SERVICE:-tether-npm-token}"

if [[ "${1:-}" == --save-token ]]; then
    # A token pasted without a final newline still counts.
    IFS= read -r token || true
    [[ -n "$token" ]] || { echo 'No token on standard input.' >&2; exit 64; }
    security add-generic-password -U -s "$service" -a npm -w "$token"
    echo "Saved the npm token in the login keychain as \"$service\"."
    exit 0
fi

archive="${1:-}"
if [[ -z "$archive" ]]; then
    archive="$(ls -t "$root"/build/release/browser-cli/*.tgz 2>/dev/null | head -1 || true)"
fi
[[ -f "$archive" ]] || { echo 'No package archive. Run Tools/tether-distribution/package.sh first.' >&2; exit 1; }

token="${NPM_TOKEN:-}"
if [[ -z "$token" ]]; then
    token="$(security find-generic-password -s "$service" -w 2>/dev/null || true)"
fi
[[ -n "$token" ]] || { echo "No npm token: set NPM_TOKEN or run $0 --save-token." >&2; exit 1; }

# A configuration of its own, so the user's ~/.npmrc and its login play no part.
config="$(mktemp)"
trap 'rm -f "$config"' EXIT
chmod 600 "$config"
printf '//registry.npmjs.org/:_authToken=%s\n' "$token" > "$config"

NPM_CONFIG_USERCONFIG="$config" npm whoami --registry https://registry.npmjs.org/
otp=()
[[ -n "${NPM_OTP:-}" ]] && otp=(--otp "$NPM_OTP")
NPM_CONFIG_USERCONFIG="$config" npm publish "$archive" --access public --registry https://registry.npmjs.org/ ${otp[@]+"${otp[@]}"}
