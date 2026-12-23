#!/usr/bin/env bash
# macOS twin of library-index.ps1: rebuild library/index.json and library/thumbs/*.jpg from the files under library/.
#
#   scripts/library-index.sh               index.json only: seconds. The same bytes as on Windows (the Rust test
#                                          library_index_matches_files writes it on both)
#   scripts/library-index.sh --thumbs      and the thumbnails, with the app's own renderers (the GL driver, a
#                                          Chromium browser, the LUT sampler) and ffmpeg
#   scripts/library-index.sh --thumbs id…  only these, e.g. html-toast effects-glow
#
# The published thumbnails are made on Windows. A Mac draws text with other fonts, so remaking them all here gives a
# large diff for no reason: name the new ones.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
. scripts/mac-env.sh
thumbs=''
if [ "${1:-}" = --thumbs ]; then thumbs=1; shift; fi
[ $# -eq 0 ] || [ -n "$thumbs" ] || { echo "library-index: unknown option $1 (see the top of this file)" >&2; exit 1; }

if [ -z "$thumbs" ]; then
  SE_LIBRARY_WRITE=1 cargo test library_index_matches_files -- --nocapture
  git --no-pager diff --stat -- library/index.json
  exit
fi

command -v ffmpeg > /dev/null || { echo "library-index: ffmpeg is not on PATH" >&2; exit 1; }
shots=$(mktemp -d "${TMPDIR:-/tmp}/se-library-thumbs.XXXXXX")
trap 'rm -rf "$shots"' EXIT
# luts-<id>.png (library_lut_thumbs); html-<id>.png, icons-<id>.png (library_html_thumbs, through the browser);
# effects-<id>.png, transitions-<id>.png (library_shaders_compile_and_draw_on_the_real_driver)
SE_LIBRARY_WRITE=1 SE_THUMBS="$shots" cargo test library_ -- --include-ignored --test-threads=1 --nocapture ||
  { echo "library-index: library tests failed: fix the files they name, then run this again" >&2; exit 1; }

mkdir -p library/thumbs
n=0
for png in "$shots"/*.png; do
  name=$(basename "$png" .png)
  [[ $name =~ ^(effects|transitions|luts|html|icons)-[a-z0-9-]+$ ]] || continue
  if [ $# -gt 0 ]; then case " $* " in *" $name "*) ;; *) continue ;; esac; fi
  # flatten any transparency onto dark grey, 240 px wide, even height
  ffmpeg -v error -nostdin -y -i "$png" -frames:v 1 -q:v 4 -filter_complex \
    "[0]scale=240:-2,split[a][b];[a]drawbox=c=0x303030:t=fill[bg];[bg][b]overlay=format=auto" "library/thumbs/$name.jpg"
  n=$((n + 1))
done
echo "index.json written; $n thumbnails in library/thumbs"
