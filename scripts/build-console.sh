#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export COPYFILE_DISABLE=1
export CARGO_TARGET_DIR="$PWD/target"
cargo build --locked --release --bin device-lab
mkdir -p bin target/swift-cache
stage=$(mktemp -d "$PWD/target/console.XXXXXX")
trap 'rm -rf "$stage"' EXIT
app="$stage/OmniHand.app"
c="$app/Contents"
mkdir -p "$c/MacOS" "$c/Resources" "$stage/DeviceLab.iconset"
cp platform/macos/Info.plist "$c/"
plutil -lint "$c/Info.plist"
cp target/release/device-lab "$c/MacOS/"
source scripts/console-swift.sh
swiftc "${flags[@]}" platform/macos/assets/Icon.swift -o "$stage/Draw"
"$stage/Draw" "$stage/DeviceLab.iconset"
iconutil -c icns "$stage/DeviceLab.iconset" -o "$c/Resources/DeviceLab.icns"
swiftc "${flags[@]}" -parse-as-library -O platform/macos/*.swift -o "$c/MacOS/DeviceLab"
codesign --force --sign - "$c/MacOS/device-lab"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
test -z "$(find "$app" \( -name '._*' -o -name .DS_Store \) -print)"
out="${DEVICE_LAB_OUTPUT:-$PWD/bin}"
mkdir -p "$out"
dest="$out/OmniHand.app"
if [[ -e "$dest" ]]; then
  test "$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$dest/Contents/Info.plist")" = com.devicelab.local.console
  mv "$dest" "$stage/old.app"
fi
mv "$app" "$dest" || { mv "$stage/old.app" "$dest"; exit 1; }
echo "$dest"
