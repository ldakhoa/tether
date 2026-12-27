#!/usr/bin/env bash
# Publishes the hub's image of one version for both processor types, from the two images that were
# tried (`docker save` files), with Docker and jq, signed in to the registry.
#
#   Tools/tether-distribution/publish-image.sh ghcr.io/owner/tether-hub 0.9.0 releases.txt \
#     hub-amd64.tar hub-arm64.tar
#
# releases.txt holds the tags of the releases that are no draft and no pre-release, one per line.
# The image is tagged <version>; <major>.<minor> when the version is the newest of those releases
# in its line; and latest when it is the newest of all. A version that the registry has is never
# replaced: the script then only sets the other two tags on it, which finishes a run that stopped
# halfway.
set -euo pipefail

[[ $# == 5 ]] || { echo 'usage: publish-image.sh <repository> <version> <releases> <amd64 tar> <arm64 tar>' >&2; exit 64; }
repo=$1
version=$2
releases=$3
tars=("$4" "$5")
arches=(amd64 arm64)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'error: the version must look like 1.2.3' >&2; exit 64; }
[[ -f $releases && -f ${tars[0]} && -f ${tars[1]} ]] || { echo 'error: a file is missing' >&2; exit 64; }

fail() { echo "error: $1" >&2; exit 1; }

# The newest of the released versions that start with $1.
newest() {
  { grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' "$releases" || true; } | sed 's/^v//' |
    awk -v prefix="$1" 'index($0, prefix) == 1' |
    sort -t . -k 1,1n -k 2,2n -k 3,3n | tail -n 1
}
line=${version%.*}
moving=()
[[ $(newest "$line.") != "$version" ]] || moving+=(-t "$repo:$line")
[[ $(newest '') != "$version" ]] || moving+=(-t "$repo:latest")

# Both processor types in the image at $1.
complete() {
  local found
  found=$(docker buildx imagetools inspect --raw "$1" |
    jq -r '[.manifests[].platform | select(.os == "linux") | .architecture] | sort | join(" ")') ||
    return 1
  [[ $found == 'amd64 arm64' ]]
}

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
if docker buildx imagetools inspect "$repo:$version" > /dev/null 2> "$scratch/error"; then
  complete "$repo:$version" || fail "$repo:$version is there without both processor types; delete it first"
  echo "$repo:$version is published already and stays as it is."
  if ((${#moving[@]})); then
    docker buildx imagetools create "${moving[@]}" "$repo:$version"
  fi
  exit 0
fi
# GHCR can deny a lookup before the first push or when an existing package is private.
# Only accept Buildx's missing-image message for the exact reference we inspected.
error=$(<"$scratch/error")
case ${error#ERROR: } in
  "$repo:$version: not found" | "$repo:$version: manifest unknown" | "$repo:$version: name unknown") ;;
  *)
    cat "$scratch/error" >&2
    fail "cannot tell whether $repo:$version is published" ;;
esac

digests=()
for i in 0 1; do
  arch=${arches[$i]}
  loaded=$(docker load -i "${tars[$i]}" | sed -n 's/^Loaded image: //p' | head -n 1)
  [[ -n $loaded ]] || fail "${tars[$i]} holds no named image"
  [[ $(docker image inspect --format '{{.Architecture}}' "$loaded") == "$arch" ]] ||
    fail "${tars[$i]} is not the $arch image"
  docker tag "$loaded" "$repo:$version-$arch"
  docker push "$repo:$version-$arch" | tee "$scratch/push"
  digest=$(sed -n 's/.*digest: \(sha256:[0-9a-f]\{64\}\).*/\1/p' "$scratch/push" | tail -n 1)
  [[ -n $digest ]] || fail "the push of the $arch image reported no digest"
  digests+=("$repo@$digest")
done
docker buildx imagetools create -t "$repo:$version" ${moving[@]+"${moving[@]}"} "${digests[@]}"
complete "$repo:$version" || fail "$repo:$version does not hold both processor types"
echo "Published $repo:$version."
