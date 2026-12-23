#!/usr/bin/env bash
# Build the add-on programs that are ours for macOS, and the manifests that name them. The macOS twin of
# build-helper.ps1, build-sam2.ps1 and tools/demucs-helper/build.sh in one.
#
#   scripts/build-helpers-mac.sh [--arch arm64|x64|both] [se-html] [se-matte] [se-sam2] [demucs]     (default: all, both)
#
# Into dist/helpers-mac/ (git-ignored):
#   se-html-macos-<arch>, se-matte-macos-<arch>, se-sam2-macos-<arch>, se-demucs-macos-<arch>.tar.gz
#   library/bin/<se-html|bgremove|sam2|demucs>-mac-<arch>.json   what the app reads: url, size, sha256
#
# To publish:
#   1. SIGN_ID="Developer ID Application: …" scripts/build-helpers-mac.sh       (hashes are of the signed files: sign
#      first, and upload exactly these; without SIGN_ID the signature is ad hoc, which also starts on users' Macs:
#      the app downloads them with curl, so Gatekeeper is not asked)
#   2. upload each file to the release its manifest names (gh release upload se-html-v0.1.0 …). These releases exist
#      for the Windows files: never `--clobber` those. A new release is made with --latest=false, or the Windows
#      updater finds a "latest release" without simple-editor.exe
#   3. cp dist/helpers-mac/library/bin/*.json library/bin/, add a row for bgremove, sam2 and demucs to BUNDLED_MAC in
#      src/engine/library.rs, commit. The manifest on main is the switch: before it, the app says the add-on is
#      not available for macOS yet.
#
# To try an install before publishing: Settings > Library folder = a copy of library/ with the manifests, the "url"
# of each made relative ("bin/se-html-macos-arm64") and the files put there.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
. scripts/mac-env.sh
archs='arm64 x64' want=''
while [ $# -gt 0 ]; do
  case "$1" in
    --arch) case "$2" in both) ;; arm64 | x64) archs=$2 ;; *) echo "--arch is arm64, x64 or both" >&2; exit 1 ;; esac; shift ;;
    se-html | se-matte | se-sam2 | demucs) want="$want $1" ;;
    *) echo "build-helpers-mac: unknown option $1 (see the top of this file)" >&2; exit 1 ;;
  esac
  shift
done
[ -n "$want" ] || want='se-html se-matte se-sam2 demucs'
sign_id=${SIGN_ID:--}
out="$root/dist/helpers-mac"
release_env "$root"
mkdir -p "$out/library/bin"
triple() { [ "$1" = arm64 ] && echo aarch64-apple-darwin || echo x86_64-apple-darwin; }

sign() { # file, entitlements or nothing
  local a=(codesign --force --sign "$sign_id" --identifier "com.kashtheking.simple-editor.$(basename "$1" | sed 's/-macos-.*//')")
  [ "$sign_id" = - ] || a+=(--options runtime --timestamp)
  [ -z "${2:-}" ] || a+=(--entitlements "$2")
  "${a[@]}" "$1"
}

build() { # crate folder, program, arch, entitlements
  local dir="$root/tools/$1" t
  t=$(triple "$3")
  # 11.0 on purpose: see bundle-mac.sh. --ignore-rust-version: se-html's dependencies ask for a newer Rust than they need.
  (cd "$dir" && MACOSX_DEPLOYMENT_TARGET=11.0 cargo build --release --locked --ignore-rust-version --target "$t")
  cp "$(cd "$dir" && cargo metadata --format-version 1 --no-deps | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')/$t/release/$2" "$out/$2-macos-$3"
  no_home_in "$out/$2-macos-$3"
  sign "$out/$2-macos-$3" "${4:-}"
}

for w in $want; do
  case "$w" in
    se-html) for a in $archs; do build se-html se-html "$a"; done ;;
    se-matte) for a in $archs; do build se-matte se-matte "$a" assets/mac/helper-entitlements.plist; done ;;
    se-sam2) for a in $archs; do build sam2-helper se-sam2 "$a" assets/mac/helper-entitlements.plist; done ;;
    demucs)
      # shellcheck disable=SC2086
      SIGN_ID=$sign_id tools/demucs-helper/build-mac.sh "$root/target/demucs-helper" $archs > /dev/null
      for a in $archs; do cp "$root/target/demucs-helper/se-demucs-macos-$a.tar.gz" "$out/"; done ;;
  esac
  for a in $archs; do python3 scripts/mac/helper_manifest.py "$w" "$a" "$out"; done
done
