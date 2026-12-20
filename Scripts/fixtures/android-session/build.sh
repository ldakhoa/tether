#!/bin/bash
# Build once per isolated pair of jobs so both install the identical signed APK.
set -euo pipefail
umask 077
src="$(cd "$(dirname "$0")" && pwd)"
out="$1"
case "${2:-login}" in
    login) name=SessionProbe; package=sessionprobe ;;
    pulse) name=Pulse; package=pulse; src="$src/../fleet-input" ;;
    *) exit 64 ;;
esac
jar="$ANDROID_HOME/platforms/android-35/android.jar"
tools="$ANDROID_HOME/build-tools/35.0.0"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
sources=("$src/$name.java")
if [[ $name == SessionProbe ]]; then
    javac --release 11 -d "$tmp/check" "$src/ClipboardCheck.java" "$src/ClipboardCheckTest.java"
    java -cp "$tmp/check" dev.tether.sessionprobe.ClipboardCheckTest
    sources+=("$src/ClipboardCheck.java")
fi
javac --release 11 -classpath "$jar" -d "$tmp" "${sources[@]}"
# Include nested views in the fixture. Only this package was compiled in the new directory.
"$tools/d8" --min-api 28 --lib "$jar" --output "$tmp" "$tmp/dev/tether/$package/"*.class
"$tools/aapt2" link -I "$jar" --manifest "$src/AndroidManifest.xml" -o "$tmp/base.apk"
(cd "$tmp" && zip -q base.apk classes.dex)
keytool -genkeypair -keystore "$tmp/debug.p12" -storepass testonly -alias probe \
    -keyalg RSA -validity 1 -dname CN=Test
"$tools/apksigner" sign --ks "$tmp/debug.p12" --ks-pass pass:testonly --out "$out" "$tmp/base.apk"
"$tools/apksigner" verify "$out"
