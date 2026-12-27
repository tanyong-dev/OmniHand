#!/bin/bash
# Supply Zig's own MinGW runtime and linker for x86_64-pc-windows-gnu.
set -eu
args=()
for arg in "$@"; do
  case "$arg" in
    -Wl,-Bdynamic|-Wl,-Bstatic|-Wl,--high-entropy-va|-Wl,--nxcompat|-Wl,-O1|-fno-use-linker-plugin) ;;
    --target=x86_64-pc-windows-gnu|-lgcc|-lgcc_eh|-lgcc_s|-l:libpthread.a|-lmingw32|-lmingwex|-lmsvcrt|-nostdlib|-nodefaultlibs|-Wl,--disable-auto-image-base|-Wl,--dynamicbase|-Wl,--disable-auto-import) ;;
    *) args+=("$arg");;
  esac
done
exec zig cc -target x86_64-windows-gnu "${args[@]}" -lunwind
