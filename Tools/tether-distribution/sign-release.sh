#!/usr/bin/env bash
# Signs the SHA256SUMS of a release's Linux programs with the update key and adds the signature
# to the release as SHA256SUMS.sig. An installed tether-fleet updates itself only from a release
# that has it. Run it on the Mac that makes releases, after the Fleet Linux programs workflow has
# added the archives, with the `gh` command signed in (or GH_TOKEN) and GH_REPO or this checkout:
#
#   Tools/tether-distribution/sign-release.sh v0.9.0
#
# The key is the one that signs the Mac app's updates (Scripts/release-mac.sh says how it is made
# and kept): the private half is read from the login keychain, or from the file in
# TETHER_SPARKLE_KEY_FILE, and never leaves this Mac. The signature says that these are the
# archives of the release, so the script first checks that the release's archives match the
# checksums it is about to sign, and afterwards that the signature is one the installed
# programs accept. Nothing in the release is overwritten.
#
# TETHER_SIGN_UPDATE names another sign_update than the one of the Sparkle package, and
# TETHER_CHECK_SIGNATURE a built check-signature (an example of the tether-update crate) to use
# instead of building it.
set -euo pipefail

[[ $# == 1 ]] || { echo 'usage: sign-release.sh <tag>' >&2; exit 64; }
tag=$1
[[ $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'error: the tag must look like v1.2.3' >&2; exit 64; }
version=${tag#v}
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)

fail() { echo "error: $1" >&2; exit 1; }

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT

assets=$(gh release view "$tag" --json assets --jq '.assets[] | [.name, .state] | @tsv') ||
  fail "there is no release $tag to sign"
has() { awk -F '\t' -v name="$1" '$1 == name { found = 1 } END { exit !found }' <<< "$assets"; }
has SHA256SUMS ||
  fail "release $tag has no SHA256SUMS; run the Fleet Linux programs workflow with publish first"

fetch() {
  gh release download "$tag" --pattern "$1" --dir "$2" || fail "could not read $1 of release $tag"
}
fetch SHA256SUMS "$scratch"

# Exactly the two archives of this version, each once: what the installed programs expect.
expected=$(printf 'tether-fleet-%s-%s-unknown-linux-musl.tar.gz\n' "$version" aarch64 "$version" x86_64)
[[ $(sed -E 's/^[0-9a-f]{64}  //' "$scratch/SHA256SUMS") == "$expected" ]] ||
  fail "SHA256SUMS of release $tag does not list the two archives of $version and nothing else"
while IFS= read -r name; do fetch "$name" "$scratch"; done <<< "$expected"
if command -v sha256sum > /dev/null; then check=(sha256sum -c); else check=(shasum -a 256 -c); fi
(cd "$scratch" && "${check[@]}" SHA256SUMS > /dev/null) ||
  fail "an archive of release $tag does not match its SHA256SUMS; nothing was signed"

sign_update=${TETHER_SIGN_UPDATE:-}
[[ -n $sign_update ]] || sign_update="$("$root/Scripts/release-mac.sh" --sparkle-tools)/sign_update"
key_args=()
if [[ -n ${TETHER_SPARKLE_KEY_FILE:-} ]]; then key_args=(--ed-key-file "$TETHER_SPARKLE_KEY_FILE"); fi
# Prints sparkle:edSignature="…" length="…", as for the app's disk image.
attributes=$("$sign_update" ${key_args[@]+"${key_args[@]}"} "$scratch/SHA256SUMS") ||
  fail 'sign_update could not sign; is the private key in the keychain (or TETHER_SPARKLE_KEY_FILE)?'
[[ $attributes =~ sparkle:edSignature=\"([A-Za-z0-9+/]+=*)\" ]] ||
  fail "sign_update printed something unexpected: $attributes"
printf '%s\n' "${BASH_REMATCH[1]}" > "$scratch/SHA256SUMS.sig"

# The same check an installed tether-fleet makes, against the public key it was built with.
if [[ -n ${TETHER_CHECK_SIGNATURE:-} ]]; then
  checker=("$TETHER_CHECK_SIGNATURE")
else
  checker=("$root/Scripts/heavy.sh" cargo run -j 8 --quiet --locked -p tether-update
    --example check-signature --)
fi
(cd "$root/Core" && "${checker[@]}" "$scratch/SHA256SUMS" "$scratch/SHA256SUMS.sig" > /dev/null) ||
  fail "the signature is not one tether-fleet accepts: the key that signed is not the one whose public half is TETHER_UPDATE_PUBLIC_KEY in Project.swift. Nothing was uploaded"

if has SHA256SUMS.sig; then
  mkdir "$scratch/there"
  fetch SHA256SUMS.sig "$scratch/there"
  cmp -s "$scratch/there/SHA256SUMS.sig" "$scratch/SHA256SUMS.sig" ||
    fail "release $tag has another SHA256SUMS.sig already; nothing was uploaded"
  echo "SHA256SUMS.sig is in release $tag already."
  exit 0
fi
gh release upload "$tag" "$scratch/SHA256SUMS.sig"
echo "Added SHA256SUMS.sig to release $tag."
