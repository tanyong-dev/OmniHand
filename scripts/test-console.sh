#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export COPYFILE_DISABLE=1 PYTHONDONTWRITEBYTECODE=1
source scripts/console-swift.sh
cargo build --locked --release --bins
swiftc "${flags[@]}" -parse-as-library platform/macos/{Assist,Channel,Console,ConsoleBridge,Devices,Discovery,Extensions,Performance,PreviewInput,Runner,SSH,Video,Tools}.swift tests/ConsoleTest.swift -o target/release/console-test
python3 tests/console_smoke.py target/release
python3 tests/mcp_lab_smoke.py target/release
python3 tests/parallel_smoke.py target/release
