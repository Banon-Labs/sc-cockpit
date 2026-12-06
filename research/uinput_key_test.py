"""Send one key press through a uinput virtual keyboard, only into a chosen game.

Creates a virtual keyboard, waits for the user to focus the game, and sends
the key only if Hyprland's active window belongs to the given process id;
otherwise it refuses and logs that, so it never types into another window.
Logs window addresses and process ids only, no titles.

Usage: uinput_key_test.py <game pid> <evdev key name, e.g. KEY_L> [hold_ms=80] [presses=2] [gap_s=4]
Needs python-evdev and write access to /dev/uinput. Hyprland only.
"""
import json
import os
import socket
import sys
import time

from evdev import UInput, ecodes

HYPR = os.path.join(os.environ["XDG_RUNTIME_DIR"], "hypr", os.environ["HYPRLAND_INSTANCE_SIGNATURE"])
T0 = time.monotonic()


def log(msg):
    print(f"{time.monotonic() - T0:7.2f}s {msg}", flush=True)


def active():
    s = socket.socket(socket.AF_UNIX)
    s.connect(os.path.join(HYPR, ".socket.sock"))
    s.sendall(b"j/activewindow")
    data = b""
    while chunk := s.recv(65536):
        data += chunk
    s.close()
    w = json.loads(data or b"{}") or {}
    return w.get("address", "none"), w.get("pid", -1)


def main():
    pid, name = int(sys.argv[1]), sys.argv[2]
    hold = int(sys.argv[3]) / 1000 if len(sys.argv) > 3 else 0.08
    presses = int(sys.argv[4]) if len(sys.argv) > 4 else 2
    gap = float(sys.argv[5]) if len(sys.argv) > 5 else 4.0
    code = ecodes.ecodes[name]
    with UInput({ecodes.EV_KEY: [code]}, name="sc-cockpit-test-keyboard") as ui:
        log(f"virtual keyboard ready; will send {name} ({code}) x{presses}, hold {hold*1000:.0f} ms")
        deadline = time.monotonic() + 60
        while active()[1] != pid:
            if time.monotonic() > deadline:
                log("REFUSED: target game never became the active window within 60 s")
                return 1
            time.sleep(0.25)
        log("target game is active")
        for n in range(1, presses + 1):
            time.sleep(gap)
            addr, apid = active()
            if apid != pid:
                log(f"REFUSED press {n}: active window {addr} is not the game")
                continue
            ui.write(ecodes.EV_KEY, code, 1)
            ui.syn()
            time.sleep(hold)
            ui.write(ecodes.EV_KEY, code, 0)
            ui.syn()
            log(f"SENT press {n} into window {addr}")
    log("done")
    return 0


if __name__ == "__main__":
    sys.exit(main())
