#!/usr/bin/env bash
# The sample media of plans/mac-port/skydive-tests.md, made with ffmpeg into dist/skydive/media/:
#
#   first.mp4    8 s, 1280x720, 30 fps, colour bars with a counter of seconds, a low tone
#   second.mp4   6 s, 1280x720, 30 fps, a moving pattern with its timecode, a higher tone
#   music.wav   20 s, stereo
#
#   scripts/skydive-media.sh [folder]        default: dist/skydive
#
# Also makes the empty folders the tests use: out/ (exports, projects) and profile/ (the app's settings: launched with
# it, the user's own stay untouched). profile/ and out/ are emptied, so a run starts as a first launch: the folder has to
# be new, empty, or one this script made before.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
dir=${1:-$root/dist/skydive}
command -v ffmpeg > /dev/null || { echo "skydive-media: needs ffmpeg (brew install ffmpeg)" >&2; exit 1; }
mkdir -p "$dir"
dir=$(cd "$dir" && pwd)
mark=$dir/.skydive # what is here may be deleted
case "$dir/" in "$root/dist/"*) touch "$mark" ;; esac
if [ ! -e "$mark" ] && [ -n "$(ls -A "$dir" | grep -vx .DS_Store)" ]; then
  echo "skydive-media: $dir holds other files, and a run empties its folder: give it a new one" >&2
  exit 1
fi
touch "$mark"
rm -rf "$dir/out" "$dir/profile"
mkdir -p "$dir/media" "$dir/out" "$dir/profile"
codec=libx264
ffmpeg -hide_banner -encoders 2> /dev/null | grep -q libx264 || codec=h264_videotoolbox
video() { # name, source, seconds, tone
  ffmpeg -v error -y -f lavfi -i "$2=size=1280x720:rate=30" -f lavfi -i "sine=frequency=$4:sample_rate=48000" -t "$3" \
    -c:v "$codec" -b:v 4M -pix_fmt yuv420p -c:a aac -ac 2 "$dir/media/$1"
}
video first.mp4 testsrc 8 220
video second.mp4 testsrc2 6 440
ffmpeg -v error -y -f lavfi -i "sine=frequency=330:sample_rate=48000" -t 20 -ac 2 "$dir/media/music.wav"
ls -l "$dir/media"
