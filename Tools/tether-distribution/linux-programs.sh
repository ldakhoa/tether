#!/usr/bin/env bash
# Builds the static Linux archive of tether-fleet for one processor type, on a Linux machine of
# that type with musl-tools, Node.js and the pinned Rust toolchain with the target added:
#
#   Tools/tether-distribution/linux-programs.sh x86_64-unknown-linux-musl
#
# It writes build/fleet-release/tether-fleet-<version>-<target>.tar.gz and, beside it, a .sha256
# file holding its line of the release's SHA256SUMS. The same commit and tools give the same bytes,
# so that a release upload that failed halfway can be run again.
set -euo pipefail

target=${1-}
case "$target" in
  x86_64-unknown-linux-musl) machine='Advanced Micro Devices X86-64' ;;
  aarch64-unknown-linux-musl) machine='AArch64' ;;
  *) echo 'usage: linux-programs.sh x86_64-unknown-linux-musl|aarch64-unknown-linux-musl' >&2; exit 64 ;;
esac
root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"
version=$(Tools/tether-distribution/version.sh)
cargo_home=${CARGO_HOME:-$HOME/.cargo}

# Static programs carry no debug information and no folder of the machine that built them.
export CARGO_PROFILE_RELEASE_STRIP=symbols
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$root=/tether"
variable=${target//-/_}
flags="-ffile-prefix-map=$root=/tether -ffile-prefix-map=$cargo_home=/cargo"
# Without this, C code compiled for arm64 calls helpers that only the glibc toolchain has.
[[ $target != aarch64-* ]] || flags="$flags -mno-outline-atomics"
export "CC_$variable=musl-gcc" "CFLAGS_$variable=$flags"

make package-fleet-cli FLEET_TARGET="$target" JOBS="${JOBS:-4}"
staged="build/fleet/$target"

# The program holds musl, the C library it is linked with, whose license asks to be kept with it.
musl=
for file in /usr/share/doc/musl/copyright /usr/share/doc/musl-dev/copyright; do
  if [[ -s $file ]]; then musl=$file; break; fi
done
[[ -n $musl ]] || { echo 'error: no license of musl on this machine (install musl-tools)' >&2; exit 1; }
{ printf 'musl libc, linked into the program\nhttps://musl.libc.org\n\n'; cat "$musl"; } >> "$staged/RUST-NOTICES.txt"

program="$staged/bin/tether-fleet"
# Read into a variable: in a pipe, `grep -q` could end readelf early and hide what it found.
headers=$(LC_ALL=C readelf -h -l -d "$program")
grep -q "Machine: *$machine" <<< "$headers" ||
  { echo "error: the program is not built for $target" >&2; exit 1; }
if grep -qE 'INTERP|NEEDED' <<< "$headers"; then
  echo 'error: the program is not static' >&2
  exit 1
fi
for folder in "$root" "$HOME" "$cargo_home"; do
  if grep -q -a -F -- "$folder/" "$program" "$staged/RUST-NOTICES.txt"; then
    echo "error: the archive would name a folder of this machine" >&2
    grep -a -o -F -- "$folder/" "$program" "$staged/RUST-NOTICES.txt" | head -n 3 >&2
    exit 1
  fi
done

out=build/fleet-release
mkdir -p "$out"
name="tether-fleet-$version-$target.tar.gz"
tar --sort=name --owner=0 --group=0 --numeric-owner --mode='u=rwX,go=rX' --format=ustar \
  --mtime="@${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}" \
  -cf - -C "$staged" LICENSE RUST-NOTICES.txt bin/tether-fleet | gzip -n -9 > "$out/$name"
(cd "$out" && sha256sum "$name" > "$name.sha256")
cat "$out/$name.sha256"
