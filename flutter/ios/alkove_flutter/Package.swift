// swift-tools-version: 5.9

import Foundation
import PackageDescription

let here = URL(fileURLWithPath: Context.packageDirectory).resolvingSymlinksInPath()
// inside the alkove repository: its own Swift package, else the published one
let repo = here.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
let alkove: Package.Dependency = FileManager.default.fileExists(atPath: repo.appendingPathComponent("ios/Sources/Alkove").path)
  ? .package(name: "alkove", path: repo.path)
  : .package(url: "https://github.com/alkove-ai/alkove", from: "0.6.0")

let package = Package(
  name: "alkove_flutter",
  platforms: [.iOS("15.0")],
  products: [.library(name: "alkove-flutter", targets: ["alkove_flutter"])],
  dependencies: [
    alkove,
    .package(name: "FlutterFramework", path: "../FlutterFramework"),
  ],
  targets: [
    .target(
      name: "alkove_flutter",
      dependencies: [
        .product(name: "Alkove", package: "alkove"),
        .product(name: "FlutterFramework", package: "FlutterFramework"),
      ],
      resources: [.process("PrivacyInfo.xcprivacy")]
    )
  ]
)
