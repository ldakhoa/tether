#!/usr/bin/env bash
# Run as the account of the workers: the Android SDK on the distribution's own disk, and the
# libraries its emulator misses in a new distribution.
set -euo pipefail

export ANDROID_HOME=$HOME/android-sdk
tools=commandlinetools-linux-17093898_latest.zip
mkdir -p "$ANDROID_HOME/cmdline-tools"
curl -fsSLo "/tmp/$tools" "https://dl.google.com/android/repository/$tools"
echo "004febf4fc1c08a429c3a8bb9811ce5b48c69652  /tmp/$tools" | sha1sum --check --quiet
unzip -q "/tmp/$tools" -d "$ANDROID_HOME/cmdline-tools"
mv "$ANDROID_HOME/cmdline-tools/cmdline-tools" "$ANDROID_HOME/cmdline-tools/latest"
rm "/tmp/$tools"
sdkmanager=$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager
(yes 2>/dev/null || true) | "$sdkmanager" --licenses > /dev/null
"$sdkmanager" --install platform-tools emulator \
  'system-images;android-35;google_apis;x86_64' 'system-images;android-35;default;x86_64' |
  tr '\r' '\n' | grep -v '^\[' || true
test -s "$ANDROID_HOME/system-images/android-35/google_apis/x86_64/source.properties"
test -s "$ANDROID_HOME/system-images/android-35/default/x86_64/source.properties"

# The emulator with a window needs more than the one a worker starts, and `emulator -version` asks it.
missing() {
  local folder=$ANDROID_HOME/emulator
  LD_LIBRARY_PATH=$folder/lib64:$folder/lib64/qt/lib:$folder/lib64/gles_swiftshader \
    ldd "$folder/emulator" "$folder/qemu/linux-x86_64/qemu-system-x86_64" \
    "$folder/qemu/linux-x86_64/qemu-system-x86_64-headless" \
    "$ANDROID_HOME/platform-tools/adb" | awk '/not found/ {print $1}' | sort -u
}
echo "Libraries the emulator misses: $(missing | xargs)"
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
  libdbus-1-3 libfontconfig1 libgl1 libnss3 libpulse0 libx11-6 libxcb1 libxcomposite1 \
  libxcursor1 libxdamage1 libxext6 libxfixes3 libxi6 libxkbfile1 > /tmp/libraries.log 2>&1 ||
  { tail -n 30 /tmp/libraries.log; exit 1; }
left=$(missing | xargs)
[[ -z $left ]] || { echo "error: still missing: $left" >&2; exit 1; }
"$ANDROID_HOME/emulator/emulator" -accel-check
"$ANDROID_HOME/emulator/emulator" -version | head -n 1
df -h / | tail -n 1
