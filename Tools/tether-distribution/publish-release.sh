#!/usr/bin/env bash
# Adds the Linux archives of tether-fleet and their SHA256SUMS to a release that exists, with the
# `gh` command, which needs GH_TOKEN and GH_REPO.
#
#   Tools/tether-distribution/publish-release.sh v0.9.0 build/fleet-release
#
# Nothing in the release is ever overwritten. A file that is there with the same SHA-256 counts as
# done, so that an upload that failed halfway can be run again; one with other content stops the
# script before it uploads anything.
set -euo pipefail

[[ $# == 2 ]] || { echo 'usage: publish-release.sh <tag> <folder with the archives>' >&2; exit 64; }
tag=$1
[[ $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'error: the tag must look like v1.2.3' >&2; exit 64; }
version=${tag#v}
dist=$(cd "$2" && pwd)

fail() { echo "error: $1" >&2; exit 1; }

archives=()
for target in aarch64-unknown-linux-musl x86_64-unknown-linux-musl; do
  name="tether-fleet-$version-$target.tar.gz"
  [[ -f $dist/$name ]] || fail "$name is missing"
  archives+=("$name")
done
(cd "$dist" && sha256sum "${archives[@]}" > SHA256SUMS)

assets=$(gh release view "$tag" --json assets --jq '.assets[] | [.name, .state] | @tsv') ||
  fail "there is no release $tag to add to"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

missing=()
# SHA256SUMS goes last: a release that has it has the archives it lists.
for name in "${archives[@]}" SHA256SUMS; do
  # "=" and the state of the file of this name, or nothing when the release has none.
  state=$(awk -F '\t' -v name="$name" '$1 == name { print "=" $2 }' <<< "$assets")
  case "$state" in
    '') missing+=("$name") ;;
    =uploaded | =)
      gh release download "$tag" --pattern "$name" --dir "$scratch" ||
        fail "could not read $name of release $tag to compare it"
      cmp -s "$scratch/$name" "$dist/$name" ||
        fail "release $tag has another $name already; nothing was uploaded"
      echo "$name is in release $tag already." ;;
    *) fail "release $tag holds an unfinished upload of $name; delete that file there and run again" ;;
  esac
done

for name in ${missing[@]+"${missing[@]}"}; do
  gh release upload "$tag" "$dist/$name"
  echo "Added $name to release $tag."
done
