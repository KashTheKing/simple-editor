#!/usr/bin/env bash
# macOS twin of docs-shots.ps1: the docs site's screenshots from a Mac build. The list of shots is read out of
# docs-shots.ps1 ($Shots and $PlayerShots), so there is one list: add or change a shot there.
#
#   scripts/docs-shots.sh                         every shot, into website/static/img/tutorial/mac/
#   scripts/docs-shots.sh --only 'timeline*,library'
#   scripts/docs-shots.sh --out DIR --exe FILE --port N --window x,y (points, where the window opens behind yours)
#
# The published pictures show the Windows app and stay as they are: these go into a mac/ folder beside them, for pages
# that show both. Everything runs in a throw-away profile; each shot is its own launch, driven over MCP, saved by the
# app itself (`--screenshot` + SE_SCREENSHOT_WHEN: no Screen Recording permission), and the windows never take focus.
# Needs cargo, ffmpeg and python3 (command line tools). Look at the images afterwards.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
. scripts/mac-env.sh
case " $* " in *' --exe '*) ;; *) cargo build ;; esac
PYTHONPATH="$root/scripts/mac" PYTHONDONTWRITEBYTECODE=1 exec python3 "$root/scripts/mac/docs_shots.py" "$@"
