#!/usr/bin/env bash
# `install: release`: downloads the client of a release for this runner's processor, checks it
# against the SHA-256 the caller gives, and prints its path. It never falls back to another client.
set -euo pipefail
umask 077

fail() { printf 'Fleet: %s\n' "$1" >&2; exit 2; }

version=${RELEASE_VERSION#v}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail 'version must name a release, such as 0.8.0.'
sha256=$(printf '%s' "$RELEASE_SHA256" | tr 'A-F' 'a-f')
[[ $sha256 =~ ^[0-9a-f]{64}$ ]] ||
  fail "sha256 must be the 64 hex digits of this runner's archive, from the release's SHA256SUMS."
[[ $(uname -s) == Linux ]] || fail 'install: release has programs for Linux runners only.'
case $(uname -m) in
  x86_64) target=x86_64-unknown-linux-musl ;;
  aarch64 | arm64) target=aarch64-unknown-linux-musl ;;
  *) fail 'install: release has programs for x86_64 and arm64 runners only.' ;;
esac

folder=$(mktemp -d "$RUNNER_TEMP/fleet-cli.XXXXXXXX")
name="tether-fleet-$version-$target.tar.gz"
curl -fsSL --retry 3 --connect-timeout 30 --max-time 600 --max-filesize 209715200 --proto-redir '=https' \
  -o "$folder/$name" "$RELEASE_BASE/v$version/$name" ||
  fail "Could not download $name from release v$version. Releases after 0.7.0 have these archives."
printf '%s  %s\n' "$sha256" "$folder/$name" | sha256sum -c - > /dev/null 2>&1 ||
  fail "$name does not have the SHA-256 given in sha256."
tar -xzf "$folder/$name" -C "$folder" bin/tether-fleet || fail "$name holds no bin/tether-fleet."
client="$folder/bin/tether-fleet"
[[ -f $client && ! -L $client ]] || fail "$name holds no bin/tether-fleet."
[[ $("$client" --version) == "tether-fleet $version" ]] || fail "$name is not tether-fleet $version."
printf '%s\n' "$client"
