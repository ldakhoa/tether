#!/bin/bash
# Builds Lakeside, the made-up booking app from the landing page's hero, for Android emulators,
# without Gradle or any downloaded dependency: aapt2 compiles the resources and the two photos and
# packs house-rules.html as an asset, javac and d8 compile the framework-only Java sources, and
# apksigner signs the APK with the Android debug key (~/.android/debug.keystore, or a throwaway
# one made in the output folder). The APK is debuggable, like the Gradle project's debug build
# (Tools/LakesideDemo/Android/build.gradle), which builds the same app from the same files.
#
#   Tools/LakesideDemo/build-android.sh [output folder]
#
# Prints the path of the .apk. The output folder defaults to Tools/LakesideDemo/build/android,
# which Tools/LakesideDemo/.gitignore keeps out of the repository.
#
# Needs an Android SDK with a platform (android-29 or newer) and build-tools (ANDROID_HOME,
# ANDROID_SDK_ROOT or ~/Library/Android/sdk) and a JDK 17 or newer (JAVA_HOME, Android Studio's
# bundled runtime or Homebrew's openjdk).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
output="${1:-$here/build/android}"
min_sdk=29
target_sdk=35

sdk=""
for candidate in "${ANDROID_HOME:-}" "${ANDROID_SDK_ROOT:-}" "$HOME/Library/Android/sdk"; do
    if [[ -n "$candidate" && -d "$candidate/platforms" && -d "$candidate/build-tools" ]]; then
        sdk="$candidate"
        break
    fi
done
if [[ -z "$sdk" ]]; then
    echo "error: no Android SDK found (ANDROID_HOME, ANDROID_SDK_ROOT, ~/Library/Android/sdk)." >&2
    exit 1
fi

android_jar="$(ls -1 "$sdk"/platforms/android-*/android.jar 2>/dev/null | sort -V | tail -n 1 || true)"
build_tools="$(ls -1d "$sdk"/build-tools/*/ 2>/dev/null | sort -V | tail -n 1 || true)"
build_tools="${build_tools%/}"
for tool in aapt2 d8 zipalign apksigner; do
    if [[ -z "$build_tools" || ! -x "$build_tools/$tool" ]]; then
        echo "error: no build-tools with $tool in $sdk/build-tools." >&2
        exit 1
    fi
done
if [[ -z "$android_jar" ]]; then
    echo "error: no platform in $sdk/platforms." >&2
    exit 1
fi
platform_level="$(basename "$(dirname "$android_jar")")"
platform_level="${platform_level#android-}"
if [[ "$platform_level" =~ ^[0-9]+$ ]] && (( platform_level < min_sdk )); then
    echo "error: the newest platform in $sdk/platforms is android-$platform_level; Lakeside needs android-$min_sdk or newer." >&2
    exit 1
fi

java_major() {
    "$1/bin/java" -version 2>&1 | awk -F '"' '/version/ { split($2, part, "."); print part[1]; exit }'
}
java_home=""
for candidate in \
    "${JAVA_HOME:-}" \
    "/Applications/Android Studio.app/Contents/jbr/Contents/Home" \
    /opt/homebrew/opt/openjdk@21 \
    /opt/homebrew/opt/openjdk@17 \
    /opt/homebrew/opt/openjdk \
    /Library/Java/JavaVirtualMachines/*/Contents/Home; do
    if [[ -n "$candidate" && -x "$candidate/bin/javac" ]]; then
        major="$(java_major "$candidate" || true)"
        if [[ "$major" =~ ^[0-9]+$ ]] && (( major >= 17 )); then
            java_home="$candidate"
            break
        fi
    fi
done
if [[ -z "$java_home" ]]; then
    echo "error: no JDK 17 or newer found (JAVA_HOME, Android Studio, Homebrew openjdk)." >&2
    exit 1
fi
export JAVA_HOME="$java_home"
export PATH="$java_home/bin:$PATH"

work="$output/work"
rm -rf "$work"
mkdir -p "$work/res/drawable-nodpi" "$work/assets" "$work/gen" "$work/classes" "$work/dex"
cp -R "$here/Android/res/." "$work/res/"
cp "$here/Assets/cabin.webp" "$here/Assets/lake.webp" "$work/res/drawable-nodpi/"
cp "$here/Assets/house-rules.html" "$work/assets/"
# The manifest leaves the package to Gradle's namespace; aapt2 needs it in the file.
sed 's|<manifest xmlns:android="http://schemas.android.com/apk/res/android"|& package="com.example.lakeside"|' \
    "$here/Android/AndroidManifest.xml" > "$work/AndroidManifest.xml"

"$build_tools/aapt2" compile --dir "$work/res" -o "$work/resources.zip"
"$build_tools/aapt2" link \
    -I "$android_jar" \
    --manifest "$work/AndroidManifest.xml" \
    -A "$work/assets" \
    --debug-mode \
    --min-sdk-version "$min_sdk" \
    --target-sdk-version "$target_sdk" \
    --version-code 1 \
    --version-name 1.0 \
    --java "$work/gen" \
    -o "$work/unsigned.apk" \
    "$work/resources.zip"

sources=()
while IFS= read -r -d '' source; do sources+=("$source"); done \
    < <(find "$here/Android/src" "$work/gen" -name '*.java' -print0)
javac \
    --release 11 \
    -encoding UTF-8 \
    -Xlint:all,-deprecation \
    -Werror \
    -cp "$android_jar" \
    -d "$work/classes" \
    "${sources[@]}"

classes=()
while IFS= read -r -d '' class; do classes+=("$class"); done \
    < <(find "$work/classes" -name '*.class' -print0)
"$build_tools/d8" \
    --release \
    --min-api "$min_sdk" \
    --lib "$android_jar" \
    --output "$work/dex" \
    "${classes[@]}"

cp "$work/unsigned.apk" "$work/with-code.apk"
(cd "$work/dex" && zip -q -X "$work/with-code.apk" classes.dex)
"$build_tools/zipalign" -f -p 4 "$work/with-code.apk" "$work/aligned.apk"

keystore="${LAKESIDE_KEYSTORE:-$HOME/.android/debug.keystore}"
if [[ ! -f "$keystore" ]]; then
    keystore="$output/debug.keystore"
    if [[ ! -f "$keystore" ]]; then
        keytool -genkeypair -keystore "$keystore" -storepass android -keypass android \
            -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 \
            -dname "CN=Android Debug,O=Android,C=US" >/dev/null 2>&1
    fi
fi

apk="$output/LakesideDemo.apk"
"$build_tools/apksigner" sign \
    --ks "$keystore" \
    --ks-pass pass:android \
    --ks-key-alias androiddebugkey \
    --key-pass pass:android \
    --out "$apk" \
    "$work/aligned.apk"
"$build_tools/apksigner" verify "$apk"
rm -f "$apk.idsig"
echo "$apk"
