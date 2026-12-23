#!/usr/bin/env bash
# macOS twin of launch-bench.ps1: launch to first paint, timed from outside, the same way for any app: start the
# process, watch its window's pixels every few ms, stop when the middle shows the picture (the test clip is
# colourful) or, without a file, when anything is drawn.
#
#   scripts/launch-bench.sh --exe target/debug/simple-editor --file clip.mp4 --runs 7
#   scripts/launch-bench.sh --quicktime --file clip.mp4 --runs 7       QuickTime Player, to compare
#   scripts/launch-bench.sh --exe target/debug/simple-editor           no file: the editor's start-up
#
# Reading the pixels needs the terminal's Screen Recording permission; without it only the window's time is measured
# (it never asks). Our app runs in a scratch profile with SE_BACKGROUND=1; it may be a bundle's Contents/MacOS binary.
# QuickTime Player opens behind the other windows and is refused while it already runs. All of them are ended by PID.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/se-launch-bench.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
xcrun swiftc -O -o "$tmp/launch-bench" "$root/scripts/mac/launch_bench.swift"
args=()
for a in "$@"; do
  if [ "$a" = --quicktime ]; then args+=(--app com.apple.QuickTimePlayerX); else args+=("$a"); fi
done
"$tmp/launch-bench" ${args[@]+"${args[@]}"}
