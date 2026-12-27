#!/usr/bin/env python3
"""A desktop session of its own for the trial's build and measurements: never the one somebody uses.

usage: session.py --out DIR -- COMMAND...    needs sway, grim, pactl and dbus-daemon on PATH and a graphics card, or
SPOTLESS_SOFTWARE=1 to try things out without one (its numbers say nothing)
"""

import argparse
import json
import os
import socket
import struct
import subprocess
import threading
import time

WIDTH, HEIGHT = 1280, 820
START_TIMEOUT = 30
SOFTWARE = os.environ.get("SPOTLESS_SOFTWARE") == "1"
SESSION_VARIABLES = ("WAYLAND_DISPLAY", "DISPLAY", "SWAYSOCK", "DBUS_SESSION_BUS_ADDRESS", "GDK_BACKEND", "JAVA_TOOL_OPTIONS")


class SwayIpc:
    MAGIC = b"i3-ipc"

    def __init__(self, path):
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(path)

    def send(self, kind, payload=""):
        data = payload.encode()
        self.sock.sendall(self.MAGIC + struct.pack("<II", len(data), kind) + data)
        return self.recv()[1]

    def recv(self):
        header = self._read(14)
        length, kind = struct.unpack("<II", header[6:])
        return kind, json.loads(self._read(length))

    def _read(self, n):
        buf = b""
        while len(buf) < n:
            chunk = self.sock.recv(n - len(buf))
            if not chunk:
                raise EOFError
            buf += chunk
        return buf

    def command(self, text):
        return self.send(0, text)


class VirtualPointer:
    """A persistent wlr virtual pointer (zwlr_virtual_pointer_v1), spoken over the raw Wayland wire protocol.

    The headless backend has no input devices, so the seat has no pointer capability and sway's own
    `seat cursor` commands reach no client; a virtual pointer that stays connected fixes both.
    """

    def __init__(self, wayland_display):
        runtime = os.environ["XDG_RUNTIME_DIR"]
        self.sock = socket.socket(socket.AF_UNIX)
        self.sock.connect(os.path.join(runtime, wayland_display))
        self.next_id = 2
        registry = self._new_id()
        self._send(1, 1, struct.pack("<I", registry))  # wl_display.get_registry
        globals_ = self._roundtrip(registry)
        manager_name = next(n for n, (iface, _) in globals_.items() if iface == "zwlr_virtual_pointer_manager_v1")
        seat_name = next(n for n, (iface, _) in globals_.items() if iface == "wl_seat")
        self.manager = self._bind(registry, manager_name, "zwlr_virtual_pointer_manager_v1", 1)
        self.seat = self._bind(registry, seat_name, "wl_seat", 1)
        self.pointer = self._new_id()
        self._send(self.manager, 0, struct.pack("<II", self.seat, self.pointer))  # create_virtual_pointer
        self._roundtrip(None)

    def _new_id(self):
        self.next_id += 1
        return self.next_id - 1

    @staticmethod
    def _string(text):
        data = text.encode() + b"\0"
        return struct.pack("<I", len(data)) + data + b"\0" * (-len(data) % 4)

    def _send(self, obj, opcode, args=b""):
        self.sock.sendall(struct.pack("<II", obj, ((8 + len(args)) << 16) | opcode) + args)

    def _bind(self, registry, name, interface, version):
        new = self._new_id()
        self._send(registry, 0, struct.pack("<I", name) + self._string(interface) + struct.pack("<II", version, new))
        return new

    def _roundtrip(self, registry):
        callback = self._new_id()
        self._send(1, 0, struct.pack("<I", callback))  # wl_display.sync
        globals_, buf = {}, b""
        while True:
            buf += self.sock.recv(65536)
            while len(buf) >= 8:
                obj, word = struct.unpack("<II", buf[:8])
                size, opcode = word >> 16, word & 0xFFFF
                if len(buf) < size:
                    break
                body, buf = buf[8:size], buf[size:]
                if obj == registry and opcode == 0:
                    name, length = struct.unpack("<II", body[:8])
                    globals_[name] = (body[8:8 + length - 1].decode(), body)
                elif obj == callback:
                    return globals_

    def _now(self):
        return int(time.monotonic() * 1000) & 0xFFFFFFFF

    def move_to(self, x, y):
        self._send(self.pointer, 1, struct.pack("<IIIII", self._now(), x, y, WIDTH, HEIGHT))
        self._send(self.pointer, 4)

    def wheel(self, clicks=1):
        # axis_source wheel, axis_discrete vertical (15 units per click, like a mouse wheel), frame
        self._send(self.pointer, 5, struct.pack("<I", 0))
        self._send(self.pointer, 7, struct.pack("<IIiI", self._now(), 0, 15 * clicks * 256, clicks))
        self._send(self.pointer, 4)

    def close(self):
        self.sock.close()


class WindowWatcher(threading.Thread):
    """Records the monotonic time of every sway `window` event."""

    def __init__(self, path):
        super().__init__(daemon=True)
        self.ipc = SwayIpc(path)
        self.ipc.send(2, json.dumps(["window"]))
        self.events = []

    def run(self):
        try:
            while True:
                _, event = self.ipc.recv()
                self.events.append((time.monotonic(), event.get("change")))
        except (EOFError, OSError):
            pass

    def first(self, change, after):
        return next((t for t, c in self.events if c == change and t >= after), None)


