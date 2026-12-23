"""docs-shots.sh's body: see there. Follows docs-shots.ps1 step by step, with the same demo media and project."""
import argparse
import fnmatch
import json
import pathlib
import re
import shutil
import subprocess
import tempfile
import time

from se_app import DEV_EXE, REPO, App, Failed, ffmpeg, main, profile_dir

W, H = 1600, 900
SETTLE = 1.5  # seconds after the last step, for thumbnails and the preview frame to arrive


def quoted(text):
    """The PowerShell string at the start of `text`: '…' or "…" ('' and `" inside)."""
    if text[0] == "'":
        m = re.match(r"'((?:[^']|'')*)'", text)
        return m[1].replace("''", "'"), m.end()
    m = re.match(r'"((?:[^"`]|`.)*)"', text)
    return re.sub(r"`(.)", r"\1", m[1]), m.end()


def field(row, name):
    m = re.search(rf"\b{name} = (?=['\"])", row)
    return quoted(row[m.end():])[0] if m else ""


def table(name, work):
    """`$<name> = @( … )` of docs-shots.ps1, one dict per row."""
    text = (REPO / "scripts/docs-shots.ps1").read_text()
    body = re.search(rf"^\${name} = @\((.*?)^\)", text, re.S | re.M)
    if not body:
        raise Failed(f"docs-shots.ps1 has no ${name} table")
    out = []
    for row in re.findall(r"^\s*@\{ (.+) \}\s*$", body[1], re.M):
        shot = {k: field(row, k) for k in ("name", "crop", "file", "setup", "settings")}
        shot["empty"] = "empty = $true" in row
        env = re.search(r"env = @\{(.*?)\}", row)
        shot["env"] = dict(re.findall(r"(\w+) = '([^']*)'", env[1])) if env else {}
        shot["steps"] = []
        at = row.find("steps = @(")
        if at >= 0:
            rest = row[at + len("steps = @("):].strip()
            while rest and rest[0] in "'\"":
                s, n = quoted(rest)
                shot["steps"].append(s.replace("$($Work -replace '\\\\', '/')", str(work)))
                rest = rest[n:].lstrip(", ")
        out.append(shot)
    return out


def fit():
    """Every shot is laid out for 1600x900 points. On a display with less room the app is zoomed out until they fit."""
    js = "ObjC.import('AppKit'); const f = $.NSScreen.mainScreen.visibleFrame.size; f.width + ' ' + f.height"
    out = subprocess.run(["/usr/bin/osascript", "-l", "JavaScript", "-e", js], capture_output=True, text=True).stdout.split()
    w, h = (float(v) for v in out) if len(out) == 2 else (W, H)
    return min(1.0, int(min(w / W, h / H) * 100) / 100)


