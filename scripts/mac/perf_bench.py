"""perf-bench.sh's body: see there."""
import argparse
import csv
import os
import pathlib
import shutil
import subprocess
import tempfile
import time

from se_app import DEV_EXE, REPO, App, Failed, ffmpeg, main, profile_dir

COLUMNS = ["sha", "label", "dropped", "published", "worst_gap_ms", "ui_p95_ms", "open_ms", "rss_mb"]
MEDIA = {  # as perf-bench.ps1's
    "1080p60.mp4": "-f lavfi -i testsrc2=s=1920x1080:r=60:d=30 -c:v libx264 -preset veryfast -crf 20 -pix_fmt yuv420p",
    "1440p60-120M.mp4": "-f lavfi -i testsrc2=s=2560x1440:r=60:d=15 -c:v libx264 -preset veryfast -b:v 120M -maxrate 120M -bufsize 60M -pix_fmt yuv420p",
    "overlay-png.mov": "-f lavfi -i testsrc2=s=1280x720:r=30:d=10 -vf format=rgba,colorchannelmixer=aa=0.6 -c:v png",
    "longgop-9min.mp4": "-f lavfi -i testsrc=s=1280x720:r=30:d=540 -c:v libx264 -preset ultrafast -crf 32 -g 900 -pix_fmt yuv420p",
}


def make_media(work):
    m = work / "media"
    m.mkdir(parents=True, exist_ok=True)
    for name, args in MEDIA.items():
        if not (m / name).is_file():
            part = m / f"part-{name}"
            ffmpeg(*args.split(), part)
            part.rename(m / name)
    return m


def build_project(app, media, path):
    """The stress project of perf-bench.ps1, over MCP."""
    app.call("project.new", {"width": 1920, "height": 1080, "fps": 60})
    a = [app.call("media.import", {"paths": [str(media / n)]})["asset_ids"][0] for n in MEDIA]
    end = time.monotonic() + 120  # probed in the background: a clip placed before that has no length to trim or slip
    while any(m["duration"] <= 0 for m in app.call("media.list")):
        if time.monotonic() > end:
            raise Failed("the test media never finished probing")
        time.sleep(0.25)
    app.call("timeline.add_clip", {"asset_id": a[0], "at": 0, "track": 0})
    app.call("timeline.add_clip", {"asset_id": a[1], "at": 30, "track": 0})
    app.call("timeline.add_clip", {"asset_id": a[2], "at": 0, "track": 1})
    g = app.call("timeline.add_clip", {"asset_id": a[3], "at": 45, "track": 0})["clip_ids"][0]
    app.call("timeline.trim", {"clip_id": g, "end": 65})
    app.call("timeline.slip", {"clip_ids": [g], "dsrc": 300})  # the clip starts 300 s into a long-GOP file
    n = app.call("timeline.add_clip", {"asset_id": a[0], "at": 65, "track": 0})["clip_ids"][0]
    app.call("timeline.trim", {"clip_id": n, "end": 75})
    app.call("timeline.nest", {"clip_ids": [n], "name": "nested"})
    app.call("project.save", {"path": str(path)})


def play(app, start, end, window):
    app.call("playback.seek", {"t": start})
    time.sleep(2)
    prev, t_prev, rows = app.call("playback.status"), start, []
    began = time.monotonic()
    app.call("playback.play")
    while True:
        time.sleep(window)
        s = app.call("playback.status")
        rows.append({
            "t0": round(t_prev, 1), "t1": round(s["time"], 1),
            "published": s["published_frames"] - prev["published_frames"], "dropped": s["dropped_frames"] - prev["dropped_frames"],
            "worst_gap_ms": round(s["worst_gap_ms"]), "decode_worst": round(s["decode_worst_ms"], 1), "ui_p95": round(s["ui_frame_p95_ms"], 1),
            "state": s["state"],
        })
        prev, t_prev = s, s["time"]
        stopped = not s["playing"] and s["state"] == "paused"
        if s["time"] >= end - 0.2 or stopped or time.monotonic() - began > (end - start) * 3 + 60:
            break
    app.call("playback.pause")
    return rows, time.monotonic() - began


def gate(cur, prev):
    bad = []
    if cur["dropped"] > 0:
        bad.append(f"dropped frames {cur['dropped']} > 0")
    if cur["worst_gap_ms"] > 50:
        bad.append(f"worst gap {cur['worst_gap_ms']} ms > 50")
    if prev:
        for m in ("dropped", "worst_gap_ms", "ui_p95_ms", "open_ms", "rss_mb"):
            if cur[m] > float(prev[m]) * 1.1:
                bad.append(f"{m} {cur[m]} is >10% worse than {prev[m]} ({prev['sha']})")
        if cur["published"] < float(prev["published"]) * 0.9:
            bad.append(f"published {cur['published']} is >10% below {prev['published']}")
    return bad


