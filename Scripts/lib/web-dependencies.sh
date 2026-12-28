#!/bin/bash
# Run from the repository root with the project directory and the absolute page stamp path.
ensure_web_dependencies() (
    local project=$1 page_stamp=$2 receipt=node_modules/.tether-install inputs
    cd "$project" || exit 1
    # A standalone pnpm install on another branch updates pnpm's lockfile in
    # node_modules but leaves our receipt for this branch's manifest intact.
    inputs="$(shasum -a 256 package.json pnpm-lock.yaml)"
    if [[ -x node_modules/.bin/vite && -x node_modules/.bin/tsc \
        && -f "$receipt" && "$(cat "$receipt")" == "$inputs" ]] \
        && cmp -s pnpm-lock.yaml node_modules/.pnpm/lock.yaml; then
        return 0
    fi

    # The page fingerprint excludes node_modules. Rebuild even if the source files match.
    echo "==> pnpm install --frozen-lockfile ($project)"
    rm -f "$page_stamp" "$receipt"
    pnpm install --frozen-lockfile || exit 1
    printf '%s\n' "$inputs" > "$receipt"
)