class Shots:
    def __init__(self, o):
        self.o = o
        self.work = pathlib.Path(o.work)
        self.media, self.demo, self.ppm, self.go = (self.work / n for n in ("media", "demo.sedit", "shot.ppm", "go"))
        self.clips, self.transitions, self.assets = {}, {}, {}
        self.zoom = fit()
        self.size = [round(W * self.zoom), round(H * self.zoom)]
        self.version = re.search(r'^version = "(.+)"', (REPO / "Cargo.toml").read_text(), re.M)[1]

    # ---- the app ----
    def reset_profile(self, extra=""):
        d = profile_dir(self.o.exe, self.work / "profile")
        d.mkdir(parents=True, exist_ok=True)
        x, y = self.o.window.split(",")
        (d / "settings.json").write_text(
            '{"mcp_enabled": true, "mcp_port": %d, "onboarded": true, "last_seen_version": "%s", "theme": "dark", '
            '"palette": {"mode":"dark","background":[13,17,23],"panel":[22,27,34],"header":[33,38,45],"border":[48,54,61],'
            '"text":[230,237,243],"text_dim":[139,148,158]}, "bg_image": "", "ui_scale": %s, "window_rect": [%s, %s, %d, %d]%s}'
            % (self.o.port, self.version, self.zoom, x, y, *self.size, extra))
        shutil.rmtree(d / "autosave", ignore_errors=True)  # a killed run leaves one, and the next offers to recover it
        pathlib.Path(f"{self.demo}.lock").unlink(missing_ok=True)

    def start(self, args, env=None):
        app = App(self.o.exe, self.o.port, self.work / "profile", args=args, timeout=120, env={"SE_QUIET": "0", "SE_SCREENSHOT_WHEN": str(self.go), **(env or {})})
        try:
            app.wait_ready("project.summary")
        except BaseException:
            app.close()
            raise
        self.ready_at = time.monotonic()
        return app

    @staticmethod
    def wait_idle(app):
        """Background jobs (waveform peaks, probes) finished, so the jobs counter is not in the shot."""
        end = time.monotonic() + 60
        while app.call("jobs.list")["running"] > 0 and time.monotonic() < end:
            time.sleep(0.25)

    @staticmethod
    def pane_rect(app, pane):
        for p in app.call("layout.list")["panes"]:
            if p["name"] == pane and p.get("rect"):
                return p["rect"]
        raise Failed(f"panel '{pane}' is not on screen")

    def step(self, app, step):
        verb, _, rest = step.partition(" ")
        if verb == "page":
            app.call("layout.page", {"name": rest})
        elif verb == "seek":
            app.call("playback.seek", {"t": float(rest)})
        elif verb == "act":
            app.call("ui.action", {"id": rest})
        elif verb == "show":
            app.call("layout.surface", {"pane": rest, "force": True})
        elif verb == "open":
            name, _, at = rest.partition(" ")
            app.call("source.open", {"asset_id": self.assets[name], "seek": float(at or 0)})
        elif verb == "pick":
            app.call("library.select", {"ids": [self.assets[n] for n in rest.split(",")]})
        elif verb == "select":
            names = rest.split(",")
            app.call("selection.set", {
                "clip_ids": [self.clips[n] for n in names if n not in self.transitions],
                "transition_ids": [self.transitions[n] for n in names if n in self.transitions]})
        elif verb in ("click", "rclick", "dclick", "move"):
            m = re.match(r"(.+?) (-?[\d.]+) (-?[\d.]+)(?: (\S+))?$", rest)
            pane, x, y, mods = m[1], float(m[2]), float(m[3]), m[4]
            if pane != "@":
                r = self.pane_rect(app, pane)
                x, y = (r[2] if x < 0 else r[0]) + x, (r[3] if y < 0 else r[1]) + y
            app.call("ui.input", {"events": [{"type": verb, "x": x, "y": y, **({"mods": mods} if mods else {})}]})
        elif verb == "key":
            key, _, mods = rest.partition(" ")
            app.call("ui.input", {"events": [{"type": "key", "key": key, **({"mods": mods} if mods else {})}]})
        elif verb == "type":
            app.call("ui.input", {"events": [{"type": "text", "text": rest}]})
        elif verb == "tool":
            name, _, args = rest.partition(" ")
            app.call(name, json.loads(args or "{}"))
        elif verb == "wait":
            time.sleep(float(rest))
        else:
            raise Failed(f"unknown step '{step}'")

    def crop(self, app, crop):
        if not crop:
            return [0, 0, W, H]
        rects = [[float(v) for v in p.split(",")] if "," in p else self.pane_rect(app, p) for p in crop.split("+")]
        return [min(r[0] for r in rects), min(r[1] for r in rects), max(r[2] for r in rects), max(r[3] for r in rects)]

    # ---- demo media and project (docs-shots.ps1's New-DemoMedia and New-DemoProject) ----
    def make_media(self):
        m = self.media
        m.mkdir(parents=True)
        # only its media is needed: a slow check must not stop the shots
        env = {"APPDATA": str(self.work / "profile"), "LOCALAPPDATA": str(self.work / "profile"), "SE_BACKGROUND": "1", "SE_QUIET": "1"}
        subprocess.run([self.o.exe, "--selftest", self.work / "selftest"], env={**__import__("os").environ, **env}, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for f in ("logo.png", "test.mp4"):
            if not (self.work / "selftest" / f).is_file():
                raise Failed(f"--selftest made no {f}")
            shutil.copy(self.work / "selftest" / f, m)
        v = "-c:v libx264 -pix_fmt yuv420p -preset veryfast -crf 23 -c:a aac -shortest".split()
        for name, picture, sound, secs in [
            ("fractal.mp4", "mandelbrot=s=1280x720:r=30:start_scale=3:end_scale=0.3", "aevalsrc=0.4*sin(2*PI*196*t)*(0.5+0.5*sin(2*PI*0.5*t)):s=48000", 8),
            ("pattern.mp4", "testsrc2=s=1280x720:r=30", "sine=f=440:sample_rate=48000", 6),
            ("gradient.mp4", "gradients=s=1280x720:r=30:speed=0.03:c0=0x00b7c3:c1=0x1b1b1b:c2=0x5a2a82", "sine=f=330:sample_rate=48000", 6),
            ("bars.mp4", "smptehdbars=s=1280x720:r=30", "sine=f=1000:sample_rate=48000", 5),
        ]:
            ffmpeg("-f", "lavfi", "-i", picture, "-f", "lavfi", "-i", sound, "-t", secs, *v, m / name)
        ffmpeg("-f", "lavfi", "-i", r"aevalsrc=0.25*(sin(2*PI*261.6*t)+sin(2*PI*329.6*t)+sin(2*PI*392*t))*exp(-4*mod(t\,0.5)):s=48000:d=24", m / "music.wav")
        ffmpeg("-f", "lavfi", "-i", r"aevalsrc=0.6*sin(2*PI*180*t)*sin(2*PI*3*t)*gte(mod(t\,3)\,0.8):s=48000:d=12", m / "voice.wav")
        mute = ("-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo")
        ffmpeg("-f", "lavfi", "-i", "mandelbrot=s=1280x720:r=30:start_scale=2:end_scale=0.05", *mute, *mute, *mute, "-t", 12,
               *"-map 0 -map 1 -map 2 -map 3 -c:v libx264 -pix_fmt yuv420p -preset veryfast -crf 23 -c:a aac".split(),
               "-metadata:s:a:0", "handler_name=Game", "-metadata:s:a:1", "handler_name=Microphone", "-metadata:s:a:2", "handler_name=Music",
               "-metadata", "title=Fractal flight", m / "player.mp4")
        cover = self.work / "cover.png"
        ffmpeg("-f", "lavfi", "-i", "gradients=s=600x600:c0=0x00b7c3:c1=0x5a2a82:x0=0:y0=0:x1=600:y1=600,format=rgb24", "-frames:v", 1, cover)
        ffmpeg(*mute, "-i", cover, "-t", 90, *"-map 0 -map 1 -c:a aac -c:v png -disposition:v attached_pic".split(),
               "-metadata", "title=Night Drive", "-metadata", "artist=Demo Band", "-metadata", "album=Test Tones", m / "song.m4a")
        ffmpeg("-f", "lavfi", "-i", "testsrc2=s=1080x1920:r=30", *mute, "-t", 4, *v, m / "vertical.mp4")

    def make_project(self):
        self.reset_profile()
        with self.start(["--size", "{}x{}".format(*self.size)]) as app:
            c = app.call
            names = ["fractal.mp4", "pattern.mp4", "gradient.mp4", "bars.mp4", "music.wav", "voice.wav", "logo.png", "test.mp4", "song.m4a"]
            a = dict(zip(names, c("media.import", {"paths": [str(self.media / n) for n in names]})["asset_ids"]))
            self.assets = {n.split(".")[0]: i for n, i in a.items()}
            end = time.monotonic() + 60
            while any(m["kind"].lower() != "image" and m["duration"] <= 0 for m in c("media.list")):
                if time.monotonic() > end:
                    raise Failed("the demo media never finished probing")
                time.sleep(0.25)
            for asset, at, name in [("fractal.mp4", 0, "fractal"), ("pattern.mp4", 8, "pattern"), ("gradient.mp4", 14, "gradient"), ("bars.mp4", 20, "bars"), ("music.wav", 0, "music")]:
                ids = c("timeline.add_clip", {"asset_id": a[asset], "at": at})["clip_ids"]
                self.clips[name] = ids[0]
                if len(ids) > 1:
                    self.clips[f"{name}-a"] = ids[1]
            k = self.clips
            k["title"] = c("timeline.add_clip", {"text": "Simple Editor", "at": 1, "duration": 4})["clip_ids"][0]
            c("clip.set", {"clip_id": k["title"], "fields": {"name": "Title", "size": 110, "bold": True, "y": -190}})
            k["logo"] = c("timeline.add_clip", {"asset_id": a["logo.png"], "at": 15, "track": 1})["clip_ids"][0]
            self.transitions["xfade"] = c("timeline.add_transition", {"right_clip_id": k["pattern"], "kind": "CrossFade", "duration": 1})["transition_id"]
            seq = c("timeline.nest", {"clip_ids": [k.pop("bars"), k.pop("bars-a")], "name": "Bars sequence"})["sequence_id"]
            nested = [x["id"] for t in c("timeline.list")["tracks"] for x in t["clips"] if x.get("sequence") == seq]
            k["nest"], k["nest-a"] = nested[:2]  # video tracks are listed first, then the audio twin
            for t, n in [(3, "Intro"), (8, "B-roll"), (14, "Outro")]:
                c("markers.add", {"t": t, "name": n})
            c("subtitles.set", {"cues": [
                {"start": 1, "end": 3.5, "text": "Welcome to Simple Editor"},
                {"start": 4, "end": 7, "text": "Cut, trim and grade in one small app"},
                {"start": 9, "end": 12, "text": "Everything else is one right-click away"}]})
            for clip, prop, t, v in [("title", "Scale", 0, 0.6), ("title", "Scale", 1.5, 1.0), ("title", "Opacity", 0, 0), ("title", "Opacity", 0.8, 1),
                                     ("gradient", "Scale", 0, 1.0), ("gradient", "Scale", 6, 1.15)]:
                c("clip.keyframe", {"clip_id": k[clip], "property": prop, "t": t, "value": v})
            c("clip.add_effect", {"clip_id": k["gradient"], "kind": "Vignette"})
            bus = c("audio.add_bus", {"name": "Music"})["bus_id"]
            c("audio.route", {"clip_id": k["music"], "bus": bus})
            c("audio.filter_add", {"bus_id": bus, "kind": "Eq"})
            plan = [c("plan.add", {"title": t})["id"] for t in ("Rough cut", "Titles and captions", "Colour pass", "Export for YouTube and Shorts")]
            c("plan.set", {"id": plan[0], "done": True})
            c("playlist.create", {"name": "Road trip", "assets": [a["song.m4a"], a["music.wav"], a["voice.wav"]]})
            c("project.set", {"name": "Demo"})
            c("project.save", {"path": str(self.demo)})
            self.wait_idle(app)  # peaks and proxies land in the profile's cache, so every launch finds them

    # ---- the pictures ----
    def save(self, src, name, crop=None):
        # 256 colours: UI shots stay crisp and come out about a third of the size of a full-colour PNG
        out = self.o.out / f"{name}.png"
        cut = f"crop={crop[2] - crop[0]}:{crop[3] - crop[1]}:{crop[0]}:{crop[1]}," if crop else ""
        ffmpeg("-i", src, "-vf", f"{cut}split[a][b];[a]palettegen=stats_mode=full[p];[b][p]paletteuse", out)
        print(f"  {name:<28} {out.stat().st_size // 1024:>5} KB", flush=True)

    def take(self, shot):
        self.reset_profile(shot["settings"])
        for f in (self.ppm, self.go):
            f.unlink(missing_ok=True)
        args = ["--size", "{}x{}".format(*self.size), *([] if shot["empty"] else [self.demo]), "--screenshot", self.ppm]
        with self.start(args, shot["env"]) as app:
            self.wait_idle(app)
            if not shot["empty"]:
                self.step(app, "act zoom_fit")
                time.sleep(0.3)
            for s in shot["steps"]:
                self.step(app, s)
            time.sleep(SETTLE)
            time.sleep(max(0, 5.3 - (time.monotonic() - self.ready_at)))  # the startup toasts live 5 s
            crop = self.crop(app, shot["crop"])
            self.go.touch()
            end, last = time.monotonic() + 30, -1
            while True:
                size = self.ppm.stat().st_size if self.ppm.exists() else 0
                if size > 1000 and size == last:
                    break
                if time.monotonic() > end:
                    raise Failed("no screenshot within 30 s")
                last = size
                time.sleep(0.3)
        # the picture is in pixels, the crop in points
        with open(self.ppm, "rb") as f:
            w, h = (int(v) for v in f.read(32).split()[1:3])
        ppp = w / W
        if abs(h / H - ppp) > 0.01:
            raise Failed(f"the window is {w}x{h}, not {self.size[0]}x{self.size[1]} points: it was resized")
        self.save(self.ppm, shot["name"], [round(v * ppp) for v in crop])

    def take_player(self, shot):
        """The media player has no MCP: it saves its own window after 10 s and closes."""
        self.reset_profile()
        tmp = self.work / "player.png"
        tmp.unlink(missing_ok=True)
        env = {"SE_QUIET": "0", "SE_PLAYER_SHOT": f"{tmp}|10", "SE_PLAYER_SHOT_SETUP": shot["setup"]}
        with App(self.o.exe, self.o.port, self.work / "profile", args=[self.media / shot["file"]], env=env) as app:
            try:
                app.p.wait(60)
            except subprocess.TimeoutExpired:
                raise Failed("the player never closed") from None
        if not tmp.is_file():
            raise Failed("the player saved no picture")
        self.save(tmp, shot["name"])


def run():
    p = argparse.ArgumentParser(prog="docs-shots.sh")
    p.add_argument("--only", default="*", help="names, with wildcards, separated by commas")
    p.add_argument("--exe", type=pathlib.Path, default=DEV_EXE)
    p.add_argument("--port", type=int, default=7463)
    p.add_argument("--window", default="0,40")
    p.add_argument("--out", type=pathlib.Path, default=REPO / "website/static/img/tutorial/mac")
    p.add_argument("--work", default=pathlib.Path(tempfile.gettempdir()) / "se-docs-shots")
    p.add_argument("--list", action="store_true", help="print the shots and stop")
    o = p.parse_args()
    s = Shots(o)
    only = o.only.split(",")
    pick = [(t, r) for t in ("Shots", "PlayerShots") for r in table(t, s.work) if any(fnmatch.fnmatch(r["name"], g) for g in only)]
    if o.list:
        for t, r in pick:
            print(r["name"], r["file"] or r["crop"] or "(window)", r["steps"], sep="  ")
        return 0
    if not pick:
        raise Failed(f"no shot is called {o.only}")
    shutil.rmtree(s.work, ignore_errors=True)
    s.work.mkdir(parents=True)
    o.out.mkdir(parents=True, exist_ok=True)
    # a private copy: a rebuild while this runs must not change the app under it
    exe = s.work / "se-docs-shots"
    subprocess.run(["/bin/cp", "-c", o.exe, exe], check=True)
    o.exe = exe
    print("Making the demo media and project...", flush=True)
    s.make_media()
    s.make_project()
    print(f"Taking {len(pick)} screenshots into {o.out}", flush=True)
    failed = []
    for t, r in pick:
        try:
            (s.take_player if t == "PlayerShots" else s.take)(r)
        except (Failed, OSError, KeyError) as e:
            failed.append(r["name"])
            print(f"  {r['name']:<28} FAILED: {e}", flush=True)
    shutil.rmtree(s.work, ignore_errors=True)
    print("Now look at the images." if not failed else f"Failed: {', '.join(failed)}")
    return 1 if failed else 0


if __name__ == "__main__":
    main(run)
