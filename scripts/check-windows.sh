#!/usr/bin/env bash
# Type-check the Windows build on a Mac (or Linux): every `#[cfg(windows)]` line, against the real `windows` crate.
#
#   scripts/check-windows.sh              the app
#   scripts/check-windows.sh --tests      the app and its tests
#   scripts/check-windows.sh <arguments>  anything else goes on to cargo check
#
# Needs once: rustup target add x86_64-pc-windows-gnu --toolchain 1.89
#
# No Windows SDK, no MinGW: `cargo check` never links, and the only thing it would compile for the target is Luau's
# C++ (mlua). The compiler and archiver it is given write empty files instead. So this proves that the code type-checks,
# not that it links or runs, and nothing built in this target folder is a program: it is one of its own,
# target/check-windows (or SE_CHECK_WINDOWS_TARGET).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
. scripts/mac-env.sh
triple=x86_64-pc-windows-gnu
export CARGO_TARGET_DIR=${SE_CHECK_WINDOWS_TARGET:-$root/target/check-windows}

if command -v rustup > /dev/null && ! rustup target list --installed | grep -qx "$triple"; then
  echo "check-windows: the target is missing: rustup target add $triple --toolchain ${RUSTUP_TOOLCHAIN:-1.89}" >&2
  exit 1
fi

fake=$CARGO_TARGET_DIR/no-cxx
mkdir -p "$fake"
cat > "$fake/cc" << 'SH'
#!/bin/sh
# an empty file where the build script expects an object
o=; p=; for a in "$@"; do [ "$p" = -o ] && o=$a; p=$a; done
[ -z "$o" ] || : > "$o"
SH
cat > "$fake/ar" << 'SH'
#!/bin/sh
# an empty archive
for a in "$@"; do case $a in *.a) printf '!<arch>\n' > "$a" ;; esac; done
SH
chmod +x "$fake/cc" "$fake/ar"
export CC_x86_64_pc_windows_gnu=$fake/cc CXX_x86_64_pc_windows_gnu=$fake/cc AR_x86_64_pc_windows_gnu=$fake/ar

cargo check --locked --target "$triple" "$@"
