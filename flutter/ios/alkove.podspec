require "yaml"

pubspec = YAML.load_file(File.join(__dir__, "..", "pubspec.yaml"))

# the Alkove SDK's sources and XCFramework, put in place by scripts/vendor.sh
Pod::Spec.new do |s|
  s.name             = "alkove"
  s.version          = pubspec["version"]
  s.summary          = pubspec["description"]
  s.homepage         = "https://alkove.ai"
  s.license          = { :file => "../LICENSE" }
  s.author           = { "Eddy Bordi" => "contact@alkove.ai" }
  s.source           = { :path => "." }
  s.source_files     = "alkove/Sources/alkove/**/*.swift"
  s.resource_bundles = { "alkove_privacy" => ["alkove/Sources/alkove/PrivacyInfo.xcprivacy"] }
  s.vendored_frameworks = "vendor/AlkoveFFI.xcframework"
  s.frameworks       = "AVFoundation"
  s.dependency "Flutter"
  s.platform         = :ios, "15.0"
  s.pod_target_xcconfig = { "DEFINES_MODULE" => "YES" }
  s.swift_version    = "5.9"
end
