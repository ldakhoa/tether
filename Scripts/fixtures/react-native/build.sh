#!/bin/bash
set -euo pipefail

source_dir="$(cd "$(dirname "$0")" && pwd)"
scratch="$1"
platform="$2"
jobs="${JOBS:-4}"
cd "$scratch"
archive="$(npm pack --silent @react-native-community/template@0.85.3)"
echo "6a4589b114534d72c8580d555a59d3799000f6c5a1cd4258439b55f06181209f  $archive" | shasum -a 256 -c -
tar -xzf "$archive"
cd package/template
cp "$source_dir/App.tsx" .
# Keep the template's CLI and transpiler, omit its welcome screen and test tooling.
node <<'JS'
const manifest = require('./package.json');
for (const key of Object.keys(manifest.dependencies)) {
  if (!['react', 'react-native'].includes(key)) delete manifest.dependencies[key];
}
for (const key of Object.keys(manifest.devDependencies)) {
  if (!/^@(react-native|babel)/.test(key) || /eslint|jest|typescript/.test(key)) delete manifest.devDependencies[key];
}
require('fs').writeFileSync('package.json', JSON.stringify(manifest));
JS
npm install --ignore-scripts --no-audit --no-fund
case "$platform" in
    ios)
        cd ios
        mv _xcode.env .xcode.env
        sed -i '' 's/PRODUCT_BUNDLE_IDENTIFIER = "org.reactjs.native.example.*";/PRODUCT_BUNDLE_IDENTIFIER = dev.tether.fieldtest;/' HelloWorld.xcodeproj/project.pbxproj
        export RCT_USE_RN_DEP=1 RCT_USE_PREBUILT_RNCORE=1 COCOAPODS_DISABLE_STATS=true
        pod install
        EXTRA_PACKAGER_ARGS="--max-workers $jobs" xcodebuild -workspace HelloWorld.xcworkspace -scheme HelloWorld \
            -configuration Release -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' \
            -derivedDataPath "$scratch/dd" -jobs "$jobs" ARCHS=arm64 CODE_SIGNING_ALLOWED=NO build
        ;;
    android)
        # Gradle 9 removed IBM_SEMERU, still referenced by the template's resolver.
        sed -i '' 's/version("0.5.0")/version("1.0.0")/' node_modules/@react-native/gradle-plugin/settings.gradle.kts
        cd android
        sed -i '' 's/applicationId "com.helloworld"/applicationId "dev.tether.fieldtest"/' app/build.gradle
        export ANDROID_USER_HOME="$scratch/.android"
        ./gradlew --no-daemon --max-workers="$jobs" -Pandroid.builder.sdkDownload=false \
            -PreactNativeArchitectures=arm64-v8a :app:assembleRelease
        ;;
    *) exit 64 ;;
esac
