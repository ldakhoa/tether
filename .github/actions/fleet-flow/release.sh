#!/usr/bin/env bash
# `install: release`: downloads the Linux archive and selects the native client, checks it
# against the SHA-256 the caller gives, and prints its path. It never falls back to another client.
set -euo pipefail
umask 077

fail() { printf 'Fleet: %s\n' "$1" >&2; exit 2; }

version=${RELEASE_VERSION#v}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail 'version must name a release, such as 0.9.0.'
sha256=$(printf '%s' "$RELEASE_SHA256" | tr 'A-F' 'a-f')
[[ $sha256 =~ ^[0-9a-f]{64}$ ]] ||
  fail "sha256 must be the 64 hex digits of the Linux archive, from the release's SHA256SUMS."
[[ $(uname -s) == Linux ]] || fail 'install: release has programs for Linux runners only.'
case $(uname -m) in
  x86_64) arch=x64 ;;
  aarch64 | arm64) arch=arm64 ;;
  *) fail 'install: release has programs for x86_64 and arm64 runners only.' ;;
esac

folder=$(mktemp -d "$RUNNER_TEMP/fleet-cli.XXXXXXXX")
name="tether-$version-linux.tar.gz"
curl -fsSL --retry 3 --connect-timeout 30 --max-time 600 --max-filesize 209715200 --proto-redir '=https' \
  -o "$folder/$name" "$RELEASE_BASE/v$version/$name" ||
  fail "Could not download $name from release v$version."
printf '%s  %s\n' "$sha256" "$folder/$name" | sha256sum -c - > /dev/null 2>&1 ||
  fail "$name does not have the SHA-256 given in sha256."
member="$arch/bin/tether-fleet"
tar -xzf "$folder/$name" -C "$folder" "$member" || fail "$name holds no $member."
client="$folder/$member"
[[ -f $client && ! -L $client ]] || fail "$name holds no $member."
[[ $("$client" --version) == "tether-fleet $version" ]] || fail "$name is not tether-fleet $version."
printf '%s\n' "$client"
