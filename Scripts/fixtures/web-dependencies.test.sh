#!/bin/bash
# Exercise a branch switch with real pnpm installs and no registry downloads.
set -euo pipefail

cd "$(dirname "$0")/../.."
# shellcheck source=../lib/web-dependencies.sh
source Scripts/lib/web-dependencies.sh
manager=$(node -p 'require("./Fleet/Web/package.json").packageManager')
root=$(mktemp -d)
trap 'rm -rf "${root:?}"' EXIT
cd "$root"
export npm_config_offline=true
stamp="$PWD/page.stamp"
mkdir web saved

# Give each version both executables the build checks before reusing an install.
branch() {
    local version=$1
    mkdir "tools-$version"
    cat >"tools-$version/package.json" <<EOF
{"name":"tools","version":"$version","bin":{"vite":"version","tsc":"version"}}
EOF
    printf '#!/bin/sh\necho %s\n' "$version" >"tools-$version/version"
    chmod +x "tools-$version/version"
    cat >web/package.json <<EOF
{"private":true,"packageManager":"$manager","dependencies":{"tools":"file:../tools-$version"}}
EOF
    pnpm --dir web install --lockfile-only --no-frozen-lockfile
}

expect_version() {
    local actual
    actual=$(web/node_modules/.bin/vite)
    if [[ "$actual" != "$1" ]]; then
        echo "Expected tools $1, found $actual" >&2
        exit 1
    fi
}

branch 1.0.0
cp web/package.json web/pnpm-lock.yaml saved/
ensure_web_dependencies web "$stamp"
expect_version 1.0.0
touch "$stamp"
ensure_web_dependencies web "$stamp"
test -f "$stamp"

# A standalone install on B replaces the packages while A's receipt survives.
branch 2.0.0
pnpm --dir web install --frozen-lockfile
expect_version 2.0.0
cp saved/package.json saved/pnpm-lock.yaml web/
ensure_web_dependencies web "$stamp"
expect_version 1.0.0
test ! -e "$stamp"
