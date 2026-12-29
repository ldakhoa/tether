#!/usr/bin/env bash
# Proves the workers of a Linux machine on a real one: a hub, the supervisor of the workers and the
# command a customer uses, with real Android emulators. It can run on your own Linux machine too.
#
#   Scripts/fixtures/fleet-linux-worker/run.sh account
#       The hub and the workers as systemd user units of your account: a CI job with its JUnit
#       report, a lease, a wait in the queue, a killed supervisor, worker and client, a revoked token.
#   Scripts/fixtures/fleet-linux-worker/run.sh system
#       Both as hardened system units with accounts of their own, what an app reaches of the machine
#       with and without the firewall table, a stop and a start. Uses sudo and changes the machine
#       while it runs: two accounts, two units, programs in /usr/local/bin, one nftables table. It
#       starts only when none of them exists, and takes away what it made.
#   Scripts/fixtures/fleet-linux-worker/run.sh build <folder>
#       Only builds what the account part needs into a folder, for a machine that gets it as
#       CHECK_BUILT and then needs neither Rust nor a JDK.
#
# It needs, on Linux: KVM open to your account, an Android SDK (ANDROID_HOME) outside your home
# folder for the system part, with platform-tools, emulator, build-tools and the image
# system-images;android-35;google_apis;<x86_64 or arm64-v8a>; Rust, a JDK 17, Node 22 or newer, Python
# 3, jq, zip, and nft for the system part. A user unit needs `loginctl enable-linger`. A slot takes
# about 4 GB of memory and 6 GB of disk; there are two.
#
# On a Mac the account part runs with both programs (debug builds) in the foreground, inside a test
# slot, which wants the name of an emulator that exists:
#   Scripts/with-emulator.sh --no-boot TetherTest-Fleet Scripts/fixtures/fleet-linux-worker/run.sh account
#
# Variables, all optional:
#   CHECK_OUT          folder for the logs, without tokens (default: build/fleet-linux-worker)
#   CHECK_SLOTS        emulators at once, 1 or 2 (default 2; 1 on a Mac)
#   CHECK_AOSP         1 for the stock Android 35 image instead of Google APIs
#   CHECK_MINUTES      no step starts after this time (default 25)
#   CHECK_EARLIER_CLIENT
#                      1 to include the read-only Node compatibility check. The hosted jobs check
#                      out the pinned client under build/earlier-client and verify its digest.
#   CHECK_FOLDER       where the private folder of the run goes (default: your home folder)
#   CHECK_BUILT        a folder made with "build", in place of the next ones
#   CHECK_HUB, CHECK_FLEET, CHECK_LIVE_TEST, CHECK_APK, CHECK_FOREIGN_APK, CHECK_DEX
#                      a program, app or test built before, instead of building it here
#
# What it does not show: a restart of the machine. It stops and starts the unit and kills the
# supervisor and a worker instead.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
part=${1:-}
fail() { echo "error: $1" >&2; exit 2; }
case "$part" in account|system|build) ;; *) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//' >&2; exit 64 ;; esac

[[ $part != build || -n ${2:-} ]] || fail 'Name the folder to build into.'

system=$(uname -s)
[[ $(id -u) != 0 ]] || fail 'Run this as yourself, not as root.'
[[ -n ${ANDROID_HOME:-} ]] &&
  [[ $part == build || -x $ANDROID_HOME/emulator/emulator && -x $ANDROID_HOME/platform-tools/adb ]] ||
  fail 'ANDROID_HOME does not name an Android SDK with an emulator and platform-tools.'
case "$(uname -m)" in x86_64) abi=x86_64 ;; arm64|aarch64) abi=arm64-v8a ;; *) fail 'This processor runs no emulator.' ;; esac
tag=google_apis
if [[ ${CHECK_AOSP:-} == 1 ]]; then tag=default; fi
[[ $part == build || -d $ANDROID_HOME/system-images/android-35/$tag/$abi ]] ||
  fail "Install the image system-images;android-35;$tag;$abi first."
