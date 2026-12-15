#!/bin/bash
set -euo pipefail

source_dir="$(cd "$(dirname "$0")" && pwd)"
cd "$1"
flutter create --platforms=ios --no-pub --org dev.tether --project-name fieldtest sample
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
flutter build ios --simulator --debug --no-pub --no-codesign
