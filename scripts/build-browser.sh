#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export COPYFILE_DISABLE=1 PATH="$PWD/scripts:$PATH" CARGO_TARGET_DIR="$PWD/target"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="$PWD/scripts/windows-gnu-linker.sh"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C link-self-contained=no -C strip=symbols"
cargo build --manifest-path extensions/browser/Cargo.toml --target x86_64-pc-windows-gnu --locked --release
out="$PWD/target/packages/device-lab.browser"
mkdir -p "$out"
cp "$CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/browser.exe" "$out/browser.exe"
hash=$(shasum -a 256 "$out/browser.exe" | cut -d' ' -f1)
sed "s/@DIGEST@/$hash/" extensions/browser/extension.toml > "$out/extension.toml"
shasum -a 256 "$out/extension.toml"