for tool in node python3 jq zip; do command -v "$tool" >/dev/null || fail "$tool is missing."; done

if [[ -n ${CHECK_BUILT:-} ]]; then
  CHECK_HUB=$CHECK_BUILT/tether-hub CHECK_FLEET=$CHECK_BUILT/tether-fleet
  CHECK_APK=$CHECK_BUILT/app.apk CHECK_FOREIGN_APK=$CHECK_BUILT/foreign.apk CHECK_DEX=$CHECK_BUILT/agent.dex
fi

export CHECK_OUT=${CHECK_OUT:-$root/build/fleet-linux-worker}
mkdir -p "$CHECK_OUT"
if [[ $part == build ]]; then
  : # Needs nothing of the machine it will run on.
elif [[ $system == Linux ]]; then
  [[ -r /dev/kvm && -w /dev/kvm ]] || fail 'Your account may not open /dev/kvm. Add it to the group kvm.'
  export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
  if [[ $part == account ]]; then
    [[ $(loginctl show-user "$(id -un)" -p Linger 2>/dev/null) == Linger=yes ]] ||
      fail 'Run "sudo loginctl enable-linger $USER" first.'
    systemctl --user show-environment >/dev/null || fail 'No systemd user manager runs for your account.'
    units=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
    for unit in tether-hub tether-workers; do
      [[ ! -e $units/$unit.service ]] || fail "$units/$unit.service exists. This check does not touch it."
    done
  else
    sudo -n true || fail 'The system part needs sudo without a password.'
    command -v nft >/dev/null || [[ -x /usr/sbin/nft ]] || fail 'nft is missing.'
    for name in tether-hub tether-fleet; do
      ! getent passwd "$name" >/dev/null || fail "The account $name exists. This check does not touch it."
      ! sudo -n test -e "/var/lib/$name" || fail "/var/lib/$name exists. This check does not touch it."
      [[ ! -e /usr/local/bin/$name ]] || fail "/usr/local/bin/$name exists. This check does not touch it."
    done
    for unit in tether-hub tether-fleet-workers; do
      [[ ! -e /etc/systemd/system/$unit.service ]] || fail "The unit $unit exists. This check does not touch it."
    done
    ! sudo -n nft list table inet tether_fleet >/dev/null 2>&1 || fail 'The nftables table inet tether_fleet exists.'
  fi
else
  [[ -n ${TETHER_EMULATOR_AVD:-} && $part == account ]] ||
    fail 'Off Linux only the account part runs, inside Scripts/with-emulator.sh --no-boot.'
  export CHECK_TEST_NAMES=1 CHECK_SLOTS=${CHECK_SLOTS:-1}
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/fleet-check-build.XXXXXX")
trap 'rm -rf "$work"' EXIT

# --- Programs and apps ---

build() {
  # On a shared Mac builds take turns.
  if [[ $system == Darwin ]]; then (cd "$root/Core" && "$root/Scripts/heavy.sh" cargo "$@")
  else (cd "$root/Core" && cargo "$@"); fi
}
built() {
  # The path of a program cargo just built, from its JSON messages.
  jq -rs --arg name "$1" '[.[] | select(.executable != null and .target.name == $name) | .executable] | last // empty' "$work/cargo.json"
}
if [[ -z ${CHECK_HUB:-} || -z ${CHECK_FLEET:-} ]]; then
  build build --locked -j "${JOBS:-8}" -p tether-hub -p tether-fleet --bins \
    --message-format=json-render-diagnostics > "$work/cargo.json"
  CHECK_HUB=$(built tether-hub)
  CHECK_FLEET=$(built tether-fleet)
