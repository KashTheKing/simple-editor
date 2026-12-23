"""Start the app in a scratch profile and drive it over its MCP server. Used by perf-bench.sh and docs-shots.sh."""
import json
import os
import pathlib
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request

REPO = pathlib.Path(__file__).resolve().parents[2]
DEV_EXE = REPO / "target/debug/simple-editor"


class Failed(Exception):
    pass


def ffmpeg(*args):
    """Run ffmpeg quietly; the message when it fails is ffmpeg's."""
    exe = shutil.which("ffmpeg") or next((p for p in ("/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg") if os.access(p, os.X_OK)), None)
    if not exe:
        raise Failed("ffmpeg is not on PATH")
    r = subprocess.run([exe, "-hide_banner", "-loglevel", "error", "-nostdin", "-y", *map(str, args)], stderr=subprocess.PIPE, text=True)
    if r.returncode:
        raise Failed(f"ffmpeg: {r.stderr.strip()}")


def port_busy(port):
    with socket.socket() as s:
        return s.connect_ex(("127.0.0.1", port)) == 0


def profile_dir(exe, base):
    """The settings folder inside APPDATA / LOCALAPPDATA: a dev build keeps its own beside the release's."""
    return pathlib.Path(base) / ("SimpleEditor-Dev" if is_dev(exe) else "SimpleEditor")


def is_dev(exe):
    """Which profile this binary uses (`settings::APP_DIR`). Its text is in the binary."""
    data = pathlib.Path(exe).read_bytes()
    return b"SimpleEditor-Dev" in data


class App:
    """One running instance. `close()` ends it by PID; use it as a context manager."""

    def __init__(self, exe, port, appdata, localappdata=None, args=(), env=None, timeout=300):
        if port_busy(port):
            raise Failed(f"port {port} is in use: pass --port with a free one")
        self.port, self.timeout = port, timeout
        e = dict(os.environ, APPDATA=str(appdata), LOCALAPPDATA=str(localappdata or appdata), SE_BACKGROUND="1", SE_QUIET="1")
        e.update(env or {})
        self.p = subprocess.Popen([str(exe), *map(str, args)], env=e, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()

    def close(self):
        if self.p.poll() is None:
            self.p.kill()
        self.p.wait()

    def call(self, tool, args=None, timeout=None):
        body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args or {}}}).encode()
        req = urllib.request.Request(f"http://127.0.0.1:{self.port}/mcp", body, {"Content-Type": "application/json"})
        with urllib.request.urlopen(req, timeout=timeout or self.timeout) as r:
            answer = json.load(r)
        if "error" in answer:
            raise Failed(f"{tool}: {answer['error'].get('message')}")
        text = answer["result"]["content"][0]["text"]
        if answer["result"].get("isError"):
            raise Failed(f"{tool}: {text}")
        try:
            return json.loads(text)
        except ValueError:
            return text

    def wait_ready(self, tool="playback.status", seconds=60, every=0.25):
        """Until the app answers."""
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if self.p.poll() is not None:
                raise Failed(f"the app ended while starting (code {self.p.returncode})")
            try:
                self.call(tool, timeout=5)
                return
            except (OSError, urllib.error.URLError, Failed):
                time.sleep(every)
        raise Failed(f"the app gave no answer on port {self.port} in {seconds} s")

    def rss_mb(self):
        out = subprocess.run(["/bin/ps", "-o", "rss=", "-p", str(self.p.pid)], capture_output=True, text=True).stdout
        return int(out.strip() or 0) // 1024


def main(run):
    try:
        sys.exit(run())
    except Failed as e:
        sys.exit(f"{pathlib.Path(sys.argv[0]).stem}: {e}")
