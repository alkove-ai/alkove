// swift-tools-version: 5.9

import Foundation
import PackageDescription

// the Alkove SDK's Swift sources are compiled into this target (scripts/vendor.sh): an `Alkove` module beside `alkove` would clash on a case-insensitive disk
// vendor.sh copies ios/build.sh's XCFramework here in the repository, so the sources and the binary match; else the release's zip
// ios/release.sh sets these two, as in the repository's Package.swift
let version = "0.6.4"
let checksum = "f4f507c655d3d3dff45d5832dfb0c745f8bba6d455384e08ec0fdd74d64ca3ff"

let local = "AlkoveFFI.xcframework"
let ffi: Target = FileManager.default.fileExists(atPath: Context.packageDirectory + "/" + local)
  ? .binaryTarget(name: "AlkoveFFI", path: local)
  : .binaryTarget(
    name: "AlkoveFFI",
    url: "https://github.com/alkove-ai/alkove/releases/download/v\(version)/AlkoveFFI.xcframework.zip",
    checksum: checksum
  )

let package = Package(
  name: "alkove",
  platforms: [.iOS("15.0")],
  products: [.library(name: "alkove", targets: ["alkove"])],
  dependencies: [
    .package(name: "FlutterFramework", path: "../FlutterFramework")
  ],
  targets: [
    ffi,
    .target(
      name: "alkove",
      dependencies: [
        "AlkoveFFI",
        .product(name: "FlutterFramework", package: "FlutterFramework"),
      ],
      resources: [.process("PrivacyInfo.xcprivacy")]
    ),
  ]
)
