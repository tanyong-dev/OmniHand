#!/bin/bash
set -eu
cd "$(dirname "$0")/.."
command -v zig >/dev/null || { echo '需要 Zig 和 Rust x86_64-pc-windows-gnu target' >&2; exit 1; }
export PATH="$PWD/scripts:$PATH"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="$PWD/scripts/windows-gnu-linker.sh"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C link-self-contained=no -C strip=symbols"
cargo build --locked --release --target x86_64-pc-windows-gnu --bin device-agent --bin device-desk
