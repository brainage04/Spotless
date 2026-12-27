#!/usr/bin/env python3
"""Measures the GTK app and the Compose trial on the same library, one after the other in turn, in a session of their own.

usage: bench.py --gtk BIN --compose BIN --library DIR --out DIR [--rounds 7]    see run.sh
"""

import argparse
import datetime
import hashlib
import json
import os
import re
import signal
import statistics
import subprocess
import time

from session import HEIGHT, WIDTH, Session, SwayIpc, WindowWatcher

TICK = os.sysconf("SC_CLK_TCK")
SETTLED = 1.5  # seconds without a change of the picture
IDLE_WAIT, IDLE_SECONDS, PLAY_SECONDS = 5, 10, 15
WHEEL_CLICKS, WHEEL_RATE = 300, 30
PLAYLIST = "Everything"
MPRIS = ["--dest", "org.mpris.MediaPlayer2.spotless", "--object-path", "/org/mpris/MediaPlayer2"]


def log(*parts):
    print(time.strftime("%H:%M:%S"), *parts, flush=True)


# ---- processes ------------------------------------------------------------

def tree(pid):
    pids = [pid]
    for p in pids:
        for task in os.listdir(f"/proc/{p}/task"):
            pids += [int(c) for c in open(f"/proc/{p}/task/{task}/children").read().split()]
    return pids


def memory(pid):
    total = {"Rss": 0, "Pss": 0, "Private_Dirty": 0}
    for p in tree(pid):
        for line in open(f"/proc/{p}/smaps_rollup"):
            key = line.split(":")[0]
            if key in total:
                total[key] += int(line.split()[1])
    return {f"{k.lower()}_mib": round(v / 1024, 1) for k, v in total.items()}


def cpu_seconds(pid):
    def ticks(p):
        fields = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()
        return int(fields[11]) + int(fields[12])
    return sum(ticks(p) for p in tree(pid)) / TICK


class Cpu:
    """Processor time of the app, and of the compositor with its X server, over a `with` block."""

    def __init__(self, app, session):
        self.pids = {"app": app.pid, "compositor": session.procs[-1].pid}

    def __enter__(self):
        self.start, self.before = time.monotonic(), {k: cpu_seconds(p) for k, p in self.pids.items()}
        return self

    def __exit__(self, *_):
        self.wall = time.monotonic() - self.start
        self.used = {k: round(cpu_seconds(p) - self.before[k], 2) for k, p in self.pids.items()}

    def percent(self):
        return {k: round(v / self.wall * 100, 2) for k, v in self.used.items()}


# ---- apps -----------------------------------------------------------------

class App:
    def __init__(self, session, home, command):
        self.session, self.home, self.command = session, home, command
        os.makedirs(home, exist_ok=True)

    def launch(self, log_path):
        self.log = log_path
        self.proc = subprocess.Popen(self.command, env={**self.session.env(self.home), **self.variables()}, stdout=open(log_path, "w"),
                                     stderr=subprocess.STDOUT, start_new_session=True)

    def variables(self):
        return {}

    @property
    def pid(self):
        return self.proc.pid

    def check(self):
        if self.proc.poll() is not None:
            raise RuntimeError(f"{self.name} ended with {self.proc.returncode}, see {self.log}")

    def media(self, method):
        """A media key, as the desktop sends it."""
        subprocess.run(["gdbus", "call", "--session", *MPRIS, "--method", f"org.mpris.MediaPlayer2.Player.{method}"], env=self.session.env(),
                       check=True, capture_output=True, timeout=10)

    def status(self):
        out = subprocess.run(["gdbus", "call", "--session", *MPRIS, "--method", "org.freedesktop.DBus.Properties.GetAll",
                              "org.mpris.MediaPlayer2.Player"], env=self.session.env(), check=True, capture_output=True, text=True, timeout=10).stdout
        return {"playing": "'Playing'" in out, "title": re.search(r"'xesam:title': <['\"](.*?)['\"]>", out).group(1), "art": "mpris:artUrl" in out,
                "position_s": int(re.search(r"'Position': <(?:int64 )?(\d+)>", out).group(1)) / 1e6}

    def quit(self):
        """Quits like the user would; whether it ended, since a hang is a result too."""
        self.action("quit")
        try:
            self.proc.wait(20)
        except subprocess.TimeoutExpired:
            self.kill()
            return {"ended": False}
        if self.proc.returncode:
            raise RuntimeError(f"{self.name} ended with {self.proc.returncode}, see {self.log}")
        return {"ended": True}

    def kill(self):
        if self.proc.poll() is None:
            os.killpg(self.proc.pid, signal.SIGKILL)
            self.proc.wait()