fi
if [[ $part == system && -z ${CHECK_LIVE_TEST:-} ]]; then
  build test --locked -j "${JOBS:-8}" --no-run -p tether-android-host --test live \
    --message-format=json-render-diagnostics > "$work/cargo.json"
  CHECK_LIVE_TEST=$(built live)
fi

# The builders take the newest build-tools and platform; with this folder they take those of the
# image. Falls back to whatever is there.
pinned=$work/sdk
mkdir -p "$pinned/build-tools" "$pinned/platforms"
if [[ -d $ANDROID_HOME/build-tools/35.0.0 && -d $ANDROID_HOME/platforms/android-35 ]]; then
  ln -s "$ANDROID_HOME/build-tools/35.0.0" "$pinned/build-tools/35.0.0"
  ln -s "$ANDROID_HOME/platforms/android-35" "$pinned/platforms/android-35"
else
  pinned=$ANDROID_HOME
fi
if [[ -z ${CHECK_DEX:-} ]]; then
  ANDROID_HOME=$pinned "$root/Scripts/build-android-agent.sh" >&2
  CHECK_DEX=$root/Packages/TetherAndroid/Agent/build/TetherAndroidAgent.dex
fi
if [[ -z ${CHECK_APK:-} ]]; then
  ANDROID_HOME=$pinned "$root/Tools/LakesideDemo/build-android.sh" "$work/app" >&2
  CHECK_APK=$work/app/LakesideDemo.apk
fi
if [[ -z ${CHECK_FOREIGN_APK:-} ]]; then
  # The same app with a library for 32-bit ARM alone, which no image of API 35 runs.
  foreign=armeabi-v7a
  tools=$(ls -1d "$pinned"/build-tools/*/ | sort -V | tail -n 1)
  mkdir -p "$work/foreign/lib/$foreign"
  echo 'not a program' > "$work/foreign/lib/$foreign/libexample.so"
  cp "$CHECK_APK" "$work/foreign/app.apk"
  (cd "$work/foreign" && zip -q -0 app.apk "lib/$foreign/libexample.so")
  "$tools/zipalign" -f -p 4 "$work/foreign/app.apk" "$work/foreign/aligned.apk"
  keytool=${JAVA_HOME:+$JAVA_HOME/bin/}keytool
  "$keytool" -genkeypair -keystore "$work/foreign/keystore" -storepass android -keypass android -alias key \
    -keyalg RSA -keysize 2048 -validity 1000 -dname 'CN=Android Debug,O=Android,C=US' >/dev/null 2>&1
  "$tools/apksigner" sign --ks "$work/foreign/keystore" --ks-pass pass:android --out "$work/foreign.apk" "$work/foreign/aligned.apk"
  CHECK_FOREIGN_APK=$work/foreign.apk
fi
if [[ $part == build ]]; then
  mkdir -p "$2"
  install -m 0755 "$CHECK_HUB" "$2/tether-hub"
  install -m 0755 "$CHECK_FLEET" "$2/tether-fleet"
  install -m 0644 "$CHECK_APK" "$2/app.apk"
  install -m 0644 "$CHECK_FOREIGN_APK" "$2/foreign.apk"
  install -m 0644 "$CHECK_DEX" "$2/agent.dex"
  exit
fi
export CHECK_HUB CHECK_FLEET CHECK_LIVE_TEST=${CHECK_LIVE_TEST:-} CHECK_APK CHECK_FOREIGN_APK CHECK_DEX

status=0
node "$here/check.mjs" "$part" || status=$?
if [[ $status != 0 && ${GITHUB_ACTIONS:-} == true ]]; then
  # What the workers and the emulators said when a step failed, already without tokens.
  while IFS= read -r file; do
    echo "::group::${file#"$CHECK_OUT/"}"
    tail -n 60 "$file" | cut -c1-600
    echo '::endgroup::'
  done < <(find "$CHECK_OUT/$part" -path '*/failed-*' -type f -size +0 ! -name '*.png' | sort)
fi
exit "$status"
