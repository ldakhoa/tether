#!/bin/bash
# Prepares the branch from which Claude's plugin directory reads the plugin it lists.
#
#   Scripts/claude-directory-branch.sh [<revision>]     # origin/main when left out
#
# The directory refuses a repository of more than 50 MiB as GitHub archives it, whichever folder the
# plugin is in, and this one is larger. The branch `claude-directory` holds only the plugin's folder,
# at the same path, so its archive is small. The script commits that folder of the revision to the
# local branch, on top of what was published, and prints the command that publishes it. It touches
# neither the working tree nor the index, and pushes nothing.
set -euo pipefail

cd "$(dirname "$0")/.."
folder="Tools/tether-devices-plugin"
branch="claude-directory"
revision="$(git rev-parse --verify "${1:-origin/main}^{commit}")"

git cat-file -e "$revision:$folder/.claude-plugin/plugin.json" 2>/dev/null || {
    echo "error: $revision has no plugin in $folder" >&2
    exit 1
}

scratch="$(mktemp -d)"
trap 'rm -rf "${scratch:?}"' EXIT
export GIT_INDEX_FILE="$scratch/index"
git read-tree --empty
git read-tree --prefix="$folder/" "$revision:$folder"
tree="$(git write-tree)"

# Continue the published branch, so that publishing never needs a forced push.
parent=()
if [ -n "$(git ls-remote --heads origin "refs/heads/$branch")" ]; then
    git fetch --quiet origin "refs/heads/$branch"
    published="$(git rev-parse FETCH_HEAD)"
    if [ "$(git rev-parse "$published^{tree}")" = "$tree" ]; then
        echo "The published branch already holds this version of the plugin."
        exit 0
    fi
    parent=(-p "$published")
fi

commit="$(git commit-tree "$tree" ${parent[@]+"${parent[@]}"} \
    -m "Publish the plugin of ${revision:0:12} to Claude's directory")"
git update-ref "refs/heads/$branch" "$commit"
echo "The branch $branch holds $folder of ${revision:0:12}. To publish it, run:"
echo "  git push origin $branch"
