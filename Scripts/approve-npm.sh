#!/bin/bash
# Approves the staged npm publish of a release, the last step of publishing the standalone package.
#
#   Scripts/approve-npm.sh [<version>]   default: the workspace version in Core/Cargo.toml
#
# On "release published", .github/workflows/npm.yml stages the release's archive with npm trusted
# publishing, which may only stage: a person who owns the package approves it with the account's
# second factor (a passkey) before npm publishes it. This script signs in when the saved npm login
# is missing or expired (a browser opens), finds the stage of that version, approves it and checks
# that the registry has the version. Run it in a terminal of your own: the approval asks for the
# passkey.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
package="@tether-cli/tether"
version="${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Core/Cargo.toml" | head -1)}"
[[ -n "$version" ]] || { echo 'No version given, and none found in Core/Cargo.toml.' >&2; exit 64; }

# `npm stage` is in npm 12, which needs Node 22.22, 24.15 or 26 and later.
node_ok() {
    "$1" -e 'const [a,b]=process.versions.node.split(".").map(Number);
             process.exit(a>=25||(a===24&&b>=15)||(a===22&&b>=22)?0:1)' 2>/dev/null
}
node_bin=""
for candidate in "$(command -v node 2>/dev/null || true)" /opt/homebrew/bin/node /usr/local/bin/node; do
    if [[ -n "$candidate" && -x "$candidate" ]] && node_ok "$candidate"; then
        node_bin="$candidate"
        break
    fi
done
[[ -n "$node_bin" ]] || { echo 'npm 12 needs Node 22.22 or later (brew install node).' >&2; exit 1; }
export PATH="$(dirname "$node_bin"):$PATH"
npm12() { npx -y npm@12 "$@"; }

if npm12 view "$package@$version" version >/dev/null 2>&1; then
    echo "$package@$version is already published."
    exit 0
fi

if ! account="$(npm12 whoami 2>/dev/null)"; then
    echo "Signing in to npm (a browser opens)…"
    npm12 login --auth-type=web
    account="$(npm12 whoami)"
fi
echo "Signed in to npm as $account."

# The stage ids for this version. The listing's shape is read loosely: any object that names the
# version and carries an id counts, and a plain-text listing falls back to the ids on its lines.
listing="$(npm12 stage list "$package" --json 2>/dev/null || true)"
ids="$(printf '%s' "$listing" | node -e '
    let text = ""; process.stdin.on("data", d => text += d).on("end", () => {
        let data; try { data = JSON.parse(text); } catch { process.exit(0); }
        const found = new Set();
        const walk = v => {
            if (Array.isArray(v)) return v.forEach(walk);
            if (v && typeof v === "object") {
                const named = Object.values(v).some(x => x === process.argv[1]
                    || (typeof x === "string" && x.endsWith("@" + process.argv[1])));
                const id = v.id ?? v.stageId ?? v.stage_id;
                if (named && typeof id === "string") found.add(id);
                Object.values(v).forEach(walk);
            }
        };
        walk(data);
        console.log([...found].join("\n"));
    });' "$version")"
if [[ -z "$ids" ]]; then
    ids="$(npm12 stage list "$package" 2>/dev/null | grep -F "$version" \
        | grep -oE '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}' || true)"
fi
if [[ -z "$ids" ]]; then
    echo "No staged publish of $package@$version. What npm has staged:" >&2
    npm12 stage list "$package" >&2 || true
    exit 1
fi

for id in $ids; do
    echo "Approving stage $id ($package@$version)…"
    npm12 stage approve "$id"
done

for _ in 1 2 3 4 5 6; do
    if [[ "$(npm12 view "$package@$version" version 2>/dev/null || true)" == "$version" ]]; then
        echo "$package@$version is published: npx $package@$version --version"
        exit 0
    fi
    sleep 5
done
echo "Approved, but the registry does not list $version yet; check again in a minute with:" >&2
echo "  npx -y npm@12 view $package versions" >&2
exit 1
