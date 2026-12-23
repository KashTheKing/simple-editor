#!/usr/bin/env bash
# macOS twin of release.ps1: build the macOS download into dist/ and print its size and SHA-256.
#   SimpleEditor-X.Y.Z-macos.dmg   one app for Apple silicon and Intel (about twice release.ps1's build time)
#
#   SIGN_ID="Developer ID Application: …" NOTARY_PROFILE=… scripts/release.sh     what to publish
#   scripts/release.sh [--arch arm64]                                             ad hoc: to try
#
# There is no macOS setup program: the disk image installs by a drag to Applications, Finder's Open With comes
# from Info.plist, and FFmpeg and the add-ons install inside the app (tools/se-setup/README.md).
#
# Publishing: attach the .dmg to the SAME GitHub release as simple-editor.exe. The Windows updater takes the
# newest release and looks for that name in it, so a release without it (this one's, or a helper's) must be made
# with `--latest=false`.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
arch=universal
if [ "${1:-}" = --arch ]; then arch=${2:?}; shift 2; fi
[ $# -eq 0 ] || { echo "release: unknown option $1" >&2; exit 1; }
"$root/scripts/bundle-mac.sh" --release --arch "$arch" --dmg
app="$root/dist/Simple Editor.app"
echo
if [ -z "${NOTARY_PROFILE:-}" ]; then
  echo "Not notarised: macOS refuses a downloaded copy until the user allows it in System Settings > Privacy & Security."
fi
spctl --assess --type execute --verbose=2 "$app" 2>&1 | sed 's/^/spctl: /' || true
echo "Size log: scripts/size.sh --bin \"dist/Simple Editor.app/Contents/MacOS/simple-editor\" --arch arm64 \"release X.Y.Z\" (and x64)"
