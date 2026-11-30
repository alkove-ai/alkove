#!/bin/bash
# the Alkove SDK's Swift sources into the plugin's own target (SwiftPM and CocoaPods alike), and for CocoaPods its XCFramework: ios/build.sh's when built, else the release's zip
set -euo pipefail
cd "$(dirname "$0")/.."
repo=..
# the release whose zip CocoaPods takes when ios/build.sh has not run: the one SwiftPM takes
version=$(sed -n 's/^let version = "\(.*\)"/\1/p' ios/alkove/Package.swift)
into=ios/alkove/Sources/alkove/Alkove
rm -rf "$into" && mkdir -p "$into"
cp "$repo"/ios/Sources/Alkove/*.swift "$into"/
rm -rf ios/vendor && mkdir -p ios/vendor
rm -rf ios/alkove/AlkoveFFI.xcframework
if [ -d "$repo/ios/build/AlkoveFFI.xcframework" ]; then
  cp -R "$repo/ios/build/AlkoveFFI.xcframework" ios/vendor/
  # SwiftPM too: the binary built beside these sources
  cp -R "$repo/ios/build/AlkoveFFI.xcframework" ios/alkove/
else
  curl -sSfL "https://github.com/alkove-ai/alkove/releases/download/v$version/AlkoveFFI.xcframework.zip" -o ios/vendor/AlkoveFFI.xcframework.zip
  unzip -q ios/vendor/AlkoveFFI.xcframework.zip -d ios/vendor && rm ios/vendor/AlkoveFFI.xcframework.zip
fi
echo "vendored $(ls "$into" | wc -l | tr -d ' ') Swift files and AlkoveFFI.xcframework"
