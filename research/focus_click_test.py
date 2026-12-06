"""Does clicking a no-keyboard layer-shell panel move Hyprland's keyboard focus?

Shows a small panel in the bottom-right corner of every monitor, drawn as a
layer-shell surface with keyboard mode NONE (what the dashboard would use).
Logs each click, and every Hyprland focus change (`activewindowv2` events) by
window address only: no class or title is recorded. Before each click it also
reads the active window's address, so a log line says whether the click moved
focus.

Run with the GTK4 layer-shell library preloaded:
  LD_PRELOAD=/usr/lib/libgtk4-layer-shell.so python3 focus_click_test.py [seconds]
Needs gtk4-layer-shell and python-gobject. Hyprland only (uses its sockets).
"""
import json
import os
import socket
import sys
import threading
import time

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Gtk4LayerShell", "1.0")
from gi.repository import GLib, Gdk, Gtk  # noqa: E402
from gi.repository import Gtk4LayerShell as Layer  # noqa: E402

HYPR = os.path.join(os.environ["XDG_RUNTIME_DIR"], "hypr", os.environ["HYPRLAND_INSTANCE_SIGNATURE"])
T0 = time.monotonic()


def log(msg):
    print(f"{time.monotonic() - T0:7.2f}s {msg}", flush=True)


def active_address():
    s = socket.socket(socket.AF_UNIX)
    s.connect(os.path.join(HYPR, ".socket.sock"))
    s.sendall(b"j/activewindow")
    data = b""
    while chunk := s.recv(65536):
        data += chunk
    s.close()
    return (json.loads(data or b"{}") or {}).get("address", "none")


def watch_focus():
    s = socket.socket(socket.AF_UNIX)
    s.connect(os.path.join(HYPR, ".socket2.sock"))
    buf = b""
    while True:
        chunk = s.recv(4096)
        if not chunk:
            return
        buf += chunk
        while b"\n" in buf:
            line, buf = buf.split(b"\n", 1)
            if line.startswith(b"activewindowv2>>"):
                log(f"FOCUS CHANGED -> window {line.split(b'>>', 1)[1].decode()}")


def main():
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 180
    app = Gtk.Application(application_id="local.sccockpit.focustest")
    clicks = [0]

    def clicked(_btn):
        clicks[0] += 1
        log(f"CLICK {clicks[0]} received; active window now {active_address()}")

    def activate(app):
        for mon in Gdk.Display.get_default().get_monitors():
            win = Gtk.Window(application=app)
            Layer.init_for_window(win)
            Layer.set_layer(win, Layer.Layer.OVERLAY)
            Layer.set_keyboard_mode(win, Layer.KeyboardMode.NONE)
            Layer.set_monitor(win, mon)
            Layer.set_anchor(win, Layer.Edge.BOTTOM, True)
            Layer.set_anchor(win, Layer.Edge.RIGHT, True)
            Layer.set_margin(win, Layer.Edge.BOTTOM, 80)
            Layer.set_margin(win, Layer.Edge.RIGHT, 80)
            btn = Gtk.Button(label=f"FOCUS TEST\nclick me ({mon.get_connector()})")
            btn.set_size_request(360, 160)
            btn.connect("clicked", clicked)
            win.set_child(btn)
            win.present()
        log(f"panels shown; active window at start {active_address()}")
        GLib.timeout_add_seconds(int(secs), lambda: (log(f"done: {clicks[0]} clicks"), app.quit()))

    threading.Thread(target=watch_focus, daemon=True).start()
    app.connect("activate", activate)
    app.run([])


if __name__ == "__main__":
    main()
