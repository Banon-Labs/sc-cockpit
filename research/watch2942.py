"""Log which telemetry fields change while the player toggles things in game.

Read-only: calls only TelemetryStream. Prints the whole first frame (t=0) as a baseline, then,
with seconds since start, every leaf that appears, disappears or changes. Change detection uses
the raw wire value. A fixed32 value that looks like a float (not a small integer) is only
reported once it has moved by more than --float-step from the last value REPORTED for that
path, so noise is filtered but slow drift still shows up. Prints a heartbeat every
--heartbeat seconds so "no change" can be told apart from a stalled stream, and a summary
with the end reason on exit.
Usage: watch2942.py <seconds> [--float-step N] [--heartbeat S]
"""
import sys
import time

import grpc

from stream2942_wire import flatten, unpack_f32

METHOD = "/sc.game.telemetry.v1.GameTelemetryService/TelemetryStream"


def opt(name, default):
    return float(sys.argv[sys.argv.index(name) + 1]) if name in sys.argv else default


def floaty(kind, raw):
    """A fixed32 whose float reading is not a small whole number (counts and enums stay exact)."""
    if kind != "fixed32":
        return False
    f = unpack_f32(raw)
    return not (f == int(f) and abs(f) < 1e6) if f == f and abs(f) != float("inf") else False


def main():
    secs = float(sys.argv[1])
    step = opt("--float-step", 1.0)
    beat = opt("--heartbeat", 30.0)
    print(f"float-step={step} heartbeat={beat}s duration={secs}s", flush=True)
    ch = grpc.insecure_channel("127.0.0.1:2942")
    grpc.channel_ready_future(ch).result(timeout=5)
    t0 = time.time()
    frames, errors, last_beat, last_frame = 0, 0, t0, None
    reported = None  # path -> (kind, raw, display) as last reported
    end = "deadline"
    try:
        for frame in ch.unary_stream(METHOD)(b"", timeout=secs):
            now = time.time()
            frames += 1
            last_frame = now
            try:
                cur = flatten(frame)
            except ValueError as e:
                errors += 1
                print(f"{now - t0:6.1f}s PARSE ERROR {e} ({len(frame)} bytes)", flush=True)
                continue
            if reported is None:
                print(f"{0:6.1f}s BASELINE {len(cur)} leaves", flush=True)
                for k in sorted(cur):
                    print(f"{0:6.1f}s = {k}: {cur[k][0]} {cur[k][2]}", flush=True)
                reported = dict(cur)
            else:
                t = now - t0
                for k in sorted(reported.keys() | cur.keys()):
                    a, b = reported.get(k), cur.get(k)
                    if a is not None and b is not None and a[:2] == b[:2]:
                        continue
                    if (a is not None and b is not None and floaty(*a[:2]) and floaty(*b[:2])
                            and abs(unpack_f32(a[1]) - unpack_f32(b[1])) <= step):
                        continue
                    da = f"{a[0]} {a[2]}" if a else "absent"
                    db = f"{b[0]} {b[2]}" if b else "absent"
                    print(f"{t:6.1f}s {k}: {da} -> {db}", flush=True)
                    if b is None:
                        reported.pop(k, None)
                    else:
                        reported[k] = b
            if now - last_beat >= beat:
                print(f"{now - t0:6.1f}s heartbeat: {frames} frames, {errors} parse errors", flush=True)
                last_beat = now
        end = "server closed the stream"
    except grpc.RpcError as e:
        if e.code() != grpc.StatusCode.DEADLINE_EXCEEDED:
            end = f"error {e.code()} {e.details()}"
    except KeyboardInterrupt:
        end = "interrupted"
    dt = time.time() - t0
    gap = f", last frame {time.time() - last_frame:.1f}s before exit" if last_frame else ", no frames"
    print(f"end: {end}; {dt:.1f}s, {frames} frames, {errors} parse errors{gap}", flush=True)


if __name__ == "__main__":
    main()
