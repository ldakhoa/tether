#!/usr/bin/env bash
# Proves workers whose Android is a container on a real Linux machine: a hub, the supervisor of the
# workers as a systemd user unit, and the command a customer uses. It needs no KVM and no Android SDK
# to run, only to build the sample app.
#
#   Scripts/fixtures/fleet-android-containers/run.sh
#
# Run it on a machine that can be thrown away: such a container runs privileged, so what gets out of
# Android has the machine. It makes containers, networks and volumes labelled
# dev.tether.fleet.device=1 and starts only when there are none of them.
#
# It needs, on Linux: an engine that `docker` reaches from your account, binder in the kernel (sudo
# modprobe binder_linux), adb, Rust, Node 22 or newer, jq, sudo without a password to read the
# journal, and "sudo loginctl enable-linger $USER". A slot takes 3 GB of memory at most.
#
# Variables:
#   CHECK_IMAGE    the container image, <repository>@sha256:<digest>, already pulled (required)
#   CHECK_OUT      folder for the logs, without tokens (default: build/fleet-android-containers)
#   CHECK_SLOTS    devices at once, 1 or 2 (default 2)
#   CHECK_MINUTES  no step starts after this time (default 15)
#   CHECK_EARLIER_CLIENT
#                  1 to compare the current client with the pinned source in build/earlier-client
#   CHECK_HUB, CHECK_FLEET, CHECK_APK, CHECK_DEX
#                  a program or app built before, instead of building it here
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
fail() { echo "error: $1" >&2; exit 2; }

[[ $(uname -s) == Linux ]] || fail 'Android in a container needs Linux.'
[[ $(id -u) != 0 ]] || fail 'Run this as yourself, not as root.'
[[ ${CHECK_IMAGE:-} == *@sha256:* ]] || fail 'CHECK_IMAGE does not name an image by its digest.'
for tool in node jq docker adb; do command -v "$tool" >/dev/null || fail "$tool is missing."; done
for kind in container network volume; do
  all=()
  [[ $kind != container ]] || all=(--all)
  [[ -z $(docker "$kind" ls "${all[@]}" -q --filter label=dev.tether.fleet.device=1) ]] ||
    fail "The engine has a $kind of a fleet worker. This check does not touch it."
done
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
[[ $(loginctl show-user "$(id -un)" -p Linger 2>/dev/null) == Linger=yes ]] ||
  fail 'Run "sudo loginctl enable-linger $USER" first.'
unit=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/tether-workers.service
[[ ! -e $unit ]] || fail "$unit exists. This check does not touch it."
export CHECK_OUT=${CHECK_OUT:-$root/build/fleet-android-containers}
mkdir -p "$CHECK_OUT"

work=$(mktemp -d "${TMPDIR:-/tmp}/fleet-check-build.XXXXXX")
trap 'rm -rf "$work"' EXIT
if [[ -z ${CHECK_HUB:-} || -z ${CHECK_FLEET:-} ]]; then
  (cd "$root/Core" && cargo build --locked -j "${JOBS:-8}" -p tether-hub -p tether-fleet --bins \
    --message-format=json-render-diagnostics) > "$work/cargo.json"
  built() {
    jq -rs --arg name "$1" '[.[] | select(.executable != null and .target.name == $name) | .executable] | last // empty' "$work/cargo.json"
  }
  CHECK_HUB=$(built tether-hub)
  CHECK_FLEET=$(built tether-fleet)
fi
if [[ -z ${CHECK_DEX:-} ]]; then
  "$root/Scripts/build-android-agent.sh" >&2
  CHECK_DEX=$root/Packages/TetherAndroid/Agent/build/TetherAndroidAgent.dex
fi
if [[ -z ${CHECK_APK:-} ]]; then
  "$root/Tools/LakesideDemo/build-android.sh" "$work/app" >&2
  CHECK_APK=$work/app/LakesideDemo.apk
fi
export CHECK_HUB CHECK_FLEET CHECK_APK CHECK_DEX
node "$here/check.mjs"
