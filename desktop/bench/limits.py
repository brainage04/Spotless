#!/usr/bin/env python3
"""Which threads use the processor while the apps start, play and scroll. Not part of the measured rounds.

usage: limits.py, with bench.py's arguments
"""

import argparse
import collections
import json
import os
import re
import subprocess
import time

from bench import PLAYLIST, TICK, Compose, Gtk, log, start, wheel
from session import Session, SwayIpc, WindowWatcher


def threads(pid):
    """Processor seconds by thread name."""
    used = collections.Counter()
    for task in os.listdir(f"/proc/{pid}/task"):
        try:
            with open(f"/proc/{pid}/task/{task}/stat") as stat:
                head, rest = stat.read().rsplit(")", 1)
        except (FileNotFoundError, ProcessLookupError):
            # A worker can exit between listing the threads and reading its counters.
            continue
        fields = rest.split()
        used[head.split("(", 1)[1]] += (int(fields[11]) + int(fields[12])) / TICK
    return used


def inspect_desktop(session, apps, out):
    """Run keyboard and accessibility checks on a private bus, outside the timed runs."""
    env = session.env()
    launcher = subprocess.Popen(["at-spi-bus-launcher", "--launch-immediately"], env=env)
    session.procs.insert(1, launcher)

    def call(bus, destination, path, method, *args):
        return subprocess.check_output(["gdbus", "call", *bus, "--dest", destination, "--object-path", path,
                                        "--method", method, *args], env=env, timeout=10, text=True)

    subprocess.run(["gdbus", "wait", "--session", "--timeout", "10", "org.a11y.Bus"], env=env, check=True)
    address = call(["--session"], "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus.GetAddress").split("'")[1]
    bus = ["--address", address]
    registry = subprocess.Popen(["at-spi2-registryd"], env={**env, "AT_SPI_BUS_ADDRESS": address})
    session.procs.insert(2, registry)
    subprocess.run(["gdbus", "wait", *bus, "--timeout", "10", "org.a11y.atspi.Registry"], env=env, check=True)
    root = "/org/a11y/atspi/accessible/root"

    def children():
        return call(bus, "org.a11y.atspi.Registry", root, "org.a11y.atspi.Accessible.GetChildren")

    def key(*keys):
        subprocess.run(["wtype", *keys], env=env, check=True, timeout=10)
        time.sleep(1)

    watcher = WindowWatcher(session.swaysock)
    watcher.start()
    children()
    for app in apps:
        start(app, watcher, f"{out}/{app.name}-access.log")
        app.action("navigate", f"playlist:{PLAYLIST}")
        time.sleep(3)
        app.action("play-route", f"playlist:{PLAYLIST}")
        time.sleep(3)
        app.action("play-pause")
        app.action("toggle-queue")
        time.sleep(1)
        session.screenshot(f"{out}/{app.name}-queue.png")
        app.action("toggle-queue")
        info = SwayIpc(session.swaysock).send(4)
        with open(f"{out}/{app.name}-window.json", "w") as f:
            json.dump(info, f, indent=1)
        app.action("navigate", "settings")
        time.sleep(1)
        session.screenshot(f"{out}/{app.name}-settings.png")
        key("-s", "500", "-M", "ctrl", "-k", "f", "-m", "ctrl", "-s", "1000", "-d", "100", "night")
        session.screenshot(f"{out}/{app.name}-search.png")
        with open(f"{out}/{app.name}-atspi.txt", "w") as f:
            for step in ("search", "tab"):
                if step == "tab":
                    key("-k", "Tab")
                registered = children()
                print(step, registered, file=f)
                for service in re.findall(r"'(:[0-9.]+)'", registered):
                    accessible = "org.a11y.atspi.Accessible"
                    print("name", call(bus, service, root, "org.freedesktop.DBus.Properties.Get", accessible, "Name"), file=f)
                    print("role", call(bus, service, root, f"{accessible}.GetRoleName"), file=f)
                    windows = call(bus, service, root, f"{accessible}.GetChildren")
                    print("children", windows, file=f)
                    for window in re.findall(r"'(/[^']+)'", windows):
                        print("window", call(bus, service, window, f"{accessible}.GetRoleName"),
                              call(bus, service, window, "org.freedesktop.DBus.Properties.Get", accessible, "Name"),
                              call(bus, service, window, f"{accessible}.GetChildren"), file=f)
                    if isinstance(app, Gtk):
                        print(call(bus, service, "/org/a11y/atspi/cache", "org.a11y.atspi.Cache.GetItems"), file=f)
        if not app.quit()["ended"]:
            raise RuntimeError(f"{app.name} did not quit")


def main():
    parser = argparse.ArgumentParser()
    for name in ("gtk", "compose", "compose-libraries", "library", "out"):
        parser.add_argument(f"--{name}", required=True)
    parser.add_argument("--access-only", action="store_true")
    args = parser.parse_args()
    os.makedirs(args.out, exist_ok=True)
    session = Session(f"{args.out}/session")
    session.start()
    apps = [Gtk(session, f"{args.out}/home-gtk", args.gtk, args.library),
            Compose(session, f"{args.out}/home-compose", args.compose, args.library, args.compose_libraries)]
    watcher = WindowWatcher(session.swaysock)
    watcher.start()
    result = {}
    try:
        if args.access_only:
            inspect_desktop(session, apps, args.out)
            return
        for app in apps:
            for i in range(2):  # the first start fills the app's caches
                start(app, watcher, f"{args.out}/{app.name}.log")
                if i == 0:
                    app.quit()
            steps = {"start": threads(app.pid)}
            def mark(phase):
                if isinstance(app, Compose):
                    app.action("profile", phase)
            mark("idle")
            before = threads(app.pid)
            time.sleep(10)
            steps["idle_10_s"] = threads(app.pid) - before
            mark("after-idle")
            app.action("navigate", f"playlist:{PLAYLIST}")
            time.sleep(3)
            app.action("play-route", f"playlist:{PLAYLIST}")
            time.sleep(5)
            for name, act in (("play_30_s", lambda: time.sleep(30)), ("scroll", lambda: wheel(session)), ("scroll_again", lambda: wheel(session))):
                mark(name)
                before = threads(app.pid)
                act()
                steps[name] = threads(app.pid) - before
            mark("end")
            result[app.name] = {k: {"total": round(sum(v.values()), 2), **{t: round(s, 2) for t, s in v.most_common(7)}} for k, v in steps.items()}
            app.quit()
            log(app.name, json.dumps(result[app.name], indent=1))
        with open(f"{args.out}/limits.json", "w") as f:
            json.dump(result, f, indent=1)
        inspect_desktop(session, apps, args.out)
    finally:
        for app in apps:
            if hasattr(app, "proc"):
                app.kill()
        session.stop()


if __name__ == "__main__":
    main()
