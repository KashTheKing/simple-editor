#!/usr/bin/env python3
"""Checks one case of plans/mac-port/skydive-tests.md from the files it left, without the app.

    python3 scripts/mac/skydive_check.py CASE [--dir dist/skydive] [--project FILE]

CASE is the number in the document. Prints PASS, or FAIL with what was found; the exit code says the same.
--project: another project file than out/trip.sedit (scripts/skydive-walk.sh keeps one per case)."""
import argparse, json, pathlib, subprocess, sys

root = pathlib.Path(__file__).resolve().parents[2]
ap = argparse.ArgumentParser()
ap.add_argument("case", type=int)
ap.add_argument("--dir", type=pathlib.Path, default=root / "dist/skydive")
ap.add_argument("--project", type=pathlib.Path)
a = ap.parse_args()
out = a.dir / "out"

FIRST, SECOND = "first.mp4", "second.mp4"
CUT = [(FIRST, 0, 6), (SECOND, 6, 6)]
TRIMMED = [(FIRST, 0, 6), (SECOND, 6, 4)]


def project():
    return json.loads((a.project or out / "trip.sedit").read_text())


def track(p, name):
    return next((t for t in p["tracks"] if t["name"] == name), {"clips": [], "transitions": []})


def clips(p, name):
    """(name, start, length) of a track's clips, in order; a frame is 0.033 s."""
    return sorted(((c["name"], round(c["start"], 2), round(c["duration"], 2)) for c in track(p, name)["clips"]), key=lambda c: c[1])


def same(what, got, want):
    if got != want:
        sys.exit(f"FAIL case {a.case}: {what} is {got}, expected {want}")


def both(p, want):
    same("V1", clips(p, "V1"), want)
    same("A1", clips(p, "A1"), want)  # the sound went along


def music(p):
    m = [c for t in p["tracks"] for c in t["clips"] if c["name"] == "music.wav"]
    same("music", [(m0["start"], round(m0["duration"], 2), round(m0["volume"]["value"], 3), m0["fade_out"]) for m0 in m], [(0, 10, 0.251, 2)])


def title(p):
    same("titles", [c["text"]["text"] for t in p["tracks"] for c in t["clips"] if c.get("text")], ["Hello Skydive"])


def fade(p):
    same("transitions on V1", [(t["kind"], t["duration"]) for t in track(p, "V1")["transitions"]], [("CrossFade", 0.5)])


def finished(p):
    both(p, TRIMMED), music(p), title(p), fade(p)


def probe(f):
    r = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "stream=codec_type,codec_name,width,height:format=duration", "-of", "json", f],
                       capture_output=True, text=True)
    return json.loads(r.stdout) if r.returncode == 0 else sys.exit(f"FAIL case {a.case}: {f}: {r.stderr.strip()}")


def exported():
    j = probe(out / "trip-final.mp4")
    same("streams", sorted((s["codec_type"], s.get("width"), s.get("height")) for s in j["streams"]), [("audio", None, None), ("video", 1280, 720)])
    if abs(float(j["format"]["duration"]) - 10) > 0.07:
        sys.exit(f"FAIL case {a.case}: {j['format']['duration']} s long, expected 10")


def kept():
    files = [json.loads(f.read_text()) for f in (a.dir / "profile").glob("*/settings.json")]
    same("keep_controls", [j.get("keep_controls") for j in files], [True])


def imported():
    same("library", sorted(pathlib.Path(x["path"]).name for x in project()["assets"]), [FIRST, "music.wav", SECOND])


def no_leftovers():
    same("files of the cancelled export", sorted(f.name for f in out.glob("long*")), [])


cases = {
    1: kept,
    2: imported,
    3: lambda: both(project(), [(FIRST, 0, 8), (SECOND, 8, 6)]),
    4: lambda: both(project(), CUT),
    5: lambda: both(project(), TRIMMED),
    6: lambda: both(project(), [(SECOND, 0, 4), (FIRST, 4, 6)]),
    7: lambda: (both(project(), TRIMMED), music(project())),
    8: lambda: title(project()),
    9: lambda: finished(project()),
    10: lambda: finished(project()),
    11: lambda: finished(project()),
    12: exported,
    13: lambda: finished(project()),
    14: lambda: finished(project()),
    15: no_leftovers,
    16: lambda: finished(project()),
}
if a.case not in cases:
    sys.exit(f"no case {a.case}")
cases[a.case]()
print(f"PASS case {a.case}")
