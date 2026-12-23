#!/usr/bin/env bash
# macOS twin of size.ps1: build the release binary and log its size in size_log.csv, compared with the last row of
# the same kind of Mac. A Mac row's note starts with "macos-arm64:" or "macos-x64:", so it is never measured
# against a Windows one (size.ps1 leaves those rows out too).
#
#   scripts/size.sh [--arch arm64|x64] [--bin FILE] [note]
#
# A growth over 64 KB without a note gets a warning; nothing fails here (agents.md, "Size gate"). --bin measures a
# binary that is there already (one slice of the universal one release.sh made).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
. scripts/mac-env.sh
arch=$([ "$(uname -m)" = arm64 ] && echo arm64 || echo x64) bin='' note=''
while [ $# -gt 0 ]; do
  case "$1" in
    --arch) arch=$2; shift ;;
    --bin) bin=$2; shift ;;
    -*) echo "size: unknown option $1" >&2; exit 1 ;;
    *) note=$1 ;;
  esac
  shift
done
case "$arch" in arm64) triple=aarch64-apple-darwin slice=arm64 ;; x64) triple=x86_64-apple-darwin slice=x86_64 ;; *) echo "size: --arch is arm64 or x64" >&2; exit 1 ;; esac
if [ -z "$bin" ]; then
  release_env "$root" # as bundle-mac.sh builds it
  MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release --target "$triple"
  bin=$(cargo metadata --format-version 1 --no-deps | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')/$triple/release/simple-editor
fi
case "$(lipo -archs "$bin")" in
  "$slice") bytes=$(/usr/bin/stat -f %z "$bin") ;;
  *' '*) bytes=$(lipo -detailed_info "$bin" | awk -v a="$slice" '$1 == "architecture" { on = $2 == a } on && $1 == "size" { print $2 }') ;;
  *) echo "size: $bin is not for $arch" >&2; exit 1 ;;
esac
sha=$(git rev-parse --short HEAD)
prev=$(grep -E "^[0-9a-f]+,[0-9]+,\"?macos-$arch:" size_log.csv | tail -1 | cut -d, -f2 || true)
echo "$sha,$bytes,\"macos-$arch: ${note//\"/\"\"}\"" >> size_log.csv
echo "simple-editor (macos-$arch): $bytes bytes ($(awk "BEGIN { printf \"%.2f\", $bytes / 1048576 }") MB) [$sha]"
if [ -n "$prev" ]; then
  delta=$((bytes - prev))
  printf 'delta vs the last macos-%s row: %+d bytes\n' "$arch" "$delta"
  if [ "$delta" -gt 65536 ] && [ -z "$note" ]; then
    echo "warning: more than 64 KB bigger and no note says why: the release PR's body should" >&2
  fi
else
  echo "(no earlier macos-$arch row in size_log.csv)"
fi
