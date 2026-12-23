#!/usr/bin/env bash
# Build "dist/Simple Editor.app" (and its DMG): the app, Info.plist, icon and signature.
#
#   scripts/bundle-mac.sh                            a dev build for this Mac: try Finder, the Dock, permissions
#   scripts/bundle-mac.sh --release --arch universal --dmg      what scripts/release.sh ships
#
#   --debug | --release      cargo profile (default: debug)
#   --arch arm64|x64|universal   default: this Mac's. Both need: rustup target add x86_64-apple-darwin
#   --bin FILE               bundle this binary instead of building
#   --dmg                    also dist/SimpleEditor-<version>-macos[-arm64|-x64].dmg
#   --hardened               the hardened runtime on an ad-hoc signature too (to try the entitlements)
#   --out DIR                default: dist
#
# Signing: ad hoc by default, which starts on this Mac; a downloaded copy has to be allowed in System Settings >
# Privacy & Security. macOS ties the camera, microphone and screen permissions to the signature: every ad-hoc build
# is a new app to it and asks again.
#   SIGN_ID="Developer ID Application: ..."   sign with it (hardened runtime, timestamp)
#   NOTARY_PROFILE=name                       and notarise + staple the app and the DMG. Make the profile once with
#                                             xcrun notarytool store-credentials
#   BUNDLE_ID=...                             another identifier (default com.kashtheking.simple-editor)
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
die() { echo "bundle-mac: $*" >&2; exit 1; }
[ "$(uname)" = Darwin ] || die "this runs on a Mac"
. scripts/mac-env.sh

profile=debug arch='' bin='' dmg='' hardened='' out="$root/dist"
while [ $# -gt 0 ]; do
  case "$1" in
    --debug | --release) profile=${1#--} ;;
    --arch) arch=${2:-}; shift ;;
    --bin) bin=${2:-}; [ -f "$bin" ] || die "no such file: $bin"; shift ;;
    --out) mkdir -p "${2:?}"; out=$(cd "$2" && pwd); shift ;;
    --dmg) dmg=1 ;;
    --hardened) hardened=1 ;;
    *) die "unknown option $1 (see the top of this file)" ;;
  esac
  shift
done
case "$(uname -m)" in arm64) native=arm64 ;; *) native=x64 ;; esac
[ -n "$arch" ] || arch=$native
case "$arch" in arm64 | x64) archs=$arch ;; universal) archs='arm64 x64' ;; *) die "--arch is arm64, x64 or universal" ;; esac
sign_id=${SIGN_ID:--} notary=${NOTARY_PROFILE:-}
[ -z "$notary" ] || [ "$sign_id" != - ] || die "NOTARY_PROFILE needs SIGN_ID: Apple notarises Developer ID signatures only"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)

work=$(mktemp -d "${TMPDIR:-/tmp}/se-bundle.XXXXXX")
trap 'rm -rf "$work"' EXIT

# --- the binary ---------------------------------------------------------------------------------------------------
if [ -z "$bin" ]; then
  target_dir=$(cargo metadata --format-version 1 --no-deps | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')
  built=()
  for a in $archs; do
    [ "$a" = arm64 ] && triple=aarch64-apple-darwin || triple=x86_64-apple-darwin
    if [ "$profile" = debug ] && [ "$a" = "$native" ]; then
      cargo build # the everyday build, with its everyday cache
      built+=("$target_dir/debug/simple-editor")
    else
      # An older macOS than Info.plist asks for, on purpose: built for 12 or newer, what `strip` leaves of a dylib does
      # not load on macOS 27 ("mis-aligned LINKEDIT string pool"), Rust's own macro crates first. Set only here: it
      # would rebuild the everyday build's dependencies.
      flags=''
      if [ "$profile" = release ]; then flags=--release && release_env "$root"; fi
      # shellcheck disable=SC2086
      MACOSX_DEPLOYMENT_TARGET=11.0 cargo build $flags --target "$triple"
      [ "$profile" = debug ] || no_home_in "$target_dir/$triple/release/simple-editor"
      built+=("$target_dir/$triple/$profile/simple-editor")
    fi
  done
  bin="$work/simple-editor"
  if [ ${#built[@]} -gt 1 ]; then lipo -create -output "$bin" "${built[@]}"; else cp "${built[0]}" "$bin"; fi
fi

# --- the bundle ---------------------------------------------------------------------------------------------------
app="$work/Simple Editor.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/licenses"
install -m 755 "$bin" "$app/Contents/MacOS/simple-editor"
cp assets/mac/AppIcon.icns assets/mac/Document.icns "$app/Contents/Resources/"
cp LICENSE "$app/Contents/Resources/licenses/SimpleEditor-MIT.txt"
cp assets/fonts/*.txt "$app/Contents/Resources/licenses/"
sed -e "s/@ID@/${BUNDLE_ID:-com.kashtheking.simple-editor}/" -e "s/@VERSION@/$version/" -e "s/@YEAR@/$(date +%Y)/" \
  assets/mac/Info.plist.in > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"
plutil -lint -s "$app/Contents/Info.plist" || die "Info.plist does not parse"
xattr -cr "$app"

# --- signature ----------------------------------------------------------------------------------------------------
sign=(codesign --force --sign "$sign_id" --entitlements assets/mac/entitlements.plist)
if [ "$sign_id" != - ]; then sign+=(--options runtime --timestamp); elif [ -n "$hardened" ]; then sign+=(--options runtime); fi
"${sign[@]}" "$app"
codesign --verify --strict --deep "$app"

notarise() { # $1 = the file to send, $2 = what gets the ticket
  xcrun notarytool submit "$1" --keychain-profile "$notary" --wait
  xcrun stapler staple "$2"
}
if [ -n "$notary" ]; then
  ditto -c -k --keepParent "$app" "$work/app.zip"
  notarise "$work/app.zip" "$app"
fi

mkdir -p "$out"
rm -rf "$out/Simple Editor.app"
ditto "$app" "$out/Simple Editor.app"
echo "$out/Simple Editor.app  $version ($(lipo -archs "$app/Contents/MacOS/simple-editor")), $([ "$sign_id" = - ] && echo 'ad hoc' || echo "$sign_id")"

# --- the disk image -----------------------------------------------------------------------------------------------
if [ -n "$dmg" ]; then
  name="SimpleEditor-$version-macos"
  case "$(lipo -archs "$app/Contents/MacOS/simple-editor")" in *' '*) ;; arm64) name+=-arm64 ;; *) name+=-x64 ;; esac
  stage="$work/stage"
  mkdir "$stage"
  mv "$app" "$stage/"
  ln -s /Applications "$stage/Applications"
  rm -f "$out/$name.dmg"
  hdiutil create -quiet -volname "Simple Editor $version" -srcfolder "$stage" -fs HFS+ -format ULFO "$out/$name.dmg"
  if [ "$sign_id" != - ]; then codesign --sign "$sign_id" --timestamp "$out/$name.dmg"; fi
  if [ -n "$notary" ]; then notarise "$out/$name.dmg" "$out/$name.dmg"; fi
  hdiutil verify -quiet "$out/$name.dmg"
  printf '%-34s %12s B  %s\n' "$name.dmg" "$(/usr/bin/stat -f %z "$out/$name.dmg")" "$(shasum -a 256 "$out/$name.dmg" | cut -d' ' -f1)"
fi
