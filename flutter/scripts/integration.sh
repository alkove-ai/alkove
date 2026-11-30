#!/bin/bash
# the example's integration test on a device: scripts/integration.sh android emulator-5554 | ios <simulator udid>; the microphone granted from the host as the test starts
set -euo pipefail
cd "$(dirname "$0")/../example"
platform=$1 device=$2
if [ "$platform" = android ]; then
  flutter build apk --profile --target-platform android-arm64 -t integration_test/plugin_integration_test.dart
  # flutter drive installs the app again: the grant follows until it holds
  ( while :; do adb -s "$device" shell pm grant ai.alkove.alkove_flutter_example android.permission.RECORD_AUDIO >/dev/null 2>&1; sleep 0.1; done ) &
  grant=$!
  trap 'kill $grant 2>/dev/null' EXIT
  flutter drive --profile -d "$device" --driver=test_driver/integration_test.dart --target=integration_test/plugin_integration_test.dart --use-application-binary=build/app/outputs/flutter-apk/app-profile.apk
else
  xcrun simctl boot "$device" 2>/dev/null || true
  # once, before the launch: iOS ends an app whose permissions change
  xcrun simctl privacy "$device" grant microphone ai.alkove.alkoveFlutterExample
  flutter test integration_test/plugin_integration_test.dart -d "$device"
fi