class Gtk(App):
    name = "gtk"
    scan_file = ".cache/spotless/library.json"

    def __init__(self, session, home, binary, library):
        super().__init__(session, home, [binary, "--library", library])
        os.makedirs(f"{home}/.config/spotless", exist_ok=True)
        with open(f"{home}/.config/spotless/config.toml", "w") as f:
            f.write(f'library_path = "{library}"\ndownloader = false\nsetup_done = true\n')

    def variables(self):
        return {"GDK_BACKEND": os.environ.get("BENCH_GDK", "wayland")}

    def action(self, name, argument=None):
        parameter = f"[<'{argument}'>]" if argument else "[]"
        subprocess.run(["gdbus", "call", "--session", "--dest", "io.github.brainage04.Spotless", "--object-path", "/io/github/brainage04/Spotless",
                        "--method", "org.gtk.Actions.Activate", name, parameter, "{}"], env=self.session.env(), check=True, capture_output=True, timeout=10)


class Compose(App):
    name = "compose"
    scan_file = ".local/state/spotless-compose/library-index.bin"

    def __init__(self, session, home, binary, library, libraries):
        super().__init__(session, home, [binary, "--library", library])
        self.libraries = libraries
        self.pipe = f"{home}/control"
        if not os.path.exists(self.pipe):
            os.mkfifo(self.pipe)

    def variables(self):
        return {"SPOTLESS_CONTROL_FIFO": self.pipe, "LD_LIBRARY_PATH": self.libraries}

    def launch(self, log_path):
        super().launch(log_path)
        # Open for both directions: never blocks, and the app's end stays open between commands.
        self.commands = os.fdopen(os.open(self.pipe, os.O_RDWR), "w")

    def quit(self):
        try:
            return super().quit()
        finally:
            self.commands.close()

    def action(self, name, argument=None):
        self.commands.write(f"{name} {argument or ''}".strip() + "\n")
        self.commands.flush()


class ComposeJpeg(Compose):
    name = "compose_jpeg"

    def variables(self):
        return {**super().variables(), "SPOTLESS_BENCH_JPEG": "1"}


# ---- measurements ---------------------------------------------------------

def shows_something(picture):
    body = picture.split(b"\n", 3)[3]
    return len(body.translate(None, bytes(range(70)))) / len(body) > 0.002


