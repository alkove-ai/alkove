// swift-tools-version: 5.9

import Foundation
import PackageDescription

// the Alkove SDK's Swift sources are compiled into this target (scripts/vendor.sh): an `Alkove` module beside `alkove` would clash on a case-insensitive disk
// vendor.sh copies ios/build.sh's XCFramework here in the repository, so the sources and the binary match; else the release's zip
// ios/release.sh sets these two, as in the repository's Package.swift
let version = "0.6.0"
let checksum = "ad7eb966feaeb043c5c92d6cdc2b4819641e19b0194f8a836fe2d6ca8726e692"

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
