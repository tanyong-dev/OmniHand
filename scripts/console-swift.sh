# Shared by the app and local UI tests.
sdk=$(xcrun --show-sdk-path)
# Some command-line tool installations omit the SwiftUI macros used by SDK 27.
if [[ -d "$(dirname "$sdk")/MacOSX26.sdk" ]]; then sdk="$(dirname "$sdk")/MacOSX26.sdk"; fi
flags=(-sdk "$sdk" -swift-version 5 -target "$(uname -m)-apple-macosx14.0" -module-cache-path "$PWD/target/swift-cache")
