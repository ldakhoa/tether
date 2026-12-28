#!/usr/bin/env bash
# Combine the tested Fleet CLI archive with the hub and web files from the same build.
set -euo pipefail
cd "$(dirname "$0")/../.."
out=build/fleet-release
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Each native runner exports its hub. The browser bundle is platform-independent.
if [[ $# == 1 ]]; then
  image=$1
  case $(docker image inspect --format '{{.Os}}/{{.Architecture}}' "$image") in
    linux/amd64) arch=x64 ;;
    linux/arm64) arch=arm64 ;;
    *) echo 'error: unsupported hub image platform' >&2; exit 1 ;;
  esac
  container=$(docker create "$image")
  trap 'docker rm -v "$container" >/dev/null || true; rm -rf "$work"' EXIT
  mkdir -p "$work/$arch/bin"
  docker cp "$container:/usr/local/bin/tether-hub" "$work/$arch/bin/"
  docker cp "$container:/usr/local/share/tether-hub/RUST-NOTICES.txt" "$work/$arch/"
  if [[ $arch == x64 ]]; then
    docker cp "$container:/usr/local/share/tether-hub/web" "$work/"
    docker cp "$container:/usr/local/share/tether-hub/LICENSE" "$work/"
  fi
  tar -cf "$out/hub-$arch.tar" -C "$work" .
  exit 0
fi

# Assemble one release archive from both native exports and the tested CLI downloads.
version=$(Tools/tether-distribution/version.sh)
mkdir "$work/bin"
for command in tether-hub tether-fleet; do
  install -m 755 Tools/tether-distribution/linux-launcher.sh "$work/bin/$command"
done
for arch in x64 arm64; do
  case "$arch" in
    x64) cpu=x86_64 ;;
    arm64) cpu=aarch64 ;;
  esac
  client="tether-fleet-$version-$cpu-unknown-linux-musl.tar.gz"
  (cd "$out" && sha256sum -c "$client.sha256")
  tar -xf "$out/hub-$arch.tar" -C "$work"
  native="$work/$arch"
  tar -xzf "$out/$client" -C "$native" bin/tether-fleet
  tar -xOzf "$out/$client" RUST-NOTICES.txt > "$native/FLEET-NOTICES.txt"
  test -x "$native/bin/tether-hub"
  test -x "$native/bin/tether-fleet"
  test -s "$native/RUST-NOTICES.txt"
  test -s "$native/FLEET-NOTICES.txt"
  # The hub finds web/ beside its real bin/ even when started directly by systemd.
  ln -s ../web "$native/web"
done
for file in LICENSE web/index.html web/dashboard/{ui.js,ui.css,THIRD-PARTY-LICENSES.txt}; do
  [[ -s $work/$file ]] || { echo "error: missing $file in hub image" >&2; exit 1; }
done

name="tether-$version-linux.tar.gz"
tar --sort=name --owner=0 --group=0 --numeric-owner --mode='u=rwX,go=rX' --format=gnu \
  --mtime="@$(git log -1 --format=%ct)" -cf - -C "$work" LICENSE bin web x64 arm64 |
  gzip -n -9 > "$out/$name"
(cd "$out" && sha256sum "$name" > "$name.sha256")
