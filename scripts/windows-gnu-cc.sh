#!/bin/bash
# cc-rs may append the Rust target triple, which Zig spells differently.
set -eu
args=()
for arg in "$@"; do
  if [[ "$arg" != --target=x86_64-pc-windows-gnu ]]; then args+=("$arg"); fi
done
exec zig cc -target x86_64-windows-gnu "${args[@]}"