class Session:
    """A private D-Bus session bus, a headless sway with Xwayland, and a silent PipeWire output."""

    def __init__(self, base, log_frames=False):
        self.base = os.path.abspath(base)
        self.log_frames = log_frames
        self.procs = []
        self.sink = None

    def start(self):
        os.makedirs(self.base, exist_ok=True)
        # No services: no portals, no keyring, nothing of the machine's own session.
        bus_config = os.path.join(self.base, "bus.conf")
        with open(bus_config, "w") as f:
            f.write(f"""<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
""")
        bus = subprocess.Popen(["dbus-daemon", "--nofork", "--print-address=1", f"--config-file={bus_config}"], stdout=subprocess.PIPE, text=True)
        self.procs.append(bus)
        self.bus_address = bus.stdout.readline().strip()

        env_file = os.path.join(self.base, "sway-env")
        config = os.path.join(self.base, "sway.conf")
        with open(config, "w") as f:
            f.write(f"""output HEADLESS-1 mode {WIDTH}x{HEIGHT}@60Hz position 0 0 scale 1
output * bg #000000 solid_color
default_border none
default_floating_border none
focus_follows_mouse no
xwayland force
exec env | grep -E '^(WAYLAND_DISPLAY|DISPLAY|SWAYSOCK)=' > {env_file}
""")
        env = {k: v for k, v in os.environ.items() if k not in SESSION_VARIABLES}
        env.update(WLR_BACKENDS="headless", WLR_LIBINPUT_NO_DEVICES="1", DBUS_SESSION_BUS_ADDRESS=self.bus_address)
        if SOFTWARE:
            env["WLR_RENDERER"] = "pixman"
        else:
            env.update(WLR_RENDERER="gles2", WLR_RENDER_DRM_DEVICE="/dev/dri/renderD128")
        if self.log_frames:
            env["WAYLAND_DEBUG"] = "server"
        self.sway_log = os.path.join(self.base, "sway.log")
        self.procs.append(subprocess.Popen(["sway", "--unsupported-gpu", "-c", config], env=env, stdout=open(self.sway_log, "w"), stderr=subprocess.STDOUT))
        deadline = time.monotonic() + START_TIMEOUT
        while not (os.path.exists(env_file) and len(open(env_file).read().splitlines()) == 3):
            if time.monotonic() > deadline or self.procs[-1].poll() is not None:
                raise RuntimeError(f"sway did not start, see {self.sway_log}")
            time.sleep(0.1)
        session = dict(line.split("=", 1) for line in open(env_file).read().splitlines() if "=" in line)
        self.wayland, self.display, self.swaysock = session["WAYLAND_DISPLAY"], session["DISPLAY"], session["SWAYSOCK"]
        os.remove(env_file)
        self.pointer = VirtualPointer(self.wayland)
        self.pointer.move_to(WIDTH // 2, 2)
        name = f"spotless_bench_{os.getpid()}"
        self.sink = subprocess.run(["pactl", "load-module", "module-null-sink", f"sink_name={name}"], capture_output=True, text=True, check=True).stdout.strip()
        self.sink_name = name

    def env(self, home=None):
        """The variables an app of this session gets."""
        env = {k: v for k, v in os.environ.items() if k not in SESSION_VARIABLES}
        env.update(WAYLAND_DISPLAY=self.wayland, DISPLAY=self.display, DBUS_SESSION_BUS_ADDRESS=self.bus_address, XDG_SESSION_TYPE="wayland",
                   PULSE_SINK=self.sink_name, PIPEWIRE_NODE=self.sink_name, GDK_DEBUG="no-portals",
                   _JAVA_AWT_WM_NONREPARENTING="1")  # sway draws no window frame, Java would leave room for one
        if SOFTWARE:
            env.update(GSK_RENDERER="cairo", SKIKO_RENDER_API="SOFTWARE")
        if home:
            env.update(HOME=home, XDG_CONFIG_HOME=f"{home}/.config", XDG_CACHE_HOME=f"{home}/.cache", XDG_STATE_HOME=f"{home}/.local/state",
                       XDG_DATA_HOME=f"{home}/.local/share")
        return env

    def screenshot(self, path):
        subprocess.run(["grim", path], env={**os.environ, "WAYLAND_DISPLAY": self.wayland}, check=True)

    def pixels(self):
        return subprocess.run(["grim", "-t", "ppm", "-"], env={**os.environ, "WAYLAND_DISPLAY": self.wayland}, capture_output=True, check=True).stdout

    def makes_sound(self):
        """Whether something plays into this session's output."""
        def listed(what):
            return json.loads(subprocess.run(["pactl", "-f", "json", "list", what], capture_output=True, text=True, check=True).stdout)
        sink = next(s["index"] for s in listed("sinks") if s["name"] == self.sink_name)
        return any(i["sink"] == sink and not i["corked"] for i in listed("sink-inputs"))

    def stop(self):
        if self.sink:
            subprocess.run(["pactl", "unload-module", self.sink], check=True)
        for p in reversed(self.procs):
            p.terminate()
            p.wait(10)


def main():
    parser = argparse.ArgumentParser(description="Runs a command inside a session of its own.")
    parser.add_argument("--out", required=True)
    parser.add_argument("command", nargs="+")
    args = parser.parse_args()
    session = Session(args.out)
    try:
        session.start()
        code = subprocess.run(args.command, env=session.env()).returncode
    finally:
        session.stop()
    raise SystemExit(code)


if __name__ == "__main__":
    main()
