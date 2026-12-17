#!/bin/bash
set -euo pipefail

source_dir="$(cd "$(dirname "$0")" && pwd)"
platform="${2:-ios}"
cd "$1"
flutter create --platforms="$platform" --no-pub --org dev.tether --project-name fieldtest sample
cd sample
cp "$source_dir/main.dart" lib/main.dart
cat >pubspec.yaml <<'EOF'
name: fieldtest
version: 1.0.0+1
publish_to: none
environment:
  sdk: ^3.8.0
dependencies:
  flutter:
    sdk: flutter
flutter:
  uses-material-design: true
EOF
flutter pub get
if [[ $platform == android ]]; then
    export ANDROID_USER_HOME="$PWD/.android"
    mkdir -p "$ANDROID_USER_HOME"
    printf '\norg.gradle.workers.max=%s\norg.gradle.daemon=false\nandroid.builder.sdkDownload=false\n' "${JOBS:-4}" >> android/gradle.properties
    if [[ -n ${FLOW_ANDROID_NDK:-} ]]; then
        [[ $FLOW_ANDROID_NDK =~ ^[0-9]+[.][0-9]+[.][0-9]+$ ]] || exit 64
        sed -i '' "s/ndkVersion = flutter.ndkVersion/ndkVersion = \"$FLOW_ANDROID_NDK\"/" android/app/build.gradle.kts
    fi
    flutter build apk --debug --no-pub --target-platform android-arm64
else
    flutter build ios --simulator --debug --no-pub --no-codesign
fi
