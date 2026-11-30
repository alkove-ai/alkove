require "yaml"
require "fileutils"

pubspec = YAML.load_file(File.join(__dir__, "..", "pubspec.yaml"))
# Flutter links the plugin into the app: its real place tells the repository
here = File.realpath(__dir__)
vendor = File.join(here, "vendor")
repo = File.expand_path("../..", here)

# CocoaPods reads nothing outside the pod: inside the alkove repository, the Swift package's sources and ios/build.sh's XCFramework copied, as React Native's podspec does
if File.exist?(File.join(repo, "Package.swift")) && File.directory?(File.join(repo, "ios", "Sources", "Alkove"))
  FileUtils.mkdir_p(File.join(vendor, "Alkove"))
  FileUtils.rm_f(Dir[File.join(vendor, "Alkove", "*.swift")])
  FileUtils.cp(Dir[File.join(repo, "ios", "Sources", "Alkove", "*.swift")], File.join(vendor, "Alkove"))
  built = File.join(repo, "ios", "build", "AlkoveFFI.xcframework")
  if File.directory?(built)
    FileUtils.rm_rf(File.join(vendor, "AlkoveFFI.xcframework"))
    FileUtils.cp_r(built, vendor)
  end
end

Pod::Spec.new do |s|
  s.name             = "alkove_flutter"
  s.version          = pubspec["version"]
  s.summary          = pubspec["description"]
  s.homepage         = "https://alkove.ai"
  s.license          = { :file => "../LICENSE" }
  s.author           = { "Eddy Bordi" => "contact@alkove.ai" }
  s.source           = { :path => "." }
  s.source_files     = "alkove_flutter/Sources/alkove_flutter/**/*.swift", "vendor/Alkove/*.swift"
  s.resource_bundles = { "alkove_flutter_privacy" => ["alkove_flutter/Sources/alkove_flutter/PrivacyInfo.xcprivacy"] }
  s.vendored_frameworks = "vendor/AlkoveFFI.xcframework"
  s.frameworks       = "AVFoundation"
  s.dependency "Flutter"
  s.platform         = :ios, "15.0"
  s.pod_target_xcconfig = { "DEFINES_MODULE" => "YES" }
  s.swift_version    = "5.9"
end
