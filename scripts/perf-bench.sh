#!/usr/bin/env bash
# macOS twin of perf-bench.ps1: isolated playback benchmark. Never touches the user's profile, caches or editor.
#   scripts/perf-bench.sh --synthetic                          the gate: an ffmpeg testsrc stress project
#   scripts/perf-bench.sh --project X.sedit --label before     a COPY of a real project (no gate)
# Options: --exe FILE (default: the dev build), --port N, --window S, --from S, --to S, --settle S, --no-log.
#
# Runs the app in a scratch profile (SE_BACKGROUND=1, own MCP port), plays, writes per-window CSV and a summary
# line to $TMPDIR/se-perf/out, appends a row to perf_log.csv (sha,label,dropped,published,worst_gap_ms,ui_p95_ms,
# open_ms,rss_mb), then ends that instance by PID. The label gets "macos-" in front, so a Mac is only ever compared
# with a Mac. --synthetic exits 1 when dropped > 0, worst gap > 50 ms, or a metric is > 10% worse than the last row
# with the same label.
#
# On a laptop the display's rate changes what "published" means: compare runs made on the same display.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
PYTHONPATH="$root/scripts/mac" PYTHONDONTWRITEBYTECODE=1 exec python3 "$root/scripts/mac/perf_bench.py" "$@"
