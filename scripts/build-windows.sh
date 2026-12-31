#!/bin/bash
set -eu
cd "$(dirname "$0")/.."
command -v zig >/dev/null || { echo '需要 Zig 和 Rust x86_64-pc-windows-gnu target' >&2; exit 1; }
export PATH="$PWD/scripts:$PATH"
export CC_x86_64_pc_windows_gnu="$PWD/scripts/windows-gnu-cc.sh"
export AR_x86_64_pc_windows_gnu="zig ar"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="$PWD/scripts/windows-gnu-linker.sh"
# Keep absolute Cargo paths out of published binaries, including homes with spaces.
export CARGO_ENCODED_RUSTFLAGS=$'-Clink-self-contained=no\x1f-Cstrip=symbols\x1f'"--remap-path-prefix=$HOME=/build"
cargo build --locked --release --target x86_64-pc-windows-gnu --bin device-agent --bin device-desk
