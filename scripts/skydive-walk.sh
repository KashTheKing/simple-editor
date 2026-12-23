#!/usr/bin/env bash
# The main flows of plans/mac-port/skydive-tests.md in the real app, without touching the desktop: the steps in
# scripts/mac/skydive_walk.txt are pressed and typed from inside a debug build (src/mac/walk.rs), found by the words on
# screen. The window opens behind yours, nothing is clicked or typed outside it, and the profile is a throw-away one.
#
#   scripts/skydive-walk.sh [--out DIR] [--steps FILE] [--exe FILE]      out: default dist/skydive/walk
#                                                                        (a new or empty folder: a run empties it)
#
# Leaves a picture of each step (NN-name.png: the case's number, 1280 wide, as a screenshot tool shrinks it) and checks
# every case with scripts/mac/skydive_check.py. Fails with the step that could not be done; FAIL.png and FAIL.txt show what was on screen.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
out=$root/dist/skydive/walk steps=$root/scripts/mac/skydive_walk.txt exe=''
while [ $# -gt 0 ]; do
  case "$1" in
    --out) mkdir -p "${2:?}"; out=$(cd "$2" && pwd) ;;
    --steps) steps=$(cd "$(dirname "${2:?}")" && pwd)/$(basename "$2") ;;
    --exe) exe=$(cd "$(dirname "${2:?}")" && pwd)/$(basename "$2") ;;
    *) echo "skydive-walk: unknown option $1" >&2; exit 1 ;;
  esac
  shift 2
done
if [ -z "$exe" ]; then
  . scripts/mac-env.sh
  cargo build
  exe=$(cargo metadata --format-version 1 --no-deps | sed 's/.*"target_directory":"\([^"]*\)".*/\1/')/debug/simple-editor
fi
# (only a debug build has the steps in it: a release build would open and wait)
LC_ALL=C grep -qaF SimpleEditor-Dev "$exe" || { echo "skydive-walk: $exe is no debug build" >&2; exit 1; }
scripts/skydive-media.sh "$out" > /dev/null
rm -f "$out"/*.png "$out"/FAIL.txt "$out"/probe.txt
mkdir -p "$out/profile/SimpleEditor-Dev"
echo '{"window_rect":[60,40,1280,800],"start_maximized":false}' > "$out/profile/SimpleEditor-Dev/settings.json"

cd "$out" # the steps name pictures and files relative to it
SE_BACKGROUND=1 SE_QUIET=1 APPDATA=$out/profile LOCALAPPDATA=$out/profile SE_MAC_PROBE_OUT=$out/probe.txt \
  SE_MAC_PROBE=@$steps "$exe" --size 1280x800 > app.log 2>&1 &
pid=$!
trap 'kill $pid 2> /dev/null || true' EXIT
for _ in $(seq 1 600); do kill -0 $pid 2> /dev/null || break; sleep 0.5; done
kill $pid 2> /dev/null && echo "skydive-walk: still running after 5 minutes" >&2
[ -s "$out/probe.txt" ] || { echo "skydive-walk: the app did not run, see $out/app.log" >&2; exit 1; }
for f in "$out"/*.png; do ffmpeg -v error -y -i "$f" -vf scale=1280:-1:flags=area "$f.small.png" && mv "$f.small.png" "$f"; done
if grep FAIL "$out/probe.txt" >&2; then exit 1; fi
[ "$steps" = "$root/scripts/mac/skydive_walk.txt" ] || exit 0
for n in $(seq 1 16); do
  kept=$out/out/case$n.sedit
  [ -f "$kept" ] || kept=$out/out/trip.sedit
  python3 "$root/scripts/mac/skydive_check.py" "$n" --dir "$out" --project "$kept"
done