def start(app, watcher, log_path, wait_for=None):
    """Seconds from launch to the window, the first content and the last change of the picture."""
    if wait_for and os.path.exists(wait_for):
        os.remove(wait_for)
    app.session.pointer.move_to(WIDTH // 2, 2)
    began = time.monotonic()
    app.launch(log_path)
    first = scanned = picture = changed = None
    while time.monotonic() - began < 90:
        app.check()
        new = hashlib.sha1(pixels := app.session.pixels()).digest()
        now = time.monotonic()
        if first is None and shows_something(pixels):
            first = now
        if wait_for and scanned is None and os.path.exists(wait_for):
            scanned = now
        if new != picture:
            picture, changed = new, now
        elif first and now - changed > SETTLED and (scanned or not wait_for):
            result = {"window_s": watcher.first("new", began) - began, "first_content_s": first - began, "settled_s": changed - began}
            if scanned:
                result["scanned_s"] = scanned - began
            return {k: round(v, 3) for k, v in result.items()}
    raise RuntimeError(f"{app.name} did not settle, see {log_path}")


def wheel(session):
    """Turns the wheel over the track list."""
    session.pointer.move_to(WIDTH // 2, HEIGHT // 2)
    time.sleep(0.5)
    began = time.monotonic()
    for i in range(WHEEL_CLICKS):
        session.pointer.wheel()
        time.sleep(max(0, began + (i + 1) / WHEEL_RATE - time.monotonic()))
    time.sleep(1)


def picture_changed(session, act):
    before = session.pixels()
    act()
    return session.pixels() != before


def whole_run(app, session, watcher, folder, pictures):
    result = {"started_at": datetime.datetime.now().astimezone().isoformat(timespec="seconds"), "load": os.getloadavg()[0]}
    result["start"] = start(app, watcher, f"{folder}/{app.name}.log")
    tree_info = SwayIpc(session.swaysock).send(4)
    def focused(node):
        if node.get("focused"):
            return node
        for child in node["nodes"] + node["floating_nodes"]:
            found = focused(child)
            if found:
                return found
    window = focused(tree_info)
    result["window"] = {k: window.get(k) for k in ("shell", "name", "rect")}
    if (window["rect"]["width"], window["rect"]["height"]) != (WIDTH, HEIGHT):
        raise RuntimeError(f"wrong window size: {result['window']}")
    time.sleep(IDLE_WAIT)
    result["idle_memory"] = memory(app.pid)
    with Cpu(app, session) as cpu:
        time.sleep(IDLE_SECONDS)
    result["idle_cpu_percent"] = cpu.percent()
    if pictures:
        session.screenshot(f"{pictures}/{app.name}-start.png")

    app.action("navigate", f"playlist:{PLAYLIST}")
    time.sleep(3)
    app.action("play-route", f"playlist:{PLAYLIST}")
    time.sleep(5)
    if not session.makes_sound():
        raise RuntimeError(f"{app.name} makes no sound")
    with Cpu(app, session) as cpu:
        time.sleep(PLAY_SECONDS)
    result["play_cpu_percent"] = cpu.percent()
    result["play_memory"] = memory(app.pid)
    if pictures:
        session.screenshot(f"{pictures}/{app.name}-playing.png")

    first = app.status()
    result["playing"] = first
    if not first["playing"] or not session.makes_sound() or first["position_s"] < PLAY_SECONDS:
        raise RuntimeError(f"{app.name} is at {first['position_s']} s after playing for {PLAY_SECONDS} s")
    app.media("Next")
    time.sleep(1)
    second = app.status()
    app.media("PlayPause")
    time.sleep(1)
    paused = app.status()
    result["media_keys"] = {"next": first["title"] != second["title"], "pause": second["playing"] and not paused["playing"], "cover": first["art"]}
    if not all(result["media_keys"].values()):
        raise RuntimeError(f"{app.name}: {result['media_keys']}")

    with Cpu(app, session) as cpu:
        if not picture_changed(session, lambda: wheel(session)):
            raise RuntimeError(f"{app.name} did not scroll")
    result["scroll_cpu_s"] = cpu.used
    result["scroll_memory"] = memory(app.pid)
    if pictures:
        session.screenshot(f"{pictures}/{app.name}-scrolled.png")
    app.check()
    return result | app.quit()


def frames_run(app, session, watcher, folder):
    """The frames an app hands to the compositor while the wheel turns, from the compositor's own log."""
    start(app, watcher, f"{folder}/{app.name}-frames.log")
    app.action("navigate", f"playlist:{PLAYLIST}")
    time.sleep(4)
    began = os.path.getsize(session.sway_log)
    wheel(session)
    with open(session.sway_log, errors="replace") as f:
        f.seek(began)
        text = f.read()
    ended = app.quit()
    commits = {}
    for at, surface in re.findall(r"\[\s*(\d+\.\d+)\][^\n]*?wl_surface[#@](\d+)\.commit\(\)", text):
        commits.setdefault(surface, []).append(float(at))
    times = max(commits.values(), key=len)
    gaps = sorted(b - a for a, b in zip(times, times[1:]))
    return {"started_at": datetime.datetime.now().astimezone().isoformat(timespec="seconds"), "frames": len(times),
            "frames_per_s": round(len(gaps) / (times[-1] - times[0]) * 1000, 1), "gap_p95_ms": round(gaps[int(len(gaps) * 0.95)], 1),
            "gap_p99_ms": round(gaps[int(len(gaps) * 0.99)], 1), "gap_max_ms": round(gaps[-1], 1), **ended}


def summary(runs):
    """The median and range of every number, by its path."""
    def flat(value, path=""):
        for k, v in value.items():
            if isinstance(v, dict):
                yield from flat(v, f"{path}{k}.")
            elif isinstance(v, (int, float)) and not isinstance(v, bool):
                yield f"{path}{k}", v
    values = {}
    for run in runs:
        for k, v in flat(run):
            values.setdefault(k, []).append(v)
    return {k: {"started_at": runs[0]["started_at"], "median": round(statistics.median(v), 3), "min": min(v),
                "max": max(v), "runs": len(v)} for k, v in values.items()}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--gtk", required=True)
    parser.add_argument("--compose", required=True)
    parser.add_argument("--compose-libraries", required=True, help="LD_LIBRARY_PATH for the trial: Java looks for libGL there on NixOS")
    parser.add_argument("--library", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--rounds", type=int, default=7)
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("--rounds must be positive")
    out = os.path.abspath(args.out)
    os.makedirs(f"{out}/pictures")
    results = {kind: {"gtk": [], "compose": [], "compose_jpeg": []} for kind in ("first_launch", "run", "frames")}
    results["nproc"] = len(os.sched_getaffinity(0))

    def in_session(log_frames, kind, measure):
        session = Session(f"{out}/session-{kind}", log_frames)
        session.start()
        watcher = WindowWatcher(session.swaysock)
        watcher.start()
        apps = []
        try:
            for i in range(args.rounds):
                folder = f"{out}/{kind}-{i}"
                os.makedirs(folder)
                home = f"{out}/homes-{i}"
                apps = [Gtk(session, f"{home}/gtk", args.gtk, args.library),
                        Compose(session, f"{home}/compose", args.compose, args.library, args.compose_libraries),
                        ComposeJpeg(session, f"{home}/jpeg", args.compose, args.library, args.compose_libraries)]
                order = apps if i % 2 == 0 else apps[::-1]
                offset = (i // 2) % len(order)
                for app in order[offset:] + order[:offset]:
                    sample = measure(app, session, watcher, folder, i)
                    if not sample["ended"]:
                        raise RuntimeError(f"{app.name} hung on exit")
                    sample["arm"] = app.name
                    results[kind][app.name].append(sample)
                    log(kind, i, app.name, json.dumps(results[kind][app.name][-1]))
                    with open(f"{out}/results.json", "w") as f:
                        json.dump(results, f, indent=1)
        finally:
            for app in apps:
                if hasattr(app, "proc"):
                    app.kill()
            session.stop()

    def first_launch(app, _session, watcher, folder, _round):
        started = datetime.datetime.now().astimezone().isoformat(timespec="seconds")
        result = start(app, watcher, f"{folder}/{app.name}.log", wait_for=f"{app.home}/{app.scan_file}")
        return {"started_at": started, **result, **app.quit()}

    in_session(False, "first_launch", first_launch)
    in_session(False, "run", lambda app, s, w, folder, i: whole_run(app, s, w, folder, f"{out}/pictures" if i == 0 else None))
    in_session(True, "frames", lambda app, s, w, folder, i: frames_run(app, s, w, folder))
    results["summary"] = {kind: {name: summary(runs) for name, runs in results[kind].items()} for kind in ("first_launch", "run", "frames")}
    with open(f"{out}/results.json", "w") as f:
        json.dump(results, f, indent=1)
    log("done")


if __name__ == "__main__":
    main()
