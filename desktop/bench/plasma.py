#!/usr/bin/env python3
"""Tries the trial's tray icon in a private Plasma desktop and takes pictures of both apps in it.

usage: plasma.py --plasma DIR --gtk BIN --compose BIN --compose-libraries PATH --library DIR --out DIR
DIR holds a folder made by plasma-sandbox and that program as tool.py.
"""

import argparse
import json
import os
import re
import signal
import subprocess
import sys
import time

WAIT = 120


def main():
    parser = argparse.ArgumentParser()
    for name in ("plasma", "gtk", "compose", "compose-libraries", "library", "out"):
        parser.add_argument(f"--{name}", required=True)
    args = parser.parse_args()
    os.makedirs(args.out, exist_ok=True)
    tool = f"{args.plasma}/tool.py"
    root = f"{args.plasma}/plasma-sandbox-spotless"
    log = f"{args.out}/plasma.log"
    desktop = subprocess.Popen([sys.executable, tool, "_launch", root], stdout=open(log, "w"), stderr=subprocess.STDOUT, start_new_session=True)

    def inside(*command):
        done = subprocess.run([sys.executable, tool, "_rpc", root, json.dumps(command)], capture_output=True, text=True)
        if done.returncode:
            raise RuntimeError(f"{command}: {done.stderr}")
        return done.stdout.strip()

    def shot(name):
        inside("spectacle", "--background", "--nonotify", "--new-instance", "--fullscreen", "--output", f"{args.out}/{name}.png")

    facts = {}
    sink_name = f"spotless_plasma_{os.getpid()}"
    sink = subprocess.check_output(["pactl", "load-module", "module-null-sink", f"sink_name={sink_name}"], text=True).strip()
    try:
        deadline = time.monotonic() + WAIT
        while "SANDBOX_READY" not in open(log).read():
            if desktop.poll() is not None or time.monotonic() > deadline:
                raise RuntimeError(f"Plasma did not start, see {log}")
            time.sleep(1)
        time.sleep(10)
        sound = [f"PULSE_SERVER=unix:/run/user/{os.getuid()}/pulse/native", f"PIPEWIRE_REMOTE=/run/user/{os.getuid()}/pipewire-0",
                 f"PULSE_SINK={sink_name}", f"PIPEWIRE_NODE={sink_name}", "LC_NUMERIC=C"]
        pipe = f"{args.out}/control"
        os.mkfifo(pipe)
        commands = os.fdopen(os.open(pipe, os.O_RDWR), "w")

        def tell(command):
            commands.write(command + "\n")
            commands.flush()

        # The sandbox starts programs without its X server's address, which Java needs.
        x11 = 'export DISPLAY=:$(ls /tmp/.X11-unix | head -1 | tr -d X) XAUTHORITY=$(ls -t "$XDG_RUNTIME_DIR"/xauth_* | head -1); exec "$@"'
        inside("__spawn__", "sh", "-c", x11, "sh", "env", *sound, f"SPOTLESS_CONTROL_FIFO={pipe}",
               f"LD_LIBRARY_PATH={args.compose_libraries}", args.compose, "--library", args.library)
        time.sleep(15)
        tell("navigate playlist:Everything")
        tell("play-route playlist:Everything")
        time.sleep(8)
        shot("tray-compose")

        items = inside("qdbus", "--literal", "org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher",
                       "org.freedesktop.DBus.Properties.Get", "org.kde.StatusNotifierWatcher", "RegisteredStatusNotifierItems")
        facts["items"] = items
        service = re.search(r'"([^"]*StatusNotifierItem[^"]*)"', items).group(1).split("/")[0]
        facts["tooltip"] = inside("qdbus", "--literal", service, "/StatusNotifierItem", "org.freedesktop.DBus.Properties.Get",
                                  "org.kde.StatusNotifierItem", "ToolTip")
        menu = ["gdbus", "call", "--session", "--dest", service, "--object-path", "/MenuBar", "--method"]
        facts["menu"] = inside(*menu, "com.canonical.dbusmenu.GetLayout", "0", "--", "-1", "[]")
        pause = re.search(r"\((\d+), \{[^}]*'label': <'Pause'>", facts["menu"]).group(1)
        inside(*menu, "com.canonical.dbusmenu.Event", pause, "clicked", "<0>", "0")
        time.sleep(2)
        facts["paused_by_menu"] = "'label': <'Play'>" in inside(*menu, "com.canonical.dbusmenu.GetLayout", "0", "--", "-1", "[]")

        inside("__spawn__", "env", *sound, "GDK_BACKEND=wayland", args.gtk, "--library", args.library)
        time.sleep(8)
        shot("tray-gtk-in-front")
        inside("qdbus", service, "/StatusNotifierItem", "org.kde.StatusNotifierItem.Activate", "0", "0")
        time.sleep(3)
        shot("tray-after-click")
        tell("quit")
        time.sleep(3)
    finally:
        if os.path.exists(f"{root}/applications.log"):
            facts["log"] = open(f"{root}/applications.log").read()[-3000:]
        os.killpg(desktop.pid, signal.SIGTERM)
        desktop.wait(timeout=WAIT)
        subprocess.run(["pactl", "unload-module", sink], check=True)
        with open(f"{args.out}/plasma.json", "w") as f:
            json.dump(facts, f, indent=1)
    print(json.dumps(facts, indent=1))


if __name__ == "__main__":
    main()