def run():
    p = argparse.ArgumentParser(prog="perf-bench.sh")
    p.add_argument("--synthetic", action="store_true")
    p.add_argument("--project", type=pathlib.Path)
    p.add_argument("--label")
    p.add_argument("--exe", type=pathlib.Path, default=DEV_EXE)  # rule: benchmark the dev build, never a release one
    p.add_argument("--port", type=int, default=7492)
    p.add_argument("--window", type=float, default=5)
    p.add_argument("--from", dest="start", type=float, default=0)
    p.add_argument("--to", type=float, default=0)
    p.add_argument("--settle", type=float, default=10)
    p.add_argument("--no-log", action="store_true")
    o = p.parse_args()
    if not o.synthetic and not (o.project and o.project.is_file()):
        raise Failed("pass --project <file.sedit> or --synthetic")
    if o.port == 7878:
        raise Failed("7878 is the live editor's port")
    if not o.exe.is_file():
        raise Failed(f"no {o.exe}: run cargo build")
    label = o.label or ("synthetic" if o.synthetic else o.project.stem)
    if not label.startswith("macos-"):
        label = f"macos-{label}"

    work = pathlib.Path(os.environ.get("SE_PERF_DIR") or pathlib.Path(tempfile.gettempdir()) / "se-perf")
    prof, out = work / f"prof-{label}", work / "out"
    shutil.rmtree(prof / "appdata", ignore_errors=True)  # no recovery state left by a killed run
    settings = profile_dir(o.exe, prof / "appdata")
    cache = profile_dir(o.exe, prof / "local") / "cache"
    for d in (settings, cache, out):
        d.mkdir(parents=True, exist_ok=True)
    if not o.synthetic:  # clones: no disk, and the user's files are never written
        for d in ("proxies", "html"):
            src = pathlib.Path.home() / "Library/Caches/SimpleEditor/cache" / d
            if src.is_dir() and not (cache / d).exists():
                subprocess.run(["/bin/cp", "-Rc", src, cache / d], check=False)
    settings.joinpath("settings.json").write_text(
        '{"mcp_enabled":true,"mcp_port":%d,"assistant_guard":false,"start_maximized":false,"gpu":true,"cache_mb":0,"buffer_before_play":true,"onboarded":true}' % o.port)
    proj = prof / "project.sedit"
    if o.synthetic:
        media = make_media(work)
    else:
        shutil.copy(o.project, proj)

    with App(o.exe, o.port, prof / "appdata", prof / "local") as app:
        app.wait_ready()
        if o.synthetic:
            build_project(app, media, proj)
        t = time.monotonic()
        app.call("project.open", {"path": str(proj)})
        app.wait_ready(seconds=300, every=0.05)
        open_ms = int((time.monotonic() - t) * 1000)  # open to interactive: the app answers again
        time.sleep(o.settle)  # let stills, thumbs and sources open like a user would
        end = o.to or (75 if o.synthetic else app.call("project.summary")["duration"])
        rows, wall = play(app, o.start, end, o.window)
        rss = app.rss_mb()

    with open(out / f"bench-{label}.csv", "w", newline="") as f:
        w = csv.DictWriter(f, rows[0].keys())
        w.writeheader()
        w.writerows(rows)
    sha = subprocess.run(["git", "-C", REPO, "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout.strip()
    cur = {
        "sha": sha, "label": label, "dropped": sum(r["dropped"] for r in rows), "published": sum(r["published"] for r in rows),
        "worst_gap_ms": max(r["worst_gap_ms"] for r in rows), "ui_p95_ms": max(r["ui_p95"] for r in rows), "open_ms": open_ms, "rss_mb": rss,
    }
    line = (f"[{label}] {o.start:.0f}-{end:.0f}s in {wall:.0f}s wall | published {cur['published']} dropped {cur['dropped']} | "
            f"worst gap {cur['worst_gap_ms']} ms | max ui p95 {cur['ui_p95_ms']} ms | open {open_ms} ms | RSS {rss} MB")
    print(line)
    with open(out / "bench-summary.txt", "a") as f:
        f.write(line + "\n")

    log = REPO / "perf_log.csv"
    prev = None
    if log.is_file():
        with open(log, newline="") as f:
            prev = next((r for r in reversed(list(csv.DictReader(f))) if r["label"] == label), None)
    if not o.no_log:
        new = not log.is_file()
        with open(log, "a") as f:
            f.write((",".join(COLUMNS) + "\n") * new + ",".join(str(cur[c]) for c in COLUMNS) + "\n")
    if not o.synthetic:
        return 0
    bad = gate(cur, prev)
    print("\n  ".join(["PERF GATE FAILED:", *bad]) if bad else "PERF GATE OK")
    return 1 if bad else 0


if __name__ == "__main__":
    main(run)
